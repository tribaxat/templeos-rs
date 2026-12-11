//! AD14 remote builds (#57, decision I80, docs/AD14-Remote-Build-Contract.md): the request a guest adapter sends to a
//! build service, the replies it reads and the signed result manifest it binds to the request.
//! No I/O and no cryptography: the adapter computes SHA-256 digests and verifies the manifest's
//! signature with the `tls` crate, then calls these checks. It uses `alloc` and the file
//! service's name rule `crate::app::name` only, so an application includes it by `#[path]`
//! beside `app.rs` and the modules that one names (`sys`, `gpt`, `elf`).
//!
//! Every message is LF-terminated text lines of `key value`, in a fixed order; anything else
//! (an unknown, missing, repeated or reordered line, a carriage return, a missing final LF) is
//! a [`Class::Protocol`] error. A well-formed line whose value differs from the request is
//! [`Class::Binding`].

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The outputs every build returns, in this order: the image and its AD8 install manifest.
pub const OUTPUTS: [&str; 2] = ["App.ELF", "App.TXT"];
/// Bytes of one output: the file service's `FILE_MAX`, through which the adapter stores it,
/// and the bound of an installed image (X1).
pub const OUTPUT_MAX: u64 = crate::sys::FILE_MAX as u64;
/// Files of a snapshot, as for an AD8 checkpoint, and bytes of each (`FILE_MAX`).
pub const FILES_MAX: usize = 32;
pub const FILE_MAX: u64 = crate::sys::FILE_MAX as u64;
/// Bytes of all files of a snapshot together: one `FILE_MAX`, so the adapter holds the
/// snapshot and its request body within a process's 16 MiB (X1).
pub const SNAPSHOT_MAX: u64 = FILE_MAX;
/// Bytes of the request text, a response head, a reply body other than an output, and the
/// signed manifest.
pub const TEXT_MAX: usize = 8192;
/// Bytes of a DER ECDSA P-256 signature: at most 72.
pub const SIG_MAX: usize = 72;

/// Why a build failed: the error classes of the contract this adapter can reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// No connection to the service.
    Offline,
    /// The service's certificate or the TLS session failed.
    Tls,
    /// The snapshot or the service profile is outside the bounds.
    InvalidInput,
    /// A reply is malformed.
    Protocol,
    /// A well-formed reply belongs to another request, job, service or toolchain.
    Binding,
    /// The manifest's signature is not the pinned key's.
    Signature,
    /// A downloaded output differs from its signed size or digest.
    Integrity,
    /// A download ended early.
    Incomplete,
    /// A declared output is over [`OUTPUT_MAX`].
    Limit,
    /// The service reports a failed build, or refused the toolchain.
    BuildFailed,
    Toolchain,
    /// The build did not finish in time.
    Timeout,
    /// The result could not be stored in the project.
    Storage,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::Offline => "offline",
            Class::Tls => "tls_identity",
            Class::InvalidInput => "invalid_input",
            Class::Protocol => "protocol_error",
            Class::Binding => "binding_mismatch",
            Class::Signature => "untrusted_signature",
            Class::Integrity => "integrity_failure",
            Class::Incomplete => "download_incomplete",
            Class::Limit => "limit_exceeded",
            Class::BuildFailed => "build_failed",
            Class::Toolchain => "unsupported_toolchain",
            Class::Timeout => "timeout",
            Class::Storage => "storage_failure",
        }
    }

    /// The fixed message shown to the user; service text never replaces it.
    pub fn message(self) -> &'static str {
        match self {
            Class::Offline => "Remote build unavailable: offline. Your project is unchanged.",
            Class::Tls => "Cannot authenticate the build service. No build data was sent.",
            Class::InvalidInput | Class::Toolchain => {
                "Remote build inputs are invalid or the pinned toolchain is unavailable."
            }
            Class::Protocol | Class::Binding => {
                "Build-service response is invalid or belongs to another request. Nothing was installed."
            }
            Class::Signature | Class::Integrity => {
                "Remote artifact verification failed. Nothing was installed."
            }
            Class::Incomplete => "Remote artifact download is incomplete. Nothing was installed.",
            Class::Limit => "Remote build limit reached. Nothing was installed.",
            Class::BuildFailed => "Remote compilation failed. Nothing was installed.",
            Class::Timeout => {
                "Remote build timed out. Nothing was installed; remote cancellation may be unconfirmed."
            }
            Class::Storage => "Build staging could not be saved. Nothing was installed.",
        }
    }
}

