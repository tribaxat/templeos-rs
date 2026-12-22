//! The AD26.3 supervisor (#598, docs/AD18-Packages.md "Module packages"), the only image of
//! `test_ad26_packages.py`'s `/Modern/Run.TXT`. The host puts the packages in the directory the
//! environment variable `AD26_PACKAGES` names.
//!
//! Phase `first`: installs, refuses, launches, upgrades and returns to the previous version of
//! `tool`, then runs four third-party tools from their packages. Phase `again`, after a restart:
//! the previous version still runs, and removal leaves the project's files.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::vec::Vec;
use tos::*;

macro_rules! package {
    ($name:literal) => {
        include_bytes!(concat!(env!("AD26_PACKAGES"), "/", $name))
    };
}

const TOOL1: &[u8] = package!("tool1.XFILE");
const TOOL2: &[u8] = package!("tool2.XFILE");
const NOTES: &[u8] = b"written by the user\n";

fn verdict(name: &str, ok: bool) {
    debug(format!("test {name} {}", if ok { "pass" } else { "fail" }).as_bytes());
}

fn put(name: &[u8], bytes: &[u8]) -> bool {
    match open(name, OPEN_WRITE) {
        Ok(h) => write(h, bytes) == bytes.len() as i64 && close(h) == 0,
        Err(_) => false,
    }
}

/// Installs the package `bytes` (call 19, `INSTALL_PACKAGE`) through the project `Pkg`.
fn install(bytes: &[u8]) -> i64 {
    let path = b"Pkg/Tool.XFILE";
    if !put(path, bytes) {
        return 1;
    }
    sc(19, path.as_ptr() as u64, path.len() as u64, 1 << 62, 0)
}

/// `app_previous` (51), which the SDK does not wrap.
fn previous(name: &[u8]) -> i64 {
    sc(51, name.as_ptr() as u64, name.len() as u64, 0, 0)
}

/// Launches `args` in `/work` with `input` on standard input: the status or the launch's error,
/// and what both output streams held.
fn run(args: &[&[u8]], input: &[u8], flags: u64) -> (i64, Vec<u8>) {
    let mut req = (args.len() as u32).to_le_bytes().to_vec();
    for a in args.iter().chain([&&b"/work"[..]]) {
        req.extend_from_slice(a);
        req.push(0);
    }
    let mut h = [0u64; 4];
    let r = launch(&req, flags | SPAWN_STDERR, &mut h);
    if r != 0 {
        debug(&[b"sup ", args[0], format!(" refused {r}").as_bytes()].concat());
        return (r, Vec::new());
    }
    finish(args[0], h, input)
}

/// Starts `name` without arguments or a current directory, as the launcher does. The launcher
/// passes no flags and closes the handles; standard error is added here only to read the text.
fn click(name: &[u8]) -> (i64, Vec<u8>) {
    let mut h = [0u64; 4];
    match app_spawn(name, SPAWN_STDERR, &mut h) {
        0 => finish(name, h, b""),
        r => {
            debug(&[b"sup ", name, format!(" refused {r}").as_bytes()].concat());
            (r, Vec::new())
        }
    }
}

/// Feeds the child of handles `h` and collects its output and status.
fn finish(name: &[u8], h: [u64; 4], input: &[u8]) -> (i64, Vec<u8>) {
    if !input.is_empty() {
        send(h[1], input);
    }
    close(h[1]);
    let (mut out, mut open) = (Vec::new(), [true, true]);
    let mut chunk = [0u8; CHUNK];
    while open[0] || open[1] {
        let hs: Vec<u64> = (0..2).filter(|&i| open[i]).map(|i| h[2 + i]).collect();
        let i = wait_any(&hs);
        if i < 0 {
            break;
        }
        let s = usize::from(hs[i as usize] != h[2]);
        match recv(h[2 + s], &mut chunk) {
            n if n < 0 => open[s] = false,
            n => out.extend_from_slice(&chunk[..n as usize]),
        }
    }
    close(h[2]);
    close(h[3]);
    let status = wait(h[0]);
    close(h[0]);
    debug(&[b"sup ", name, format!(" exit {status}: ").as_bytes(), &out].concat());
    (status, out)
}

fn is(r: (i64, Vec<u8>), out: &[u8]) -> bool {
    r.0 == 0 && r.1 == out
}

fn file(name: &[u8], want: &[u8]) -> bool {
    read_file(name, FILE_MAX).as_deref() == Ok(want)
}

