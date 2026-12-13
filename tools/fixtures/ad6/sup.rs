//! AD6 supervisor for scenarios S2 to S6 and the spawn part of S13 (#38). It starts the peer P
//! (image 1) once and a fresh culprit C (image 2) per case, judges each case by the kernel's
//! terminal record (`process_wait`), the call results and P's answers, and writes
//! `test <name> pass|fail`, which the kernel turns into AD2 test events. The kernel addresses
//! S2 probes come from the build (AD6_KCODE, AD6_KDATA, AD6_FB in hexadecimal).
#![no_std]
#![no_main]

#[path = "common.rs"]
mod common;
use common::*;

const fn hex(s: Option<&str>) -> u64 {
    let Some(s) = s else { return 0 };
    let b = s.as_bytes();
    let (mut i, mut v) = (0, 0u64);
    while i < b.len() {
        let d = match b[i] {
            c @ b'0'..=b'9' => c - b'0',
            c @ b'a'..=b'f' => c - b'a' + 10,
            c @ b'A'..=b'F' => c - b'A' + 10,
            _ => 0,
        };
        v = v << 4 | d as u64;
        i += 1;
    }
    v
}

/// S2: C reads, writes and executes P's sentinel, kernel code and data, the frame buffer and
/// the local APIC; each ends C with a page fault (or a protection fault).
fn s2(p: &mut Peer, sentinel: u64) -> bool {
    let targets = [
        sentinel,
        hex(option_env!("AD6_KCODE")),
        hex(option_env!("AD6_KDATA")),
        hex(option_env!("AD6_FB")),
        0xFEE0_0000,
    ];
    let mut ok = true;
    for a in targets {
        write_hex(b"S2 probe ", a);
        for how in 0..3 {
            let Some(h) = culprit([1, a, how, 0]) else {
                return false;
            };
            let code = wait(h[0]);
            close3(h);
            ok &= code == -114 || code == -113;
            ok &= p.alive();
            if code != -114 && code != -113 {
                write_hex(b"  record ", code as u64);
            }
        }
    }
    ok && targets.iter().all(|&a| a != 0)
}

/// S6: one fault per fresh culprit, each with its vector; then a culprit that exits.
fn s6(p: &mut Peer) -> bool {
    let mut ok = true;
    for (kind, vector) in [
        (0, 6),
        (1, 0),
        (2, 13),
        (3, 13),
        (4, 13),
        (5, 14),
        (6, 14),
        (7, 1),
    ] {
        let Some(h) = culprit([5, kind, 0, 0]) else {
            return false;
        };
        let code = wait(h[0]);
        close3(h);
        if code != -100 - vector {
            write_hex(b"S6 record ", code as u64);
            ok = false;
        }
        ok &= p.alive();
    }
    // NT set before a normal exit (status 0). The second culprit is already runnable, so the
    // scheduler goes from that exit straight to its first `iretq`, which a kept NT would fault.
    let Some(nt) = culprit([5, 8, 0, 0]) else {
        return false;
    };
    let Some(h) = culprit([0, 7, 0, 0]) else {
        return false;
    };
    ok &= wait(nt[0]) == 0;
    ok &= wait(h[0]) == 7;
    close3(nt);
    close3(h);
    ok
}

/// The supervisor's own 64-handle bound: culprits whose three handles it keeps, until
/// `process_spawn` refuses; then `channel_create` with one slot free.
fn handle_bound(p: &mut Peer) -> bool {
    let mut kept = [[0u64; 3]; 21];
    let mut n = 0;
    let last = loop {
        let mut h = [0u64; 3];
        let r = spawn(CULPRIT, &mut h);
        if r != 0 || n == kept.len() {
            break r;
        }
        kept[n] = h;
        n += 1;
    };
    let mut pair = [0u64; 2];
    let chan = channel(&mut pair);
    for h in &kept[..n] {
        close3(*h); // each culprit then sees its command channel closed and exits
    }
    write_hex(b"S5 culprits kept ", n as u64);
    n == 20 && last == E_LIMIT && chan == E_LIMIT && p.alive()
}

