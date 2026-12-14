//! The GUI28 probe (#379), images 1 and 2 of `test_gui28_settings.py`'s `/Modern/Run.TXT`; its
//! last argument picks what it does:
//! - `confined` (installed as `probe` and launched confined to `ws`): waits for `granted`, then
//!   reads the time offset `90`, cannot write it although it holds the right, and cannot open
//!   the settings file through the file service; writes `confined ok` or `confined bad <n>` with
//!   the number of the first failed check;
//! - `bad`, the culprit: makes the calls of `sup.rs`'s `BEFORE`, waits for `granted`, makes
//!   those of `AFTER`, the last but one writing `90`, and writes each group's results as
//!   little-endian `i64`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../../klib/src/procs.rs"]
#[allow(dead_code)]
mod procs;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::vec::Vec;
use tos::*;

/// User space below the image that nothing maps.
const UNMAPPED: u64 = 0x0000_0090_0000_0000;
const KEY: &[u8] = b"utc_offset_minutes";

fn put(r: &[i64]) {
    let b: Vec<u8> = r.iter().flat_map(|v| v.to_le_bytes()).collect();
    stdout(&b);
}

fn granted() -> bool {
    let mut m = [0u8; CHUNK];
    stdin(&mut m) == 7 && &m[..7] == b"granted"
}

fn confined() -> u32 {
    if !granted() {
        stdout(b"confined bad grant");
        return 1;
    }
    let mut b = [0u8; SETTING_MAX];
    let n = settings_read(KEY, &mut b);
    let checks = [
        n == 2 && &b[..2] == b"90",
        settings_write(KEY, b"60") == E_RIGHTS,
        open(b"../Modern/Settings.TXT", OPEN_READ).is_err(),
        open(b"C:/Modern/Settings.TXT", OPEN_READ).is_err(),
        open(b"/Modern/Settings.TXT", OPEN_READ).is_err(),
    ];
    match checks.iter().position(|ok| !ok) {
        None => {
            stdout(b"confined ok");
            0
        }
        Some(i) => {
            stdout(format!("confined bad {i}").as_bytes());
            1
        }
    }
}

fn bad() -> u32 {
    let mut buf = [0u8; SETTING_MAX];
    let long = [b'a'; 33];
    let (p, cap) = (buf.as_mut_ptr() as u64, SETTING_MAX as u64);
    let start = block() as *const StartBlock as u64;
    let (k, kl) = (KEY.as_ptr() as u64, KEY.len() as u64);
    put(&[
        sc(56, UNMAPPED, kl, p, cap),
        sc(56, k, 0, p, cap),
        sc(56, long.as_ptr() as u64, 33, p, cap), // past KEY_MAX
        settings_read(b"no_such_key", &mut buf),
        sc(56, k, kl, p, 0),         // no room for `120`
        sc(56, k, kl, start, cap),   // the read-only start block
        sc(56, k, kl, UNMAPPED, cap),
        sc(56, k, kl, 0x1000, cap), // below user space
        settings_read(KEY, &mut buf),
        settings_write(KEY, b"90"), // not granted
        sc(57, UNMAPPED, 0, UNMAPPED, 0), // the right first, before any argument
        process_grant(block().handles[0], procs::GRANT_SETTINGS), // not the supervisor
    ]);
    if !granted() {
        return 1;
    }
    let big = [b'1'; 129];
    put(&[
        sc(57, UNMAPPED, kl, k, 2),
        sc(57, k, 0, k, 2),
        sc(57, long.as_ptr() as u64, 33, k, 2),
        sc(57, k, kl, UNMAPPED, 2),
        settings_write(KEY, &big), // past VALUE_MAX
        settings_write(b"theme", b"dark"),
        settings_write(KEY, b"841"),
        settings_write(KEY, b" 90"),
        settings_write(KEY, b"90"),
        (settings_read(KEY, &mut buf) == 2 && &buf[..2] == b"90") as i64,
    ]);
    0
}

fn main() -> u32 {
    match args().last().unwrap_or_default() {
        b"confined" => confined(),
        b"bad" => bad(),
        _ => 2,
    }
}
