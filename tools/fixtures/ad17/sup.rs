//! The AD17 T6 supervisor (#323, docs/AD17-WASI.md), image 0 of `test_ad17_wasi.py`'s
//! `/Modern/Run.TXT`, with the arguments `<runtime size> <runtime crc>` of image 1, the runtime
//! `tools/apps/wasi.rs`. It installs the runtime as `wasi` with a 1 GiB grant, puts the
//! sources into the project `ws`, and launches the runtime confined to `ws` without `LAUNCH_NET`
//! to build `hello.rs` and `files.rs` with the SDK's `rustc.wasm` and `wild.wasm`. Each image is
//! installed from the project and run. Then a build that reads the project `other` and a module
//! that calls outside the recorded set, and the check that the builds left nothing on drive C.
//! Each row is reported as `test ad17.<row> pass|fail`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../session.rs"]
#[allow(dead_code)]
mod session;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::vec::Vec;
use session::put;
use tos::*;

const RUNTIME: u64 = 1;
const BUILD: u64 = 2;
const SOURCES: [(&[u8], &[u8]); 4] = [
    (b"ws/hello.rs", include_bytes!("../ad8/hello.rs")),
    (b"ws/files.rs", include_bytes!("../../apps/files.rs")),
    (b"ws/mod.rs", include_bytes!("../../../klib/src/shell/mod.rs")),
    (b"ws/expand.rs", include_bytes!("../../../klib/src/shell/expand.rs")),
];
/// A module whose `_start` calls `wasi_snapshot_preview1::sock_accept` (the bytes of `SOCK`
/// in `wasirt/src/tests.rs`).
const SOCK: &[u8] = &[
    0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00, 0x01, 0x0B, 0x02, 0x60, 0x00, 0x00, 0x60, 0x03,
    0x7F, 0x7F, 0x7F, 0x01, 0x7F, 0x02, 0x26, 0x01, 0x16, b'w', b'a', b's', b'i', b'_', b's', b'n',
    b'a', b'p', b's', b'h', b'o', b't', b'_', b'p', b'r', b'e', b'v', b'i', b'e', b'w', b'1', 0x0B,
    b's', b'o', b'c', b'k', b'_', b'a', b'c', b'c', b'e', b'p', b't', 0x00, 0x01, 0x03, 0x02, 0x01,
    0x00, 0x05, 0x03, 0x01, 0x00, 0x01, 0x07, 0x13, 0x02, 0x06, b'_', b's', b't', b'a', b'r', b't',
    0x00, 0x01, 0x06, b'm', b'e', b'm', b'o', b'r', b'y', 0x02, 0x00, 0x0A, 0x0D, 0x01, 0x0B, 0x00,
    0x41, 0x00, 0x41, 0x00, 0x41, 0x00, 0x10, 0x00, 0x1A, 0x0B,
];
const RUSTC: &str = "/src/tools/sdk/rustc.wasm --edition 2024 --target x86_64-unknown-none \
    -C code-model=small -C relocation-model=pie -C panic=abort -C opt-level=1 -C strip=debuginfo \
    --sysroot /src/tools/sdk/sysroot --crate-type staticlib -o /tmp/App.ELF.a";
const WILD: &str = "--then /src/tools/sdk/wild.wasm -m elf_x86_64 -u _start /tmp/App.ELF.a \
    --as-needed -Bstatic --eh-frame-hdr -z noexecstack --gc-sections -pie -z relro -z now \
    --strip-debug --entry=_start --no-dynamic-linker -o";

fn verdict(name: &str, ok: bool) {
    debug(format!("test {name} {}", if ok { "pass" } else { "fail" }).as_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, &b| {
        (0..8).fold(c ^ u32::from(b), |c, _| (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1)))
    })
}

/// Everything both streams of a launched child hold until it ends, and its status.
fn collect(h: &[u64; 4]) -> (Vec<u8>, Vec<u8>, i64) {
    let mut bufs = [Vec::new(), Vec::new()];
    let mut open = [true, true];
    let mut chunk = [0u8; CHUNK];
    while open[0] || open[1] {
        let hs: Vec<u64> = (0..2).filter(|&i| open[i]).map(|i| h[2 + i]).collect();
        let i = wait_any(&hs);
        if i < 0 {
            break;
        }
        let s = if hs[i as usize] == h[2] { 0 } else { 1 };
        let n = recv(h[2 + s], &mut chunk);
        if n < 0 {
            open[s] = false;
        } else {
            bufs[s].extend_from_slice(&chunk[..n as usize]);
        }
    }
    for x in &h[1..] {
        close(*x);
    }
    let status = wait(h[0]);
    close(h[0]);
    let [out, err] = bufs;
    (out, err, status)
}

