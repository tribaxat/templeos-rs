//! Hardware-free IPv4 network stack for AD13. This file holds the codecs (Ethernet II,
//! ARP, IPv4, ICMP echo, UDP, DHCP client messages, DNS A queries) and one bounded client
//! TCP connection; `stack` joins them into the `Stack` object a driver feeds frames to.
//! Time is a millisecond counter the caller passes in. Packets are byte slices in and
//! `Vec<u8>` out; no device, timer or entropy source here. Wire formats: RFC 826, 791,
//! 792, 768, 1071, 2131, 2132, 1035 and 9293. Scope and limits: `docs/AD13-IP-Stack.md`.
use crate::chan::{Chans, MSG_MAX};
use crate::sys::E_LIMIT;
use alloc::vec::Vec;

mod stack;
pub use stack::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than its headers or length fields claim.
    Truncated,
    Checksum,
    /// A field this stack rejects, or a reply that does not match its request.
    Invalid,
    /// Valid but outside the chosen scope (fragments, 802.3 frames, DNS truncation).
    Unsupported,
    /// Longer than a fixed limit.
    TooLong,
    /// A DNS compression pointer that points forward or jumps too often.
    Loop,
    /// DNS answered NXDOMAIN or held no A record for the name.
    NotFound,
    /// The peer reset the connection.
    Reset,
    /// Retransmission gave up.
    Timeout,
    /// Not valid in the connection's state, or a request while one is in progress.
    State,
    /// No DHCP lease (not yet, or it expired), or the lease names no DNS server.
    NoAddress,
}

pub type Mac = [u8; 6];
pub type Ip = [u8; 4];

pub const MTU: usize = 1500;
pub const ETH_HDR: usize = 14;
pub const ETH_IPV4: u16 = 0x0800;
pub const ETH_ARP: u16 = 0x0806;
pub const PROTO_ICMP: u8 = 1;
pub const PROTO_TCP: u8 = 6;
pub const PROTO_UDP: u8 = 17;

fn be16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}

fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn arr<const N: usize>(b: &[u8], i: usize) -> [u8; N] {
    let mut a = [0; N];
    a.copy_from_slice(&b[i..i + N]);
    a
}

/// RFC 1071 one's-complement checksum of `parts` as if concatenated. A packet whose
/// checksum field is filled in sums to zero.
pub fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u64;
    let mut odd = false;
    for part in parts {
        for &b in *part {
            sum += if odd { b as u64 } else { (b as u64) << 8 };
            odd = !odd;
        }
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn pseudo(src: Ip, dst: Ip, proto: u8, len: usize) -> [u8; 12] {
    let l = (len as u16).to_be_bytes();
    let mut p = [0; 12];
    p[..4].copy_from_slice(&src);
    p[4..8].copy_from_slice(&dst);
    p[9] = proto;
    p[10..].copy_from_slice(&l);
    p
}

pub struct Eth<'a> {
    pub dst: Mac,
    pub src: Mac,
    pub ethertype: u16,
    /// Includes any padding; IPv4 trims it by its total length.
    pub payload: &'a [u8],
}

/// An Ethernet II frame without FCS.
pub fn eth_parse(f: &[u8]) -> Result<Eth<'_>, Error> {
    if f.len() < ETH_HDR {
        return Err(Error::Truncated);
    }
    if f.len() > ETH_HDR + MTU {
        return Err(Error::TooLong);
    }
    let ethertype = be16(f, 12);
    if ethertype < 0x0600 {
        return Err(Error::Unsupported);
    }
    Ok(Eth {
        dst: arr(f, 0),
        src: arr(f, 6),
        ethertype,
        payload: &f[ETH_HDR..],
    })
}

/// Pads to the 60-byte minimum frame.
pub fn eth_build(dst: Mac, src: Mac, ethertype: u16, payload: &[u8]) -> Result<Vec<u8>, Error> {
    if payload.len() > MTU {
        return Err(Error::TooLong);
    }
    let mut f = Vec::with_capacity((ETH_HDR + payload.len()).max(60));
    f.extend_from_slice(&dst);
    f.extend_from_slice(&src);
    f.extend_from_slice(&ethertype.to_be_bytes());
    f.extend_from_slice(payload);
    f.resize(f.len().max(60), 0);
    Ok(f)
}

pub const ARP_REQUEST: u16 = 1;
pub const ARP_REPLY: u16 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arp {
    pub op: u16,
    pub sha: Mac,
    pub spa: Ip,
    pub tha: Mac,
    pub tpa: Ip,
}

/// Ethernet/IPv4 ARP only.
pub fn arp_parse(p: &[u8]) -> Result<Arp, Error> {
    if p.len() < 28 {
        return Err(Error::Truncated);
    }
    if be16(p, 0) != 1 || be16(p, 2) != ETH_IPV4 || p[4] != 6 || p[5] != 4 {
        return Err(Error::Unsupported);
    }
    let op = be16(p, 6);
    if op != ARP_REQUEST && op != ARP_REPLY {
        return Err(Error::Invalid);
    }
    Ok(Arp {
        op,
        sha: arr(p, 8),
        spa: arr(p, 14),
        tha: arr(p, 18),
        tpa: arr(p, 24),
    })
}

pub fn arp_build(a: &Arp) -> Vec<u8> {
    let mut p = Vec::with_capacity(28);
    p.extend_from_slice(&[0, 1, 8, 0, 6, 4]);
    p.extend_from_slice(&a.op.to_be_bytes());
    p.extend_from_slice(&a.sha);
    p.extend_from_slice(&a.spa);
    p.extend_from_slice(&a.tha);
    p.extend_from_slice(&a.tpa);
    p
}

pub struct Ipv4<'a> {
    pub src: Ip,
    pub dst: Ip,
    pub proto: u8,
    pub ttl: u8,
    pub payload: &'a [u8],
}

/// Options are skipped. Fragments are refused, not reassembled.
pub fn ipv4_parse(p: &[u8]) -> Result<Ipv4<'_>, Error> {
    if p.len() < 20 {
        return Err(Error::Truncated);
    }
    let ihl = (p[0] & 15) as usize * 4;
    if p[0] >> 4 != 4 || ihl < 20 {
        return Err(Error::Invalid);
    }
    let total = be16(p, 2) as usize;
    if total < ihl {
        return Err(Error::Invalid);
    }
    if total > p.len() {
        return Err(Error::Truncated);
    }
    if checksum(&[&p[..ihl]]) != 0 {
        return Err(Error::Checksum);
    }
    let frag = be16(p, 6);
    if frag & 0x8000 != 0 {
        return Err(Error::Invalid);
    }
    if frag & 0x3fff != 0 {
        return Err(Error::Unsupported);
    }
    Ok(Ipv4 {
        src: arr(p, 12),
        dst: arr(p, 16),
        proto: p[9],
        ttl: p[8],
        payload: &p[ihl..total],
    })
}

/// TTL 64, don't-fragment set.
pub fn ipv4_build(src: Ip, dst: Ip, proto: u8, id: u16, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let total = 20 + payload.len();
    if total > MTU {
        return Err(Error::TooLong);
    }
    let mut p = Vec::with_capacity(total);
    p.extend_from_slice(&[0x45, 0]);
    p.extend_from_slice(&(total as u16).to_be_bytes());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0x40, 0, 64, proto, 0, 0]);
    p.extend_from_slice(&src);
    p.extend_from_slice(&dst);
    let c = checksum(&[&p]);
    p[10..12].copy_from_slice(&c.to_be_bytes());
    p.extend_from_slice(payload);
    Ok(p)
}

pub struct Echo<'a> {
    pub reply: bool,
    pub id: u16,
    pub seq: u16,
    pub data: &'a [u8],
}

/// ICMP echo request (type 8) and reply (type 0); other ICMP types are unsupported.
pub fn echo_parse(p: &[u8]) -> Result<Echo<'_>, Error> {
    if p.len() < 8 {
        return Err(Error::Truncated);
    }
    if checksum(&[p]) != 0 {
        return Err(Error::Checksum);
    }
    if p[1] != 0 || (p[0] != 0 && p[0] != 8) {
        return Err(Error::Unsupported);
    }
    Ok(Echo {
        reply: p[0] == 0,
        id: be16(p, 4),
        seq: be16(p, 6),
        data: &p[8..],
    })
}

pub fn echo_build(e: &Echo) -> Vec<u8> {
    let mut p = Vec::with_capacity(8 + e.data.len());
    p.extend_from_slice(&[if e.reply { 0 } else { 8 }, 0, 0, 0]);
    p.extend_from_slice(&e.id.to_be_bytes());
    p.extend_from_slice(&e.seq.to_be_bytes());
    p.extend_from_slice(e.data);
    let c = checksum(&[&p]);
    p[2..4].copy_from_slice(&c.to_be_bytes());
    p
}

pub struct Udp<'a> {
    pub src_port: u16,
    pub dst_port: u16,
    pub payload: &'a [u8],
}

/// `src` and `dst` are the IPv4 addresses, for the pseudo-header. A zero checksum means
/// the sender did not compute one.
pub fn udp_parse(src: Ip, dst: Ip, p: &[u8]) -> Result<Udp<'_>, Error> {
    if p.len() < 8 {
        return Err(Error::Truncated);
    }
    let len = be16(p, 4) as usize;
    if len < 8 {
        return Err(Error::Invalid);
    }
    if len > p.len() {
        return Err(Error::Truncated);
    }
    let seg = &p[..len];
    if be16(p, 6) != 0 && checksum(&[&pseudo(src, dst, PROTO_UDP, len), seg]) != 0 {
        return Err(Error::Checksum);
    }
    Ok(Udp {
        src_port: be16(p, 0),
        dst_port: be16(p, 2),
        payload: &seg[8..],
    })
}

pub fn udp_build(
    src: Ip,
    dst: Ip,
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> Result<Vec<u8>, Error> {
    let len = 8 + payload.len();
    if len > MTU - 20 {
        return Err(Error::TooLong);
    }
    let mut p = Vec::with_capacity(len);
    p.extend_from_slice(&src_port.to_be_bytes());
    p.extend_from_slice(&dst_port.to_be_bytes());
    p.extend_from_slice(&(len as u16).to_be_bytes());
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(payload);
    let c = match checksum(&[&pseudo(src, dst, PROTO_UDP, len), &p]) {
        0 => 0xffff,
        c => c,
    };
    p[6..8].copy_from_slice(&c.to_be_bytes());
    Ok(p)
}

pub const DHCP_CLIENT_PORT: u16 = 68;
pub const DHCP_SERVER_PORT: u16 = 67;
pub const DHCP_DISCOVER: u8 = 1;
pub const DHCP_OFFER: u8 = 2;
pub const DHCP_REQUEST: u8 = 3;
pub const DHCP_ACK: u8 = 5;
pub const DHCP_NAK: u8 = 6;
const DHCP_MAGIC: [u8; 4] = [99, 130, 83, 99];

/// A server's OFFER, ACK or NAK. Absent addresses are zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lease {
    pub kind: u8,
    pub addr: Ip,
    pub server: Ip,
    pub mask: Ip,
    pub router: Ip,
    pub dns: Ip,
    pub secs: u32,
}

