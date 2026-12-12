//! The AD17 T8 supervisor (#325, docs/AD17-Build.md), image 0 of `test_ad17_local.py`'s
//! `/Modern/Run.TXT`, with the arguments `<phase>` and `<size> <crc>` of images 1 to 6: the
//! runtime (`tools/apps/wasi.rs`), `build`, the shell, the terminal, the editor and the
//! stand-in runtime `tools/fixtures/ad17/spew.rs`.
//!
//! Phase `first`: installs the runtime as `wasi` with a 1 GiB grant and the others as `build`,
//! `shell`, `Term` and `Edit`, writes the project `app` (`tos.rs` and a `main.rs` that builds),
//! checks that no network is reachable and serves the desktop's launcher
//! while the user works in the terminal and the editor. Once `app/App.TXT` appears it installs
//! the project, as the supervisor does after a confirmation (AD16), and logs `sup installed
//! Fixed <result>`. An application the launcher starts has its output and status logged. When
//! the terminal has ended: the rows after the user's cancel, a build hard-cancelled while its
//! linker writes, a build past its memory grant, and a runtime that floods output and never
//! ends. Phase `second`, after the
//! reboot, serves the launcher until `Fixed` has run once.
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
use session::{install, put};
use tos::*;

const RUNTIME: u64 = 1;
const SPEW: u64 = 6;
/// The status of a cancelled process (`klib::sys::CANCELLED`).
const CANCELLED: i64 = -200;
/// The grant `build` passes in `ad17.grant`, in MiB: the runtime loads, rustc.wasm does not fit.
const GRANT: &[u8] = b"64";

/// The project's start: it builds, and the user adds the call of a missing function at line 9.
const GOOD: &[u8] = b"//! Built in the guest by `build` (T8, #325).
#![no_std]
#![no_main]

mod tos;

fn main() -> u32 {
    tos::stdout(b\"built in the guest\\n\");
    7
}
";

fn verdict(name: &str, ok: bool) {
    debug(format!("test {name} {}", if ok { "pass" } else { "fail" }).as_bytes());
}

fn has(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|w| w == part)
}

fn exists(name: &[u8]) -> bool {
    open(name, OPEN_READ).map(close).is_ok()
}

/// Installs image `index` as `wasi` with a grant of `mib` MiB, replacing what is installed.
fn runtime(index: u64, size: &[u8], crc: &[u8], mib: &[u8]) -> bool {
    app_remove(b"wasi");
    let m = [b"name=wasi\nabi=1\nversion=1\nsize=", size, b"\ncrc=", crc, b"\nmemory=", mib, b"\n"].concat();
    put(b"Pkg/App.TXT", &m) && app_install(b"Pkg", index) == 0
}

/// Everything both streams of a launched child hold until it ends, and its status.
fn collect(h: &[u64; 4]) -> (Vec<u8>, i64) {
    let mut out = Vec::new();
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
            out.extend_from_slice(&chunk[..n as usize]);
        }
    }
    for x in &h[1..] {
        close(*x);
    }
    let status = wait(h[0]);
    close(h[0]);
    (out, status)
}

/// Launches `build <name> 1` confined to `app`, as the agent runs it.
fn launch_build(h: &mut [u64; 4], name: &[u8]) -> bool {
    let req = [&3u32.to_le_bytes()[..], b"build\0", name, b"\01\0/app\0"].concat();
    launch(&req, LAUNCH_CONFINE | SPAWN_STDERR, h) == 0
}

