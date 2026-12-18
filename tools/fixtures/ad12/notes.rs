//! AD12 application (#50), installed by `shell_sup.rs` as `Notes`, `Pad` and `Gone` and started
//! from the panel's launcher. It draws a 240 by 64 window with the shared widgets of
//! `desktop/src/ui.rs`, included with `#[path]` beside the SDK: a text field, a `Clear` button and a
//! disabled `Save` button, in that focus order (Tab, Shift+Tab; `Save` is skipped). The field's
//! Ctrl+C, Ctrl+X and Ctrl+V use the clipboard calls and log `copy <bytes>: <result>`,
//! `cut <bytes>: <result>` and `paste <length>`; Enter logs `text <field>`, `Clear` logs
//! `cleared`, and Esc logs `bye` and exits 0. Right after opening its window it logs
//! `clip at start <result>`, at each loss of the focus `clip in background <result>`, and after
//! its first Enter the refusals of `probe`. Every line is the kernel log's `proc <pid>: ...`.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../../klib/src/font.rs"]
mod font;
#[allow(dead_code)]
#[path = "../../../desktop/src/display.rs"]
mod display;
#[allow(dead_code)]
#[path = "../../../desktop/src/look.rs"]
mod look;
#[path = "../../sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../../desktop/src/ui.rs"]
mod ui;

use alloc::vec;
use alloc::vec::Vec;
use tos::*;
use ui::{Canvas, Edit, Rect, TextField};

// The SDK's copies of the key codes and modifier bits must be the ones the widgets match; this
// build, run by test_ad12_shell.py, checks them.
const _: () = assert!(
    K_UP == ui::K_UP
        && K_DOWN == ui::K_DOWN
        && K_LEFT == ui::K_LEFT
        && K_RIGHT == ui::K_RIGHT
        && MOD_SHIFT == ui::SHIFT
        && MOD_CTRL == ui::CTRL
        && MOD_ALT == ui::ALT
        && MOD_SUPER == ui::SUPER
);

const W: usize = 240;
const H: usize = 64;
/// The field, `Clear` and `Save`: only the first two take the focus.
const ENABLED: [bool; 3] = [true, true, false];

fn field_rect() -> Rect {
    Rect::new(8, 6, 224, 24)
}

fn clear_rect() -> Rect {
    Rect::new(8, 36, 72, 24)
}

fn save_rect() -> Rect {
    Rect::new(88, 36, 72, 24)
}

struct App {
    h: u64,
    field: TextField,
    focus: usize,
    /// Whether the window has the focus: widgets show theirs only then.
    active: bool,
    buttons: u32,
    probed: bool,
    look: look::Look,
}

/// An address in the kernel half, which no call may read or write for a process.
const KERNEL_HALF: u64 = 0xFFFF_8000_0000_1000;

/// With its window focused and used, and the clipboard holding bytes: a kernel-half buffer
/// to `clip_get` and `clip_set` and 64 KiB + 1 bytes to `clip_set` are refused, and the
/// clipboard keeps its length. Logs `probe <get> <set> <big> <len>`.
fn probe() {
    let get = sc(29, KERNEL_HALF, 8, 0, 0);
    let set = sc(28, KERNEL_HALF, 8, 0, 0);
    let big = clip_set(&vec![b'x'; CLIP_MAX + 1]);
    let len = clip_get(&mut [0u8; 8]);
    let r: Vec<Vec<u8>> = [get, set, big, len].iter().map(|&v| num(v)).collect();
    log(b"probe ", &r.join(&b' '), b"");
}

/// `what` and `bytes` as one log line.
fn log(what: &[u8], bytes: &[u8], tail: &[u8]) {
    debug(&[what, bytes, tail].concat());
}

fn num(v: i64) -> Vec<u8> {
    alloc::format!("{v}").into_bytes()
}

impl App {
    fn draw(&mut self) {
        let mut px = vec![ui::BG; W * H];
        let Some(mut c) = Canvas::new(&mut px, W).map(|c| c.styled(&mut self.look, 1)) else {
            return;
        };
        let f = |i: usize| self.active && self.focus == i;
        self.field.draw(&mut c, f(0));
        ui::button(&mut c, clear_rect(), b"Clear", f(1), true);
        ui::button(&mut c, save_rect(), b"Save", f(2), false);
        window_draw(self.h, 0, 0, W as u32, &px);
    }

