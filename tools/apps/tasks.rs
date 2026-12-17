//! GUI27 (#378). The task manager: a sortable table of `process_list` (GUI26), the totals of
//! `system_totals` as numbers with short histories, and `End task` behind a confirmation. A
//! process with a window marked not responding (GUI4) shows `(not responding)`. Only a copy
//! the session started with Ctrl+Shift+Esc holds the right to end others.
#![cfg_attr(not(test), no_std, no_main)]
#![allow(dead_code)]
extern crate alloc;

#[path = "../../klib/src/procs.rs"]
mod procs;
#[cfg(test)]
#[path = "../../klib/src/sys.rs"]
mod sys;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::vec::Vec;
#[cfg(not(test))]
#[path = "../../desktop/src/display.rs"]
mod display;
#[cfg(not(test))]
#[path = "../../klib/src/font.rs"]
mod font;
#[cfg(not(test))]
#[path = "../../desktop/src/look.rs"]
mod look;
#[cfg(not(test))]
#[path = "../sdk/tos.rs"]
mod tos;
#[cfg(not(test))]
#[path = "../../desktop/src/ui.rs"]
mod ui;
use procs::Entry;

/// Samples a history keeps: one a second.
const HISTORY: usize = 60;
/// Milliseconds between samples.
const PERIOD: u64 = 1000;
/// Bytes of a frame.
const FRAME: u64 = 4096;

/// The table's columns, in order: label, width in logical pixels (0: the rest), numeric.
const COLUMNS: [(&[u8], i64, bool); 8] = [
    (b"Name", 0, false),
    (b"PID", 52, true),
    (b"State", 72, false),
    (b"CPU", 52, true),
    (b"Time", 64, true),
    (b"Memory", 80, true),
    (b"Handles", 64, true),
    (b"Windows", 76, true),
];

/// A process and its share of the processor over the last interval, in percent.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    e: Entry,
    cpu: u32,
}

/// `part` of `whole` in percent, at most 100; 0 for an empty interval.
fn percent(part: u64, whole: u64) -> u32 {
    if whole == 0 {
        0
    } else {
        (part.saturating_mul(100) / whole).min(100) as u32
    }
}

/// The rows of `now`, each with its processor share since `before` over `elapsed`
/// milliseconds; a process new since then is measured from 0.
fn rows(now: &[Entry], before: &[Entry], elapsed: u64) -> Vec<Row> {
    now.iter()
        .map(|e| {
            let was = before
                .iter()
                .find(|b| b.pid == e.pid)
                .map_or(0, |b| b.cpu_ms);
            Row {
                e: *e,
                cpu: percent(e.cpu_ms.saturating_sub(was), elapsed),
            }
        })
        .collect()
}

/// Sorts `rows` by column `col` (of `COLUMNS`), descending when `down`; ties by pid, rising.
fn sort(rows: &mut [Row], col: usize, down: bool) {
    rows.sort_by(|a, b| {
        let key = match col {
            0 => {
                let lower = |r: &Row| -> Vec<u8> { r.e.name().to_ascii_lowercase() };
                lower(a).cmp(&lower(b))
            }
            1 => a.e.pid.cmp(&b.e.pid),
            2 => (a.e.flags & procs::HUNG, a.e.state).cmp(&(b.e.flags & procs::HUNG, b.e.state)),
            3 => a.cpu.cmp(&b.cpu),
            4 => a.e.cpu_ms.cmp(&b.e.cpu_ms),
            5 => a.e.frames.cmp(&b.e.frames),
            6 => a.e.handles.cmp(&b.e.handles),
            _ => a.e.windows.cmp(&b.e.windows),
        };
        let key = if down { key.reverse() } else { key };
        key.then(a.e.pid.cmp(&b.e.pid))
    });
}

/// The sort after a choice of column `col`: the same column again reverses it; a new one
/// starts with the largest first, except the name and the pid.
fn choose(sorted: (usize, bool), col: usize) -> (usize, bool) {
    if sorted.0 == col {
        (col, !sorted.1)
    } else {
        (col, col > 1)
    }
}