/// Launches `line` (arguments separated by spaces) from `/<cwd>` confined to it, without
/// `LAUNCH_NET`, logging what it wrote; its streams and status.
fn launch_in(cwd: &str, line: &str) -> (Vec<u8>, Vec<u8>, i64) {
    let words: Vec<&str> = line.split_whitespace().collect();
    let mut req = (words.len() as u32).to_le_bytes().to_vec();
    for w in &words {
        req.extend_from_slice(w.as_bytes());
        req.push(0);
    }
    req.extend_from_slice(format!("/{cwd}\0").as_bytes());
    let mut h = [0u64; 4];
    let r = launch(&req, LAUNCH_CONFINE | SPAWN_STDERR, &mut h);
    if r != 0 {
        debug(format!("ad17 launch {} refused: {r}", words[0]).as_bytes());
        return (Vec::new(), Vec::new(), r);
    }
    let (out, err, status) = collect(&h);
    for l in out.split(|&c| c == b'\n').chain(err.split(|&c| c == b'\n')) {
        if !l.is_empty() {
            debug(&[b"ad17 ", words[0].as_bytes(), b": ", &l[..l.len().min(200)]].concat());
        }
    }
    (out, err, status)
}

/// Builds `src`, which lies at the guest directory `dir` (more directories of the project
/// in `also`), into `ws/App.ELF`, installs it as `name` and removes the build's files again;
/// whether all of it worked, and how long the build took.
fn build(name: &str, dir: &str, also: &[&str], src: &str) -> (bool, u64) {
    let mut maps = format!("--map {dir}=. --map /src/tools/sdk=L:");
    for a in also {
        maps += &format!(" --map {a}=.");
    }
    let t = clock_time().unwrap_or(0);
    let line = format!("wasi {maps} {RUSTC} {dir}/{src} {WILD} {dir}/App.ELF");
    let (_, _, status) = launch_in("ws", &line);
    let secs = clock_time().unwrap_or(0).saturating_sub(t);
    debug(format!("ad17 build {name} status {status} in {secs} s").as_bytes());
    let Ok(image) = read_file(b"ws/App.ELF", FILE_MAX) else {
        return (false, secs);
    };
    let m = format!(
        "name={name}\nabi=1\nversion=1\nsize={}\ncrc={:08x}\n",
        image.len(),
        crc32(&image)
    );
    let ok = status == 0
        && put(b"ws/App.TXT", m.as_bytes())
        && app_install(b"ws", 0) == 0
        && remove(b"ws/App.TXT") == 0
        && remove(b"ws/App.ELF") == 0;
    debug(format!("ad17 {name} image {} bytes installed {ok}", image.len()).as_bytes());
    (ok, secs)
}

/// The application `build` makes in `app`: a call of a missing function at line 9, column 5.
const BAD: &[u8] = b"//! Built in the guest by `build` (T7, #324).
#![no_std]
#![no_main]

mod tos;

