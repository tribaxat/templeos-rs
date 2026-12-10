//! The TLS client against a rustls server in the same process, over an in-memory pipe, with the
//! test PKI of `certs/` (regenerate with `certs/gen.py`). Every clock is pinned, so the results
//! do not depend on today's date.
use rustls::crypto::{CryptoProvider, GetRandomFailed, SecureRandom};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{CertificateError, RootCertStore, ServerConfig, ServerConnection};
use std::cell::Cell;
use std::io::{Read, Write};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use tls::{Client, Error, Transport};

/// Counts the client's heap use on this thread while `on` is set, as the guest SDK's
/// allocator would see it: one mapping of whole 4 KiB pages per allocation.
struct Counting;

#[derive(Clone, Copy, Default)]
struct Use {
    on: bool,
    live: usize,
    pages: usize,
    peak_live: usize,
    peak_pages: usize,
}

thread_local! {
    static USE: Cell<Use> = const { Cell::new(Use { on: false, live: 0, pages: 0, peak_live: 0, peak_pages: 0 }) };
}

fn count(size: usize, add: bool) {
    let _ = USE.try_with(|c| {
        let mut u = c.get();
        if !u.on {
            return;
        }
        let pages = size.max(1).div_ceil(4096);
        if add {
            u.live += 1;
            u.pages += pages;
            u.peak_live = u.peak_live.max(u.live);
            u.peak_pages = u.peak_pages.max(u.pages);
        } else {
            u.live = u.live.saturating_sub(1);
            u.pages = u.pages.saturating_sub(pages);
        }
        c.set(u);
    });
}

/// Turns counting on or off for this thread; returns the previous setting.
fn counting(on: bool) -> bool {
    USE.with(|c| {
        let mut u = c.get();
        let was = u.on;
        u.on = on;
        c.set(u);
        was
    })
}

