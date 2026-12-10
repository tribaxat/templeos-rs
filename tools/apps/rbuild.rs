//! `rbuild`, the AD14 remote-build adapter (#57, docs/AD14-Remote-Build.md): builds a project
//! of drive C on a remote build service over HTTPS, verifies what comes back and leaves the
//! verified image and install manifest in the project for a separate AD8 install.
//!
//! Arguments, the service profile and the request:
//! `<service> <ip> <port> <host> <key> <toolchain id> <version> <sha256> <target> <project>
//! <app> <version>`. `key` is the service's pinned P-256 signing key, an uncompressed point in
//! hex. The certificate must chain to Mozilla's roots, or, in a build with
//! `--cfg rbuild_test_root`, to the test root of `tls/tests/certs` only.
//!
//! `rbuild check <project> <key>` re-verifies what a build stored (see [`check`]); a
//! supervisor runs it right before it installs the project's image.
//!
//! Every line of progress goes to standard output and the debug log, starting `rbuild `: the
//! build location before any byte is sent, each state, then `verified`, `failed <class>:
//! <message>` or `cancelled`. A line `cancel` on standard input cancels the build between two
//! requests. Exit status: 0 verified, 1 failed, 2 bad arguments, 3 cancelled.
#![no_std]
#![no_main]
extern crate alloc;

// rbuild checks names with the file service's rule, `app::name`, which needs these modules.
#[allow(dead_code)]
#[path = "../../klib/src/app.rs"]
mod app;
#[allow(dead_code)]
#[path = "../../klib/src/elf.rs"]
mod elf;
#[allow(dead_code)]
#[path = "../../klib/src/gpt.rs"]
mod gpt;
#[path = "../../klib/src/rbuild.rs"]
mod rbuild;
#[allow(dead_code)]
#[path = "../../klib/src/sys.rs"]
mod sys;
#[path = "../sdk/tos.rs"]
mod tos;

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use rbuild::{Class, File, Request, State};
use tls::rustls;
use tls::{Client, Error, Transport};

#[cfg(rbuild_test_root)]
const TEST_ROOT: &[u8] = include_bytes!("../../tls/tests/certs/ca.der");
/// Seconds from the connection to a verified result, downloads included.
const DEADLINE: u64 = 120;

/// How a build ended other than verified.
enum End {
    Failed(Class),
    /// Cancelled by the user; whether the service confirmed it.
    Cancelled(bool),
}

impl From<Class> for End {
    fn from(c: Class) -> Self {
        End::Failed(c)
    }
}

fn say(line: &str) {
    let line = format!("rbuild {line}");
    tos::debug(line.as_bytes());
    tos::stdout(format!("{line}\n").as_bytes());
}

/// The connection's two channel ends and the build's deadline; `recv` maps the peer's FIN to
/// the end of the stream, and fails once the deadline has passed, so a stalled service cannot
/// hold the adapter.
struct Tcp([u64; 2], u64);

/// Whether the RTC reads `end` or later, or nothing.
fn past(end: u64) -> bool {
    tos::clock_time().is_none_or(|t| t >= end)
}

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
        // Before every read, also when data waits, so dripped bytes cannot outlast the deadline.
        while past(self.1) || tos::wait_poll(&self.0[1..]) != 0 {
            if past(self.1) {
                return Err(Error::Io);
            }
            tos::yield_now();
        }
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

/// One keep-alive HTTPS connection to the service; `buf` holds bytes read past a response.
struct Http {
    c: Client<Tcp>,
    /// The build's deadline, RTC seconds.
    end: u64,
    host: String,
    buf: Vec<u8>,
}

impl Http {
    /// `method path` with `body`; the status and a body of at most `max` bytes. A stream that
    /// ends inside the response is `Incomplete`, a longer body `Limit`.
    fn call(&mut self, method: &str, path: &str, body: &[u8], max: u64) -> Result<(u16, Vec<u8>), Class> {
        let head = format!("{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\n\r\n", self.host, body.len());
        let end = self.end;
        let io = |e| match e {
            _ if past(end) => Class::Timeout,
            Error::Truncated => Class::Incomplete,
            _ => Class::Offline,
        };
        self.c.write(&[head.as_bytes(), body].concat()).map_err(io)?;
        let (status, len, at) = loop {
            if let Some(h) = rbuild::head(&self.buf)? {
                break h;
            }
            self.more().map_err(io)?;
        };
        if len > max {
            return Err(Class::Limit);
        }
        let end = at + len as usize;
        while self.buf.len() < end {
            self.more().map_err(io)?;
        }
        let body = self.buf[at..end].to_vec();
        self.buf.drain(..end);
        Ok((status, body))
    }

