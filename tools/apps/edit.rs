//! AD12 editor. Ctrl+O opens a file, Ctrl+Shift+S saves under another name.
//! File selection, messages and destructive choices use one WS_MODAL child at a time.
#![no_std]
#![no_main]
extern crate alloc;

#[allow(dead_code)]
#[path = "../../klib/src/display.rs"]
mod display;
#[allow(dead_code)]
#[path = "../../klib/src/edit.rs"]
mod edit;
#[path = "../../klib/src/font.rs"]
mod font;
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
use ui::{Canvas, Dialog, DialogKind, Edit, Rect, Reply};

/// The window's size at start.
const W: usize = 640;
const H: usize = 400;
/// A listing's bytes at most, as in `files.rs`.
const LIST_MAX: usize = 2 * 4096 * 39;
const ESC: u32 = 0x1B;
/// Bytes of a file the editor opens: within 65,537 lines for the five-digit gutter, below the
/// file service's `FILE_MAX`.
const TEXT_MAX: usize = 64 << 10;

fn area_rect(w: usize, h: usize) -> Rect {
    Rect::new(4, 24, w as i64 - 8, h as i64 - 48)
}
struct App {
    h: u64,
    /// The content's width and height, and its pixels.
    size: (usize, usize),
    px: Vec<u32>,
    look: Look,
    cwd: Vec<u8>,
    path: Vec<u8>,
    original: Option<Vec<u8>>,
    area: TextArea,
    active: bool,
    status: Vec<u8>,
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

/// Read the current file without treating service errors as a missing target.
fn snapshot(path: &[u8]) -> Result<Option<Vec<u8>>, i64> {
    match read_file(service(path), TEXT_MAX) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(E_NOENT) => Ok(None),
        Err(e) => Err(e),
    }
}

impl App {
    fn say(&mut self, parts: &[&[u8]]) {
        self.status = parts.concat();
        debug(&self.status);
    }

    fn error(&mut self, parts: &[&[u8]]) {
        self.say(parts);
        self.modal(
            b"Edit - Error",
            Dialog::new(DialogKind::Message, self.status.clone(), Vec::new()),
        );
    }

    fn resize(&mut self, w: usize, h: usize) {
        self.size = (w, h);
        self.px = vec![0; w * h];
        self.area.r = area_rect(w, h);
    }

    /// A child is live only inside this call. Never act on a reply after a failed close.
    fn modal(&mut self, title: &[u8], mut d: Dialog) -> Reply {
        self.area.pointer(0, 0, 0);
        self.active = false;
        self.draw();
        let (w, h) = d.size();
        let (pw, ph) = self.size;
        let rect = [
            ((pw as i32 - w as i32) / 2).max(0),
            ((ph as i32 - h as i32) / 2 - 12).max(0),
            w as i32,
            h as i32,
        ];
        let Ok(child) = window_child(self.h, WS_MODAL, rect) else {
            self.active = true;
            self.say(&[b"cannot open dialog"]);
            return Reply::Cancel;
        };
        let result = self.run_dialog(child, title, &mut d);
        let closed = close(child);
        if closed != 0 || result.is_err() {
            self.say(&[b"dialog unavailable"]);
            return Reply::Cancel;
        }
        result.unwrap_or(Reply::Cancel)
    }

    fn run_dialog(&mut self, child: u64, title: &[u8], d: &mut Dialog) -> Result<Reply, i64> {
        if window_title(child, title) < 0 {
            return Err(E_BADHANDLE);
        }
        let mut px = Vec::new();
        let mut rejected_size = false;
        loop {
            // Drain pre-modal parent input. Preserve geometry and focus, never replay a close.
            while let Some(ev) = window_event(self.h)? {
                match ev[0] {
                    EV_RESIZE => self.resize(ev[1] as usize, ev[2] as usize),
                    EV_FOCUS => self.active = ev[1] == 1,
                    _ => {}
                }
            }
            // A wake can mean the surface has already shrunk. Apply queued
            // events in order before sizing the frame, including repeated resizes.
            while let Some(ev) = window_event(child)? {
                let reply = match ev[0] {
                    EV_KEY => d.key(ev[1], ev[2]),
                    EV_POINTER => d.pointer(ev[1] as i32 as i64, ev[2] as i32 as i64, ev[3]),
                    EV_CLOSE => Some(Reply::Cancel),
                    EV_RESIZE => {
                        d.layout(ev[1] as i64, ev[2] as i64);
                        rejected_size = false;
                        None
                    }
                    EV_WHEEL => {
                        d.wheel(ev[3] as i32);
                        None
                    }
                    _ => None,
                };
                if let Some(r) = reply {
                    return Ok(r);
                }
            }
            if rejected_size {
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
                // A shrink can race the draw itself. Retry only if the next
                // drain actually delivers a resize. Never wait on a bad frame.
                rejected_size = true;
                continue;
            }
            if drawn < 0 {
                return Err(drawn);
            }
            let r = wait_any(&[child, self.h]);
            if r < 0 {
                return Err(r);
            }
        }
    }

