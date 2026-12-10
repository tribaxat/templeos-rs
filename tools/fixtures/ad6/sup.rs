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

const PEER: u64 = 1;
const CULPRIT: u64 = 2;
const END: u64 = 99;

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

struct Peer {
    to: u64,
    from: u64,
    hash: u64,
    n: u64,
}

impl Peer {
    /// A numbered challenge; true when P answers it with its sentinel unchanged.
    fn alive(&mut self) -> bool {
        self.n += 1;
        let mut m = [0u64; 4];
        send(self.to, &[1, self.n, 0, 0]) == 0
            && recv(self.from, &mut m) == 32
            && m[0] == self.n + 1
            && m[1] == self.hash
    }
}

/// A fresh culprit given `cmd`: its process handle, send and receive handles.
fn culprit(cmd: [u64; 4]) -> Option<[u64; 3]> {
    let mut h = [0u64; 3];
    (spawn(CULPRIT, &mut h) == 0 && send(h[1], &cmd) == 0).then_some(h)
}

fn close3(h: [u64; 3]) {
    for x in h {
        close(x);
    }
}

/// Runs `cmd` in a culprit that must exit 0, and collects its results.
fn results(cmd: [u64; 4], out: &mut [i64; 24]) -> usize {
    let Some(h) = culprit(cmd) else { return 0 };
    let mut n = 0;
    let mut m = [0u64; 4];
    while recv(h[2], &mut m) == 32 && m[0] != END && n < out.len() {
        out[n] = m[1] as i64;
        n += 1;
    }
    let code = wait(h[0]);
    close3(h);
    if code != 0 {
        write_hex(b"culprit record ", code as u64);
        return 0;
    }
    n
}

fn same(name: &[u8], got: &[i64], want: &[i64]) -> bool {
    let ok = got == want;
    if !ok {
        write(name);
        for &v in got {
            write_hex(b"  got ", v as u64);
        }
    }
    ok
}

fn verdict(name: &[u8], ok: bool) {
    let mut buf = [0u8; 32];
    let mut n = 0;
    for part in [
        b"test " as &[u8],
        name,
        if ok { b" pass" } else { b" fail" },
    ] {
        buf[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    write(&buf[..n]);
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
    for (kind, vector) in [(0, 6), (1, 0), (2, 13), (3, 13), (4, 13), (5, 14), (6, 14), (7, 1)] {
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
    let header = block.version == 1 && block.size >= 48 && block.syscall_version == 1;
    let mut ph = [0u64; 3];
    let mut m = [0u64; 4];
    if !header || spawn(PEER, &mut ph) != 0 || recv(ph[2], &mut m) != 32 {
        write(b"supervisor: no peer");
        exit(1);
    }
    let sentinel = m[0];
    let mut p = Peer {
        to: ph[1],
        from: ph[2],
        hash: m[1],
        n: 0,
    };

    let ok = s2(&mut p, sentinel);
    verdict(b"S2", ok);

    let mut r = [0i64; 24];
    let n = results([2, 0, 0, 0], &mut r);
    let ok = same(
        b"S3",
        &r[..n],
        &[E_NOSYS, E_NOSYS, E_NOSYS, E_NOSYS, E_NOSYS, E_RIGHTS],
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

    send(p.to, &[0, 0, 0, 0]);
    let peer_end = wait(ph[0]);
    verdict(b"peer", peer_end == 0);
    exit(0)
}
