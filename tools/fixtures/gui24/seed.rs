//! GUI24 seeding supervisor (#375), image 0 of `test_gui24_session.py`'s `/Modern/Run.TXT`, with
//! the arguments `<size> <crc>` of image 1 (`tools/fixtures/ad12/notes.rs`). It installs image 1
//! as `Notes`, writes the start-up list `Startup.TXT` (`Notes`, a comment, a blank line and
//! `Missing`, which is not installed), reports `test gui24.seed pass|fail` and exits 0. The
//! kernel must not start it again: only the fixed session supervisor is restarted (I106).
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

const STARTUP: &[u8] = b"Notes\n# a comment\n\nMissing\n";

fn seed(size: &[u8], crc: &[u8]) -> bool {
    let r = project_create(b"Notes");
    if r != 0 && r != E_EXIST {
        return false;
    }
    let m = [b"name=Notes\nabi=1\nversion=1\nsize=", size, b"\ncrc=", crc, b"\n"].concat();
    let Ok(h) = open(b"Notes/App.TXT", OPEN_WRITE) else {
        return false;
    };
    if write(h, &m) != m.len() as i64 || close(h) != 0 {
        return false;
    }
    if !matches!(app_install(b"Notes", 1), 0 | E_EXIST) {
        return false;
    }
    let Ok(h) = open(b"Startup.TXT", OPEN_WRITE) else {
        return false;
    };
    write(h, STARTUP) == STARTUP.len() as i64 && close(h) == 0
}

fn main() -> u32 {
    let mut a = args();
    let ok = match (a.next(), a.next()) {
        (Some(size), Some(crc)) => seed(size, crc),
        _ => false,
    };
    debug(if ok {
        b"test gui24.seed pass"
    } else {
        b"test gui24.seed fail"
    });
    0
}
