//! GUI32 file types (#383), every image of `test_gui32_open.py`'s `/Modern/Run.TXT`: image 0
//! is the supervisor, with the arguments `<size> <crc>` of image 1 (`tools/apps/edit.rs`) and
//! of image 2 (this file again). Image 2 runs as the settings writer (`writer`) and, installed
//! as `Probe`, as a confined caller (`confined`).
//!
//! The supervisor installs image 1 twice, as `Edit` opening `txt` and `md` and as `Pad`
//! opening `txt`, and writes the project `w`. A culprit passes `app_open` and `app_spawn` bad
//! arguments and files no application opens; nothing is queued. `w/a.txt` then opens in
//! `Edit`, the first by name; after the writer chooses `Pad` for `txt` it opens in `Pad`, and a
//! choice of `Pad` for `md`, which Pad does not open, is ignored. Both editors stay open for
//! the screen dump. Each check logs `test gui32.<case> pass` or `fail`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::vec::Vec;
use tos::*;

const BAD: u64 = 0x0000_0090_0000_0000;
const A: &[u8] = b"alpha\nopened by its type\n";

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    write(h, data) == data.len() as i64 && close(h) == 0
}

fn verdict(name: &[u8], ok: bool) -> bool {
    let v: &[u8] = if ok { b" pass" } else { b" fail" };
    debug(&[b"test gui32.", name, v].concat());
    ok
}

/// Installs image `index` as `name` with the manifest's `opens` line; an install already there
/// is kept (the disk serves both scales).
fn install(name: &[u8], index: u64, size: &[u8], crc: &[u8], opens: &[u8]) -> bool {
    let m = [
        b"name=",
        name,
        b"\nabi=1\nversion=1\nsize=",
        size,
        b"\ncrc=",
        crc,
        b"\n",
        opens,
    ]
    .concat();
    matches!(project_create(name), 0 | E_EXIST)
        && put(&[name, b"/App.TXT"].concat(), &m)
        && matches!(app_install(name, index), 0 | E_EXIST)
}

/// The next launcher entry, without blocking; empty when none waits.
fn take() -> Vec<u8> {
    let mut b = [0u8; ENTRY_MAX];
    let n = shell_poll(&mut b);
    b[..n.max(0) as usize].to_vec()
}

/// `app_open(path)`'s result and the entry it queued.
fn opens(path: &[u8]) -> (i64, Vec<u8>) {
    (app_open(path), take())
}

/// The setting line for `key`, or the error.
fn get(key: &[u8]) -> Result<Vec<u8>, i64> {
    let mut b = [0u8; SETTINGS_MAX];
    let n = settings_get(key, &mut b);
    if n < 0 {
        Err(n)
    } else {
        Ok(b[..n as usize].to_vec())
    }
}

/// Runs the writer (image 2) with `lines`, one `settings_write` each, granted right 4.
fn write_settings(lines: &[u8]) -> bool {
    let mut h = [0; 4];
    let mut m = [0; CHUNK];
    let ok = spawn(2, 0, &mut h) == 0
        && recv(h[2], &mut m) == 5
        && &m[..5] == b"ready"
        && process_grant(h[0], GRANT_SETTINGS) == 0
        && send(h[1], lines) == 0
        && wait(h[0]) == 0;
    for x in h.iter().take(3) {
        close(*x);
    }
    ok
}

fn writer() -> bool {
    let mut m = [0; CHUNK];
    if stdout(b"ready") != 0 {
        return false;
    }
    let Ok(n) = usize::try_from(stdin(&mut m)) else {
        return false;
    };
    // Bad lines change nothing; each good one commits or is already set.
    let refused = settings_write(b"open.TXT=Pad") == E_INVAL
        && settings_write(b"open.txt=../Pad") == E_INVAL
        && settings_write(b"open.123456789=Pad") == E_INVAL
        && sc(57, BAD, 12, 0, 0) == E_FAULT
        && sc(57, BAD, (SETTINGS_MAX + 1) as u64, 0, 0) == E_LIMIT
        && sc(56, BAD, 64, 0, 0) == E_FAULT
        && sc(56, m.as_mut_ptr() as u64, 64, BAD, 8) == E_FAULT
        && get(b"open.TXT") == Err(E_INVAL)
        && get(b"utc_offset_minutes") == Err(E_INVAL);
    let written = m[..n]
        .split(|&c| c == b'\n')
        .filter(|l| !l.is_empty())
        .all(|l| settings_write(l) == 0);
    debug(alloc::format!("writer refused {refused} written {written}").as_bytes());
    refused && written
}

