//! The modern profile's editor and file browser, AD12 (#52, docs/AD12-Editor.md): one window
//! with a browser of the file service on the left and the editor `klib::edit::TextArea` on the
//! right, both from the shared widgets of `klib/src/ui.rs`, included with `#[path]` beside the
//! SDK. Paths map onto the file service as in the shell (AD9 "Version 1"): `/` is its
//! directory, `/<p>` a project or a file, `/<p>/<name>` a file of a project.
//!
//! Started with an argument `path[:line[:column]]`, it opens that file there, resolved against
//! its current directory; without one it browses that directory (`/` when the launcher started
//! it). Keys: Tab and Shift+Tab move the focus between the browser and the editor; in the
//! browser Up, Down and Enter (or a click) open a directory, `..` or a file; in the editor
//! Ctrl+S saves, Ctrl+G opens the source location at the start of the cursor's line (a
//! `grep -n` result or a compiler diagnostic, resolved against the file's directory), Ctrl+Z
//! undoes, and Ctrl+C, Ctrl+X and Ctrl+V use the clipboard. Esc, or a close request (the title
//! bar's button, Super+W, Alt+F4), ends it. Opening another file or Esc with unsaved changes
//! only warns; the same action again discards them.
//!
//! The status line shows what happened, and each message is also the kernel log's
//! `proc <pid>: <message>`: `open <path> line <l> col <c>`, `new <path>`, `saved <path> <n>
//! bytes`, `save failed <path>: <class>`, `no file to save`, `cannot open <path>: <class>`,
//! `cannot list <dir>: <class>`, `no location`, `unsaved <path>: again to discard`,
//! `copy <n>: <result>`, `cut <n>: <result>`, `paste <n>` (the bytes inserted), `paste refused:
//! <class>`, `undo` and `bye`; a refused draw logs `draw failed <result>`. The window follows
//! a resize (Alt+Shift+arrow): the browser and the editor are laid out to the new size.
#![no_std]
#![no_main]
extern crate alloc;

#[allow(dead_code)]
#[path = "../../klib/src/edit.rs"]
mod edit;
#[path = "../../klib/src/font.rs"]
mod font;
#[allow(dead_code)]
#[path = "../../klib/src/display.rs"]
mod display;
#[allow(dead_code)]
#[path = "../../klib/src/look.rs"]
mod look;
// Only `join` is used: the rest of the shell's parser is dead code here.
#[allow(dead_code)]
#[path = "../../klib/src/shell/mod.rs"]
mod shell;
#[path = "../sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../klib/src/ui.rs"]
mod ui;

use alloc::vec;
use alloc::vec::Vec;
use edit::{TextArea, location};
use look::Look;
use shell::expand::join;
use tos::*;
use ui::{Canvas, Edit, List, Rect};

/// The window's size at start.
const W: usize = 640;
const H: usize = 400;
/// A listing's bytes at most, as in `files.rs`.
const LIST_MAX: usize = 2 * 4096 * 39;
const ESC: u32 = 0x1B;
/// Bytes of a file the editor opens: within 65,537 lines for the five-digit gutter, below the
/// file service's `FILE_MAX`.
const TEXT_MAX: usize = 64 << 10;

fn list_rect(h: usize) -> Rect {
    Rect::new(4, 24, 160, h as i64 - 48)
}

fn area_rect(w: usize, h: usize) -> Rect {
    Rect::new(168, 24, w as i64 - 172, h as i64 - 48)
}

/// An action that would discard unsaved changes, held until it is asked for again.
#[derive(Clone, PartialEq)]
enum Discard {
    Quit,
    Open(Vec<u8>, u32, u32),
}

struct App {
    h: u64,
    /// The content's width and height, and its pixels.
    size: (usize, usize),
    px: Vec<u32>,
    look: Look,
    /// The directory the browser shows, an absolute path.
    dir: Vec<u8>,
    /// Its entries: the name and whether it is a directory; `..` first below `/`.
    entries: Vec<(Vec<u8>, bool)>,
    list: List,
    /// The open file, an absolute path; empty before one is opened.
    path: Vec<u8>,
    area: TextArea,
    /// 0 the browser, 1 the editor.
    focus: usize,
    active: bool,
    buttons: u32,
    status: Vec<u8>,
    pending: Option<Discard>,
}

