//! One bounded HTTP/1.1 exchange on an authenticated TLS connection.
//! No URL from an HTTP response is ever followed.
use super::Result;
use crate::model;
#[cfg(not(test))]
use crate::tos;
#[cfg(not(test))]
use alloc::sync::Arc;
use alloc::{format, vec::Vec};
#[cfg(not(test))]
use tls::{Client, Error, Transport, rustls};

#[cfg(not(test))]
// Each argument delta costs about 300 bytes of event framing, so a 32 KiB
// patch can exceed 1 MiB. Author's 16 MiB memory limit bounds this value.
const LIMIT: usize = if cfg!(ad24_plan_session) { 4 } else { 1 } * 1024 * 1024;
const BAD: &str = "Invalid HTTP framing";

/// Secrets have no Display or Debug. Also clear transient HTTP and form buffers.
pub struct Bytes(pub Vec<u8>);

impl Drop for Bytes {
    fn drop(&mut self) {
        model::wipe(&mut self.0);
    }
}

impl Bytes {
    pub fn text(&self) -> Result<&str> {
        core::str::from_utf8(&self.0).map_err(|_| "Invalid text")
    }
}

#[cfg(not(test))]
pub struct Endpoint {
    pub host: &'static str,
    pub ip: [u8; 4],
    pub port: u16,
    pub config: Arc<rustls::ClientConfig>,
}

#[derive(PartialEq)]
pub enum Media {
    Events,
    Missing,
    Other,
}

pub struct Reply {
    pub status: u16,
    pub body: Bytes,
    pub media: Media,
}

#[cfg(not(test))]
pub trait Check {
    fn ok(&self) -> Result<()>;
    #[cfg(ad24_plan_build)]
    fn after_wait(&self) -> Result<()> {
        Ok(())
    }
}

// TLS Transport can return only Io. Keep the original deadline observation
// outside the connection, without polling again after a transport failure.
#[cfg(ad24_plan_build)]
struct SourceCheck<'a> {
    inner: &'a dyn Check,
    expired: core::cell::Cell<bool>,
}

#[cfg(ad24_plan_build)]
impl Check for SourceCheck<'_> {
    fn after_wait(&self) -> Result<()> {
        self.ok()
    }

    fn ok(&self) -> Result<()> {
        let result = self.inner.ok();
        if result == Err("ChatGPT deadline passed") {
            self.expired.set(true);
        }
        result
    }
}

#[cfg(ad24_plan_build)]
fn source_exchange<T>(check: &dyn Check, run: impl FnOnce(&dyn Check) -> Result<T>) -> Result<T> {
    let observed = SourceCheck {
        inner: check,
        expired: core::cell::Cell::new(false),
    };
    let result = run(&observed);
    if observed.expired.get() {
        Err("ChatGPT deadline passed")
    } else {
        result
    }
}

#[cfg(ad24_build_fixture)]
fn expiry_controls() -> bool {
    struct Expired;
    impl Check for Expired {
        fn ok(&self) -> Result<()> {
            Err("ChatGPT deadline passed")
        }
    }
    [true, false].into_iter().all(|write| {
        source_exchange(&Expired, |check| {
            // No real handles. The check must fail before any syscall.
            let mut tcp = core::mem::ManuallyDrop::new(Tcp {
                handles: [0; 2],
                check,
            });
            let result = if write {
                tcp.send(b"x")
            } else {
                tcp.recv(&mut [0]).map(|_| ())
            };
            result.map_err(|_| "TLS transport failed")
        }) == Err("ChatGPT deadline passed")
    })
}

#[cfg(not(test))]
struct Tcp<'a> {
    handles: [u64; 2],
    check: &'a dyn Check,
}

#[cfg(not(test))]
impl Drop for Tcp<'_> {
    fn drop(&mut self) {
        for handle in self.handles {
            tos::close(handle);
        }
    }
}