    fn clear(&mut self) {
        self.field = TextField::new(field_rect(), 64);
        debug(b"cleared");
    }

    fn key(&mut self, code: u32, mods: u32) {
        // GUI7: four copies fill the desk. The field identifies each set of documents.
        if mods == MOD_CTRL && code == u32::from(b't') {
            let name = self.field.text();
            for (i, title) in [b"Draft" as &[u8], b"Plan", b"Review", b"Summary"]
                .iter()
                .enumerate()
            {
                let h = if i == 0 {
                    self.h
                } else {
                    let Ok(h) = window_create(228, 48) else {
                        exit(2)
                    };
                    window_draw(h, 0, 0, 228, &vec![ui::BG; 228 * 48]);
                    h
                };
                let label = [name, b" ", title, b" - meeting notes"].concat();
                if window_title(h, &label) != 0 || window_title(h, &[b'x'; 65]) != E_INVAL {
                    exit(3);
                }
            }
            log(
                b"fifth window ",
                &num(window_create(1, 1).err().unwrap_or(0)),
                b"",
            );
            return;
        }
        if code == u32::from(b'\t') {
            self.focus = ui::next_focus(self.focus, &ENABLED, mods & MOD_SHIFT != 0);
            return;
        }
        if code == 0x1B {
            debug(b"bye");
            exit(0);
        }
        if self.focus == 1 {
            if ui::activates(code) {
                self.clear();
            }
            return;
        }
        match self.field.key(code, mods) {
            Edit::Copy(b) => log(b"copy ", &b, &[b": ", &num(clip_set(&b))[..]].concat()),
            Edit::Cut(b) => {
                let r = clip_set(&b);
                if r == 0 {
                    self.field.delete_selection();
                }
                log(b"cut ", &b, &[b": ", &num(r)[..]].concat());
            }
            Edit::Paste => {
                let mut buf = [0u8; 256];
                let n = clip_get(&mut buf);
                if n > 0 {
                    self.field.insert(&buf[..(n as usize).min(buf.len())]);
                }
                log(b"paste ", &num(n), b"");
            }
            Edit::Enter => {
                log(b"text ", self.field.text(), b"");
                if !self.probed {
                    self.probed = true;
                    probe();
                }
            }
            Edit::None | Edit::Changed => {}
        }
    }

    fn pointer(&mut self, x: i64, y: i64, buttons: u32) {
        let pressed = buttons & 1 != 0 && self.buttons & 1 == 0;
        self.buttons = buttons;
        self.field.pointer(x, y, buttons);
        if pressed {
            if field_rect().contains(x, y) {
                self.focus = 0;
            } else if clear_rect().contains(x, y) {
                self.focus = 1;
                self.clear();
            }
        }
    }
}

fn main() -> u32 {
    let Ok(h) = window_create(W as u64, H as u64) else {
        return 1;
    };
    let mut app = App {
        h,
        field: TextField::new(field_rect(), 64),
        focus: 0,
        active: true,
        buttons: 0,
        probed: false,
        look: look::Look::new(
            include_bytes!("../../fonts/Sans.TTF"),
            include_bytes!("../../fonts/Mono.TTF"),
        ),
    };
    app.draw();
    // The window has the focus, but the user has not used it yet: no clipboard (E_RIGHTS).
    log(b"clip at start ", &num(clip_get(&mut [0u8; 8])), b"");
    loop {
        let ev = match window_event(h) {
            Ok(Some(ev)) => ev,
            Ok(None) => {
                wait_any(&[h]);
                continue;
            }
            Err(_) => return 1,
        };
        match ev[0] {
            EV_CLOSE => {
                debug(b"close requested");
                return 0;
            }
            EV_KEY => app.key(ev[1], ev[2]),
            EV_POINTER => app.pointer(i64::from(ev[1] as i32), i64::from(ev[2] as i32), ev[3]),
            EV_FOCUS => {
                app.active = ev[1] == 1;
                if !app.active {
                    // Another window or the shell has the focus: no clipboard here.
                    log(b"clip in background ", &num(clip_get(&mut [0u8; 8])), b"");
                }
            }
            _ => {}
        }
        app.draw();
    }
}
