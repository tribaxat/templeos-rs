# AD13 IP stack: the hardware-free network stack

`klib::net` is the network stack of [issue #54](https://github.com/AMisljenovic/templeos-rs/issues/54): address configuration, IPv4, DNS and TCP, written in-house (decision I60) as a `no_std` + `alloc` module with no dependencies. It builds for the host and for `x86_64-unknown-uefi` and is tested on the host only. It is not yet a working network in the kernel: nothing in `kernel/` uses it, and no VM was run for it. The Ethernet device of [issue #53](https://github.com/AMisljenovic/templeos-rs/issues/53) is the missing half; see "What waits for the device" below.

The module does not use `klib::virtio_net` or any device code. Its boundary is one object, `Stack`: a driver hands it each received Ethernet frame (without FCS) and sends the frames it returns. Time is a millisecond counter the caller passes in; the stack never reads a clock and never waits.

## Scope

IPv4 only, over Ethernet II. `klib/src/net.rs` holds a bounded parser and a builder for each protocol, and the TCP connection; `klib/src/net/stack.rs` holds `Stack`, which joins them.

| Protocol | Reference | Kept | Refused or ignored |
|---|---|---|---|
| Ethernet II | IEEE 802.3 | Frames of 14 to 1514 bytes for this station or broadcast; builds pad to 60 | 802.3 length frames, VLAN tags, IPv6 and every other ethertype (`Unsupported`) |
| ARP | RFC 826 | Ethernet/IPv4 request and reply; a cache of 16 entries | Other hardware or protocol types; senders with a group hardware address, a non-host address or this host's own address |
| IPv4 | RFC 791, 1071 | Header checksum, total length (Ethernet padding trimmed), options skipped; builds TTL 64 with DF; on-link delivery or the lease's router | **Fragmentation is not supported**: a fragment is dropped with `Unsupported` before any protocol sees it, nothing is reassembled, and nothing larger than 1500 bytes is built. The reserved flag bit; packets not addressed to the leased address; sources that are zero, multicast, broadcast or this host |
| ICMP | RFC 792 | Echo request answered with its data; echo reply reported to `pong`; `ping` sends a request | Every other type |
| UDP | RFC 768 | Pseudo-header checksum; zero checksum accepted as absent; used by DHCP and DNS | There is no UDP interface for programs; a datagram for any other port is dropped |
| DHCP | RFC 2131, 2132 | A client: DISCOVER, OFFER, REQUEST, ACK, NAK, renewal by unicast from half the lease, expiry. Replies are checked for transaction id, client MAC and magic cookie; options 53 and 51, 54 and 1 of exactly four bytes, and the first entry of the lists 3 and 6, whose length must be a positive multiple of four | Option overload (52); broadcast rebinding (T2); an offered address no host can have; an ACK without a lease time or for another address than the one asked for |
| DNS | RFC 1035 | One recursive A/IN query at a time to the lease's server; response checks id and QR, then question name, type and class before TC or RCODE (RFC 5452 section 9.1); names compare label by label, case-insensitively; only A records owned by the asked name are collected (RFC 1035 section 7.3) | TC responses (`Unsupported`, no TCP fallback); CNAME records and records of other owners are skipped, so an answer reached only through a CNAME is `NotFound`; extended label types; AAAA |
| TCP | RFC 9293, 5961 | One active-open connection at a time, with the MSS option; a segment for no connection is answered with RST | Passive open, simultaneous open, reassembly of segments that start after the next expected byte, SACK, window scaling, timestamps, urgent data, keep-alive |

TLS, HTTPS and certificate validation are outside this module. They need the component decision that AD13 asks for and are not started.

## The interface

- `Stack::new(mac, seed)` makes the stack. `seed` feeds a xorshift generator for DHCP transaction ids, DNS ids, local ports and TCP initial sequence numbers. It is not a cryptographic generator: integration must draw the seed from entropy, because a guessable seed lets an off-path host forge replies.
- `receive(frame, now)` takes one received frame. An error names why the frame was dropped; the stack's state stays valid whatever the bytes are.
- `poll(now)` runs every timer and returns the next frame to send, one per call, until `None`. The driver calls it after each `receive` and whenever the clock has moved.
- `lease()` is the address configuration (address, mask, router, DNS server, lease time) while DHCP holds one.
- `resolve(name, now)` starts a query and `resolved()` returns its addresses or its error once.
- `connect(remote)` opens the connection and `tcp()` gives it for `write`, `read`, `close`, `state` and `error`; `abort(now)` resets it. A closed connection stays readable until the next `connect`. `Error::Reset` means the peer reset it, `Error::Timeout` that retransmission gave up, `Error::NoAddress` that the lease expired under it, and no error is a clean close.
- `ping(dst, id, seq, now)` and `pong()` are the ICMP echo client.

`connect`, `resolve` and `ping` return `Error::NoAddress` until DHCP has bound an address.

## Limits

- Frames: at most 1500 bytes of IPv4 (`MTU`); builders refuse larger payloads with `TooLong`.
- Output queue: 32 frames (`OUT_MAX`) wait for `poll`. A frame that does not fit is dropped; TCP segments are generated only while there is room, and every other sender retries on its own timer.
- ARP cache: 16 entries (`ARP_MAX`), resolved and unresolved together. A sender already in the cache is refreshed; a new one is added only when its packet is addressed to this host. A full cache evicts the entry whose deadline is nearest. A resolved entry lives 60 s after the last ARP packet from its owner. An unresolved entry sends three requests one second apart and is then removed with the packets that waited for it.
- Packets waiting for ARP: 8 (`PENDING_MAX`) over all next hops; further packets are dropped. A full queue holds back TCP segments only while the connection's own next hop is unresolved, so echo replies or resets to absent hosts cannot stall the connection.
- DHCP: DISCOVER repeats after 4 s, doubling to at most 64 s, for as long as no server answers. A REQUEST for an offer is sent four times with the same backoff (28 s after the first), then the client starts over with a new transaction. Renewal starts at half the lease, asks the leasing server by unicast with the same backoff, and at expiry the lease is dropped: the ARP cache is cleared, the connection ends with `NoAddress`, a running query answers `NoAddress`, and DISCOVER starts again.
- DHCP option walk stops at the end option or the end of the packet; an option whose length runs past the packet is `Truncated`.
- DNS names: labels 1 to 63 bytes of letters, digits and `-`, at most 255 bytes on the wire. A compression pointer must point backwards and a name may follow at most 16 pointers; otherwise `Loop`. At most 8 A records are returned. Every record length is checked against the message before use.
- DNS query: sent three times, 1 s and then 2 s apart, and `Timeout` 7 s after the first. Only a datagram from the asked server and port to the query's port is parsed; one that fails a check is dropped and the query keeps waiting.
- TCP: send and receive buffers of 8192 bytes each (`TCP_BUF`), which is also the largest advertised window. MSS 1460, or the peer's smaller value; 536 when the peer sends none. A read that reopens the receive window from less than one 1460-byte segment to at least one sends a window update at once (RFC 9293 receiver silly-window avoidance); smaller openings wait for the next ACK.
- TCP retransmission: go-back-N from the oldest unacknowledged byte. The timeout starts at 1 s and doubles up to 16 s. Six expiries without progress end the connection with `Error::Timeout`, about 63 s after the last progress. The same timer is the persist timer: a zero window lets a one-byte probe through after each expiry, so a peer that never opens its window also times out.
- TCP lifetimes: FIN-WAIT-2 ends after 30 s; TIME-WAIT after 4 s. The short TIME-WAIT is a recorded shortcut: the stack holds one connection, refuses `connect` until TIME-WAIT has ended, and gives the next connection another local port, so a late segment of the old one meets no connection and is reset. An established connection with nothing to send has no timer: it lasts until either side closes, the peer resets it or the lease expires.
- Received segments: the part before the next expected byte is trimmed and the contiguous rest is taken up to the receive window; a FIN counts only when all data before it fits and one more sequence number is free in the receive window; otherwise it is answered with the current ACK until it fits. At a zero receive window a segment carrying new data or a FIN is unacceptable (RFC 9293 section 3.10.7.4): it is dropped before its ACK, window or FIN can change any send-side state, and the current ACK goes back. A pure ACK at the next expected sequence number stays acceptable. A segment that acknowledges data never sent, or acknowledges more than 65535 bytes before the oldest unacknowledged byte (RFC 5961 section 5.2), is dropped whole, payload and FIN included, and answered with the current ACK. An older duplicate ACK is ignored while its data is still taken.
- A FIN takes a sequence number, so it waits for send window like data; the persist timer lets it through as a probe, and a window update sends it at once.
- Only an exact-sequence RST resets a synchronized connection (RFC 5961 section 3.2); the challenge ACK is omitted. In SYN-SENT, a RST counts only when it acknowledges our SYN.

## Tests

Everything runs on the host with the clock passed in; no test sleeps or reads real time.

`cargo test -p klib --lib -- net::tests` runs the unit tests of the codecs and the TCP connection: the RFC 1071 example checksum; round trips of every builder; truncated, oversized and corrupted packets of each layer; fragments and IP options; DHCP replies with a wrong xid, MAC, kind or option length; DNS pointer loops (self, forward, and a backward cycle through a label), an over-long name built with a pointer, truncated records, NXDOMAIN, truncation, mismatched questions and answers owned by another name; TCP handshake, data both ways, active, passive and simultaneous close, SYN retransmission with backoff to `Timeout`, refusal by RST, reconnection with a new ISS, go-back-N retransmission with stale and late ACKs, out-of-order, duplicate and overlapping segments (with FIN, at the window edge and across sequence wrap), zero-window handling in both directions, ACKs of unsent data, and FIN-WAIT-2 expiry.

`cargo test -p klib --test net` runs 28 tests that drive `Stack` frame by frame through its public interface:

- DHCP: the handshake and its refusals (another transaction, another MAC, an unasked ACK, an unusable address, an ACK without lease time); DISCOVER backoff at 0, 4, 12, 28, 60, 124 and 188 s; four REQUESTs and then a new transaction; NAK; renewal at half the lease with the unicast form of the message and its retry; lease expiry ending the connection and the query and rebinding afterwards; NAK while renewing.
- ARP: the reply to a request for this host, learning only from packets for this host, invalid senders, a frame for another station, request retry at 0, 1 and 2 s and then giving up, the pending bound of 8, routing an off-link address through the router, the cache bound of 16 against 100 senders, and expiry after 60 s.
- The output bound of 32 frames; ICMP echo both ways, with bad ICMP and IPv4 checksums, a fragment, a foreign destination and a broadcast source.
- DNS: a query and its answer; replies from another server, port or id; a compression loop, a truncated message and a bad UDP checksum that leave the query waiting; NXDOMAIN and TC; names that cannot be asked; retry at 0, 1 and 3 s and `Timeout` at 7 s.
- TCP through the stack: data both ways, close from this side with TIME-WAIT refusing and then allowing a reconnect on another port, close from the peer's side, reset by the peer (exact and inexact sequence number), abort from this side, a refused connection, RST for a segment of no connection, SYN and data retransmission times with backoff, a peer that never answers ARP, both buffers full, the window update after a read reopens a full segment, and a connection that keeps sending while echo replies to absent hosts fill the ARP queue.
- Mutation: `parsers_take_any_bytes` feeds 40,000 mutated or random byte strings to every parser, half of them with the checksum made right again so the mutation reaches the code behind it. `stack_survives_hostile_frames` runs 30,000 steps against a stack that keeps binding, resolving and connecting, with frames aimed at its current ports, ids and sequence numbers. Both use a fixed-seed xorshift generator, so a failure repeats. Debug builds panic on integer overflow, so these loops also check the arithmetic on length and sequence fields.

## What waits for the device

1. The device transport of issue #53 in the kernel: a driver that passes whole Ethernet frames between `klib::virtio_net` and `Stack`, the device's MAC address, a kernel clock for `now`, and an entropy source for the seed.
2. Guest acceptance under the QEMU fixture of `docs/AD13-Net-Device.md`: DHCP from the user backend, ARP to 10.0.2.2, a DNS lookup through 10.0.2.3, and a TCP exchange with a host-side server, including a forced disconnect and reconnect.
3. The modern-profile task and API boundary through which programs reach the stack; the compatibility profile keeps no networking. More than one connection or query at a time, and a UDP interface, wait for a program that needs them.
4. HTTPS, TLS and certificate validation, which need the component decision of AD13 in section 10 of the main plan.