/// The file service's name of an absolute path: without its leading `/`.
fn service(p: &[u8]) -> &[u8] {
    p.strip_prefix(b"/").unwrap_or(p)
}

/// The directory part of an absolute path.
fn parent(p: &[u8]) -> Vec<u8> {
    match p.iter().rposition(|&c| c == b'/') {
        Some(0) | None => b"/".to_vec(),
        Some(i) => p[..i].to_vec(),
    }
}

/// The error class of a service error, as `files.rs` prints it.
fn class(e: i64) -> &'static [u8] {
    match e {
        E_NOENT => b"not-found",
        E_EXIST => b"exists",
        E_INVAL => b"invalid-name",
        E_RIGHTS => b"permission-denied",
        E_LIMIT => b"io-error: over 64 KiB or out of resources",
        _ => b"io-error",
    }
}

fn num(v: i64) -> Vec<u8> {
    alloc::format!("{v}").into_bytes()
}

/// The whole content of the file `sp`.
fn slurp(sp: &[u8]) -> Result<Vec<u8>, i64> {
    read_file(sp, TEXT_MAX)
}

/// Replaces the file `sp` with `data`: on the disk at close, whole or not at all.
fn put(sp: &[u8], data: &[u8]) -> i64 {
    let h = match open(sp, OPEN_WRITE) {
        Ok(h) => h,
        Err(e) => return e,
    };
    let w = write(h, data);
    let c = close(h);
    if w < 0 { w } else { c }
}

impl App {
    fn say(&mut self, parts: &[&[u8]]) {
        self.status = parts.concat();
        debug(&self.status);
    }

    /// Lists `dir` in the browser: directories first, each in byte order; 0, or the error, and
    /// then the browser is unchanged.
    fn browse(&mut self, dir: Vec<u8>) -> i64 {
        let mut buf = vec![0u8; LIST_MAX];
        let n = dir_list(service(&dir), &mut buf);
        if n < 0 {
            return n;
        }
        let mut e: Vec<(Vec<u8>, bool)> = buf[..n as usize]
            .split(|&c| c == 0)
            .filter(|e| !e.is_empty())
            .map(|e| (e[1..].to_vec(), e[0] == b'd'))
            .collect();
        e.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        if dir != b"/" {
            e.insert(0, (b"..".to_vec(), true));
        }
        let rows = e
            .iter()
            .map(|(n, d)| {
                if *d {
                    [&n[..], b"/"].concat()
                } else {
                    n.clone()
                }
            })
            .collect();
        self.list = List::new(list_rect(self.size.1), rows);
        self.entries = e;
        self.dir = dir;
        0
    }

    /// `browse`, reporting a failure.
    fn browse_or_say(&mut self, dir: Vec<u8>) {
        let r = self.browse(dir.clone());
        if r < 0 {
            self.say(&[b"cannot list ", &dir, b": ", class(r)]);
        }
    }

    /// Lays the window out to its new content size.
    fn resize(&mut self, w: usize, h: usize) {
        self.size = (w, h);
        self.px = vec![0; w * h];
        self.list.r = list_rect(h);
        self.area.r = area_rect(w, h);
    }

    /// Opens the file `path` at `line` and `col` (from 1; 0 for the start), unless that drops
    /// unsaved changes the first time it is asked. With `create`, a missing file opens empty.
    fn open(&mut self, path: Vec<u8>, line: u32, col: u32, create: bool) {
        if self.guard(Discard::Open(path.clone(), line, col)) {
            return;
        }
        let (text, new) = match slurp(service(&path)) {
            Ok(t) => (t, false),
            Err(E_NOENT) if create => (Vec::new(), true),
            Err(e) => return self.say(&[b"cannot open ", &path, b": ", class(e)]),
        };
        if !self.area.load(text) {
            return self.say(&[b"cannot open ", &path, b": ", class(E_LIMIT)]);
        }
        self.area.goto(line as usize, col as usize);
        // The file in the window's title (GUI1), its end kept when the path is long.
        let keep = path.len().saturating_sub(TITLE_MAX - 7);
        if window_title(self.h, &[&path[keep..], b" - Edit"].concat()) < 0 {
            debug(b"title failed");
        }
        self.path = path;
        self.focus = 1;
        if new {
            let p = self.path.clone();
            return self.say(&[b"new ", &p]);
        }
        let (l, c) = self.area.position();
        let p = self.path.clone();
        self.say(&[
            b"open ",
            &p,
            b" line ",
            &num(l as i64),
            b" col ",
            &num(c as i64),
        ]);
    }