/// S13, the spawn part: culprits that exit at once, process handles kept, until 32 processes
/// exist; the 33rd spawn is refused, and one more succeeds once a record is freed.
fn s13(p: &mut Peer) -> bool {
    let mut kept = [0u64; 32];
    let mut n = 0;
    let last = loop {
        let mut h = [0u64; 3];
        let r = spawn(CULPRIT, &mut h);
        if r != 0 || n == kept.len() {
            break r;
        }
        send(h[1], &[0, n as u64, 0, 0]);
        close(h[1]);
        close(h[2]);
        kept[n] = h[0];
        n += 1;
    };
    let mut ok = n == 30 && last == E_LIMIT;
    for (i, &h) in kept[..n].iter().enumerate() {
        ok &= wait(h) == i as i64;
    }
    let mut h = [0u64; 3];
    ok &= spawn(CULPRIT, &mut h) == E_LIMIT;
    ok &= n > 0 && close(kept[0]) == 0;
    ok &= spawn(CULPRIT, &mut h) == 0;
    send(h[1], &[0, 33, 0, 0]);
    ok &= wait(h[0]) == 33;
    close3(h);
    for &h in &kept[1..n] {
        close(h);
    }
    write_hex(b"S13 spawned ", n as u64);
    ok && p.alive()
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let Some((ph, sentinel, mut p)) = start_peer(block) else {
        write(b"supervisor: no peer");
        exit(1);
    };
    let mut m = [0u64; 4];

    let ok = s2(&mut p, sentinel);
    verdict(b"S2", ok);

    let mut r = [0i64; 32];
    let n = results([2, 0, 0, 0], &mut r);
    let ok = same(
        b"S3",
        &r[..n],
        // `map_anon` of a length past every bound, `unmap` of a range it never mapped (#40),
        // `file_open` of an unknown mode, `file_read` and `file_write` of a forged handle and
        // `diagnose` of an overlong record (#41); the overlong names of `project_create`,
        // `checkpoint` and `restore`, and `app_install`, `app_spawn` and `app_remove` from a
        // process that is not the supervisor (#43); `app_launch` of an overlong request, `dir_list`
        // of an overlong name and `handle_wait` of too many handles (#44); `window_create` with an
        // unmapped output, and `window_draw` and `window_event` of a forged handle (#49);
        // `clip_set` and `clip_get` without a focused window, and `shell_take` and
        // `shell_notice` from a process that is not the supervisor (#50); `file_remove` and
        // `file_rename` of an overlong name (#46); `files_write` of an overlong request (#299);
        // system_install from a process without supervisor rights (#494).
        &[
            E_LIMIT,
            E_INVAL,
            E_INVAL,
            E_BADHANDLE,
            E_BADHANDLE,
            E_INVAL,
            E_INVAL,
            E_INVAL,
            E_INVAL,
            E_RIGHTS,
            E_RIGHTS,
            E_RIGHTS,
            E_INVAL,
            E_INVAL,
            E_INVAL,
            E_FAULT,
            E_BADHANDLE,
            E_BADHANDLE,
            E_RIGHTS,
            E_RIGHTS,
            E_RIGHTS,
            E_RIGHTS,
            E_INVAL,
            E_INVAL,
            E_LIMIT,
            E_RIGHTS,
            E_NOSYS,
            E_NOSYS,
            E_NOSYS,
            E_RIGHTS,
        ],
    );
    verdict(b"S3", ok && p.alive());

    let n = results([3, 0, 0, 0], &mut r);
    let want = [
        E_FAULT, E_FAULT, E_FAULT, E_FAULT, E_FAULT, E_FAULT, E_FAULT, E_FAULT, 1, 23, 0, 0,
        E_FAULT, 1, 32, 1,
    ];
    let ok = same(b"S4", &r[..n], &want);
    verdict(b"S4", ok && p.alive());

    send(p.to, &[2, 0, 0, 0]);
    let peers = if recv(p.from, &mut m) == 32 { m[0] } else { 0 };
    let n = results([4, peers, 0, 0], &mut r);
    let want = [
        0,
        E_BADHANDLE,
        E_BADHANDLE,
        0,
        E_BADHANDLE,
        E_BADHANDLE,
        0,
        1,
        E_BADHANDLE,
        0,
        E_BADHANDLE,
        E_RIGHTS,
        12,
        E_LIMIT,
    ];
    let ok = same(b"S5", &r[..n], &want) && peers != 0;
    let ok = ok && p.alive() && handle_bound(&mut p);
    verdict(b"S5", ok);

    verdict(b"S6", s6(&mut p));
    verdict(b"S13", s13(&mut p));

    end_peer(ph, &p);
    exit(0)
}
