//! I119 network fixture (#65, X3) of `test_net_release.py`, one image in two roles.
//! - `seed <size> <crc> <port>`: image 0 of a debug boot's `/Modern/Run.TXT`. Installs image 1
//!   (this file again) as `Net`, writes the start-up list `Startup.TXT` (`Net`) and `Net.CFG`
//!   (the host's port), reports `test netrel.seed pass|fail` and exits 0.
//! - no arguments: started by the release session supervisor from the start-up list. Connects
//!   to the host at 10.0.2.2 on the port of `Net.CFG`, sends `netrel hello`, logs each reply line
//!   as `netrel reply <line>` until the host closes, then `netrel done <status>`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use tos::*;

fn seed(size: &[u8], crc: &[u8], port: &[u8]) -> bool {
    let r = project_create(b"Net");
    if r != 0 && r != E_EXIST {
        return false;
    }
    let m = [b"name=Net\nabi=1\nversion=1\nsize=", size, b"\ncrc=", crc, b"\n"].concat();
    let put = |name: &[u8], data: &[u8]| {
        open(name, OPEN_WRITE).is_ok_and(|h| write(h, data) == data.len() as i64 && close(h) == 0)
    };
    put(b"Net/App.TXT", &m)
        && matches!(app_install(b"Net", 1), 0 | E_EXIST)
        && put(b"Startup.TXT", b"Net\n")
        && put(b"Net.CFG", port)
}

/// One exchange with the host; 0, or the first error.
fn fetch() -> i64 {
    let Some(port) = read_file(b"Net.CFG", 16)
        .ok()
        .and_then(|p| core::str::from_utf8(&p).ok()?.trim().parse::<u16>().ok())
    else {
        return E_INVAL;
    };
    // Before the lease the call answers E_LIMIT: try again for up to 30 s.
    let end = clock_time().unwrap_or(0) + 30;
    let h = loop {
        match tcp_connect([10, 0, 2, 2], port) {
            Ok(h) => break h,
            Err(E_LIMIT) if clock_time().unwrap_or(u64::MAX) < end => {
                yield_now();
            }
            Err(e) => return e,
        }
    };
    if send(h[0], b"netrel hello\n") < 0 {
        return E_IO;
    }
    let mut got = alloc::vec::Vec::new();
    let mut m = [0; CHUNK];
    let r = loop {
        match recv(h[1], &mut m) {
            E_CLOSED => break 0,
            n if n < 0 => break n,
            n if got.len() + n as usize > 4096 => break E_LIMIT,
            n => got.extend_from_slice(&m[..n as usize]),
        }
    };
    close(h[0]);
    close(h[1]);
    for line in got.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
        debug(&[b"netrel reply ", line].concat());
    }
    r
}

fn main() -> u32 {
    let mut a = args();
    match (a.next(), a.next(), a.next(), a.next()) {
        (Some(b"seed"), Some(size), Some(crc), Some(port)) => {
            debug(if seed(size, crc, port) {
                b"test netrel.seed pass"
            } else {
                b"test netrel.seed fail"
            });
            0
        }
        (None, ..) => {
            let r = fetch();
            debug(format!("netrel done {r}").as_bytes());
            0
        }
        _ => {
            debug(b"netrel bad arguments");
            2
        }
    }
}