// SAFETY: every call is passed to the system allocator unchanged; only counters change.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        count(l.size(), true);
        // SAFETY: the caller's layout, as `GlobalAlloc::alloc` requires.
        unsafe { std::alloc::System.alloc(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        count(l.size(), false);
        // SAFETY: `p` came from `alloc` with `l`.
        unsafe { std::alloc::System.dealloc(p, l) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const CA: &[u8] = include_bytes!("certs/ca.der");
const OTHER_CA: &[u8] = include_bytes!("certs/other_ca.der");

/// 2027-01-01, inside every test certificate's window except expired's.
fn y2027() -> Option<u64> {
    Some(1_798_761_600)
}

/// 2040-01-01, after every leaf expired.
fn y2040() -> Option<u64> {
    Some(2_208_988_800)
}

/// 2020-01-01, before the floor: an RTC that lost its setting.
fn y2020() -> Option<u64> {
    Some(1_577_836_800)
}

fn no_clock() -> Option<u64> {
    None
}

fn roots(der: &[u8]) -> RootCertStore {
    let mut r = RootCertStore::empty();
    r.add(CertificateDer::from(der.to_vec())).unwrap();
    r
}

fn server(leaf: &str, tls12_only: bool) -> Arc<ServerConfig> {
    let cert = std::fs::read(format!(
        "{}/tests/certs/{leaf}.der",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let key = std::fs::read(format!(
        "{}/tests/certs/{leaf}_key.der",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let b = ServerConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()));
    let b = if tls12_only {
        b.with_protocol_versions(&[&rustls::version::TLS12])
    } else {
        b.with_safe_default_protocol_versions()
    };
    let cfg = b
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
        )
        .unwrap();
    Arc::new(cfg)
}

/// What the pipe does to the bytes it delivers to the client.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// End the stream after this many more bytes, without close_notify.
    CutAfter(usize),
    /// Flip the bits of the byte at this index of the next delivery.
    Flip(usize),
}

/// The client's transport: a rustls server that echoes what it reads, and closes with
/// close_notify when it reads `bye`.
struct Pipe {
    srv: ServerConnection,
    to_client: Vec<u8>,
    fault: Rc<Cell<Fault>>,
}

impl Pipe {
    fn new(cfg: Arc<ServerConfig>) -> (Self, Rc<Cell<Fault>>) {
        let fault = Rc::new(Cell::new(Fault::None));
        let p = Pipe {
            srv: ServerConnection::new(cfg).unwrap(),
            to_client: Vec::new(),
            fault: fault.clone(),
        };
        (p, fault)
    }
}

impl Transport for Pipe {
    fn send(&mut self, data: &[u8]) -> Result<(), Error> {
        // The server's heap use is not the client's.
        let was = counting(false);
        let r = self.serve(data);
        counting(was);
        r
    }

    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let was = counting(false);
        let r = self.deliver(buf);
        counting(was);
        r
    }
}

impl Pipe {
    fn serve(&mut self, mut data: &[u8]) -> Result<(), Error> {
        while !data.is_empty() {
            self.srv.read_tls(&mut data).map_err(|_| Error::Io)?;
            // A rejected client leaves only the server's alert to deliver.
            if self.srv.process_new_packets().is_err() {
                break;
            }
        }
        let mut got = Vec::new();
        let _ = self.srv.reader().read_to_end(&mut got);
        if got.ends_with(b"bye") {
            self.srv.send_close_notify();
        } else if !got.is_empty() {
            self.srv.writer().write_all(&got).unwrap();
        }
        while self.srv.wants_write() {
            self.srv
                .write_tls(&mut self.to_client)
                .map_err(|_| Error::Io)?;
        }
        Ok(())
    }

    fn deliver(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let mut n = buf.len().min(self.to_client.len());
        match self.fault.get() {
            Fault::CutAfter(left) => {
                n = n.min(left);
                self.fault.set(Fault::CutAfter(left - n));
            }
            Fault::Flip(i) if i < n => {
                self.to_client[i] ^= 0xff;
                self.fault.set(Fault::None);
            }
            _ => {}
        }
        buf[..n].copy_from_slice(&self.to_client[..n]);
        self.to_client.drain(..n);
        Ok(n)
    }
}

fn cert_error(r: Result<Client<Pipe>, Error>) -> CertificateError {
    match r {
        Err(Error::Tls(rustls::Error::InvalidCertificate(e))) => e,
        Err(e) => panic!("not a certificate error: {e:?}"),
        Ok(_) => panic!("connected"),
    }
}

fn connect(leaf: &str, host: &str, clock: fn() -> Option<u64>) -> Result<Client<Pipe>, Error> {
    let cfg = tls::config(roots(CA), clock)?;
    Client::connect(cfg, host, Pipe::new(server(leaf, false)).0)
}

fn echo(c: &mut Client<Pipe>, msg: &[u8]) {
    c.write(msg).unwrap();
    let mut got = Vec::new();
    while got.len() < msg.len() {
        got.extend(c.read().unwrap().expect("data"));
    }
    assert_eq!(got, msg);
}

#[test]
fn valid_chain_and_names() {
    for host in ["tls.test", "www.tls.test"] {
        let mut c = connect("good", host, y2027).unwrap();
        echo(&mut c, b"hello");
        c.close().unwrap();
    }
}

#[test]
fn tls12_and_large_writes() {
    let cfg = tls::config(roots(CA), y2027).unwrap();
    let mut c = Client::connect(cfg, "tls.test", Pipe::new(server("good", true)).0).unwrap();
    // Three records' worth, one write.
    let big: Vec<u8> = (0..40_000u32).map(|i| i as u8).collect();
    echo(&mut c, &big);
}

#[test]
fn wrong_host() {
    let e = cert_error(connect("good", "other.test", y2027));
    assert!(
        matches!(
            e,
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        ),
        "{e:?}"
    );
}

#[test]
fn expired() {
    let e = cert_error(connect("expired", "tls.test", y2027));
    assert!(
        matches!(
            e,
            CertificateError::Expired | CertificateError::ExpiredContext { .. }
        ),
        "{e:?}"
    );
    // A valid certificate fails once the clock passes its end.
    let e = cert_error(connect("good", "tls.test", y2040));
    assert!(
        matches!(
            e,
            CertificateError::Expired | CertificateError::ExpiredContext { .. }
        ),
        "{e:?}"
    );
}

#[test]
fn untrusted_issuer() {
    assert_eq!(
        cert_error(connect("rogue", "tls.test", y2027)),
        CertificateError::UnknownIssuer
    );
    // Mozilla's roots do not hold the test CA, and trusting the other CA does not help either.
    let cfg = tls::config(tls::mozilla_roots(), y2027).unwrap();
    let r = Client::connect(cfg, "tls.test", Pipe::new(server("good", false)).0);
    assert_eq!(cert_error(r), CertificateError::UnknownIssuer);
    let cfg = tls::config(roots(OTHER_CA), y2027).unwrap();
    let r = Client::connect(cfg, "tls.test", Pipe::new(server("good", false)).0);
    assert_eq!(cert_error(r), CertificateError::UnknownIssuer);
    assert!(tls::mozilla_roots().len() > 100);
}

#[test]
fn clock_refused() {
    assert_eq!(tls::config(roots(CA), y2020).err(), Some(Error::Clock));
    assert_eq!(tls::config(roots(CA), no_clock).err(), Some(Error::Clock));
}

#[derive(Debug)]
struct NoRandom;

impl SecureRandom for NoRandom {
    fn fill(&self, _: &mut [u8]) -> Result<(), GetRandomFailed> {
        Err(GetRandomFailed)
    }
}

#[test]
fn entropy_refused() {
    let p = CryptoProvider {
        secure_random: &NoRandom,
        ..rustls_rustcrypto::provider()
    };
    assert_eq!(
        tls::config_with(p, roots(CA), y2027).err(),
        Some(Error::NoEntropy)
    );
}

#[test]
fn bad_name() {
    let cfg = tls::config(roots(CA), y2027).unwrap();
    let r = Client::connect(cfg, "not a name", Pipe::new(server("good", false)).0);
    assert_eq!(r.err(), Some(Error::Name));
}

#[test]
fn truncated_handshake() {
    let cfg = tls::config(roots(CA), y2027).unwrap();
    for cut in [0, 3, 5, 60, 200] {
        let (p, fault) = Pipe::new(server("good", false));
        fault.set(Fault::CutAfter(cut));
        assert_eq!(
            Client::connect(cfg.clone(), "tls.test", p).err(),
            Some(Error::Truncated),
            "cut {cut}"
        );
    }
}

#[test]
fn truncated_records() {
    // A record cut inside its header, inside its body, and a stream ending after a whole
    // record but without close_notify.
    for (cut, whole) in [(3, false), (12, false), (5 + 5 + 17, true)] {
        let (p, fault) = Pipe::new(server("good", false));
        let mut c = Client::connect(tls::config(roots(CA), y2027).unwrap(), "tls.test", p).unwrap();
        // Drain the server's session tickets, which follow the handshake.
        c.write(b"x").unwrap();
        assert_eq!(c.read().unwrap().as_deref(), Some(&b"x"[..]));
        fault.set(Fault::CutAfter(cut));
        c.write(b"hello").unwrap();
        if whole {
            assert_eq!(c.read().unwrap().as_deref(), Some(&b"hello"[..]));
        }
        assert_eq!(c.read().err(), Some(Error::Truncated), "cut {cut}");
    }
}

#[test]
fn tampered_record() {
    // The next record's content type, then a byte of its ciphertext.
    for i in [0, 10] {
        let (p, fault) = Pipe::new(server("good", false));
        let mut c = Client::connect(tls::config(roots(CA), y2027).unwrap(), "tls.test", p).unwrap();
        echo(&mut c, b"x");
        fault.set(Fault::Flip(i));
        c.write(b"hello").unwrap();
        let want = if i == 0 {
            // TLS 1.3 records carry application data as type 23; anything else is refused.
            rustls::Error::InvalidMessage(rustls::InvalidMessage::InvalidContentType)
        } else {
            rustls::Error::DecryptError
        };
        assert_eq!(c.read().err(), Some(Error::Tls(want)), "byte {i}");
    }
}

/// What `late_clock` reads: 0 a good time, 1 nothing, 2 a time before the floor.
static LATE: AtomicU8 = AtomicU8::new(0);

fn late_clock() -> Option<u64> {
    match LATE.load(Ordering::SeqCst) {
        0 => y2027(),
        1 => None,
        _ => y2020(),
    }
}

#[test]
fn clock_reread_at_each_check() {
    // A clock that works when the configuration is made and fails by the time the server's
    // certificate is checked fails that check.
    LATE.store(0, Ordering::SeqCst);
    let cfg = tls::config(roots(CA), late_clock).unwrap();
    for state in [1, 2] {
        LATE.store(state, Ordering::SeqCst);
        let r = Client::connect(cfg.clone(), "tls.test", Pipe::new(server("good", false)).0);
        assert_eq!(
            r.err(),
            Some(Error::Tls(rustls::Error::FailedToGetCurrentTime)),
            "state {state}"
        );
    }
}

#[test]
fn close_notify_and_reconnect() {
    let cfg = tls::config(roots(CA), y2027).unwrap();
    for _ in 0..3 {
        let mut c =
            Client::connect(cfg.clone(), "tls.test", Pipe::new(server("good", false)).0).unwrap();
        echo(&mut c, b"ping");
        c.write(b"bye").unwrap();
        assert_eq!(c.read().unwrap(), None);
        assert_eq!(c.read().unwrap(), None);
        c.close().unwrap();
    }
    // A truncated connection leaves the configuration usable.
    let (p, fault) = Pipe::new(server("good", false));
    fault.set(Fault::CutAfter(10));
    assert_eq!(
        Client::connect(cfg.clone(), "tls.test", p).err(),
        Some(Error::Truncated)
    );
    let mut c = Client::connect(cfg, "tls.test", Pipe::new(server("good", false)).0).unwrap();
    echo(&mut c, b"again");
}

#[test]
fn heap_fits_the_guest_allocator() {
    // The guest SDK maps whole pages per allocation, at most 4,096 pages per process
    // (tools/sdk/tos.rs, `Pages`), and its image takes about 300 of them.
    counting(true);
    let cfg = tls::config(roots(CA), y2027).unwrap();
    let mut c = Client::connect(cfg, "tls.test", Pipe::new(server("good", false)).0).unwrap();
    echo(&mut c, &[7; 4096]);
    c.close().unwrap();
    counting(false);
    let u = USE.with(|c| c.get());
    println!(
        "peak live allocations {} pages {}",
        u.peak_live, u.peak_pages
    );
    assert!(u.peak_pages < 2048, "{} pages", u.peak_pages);
}

fn cert(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/certs/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The P-256 point of a certificate: what follows the fixed SubjectPublicKeyInfo prefix of a
/// named-curve P-256 key, as tools/scripts/build_server.py finds it too.
fn point(cert: &[u8]) -> Vec<u8> {
    const SPKI: &str = "3059301306072a8648ce3d020106082a8648ce3d030107034200";
    let prefix: Vec<u8> = (0..SPKI.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&SPKI[i..i + 2], 16).unwrap())
        .collect();
    let at = cert
        .windows(prefix.len())
        .position(|w| w == prefix)
        .unwrap()
        + prefix.len();
    cert[at..at + 65].to_vec()
}

/// An ECDSA P-256 SHA-256 signature of `msg` by the leaf key `name`, from the provider's signer.
fn sign(name: &str, msg: &[u8]) -> Vec<u8> {
    let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert(&format!("{name}_key.der"))));
    let key = rustls_rustcrypto::provider()
        .key_provider
        .load_private_key(der)
        .unwrap();
    key.choose_scheme(&[rustls::SignatureScheme::ECDSA_NISTP256_SHA256])
        .unwrap()
        .sign(msg)
        .unwrap()
}

