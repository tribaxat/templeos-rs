//! `build`, the AD17 local build (T7, #324, docs/AD17-Build.md, decision I108): compiles and
//! links the project of the current directory in the guest, with the SDK volume's `rustc.wasm`
//! and `wild.wasm` run by the installed runtime `wasi` (T6), and leaves `App.ELF` and `App.TXT`
//! in the project for AD8's install, as `rbuild` does for a remote build, with AD18's build
//! record `Build.REC` (`klib::pkg`): the command, the SDK's toolchain and sysroot digests, the
//! project's files the compiler read (its dep-info) as they were when the build started, and the
//! image.
//!
//! `build <app> <release>`, launched from `/<project>`: the crate root is the project's `main.rs`.
//! Every line of its own starts `build ` on standard output and in the debug log: the build
//! location first, then `built`, `failed <reason>` or `cancelled`. The compiler's lines are
//! relayed as they come, in rustc's short form `main.rs:3:5: error[E0425]: ...` with the path
//! relative to the project, which the editor's Ctrl+G and the agent's `diagnostics` read. A line
//! `cancel` on standard input, or 120 seconds, ends the runtime. Exit status: 0 built, 1 failed,
//! 2 bad arguments, 3 cancelled.
#![no_std]
#![no_main]
extern crate alloc;

