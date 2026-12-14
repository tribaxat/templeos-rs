//! The GUI28 supervisor (#379, docs/AD12-Shell.md#settings-store-gui28), image 0 of
//! `test_gui28_settings.py`'s `/Modern/Run.TXT`, with the arguments `<probe size> <probe crc>`
//! of image 1. Image 2 is the same probe (`probe.rs`) as the culprit `bad`. Each row is logged
//! as `test gui28.<row> pass|fail`.
//!
//! The first boot starts from a drive C without `Settings.TXT`:
//! - `read`: the time offset reads as its default `0`, an unknown key and a short buffer are
//!   refused, and the buffer stays as it was;
//! - `event`: two writes before a read reach this process's window as one settings event, the
//!   value reads back, and a write of the same value announces nothing;
//! - `malformed`: the culprit's bad arguments are refused, also once granted the right;
//! - `rights`: the culprit cannot write until granted `GRANT_SETTINGS`, then writes `90`, which
//!   this process reads and its window is told of;
//! - `confine`: the probe installed as `probe` and launched confined to `ws`, granted the right,
//!   reads the value but cannot write it, nor open the file through the file service.
//!
//! Then it writes `120`, draws the value in its window, logs the screen's hash and stays. The
//! second boot of the same drive C finds `120` (`reboot`), and the kernel logged it at start-up.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../../klib/src/font.rs"]
mod font;
#[path = "../../../klib/src/procs.rs"]
#[allow(dead_code)]
mod procs;
#[path = "../session.rs"]
#[allow(dead_code)]
mod session;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::vec::Vec;
use session::install;
use tos::*;

const PROBE: u64 = 1;
const BAD: u64 = 2;
const KEY: &[u8] = b"utc_offset_minutes";
/// The culprit's results before the grant, and after it, in its order (`probe.rs`, `bad`).
const BEFORE: [i64; 12] = [
    E_FAULT, E_INVAL, E_INVAL, E_INVAL, E_LIMIT, E_FAULT, E_FAULT, E_FAULT, 3, E_RIGHTS, E_RIGHTS,
    E_RIGHTS,
];
const AFTER: [i64; 10] = [
    E_FAULT, E_INVAL, E_INVAL, E_FAULT, E_INVAL, E_INVAL, E_INVAL, E_INVAL, 0, 1,
];

fn verdict(name: &[u8], ok: bool) {
    let v: &[u8] = if ok { b" pass" } else { b" fail" };
    debug(&[b"test gui28.", name, v].concat());
}

/// The time offset as stored, or the error.
fn value() -> Result<Vec<u8>, i64> {
    let mut b = [0u8; SETTING_MAX];
    let n = settings_read(KEY, &mut b);
    if n < 0 { Err(n) } else { Ok(b[..n as usize].to_vec()) }
}

/// The events queued on `win`: how many are settings events, and how many others.
fn settings_events(win: u64) -> (usize, usize) {
    let (mut s, mut other) = (0, 0);
    while let Ok(Some(e)) = window_event(win) {
        if e[0] == EV_SETTINGS {
            s += 1;
        } else {
            other += 1;
        }
    }
    (s, other)
}

/// The culprit's next message holds exactly the `i64` results `want`.
fn results(h: u64, want: &[i64]) -> bool {
    let mut m = [0u8; CHUNK];
    let n = recv(h, &mut m);
    if n != 8 * want.len() as i64 {
        return false;
    }
    for (i, w) in want.iter().enumerate() {
        let got = m[8 * i..8 * i + 8].try_into().map_or(0, i64::from_le_bytes);
        if got != *w {
            debug(alloc::format!("result {i}: {got}, expected {w}").as_bytes());
            return false;
        }
    }
    true
}