/// Keep the full hung mark even when the name needs clipping in the proportional face.
fn hung_name(name: &[u8], room: i64, width: impl Fn(&[u8]) -> i64) -> Vec<u8> {
    let mark = b" (not responding)";
    let available = room - width(mark);
    let mut n = name.len();
    while n > 0 && width(&name[..n]) > available {
        n -= 1;
    }
    [&name[..n], mark].concat()
}

/// The cell text before marking a hung process.
fn cell(r: &Row, col: usize) -> Vec<u8> {
    let e = &r.e;
    match col {
        0 => e.name().to_vec(),
        1 => format!("{}", e.pid).into_bytes(),
        2 => match e.state {
            procs::RUNNABLE => b"Running".to_vec(),
            procs::BLOCKED => b"Waiting".to_vec(),
            procs::ENDED => b"Ended".to_vec(),
            _ => b"?".to_vec(),
        },
        3 => format!("{}%", r.cpu).into_bytes(),
        4 => {
            let s = e.cpu_ms / 1000;
            format!("{}:{:02}", s / 60, s % 60).into_bytes()
        }
        5 => bytes(e.frames.saturating_mul(FRAME)),
        6 => format!("{}", e.handles).into_bytes(),
        _ => format!("{}", e.windows).into_bytes(),
    }
}

/// `n` bytes in KiB, MiB or GiB with one decimal above KiB.
fn bytes(n: u64) -> Vec<u8> {
    let tenths = |unit: u32| (n as u128 * 10 / (1u128 << unit)) as u64;
    let (t, unit) = if n >= 1 << 30 {
        (tenths(30), "GiB")
    } else if n >= 1 << 20 {
        (tenths(20), "MiB")
    } else {
        return format!("{} KiB", n.div_ceil(1024)).into_bytes();
    };
    format!("{}.{} {unit}", t / 10, t % 10).into_bytes()
}

/// `free` of `size` bytes, the unit written once when both share it: `1.5 of 2.0 MiB free`.
fn free_of(free: u64, size: u64) -> Vec<u8> {
    let (f, s) = (bytes(free), bytes(size));
    let unit = |b: &[u8]| b.len() - b.iter().rposition(|&c| c == b' ').unwrap_or(0);
    let f = if f[f.len() - unit(&f)..] == s[s.len() - unit(&s)..] {
        &f[..f.len() - unit(&f)]
    } else {
        &f[..]
    };
    [f, b" of ", &s, b" free"].concat()
}

/// Whether `End task` may end `target`, as the kernel decides (`procs::may_end`): the viewer
/// `me` holds the right in its own record, the target is not itself, not the supervisor (the
/// record whose parent is 0) and has not ended.
fn may_end(all: &[Entry], me: u32, target: &Entry) -> bool {
    let Some(mine) = all.iter().find(|e| e.pid == me) else {
        return false;
    };
    let sup = all.iter().find(|e| e.parent == 0).map_or(0, |e| e.pid);
    target.state != procs::ENDED
        && procs::may_end(
            me,
            mine.flags & procs::MAY_END != 0,
            mine.flags & procs::CONFINED != 0,
            target.pid,
            sup,
        )
        .is_ok()
}

/// The status line after `process_end(pid)` returned `r`.
fn ended(name: &[u8], r: i64) -> Vec<u8> {
    let why: &[u8] = match r {
        0 => return [b"Ended ", name].concat(),
        -4 => b"not allowed",
        -8 => b"it is this task manager",
        -9 => b"it has already ended",
        _ => b"error",
    };
    [b"Cannot end ", name, b": ", why].concat()
}

/// The last `HISTORY` samples of a value.
#[derive(Default)]
struct History(VecDeque<u64>);

impl History {
    fn push(&mut self, v: u64) {
        if self.0.len() == HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }

