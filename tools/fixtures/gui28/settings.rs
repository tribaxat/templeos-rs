//! GUI28 installed-disk scenario. The same image runs as supervisor, writer and confined reader.
#![no_std]
#![no_main]
extern crate alloc;
#[allow(dead_code)]
#[path = "../session.rs"]
mod session;
#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

const ZERO: &[u8] = b"utc_offset_minutes=0\n";
const EAST: &[u8] = b"utc_offset_minutes=780\n";
const BAD: u64 = 0x0000_0090_0000_0000;
const INPUT_DEFAULTS: [&[u8]; 3] = [
    b"key_repeat_delay_ms=500\n",
    b"key_repeat_rate=11\n",
    b"pointer_speed_percent=100\n",
];
const INPUT_SAVED: [&[u8]; 3] = [
    b"key_repeat_delay_ms=750\n",
    b"key_repeat_rate=19\n",
    b"pointer_speed_percent=175\n",
];

fn reads(line: &[u8]) -> bool {
    let mut buf = [0xaa; SETTINGS_MAX];
    settings_read(&mut buf[..line.len() - 1]) == E_LIMIT
        && buf == [0xaa; SETTINGS_MAX]
        && settings_read(&mut buf) == line.len() as i64
        && buf.starts_with(line)
}

fn denied() -> bool {
    settings_write(EAST) == E_RIGHTS
        && process_grant(0, GRANT_SETTINGS) == E_RIGHTS
        && [OPEN_READ, OPEN_WRITE].into_iter().all(|mode| {
            open(b"C:/Modern/Settings.TXT", mode) == Err(E_INVAL)
                && open(b"../Settings.TXT", mode) == Err(E_INVAL)
        })
}

fn changes(w: u64) -> Option<usize> {
    let mut count = 0;
    while let Some(e) = window_event(w).ok()? {
        if e[0] == EV_SETTINGS {
            if e != [EV_SETTINGS, 0, 0, 0] {
                return None;
            }
            count += 1;
        }
    }
    Some(count)
}

fn input_reads(layout: &[u8], preferences: [&[u8]; 3]) -> bool {
    core::iter::once(layout).chain(preferences).all(|line| {
        let mut buf = [0; SETTINGS_MAX];
        let key = line.split(|&b| b == b'=').next().unwrap_or_default();
        settings_get(key, &mut buf) == line.len() as i64 && &buf[..line.len()] == line
    })
}

fn writer() -> bool {
    let mut m = [0; CHUNK];
    if !denied() || stdout(b"ready") != 0 {
        return false;
    }
    let Ok(n) = usize::try_from(stdin(&mut m)) else {
        return false;
    };
    let mode = &m[..n];
    let (before, after) = match mode {
        b"initial" | b"recover" | b"live" | b"small" | b"large" => (ZERO, EAST),
        b"reboot" | b"fail" | b"plain" => (EAST, ZERO),
        b"input-fail" | b"input-recover" => (EAST, EAST),
        _ => return false,
    };
    let Ok(w) = window_create(200, 60) else {
        return false;
    };
    if !reads(before)
        || sc(56, BAD, 32, 0, 0) != E_FAULT
        || sc(57, BAD, 1, 0, 0) != E_FAULT
        || sc(57, BAD, u64::MAX, 0, 0) != E_LIMIT
        || settings_write(b"utc_offset_minutes=841") != E_INVAL
        || !reads(before)
        || changes(w) != Some(0)
    {
        return false;
    }
    if matches!(mode, b"plain" | b"live") && settings_write(before) != E_IO {
        return false;
    }
    if matches!(mode, b"plain" | b"live")
        && (settings_write(b"keyboard_layout=de") != E_IO
            || !input_reads(b"keyboard_layout=us\n", INPUT_DEFAULTS)
            || changes(w) != Some(0))
    {
        return false;
    }
    if matches!(mode, b"input-fail" | b"input-recover") {
        let expected = if mode == b"input-fail" {
            E_IO
        } else {
            E_RECOVERY
        };
        let result = settings_write(b"keyboard_layout=de");
        let events = changes(w);
        let read = reads(EAST) && input_reads(b"keyboard_layout=uk\n", INPUT_SAVED);
        debug(alloc::format!("input write {result} read {read} changes {events:?}").as_bytes());
        return result == expected && read && events == Some(0);
    }
    let result = settings_write(after);
    let expected = match mode {
        b"plain" | b"fail" | b"live" | b"small" => E_IO,
        b"recover" => E_RECOVERY,
        _ => 0,
    };
    let read = reads(if expected == 0 { after } else { before });
    let events = changes(w);
    debug(alloc::format!("write {result} read {read} changes {events:?}").as_bytes());
    // Pending settings notifications coalesce per window.
    if mode == b"initial"
        && (settings_write(b"keyboard_layout=uk") != 0
            || INPUT_SAVED.iter().any(|line| settings_write(line) != 0)
            || changes(w) != Some(1)
            || !input_reads(b"keyboard_layout=uk\n", INPUT_SAVED)
            || !reads(EAST))
    {
        return false;
    }
    result == expected
        && read
        && events == Some(usize::from(expected == 0))
        && (expected != 0 || (settings_write(after) == 0 && changes(w) == Some(0)))
}