#[test]
fn random_fills() {
    let (mut a, mut b) = ([0u8; 16], [0u8; 16]);
    tls::random(&mut a).unwrap();
    tls::random(&mut b).unwrap();
    assert_ne!(a, b);
}

#[test]
fn sha256_vectors() {
    let hex = |d: &[u8]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut h = tls::sha256();
    h.update(b"a");
    h.update(b"bc");
    assert_eq!(
        hex(h.finish().as_ref()),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let h = tls::sha256();
    assert_eq!(
        hex(h.finish().as_ref()),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn p256_signatures() {
    let key = point(&cert("good.der"));
    let msg = b"rbuild-result 1
";
    let sig = sign("good", msg);
    assert!(tls::verify_p256(&key, msg, &sig));
    // Another key, another message, a flipped byte, a cut signature, a bad key.
    assert!(!tls::verify_p256(&key, msg, &sign("rogue", msg)));
    assert!(!tls::verify_p256(
        &key,
        b"rbuild-result 2
",
        &sig
    ));
    let mut bad = sig.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert!(!tls::verify_p256(&key, msg, &bad));
    assert!(!tls::verify_p256(&key, msg, &sig[..sig.len() - 1]));
    assert!(!tls::verify_p256(&key[..64], msg, &sig));
    assert!(!tls::verify_p256(&point(&cert("rogue.der")), msg, &sig));
    assert!(!tls::verify_p256(&key, msg, &[]));
    // A compressed key (33 bytes, or 65 bytes not starting with 4), a point off the curve, and
    // bytes after the DER signature.
    let mut compressed = key[..33].to_vec();
    compressed[0] = 2 | (key[64] & 1);
    assert!(!tls::verify_p256(&compressed, msg, &sig));
    let mut not4 = key.clone();
    not4[0] = 3;
    assert!(!tls::verify_p256(&not4, msg, &sig));
    let mut off = vec![4u8];
    off.extend_from_slice(&[1; 64]);
    assert!(!tls::verify_p256(&off, msg, &sig));
    let mut trailing = sig.clone();
    trailing.push(0);
    assert!(!tls::verify_p256(&key, msg, &trailing));
}
