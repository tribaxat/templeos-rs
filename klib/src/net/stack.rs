//! The stack object: a driver hands every received Ethernet frame to `Stack::receive` and
//! sends what `Stack::poll` returns. It keeps a bounded ARP cache, a DHCP client, one DNS
//! query and one TCP connection at a time, and answers ICMP echo. Every queue has a fixed
//! bound; what does not fit is dropped and the protocol above retries.
use super::*;
use alloc::collections::VecDeque;

/// ARP cache entries, resolved and unresolved together.
pub const ARP_MAX: usize = 16;
/// A resolved entry is dropped this long after the last ARP packet from its owner.
pub const ARP_TTL: u64 = 60_000;
pub const ARP_RETRY: u64 = 1000;
/// Requests sent before an address counts as unreachable and its packets are dropped.
pub const ARP_TRIES: u32 = 3;
/// IPv4 packets held for an ARP reply.
pub const PENDING_MAX: usize = 8;
/// Frames waiting for `poll`.
pub const OUT_MAX: usize = 32;
/// The first DHCP retry interval; it doubles up to `DHCP_RETRY_MAX`.
pub const DHCP_RETRY: u64 = 4000;
pub const DHCP_RETRY_MAX: u64 = 64_000;
/// REQUESTs sent for one offer before the client starts over with DISCOVER.
pub const DHCP_TRIES: u32 = 4;
/// The first DNS retry interval; it doubles.
pub const DNS_RETRY: u64 = 1000;
/// Queries sent before `Error::Timeout`, 7 s after the first.
pub const DNS_TRIES: u32 = 3;

const BROADCAST: Ip = [255; 4];
const BROADCAST_MAC: Mac = [0xff; 6];

/// A unicast address a host can have.
fn usable(ip: Ip) -> bool {
    ip[0] != 0 && ip[0] < 224
}

struct ArpEntry {
    ip: Ip,
    /// `None` while a request is out.
    mac: Option<Mac>,
    /// Expiry when resolved, the next request otherwise.
    at: u64,
    tries: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Dhcp {
    Selecting,
    Requesting,
    Bound,
    Renewing,
}

struct Query {
    name: Vec<u8>,
    id: u16,
    port: u16,
    at: u64,
    wait: u64,
    tries: u32,
}

pub struct Stack {
    mac: Mac,
    rng: u64,
    ip_id: u16,
    out: VecDeque<Vec<u8>>,
    arp: Vec<ArpEntry>,
    /// Next hop and IPv4 packet.
    pending: Vec<(Ip, Vec<u8>)>,
    dhcp: Dhcp,
    xid: u32,
    /// The offer while requesting, the lease while bound or renewing.
    offer: Lease,
    /// The next DHCP send; while bound, the start of renewal (half the lease).
    dhcp_at: u64,
    dhcp_wait: u64,
    dhcp_tries: u32,
    expiry: u64,
    query: Option<Query>,
    answer: Option<Result<Vec<Ip>, Error>>,
    tcp: Option<Tcp>,
    pong: Option<(Ip, u16, u16)>,
}

impl Stack {
    /// `mac` is the device's address. `seed` feeds the generator of DHCP transaction ids,
    /// DNS ids, local ports and TCP initial sequence numbers; integration draws it from
    /// entropy, because a guessable seed lets an off-path host forge replies. The first
    /// `poll` sends a DHCP DISCOVER.
    pub fn new(mac: Mac, seed: u64) -> Stack {
        let mut s = Stack {
            mac,
            rng: seed | 1,
            ip_id: 0,
            out: VecDeque::new(),
            arp: Vec::new(),
            pending: Vec::new(),
            dhcp: Dhcp::Selecting,
            xid: 0,
            offer: Lease::default(),
            dhcp_at: 0,
            dhcp_wait: DHCP_RETRY,
            dhcp_tries: 0,
            expiry: 0,
            query: None,
            answer: None,
            tcp: None,
            pong: None,
        };
        s.xid = s.rand();
        s
    }

