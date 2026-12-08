# AD13 IP stack: independent host slice

This is preparation for [issue #54](https://github.com/AMisljenovic/templeos-rs/issues/54), not a working network stack in the kernel or completion of AD13. It adds `klib::net`, a `no_std` + `alloc` module with no dependencies, which builds for the host and for `x86_64-unknown-uefi`. It does not use `klib::virtio_net` or any device code: its frame boundary is a byte slice in (an Ethernet frame without FCS, or a protocol payload) and a `Vec<u8>` out. No timer, entropy source, socket table or kernel state is touched; time is a millisecond counter passed in by the caller.

## Scope

IPv4 only, over Ethernet II. Each protocol has a bounded parser that validates lengths and checksums before returning borrowed fields, and a builder.

| Protocol | Reference | Kept | Refused or ignored |
|---|---|---|---|
| Ethernet II | IEEE 802.3 | Frames of 14 to 1514 bytes; builds pad to 60 | 802.3 length frames (`Unsupported`); VLAN tags are returned as their ethertype |
| ARP | RFC 826 | Ethernet/IPv4 request and reply | Other hardware or protocol types |
| IPv4 | RFC 791, 1071 | Header checksum, total length (Ethernet padding trimmed), options skipped; builds TTL 64 with DF | Fragments (`Unsupported`, no reassembly); the reserved flag bit |
| ICMP | RFC 792 | Echo request and reply | Every other type |
| UDP | RFC 768 | Pseudo-header checksum; zero checksum accepted as absent | |
| DHCP | RFC 2131, 2132 | DISCOVER and REQUEST builders (broadcast flag); OFFER, ACK and NAK parsing with xid, client MAC and magic cookie checks; options 53 and 51, 54 and 1 of exactly four bytes, and the first entry of the lists 3 and 6, whose length must be a positive multiple of four | Option overload (52), renewal and rebinding messages |
| DNS | RFC 1035 | Recursive A/IN query; response checks id and QR, then question name, type and class before TC or RCODE (RFC 5452 section 9.1); names compare label by label, case-insensitively; only A records owned by the asked name are collected (RFC 1035 section 7.3) | TC responses (`Unsupported`, no TCP fallback); CNAME records and records of other owners are skipped, so an answer reached only through a CNAME is `NotFound`; extended label types |
| TCP | RFC 9293, 5961 | Header codec with the MSS option; one active-open connection | Passive open, simultaneous open, reassembly of segments that start after the next expected byte, SACK, window scaling, timestamps, urgent data |

## Limits

- Frames: at most 1500 bytes of IPv4 (`MTU`); builders refuse larger payloads with `TooLong`.
- DNS names: labels 1 to 63 bytes of letters, digits and `-`, at most 255 bytes on the wire. A compression pointer must point backwards and a name may follow at most 16 pointers; otherwise `Loop`. At most 8 A records are returned. Every record length is checked against the message before use.
- DHCP option walk stops at the end option or the end of the packet; an option whose length runs past the packet is `Truncated`.
- TCP: send and receive buffers of 8192 bytes each (`TCP_BUF`), which is also the largest advertised window. MSS 1460, or the peer's smaller value; 536 when the peer sends none.
- TCP retransmission: go-back-N from the oldest unacknowledged byte. The timeout starts at 1 s and doubles up to 16 s. Six expiries without progress end the connection with `Error::Timeout`, about 63 s after the last progress. The same timer is the persist timer: a zero window lets a one-byte probe through after each expiry, so a peer that never opens its window also times out.
- TCP lifetimes: FIN-WAIT-2 ends after 30 s; TIME-WAIT after 4 s. The short TIME-WAIT is a recorded shortcut, safe only while integration does not reuse a local port within 2 MSL; a port allocator must enforce that or the constant must grow.
- Received segments: the part before the next expected byte is trimmed and the contiguous rest is taken up to the receive window; a FIN counts only when all data before it fits and one more sequence number is free in the receive window; otherwise it is answered with the current ACK until it fits. At a zero receive window a segment carrying new data or a FIN is unacceptable (RFC 9293 section 3.10.7.4): it is dropped before its ACK, window or FIN can change any send-side state, and the current ACK goes back. A pure ACK at the next expected sequence number stays acceptable. A segment that acknowledges data never sent, or acknowledges more than 65535 bytes before the oldest unacknowledged byte (RFC 5961 section 5.2), is dropped whole, payload and FIN included, and answered with the current ACK. An older duplicate ACK is ignored while its data is still taken.
- A FIN takes a sequence number, so it waits for send window like data; the persist timer lets it through as a probe, and a window update sends it at once.
- Only an exact-sequence RST resets a synchronized connection (RFC 5961 section 3.2); the challenge ACK is omitted. In SYN-SENT, a RST counts only when it acknowledges our SYN.

## TCP interface

`Tcp::connect(local, remote, iss)` creates the connection; the caller supplies the initial sequence number. `input(src, dst, segment, now)` takes one IPv4 payload; a malformed or foreign segment returns an error and changes nothing. `poll(now)` returns the next TCP segment to send, one per call, until `None`; the caller wraps each in IPv4 and Ethernet. `write`, `read`, `close` and `abort` are the user side. `state` and `error` report the outcome: `Error::Reset` when the peer reset, `Error::Timeout` when retransmission gave up, and `None` for a clean close.

## Tests

`cargo test -p klib --lib net::` runs 27 deterministic tests: the RFC 1071 example checksum; round trips of every builder; truncated, oversized and corrupted packets of each layer; fragments and IP options; DHCP replies with a wrong xid, MAC, kind or option length, including fixed-width and address-list boundaries; DNS pointer loops (self, forward, and a backward cycle through a label), an over-long name built with a pointer, truncated records, NXDOMAIN, truncation, and a same-id reply whose literal, compressed or looping question, type or class does not match before NXDOMAIN, TC or SERVFAIL, a single label holding a dot, and answers owned by another name, a suffix of the name or a one-label look-alike; TCP handshake, data both ways, active, passive and simultaneous close, SYN retransmission with backoff to `Timeout`, refusal by RST, reconnection with a new ISS that ignores the old peer's late segments, go-back-N retransmission with stale and late ACKs, out-of-order, duplicate and overlapping retransmitted segments (with FIN, at the window edge and across sequence wrap), a FIN refused at a zero or just-filled receive window while an exact RST still resets, zero-window probes that must neither move FIN-WAIT-1 nor free unacknowledged data while a pure ACK still does, ACKs of unsent data and too-old ACKs dropping payload and FIN, receive-window exhaustion and update, zero-window probing of data and FIN, and FIN-WAIT-2 expiry.

## Integration gates still open

These remain for issue #54 and are not claimed by this slice:

1. The device transport of issue #53 in the kernel: receive and transmit of whole Ethernet frames through `klib::virtio_net` once it is integrated.
2. An ARP cache with bounded size and expiry, IPv4 routing to the DHCP router, and a DHCP client state machine (retransmission, lease expiry, renewal) on top of the message codec.
3. A port allocator and connection table, an entropy source for ISS, DHCP xid, DNS ids and ephemeral ports, and a kernel clock feeding `poll`.
4. The modern-profile task and API boundary through which programs reach sockets; the compatibility profile keeps no networking.
5. Guest acceptance under the QEMU fixture of `docs/AD13-Net-Device.md`: DHCP from the user backend, ARP to 10.0.2.2, a DNS lookup through 10.0.2.3, and a TCP exchange with a host-side server, including a forced disconnect and reconnect. No VM was run for this slice.
6. HTTPS, TLS and certificate validation, which need the dependency decision of AD13 in section 10 of the main plan.