// The name and manifest rules of AD8, which need these modules.
#[allow(dead_code)]
#[path = "../../klib/src/app.rs"]
mod app;
#[allow(dead_code)]
#[path = "../../klib/src/elf.rs"]
mod elf;
#[allow(dead_code)]
#[path = "../../klib/src/gpt.rs"]
mod gpt;
#[allow(dead_code)]
#[path = "../../klib/src/pkg.rs"]
mod pkg;
#[allow(dead_code)]
#[path = "../../klib/src/sys.rs"]
mod sys;
#[path = "../sdk/tos.rs"]
mod tos;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Seconds from the launch of the runtime to its end, link included (AD15's build bound).
const DEADLINE: u64 = 120;
/// Seconds a cancelled runtime gets to end.
const GRACE: u64 = 3;
/// Bytes of compiler output relayed; later output is counted in bytes, not shown.
const RELAY_MAX: usize = 12 << 10;
/// The linker's output, renamed to `App.ELF` only after the checks: a build ended during the
/// link, even by a hard cancel that runs none of this command's code, leaves no partial `App.ELF`.
const LINKED: &str = "Link.TMP";
/// rustc's dep-info: the files the compiler read, which the build record binds.
const DEPS: &str = "Deps.TMP";
/// What a build leaves in the project, and a remote build's manifest and signature, which a
/// local build makes stale; all are removed first, so a failed build leaves none of them.
const STORED: [&str; 7] = ["App.ELF", "App.TXT", "Build.MAN", "Build.SIG", "Build.REC", LINKED, DEPS];
const RUSTC: &str = "/sdk/rustc.wasm --edition 2024 --target x86_64-unknown-none -C code-model=small \
    -C relocation-model=pie -C panic=abort -C opt-level=1 -C strip=debuginfo --error-format=short \
    --sysroot /sdk/sysroot --crate-type staticlib -o /tmp/App.a";
const WILD: &str = "--then /sdk/wild.wasm -m elf_x86_64 -u _start /tmp/App.a --as-needed -Bstatic \
    --eh-frame-hdr -z noexecstack --gc-sections -pie -z relro -z now --strip-debug --entry=_start \
    --no-dynamic-linker -o";

fn say(line: &str) {
    let line = format!("build {line}");
    tos::debug(line.as_bytes());
    tos::stdout(format!("{line}\n").as_bytes());
}

/// Seconds on the clock; `u64::MAX` when it cannot be read, which ends the build at once as a
/// clock failure (fails closed).
fn now() -> u64 {
    tos::clock_time().unwrap_or(u64::MAX)
}

/// Whether a `cancel` line came on standard input, read without waiting.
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

/// The runtime's output as it is relayed: whole lines, the project's guest directory cut from
/// their start, at most `RELAY_MAX` bytes.
struct Relay {
    prefix: Vec<u8>,
    held: [Vec<u8>; 2],
    shown: usize,
    /// Set once a line does not fit; no later line is shown either.
    full: bool,
    /// Bytes not shown: past `RELAY_MAX`, or lost because the reader did not take them.
    omitted: usize,
    /// The runtime's last own note, `wasirt: <module>: <end>`.
    last: Vec<u8>,
}

impl Relay {
    fn line(&mut self, l: &[u8]) {
        let l = l.strip_prefix(&self.prefix[..]).unwrap_or(l);
        if let Some(n) = l.strip_prefix(b"wasirt: ") {
            self.last = n.to_vec();
        }
        self.full |= self.shown + l.len() >= RELAY_MAX;
        if !self.full && tos::stdout(&[l, b"\n"].concat()) >= 0 {
            self.shown += l.len() + 1;
        } else {
            self.omitted += l.len() + 1;
        }
    }

    fn take(&mut self, k: usize, bytes: &[u8]) {
        self.held[k].extend_from_slice(bytes);
        while let Some(i) = self.held[k].iter().position(|&c| c == b'\n') {
            let l: Vec<u8> = self.held[k].drain(..=i).collect();
            self.line(&l[..i]);
        }
        // A line that never ends is cut, so the runtime's output cannot exhaust this heap.
        if self.held[k].len() > RELAY_MAX {
            let l = core::mem::take(&mut self.held[k]);
            self.line(&l);
        }
    }

    fn flush(&mut self) {
        for k in 0..2 {
            let l = core::mem::take(&mut self.held[k]);
            if !l.is_empty() {
                self.line(&l);
            }
        }
    }
}

enum End {
    Status(i64),
    Cancelled,
    Timeout,
    Clock,
}

/// The runtime's command line for `project`, which the build record keeps as its `flags`.
fn command(project: &str) -> String {
    format!("wasi --map /{project}=. --map /sdk=L: {RUSTC} --emit dep-info=/{project}/{DEPS},link /{project}/main.rs {WILD} /{project}/{LINKED}")
}

/// The record's toolchain lines from the SDK drive's `Manifest.TXT` (`pkg::toolchain`).
fn toolchain() -> Option<String> {
    let h = tos::open(b"Manifest.TXT", tos::OPEN_SDK).ok()?;
    let (mut data, mut m) = (Vec::new(), [0u8; tos::CHUNK]);
    let end = loop {
        match tos::read(h, &mut m) {
            0 => break true,
            n if n < 0 || data.len() > 64 << 10 => break false, // the SDK manifest's bound
            n => data.extend_from_slice(&m[..n as usize]),
        }
    };
    tos::close(h);
    pkg::toolchain(&data).ok().filter(|_| end)
}

/// Every file of the project that may be a source (`pkg::is_source`), each with its size and
/// CRC-32, read before the compiler starts: an edit during the build leaves a record that names
/// the old content, so the install refuses the image.
fn sources(project: &str) -> Option<Vec<(Vec<u8>, u32, u32)>> {
    let mut list = alloc::vec![0u8; 16 << 10];
    let n = usize::try_from(tos::dir_list(project.as_bytes(), &mut list)).ok()?;
    let mut out = Vec::new();
    for e in list[..n].split(|&c| c == 0).filter(|e| e.first() == Some(&b'f')) {
        let name = &e[1..];
        if pkg::is_source(name) {
            let data = tos::read_file(&[project.as_bytes(), b"/", name].concat(), tos::FILE_MAX).ok()?;
            out.push((name.to_vec(), data.len() as u32, gpt::crc32(&[&data])));
        }
    }
    out.sort();
    Some(out)
}

/// The project's files in rustc's dep-info `text` (`/<project>/<name>:` lines), in name order.
fn deps<'a>(text: &'a [u8], project: &str) -> Vec<&'a [u8]> {
    let dir = format!("/{project}/");
    let mut d: Vec<&[u8]> = text
        .split(|&c| c == b'\n')
        .filter_map(|l| l.strip_suffix(b":")?.strip_prefix(dir.as_bytes()))
        .collect();
    d.sort();
    d.dedup();
    d
}

