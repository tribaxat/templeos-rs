//! AD7 services supervisor (#41), image 0 of `test_ad7_services.py`'s `/Modern/Run.TXT`: 1 is
//! the worker `svc_app.rs` (arguments `alpha beta`), 2 and 3 the crasher `svc_crash.rs` with
//! `panic` and `fault`. It reports `test <name> pass|fail` for:
//! - `services.streams`: the worker's standard output and error arrive apart, each in order,
//!   with its arguments, and its file checks passed (`files ok`);
//! - `services.exit`: `process_wait` gives the worker's status 7;
//! - `services.crash`: a second worker keeps answering while the crasher panics (status 101)
//!   and faults (-114), then ends with status 0, having found no `Crash.TXT`;
//! - `services.handles`: the handle-table bounds of `file_open` and `SPAWN_STDERR`;
//! - `services.poll`: `handle_wait` with `WAIT_POLL` returns the handle count while the serving
//!   worker is silent and the index of its output once it answers, without blocking; a third
//!   argument of 2, right after the ping and before anything has waited, still blocks until the
//!   answer (a kernel that polled for it would return 2); a count of 0 is still `E_INVAL` (I73);
//! - `services.large`: 16 read handles on `Big.TXT`, over `FILE_MAX`, each read at an offset,
//!   with the kernel's counts logged while they are open (X1).
//!
//! With an argument (`nodrive`, `fault`) it runs only `services.broken`: the worker's checks of
//! a missing or failed drive C (#235).
//!
//! The kernel's counts before and after these are logged for the test to compare.
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

const WORKER: u64 = 1;
const PANIC: u64 = 2;
const FAULT: u64 = 3;

/// Everything stream `h` carries until its end, into `buf`; the length.
fn drain(h: u64, buf: &mut [u8]) -> usize {
    let mut n = 0;
    let mut m = [0u8; CHUNK];
    loop {
        let r = recv(h, &mut m);
        if r < 0 {
            return n;
        }
        let r = (r as usize).min(buf.len() - n);
        buf[n..n + r].copy_from_slice(&m[..r]);
        n += r;
    }
}