    /// Each sample's bar height in `0..=h` for a scale of `top` (at least the largest sample).
    fn bars(&self, top: u64, h: i64) -> impl Iterator<Item = i64> + '_ {
        let top = top.max(self.0.iter().copied().max().unwrap_or(0)).max(1);
        self.0
            .iter()
            .map(move |&v| (v as u128 * h as u128 / top as u128) as i64)
    }
}

#[cfg(not(test))]
mod app {
    use super::*;
    use alloc::vec;
    use procs::Totals;
    use tos::*;
    use ui::{Canvas, Dialog, DialogKind, Rect, Reply};

    const ESC: u32 = 0x1B;
    const ROW: i64 = 20;
    const TOP: i64 = 104;
    const W: usize = 760;
    const H: usize = 420;
    const MIN: (u64, u64) = (680, 300);

    struct App {
        win: u64,
        w: usize,
        h: usize,
        px: Vec<u32>,
        look: look::Look,
        me: u32,
        all: Vec<Entry>,
        rows: Vec<Row>,
        totals: Option<Totals>,
        last: Option<(Totals, Vec<Entry>)>,
        cpu: History,
        used: History,
        sorted: (usize, bool),
        sel: Option<u32>,
        top: usize,
        status: Vec<u8>,
        logged: Vec<u8>,
        pressed: bool,
        due: u64,
    }

    fn uptime() -> Option<Totals> {
        let mut b = [0u8; procs::TOTALS];
        (system_totals(&mut b) == procs::TOTALS as i64)
            .then(|| Totals::parse(&b))
            .flatten()
    }

    impl App {
        fn columns(&self) -> impl Iterator<Item = (usize, i64, i64)> + '_ {
            let fixed: i64 = COLUMNS.iter().map(|c| c.1).sum();
            let name = (self.w as i64 - 32 - fixed).max(80);
            let mut x = 16;
            COLUMNS.iter().enumerate().map(move |(i, c)| {
                let w = if c.1 == 0 { name } else { c.1 };
                x += w;
                (i, x - w, w)
            })
        }

        fn visible(&self) -> usize {
            ((self.h as i64 - TOP - 52) / ROW).max(1) as usize
        }

        fn button(&self) -> Rect {
            Rect::new(self.w as i64 - 132, self.h as i64 - 40, 116, 28)
        }

        fn selected(&self) -> Option<usize> {
            self.rows.iter().position(|r| Some(r.e.pid) == self.sel)
        }

        fn can_end(&self) -> bool {
            self.selected()
                .is_some_and(|i| may_end(&self.all, self.me, &self.rows[i].e))
        }

        /// Reads the list and the totals and adds a sample to the histories.
        fn refresh(&mut self) {
            // The next sample is due a period from now even when this one fails.
            self.due = uptime().map_or(0, |t| t.uptime_ms) + PERIOD;
            let mut buf = vec![0u8; procs::LIST_BYTES];
            let n = process_list(&mut buf);
            let list = if n >= 0 {
                procs::parse_list(&buf).map(|(l, _)| l)
            } else {
                None
            };
            let Some(list) = list else {
                self.status = b"Process list unavailable".to_vec();
                return;
            };
            let t = uptime();
            let (before, elapsed) = match (&self.last, &t) {
                (Some((was, l)), Some(t)) => (&l[..], t.uptime_ms.saturating_sub(was.uptime_ms)),
                _ => (&[][..], 0),
            };
            let mut rows = rows(&list, before, elapsed);
            if let (Some((was, _)), Some(t)) = (&self.last, &t) {
                self.cpu
                    .push(percent(t.busy_ms - was.busy_ms.min(t.busy_ms), elapsed) as u64);
            }
            self.used.push(
                list.iter()
                    .map(|e| e.frames)
                    .sum::<u64>()
                    .saturating_mul(FRAME),
            );
            sort(&mut rows, self.sorted.0, self.sorted.1);
            let index = self.selected();
            self.rows = rows;
            if self.selected().is_none() {
                // The selected process left: keep its place in the table.
                self.sel = index
                    .or(Some(0))
                    .and_then(|i| self.rows.get(i.min(self.rows.len().saturating_sub(1))))
                    .map(|r| r.e.pid);
            }
            self.last = t.map(|t| (t, list.clone()));
            self.totals = t;
            self.all = list;
            self.keep_visible();
        }