/// One file of the snapshot: its name in the project, size and SHA-256.
pub struct File<'a> {
    pub name: &'a str,
    pub size: u64,
    pub sha256: [u8; 32],
}

/// A build request: the service profile's identity and pinned toolchain, the application to
/// build and the declared snapshot, sorted by name.
pub struct Request<'a> {
    /// 32 lowercase hex digits, fresh per request.
    pub id: &'a str,
    pub service: &'a str,
    pub origin: &'a str,
    /// `<id> <version> <sha256 of the toolchain bundle>`.
    pub toolchain: &'a str,
    pub target: &'a str,
    /// The AD8 application name and version the install manifest must carry.
    pub app: &'a str,
    pub version: u32,
    /// The snapshot file compiled as the crate root.
    pub entry: &'a str,
    pub files: Vec<File<'a>>,
}

/// One printable ASCII word: 1 to 128 bytes, no space or control byte.
fn word(s: &str) -> bool {
    (1..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lowercase hex of even length to bytes; None otherwise.
pub fn unhex(s: &[u8]) -> Option<Vec<u8>> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    if !s.len().is_multiple_of(2) {
        return None;
    }
    s.chunks(2)
        .map(|p| Some(digit(p[0])? << 4 | digit(p[1])?))
        .collect()
}

/// A name the file service admits (`crate::app::name`): files, the entry and the application.
fn name(s: &str) -> bool {
    crate::app::name(s.as_bytes()).is_ok()
}

/// The configured origin: `https://` and one word without userinfo, query or fragment.
fn origin(s: &str) -> bool {
    s.strip_prefix("https://")
        .is_some_and(|h| word(h) && !h.contains(['@', '?', '#', '/']))
}

/// A job id: 1 to 64 letters, digits and hyphens.
fn job_id(j: &str) -> bool {
    (1..=64).contains(&j.len()) && j.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Exactly 64 lowercase hex digits.
fn sha(s: &str) -> bool {
    s.len() == 64 && unhex(s.as_bytes()).is_some()
}

/// A decimal without a leading zero, at most `max`.
fn decimal(s: &str, max: u64) -> Option<u64> {
    if s.is_empty() || s.len() > 20 || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| s.parse().ok())?
        .filter(|&n| n <= max)
}

impl Request<'_> {
    /// The `service`, `origin` and `request` lines, which request and manifest share.
    fn identity(&self) -> String {
        format!(
            "service {}\norigin {}\nrequest {}\n",
            self.service, self.origin, self.id
        )
    }

    /// The request text, which the adapter sends before the files' bytes in their order and
    /// whose SHA-256 the manifest must name. `InvalidInput` when a field or the snapshot is
    /// outside the bounds, or the entry is not one of its files.
    pub fn text(&self) -> Result<String, Class> {
        let fields = [self.id, self.service, self.target];
        let tool: Vec<&str> = self.toolchain.split(' ').collect();
        let ok = self.id.len() == 32
            && unhex(self.id.as_bytes()).is_some()
            && fields.iter().all(|f| word(f))
            && origin(self.origin)
            && name(self.app)
            && name(self.entry)
            && tool.len() == 3
            && word(tool[0])
            && word(tool[1])
            && sha(tool[2])
            && self.version > 0
            && (1..=FILES_MAX).contains(&self.files.len())
            && self.files.windows(2).all(|w| w[0].name < w[1].name)
            && self
                .files
                .iter()
                .all(|f| name(f.name) && f.size <= FILE_MAX)
            && self.files.iter().map(|f| f.size).sum::<u64>() <= SNAPSHOT_MAX
            && self.files.iter().any(|f| f.name == self.entry);
        if !ok {
            return Err(Class::InvalidInput);
        }
        let mut t = format!("rbuild 1\n{}", self.identity());
        t += &format!(
            "toolchain {}\ntarget {}\napp {} {}\nentry {}\n",
            self.toolchain, self.target, self.app, self.version, self.entry
        );
        for f in &self.files {
            t += &format!("file {} {} {}\n", f.name, f.size, hex(&f.sha256));
        }
        for o in OUTPUTS {
            t += &format!("output {o}\n");
        }
        t += "\n";
        if t.len() > TEXT_MAX {
            return Err(Class::InvalidInput);
        }
        Ok(t)
    }

    /// Checks the signed result manifest against this request, whose [`Request::text`] hashed
    /// to `request_sha256`, and the job the service acknowledged. Returns each output's size and
    /// SHA-256, in [`OUTPUTS`] order. The signature must already have been verified. A request
    /// that `text` refuses, or a job id outside the [`job`] rule, is `InvalidInput`.
    pub fn bind(
        &self,
        manifest: &[u8],
        request_sha256: &[u8; 32],
        job: &str,
    ) -> Result<[(u64, [u8; 32]); 2], Class> {
        self.text()?;
        if !job_id(job) {
            return Err(Class::InvalidInput);
        }
        let request_sha256 = hex(request_sha256);
        let want = format!(
            "rbuild-result 1\n{}request_sha256 {request_sha256}\njob {job}\ntoolchain {}\ntarget {}\napp {} {}\n",
            self.identity(),
            self.toolchain,
            self.target,
            self.app,
            self.version
        );
        let got = lines(manifest, TEXT_MAX)?;
        if got.len() != want.lines().count() + OUTPUTS.len() {
            return Err(Class::Protocol);
        }
        // Keys first, so a malformed manifest is Protocol even when a value also differs.
        let keys = want
            .lines()
            .map(|l| l.split_once(' ').map_or(l, |(k, _)| k));
        let keys = keys.chain(OUTPUTS.iter().map(|_| "output"));
        if got
            .iter()
            .zip(keys)
            .any(|(l, k)| l.split_once(' ').map(|(g, _)| g) != Some(k))
        {
            return Err(Class::Protocol);
        }
        let mut out = [(0, [0; 32]); 2];
        let mut names = [""; 2];
        for (i, l) in got[got.len() - 2..].iter().enumerate() {
            let f: Vec<&str> = l.split(' ').collect();
            let (size, digest) = match f[..] {
                [_, _, size, digest] if sha(digest) => (decimal(size, u64::MAX), digest),
                _ => return Err(Class::Protocol),
            };
            let d = unhex(digest.as_bytes()).ok_or(Class::Protocol)?;
            out[i] = (
                size.ok_or(Class::Protocol)?,
                d.try_into().map_err(|_| Class::Protocol)?,
            );
            names[i] = f[1];
        }
        // Then the values: every identity line and the exact output set, then the size cap.
        if got.iter().zip(want.lines()).any(|(g, w)| *g != w) || names != OUTPUTS {
            return Err(Class::Binding);
        }
        if out.iter().any(|&(size, _)| size > OUTPUT_MAX) {
            return Err(Class::Limit);
        }
        Ok(out)
    }

    /// The install manifest's first three lines must be this request's application and
    /// version: the AD8 install checks the rest against the image.
    pub fn bind_install(&self, text: &[u8]) -> Result<(), Class> {
        let head = format!("name={}\nabi=1\nversion={}\n", self.app, self.version);
        if text.starts_with(head.as_bytes()) {
            Ok(())
        } else {
            Err(Class::Binding)
        }
    }
}