fn dhcp_msg(kind: u8, xid: u32, mac: Mac, req: Option<(Ip, Ip)>) -> Vec<u8> {
    let mut p = Vec::with_capacity(300);
    p.extend_from_slice(&[1, 1, 6, 0]);
    p.extend_from_slice(&xid.to_be_bytes());
    // secs 0, broadcast flag: the client has no address to receive unicast yet.
    p.extend_from_slice(&[0, 0, 0x80, 0]);
    p.resize(28, 0);
    p.extend_from_slice(&mac);
    p.resize(236, 0);
    p.extend_from_slice(&DHCP_MAGIC);
    p.extend_from_slice(&[53, 1, kind]);
    if let Some((addr, server)) = req {
        p.extend_from_slice(&[50, 4]);
        p.extend_from_slice(&addr);
        p.extend_from_slice(&[54, 4]);
        p.extend_from_slice(&server);
    }
    p.extend_from_slice(&[55, 4, 1, 3, 6, 51, 255]);
    p
}

/// UDP payload from 0.0.0.0:68 to 255.255.255.255:67.
pub fn dhcp_discover(xid: u32, mac: Mac) -> Vec<u8> {
    dhcp_msg(DHCP_DISCOVER, xid, mac, None)
}

/// Requests the offered `addr` from `server` (SELECTING state, RFC 2131 4.3.2).
pub fn dhcp_request(xid: u32, mac: Mac, addr: Ip, server: Ip) -> Vec<u8> {
    dhcp_msg(DHCP_REQUEST, xid, mac, Some((addr, server)))
}

/// Renews the lease on `addr` (RENEWING state, RFC 2131 4.3.2): `ciaddr` is filled, the
/// requested-address and server options are absent, and the reply comes unicast.
pub fn dhcp_renew(xid: u32, mac: Mac, addr: Ip) -> Vec<u8> {
    let mut p = dhcp_msg(DHCP_REQUEST, xid, mac, None);
    p[10] = 0;
    p[12..16].copy_from_slice(&addr);
    p
}

/// Parses a server reply to the client `mac` with transaction `xid`. Option overload
/// (option 52) is not followed.
pub fn dhcp_parse(p: &[u8], xid: u32, mac: Mac) -> Result<Lease, Error> {
    if p.len() < 240 {
        return Err(Error::Truncated);
    }
    if p[0] != 2
        || p[1] != 1
        || p[2] != 6
        || be32(p, 4) != xid
        || p[28..34] != mac
        || p[236..240] != DHCP_MAGIC
    {
        return Err(Error::Invalid);
    }
    let mut l = Lease {
        addr: arr(p, 16),
        ..Lease::default()
    };
    let mut i = 240;
    while i < p.len() {
        let code = p[i];
        if code == 0 {
            i += 1;
            continue;
        }
        if code == 255 {
            break;
        }
        if i + 2 > p.len() || i + 2 + p[i + 1] as usize > p.len() {
            return Err(Error::Truncated);
        }
        let v = &p[i + 2..i + 2 + p[i + 1] as usize];
        match (code, v.len()) {
            (53, 1) => l.kind = v[0],
            (54, 4) => l.server = arr(v, 0),
            (1, 4) => l.mask = arr(v, 0),
            // Address lists (RFC 2132 3.5, 3.8): the first entry is kept.
            (3, n) if n > 0 && n % 4 == 0 => l.router = arr(v, 0),
            (6, n) if n > 0 && n % 4 == 0 => l.dns = arr(v, 0),
            (51, 4) => l.secs = be32(v, 0),
            (53 | 54 | 1 | 3 | 6 | 51, _) => return Err(Error::Invalid),
            _ => {}
        }
        i += 2 + v.len();
    }
    match l.kind {
        DHCP_NAK => Ok(l),
        DHCP_OFFER | DHCP_ACK if l.server != [0; 4] => Ok(l),
        _ => Err(Error::Invalid),
    }
}

pub const DNS_PORT: u16 = 53;
/// At most this many A records are returned from one response.
pub const DNS_MAX_ADDRS: usize = 8;
const _: () = assert!(DNS_MAX_ADDRS == crate::sys::DNS_MAX);
const DNS_MAX_JUMPS: usize = 16;
const DNS_MAX_WIRE: usize = 255;

/// A recursive A/IN query for `name` (dotted text, optional trailing dot).
pub fn dns_query(id: u16, name: &[u8]) -> Result<Vec<u8>, Error> {
    let name = name.strip_suffix(b".").unwrap_or(name);
    let mut p = Vec::with_capacity(18 + name.len());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.split(|&c| c == b'.') {
        if label.is_empty()
            || label.len() > 63
            || !label
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'-')
        {
            return Err(Error::Invalid);
        }
        p.push(label.len() as u8);
        p.extend_from_slice(label);
    }
    p.push(0);
    if p.len() - 12 > DNS_MAX_WIRE {
        return Err(Error::TooLong);
    }
    p.extend_from_slice(&[0, 1, 0, 1]);
    Ok(p)
}

/// Decodes the name at `i` into `out` as lower-case length-prefixed labels without the
/// root label, so label boundaries survive, and returns the offset after it. Pointers must point backwards and jump at most `DNS_MAX_JUMPS` times.
fn dns_name(m: &[u8], mut i: usize, out: &mut Vec<u8>) -> Result<usize, Error> {
    out.clear();
    let (mut end, mut jumps, mut wire) = (None, 0, 1);
    loop {
        let &l = m.get(i).ok_or(Error::Truncated)?;
        match l & 0xc0 {
            0xc0 => {
                let &lo = m.get(i + 1).ok_or(Error::Truncated)?;
                let target = ((l & 0x3f) as usize) << 8 | lo as usize;
                jumps += 1;
                if target >= i || jumps > DNS_MAX_JUMPS {
                    return Err(Error::Loop);
                }
                end.get_or_insert(i + 2);
                i = target;
            }
            0 if l == 0 => return Ok(end.unwrap_or(i + 1)),
            0 => {
                let label = m.get(i + 1..i + 1 + l as usize).ok_or(Error::Truncated)?;
                wire += 1 + label.len();
                if wire > DNS_MAX_WIRE {
                    return Err(Error::TooLong);
                }
                out.push(l);
                out.extend(label.iter().map(u8::to_ascii_lowercase));
                i += 1 + label.len();
            }
            _ => return Err(Error::Unsupported),
        }
    }
}

/// The A records owned by `name` in a response to `dns_query(id, name)` (RFC 1035 7.3).
/// Records of other owners, including CNAME targets, are skipped, not followed; at most
/// `DNS_MAX_ADDRS` are returned.
pub fn dns_parse(m: &[u8], id: u16, name: &[u8]) -> Result<Vec<Ip>, Error> {
    if m.len() < 12 {
        return Err(Error::Truncated);
    }
    let flags = be16(m, 2);
    if be16(m, 0) != id || flags & 0x8000 == 0 || be16(m, 4) != 1 {
        return Err(Error::Invalid);
    }
    // The question is matched before TC or RCODE count (RFC 5452 9.1).
    let q = dns_query(id, name)?;
    let want = q[12..q.len() - 5].to_ascii_lowercase();
    let mut buf = Vec::new();
    let mut i = dns_name(m, 12, &mut buf)?;
    if buf != want {
        return Err(Error::Invalid);
    }
    if m.get(i..i + 4) != Some(&[0, 1, 0, 1]) {
        return Err(if m.len() < i + 4 {
            Error::Truncated
        } else {
            Error::Invalid
        });
    }
    i += 4;
    if flags & 0x0200 != 0 {
        return Err(Error::Unsupported);
    }
    match flags & 15 {
        0 => {}
        3 => return Err(Error::NotFound),
        _ => return Err(Error::Invalid),
    }
    let mut addrs = Vec::new();
    for _ in 0..be16(m, 6) {
        i = dns_name(m, i, &mut buf)?;
        if m.len() < i + 10 {
            return Err(Error::Truncated);
        }
        let (kind, class, len) = (be16(m, i), be16(m, i + 2), be16(m, i + 8) as usize);
        let data = m.get(i + 10..i + 10 + len).ok_or(Error::Truncated)?;
        if kind == 1 && class == 1 {
            if len != 4 {
                return Err(Error::Invalid);
            }
            if buf == want && addrs.len() < DNS_MAX_ADDRS {
                addrs.push(arr(data, 0));
            }
        }
        i += 10 + len;
    }
    if addrs.is_empty() {
        return Err(Error::NotFound);
    }
    Ok(addrs)
}

pub const FIN: u8 = 0x01;
pub const SYN: u8 = 0x02;
pub const RST: u8 = 0x04;
pub const PSH: u8 = 0x08;
pub const ACK: u8 = 0x10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcpHdr {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub ack: u32,
    /// FIN, SYN, RST, PSH, ACK; URG is ignored.
    pub flags: u8,
    pub window: u16,
    /// The MSS option; the only option built or kept.
    pub mss: Option<u16>,
}

/// `p` is the whole IPv4 payload; `src` and `dst` are for the pseudo-header.
pub fn tcp_parse(src: Ip, dst: Ip, p: &[u8]) -> Result<(TcpHdr, &[u8]), Error> {
    if p.len() < 20 {
        return Err(Error::Truncated);
    }
    let off = (p[12] >> 4) as usize * 4;
    if off < 20 {
        return Err(Error::Invalid);
    }
    if off > p.len() {
        return Err(Error::Truncated);
    }
    if checksum(&[&pseudo(src, dst, PROTO_TCP, p.len()), p]) != 0 {
        return Err(Error::Checksum);
    }
    let mut mss = None;
    let mut i = 20;
    while i < off {
        match p[i] {
            0 => break,
            1 => i += 1,
            kind => {
                let n = *p.get(i + 1).filter(|_| i + 1 < off).ok_or(Error::Invalid)? as usize;
                if n < 2 || i + n > off || (kind == 2 && n != 4) {
                    return Err(Error::Invalid);
                }
                if kind == 2 {
                    mss = Some(be16(p, i + 2));
                }
                i += n;
            }
        }
    }
    let h = TcpHdr {
        src_port: be16(p, 0),
        dst_port: be16(p, 2),
        seq: be32(p, 4),
        ack: be32(p, 8),
        flags: p[13] & 0x1f,
        window: be16(p, 14),
        mss,
    };
    Ok((h, &p[off..]))
}

pub fn tcp_build(src: Ip, dst: Ip, h: &TcpHdr, payload: &[u8]) -> Vec<u8> {
    let off = if h.mss.is_some() { 24 } else { 20 };
    let mut p = Vec::with_capacity(off + payload.len());
    p.extend_from_slice(&h.src_port.to_be_bytes());
    p.extend_from_slice(&h.dst_port.to_be_bytes());
    p.extend_from_slice(&h.seq.to_be_bytes());
    p.extend_from_slice(&h.ack.to_be_bytes());
    p.extend_from_slice(&[(off as u8 / 4) << 4, h.flags]);
    p.extend_from_slice(&h.window.to_be_bytes());
    p.extend_from_slice(&[0, 0, 0, 0]);
    if let Some(m) = h.mss {
        p.extend_from_slice(&[2, 4]);
        p.extend_from_slice(&m.to_be_bytes());
    }
    p.extend_from_slice(payload);
    let c = checksum(&[&pseudo(src, dst, PROTO_TCP, p.len()), &p]);
    p[16..18].copy_from_slice(&c.to_be_bytes());
    p
}