#[cfg(not(test))]
fn wait_readable(
    check: &dyn Check,
    mut wait: impl FnMut() -> i64,
) -> core::result::Result<(), Error> {
    loop {
        check.ok().map_err(|_| Error::Io)?;
        let wake = wait();
        // Panel may have queued a lock while the relay closed the socket.
        // Sample it before interpreting either readiness or a wait error.
        #[cfg(ad24_plan_build)]
        if wake != 1 {
            check.after_wait().map_err(|_| Error::Io)?;
        }
        match wake {
            0 => return Ok(()),
            1 => continue,
            _ => return Err(Error::Io),
        }
    }
}

#[cfg(ad24_build_fixture)]
fn handshake_controls(endpoint: &Endpoint) -> bool {
    struct Blocked<'a, 'b> {
        check: &'a dyn Check,
        deadline: &'a super::Deadline<'b>,
        lock: &'a [u8],
    }
    impl Transport for Blocked<'_, '_> {
        fn send(&mut self, _: &[u8]) -> core::result::Result<(), Error> {
            Ok(()) // Discard the synthetic ClientHello.
        }
        fn recv(&mut self, _: &mut [u8]) -> core::result::Result<usize, Error> {
            let mut blocked = true;
            wait_readable(self.check, || {
                if core::mem::take(&mut blocked) {
                    return 1;
                }
                if let Some(input) = self.deadline.input.borrow_mut().as_mut() {
                    input.change = Some(input.account_change(self.lock));
                }
                0
            })?;
            Ok(0) // The relay EOF must not win over a queued lock.
        }
    }
    for (lock, expected) in [(&[0xff, 0][..], "cancelled"), (&[0xff][..], "stopped")] {
        // Never poll the actual Panel channel from this isolated input.
        let mut input = crate::Input {
            open: true,
            h: u64::MAX,
            session_end: u64::MAX,
            ..Default::default()
        };
        let deadline = super::Deadline::new(&mut input, 30);
        let result = source_exchange(&deadline, |check| {
            let io = Blocked {
                check,
                deadline: &deadline,
                lock,
            };
            Client::connect(endpoint.config.clone(), endpoint.host, io)
                .map(|_| ())
                .map_err(|_| "TLS connection failed")
        });
        if result.is_ok()
            || !deadline.stopped.get()
            || input.plan_failure(model::Error::Cancelled) != expected
        {
            return false;
        }
    }
    true
}

#[cfg(not(test))]
impl Transport for Tcp<'_> {
    fn send(&mut self, data: &[u8]) -> core::result::Result<(), Error> {
        for part in data.chunks(tos::CHUNK) {
            self.check.ok().map_err(|_| Error::Io)?;
            if tos::send(self.handles[0], part) < 0 {
                return Err(Error::Io);
            }
        }
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8]) -> core::result::Result<usize, Error> {
        let h = self.handles[1];
        wait_readable(self.check, || tos::wait_timeout(&[h], 100))?;
        let cap = tos::CHUNK.min(buf.len());
        match tos::recv(h, &mut buf[..cap]) {
            tos::E_CLOSED => Ok(0),
            n if n < 0 => Err(Error::Io),
            n => Ok(n as usize),
        }
    }
}

#[cfg(not(test))]
impl Endpoint {
    pub fn request(
        &self,
        path: &'static str,
        form: &[u8],
        bearer: Option<&Bytes>,
        check: &dyn Check,
    ) -> Result<Reply> {
        #[cfg(ad24_plan_build)]
        if path == "/v1/responses" {
            #[cfg(ad24_build_fixture)]
            if !expiry_controls() || !handshake_controls(self) {
                return Err("fixture failed");
            }
            return source_exchange(check, |observed| {
                let tcp = connect(self.ip, self.port, observed)?;
                self.send(path, form, bearer, tcp)
            });
        }
        let tcp = connect(self.ip, self.port, check)?;
        self.send(path, form, bearer, tcp)
    }