/// The build record of the image: the files the compiler read, each as it was before the build
/// (`snap`), checked as the install checks it (`pkg::record`); or why there is none.
fn record_of(project: &str, inputs: &Inputs, image: (u32, u32)) -> Result<Vec<u8>, String> {
    let text = tos::read_file(format!("{project}/{DEPS}").as_bytes(), 64 << 10).map_err(|e| format!("rustc's dep-info could not be read ({e})"))?;
    let mut list = Vec::new();
    for d in deps(&text, project) {
        let s = inputs.snap.iter().find(|(n, ..)| &n[..] == d);
        let Some((n, size, crc)) = s else {
            return Err(format!("{} was not a readable project file when the build started", String::from_utf8_lossy(d)));
        };
        list.push(pkg::Source { name: n, size: *size, crc: *crc });
    }
    let rec = pkg::text(inputs.name, inputs.version, &command(project), &inputs.tools, &list, image);
    match pkg::record(&rec) {
        Ok(_) => Ok(rec),
        Err(_) => Err(format!("the build record breaks its rules ({} sources, at most {})", list.len(), pkg::SOURCES_MAX)),
    }
}

/// What the record needs besides the build: the application, the toolchain and the snapshot.
struct Inputs<'a> {
    name: &'a str,
    version: &'a str,
    tools: String,
    snap: Vec<(Vec<u8>, u32, u32)>,
}

/// Runs the runtime confined to `project` without the network, relaying its output, to its
/// end, a cancel or the deadline.
fn run(project: &str, relay: &mut Relay) -> Result<End, i64> {
    let line = command(project);
    let words: Vec<&str> = line.split_whitespace().collect();
    let mut req = (words.len() as u32).to_le_bytes().to_vec();
    for w in &words {
        req.extend_from_slice(w.as_bytes());
        req.push(0);
    }
    req.extend_from_slice(format!("/{project}\0").as_bytes());
    let mut h = [0u64; 4];
    let r = tos::launch(&req, tos::LAUNCH_CONFINE | tos::SPAWN_STDERR, &mut h);
    if r != 0 {
        return Err(r);
    }
    tos::close(h[1]);
    let deadline = now().saturating_add(DEADLINE);
    let (mut input, mut open, mut stop, mut drained, mut grace) = (true, [true, true], None, None, None);
    let mut m = [0; tos::CHUNK];
    loop {
        // One chunk per stream per round, so a runtime that writes without end still meets the
        // cancel and the deadline below.
        for (k, &s) in [h[2], h[3]].iter().enumerate() {
            if open[k] && tos::wait_poll(&[s]) == 0 {
                let n = tos::recv(s, &mut m);
                if n < 0 {
                    open[k] = false;
                } else {
                    relay.take(k, &m[..n as usize]);
                }
            }
        }
        let ended = tos::wait_poll(&[h[0]]) == 0;
        // An ended runtime's streams get a second to drain, as the agent gives its tools, or
        // without a clock until both close, which an ended runtime's do; a cancelled one that has
        // not ended after `GRACE` seconds is left behind.
        let t = now();
        let timed = t != u64::MAX;
        if ended && (!open[0] && !open[1] || timed && t >= *drained.get_or_insert(t.saturating_add(1)))
            || grace.is_some_and(|g| t >= g)
        {
            break;
        }
        if stop.is_none() && !ended {
            stop = if cancel_asked(&mut input) {
                Some(End::Cancelled)
            } else if !timed || deadline == u64::MAX {
                // A clock that failed now, or at the launch, which left no deadline.
                Some(End::Clock)
            } else if t >= deadline {
                Some(End::Timeout)
            } else {
                None
            };
            if stop.is_some() {
                tos::cancel(h[0]);
                grace = Some(t.saturating_add(GRACE));
            }
        }
        tos::yield_now();
    }
    relay.flush();
    // A stopped runtime may not have ended: its status is not waited for, and closing its handle
    // leaves it to the kernel, which ends every child with its launcher (AD6).
    let status = if stop.is_none() { tos::wait(h[0]) } else { 0 };
    for x in [h[0], h[2], h[3]] {
        tos::close(x);
    }
    Ok(stop.unwrap_or(End::Status(status)))
}