fn supervisor(mode: &[u8]) -> bool {
    let (before, after) = match mode {
        b"initial" | b"large" => (ZERO, EAST),
        b"reboot" => (EAST, ZERO),
        b"plain" | b"fail" | b"replay" | b"input-fail" | b"input-recover" | b"input-replay" => {
            (EAST, EAST)
        }
        b"recover" | b"live" | b"small" => (ZERO, ZERO),
        _ => return false,
    };
    if !reads(before) || settings_write(EAST) != E_RIGHTS {
        return false;
    }
    if matches!(
        mode,
        b"fail" | b"reboot" | b"recover" | b"input-fail" | b"input-recover"
    ) && !input_reads(b"keyboard_layout=uk\n", INPUT_SAVED)
    {
        return false;
    }
    if mode == b"input-replay" && !input_reads(b"keyboard_layout=de\n", INPUT_SAVED) {
        return false;
    }
    let mut h = [0; 4];
    if mode == b"initial" {
        let req = [&2u32.to_le_bytes()[..], b"reader\0confined\0/ws\0"].concat();
        let mut a = args().skip(1);
        if project_create(b"Pkg") != 0
            || !session::install(
                b"reader",
                1,
                a.next().unwrap_or_default(),
                a.next().unwrap_or_default(),
            )
            || project_create(b"ws") != 0
            || launch(&req, LAUNCH_CONFINE, &mut h) != 0
            || process_grant(h[0], GRANT_SETTINGS) != E_RIGHTS
            || send(h[1], b"go") != 0
            || wait(h[0]) != 0
        {
            return false;
        }
        debug(b"confined pass");
    }
    let Ok(w) = window_create(300, 60) else {
        return false;
    };
    if matches!(mode, b"replay" | b"input-replay") {
        return changes(w) == Some(0) && window_title(w, before.trim_ascii()) == 0;
    }
    let mut m = [0; CHUNK];
    if spawn(1, 0, &mut h) != 0
        || recv(h[2], &mut m) != 5
        || &m[..5] != b"ready"
        || process_grant(h[0], GRANT_SETTINGS) != 0
        || send(h[1], mode) != 0
        || wait(h[0]) != 0
        || !reads(after)
    {
        return false;
    }
    if matches!(mode, b"small" | b"large") && !session::put(b"Probe.TXT", b"writable") {
        debug(b"follow-up write failed");
        return false;
    }
    changes(w) == Some(usize::from(before != after)) && window_title(w, after.trim_ascii()) == 0
}

fn main() -> u32 {
    match args().last().unwrap_or_default() {
        b"writer" => return u32::from(!writer()),
        b"confined" => {
            let mut m = [0; CHUNK];
            return u32::from(
                !(stdin(&mut m) == 2
                    && denied()
                    && reads(ZERO)
                    && open(b"Modern/Settings.TXT", OPEN_READ) == Err(E_RIGHTS)),
            );
        }
        _ => {}
    }
    let ok = supervisor(args().next().unwrap_or_default());
    debug(if ok { b"gui28 pass" } else { b"gui28 fail" });
    debug(b"gui28 done");
    debug(b"screen");
    loop {
        yield_now();
    }
}