    /// Whether `d` must wait: the first time it would drop unsaved changes.
    fn guard(&mut self, d: Discard) -> bool {
        if !self.area.modified() || self.pending.as_ref() == Some(&d) {
            self.pending = None;
            return false;
        }
        self.pending = Some(d);
        let p = self.path.clone();
        self.say(&[b"unsaved ", &p, b": again to discard"]);
        true
    }

    fn save(&mut self) {
        if self.path.is_empty() {
            return self.say(&[b"no file to save"]);
        }
        let p = self.path.clone();
        let r = put(service(&p), self.area.text());
        if r < 0 {
            return self.say(&[b"save failed ", &p, b": ", class(r)]);
        }
        self.area.mark_saved();
        self.say(&[
            b"saved ",
            &p,
            b" ",
            &num(self.area.text().len() as i64),
            b" bytes",
        ]);
    }

    /// Opens the location at the start of the cursor's line.
    fn follow(&mut self) {
        let Some((path, line, col)) = location(self.area.current_line()) else {
            return self.say(&[b"no location"]);
        };
        let target = join(&parent(&self.path), path);
        self.open(target, line, col, false);
    }

    fn activate(&mut self, i: usize) {
        let Some((name, is_dir)) = self.entries.get(i).cloned() else {
            return;
        };
        let target = join(&self.dir, &name);
        if is_dir {
            self.pending = None;
            self.browse_or_say(target);
        } else {
            self.open(target, 1, 1, false);
        }
    }

    fn clipboard(&mut self, e: Edit) {
        match e {
            Edit::Copy(b) => {
                let r = clip_set(&b);
                self.say(&[b"copy ", &num(b.len() as i64), b": ", &num(r)]);
            }
            Edit::Cut(b) => {
                let r = clip_set(&b);
                if r == 0 {
                    self.area.delete_selection();
                }
                self.say(&[b"cut ", &num(b.len() as i64), b": ", &num(r)]);
            }
            Edit::Paste => {
                let mut buf = vec![0u8; CLIP_MAX];
                let n = clip_get(&mut buf);
                let kept = self.area.text().len() - self.area.selection().len();
                if n < 0 {
                    return self.say(&[b"paste refused: ", class(n)]);
                }
                if n == 0 || !self.area.insert(&buf[..(n as usize).min(buf.len())]) {
                    return self.say(&[b"paste refused: no text or no room"]);
                }
                let added = self.area.text().len() - kept;
                self.say(&[b"paste ", &num(added as i64)]);
            }
            _ => {}
        }
    }

    fn key(&mut self, code: u32, mods: u32) {
        let ctrl = mods & (MOD_CTRL | MOD_ALT) == MOD_CTRL;
        let pending = self.pending.take();
        if code == ESC {
            self.pending = pending;
            if self.guard(Discard::Quit) {
                return;
            }
            debug(b"bye");
            exit(0);
        }
        if code == u32::from(b'\t') {
            // The editor takes the focus only once a file is open.
            let enabled = [true, !self.path.is_empty()];
            self.focus = ui::next_focus(self.focus, &enabled, mods & MOD_SHIFT != 0);
            return;
        }
        if self.focus == 0 {
            // An Enter on the entry that was refused once asks again.
            self.pending = pending;
            match self.list.key(code) {
                Some(i) => self.activate(i),
                None => self.pending = None,
            }
            return;
        }
        if ctrl && code | 0x20 == u32::from(b's') {
            return self.save();
        }
        if ctrl && code | 0x20 == u32::from(b'g') {
            self.pending = pending;
            return self.follow();
        }
        let undo = ctrl && code | 0x20 == u32::from(b'z');
        match self.area.key(code, mods) {
            Edit::Changed if undo => self.say(&[b"undo"]),
            e => self.clipboard(e),
        }
    }