    fn send(
        &self,
        path: &'static str,
        form: &[u8],
        bearer: Option<&Bytes>,
        tcp: Tcp<'_>,
    ) -> Result<Reply> {
        let check = tcp.check;
        let mut conn =
            Client::connect(self.config.clone(), self.host, tcp).map_err(|err| match err {
                Error::Tls(rustls::Error::InvalidCertificate(_)) => "Certificate rejected",
                _ => "TLS connection failed",
            })?;
        check.ok()?;
        let method = if form.is_empty() { "GET" } else { "POST" };
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: TempleOS-Eve/1\r\nConnection: close\r\nAccept-Encoding: identity\r\n",
            self.host
        );
        if !form.is_empty() {
            let mime = if bearer.is_some() {
                "application/json"
            } else {
                "application/x-www-form-urlencoded"
            };
            head.push_str(&format!(
                "Content-Type: {mime}\r\nContent-Length: {}\r\n",
                form.len()
            ));
        }
        let mut request = Bytes(head.into_bytes());
        request
            .0
            .reserve(form.len() + bearer.map_or(0, |b| b.0.len()) + 128);
        if let Some(token) = bearer {
            request
                .0
                .extend_from_slice(b"Accept: text/event-stream\r\nAuthorization: Bearer ");
            request.0.extend_from_slice(&token.0);
            request.0.extend_from_slice(b"\r\n");
        }
        request.0.extend_from_slice(b"\r\n");
        request.0.extend_from_slice(form);
        conn.write(&request.0).map_err(|_| "TLS send failed")?;
        drop(request);
        let mut raw = Bytes(Vec::with_capacity(if bearer.is_none() {
            64 * 1024
        } else {
            LIMIT
        }));
        loop {
            check.ok()?;
            match conn.read() {
                Ok(Some(block)) => {
                    let block = Bytes(block);
                    if block.0.len() > raw.0.capacity() - raw.0.len() {
                        return Err("Reply too large");
                    }
                    raw.0.extend_from_slice(&block.0);
                }
                Ok(None) => break,
                // Some servers omit close_notify. Only a complete framed
                // message can succeed, never a body delimited by EOF.
                Err(Error::Truncated) => break,
                Err(_) => return Err("TLS receive failed"),
            }
        }
        let _ = conn.close();
        check.ok()?;
        parse(&raw.0)
    }
}

#[cfg(not(test))]
fn connect(ip: [u8; 4], port: u16, check: &dyn Check) -> Result<Tcp<'_>> {
    loop {
        check.ok()?;
        match tos::tcp_connect(ip, port) {
            Ok(handles) => return Ok(Tcp { handles, check }),
            Err(tos::E_LIMIT) => {
                tos::yield_now();
            }
            Err(_) => return Err("TCP unavailable"),
        }
    }
}

/// The helper sends only its public certificate before TLS. Verify it against
/// the host fingerprint entered in the panel before sending any login data.
/// Its trust store is never used to reach a live provider.
#[cfg(not(test))]
#[allow(
    dead_code,
    reason = "The standalone prototype embeds its own single-use root"
)]
pub fn callback(
    ip: [u8; 4],
    port: u16,
    pin: &[u8],
    body: &Bytes,
    check: &dyn Check,
) -> Result<(Reply, Arc<rustls::ClientConfig>)> {
    let mut tcp = connect(ip, port, check)?;
    tcp.send(b"Eve/1\n")
        .map_err(|_| "Start chatgpt_signin.py on this PC")?;
    let mut data = [0u8; tos::CHUNK];
    let mut size = 0;
    let len = loop {
        let read = tcp
            .recv(&mut data[size..])
            .map_err(|_| "Browser helper unavailable")?;
        if read == 0 {
            return Err("Start chatgpt_signin.py on this PC");
        }
        size += read;
        if size < 2 {
            continue;
        }
        let n = usize::from(u16::from_be_bytes([data[0], data[1]]));
        if n == 0 || n + 2 > data.len() || size > n + 2 {
            return Err("Invalid pairing certificate");
        }
        if size == n + 2 {
            break n;
        }
    };
    let der = &data[2..len + 2];
    let mut hash = tls::sha256();
    hash.update(der);
    if pin.len() != 16 || &hash.finish().as_ref()[..16] != pin {
        return Err("Pairing code changed. Press P to pair again.");
    }
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls::pki_types::CertificateDer::from(der))
        .map_err(|_| "Invalid pairing certificate")?;
    let config = tls::config(roots, tos::clock_time).map_err(|_| "No clock or entropy")?;
    let local = Endpoint {
        host: "callback.eve.test",
        ip,
        port,
        config: config.clone(),
    };
    let reply = local.send("/start", &body.0, None, tcp)?;
    Ok((reply, config))
}

