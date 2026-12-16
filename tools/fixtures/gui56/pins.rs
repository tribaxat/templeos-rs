//! GUI56 (#564) scenario, the supervisor of `test_gui56_pins.py`'s two boots on one drive C.
//! Image 1 is the editor (`tools/apps/edit.rs`); its size and CRC follow the mode.
//!
//! `first`: installs the editor as `Edit` and `Pad` (both open `txt`), writes `w/a.txt`, opens
//! a window of its own and opens `w/a.txt`, which starts Edit and records the recent project
//! `w`. A notification while Edit has the focus marks the supervisor's task for attention. The
//! host then pins, reorders and inspects with the keyboard; a plain Q ends the boot.
//! `second`: the kernel has loaded the pins and the recent project. The supervisor starts what
//! the panel queues, removes `Pad` once Edit started from its pin, and ends on a plain Q.
//! `third`: only serves, so the host can check what the second boot saved.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::vec::Vec;
use tos::*;

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    write(h, data) == data.len() as i64 && close(h) == 0
}

fn install(name: &[u8], size: &[u8], crc: &[u8]) -> bool {
    let m = [
        b"name=",
        name,
        b"\nabi=1\nversion=1\nsize=",
        size,
        b"\ncrc=",
        crc,
        b"\nopens=txt\n",
    ]
    .concat();
    matches!(project_create(name), 0 | E_EXIST)
        && put(&[name, b"/App.TXT"].concat(), &m)
        && matches!(app_install(name, 1), 0 | E_EXIST)
}

/// The next launcher entry, without blocking; empty when none waits.
fn take() -> Vec<u8> {
    let mut b = [0u8; ENTRY_MAX];
    let n = shell_poll(&mut b);
    b[..n.max(0) as usize].to_vec()
}

/// Starts a queued entry as the session does and logs it.
fn start(e: &[u8]) -> bool {
    let mut out = [0u64; 4];
    let ok = app_spawn(e, 0, &mut out) == 0;
    if ok {
        for h in &out[..3] {
            close(*h);
        }
    }
    let shown: Vec<u8> = e.iter().map(|&c| if c == 0 { b' ' } else { c }).collect();
    let end: &[u8] = if ok { b" ok" } else { b" failed" };
    debug(&[&b"gui56 launched "[..], &shown, end].concat());
    ok
}

/// Starts queued entries until a plain Q reaches the window; in `second`, removes Pad once
/// Edit started.
fn serve(w: u64, second: bool) -> bool {
    debug(b"gui56 ready");
    let mut ok = true;
    let mut removed = !second;
    loop {
        let e = take();
        if !e.is_empty() {
            ok &= start(&e);
            if !removed && e == b"Edit" {
                let r = app_remove(b"Pad");
                debug(alloc::format!("gui56 removed Pad {r}").as_bytes());
                ok &= r == 0;
                removed = true;
            }
        }
        while let Ok(Some(ev)) = window_event(w) {
            if ev[0] == EV_KEY && ev[2] == 0 && ev[1] == u32::from(b'q') {
                return ok && removed;
            }
        }
        yield_now();
    }
}

fn supervisor() -> bool {
    let mut a = args();
    let (Some(mode), Some(size), Some(crc)) = (a.next(), a.next(), a.next()) else {
        return false;
    };
    let second = mode == b"second";
    let Ok(w) = window_create(200, 60) else {
        return false;
    };
    window_title(w, b"gui56 supervisor");
    if mode == b"first" {
        let setup = install(b"Edit", size, crc)
            && install(b"Pad", size, crc)
            && matches!(project_create(b"w"), 0 | E_EXIST)
            && put(b"w/a.txt", b"pinned\n")
            && app_open(b"w/a.txt") == 0;
        let e = take();
        if !setup || e != b"Edit\0w/a.txt" || !start(&e) {
            return false;
        }
        // Once Edit's window took the focus, ask for attention from the background.
        loop {
            wait_any(&[w]);
            match window_event(w) {
                Ok(Some(ev)) if ev[0] == EV_FOCUS && ev[1] == 0 => break,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        if notify(b"gui56", b"attention please") != 0 {
            return false;
        }
    }
    serve(w, second)
}

fn main() -> u32 {
    let ok = supervisor();
    debug(if ok { b"gui56 pass" } else { b"gui56 fail" });
    debug(b"gui56 done");
    debug(b"screen");
    loop {
        yield_now();
    }
}
