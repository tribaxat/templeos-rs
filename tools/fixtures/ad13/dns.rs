//! The AD13 DNS fixture (#54, docs/AD13-IP-Stack.md): a protected application that resolves
//! each name in its arguments with `dns_resolve` (call 44) and logs one line per name,
//! `dns <name> ok <a.b.c.d> ...` or `dns <name> err <code>`; the script compares them.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::format;

fn main() -> u32 {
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
        let line = match r {
            Ok(ips) => {
                let mut s = format!("dns {name} ok");
                for [a, b, c, d] in ips {
                    s += &format!(" {a}.{b}.{c}.{d}");
                }
                s
            }
            Err(e) => format!("dns {name} err {e}"),
        };
        tos::debug(line.as_bytes());
    }
    0
}
