//! The AD18 supervisor (#63, docs/AD18-Packages.md), image 0 of `test_ad18_packages.py`'s
//! `/Modern/Run.TXT`, with the arguments `<phase> <size> <crc>` of images 1 and 2, the runtime
//! (`tools/apps/wasi.rs`) and `build`, then the phase's own.
//!
//! Phase `first`: installs both, writes the project `tally` and builds and installs `Tally` in
//! the guest: the build record (`ad18.record`), the install with its revision (`ad18.install`),
//! removal and a new install (`ad18.remove`), records refused (`ad18.reject`), version 2
//! (`ad18.update`), and the return to the previous version and back (`ad18.previous`). It ends
//! with version 2 installed, version 1 kept as the previous one and version 3 built.
//! Phase `cut previous|install`: `app_previous` of `Tally`, or the install of version 3, as the
//! boot's first write, under a journal fault.
//! Phase `check <exit>`: `Tally` runs and exits `<exit>` (`ad18.recover`).
//! Phase `installed`: after the install's cut, version 1 runs and version 3 installs as revision
//! 6 (`ad18.cutinstall`).
//! Phase `first` then exports version 2 as `tally/Tally.XFILE` and refuses package installs
//! (`ad18.export`).
//! Phase `import <project> <app> <release>`, built with `--cfg import` and the environment
//! variable `AD18_IMPORT` naming a `files_write` request of an exported package
//! `<project>/<app>.XFILE` and its sources: installs the package, runs it and builds the sources
//! (`ad18.import`); the host compares the built image and record with the package's.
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

#[cfg(import)]
const IMPORT: &[u8] = include_bytes!(env!("AD18_IMPORT"));

/// Version 1: it tries `app_previous` itself, which only the supervisor may call.
const V1: &[u8] = b"#![no_std]
#![no_main]

mod tos;

