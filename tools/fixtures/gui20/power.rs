//! GUI20 (#371) scenario supervisor. It checks the power call's refusals, starts a culprit that
//! passes every kind without the supervisor's right, opens a window that declares unsaved work
//! in mode `unsaved`, then serves the launcher: each power request of the desk's menu becomes
//! the power call, which returns only when it failed. Modes: `unsaved`, `clean`, `culprit`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use tos::*;

/// Not the supervisor: every kind, valid or not, is refused before it is looked at.
fn culprit() -> bool {
    [POWER_OFF, POWER_RESTART, 2, 3, u64::MAX]
        .iter()
        .all(|&k| power(k) == E_RIGHTS)
}

fn supervisor(unsaved: bool) -> bool {
    // Bad arguments from the supervisor: an unknown kind changes nothing.
    if power(2) != E_INVAL || power(3) != E_INVAL || power(u64::MAX) != E_INVAL {
        return false;
    }
    let mut h = [0; 4];
    if spawn(1, 0, &mut h) != 0 || wait(h[0]) != 0 {
        return false;
    }
    debug(b"gui20 culprit refused");
    let Ok(w) = window_create(320, 120) else {
        return false;
    };
    window_title(w, b"Draft");
    // The declaration is checked: 0 or 1, and nothing in the fourth argument.
    if sc(50, w, 6, 2, 0) != E_INVAL || sc(50, w, 6, 1, 1) != E_INVAL {
        return false;
    }
    window_unsaved(w, unsaved) == 0
}

fn main() -> u32 {
    let mode = args().last().unwrap_or_default();
    if mode == b"culprit" {
        return u32::from(!culprit());
    }
    if !supervisor(mode == b"unsaved") {
        debug(b"gui20 fail");
        return 1;
    }
    debug(b"gui20 ready");
    let mut entry = [0; ENTRY_MAX];
    loop {
        let n = shell_take(&mut entry);
        let Some(kind) = usize::try_from(n).ok().and_then(|n| power_request(&entry[..n])) else {
            continue;
        };
        let e = power(kind);
        debug(format!("gui20 power {kind} returned {e}").as_bytes());
    }
}