/// Send and receive buffer bound, each; also the largest advertised window.
pub const TCP_BUF: usize = 8192;
pub const TCP_MSS: u16 = 1460;
pub const RTO_INIT: u64 = 1000;
pub const RTO_MAX: u64 = 16000;
/// Expiries of the retransmit or persist timer without progress before `Error::Timeout`.
pub const MAX_RETRIES: u32 = 6;
/// shortcut: 4 s instead of 2 MSL (RFC 9293 suggests 4 min). `Stack` holds one connection,
/// refuses a new one until this ends and then picks another port; raise it with a
/// connection table.
pub const TIME_WAIT: u64 = 4000;
pub const FIN_WAIT2: u64 = 30000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    SynSent,
    Established,
    FinWait1,
    FinWait2,
    Closing,
    TimeWait,
    CloseWait,
    LastAck,
    Closed,
}

fn seq_lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

/// One active-open TCP connection. Feed received segments to `input`, drain segments
/// to send from `poll` until it returns `None`, and call `poll` again when the clock
/// moves. Out-of-order segments are dropped, unacknowledged data goes back N on timeout.
pub struct Tcp {
    pub state: State,
    /// Why the connection closed, when it did not close cleanly.
    pub error: Option<Error>,
    local: (Ip, u16),
    remote: (Ip, u16),
    iss: u32,
    snd_una: u32,
    snd_nxt: u32,
    /// Highest sequence number sent; go-back-N lowers `snd_nxt` below it.
    snd_max: u32,
    snd_wnd: u16,
    /// Sequence and acknowledgment numbers of the segment `snd_wnd` came from.
    snd_wl1: u32,
    snd_wl2: u32,
    mss: u16,
    rcv_nxt: u32,
    /// Unacknowledged and unsent data, from `snd_una`.
    tx: Vec<u8>,
    rx: Vec<u8>,
    ack_now: bool,
    rto: u64,
    retries: u32,
    /// Retransmit or persist deadline.
    timer: Option<u64>,
    /// FIN-WAIT-2 or TIME-WAIT deadline.
    deadline: u64,
    /// Lets one byte through a zero window after a timer expiry.
    probe: bool,
}

impl Tcp {
    /// `iss` is the initial sequence number; integration draws it from entropy.
    pub fn connect(local: (Ip, u16), remote: (Ip, u16), iss: u32) -> Tcp {
        Tcp {
            state: State::SynSent,
            error: None,
            local,
            remote,
            iss,
            snd_una: iss,
            snd_nxt: iss,
            snd_max: iss,
            snd_wnd: 0,
            snd_wl1: 0,
            snd_wl2: 0,
            mss: TCP_MSS,
            rcv_nxt: 0,
            tx: Vec::new(),
            rx: Vec::new(),
            ack_now: false,
            rto: RTO_INIT,
            retries: 0,
            timer: None,
            deadline: 0,
            probe: false,
        }
    }

    /// Queues up to the free send buffer and returns how much was taken.
    pub fn write(&mut self, data: &[u8]) -> Result<usize, Error> {
        if !matches!(
            self.state,
            State::SynSent | State::Established | State::CloseWait
        ) {
            return Err(Error::State);
        }
        let n = data.len().min(TCP_BUF - self.tx.len());
        self.tx.extend_from_slice(&data[..n]);
        Ok(n)
    }

    pub fn read(&mut self, out: &mut [u8]) -> usize {
        let n = out.len().min(self.rx.len());
        // Window update once the window reopens to a full segment (RFC 9293 receiver SWS
        // avoidance); a sender will not send a full MSS into a smaller window.
        let full = (TCP_MSS as usize).min(TCP_BUF / 2);
        let before = TCP_BUF - self.rx.len();
        if before < full && before + n >= full {
            self.ack_now = true;
        }
        out[..n].copy_from_slice(&self.rx[..n]);
        self.rx.drain(..n);
        n
    }

    /// Sends FIN after the queued data. Before the handshake ends it just closes.
    pub fn close(&mut self) {
        self.state = match self.state {
            State::SynSent => State::Closed,
            State::Established => State::FinWait1,
            State::CloseWait => State::LastAck,
            s => s,
        };
    }

    /// Closes at once; the returned RST, if any, goes to the peer.
    pub fn abort(&mut self) -> Option<Vec<u8>> {
        let rst = match self.state {
            State::SynSent | State::Closed | State::TimeWait => None,
            _ => Some(self.seg(self.snd_nxt, RST | ACK, &[], None)),
        };
        self.state = State::Closed;
        self.timer = None;
        rst
    }

    fn fail(&mut self, e: Error) {
        // TIME-WAIT has already closed cleanly; an RST or a lost lease only ends it early.
        if self.state != State::TimeWait {
            self.error = Some(e);
        }
        self.state = State::Closed;
        self.timer = None;
    }

    fn seg(&self, seq: u32, flags: u8, data: &[u8], mss: Option<u16>) -> Vec<u8> {
        let h = TcpHdr {
            src_port: self.local.1,
            dst_port: self.remote.1,
            seq,
            ack: if flags & ACK != 0 { self.rcv_nxt } else { 0 },
            flags,
            window: (TCP_BUF - self.rx.len()) as u16,
            mss,
        };
        tcp_build(self.local.0, self.remote.0, &h, data)
    }

    /// Takes one received IPv4 payload addressed `src` to `dst`. Errors are about the
    /// segment, which is then ignored; connection failure shows in `state` and `error`.
    pub fn input(&mut self, src: Ip, dst: Ip, seg: &[u8], now: u64) -> Result<(), Error> {
        let (h, data) = tcp_parse(src, dst, seg)?;
        if src != self.remote.0
            || dst != self.local.0
            || h.src_port != self.remote.1
            || h.dst_port != self.local.1
        {
            return Err(Error::Invalid);
        }
        match self.state {
            State::Closed => return Ok(()),
            State::SynSent => {
                let acked = h.flags & ACK != 0 && h.ack == self.iss.wrapping_add(1);
                if h.flags & RST != 0 && acked {
                    self.fail(Error::Reset);
                }
                // Simultaneous open and data on the SYN-ACK are not supported.
                if h.flags & (SYN | RST) == SYN && acked {
                    self.rcv_nxt = h.seq.wrapping_add(1);
                    self.snd_una = h.ack;
                    self.snd_nxt = h.ack;
                    self.snd_max = h.ack;
                    self.snd_wnd = h.window;
                    self.snd_wl1 = h.seq;
                    self.snd_wl2 = h.ack;
                    self.mss = h.mss.unwrap_or(536).clamp(1, TCP_MSS);
                    self.state = State::Established;
                    self.ack_now = true;
                    self.progress(now);
                }
                return Ok(());
            }
            _ => {}
        }
        if h.flags & RST != 0 {
            // RFC 5961 3.2: only an exact match resets; the challenge ACK is omitted.
            if h.seq == self.rcv_nxt {
                self.fail(Error::Reset);
            }
            return Ok(());
        }
        if h.flags & SYN != 0 {
            // A retransmitted SYN-ACK: our ACK was lost.
            self.ack_now = true;
            return Ok(());
        }
        // RFC 9293 3.10.7.4: the part before `rcv_nxt` is a duplicate and is trimmed;
        // a segment starting after it is out of order and dropped (no reassembly). At a
        // zero receive window any new data or FIN is unacceptable too, so the whole
        // segment, its ACK and window included, is dropped and the current ACK goes back.
        let len = data.len() + (h.flags & FIN != 0) as usize;
        let skip = self.rcv_nxt.wrapping_sub(h.seq) as usize;
        if seq_lt(self.rcv_nxt, h.seq)
            || (skip > 0 && skip >= len)
            || (len > skip && self.rx.len() == TCP_BUF)
        {
            self.ack_now |= len > 0;
            return Ok(());
        }
        let data = &data[skip.min(data.len())..];
        if h.flags & ACK == 0 {
            return Ok(());
        }
        // An ACK of data never sent, or older than any window could hold (RFC 5961 5.2),
        // drops the whole segment.
        if seq_lt(self.snd_max, h.ack) || seq_lt(h.ack, self.snd_una.wrapping_sub(u16::MAX as u32))
        {
            self.ack_now = true;
            return Ok(());
        }
        if seq_lt(self.snd_una, h.ack) && !seq_lt(self.snd_max, h.ack) {
            let n = h.ack.wrapping_sub(self.snd_una) as usize;
            let bytes = n.min(self.tx.len());
            self.tx.drain(..bytes);
            self.snd_una = h.ack;
            if seq_lt(self.snd_nxt, h.ack) {
                self.snd_nxt = h.ack;
            }
            self.progress(now);
            if n > bytes {
                // The extra sequence number is our FIN.
                self.state = match self.state {
                    State::FinWait1 => {
                        self.deadline = now.saturating_add(FIN_WAIT2);
                        State::FinWait2
                    }
                    State::Closing => {
                        self.deadline = now.saturating_add(TIME_WAIT);
                        State::TimeWait
                    }
                    State::LastAck => State::Closed,
                    s => s,
                };
            }
        }
        // RFC 9293 3.10.7.4: only a segment no older than the last window's (SND.WL1,
        // SND.WL2) updates it, so a reordered old segment cannot shrink it.
        if h.ack == self.snd_una
            && (seq_lt(self.snd_wl1, h.seq)
                || (self.snd_wl1 == h.seq && !seq_lt(h.ack, self.snd_wl2)))
        {
            self.snd_wnd = h.window;
            self.snd_wl1 = h.seq;
            self.snd_wl2 = h.ack;
            if h.window > 0 && self.snd_max == self.snd_una {
                self.progress(now); // stop the persist timer
            } else if h.window == 0 {
                // RFC 1122 4.2.2.17: an acknowledged probe keeps the connection open;
                // the backoff stays.
                self.retries = 0;
            }
        }
        if !matches!(
            self.state,
            State::Established | State::FinWait1 | State::FinWait2
        ) {
            return Ok(());
        }
        let take = data.len().min(TCP_BUF - self.rx.len());
        if take > 0 {
            self.rx.extend_from_slice(&data[..take]);
            self.rcv_nxt = self.rcv_nxt.wrapping_add(take as u32);
        }
        // RFC 9293 3.10.7.4: the FIN is past the right edge unless one more slot is free.
        self.ack_now |= len > 0;
        if h.flags & FIN != 0 && take == data.len() && self.rx.len() < TCP_BUF {
            self.rcv_nxt = self.rcv_nxt.wrapping_add(1);
            self.ack_now = true;
            self.state = match self.state {
                State::Established => State::CloseWait,
                State::FinWait1 => State::Closing,
                _ => {
                    self.deadline = now.saturating_add(TIME_WAIT);
                    State::TimeWait
                }
            };
        }
        Ok(())
    }

    fn progress(&mut self, now: u64) {
        self.retries = 0;
        self.rto = RTO_INIT;
        self.probe = false;
        self.timer = (self.snd_max != self.snd_una).then_some(now.saturating_add(self.rto));
    }

    fn arm(&mut self, now: u64) {
        self.timer.get_or_insert(now.saturating_add(self.rto));
    }

    fn advance(&mut self, n: usize, now: u64) {
        self.snd_nxt = self.snd_nxt.wrapping_add(n as u32);
        if seq_lt(self.snd_max, self.snd_nxt) {
            self.snd_max = self.snd_nxt;
        }
        self.arm(now);
    }

