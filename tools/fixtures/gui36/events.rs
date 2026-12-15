//! Host substitute for the SDK. Drive the real event loop and inspect its pixels.
use crate::{sys, syslog, ui};
use std::{cell::RefCell, collections::VecDeque};

pub const EV_KEY: u32 = 1;
pub const EV_POINTER: u32 = 2;
pub const EV_RESIZE: u32 = 4;
pub const EV_CLOSE: u32 = 5;
pub const EV_SETTINGS: u32 = 7;
pub use sys::E_INVAL;

#[derive(Default)]
struct Desk {
    events: VecDeque<[u32; 4]>,
    min: (u64, u64),
    draws: Vec<(u32, usize)>,
    error: Option<i64>,
    frames: Vec<Vec<u32>>,
    status: Vec<String>,
    /// One pair of settings per refresh, then dark.
    settings: VecDeque<&'static [u8]>,
}
thread_local! {static DESK: RefCell<Desk> = RefCell::default();}

pub fn args() -> impl Iterator<Item = &'static [u8]> {
    [b"Logs".as_slice(), b"fault"].into_iter()
}
pub fn window_create(_: u64, _: u64) -> Result<u64, i64> {
    Ok(1)
}
pub fn window_title(_: u64, _: &[u8]) {}
pub fn sc(n: u64, _: u64, kind: u64, w: u64, h: u64) -> i64 {
    assert_eq!((n, kind), (sys::WINDOW_SET, sys::WS_MIN));
    DESK.with_borrow_mut(|d| d.min = (w, h));
    0
}
pub fn wait_any(_: &[u64]) {
    panic!("unexpected wait")
}
pub fn window_event(_: u64) -> Result<Option<[u32; 4]>, i64> {
    Ok(DESK.with_borrow_mut(|d| d.events.pop_front()))
}
pub fn log_read(out: &mut [u8], _: u64) -> i64 {
    let mut log = syslog::Log::new();
    log.push(4, syslog::FAULT, b"Probe", b"fault 6");
    log.push(5, syslog::START, b"Logs", b"start");
    let bytes = log.read(5, false, 0, out.len() as u64).unwrap();
    out[..bytes.len()].copy_from_slice(&bytes);
    2
}
pub fn settings_get(key: &[u8], out: &mut [u8]) -> i64 {
    let pair = DESK.with_borrow_mut(|d| {
        if key == b"theme" {
            d.settings.front().copied()
        } else {
            d.settings.pop_front()
        }
    });
    let Some(text) = pair.and_then(|p| {
        p.split_inclusive(|&b| b == b'\n')
            .find(|l| l.starts_with(key))
    }) else {
        return -9;
    };
    out[..text.len()].copy_from_slice(text);
    text.len() as i64
}
pub fn debug(msg: &[u8]) {
    DESK.with_borrow_mut(|d| d.status.push(String::from_utf8_lossy(msg).into_owned()));
}
pub fn window_draw(_: u64, _: u32, _: u32, w: u32, px: &[u32]) -> i64 {
    DESK.with_borrow_mut(|d| {
        d.draws.push((w, px.len() / w as usize));
        if d.draws.len() == 2
            && let Some(e) = d.error
        {
            return e;
        }
        d.frames.push(px.to_vec());
        0
    })
}

fn run(error: Option<i64>, events: &[[u32; 4]]) -> (u32, Desk) {
    run_with(error, events, &[])
}

// The palette is one per process: test_gui36_log.py runs these tests on one thread.
fn run_with(error: Option<i64>, events: &[[u32; 4]], settings: &[&'static [u8]]) -> (u32, Desk) {
    DESK.set(Desk {
        error,
        events: events.iter().copied().collect(),
        settings: settings.iter().copied().collect(),
        ..Desk::default()
    });
    let result = crate::main();
    (result, DESK.take())
}
const CLEAR: [u32; 4] = [EV_KEY, 27, 0, 0];
const CLOSE: [u32; 4] = [EV_CLOSE, 0, 0, 0];

#[test]
fn initial_filter_is_visible() {
    let mut events = vec![CLEAR];
    events.extend(b"fault".iter().map(|&c| [EV_KEY, c as u32, 0, 0]));
    events.push(CLOSE);
    let (exit, d) = run(None, &events);
    assert_eq!(exit, 0);
    assert_eq!(d.status[0], "logs page 1 matches 1");
    assert_eq!(d.status[1], "logs page 1 matches 2");
    assert!(d.frames[0].contains(&0xff9988));
    assert!(
        d.frames[0] == *d.frames.last().unwrap(),
        "argument and typed filter differ"
    );
}

#[test]
fn queued_shrink() {
    // The desk has shrunk while the preceding Esc is still in the queue.
    let (exit, d) = run(
        Some(E_INVAL),
        &[
            CLEAR,
            [EV_RESIZE, 616, 228, 0],
            [EV_RESIZE, 744, 388, 0],
            [EV_KEY, 102, 0, 0],
            CLOSE,
        ],
    );
    assert_eq!(exit, 0);
    assert_eq!(
        d.draws,
        [(744, 388), (744, 388), (616, 228), (744, 388), (744, 388)]
    );
    assert_eq!(
        d.status,
        [
            "logs page 1 matches 1",
            "logs page 1 matches 2",
            "logs page 1 matches 2",
            "logs page 1 matches 1"
        ]
    );
    assert_eq!(run(Some(sys::E_BADHANDLE), &[CLEAR, CLOSE]).0, 1);
    // A rejected draw with no pending resize must not wait forever.
    assert_eq!(run(Some(E_INVAL), &[CLEAR]).0, 1);
}

#[test]
fn usable_minimum() {
    let (_, d) = run(
        None,
        &[[EV_RESIZE, 616, 228, 0], [EV_POINTER, 160, 24, 1], CLOSE],
    );
    assert_eq!(d.min, (616, 228));
    let frame = &d.frames[1];
    assert!(frame[84 * 616..].contains(&0xff9988));
    assert!(frame[52 * 616..84 * 616].contains(&ui::FG));
    assert_eq!(d.status.last().unwrap(), "logs page 1 matches 2");
}

#[test]
fn theme_change_repaints() {
    // The start reads dark; event 7 rereads light, then dark again (GUI33).
    let light: &[u8] = b"theme=light\naccent=green\nutc_offset_minutes=0\n";
    let set = [EV_SETTINGS, 0, 0, 0];
    let dark: &[u8] = b"utc_offset_minutes=0\n";
    let (exit, d) = run_with(None, &[set, set, set, CLOSE], &[dark, light, light, dark]);
    assert_eq!(exit, 0);
    let p = ui::palette(ui::Theme::Light, ui::Accent::Green);
    // An unchanged theme draws nothing new.
    assert_eq!(d.frames.len(), 3);
    assert_eq!(d.frames[0][0], ui::BG);
    assert_eq!(d.frames[1][0], p.bg);
    assert!(d.frames[1].contains(&p.field) && !d.frames[1].contains(&ui::FG));
    assert_eq!(d.frames[2], d.frames[0]);
    assert_eq!(ui::pal(), ui::DARK);
}
