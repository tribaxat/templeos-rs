# AD13: TLS client, wall clock and entropy

This document describes the TLS client of the modern profile (#55): what it trusts, which guarantees it gives on time and entropy, how a guest application builds with it, and how it is tested. The dependency decision is D17 and the design decision is I76, both in section 10 of [RustPort-Plan.md](RustPort-Plan.md). The network stack under it is [AD13-IP-Stack.md](AD13-IP-Stack.md); the device is [AD13-Net-Device.md](AD13-Net-Device.md).

## Status

Implemented and run in QEMU: the `tls` crate over an abstract byte transport and its host tests, the `clock_time` call (34), RDRAND entropy, the application TCP service `tcp_connect` (35) and an HTTPS run from a protected application through the virtio-net driver (`kernel/src/net.rs`, I74) to a host test server. The modern profile provides the service in release builds with `KERNEL_NET=qemu` (I119). The HTTPS fixture uses a debug build with `KERNEL_NET=qemu KERNEL_NET_CASE=https`. The release smoke checks TCP only.

## Components (D17)

D34 permits the guest panel to use the same resolved `chacha20poly1305 = 0.11.0` with default features disabled. The [slot helper](../tls/src/credentials.rs) uses XChaCha20-Poly1305 with a fresh 24-byte nonce per write and a separate random 32-byte external code as the key. Both draws use `tls::random`. Entropy failure aborts the operation. No password, verifier or automatic unlock is supported.

The authenticated header contains the six ASCII bytes `EveAPI`, a zero, version 1, account 1, a colon, the provider byte, a two-byte little-endian length and the nonce. Exactly 1–512 ciphertext bytes and a 16-byte tag follow. Unknown versions, trailing bytes, mismatched slots and authentication failures yield no key. The panel replaces one file with AD7 call 40, avoiding a close on an empty buffer after a refused append. Forget uses the same journal transaction with zero bytes. Before commit the old record survives. After commit replay restores the replacement. Every unlock reopens and authenticates the record.

The `tls` workspace crate (`tls/`) links three approved crates into guest applications; the kernel never links them.

- `rustls` 0.23.48, `no_std` with `alloc` (default features off): the TLS 1.2 and 1.3 client and the webpki certificate verifier (`rustls-webpki` 0.103.17).
- `rustls-rustcrypto` 0.1.0-pre.0 with `alloc`, `tls12` and `zeroize`: the pure-Rust RustCrypto provider. Key exchange X25519, P-256 and P-384; AES-GCM and ChaCha20-Poly1305; ECDSA, Ed25519 and RSA signature verification.
- `webpki-roots` 1.0.12: Mozilla's root store, through `tls::mozilla_roots()`.

The guest build compiles 68 crates besides `tls`; the host build adds five build-time procedural-macro crates (`curve25519-dalek-derive`, `proc-macro2`, `quote`, `syn`, `unicode-ident`) for the SIMD backend that the guest does not use. `cargo tree -p tls --target x86_64-unknown-none -e normal,build --format "{p} {l}"` prints the list with licenses. The licenses are MIT or Apache-2.0, ISC (`rustls-webpki`, `untrusted`), BSD-3-Clause (the dalek crates and `subtle`) and CDLA-Permissive-2.0 (`webpki-roots`). `Cargo.lock` also records crates of features nobody enables, such as `ring`, `serde` and `windows-sys`; none of them is compiled.

No cryptography is written in this project. If the pure-Rust provider proves inadequate, D17 allows `ring` instead, after the coordinator is told, because `ring` may need a C cross-toolchain.

## The client

`tls::config(roots, clock)` returns a client configuration; `tls::Client::connect(config, host, transport)` completes a handshake over any `tls::Transport` (`send` all bytes, `recv` at least one byte or 0 at the end of the stream). `write` sends application data in records of at most 16 KiB, `read` returns what arrived, `None` after the server's `close_notify`, and `close` sends `close_notify` and returns the transport. The client uses rustls' unbuffered connection, the API rustls offers without `std`; its buffers hold two of the largest records a server may send.

Errors are values, never panics, on everything the server sends:

- `Tls(rustls::Error)`: a failed handshake or record, certificate errors included (`InvalidCertificate` with `UnknownIssuer`, `Expired`, `NotValidForName` and the others of rustls).
- `Truncated`: the stream ended before the server's `close_notify`, during the handshake, inside a record, or after a whole record. A caller must treat data read before it as possibly incomplete.
- `Name`: the host is neither a DNS name nor an IP address.
- `Clock` and `NoEntropy`: below.
- `Io` from the transport, and `Closed` for a write after both sides closed.

Three helpers expose the provider's primitives to applications without any cryptography of this project: `tls::random(buf)` fills a buffer from the provider's random source (RDRAND in the guest, `NoEntropy` when it fails), `tls::sha256()` returns a SHA-256 context, and `tls::verify_p256(key, msg, sig)` checks an ASN.1 DER ECDSA P-256 SHA-256 signature under an uncompressed public point. AD14's remote-build adapter uses them for snapshot and artifact digests and for the signed result manifest.

A connection ends with its `Client`; a reconnect is a new `connect` with the same configuration. Without `std`, rustls keeps no session cache, so every guest connection is a full handshake; the host tests, built with `std`, may resume.

## Certificate validation

rustls' webpki verifier checks the chain to one of the given roots, every certificate's validity at the clock's time, the server's name (DNS names against the subject alternative names, IP addresses against IP entries), the server-authentication purpose and the signatures with the provider's algorithms. Applications pass `tls::mozilla_roots()`; tests pass their own root.

Limits: there is no revocation check (no CRL, no OCSP stapling requirement) and no certificate pinning. A root removed from Mozilla's store after webpki-roots 1.0.12 stays trusted until the crate is updated.

## Time

Guarantee: a configuration exists only if the clock reads a valid time at or after `tls::FLOOR`, 2026-12-01T00:00:00Z, and every certificate check reads the clock again and fails (`FailedToGetCurrentTime`) when that no longer holds. So a reset or unset clock never makes an expired certificate valid; at worst a clock that reads too early accepts a certificate that expired between `FLOOR` and the true time.

Call 34 `clock_time()` returns UTC Unix seconds from the CMOS real-time clock. The panel's local offset does not affect this call. `timer::modern_time` reads each sample under the date semaphore. Within eight attempts, `klib::date::stable_time` requires two consecutive samples with matching fields and mode. An update in progress or a busy semaphore breaks the pair. If at least two attempts remain, the kernel waits 500 microseconds outside the semaphore before retrying a busy read. This gives an update time to finish even when port reads are fast. The kernel requests at most six delays (3 ms total). Each delay also has a poll limit in case the HPET stops.

The call returns `E_IO` (-10) if a delay fails, the samples never agree or `klib::date::unix_time` rejects 12-hour mode, invalid BCD digits, out-of-range fields or an impossible date. The compatibility function `Now` can clamp invalid fields. The SDK's `tos::clock_time()` returns `Option<u64>` and supplies the clock for `tls::config`.

The panel refresh runs with interrupts masked. It requires the same matching pair but skips the refresh immediately on a busy read. It keeps the last displayed value until a later refresh succeeds. Only call 34 waits between busy reads.

Limits: the RTC is read as UTC with the years 2000 to 2255, as QEMU's default `-rtc base=utc` sets it. The RTC is as trustworthy as the host that sets it: nothing authenticates it, there is no NTP, no leap second, and no monotonic guarantee between two calls. A host clock that is wrong after `FLOOR` makes validation wrong by the same amount.

## Entropy

Guarantee: `tls::config` draws 32 bytes from the provider's random source and refuses with `NoEntropy` when it fails, before any connection exists. The provider's random source and its key-exchange key generation both use the `getrandom` crate.

Source: in the guest build, `.cargo/config.toml` sets `getrandom_backend="rdrand"`. That backend checks CPUID leaf 1 ECX bit 30 for RDRAND, rejects AMD parts known to return a constant, runs a self-test of eight reads that fails when more than two repeat the previous value (an AMD failure returns all ones), retries each read up to ten times as Intel's guide recommends, and returns an error otherwise; it never falls back to a weaker source. RDRAND reads the CPU's DRNG, an AES-CTR DRBG of NIST SP 800-90A reseeded from the hardware entropy source that RDSEED reads, so RDSEED adds nothing for this use and is not read. RDRAND and CPUID work in ring 3, so no call is needed. QEMU provides RDRAND with `-cpu max` under TCG and passes the host's through under WHPX; a CPU model without it leaves the guest without TLS.

Limits: if RDRAND fails after the configuration check, during a handshake, the provider's key exchange panics, which ends the application; it never continues with weak keys. The HPET-seeded debug generator of #53's fixture is never used for TLS. On the host, the tests use the operating system's generator through the same crate.

## The TCP service: call 35

`tcp_connect(ip, port, out)` opens a TCP connection to the IPv4 address in the low 32 bits of `ip`, big-endian, and writes two handles to `out`: a send handle and a receive handle of two new channels the process owns. The kernel relays them to the connection (`klib::net::Relay`, pumped by the modern scheduler between process slices, after `net::step`). Bytes sent on the first handle go to the peer in order; a closed send handle becomes FIN after the bytes queued before it. Bytes from the peer arrive on the second handle in messages of at most 4 KiB; after the peer's FIN, or a reset or failed connection, the receive handle reads `E_CLOSED` once the bytes before it are delivered, and after a failure sends fail too. The SDK wraps it as `tos::tcp_connect(ip, port) -> Result<[u64; 2], i64>`.

Errors: `E_RIGHTS` for a confined process launched without `LAUNCH_NET` (below); `E_IO` in a build without the network; `E_LIMIT` before the DHCP lease, while the one connection is open or in TIME-WAIT, or when the caller lacks two free handles or channels; `E_INVAL` for port 0, a port or address out of range, or an address the stack refuses (broadcast, multicast, zero, loopback). A caller passes the address; call 44 `dns_resolve` ([AD13-IP-Stack.md](AD13-IP-Stack.md)) can find it, and the certificate's name is verified either way, so a forged DNS answer cannot pass the TLS check.

Limits: `klib::net` holds one TCP connection for the whole machine, so the service carries one connection at a time, for any process; a second caller gets `E_LIMIT` and tries again, also during the 4 s TIME-WAIT after a close. The per-process limit of four connections the coordinator set is therefore never reached. A process that stops reading drops the bytes that then arrive instead of stalling the relay. The relay ends when the connection has closed in both directions; the connection then still sends what the process queued and its FIN, whichever side closed first. A process that closes both of its handles while the connection is open has its connection aborted (RST), so it cannot hold the one connection. The relay also ends when the network service ends, which closes both channels.

Confinement (AD16, I75): a process confined with `LAUNCH_CONFINE` may not connect unless its launcher also passed `LAUNCH_NET` (16), and only if the launcher itself may. `LAUNCH_NET` without `LAUNCH_CONFINE` is `E_INVAL`, since an unconfined process already may. `klib::policy::Confine::child` holds the rule and its host tests have the rows; the QEMU run does not launch a confined child.

The stack's identifiers (DHCP and DNS ids, local ports, TCP initial sequence numbers) come from a xorshift generator seeded by RDRAND in this build, which refuses to start without it; the transport cases of #53 keep their HPET fallback. The generator is not cryptographic: an observer on the path can predict later identifiers, which TLS makes harmless for the content; an off-path attacker cannot see the seed.

## Building a guest application with it

The guest build of the crate uses cargo, while applications are still linked with plain `rustc` (D15):

```sh
cargo build -p tls --release --target x86_64-unknown-none
```

`.cargo/config.toml` gives that target the code model and relocation model of D15 and the `--cfg` flags that select the RustCrypto crates' portable backends, because `x86_64-unknown-none` has no SSE and their SIMD backends do not compile there. `x86_64-unknown-uefi` has no SSE either, so it gets the same `--cfg` flags, only so that `cargo build --target x86_64-unknown-uefi` of the default members still builds `tls`; the kernel never links it. An application then passes `--extern tls=target/x86_64-unknown-none/release/libtls.rlib` and one `-L dependency=<dir>` for each `target/x86_64-unknown-none/release/build/*/*/out` directory and each `target/release/build/*/*/out` directory (cargo's per-package build layout; the second set holds the procedural macros), in addition to the usual flags of `docs/Commands.md`. A minimal application that builds a configuration links as a 1.2 MB static PIE.