/// `text` as LF-terminated lines of printable ASCII and spaces, at most `max` bytes.
fn lines(text: &[u8], max: usize) -> Result<Vec<&str>, Class> {
    let ok = text.len() <= max
        && text.ends_with(b"\n")
        && text
            .iter()
            .all(|&b| b == b'\n' || b == b' ' || b.is_ascii_graphic());
    let text = core::str::from_utf8(text)
        .ok()
        .filter(|_| ok)
        .ok_or(Class::Protocol)?;
    Ok(text[..text.len() - 1].split('\n').collect())
}

/// The job the service acknowledged: the body `job <id>`, an id of 1 to 64 letters, digits
/// and hyphens.
pub fn job(body: &[u8]) -> Result<&str, Class> {
    match lines(body, TEXT_MAX)?[..] {
        [l] => l
            .strip_prefix("job ")
            .filter(|j| job_id(j))
            .ok_or(Class::Protocol),
        _ => Err(Class::Protocol),
    }
}

/// A job's state, from a status body `state <name>` or `state failed <code>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    Succeeded,
    Cancelled,
    Failed(Class),
}

pub fn state(body: &[u8]) -> Result<State, Class> {
    let s = match lines(body, TEXT_MAX)?[..] {
        [l] => l.strip_prefix("state ").ok_or(Class::Protocol)?,
        _ => return Err(Class::Protocol),
    };
    Ok(match s {
        "queued" => State::Queued,
        "running" => State::Running,
        "succeeded" => State::Succeeded,
        "cancelled" => State::Cancelled,
        "failed build_failed" => State::Failed(Class::BuildFailed),
        "failed unsupported_toolchain" => State::Failed(Class::Toolchain),
        "failed invalid_input" => State::Failed(Class::InvalidInput),
        "failed limit_exceeded" => State::Failed(Class::Limit),
        _ => return Err(Class::Protocol),
    })
}

