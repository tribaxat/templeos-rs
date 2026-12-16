//! AD12 editor session supervisor (#52), image 0 of `test_ad12_editor.py`'s `/Modern/Run.TXT`,
//! with the arguments `<size> <crc>` of image 1 (`tools/apps/edit.rs`). It installs image 1 as
//! the application `Edit` (an install already there is kept) and writes the workspace project
//! `w`: `a.txt`, `b.txt`, `hits.txt` (two `grep -n` results) and `build.txt` (a rustc
//! diagnostic), then reports `ready editor`. It serves the panel's launcher once: it starts the
//! queued name with `app_spawn`, logs `launched <name>`, waits for it and logs `edit exit
//! <status>`, then checks that `a.txt` holds what the session saved (`edit.saved`) and `b.txt`
//! is unchanged (`edit.discarded`). Then it launches `Edit hits.txt:2` with the current
//! directory `/w` (call 22), logs `launched Edit hits.txt:2` and, with that editor left open
//! for the screen dump, logs the screen's hash a while apart until the run ends. A third
//! argument `overwrite` or `find` selects the other boots of the scenario instead.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::vec::Vec;
use tos::*;

const EDIT: u64 = 1;
const A: &[u8] = b"alpha\nbeta\ngamma\n";
const B: &[u8] = b"line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nline 9\n";
const HITS: &[u8] = b"a.txt:1:alpha\nb.txt:3:line 3\n";
const BUILD: &[u8] = b"error[E0425]: cannot find value `y` in this scope\n --> /w/b.txt:7:5\n";
/// The find scenario's file; it stays unchanged, and `g.txt` gets it after a typed tab.
const FIND: &[u8] = b"cat dog cat\nbird cat\n";
/// `a.txt` after the session: `alpha` pasted at its end, a typed `!` undone.
const SAVED: &[u8] = b"alpha\nbeta\ngamma\nalpha";

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    write(h, data) == data.len() as i64 && close(h) == 0
}

fn get(name: &[u8]) -> Vec<u8> {
    read_file(name, FILE_MAX).unwrap_or_default()
}

fn verdict(name: &[u8], ok: bool) {
    let v: &[u8] = if ok { b" pass" } else { b" fail" };
    debug(&[b"test ", name, v].concat());
}

fn num(v: i64) -> Vec<u8> {
    alloc::format!("{v}").into_bytes()
}