        fn keep_visible(&mut self) {
            let n = self.visible();
            if let Some(i) = self.selected() {
                if i < self.top {
                    self.top = i;
                } else if i >= self.top + n {
                    self.top = i + 1 - n;
                }
            }
            self.top = self.top.min(self.rows.len().saturating_sub(n));
        }

        fn resort(&mut self, col: usize) {
            self.sorted = choose(self.sorted, col);
            sort(&mut self.rows, self.sorted.0, self.sorted.1);
            self.keep_visible();
        }

        fn step(&mut self, down: bool) {
            let i = self.selected().map_or(0, |i| {
                if down {
                    (i + 1).min(self.rows.len().saturating_sub(1))
                } else {
                    i.saturating_sub(1)
                }
            });
            self.sel = self.rows.get(i).map(|r| r.e.pid);
            self.keep_visible();
        }

        fn draw_history(&self, c: &mut Canvas, r: Rect, h: &History, top: u64, colour: u32) {
            c.fill(r, ui::FIELD);
            let (rx, ry, rw, rh) = r.parts();
            let n = h.0.len() as i64;
            let step = (rw / HISTORY as i64).max(2);
            for (i, bar) in h.bars(top, rh - 4).enumerate() {
                let x = rx + rw - 2 - (n - i as i64) * step;
                c.fill(Rect::new(x, ry + rh - 2 - bar, step - 1, bar), colour);
            }
        }

        fn draw(&mut self) -> i64 {
            let (w, h) = (self.w, self.h);
            let mut px = core::mem::take(&mut self.px);
            px.resize(w * h, ui::BG);
            px.fill(ui::BG);
            let Some(c) = Canvas::new(&mut px, w) else {
                return E_INVAL;
            };
            let mut look = core::mem::take(&mut self.look);
            let mut c = c.styled(&mut look, 1);
            let third = (w as i64 - 48) / 3;
            let cols = |px: i64| (px / 8).max(1) as usize;
            let t = self.totals;
            let cpu = self.cpu.0.back().copied().unwrap_or(0);
            let used = self.used.0.back().copied().unwrap_or(0);
            let head = [
                format!("CPU {cpu}%"),
                match t {
                    Some(t) => format!(
                        "Memory {} used, {} free",
                        str(&bytes(used)),
                        str(&bytes(t.free_frames.saturating_mul(FRAME)))
                    ),
                    None => format!("Memory {} used", str(&bytes(used))),
                },
            ];
            for (i, text) in head.iter().enumerate() {
                c.text(
                    16 + (third + 8) * i as i64,
                    8,
                    text.as_bytes(),
                    cols(third),
                    ui::FG,
                );
            }
            self.draw_history(
                &mut c,
                Rect::new(16, 28, third, 40),
                &self.cpu,
                100,
                0x5B9BFF,
            );
            self.draw_history(
                &mut c,
                Rect::new(24 + third, 28, third, 40),
                &self.used,
                0,
                0x7FD08A,
            );
            let lines = match t {
                Some(t) => [
                    if t.flags & procs::DRIVE_C != 0 {
                        format!("Drive C {}", str(&free_of(t.drive_free, t.drive_size)))
                    } else {
                        format!("Drive C absent")
                    },
                    if t.flags & procs::NET != 0 {
                        format!("Network {} in, {} out", t.net_rx, t.net_tx)
                    } else {
                        format!("Network absent")
                    },
                    format!(
                        "{} processes, up {}",
                        t.procs,
                        str(&cell(
                            &Row {
                                e: Entry {
                                    cpu_ms: t.uptime_ms,
                                    ..Entry::default()
                                },
                                cpu: 0
                            },
                            4
                        ))
                    ),
                ],
                None => [format!("Totals unavailable"), format!(""), format!("")],
            };
            for (i, text) in lines.iter().enumerate() {
                c.text(
                    32 + 2 * third,
                    8 + 20 * i as i64,
                    text.as_bytes(),
                    cols(third),
                    ui::FG,
                );
            }
            // The header: the sorted column carries an arrow.
            c.fill(Rect::new(12, 78, w as i64 - 24, 24), ui::SEL_IDLE);
            let columns: Vec<_> = self.columns().collect();
            for &(i, x, cw) in &columns {
                let mut label = COLUMNS[i].0.to_vec();
                if self.sorted.0 == i {
                    label.extend_from_slice(if self.sorted.1 { b" v" } else { b" ^" });
                }
                put(&mut c, x, 82, cw, &label, COLUMNS[i].2, ui::FG);
            }
            c.fill(
                Rect::new(12, TOP, w as i64 - 24, (self.visible() as i64) * ROW),
                ui::FIELD,
            );
            for (n, r) in self
                .rows
                .iter()
                .skip(self.top)
                .take(self.visible())
                .enumerate()
            {
                let y = TOP + n as i64 * ROW;
                if Some(r.e.pid) == self.sel {
                    c.fill(Rect::new(12, y, w as i64 - 24, ROW), ui::SEL);
                }
                let hung = r.e.flags & procs::HUNG != 0;
                for &(i, x, cw) in &columns {
                    if hung && i == 0 {
                        let name = hung_name(r.e.name(), (cw - 8) / 8 * 8, |s| c.width(s));
                        put(&mut c, x, y + 2, cw, &name, false, 0xFF9988);
                    } else {
                        put(&mut c, x, y + 2, cw, &cell(r, i), COLUMNS[i].2, ui::FG);
                    }
                }
            }
            c.text(
                16,
                h as i64 - 34,
                &self.status,
                cols(w as i64 - 180),
                ui::FG,
            );
            let enabled = self.can_end();
            ui::button(&mut c, self.button(), b"End task", enabled, enabled);
            drop(c);
            self.look = look;
            let r = window_draw(self.win, 0, 0, w as u32, &px);
            self.px = px;
            if r >= 0 {
                self.log();
            }
            r
        }