fn verdict(name: &[u8], ok: bool) {
    let mut buf = [0u8; 48];
    let mut n = 0;
    for part in [
        b"test " as &[u8],
        name,
        if ok { b" pass" } else { b" fail" },
    ] {
        buf[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    debug(&buf[..n]);
}

fn close_all(h: &[u64]) {
    for &x in h {
        close(x);
    }
}

/// The worker answers `ping <i>` with `pong <i>`.
fn alive(h: &[u64; 4], i: u8) -> bool {
    let mut m = [0u8; 16];
    send(h[1], &[b'p', b'i', b'n', b'g', b' ', i]) == 0
        && recv(h[2], &mut m) == 6
        && m[..6] == [b'p', b'o', b'n', b'g', b' ', i]
}

/// `services.poll` on the serving worker `h`.
fn poll(h: &[u64; 4]) -> bool {
    let hs = [h[2], h[0]];
    let idle = wait_poll(&hs) == 2;
    let sent = send(h[1], b"ping 9") == 0;
    // Not a poll: an unassigned flag value (4; 2 is `WAIT_TIMEOUT` since GUI27) waits for the
    // answer, which has not come yet.
    let other = sc(24, hs.as_ptr() as u64, 2, 4, 0) == 0;
    let polled = wait_poll(&hs) == 0;
    let ready = wait_any(&hs) == 0;
    let mut m = [0u8; 16];
    let got = recv(h[2], &mut m) == 6 && m[..6] == *b"pong 9";
    let bad = sc(24, hs.as_ptr() as u64, 0, 1, 0) == E_INVAL;
    idle && sent && ready && polled && other && got && bad && wait_poll(&hs) == 2
}

/// Runs a crasher and returns its terminal record code.
fn crash(index: u64) -> i64 {
    let mut c = [0u64; 4];
    if spawn(index, SPAWN_STDERR, &mut c) != 0 {
        return 0;
    }
    let code = wait(c[0]);
    close_all(&c);
    code
}

/// `services.handles`: with 16 channels (32 handles), a file and seven spawns with standard
/// error (28) the table of 64 has three slots free, so `SPAWN_STDERR` is `E_LIMIT` and a
/// plain spawn still succeeds; then the table is full and `file_open` is `E_LIMIT` with 15 of
/// the kernel's 16 files free. Everything is closed and every child waited for (status 3:
/// its input ends unread).
fn handles() -> bool {
    let mut held = [0u64; 64];
    let mut n = 0;
    let mut ok = true;
    for _ in 0..16 {
        let mut c = [0u64; 2];
        ok &= sc(4, c.as_mut_ptr() as u64, 0, 0, 0) == 0;
        held[n..n + 2].copy_from_slice(&c);
        n += 2;
    }
    match open(b"Svc.TXT", OPEN_READ) {
        Ok(f) => (held[n], n) = (f, n + 1),
        Err(_) => ok = false,
    }
    let mut kids = [[0u64; 4]; 8];
    for k in &mut kids[..7] {
        ok &= spawn(WORKER, SPAWN_STDERR, k) == 0;
    }
    let mut spare = [0u64; 4];
    ok &= spawn(WORKER, SPAWN_STDERR, &mut spare) == E_LIMIT;
    ok &= spawn(WORKER, 0, &mut kids[7]) == 0;
    ok &= open(b"Svc.TXT", OPEN_READ) == Err(E_LIMIT);
    for k in &kids {
        close(k[1]);
        ok &= wait(k[0]) == 3;
        close_all(&[k[0], k[2]]);
        if k[3] != 0 {
            close(k[3]);
        }
    }
    close_all(&held[..n]);
    ok
}

/// `services.large` (X1): the kernel's 16 files all open on `Big.TXT`, which is over
/// `FILE_MAX`; each reads `m` at offset `FILE_MAX`. `counts open` and `counts large` let the
/// test see that the heap holds no whole file meanwhile.
fn large() -> bool {
    debug(b"counts open");
    let mut held = [0u64; 16];
    let mut n = 0;
    for slot in &mut held {
        if let Ok(h) = open(b"Big.TXT", OPEN_READ) {
            (*slot, n) = (h, n + 1);
        }
    }
    let mut ok = n == 16;
    for &h in &held[..n] {
        let mut one = [0u8; 1];
        ok &= read_at(h, FILE_MAX as u64, &mut one) == 1 && one[0] == b'm';
    }
    debug(b"counts large");
    close_all(&held[..n]);
    ok
}

/// `services.broken` (`nodrive`, `fault`): the worker's failed-disk checks exit 0.
fn broken(mode: &[u8]) -> u32 {
    let mut h = [0u64; 4];
    let ok = spawn(WORKER, 0, &mut h) == 0 && send(h[1], mode) == 0;
    close(h[1]);
    let code = wait(h[0]);
    close_all(&[h[0], h[2]]);
    // The worker's step, for the log: `worker <two digits>`, 99 for anything else.
    let c = if (0..99).contains(&code) {
        code as u8
    } else {
        99
    };
    debug(&[
        b'w',
        b'o',
        b'r',
        b'k',
        b'e',
        b'r',
        b' ',
        b'0' + c / 10,
        b'0' + c % 10,
    ]);
    verdict(b"services.broken", ok && code == 0);
    0
}

fn main() -> u32 {
    if let Some(mode) = args().next() {
        return broken(mode);
    }
    debug(b"counts before");
    let mut h = [0u64; 4];
    let mut out = [0u8; 256];
    let mut err = [0u8; 256];
    let started = spawn(WORKER, SPAWN_STDERR, &mut h) == 0 && send(h[1], b"run") == 0;
    close(h[1]); // the end of its standard input
    let (o, e) = (drain(h[2], &mut out), drain(h[3], &mut err));
    let code = wait(h[0]);
    close_all(&[h[0], h[2], h[3]]);
    debug(&out[..o]);
    let streams =
        &out[..o] == b"args alpha beta\nfiles ok\n" && &err[..e] == b"warning on stderr\n";
    verdict(b"services.streams", started && streams);
    verdict(b"services.exit", code == 7);

    let mut a = [0u64; 4];
    let mut ok = spawn(WORKER, 0, &mut a) == 0 && send(a[1], b"serve") == 0 && alive(&a, b'1');
    let polled = ok && poll(&a);
    ok &= crash(PANIC) == 101 && alive(&a, b'2');
    ok &= crash(FAULT) == -114 && alive(&a, b'3');
    close(a[1]);
    ok &= wait(a[0]) == 0;
    close_all(&[a[0], a[2]]);
    verdict(b"services.crash", ok);
    verdict(b"services.handles", handles());
    verdict(b"services.poll", polled);
    verdict(b"services.large", large());
    debug(b"counts after");
    0
}
