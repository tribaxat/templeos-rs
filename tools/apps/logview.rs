//! GUI36. Browse one caller-visible snapshot at a time, newest first.
#![cfg_attr(not(test), no_std, no_main)]
#![allow(dead_code)]
extern crate alloc;

#[path = "../../klib/src/procs.rs"]
mod procs;
#[cfg(test)]
#[path = "../../klib/src/sys.rs"]
mod sys;
#[path = "../../klib/src/syslog.rs"]
mod syslog;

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
#[cfg(test)]
#[path = "../fixtures/gui36/events.rs"]
mod tos;
#[cfg(test)]
use desktop::{look, ui};
#[cfg(not(test))]
#[path = "../../desktop/src/ui.rs"]
mod ui;
use syslog::{Line, kind_name};

type Snapshot = Result<Vec<Line>, &'static str>;

fn decode(count: i64, buf: &[u8]) -> Snapshot {
    if count < 0 {
        return Err("Log unavailable");
    }
    // Call 48 returns a record count, not a byte count.
    let (mut lines, _, _) = syslog::parse(buf).ok_or("Malformed log")?;
    if lines.len() as i64 != count {
        return Err("Malformed log");
    }
    lines.reverse();
    Ok(lines)
}

fn matches(line: &Line, query: &[u8]) -> bool {
    query.is_empty()
        || [kind_name(line.kind).as_bytes(), &line.name, &line.text]
            .iter()
            .any(|s| {
                s.windows(query.len())
                    .any(|w| w.eq_ignore_ascii_case(query))
            })
}

fn page(total: usize, rows: usize, requested: usize) -> core::ops::Range<usize> {
    let last = total.saturating_sub(1) / rows;
    let start = requested.min(last) * rows;
    start..(start + rows).min(total)
}

fn refresh() -> Snapshot {
    let mut buf = alloc::vec![0; syslog::READ_MAX];
    decode(tos::log_read(&mut buf, 0), &buf)
}