        /// One debug line whenever what the test checks changes.
        fn log(&mut self) {
            let hung: Vec<_> = self
                .rows
                .iter()
                .filter(|r| r.e.flags & procs::HUNG != 0)
                .map(|r| format!(" {}", r.e.pid))
                .collect();
            let line = format!(
                "tasks sort {}{} sel {} rows {} end {} hung{}",
                self.sorted.0,
                if self.sorted.1 { '-' } else { '+' },
                self.sel.unwrap_or(0),
                self.rows.len(),
                self.can_end() as u8,
                if hung.is_empty() {
                    " none".into()
                } else {
                    hung.concat()
                }
            )
            .into_bytes();
            if line != self.logged {
                debug(&line);
                self.logged = line;
            }
        }

        /// `End task` on the selected row: only after the confirmation accepts.
        fn end(&mut self) {
            let Some(r) = self.selected().map(|i| self.rows[i]) else {
                return;
            };
            if !may_end(&self.all, self.me, &r.e) {
                return;
            }
            let name = r.e.name().to_vec();
            let prompt = [
                b"End ".as_slice(),
                &name,
                format!(" (process {})?", r.e.pid).as_bytes(),
                b" Work it has not saved is lost.",
            ]
            .concat();
            let d = Dialog::new(DialogKind::Confirm(b"End task"), prompt, Vec::new());
            if self.modal(d) != Reply::Accept {
                debug(format!("tasks end {} cancelled", r.e.pid).as_bytes());
                return;
            }
            let result = process_end(r.e.pid as u64);
            debug(format!("tasks end {} {result}", r.e.pid).as_bytes());
            self.status = ended(&name, result);
            self.refresh();
        }

