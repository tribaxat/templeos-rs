//! AD12 session supervisor (#50), image 0 of `test_ad12_shell.py`'s `/Modern/Run.TXT`, with the
//! arguments `<size> <crc>` of image 1 (`notes.rs`). It installs image 1 as the applications
//! `Notes`, `Pad` and `Gone` (an install already there is kept), checks that the clipboard
//! refuses a process without a focused window (`shell.clipboard_guard`), reports `ready ad12`
//! and then serves the panel's launcher for good (the first queued launch is also asked for
//! into a kernel-half buffer: `shell.take_fault`): it starts each name the launcher queues
//! (`shell_take`) with `app_spawn`, logs `launched <name>`, and posts a failure notification
//! (`shell_notice`). Before it starts `Gone` it removes it, the race of an entry removed after
//! it was chosen, so that launch fails with `E_NOENT`; once that failure is shown it logs the
//! screen's hash until the runner captures the Alerts list. A started application's handles are closed at once:
//! it runs on by itself.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::vec::Vec;
use tos::*;

const NOTES: u64 = 1;
/// An address in the kernel half, which no call may write for a process.
const KERNEL_HALF: u64 = 0xFFFF_8000_0000_1000;

/// Writes the project `name` with a manifest of image 1 and installs it.
fn install(name: &[u8], size: &[u8], crc: &[u8]) -> bool {
    let r = project_create(name);
    if r != 0 && r != E_EXIST {
        return false;
    }
    let m = [b"name=", name, b"\nabi=1\nversion=1\nsize=", size, b"\ncrc=", crc, b"\n"].concat();
    let path = [name, b"/App.TXT"].concat();
    let Ok(h) = open(&path, OPEN_WRITE) else {
        return false;
    };
    if write(h, &m) != m.len() as i64 || close(h) != 0 {
        return false;
    }
    matches!(app_install(name, NOTES), 0 | E_EXIST)
}

fn verdict(name: &[u8], ok: bool) {
    let v: &[u8] = if ok { b" pass" } else { b" fail" };
    debug(&[b"test ", name, v].concat());
}

fn error_name(e: i64) -> &'static [u8] {
    match e {
        E_NOENT => b"not installed",
        E_INVAL => b"damaged",
        E_LIMIT => b"no room",
        _ => b"error",
    }
}

fn main() -> u32 {
    let mut a = args();
    let (Some(size), Some(crc)) = (a.next(), a.next()) else {
        return 1;
    };
    let ok = [&b"Notes"[..], b"Pad", b"Gone"]
        .iter()
        .all(|n| install(n, size, crc));
    verdict(b"shell.install", ok);
    // Call 34 has no arguments. Even inaccessible addresses in unused registers
    // must leave the fixed QEMU leap-day reading unchanged apart from elapsed time.
    let raw = sc(34, KERNEL_HALF, u64::MAX, KERNEL_HALF, u64::MAX);
    // Both boots start at noon UTC even when the panel shows March 1.
    verdict(b"shell.clock", (1_709_208_000..1_709_211_600).contains(&raw)
        && clock_time().is_some_and(|now| now.abs_diff(raw as u64) <= 1));
    let mut buf = [0u8; 8];
    verdict(
        b"shell.clipboard_guard",
        clip_get(&mut buf) == E_RIGHTS && clip_set(b"x") == E_RIGHTS,
    );
    // A stage name no earlier line holds (the test's NVMe serial included): before the first
    // event the runner counts plain text.
    debug(b"ready ad12");
    let mut name = [0u8; 64];
    let mut probed = false;
    loop {
        // Both block until a launch is queued, which lets the idle desk halt (#508). Then a
        // kernel-half buffer is refused and the launch stays queued.
        let k = if probed { 0 } else { sc(30, KERNEL_HALF, 64, 0, 0) };
        let n = shell_take(&mut name);
        if !probed {
            probed = true;
            verdict(b"shell.take_fault", k == E_FAULT && n > 0);
        }
        if n <= 0 {
            continue;
        }
        let name: Vec<u8> = name[..n as usize].to_vec();
        if name == b"Gone" {
            app_remove(&name);
            let ptr = b"x".as_ptr() as u64;
            verdict(
                b"shell.notify",
                sc(53, KERNEL_HALF, 1, ptr, 1) == E_FAULT
                    && sc(53, ptr, 1, KERNEL_HALF, 1) == E_FAULT
                    && sc(53, ptr, u64::MAX, ptr, 1) == E_INVAL
                    && sc(53, ptr, 1, ptr, u64::MAX) == E_INVAL
                    && notify(&[b'a'; 33], b"x") == E_INVAL
                    && notify(b"x", &[b'a'; 65]) == E_INVAL
                    && notify(b"", b"x") == E_INVAL
                    && notify(b"x", b"\n") == E_INVAL
                    && notify(b"Notes", b"Saved meeting notes") == 0
                    && notify(b"Again", b"Too soon") == E_LIMIT,
            );
            let mut child = [0; 4];
            verdict(
                b"shell.fault",
                spawn(2, 0, &mut child) == 0 && wait(child[0]) == -114,
            );
            for h in &child[..3] {
                close(*h);
            }
        }
        let mut out = [0u64; 4];
        let r = app_spawn(&name, 0, &mut out);
        if r == 0 {
            for h in &out[..3] {
                close(*h);
            }
            debug(&[b"launched ", &name[..]].concat());
        } else {
            let text = [b"launch ", &name[..], b" failed: ", error_name(r)].concat();
            shell_notice(&text);
            debug(&text);
            if name == b"Gone" {
                // The last step: the windows may still redraw for the focus the launcher
                // gave back, so the screen's hash is logged a few times; the last one stands.
                loop {
                    for _ in 0..50_000 {
                        yield_now();
                    }
                    debug(b"screen");
                }
            }
        }
    }
}