fn main() -> u32 {
    use alloc::{format, vec};
    use tos::*;
    use ui::{Canvas, Rect, TextField};
    let (mut w, mut h) = (744usize, 388usize);
    let Ok(win) = window_create(w as u64, h as u64) else {
        return 1;
    };
    ui::load_theme(settings_get);
    // GUI8 window_set(WS_MIN): four buttons, a 112px field and six log rows.
    if sc(50, win, 1, 616, 228) < 0 {
        return 1;
    }
    window_title(win, b"System log");
    let mut look = look::Look::new(
        include_bytes!("../fonts/Sans.TTF"),
        include_bytes!("../fonts/Mono.TTF"),
    );
    let mut pixels = vec![ui::pal().bg; w * h];
    const BW: i64 = 116;
    let field = |width: usize| Rect::new(16, 12, width as i64 - 40 - 4 * BW, 32);
    let mut filter = TextField::new(field(w), 64);
    if let Some(query) = args().nth(1) {
        filter.insert(query);
    }
    let mut log = refresh();
    let mut index = 0usize;
    let mut pressed = false;
    loop {
        let cols = (w.saturating_sub(32) / 8).max(1);
        let rows = (h.saturating_sub(100) / 20).max(1);
        let lines = log.as_deref().unwrap_or_default();
        let found: Vec<_> = lines.iter().filter(|l| matches(l, filter.text())).collect();
        // Wrap the kernel line without dropping a long diagnostic's tail.
        let total = found
            .iter()
            .map(|l| 1 + l.text.len().div_ceil(cols))
            .sum::<usize>();
        let range = page(total, rows, index);
        index = range.start / rows;
        let status = match &log {
            Err(e) => format!("{e}  -  Enter to retry"),
            Ok(_) if lines.is_empty() => format!("No visible records"),
            Ok(_) if found.is_empty() => format!("No matches  -  Esc to clear"),
            Ok(_) => format!(
                "{} record{}    Page {} of {}",
                found.len(),
                if found.len() == 1 { "" } else { "s" },
                index + 1,
                total.div_ceil(rows)
            ),
        };
        pixels.fill(ui::pal().bg);
        let Some(c) = Canvas::new(&mut pixels, w) else {
            return 1;
        };
        let mut c = c.styled(&mut look, 1);
        let button = |i: i64| Rect::new(w as i64 - 16 - (4 - i) * BW, 12, BW - 4, 32);
        let buttons: [(u32, &[u8], bool); 4] = [
            (27, b"Esc   Clear", !filter.text().is_empty()),
            (10, b"Enter   Refresh", true),
            (ui::K_UP, b"Up   Newer", index > 0),
            (ui::K_DOWN, b"Down   Older", range.end < total),
        ];
        for (i, &(_, label, enabled)) in buttons.iter().enumerate() {
            ui::button(&mut c, button(i as i64), label, false, enabled);
        }
        filter.draw(&mut c, true);
        if filter.text().is_empty() {
            c.text(
                26,
                20,
                if w < 704 {
                    b"Filter"
                } else {
                    b"Filter by app, kind or text"
                },
                (w.saturating_sub(56 + 4 * BW as usize)) / 8,
                ui::pal().dim,
            );
        }
        c.text(16, 56, status.as_bytes(), cols, ui::pal().fg);
        c.fill(Rect::new(12, 84, w as i64 - 24, h as i64 - 96), ui::pal().field);
        let mut row = 0;
        for l in &found {
            let end = row + 1 + l.text.len().div_ceil(cols);
            if row >= range.end {
                break;
            }
            if end > range.start {
                let header = format!(
                    "#{}   {}   {}   PID {}",
                    l.seq,
                    kind_name(l.kind),
                    core::str::from_utf8(&l.name).unwrap_or("?"),
                    l.pid
                );
                for (i, text) in core::iter::once(header.as_bytes())
                    .chain(l.text.chunks(cols))
                    .enumerate()
                {
                    if range.contains(&(row + i)) {
                        let color = match (i, l.kind) {
                            (0, syslog::FAULT) => ui::pal().fault,
                            (0, _) => ui::pal().heading,
                            _ => ui::pal().fg,
                        };
                        c.mono(
                            16,
                            88 + 20 * (row + i - range.start) as i64,
                            text,
                            cols,
                            color,
                        );
                    }
                }
            }
            row = end;
        }
        // A shrink can invalidate this full-sized frame before its Resize
        // reaches us. Consume the queued events in order, never retry in place.
        let draw = window_draw(win, 0, 0, w as u32, &pixels);
        if draw >= 0 {
            debug(format!("logs page {} matches {}", index + 1, found.len()).as_bytes());
        } else if draw != E_INVAL {
            return 1;
        }
        let (code, mods) = loop {
            let ev = match window_event(win) {
                Ok(Some(ev)) => ev,
                Ok(None) if draw == E_INVAL => return 1,
                Ok(None) => {
                    wait_any(&[win]);
                    continue;
                }
                Err(_) => return 1,
            };
            match ev[0] {
                EV_CLOSE => return 0,
                EV_SETTINGS if ui::load_theme(settings_get) => break (0, 0),
                EV_RESIZE => {
                    (w, h) = (ev[1] as usize, ev[2] as usize);
                    // TextField scrolls on edits, not on rectangle assignment.
                    // Refit the current query when its available width changes.
                    if filter.r != field(w) {
                        let mut resized = TextField::new(field(w), 64);
                        resized.insert(filter.text());
                        filter = resized;
                    }
                    pixels.resize(w * h, ui::pal().bg);
                    index = 0;
                    break (0, 0);
                }
                EV_KEY => match ev[1] {
                    27 if filter.text().is_empty() => return 0,
                    code => break (code, ev[2]),
                },
                EV_POINTER => {
                    let (x, y) = (ev[1] as i32 as i64, ev[2] as i32 as i64);
                    filter.pointer(x, y, ev[3]);
                    let down = ev[3] & 1 != 0;
                    let click = down && !pressed;
                    pressed = down;
                    if click
                        && let Some(i) = (0..buttons.len())
                            .find(|&i| button(i as i64).contains(x, y) && buttons[i].2)
                    {
                        break (buttons[i].0, 0);
                    }
                    if down {
                        break (0, 0);
                    }
                }
                _ => {}
            }
        };
        match code {
            27 => {
                filter = TextField::new(filter.r, 64);
                index = 0;
            }
            10 => {
                log = refresh();
                index = 0;
            }
            ui::K_UP => index = index.saturating_sub(1),
            ui::K_DOWN if range.end < total => index += 1,
            _ if filter.key(code, mods) == ui::Edit::Changed => index = 0,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syslog::*;

    #[test]
    fn wrapped_snapshot_and_confinement() {
        let mut log = Log::new();
        log.push(7, FAULT, b"Lost", b"expired");
        for _ in 1..KEEP {
            log.push(2, DIAG, b"Probe", b"sample");
        }
        log.push(7, FAULT, b"Demo", b"vector 14");
        let read = |pid, confined, n| {
            decode(n, &log.read(pid, confined, 0, READ_MAX as u64).unwrap()).unwrap()
        };
        let all = read(2, false, KEEP as i64);
        assert_eq!((all[0].seq, all[KEEP - 1].seq), (KEEP as u64, 1));
        for query in [b"FAult".as_slice(), b"demo", b"TOR 14"] {
            assert_eq!(all.iter().filter(|l| matches(l, query)).count(), 1);
        }
        assert!(
            all.iter()
                .all(|l| matches(l, b"") && !matches(l, b"expired"))
        );
        assert_eq!(read(7, true, 1), all[..1]);
        assert!(read(9, true, 0).is_empty());
        assert!(
            read(2, true, KEEP as i64 - 1)
                .iter()
                .all(|l| !matches(l, b"fault"))
        );
    }

    #[test]
    fn page_edges_and_read_failures() {
        assert_eq!(page(0, 4, 9), 0..0);
        assert_eq!(page(8, 4, 2), 4..8);
        assert_eq!(page(9, 4, usize::MAX), 8..9);
        assert_eq!(page(9, 4, 0), 0..4);
        let buf = Log::new().read(1, false, 0, READ_MAX as u64).unwrap();
        assert_eq!(decode(1, &buf), Err("Malformed log"));
        assert_eq!(decode(0, &buf[..HEAD - 1]), Err("Malformed log"));
        assert_eq!(decode(sys::E_RIGHTS, &buf), Err("Log unavailable"));
        assert_eq!(decode(0, &buf), Ok(vec![]));
    }
}
