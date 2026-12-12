//! AD11 windows supervisor (#49), image 0 of `test_ad11_windows.py`'s `/Modern/Run.TXT`: 1 and
//! 2 are the window application `win_app.rs` as `a` and `b`, 3 the culprit `win_bad.rs`, 4 the
//! application as `spin`, 5 as `c`, 6 as `d`. It starts a and b, then the culprit with b's
//! window handle, and checks its refusals and that it ends with a page fault, with the
//! kernel's counts logged before and after it; then it starts the spinner and reports `ready windows`, at which the host
//! types and moves the mouse. When a and b have reported their input and ended it starts c and
//! makes a call that takes six seconds (`BUSY`), during which the host types (GUI12); then it logs
//! `resize` and starts d, whose window the host resizes by its edges and corners (GUI8); then it
//! logs `close`, at which the host closes the spinner, which never reads its events, by its close
//! button: a first click marks it not responding, a second ends it (GUI4). Then it logs the
//! screen's hash and yields until the host ends the run.
//! Verdicts:
//! - `windows.malformed`: the culprit's results are `MALFORMED` and its record is -114;
//! - `windows.input`: a's and b's reports are `REPORT_A` and `REPORT_B`, and both exit 0;
//! - `windows.busy`: c's report is `REPORT_C`, every key typed during the call, and it exits 0;
//! - `windows.resize`: d's report is `REPORT_D`, its minimum size kept, and it exits 0;
//! - `windows.force`: the spinner's record is -200, a cancellation's.
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

/// The culprit's results, in its order.
const MALFORMED: [i64; 64] = [
    E_LIMIT, E_INVAL, E_INVAL, E_INVAL, 1, E_LIMIT, 0, E_INVAL, E_INVAL, E_INVAL, E_INVAL, E_INVAL,
    E_FAULT, E_FAULT, E_FAULT, E_BADHANDLE, E_BADHANDLE, E_BADHANDLE, E_FAULT, E_FAULT,
    E_BADHANDLE, 0, E_BADHANDLE, E_BADHANDLE, 1, 3, // titles from here (GUI1)
    0, E_INVAL, E_INVAL, E_INVAL, E_INVAL, E_FAULT, E_FAULT, E_INVAL, E_BADHANDLE, E_BADHANDLE,
    E_BADHANDLE, 0, 1, 1, E_BADHANDLE, E_BADHANDLE, E_BADHANDLE, // handle_wait (GUI11)
    0, 0, E_INVAL, E_INVAL, E_INVAL, E_INVAL, E_INVAL, E_INVAL, E_INVAL, E_INVAL, E_BADHANDLE,
    E_BADHANDLE, E_BADHANDLE, E_BADHANDLE, // window_set (GUI8)
    E_BADHANDLE, E_BADHANDLE, E_BADHANDLE, E_BADHANDLE, E_FAULT, E_FAULT, E_INVAL,
];
/// What the host's input leaves with a and b (docs/AD11-Windows.md, "Scenario").
const REPORT_A: &[u8] = b"a keys yq focus +-+-+ press none wheel none size 168x100";
const REPORT_B: &[u8] = b"b keys zq focus +-+-+-+ press 57,93 wheel 2 at 57,93 size 200x120";
/// The keys the host types during the supervisor's `busy` call: more bytes than QEMU's PS/2
/// keyboard queues (16), so a kernel that took no interrupt in the call would lose some.
const REPORT_C: &[u8] = b"c keys abcdefghijklq focus + press none wheel none size 160x100";
/// d after the host's resizes from the left, the top and the top left corner (GUI8).
const REPORT_D: &[u8] = b"d keys q focus + press none wheel none size 120x80";
/// The `busy` call's milliseconds: room for the host to type the keys at 0.15 s each.
const BUSY: &[u8] = b"busy 6000";

