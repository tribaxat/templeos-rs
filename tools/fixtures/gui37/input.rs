//! GUI37 (#388) scenario. The supervisor grants Settings and checks the resulting input.
//! A granted culprit passes bad arguments to calls 56 and 57. Then the window logs the typed
//! line at Enter and the content position of the first left press.
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::vec::Vec;
use tos::*;

const BAD: u64 = 0x0000_0090_0000_0000;

fn expected(mode: &[u8]) -> &'static [u8] {
    match mode {
        b"de" => {
            b"utc_offset_minutes=0\nkeyboard_layout=de\nkey_repeat_delay_ms=250\n\
                   key_repeat_rate=30\npointer_speed_percent=200\n"
        }
        b"intl" => {
            b"utc_offset_minutes=0\nkeyboard_layout=us-intl\nkey_repeat_delay_ms=1000\n\
                     key_repeat_rate=2\npointer_speed_percent=50\n"
        }
        _ => b"",
    }
}

fn reads(text: &[u8]) -> bool {
    let mut buf = [0; SETTINGS_MAX];
    !text.is_empty()
        && text.split_inclusive(|&b| b == b'\n').all(|line| {
            let key = line.split(|&b| b == b'=').next().unwrap_or_default();
            let key = if key == b"utc_offset_minutes" {
                &[][..]
            } else {
                key
            };
            settings_get(key, &mut buf[..line.len() - 1]) == E_LIMIT
                && settings_get(key, &mut buf) == line.len() as i64
                && &buf[..line.len()] == line
        })
}

/// Every bad argument is refused before the disk.
fn culprit(text: &[u8]) -> bool {
    let long = [b'x'; SETTINGS_MAX + 1];
    let refused = [
        &b"keyboard_layout=fr"[..],
        b"keyboard_layout=DE",
        b"key_repeat_delay_ms=600",
        b"key_repeat_delay_ms=0",
        b"key_repeat_rate=31",
        b"key_repeat_rate=1",
        b"pointer_speed_percent=24",
        b"pointer_speed_percent=401",
        b"pointer_speed_percent=",
        b"colour=red",
        b"keyboard_layout",
        b"",
    ];
    let ok = reads(text)
        && refused.iter().all(|l| settings_write(l) == E_INVAL)
        && settings_write(&long) == E_LIMIT
        && sc(57, BAD, 1, 0, 0) == E_FAULT
        && sc(57, BAD, u64::MAX, 0, 0) == E_LIMIT
        && sc(56, BAD, SETTINGS_MAX as u64, 0, 0) == E_FAULT
        && sc(56, 0, 0, 0, 0) == E_LIMIT;
    debug(if ok {
        b"culprit refused"
    } else {
        b"culprit accepted"
    });
    ok
}

fn supervisor(mode: &[u8]) -> bool {
    let text = expected(mode);
    let mut h = [0; 4];
    if spawn(2, 0, &mut h) != 0
        || process_grant(h[0], GRANT_SETTINGS) != 0
        || wait(h[0]) != 0
        || !reads(text)
        || settings_write(b"keyboard_layout=us") != E_RIGHTS
        || spawn(1, 0, &mut h) != 0
        || process_grant(h[0], GRANT_SETTINGS) != 0
        || send(h[1], b"go") != 0
        || wait(h[0]) != 0
        || !reads(text)
    {
        return false;
    }
    let Ok(w) = window_create(240, 80) else {
        return false;
    };
    window_title(w, b"gui37");
    debug(b"gui37 ready");
    let (mut line, mut held) = (Vec::new(), false);
    loop {
        wait_any(&[w]);
        while let Ok(Some(e)) = window_event(w) {
            match e[0] {
                EV_KEY
                    if e[2] & (MOD_CTRL | MOD_ALT | MOD_SUPER) == 0 && e[1] == u32::from(b'\n') =>
                {
                    debug(&[b"gui37 typed ", &line[..]].concat());
                    if !line.is_empty() && line.len() <= TITLE_MAX {
                        window_title(w, &line);
                    }
                    line.clear();
                }
                EV_KEY if e[2] & (MOD_CTRL | MOD_ALT | MOD_SUPER) == 0 && e[1] < 0x80 => {
                    line.push(e[1] as u8)
                }
                EV_POINTER => {
                    let press = e[3] & 1 != 0;
                    if press && !held {
                        let (x, y) = (e[1] as i32, e[2] as i32);
                        debug(alloc::format!("gui37 click {x},{y}").as_bytes());
                        return true;
                    }
                    held = press;
                }
                _ => {}
            }
        }
    }
}

fn main() -> u32 {
    let mode = args().last().unwrap_or_default();
    if mode == b"culprit" {
        let mut m = [0; CHUNK];
        let mut text = [0; SETTINGS_MAX];
        let n = settings_read(&mut text);
        return u32::from(!(stdin(&mut m) == 2 && n > 0 && culprit(&text[..n as usize])));
    }
    let ok = supervisor(mode);
    debug(if ok { b"gui37 pass" } else { b"gui37 fail" });
    debug(b"gui37 done");
    debug(b"screen");
    loop {
        yield_now();
    }
}