/// Builds and checks the image; the line that ends the build and the exit status. `inputs` holds
/// what the build record needs besides the image and the dep-info: the application, the toolchain
/// lines and the snapshot of the project's files.
fn build(project: &str, head: &str, inputs: &Inputs) -> (String, u32) {
    let mut relay = Relay {
        prefix: format!("/{project}/").into_bytes(),
        held: [Vec::new(), Vec::new()],
        shown: 0,
        full: false,
        omitted: 0,
        last: Vec::new(),
    };
    let end = run(project, &mut relay);
    if relay.omitted > 0 {
        say(&format!("{} more bytes of the compiler's output not shown", relay.omitted));
    }
    let last = String::from_utf8_lossy(&relay.last);
    match end {
        Err(e) => (format!("failed: the runtime `wasi` could not be launched ({e})"), 1),
        Ok(End::Cancelled) => (String::from("cancelled: nothing was built"), 3),
        Ok(End::Timeout) => (format!("failed timeout: the build passed {DEADLINE} seconds"), 1),
        Ok(End::Clock) => (String::from("failed clock: the clock could not be read"), 1),
        Ok(End::Status(s)) if s != 0 => (format!("failed: {last} (runtime status {s})"), 1),
        Ok(End::Status(_)) => {
            let Ok(image) = tos::read_file(format!("{project}/{LINKED}").as_bytes(), tos::FILE_MAX) else {
                return (format!("failed: the linker left no {LINKED}"), 1);
            };
            let text = format!("{head}size={}\ncrc={:08x}\n", image.len(), gpt::crc32(&[&image]));
            // AD8's own checks, which the install repeats: the manifest and `elf::check_app`.
            if app::manifest(text.as_bytes()).and_then(|m| m.check(&image[..])).is_err() {
                return (format!("failed check: the linked {LINKED} fails AD8's image checks"), 1);
            }
            // `App.TXT` only beside a whole `App.ELF`.
            if tos::rename(format!("{project}/{LINKED}").as_bytes(), format!("{project}/App.ELF").as_bytes()) != 0 {
                return (String::from("failed: App.ELF could not be written"), 1);
            }
            let rec = match record_of(project, inputs, (image.len() as u32, gpt::crc32(&[&image]))) {
                Ok(r) => r,
                Err(why) => return (format!("failed record: {why}"), 1),
            };
            let (t, r) = (format!("{project}/App.TXT"), format!("{project}/Build.REC"));
            match tos::files_write(&[(t.as_bytes(), text.as_bytes()), (r.as_bytes(), &rec)]) {
                2 => (format!("built: {project}/App.ELF {} bytes; ready to review installation", image.len()), 0),
                _ => (String::from("failed: App.TXT and Build.REC could not be written"), 1),
            }
        }
    }
}

fn main() -> u32 {
    // `app_launch` gives the installed name as the first argument; a Run.TXT image has none.
    let named = tos::cwd().is_some() as usize;
    let args: Vec<&str> = tos::args().skip(named).map(|a| core::str::from_utf8(a).unwrap_or("")).collect();
    let project = tos::cwd().and_then(|c| c.strip_prefix(b"/")).filter(|p| app::name(p).is_ok());
    let (Some(project), &[name, version]) = (project, &args[..]) else {
        say("usage: build <app> <release>, from the project's directory");
        return 2;
    };
    let project = core::str::from_utf8(project).unwrap_or_default();
    let head = format!("name={name}\nabi=1\nversion={version}\n");
    if app::manifest(format!("{head}size=0\ncrc=00000000\n").as_bytes()).is_err() {
        say("failed: the application name or version breaks AD8's manifest rule");
        return 2;
    }
    for f in STORED {
        tos::remove(format!("{project}/{f}").as_bytes());
    }
    say(&format!(
        "Build location: Local - rustc.wasm and wild.wasm of the SDK drive L, project {project}, app {name} {version}"
    ));
    // The sources as the compiler will read them: an edit during the build makes the record
    // name the old ones, so the install refuses the image (`pkg::Record::check`).
    let (Some(tools), Some(snap)) = (toolchain(), sources(project)) else {
        say("failed: the SDK's Manifest.TXT or the project's files could not be read");
        return 1;
    };
    let inputs = Inputs { name, version, tools, snap };
    let (line, code) = build(project, &head, &inputs);
    if code != 0 {
        tos::remove(format!("{project}/App.ELF").as_bytes());
    }
    for f in [LINKED, DEPS] {
        tos::remove(format!("{project}/{f}").as_bytes());
    }
    say(&line);
    code
}