fn main() -> u32 {
    let r = tos::sc(51, b\"Tally\".as_ptr() as u64, 5, 0, 0);
    tos::stdout(if r == tos::E_RIGHTS { b\"tally 1 rights\\n\" } else { b\"tally 1 wrong\\n\" });
    1
}
";
/// Version 2 has a second module.
const V2: &[u8] = b"#![no_std]
#![no_main]

mod note;
mod tos;

fn main() -> u32 {
    tos::stdout(note::TEXT);
    2
}
";
/// The module reads a file that is not Rust, which the record binds as a source too.
const NOTE: &[u8] = b"pub const TEXT: &[u8] = include_bytes!(\"greet.txt\");\n";
const GREET: &[u8] = b"tally 2\n";

fn verdict(name: &str, ok: bool) {
    debug(format!("test {name} {}", if ok { "pass" } else { "fail" }).as_bytes());
}

fn has(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|w| w == part)
}

/// `app_previous` (51): the SDK has no wrapper for it yet.
fn previous(name: &[u8]) -> i64 {
    sc(51, name.as_ptr() as u64, name.len() as u64, 0, 0)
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

/// `build <app> <release>` confined to `project`, as the agent runs it, to its end: its
/// status, with its last line logged.
fn build(project: &[u8], app: &[u8], version: &[u8]) -> i64 {
    let req = [&3u32.to_le_bytes()[..], b"build\0", app, b"\0", version, b"\0/", project, b"\0"].concat();
    let mut h = [0u64; 4];
    if launch(&req, LAUNCH_CONFINE | SPAWN_STDERR, &mut h) != 0 {
        debug(b"sup launch build refused");
        return -1;
    }
    let (out, status) = collect(&h);
    let last = out.split(|&c| c == b'\n').filter(|l| !l.is_empty()).last().unwrap_or_default();
    debug(&[format!("sup build {} {status}: ", core::str::from_utf8(version).unwrap_or("?")).as_bytes(), last].concat());
    status
}

/// Writes `name` with one byte more than `FILE_MAX`, a chunk at a time.
fn big(name: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    // On the heap: the supervisor's stack is smaller than the chunk.
    let chunk = alloc::vec![b'.'; 64 << 10];
    let ok = (0..FILE_MAX / chunk.len()).all(|_| write(h, &chunk) == chunk.len() as i64) && write(h, b"\n") == 1;
    close(h) == 0 && ok
}

/// Runs the installed `Tally`: its exit status and output.
fn run() -> (i64, Vec<u8>) {
    let mut h = [0u64; 4];
    match app_spawn(b"Tally", SPAWN_STDERR, &mut h) {
        0 => {
            let (out, status) = collect(&h);
            debug(&[format!("sup Tally exit {status}: ").as_bytes(), &out].concat());
            (status, out)
        }
        e => (e, Vec::new()),
    }
}

/// The installed `Tally`'s source record.
fn source() -> Vec<u8> {
    let mut rec = [0u8; 256];
    let n = app_source(b"Tally", &mut rec).max(0) as usize;
    debug(&[b"sup source ", &rec[..n]].concat());
    rec[..n].to_vec()
}

/// Installs the runtime with a 1 GiB grant and `build`, from the project `Pkg`.
fn setup(a: &[&[u8]]) -> bool {
    let m = [b"name=wasi\nabi=1\nversion=1\nsize=", a[1], b"\ncrc=", a[2], b"\nmemory=1024\n"].concat();
    project_create(b"Pkg") == 0
        && put(b"Pkg/App.TXT", &m)
        && app_install(b"Pkg", 1) == 0
        && install(b"build", 2, a[3], a[4])
}

fn first(a: &[&[u8]]) -> u32 {
    let ok = setup(a)
        && project_create(b"tally") == 0
        && put(b"tally/tos.rs", include_bytes!("../../sdk/tos.rs"))
        && put(b"tally/main.rs", V1);
    debug(if ok { b"sup setup ok" } else { b"sup setup failed" });
    if !ok {
        return 1;
    }

    // The record `build` leaves beside the image. A file too large to read (`FILE_MAX`) that the
    // compiler does not read is left out of the build, not a failure; it goes before the install.
    let big = big(b"tally/Big.LOG");
    let built = build(b"tally", b"Tally", b"1");
    let gone = remove(b"tally/Big.LOG") == 0;
    debug(format!("sup big {big} removed {gone}").as_bytes());
    let built = if big && gone { built } else { -1 };
    let rec = read_file(b"tally/Build.REC", 8192).unwrap_or_default();
    debug(&[b"sup record ", &rec[..rec.len().min(200)]].concat());
    verdict(
        "ad18.record",
        built == 0
            && rec.starts_with(b"build 1\napp Tally 1\ntarget x86_64-unknown-none\nabi 1\nflags wasi --map /tally=. ")
            && ["\nrustc ", "\nwild ", "\ndep sysroot/lib/rustlib/x86_64-unknown-none/lib/libcore.rlib ", "\nsrc main.rs ", "\nsrc tos.rs ", "\nimage "]
                .iter()
                .all(|p| has(&rec, p.as_bytes())),
    );

    // The install makes checkpoint 1 and names it; a process that is not the supervisor
    // cannot return to a previous version.
    let r = app_install(b"tally", 0);
    let (code, out) = run();
    verdict(
        "ad18.install",
        r == 0 && source().ends_with(b"\nimage project\nrevision 1\n") && code == 1 && out == b"tally 1 rights\n",
    );

    // Removal leaves nothing to return to; the same version installs again, as checkpoint 2.
    let removed = app_remove(b"Tally");
    let gone = (previous(b"Tally"), run().0);
    let again = app_install(b"tally", 0);
    verdict(
        "ad18.remove",
        removed == 0 && gone == (E_NOENT, E_NOENT) && again == 0 && source().ends_with(b"\nrevision 2\n"),
    );

    // Version 2, then records that no longer match the project or the image are refused, and
    // none of them makes a checkpoint.
    let built = put(b"tally/main.rs", V2)
        && put(b"tally/note.rs", NOTE)
        && put(b"tally/greet.txt", GREET)
        && build(b"tally", b"Tally", b"2") == 0;
    let rec = read_file(b"tally/Build.REC", 8192).unwrap_or_default();
    let text = core::str::from_utf8(&rec).unwrap_or_default();
    let mut refused = Vec::new();
    let mut attempt = |file: &[u8], data: &[u8]| refused.push(if put(file, data) { app_install(b"tally", 0) } else { 1 });
    attempt(b"tally/main.rs", &[V2, b"\n"].concat()); // edited after the build
    let main_back = put(b"tally/main.rs", V2);
    attempt(b"tally/greet.txt", b"tally 9\n"); // a file the compiler read, not Rust
    let greet_back = put(b"tally/greet.txt", GREET);
    attempt(b"tally/Build.REC", text.replace("app Tally 2", "app Tally 3").as_bytes());
    attempt(b"tally/Build.REC", text.replace("\nimage ", "\nextra 1\nimage ").as_bytes());
    // The image's CRC-32, the last word of the record.
    let cut = text.trim_end().rfind(' ').map_or(0, |i| i + 1);
    let crc = u32::from_str_radix(text[cut..].trim_end(), 16).unwrap_or(0) ^ 1;
    attempt(b"tally/Build.REC", format!("{}{crc:08x}\n", &text[..cut]).as_bytes());
    let rec_back = put(b"tally/Build.REC", &rec);
    let next = checkpoint(b"tally");
    debug(format!("sup refused {refused:?}, next checkpoint {next}").as_bytes());
    verdict(
        "ad18.reject",
        built && main_back && greet_back && rec_back && next == 3 && refused == [E_INVAL; 5],
    );

    // Version 2 installs, as checkpoint 4, and version 1 is kept. A file the compiler did not
    // read is no part of the build.
    let r = if put(b"tally/notes.txt", b"not read by the build\n") { app_install(b"tally", 0) } else { 1 };
    let (code, out) = run();
    verdict(
        "ad18.update",
        r == 0 && source().ends_with(b"\nrevision 4\n") && code == 2 && out == b"tally 2\n",
    );

    // Back to version 1 and forward to version 2; a repeated install changes nothing.
    let back = previous(b"Tally");
    let (c1, _) = run();
    let src1 = source();
    let fwd = previous(b"Tally");
    let (c2, _) = run();
    let others = (previous(b"build"), previous(b"Nope"), previous(b"a/b"), app_install(b"tally", 0));
    debug(format!("sup previous {back} {fwd}, others {others:?}").as_bytes());
    verdict(
        "ad18.previous",
        back == 1 && c1 == 1 && src1.ends_with(b"\nrevision 2\n") && fwd == 2 && c2 == 2
            && others == (E_NOENT, E_NOENT, E_INVAL, E_EXIST),
    );

    // The package (D27): version 2 exported into the project; installing it again is
    // `E_EXIST`, a copy with one byte changed `E_INVAL`, a path outside a project `E_INVAL`.
    let n = export(b"Tally", b"tally/Tally.XFILE");
    let pk = read_file(b"tally/Tally.XFILE", FILE_MAX).unwrap_or_default();
    let mut bad = pk.clone();
    if let Some(b) = bad.get_mut(pk.len() / 2) {
        *b ^= 1;
    }
    let refused = (
        install_package(b"tally/Tally.XFILE"),
        if put(b"tally/Bad.XFILE", &bad) { install_package(b"tally/Bad.XFILE") } else { 1 },
        install_package(b"Tally.XFILE"),
        export(b"Nope", b"tally/Nope.XFILE"),
    );
    debug(format!("sup export {n}, refused {refused:?}").as_bytes());
    verdict(
        "ad18.export",
        n == pk.len() as i64
            && pk.starts_with(b"XFILE 1\nmember App.TXT ")
            && has(&pk, b"member Build.REC ")
            && has(&pk, b"member src/note.rs ")
            && refused == (E_EXIST, E_INVAL, E_INVAL, E_NOENT),
    );
    // Version 3 waits in the project for the install cut.
    debug(format!("sup staged 3: {}", build(b"tally", b"Tally", b"3")).as_bytes());
    debug(b"sup done");
    0
}

/// `app_export` (52) of the installed `name` to the file service path `to`.
fn export(name: &[u8], to: &[u8]) -> i64 {
    sc(52, name.as_ptr() as u64, name.len() as u64, to.as_ptr() as u64, to.len() as u64)
}

/// `app_install` with `INSTALL_PACKAGE`: the `.XFILE` at `path`.
fn install_package(path: &[u8]) -> i64 {
    sc(19, path.as_ptr() as u64, path.len() as u64, 1 << 62, 0)
}

#[cfg(import)]
fn import(a: &[&[u8]]) -> u32 {
    let (project, app, version) = (a[5], a[6], a[7]);
    // The package and its sources arrive in the project; the package installs as one file.
    let ok = setup(a) && project_create(project) == 0 && files_write_request(IMPORT) > 0;
    let path = [project, b"/", app, b".XFILE"].concat();
    let r = if ok { install_package(&path) } else { -1 };
    let (code, _) = run();
    let src = source();
    // The sources it carries build the same image and record in the project, which the host
    // compares with the package's.
    let built = ok && build(project, app, version) == 0;
    debug(format!("sup import: setup {ok}, install {r}, exit {code}, built {built}").as_bytes());
    let want = core::str::from_utf8(version).ok().and_then(|v| v.parse().ok());
    verdict(
        "ad18.import",
        r == 0 && want == Some(code) && src.ends_with(b"\nimage package\nrevision 1\n") && built,
    );
    debug(b"sup done");
    0
}

/// `files_write` (40) of a request already in its format (`klib::app::files_request`).
#[cfg(import)]
fn files_write_request(req: &[u8]) -> i64 {
    sc(40, req.as_ptr() as u64, req.len() as u64, 0, 0)
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    if a.len() < 5 {
        debug(b"sup: needs <phase> and the size and crc of images 1 and 2");
        return 1;
    }
    debug(b"ready ad18");
    match a[0] {
        b"first" => first(&a),
        // The boot's first write, cut by a journal fault: `app_previous`, or the install of
        // version 3, whose first commit is its revision checkpoint.
        b"cut" if a.get(5) == Some(&&b"previous"[..]) => {
            debug(format!("sup previous {}", previous(b"Tally")).as_bytes());
            0
        }
        b"cut" => {
            debug(format!("sup install {}", app_install(b"tally", 0)).as_bytes());
            0
        }
        // After the install's cut: version 1 still runs, the checkpoint the cut committed (5)
        // is kept, and the install now succeeds as revision 6.
        b"installed" => {
            let (old, _) = run();
            let r = app_install(b"tally", 0);
            let (new, _) = run();
            verdict("ad18.cutinstall", old == 1 && r == 0 && new == 2 && source().ends_with(b"\nrevision 6\n"));
            debug(b"sup done");
            0
        }
        b"check" if a.len() > 5 => {
            let (code, _) = run();
            let want = core::str::from_utf8(a[5]).ok().and_then(|v| v.parse().ok());
            verdict("ad18.recover", want == Some(code));
            debug(b"sup done");
            0
        }
        #[cfg(import)]
        b"import" if a.len() > 7 => import(&a),
        _ => {
            debug(b"sup: unknown phase");
            1
        }
    }
}
