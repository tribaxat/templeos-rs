//! `klib::net::Stack` driven frame by frame through its public interface, with the clock
//! passed in. The codecs and the TCP connection have their own unit tests in
//! `src/net.rs`; here are address configuration, the ARP cache, the resolver, connection
//! lifetimes through the stack, every queue bound, and a fixed-seed mutation loop.
use klib::net::*;

const MAC: Mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
const ADDR: Ip = [10, 0, 2, 15];
const GW: Ip = [10, 0, 2, 2];
const DNS: Ip = [10, 0, 2, 3];
const ALL: Ip = [255; 4];
const REMOTE: (Ip, u16) = (GW, 80);
const NAME: &[u8] = b"example.com";
const QUESTION: &[u8] = b"\x07example\x03com\x00\x00\x01\x00\x01";

fn mac_of(ip: Ip) -> Mac {
    [2, 0, ip[0], ip[1], ip[2], ip[3]]
}

/// Every frame the stack wants to send at `now`.
fn drain(s: &mut Stack, now: u64) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    while let Some(f) = s.poll(now) {
        assert!((60..=1514).contains(&f.len()));
        v.push(f);
        assert!(v.len() <= 200, "poll does not drain");
    }
    v
}

/// The frames sent while the clock steps from `from` to `to`, with their times.
fn timeline(s: &mut Stack, from: u64, to: u64, step: u64) -> Vec<(u64, Vec<u8>)> {
    let mut v = Vec::new();
    let mut now = from;
    while now <= to {
        v.extend(drain(s, now).into_iter().map(|f| (now, f)));
        now += step;
    }
    v
}

fn eth(f: &[u8]) -> (Mac, u16, Vec<u8>) {
    let e = eth_parse(f).unwrap();
    assert_eq!(e.src, MAC);
    (e.dst, e.ethertype, e.payload.to_vec())
}

fn is_arp(f: &[u8]) -> bool {
    eth(f).1 == ETH_ARP
}

fn arp(f: &[u8]) -> Arp {
    let (_, kind, p) = eth(f);
    assert_eq!(kind, ETH_ARP);
    arp_parse(&p).unwrap()
}

fn ip(f: &[u8]) -> (Ip, Ip, u8, Vec<u8>) {
    let (_, kind, p) = eth(f);
    assert_eq!(kind, ETH_IPV4);
    let i = ipv4_parse(&p).unwrap();
    (i.src, i.dst, i.proto, i.payload.to_vec())
}

fn udp(f: &[u8]) -> ((Ip, u16), (Ip, u16), Vec<u8>) {
    let (src, dst, proto, p) = ip(f);
    assert_eq!(proto, PROTO_UDP);
    let u = udp_parse(src, dst, &p).unwrap();
    ((src, u.src_port), (dst, u.dst_port), u.payload.to_vec())
}

fn tcp(f: &[u8]) -> (TcpHdr, Vec<u8>) {
    let (src, dst, proto, p) = ip(f);
    assert_eq!((src, dst, proto), (ADDR, GW, PROTO_TCP));
    let (h, data) = tcp_parse(src, dst, &p).unwrap();
    (h, data.to_vec())
}

/// Destination, id, sequence number and whether it is a reply.
fn echo(f: &[u8]) -> (Ip, u16, u16, bool) {
    let (src, dst, proto, p) = ip(f);
    assert_eq!((src, proto), (ADDR, PROTO_ICMP));
    let e = echo_parse(&p).unwrap();
    (dst, e.id, e.seq, e.reply)
}

fn frame_ip(src: Ip, dst: Ip, proto: u8, payload: &[u8]) -> Vec<u8> {
    let p = ipv4_build(src, dst, proto, 1, payload).unwrap();
    eth_build(MAC, mac_of(src), ETH_IPV4, &p).unwrap()
}

fn frame_udp(src: (Ip, u16), dst: (Ip, u16), payload: &[u8]) -> Vec<u8> {
    let u = udp_build(src.0, dst.0, src.1, dst.1, payload).unwrap();
    frame_ip(src.0, dst.0, PROTO_UDP, &u)
}

/// An ARP packet from the host that owns `spa`.
fn frame_arp(op: u16, spa: Ip, tpa: Ip) -> Vec<u8> {
    let a = Arp {
        op,
        sha: mac_of(spa),
        spa,
        tha: MAC,
        tpa,
    };
    eth_build(MAC, a.sha, ETH_ARP, &arp_build(&a)).unwrap()
}

fn frame_echo(src: Ip, dst: Ip, reply: bool, data: &[u8]) -> Vec<u8> {
    let e = Echo {
        reply,
        id: 1,
        seq: 2,
        data,
    };
    frame_ip(src, dst, PROTO_ICMP, &echo_build(&e))
}

/// A segment from `REMOTE` to the stack's `port`. A SYN carries MSS 1460.
fn seg(port: u16, seq: u32, ack: u32, flags: u8, window: u16, data: &[u8]) -> Vec<u8> {
    let h = TcpHdr {
        src_port: REMOTE.1,
        dst_port: port,
        seq,
        ack,
        flags,
        window,
        mss: (flags & SYN != 0).then_some(1460),
    };
    frame_ip(GW, ADDR, PROTO_TCP, &tcp_build(GW, ADDR, &h, data))
}

fn dhcp_reply(kind: u8, xid: u32, addr: Ip, secs: u32) -> Vec<u8> {
    let mut p = vec![0u8; 240];
    p[..3].copy_from_slice(&[2, 1, 6]);
    p[4..8].copy_from_slice(&xid.to_be_bytes());
    p[16..20].copy_from_slice(&addr);
    p[28..34].copy_from_slice(&MAC);
    p[236..].copy_from_slice(&[99, 130, 83, 99]);
    p.extend_from_slice(&[53, 1, kind, 54, 4]);
    p.extend_from_slice(&GW);
    p.extend_from_slice(&[1, 4, 255, 255, 255, 0, 3, 4]);
    p.extend_from_slice(&GW);
    p.extend_from_slice(&[6, 4]);
    p.extend_from_slice(&DNS);
    p.extend_from_slice(&[51, 4]);
    p.extend_from_slice(&secs.to_be_bytes());
    p.push(255);
    p
}

fn frame_dhcp(kind: u8, xid: u32, secs: u32) -> Vec<u8> {
    frame_udp((GW, 67), (ALL, 68), &dhcp_reply(kind, xid, ADDR, secs))
}

/// Transaction id and message type of a DHCP frame the stack sent.
fn dhcp_sent(f: &[u8]) -> (u32, u8) {
    let (_, dst, p) = udp(f);
    assert_eq!(dst.1, 67);
    assert_eq!(
        (p[0], &p[28..34], &p[240..242]),
        (1, &MAC[..], &[53, 1][..])
    );
    (u32::from_be_bytes([p[4], p[5], p[6], p[7]]), p[242])
}

