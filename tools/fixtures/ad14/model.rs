//! The AD14 model fixture (#56, docs/AD14-Model.md): a protected application that reads the
//! model credential from the file service's top level (`Model.KEY` on drive C, outside every
//! project), sends streamed Messages API requests with `klib::model` over the `tls` crate and
//! `tcp_connect` (call 35) to the host's fixture server at 10.0.2.2, trusting only the test root
//! and verifying the name `tls.test`.
//! Arguments: pairs of a case and the server's port. Each case logs one line through the
//! credential's redaction, `model <case> ok <stop reason> <text>` or `model <case> err <error>`;
//! the case `cancel` cancels after three text events. The script compares the lines.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../../klib/src/model.rs"]
#[allow(dead_code)]
mod model;
#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::format;
use alloc::string::String;
use model::{Credential, Error, Event, Message, Request, Role, anthropic};
use tls::rustls;

const CA: &[u8] = include_bytes!("../../../tls/tests/certs/ca.der");
const HOST: [u8; 4] = [10, 0, 2, 2];
/// The credential's file: the file service's top level, which no confined process can name
/// (AD16), and no project, checkpoint or installed image holds.
const KEY_FILE: &[u8] = b"Model.KEY";
/// Text events after which the case `cancel` cancels.
const CANCEL_AFTER: usize = 3;

/// The connection's two channel ends; `recv` maps the peer's FIN to the end of the stream.
/// Dropping it closes both, which aborts a connection that is still open.
struct Tcp([u64; 2]);

impl tls::Transport for Tcp {
    fn send(&mut self, data: &[u8]) -> Result<(), tls::Error> {
        for chunk in data.chunks(tos::CHUNK) {
            if tos::send(self.0[0], chunk) < 0 {
                return Err(tls::Error::Io);
            }
        }
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, tls::Error> {
        let mut m = [0; tos::CHUNK];
        let cap = buf.len().min(m.len());
        match tos::recv(self.0[1], &mut m[..cap]) {
            tos::E_CLOSED => Ok(0),
            n if n < 0 => Err(tls::Error::Io),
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

/// The credential from `KEY_FILE`; the read buffer is cleared afterwards.
fn credential() -> Result<Credential, i64> {
    let h = tos::open(KEY_FILE, tos::OPEN_READ)?;
    // Room for the key, a CRLF and one byte more, which marks a file too long to be a key.
    let mut buf = [0u8; model::KEY_MAX + 3];
    let n = tos::read(h, &mut buf);
    tos::close(h);
    let key = match n {
        n if n < 0 => Err(n),
        n if n as usize == buf.len() => Err(tos::E_INVAL),
        n => Credential::new(&buf[..n as usize]).map_err(|_| tos::E_INVAL),
    };
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid byte of the local buffer; volatile so the clearing stays.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    key
}

fn tls_error(e: tls::Error) -> Error {
    match e {
        tls::Error::Truncated | tls::Error::Io => Error::Disconnected,
        e => Error::Transport(format!("{e:?}")),
    }
}

/// One streamed request to the server at `port`: the text and the stop reason. `cancel` stops
/// after that many text events.
fn ask(
    cfg: &alloc::sync::Arc<rustls::ClientConfig>,
    key: &Credential,
    port: u16,
    cancel: Option<usize>,
) -> Result<(String, String), (Error, String)> {
    let msgs = [Message { role: Role::User, text: "Say hello." }];
    let req = Request { model: "claude-opus-5-5", system: Some("You are a test fixture."), messages: &msgs, max_tokens: 256 };
    let mut bytes = anthropic::request(&req, "tls.test", key).map_err(|e| (e, String::new()))?;
    // Before the lease, and while the one connection klib::net holds is in use or in
    // TIME-WAIT (4 s), the call answers E_LIMIT: try again for up to 20 s.
    // A clock that fails ends the retries; `tls::config` already needed one that works.
    let end = tos::clock_time().map(|t| t + 20);
    let h = loop {
        match tos::tcp_connect(HOST, port) {
            Ok(h) => break h,
            Err(tos::E_LIMIT) if end.zip(tos::clock_time()).is_some_and(|(e, now)| now < e) => {
                tos::yield_now();
            }
            Err(e) => return Err((Error::Transport(format!("tcp_connect {e}")), String::new())),
        }
    };
    let sent = tls::Client::connect(cfg.clone(), "tls.test", Tcp(h)).and_then(|mut c| c.write(&bytes).map(|()| c));
    bytes.fill(0);
    let mut c = sent.map_err(|e| (tls_error(e), String::new()))?;
    let mut resp = anthropic::Response::new();
    let (mut text, mut texts, mut stop) = (String::new(), 0, None);
    loop {
        let r = match c.read() {
            Ok(Some(part)) => resp.feed(&part),
            Ok(None) => resp.finish(),
            Err(e) => Err(tls_error(e)),
        };
        while let Some(ev) = resp.next() {
            match ev {
                Event::Text(t) => {
                    text.push_str(&t);
                    texts += 1;
                }
                Event::End(s) => stop = Some(s),
            }
        }
        if let Err(e) = r {
            return Err((e, text));
        }
        if cancel.is_some_and(|n| texts >= n) {
            drop(c); // closes both channel ends: the kernel aborts the connection
            return Err((Error::Cancelled, text));
        }
        if let Some(s) = stop.take() {
            let _ = c.close();
            return Ok((text, s));
        }
    }
}

fn main() -> u32 {
    let key = match credential() {
        Ok(k) => k,
        Err(e) => {
            tos::debug(format!("model key err {e}").as_bytes());
            return 1;
        }
    };
    // The request's head as logged: the credential redacted.
    let msgs = [Message { role: Role::User, text: "-" }];
    let req = Request { model: "m", system: None, messages: &msgs, max_tokens: 1 };
    if let Ok(mut r) = anthropic::request(&req, "tls.test", &key) {
        let head = String::from_utf8_lossy(&r[..r.iter().position(|&c| c == b'\r').unwrap_or(0)]).into_owned();
        let key_line = String::from_utf8_lossy(&r).lines().find(|l| l.starts_with("x-api-key")).map(String::from);
        tos::debug(key.redact(&format!("model request {head} {}", key_line.unwrap_or_default())).as_bytes());
        r.fill(0);
    }
    let mut roots = rustls::RootCertStore::empty();
    if roots.add(rustls::pki_types::CertificateDer::from(CA)).is_err() {
        return 1;
    }
    let cfg = match tls::config(roots, tos::clock_time) {
        Ok(c) => c,
        Err(e) => {
            tos::debug(format!("model config err {e:?}").as_bytes());
            return 1;
        }
    };
    let mut args = tos::args();
    while let (Some(case), Some(port)) = (args.next(), args.next()) {
        let port = core::str::from_utf8(port).ok().and_then(|p| p.parse().ok()).unwrap_or(0);
        let case = core::str::from_utf8(case).unwrap_or("?");
        let cancel = (case == "cancel").then_some(CANCEL_AFTER);
        let line = match ask(&cfg, &key, port, cancel) {
            Ok((text, stop)) => format!("model {case} ok {stop} {text:?}"),
            Err((e, text)) => format!("model {case} err {e:?} after {text:?}"),
        };
        tos::debug(key.redact(&line).as_bytes());
    }
    0
}
