//! GUI33 installed-disk scenario. The same image runs as supervisor and as the writer, which
//! first passes bad arguments to calls 56 and 57, then changes the theme and accent.
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

const BAD: u64 = 0x0000_0090_0000_0000;
const DARK: &[u8] = b"theme=dark\naccent=blue\n";
const LIGHT: &[u8] = b"theme=light\naccent=green\n";
const CONTRAST: &[u8] = b"theme=high-contrast\naccent=green\n";

/// The text each mode starts from, the lines the writer sends and the text after them.
fn plan(mode: &[u8]) -> Option<(&'static [u8], &'static [&'static [u8]], &'static [u8])> {
    Some(match mode {
        b"light" => (
            DARK,
            &[
                b"utc_offset_minutes=330",
                b"open.txt=Edit",
                b"theme=light\n",
                b"accent=green",
            ],
            LIGHT,
        ),
        // This boot also runs against the GUI32 kernel. Use only its calls.
        b"offset" => (b"", &[b"utc_offset_minutes=-60"], b""),
        b"fail" => (LIGHT, &[b"theme=dark"], LIGHT),
        b"contrast" => (LIGHT, &[b"theme=high-contrast\r\n"], CONTRAST),
        b"dark" => (CONTRAST, &[b"theme=dark", b"accent=blue\n"], DARK),
        _ => return None,
    })
}

fn reads(mode: &[u8], after: bool, text: &[u8]) -> bool {
    let mut buf = [0xaa; SETTINGS_MAX];
    let offset: &[u8] = match (mode, after) {
        (b"light", false) => b"utc_offset_minutes=0\n",
        (b"light", true) | (b"offset", false) => b"utc_offset_minutes=330\n",
        _ => b"utc_offset_minutes=-60\n",
    };
    if mode != b"light" || after {
        let choice = b"open.txt=Edit\n";
        if settings_get(b"open.txt", &mut buf) != choice.len() as i64
            || &buf[..choice.len()] != choice
        {
            return false;
        }
    }
    settings_read(&mut buf[..32]) == offset.len() as i64
        && &buf[..offset.len()] == offset
        && text.split_inclusive(|&b| b == b'\n').all(|line| {
            let key = line.split(|&b| b == b'=').next().unwrap_or_default();
            buf.fill(0xaa);
            settings_get(key, &mut buf[..line.len() - 1]) == E_LIMIT
                && buf == [0xaa; SETTINGS_MAX]
                && settings_get(key, &mut buf) == line.len() as i64
                && &buf[..line.len()] == line
        })
}

fn changes(w: u64) -> Option<usize> {
    let mut count = 0;
    while let Some(e) = window_event(w).ok()? {
        if e[0] == EV_SETTINGS {
            count += 1;
        }
    }
    Some(count)
}

/// The culprit: every refusal leaves the text and the windows' events unchanged.
fn refusals(w: u64, mode: &[u8], before: &[u8]) -> bool {
    let bad: [&[u8]; 8] = [
        b"theme=Light",
        b"theme=",
        b"theme=light ",
        b"theme=dark\n\n",
        b"accent=red",
        b"colour=blue",
        b"theme",
        b"=light",
    ];
    let unchanged = &before[..before.iter().position(|&b| b == b'\n').unwrap_or(0) + 1];
    bad.iter().all(|l| settings_write(l) == E_INVAL)
        && settings_write(&[b'x'; SETTINGS_MAX + 1]) == E_LIMIT
        && sc(57, BAD, 11, 0, 0) == E_FAULT
        && sc(57, BAD, u64::MAX, 0, 0) == E_LIMIT
        && sc(56, BAD, SETTINGS_MAX as u64, 0, 0) == E_FAULT
        && reads(mode, false, before)
        // Rewriting a current value commits nothing and signals nobody.
        && settings_write(unchanged) == 0
        && changes(w) == Some(0)
}

fn writer() -> bool {
    let mut m = [0; CHUNK];
    if stdout(b"ready") != 0 {
        return false;
    }
    let Ok(n) = usize::try_from(stdin(&mut m)) else {
        return false;
    };
    let mode = &m[..n];
    let Some((before, lines, after)) = plan(mode) else {
        return false;
    };
    let Ok(w) = window_create(200, 60) else {
        return false;
    };
    let expected = if mode == b"fail" { E_IO } else { 0 };
    let ok = (mode == b"offset" || refusals(w, mode, before))
        && lines.iter().all(|l| settings_write(l) == expected)
        && reads(mode, true, after);
    let events = changes(w);
    debug(alloc::format!("writer {ok} changes {events:?}").as_bytes());
    // Changes before one poll coalesce into one event.
    ok && events == Some(usize::from(expected == 0))
}

fn supervisor(mode: &[u8]) -> bool {
    let Some((before, _, after)) = plan(mode) else {
        return false;
    };
    // Only a granted process may write, whatever the line.
    if !reads(mode, false, before) || settings_write(b"theme=light") != E_RIGHTS {
        return false;
    }
    let Ok(w) = window_create(300, 60) else {
        return false;
    };
    let mut h = [0; 4];
    let mut m = [0; CHUNK];
    if spawn(1, 0, &mut h) != 0
        || recv(h[2], &mut m) != 5
        || &m[..5] != b"ready"
        || process_grant(h[0], GRANT_SETTINGS) != 0
        || send(h[1], mode) != 0
        || wait(h[0]) != 0
    {
        return false;
    }
    changes(w) == Some(usize::from(mode != b"fail")) && reads(mode, true, after)
}

fn main() -> u32 {
    if args().last() == Some(b"writer".as_slice()) {
        return u32::from(!writer());
    }
    let ok = supervisor(args().next().unwrap_or_default());
    debug(if ok { b"gui33 pass" } else { b"gui33 fail" });
    debug(b"gui33 done");
    debug(b"screen");
    loop {
        yield_now();
    }
}
