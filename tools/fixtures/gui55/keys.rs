//! GUI55 (#563) scenario. The supervisor checks the global keys of calls 56 and 57 before and
//! after Settings changes them, and its window logs every key and close request it receives,
//! so the runner can tell which keys the desk took. A granted culprit passes refused lines.
//! Modes: `set` (first boot), `reset` (second boot, same drive), `culprit`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use tos::*;

fn is(key: &[u8], want: &[u8]) -> bool {
    let mut buf = [0; SETTINGS_MAX];
    let n = settings_get(key, &mut buf);
    usize::try_from(n).is_ok_and(|n| buf.get(..n) == Some(want))
}

/// Every line is refused before the disk; the reads answer as documented.
fn culprit() -> bool {
    let refused = [
        &b"key.close=Ctrl+C"[..], // an application's key
        b"key.close=W",
        b"key.next=Super+N", // Alt+Tab stays
        b"key.nope=Super+N",
        b"key.close=super+x",
        b"key.close=Super+",
        b"key.close",
        b"keys=defaults",
    ];
    let ok = refused.iter().all(|l| settings_write(l) == E_INVAL)
        && settings_write(b"key.close=Super+K") == E_EXIST // Super+K shows the key list
        && is(b"key.close", b"key.close=Super+W\n")
        && is(b"keys.0", b"key.launcher=Super+Space\n")
        && is(b"keys.25", b"key.workspace1=Super+1\n")
        && is(b"keys.32", b"key.send_to4=Super+Shift+4\n")
        && settings_get(b"keys.33", &mut [0; SETTINGS_MAX]) == E_NOENT
        && settings_get(b"key.nope", &mut [0; SETTINGS_MAX]) == E_INVAL;
    debug(if ok {
        b"culprit refused"
    } else {
        b"culprit accepted"
    });
    ok
}

/// Starts Run.TXT's line `index` with the write right of call 57 and waits for its end.
fn granted(index: u64, go: bool) -> bool {
    let mut h = [0; 4];
    spawn(index, 0, &mut h) == 0
        && process_grant(h[0], GRANT_SETTINGS) == 0
        && (!go || send(h[1], b"go") == 0)
        && wait(h[0]) == 0
}

/// Logs each key and close request until a plain Q.
fn listen(w: u64) {
    debug(b"gui55 ready");
    loop {
        wait_any(&[w]);
        while let Ok(Some(e)) = window_event(w) {
            match e[0] {
                EV_KEY if e[2] == 0 && e[1] == u32::from(b'q') => return,
                EV_KEY => {
                    debug(format!("gui55 key {} {}", e[2], e[1]).as_bytes());
                }
                EV_CLOSE => {
                    debug(b"gui55 close");
                }
                _ => {}
            }
        }
    }
}

fn supervisor(mode: &[u8]) -> bool {
    let set = (&b"key.keys=Super+J\n"[..], &b"key.close=Super+K\n"[..]);
    let default = (&b"key.keys=Super+K\n"[..], &b"key.close=Super+W\n"[..]);
    let holds = |(k, c): (&[u8], &[u8])| is(b"key.keys", k) && is(b"key.close", c);
    if settings_write(b"key.keys=Super+L") != E_RIGHTS {
        return false;
    }
    if mode == b"set" {
        if !holds(default) || !granted(1, true) || !granted(2, false) || !holds(set) {
            return false;
        }
        let Ok(w) = window_create(240, 80) else {
            return false;
        };
        window_title(w, b"gui55");
        listen(w);
        return true;
    }
    if !holds(set) {
        return false;
    }
    let Ok(w) = window_create(240, 80) else {
        return false;
    };
    window_title(w, b"gui55");
    listen(w);
    if !granted(2, false) || !holds(default) {
        return false;
    }
    listen(w);
    true
}

fn main() -> u32 {
    let mode = args().last().unwrap_or_default();
    if mode == b"culprit" {
        let mut m = [0; CHUNK];
        return u32::from(!(stdin(&mut m) == 2 && culprit()));
    }
    let ok = supervisor(mode);
    debug(if ok { b"gui55 pass" } else { b"gui55 fail" });
    debug(b"gui55 done");
    debug(b"screen");
    loop {
        yield_now();
    }
}