    fn choose(&mut self, save: bool) {
        let mut dir = if self.path.is_empty() {
            self.cwd.clone()
        } else {
            parent(&self.path)
        };
        loop {
            let mut buf = vec![0u8; LIST_MAX];
            let n = dir_list(service(&dir), &mut buf);
            if n < 0 {
                return self.error(&[b"cannot list ", &dir, b": ", class(n)]);
            }
            let mut rows: Vec<Vec<u8>> = buf[..n as usize]
                .split(|&c| c == 0)
                .filter(|e| !e.is_empty())
                .map(|e| {
                    let mut name = e[1..].to_vec();
                    if e[0] == b'd' {
                        name.push(b'/');
                    }
                    name
                })
                .collect();
            rows.sort_by(|a, b| b.ends_with(b"/").cmp(&a.ends_with(b"/")).then(a.cmp(b)));
            if dir != b"/" {
                rows.insert(0, b"../".to_vec());
            }
            let (title, kind): (&[u8], _) = if save {
                (b"Save As", DialogKind::SaveAs)
            } else {
                (b"Open", DialogKind::Open)
            };
            let Reply::Path(name) = self.modal(title, Dialog::new(kind, dir.clone(), rows)) else {
                return;
            };
            let target = join(&dir, &name);
            if name.ends_with(b"/") || name == b".." || name == b"." {
                dir = target;
                continue;
            }
            if save {
                self.save(target, true);
            } else {
                self.open(target, 1, 1, false);
            }
            return;
        }
    }

    fn set_path(&mut self, path: Vec<u8>) {
        let keep = path.len().saturating_sub(TITLE_MAX - 7);
        if window_title(self.h, &[&path[keep..], b" - Edit"].concat()) < 0 {
            debug(b"title failed");
        }
        self.path = path;
    }

    fn open(&mut self, path: Vec<u8>, line: u32, col: u32, create: bool) {
        if !self.may_leave() {
            return;
        }
        let data = match snapshot(&path) {
            Ok(None) if !create => {
                return self.error(&[b"cannot open ", &path, b": ", class(E_NOENT)]);
            }
            Ok(data) => data,
            Err(e) => return self.error(&[b"cannot open ", &path, b": ", class(e)]),
        };
        if !self.area.load(data.clone().unwrap_or_default()) {
            return self.error(&[b"cannot open ", &path, b": ", class(E_LIMIT)]);
        }
        self.original = data;
        self.area.goto(line as usize, col as usize);
        self.set_path(path.clone());
        if self.original.is_none() {
            return self.say(&[b"new ", &path]);
        }
        let (l, c) = self.area.position();
        self.say(&[
            b"open ",
            &path,
            b" line ",
            &num(l as i64),
            b" col ",
            &num(c as i64),
        ]);
    }

    fn may_leave(&mut self) -> bool {
        if !self.area.modified() {
            return true;
        }
        let p = self.path.clone();
        self.say(&[b"unsaved ", &p]);
        let prompt = [&b"Save changes to "[..], &p, b"?"].concat();
        match self.modal(
            b"Unsaved changes",
            Dialog::new(DialogKind::Unsaved, prompt, Vec::new()),
        ) {
            Reply::Accept => self.save(p, false),
            Reply::Discard => true,
            _ => false,
        }
    }

    fn save(&mut self, p: Vec<u8>, save_as: bool) -> bool {
        let result = self.write_target(&p, save_as);
        match result {
            Ok(true) => {
                self.set_path(p.clone());
                self.original = Some(self.area.text().to_vec());
                self.area.mark_saved();
                self.say(&[
                    b"saved ",
                    &p,
                    b" ",
                    &num(self.area.text().len() as i64),
                    b" bytes",
                ]);
                true
            }
            Ok(false) => false,
            Err(e) => {
                self.error(&[b"save failed ", &p, b": ", class(e)]);
                false
            }
        }
    }