fn supervisor() -> bool {
    let mut a = args();
    let (Some(es), Some(ec), Some(ps), Some(pc)) = (a.next(), a.next(), a.next(), a.next()) else {
        return false;
    };
    let setup = install(b"Edit", 1, es, ec, b"opens=txt,md\n")
        && install(b"Pad", 1, es, ec, b"opens=txt\n")
        && install(b"Probe", 2, ps, pc, b"")
        && matches!(project_create(b"w"), 0 | E_EXIST)
        && [&b"w/a.txt"[..], b"w/b.md", b"w/c.rs", b"w/README"]
            .iter()
            .all(|p| put(p, A))
        // A rerun on the same disk starts without choices.
        && write_settings(b"open.txt=\nopen.md=\n")
        && get(b"open.txt") == Err(E_NOENT);
    if !verdict(b"setup", setup) {
        return false;
    }
    // The culprit: bad pointers, lengths and paths, and endings no application opens.
    let mut out = [0u64; 4];
    let long = [0u8; 200];
    let culprit = sc(58, BAD, 7, 0, 0) == E_FAULT
        && sc(58, long.as_ptr() as u64, 76, 0, 0) == E_INVAL
        && opens(b"") == (E_INVAL, Vec::new())
        && opens(b"../a.txt") == (E_INVAL, Vec::new())
        && opens(b"/w/a.txt") == (E_INVAL, Vec::new())
        && opens(b"w/a.txt.Z") == (E_INVAL, Vec::new())
        && opens(b"w/c.rs") == (E_NOENT, Vec::new())
        && opens(b"w/README") == (E_NOENT, Vec::new())
        && opens(b"w/.txt") == (E_INVAL, Vec::new())
        && sc(20, BAD, 4, out.as_mut_ptr() as u64, 0) == E_FAULT
        && app_spawn(b"Edit\0../a.txt", 0, &mut out) == E_INVAL
        && app_spawn(b"Edit\0", 0, &mut out) == E_INVAL
        && app_spawn(b"Gone\0w/a.txt", 0, &mut out) == E_NOENT
        && sc(
            20,
            long.as_ptr() as u64,
            (ENTRY_MAX + 1) as u64,
            out.as_mut_ptr() as u64,
            0,
        ) == E_INVAL;
    verdict(b"culprit", culprit);
    // A confined caller is refused.
    let req = [&2u32.to_le_bytes()[..], b"Probe\0confined\0/w\0"].concat();
    let confined =
        launch(&req, LAUNCH_CONFINE, &mut out) == 0 && wait(out[0]) == 0 && take().is_empty();
    verdict(b"confined", confined);
    // No choice: the first application by name, for the ending in any case.
    let default = opens(b"w/a.txt") == (0, b"Edit\0w/a.txt".to_vec())
        && opens(b"w/B.MD") == (0, b"Edit\0w/B.MD".to_vec());
    verdict(b"default", default);
    // The launcher's queue holds four; a fifth is refused and nothing more is queued.
    let full = (0..4).all(|_| app_open(b"w/a.txt") == 0)
        && app_open(b"w/a.txt") == E_LIMIT
        && (0..4).all(|_| take() == b"Edit\0w/a.txt")
        && take().is_empty();
    verdict(b"full", full);
    let first = verdict(b"edit", start(b"w/a.txt", b"Edit\0w/a.txt"));
    // The settings choose Pad for txt. A choice of Pad for md, which Pad does not open, is
    // ignored.
    let chosen = write_settings(b"open.txt=Pad\nopen.md=Pad\n")
        && get(b"open.txt") == Ok(b"open.txt=Pad\n".to_vec())
        && get(b"open.md") == Ok(b"open.md=Pad\n".to_vec())
        && opens(b"w/b.md") == (0, b"Edit\0w/b.md".to_vec());
    verdict(b"chosen", chosen);
    let second = verdict(b"pad", start(b"w/a.txt", b"Pad\0w/a.txt"));
    // A cleared choice gives the first candidate again; nothing is spawned for it.
    let cleared = write_settings(b"open.txt=\n")
        && get(b"open.txt") == Err(E_NOENT)
        && opens(b"w/a.txt") == (0, b"Edit\0w/a.txt".to_vec());
    verdict(b"cleared", cleared);
    culprit && confined && default && full && first && chosen && second && cleared
}

/// Opens `path`, takes the queued entry, checks it is `expected` and starts it, as the
/// session does.
fn start(path: &[u8], expected: &[u8]) -> bool {
    if app_open(path) != 0 {
        return false;
    }
    let e = take();
    let mut out = [0u64; 4];
    let ok = e == expected && app_spawn(&e, 0, &mut out) == 0;
    if ok {
        for h in &out[..3] {
            close(*h);
        }
        let shown: Vec<u8> = e.iter().map(|&c| if c == 0 { b' ' } else { c }).collect();
        debug(&[b"launched ", &shown[..]].concat());
    }
    ok
}

fn main() -> u32 {
    match args().last().unwrap_or_default() {
        b"writer" => return u32::from(!writer()),
        b"confined" => {
            let refused = app_open(b"w/a.txt") == E_RIGHTS && take().is_empty();
            debug(alloc::format!("confined refused {refused}").as_bytes());
            return u32::from(!refused);
        }
        _ => {}
    }
    let ok = supervisor();
    // Let both editors draw before the screen dump.
    for _ in 0..50_000 {
        yield_now();
    }
    debug(if ok { b"gui32 pass" } else { b"gui32 fail" });
    debug(b"gui32 done");
    debug(b"screen");
    loop {
        yield_now();
    }
}