    /// xorshift64; not a cryptographic generator.
    fn rand(&mut self) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 32) as u32
    }

    fn port(&mut self) -> u16 {
        49152 + (self.rand() % 16384) as u16
    }

    /// The address configuration, once DHCP has bound one and until it expires.
    pub fn lease(&self) -> Option<Lease> {
        matches!(self.dhcp, Dhcp::Bound | Dhcp::Renewing).then_some(self.offer)
    }

    /// Takes one received Ethernet frame (no FCS). An error describes a frame that was
    /// dropped; it never leaves the stack in a bad state.
    pub fn receive(&mut self, frame: &[u8], now: u64) -> Result<(), Error> {
        let e = eth_parse(frame)?;
        if e.dst != self.mac && e.dst != BROADCAST_MAC {
            return Ok(());
        }
        match e.ethertype {
            ETH_ARP => self.arp_input(e.payload, now),
            ETH_IPV4 => self.ip_input(e.payload, now),
            _ => Err(Error::Unsupported),
        }
    }

    /// Runs the timers and returns the next frame to send. Call it until it returns
    /// `None`, after every `receive` and whenever the clock has moved.
    pub fn poll(&mut self, now: u64) -> Option<Vec<u8>> {
        self.dhcp_poll(now);
        self.dns_poll(now);
        self.tcp_poll(now);
        self.arp_poll(now);
        self.out.pop_front()
    }

    fn frame(&mut self, dst: Mac, ethertype: u16, payload: &[u8]) {
        if self.out.len() < OUT_MAX
            && let Ok(f) = eth_build(dst, self.mac, ethertype, payload)
        {
            self.out.push_back(f);
        }
    }

    /// Routes one IPv4 packet: broadcast, on-link, or through the lease's router. A packet
    /// whose next hop is not in the ARP cache waits in `pending`, or is dropped when that
    /// is full.
    fn send_ip(&mut self, src: Ip, dst: Ip, proto: u8, payload: &[u8], now: u64) {
        self.ip_id = self.ip_id.wrapping_add(1);
        let Ok(packet) = ipv4_build(src, dst, proto, self.ip_id, payload) else {
            return;
        };
        if dst == BROADCAST {
            return self.frame(BROADCAST_MAC, ETH_IPV4, &packet);
        }
        let Some(hop) = self.hop(dst) else {
            return;
        };
        match self.arp.iter().find(|e| e.ip == hop).map(|e| e.mac) {
            Some(Some(mac)) => self.frame(mac, ETH_IPV4, &packet),
            known => {
                if known.is_none() {
                    self.arp_insert(hop, None, now);
                }
                if self.pending.len() < PENDING_MAX {
                    self.pending.push((hop, packet));
                }
            }
        }
    }

    /// The next hop toward `dst`: `dst` itself when on-link, else the lease's router.
    fn hop(&self, dst: Ip) -> Option<Ip> {
        match self.lease() {
            Some(l) if (0..4).all(|i| (dst[i] ^ l.addr[i]) & l.mask[i] == 0) => Some(dst),
            Some(l) if usable(l.router) => Some(l.router),
            _ => None,
        }
    }

    fn send_udp(&mut self, src: (Ip, u16), dst: (Ip, u16), payload: &[u8], now: u64) {
        if let Ok(u) = udp_build(src.0, dst.0, src.1, dst.1, payload) {
            self.send_ip(src.0, dst.0, PROTO_UDP, &u, now);
        }
    }

    /// A full cache evicts the entry whose deadline is nearest, with its waiting packets.
    fn arp_insert(&mut self, ip: Ip, mac: Option<Mac>, at: u64) {
        if self.arp.len() >= ARP_MAX
            && let Some(i) = (0..self.arp.len()).min_by_key(|&i| self.arp[i].at)
        {
            let old = self.arp.swap_remove(i).ip;
            self.pending.retain(|p| p.0 != old);
        }
        self.arp.push(ArpEntry {
            ip,
            mac,
            at,
            tries: 0,
        });
    }

    fn arp_send(&mut self, op: u16, dst: Mac, tha: Mac, tpa: Ip) {
        let p = arp_build(&Arp {
            op,
            sha: self.mac,
            spa: self.lease().map_or([0; 4], |l| l.addr),
            tha,
            tpa,
        });
        self.frame(dst, ETH_ARP, &p);
    }

    fn arp_poll(&mut self, now: u64) {
        let mut i = 0;
        while i < self.arp.len() {
            let e = &mut self.arp[i];
            if now < e.at {
                i += 1;
            } else if e.mac.is_some() || e.tries >= ARP_TRIES {
                let ip = self.arp.swap_remove(i).ip;
                self.pending.retain(|p| p.0 != ip);
            } else {
                e.tries += 1;
                e.at = now.saturating_add(ARP_RETRY);
                let tpa = e.ip;
                self.arp_send(ARP_REQUEST, BROADCAST_MAC, [0; 6], tpa);
                i += 1;
            }
        }
    }

    /// RFC 826: a sender already in the cache is refreshed; a new one is added only when
    /// the packet is for this host, so broadcast traffic cannot fill the cache.
    fn arp_input(&mut self, p: &[u8], now: u64) -> Result<(), Error> {
        let a = arp_parse(p)?;
        let Some(l) = self.lease() else {
            return Ok(());
        };
        if a.sha == self.mac || a.sha[0] & 1 != 0 || !usable(a.spa) || a.spa == l.addr {
            return Err(Error::Invalid);
        }
        let at = now.saturating_add(ARP_TTL);
        if let Some(e) = self.arp.iter_mut().find(|e| e.ip == a.spa) {
            e.mac = Some(a.sha);
            e.at = at;
        } else if a.tpa == l.addr {
            self.arp_insert(a.spa, Some(a.sha), at);
        } else {
            return Ok(());
        }
        let mut i = 0;
        while i < self.pending.len() {
            if self.pending[i].0 == a.spa {
                let packet = self.pending.remove(i).1;
                self.frame(a.sha, ETH_IPV4, &packet);
            } else {
                i += 1;
            }
        }
        if a.op == ARP_REQUEST && a.tpa == l.addr {
            self.arp_send(ARP_REPLY, a.sha, a.sha, a.spa);
        }
        Ok(())
    }

    fn ip_input(&mut self, p: &[u8], now: u64) -> Result<(), Error> {
        let ip = ipv4_parse(p)?;
        let udp = match ip.proto {
            PROTO_UDP => Some(udp_parse(ip.src, ip.dst, ip.payload)?),
            _ => None,
        };
        // DHCP replies arrive before this host has an address, so they pass by port; the
        // transaction id and client MAC are checked in `dhcp_parse`.
        if let Some(u) = &udp
            && (u.src_port, u.dst_port) == (DHCP_SERVER_PORT, DHCP_CLIENT_PORT)
        {
            return self.dhcp_input(u.payload, now);
        }
        let Some(l) = self.lease() else {
            return Ok(());
        };
        if ip.dst != l.addr || !usable(ip.src) || ip.src == l.addr {
            return Ok(());
        }
        match (ip.proto, udp) {
            (PROTO_ICMP, _) => {
                let e = echo_parse(ip.payload)?;
                if e.reply {
                    self.pong = Some((ip.src, e.id, e.seq));
                } else {
                    let r = echo_build(&Echo { reply: true, ..e });
                    self.send_ip(l.addr, ip.src, PROTO_ICMP, &r, now);
                }
                Ok(())
            }
            (_, Some(u)) => self.dns_input(ip.src, &u),
            (PROTO_TCP, _) => self.tcp_input(ip.src, ip.dst, ip.payload, now),
            _ => Err(Error::Unsupported),
        }
    }

    /// Back to DISCOVER with a new transaction.
    fn dhcp_restart(&mut self, now: u64) {
        self.dhcp = Dhcp::Selecting;
        self.xid = self.rand();
        self.dhcp_at = now;
        self.dhcp_wait = DHCP_RETRY;
        self.dhcp_tries = 0;
    }

    /// The lease is gone: everything that used its address ends with `NoAddress`.
    fn lease_lost(&mut self, now: u64) {
        self.dhcp_restart(now);
        self.arp.clear();
        self.pending.clear();
        if let Some(t) = &mut self.tcp
            && t.state != State::Closed
        {
            t.fail(Error::NoAddress);
        }
        if self.query.take().is_some() {
            self.answer = Some(Err(Error::NoAddress));
        }
    }

    /// DISCOVER repeats for as long as no server answers, at most every
    /// `DHCP_RETRY_MAX`. Renewal asks the leasing server by unicast from half the lease
    /// until it expires; there is no broadcast rebinding step.
    fn dhcp_poll(&mut self, now: u64) {
        if self.lease().is_some() && now >= self.expiry {
            self.lease_lost(now);
        }
        if now < self.dhcp_at {
            return;
        }
        match self.dhcp {
            Dhcp::Bound => {
                self.dhcp = Dhcp::Renewing;
                self.xid = self.rand();
                self.dhcp_wait = DHCP_RETRY;
            }
            Dhcp::Requesting if self.dhcp_tries >= DHCP_TRIES => self.dhcp_restart(now),
            _ => {}
        }
        let (xid, mac, o) = (self.xid, self.mac, self.offer);
        let (msg, src, dst) = match self.dhcp {
            Dhcp::Selecting => (dhcp_discover(xid, mac), [0; 4], BROADCAST),
            Dhcp::Requesting => (dhcp_request(xid, mac, o.addr, o.server), [0; 4], BROADCAST),
            _ => (dhcp_renew(xid, mac, o.addr), o.addr, o.server),
        };
        self.dhcp_tries += 1;
        self.dhcp_at = now.saturating_add(self.dhcp_wait);
        self.dhcp_wait = (self.dhcp_wait * 2).min(DHCP_RETRY_MAX);
        self.send_udp((src, DHCP_CLIENT_PORT), (dst, DHCP_SERVER_PORT), &msg, now);
    }

    fn dhcp_input(&mut self, p: &[u8], now: u64) -> Result<(), Error> {
        let mut l = dhcp_parse(p, self.xid, self.mac)?;
        // No mask (or a zero one) would put every address on-link; take /32 so the
        // router carries everything else.
        if l.mask == [0; 4] {
            l.mask = [255; 4];
        }
        // Only the chosen server may answer a REQUEST (RFC 2131 4.3.2), or end a lease.
        let ours = l.server == self.offer.server;
        match (self.dhcp, l.kind) {
            (Dhcp::Selecting, DHCP_OFFER) if usable(l.addr) => {
                self.offer = l;
                self.dhcp = Dhcp::Requesting;
                self.dhcp_at = now;
                self.dhcp_wait = DHCP_RETRY;
                self.dhcp_tries = 0;
            }
            (Dhcp::Requesting | Dhcp::Renewing, DHCP_ACK)
                if l.addr == self.offer.addr
                    && l.secs > 0
                    && (ours || self.dhcp == Dhcp::Renewing) =>
            {
                let ms = l.secs as u64 * 1000;
                self.offer = l;
                self.dhcp = Dhcp::Bound;
                self.dhcp_at = now.saturating_add(ms / 2);
                self.expiry = now.saturating_add(ms);
            }
            (Dhcp::Requesting, DHCP_NAK) if ours => self.dhcp_restart(now),
            (Dhcp::Renewing, DHCP_NAK) if ours => self.lease_lost(now),
            _ => return Err(Error::Invalid),
        }
        Ok(())
    }

    /// Starts an A query for `name` at the lease's DNS server. One query runs at a time;
    /// `resolved` returns its outcome.
    pub fn resolve(&mut self, name: &[u8], now: u64) -> Result<(), Error> {
        if !self.lease().is_some_and(|l| usable(l.dns)) {
            return Err(Error::NoAddress);
        }
        if self.query.is_some() {
            return Err(Error::State);
        }
        dns_query(0, name)?;
        self.answer = None;
        self.query = Some(Query {
            name: name.to_vec(),
            id: self.rand() as u16,
            port: self.port(),
            at: now,
            wait: DNS_RETRY,
            tries: 0,
        });
        Ok(())
    }

    /// The finished query's addresses or error, once: `NotFound`, `Unsupported` for a
    /// truncated response, `Timeout`, or `NoAddress` when the lease expired meanwhile.
    pub fn resolved(&mut self) -> Option<Result<Vec<Ip>, Error>> {
        self.answer.take()
    }

    /// Drops the running query and an answer nobody took, so `resolve` can start another; a
    /// late response then finds no query.
    pub fn cancel_resolve(&mut self) {
        self.query = None;
        self.answer = None;
    }

    fn dns_poll(&mut self, now: u64) {
        let Some(q) = &mut self.query else {
            return;
        };
        if now < q.at {
            return;
        }
        if q.tries >= DNS_TRIES {
            self.query = None;
            self.answer = Some(Err(Error::Timeout));
            return;
        }
        q.tries += 1;
        q.at = now.saturating_add(q.wait);
        q.wait *= 2;
        let (port, msg) = (q.port, dns_query(q.id, &q.name));
        if let Ok(m) = msg {
            let l = self.offer;
            self.send_udp((l.addr, port), (l.dns, DNS_PORT), &m, now);
        }
    }

    /// Only a datagram from the asked server and port to the query's port is parsed. A
    /// response that fails its checks is dropped and the query keeps waiting.
    fn dns_input(&mut self, src: Ip, u: &Udp) -> Result<(), Error> {
        let q = self.query.as_ref().ok_or(Error::Unsupported)?;
        if src != self.offer.dns || u.src_port != DNS_PORT || u.dst_port != q.port {
            return Err(Error::Unsupported);
        }
        match dns_parse(u.payload, q.id, &q.name) {
            r @ (Ok(_) | Err(Error::NotFound | Error::Unsupported)) => {
                self.query = None;
                self.answer = Some(r);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Opens the TCP connection to `remote` from a fresh local port. `Error::State` while
    /// the previous connection is not `Closed`, TIME-WAIT included.
    pub fn connect(&mut self, remote: (Ip, u16)) -> Result<(), Error> {
        let l = self.lease().ok_or(Error::NoAddress)?;
        if !usable(remote.0) || remote.1 == 0 {
            return Err(Error::Invalid);
        }
        let mut port = self.port();
        if let Some(t) = &self.tcp {
            if t.state != State::Closed {
                return Err(Error::State);
            }
            if t.local.1 == port {
                port ^= 1; // late segments of the old connection must not match
            }
        }
        let iss = self.rand();
        self.tcp = Some(Tcp::connect((l.addr, port), remote, iss));
        Ok(())
    }

    /// The connection, for `write`, `read`, `close`, `state` and `error`. It stays after
    /// it closes, so its last data and error can be read, until the next `connect`.
    /// Abort through `Stack::abort`, which also sends the RST.
    pub fn tcp(&mut self) -> Option<&mut Tcp> {
        self.tcp.as_mut()
    }

    /// Resets the connection at once.
    pub fn abort(&mut self, now: u64) {
        if let Some(t) = &mut self.tcp {
            let (src, dst) = (t.local.0, t.remote.0);
            if let Some(rst) = t.abort() {
                self.send_ip(src, dst, PROTO_TCP, &rst, now);
            }
        }
    }

    fn tcp_poll(&mut self, now: u64) {
        // `Tcp::poll` counts a segment as sent, so it runs only while there is room. A full
        // `pending` stops it only while its own hop is unresolved, so other traffic waiting
        // for ARP (echo replies or RSTs to spoofed sources) cannot stall the connection.
        // The hop's ARP request starts here then, since no packet of its own can wait.
        while self.out.len() < OUT_MAX {
            let Some(t) = self.tcp.as_ref().filter(|t| t.state != State::Closed) else {
                return;
            };
            let hop = self.hop(t.remote.0);
            let entry = hop.and_then(|h| self.arp.iter().find(|e| e.ip == h).map(|e| e.mac));
            if !matches!(entry, Some(Some(_))) && self.pending.len() >= PENDING_MAX {
                if let (Some(h), None) = (hop, entry) {
                    self.arp_insert(h, None, now);
                }
                return;
            }
            let Some(t) = &mut self.tcp else {
                return;
            };
            let Some(seg) = t.poll(now) else {
                return;
            };
            let (src, dst) = (t.local.0, t.remote.0);
            self.send_ip(src, dst, PROTO_TCP, &seg, now);
        }
    }

    fn tcp_input(&mut self, src: Ip, dst: Ip, seg: &[u8], now: u64) -> Result<(), Error> {
        let (h, data) = tcp_parse(src, dst, seg)?;
        if let Some(t) = &mut self.tcp
            && t.state != State::Closed
            && t.remote == (src, h.src_port)
            && t.local.1 == h.dst_port
        {
            return t.input(src, dst, seg, now);
        }
        // RFC 9293 3.10.7.1: a segment for no connection is answered with RST, unless it
        // is one itself.
        if h.flags & RST == 0 {
            let len = data.len() as u32 + (h.flags & SYN != 0) as u32 + (h.flags & FIN != 0) as u32;
            let (seq, ack, flags) = match h.flags & ACK {
                0 => (0, h.seq.wrapping_add(len), RST | ACK),
                _ => (h.ack, 0, RST),
            };
            let r = TcpHdr {
                src_port: h.dst_port,
                dst_port: h.src_port,
                seq,
                ack,
                flags,
                window: 0,
                mss: None,
            };
            self.send_ip(dst, src, PROTO_TCP, &tcp_build(dst, src, &r, &[]), now);
        }
        Ok(())
    }

    /// Sends an ICMP echo request; `pong` reports the reply.
    pub fn ping(&mut self, dst: Ip, id: u16, seq: u16, now: u64) -> Result<(), Error> {
        let l = self.lease().ok_or(Error::NoAddress)?;
        let p = echo_build(&Echo {
            reply: false,
            id,
            seq,
            data: &[],
        });
        self.send_ip(l.addr, dst, PROTO_ICMP, &p, now);
        Ok(())
    }

    /// Source, id and sequence number of the last echo reply received, once.
    pub fn pong(&mut self) -> Option<(Ip, u16, u16)> {
        self.pong.take()
    }
}