    /// The next segment to send, or `None`.
    pub fn poll(&mut self, now: u64) -> Option<Vec<u8>> {
        if matches!(self.state, State::FinWait2 | State::TimeWait) && now >= self.deadline {
            // The peer never closed its side in FIN-WAIT-2; TIME-WAIT ends cleanly.
            self.fail(Error::Timeout);
        }
        if self.state == State::Closed {
            return None;
        }
        if self.timer.is_some_and(|t| now >= t) {
            self.retries += 1;
            if self.retries > MAX_RETRIES {
                self.fail(Error::Timeout);
                return None;
            }
            self.rto = (self.rto * 2).min(RTO_MAX);
            self.snd_nxt = self.snd_una;
            self.timer = None;
            self.probe = true;
        }
        if self.state == State::SynSent {
            if self.snd_nxt != self.iss {
                return None;
            }
            self.advance(1, now);
            return Some(self.seg(self.iss, SYN, &[], Some(TCP_MSS)));
        }
        let sent = self.snd_nxt.wrapping_sub(self.snd_una) as usize;
        let wnd = (if self.probe {
            self.snd_wnd.max(1)
        } else {
            self.snd_wnd
        }) as usize;
        if sent < self.tx.len() {
            let n = (self.tx.len() - sent)
                .min(self.mss as usize)
                .min(wnd.saturating_sub(sent));
            self.arm(now); // retransmit, or persist while the window is zero
            if n > 0 {
                let seq = self.snd_nxt;
                self.advance(n, now);
                self.probe = false;
                self.ack_now = false;
                return Some(self.seg(seq, PSH | ACK, &self.tx[sent..sent + n], None));
            }
        }
        if sent == self.tx.len()
            && matches!(
                self.state,
                State::FinWait1 | State::Closing | State::LastAck
            )
        {
            if sent >= wnd {
                // FIN takes a sequence number, so it waits for window like data.
                self.arm(now);
                return self.ack_now.then(|| {
                    self.ack_now = false;
                    self.seg(self.snd_nxt, ACK, &[], None)
                });
            }
            self.probe = false;
            let seq = self.snd_nxt;
            self.advance(1, now);
            self.ack_now = false;
            return Some(self.seg(seq, FIN | ACK, &[], None));
        }
        if self.ack_now {
            self.ack_now = false;
            return Some(self.seg(self.snd_nxt, ACK, &[], None));
        }
        None
    }
}

/// Relays one process's channel pair and the stack's TCP connection (`tcp_connect`, AD13,
/// docs/AD13-TLS.md). The kernel holds the receive end of `up`, which the process sends into,
/// and the send end of `down`, which it receives from.
pub struct Relay {
    pub up: u32,
    pub down: u32,
    /// A message from `up` that TCP has not taken whole, and how much it took.
    out: Vec<u8>,
    sent: usize,
    /// Bytes read from TCP that `down` had no room for yet.
    held: Vec<u8>,
    up_done: bool,
    down_done: bool,
    /// The process closed its receive end.
    reader_gone: bool,
}

impl Relay {
    pub fn new(up: u32, down: u32) -> Relay {
        Relay {
            up,
            down,
            out: Vec::new(),
            sent: 0,
            held: Vec::new(),
            up_done: false,
            down_done: false,
            reader_gone: false,
        }
    }

    /// Moves what can move now, without blocking. The process's close of its send end
    /// becomes FIN after the bytes queued before it. The peer's FIN, or the connection's
    /// failure, closes `down` once its bytes are delivered, so the process reads `E_CLOSED`;
    /// a failure also closes `up`, so its sends fail. A process that closed its receive end
    /// gets nothing more. True once both directions are done, and then the caller drops the
    /// relay; the connection still sends what is queued and its FIN. Also true once the process
    /// has closed both of its ends (`orphaned`): the caller then aborts the connection.
    pub fn pump(&mut self, chans: &mut Chans, tcp: &mut Tcp) -> bool {
        while !self.up_done {
            if self.sent == self.out.len() {
                match chans.peek(self.up) {
                    Ok(Some(_)) => {
                        self.out = chans.pop(self.up);
                        self.sent = 0;
                        continue;
                    }
                    Ok(None) => break,
                    Err(_) => tcp.close(),
                }
            } else {
                match tcp.write(&self.out[self.sent..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        self.sent += n;
                        continue;
                    }
                    Err(_) => {}
                }
            }
            // The process closed its end, or the connection can send no more.
            chans.close(self.up, false);
            self.up_done = true;
        }
        while !self.down_done {
            if self.held.is_empty() {
                let mut buf = [0; MSG_MAX];
                let n = tcp.read(&mut buf);
                if n == 0 {
                    if !matches!(
                        tcp.state,
                        State::SynSent | State::Established | State::FinWait1 | State::FinWait2
                    ) {
                        chans.close(self.down, true);
                        self.down_done = true;
                    }
                    break;
                }
                self.held = buf[..n].to_vec();
            }
            let n = self.held.len();
            match chans.reserve(self.down, n) {
                Ok(true) => chans.commit(self.down, n, core::mem::take(&mut self.held)),
                // Full, or the kernel's byte bound: the process reads first.
                Ok(false) | Err(E_LIMIT) => break,
                Err(_) => {
                    self.held.clear();
                    self.reader_gone = true;
                }
            }
        }
        if self.up_done && self.reader_gone {
            self.end(chans);
        }
        self.up_done && self.down_done
    }

    /// Whether the process closed both of its ends while the connection could still carry
    /// data: the caller aborts the connection instead of letting it finish.
    pub fn orphaned(&self) -> bool {
        self.reader_gone
    }