    fn write_target(&mut self, p: &[u8], save_as: bool) -> Result<bool, i64> {
        if save_as {
            match open(service(p), OPEN_READ) {
                Ok(h) => {
                    let prompt = [&b"Replace "[..], p, b"?"].concat();
                    let reply = self.modal(
                        b"Replace file",
                        Dialog::new(DialogKind::Confirm(b"Replace"), prompt, Vec::new()),
                    );
                    let probe = read_at(h, 0, &mut [0]);
                    close(h);
                    if reply != Reply::Accept {
                        return Ok(false);
                    }
                    if probe < 0 {
                        return Err(probe);
                    }
                    // An empty handle can report EOF before AD7 checks its identity.
                    // Reopen through the same confined service and require an empty file.
                    if probe == 0 {
                        let current = open(service(p), OPEN_READ)?;
                        let n = read(current, &mut [0]);
                        close(current);
                        if n != 0 {
                            return Err(if n < 0 { n } else { E_IO });
                        }
                    }
                }
                Err(E_NOENT) => {}
                Err(e) => return Err(e),
            }
        } else if snapshot(p)? != self.original {
            return Err(E_IO);
        }
        match files_write(&[(service(p), self.area.text())]) {
            1 => Ok(true),
            e => Err(e),
        }
    }

    /// Opens the location at the start of the cursor's line.
    fn follow(&mut self) {
        let Some((path, line, col)) = location(self.area.current_line()) else {
            return self.say(&[b"no location"]);
        };
        let target = join(&parent(&self.path), path);
        self.open(target, line, col, false);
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
        if mods & (MOD_ALT | MOD_SUPER) != 0 {
            return;
        }
        let ctrl = mods & MOD_CTRL != 0;
        if code == ESC {
            if self.may_leave() {
                debug(b"bye");
                exit(0);
            }
            return;
        }
        if ctrl && code | 0x20 == u32::from(b'o') {
            return self.choose(false);
        }
        if self.path.is_empty() {
            return;
        }
        if ctrl && code | 0x20 == u32::from(b's') {
            if mods & MOD_SHIFT != 0 {
                self.choose(true);
            } else {
                self.save(self.path.clone(), false);
            }
            return;
        }
        if ctrl && code | 0x20 == u32::from(b'g') {
            return self.follow();
        }
        let undo = ctrl && code | 0x20 == u32::from(b'z');
        match self.area.key(code, mods) {
            Edit::Changed if undo => self.say(&[b"undo"]),
            e => self.clipboard(e),
        }
    }
    fn draw(&mut self) {
        self.px.fill(ui::BG);
        let (w, h) = self.size;
        let Some(c) = Canvas::new(&mut self.px, w) else {
            return;
        };
        let mut c = c.styled(&mut self.look, 1);
        self.area.draw(&mut c, self.active && !self.path.is_empty());
        let cols = (w / 8).saturating_sub(1);
        let (l, col) = self.area.position();
        let title = if self.path.is_empty() {
            b"Ctrl+O  Open a file".to_vec()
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
        c.text(4, 4, &title, cols, ui::FG);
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
        cwd: cwd.clone(),
        path: Vec::new(),
        original: None,
        area: TextArea::new(area_rect(W, H), TEXT_MAX),
        active: true,
        status: Vec::new(),
    };
    match args().nth(1) {
        Some(a) => {
            if let Some((p, l, c)) = location(a) {
                app.open(join(&cwd, p), l, c, true);
            } else {
                let target = join(&cwd, a);
                if dir_list(service(&target), &mut vec![0; LIST_MAX]) >= 0 {
                    app.cwd = target;
                    app.choose(false);
                } else {
                    app.open(target, 1, 1, true);
                }
            }
        }
        None => app.choose(false),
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
            EV_POINTER => app
                .area
                .pointer(i64::from(ev[1] as i32), i64::from(ev[2] as i32), ev[3]),
            EV_WHEEL => {
                let (x, y, dz) = (
                    i64::from(ev[1] as i32),
                    i64::from(ev[2] as i32),
                    ev[3] as i32,
                );
                if app.area.r.contains(x, y) {
                    app.area.wheel(dz);
                }
            }
            EV_FOCUS => app.active = ev[1] == 1,
            EV_RESIZE => app.resize(ev[1] as usize, ev[2] as usize),
            EV_CLOSE => app.key(ESC, 0),
            _ => {}
        }
    }
}