/// `text` in white on dark blue, 8x8 glyphs, in the window `win` of `w` by 18 pixels.
fn draw(win: u64, w: usize, text: &[u8]) -> bool {
    let mut px = alloc::vec![0x1C_2A48u32; w * 18];
    for (x, &c) in text.iter().enumerate().take((w - 8) / 8) {
        let g = font::FONT[c as usize];
        for r in 0..8 {
            for b in 0..8 {
                if g >> (8 * r + b) & 1 != 0 {
                    px[(5 + r) * w + 4 + x * 8 + b] = 0xE8_EAEE;
                }
            }
        }
    }
    window_draw(win, 0, 0, w as u32, &px) == 0
}

/// Draws the stored value, logs the screen's hash and reads the window's events until the host
/// ends the run (GUI11).
fn stay(win: u64) -> u32 {
    let shown = value().unwrap_or_default();
    draw(win, 256, &[KEY, b"=", &shown].concat());
    debug(b"screen");
    loop {
        wait_any(&[win]);
        while let Ok(Some(_)) = window_event(win) {}
    }
}

fn main() -> u32 {
    let Ok(win) = window_create(256, 18) else {
        debug(b"gui28: no window");
        return 1;
    };
    window_title(win, b"Settings");
    if value().as_deref() == Ok(b"120") {
        verdict(b"reboot", true);
        return stay(win);
    }
    let a: Vec<&[u8]> = args().collect();
    let ok = a.len() >= 2
        && project_create(b"Pkg") == 0
        && install(b"probe", PROBE, a[0], a[1])
        && remove(b"Pkg/App.TXT") == 0
        && remove(b"Pkg") == 0
        && project_create(b"ws") == 0;
    debug(if ok { b"gui28 setup ok" } else { b"gui28 setup failed" });
    if !ok {
        return 1;
    }

    // Read: the default, and refusals that copy nothing.
    let mut b = [0xccu8; 8];
    let ok = value().as_deref() == Ok(b"0")
        && settings_read(b"no_such_key", &mut b) == E_INVAL
        && settings_read(KEY, &mut b[..0]) == E_LIMIT
        && b == [0xcc; 8];
    verdict(b"read", ok);

    // Event: the focus of a new window first, then one settings event for two writes.
    settings_events(win);
    let ok = settings_write(KEY, b"60") == 0
        && settings_write(KEY, b"120") == 0
        && settings_events(win) == (1, 0)
        && value().as_deref() == Ok(b"120")
        && settings_write(KEY, b"120") == 0
        && settings_events(win) == (0, 0);
    verdict(b"event", ok);

    // The culprit: refusals, then a write once granted.
    let mut c = [0u64; 4];
    let mut bad = spawn(BAD, 0, &mut c) == 0 && results(c[2], &BEFORE);
    let mut rights = process_grant(c[0], 3) == E_INVAL
        && process_grant(c[0], procs::GRANT_SETTINGS) == 0
        && send(c[1], b"granted") == 0;
    bad &= results(c[2], &AFTER);
    bad &= wait(c[0]) == 0;
    rights &= value().as_deref() == Ok(b"90") && settings_events(win) == (1, 0);
    for x in &c[..3] {
        close(*x);
    }
    verdict(b"malformed", bad);
    verdict(b"rights", rights);

    // Confined: reads through the call only, and holds a right it cannot use.
    let req = [&2u32.to_le_bytes()[..], b"probe\0confined\0/ws\0"].concat();
    let mut h = [0u64; 4];
    let mut ok = launch(&req, LAUNCH_CONFINE, &mut h) == 0;
    ok &= process_grant(h[0], procs::GRANT_SETTINGS) == 0;
    ok &= send(h[1], b"granted") == 0;
    let mut m = [0u8; CHUNK];
    let n = recv(h[2], &mut m);
    ok &= n > 0 && &m[..n as usize] == b"confined ok";
    if n > 0 && !ok {
        debug(&m[..n as usize]);
    }
    ok &= wait(h[0]) == 0 && value().as_deref() == Ok(b"90") && settings_events(win) == (0, 0);
    for x in &h[..3] {
        close(*x);
    }
    verdict(b"confine", ok);

    // The value the second boot finds.
    let ok = settings_write(KEY, b"120") == 0 && settings_events(win) == (1, 0);
    verdict(b"kept", ok);
    stay(win)
}