/// `build <name> 1` to its end: its output (the first and last lines logged) and status, and
/// the seconds it took.
fn build(name: &[u8]) -> (Vec<u8>, i64, u64) {
    let t = clock_time().unwrap_or(0);
    let mut h = [0u64; 4];
    if !launch_build(&mut h, name) {
        debug(b"sup launch build refused");
        return (Vec::new(), -1, 0);
    }
    let (out, status) = collect(&h);
    let secs = clock_time().unwrap_or(0).saturating_sub(t);
    let lines: Vec<&[u8]> = out.split(|&c| c == b'\n').filter(|l| !l.is_empty()).collect();
    for l in lines.iter().take(2).chain(lines.iter().rev().take(2).rev()) {
        debug(&[b"sup build: ", &l[..l.len().min(160)]].concat());
    }
    debug(format!("sup build status {status} in {secs} s, {} bytes", out.len()).as_bytes());
    (out, status, secs)
}

/// Serves the launcher until `done` says so: `Term` starts with `log` from `/`, anything
/// else through `app_spawn` with its output logged. In the first phase it installs the
/// project once `app/App.TXT` appears.
fn serve(watch: bool, done: impl Fn(&[u8]) -> bool) {
    let mut name = [0u8; 64];
    let (mut term, mut installed, mut last) = (None, !watch, 0);
    loop {
        let n = shell_poll(&mut name);
        let mut ended = None;
        if n > 0 {
            let name = &name[..n as usize];
            let mut h = [0u64; 4];
            if name == b"Term" {
                if launch(&[&2u32.to_le_bytes()[..], b"Term\0log\0/\0"].concat(), 0, &mut h) == 0 {
                    close(h[1]);
                    close(h[2]);
                    term = Some(h[0]);
                }
            } else if app_spawn(name, SPAWN_STDERR, &mut h) == 0 {
                let (out, status) = collect(&h);
                for l in out.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
                    debug(&[b"sup ", name, b" said ", &l[..l.len().min(160)]].concat());
                }
                debug(&[b"sup ", name, format!(" exit {status}").as_bytes()].concat());
                ended = Some(name.to_vec());
            } else {
                debug(&[b"sup launch failed: ", name].concat());
            }
        }
        if let Some(t) = term.filter(|&t| wait_poll(&[t]) == 0) {
            debug(format!("sup Term exit {}", wait(t)).as_bytes());
            close(t);
            term = None;
            ended = Some(b"Term".to_vec());
        }
        // Once a second: the project's App.TXT, which a successful build writes last.
        let now = clock_time().unwrap_or(0);
        if !installed && now != last {
            last = now;
            if exists(b"app/App.TXT") {
                installed = true;
                debug(format!("sup installed Fixed {}", app_install(b"app", 0)).as_bytes());
            }
        }
        if ended.is_some_and(|e| done(&e)) {
            return;
        }
        yield_now();
    }
}