## Tests

`cargo test -p tls` runs the client against a rustls server in the same process over an in-memory pipe, with the test PKI in `tls/tests/certs/` (all ECDSA P-256, regenerated by `py -I tls/tests/certs/gen.py`). Every clock is pinned, so the outcome does not depend on the date. The cases: a valid chain under two names, with TLS 1.3 and TLS 1.2 and a 40,000-byte write; a wrong host name; an expired certificate, and a valid one at a clock past its end; an untrusted issuer, Mozilla's roots and a wrong root; a clock before `FLOOR` and a failing clock; a clock that works for the configuration and fails or reads before `FLOOR` by the certificate check (`FailedToGetCurrentTime`); a failing random source; an invalid host name; a handshake cut after 0, 3, 5, 60 and 200 bytes; a record cut in its header, in its body and after a whole record without `close_notify`; a flipped content type (`InvalidContentType`) and a flipped ciphertext byte (`DecryptError`); `close_notify` and three reconnects, and a reconnect after a cut handshake. `klib`'s `date::tests::unix` checks the clock conversion, its leap years and its refusals. `heap_fits_the_guest_allocator` measures the client's peak heap for one handshake and a 4 KiB echo, counted as the SDK allocates (a whole page per allocation): 67 live allocations and 90 pages, against the SDK's 4,096-page bound. `sha256_vectors` and `p256_signatures` check the helpers: two SHA-256 vectors, a signature by the test PKI's `good` key that verifies, and refusals for another key, another message, a flipped or cut signature, bytes after the signature, a short or compressed key and a point off the curve. `klib::net`'s `relay_*` tests cover the relay's data, FIN in both directions, a full receive channel, a reader that closed and a reset connection.

`py -I tools/scripts/test_ad13_https.py` runs the acceptance in QEMU under WHPX with `-cpu host`. `tools/scripts/https_server.py` (Python standard library, its own `--selftest`) serves four modes on loopback ports from the same test PKI: good, expired, rogue (signed by the untrusted root) and cut (the response with the last 7 bytes of its last record removed, then a TCP close without `close_notify`). QEMU's user network runs with `restrict=off`, which lets the guest reach the host's loopback as 10.0.2.2; `restrict=on` refuses that, and `guestfwd` carries one connection only. The application `tools/fixtures/ad13/https.rs` trusts only the test root, reads the RTC through `clock_time`, and makes six GET requests to 10.0.2.2, all verified as `tls.test` except one: good, again (a fresh connection after the first closed), wronghost (`other.test`), expired, rogue and cut. The oracle wants `ok` twice, `NotValidForName`, `Expired`, `UnknownIssuer` and `Truncated`, the kernel's counts equal at the start and the end with no handle or channel left, every process ended, the NIC stopped, and the server's log showing what it served. The expired case is judged at the real RTC time, not a pinned clock.