fn verdict(name: &[u8], ok: bool) {
    let mut buf = [0u8; 48];
    let mut n = 0;
    for part in [b"test " as &[u8], name, if ok { b" pass" } else { b" fail" }] {
        buf[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    debug(&buf[..n]);
}

/// Starts image `index`; its handles (process, send, receive) and the handle value it reports
/// with `ready <handle>`, or `None` if it does not start or report.
fn start(index: u64) -> Option<([u64; 4], [u8; 32], usize)> {
    let mut h = [0u64; 4];
    if spawn(index, 0, &mut h) != 0 {
        return None;
    }
    let mut m = [0u8; CHUNK];
    let n = recv(h[2], &mut m);
    if n < 6 || &m[..6] != b"ready " {
        return None;
    }
    let mut v = [0u8; 32];
    let len = (n as usize - 6).min(32);
    v[..len].copy_from_slice(&m[6..6 + len]);
    Some((h, v, len))
}

/// Waits for an application's report and its exit status 0.
fn report(h: &[u64; 4], want: &[u8]) -> bool {
    let mut m = [0u8; CHUNK];
    let n = recv(h[2], &mut m);
    let ok = n >= 0 && &m[..n as usize] == want;
    if !ok && n > 0 {
        debug(&m[..(n as usize).min(200)]);
    }
    ok && wait(h[0]) == 0
}

fn fill(h: u64, width: u32, height: u32, colour: u32) -> bool {
    let row = [colour; 320];
    (0..height).all(|y| window_draw(h, 0, y, width, &row[..width as usize]) == 0)
}

/// GUI13: exercise the same window calls as an application, with host-driven presses and keys.
fn children() -> Result<bool, i64> {
    let p = window_create(320, 180)?;
    let mut ok = window_title(p, b"Parent") == 0 && fill(p, 320, 180, 0x355578);
    let modal = window_child(p, WS_MODAL, [64, 32, 180, 76])?;
    ok &= window_title(modal, b"Modal dialog") == 0 && fill(modal, 180, 76, 0xffdc92);
    ok &= window_child(modal, WS_CHILD, [0, 0, 8, 8]) == Err(E_INVAL);
    ok &= window_child(p, WS_MENU, [0, 0, 8, 8]) == Err(E_INVAL);
    debug(b"modal");
    loop {
        match window_event(modal)? {
            Some([EV_KEY, code, _, _]) => {
                ok &= code == b'm' as u32;
                break;
            }
            None => { wait_any(&[modal]); }
            _ => {}
        }
    }
    ok &= close(modal) == 0;
    let mut focus = 0;
    while let Some([kind, on, _, _]) = window_event(p)? {
        ok &= kind == EV_FOCUS;
        focus = focus * 2 + on;
    }
    ok &= focus == 5; // gained, lost to the modal, regained
    let menu = window_child(p, WS_MENU, [32, 8, 144, 80])?;
    ok &= window_title(menu, b"Menu") == 0 && fill(menu, 144, 80, 0x70c0ac);
    debug(b"menu");
    loop {
        match window_event(menu) {
            Err(E_BADHANDLE) => break,
            Err(e) => return Err(e),
            Ok(None) => { wait_any(&[menu]); }
            _ => {}
        }
    }
    let child = window_child(p, WS_CHILD, [0, 0, 8, 8])?;
    ok &= window_title(menu, b"stale") == E_BADHANDLE && close(menu) == 0;
    ok &= window_event(child)?.is_none();
    ok &= close(p) == 0 && wait_poll(&[child]) == 0;
    ok &= window_event(child) == Err(E_BADHANDLE) && close(child) == 0;
    Ok(ok)
}

fn main() -> u32 {
    let (Some((a, _, _)), Some((b, bh, bn))) = (start(1), start(2)) else {
        verdict(b"windows.start", false);
        return 1;
    };
    debug(b"counts before");
    let mut c = [0u64; 4];
    let mut ok = spawn(3, 0, &mut c) == 0 && send(c[1], &bh[..bn]) == 0;
    let mut m = [0u8; CHUNK];
    let n = recv(c[2], &mut m);
    ok &= n == 8 * MALFORMED.len() as i64;
    for (i, want) in MALFORMED.iter().enumerate() {
        let got = m[8 * i..8 * i + 8].try_into().map_or(0, i64::from_le_bytes);
        if ok && got != *want {
            debug(&[b'#', b'0' + (i / 10) as u8, b'0' + (i % 10) as u8]);
            ok = false;
        }
    }
    ok &= wait(c[0]) == -114;
    for h in &c[..3] {
        close(*h);
    }
    debug(b"counts after");
    verdict(b"windows.malformed", ok);
    let Some((spin, _, _)) = start(4) else {
        verdict(b"windows.spin", false);
        return 1;
    };
    debug(b"ready windows");
    let ok = report(&b, REPORT_B) & report(&a, REPORT_A);
    verdict(b"windows.input", ok);
    let ok = start(5).is_some_and(|(c, _, _)| {
        debug(BUSY);
        report(&c, REPORT_C)
    });
    verdict(b"windows.busy", ok);
    let ok = start(6).is_some_and(|(d, _, _)| {
        debug(b"resize");
        report(&d, REPORT_D)
    });
    verdict(b"windows.resize", ok);
    // GUI4: the host clicks the spinner's close button, waits for `(not responding)` and clicks
    // it again, which ends the spinner as a cancellation does.
    debug(b"close");
    verdict(b"windows.force", wait(spin[0]) == -200);
    debug(b"counts startchild");
    verdict(b"windows.children", children() == Ok(true));
    debug(b"counts endchild");
    debug(b"screen");
    loop {
        yield_now(); // the host ends the run, which saves the screen
    }
}
