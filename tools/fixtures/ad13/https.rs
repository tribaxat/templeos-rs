//! The AD13 HTTPS fixture (#55, docs/AD13-TLS.md): a protected application that makes HTTPS
//! GET requests with the `tls` crate over `tcp_connect` (call 35) to the host's test server
//! at 10.0.2.2, trusting only the test root and verifying the name `tls.test` (or another).
//! Arguments: pairs of a case and the server's port. Each case logs one line,
//! `https <case> ok <bytes>` or `https <case> err <error>`; the script compares them.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::format;
use alloc::vec::Vec;
use tls::rustls;
use tls::{Client, Error, Transport};

const CA: &[u8] = include_bytes!("../../../tls/tests/certs/ca.der");
const HOST: [u8; 4] = [10, 0, 2, 2];
/// What the server sends as the body of `GET /`.
const BODY: &[u8] = b"hello over tls\n";

/// The connection's two channel ends; `recv` maps the peer's FIN to the end of the stream.
struct Tcp([u64; 2]);

impl Transport for Tcp {
    fn send(&mut self, data: &[u8]) -> Result<(), Error> {
        for chunk in data.chunks(tos::CHUNK) {
            if tos::send(self.0[0], chunk) < 0 {
                return Err(Error::Io);
            }
        }
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let mut m = [0; tos::CHUNK];
        let cap = buf.len().min(m.len());
        match tos::recv(self.0[1], &mut m[..cap]) {
            tos::E_CLOSED => Ok(0),
            n if n < 0 => Err(Error::Io),
            n => {
                let n = n as usize;
                buf[..n].copy_from_slice(&m[..n]);
                Ok(n)
            }
        }
    }
}

impl Drop for Tcp {
    fn drop(&mut self) {
        tos::close(self.0[0]);
        tos::close(self.0[1]);
    }
}

/// One GET of `/` from `name` at `port`: the response bytes, read up to the server's
/// close_notify.
fn get(cfg: &alloc::sync::Arc<rustls::ClientConfig>, name: &str, port: u16) -> Result<Vec<u8>, Error> {
    // Before the lease, and while the one connection klib::net holds is in use or in
    // TIME-WAIT (4 s), the call answers E_LIMIT: try again for up to 20 s.
    let end = tos::clock_time().unwrap_or(0) + 20;
    let h = loop {
        match tos::tcp_connect(HOST, port) {
            Ok(h) => break h,
            Err(tos::E_LIMIT) if tos::clock_time().unwrap_or(u64::MAX) < end => {
                tos::yield_now();
            }
            Err(_) => return Err(Error::Io),
        }
    };
    let mut c = Client::connect(cfg.clone(), name, Tcp(h))?;
    c.write(format!("GET / HTTP/1.1\r\nHost: {name}\r\nConnection: close\r\n\r\n").as_bytes())?;
    let mut got = Vec::new();
    while let Some(part) = c.read()? {
        got.extend_from_slice(&part);
    }
    c.close()?;
    Ok(got)
}

fn main() -> u32 {
    let Some(now) = tos::clock_time() else {
        tos::debug(b"https clock none");
        return 1;
    };
    tos::debug(format!("https clock {now}").as_bytes());
    let mut roots = rustls::RootCertStore::empty();
    if roots.add(rustls::pki_types::CertificateDer::from(CA)).is_err() {
        return 1;
    }
    let cfg = match tls::config(roots, tos::clock_time) {
        Ok(c) => c,
        Err(e) => {
            tos::debug(format!("https config err {e:?}").as_bytes());
            return 1;
        }
    };
    let mut args = tos::args();
    let mut failed = 0;
    while let (Some(case), Some(port)) = (args.next(), args.next()) {
        let port = core::str::from_utf8(port).ok().and_then(|p| p.parse().ok()).unwrap_or(0);
        let case = core::str::from_utf8(case).unwrap_or("?");
        let name = if case == "wronghost" { "other.test" } else { "tls.test" };
        let line = match get(&cfg, name, port) {
            Ok(r) if r.starts_with(b"HTTP/1.1 200 ") && r.ends_with(BODY) => format!("https {case} ok {}", r.len()),
            Ok(r) => format!("https {case} bad {}", r.len()),
            Err(e) => format!("https {case} err {e:?}"),
        };
        failed += u32::from(!line.contains(" ok "));
        tos::debug(line.as_bytes());
    }
    failed
}