fn split<'a>(data: &'a [u8], delim: &[u8]) -> Result<(&'a [u8], &'a [u8])> {
    let end = data
        .windows(delim.len())
        .position(|w| w == delim)
        .ok_or(BAD)?;
    Ok((&data[..end], &data[end + delim.len()..]))
}

fn parse(raw: &[u8]) -> Result<Reply> {
    let (head, mut data) = split(raw, b"\r\n\r\n")?;
    if head.len() > model::HEAD_MAX {
        return Err(BAD);
    }
    let mut lines = core::str::from_utf8(head).map_err(|_| BAD)?.split("\r\n");
    let first = lines
        .next()
        .ok_or(BAD)?
        .strip_prefix("HTTP/1.1 ")
        .ok_or(BAD)?;
    let status = first
        .split(' ')
        .next()
        .ok_or(BAD)?
        .parse::<u16>()
        .map_err(|_| BAD)?;
    let (mut size, mut chunked, mut mime) = (None, false, None);
    for line in lines {
        let (k, v) = line.split_once(':').ok_or(BAD)?;
        let v = v.trim();
        if k.is_empty() || k.bytes().any(|c| c <= 32 || c >= 127) {
            return Err(BAD);
        }
        if k.eq_ignore_ascii_case("content-length") {
            if size.is_some() || !v.bytes().all(|b| b.is_ascii_digit()) {
                return Err(BAD);
            }
            size = Some(v.parse::<usize>().map_err(|_| BAD)?);
        } else if k.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !v.eq_ignore_ascii_case("chunked") {
                return Err(BAD);
            }
            chunked = true;
        } else if k.eq_ignore_ascii_case("content-type") {
            if mime
                .replace(v.split(';').next().ok_or(BAD)?.trim())
                .is_some()
            {
                return Err(BAD);
            }
        } else if k.eq_ignore_ascii_case("content-encoding") && !v.eq_ignore_ascii_case("identity")
        {
            return Err(BAD);
        }
    }
    let mut body = Bytes(Vec::with_capacity(data.len()));
    if chunked && size.is_none() {
        loop {
            let (line, rest) = split(data, b"\r\n")?;
            if line.is_empty() || line.len() > 8 || !line.iter().all(u8::is_ascii_hexdigit) {
                return Err(BAD);
            }
            let len = usize::from_str_radix(core::str::from_utf8(line).map_err(|_| BAD)?, 16)
                .map_err(|_| BAD)?;
            let (bytes, end) = rest.split_at_checked(len).ok_or(BAD)?;
            data = end.strip_prefix(b"\r\n").ok_or(BAD)?;
            if len == 0 {
                if !data.is_empty() {
                    return Err(BAD);
                }
                break;
            }
            body.0.extend_from_slice(bytes);
        }
    } else if !chunked && size == Some(data.len()) {
        body.0.extend_from_slice(data);
    } else {
        return Err(BAD);
    }
    Ok(Reply {
        status,
        body,
        media: match mime {
            None => Media::Missing,
            Some(s) if s.eq_ignore_ascii_case("text/event-stream") => Media::Events,
            _ => Media::Other,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_or_discard() {
        let prefix = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream; charset=utf-8\r\n\r\n";
        let wire = [prefix.as_slice(), b"3\r\nabc\r\n1\r\nd\r\n0\r\n\r\n"].concat();
        for i in 0..wire.len() {
            assert!(parse(&wire[..i]).is_err());
        }
        let r = parse(&wire).unwrap();
        assert!(r.media == Media::Events && r.status == 200 && r.body.0 == b"abcd");
        assert!(parse(&[wire.as_slice(), b"more"].concat()).is_err());
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").is_ok());
        for h in [
            "Content-Length: 2",
            "Content-Length: 0\r\nContent-Length: 0",
            "Transfer-Encoding: chunked\r\nContent-Length: 0",
            "Transfer-Encoding: gzip",
            "Content-Length : 0",
        ] {
            assert!(parse(format!("HTTP/1.1 200 OK\r\n{h}\r\n\r\n").as_bytes()).is_err());
        }
    }
}