    fn pointer(&mut self, x: i64, y: i64, buttons: u32) {
        let pressed = buttons & 1 != 0 && self.buttons & 1 == 0;
        self.buttons = buttons;
        self.area.pointer(x, y, buttons);
        if pressed {
            // A click on the entry that was refused once asks again; any other withdraws it.
            if let Some(i) = self.list.click(x, y) {
                self.focus = 0;
                self.activate(i);
            } else {
                self.pending = None;
                if !self.path.is_empty() && self.area.r.contains(x, y) {
                    self.focus = 1;
                }
            }
        }
    }

    fn draw(&mut self) {
        self.px.fill(ui::BG);
        let (w, h) = self.size;
        let Some(c) = Canvas::new(&mut self.px, w) else {
            return;
        };
        let mut c = c.styled(&mut self.look, 1);
        let f = |i: usize| self.active && self.focus == i;
        self.list.draw(&mut c, f(0));
        self.area.draw(&mut c, f(1));
        let cols = (w / 8).saturating_sub(1);
        c.text(4, 4, &self.dir, 20, ui::DIM);
        let (l, col) = self.area.position();
        let title = if self.path.is_empty() {
            b"(no file)".to_vec()
        } else {
            let mark: &[u8] = if self.area.modified() { b" *" } else { b"" };
            [
                &self.path[..],
                mark,
                b"  ",
                &num(l as i64),
                b":",
                &num(col as i64),
            ]
            .concat()
        };
        c.text(170, 4, &title, cols.saturating_sub(22), ui::FG);
        c.text(4, h as i64 - 22, &self.status, cols, ui::FG);
        let r = window_draw(self.h, 0, 0, w as u32, &self.px);
        if r < 0 {
            debug(&[&b"draw failed "[..], &num(r)].concat());
        }
    }
}

fn main() -> u32 {
    let Ok(h) = window_create(W as u64, H as u64) else {
        return 1;
    };
    let cwd = cwd().unwrap_or(b"/").to_vec();
    let mut app = App {
        h,
        size: (W, H),
        px: vec![0; W * H],
        look: Look::new(
            include_bytes!("../fonts/Sans.TTF"),
            include_bytes!("../fonts/Mono.TTF"),
        ),
        dir: Vec::new(),
        entries: Vec::new(),
        list: List::new(list_rect(H), Vec::new()),
        path: Vec::new(),
        area: TextArea::new(area_rect(W, H), TEXT_MAX),
        focus: 0,
        active: true,
        buttons: 0,
        status: Vec::new(),
        pending: None,
    };
    match args().nth(1) {
        Some(a) => {
            // A plain path, or one with a line (and column) as a result or diagnostic gives it.
            // A directory is browsed.
            let (p, line, col) = match location(a) {
                Some((p, l, c)) => (p, l, c),
                None if app.browse(join(&cwd, a)) == 0 => (&b""[..], 0, 0),
                None => (a, 1, 1),
            };
            if !p.is_empty() {
                let target = join(&cwd, p);
                app.browse_or_say(parent(&target));
                app.open(target, line, col, true);
            }
        }
        None => app.browse_or_say(cwd),
    }
    loop {
        app.draw();
        let ev = loop {
            match window_event(h) {
                Ok(Some(ev)) => break ev,
                Ok(None) => {
                    wait_any(&[h]); // until an event is queued (GUI11)
                }
                Err(_) => return 1,
            }
        };
        match ev[0] {
            EV_KEY => app.key(ev[1], ev[2]),
            EV_POINTER => app.pointer(i64::from(ev[1] as i32), i64::from(ev[2] as i32), ev[3]),
            EV_WHEEL => {
                let (x, y, dz) = (i64::from(ev[1] as i32), i64::from(ev[2] as i32), ev[3] as i32);
                if app.list.r.contains(x, y) {
                    app.list.wheel(dz);
                } else if app.area.r.contains(x, y) {
                    app.area.wheel(dz);
                }
            }
            EV_FOCUS => app.active = ev[1] == 1,
            EV_RESIZE => app.resize(ev[1] as usize, ev[2] as usize),
            // As Esc: unsaved text is kept until the request comes again.
            EV_CLOSE => app.key(ESC, 0),
            _ => {}
        }
    }
}