/// A response to the question for `NAME` with one A record per address.
fn dns_resp(id: u16, flags: u16, addrs: &[Ip]) -> Vec<u8> {
    let mut m = id.to_be_bytes().to_vec();
    m.extend_from_slice(&flags.to_be_bytes());
    m.extend_from_slice(&[0, 1, 0, addrs.len() as u8, 0, 0, 0, 0]);
    m.extend_from_slice(QUESTION);
    for a in addrs {
        m.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        m.extend_from_slice(a);
    }
    m
}

/// A stack with the lease `ADDR`/24, router `GW`, resolver `DNS`, for `secs` seconds from 0.
fn bound(secs: u32) -> Stack {
    let mut s = Stack::new(MAC, 7);
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    let (xid, kind) = dhcp_sent(&f[0]);
    assert_eq!(kind, DHCP_DISCOVER);
    s.receive(&frame_dhcp(DHCP_OFFER, xid, secs), 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    assert_eq!(dhcp_sent(&f[0]), (xid, DHCP_REQUEST));
    s.receive(&frame_dhcp(DHCP_ACK, xid, secs), 0).unwrap();
    assert!(drain(&mut s, 0).is_empty());
    s
}

/// Puts `ip` into the ARP cache: its owner asks for the stack's address.
fn teach(s: &mut Stack, ip: Ip, now: u64) {
    s.receive(&frame_arp(ARP_REQUEST, ip, ADDR), now).unwrap();
    let f = drain(s, now);
    assert_eq!(f.len(), 1);
    assert_eq!((arp(&f[0]).op, arp(&f[0]).tpa), (ARP_REPLY, ip));
}

/// Connects to `REMOTE` and completes the handshake; the peer's sequence numbers start
/// at 5000 and its window is 4096. Returns the local port and initial sequence number.
fn open(s: &mut Stack, now: u64) -> (u16, u32) {
    s.connect(REMOTE).unwrap();
    let f = drain(s, now);
    assert_eq!(f.len(), 1);
    let (h, _) = tcp(&f[0]);
    assert_eq!((h.flags, h.dst_port, h.mss), (SYN, 80, Some(1460)));
    assert!(h.src_port >= 49152);
    let syn_ack = seg(
        h.src_port,
        5000,
        h.seq.wrapping_add(1),
        SYN | ACK,
        4096,
        &[],
    );
    s.receive(&syn_ack, now).unwrap();
    let f = drain(s, now);
    assert_eq!(f.len(), 1);
    let (a, _) = tcp(&f[0]);
    assert_eq!((a.flags, a.ack), (ACK, 5001));
    assert_eq!(s.tcp().unwrap().state, State::Established);
    (h.src_port, h.seq)
}

#[test]
fn dhcp_handshake() {
    let mut s = Stack::new(MAC, 7);
    assert_eq!(s.lease(), None);
    assert_eq!(s.connect(REMOTE), Err(Error::NoAddress));
    assert_eq!(s.resolve(NAME, 0), Err(Error::NoAddress));
    assert_eq!(s.ping(GW, 1, 1, 0), Err(Error::NoAddress));
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    assert_eq!(eth(&f[0]).0, [0xff; 6]);
    let (src, dst, _) = udp(&f[0]);
    assert_eq!((src, dst), (([0; 4], 68), (ALL, 67)));
    let (xid, kind) = dhcp_sent(&f[0]);
    assert_eq!(kind, DHCP_DISCOVER);
    // Another client's transaction, another client's MAC and an ACK nobody asked for.
    assert_eq!(
        s.receive(&frame_dhcp(DHCP_OFFER, xid ^ 1, 100), 0),
        Err(Error::Invalid)
    );
    let mut other = dhcp_reply(DHCP_OFFER, xid, ADDR, 100);
    other[28] ^= 2;
    assert_eq!(
        s.receive(&frame_udp((GW, 67), (ALL, 68), &other), 0),
        Err(Error::Invalid)
    );
    assert_eq!(
        s.receive(&frame_dhcp(DHCP_ACK, xid, 100), 0),
        Err(Error::Invalid)
    );
    // An offer of an address no host can have.
    let bad = dhcp_reply(DHCP_OFFER, xid, [224, 0, 0, 1], 100);
    assert_eq!(
        s.receive(&frame_udp((GW, 67), (ALL, 68), &bad), 0),
        Err(Error::Invalid)
    );
    assert!(drain(&mut s, 0).is_empty());
    s.receive(&frame_dhcp(DHCP_OFFER, xid, 100), 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    assert_eq!(dhcp_sent(&f[0]), (xid, DHCP_REQUEST));
    let (src, dst, p) = udp(&f[0]);
    assert_eq!((src, dst), (([0; 4], 68), (ALL, 67)));
    assert_eq!(p[243..255], [50, 4, 10, 0, 2, 15, 54, 4, 10, 0, 2, 2]);
    // An ACK without a lease time, then the real one.
    assert_eq!(
        s.receive(&frame_dhcp(DHCP_ACK, xid, 0), 0),
        Err(Error::Invalid)
    );
    assert_eq!(s.lease(), None);
    s.receive(&frame_dhcp(DHCP_ACK, xid, 100), 0).unwrap();
    let l = s.lease().unwrap();
    assert_eq!(
        (l.addr, l.mask, l.router, l.dns, l.secs),
        (ADDR, [255, 255, 255, 0], GW, DNS, 100)
    );
    assert!(drain(&mut s, 0).is_empty());
}

#[test]
fn dhcp_discover_backs_off() {
    let mut s = Stack::new(MAC, 7);
    let t = timeline(&mut s, 0, 200_000, 1000);
    let times: Vec<u64> = t.iter().map(|x| x.0).collect();
    assert_eq!(times, [0, 4000, 12000, 28000, 60000, 124_000, 188_000]);
    let (xid, _) = dhcp_sent(&t[0].1);
    assert!(t.iter().all(|x| dhcp_sent(&x.1) == (xid, DHCP_DISCOVER)));
}

#[test]
fn dhcp_request_retries_then_starts_over() {
    let mut s = Stack::new(MAC, 7);
    let (xid, _) = dhcp_sent(&drain(&mut s, 0)[0]);
    s.receive(&frame_dhcp(DHCP_OFFER, xid, 100), 0).unwrap();
    let t = timeline(&mut s, 0, 60000, 1000);
    let sent: Vec<(u64, u8)> = t.iter().map(|x| (x.0, dhcp_sent(&x.1).1)).collect();
    assert_eq!(
        sent,
        [(0, 3), (4000, 3), (12000, 3), (28000, 3), (60000, 1)]
    );
    let (again, _) = dhcp_sent(&t[4].1);
    assert_ne!(again, xid);
    // The late ACK of the abandoned transaction no longer binds.
    assert_eq!(
        s.receive(&frame_dhcp(DHCP_ACK, xid, 100), 60000),
        Err(Error::Invalid)
    );
    // A NAK while requesting restarts at once.
    s.receive(&frame_dhcp(DHCP_OFFER, again, 100), 60000)
        .unwrap();
    assert_eq!(dhcp_sent(&drain(&mut s, 60000)[0]).1, DHCP_REQUEST);
    s.receive(&frame_dhcp(DHCP_NAK, again, 0), 60000).unwrap();
    let f = drain(&mut s, 60000);
    assert_eq!(f.len(), 1);
    let (third, kind) = dhcp_sent(&f[0]);
    assert_eq!(kind, DHCP_DISCOVER);
    assert_ne!(third, again);
    assert_eq!(s.lease(), None);
}

#[test]
fn dhcp_renews_at_half_the_lease() {
    let mut s = bound(100);
    teach(&mut s, GW, 49000);
    assert!(drain(&mut s, 49999).is_empty());
    let f = drain(&mut s, 50000);
    assert_eq!(f.len(), 1);
    assert_eq!(eth(&f[0]).0, mac_of(GW));
    let (src, dst, p) = udp(&f[0]);
    assert_eq!((src, dst), ((ADDR, 68), (GW, 67)));
    let (xid, kind) = dhcp_sent(&f[0]);
    assert_eq!(kind, DHCP_REQUEST);
    // Unicast flag, ciaddr filled, no requested-address or server option.
    assert_eq!((p[10], &p[12..16], p[243]), (0, &ADDR[..], 55));
    // The request repeats with backoff while the lease still holds.
    let t = timeline(&mut s, 50500, 55000, 500);
    assert_eq!(t.len(), 1);
    assert_eq!((t[0].0, dhcp_sent(&t[0].1)), (54000, (xid, DHCP_REQUEST)));
    assert!(s.lease().is_some());
    s.receive(&frame_dhcp(DHCP_ACK, xid, 100), 55000).unwrap();
    // The old expiry passes; the new lease runs from the ACK.
    assert!(timeline(&mut s, 55500, 104_500, 500).is_empty());
    assert!(s.lease().is_some());
    assert_eq!(drain(&mut s, 105_000).len(), 1);
}

#[test]
fn dhcp_lease_expiry_ends_everything_then_rebinds() {
    let mut s = bound(100);
    teach(&mut s, GW, 0);
    open(&mut s, 0);
    // No server answers the renewal: 50, 54, 62 and 78 s. The router's cache entry
    // expires at 60 s, so it is taught again for the later two.
    let mut t = timeline(&mut s, 1000, 60000, 1000);
    teach(&mut s, GW, 61000);
    t.extend(timeline(&mut s, 61000, 98000, 1000));
    let renewals: Vec<(u64, u8)> = t.iter().map(|x| (x.0, dhcp_sent(&x.1).1)).collect();
    assert_eq!(renewals, [(50000, 3), (54000, 3), (62000, 3), (78000, 3)]);
    s.resolve(NAME, 99000).unwrap();
    drain(&mut s, 99000);
    assert!(s.lease().is_some());
    let f = drain(&mut s, 100_000);
    assert_eq!(s.lease(), None);
    assert_eq!(f.len(), 1);
    let (xid, kind) = dhcp_sent(&f[0]);
    assert_eq!(kind, DHCP_DISCOVER);
    let t = s.tcp().unwrap();
    assert_eq!((t.state, t.error), (State::Closed, Some(Error::NoAddress)));
    assert_eq!(s.resolved(), Some(Err(Error::NoAddress)));
    assert_eq!(s.connect(REMOTE), Err(Error::NoAddress));
    // The cache went with the address: frames for it are ignored until a new lease.
    s.receive(&frame_echo(GW, ADDR, false, b"x"), 100_000)
        .unwrap();
    assert!(drain(&mut s, 100_000).is_empty());
    s.receive(&frame_dhcp(DHCP_OFFER, xid, 100), 100_000)
        .unwrap();
    drain(&mut s, 100_000);
    s.receive(&frame_dhcp(DHCP_ACK, xid, 100), 100_000).unwrap();
    assert!(s.lease().is_some());
    teach(&mut s, GW, 100_000);
    open(&mut s, 100_000);
}

#[test]
fn dhcp_nak_while_renewing_drops_the_lease() {
    let mut s = bound(100);
    teach(&mut s, GW, 49000);
    let (xid, _) = dhcp_sent(&drain(&mut s, 50000)[0]);
    // A NAK from another server ends nothing.
    assert_eq!(
        s.receive(&frame_dhcp_from(DHCP_NAK, xid, 0, OTHER), 50000),
        Err(Error::Invalid)
    );
    assert!(s.lease().is_some());
    s.receive(&frame_dhcp(DHCP_NAK, xid, 0), 50000).unwrap();
    assert_eq!(s.lease(), None);
    assert_eq!(dhcp_sent(&drain(&mut s, 50000)[0]).1, DHCP_DISCOVER);
}

const OTHER: Ip = [10, 0, 2, 9];

/// A reply naming `server` in its server identifier option.
fn frame_dhcp_from(kind: u8, xid: u32, secs: u32, server: Ip) -> Vec<u8> {
    let mut p = dhcp_reply(kind, xid, ADDR, secs);
    p[245..249].copy_from_slice(&server);
    frame_udp((server, 67), (ALL, 68), &p)
}

#[test]
fn dhcp_requesting_answers_only_from_the_chosen_server() {
    let mut s = Stack::new(MAC, 7);
    let (xid, _) = dhcp_sent(&drain(&mut s, 0)[0]);
    s.receive(&frame_dhcp(DHCP_OFFER, xid, 100), 0).unwrap();
    drain(&mut s, 0);
    for kind in [DHCP_ACK, DHCP_NAK] {
        assert_eq!(
            s.receive(&frame_dhcp_from(kind, xid, 100, OTHER), 0),
            Err(Error::Invalid)
        );
    }
    assert!(drain(&mut s, 0).is_empty());
    s.receive(&frame_dhcp(DHCP_ACK, xid, 100), 0).unwrap();
    assert_eq!(s.lease().unwrap().server, GW);
}

#[test]
fn dhcp_without_a_mask_routes_through_the_router() {
    let mut s = Stack::new(MAC, 7);
    let (xid, _) = dhcp_sent(&drain(&mut s, 0)[0]);
    s.receive(&frame_dhcp(DHCP_OFFER, xid, 100), 0).unwrap();
    drain(&mut s, 0);
    let mut ack = dhcp_reply(DHCP_ACK, xid, ADDR, 100);
    assert_eq!(ack[249], 1);
    ack[249] = 250; // the mask option becomes one the client ignores
    s.receive(&frame_udp((GW, 67), (ALL, 68), &ack), 0).unwrap();
    assert_eq!(s.lease().unwrap().mask, [255; 4]);
    s.ping([10, 0, 2, 50], 1, 1, 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    assert_eq!(arp(&f[0]).tpa, GW);
}

#[test]
fn arp_answers_and_learns_only_what_is_for_this_host() {
    let mut s = bound(1000);
    let x = [10, 0, 2, 50];
    s.receive(&frame_arp(ARP_REQUEST, x, ADDR), 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    assert_eq!(eth(&f[0]).0, mac_of(x));
    assert_eq!(
        arp(&f[0]),
        Arp {
            op: ARP_REPLY,
            sha: MAC,
            spa: ADDR,
            tha: mac_of(x),
            tpa: x
        }
    );
    // Learned: a ping goes straight out.
    s.ping(x, 1, 1, 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(eth(&f[0]).0, mac_of(x));
    assert_eq!(echo(&f[0]), (x, 1, 1, false));
    // A request for another host is neither answered nor learned.
    let y = [10, 0, 2, 51];
    s.receive(&frame_arp(ARP_REQUEST, y, x), 0).unwrap();
    assert!(drain(&mut s, 0).is_empty());
    s.ping(y, 1, 1, 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    assert_eq!((arp(&f[0]).op, arp(&f[0]).tpa), (ARP_REQUEST, y));
    // Senders no host can be, a truncated packet, and a frame for another station.
    let mut bad = frame_arp(ARP_REQUEST, x, ADDR);
    bad[22] |= 1; // group bit of the sender's hardware address
    assert_eq!(s.receive(&bad, 0), Err(Error::Invalid));
    assert_eq!(
        s.receive(&frame_arp(ARP_REQUEST, ADDR, ADDR), 0),
        Err(Error::Invalid)
    );
    assert_eq!(
        s.receive(&frame_arp(ARP_REQUEST, x, ADDR)[..41], 0),
        Err(Error::Truncated)
    );
    let mut other = frame_arp(ARP_REQUEST, [10, 0, 2, 52], ADDR);
    other[5] ^= 0x10;
    assert_eq!(s.receive(&other, 0), Ok(()));
    assert!(drain(&mut s, 0).is_empty());
}

#[test]
fn arp_request_retries_then_gives_up() {
    let mut s = bound(1000);
    let x = [10, 0, 2, 99];
    s.ping(x, 1, 1, 0).unwrap();
    let t = timeline(&mut s, 0, 10000, 500);
    let times: Vec<u64> = t.iter().map(|f| f.0).collect();
    assert_eq!(times, [0, 1000, 2000]);
    for (_, f) in &t {
        assert_eq!(eth(f).0, [0xff; 6]);
        let a = arp(f);
        assert_eq!((a.op, a.sha, a.spa, a.tpa), (ARP_REQUEST, MAC, ADDR, x));
    }
    // The waiting ping was dropped with the entry: a late reply releases nothing.
    s.receive(&frame_arp(ARP_REPLY, x, ADDR), 10000).unwrap();
    assert!(drain(&mut s, 10000).is_empty());
}

#[test]
fn arp_reply_releases_at_most_the_pending_bound() {
    let mut s = bound(1000);
    let x = [10, 0, 2, 99];
    for seq in 0..20 {
        s.ping(x, 1, seq, 0).unwrap();
    }
    assert_eq!(drain(&mut s, 0).len(), 1);
    s.receive(&frame_arp(ARP_REPLY, x, ADDR), 100).unwrap();
    let f = drain(&mut s, 100);
    assert_eq!(f.len(), PENDING_MAX);
    for (seq, f) in f.iter().enumerate() {
        assert_eq!(eth(f).0, mac_of(x));
        assert_eq!(echo(f), (x, 1, seq as u16, false));
    }
}

#[test]
fn off_link_goes_through_the_router() {
    let mut s = bound(1000);
    let far = [8, 8, 8, 8];
    s.ping(far, 3, 4, 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    assert_eq!(arp(&f[0]).tpa, GW);
    s.receive(&frame_arp(ARP_REPLY, GW, ADDR), 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    assert_eq!(eth(&f[0]).0, mac_of(GW));
    assert_eq!(echo(&f[0]), (far, 3, 4, false));
}

#[test]
fn arp_cache_is_bounded_and_expires() {
    let mut s = bound(1000);
    let host = |i: usize| [10, 0, 2, 100 + i as u8];
    for i in 0..=ARP_MAX {
        teach(&mut s, host(i), i as u64);
    }
    // The oldest entry made room for the last one.
    s.ping(host(ARP_MAX), 1, 1, 20).unwrap();
    assert_eq!(echo(&drain(&mut s, 20)[0]).0, host(ARP_MAX));
    s.ping(host(0), 1, 1, 20).unwrap();
    let f = drain(&mut s, 20);
    assert_eq!(f.len(), 1);
    assert_eq!(arp(&f[0]).tpa, host(0));
    // Many more senders than the cache holds: still only the newest are known.
    for i in 0..100u8 {
        teach(&mut s, [10, 0, 3, i], 30);
    }
    s.ping(host(ARP_MAX), 1, 1, 30).unwrap();
    assert!(is_arp(&drain(&mut s, 30)[0]));
    // Expiry: known just before the TTL ends, asked for again after it.
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    s.ping(GW, 1, 1, ARP_TTL - 1).unwrap();
    assert!(!is_arp(&drain(&mut s, ARP_TTL - 1)[0]));
    assert!(drain(&mut s, ARP_TTL).is_empty());
    s.ping(GW, 1, 1, ARP_TTL).unwrap();
    assert!(is_arp(&drain(&mut s, ARP_TTL)[0]));
}

#[test]
fn output_queue_is_bounded() {
    let mut s = bound(1000);
    for i in 0..100u8 {
        s.receive(&frame_arp(ARP_REQUEST, [10, 0, 3, i], ADDR), 0)
            .unwrap();
    }
    assert_eq!(drain(&mut s, 0).len(), OUT_MAX);
}

#[test]
fn icmp_echo() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    s.receive(&frame_echo(GW, ADDR, false, b"hello"), 0)
        .unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    let (src, dst, _, p) = ip(&f[0]);
    let e = echo_parse(&p).unwrap();
    assert_eq!((src, dst), (ADDR, GW));
    assert_eq!((e.reply, e.id, e.seq, e.data), (true, 1, 2, &b"hello"[..]));
    // A bad ICMP checksum, a bad IPv4 checksum, a fragment, another host's address and
    // a broadcast source get no answer.
    let mut bad = frame_echo(GW, ADDR, false, b"hello");
    bad[40] ^= 1;
    assert_eq!(s.receive(&bad, 0), Err(Error::Checksum));
    let mut bad = frame_echo(GW, ADDR, false, b"hello");
    bad[22] ^= 1; // TTL
    assert_eq!(s.receive(&bad, 0), Err(Error::Checksum));
    let mut frag = ipv4_build(GW, ADDR, PROTO_ICMP, 1, &[0; 8]).unwrap();
    frag[6] = 0x20; // more fragments
    frag[10..12].fill(0);
    let c = checksum(&[&frag[..20]]);
    frag[10..12].copy_from_slice(&c.to_be_bytes());
    let frag = eth_build(MAC, mac_of(GW), ETH_IPV4, &frag).unwrap();
    assert_eq!(s.receive(&frag, 0), Err(Error::Unsupported));
    s.receive(&frame_echo(GW, [10, 0, 2, 16], false, b"x"), 0)
        .unwrap();
    s.receive(&frame_echo(ALL, ADDR, false, b"x"), 0).unwrap();
    assert!(drain(&mut s, 0).is_empty());
    // Our own ping and its reply.
    s.ping(GW, 8, 9, 0).unwrap();
    assert_eq!(echo(&drain(&mut s, 0)[0]), (GW, 8, 9, false));
    assert_eq!(s.pong(), None);
    s.receive(&frame_echo(GW, ADDR, true, &[]), 0).unwrap();
    assert_eq!(s.pong(), Some((GW, 1, 2)));
    assert_eq!(s.pong(), None);
}

/// Starts a query for `NAME` and returns its source port and id.
fn ask(s: &mut Stack, now: u64) -> (u16, u16) {
    s.resolve(NAME, now).unwrap();
    let f = drain(s, now);
    assert_eq!(f.len(), 1);
    let (src, dst, m) = udp(&f[0]);
    assert_eq!((src.0, dst), (ADDR, (DNS, 53)));
    assert!(src.1 >= 49152);
    assert_eq!(
        (&m[2..12], &m[12..]),
        (&[1, 0, 0, 1, 0, 0, 0, 0, 0, 0][..], QUESTION)
    );
    (src.1, u16::from_be_bytes([m[0], m[1]]))
}

#[test]
fn dns_resolves() {
    let mut s = bound(1000);
    teach(&mut s, DNS, 0);
    teach(&mut s, GW, 0);
    let (port, id) = ask(&mut s, 0);
    assert_eq!(s.resolve(NAME, 0), Err(Error::State));
    let good = dns_resp(id, 0x8180, &[[93, 184, 216, 34], [1, 2, 3, 4]]);
    // Another server, another source port, another destination port, another id.
    for (src, dst) in [((GW, 53), port), ((DNS, 54), port), ((DNS, 53), port ^ 1)] {
        assert_eq!(
            s.receive(&frame_udp(src, (ADDR, dst), &good), 0),
            Err(Error::Unsupported)
        );
    }
    let reply = |m: &[u8]| frame_udp((DNS, 53), (ADDR, port), m);
    assert_eq!(
        s.receive(&reply(&dns_resp(id ^ 1, 0x8180, &[[1, 2, 3, 4]])), 0),
        Err(Error::Invalid)
    );
    // An answer whose owner name is a pointer to itself.
    let mut looped = dns_resp(id, 0x8180, &[[1, 2, 3, 4]]);
    let at = 12 + QUESTION.len();
    looped[at + 1] = at as u8;
    assert_eq!(s.receive(&reply(&looped), 0), Err(Error::Loop));
    assert_eq!(
        s.receive(&reply(&good[..good.len() - 1]), 0),
        Err(Error::Truncated)
    );
    let mut bad = reply(&good);
    let n = bad.len();
    bad[n - 1] ^= 1; // UDP checksum
    assert_eq!(s.receive(&bad, 0), Err(Error::Checksum));
    assert_eq!(s.resolved(), None);
    s.receive(&reply(&good), 0).unwrap();
    assert_eq!(
        s.resolved(),
        Some(Ok(vec![[93, 184, 216, 34], [1, 2, 3, 4]]))
    );
    assert_eq!(s.resolved(), None);
    // The duplicate of the answer finds no query.
    assert_eq!(s.receive(&reply(&good), 0), Err(Error::Unsupported));
    assert!(drain(&mut s, 0).is_empty());
    // A cancelled query frees the slot; its late answer finds no query.
    let (port, id) = ask(&mut s, 0);
    s.cancel_resolve();
    let late = dns_resp(id, 0x8180, &[[1, 2, 3, 4]]);
    assert_eq!(
        s.receive(&frame_udp((DNS, 53), (ADDR, port), &late), 0),
        Err(Error::Unsupported)
    );
    assert_eq!(s.resolved(), None);
    ask(&mut s, 0);
}

#[test]
fn dns_final_errors() {
    let mut s = bound(1000);
    teach(&mut s, DNS, 0);
    for (flags, error) in [(0x8183, Error::NotFound), (0x8380, Error::Unsupported)] {
        let (port, id) = ask(&mut s, 0);
        let m = dns_resp(id, flags, &[]);
        s.receive(&frame_udp((DNS, 53), (ADDR, port), &m), 0)
            .unwrap();
        assert_eq!(s.resolved(), Some(Err(error)));
    }
    // Names that cannot be asked start no query.
    let long = [&[b'a'; 63][..]; 4].join(&b'.');
    assert_eq!(s.resolve(&long, 0), Err(Error::TooLong));
    assert_eq!(s.resolve(&[b'a'; 64], 0), Err(Error::Invalid));
    assert_eq!(s.resolve(b"a..b", 0), Err(Error::Invalid));
    assert!(drain(&mut s, 0).is_empty());
    ask(&mut s, 0);
}

#[test]
fn dns_retries_then_times_out() {
    let mut s = bound(1000);
    teach(&mut s, DNS, 0);
    s.resolve(NAME, 0).unwrap();
    let t = timeline(&mut s, 0, 6500, 500);
    let times: Vec<u64> = t.iter().map(|f| f.0).collect();
    assert_eq!(times, [0, 1000, 3000]);
    // Every retry is the same question from the same port.
    assert!(t.iter().all(|f| udp(&f.1) == udp(&t[0].1)));
    assert_eq!(s.resolved(), None);
    assert!(drain(&mut s, 7000).is_empty());
    assert_eq!(s.resolved(), Some(Err(Error::Timeout)));
    ask(&mut s, 7000);
}

#[test]
fn tcp_exchange_close_and_reconnect() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    let (port, iss) = open(&mut s, 0);
    assert_eq!(s.connect(REMOTE), Err(Error::State));
    assert_eq!(s.tcp().unwrap().write(b"GET"), Ok(3));
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    let (h, data) = tcp(&f[0]);
    assert_eq!(
        (h.flags, h.seq, &data[..]),
        (PSH | ACK, iss.wrapping_add(1), &b"GET"[..])
    );
    let ack = iss.wrapping_add(4);
    s.receive(&seg(port, 5001, ack, PSH | ACK, 4096, b"hi"), 10)
        .unwrap();
    let mut buf = [0; 8];
    assert_eq!(s.tcp().unwrap().read(&mut buf), 2);
    assert_eq!(&buf[..2], b"hi");
    assert_eq!(tcp(&drain(&mut s, 10)[0]).0.ack, 5003);
    // Our FIN, the peer's ACK and FIN, then TIME-WAIT.
    s.tcp().unwrap().close();
    let (h, _) = tcp(&drain(&mut s, 20)[0]);
    assert_eq!((h.flags, h.seq), (FIN | ACK, ack));
    let ack = ack.wrapping_add(1);
    s.receive(&seg(port, 5003, ack, FIN | ACK, 4096, &[]), 30)
        .unwrap();
    assert_eq!(tcp(&drain(&mut s, 30)[0]).0.ack, 5004);
    assert_eq!(s.tcp().unwrap().state, State::TimeWait);
    assert_eq!(s.connect(REMOTE), Err(Error::State));
    assert!(drain(&mut s, 30 + TIME_WAIT - 1).is_empty());
    assert_eq!(s.tcp().unwrap().state, State::TimeWait);
    assert!(drain(&mut s, 30 + TIME_WAIT).is_empty());
    let t = s.tcp().unwrap();
    assert_eq!((t.state, t.error), (State::Closed, None));
    // The closed connection answers a late segment with RST.
    s.receive(&seg(port, 5004, ack, ACK, 4096, b"late"), 5000)
        .unwrap();
    let f = drain(&mut s, 5000);
    assert_eq!(f.len(), 1);
    let (h, _) = tcp(&f[0]);
    assert_eq!(
        (h.flags, h.seq, h.src_port, h.dst_port),
        (RST, ack, port, 80)
    );
    // Reconnect: a new port and sequence space; the old connection's segments do not fit.
    let (port2, iss2) = open(&mut s, 5000);
    assert_ne!(port2, port);
    assert_ne!(iss2, iss);
    s.receive(&seg(port, 5004, ack, ACK, 4096, b"late"), 5000)
        .unwrap();
    assert_eq!(tcp(&drain(&mut s, 5000)[0]).0.flags, RST);
    assert_eq!(s.tcp().unwrap().read(&mut buf), 0);
    assert_eq!(s.tcp().unwrap().state, State::Established);
}

#[test]
fn tcp_window_update_once_a_full_segment_fits() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    let (port, iss) = open(&mut s, 0);
    let ack = iss.wrapping_add(1);
    for k in 0..5u32 {
        s.receive(&seg(port, 5001 + k * 1460, ack, ACK, 4096, &[7; 1460]), 0)
            .unwrap();
        assert_eq!(drain(&mut s, 0).len(), 1);
    }
    let mut buf = [0; TCP_BUF];
    // 892 + 500 bytes is still less than a segment: no update yet.
    assert_eq!(s.tcp().unwrap().read(&mut buf[..500]), 500);
    assert!(drain(&mut s, 0).is_empty());
    assert_eq!(s.tcp().unwrap().read(&mut buf), 6800);
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    let (h, _) = tcp(&f[0]);
    assert_eq!(
        (h.flags, h.ack, h.window),
        (ACK, 5001 + 7300, TCP_BUF as u16)
    );
}

#[test]
fn tcp_is_not_stalled_by_echo_replies_waiting_for_arp() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    let (_, iss) = open(&mut s, 0);
    // Echo requests from absent on-link hosts fill `pending` with replies awaiting ARP.
    for k in 0..PENDING_MAX as u8 {
        s.receive(&frame_echo([10, 0, 2, 100 + k], ADDR, false, b"x"), 0)
            .unwrap();
        assert!(drain(&mut s, 0).iter().all(|f| is_arp(f)));
    }
    assert_eq!(s.tcp().unwrap().write(b"hello"), Ok(5));
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    let (h, data) = tcp(&f[0]);
    assert_eq!((h.seq, &data[..]), (iss.wrapping_add(1), &b"hello"[..]));
}

#[test]
fn tcp_asks_for_an_expired_router_while_pending_is_full() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    let (_, iss) = open(&mut s, 0);
    // The router's entry expires; then echo replies to absent hosts fill `pending`.
    assert!(drain(&mut s, ARP_TTL).is_empty());
    let mut asked = Vec::new();
    for k in 0..PENDING_MAX as u8 {
        s.receive(&frame_echo([10, 0, 2, 100 + k], ADDR, false, b"x"), ARP_TTL)
            .unwrap();
        asked.extend(drain(&mut s, ARP_TTL).iter().map(|f| arp(f).tpa));
    }
    assert!(asked.contains(&GW));
    s.receive(&frame_arp(ARP_REPLY, GW, ADDR), ARP_TTL).unwrap();
    assert_eq!(s.tcp().unwrap().write(b"hello"), Ok(5));
    let f = drain(&mut s, ARP_TTL);
    assert_eq!(f.len(), 1);
    let (h, data) = tcp(&f[0]);
    assert_eq!((h.seq, &data[..]), (iss.wrapping_add(1), &b"hello"[..]));
}

#[test]
fn tcp_peer_closes_first() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    let (port, iss) = open(&mut s, 0);
    let ack = iss.wrapping_add(1);
    s.receive(&seg(port, 5001, ack, FIN | ACK, 4096, &[]), 0)
        .unwrap();
    assert_eq!(tcp(&drain(&mut s, 0)[0]).0.ack, 5002);
    assert_eq!(s.tcp().unwrap().state, State::CloseWait);
    s.tcp().unwrap().close();
    let (h, _) = tcp(&drain(&mut s, 0)[0]);
    assert_eq!((h.flags, h.seq), (FIN | ACK, ack));
    s.receive(&seg(port, 5002, ack.wrapping_add(1), ACK, 4096, &[]), 0)
        .unwrap();
    let t = s.tcp().unwrap();
    assert_eq!((t.state, t.error), (State::Closed, None));
    // No TIME-WAIT on this side: the next connection opens at once.
    open(&mut s, 0);
}

#[test]
fn tcp_reset_by_peer_and_by_us() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    let (port, _) = open(&mut s, 0);
    // A RST off the expected sequence number is ignored (RFC 5961).
    s.receive(&seg(port, 6000, 0, RST, 0, &[]), 0).unwrap();
    assert_eq!(s.tcp().unwrap().state, State::Established);
    s.receive(&seg(port, 5001, 0, RST, 0, &[]), 0).unwrap();
    let t = s.tcp().unwrap();
    assert_eq!((t.state, t.error), (State::Closed, Some(Error::Reset)));
    assert_eq!(t.write(b"x"), Err(Error::State));
    assert!(drain(&mut s, 0).is_empty());
    // Reconnect, then abort from this side: one RST goes out.
    let (port, iss) = open(&mut s, 100);
    s.abort(100);
    let f = drain(&mut s, 100);
    assert_eq!(f.len(), 1);
    let (h, _) = tcp(&f[0]);
    assert_eq!(
        (h.flags, h.seq, h.src_port),
        (RST | ACK, iss.wrapping_add(1), port)
    );
    assert_eq!(s.tcp().unwrap().state, State::Closed);
    s.abort(100);
    assert!(drain(&mut s, 100).is_empty());
    // A refused connection: RST to the SYN.
    s.connect(REMOTE).unwrap();
    let (h, _) = tcp(&drain(&mut s, 200)[0]);
    let refuse = seg(h.src_port, 0, h.seq.wrapping_add(1), RST | ACK, 0, &[]);
    s.receive(&refuse, 200).unwrap();
    assert_eq!(s.tcp().unwrap().error, Some(Error::Reset));
    open(&mut s, 200);
}

#[test]
fn tcp_segment_for_no_connection_is_reset() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    s.receive(&seg(1234, 77, 0, SYN, 100, &[]), 0).unwrap();
    let f = drain(&mut s, 0);
    assert_eq!(f.len(), 1);
    let (h, _) = tcp(&f[0]);
    assert_eq!(
        (h.flags, h.seq, h.ack, h.src_port, h.dst_port),
        (RST | ACK, 0, 78, 1234, 80)
    );
    // A RST is never answered; a bad checksum is dropped before any state.
    s.receive(&seg(1234, 77, 0, RST, 0, &[]), 0).unwrap();
    let mut bad = seg(1234, 77, 0, SYN, 100, &[]);
    bad[40] ^= 1;
    assert_eq!(s.receive(&bad, 0), Err(Error::Checksum));
    let short = frame_ip(GW, ADDR, PROTO_TCP, &[0; 19]);
    assert_eq!(s.receive(&short, 0), Err(Error::Truncated));
    assert!(drain(&mut s, 0).is_empty());
}