/// In the overwrite scenario, launcher requests signal a competing writer while
/// Edit has its Replace prompt open. Leave the editor running until it exits.
fn overwrite() -> u32 {
    for path in [b"w/ok".as_slice(), b"w/change", b"w/gone"] {
        if !put(path, b"") {
            return 1;
        }
    }
    let req = [&2u32.to_le_bytes()[..], b"Edit\0a.txt\0/w\0"].concat();
    let mut out = [0; 4];
    if launch(&req, 0, &mut out) != 0 {
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(b"ready overwrite");
    let mut name = [0; 64];
    if shell_take(&mut name) != 4 || !put(b"w/change", b"other") {
        return 1;
    }
    verdict(b"edit.empty", get(b"w/ok") == b"one");
    debug(b"target replaced");
    if shell_take(&mut name) != 4 || remove(b"w/gone") != 0 {
        return 1;
    }
    debug(b"target deleted");
    verdict(b"edit.exit", wait(out[0]) == 0);
    verdict(b"edit.replaced", get(b"w/change") == b"other");
    verdict(
        b"edit.deleted",
        read_file(b"w/gone", FILE_MAX) == Err(E_NOENT),
    );
    verdict(
        b"edit.prompt",
        get(b"w/ok") == b"onex" && get(b"w/a.txt") == A,
    );
    debug(b"overwrite done");
    loop {
        yield_now();
    }
}

/// In the find scenario (GUI35), Edit opens `f.txt`, finds, replaces all, undoes and redoes,
/// types a tab and saves it as `g.txt`, which exists, after refusing once to replace it.
fn find() -> u32 {
    if !put(b"w/f.txt", FIND) || !put(b"w/g.txt", b"keep") {
        return 1;
    }
    let req = [&2u32.to_le_bytes()[..], b"Edit\0f.txt\0/w\0"].concat();
    let mut out = [0; 4];
    if launch(&req, 0, &mut out) != 0 {
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(b"ready find");
    verdict(b"edit.find.exit", wait(out[0]) == 0);
    verdict(b"edit.find.source", get(b"w/f.txt") == FIND);
    verdict(
        b"edit.find.saved",
        get(b"w/g.txt") == [b"\t", FIND].concat(),
    );
    debug(b"find done");
    loop {
        yield_now();
    }
}

fn project() -> u32 {
    let mut source = b"// project search\r\nfn main() {\r\n    let needle = 42;\r\n}\r\n".to_vec();
    source.resize(65536, b' ');
    if project_create(b"w/src") != 0
        || !put(b"w/src/main.rs", &source)
        || !put(b"w/first.rs", b"// needle\n")
        || !put(b"Edit/first.rs", b"// needle outside w\n")
    {
        return 1;
    }
    let req = [&2u32.to_le_bytes()[..], b"Edit\0a.txt\0/w\0"].concat();
    let mut out = [0; 4];
    if launch(&req, LAUNCH_CONFINE, &mut out) != 0 {
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(b"ready project");
    let mut name = [0; 64];
    if shell_take(&mut name) != 4 || !put(b"w/first.rs", b"\n// needle\n") {
        return 1;
    }
    debug(b"result shifted");
    // Trigger the wide scan only after verifying the ordinary, complete results.
    if shell_take(&mut name) != 4 || project_create(b"w/wide") != 0 {
        return 1;
    }
    let child = |i| alloc::format!("w/wide/item{i}");
    if !(0..129).all(|i| put(child(i).as_bytes(), b"x")) {
        return 1;
    }
    debug(b"wide ready");
    verdict(b"edit.project.exit", wait(out[0]) == 0);
    verdict(b"edit.project.bytes", get(b"w/src/main.rs") == source);
    verdict(
        b"edit.project.draft",
        get(b"w/first.rs") == b"x\n// needle\n",
    );
    verdict(
        b"edit.project.cleanup",
        (0..129).all(|i| remove(child(i).as_bytes()) == 0)
            && remove(b"w/wide") == 0
            && remove(b"Edit/first.rs") == 0
            && remove(b"w/src/main.rs") == 0
            && remove(b"w/src") == 0
            && remove(b"w/first.rs") == 0,
    );
    debug(b"project done");
    loop {
        yield_now();
    }
}

fn main() -> u32 {
    let mut a = args();
    let (Some(size), Some(crc)) = (a.next(), a.next()) else {
        return 1;
    };
    let m = [
        b"name=Edit\nabi=1\nversion=1\nsize=",
        size,
        b"\ncrc=",
        crc,
        b"\n",
    ]
    .concat();
    let installed = matches!(project_create(b"Edit"), 0 | E_EXIST)
        && put(b"Edit/App.TXT", &m)
        && matches!(app_install(b"Edit", EDIT), 0 | E_EXIST);
    let files = matches!(project_create(b"w"), 0 | E_EXIST)
        && [
            (&b"w/a.txt"[..], A),
            (b"w/b.txt", B),
            (b"w/hits.txt", HITS),
            (b"w/build.txt", BUILD),
        ]
        .iter()
        .all(|(n, d)| put(n, d));
    let clean = matches!(remove(b"w/copy.txt"), 0 | E_NOENT);
    verdict(b"edit.setup", installed && files && clean);
    match a.next() {
        Some(b"overwrite") => return overwrite(),
        Some(b"find") => return find(),
        Some(b"project") => return project(),
        _ => {}
    }
    // A stage name no earlier line holds: before the first event the runner counts plain text.
    debug(b"ready editor");
    let mut name = [0u8; 64];
    let n = loop {
        let n = shell_take(&mut name);
        if n > 0 {
            break n as usize;
        }
        yield_now();
    };
    let mut out = [0u64; 4];
    if app_spawn(&name[..n], 0, &mut out) != 0 {
        debug(b"launch failed");
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(&[b"launched ", &name[..n]].concat());
    debug(&[b"edit exit ", &num(wait(out[0]))[..]].concat());
    verdict(b"edit.saved", get(b"w/a.txt") == SAVED);
    verdict(b"edit.discarded", get(b"w/b.txt") == B);
    let expected = [&B[..46], b"xy", &B[47..]].concat();
    verdict(b"edit.copy", get(b"w/copy.txt") == expected);
    // Exercise the same AD7 stale read and AD11 dead child errors the editor must refuse.
    if let Ok(file) = open(b"w/copy.txt", OPEN_READ) {
        verdict(
            b"edit.stale",
            put(b"w/copy.txt", &expected) && read_at(file, 0, &mut [0]) == E_IO,
        );
        close(file);
    }
    if let Ok(parent) = window_create(160, 100) {
        if let Ok(child) = window_child(parent, WS_MODAL, [0, 0, 120, 80]) {
            close(parent);
            verdict(
                b"edit.closed",
                window_event(child) == Err(E_BADHANDLE)
                    && window_child(parent, WS_MODAL, [0, 0, 120, 80]) == Err(E_BADHANDLE),
            );
            close(child);
        } else {
            close(parent);
        }
    }
    // The editor started with a location argument, resolved against its current directory.
    let req = [&2u32.to_le_bytes()[..], b"Edit\0hits.txt:2\0/w\0"].concat();
    if launch(&req, 0, &mut out) != 0 {
        debug(b"launch failed");
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(b"launched Edit hits.txt:2");
    // The host's keys still reach that editor: the hash is logged until the run ends, and the
    // last one stands.
    loop {
        for _ in 0..50_000 {
            yield_now();
        }
        debug(b"screen");
    }
}