    /// Closes the kernel's ends not yet closed, once: a closed and reaped channel's index may
    /// already belong to another channel.
    pub fn end(&mut self, chans: &mut Chans) {
        if !self.up_done {
            chans.close(self.up, false);
            self.up_done = true;
        }
        if !self.down_done {
            chans.close(self.down, true);
            self.down_done = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const MAC_A: Mac = [0x52, 0x54, 0, 0x13, 0, 1];
    const MAC_B: Mac = [0x52, 0x55, 10, 0, 2, 2];
    const L: (Ip, u16) = ([10, 0, 2, 15], 40000);
    const R: (Ip, u16) = ([10, 0, 2, 2], 80);

    #[test]
    fn checksum_rfc1071() {
        let b = [0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7];
        assert_eq!(checksum(&[&b]), !0xddf2);
        assert_eq!(checksum(&[&b[..3], &b[3..]]), !0xddf2);
        assert_eq!(checksum(&[&[0xff]]), !0xff00);
    }

    #[test]
    fn ethernet() {
        let f = eth_build(MAC_B, MAC_A, ETH_ARP, &[1, 2, 3]).unwrap();
        assert_eq!(f.len(), 60);
        let e = eth_parse(&f).unwrap();
        assert_eq!(
            (e.dst, e.src, e.ethertype, &e.payload[..3]),
            (MAC_B, MAC_A, ETH_ARP, &[1, 2, 3][..])
        );
        assert!(matches!(eth_parse(&f[..13]), Err(Error::Truncated)));
        assert!(matches!(eth_parse(&[0; 1515]), Err(Error::TooLong)));
        assert!(matches!(eth_parse(&[0; 60]), Err(Error::Unsupported)));
        assert_eq!(
            eth_build(MAC_B, MAC_A, ETH_IPV4, &[0; 1501]),
            Err(Error::TooLong)
        );
    }

    #[test]
    fn arp() {
        let a = Arp {
            op: ARP_REQUEST,
            sha: MAC_A,
            spa: L.0,
            tha: [0; 6],
            tpa: R.0,
        };
        let p = arp_build(&a);
        assert_eq!(arp_parse(&p), Ok(a));
        assert_eq!(arp_parse(&p[..27]), Err(Error::Truncated));
        let mut q = p.clone();
        q[4] = 8;
        assert_eq!(arp_parse(&q), Err(Error::Unsupported));
        q = p;
        q[7] = 3;
        assert_eq!(arp_parse(&q), Err(Error::Invalid));
    }

    #[test]
    fn ipv4() {
        let p = ipv4_build(L.0, R.0, PROTO_UDP, 7, b"data").unwrap();
        let i = ipv4_parse(&p).unwrap();
        assert_eq!(
            (i.src, i.dst, i.proto, i.ttl, i.payload),
            (L.0, R.0, PROTO_UDP, 64, &b"data"[..])
        );
        // Ethernet padding after the total length is trimmed.
        let mut padded = p.clone();
        padded.extend_from_slice(&[0; 10]);
        assert_eq!(ipv4_parse(&padded).unwrap().payload, b"data");
        assert!(matches!(ipv4_parse(&p[..19]), Err(Error::Truncated)));
        assert!(matches!(ipv4_parse(&p[..23]), Err(Error::Truncated)));
        let mut bad = p.clone();
        bad[8] = 1;
        assert!(matches!(ipv4_parse(&bad), Err(Error::Checksum)));
        let fix = |mut q: Vec<u8>| {
            let ihl = (q[0] & 15) as usize * 4;
            q[10..12].fill(0);
            let c = checksum(&[&q[..ihl]]);
            q[10..12].copy_from_slice(&c.to_be_bytes());
            q
        };
        let mut frag = p.clone();
        frag[6] = 0x20; // more fragments
        assert!(matches!(ipv4_parse(&fix(frag)), Err(Error::Unsupported)));
        let mut short = p.clone();
        short[0] = 0x44;
        assert!(matches!(ipv4_parse(&fix(short)), Err(Error::Invalid)));
        // A header with one option word.
        let mut opt = p[..20].to_vec();
        opt[0] = 0x46;
        opt[3] += 4;
        opt.extend_from_slice(&[1, 1, 1, 0]);
        opt.extend_from_slice(b"data");
        assert_eq!(ipv4_parse(&fix(opt)).unwrap().payload, b"data");
        assert_eq!(ipv4_build(L.0, R.0, 1, 0, &[0; 1481]), Err(Error::TooLong));
    }

    #[test]
    fn icmp_echo() {
        let p = echo_build(&Echo {
            reply: false,
            id: 9,
            seq: 3,
            data: b"ping",
        });
        let e = echo_parse(&p).unwrap();
        assert_eq!((e.reply, e.id, e.seq, e.data), (false, 9, 3, &b"ping"[..]));
        let r = echo_build(&Echo { reply: true, ..e });
        assert!(echo_parse(&r).unwrap().reply);
        assert!(matches!(echo_parse(&p[..7]), Err(Error::Truncated)));
        let mut bad = p.clone();
        bad[9] ^= 1;
        assert!(matches!(echo_parse(&bad), Err(Error::Checksum)));
    }

    #[test]
    fn udp() {
        let p = udp_build(L.0, R.0, 1000, 53, b"q").unwrap();
        let u = udp_parse(L.0, R.0, &p).unwrap();
        assert_eq!((u.src_port, u.dst_port, u.payload), (1000, 53, &b"q"[..]));
        assert!(matches!(
            udp_parse(R.0, L.0, &p[..8]),
            Err(Error::Truncated)
        ));
        assert!(matches!(
            udp_parse(L.0, [10, 0, 2, 3], &p),
            Err(Error::Checksum)
        ));
        let mut none = p.clone();
        none[6..8].fill(0);
        none[8] = b'x';
        assert_eq!(udp_parse(L.0, R.0, &none).unwrap().payload, b"x");
        let mut short = p;
        short[5] = 7;
        assert!(matches!(udp_parse(L.0, R.0, &short), Err(Error::Invalid)));
        assert_eq!(udp_build(L.0, R.0, 1, 2, &[0; 1473]), Err(Error::TooLong));
    }

    fn dhcp_reply(kind: u8, opts: &[u8]) -> Vec<u8> {
        let mut p = dhcp_discover(0x1234, MAC_A);
        p[0] = 2;
        p[16..20].copy_from_slice(&L.0);
        p.truncate(240);
        p.extend_from_slice(&[53, 1, kind]);
        p.extend_from_slice(opts);
        p
    }

    #[test]
    fn dhcp() {
        let d = dhcp_discover(0x1234, MAC_A);
        assert_eq!(
            (d[0], &d[4..8], &d[28..34], &d[236..243]),
            (
                1,
                &[0, 0, 0x12, 0x34][..],
                &MAC_A[..],
                &[99, 130, 83, 99, 53, 1, 1][..]
            )
        );
        let r = dhcp_request(0x1234, MAC_A, L.0, R.0);
        assert_eq!(
            &r[240..255],
            &[53, 1, 3, 50, 4, 10, 0, 2, 15, 54, 4, 10, 0, 2, 2]
        );
        let opts = [
            0, 54, 4, 10, 0, 2, 2, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 2, 2, 6, 4, 10, 0, 2, 3,
            51, 4, 0, 1, 81, 128, 255,
        ];
        let l = dhcp_parse(&dhcp_reply(DHCP_OFFER, &opts), 0x1234, MAC_A).unwrap();
        let want = Lease {
            kind: DHCP_OFFER,
            addr: L.0,
            server: R.0,
            mask: [255, 255, 255, 0],
            router: R.0,
            dns: [10, 0, 2, 3],
            secs: 86400,
        };
        assert_eq!(l, want);
        // No end option: the walk stops at the end of the packet.
        assert_eq!(
            dhcp_parse(&dhcp_reply(DHCP_ACK, &opts[..25]), 0x1234, MAC_A)
                .unwrap()
                .dns,
            [10, 0, 2, 3]
        );
        assert_eq!(
            dhcp_parse(&dhcp_reply(DHCP_NAK, &[]), 0x1234, MAC_A)
                .unwrap()
                .kind,
            DHCP_NAK
        );
        let ok = dhcp_reply(DHCP_OFFER, &opts);
        assert_eq!(dhcp_parse(&ok, 0x1235, MAC_A), Err(Error::Invalid));
        assert_eq!(dhcp_parse(&ok, 0x1234, MAC_B), Err(Error::Invalid));
        assert_eq!(dhcp_parse(&ok[..239], 0x1234, MAC_A), Err(Error::Truncated));
        assert_eq!(
            dhcp_parse(&dhcp_reply(DHCP_OFFER, &[54, 4, 10, 0]), 0x1234, MAC_A),
            Err(Error::Truncated)
        );
        assert_eq!(
            dhcp_parse(&dhcp_reply(DHCP_OFFER, &[54]), 0x1234, MAC_A),
            Err(Error::Truncated)
        );
        assert_eq!(
            dhcp_parse(&dhcp_reply(DHCP_OFFER, &[255]), 0x1234, MAC_A),
            Err(Error::Invalid)
        );
        assert_eq!(
            dhcp_parse(&dhcp_reply(DHCP_OFFER, &[54, 2, 1, 2]), 0x1234, MAC_A),
            Err(Error::Invalid)
        );
        // Fixed four-byte addresses, and address lists of whole entries.
        for bad in [
            &[54, 5, 10, 0, 2, 2, 9][..],
            &[1, 8, 255, 255, 255, 0, 255, 255, 255, 0],
            &[3, 0],
            &[6, 6, 1, 2, 3, 4, 5, 6],
            &[6, 3, 1, 2, 3],
        ] {
            let mut o = vec![54, 4, 10, 0, 2, 2];
            if bad[0] == 54 {
                o.clear();
            }
            o.extend_from_slice(bad);
            assert_eq!(
                dhcp_parse(&dhcp_reply(DHCP_OFFER, &o), 0x1234, MAC_A),
                Err(Error::Invalid),
                "{bad:?}"
            );
        }
        let lists = [
            54, 4, 10, 0, 2, 2, 3, 8, 10, 0, 2, 1, 10, 0, 2, 9, 6, 4, 10, 0, 2, 3,
        ];
        let l = dhcp_parse(&dhcp_reply(DHCP_OFFER, &lists), 0x1234, MAC_A).unwrap();
        assert_eq!((l.router, l.dns), ([10, 0, 2, 1], [10, 0, 2, 3]));
        assert_eq!(
            dhcp_parse(&dhcp_reply(DHCP_REQUEST, &opts), 0x1234, MAC_A),
            Err(Error::Invalid)
        );
    }

    /// A response to `dns_query(7, "example.com")` with the answer records `rrs`.
    fn dns_reply(flags: u16, an: u16, rrs: &[u8]) -> Vec<u8> {
        let mut m = dns_query(7, b"example.com").unwrap();
        m[2..4].copy_from_slice(&flags.to_be_bytes());
        m[6..8].copy_from_slice(&an.to_be_bytes());
        m.extend_from_slice(rrs);
        m
    }

    const A_RR: [u8; 16] = [0xc0, 12, 0, 1, 0, 1, 0, 0, 1, 0, 0, 4, 93, 184, 216, 34];

    #[test]
    fn dns_query_encoding() {
        let q = dns_query(7, b"Example.com.").unwrap();
        assert_eq!(&q[..12], &[0, 7, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&q[12..], b"\x07Example\x03com\x00\x00\x01\x00\x01");
        assert_eq!(dns_query(1, b""), Err(Error::Invalid));
        assert_eq!(dns_query(1, b"a..b"), Err(Error::Invalid));
        assert_eq!(dns_query(1, b"a_b.c"), Err(Error::Invalid));
        assert_eq!(dns_query(1, &[b'a'; 64]), Err(Error::Invalid));
        let mut long = Vec::new();
        for _ in 0..5 {
            long.extend_from_slice(&[b'a'; 63]);
            long.push(b'.');
        }
        long.pop();
        assert_eq!(dns_query(1, &long), Err(Error::TooLong));
    }

    #[test]
    fn dns_answers() {
        let ok = dns_reply(0x8180, 1, &A_RR);
        assert_eq!(
            dns_parse(&ok, 7, b"EXAMPLE.com"),
            Ok(vec![[93, 184, 216, 34]])
        );
        // CNAME skipped, then an A record named through a two-step pointer chain.
        let mut rrs = vec![0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 1, 0, 4, 1, b'w', 0xc0, 12];
        let chain = 29 + rrs.len() - 2; // the pointer inside the CNAME data
        rrs.extend_from_slice(&[0xc0, chain as u8]);
        rrs.extend_from_slice(&A_RR[2..]);
        assert_eq!(
            dns_parse(&dns_reply(0x8180, 2, &rrs), 7, b"example.com"),
            Ok(vec![[93, 184, 216, 34]])
        );
        let many: Vec<u8> = (0..12).flat_map(|_| A_RR).collect();
        assert_eq!(
            dns_parse(&dns_reply(0x8180, 12, &many), 7, b"example.com")
                .unwrap()
                .len(),
            DNS_MAX_ADDRS
        );
    }

    #[test]
    fn dns_question_checked_before_rcode() {
        let parse = |m: &[u8]| dns_parse(m, 7, b"example.com");
        let nx = |q: &[u8]| {
            let mut m = dns_reply(0x8183, 0, &[]);
            m.truncate(12);
            m.extend_from_slice(q);
            m
        };
        // Same id, other name: a literal, a compressed and a looping question.
        let mut org = dns_query(7, b"example.org").unwrap();
        org[2..4].copy_from_slice(&0x8183u16.to_be_bytes());
        assert_eq!(parse(&org), Err(Error::Invalid));
        assert_eq!(parse(&nx(&[0xc0, 0, 0, 1, 0, 1])), Err(Error::Invalid));
        assert_eq!(parse(&nx(&[0xc0, 12, 0, 1, 0, 1])), Err(Error::Loop));
        // Right name, wrong type or class, or cut short.
        let q = &dns_query(7, b"example.com").unwrap()[12..];
        let mut aaaa = q.to_vec();
        aaaa[14] = 28;
        assert_eq!(parse(&nx(&aaaa)), Err(Error::Invalid));
        let mut chaos = q.to_vec();
        chaos[16] = 3;
        assert_eq!(parse(&nx(&chaos)), Err(Error::Invalid));
        assert_eq!(parse(&nx(&q[..15])), Err(Error::Truncated));
        assert_eq!(parse(&nx(&q[..5])), Err(Error::Truncated));
        // The same checks apply to truncated (TC) and failed responses.
        org[2..4].copy_from_slice(&0x8380u16.to_be_bytes());
        assert_eq!(parse(&org), Err(Error::Invalid));
        // Controls: the matching question gives NXDOMAIN, TC and SERVFAIL their meaning.
        assert_eq!(parse(&nx(q)), Err(Error::NotFound));
        assert_eq!(parse(&dns_reply(0x8380, 0, &[])), Err(Error::Unsupported));
        assert_eq!(parse(&dns_reply(0x8182, 0, &[])), Err(Error::Invalid));
    }

    #[test]
    fn dns_owner_and_label_boundaries() {
        let parse = |m: &[u8]| dns_parse(m, 7, b"example.com");
        // The only answer belongs to another name.
        let other = &dns_query(7, b"unrelated.org").unwrap()[12..];
        let mut rr = other.to_vec();
        rr.extend_from_slice(&[0, 0, 0, 60, 0, 4, 6, 6, 6, 6]);
        assert_eq!(parse(&dns_reply(0x8180, 1, &rr)), Err(Error::NotFound));
        // Mixed: only the owner's address is kept, matched case-insensitively per label.
        let mut mixed = rr.clone();
        mixed.extend_from_slice(b"\x07ExAmPlE\x03COM\x00");
        mixed.extend_from_slice(&A_RR[2..]);
        assert_eq!(
            parse(&dns_reply(0x8180, 2, &mixed)),
            Ok(vec![[93, 184, 216, 34]])
        );
        // One 11-byte label "example.com" is not the two labels example and com.
        let mut one = dns_reply(0x8183, 0, &[]);
        one.truncate(12);
        one.extend_from_slice(b"\x0bexample.com\x00\x00\x01\x00\x01");
        assert_eq!(parse(&one), Err(Error::Invalid));
        let mut ans = dns_reply(0x8180, 1, &[]);
        ans.extend_from_slice(b"\x0bexample.com\x00");
        ans.extend_from_slice(&A_RR[2..]);
        assert_eq!(parse(&ans), Err(Error::NotFound));
        // A suffix or prefix of the name is another name too.
        let mut com = b"\x03com\x00".to_vec();
        com.extend_from_slice(&A_RR[2..]);
        assert_eq!(parse(&dns_reply(0x8180, 1, &com)), Err(Error::NotFound));
        assert_eq!(
            dns_parse(&dns_reply(0x8180, 1, &A_RR), 7, b"example"),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn dns_malformed() {
        let parse = |m: &[u8]| dns_parse(m, 7, b"example.com");
        assert_eq!(
            parse(&dns_reply(0x8180, 1, &A_RR[..15])),
            Err(Error::Truncated)
        );
        assert_eq!(
            parse(&dns_reply(0x8180, 1, &A_RR[..11])),
            Err(Error::Truncated)
        );
        assert_eq!(parse(&dns_reply(0x8180, 2, &A_RR)), Err(Error::Truncated));
        assert_eq!(
            parse(&dns_reply(0x8180, 1, &A_RR)[..20]),
            Err(Error::Truncated)
        );
        assert_eq!(parse(&dns_reply(0x8183, 0, &[])), Err(Error::NotFound));
        assert_eq!(parse(&dns_reply(0x8180, 0, &[])), Err(Error::NotFound));
        assert_eq!(parse(&dns_reply(0x8182, 0, &[])), Err(Error::Invalid));
        assert_eq!(parse(&dns_reply(0x8380, 1, &A_RR)), Err(Error::Unsupported));
        assert_eq!(parse(&dns_reply(0x0100, 1, &A_RR)), Err(Error::Invalid));
        assert_eq!(
            dns_parse(&dns_reply(0x8180, 1, &A_RR), 8, b"example.com"),
            Err(Error::Invalid)
        );
        assert_eq!(
            dns_parse(&dns_reply(0x8180, 1, &A_RR), 7, b"example.org"),
            Err(Error::Invalid)
        );
        let mut bad_len = A_RR;
        bad_len[11] = 3;
        assert_eq!(
            parse(&dns_reply(0x8180, 1, &bad_len[..15])),
            Err(Error::Invalid)
        );
        // A pointer to itself, a forward pointer and a backward loop through a label.
        let at = 29;
        let mut rr = A_RR;
        rr[1] = at as u8;
        assert_eq!(parse(&dns_reply(0x8180, 1, &rr)), Err(Error::Loop));
        rr[1] = at as u8 + 4;
        assert_eq!(parse(&dns_reply(0x8180, 1, &rr)), Err(Error::Loop));
        let mut looped = vec![1, b'x', 0xc0, at as u8];
        looped.extend_from_slice(&A_RR);
        looped[4..6].copy_from_slice(&[0xc0, at as u8 + 2]);
        assert_eq!(parse(&dns_reply(0x8180, 1, &looped)), Err(Error::Loop));
        // Extended label types are refused.
        let mut ext = A_RR;
        ext[0] = 0x41;
        assert_eq!(parse(&dns_reply(0x8180, 1, &ext)), Err(Error::Unsupported));
        // Four 60-byte labels and a pointer to example.com make a 257-byte name.
        let mut big = vec![];
        for _ in 0..4 {
            big.push(60);
            big.extend_from_slice(&[b'a'; 60]);
        }
        big.extend_from_slice(&A_RR);
        assert_eq!(parse(&dns_reply(0x8180, 1, &big)), Err(Error::TooLong));
    }

    #[test]
    fn tcp_codec() {
        let h = TcpHdr {
            src_port: 1,
            dst_port: 2,
            seq: 3,
            ack: 4,
            flags: SYN | ACK,
            window: 5,
            mss: Some(1460),
        };
        let p = tcp_build(L.0, R.0, &h, b"x");
        assert_eq!(tcp_parse(L.0, R.0, &p), Ok((h, &b"x"[..])));
        assert_eq!(tcp_parse(R.0, L.0, &p), Ok((h, &b"x"[..])));
        assert_eq!(tcp_parse([1, 2, 3, 4], L.0, &p), Err(Error::Checksum));
        assert_eq!(tcp_parse(L.0, R.0, &p[..19]), Err(Error::Truncated));
        let reparse = |mut q: Vec<u8>| {
            q[16..18].fill(0);
            let c = checksum(&[&pseudo(L.0, R.0, PROTO_TCP, q.len()), &q]);
            q[16..18].copy_from_slice(&c.to_be_bytes());
            tcp_parse(L.0, R.0, &q).map(|(h, d)| (h, d.len()))
        };
        let mut q = p.clone();
        q[12] = 0x40;
        assert_eq!(reparse(q), Err(Error::Invalid));
        q = p.clone();
        q[12] = 0xf0;
        assert_eq!(reparse(q), Err(Error::Truncated));
        q = p.clone();
        q[21] = 1;
        assert_eq!(reparse(q), Err(Error::Invalid));
        q = p.clone();
        q[21] = 8;
        assert_eq!(reparse(q), Err(Error::Invalid));
        q = p.clone();
        q[20..24].copy_from_slice(&[1, 1, 3, 2]); // NOPs, then an unknown option ending at the header
        assert_eq!(reparse(q).unwrap().0.mss, None);
        q = p;
        q[20..24].copy_from_slice(&[1, 1, 1, 9]); // a kind with no length byte left
        assert_eq!(reparse(q), Err(Error::Invalid));
    }

    fn peer(seq: u32, ack: u32, flags: u8, window: u16, data: &[u8]) -> Vec<u8> {
        let h = TcpHdr {
            src_port: R.1,
            dst_port: L.1,
            seq,
            ack,
            flags,
            window,
            mss: None,
        };
        tcp_build(R.0, L.0, &h, data)
    }

    fn send(t: &mut Tcp, seg: Vec<u8>, now: u64) {
        t.input(R.0, L.0, &seg, now).unwrap();
    }

    fn out(t: &mut Tcp, now: u64) -> Option<(TcpHdr, Vec<u8>)> {
        let s = t.poll(now)?;
        let (h, d) = tcp_parse(L.0, R.0, &s).unwrap();
        Some((h, d.to_vec()))
    }

    /// Handshake with iss 1000 against a peer with iss 5000 and a 4096-byte window.
    fn open() -> Tcp {
        open_at(1000, 5000)
    }

    fn open_at(iss: u32, peer_iss: u32) -> Tcp {
        let mut t = Tcp::connect(L, R, iss);
        let (h, _) = out(&mut t, 0).unwrap();
        assert_eq!((h.flags, h.seq, h.mss), (SYN, iss, Some(TCP_MSS)));
        assert!(out(&mut t, 0).is_none());
        send(
            &mut t,
            peer(peer_iss, iss.wrapping_add(1), SYN | ACK, 4096, &[]),
            10,
        );
        assert_eq!(t.state, State::Established);
        let (h, _) = out(&mut t, 10).unwrap();
        let want = (ACK, iss.wrapping_add(1), peer_iss.wrapping_add(1));
        assert_eq!((h.flags, h.seq, h.ack), want);
        assert!(out(&mut t, 10).is_none());
        t
    }

    #[test]
    fn tcp_ack_of_unsent_data_drops_segment() {
        for (iss, peer_iss) in [(1000u32, 5000u32), (u32::MAX - 1, u32::MAX)] {
            let (una, rcv) = (iss.wrapping_add(1), peer_iss.wrapping_add(1));
            let mut t = open_at(iss, peer_iss);
            // ACK beyond anything sent: payload and FIN are discarded, the current ACK goes back.
            send(
                &mut t,
                peer(rcv, una.wrapping_add(8000), FIN | ACK, 4096, b"injected"),
                20,
            );
            assert_eq!((t.state, t.read(&mut [0; 16])), (State::Established, 0));
            let (h, _) = out(&mut t, 20).unwrap();
            assert_eq!((h.flags, h.seq, h.ack), (ACK, una, rcv));
            t.write(b"abcd").unwrap();
            out(&mut t, 20).unwrap();
            send(&mut t, peer(rcv, una.wrapping_add(5), ACK, 4096, b"x"), 30);
            assert_eq!(t.read(&mut [0; 16]), 0);
            assert_eq!(out(&mut t, 30).unwrap().0.ack, rcv);
            // Far older than any window: dropped too.
            send(
                &mut t,
                peer(rcv, una.wrapping_sub(70_000), ACK, 4096, b"x"),
                30,
            );
            assert_eq!(t.read(&mut [0; 16]), 0);
            out(&mut t, 30).unwrap();
            // An old duplicate ACK is ignored but its data is taken.
            send(&mut t, peer(rcv, una.wrapping_sub(1), ACK, 4096, b"x"), 40);
            assert_eq!(t.read(&mut [0; 16]), 1);
            // The exact ACK of everything sent is accepted with its data and FIN.
            let rcv = rcv.wrapping_add(1);
            send(
                &mut t,
                peer(rcv, una.wrapping_add(4), FIN | ACK, 4096, b"ok"),
                50,
            );
            assert_eq!((t.state, t.read(&mut [0; 16])), (State::CloseWait, 2));
            let (h, _) = out(&mut t, 50).unwrap();
            assert_eq!((h.seq, h.ack), (una.wrapping_add(4), rcv.wrapping_add(3)));
            assert!(out(&mut t, 50 + RTO_INIT).is_none());
        }
    }

    #[test]
    fn tcp_overlapping_retransmission() {
        for peer_iss in [5000u32, u32::MAX - 2] {
            let s = peer_iss.wrapping_add(1);
            let at = |k: u32| s.wrapping_add(k);
            let mut t = open_at(1000, peer_iss);
            let mut buf = [0; 16];
            send(&mut t, peer(at(0), 1001, ACK, 4096, b"abc"), 20);
            // The ACK was lost; the peer repackages: only "def" is new.
            send(&mut t, peer(at(0), 1001, ACK, 4096, b"abcdef"), 30);
            assert_eq!(t.read(&mut buf), 6);
            assert_eq!(&buf[..6], b"abcdef");
            assert_eq!(out(&mut t, 30).unwrap().0.ack, at(6));
            // A full duplicate delivers nothing and is re-ACKed.
            send(&mut t, peer(at(2), 1001, ACK, 4096, b"cdef"), 40);
            assert_eq!(t.read(&mut buf), 0);
            assert_eq!(out(&mut t, 40).unwrap().0.ack, at(6));
            // Overlap with FIN: "g" and the FIN are new.
            send(&mut t, peer(at(3), 1001, FIN | ACK, 4096, b"defg"), 50);
            assert_eq!(t.read(&mut buf), 1);
            assert_eq!((buf[0], t.state), (b'g', State::CloseWait));
            assert_eq!(out(&mut t, 50).unwrap().0.ack, at(8));
            // A duplicate FIN changes nothing.
            send(&mut t, peer(at(7), 1001, FIN | ACK, 4096, &[]), 60);
            assert_eq!(
                (t.state, out(&mut t, 60).unwrap().0.ack),
                (State::CloseWait, at(8))
            );
        }
        // At the window edge only what fits is taken, and the FIN behind it waits.
        let mut t = open();
        let mut seq = 5001;
        for _ in 0..7 {
            send(&mut t, peer(seq, 1001, ACK, 4096, &[1; 1024]), 20);
            seq += 1024;
        }
        send(&mut t, peer(seq, 1001, ACK, 4096, &[2; 1022]), 20);
        seq += 1022;
        send(
            &mut t,
            peer(seq - 1, 1001, FIN | ACK, 4096, &[2, 3, 3, 3, 3]),
            30,
        );
        assert_eq!(t.state, State::Established);
        let (h, _) = out(&mut t, 30).unwrap();
        assert_eq!((h.ack, h.window), (seq + 2, 0));
    }

    #[test]
    fn tcp_fin_needs_receive_window() {
        let mut t = open();
        let mut seq = 5001;
        for _ in 0..TCP_BUF / 1024 {
            send(&mut t, peer(seq, 1001, ACK, 4096, &[1; 1024]), 20);
            seq += 1024;
        }
        out(&mut t, 20).unwrap();
        // FIN only, zero window: refused and answered with the current ACK.
        send(&mut t, peer(seq, 1001, FIN | ACK, 4096, &[]), 30);
        let (h, _) = out(&mut t, 30).unwrap();
        assert_eq!((t.state, h.ack, h.window), (State::Established, seq, 0));
        // A RST at the next expected sequence number still counts at zero window.
        let mut r = open();
        for k in 0..TCP_BUF as u32 / 1024 {
            send(
                &mut r,
                peer(5001 + k * 1024, 1001, ACK, 4096, &[1; 1024]),
                20,
            );
        }
        send(&mut r, peer(seq, 0, RST, 0, &[]), 30);
        assert_eq!(r.error, Some(Error::Reset));
        t.read(&mut [0; 1]);
        send(&mut t, peer(seq, 1001, FIN | ACK, 4096, &[]), 40);
        assert_eq!(
            (t.state, out(&mut t, 40).unwrap().0.ack),
            (State::CloseWait, seq + 1)
        );
        // Overlap whose new byte fills the last slot: the byte is taken, the FIN is not.
        let mut t = open();
        let mut seq = 5001;
        for _ in 0..7 {
            send(&mut t, peer(seq, 1001, ACK, 4096, &[1; 1024]), 20);
            seq += 1024;
        }
        send(&mut t, peer(seq, 1001, ACK, 4096, &[1; 1023]), 20);
        seq += 1023;
        send(&mut t, peer(seq - 1, 1001, FIN | ACK, 4096, &[1, 2]), 30);
        let (h, _) = out(&mut t, 30).unwrap();
        assert_eq!((t.state, h.ack, h.window), (State::Established, seq + 1, 0));
    }

    /// Fills the receive buffer of a connection opened with peer ISS `peer_iss`; returns
    /// the next expected sequence number.
    fn fill(t: &mut Tcp, peer_iss: u32) -> u32 {
        let mut seq = peer_iss.wrapping_add(1);
        for _ in 0..TCP_BUF / 1024 {
            send(t, peer(seq, 1001, ACK, 4096, &[1; 1024]), 20);
            seq = seq.wrapping_add(1024);
        }
        assert_eq!(out(t, 20).unwrap().0.window, 0);
        seq
    }

    #[test]
    fn tcp_zero_window_probe_leaves_send_state() {
        for peer_iss in [5000u32, u32::MAX - 100] {
            // A probe that ACKs our FIN must not move FIN-WAIT-1.
            for (flags, data) in [
                (ACK, &b"x"[..]),
                (FIN | ACK, &[][..]),
                (FIN | ACK, &b"x"[..]),
            ] {
                let mut t = open_at(1000, peer_iss);
                let next = fill(&mut t, peer_iss);
                t.close();
                assert_eq!(out(&mut t, 30).unwrap().0.flags, FIN | ACK);
                send(&mut t, peer(next, 1002, flags, 4096, data), 40);
                let (h, _) = out(&mut t, 40).unwrap();
                assert_eq!((t.state, h.ack, h.window), (State::FinWait1, next, 0));
                // A pure ACK at the zero window is still acceptable.
                send(&mut t, peer(next, 1002, ACK, 4096, &[]), 50);
                assert_eq!(t.state, State::FinWait2);
            }
        }
        // A probe must not free unacknowledged data or change the send window.
        for flags in [ACK, FIN | ACK] {
            let mut t = open();
            let next = fill(&mut t, 5000);
            t.write(b"y").unwrap();
            assert_eq!(out(&mut t, 30).unwrap().1, b"y");
            send(&mut t, peer(next, 1002, flags, 0, b"x"), 40);
            assert_eq!(out(&mut t, 40).unwrap().0.ack, next);
            assert_eq!(t.write(&[2; TCP_BUF]), Ok(TCP_BUF - 1));
            // The byte is still retransmitted on timeout.
            let (h, d) = out(&mut t, 30 + RTO_INIT).unwrap();
            assert_eq!((h.seq, &d[..1]), (1001, &b"y"[..]));
        }
    }

    #[test]
    fn tcp_fin_waits_for_window() {
        let mut t = open();
        send(&mut t, peer(5001, 1001, ACK, 0, &[]), 20);
        t.close();
        assert!(out(&mut t, 20).is_none());
        // The persist timer lets the FIN through as a probe.
        let (h, _) = out(&mut t, 20 + RTO_INIT).unwrap();
        assert_eq!((h.flags, h.seq), (FIN | ACK, 1001));
        let mut t = open();
        send(&mut t, peer(5001, 1001, ACK, 0, &[]), 20);
        t.close();
        assert!(out(&mut t, 20).is_none());
        // A window update sends it at once and stops the persist timer.
        send(&mut t, peer(5001, 1001, ACK, 10, &[]), 30);
        assert_eq!(out(&mut t, 30).unwrap().0.flags, FIN | ACK);
        send(&mut t, peer(5001, 1002, ACK, 10, &[]), 40);
        assert_eq!(t.state, State::FinWait2);
    }

    #[test]
    fn tcp_data_and_active_close() {
        let mut t = open();
        assert_eq!(t.write(&[7; 1000]), Ok(1000));
        // Peer MSS defaults to 536.
        let (a, d) = out(&mut t, 20).unwrap();
        assert_eq!((a.seq, d.len(), a.flags), (1001, 536, PSH | ACK));
        let (b, d) = out(&mut t, 20).unwrap();
        assert_eq!((b.seq, d.len()), (1537, 464));
        assert!(out(&mut t, 20).is_none());
        send(&mut t, peer(5001, 2001, ACK | PSH, 4096, b"hello"), 30);
        let mut buf = [0; 16];
        assert_eq!(t.read(&mut buf), 5);
        assert_eq!(&buf[..5], b"hello");
        let (h, _) = out(&mut t, 30).unwrap();
        assert_eq!((h.flags, h.ack), (ACK, 5006));
        t.close();
        assert_eq!(t.write(b"x"), Err(Error::State));
        let (f, _) = out(&mut t, 40).unwrap();
        assert_eq!((f.flags, f.seq), (FIN | ACK, 2001));
        send(&mut t, peer(5006, 2002, ACK, 4096, &[]), 50);
        assert_eq!(t.state, State::FinWait2);
        send(&mut t, peer(5006, 2002, FIN | ACK, 4096, &[]), 60);
        assert_eq!(t.state, State::TimeWait);
        let (h, _) = out(&mut t, 60).unwrap();
        assert_eq!((h.flags, h.ack), (ACK, 5007));
        // A retransmitted FIN is ACKed again; the connection closes after TIME_WAIT.
        send(&mut t, peer(5006, 2002, FIN | ACK, 4096, &[]), 70);
        assert_eq!(out(&mut t, 70).unwrap().0.ack, 5007);
        assert!(out(&mut t, 60 + TIME_WAIT).is_none());
        assert_eq!((t.state, t.error), (State::Closed, None));
    }

    #[test]
    fn tcp_passive_close_and_simultaneous_close() {
        let mut t = open();
        send(&mut t, peer(5001, 1001, FIN | ACK, 4096, b"bye"), 20);
        assert_eq!(t.state, State::CloseWait);
        assert_eq!(out(&mut t, 20).unwrap().0.ack, 5005);
        t.close();
        let (f, _) = out(&mut t, 30).unwrap();
        assert_eq!((f.flags, t.state), (FIN | ACK, State::LastAck));
        send(&mut t, peer(5005, 1002, ACK, 4096, &[]), 40);
        assert_eq!((t.state, t.error), (State::Closed, None));

        let mut t = open();
        t.close();
        assert_eq!(out(&mut t, 20).unwrap().0.flags, FIN | ACK);
        send(&mut t, peer(5001, 1001, FIN | ACK, 4096, &[]), 30);
        assert_eq!(t.state, State::Closing);
        send(&mut t, peer(5002, 1002, ACK, 4096, &[]), 40);
        assert_eq!(t.state, State::TimeWait);
        t.poll(40 + TIME_WAIT);
        assert_eq!(t.state, State::Closed);
    }

    #[test]
    fn tcp_syn_timeout_and_reconnect() {
        let mut t = Tcp::connect(L, R, 1000);
        out(&mut t, 0).unwrap();
        let mut now = 0;
        let mut rto = RTO_INIT;
        for _ in 0..MAX_RETRIES {
            assert!(out(&mut t, now + rto - 1).is_none());
            now += rto;
            let (h, _) = out(&mut t, now).unwrap();
            assert_eq!((h.flags, h.seq), (SYN, 1000));
            rto = (rto * 2).min(RTO_MAX);
        }
        assert!(out(&mut t, now + rto).is_none());
        assert_eq!((t.state, t.error), (State::Closed, Some(Error::Timeout)));
        assert!(now + rto < 100_000);
        // A new connection with a new iss ignores the old peer's late SYN-ACK.
        let mut t = Tcp::connect(L, R, 9000);
        out(&mut t, 0).unwrap();
        send(&mut t, peer(5000, 1001, SYN | ACK, 4096, &[]), 1);
        assert_eq!(t.state, State::SynSent);
        send(&mut t, peer(5000, 1001, RST | ACK, 0, &[]), 1);
        assert_eq!(t.state, State::SynSent);
        send(&mut t, peer(7000, 9001, SYN | ACK, 4096, &[]), 2);
        assert_eq!(t.state, State::Established);
    }

    #[test]
    fn tcp_refused() {
        let mut t = Tcp::connect(L, R, 1000);
        out(&mut t, 0).unwrap();
        send(&mut t, peer(0, 1001, RST | ACK, 0, &[]), 1);
        assert_eq!((t.state, t.error), (State::Closed, Some(Error::Reset)));
        assert!(out(&mut t, 5000).is_none());
    }

    #[test]
    fn tcp_retransmit_go_back_n() {
        let mut t = open();
        t.write(&[1; 1608]).unwrap();
        for _ in 0..3 {
            out(&mut t, 100).unwrap();
        }
        // First segment ACKed, the others lost.
        send(&mut t, peer(5001, 1537, ACK, 4096, &[]), 150);
        assert!(out(&mut t, 150 + RTO_INIT - 1).is_none());
        let (h, d) = out(&mut t, 150 + RTO_INIT).unwrap();
        assert_eq!((h.seq, d.len()), (1537, 536));
        // Stale ACKs and ACKs of data never sent change nothing.
        send(&mut t, peer(5001, 1001, ACK, 4096, &[]), 1200);
        send(&mut t, peer(5001, 2610, ACK, 4096, &[]), 1200);
        // The second is answered with the current ACK, here riding on resent data.
        let (h, d) = out(&mut t, 1200).unwrap();
        assert_eq!(
            (h.flags, h.seq, h.ack, d.len()),
            (PSH | ACK, 2073, 5001, 536)
        );
        assert!(out(&mut t, 1200).is_none());
        // A late ACK of everything sent before the timeout counts.
        send(&mut t, peer(5001, 2609, ACK, 4096, &[]), 1300);
        assert!(out(&mut t, 100_000).is_none());
        assert_eq!(t.state, State::Established);
    }

    #[test]
    fn tcp_reset_and_bad_segments() {
        let mut t = open();
        assert_eq!(
            t.input(R.0, L.0, &peer(5001, 1001, ACK, 4096, b"x")[..19], 20),
            Err(Error::Truncated)
        );
        let mut bad = peer(5001, 1001, ACK, 4096, b"x");
        bad[20] ^= 1;
        assert_eq!(t.input(R.0, L.0, &bad, 20), Err(Error::Checksum));
        let other = tcp_build(
            R.0,
            L.0,
            &TcpHdr {
                src_port: 81,
                dst_port: L.1,
                seq: 5001,
                ack: 1001,
                flags: RST,
                window: 0,
                mss: None,
            },
            &[],
        );
        assert_eq!(t.input(R.0, L.0, &other, 20), Err(Error::Invalid));
        // Out-of-order data is dropped and answered with a duplicate ACK.
        send(&mut t, peer(5003, 1001, ACK, 4096, b"late"), 20);
        assert_eq!(out(&mut t, 20).unwrap().0.ack, 5001);
        assert_eq!(t.read(&mut [0; 8]), 0);
        // A retransmitted SYN-ACK (our ACK was lost) is re-ACKed.
        send(&mut t, peer(5000, 1001, SYN | ACK, 4096, &[]), 25);
        assert_eq!(out(&mut t, 25).unwrap().0.ack, 5001);
        send(&mut t, peer(5002, 0, RST, 0, &[]), 30);
        assert_eq!(t.state, State::Established);
        send(&mut t, peer(5001, 0, RST, 0, &[]), 30);
        assert_eq!((t.state, t.error), (State::Closed, Some(Error::Reset)));
        assert_eq!(t.write(b"x"), Err(Error::State));
        let mut t = open();
        let (h, _) = tcp_parse(L.0, R.0, &t.abort().unwrap()).unwrap();
        assert_eq!((h.flags, h.seq, t.state), (RST | ACK, 1001, State::Closed));
    }

    #[test]
    fn tcp_receive_window() {
        let mut t = open();
        let mut seq = 5001;
        for _ in 0..TCP_BUF / 1024 {
            send(&mut t, peer(seq, 1001, ACK, 4096, &[3; 1024]), 20);
            seq += 1024;
        }
        assert_eq!(out(&mut t, 20).unwrap().0.window, 0);
        // A full buffer takes nothing more; the sender has to retransmit.
        send(&mut t, peer(seq, 1001, ACK, 4096, b"more"), 30);
        assert_eq!(out(&mut t, 30).unwrap().0.ack, seq);
        // A window smaller than a segment is not announced (receiver SWS avoidance).
        let mut buf = [0; TCP_MSS as usize];
        assert_eq!(t.read(&mut buf[..100]), 100);
        assert!(out(&mut t, 40).is_none());
        assert_eq!(t.read(&mut buf[100..]), TCP_MSS as usize - 100);
        let (h, _) = out(&mut t, 40).unwrap();
        assert_eq!((h.ack, h.window), (seq, TCP_MSS));
    }

    #[test]
    fn tcp_zero_window_probe_and_timeout() {
        let mut t = open();
        send(&mut t, peer(5001, 1001, ACK, 0, &[]), 20);
        t.write(b"abc").unwrap();
        assert!(out(&mut t, 20).is_none());
        let (h, d) = out(&mut t, 20 + RTO_INIT).unwrap();
        assert_eq!((h.seq, d), (1001, b"a".to_vec()));
        // The window reopens with the probe's ACK.
        send(&mut t, peer(5001, 1002, ACK, 100, &[]), 1100);
        assert_eq!(out(&mut t, 1100).unwrap().1, b"bc");
        // A peer that keeps the window shut forever times the connection out.
        let mut t = open();
        send(&mut t, peer(5001, 1001, ACK, 0, &[]), 20);
        t.write(b"x").unwrap();
        let mut now = 20;
        while t.state != State::Closed && now < 1_000_000 {
            t.poll(now);
            now += 500;
        }
        assert_eq!(t.error, Some(Error::Timeout));
    }

    #[test]
    fn tcp_fin_wait2_timeout() {
        let mut t = open();
        t.close();
        out(&mut t, 20).unwrap();
        send(&mut t, peer(5001, 1002, ACK, 4096, &[]), 30);
        assert_eq!(t.state, State::FinWait2);
        t.poll(30 + FIN_WAIT2 - 1);
        assert_eq!(t.state, State::FinWait2);
        t.poll(30 + FIN_WAIT2);
        assert_eq!((t.state, t.error), (State::Closed, Some(Error::Timeout)));
        // An exact RST in TIME-WAIT ends it early but keeps the clean close.
        let mut t = open();
        t.close();
        out(&mut t, 20).unwrap();
        send(&mut t, peer(5001, 1002, FIN | ACK, 4096, &[]), 30);
        assert_eq!(t.state, State::TimeWait);
        send(&mut t, peer(5002, 0, RST, 0, &[]), 40);
        assert_eq!((t.state, t.error), (State::Closed, None));
    }

    #[test]
    fn tcp_acknowledged_probes_keep_the_connection() {
        let mut t = open();
        send(&mut t, peer(5001, 1001, ACK, 0, &[]), 20);
        t.write(b"x").unwrap();
        // The peer answers every probe with a zero window, for longer than the timeout.
        let mut now = 20;
        while now < 200_000 {
            if let Some((h, d)) = out(&mut t, now) {
                assert_eq!((h.seq, d), (1001, b"x".to_vec()));
                send(&mut t, peer(5001, 1001, ACK, 0, &[]), now);
            }
            now += 500;
        }
        assert_eq!((t.state, t.error), (State::Established, None));
        // The backoff stayed at its maximum; once the answers stop, it times out.
        while t.state != State::Closed && now < 400_000 {
            t.poll(now);
            now += 500;
        }
        assert_eq!(t.error, Some(Error::Timeout));
        assert!(now < 200_000 + (MAX_RETRIES as u64 + 1) * RTO_MAX + 500);
    }

    #[test]
    fn tcp_send_window_ignores_older_segments() {
        let mut t = open();
        t.write(&[1; 100]).unwrap();
        out(&mut t, 20).unwrap();
        // Two newer segments keep the window open. A delayed older segment that starts
        // before them but still carries one new byte is taken, but its window is not.
        send(&mut t, peer(5001, 1101, ACK, 4096, b"a"), 30);
        send(&mut t, peer(5002, 1101, ACK, 4096, b"b"), 30);
        send(&mut t, peer(5001, 1101, ACK, 0, b"abc"), 31);
        assert_eq!(t.read(&mut [0; 8]), 3);
        t.write(&[2; 100]).unwrap();
        let (h, d) = out(&mut t, 40).unwrap();
        assert_eq!((h.seq, h.ack, d.len()), (1101, 5004, 100));
    }

    use crate::sys::E_CLOSED;

    /// A process's channel pair for a relay: (up, down).
    fn pair(c: &mut Chans) -> (u32, u32) {
        (c.create(1).unwrap(), c.create(1).unwrap())
    }

    fn put(c: &mut Chans, ch: u32, m: &[u8]) {
        assert_eq!(c.reserve(ch, m.len()), Ok(true));
        c.commit(ch, m.len(), m.to_vec());
    }

    fn take(c: &mut Chans, ch: u32) -> Result<Vec<u8>, i64> {
        match c.peek(ch)? {
            Some(_) => Ok(c.pop(ch)),
            None => Ok(Vec::new()),
        }
    }

    #[test]
    fn relay_both_ways_and_close() {
        let (mut t, mut c) = (open(), Chans::default());
        let (up, down) = pair(&mut c);
        let mut r = Relay::new(up, down);
        put(&mut c, up, b"GET");
        assert!(!r.pump(&mut c, &mut t));
        let (h, d) = out(&mut t, 20).unwrap();
        assert_eq!((h.seq, d.as_slice()), (1001, &b"GET"[..]));
        send(&mut t, peer(5001, 1004, ACK | PSH, 4096, b"reply"), 30);
        assert!(!r.pump(&mut c, &mut t));
        assert_eq!(take(&mut c, down), Ok(b"reply".to_vec()));
        assert_eq!(take(&mut c, down), Ok(Vec::new()));
        // The process closes its send end: FIN after the queued byte.
        put(&mut c, up, b"!");
        c.close(up, true);
        assert!(!r.pump(&mut c, &mut t));
        assert_eq!(t.state, State::FinWait1);
        let (_, d) = out(&mut t, 40).unwrap();
        assert_eq!(d, b"!");
        // The peer's FIN closes `down` once its data is delivered.
        send(&mut t, peer(5006, 1005, FIN | ACK | PSH, 4096, b"end"), 50);
        assert!(r.pump(&mut c, &mut t));
        assert_eq!(take(&mut c, down), Ok(b"end".to_vec()));
        assert_eq!(take(&mut c, down), Err(E_CLOSED));
    }

    #[test]
    fn relay_peer_fin_first_still_sends_queued_data_and_fin() {
        let (mut t, mut c) = (open(), Chans::default());
        let (up, down) = pair(&mut c);
        let mut r = Relay::new(up, down);
        send(&mut t, peer(5001, 1001, FIN | ACK | PSH, 4096, b"resp"), 10);
        assert!(!r.pump(&mut c, &mut t));
        assert_eq!(take(&mut c, down), Ok(b"resp".to_vec()));
        assert_eq!(take(&mut c, down), Err(E_CLOSED));
        // The process answers (its close_notify) and closes its send end.
        put(&mut c, up, b"bye");
        c.close(up, true);
        assert!(r.pump(&mut c, &mut t));
        assert!(!r.orphaned());
        assert_eq!(t.state, State::LastAck);
        let mut sent = Vec::new();
        let mut fin = false;
        while let Some((h, d)) = out(&mut t, 20) {
            sent.extend(d);
            fin |= h.flags & FIN != 0;
            assert_eq!(h.flags & RST, 0);
        }
        assert_eq!((sent.as_slice(), fin), (&b"bye"[..], true));
    }

    #[test]
    fn relay_waits_for_room_and_survives_a_closed_reader() {
        let (mut t, mut c) = (open(), Chans::default());
        let (up, down) = pair(&mut c);
        let mut r = Relay::new(up, down);
        for i in 0..crate::chan::MSGS {
            put(&mut c, down, &[i as u8]); // the process has not read these
        }
        send(&mut t, peer(5001, 1001, ACK | PSH, 4096, b"later"), 10);
        assert!(!r.pump(&mut c, &mut t));
        for _ in 0..crate::chan::MSGS {
            take(&mut c, down).unwrap();
        }
        assert!(!r.pump(&mut c, &mut t));
        assert_eq!(take(&mut c, down), Ok(b"later".to_vec()));
        // A process that stops reading drops further bytes instead of stalling the relay.
        c.close(down, false);
        send(&mut t, peer(5006, 1001, ACK | PSH, 4096, b"lost"), 20);
        assert!(!r.pump(&mut c, &mut t));
        assert!(r.held.is_empty());
        // Once it closes its send end too, the relay is done though TCP is still open.
        c.close(up, true);
        assert!(r.pump(&mut c, &mut t));
        assert!(r.orphaned());
        assert_eq!(t.state, State::FinWait1);
        assert_eq!(c.counts(), (0, 0)); // both channels freed, none closed twice
    }

    #[test]
    fn relay_connection_failure_closes_both() {
        let (mut t, mut c) = (open(), Chans::default());
        let (up, down) = pair(&mut c);
        let mut r = Relay::new(up, down);
        send(&mut t, peer(5001, 1001, ACK | PSH, 4096, b"part"), 10);
        send(&mut t, peer(5005, 1001, RST, 0, &[]), 20);
        put(&mut c, up, b"x");
        assert!(r.pump(&mut c, &mut t));
        // What arrived before the reset is still delivered, then the end; sends fail.
        assert_eq!(take(&mut c, down), Ok(b"part".to_vec()));
        assert_eq!(take(&mut c, down), Err(E_CLOSED));
        assert_eq!(c.reserve(up, 1), Err(E_CLOSED));
    }
}