#[test]
fn tcp_syn_retransmits_with_backoff_then_times_out() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    s.connect(REMOTE).unwrap();
    let t = timeline(&mut s, 0, 62000, 1000);
    let times: Vec<u64> = t.iter().map(|f| f.0).collect();
    assert_eq!(times, [0, 1000, 3000, 7000, 15000, 31000, 47000]);
    assert!(t.iter().all(|f| tcp(&f.1) == tcp(&t[0].1)));
    assert_eq!(s.tcp().unwrap().state, State::SynSent);
    drain(&mut s, 63000);
    let c = s.tcp().unwrap();
    assert_eq!((c.state, c.error), (State::Closed, Some(Error::Timeout)));
    teach(&mut s, GW, 63000); // its cache entry expired at 60 s
    open(&mut s, 63000);
}

#[test]
fn tcp_data_retransmits_with_backoff() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    let (port, iss) = open(&mut s, 0);
    s.tcp().unwrap().write(b"abc").unwrap();
    let t = timeline(&mut s, 0, 14500, 500);
    let times: Vec<u64> = t.iter().map(|f| f.0).collect();
    assert_eq!(times, [0, 1000, 3000, 7000]);
    assert!(t.iter().all(|f| tcp(&f.1).1 == b"abc"));
    // The ACK ends it.
    s.receive(&seg(port, 5001, iss.wrapping_add(4), ACK, 4096, &[]), 14500)
        .unwrap();
    assert!(timeline(&mut s, 14500, 59000, 500).is_empty());
    assert_eq!(s.tcp().unwrap().state, State::Established);
}

