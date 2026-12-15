//! Installed only in the GUI27 test image as `Spin`. Compiled inside the exported kit. As a
//! culprit it first passes bad arguments to the process calls and the timed wait the task
//! manager uses, and logs `spin culprit ok` or the first unexpected result. Then it titles its
//! window `Spinner` and spins without a system call for good, never reading its events, as
//! the AD11 spinner does.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../sdk/tos.rs"]
mod tos;
use tos::*;

/// A kernel address no process may name.
const KERNEL: u64 = 0xFFFF_8000_0000_0000;

fn main() -> u32 {
    let mut buf = [0u8; 2576];
    let p = buf.as_mut_ptr() as u64;
    let me = block().pid as u64;
    let checks: [(&[u8], i64, i64); 9] = [
        (b"list kernel", sc(43, KERNEL, 2576, 0, 0), E_FAULT),
        (b"list null", sc(43, 0, 2576, 0, 0), E_FAULT),
        (b"list short", sc(43, p, 15, 0, 0), E_LIMIT),
        (b"list wrap", sc(43, u64::MAX - 8, 2576, 0, 0), E_FAULT),
        (b"totals short", sc(45, p, 79, 0, 0), E_LIMIT),
        (b"end sup", process_end(1), E_RIGHTS),
        (b"end self", process_end(me), E_RIGHTS),
        (b"end huge", process_end(u64::MAX), E_RIGHTS),
        (b"grant", process_grant(0, 1), E_RIGHTS),
    ];
    for (what, got, want) in checks {
        if got != want {
            debug(&[b"spin culprit fail ", what].concat());
            return 3;
        }
    }
    // Its own record: neither the right to end others nor the not-responding mark yet.
    let n = process_list(&mut buf);
    let own = (0..n.max(0) as usize).find(|i| {
        let at = 16 + 80 * i;
        buf[at..at + 4] == (me as u32).to_le_bytes()
    });
    let Some(i) = own else {
        debug(b"spin culprit fail own record");
        return 3;
    };
    let at = 16 + 80 * i + 12;
    let flags = u32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]);
    if flags & 6 != 0 {
        debug(b"spin culprit fail flags");
        return 3;
    }
    let Ok(h) = window_create(160, 80) else {
        return 1;
    };
    // The timed wait: bad times are refused before any handle is read; a real one returns the
    // handle count once its time has passed with no event queued.
    let bad = [u64::MAX - 1];
    let waits: [(&[u8], i64, i64); 3] = [
        (b"wait zero", sc(24, bad.as_ptr() as u64, 1, 2, 0), E_INVAL),
        (
            b"wait long",
            sc(24, bad.as_ptr() as u64, 1, 2, 60_001),
            E_INVAL,
        ),
        (b"wait handle", wait_timeout(&bad, 10), E_BADHANDLE),
    ];
    for (what, got, want) in waits {
        if got != want {
            debug(&[b"spin culprit fail ", what].concat());
            return 3;
        }
    }
    while let Ok(Some(_)) = window_event(h) {}
    let mut t = [0u8; 80];
    let ms = |t: &mut [u8; 80]| {
        system_totals(t);
        u64::from_le_bytes([t[8], t[9], t[10], t[11], t[12], t[13], t[14], t[15]])
    };
    let start = ms(&mut t);
    if wait_timeout(&[h], 50) != 1 || ms(&mut t) < start + 50 {
        debug(b"spin culprit fail wait time");
        return 3;
    }
    debug(b"spin culprit ok");
    let px = [0x40_40C0u32; 160 * 80];
    if window_title(h, b"Spinner") != 0 || window_draw(h, 0, 0, 160, &px) != 0 {
        return 2;
    }
    debug(b"spin spinning");
    loop {
        core::hint::spin_loop();
    }
}
