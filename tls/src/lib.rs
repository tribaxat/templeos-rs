//! The TLS client of the modern profile (AD13, docs/AD13-TLS.md, D17): rustls with the pure-Rust
//! RustCrypto provider over any byte [`Transport`], for guest applications (never the kernel).
//!
//! Guarantees, which [`config`] checks before any connection exists:
//! - Entropy: the provider's random source must deliver. In the guest it is the `getrandom`
//!   crate's `rdrand` backend (`.cargo/config.toml`), which checks CPUID and RDRAND's health;
//!   without RDRAND there is no TLS. The key exchange draws from the same source.
//! - Time: the caller's clock gives Unix seconds. A clock that fails, or reads earlier than
//!   [`FLOOR`], refuses the configuration and every later certificate check.
//!
//! Certificates are verified by rustls' webpki verifier: chain to a given root, validity at the
//! clock's time, and the host name the caller connects to.
#![no_std]
extern crate alloc;

pub mod credentials;

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::time::Duration;
use rustls::client::UnbufferedClientConnection;
use rustls::crypto::CryptoProvider;
use rustls::crypto::hash::{Context, HashAlgorithm};
use rustls::pki_types::{ServerName, UnixTime};
use rustls::time_provider::TimeProvider;
use rustls::unbuffered::{ConnectionState, EncodeError, EncryptError, InsufficientSizeError};
use rustls::{ClientConfig, RootCertStore, SignatureScheme, SupportedCipherSuite};

/// rustls itself, for root stores and certificates, so an application needs one `--extern`.
pub use rustls;

/// 2026-12-01T00:00:00Z. A clock earlier than this is wrong (an unset or reset RTC), and
/// trusting it would accept certificates that expired before it.
pub const FLOOR: u64 = 1_796_083_200;

/// Plaintext bytes per record (RFC 8446 section 5.1).
const MAX_PLAIN: usize = 1 << 14;
/// Room for the largest record a peer may send: header, 2^14 bytes and TLS 1.2's 2048 of
/// expansion (RFC 5246 section 6.2.3).
const MAX_RECORD: usize = 5 + MAX_PLAIN + 2048;

#[derive(Debug, PartialEq)]
pub enum Error {
    /// The random source failed: TLS is refused.
    NoEntropy,
    /// The clock failed or reads earlier than [`FLOOR`].
    Clock,
    /// The host name is not a valid DNS name or IP address.
    Name,
    /// The handshake or a record failed, certificate errors included.
    Tls(rustls::Error),
    /// The transport failed.
    Io,
    /// The stream ended without the peer's close_notify: a cut handshake, record or response.
    Truncated,
    /// The connection is closed in both directions.
    Closed,
}

/// A reliable, ordered byte stream to the server, such as a TCP connection.
pub trait Transport {
    /// Sends all of `data`.
    fn send(&mut self, data: &[u8]) -> Result<(), Error>;
    /// Receives at least one byte into `buf`, or returns 0 at the end of the stream.
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, Error>;
}

#[derive(Debug)]
struct Clock(fn() -> Option<u64>);

impl TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        let s = (self.0)().filter(|&s| s >= FLOOR)?;
        Some(UnixTime::since_unix_epoch(Duration::from_secs(s)))
    }
}

/// Mozilla's root store, from `webpki-roots`.
pub fn mozilla_roots() -> RootCertStore {
    RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned())
}

/// A client configuration on the RustCrypto provider that trusts `roots` and reads `clock`.
pub fn config(
    roots: RootCertStore,
    clock: fn() -> Option<u64>,
) -> Result<Arc<ClientConfig>, Error> {
    config_with(rustls_rustcrypto::provider(), roots, clock)
}