#[test]
fn tcp_to_a_silent_address_times_out() {
    let mut s = bound(1000);
    s.connect(([10, 0, 2, 77], 80)).unwrap();
    let t = timeline(&mut s, 0, 63000, 500);
    // Only ARP requests ever leave; each SYN is dropped when its ARP entry gives up. The
    // SYNs at 1 s and 3 s join the first entry, the five others start one each.
    assert!(t.iter().all(|f| arp(&f.1).tpa == [10, 0, 2, 77]));
    assert_eq!(t.len(), 5 * ARP_TRIES as usize);
    let c = s.tcp().unwrap();
    assert_eq!((c.state, c.error), (State::Closed, Some(Error::Timeout)));
    assert_eq!(s.connect(([224, 0, 0, 1], 80)), Err(Error::Invalid));
    assert_eq!(s.connect((GW, 0)), Err(Error::Invalid));
}

#[test]
fn tcp_buffers_are_bounded() {
    let mut s = bound(1000);
    teach(&mut s, GW, 0);
    let (port, iss) = open(&mut s, 0);
    let ack = iss.wrapping_add(1);
    // Send side: the buffer takes TCP_BUF, the wire takes the peer's window.
    assert_eq!(s.tcp().unwrap().write(&[7; 20000]), Ok(TCP_BUF));
    assert_eq!(s.tcp().unwrap().write(&[7]), Ok(0));
    let sent: usize = drain(&mut s, 0).iter().map(|f| tcp(f).1.len()).sum();
    assert_eq!(sent, 4096);
    // Receive side: six full segments offer 8760 bytes; TCP_BUF are taken.
    for k in 0..6u32 {
        s.receive(&seg(port, 5001 + k * 1460, ack, ACK, 4096, &[9; 1460]), 0)
            .unwrap();
    }
    let f = drain(&mut s, 0);
    let (h, _) = tcp(f.last().unwrap());
    assert_eq!((h.ack, h.window), (5001 + TCP_BUF as u32, 0));
    // More data at the zero window is refused and the same ACK repeats.
    s.receive(&seg(port, h.ack, ack, ACK, 4096, &[9; 100]), 0)
        .unwrap();
    let (again, _) = tcp(&drain(&mut s, 0)[0]);
    assert_eq!((again.ack, again.window), (h.ack, 0));
    let mut buf = vec![0; 10000];
    assert_eq!(s.tcp().unwrap().read(&mut buf), TCP_BUF);
    assert!(buf[..TCP_BUF].iter().all(|&b| b == 9));
    let (update, _) = tcp(&drain(&mut s, 0)[0]);
    assert_eq!((update.ack, update.window), (h.ack, TCP_BUF as u16));
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// One to three of: flip a bit, plant a boundary byte, truncate, append noise.
fn mutate(r: &mut Rng, v: &mut Vec<u8>) {
    for _ in 0..1 + r.below(3) {
        match r.below(4) {
            0 if !v.is_empty() => {
                let i = r.below(v.len());
                v[i] ^= 1 << r.below(8);
            }
            1 if !v.is_empty() => {
                let i = r.below(v.len());
                v[i] = [0, 0xff, 0xc0, 0x3f][r.below(4)];
            }
            2 => v.truncate(r.below(v.len() + 1)),
            _ => {
                for _ in 0..r.below(16) {
                    v.push(r.next() as u8);
                }
            }
        }
    }
}

/// Makes the checksum of a mutated ICMP (`proto` 1), TCP (6) or IPv4 header (0) packet
/// right again, so the mutation reaches the code behind the check.
fn fix(v: &mut [u8], proto: u8) {
    let (at, end) = match proto {
        PROTO_ICMP => (2, v.len()),
        PROTO_TCP => (16, v.len()),
        _ => (10, 20.min(v.len())),
    };
    if v.len() < at + 2 {
        return;
    }
    v[at..at + 2].fill(0);
    let n = (v.len() as u16).to_be_bytes();
    let pseudo = [GW[0], GW[1], GW[2], GW[3], 10, 0, 2, 15, 0, 6, n[0], n[1]];
    let c = match proto {
        PROTO_TCP => checksum(&[&pseudo, v]),
        _ => checksum(&[&v[..end]]),
    };
    v[at..at + 2].copy_from_slice(&c.to_be_bytes());
}

fn corpus() -> Vec<(u8, Vec<u8>)> {
    let h = TcpHdr {
        src_port: 80,
        dst_port: 50000,
        seq: 5001,
        ack: 9,
        flags: SYN | ACK,
        window: 100,
        mss: Some(1460),
    };
    let e = Echo {
        reply: false,
        id: 1,
        seq: 2,
        data: b"ping",
    };
    let dns = dns_resp(0x4242, 0x8180, &[[1, 2, 3, 4], [5, 6, 7, 8]]);
    vec![
        (PROTO_TCP, tcp_build(GW, ADDR, &h, b"payload")),
        (PROTO_ICMP, echo_build(&e)),
        (0, ipv4_build(GW, ADDR, PROTO_UDP, 1, b"data").unwrap()),
        (99, udp_build(GW, ADDR, 53, 50000, &dns).unwrap()),
        (99, dns),
        (99, dhcp_reply(DHCP_ACK, 0x1234, ADDR, 60)),
        (99, frame_arp(ARP_REQUEST, GW, ADDR)[14..].to_vec()),
        (99, frame_arp(ARP_REQUEST, GW, ADDR)),
    ]
}

#[test]
fn parsers_take_any_bytes() {
    let mut r = Rng(0x5eed_1234);
    let corpus = corpus();
    for i in 0..40000 {
        let (proto, mut v) = corpus[r.below(corpus.len())].clone();
        if i % 8 == 7 {
            v = (0..r.below(400)).map(|_| r.next() as u8).collect();
        } else {
            mutate(&mut r, &mut v);
        }
        if i % 2 == 0 {
            fix(&mut v, proto);
            if proto == 99 && v.len() >= 8 {
                v[6..8].fill(0); // "no UDP checksum", so the datagram's lengths are reached
            }
        }
        let _ = eth_parse(&v);
        let _ = arp_parse(&v);
        let _ = ipv4_parse(&v);
        let _ = echo_parse(&v);
        let _ = udp_parse(GW, ADDR, &v);
        let _ = tcp_parse(GW, ADDR, &v);
        let _ = dhcp_parse(&v, 0x1234, MAC);
        if let Ok(addrs) = dns_parse(&v, 0x4242, NAME) {
            assert!((1..=DNS_MAX_ADDRS).contains(&addrs.len()));
        }
    }
}

/// What a well-behaved network answers: ARP for every address, DHCP with a 30 s lease,
/// SYN-ACK, and one address for every DNS query.
fn serve(f: &[u8]) -> Option<Vec<u8>> {
    let e = eth_parse(f).ok()?;
    if e.ethertype == ETH_ARP {
        let a = arp_parse(e.payload).ok()?;
        return (a.op == ARP_REQUEST).then(|| frame_arp(ARP_REPLY, a.tpa, a.spa));
    }
    let i = ipv4_parse(e.payload).ok()?;
    if i.proto == PROTO_TCP {
        let (h, _) = tcp_parse(i.src, i.dst, i.payload).ok()?;
        let ack = h.seq.wrapping_add(1);
        return (h.flags == SYN).then(|| seg(h.src_port, 5000, ack, SYN | ACK, 4096, &[]));
    }
    let u = udp_parse(i.src, i.dst, i.payload).ok()?;
    if u.dst_port == 53 {
        let m = dns_resp(
            u16::from_be_bytes([u.payload[0], u.payload[1]]),
            0x8180,
            &[GW],
        );
        return Some(frame_udp((DNS, 53), (ADDR, u.src_port), &m));
    }
    let xid = u32::from_be_bytes([u.payload[4], u.payload[5], u.payload[6], u.payload[7]]);
    let kind = match u.payload[242] {
        DHCP_DISCOVER => DHCP_OFFER,
        _ => DHCP_ACK,
    };
    Some(frame_dhcp(kind, xid, 30))
}

#[test]
fn stack_survives_hostile_frames() {
    let mut r = Rng(0xfeed_5eed);
    let mut s = Stack::new(MAC, 99);
    let mut now = 0u64;
    // What the attacker has seen on the wire: local port, sequence number, query port
    // and id, DHCP transaction.
    let (mut port, mut seq, mut qport, mut qid, mut xid) = (0u16, 0u32, 0u16, 0u16, 0u32);
    let (mut bound, mut connected, mut answered) = (0, 0, 0);
    for i in 0..30000 {
        now += r.next() % 300;
        if i % 16 == 0 {
            answered += matches!(s.resolved(), Some(Ok(_))) as u32;
            let _ = s.connect(REMOTE);
            let _ = s.resolve(NAME, now);
            let _ = s.ping(GW, 1, 1, now);
            bound += s.lease().is_some() as u32;
            if let Some(t) = s.tcp() {
                connected += (t.state == State::Established) as u32;
                let _ = t.write(&[1; 3000]);
                t.read(&mut [0; 500]);
                if r.below(6) == 0 {
                    t.close();
                }
            }
            if r.below(40) == 0 {
                s.abort(now);
            }
        }
        let mut polls = 0;
        while let Some(f) = s.poll(now) {
            polls += 1;
            assert!(polls <= 200, "poll does not drain");
            assert!((60..=1514).contains(&f.len()));
            if !is_arp(&f) {
                let (_, _, proto, p) = ip(&f);
                if proto == PROTO_TCP {
                    port = u16::from_be_bytes([p[0], p[1]]);
                    seq = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
                } else if proto == PROTO_UDP && p[2..4] == [0, 53] {
                    qport = u16::from_be_bytes([p[0], p[1]]);
                    qid = u16::from_be_bytes([p[8], p[9]]);
                } else if proto == PROTO_UDP && p[2..4] == [0, 67] {
                    xid = u32::from_be_bytes([p[12], p[13], p[14], p[15]]);
                }
            }
            if r.below(4) != 0
                && let Some(reply) = serve(&f)
            {
                let _ = s.receive(&reply, now);
            }
        }
        let near = |r: &mut Rng, x: u32| x.wrapping_add(r.below(20000) as u32).wrapping_sub(10000);
        let mut f = match r.below(6) {
            0 => {
                let data = vec![3; r.below(1457)];
                let flags = r.next() as u8 & 0x1f;
                seg(
                    port,
                    near(&mut r, 5001),
                    near(&mut r, seq),
                    flags,
                    r.next() as u16,
                    &data,
                )
            }
            1 => {
                let mut m = dns_resp(qid, [0x8180, 0x8183, 0x8380][r.below(3)], &[[1, 2, 3, 4]]);
                mutate(&mut r, &mut m);
                frame_udp((DNS, 53), (ADDR, qport), &m)
            }
            2 => {
                let kind = [DHCP_OFFER, DHCP_ACK, DHCP_NAK][r.below(3)];
                let mut m = dhcp_reply(kind, xid, ADDR, r.below(40) as u32);
                if r.below(2) == 0 {
                    mutate(&mut r, &mut m);
                }
                frame_udp((GW, 67), (ALL, 68), &m)
            }
            3 => frame_arp(
                1 + r.below(2) as u16,
                [10, 0, r.below(4) as u8, r.next() as u8],
                ADDR,
            ),
            4 => frame_echo(GW, ADDR, r.below(2) == 0, &vec![5; r.below(1473)]),
            _ => (0..r.below(200)).map(|_| r.next() as u8).collect(),
        };
        if r.below(3) == 0 {
            mutate(&mut r, &mut f);
        }
        let _ = s.receive(&f, now);
    }
    // The loop reached the states it is meant to attack.
    assert!(
        bound > 100 && connected > 100 && answered > 100,
        "{bound} {connected} {answered}"
    );
}
