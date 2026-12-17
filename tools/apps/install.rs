//! Live Eve installer. Only the session supervisor can access the disks.
#![no_std]
#![no_main]
#![allow(dead_code)]
extern crate alloc;

#[path = "../../desktop/src/display.rs"]
mod display;
#[path = "../../klib/src/font.rs"]
mod font;
#[path = "../../desktop/src/look.rs"]
mod look;
#[path = "../sdk/tos.rs"]
mod tos;
#[path = "../../desktop/src/ui.rs"]
mod ui;

use alloc::{format, vec, vec::Vec};
use tos::*;
use ui::{Canvas, Rect};

fn main() -> u32 {
    let Ok(h) = window_create(620, 394) else {
        return 1;
    };
    ui::load_theme(settings_get);
    window_title(h, b"Install TempleOS");
    let mut input = [0; CHUNK];
    let n = stdin(&mut input);
    if n <= 0 {
        return 1;
    }
    let rows: Vec<_> = input[..n as usize]
        .split(|&b| b == b'\n')
        .filter(|r| !r.is_empty())
        .collect();
    for row in &rows {
        debug(row);
    }
    let mut look = look::Look::new(
        include_bytes!("../fonts/Sans.TTF"),
        include_bytes!("../fonts/Mono.TTF"),
    );
    let (mut w, mut height) = (620usize, 394usize);
    let mut pixels = vec![ui::pal().bg; w * height];
    let mut selected = None;
    let mut profile = 0u8;
    let mut pressed = false;
    let mut status = "Select a blank NVMe disk by number.";
    let mut done = false;
    loop {
        pixels.fill(ui::pal().bg);
        let Some(c) = Canvas::new(&mut pixels, w) else {
            return 1;
        };
        let mut c = c.styled(&mut look, 1);
        let cols = w.saturating_sub(32) / 8;
        c.text(16, 12, b"NVMe disks", cols, ui::pal().fg);
        let row_rect = |i: usize| Rect::new(16, 40 + 24 * i as i64, w as i64 - 32, 24);
        for (i, row) in rows.iter().enumerate() {
            let r = row_rect(i);
            c.fill(
                r,
                if selected == Some(i) {
                    ui::pal().sel
                } else {
                    ui::pal().field
                },
            );
            c.text(
                24,
                43 + 24 * i as i64,
                row,
                cols.saturating_sub(2),
                if row.ends_with(b"  blank") {
                    ui::pal().fg
                } else {
                    ui::pal().dim
                },
            );
        }
        let y = 56 + rows.len() as i64 * 24;
        c.text(16, y, b"Default desktop", cols, ui::pal().fg);
        let buttons: [(u8, &[u8], bool); 4] = [
            (b'a', b"A   Adam", selected.is_some()),
            (b'e', b"E   Eve", selected.is_some()),
            (b'y', b"Y   Install", profile != 0),
            (27, if done { b"Esc  Close" } else { b"Esc  Cancel" }, true),
        ];
        let rect = |i: usize| Rect::new(16 + 146 * i as i64, y + 28, 136, 32);
        for (i, &(_, label, enabled)) in buttons.iter().enumerate() {
            ui::button(
                &mut c,
                rect(i),
                label,
                i + 1 == profile as usize,
                enabled && (!done || i == 3),
            );
        }
        let message = if !done
            && let Some(i) = selected
            && profile != 0
        {
            format!(
                "Install on disk {} with {} as default? Y confirms.",
                i + 1,
                if profile == 1 { "Adam" } else { "Eve" }
            )
        } else {
            format!("{status}")
        };
        c.text(16, y + 76, message.as_bytes(), cols, ui::pal().fg);
        if window_draw(h, 0, 0, w as u32, &pixels) < 0 {
            return 1;
        }
        debug(message.as_bytes());
        let key = loop {
            let ev = match window_event(h) {
                Ok(Some(ev)) => ev,
                Ok(None) => {
                    wait_any(&[h]);
                    continue;
                }
                Err(_) => return 1,
            };
            match ev[0] {
                EV_CLOSE => return 0,
                EV_SETTINGS if ui::load_theme(settings_get) => break 0,
                EV_RESIZE => {
                    (w, height) = (ev[1] as usize, ev[2] as usize);
                    pixels.resize(w * height, ui::pal().bg);
                    break 0;
                }
                EV_KEY if ev[1] < 128 => break (ev[1] as u8).to_ascii_lowercase(),
                EV_POINTER => {
                    let down = ev[3] & 1 != 0;
                    let click = down && !pressed;
                    pressed = down;
                    if click {
                        let (x, y) = (ev[1] as i64, ev[2] as i64);
                        if let Some(i) = (0..rows.len()).find(|&i| row_rect(i).contains(x, y)) {
                            break b'1' + i as u8;
                        }
                        if let Some(i) = (0..4).find(|&i| rect(i).contains(x, y)) {
                            break buttons[i].0;
                        }
                    }
                }
                _ => {}
            }
        };
        if key == 27 {
            return 0;
        }
        if done {
            continue;
        }
        match key {
            b'1'..=b'9' => {
                let i = (key - b'1') as usize;
                selected = rows.get(i).filter(|r| r.ends_with(b"  blank")).map(|_| i);
                profile = 0;
                status = if selected.is_some() {
                    "Choose Adam or Eve."
                } else {
                    "Only a blank disk can be selected."
                };
            }
            b'a' | b'e' if selected.is_some() => profile = if key == b'a' { 1 } else { 2 },
            b'y' if profile != 0
                && let Some(i) = selected =>
            {
                let mut reply = [0; CHUNK];
                status = if stdout(&[i as u8, profile]) != 0 {
                    "Could not send install request."
                } else {
                    match (stdin(&mut reply), reply[0]) {
                        (1, 1) => "Installed. Remove live media and reboot.",
                        (1, 0) => "Install stopped. Check the system log.",
                        _ => "Install uncertain. Disk may have changed. Reboot and check.",
                    }
                };
                done = true;
            }
            _ => {}
        }
    }
}