/// [`config`] on another provider.
pub fn config_with(
    provider: CryptoProvider,
    roots: RootCertStore,
    clock: fn() -> Option<u64>,
) -> Result<Arc<ClientConfig>, Error> {
    provider
        .secure_random
        .fill(&mut [0; 32])
        .map_err(|_| Error::NoEntropy)?;
    let clock = Clock(clock);
    if clock.current_time().is_none() {
        return Err(Error::Clock);
    }
    let cfg = ClientConfig::builder_with_details(Arc::new(provider), Arc::new(clock))
        .with_safe_default_protocol_versions()
        .map_err(Error::Tls)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

/// Fills `buf` from the provider's random source, RDRAND in the guest (AD14 request ids).
pub fn random(buf: &mut [u8]) -> Result<(), Error> {
    let p = rustls_rustcrypto::provider();
    p.secure_random.fill(buf).map_err(|_| Error::NoEntropy)
}

/// A SHA-256 context of the provider, for digests other than TLS's own (AD14 snapshots and
/// artifacts).
pub fn sha256() -> Box<dyn Context> {
    let suites = rustls_rustcrypto::provider().cipher_suites;
    let hash = suites.iter().find_map(|s| match s {
        SupportedCipherSuite::Tls13(s)
            if s.common.hash_provider.algorithm() == HashAlgorithm::SHA256 =>
        {
            Some(s.common.hash_provider)
        }
        _ => None,
    });
    // The provider's suite list is static and holds TLS13_AES_128_GCM_SHA256.
    hash.expect("the provider has a SHA-256 suite").start()
}

/// Whether `sig`, an ASN.1 DER ECDSA signature as TLS carries it, signs `msg` with SHA-256
/// under `key`, a P-256 public key as an uncompressed point of 65 bytes (AD14 result
/// manifests). The provider's verifier does the work; nothing here is cryptography. Each call
/// builds the provider value (static tables and one small suite list), which is cheap next to
/// a signature check, so nothing is cached.
pub fn verify_p256(key: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    if key.len() != 65 || key[0] != 4 {
        return false;
    }
    let algs = rustls_rustcrypto::provider().signature_verification_algorithms;
    algs.mapping
        .iter()
        .filter(|(s, _)| *s == SignatureScheme::ECDSA_NISTP256_SHA256)
        .flat_map(|(_, a)| a.iter())
        .any(|a| a.verify_signature(key, msg, sig).is_ok())
}

/// What [`Client::drive`] runs until.
#[derive(Clone, Copy, PartialEq)]
enum Goal {
    Handshake,
    Write,
    Read,
    Close,
}

/// One TLS connection over `T`.
pub struct Client<T> {
    conn: UnbufferedClientConnection,
    io: T,
    inb: Vec<u8>,
    used: usize,
    out: Vec<u8>,
    olen: usize,
    plain: Vec<u8>,
    /// The peer's close_notify arrived.
    peer_closed: bool,
}

/// Runs an encoder that writes at `out[*olen..]`, growing `out` when it asks for room.
fn encode(
    out: &mut Vec<u8>,
    olen: &mut usize,
    mut f: impl FnMut(&mut [u8]) -> Result<usize, Option<InsufficientSizeError>>,
) -> Result<(), Error> {
    loop {
        match f(&mut out[*olen..]) {
            Ok(n) => {
                *olen += n;
                return Ok(());
            }
            Err(Some(e)) => out.resize(*olen + e.required_size, 0),
            Err(None) => return Err(Error::Tls(rustls::Error::EncryptError)),
        }
    }
}

fn enc_err(e: EncodeError) -> Option<InsufficientSizeError> {
    match e {
        EncodeError::InsufficientSize(s) => Some(s),
        _ => None,
    }
}

fn encr_err(e: EncryptError) -> Option<InsufficientSizeError> {
    match e {
        EncryptError::InsufficientSize(s) => Some(s),
        _ => None,
    }
}

impl<T: Transport> Client<T> {
    /// Connects to `host` (the name the certificate must carry) and completes the handshake.
    pub fn connect(config: Arc<ClientConfig>, host: &str, io: T) -> Result<Self, Error> {
        let name = ServerName::try_from(host)
            .map_err(|_| Error::Name)?
            .to_owned();
        let conn = UnbufferedClientConnection::new(config, name).map_err(Error::Tls)?;
        let mut c = Client {
            conn,
            io,
            inb: alloc::vec![0; 2 * MAX_RECORD],
            used: 0,
            out: alloc::vec![0; MAX_RECORD],
            olen: 0,
            plain: Vec::new(),
            peer_closed: false,
        };
        c.drive(Goal::Handshake, &[])?;
        Ok(c)
    }

    /// Sends `data` as application data.
    pub fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.drive(Goal::Write, data)
    }

    /// The application data received since the last call, at least one record's worth; `None`
    /// once the peer closed the connection with close_notify.
    pub fn read(&mut self) -> Result<Option<Vec<u8>>, Error> {
        if self.plain.is_empty() && !self.peer_closed {
            self.drive(Goal::Read, &[])?;
        }
        if self.plain.is_empty() {
            return Ok(None);
        }
        Ok(Some(core::mem::take(&mut self.plain)))
    }

    /// Sends close_notify and returns the transport.
    pub fn close(mut self) -> Result<T, Error> {
        self.drive(Goal::Close, &[])?;
        Ok(self.io)
    }

    /// Receives more records into `inb`; the end of the stream here is a truncation, as
    /// [`Client::drive`] stops before reading once the peer has closed.
    fn fill(&mut self) -> Result<(), Error> {
        let free = &mut self.inb[self.used..];
        if free.is_empty() {
            // rustls rejects a record larger than MAX_RECORD before the buffer fills.
            return Err(Error::Tls(rustls::Error::General(
                "record too large".into(),
            )));
        }
        let n = self.io.recv(free)?.min(free.len());
        if n == 0 {
            return Err(Error::Truncated);
        }
        self.used += n;
        Ok(())
    }

    /// Runs the connection's state machine until `goal` is reached, sending `data` for
    /// [`Goal::Write`].
    fn drive(&mut self, goal: Goal, mut data: &[u8]) -> Result<(), Error> {
        loop {
            let st = self.conn.process_tls_records(&mut self.inb[..self.used]);
            let discard = st.discard;
            let (mut done, mut need) = (false, false);
            match st.state.map_err(Error::Tls)? {
                ConnectionState::ReadTraffic(mut r) => {
                    while let Some(rec) = r.next_record() {
                        self.plain
                            .extend_from_slice(rec.map_err(Error::Tls)?.payload);
                    }
                    // Empty records are legal; `read` returns only data or the close.
                    done = goal == Goal::Read && !self.plain.is_empty();
                }
                ConnectionState::PeerClosed => {
                    self.peer_closed = true;
                    done = goal == Goal::Read;
                }
                ConnectionState::Closed => {
                    self.peer_closed = true;
                    if goal == Goal::Write {
                        return Err(Error::Closed);
                    }
                    done = true;
                }
                ConnectionState::EncodeTlsData(mut e) => {
                    encode(&mut self.out, &mut self.olen, |b| {
                        e.encode(b).map_err(enc_err)
                    })?
                }
                ConnectionState::TransmitTlsData(t) => {
                    self.io.send(&self.out[..self.olen])?;
                    self.olen = 0;
                    t.done();
                }
                ConnectionState::BlockedHandshake => need = true,
                ConnectionState::WriteTraffic(mut w) => match goal {
                    Goal::Handshake => done = true,
                    Goal::Read => need = true,
                    Goal::Write => {
                        let (now, rest) = data.split_at(data.len().min(MAX_PLAIN));
                        if !now.is_empty() {
                            encode(&mut self.out, &mut self.olen, |b| {
                                w.encrypt(now, b).map_err(encr_err)
                            })?;
                            self.io.send(&self.out[..self.olen])?;
                            self.olen = 0;
                        }
                        data = rest;
                        done = data.is_empty();
                    }
                    Goal::Close => {
                        encode(&mut self.out, &mut self.olen, |b| {
                            w.queue_close_notify(b).map_err(encr_err)
                        })?;
                        self.io.send(&self.out[..self.olen])?;
                        self.olen = 0;
                        done = true;
                    }
                },
                // Early data is server-side only.
                _ => {
                    return Err(Error::Tls(rustls::Error::General(
                        "unexpected state".into(),
                    )));
                }
            }
            self.inb.copy_within(discard..self.used, 0);
            self.used -= discard;
            if done {
                return Ok(());
            }
            if need {
                self.fill()?;
            }
        }
    }
}
