//! The AD14 model fixture (#56, docs/AD14-Model.md): a protected application that reads the
//! model credential from the file service's top level (`Model.KEY` on drive C, outside every
//! project), sends streamed Messages API requests with `klib::model` over the `tls` crate and
//! `tcp_connect` (call 35) to the host's fixture server at 10.0.2.2, trusting only the test root
//! and verifying the name `tls.test`.
//! Arguments: pairs of a case and the server's port, or the single argument `nokey`, which
//! reads a key file that does not exist and exits with 1. Each case logs one line through the
//! credential's redaction, `model <case> ok <stop reason> <text>` or `model <case> err <error>`;
//! the case `cancel` cancels after three text events, and `wronghost` verifies the name
//! `other.test`. Every request ends within `DEADLINE` seconds of its connection (`Transport`
//! "deadline" otherwise). The script compares the lines.
//! With the first argument `bridge`, the provider is AD14's Claude Code bridge (#292,
//! docs/AD14-Bridge.md): the token from `Bridge.KEY`, only the root in `Bridge.CA` trusted, the
//! name `claude-bridge.internal`, the user text "Reply with the one word pong. (case <case>)",
//! `BRIDGE_DEADLINE` seconds per request, and the case `badkey` sends a wrong token.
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
use core::sync::atomic::{AtomicBool, Ordering};
use model::{Credential, Error, Event, Message, Request, Role, anthropic, bridge};
use tls::rustls;

const CA: &[u8] = include_bytes!("../../../tls/tests/certs/ca.der");
const HOST: [u8; 4] = [10, 0, 2, 2];
/// The credential's file: the file service's top level, which no confined process can name
/// (AD16), and no project, checkpoint or installed image holds.
const KEY_FILE: &[u8] = b"Model.KEY";
/// Text events after which the case `cancel` cancels.
const CANCEL_AFTER: usize = 3;
/// Seconds a request may take from its connection to its end. Deadlines are the caller's
/// (docs/AD14-Model.md): this bound keeps a silent server from holding the fixture forever.
const DEADLINE: u64 = 15;
/// The same bound for the bridge, whose CLI starts on each request and may use tools.
const BRIDGE_DEADLINE: u64 = 300;
/// Set when a receive gave up at the deadline, so the error says so.
static PAST_DEADLINE: AtomicBool = AtomicBool::new(false);

/// The connection's two channel ends and the request's deadline (RTC seconds); `recv` maps
/// the peer's FIN to the end of the stream. Dropping it closes both, which aborts a
/// connection that is still open.
struct Tcp([u64; 2], u64);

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
        // `recv` blocks without a timeout: poll until a message or the deadline.
        while tos::wait_poll(&self.0[1..]) != 0 {
            if tos::clock_time().is_none_or(|now| now >= self.1) {
                PAST_DEADLINE.store(true, Ordering::Relaxed);
                return Err(tls::Error::Io);
            }
            tos::yield_now();
        }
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

/// `file`'s bytes in `buf`: `E_INVAL` when they fill it, which marks a file too long.
fn slurp(file: &[u8], buf: &mut [u8]) -> Result<usize, i64> {
    let h = tos::open(file, tos::OPEN_READ)?;
    let n = tos::read(h, buf);
    tos::close(h);
    match n {
        n if n < 0 => Err(n),
        n if n as usize == buf.len() => Err(tos::E_INVAL),
        n => Ok(n as usize),
    }
}

/// The credential from `file`; the read buffer is cleared afterwards.
fn credential(file: &[u8]) -> Result<Credential, i64> {
    // Room for the key, a CRLF and one byte more, which marks a file too long to be a key.
    let mut buf = [0u8; model::KEY_MAX + 3];
    let key = slurp(file, &mut buf).and_then(|n| Credential::new(&buf[..n]).map_err(|_| tos::E_INVAL));
    model::wipe(&mut buf);
    key
}

/// The bridge's root certificate from `Bridge.CA`.
fn bridge_root() -> Result<alloc::vec::Vec<u8>, i64> {
    let mut buf = [0u8; 2 * bridge::CA_MAX + 3];
    let n = slurp(bridge::CA_FILE, &mut buf)?;
    bridge::root(&buf[..n]).map_err(|_| tos::E_INVAL)
}

/// The contract's error for a TLS error: a cut response is `Disconnected`; a failed
/// connection or handshake (`connected` false), a deadline and certificate errors are
/// `Transport`.
fn tls_error(e: tls::Error, connected: bool) -> Error {
    if PAST_DEADLINE.swap(false, Ordering::Relaxed) {
        return Error::Transport("deadline".into());
    }
    match e {
        tls::Error::Truncated | tls::Error::Io if connected => Error::Disconnected,
        e => Error::Transport(format!("{e:?}")),
    }
}