fn main() -> u32 {
    tos::stdout(b\"built in the guest\\n\");
    missing();
    7
}
";
const GOOD: &[u8] = b"//! Built in the guest by `build` (T7, #324).
#![no_std]
#![no_main]

mod tos;

fn main() -> u32 {
    tos::stdout(b\"built in the guest\\n\");
    7
}
";

/// Writes `app/main.rs` and runs `build Fixed 1` confined to `app`, as the agent does, typing
/// `cancel` after `cancel` seconds; its standard output (logged) and status.
fn build_in(main: &[u8], cancel: Option<u64>) -> (Vec<u8>, i64) {
    if !put(b"app/main.rs", main) {
        return (Vec::new(), -1);
    }
    let req = [&3u32.to_le_bytes()[..], b"build\0Fixed\01\0/app\0"].concat();
    let mut h = [0u64; 4];
    let r = launch(&req, LAUNCH_CONFINE | SPAWN_STDERR, &mut h);
    if r != 0 {
        debug(format!("ad17 launch build refused: {r}").as_bytes());
        return (Vec::new(), r);
    }
    if let Some(s) = cancel {
        let end = clock_time().unwrap_or(0) + s;
        while clock_time().unwrap_or(u64::MAX) < end {
            yield_now();
        }
        send(h[1], b"cancel\n");
    }
    let (out, err, status) = collect(&h);
    for l in out.split(|&c| c == b'\n').chain(err.split(|&c| c == b'\n')) {
        if !l.is_empty() {
            debug(&[b"ad17 build: ", &l[..l.len().min(200)]].concat());
        }
    }
    (out, status)
}

fn has(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|w| w == part)
}

fn listing(name: &[u8]) -> Vec<u8> {
    let mut buf = alloc::vec![0u8; 4096];
    let n = dir_list(name, &mut buf);
    buf.truncate(n.max(0) as usize);
    buf
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.len() < 4 {
        debug(b"ad17: needs <runtime size> <runtime crc> <build size> <build crc>");
        return 1;
    }
    let m = [b"name=wasi\nabi=1\nversion=1\nsize=", a[0], b"\ncrc=", a[1], b"\nmemory=1024\n"].concat();
    let mut ok = project_create(b"Pkg") == 0
        && put(b"Pkg/App.TXT", &m)
        && app_install(b"Pkg", RUNTIME) == 0
        && session::install(b"build", BUILD, a[2], a[3])
        && remove(b"Pkg/App.TXT") == 0
        && remove(b"Pkg") == 0
        && project_create(b"ws") == 0
        && project_create(b"other") == 0
        && put(b"other/x.rs", b"fn main() {}\n")
        && put(b"ws/sock.wasm", SOCK);
    for (p, s) in SOURCES {
        ok &= put(p, s);
    }
    debug(if ok { b"ad17 setup ok" } else { b"ad17 setup failed" });
    if !ok {
        return 1;
    }
    let (top, ws) = (listing(b""), listing(b"ws"));

    // hello.rs: built, installed, run (it writes a line and exits 5).
    let (built, secs) = build("hello", "/src/tools/fixtures/ad8", &[], "hello.rs");
    let (out, _, status) = launch_in("ws", "hello");
    debug(format!("ad17 time hello {secs} s").as_bytes());
    verdict("ad17.hello", built && out == b"hello from an installed app\n" && status == 5);

    // files.rs, which includes ../../klib/src/shell/mod.rs: installed as `pwd` and run.
    let (built, secs) = build("pwd", "/src/tools/apps", &["/src/klib/src/shell"], "files.rs");
    let (out, _, status) = launch_in("ws", "pwd");
    debug(format!("ad17 time files {secs} s").as_bytes());
    verdict("ad17.files", built && out == b"/ws\n" && status == 0);

    // A confined runtime reads nothing of another project.
    let (_, err, status) = launch_in(
        "ws",
        "wasi --map /o=other --map /sdk=L: /sdk/rustc.wasm --sysroot /sdk/sysroot /o/x.rs",
    );
    let want = b"wasirt: other/x.rs: E_RIGHTS";
    verdict("ad17.confine", status == 1 && err.windows(want.len()).any(|w| w == want));

    // A call outside the recorded set fails with its name.
    let (_, err, status) = launch_in("ws", "wasi --map /w=. /w/sock.wasm");
    let want = b"call outside the recorded set: wasi_snapshot_preview1::sock_accept";
    verdict("ad17.unrecorded", status == 125 && err.windows(want.len()).any(|w| w == want));

    // Nothing of the builds stayed on drive C: the service's directory and the project hold
    // what they held before.
    verdict("ad17.trace", listing(b"") == top && listing(b"ws") == ws);

    // T7 (#324). The SDK volume refuses a path that climbs, a wildcard and a write mode.
    let sdk_ok = open(b"tos.rs", OPEN_SDK).map(close) == Ok(0);
    let refused = [(&b"../tos.rs"[..], OPEN_SDK), (b"sysroot/../tos.rs", OPEN_SDK), (b"*.rs", OPEN_SDK)]
        .into_iter()
        .chain([(&b"tos.rs"[..], OPEN_SDK | OPEN_WRITE)])
        .all(|(p, m)| open(p, m) == Err(E_INVAL));
    verdict("ad17.sdkpath", sdk_ok && refused);

    // `build` in the project `app`: a compile error with its location, then the fix.
    let ok = project_create(b"app") == 0 && put(b"app/tos.rs", include_bytes!("../../sdk/tos.rs"));
    let (out, status) = build_in(BAD, None);
    verdict(
        "ad17.builderr",
        ok && status == 1
            && out.starts_with(b"build Build location: Local - ")
            && has(&out, b"\nmain.rs:9:5: error[E0425]: cannot find function `missing` in this scope: not found in this scope\n")
            && has(&out, b"\nbuild failed: rustc: exit 1")
            && read_file(b"app/App.ELF", 16).is_err()
            && read_file(b"app/App.TXT", 16).is_err(),
    );
    let (out, status) = build_in(GOOD, None);
    let built = status == 0 && has(&out, b"\nbuild built: app/App.ELF ");
    let installed = built && app_install(b"app", 0) == 0;
    let (run, _, code) = launch_in("app", "Fixed");
    verdict("ad17.build", installed && run == b"built in the guest\n" && code == 7);

    // A cancel after 3 seconds ends the runtime; nothing is left in the project.
    let t = clock_time().unwrap_or(0);
    let (out, status) = build_in(GOOD, Some(3));
    let secs = clock_time().unwrap_or(0).saturating_sub(t);
    debug(format!("ad17 cancel after {secs} s").as_bytes());
    verdict(
        "ad17.buildcancel",
        status == 3
            && secs < 15
            && out.ends_with(b"build cancelled: nothing was built\n")
            && read_file(b"app/App.ELF", 16).is_err()
            && read_file(b"app/App.TXT", 16).is_err(),
    );
    debug(b"ad17 done");
    0
}