        /// A child is live only inside this call; a failure cancels (as the editor's).
        fn modal(&mut self, mut d: Dialog) -> Reply {
            let (w, h) = d.size();
            let rect = [
                ((self.w as i32 - w as i32) / 2).max(0),
                ((self.h as i32 - h as i32) / 2 - 12).max(0),
                w as i32,
                h as i32,
            ];
            let Ok(child) = window_child(self.win, WS_MODAL, rect) else {
                self.status = b"Cannot open the confirmation".to_vec();
                return Reply::Cancel;
            };
            let result = self.run_dialog(child, &mut d);
            if close(child) != 0 {
                return Reply::Cancel;
            }
            result.unwrap_or(Reply::Cancel)
        }

        fn run_dialog(&mut self, child: u64, d: &mut Dialog) -> Result<Reply, i64> {
            if window_title(child, b"End task") < 0 {
                return Err(E_BADHANDLE);
            }
            // The press that opened the dialog never reaches the parent's release; forget it.
            self.pressed = false;
            let mut px = Vec::new();
            let mut rejected = false;
            loop {
                while let Some(ev) = window_event(self.win)? {
                    if ev[0] == EV_RESIZE {
                        (self.w, self.h) = (ev[1] as usize, ev[2] as usize);
                    }
                }
                while let Some(ev) = window_event(child)? {
                    let reply = match ev[0] {
                        EV_KEY => d.key(ev[1], ev[2]),
                        EV_POINTER => d.pointer(ev[1] as i32 as i64, ev[2] as i32 as i64, ev[3]),
                        EV_CLOSE => Some(Reply::Cancel),
                        EV_RESIZE => {
                            d.layout(ev[1] as i64, ev[2] as i64);
                            rejected = false;
                            None
                        }
                        _ => None,
                    };
                    if let Some(r) = reply {
                        return Ok(r);
                    }
                }
                if rejected {
                    return Err(E_INVAL);
                }
                let (w, h) = d.size();
                px.resize((w * h) as usize, ui::BG);
                px.fill(ui::BG);
                let mut c = Canvas::new(&mut px, w as usize)
                    .ok_or(E_INVAL)?
                    .styled(&mut self.look, 1);
                d.draw(&mut c);
                let drawn = window_draw(child, 0, 0, w as u32, &px);
                if drawn == E_INVAL {
                    rejected = true;
                    continue;
                }
                if drawn < 0 {
                    return Err(drawn);
                }
                if wait_any(&[child, self.win]) < 0 {
                    return Err(E_INVAL);
                }
            }
        }