fn first() {
    let ok = project_create(b"Pkg") == 0
        && project_create(b"work") == 0
        && put(b"work/notes", NOTES)
        && put(b"work/test.lua", b"print('{\"answer\":'..(6*7)..'}')")
        && put(b"work/test.js", b"print('js ' + (7*7))");
    debug(if ok { b"sup setup ok" } else { b"sup setup failed" });

    // A module installs without its runtime and starts only once one that runs packages is
    // installed: not version 1, which an older disk keeps, and which version 2 updates. The
    // runtime is itself a native package.
    let early = (install(TOOL1), run(&[b"tool", b"zero"], b"", 0).0);
    let old = (install(package!("wasi1.XFILE")), run(&[b"tool", b"old"], b"", 0).0);
    let native = install(package!("wasi2.XFILE"));
    debug(format!("sup early {early:?}, old {old:?}, native {native}").as_bytes());
    verdict("ad26.runtime", early == (0, E_INVAL) && old == (0, E_INVAL) && native == 0);

    let one = is(run(&[b"tool", b"one"], b"", 0), b"tool 1 one\n");
    // The launcher gives no project, which the runtime names (#838).
    let clicked = click(b"tool") == (125, b"wasirt: run from a project directory\n".to_vec());
    verdict(
        "ad26.launch",
        one && clicked && file(b"work/log", b"1 one\n"),
    );

    // Neither kind of image installs as the other, a project's App.ELF is never a module, and
    // none of the refusals changes what is installed.
    let module: &[u8] = package!("tool3.wasm");
    let loose = put(b"Pkg/App.TXT", package!("tool3.TXT")) && put(b"Pkg/App.ELF", module);
    let refused = [
        install(package!("wasm-as-elf.XFILE")),
        install(package!("elf-as-wasm.XFILE")),
        install(package!("named-elf.XFILE")),
        install(package!("wasi-1.XFILE")),
        install(package!("opens.XFILE")),
        app_install(b"Pkg", 0),
    ];
    let same = install(TOOL1);
    let later = (install(package!("later.XFILE")), run(&[b"later", b"x"], b"", 0).0);
    debug(format!("sup refused {refused:?}, same {same}, later {later:?}").as_bytes());
    verdict(
        "ad26.refuse",
        loose
            && refused == [E_INVAL; 6]
            && same == E_EXIST
            && later == (0, E_INVAL)
            && is(run(&[b"tool", b"kept"], b"", 0), b"tool 1 kept\n"),
    );

    let up = install(TOOL2);
    let two = is(run(&[b"tool", b"two"], b"", LAUNCH_CONFINE), b"tool 2 two\n");
    verdict("ad26.upgrade", up == 0 && two);

    let back = previous(b"tool");
    let three = is(run(&[b"tool", b"three"], b"", 0), b"tool 1 three\n");
    verdict(
        "ad26.previous",
        back == 1 && three && file(b"work/log", b"1 one\n1 kept\n2 two\n1 three\n"),
    );

    // The export of an installed module is the package it came from.
    let (name, to) = (b"tool", b"Pkg/Out.XFILE");
    let n = sc(52, name.as_ptr() as u64, 4, to.as_ptr() as u64, to.len() as u64);
    verdict("ad26.export", n == TOOL1.len() as i64 && file(to, TOOL1));

    let all = [
        install(package!("lua.XFILE")),
        install(package!("js.XFILE")),
        install(package!("jq.XFILE")),
        install(package!("sql.XFILE")),
    ];
    let lua = run(&[b"lua", b"test.lua"], b"", 0);
    let json = is((lua.0, lua.1.clone()), b"{\"answer\":42}\n");
    let ran = json
        && is(run(&[b"jq", b".answer"], &lua.1, 0), b"42\n")
        && is(run(&[b"js", b"test.js"], b"", 0), b"js 49\n")
        && is(
            run(&[b"sql", b"db"], b"create table t(x); insert into t values(42);\n", 0),
            b"",
        );
    verdict("ad26.tools", all == [0; 4] && ran);
}

fn again() {
    let four = is(run(&[b"tool", b"four"], b"", 0), b"tool 1 four\n");
    let fwd = previous(b"tool");
    let five = is(run(&[b"tool", b"five"], b"", 0), b"tool 2 five\n");
    let db = is(run(&[b"sql", b"db"], b"select x from t;\n", 0), b"42\n");
    verdict("ad26.restart", four && fwd == 2 && five && db);

    let db = read_file(b"work/db", FILE_MAX).unwrap_or_default();
    let removed = (app_remove(b"tool"), app_remove(b"sql"));
    let gone = (run(&[b"tool", b"six"], b"", 0).0, previous(b"tool"));
    verdict(
        "ad26.remove",
        removed == (0, 0)
            && gone == (E_NOENT, E_NOENT)
            && file(b"work/log", b"1 one\n1 kept\n2 two\n1 three\n1 four\n2 five\n")
            && file(b"work/notes", NOTES)
            && !db.is_empty()
            && file(b"work/db", &db),
    );
}

fn main() -> u32 {
    if args().next() == Some(b"first") {
        first();
    } else {
        again();
    }
    debug(b"sup done");
    0
}
