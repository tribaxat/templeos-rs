//! The GUI26 probe (#377), images 1 to 4 of `test_gui26_procs.py`'s `/Modern/Run.TXT`; its last
//! argument picks what it does:
//! - `confined` (installed as `probe` and launched confined to `ws`): waits for `granted`, then
//!   sees only itself in the list, without `MAY_END`, and the totals and `process_end` are
//!   refused although it holds the end right; writes `confined ok` or
//!   `confined bad <n>` with the number of the first failed check;
//! - `bad`, the culprit: reads the spinner's pid from standard input, makes the refused calls of
//!   `sup.rs`'s `BEFORE`, waits for `granted`, makes those of `AFTER`, the last two ending the
//!   spinner, writes each group's results as little-endian `i64`, then faults;
//! - `spin`: spins until ended;
//! - `view`: draws the list and the totals in a window with the 8x8 font, writes `drawn` and
//!   stays, reading its window's events.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../../klib/src/font.rs"]
mod font;
#[path = "../../../klib/src/procs.rs"]
#[allow(dead_code)]
mod procs;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use procs::{HEAD, LIST_BYTES, TOTALS};
use tos::*;

/// User space below the image that nothing maps.
const UNMAPPED: u64 = 0x0000_0090_0000_0000;

fn put(r: &[i64]) {
    let b: Vec<u8> = r.iter().flat_map(|v| v.to_le_bytes()).collect();
    stdout(&b);
}