        fn pointer(&mut self, x: i64, y: i64, buttons: u32) {
            let down = buttons & 1 != 0;
            let click = down && !self.pressed;
            self.pressed = down;
            if !click {
                return;
            }
            if (78..102).contains(&y) {
                let hit = self
                    .columns()
                    .find(|&(_, cx, cw)| (cx..cx + cw).contains(&x));
                if let Some((i, _, _)) = hit {
                    self.resort(i);
                }
            } else if y >= TOP && y < TOP + self.visible() as i64 * ROW {
                let i = self.top + ((y - TOP) / ROW) as usize;
                if let Some(r) = self.rows.get(i) {
                    self.sel = Some(r.e.pid);
                }
            } else if self.button().contains(x, y) {
                self.end();
            }
        }
    }

    fn str(b: &[u8]) -> &str {
        core::str::from_utf8(b).unwrap_or("?")
    }

    /// `s` in a column at `x` of width `w`, numbers to the right.
    fn put(c: &mut Canvas, x: i64, y: i64, w: i64, s: &[u8], right: bool, colour: u32) {
        let cols = ((w - 8) / 8).max(1) as usize;
        let x = if right {
            x + w - 8 - c.width(s).min(w - 8)
        } else {
            x + 4
        };
        c.text(x, y, s, cols, colour);
    }

    pub fn main() -> u32 {
        let Ok(win) = window_create(W as u64, H as u64) else {
            return 1;
        };
        // GUI8 window_set(WS_MIN): every column at its width and three rows.
        if sc(50, win, 1, MIN.0, MIN.1) < 0 {
            return 1;
        }
        window_title(win, b"Task manager");
        let mut app = App {
            win,
            w: W,
            h: H,
            px: Vec::new(),
            look: look::Look::new(
                include_bytes!("../fonts/Sans.TTF"),
                include_bytes!("../fonts/Mono.TTF"),
            ),
            me: block().pid,
            all: Vec::new(),
            rows: Vec::new(),
            totals: None,
            last: None,
            cpu: History::default(),
            used: History::default(),
            sorted: (3, true),
            sel: None,
            top: 0,
            status: Vec::new(),
            logged: Vec::new(),
            pressed: false,
            due: 0,
        };
        app.refresh();
        loop {
            let drawn = app.draw();
            if drawn < 0 && drawn != E_INVAL {
                return 1;
            }
            // Sleep until an event or the next sample, so the task manager costs no processor
            // time between samples.
            loop {
                let ev = match window_event(win) {
                    Ok(Some(ev)) => ev,
                    Ok(None) => {
                        // Without the totals there is no clock: sample once a period.
                        let left = uptime().map_or(PERIOD, |t| app.due.saturating_sub(t.uptime_ms));
                        let woke = if left == 0 {
                            1
                        } else {
                            wait_timeout(&[win], left.min(PERIOD))
                        };
                        if woke < 0 {
                            return 1;
                        }
                        if woke == 1 {
                            app.refresh();
                            break;
                        }
                        continue;
                    }
                    Err(_) => return 1,
                };
                match ev[0] {
                    EV_CLOSE => return 0,
                    EV_RESIZE => {
                        (app.w, app.h) = (ev[1] as usize, ev[2] as usize);
                        app.keep_visible();
                    }
                    EV_KEY => match ev[1] {
                        ESC => return 0,
                        ui::K_UP => app.step(false),
                        ui::K_DOWN => app.step(true),
                        10 => app.end(),
                        c @ 0x31..=0x38 => app.resort((c - 0x31) as usize),
                        _ => continue,
                    },
                    EV_POINTER => {
                        let pressed = app.pressed;
                        app.pointer(ev[1] as i32 as i64, ev[2] as i32 as i64, ev[3]);
                        if pressed == app.pressed {
                            continue;
                        }
                    }
                    EV_WHEEL => {
                        app.top = ui::wheel_top(
                            app.top,
                            ev[3] as i32,
                            app.rows.len().saturating_sub(app.visible()),
                        );
                    }
                    _ => continue,
                }
                break;
            }
        }
    }
}

