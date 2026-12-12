//! AD11 window application (#49), images 1, 2, 4, 5 and 6 of `test_ad11_windows.py`'s
//! `/Modern/Run.TXT`, built on the SDK `tools/sdk/tos.rs`. It opens a 160 by 100 window (64 by
//! 32 with `spin`), paints it and writes `ready <handle>` to standard output. With `d` it
//! first sets a minimum size of 120 by 80 and a text area of 64 by 16 at 16,16 (GUI8). With `spin` it
//! then spins without a system call for good. Otherwise (`a`, `b`, `c`) it handles its events: it
//! paints again at each resize, records the keys, the focus changes, the first left press in
//! its content, the sum of the wheel's steps with the place of the last (GUI9) and its size,
//! and on `q` writes `<name> keys <keys> focus <+ and -> press <x>,<y>|none
//! wheel <steps> at <x>,<y>|none size <w>x<h>` and exits 0.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use tos::*;

/// Fills the content: a colour per application, with a grid that shows the scale.
fn paint(h: u64, w: u32, rows: u32, colour: u32) -> bool {
    let px: Vec<u32> = (0..w * rows)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if x % 16 == 0 || y % 16 == 0 { 0xFF_FFFF } else { colour }
        })
        .collect();
    window_draw(h, 0, 0, w, &px) == 0
}

fn main() -> u32 {
    let name = args().next().unwrap_or(b"?");
    let spin = name == b"spin";
    let (mut w, mut rows) = if spin { (64, 32) } else { (160, 100) };
    let colour = match name {
        b"a" => 0xC0_4040,
        b"b" => 0x40_A040,
        _ => 0x40_40C0,
    };
    let Ok(h) = window_create(w.into(), rows.into()) else {
        return 1;
    };
    let title: &[u8] = match name {
        b"a" => b"Red grid",
        b"b" => b"Green grid",
        b"spin" => b"Spinner",
        _ => b"",
    };
    if (!title.is_empty() && window_title(h, title) != 0) || !paint(h, w, rows, colour) {
        return 2;
    }
    // `window_set` (50): a minimum of 120 by 80 (1), a text area of 64 by 16 at 16,16 (2).
    if name == b"d" && (sc(50, h, 1, 120, 80) != 0 || sc(50, h, 2, 16 | 16 << 32, 64 | 16 << 32) != 0) {
        return 5;
    }
    // Reserved before `ready`, and `ready` written from the stack, so that nothing is mapped or
    // unmapped while the supervisor compares the kernel's counts.
    let (mut keys, mut focus, mut press) = (String::with_capacity(64), String::with_capacity(64), None);
    let mut wheel: Option<(i32, i32, i32)> = None;
    let mut msg = *b"ready 00000000000000000000";
    let mut v = h;
    for d in msg[6..].iter_mut().rev() {
        *d = b'0' + (v % 10) as u8;
        v /= 10;
    }
    stdout(&msg);
    if spin {
        loop {
            core::hint::spin_loop();
        }
    }
    loop {
        match window_event(h) {
            Ok(Some([EV_KEY, code, _, _])) => {
                if let Some(c) = char::from_u32(code).filter(char::is_ascii_graphic) {
                    keys.push(c);
                }
                if code == u32::from(b'q') {
                    break;
                }
            }
            Ok(Some([EV_FOCUS, on, _, _])) => focus.push(if on == 1 { '+' } else { '-' }),
            Ok(Some([EV_POINTER, x, y, b])) if b & 1 != 0 && press.is_none() => {
                press = Some((x as i32, y as i32))
            }
            Ok(Some([EV_WHEEL, x, y, dz])) => {
                let sum = wheel.map_or(0, |w| w.0) + dz as i32;
                wheel = Some((sum, x as i32, y as i32));
            }
            Ok(Some([EV_RESIZE, nw, nh, _])) => {
                (w, rows) = (nw, nh);
                if !paint(h, w, rows, colour) {
                    return 3;
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => {
                wait_any(&[h]);
            }
            Err(_) => return 4,
        }
    }
    let press = match press {
        Some((x, y)) => format!("{x},{y}"),
        None => String::from("none"),
    };
    let wheel = match wheel {
        Some((dz, x, y)) => format!("{dz} at {x},{y}"),
        None => String::from("none"),
    };
    let name = core::str::from_utf8(name).unwrap_or("?");
    let out = format!("{name} keys {keys} focus {focus} press {press} wheel {wheel} size {w}x{rows}");
    stdout(out.as_bytes());
    0
}