fn first(a: &[&[u8]]) -> u32 {
    let img = |i: usize| (a[2 * i - 1], a[2 * i]);
    let (rs, rc) = img(1);
    let mut ok = project_create(b"Pkg") == 0 && runtime(RUNTIME, rs, rc, b"1024");
    for (name, i) in [(&b"build"[..], 2), (b"shell", 3), (b"Term", 4), (b"Edit", 5)] {
        let (size, crc) = img(i);
        ok &= install(name, i as u64, size, crc);
    }
    ok &= project_create(b"app") == 0
        && put(b"app/tos.rs", include_bytes!("../../sdk/tos.rs"))
        && put(b"app/main.rs", GOOD);
    debug(if ok { b"sup setup ok" } else { b"sup setup failed" });
    if !ok {
        return 1;
    }
    // No network device: neither a name nor an address is reachable.
    verdict(
        "ad17.nonet",
        tcp_connect([10, 0, 2, 2], 80).is_err() && dns_resolve(b"example.com").is_err(),
    );
    debug(b"ready ad17local");
    serve(true, |e| e == b"Term");

    // The user cancelled the last build while rustc ran (Ctrl+C in the terminal, a hard cancel
    // of `build` and with it of the runtime): no App.ELF or App.TXT stays in the project.
    let tmp = exists(b"app/Link.TMP");
    debug(format!("sup after the cancel: Link.TMP {tmp}").as_bytes());
    verdict("ad17.cancel", !exists(b"app/App.ELF") && !exists(b"app/App.TXT"));

    // Floating point across calls and into the LLVM-built sysroot (#459): `float.rs` built in
    // the guest, installed as `Float` beside `Fixed`, exits 0 when every result is right.
    let mut h = [0u64; 4];
    let built = put(b"app/main.rs", include_bytes!("float.rs")) && build(b"Float").1 == 0;
    let run = built && app_install(b"app", 0) == 0 && app_spawn(b"Float", SPAWN_STDERR, &mut h) == 0;
    let (out, code) = if run { collect(&h) } else { (Vec::new(), -1) };
    debug(&[format!("sup Float exit {code}: ").as_bytes(), &out].concat());
    verdict("ad17.float", code == 0 && out == b"float ok\n");

    // A hard cancel of `build` while its linker writes, which runs none of build's code: the
    // stand-in runtime writes the linker's output first, then never ends. No App.ELF stays,
    // only the stale Link.TMP, which the next build removes (`ad17.grant`).
    let (ss, sc) = img(SPEW as usize);
    let set = runtime(SPEW, ss, sc, b"16");
    let mut h = [0u64; 4];
    let launched = set && launch_build(&mut h, b"Fixed");
    let t = clock_time().unwrap_or(0);
    while launched && !exists(b"app/Link.TMP") && clock_time().unwrap_or(u64::MAX) < t + 30 {
        yield_now();
    }
    let linking = exists(b"app/Link.TMP");
    let status = if launched {
        cancel(h[0]);
        collect(&h).1
    } else {
        -1
    };
    debug(format!("sup link cancel: Link.TMP {linking}, status {status}").as_bytes());
    verdict(
        "ad17.link",
        linking
            && status == CANCELLED
            && !exists(b"app/App.ELF")
            && !exists(b"app/App.TXT")
            && exists(b"app/Link.TMP"),
    );

    // A runtime whose grant rustc.wasm exceeds fails at its mapping, not for another reason,
    // and the next build removed Link.TMP.
    let set = runtime(RUNTIME, rs, rc, GRANT);
    let (out, status, _) = build(b"Fixed");
    verdict(
        "ad17.grant",
        set && status == 1
            && has(&out, b"\nbuild failed: /sdk/rustc.wasm: E_LIMIT (runtime status 125)\n")
            && !exists(b"app/App.ELF")
            && !exists(b"app/Link.TMP"),
    );

    // A runtime that floods its output and never ends: the relay stops at 12 KiB, cuts the
    // endless line, and the build ends at 120 seconds.
    let (ss, sc) = img(SPEW as usize);
    let set = runtime(SPEW, ss, sc, b"16");
    let (out, status, secs) = build(b"Fixed");
    verdict(
        "ad17.timeout",
        set && status == 1
            && (120..130).contains(&secs)
            && out.starts_with(b"build Build location: Local - ")
            && has(&out, b"\nspew line 000 of the relay bound....\n")
            && !has(&out, b"spew line 399")
            && has(&out, b" more bytes of the compiler's output not shown\n")
            && out.ends_with(b"\nbuild failed timeout: the build passed 120 seconds\n")
            && out.len() < (12 << 10) + 512
            && !exists(b"app/App.ELF")
            && !exists(b"app/Link.TMP"),
    );
    ok = runtime(RUNTIME, rs, rc, b"1024") && remove(b"Pkg/App.TXT") == 0;
    debug(if ok { b"sup runtime restored" } else { b"sup runtime not restored" });
    debug(b"sup done");
    0
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.len() < 13 {
        debug(b"sup: needs <phase> and the size and crc of images 1 to 6");
        return 1;
    }
    if a[0] == b"first" {
        return first(&a);
    }
    debug(b"ready ad17local");
    serve(false, |e| e == b"Fixed");
    debug(b"sup done");
    0
}