    fn more(&mut self) -> Result<(), Error> {
        if past(self.end) {
            return Err(Error::Io);
        }
        match self.c.read()? {
            Some(part) => Ok(self.buf.extend_from_slice(&part)),
            None => Err(Error::Truncated),
        }
    }

    /// A control call: a 200 or `want` reply's body, its stream ending early is `Protocol`.
    fn control(&mut self, method: &str, path: &str, body: &[u8], want: u16) -> Result<Vec<u8>, Class> {
        match self.call(method, path, body, rbuild::TEXT_MAX as u64) {
            Ok((s, b)) if s == want => Ok(b),
            Ok((400, _)) => Err(Class::InvalidInput),
            Ok(_) | Err(Class::Incomplete | Class::Limit) => Err(Class::Protocol),
            Err(c) => Err(c),
        }
    }
}

/// Whether the user asked to cancel: a `cancel` line on standard input, read without waiting.
fn cancel_asked(open: &mut bool) -> bool {
    let input = tos::block().handles[1];
    if !*open || tos::wait_poll(&[input]) != 0 {
        return false;
    }
    let mut m = [0; tos::CHUNK];
    match tos::stdin(&mut m) {
        n if n < 0 => {
            *open = false;
            false
        }
        n => m[..n as usize].starts_with(b"cancel"),
    }
}

/// What a verified build leaves in the project: its outputs, the signed manifest and the
/// signature in hex. None of them is part of a snapshot.
const STORED: [&str; 4] = ["App.ELF", "App.TXT", "Build.MAN", "Build.SIG"];

/// The project file `name`, at most `FILE_MAX` bytes.
fn read(project: &str, name: &str) -> Result<Vec<u8>, Class> {
    let h = tos::open(format!("{project}/{name}").as_bytes(), tos::OPEN_READ).map_err(|_| Class::InvalidInput)?;
    // One byte more than the file service gives, so a longer file cannot pass as cut.
    let mut data = alloc::vec![0; tos::FILE_MAX + 1];
    let mut len = 0;
    loop {
        match tos::read(h, &mut data[len..]) {
            0 => break,
            r if r < 0 => {
                tos::close(h);
                return Err(Class::InvalidInput);
            }
            r => len += r as usize,
        }
    }
    tos::close(h);
    if len > tos::FILE_MAX {
        return Err(Class::InvalidInput);
    }
    data.truncate(len);
    Ok(data)
}

/// The project's files but what a build stored, sorted by name, with their bytes.
fn snapshot(project: &str) -> Result<Vec<(String, Vec<u8>)>, Class> {
    let mut list = alloc::vec![0; 4096];
    let n = tos::dir_list(project.as_bytes(), &mut list);
    let list = usize::try_from(n).ok().and_then(|n| list.get(..n)).ok_or(Class::InvalidInput)?;
    let mut files = Vec::new();
    for e in list.split(|&b| b == 0).filter(|e| e.first() == Some(&b'f')) {
        let name = core::str::from_utf8(&e[1..]).map_err(|_| Class::InvalidInput)?;
        if !STORED.contains(&name) {
            files.push((String::from(name), read(project, name)?));
        }
    }
    files.sort();
    Ok(files)
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = tls::sha256();
    h.update(data);
    h.finish().as_ref().try_into().unwrap_or([0; 32])
}

/// Writes `data` as the project's file `name`; it is stored when the handle closes.
fn store(project: &str, name: &str, data: &[u8]) -> Result<(), Class> {
    let h = tos::open(format!("{project}/{name}").as_bytes(), tos::OPEN_WRITE).map_err(|_| Class::Storage)?;
    let w = tos::write(h, data);
    if tos::close(h) < 0 || w != data.len() as i64 {
        return Err(Class::Storage);
    }
    Ok(())
}

struct Profile<'a> {
    service: &'a str,
    ip: [u8; 4],
    port: u16,
    host: &'a str,
    key: Vec<u8>,
    toolchain: String,
    target: &'a str,
    project: &'a str,
    app: &'a str,
    version: u32,
}

