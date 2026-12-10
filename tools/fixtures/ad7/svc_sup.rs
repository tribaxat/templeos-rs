//! AD7 services supervisor (#41), image 0 of `test_ad7_services.py`'s `/Modern/Run.TXT`: 1 is
//! the worker `svc_app.rs` (arguments `alpha beta`), 2 and 3 the crasher `svc_crash.rs` with
//! `panic` and `fault`. It reports `test <name> pass|fail` for:
//! - `services.streams`: the worker's standard output and error arrive apart, each in order,
//!   with its arguments, and its file checks passed (`files ok`);
//! - `services.exit`: `process_wait` gives the worker's status 7;
//! - `services.crash`: a second worker keeps answering while the crasher panics (status 101)
//!   and faults (-114), then ends with status 0, having found no `Crash.TXT`.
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
    for part in [b"test " as &[u8], name, if ok { b" pass" } else { b" fail" }] {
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

fn main() -> u32 {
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
    let streams = &out[..o] == b"args alpha beta\nfiles ok\n" && &err[..e] == b"warning on stderr\n";
    verdict(b"services.streams", started && streams);
    verdict(b"services.exit", code == 7);

    let mut a = [0u64; 4];
    let mut ok = spawn(WORKER, 0, &mut a) == 0 && send(a[1], b"serve") == 0 && alive(&a, b'1');
    ok &= crash(PANIC) == 101 && alive(&a, b'2');
    ok &= crash(FAULT) == -114 && alive(&a, b'3');
    close(a[1]);
    ok &= wait(a[0]) == 0;
    close_all(&[a[0], a[2]]);
    verdict(b"services.crash", ok);
    debug(b"counts after");
    0
}
