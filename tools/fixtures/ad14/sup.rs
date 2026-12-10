//! The supervisor of AD14's remote-build test (#57, docs/AD14-Remote-Build.md), in the user's
//! place. It makes the project `Remote` on drive C from `main.rs` and a copy of the SDK, then
//! runs image `i` of `/Modern/Run.TXT`, the adapter `rbuild` set up for its `i`th argument's
//! case, one after the other, reading each adapter's standard output to its end. It types
//! `cancel` once the `slow` case's job runs, and logs `sup <case> exit <status>`. After a failed
//! case it logs whether the project still lacks `App.ELF` and `App.TXT`. The image after the
//! cases is `rbuild check Remote <key>`: the supervisor runs it before any build (no stored
//! build: refused), after `good` with `App.ELF` changed by one byte (refused, nothing is
//! installed), and with the bytes restored; only then does it install the project's image
//! (`app_install` image 0) and run it.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::format;
use alloc::vec::Vec;
use tos::*;

const MAIN: &[u8] = include_bytes!("main.rs");
const SDK: &[u8] = include_bytes!("../../sdk/tos.rs");

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else { return false };
    let w = write(h, data);
    close(h) == 0 && w == data.len() as i64
}

fn get(name: &[u8]) -> Option<Vec<u8>> {
    let h = open(name, OPEN_READ).ok()?;
    let mut data = alloc::vec![0; FILE_MAX];
    let n = read(h, &mut data);
    close(h);
    data.truncate(usize::try_from(n).ok()?);
    Some(data)
}

/// Reads the child's standard output to its end, line by line, calling `line` on each.
fn lines(out: u64, mut line: impl FnMut(&[u8])) {
    let mut held = Vec::new();
    let mut m = [0; CHUNK];
    loop {
        let n = recv(out, &mut m);
        if n < 0 {
            break;
        }
        held.extend_from_slice(&m[..n as usize]);
        while let Some(i) = held.iter().position(|&b| b == b'\n') {
            line(&held[..i]);
            held.drain(..=i);
        }
    }
}

/// Runs image `index`, typing `cancel` when `cancel_on` is its line; its exit status.
fn run(index: u64, cancel_on: Option<&[u8]>) -> i64 {
    let mut h = [0; 4];
    if spawn(index, 0, &mut h) != 0 {
        debug(b"sup spawn failed");
        return -1;
    }
    let mut typed = false;
    lines(h[2], |l| {
        if !typed && Some(l) == cancel_on {
            typed = send(h[1], b"cancel\n") >= 0;
        }
    });
    let code = wait(h[0]);
    for x in &h[..3] {
        close(*x);
    }
    code
}

fn case(index: u64, name: &[u8], check: u64) {
    let cancel_on = (name == b"slow").then_some(&b"rbuild state running"[..]);
    let code = run(index, cancel_on);
    let case = core::str::from_utf8(name).unwrap_or("?");
    debug(format!("sup {case} exit {code}").as_bytes());
    if name != b"good" {
        let none = |n: &[u8]| open(n, OPEN_READ).map(close) == Err(E_NOENT);
        let staged = none(b"Remote/App.ELF") && none(b"Remote/App.TXT");
        debug(format!("sup {case} staged {}", if staged { "none" } else { "some" }).as_bytes());
        return;
    }
    // Installed bytes must be the verified bytes: a changed image is refused by the check.
    let Some(elf) = get(b"Remote/App.ELF") else {
        debug(b"sup good App.ELF unreadable");
        return;
    };
    let mut bad = elf.clone();
    if let Some(b) = bad.last_mut() {
        *b ^= 1;
    }
    let tampered = put(b"Remote/App.ELF", &bad);
    debug(format!("sup tampered check exit {}", if tampered { run(check, None) } else { -1 }).as_bytes());
    let restored = put(b"Remote/App.ELF", &elf);
    let code = if restored { run(check, None) } else { -1 };
    debug(format!("sup restored check exit {code}").as_bytes());
    if code != 0 {
        return;
    }
    debug(format!("sup install {}", app_install(b"Remote", 0)).as_bytes());
    let mut h = [0; 4];
    if app_spawn(b"Remote", 0, &mut h) != 0 {
        debug(b"sup run failed");
        return;
    }
    let mut said = Vec::new();
    lines(h[2], |l| said.extend_from_slice(l));
    let code = wait(h[0]);
    for x in &h[..3] {
        close(*x);
    }
    let said = core::str::from_utf8(&said).unwrap_or("?");
    debug(format!("sup run said {said:?} exit {code}").as_bytes());
}

fn main() -> u32 {
    let ok = project_create(b"Remote") == 0 && put(b"Remote/main.rs", MAIN) && put(b"Remote/tos.rs", SDK);
    debug(format!("sup project {}", if ok { "ready" } else { "failed" }).as_bytes());
    if !ok {
        return 1;
    }
    let cases: Vec<&[u8]> = args().collect();
    let check = cases.len() as u64 + 1;
    // A project no build has stored anything in is never installed.
    debug(format!("sup unbuilt check exit {}", run(check, None)).as_bytes());
    for (i, name) in cases.iter().enumerate() {
        case(i as u64 + 1, name, check);
    }
    0
}
