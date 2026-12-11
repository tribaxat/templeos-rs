//! The AD13 DNS fixture (#54, docs/AD13-IP-Stack.md), images 0 and 1 of
//! `test_ad13_dns.py`'s `/Modern/Run.TXT`. Image 0 resolves each name in its arguments with
//! `dns_resolve` (call 44) and logs `dns <name> ok <a.b.c.d> ...` or `dns <name> err <code>`.
//! Then, as a culprit, it passes bad arguments and logs `dns bad <row> <code>`; and it spawns
//! image 1 (`hold`), which owns a query that is never answered, checks that its own call is
//! refused meanwhile, cancels it and resolves again: `dns contend <busy> <after>`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::format;
use alloc::string::String;

/// User space below the image that nothing maps.
const UNMAPPED: u64 = 0x0000_0090_0000_0000;
const KERNEL_HALF: u64 = 0xFFFF_8000_0000_1000;
/// A read-only page of the image (non-zero, so it is not placed in .bss).
static RO: [u8; 32] = [1; 32];

fn show(r: Result<alloc::vec::Vec<[u8; 4]>, i64>) -> String {
    match r {
        Ok(ips) => {
            let mut s = String::from("ok");
            for [a, b, c, d] in ips {
                s += &format!(" {a}.{b}.{c}.{d}");
            }
            s
        }
        Err(e) => format!("err {e}"),
    }
}

fn raw(name: u64, len: u64, out: u64) -> i64 {
    tos::sc(44, name, len, out, 0)
}

/// Every refused argument, then a name in a read-only page, which is allowed.
fn culprit() {
    let mut out = [0u8; 32];
    let o = out.as_mut_ptr() as u64;
    let name = b"good.test";
    let (p, n) = (name.as_ptr() as u64, name.len() as u64);
    let long = [b'a'; 255];
    for (row, got) in [
        ("name-unmapped", raw(UNMAPPED, n, o)),
        ("name-kernel", raw(KERNEL_HALF, n, o)),
        ("out-unmapped", raw(p, n, UNMAPPED)),
        ("out-kernel", raw(p, n, KERNEL_HALF)),
        ("out-readonly", raw(p, n, RO.as_ptr() as u64)),
        ("name-empty", raw(p, 0, o)),
        ("name-long", raw(long.as_ptr() as u64, 255, o)),
        ("name-huge", raw(p, u64::MAX, o)),
        ("name-readonly", raw(p, n, o)),
    ] {
        tos::debug(format!("dns bad {row} {got}").as_bytes());
    }
}

/// A second process owns the one query; ours is refused until that process is cancelled.
fn contend() {
    let mut h = [0u64; 4];
    let r = tos::spawn(1, 0, &mut h);
    if r < 0 {
        tos::debug(format!("dns contend spawn {r}").as_bytes());
        return;
    }
    // `go` is sent just before the child's call, which then waits in the kernel.
    let mut m = [0u8; 8];
    let got = tos::recv(h[2], &mut m);
    for _ in 0..4 {
        tos::yield_now();
    }
    let busy = show(tos::dns_resolve(b"good.test"));
    tos::cancel(h[0]);
    tos::wait(h[0]);
    let after = show(tos::dns_resolve(b"good.test"));
    tos::debug(format!("dns contend go={got} busy {busy} after {after}").as_bytes());
    for x in &h[..3] {
        tos::close(*x);
    }
}

fn main() -> u32 {
    if tos::args().next() == Some(&b"hold"[..]) {
        tos::stdout(b"go");
        let r = show(tos::dns_resolve(b"hold.test"));
        tos::debug(format!("dns hold returned {r}").as_bytes());
        return 1;
    }
    for name in tos::args() {
        // Before the lease the call answers E_LIMIT: try again for up to 20 s.
        let end = tos::clock_time().unwrap_or(0) + 20;
        let r = loop {
            match tos::dns_resolve(name) {
                Err(tos::E_LIMIT) if tos::clock_time().unwrap_or(u64::MAX) < end => {
                    tos::yield_now();
                }
                r => break r,
            }
        };
        let name = core::str::from_utf8(name).unwrap_or("?");
        tos::debug(format!("dns {name} {}", show(r)).as_bytes());
    }
    culprit();
    contend();
    0
}