fn confined() -> u32 {
    // The supervisor grants the end right first; the checks hold with it.
    let mut m = [0u8; CHUNK];
    if stdin(&mut m) != 7 || &m[..7] != b"granted" {
        stdout(b"confined bad grant");
        return 1;
    }
    let me = block().pid;
    let mut buf = [0u8; LIST_BYTES];
    let n = process_list(&mut buf);
    let l = procs::parse_list(&buf);
    let mut tb = [0u8; TOTALS];
    let checks = [
        n == 1,
        l.as_ref().is_some_and(|l| {
            l.1 == 1
                && l.0[0].pid == me
                && l.0[0].parent == 1
                && l.0[0].flags == procs::CONFINED
                && l.0[0].name() == b"probe"
        }),
        system_totals(&mut tb) == E_RIGHTS,
        process_end(1) == E_RIGHTS,
        process_end(me as u64 + 1) == E_RIGHTS,
        process_end(me.into()) == E_RIGHTS,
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
    let mut m = [0u8; CHUNK];
    let n = stdin(&mut m).max(0) as usize;
    let spin = m[..n]
        .iter()
        .fold(0u64, |v, &c| v.wrapping_mul(10).wrapping_add(u64::from(c.wrapping_sub(b'0'))));
    let mut buf = [0u8; LIST_BYTES];
    let (p, start) = (buf.as_mut_ptr() as u64, block() as *const StartBlock as u64);
    let cap = LIST_BYTES as u64;
    put(&[
        sc(43, UNMAPPED, cap, 0, 0),
        sc(43, 0x1000, cap, 0, 0),              // below user space
        sc(43, start, 4096, 0, 0),              // the read-only start block
        sc(43, p, 0, 0, 0),                     // no room for the header
        sc(43, p, HEAD as u64 - 1, 0, 0),
        sc(43, u64::MAX - 8, cap, 0, 0),        // the end overflows
        (sc(43, p, u64::MAX, 0, 0) > 0) as i64, // a huge cap writes only the records there are
        sc(45, UNMAPPED, TOTALS as u64, 0, 0),
        sc(45, p, TOTALS as u64 - 1, 0, 0),
        sc(45, start, TOTALS as u64, 0, 0),
        sc(45, 0x1000, TOTALS as u64, 0, 0),
        process_end(spin),                         // not granted
        process_grant(block().handles[0], procs::GRANT_END), // not the supervisor
        process_end(1),
    ]);
    if stdin(&mut m) != 7 || &m[..7] != b"granted" {
        return 1;
    }
    put(&[
        process_end(1), // the supervisor
        process_end(block().pid.into()),
        process_end(999),
        process_end(1 << 32),
        process_end(u64::MAX),
        process_end(0),
        process_end(spin),
        process_end(spin), // ended already
    ]);
    // SAFETY: none; the page fault is the test.
    unsafe { (8 as *mut u8).write_volatile(1) };
    5
}

/// A window of text lines in white on dark blue, 8x8 glyphs with 2 pixels between lines, from
/// (4, 4); its handle.
fn draw(lines: &[String]) -> Option<u64> {
    let cols = lines.iter().map(String::len).max().unwrap_or(0);
    let (w, rows) = (cols * 8 + 8, lines.len() * 10 + 6);
    let mut px = alloc::vec![0x1C_2A48u32; w * rows];
    for (y, line) in lines.iter().enumerate() {
        for (x, c) in line.bytes().enumerate() {
            let g = font::FONT[c as usize];
            for r in 0..8 {
                for b in 0..8 {
                    if g >> (8 * r + b) & 1 != 0 {
                        px[(4 + y * 10 + r) * w + 4 + x * 8 + b] = 0xE8_EAEE;
                    }
                }
            }
        }
    }
    let win = window_create(w as u64, rows as u64).ok()?;
    window_title(win, b"Processes");
    (window_draw(win, 0, 0, w as u32, &px) == 0).then_some(win)
}

fn view() -> u32 {
    let mut buf = [0u8; LIST_BYTES];
    process_list(&mut buf);
    let mut tb = [0u8; TOTALS];
    system_totals(&mut tb);
    let (Some((list, _)), Some(t)) = (procs::parse_list(&buf), procs::Totals::parse(&tb)) else {
        return 1;
    };
    let mut lines = alloc::vec![String::from(
        "  PID PARENT STATE     CPU MS  FRAMES HANDLES WINDOWS NAME"
    )];
    for e in &list {
        let state = ["runnable", "blocked", "ended"].get(e.state as usize).unwrap_or(&"?");
        lines.push(format!(
            "{:5} {:6} {:8} {:7} {:7} {:7} {:7} {}",
            e.pid,
            e.parent,
            state,
            e.cpu_ms,
            e.frames,
            e.handles,
            e.windows,
            core::str::from_utf8(e.name()).unwrap_or("?")
        ));
    }
    let mib = |b: u64| b >> 20;
    lines.extend([
        String::new(),
        format!("Up {} ms, processes ran {} ms, {} processes", t.uptime_ms, t.busy_ms, t.procs),
        format!("Free frames {} ({} MiB)", t.free_frames, t.free_frames >> 8),
        format!("Drive C {} MiB free of {} MiB", mib(t.drive_free), mib(t.drive_size)),
        match t.flags & procs::NET {
            0 => String::from("Network: no device"),
            _ => format!("Network: {} frames in, {} out", t.net_rx, t.net_tx),
        },
    ]);
    // The window is made after the list, so the list holds no window of its own.
    let Some(win) = draw(&lines) else {
        return 2;
    };
    stdout(b"drawn");
    // Echo the host's two dump acknowledgements without changing the window.
    loop {
        wait_any(&[win]);
        while let Ok(Some(event)) = window_event(win) {
            if let [EV_KEY, code, _, _] = event
                && (code == u32::from(b'a') || code == u32::from(b'b'))
            {
                stdout(&[code as u8]);
            }
        }
    }
}

/// The `launch` request of the installed probe with the argument `arg`, from `/` (AD9).
fn probe_req(arg: &[u8]) -> Vec<u8> {
    [&2u32.to_le_bytes(), b"probe\0" as &[u8], arg, b"\0/\0"].concat()
}

/// GUI4: launches the probe with `next` and waits for it; with a window first for `tree`, which
/// it never reads, and `ready` once `next` runs. `tree` launches `mid`, which launches `leaf`,
/// which spins, so the grandchild is the process that ran last when the user's force close of
/// tree's window is taken.
fn chain(next: &[u8], window: bool) -> u32 {
    let win = window.then(|| window_create(64, 32));
    if win.as_ref().is_some_and(Result::is_err) {
        return 1;
    }
    let mut h = [0u64; 4];
    if launch(&probe_req(next), 0, &mut h) != 0 {
        return 2;
    }
    if window {
        stdout(b"ready");
    }
    wait(h[0]);
    0
}

fn main() -> u32 {
    match args().last().unwrap_or_default() {
        b"tree" => chain(b"mid", true),
        b"mid" => chain(b"leaf", false),
        b"leaf" => loop {
            core::hint::spin_loop();
        },
        b"confined" => confined(),
        b"bad" => bad(),
        b"spin" => loop {
            core::hint::spin_loop();
        },
        b"view" => view(),
        _ => 9,
    }
}
