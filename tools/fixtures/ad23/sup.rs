//! AD23 supervisor (#643): starts the AD6 peer P (image 1) and a fresh workbench driver D
//! (image 2, tools/fixtures/ad23/drv.rs) per case, judges each case by D's report `[case, ok,
//! a, b]` and its terminal record, checks P between cases and writes `test <name> pass|fail`.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

const CANCELLED: i64 = -200;
const PROCESS_GRANT: u64 = 47;
const GRANT_DEVICE: u64 = 8;
const DRV: u64 = 2;
const LAUNCH_CONFINE: u64 = 4;

/// Only app_launch can start a confined process. It loads the same driver from C.
fn confined() -> bool {
    let req = b"\x01\0\0\0Drv\0/Probe\0";
    let mut h = [0u64; 3];
    let r: i64;
    // SAFETY: call 22 reads req and writes three handles without SPAWN_STDERR.
    unsafe {
        core::arch::asm!("syscall", inlateout("rax") 22u64 => r, in("rdi") req.as_ptr(),
            in("rsi") req.len(), in("rdx") h.as_mut_ptr(), in("r10") LAUNCH_CONFINE,
            lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    if r != 0 {
        write_hex(b"confined launch failed ", r as u64);
        return false;
    }
    let grant = sc(PROCESS_GRANT, h[0], GRANT_DEVICE, 0);
    verdict(b"confined-grant", grant == E_RIGHTS);
    let mut m = [0; 4];
    let got = send(h[1], &[8, 0, 0, 0]) == 0 && recv(h[2], &mut m) == 32;
    close(h[1]);
    let code = wait(h[0]);
    close(h[0]);
    close(h[2]);
    got && code == 0 && m == [8, 1, E_RIGHTS as u64, 0]
}

/// D's report in `mode`, granted the device right unless `right` is false, and whether D then
/// exited 0.
fn run(mode: u64, right: bool) -> Option<[u64; 4]> {
    let mut h = [0u64; 3];
    if spawn(DRV, &mut h) != 0 {
        return None;
    }
    if right && sc(PROCESS_GRANT, h[0], GRANT_DEVICE, 0) != 0 || send(h[1], &[mode, 0, 0, 0]) != 0 {
        close3(h);
        return None;
    }
    let mut m = [0u64; 4];
    let got = recv(h[2], &mut m) == 32;
    let code = wait(h[0]);
    close3(h);
    (got && code == 0 && m[0] == mode).then_some(m)
}

fn ok(mode: u64) -> bool {
    run(mode, true).is_some_and(|m| m[1] == 1)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    write(b"counts start");
    let Some((ph, _, mut p)) = start_peer(block) else {
        verdict(b"peer", false);
        exit(1);
    };
    verdict(
        b"right",
        run(7, false).is_some_and(|m| m[2] as i64 == E_RIGHTS) && p.alive(),
    );
    verdict(b"list", ok(1) && p.alive());
    verdict(b"confined", confined() && p.alive());
    verdict(b"stale", ok(3) && p.alive());
    verdict(b"good", ok(2) && p.alive());
    verdict(b"hypothesis", ok(4) && p.alive());
    verdict(b"deadline", ok(5) && p.alive());
    // Cancelled while it holds the grant: the kernel's release revokes it.
    let mut h = [0u64; 3];
    let mut m = [0u64; 4];
    let cancelled = spawn(DRV, &mut h) == 0
        && sc(PROCESS_GRANT, h[0], GRANT_DEVICE, 0) == 0
        && send(h[1], &[6, 0, 0, 0]) == 0
        && recv(h[2], &mut m) == 32
        && m == [6, 1, 0, 0]
        && cancel(h[0]) == 0
        && wait(h[0]) == CANCELLED;
    close3(h);
    verdict(b"cancel", cancelled && p.alive());
    // The candidate runs again after the cancellation's release.
    verdict(b"after", ok(2) && p.alive());
    end_peer(ph, &p);
    close3(ph);
    write(b"counts end");
    exit(0)
}