#[cfg(not(test))]
fn main() -> u32 {
    app::main()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pid: u32, parent: u32, name: &[u8], cpu_ms: u64, frames: u64) -> Entry {
        Entry {
            pid,
            parent,
            cpu_ms,
            frames,
            ..Entry::default()
        }
        .named(name)
    }

    #[test]
    fn shares_and_sorting() {
        let before = [
            entry(1, 0, b"Session", 100, 50),
            entry(4, 1, b"Spin", 0, 90),
        ];
        let now = [
            entry(1, 0, b"Session", 110, 50),
            entry(4, 1, b"Spin", 900, 90),
            entry(7, 1, b"term", 40, 120),
        ];
        let mut r = rows(&now, &before, 1000);
        assert_eq!(r.iter().map(|r| r.cpu).collect::<Vec<_>>(), [1, 90, 4]);
        // No interval yet, or a count that went back: no share, never a panic.
        assert!(rows(&now, &[], 0).iter().all(|r| r.cpu == 0));
        assert_eq!(rows(&before, &now, 10)[1].cpu, 0);
        assert_eq!(percent(5000, 10), 100);
        let order = |r: &[Row]| r.iter().map(|r| r.e.pid).collect::<Vec<_>>();
        sort(&mut r, 3, true);
        assert_eq!(order(&r), [4, 7, 1]);
        sort(&mut r, 0, false);
        assert_eq!(order(&r), [1, 4, 7]); // names ignore ASCII case
        sort(&mut r, 5, true);
        assert_eq!(order(&r), [7, 4, 1]);
        // Ties keep pid order in either direction.
        sort(&mut r, 6, true);
        assert_eq!(order(&r), [1, 4, 7]);
        r[1].e.flags = procs::HUNG;
        sort(&mut r, 2, true);
        assert_eq!(order(&r), [4, 1, 7]);
        assert_eq!(choose((3, true), 3), (3, false));
        assert_eq!(choose((3, true), 0), (0, false));
        assert_eq!(choose((0, false), 5), (5, true));
    }

    #[test]
    fn cells() {
        let mut r = Row {
            e: entry(4, 1, b"Spin", 83_500, 300),
            cpu: 97,
        };
        let text = |r: &Row| (0..8).map(|c| cell(r, c)).collect::<Vec<_>>();
        assert_eq!(
            text(&r),
            [
                &b"Spin"[..],
                b"4",
                b"Running",
                b"97%",
                b"1:23",
                b"1.1 MiB",
                b"0",
                b"0"
            ]
        );
        r.e.flags = procs::HUNG;
        r.e.state = procs::BLOCKED;
        let width = |s: &[u8]| s.len() as i64 * 8;
        assert_eq!(hung_name(r.e.name(), 176, width), b"Spin (not responding)");
        assert_eq!(
            hung_name(&[b'W'; 37], 176, width),
            b"WWWWW (not responding)"
        );
        assert_eq!(cell(&r, 2), b"Waiting");
        assert_eq!(bytes(0), b"0 KiB");
        assert_eq!(bytes(1), b"1 KiB");
        assert_eq!(bytes(3 << 30), b"3.0 GiB");
        assert_eq!(bytes(u64::MAX), b"17179869183.9 GiB");
        assert_eq!(free_of(3 << 20, 4 << 20), b"3.0 of 4.0 MiB free");
        assert_eq!(free_of(512 << 10, 4 << 30), b"512 KiB of 4.0 GiB free");
        assert_eq!(free_of(0, 0), b"0 of 0 KiB free");
    }

    #[test]
    fn end_rules() {
        let mut all = [
            entry(1, 0, b"Session", 0, 0),
            entry(4, 1, b"Spin", 0, 0),
            entry(6, 1, b"Tasks", 0, 0),
        ];
        // Without the supervisor's grant nothing may be ended.
        assert!(!may_end(&all, 6, &all[1]));
        all[2].flags = procs::MAY_END;
        assert!(may_end(&all, 6, &all[1]));
        assert!(!may_end(&all, 6, &all[2]), "itself");
        assert!(!may_end(&all, 6, &all[0]), "the supervisor");
        assert!(!may_end(&all, 9, &all[1]), "a viewer without a record");
        all[1].state = procs::ENDED;
        assert!(!may_end(&all, 6, &all[1]));
        all[1].state = procs::RUNNABLE;
        all[2].flags |= procs::CONFINED;
        assert!(!may_end(&all, 6, &all[1]));
        assert_eq!(ended(b"Spin", 0), b"Ended Spin");
        assert_eq!(
            ended(b"Spin", sys::E_RIGHTS),
            b"Cannot end Spin: not allowed"
        );
        assert_eq!(
            ended(b"Spin", sys::E_NOENT),
            b"Cannot end Spin: it has already ended"
        );
    }

    #[test]
    fn histories() {
        let mut h = History::default();
        for v in 0..HISTORY as u64 + 5 {
            h.push(v);
        }
        assert_eq!(h.0.len(), HISTORY);
        assert_eq!(h.0.front(), Some(&5));
        let bars: Vec<_> = h.bars(0, 10).collect();
        assert_eq!((bars[0], *bars.last().unwrap()), (0, 10));
        let mut cpu = History::default();
        cpu.push(50);
        assert_eq!(cpu.bars(100, 40).collect::<Vec<_>>(), [20]);
        assert_eq!(History::default().bars(0, 9).count(), 0);
        cpu.push(0);
        assert!(History(VecDeque::from([0, 0])).bars(0, 9).all(|b| b == 0));
    }
}