/// A result body: the signature in hex on the first line, then the manifest's exact bytes.
pub fn result(body: &[u8]) -> Result<(Vec<u8>, &[u8]), Class> {
    let n = body
        .iter()
        .position(|&b| b == b'\n')
        .ok_or(Class::Protocol)?;
    // Before decoding: a longer line is refused without an allocation of its size.
    if n > 2 * SIG_MAX {
        return Err(Class::Protocol);
    }
    let sig = unhex(&body[..n]).filter(|s| (1..=SIG_MAX).contains(&s.len()));
    let manifest = &body[n + 1..];
    match sig {
        Some(sig) if manifest.len() <= TEXT_MAX => Ok((sig, manifest)),
        _ => Err(Class::Protocol),
    }
}

/// The head of an HTTP/1.1 response at the start of `buf`: `Ok(None)` until its blank line
/// has arrived, then its status, `Content-Length` and the head's length. A head over
/// [`TEXT_MAX`], a status line other than `HTTP/1.1 <3 digits> ...`, a missing or repeated
/// `Content-Length`, a `Transfer-Encoding` or a `Content-Encoding`, and a header row that is
/// not a token name, a colon and a value (an empty name, a space before the colon, a folded
/// row, a bare CR or LF) is `Protocol`: bodies are raw bytes of a declared length.
pub fn head(buf: &[u8]) -> Result<Option<(u16, u64, usize)>, Class> {
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if buf.len() > TEXT_MAX {
            Err(Class::Protocol)
        } else {
            Ok(None)
        };
    };
    if end + 4 > TEXT_MAX {
        return Err(Class::Protocol);
    }
    let text = core::str::from_utf8(&buf[..end]).map_err(|_| Class::Protocol)?;
    if text.split("\r\n").any(|r| r.contains(['\r', '\n'])) {
        return Err(Class::Protocol);
    }
    let mut rows = text.split("\r\n");
    let status = rows
        .next()
        .and_then(|l| l.strip_prefix("HTTP/1.1 "))
        .and_then(|l| {
            l.get(..3)
                .filter(|_| l.len() == 3 || l.as_bytes()[3] == b' ')
        })
        .and_then(|s| decimal(s, 999).filter(|&s| s >= 100))
        .ok_or(Class::Protocol)?;
    let mut len = None;
    for row in rows {
        let (k, v) = row.split_once(':').ok_or(Class::Protocol)?;
        let tchar = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        if k.is_empty() || !k.bytes().all(tchar) {
            return Err(Class::Protocol);
        }
        let k = k.to_ascii_lowercase();
        if k == "transfer-encoding" || k == "content-encoding" {
            return Err(Class::Protocol);
        }
        if k == "content-length" {
            if len.is_some() {
                return Err(Class::Protocol);
            }
            let v = v.trim_matches([' ', '\t']);
            len = Some(decimal(v, u32::MAX.into()).ok_or(Class::Protocol)?);
        }
    }
    Ok(Some((status as u16, len.ok_or(Class::Protocol)?, end + 4)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> Request<'static> {
        Request {
            id: "0123456789abcdef0123456789abcdef",
            service: "fixture-builder",
            origin: "https://tls.test:443",
            toolchain: "rustc 1.0.0 ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            target: "x86_64-unknown-none",
            app: "Hello",
            version: 1,
            entry: "main.rs",
            files: alloc::vec![
                File {
                    name: "main.rs",
                    size: 3,
                    sha256: [1; 32]
                },
                File {
                    name: "tos.rs",
                    size: 0,
                    sha256: [2; 32]
                },
            ],
        }
    }

    const RSHA: &[u8; 32] = &[0x44; 32];

    fn manifest() -> String {
        let r = req();
        format!(
            "rbuild-result 1\nservice fixture-builder\norigin https://tls.test:443\nrequest {}\n\
             request_sha256 {}\njob job-1\ntoolchain {}\ntarget x86_64-unknown-none\napp Hello 1\n\
             output App.ELF 3 {}\noutput App.TXT 2 {}\n",
            r.id,
            hex(RSHA),
            r.toolchain,
            hex(&[0xab; 32]),
            hex(&[4; 32])
        )
    }

    #[test]
    fn request_text() {
        let t = req().text().unwrap();
        assert_eq!(
            t,
            format!(
                "rbuild 1\nservice fixture-builder\norigin https://tls.test:443\n\
                 request 0123456789abcdef0123456789abcdef\ntoolchain {}\n\
                 target x86_64-unknown-none\napp Hello 1\nentry main.rs\nfile main.rs 3 {}\n\
                 file tos.rs 0 {}\noutput App.ELF\noutput App.TXT\n\n",
                req().toolchain,
                hex(&[1; 32]),
                hex(&[2; 32])
            )
        );
    }

    #[test]
    fn request_refusals() {
        let bad: [fn(&mut Request<'static>); 31] = [
            |r| r.id = "0123456789abcdef0123456789abcdeF",
            |r| r.id = "0123",
            |r| r.service = "two words",
            |r| r.origin = "",
            |r| r.origin = "http://tls.test",
            |r| r.origin = "https://",
            |r| r.origin = "https://u@tls.test",
            |r| r.origin = "https://tls.test?q",
            |r| r.origin = "https://tls.test#f",
            |r| r.origin = "https://tls.test/p",
            |r| r.files[0].name = "../x",
            |r| r.files[0].name = "/etc/p",
            |r| r.files[0].name = "a\\b",
            |r| r.files[0].name = "a*",
            |r| r.files[0].name = "~x",
            |r| r.files[0].name = ".hidden",
            |r| r.files[0].name = "x.Z",
            |r| r.files[0].name = "a b",
            |r| r.files[0].name = "abcdefghijabcdefghijabcdefghijabcdefgh",
            |r| r.entry = "../main.rs",
            |r| r.app = "../Hello",
            |r| r.app = ".Hello",
            |r| r.app = "Hello.Z",
            |r| r.target = "",
            |r| r.toolchain = "rustc 1.0.0",
            |r| r.toolchain = "rustc 1.0.0 latest",
            |r| r.version = 0,
            |r| r.entry = "lib.rs",
            |r| r.files.reverse(),
            |r| r.files[1].size = FILE_MAX + 1,
            |r| r.files.clear(),
        ];
        for (i, f) in bad.iter().enumerate() {
            let mut r = req();
            f(&mut r);
            assert_eq!(r.text(), Err(Class::InvalidInput), "case {i}");
        }
        // FILES_MAX files of distinct, longest names fit; one more is refused.
        let names: Vec<String> = (0..=FILES_MAX)
            .map(|i| format!("{i:02}{}", "x".repeat(35)))
            .collect();
        let mut r = req();
        r.files = names[..FILES_MAX]
            .iter()
            .map(|n| File {
                name: n,
                size: SNAPSHOT_MAX / FILES_MAX as u64,
                sha256: [0; 32],
            })
            .collect();
        r.entry = names[0].as_str();
        let t = r.text().unwrap();
        assert!(t.len() <= TEXT_MAX);
        // One byte past the snapshot's total is refused (X1).
        r.files[1].size += 1;
        assert_eq!(r.text(), Err(Class::InvalidInput));
        r.files[1].size -= 1;
        r.files.push(File {
            name: &names[FILES_MAX],
            size: 0,
            sha256: [0; 32],
        });
        assert_eq!(r.text(), Err(Class::InvalidInput));
    }

    #[test]
    fn bind_good() {
        let out = req().bind(manifest().as_bytes(), RSHA, "job-1").unwrap();
        assert_eq!(out, [(3, [0xab; 32]), (2, [4; 32])]);
    }

    #[test]
    fn bind_refuses_bad_arguments() {
        let m = manifest();
        // A job id outside the rule, and a request text() refuses, never bind.
        for job in ["", "a/b", "job 1"] {
            assert_eq!(
                req().bind(m.as_bytes(), RSHA, job),
                Err(Class::InvalidInput)
            );
        }
        let mut r = req();
        r.entry = "../main.rs";
        assert_eq!(
            r.bind(m.as_bytes(), RSHA, "job-1"),
            Err(Class::InvalidInput)
        );
        // An empty digest in the manifest is no match for any request.
        let empty = m.replace(&format!("request_sha256 {}", hex(RSHA)), "request_sha256 ");
        assert_ne!(
            req().bind(empty.as_bytes(), RSHA, "job-1").map(|_| ()),
            Ok(())
        );
    }

    #[test]
    fn bind_mismatches() {
        let m = manifest();
        let other_req = m.replace(
            "0123456789abcdef0123456789abcdef",
            "0123456789abcdef0123456789abcde0",
        );
        let other_tool = m.replace("rustc 1.0.0", "rustc 1.0.1");
        for (i, (text, sha, job)) in [
            (other_req.as_str(), RSHA, "job-1"),
            (other_tool.as_str(), RSHA, "job-1"),
            (m.as_str(), RSHA, "job-2"),
            (&m.replace("app Hello 1", "app Other 1"), RSHA, "job-1"),
            (
                &m.replace("origin https://tls.test:443", "origin https://x.test:443"),
                RSHA,
                "job-1",
            ),
            (
                &m.replace("output App.TXT", "output App.BIN"),
                RSHA,
                "job-1",
            ),
            (
                &m.replace("service fixture-builder", "service other"),
                RSHA,
                "job-1",
            ),
            (
                &m.replace("target x86_64-unknown-none", "target x86_64-unknown-uefi"),
                RSHA,
                "job-1",
            ),
            (&m.replace("app Hello 1", "app Hello 2"), RSHA, "job-1"),
            // A differing output name wins over an output over the cap.
            (
                &m.replace(
                    "output App.TXT 2",
                    &format!("output App.BIN {}", OUTPUT_MAX + 1),
                ),
                RSHA,
                "job-1",
            ),
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(
                req().bind(text.as_bytes(), sha, job),
                Err(Class::Binding),
                "case {i}"
            );
        }
        assert_eq!(
            req().bind(m.as_bytes(), &[0x55; 32], "job-1"),
            Err(Class::Binding)
        );
    }

    #[test]
    fn bind_malformed() {
        let m = manifest();
        let digest = hex(&[0xab; 32]);
        let cases = [
            m.replace("rbuild-result 1\n", ""),
            m.replace("job job-1\n", "job job-1\njob job-1\n"),
            m.replace('\n', "\r\n"),
            m[..m.len() - 1].into(),
            m.clone() + "extra 1\n",
            m.replace("service", "servic"),
            m.replace(&format!("App.ELF 3 {digest}"), "App.ELF 03 x"),
            m.replace(
                &format!("App.ELF 3 {digest}"),
                &format!("App.ELF 3 {}", digest.to_uppercase()),
            ),
            m.replace(
                &format!("App.ELF 3 {digest}"),
                &format!("App.ELF -3 {digest}"),
            ),
            m.replace(
                &format!("App.ELF 3 {digest}"),
                &format!("App.ELF 3 {digest} more"),
            ),
            m.replace("output App.ELF", "output\tApp.ELF"),
            // A malformed line wins over a value that also differs.
            m.replace("job-1", "job-2").replace("target", "targe"),
        ];
        for (i, c) in cases.iter().enumerate() {
            assert_eq!(
                req().bind(c.as_bytes(), RSHA, "job-1"),
                Err(Class::Protocol),
                "case {i}"
            );
        }
        let big = m.replace(" 3 ", &format!(" {} ", OUTPUT_MAX + 1));
        assert_eq!(req().bind(big.as_bytes(), RSHA, "job-1"), Err(Class::Limit));
        let fits = m.replace(" 3 ", &format!(" {OUTPUT_MAX} "));
        assert!(req().bind(fits.as_bytes(), RSHA, "job-1").is_ok());
        let pad = m.replace("job-1", &"j".repeat(TEXT_MAX));
        assert_eq!(
            req().bind(pad.as_bytes(), RSHA, "job-1"),
            Err(Class::Protocol)
        );
    }

    #[test]
    fn install_manifest() {
        let r = req();
        assert_eq!(
            r.bind_install(b"name=Hello\nabi=1\nversion=1\nsize=3\ncrc=0\n"),
            Ok(())
        );
        for t in [
            &b"name=Other\nabi=1\nversion=1\n"[..],
            b"name=Hello\nabi=1\nversion=2\n",
            b"name=Hello\n",
        ] {
            assert_eq!(r.bind_install(t), Err(Class::Binding));
        }
    }

    #[test]
    fn replies() {
        assert_eq!(job(b"job job-1\n"), Ok("job-1"));
        for b in [
            &b"job \n"[..],
            b"job a b\n",
            b"job a/b\n",
            b"job a",
            b"x a\n",
            b"job a\njob b\n",
        ] {
            assert_eq!(job(b), Err(Class::Protocol));
        }
        assert_eq!(
            job(format!("job {}\n", "a".repeat(65)).as_bytes()),
            Err(Class::Protocol)
        );
        assert_eq!(state(b"state running\n"), Ok(State::Running));
        assert_eq!(
            state(b"state failed build_failed\n"),
            Ok(State::Failed(Class::BuildFailed))
        );
        for b in [
            &b"state done\n"[..],
            b"state failed other\n",
            b"state running",
            b"state  running\n",
        ] {
            assert_eq!(state(b), Err(Class::Protocol));
        }
        assert_eq!(
            result(b"0a0b\nrbuild-result 1\n"),
            Ok((alloc::vec![10, 11], &b"rbuild-result 1\n"[..]))
        );
        let long = format!("{}\nm\n", "00".repeat(SIG_MAX + 1));
        // A 4 MiB first line is refused before it is decoded.
        let huge = [&[b'0'; 4 << 20][..], b"\nm\n"].concat();
        let big = format!("0a\n{}", "m".repeat(TEXT_MAX + 1));
        for b in [
            &b"0a0\nm\n"[..],
            b"\nm\n",
            b"0A\nm\n",
            b"0a",
            long.as_bytes(),
            &huge,
            big.as_bytes(),
        ] {
            assert_eq!(result(b), Err(Class::Protocol));
        }
    }

    #[test]
    fn http_head() {
        let h = b"HTTP/1.1 202 Accepted\r\nContent-Length: 10\r\nServer: x\r\n\r\nbody";
        assert_eq!(head(h), Ok(Some((202, 10, h.len() - 4))));
        assert_eq!(
            head(b"HTTP/1.1 200\r\ncontent-length:0\r\n\r\n"),
            Ok(Some((200, 0, 34)))
        );
        assert_eq!(head(b"HTTP/1.1 200 OK\r\nContent-Len"), Ok(None));
        assert_eq!(
            head(b"HTTP/1.1 200 OK\r\nContent-Length:\t5 \t\r\n\r\n"),
            Ok(Some((200, 5, 40)))
        );
        for h in [
            &b"HTTP/1.0 200 OK\r\nContent-Length: 1\r\n\r\n"[..],
            b"HTTP/1.1 20 OK\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 2000 OK\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 01\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 4294967296\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nBroken\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\n: x\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length : 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nX: a\r\n b\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nX: a\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\nX: a\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nX: a\rb\r\nContent-Length: 1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 1\x0b\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length:\u{a0}1\r\n\r\n".as_bytes(),
        ] {
            assert_eq!(
                head(h),
                Err(Class::Protocol),
                "{}",
                String::from_utf8_lossy(h)
            );
        }
        let long = [b"HTTP/1.1 200 OK\r\nX: ".as_slice(), &[b'a'; TEXT_MAX]].concat();
        assert_eq!(head(&long), Err(Class::Protocol));
        let long = [long.as_slice(), b"\r\nContent-Length: 1\r\n\r\n"].concat();
        assert_eq!(head(&long), Err(Class::Protocol));
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(
            unhex(hex(&[0, 0x7f, 0xff]).as_bytes()),
            Some(alloc::vec![0, 0x7f, 0xff])
        );
        assert_eq!(unhex(b"0"), None);
        assert_eq!(unhex(b"0g"), None);
        assert!(Class::Integrity.message().contains("Nothing was installed"));
    }
}
