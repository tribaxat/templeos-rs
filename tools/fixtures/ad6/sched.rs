//! AD6 supervisor for scenarios S7 to S10 (#39): preemption, cancellation and channel limits.
//! It starts the peer P (image 1) once and a fresh culprit C (image 2) per case, judges each case
//! by the kernel's terminal records (`process_wait`), the call results and P's answers, and
//! writes `test <name> pass|fail`. It writes the largest challenge round trip of S7 in time stamp
//! counter steps and asks the kernel for its counts after S10's first and last cycle; the test
//! script converts and compares them.
#![no_std]
#![no_main]

#[path = "common.rs"]
mod common;
use common::*;

const CANCELLED: i64 = -200;

/// S7: C spins with no system call; P answers 20 challenges meanwhile, which needs the timer to
/// take the CPU from C. Then C is cancelled: one record, -200, kept by a second cancel.
fn s7(p: &mut Peer) -> bool {
    let Some(h) = culprit([9, 0, 0, 0]) else {
        return false;
    };
    let mut m = [0u64; 4];
    let mut ok = recv(h[2], &mut m) == 32 && m[0] == 1;
    let mut max = 0;
    for _ in 0..20 {
        let t = tsc();
        ok &= p.alive();
        max = max.max(tsc().wrapping_sub(t));
    }
    write_hex(b"S7 peer max tsc ", max);
    ok &= cancel(h[0]) == 0;
    ok &= wait(h[0]) == CANCELLED && wait(h[0]) == CANCELLED;
    ok &= cancel(h[0]) == 0 && wait(h[0]) == CANCELLED;
    ok &= recv(h[2], &mut m) == E_CLOSED && send(h[1], &m) == E_CLOSED;
    close3(h);
    ok && p.alive()
}

/// S8: cancel races an exit, a fault, a blocked receive and a blocked send, 100 times each.
/// The cancel comes after 0 to 3 yields, so C has not run yet or has run until it ended or
/// blocked. Each C has one record, the natural one or -200; the other ends of its channels see
/// `E_CLOSED` once what it queued is drained.
fn s8(p: &mut Peer) -> bool {
    let mut ok = true;
    let cases: [(&[u8], [u64; 4], i64); 4] = [
        (b"S8 exit cancelled ", [0, 7, 0, 0], 7),
        (b"S8 fault cancelled ", [5, 0, 0, 0], -106),
        (b"S8 recv cancelled ", [6, 0, 0, 0], CANCELLED),
        (b"S8 send cancelled ", [8, 0, 0, 0], CANCELLED),
    ];
    for (name, cmd, natural) in cases {
        let mut cancelled = 0;
        for i in 0..100 {
            let Some(h) = culprit(cmd) else {
                return false;
            };
            for _ in 0..i % 4 {
                yield_now();
            }
            ok &= cancel(h[0]) == 0;
            let code = wait(h[0]);
            ok &= wait(h[0]) == code && (code == natural || code == CANCELLED);
            cancelled += (code == CANCELLED) as u64;
            let mut m = [0u64; 4];
            let mut queued = 0;
            let last = loop {
                let r = recv(h[2], &mut m);
                if r != 32 || queued > 16 {
                    break r;
                }
                queued += 1;
            };
            ok &= last == E_CLOSED && queued <= 16 && send(h[1], &m) == E_CLOSED;
            close3(h);
        }
        write_hex(name, cancelled);
        ok &= p.alive();
    }
    ok
}

/// S9: the channel cases C runs on its own channels, then a sender blocked on a full queue and a
/// receiver blocked on an empty one, each woken with `E_CLOSED` when the supervisor closes the
/// other end.
fn s9(p: &mut Peer) -> bool {
    let mut r = [0i64; 24];
    let n = results([7, 0, 0, 0], &mut r);
    let want = [
        0, E_LIMIT, 0, 4096, 1, E_LIMIT, 32, 1, E_CLOSED, 0, 1, E_CLOSED, 14, E_LIMIT,
    ];
    let mut ok = same(b"S9", &r[..n], &want);
    // C fills the queue (16) and blocks; one receive lets it queue one more and block again;
    // closing the receive end then fails its 18th send.
    let Some(h) = culprit([8, 0, 0, 0]) else {
        return false;
    };
    for _ in 0..3 {
        yield_now();
    }
    let mut m = [0u64; 4];
    ok &= recv(h[2], &mut m) == 32 && m[0] == 0;
    for _ in 0..3 {
        yield_now();
    }
    ok &= close(h[2]) == 0;
    let code = wait(h[0]);
    if code != 17 | (-E_CLOSED) << 16 {
        write_hex(b"S9 sender record ", code as u64);
        ok = false;
    }
    close(h[0]);
    close(h[1]);
    // C blocks receiving; closing the send end wakes it with E_CLOSED, its exit status.
    let Some(h) = culprit([6, 0, 0, 0]) else {
        return false;
    };
    for _ in 0..3 {
        yield_now();
    }
    ok &= close(h[1]) == 0 && wait(h[0]) == -E_CLOSED;
    close(h[0]);
    close(h[2]);
    ok && p.alive()
}

/// Cycles S10 runs before it measures: each cycle adds two records (start, and fault or cancel)
/// to the kernel's system log ring (`klib::syslog::KEEP`, 256), so after 128 the ring holds only
/// S10's records and its heap bytes stop changing (#507). Before that, every S10 record that
/// replaces a shorter one of S7 to S9 grows the heap, a bounded growth that is not a leak.
/// shortcut: records hold the pid in decimal, so a pid gaining a digit (10,000) during the 100
/// cycles would grow the heap again; S10 runs at pids near 1,700 to 1,850.
const WARM: usize = 128;

/// S10: 100 cycles of load, then a page fault or a cancellation of a spinning C, then the end,
/// after `WARM` such cycles; the kernel logs its counts after the first and the last of the 100.
fn s10(p: &mut Peer) -> bool {
    let mut ok = true;
    for i in 0..WARM + 100 {
        let spin = i % 2 == 1;
        let Some(h) = culprit(if spin { [9, 0, 0, 0] } else { [5, 5, 0, 0] }) else {
            return false;
        };
        if spin {
            let mut m = [0u64; 4];
            ok &= recv(h[2], &mut m) == 32 && cancel(h[0]) == 0;
        }
        ok &= wait(h[0]) == if spin { CANCELLED } else { -114 };
        close3(h);
        match i {
            WARM => write(b"counts S10.1"),
            i if i == WARM + 99 => write(b"counts S10.100"),
            _ => 0,
        };
        if i % 10 == 9 {
            ok &= p.alive();
        }
    }
    ok
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let Some((ph, _, mut p)) = start_peer(block) else {
        write(b"supervisor: no peer");
        exit(1);
    };
    verdict(b"S7", s7(&mut p));
    verdict(b"S8", s8(&mut p));
    verdict(b"S9", s9(&mut p));
    verdict(b"S10", s10(&mut p));
    // The kernel sends itself vector 0x40, which lands while this process runs in ring 3; it
    // must be counted and leave this process running.
    write(b"stray");
    verdict(b"stray", p.alive());
    // A 30 ms call uses up this process's 10 ms slice; the kernel counts it at the return.
    // `busy` logs the count before it, so `busy 0` shows the count after `busy 30` (#513).
    write(b"busy 30");
    write(b"busy 0");
    end_peer(ph, &p);
    write(b"cpu yield");
    exit(0)
}