fn profile(a: &[&'static str]) -> Option<Profile<'static>> {
    let &[service, ip, port, host, key, tid, tver, tsha, target, project, app, version] = a else {
        return None;
    };
    let ip: Vec<u8> = ip.split('.').map(|o| o.parse().ok()).collect::<Option<_>>()?;
    Some(Profile {
        service,
        ip: ip.try_into().ok()?,
        port: port.parse().ok()?,
        host,
        key: rbuild::unhex(key.as_bytes())?,
        toolchain: format!("{tid} {tver} {tsha}"),
        target,
        project,
        app,
        version: version.parse().ok()?,
    })
}

/// The TLS configuration: the profile's roots, the RTC, RDRAND.
fn config() -> Result<Arc<rustls::ClientConfig>, Class> {
    #[cfg(rbuild_test_root)]
    let roots = {
        let mut r = rustls::RootCertStore::empty();
        r.add(rustls::pki_types::CertificateDer::from(TEST_ROOT)).map_err(|_| Class::Tls)?;
        r
    };
    #[cfg(not(rbuild_test_root))]
    let roots = tls::mozilla_roots();
    tls::config(roots, tos::clock_time).map_err(|_| Class::Tls)
}

fn connect(p: &Profile) -> Result<Http, Class> {
    // While klib::net's one connection is in use or in TIME-WAIT (4 s) the call answers
    // E_LIMIT: try again for up to 20 s.
    let end = tos::clock_time().unwrap_or(0) + 20;
    let h = loop {
        match tos::tcp_connect(p.ip, p.port) {
            Ok(h) => break h,
            Err(tos::E_LIMIT) if tos::clock_time().unwrap_or(u64::MAX) < end => {
                tos::yield_now();
            }
            Err(_) => return Err(Class::Offline),
        }
    };
    let end = tos::clock_time().unwrap_or(0) + DEADLINE;
    let c = Client::connect(config()?, p.host, Tcp(h, end)).map_err(|e| match e {
        Error::Tls(_) | Error::Name | Error::Clock | Error::NoEntropy => Class::Tls,
        _ => Class::Offline,
    })?;
    Ok(Http { c, end, host: String::from(p.host), buf: Vec::new() })
}

/// Waits about a second, the poll interval, watching for a cancel.
fn pause(open: &mut bool) -> bool {
    let t = tos::clock_time();
    while tos::clock_time() == t {
        if cancel_asked(open) {
            return true;
        }
        tos::yield_now();
    }
    cancel_asked(open)
}

/// Asks the service once to cancel `job`; whether it confirmed that the job no longer runs,
/// cancelled or already ended.
fn remote_cancel(http: &mut Http, job: &str) -> bool {
    let r = http.control("DELETE", &format!("/v1/builds/{job}"), b"", 200);
    r.is_ok_and(|b| matches!(rbuild::state(&b), Ok(State::Cancelled | State::Succeeded | State::Failed(_))))
}

/// Removes what an earlier build stored, so that only a verified build leaves anything.
fn unstore(project: &str) {
    for n in STORED {
        tos::remove(format!("{project}/{n}").as_bytes());
    }
}

fn run(p: &Profile, id: &str) -> Result<(), End> {
    let files = snapshot(p.project)?;
    unstore(p.project);
    let req = Request {
        id,
        service: p.service,
        origin: &format!("https://{}:{}", p.host, p.port),
        toolchain: &p.toolchain,
        target: p.target,
        app: p.app,
        version: p.version,
        entry: "main.rs",
        files: files
            .iter()
            .map(|(n, d)| File { name: n, size: d.len() as u64, sha256: sha256(d) })
            .collect(),
    };
    let text = req.text()?;
    let rsha = sha256(text.as_bytes());
    let total: usize = files.iter().map(|(_, d)| d.len()).sum();
    say(&format!(
        "Build location: Remote - {} ({}), request {id}, {} files, {} bytes, toolchain {}",
        p.service,
        req.origin,
        files.len(),
        total,
        p.toolchain
    ));
    let mut open = true;
    say("state submitting");
    let mut http = connect(p)?;
    if cancel_asked(&mut open) {
        return Err(End::Cancelled(true)); // no build data was sent
    }
    let body: Vec<u8> = files.iter().fold(text.clone().into_bytes(), |mut b, (_, d)| {
        b.extend_from_slice(d);
        b
    });
    let ack = http.control("POST", "/v1/builds", &body, 202)?;
    let job = String::from(rbuild::job(&ack)?);
    // From here a failure or a cancel also asks the service to cancel the job, once.
    match build(p, &req, &rsha, &job, &mut http, &mut open) {
        Ok(()) => {
            let _ = http.c.close();
            Ok(())
        }
        Err(End::Cancelled(_)) => Err(End::Cancelled(remote_cancel(&mut http, &job))),
        Err(e) => {
            if !remote_cancel(&mut http, &job) {
                say("Remote job may still be running; cancellation was not confirmed.");
            }
            Err(e)
        }
    }
}

fn build(p: &Profile, req: &Request, rsha: &[u8; 32], job: &str, http: &mut Http, open: &mut bool) -> Result<(), End> {
    let mut last = None;
    loop {
        let s = rbuild::state(&http.control("GET", &format!("/v1/builds/{job}"), b"", 200)?)?;
        if last != Some(s) {
            say(&format!("state {s:?}").to_ascii_lowercase());
            last = Some(s);
        }
        match s {
            State::Succeeded => break,
            State::Failed(c) => return Err(c.into()),
            State::Cancelled => return Err(Class::Protocol.into()),
            State::Queued | State::Running => {}
        }
        if pause(open) {
            return Err(End::Cancelled(false));
        }
        if past(http.end) {
            return Err(Class::Timeout.into());
        }
    }
    say("state verifying");
    let (sig, manifest) = {
        let b = http.control("GET", &format!("/v1/builds/{job}/result"), b"", 200)?;
        let (sig, m) = rbuild::result(&b)?;
        (sig, m.to_vec())
    };
    if !tls::verify_p256(&p.key, &manifest, &sig) {
        return Err(Class::Signature.into());
    }
    let outputs = req.bind(&manifest, rsha, job)?;
    say("state downloading");
    let mut got = Vec::new();
    for (name, (size, digest)) in rbuild::OUTPUTS.iter().zip(outputs) {
        if cancel_asked(open) {
            return Err(End::Cancelled(false));
        }
        let (status, data) = http.call("GET", &format!("/v1/builds/{job}/artifacts/{name}"), b"", size)?;
        if status != 200 {
            return Err(Class::Protocol.into());
        }
        if data.len() as u64 != size || sha256(&data) != digest {
            return Err(Class::Integrity.into());
        }
        got.push(data);
    }
    req.bind_install(&got[1])?;
    // Verified: only now does anything reach the project, for a separate install that runs
    // `rbuild check` first.
    let sig = format!("{}\n", rbuild::hex(&sig));
    let all = [&got[0][..], &got[1], &manifest, sig.as_bytes()];
    for (name, data) in STORED.iter().zip(all) {
        if let Err(c) = store(p.project, name, data) {
            unstore(p.project); // nothing half-written beside a stale partner
            return Err(c.into());
        }
    }
    say(&format!(
        "verified: {}/App.ELF {} bytes sha256 {}; ready to review installation",
        p.project,
        got[0].len(),
        rbuild::hex(&sha256(&got[0]))
    ));
    Ok(())
}

/// `rbuild check <project> <key>`: whether `Build.SIG` signs `Build.MAN` under `key` and
/// `App.ELF` and `App.TXT` have the sizes and SHA-256 its output lines name. A supervisor runs
/// it right before `app_install(project, 0)`. Any file missing is `integrity_failure`.
fn check(project: &str, key: &[u8]) -> Result<(), Class> {
    let man = read(project, "Build.MAN").map_err(|_| Class::Integrity)?;
    let sig = read(project, "Build.SIG").map_err(|_| Class::Integrity)?;
    let sig = sig.strip_suffix(b"\n").and_then(rbuild::unhex).ok_or(Class::Signature)?;
    if !tls::verify_p256(key, &man, &sig) {
        return Err(Class::Signature);
    }
    let text = core::str::from_utf8(&man).map_err(|_| Class::Protocol)?;
    let outs: Vec<&str> = text.lines().filter(|l| l.starts_with("output ")).collect();
    if outs.len() != rbuild::OUTPUTS.len() {
        return Err(Class::Protocol);
    }
    for (line, name) in outs.iter().zip(rbuild::OUTPUTS) {
        let data = read(project, name).map_err(|_| Class::Integrity)?;
        if *line != format!("output {name} {} {}", data.len(), rbuild::hex(&sha256(&data))) {
            return Err(Class::Integrity);
        }
    }
    Ok(())
}

fn main() -> u32 {
    // `app_launch` gives the installed name as the first argument; a Run.TXT image has none.
    let named = tos::cwd().is_some() as usize;
    let args: Vec<&'static str> = tos::args().skip(named).map(|a| core::str::from_utf8(a).unwrap_or("")).collect();
    if let &["check", project, key] = &args[..] {
        let r = rbuild::unhex(key.as_bytes()).ok_or(Class::InvalidInput).and_then(|k| check(project, &k));
        return match r {
            Ok(()) => {
                say("check ok");
                0
            }
            Err(c) => {
                say(&format!("check failed {}: {}", c.name(), c.message()));
                1
            }
        };
    }
    let Some(p) = profile(&args) else {
        say("usage: rbuild <service> <ip> <port> <host> <key> <toolchain id> <version> <sha256> <target> <project> <app> <version>");
        return 2;
    };
    let mut id = [0; 16];
    if tls::random(&mut id).is_err() {
        say(&format!("failed {}: {}", Class::Tls.name(), Class::Tls.message()));
        return 1;
    }
    match run(&p, &rbuild::hex(&id)) {
        Ok(()) => 0,
        Err(End::Failed(c)) => {
            say(&format!("failed {}: {}", c.name(), c.message()));
            1
        }
        Err(End::Cancelled(confirmed)) => {
            let note = if confirmed {
                "remote cancellation confirmed"
            } else {
                "Remote job may still be running; cancellation was not confirmed."
            };
            say(&format!("cancelled: nothing was installed; {note}"));
            3
        }
    }
}