/// One streamed request with the user text `text` and the `Host` header `host` to the server at
/// `port`, verified as `name`, within `deadline` seconds: the text and the stop reason. `cancel` stops after that many text
/// events.
fn ask(
    cfg: &alloc::sync::Arc<rustls::ClientConfig>,
    key: &Credential,
    (name, host, port, text, deadline): (&str, &str, u16, &str, u64),
    cancel: Option<usize>,
) -> Result<(String, String), (Error, String)> {
    let msgs = [Message { role: Role::User, text }];
    let req = Request { model: "claude-sonnet-5-5", system: Some("You are a test fixture."), messages: &msgs, max_tokens: 256 };
    let mut bytes = anthropic::request(&req, host, key).map_err(|e| (e, String::new()))?;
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
    let deadline = tos::clock_time().unwrap_or(0) + deadline;
    let sent = tls::Client::connect(cfg.clone(), name, Tcp(h, deadline)).and_then(|mut c| c.write(&bytes).map(|()| c));
    model::wipe(&mut bytes);
    let mut c = sent.map_err(|e| (tls_error(e, false), String::new()))?;
    let mut resp = anthropic::Response::new();
    let (mut text, mut texts, mut stop) = (String::new(), 0, None);
    loop {
        let r = match c.read() {
            Ok(Some(part)) => resp.feed(&part),
            Ok(None) => resp.finish(),
            Err(e) => Err(tls_error(e, true)),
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
    let mut args = tos::args().peekable();
    let via_bridge = args.next_if(|a| *a == b"bridge").is_some();
    let file: &[u8] = match args.peek() {
        Some(&b"nokey") => b"NoSuch.KEY",
        _ if via_bridge => bridge::KEY_FILE,
        _ => KEY_FILE,
    };
    let key = match credential(file) {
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
        // The request line and the key's header line, joined in one buffer that is wiped
        // after the redacted text is logged: no unwiped copy of the key is made.
        let mut line = b"model request".to_vec();
        for l in r.split(|&c| c == b'\n').filter(|l| l.starts_with(b"POST ") || l.starts_with(b"x-api-key:")) {
            line.push(b' ');
            line.extend_from_slice(l.strip_suffix(b"\r").unwrap_or(l));
        }
        tos::debug(key.redact(core::str::from_utf8(&line).unwrap_or("model request ?")).as_bytes());
        model::wipe(&mut line);
        model::wipe(&mut r);
    }
    let mut roots = rustls::RootCertStore::empty();
    let ca = if via_bridge { bridge_root() } else { Ok(CA.into()) };
    let added = ca.map_err(|e| format!("read {e}")).and_then(|ca| {
        roots.add(rustls::pki_types::CertificateDer::from(ca)).map_err(|e| format!("{e:?}"))
    });
    if let Err(e) = added {
        tos::debug(format!("model root err {e}").as_bytes());
        return 1;
    }
    let cfg = match tls::config(roots, tos::clock_time) {
        Ok(c) => c,
        Err(e) => {
            tos::debug(format!("model config err {e:?}").as_bytes());
            return 1;
        }
    };
    while let (Some(case), Some(port)) = (args.next(), args.next()) {
        let port = core::str::from_utf8(port).ok().and_then(|p| p.parse().ok()).unwrap_or(0);
        let case = core::str::from_utf8(case).unwrap_or("?");
        let cancel = (case == "cancel").then_some(CANCEL_AFTER);
        if case == "nokey" {
            // The second image of Run.TXT is this application with the argument `nokey`.
            let mut c = [0u64; 4];
            let code = if tos::spawn(1, 0, &mut c) == 0 { tos::wait(c[0]) } else { -1 };
            c[..3].iter().for_each(|&h| _ = tos::close(h));
            tos::debug(format!("model nokey exit {code}").as_bytes());
            continue;
        }
        let line = if via_bridge {
            let text = format!("Reply with the one word pong. (case {case})");
            let wrong = Credential::new(&[b'0'; 64]).ok();
            let k = wrong.as_ref().filter(|_| case == "badkey").unwrap_or(&key);
            ask(&cfg, k, (bridge::NAME, bridge::NAME, port, &text, BRIDGE_DEADLINE), cancel)
        } else {
            let name = if case == "wronghost" { "other.test" } else { "tls.test" };
            ask(&cfg, &key, (name, "tls.test", port, "Say hello.", DEADLINE), cancel)
        };
        let line = match line {
            Ok((text, stop)) => format!("model {case} ok {stop} {text:?}"),
            Err((e, text)) => format!("model {case} err {e:?} after {text:?}"),
        };
        tos::debug(key.redact(&line).as_bytes());
    }
    0
}
