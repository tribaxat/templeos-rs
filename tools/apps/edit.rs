//! AD12 editor. Ctrl+O opens a file, Ctrl+Shift+S saves under another name, Ctrl+F finds and
//! replaces (GUI35).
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
use ui::{Canvas, Dialog, DialogKind, Edit, Rect, Reply, TextField};

/// The window's size at start.
const W: usize = 640;
const H: usize = 400;
/// A listing's bytes at most, as in `files.rs`.
const LIST_MAX: usize = 2 * 4096 * 39;
const ESC: u32 = 0x1B;
/// Bytes of a file the editor opens: within 65,537 lines for the five-digit gutter, below the
/// file service's `FILE_MAX`.
const TEXT_MAX: usize = 64 << 10;

/// Bytes of a find or replacement pattern.
const PATTERN_MAX: usize = 256;
/// The find bar's height below the text.
const BAR_H: i64 = 32;
/// The width of a field's label in the find bar.
const LABEL_W: i64 = 64;

/// The find bar of Ctrl+F: what Enter finds, what Enter in the second field replaces it with,
/// and which of the two fields, or the text (2), has the keys.
struct Bar {
    find: TextField,
    with: TextField,
    focus: usize,
}

struct Project {
    root: Vec<u8>,
    quick: bool,
    field: TextField,
    pending: Vec<(Vec<u8>, bool)>,
    hits: edit::Results,
    list: ui::List,
    partial: bool,
}

impl Project {
    // Do one service entry between event polls so Esc can interrupt traversal.
    fn advance(&mut self) {
        let Some((path, dir)) = self.pending.pop() else {
            return;
        };
        let query = self.field.text();
        if dir {
            let mut buf = vec![0; LIST_MAX];
            let n = dir_list(service(&path), &mut buf);
            if n < 0 {
                self.partial = true;
                return;
            }
            let start = self.pending.len();
            for entry in buf[..n as usize].split(|&b| b == 0).filter(|e| e.len() > 1) {
                if self.pending.len() == 8192 {
                    self.partial = true;
                    break;
                }
                let child = join(&path, &entry[1..]);
                self.pending.push((child, entry[0] == b'd'));
            }
            self.pending[start..].sort_unstable_by(|a, b| b.cmp(a));
        } else {
            if self.quick
                && !query.is_empty()
                && !path[self.root.len() + 1..]
                    .windows(query.len())
                    .any(|s| s == query)
            {
                return;
            }
            let Ok(mut bytes) = read_file(service(&path), TEXT_MAX) else {
                self.partial = true;
                return;
            };
            bytes.shrink_to_fit();
            if !self.hits.add(&path, bytes, (!self.quick).then_some(query)) {
                self.partial = true;
                self.pending.clear();
            }
        }
    }

    fn finish(&mut self) -> Vec<u8> {
        self.list.set_items(
            self.hits
                .rows
                .iter()
                .map(|hit| {
                    let name = &hit.path[self.root.len() + 1..];
                    if self.quick {
                        name.to_vec()
                    } else {
                        [
                            alloc::format!("{}:{}  ", hit.line, hit.col).as_bytes(),
                            name,
                        ]
                        .concat()
                    }
                })
                .collect(),
        );
        let suffix = if self.partial { " (partial)" } else { "" };
        let count = self.hits.rows.len();
        let noun = if count == 1 { "result" } else { "results" };
        alloc::format!("{count} {noun}{suffix}   Up/Down select   Enter open   Esc cancel")
            .into_bytes()
    }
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
    bar: Option<Bar>,
    project: Option<Project>,
    /// Whether the left button is held, so that only its press moves the focus.
    pressed: bool,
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

/// The clipboard's actions of a find bar field, as `App::clipboard` does them for the text.
fn field_clipboard(f: &mut TextField, e: Edit) {
    match e {
        Edit::Copy(b) => {
            clip_set(&b);
        }
        Edit::Cut(b) if clip_set(&b) == 0 => {
            f.delete_selection();
        }
        Edit::Paste => {
            let mut buf = vec![0u8; CLIP_MAX];
            let n = clip_get(&mut buf);
            if n > 0 {
                f.insert(&buf[..(n as usize).min(buf.len())]);
            }
        }
        _ => {}
    }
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
        self.layout();
    }

    /// The text area above the status line, and the find bar between them while it is open.
    fn layout(&mut self) {
        let (w, h) = (self.size.0 as i64, self.size.1 as i64);
        let bar = if self.bar.is_some() { BAR_H } else { 0 };
        self.area.r = Rect::new(4, 24, w - 8, h - 48 - bar);
        if let Some(p) = &mut self.project {
            p.field.r = Rect::new(4, 24, w - 8, 28);
            p.list.r = Rect::new(4, 56, w - 8, (h - 80).max(0));
            if let Some(i) = p.list.selected() {
                p.list.select(i);
            }
        }
        if let Some(b) = &mut self.bar {
            // A window may shrink to 16 pixels (klib::win::MIN_W): a field then has no width.
            let (y, half) = (h - 24 - BAR_H + 2, w / 2);
            let fw = (half - 6 - LABEL_W).max(0);
            b.find.r = Rect::new(4 + LABEL_W, y, fw, 28);
            b.with.r = Rect::new(half + 2 + LABEL_W, y, fw, 28);
        }
    }

    /// Enter in the find bar: the next match from the find field, or from the replacement
    /// field every match replaced as one change. A refusal changes nothing and says why.
    fn find_or_replace(&mut self) {
        let Some(b) = &self.bar else {
            return;
        };
        let (pat, with, replace) = (b.find.text().to_vec(), b.with.text().to_vec(), b.focus == 1);
        if replace {
            match self.area.replace_all(&pat, &with) {
                Ok(n) => self.say(&[b"replaced ", &num(n as i64)]),
                Err(why) => self.say(&[b"replace: ", why, b" ", &pat]),
            }
        } else {
            match self.area.find_next(&pat) {
                Ok((l, c)) => self.say(&[b"found ", &num(l as i64), b":", &num(c as i64)]),
                Err(why) => self.say(&[b"find: ", why, b" ", &pat]),
            }
        }
    }

    /// The pointer: the find bar's fields and the text, and a press focuses the one under it.
    fn pointer(&mut self, x: i64, y: i64, buttons: u32) {
        if self.project.is_some() {
            return;
        }
        let first = buttons & 1 != 0 && !self.pressed;
        self.pressed = buttons & 1 != 0;
        self.area.pointer(x, y, buttons);
        if let Some(b) = &mut self.bar {
            b.find.pointer(x, y, buttons);
            b.with.pointer(x, y, buttons);
            if first {
                let hit = [b.find.r, b.with.r, self.area.r];
                if let Some(i) = hit.iter().position(|r| r.contains(x, y)) {
                    b.focus = i;
                }
            }
        }
    }

    /// A child is live only inside this call. Never act on a reply after a failed close.
    fn modal(&mut self, title: &[u8], mut d: Dialog) -> Reply {
        self.pointer(0, 0, 0);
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
            let mut repaint = false;
            while let Some(ev) = window_event(self.h)? {
                match ev[0] {
                    EV_RESIZE => self.resize(ev[1] as usize, ev[2] as usize),
                    EV_FOCUS => self.active = ev[1] == 1,
                    EV_SETTINGS => {
                        repaint |= ui::load_theme(settings_get);
                    }
                    _ => {}
                }
            }
            if repaint {
                self.draw();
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
            px.resize((w * h) as usize, ui::pal().bg);
            px.fill(ui::pal().bg);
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
        self.open_checked(path, line, col, create, None);
    }

    fn open_checked(
        &mut self,
        path: Vec<u8>,
        line: u32,
        col: u32,
        create: bool,
        hit: Option<&edit::Hit>,
    ) {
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
        if hit.is_some_and(|h| !h.current(data.as_deref())) {
            return self.say(&[b"Result changed, search again: ", &path]);
        }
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

    fn project_start(&mut self, quick: bool) {
        let dir = if self.path.is_empty() {
            self.cwd.clone()
        } else {
            parent(&self.path)
        };
        let root = service(&dir)
            .split(|&b| b == b'/')
            .next()
            .unwrap_or_default();
        if root.is_empty() {
            return self.say(&[b"Open a project file first"]);
        }
        let r = Rect::new(0, 0, 0, 0);
        self.project = Some(Project {
            root: join(b"/", root),
            quick,
            field: TextField::new(r, PATTERN_MAX),
            pending: Vec::new(),
            hits: edit::Results::default(),
            list: ui::List::new(r, Vec::new()),
            partial: false,
        });
        self.layout();
        self.say(&[b"Enter search   Esc cancel"]);
    }

    fn project_key(&mut self, code: u32, mods: u32) {
        let Some(mut p) = self.project.take() else {
            return;
        };
        if code == ESC {
            return self.say(&[b"Project search cancelled"]);
        }
        if matches!(code, ui::K_UP | ui::K_DOWN) {
            p.list.key(code);
        } else if code == 10 {
            if let Some(i) = p.list.selected() {
                let hit = &p.hits.rows[i];
                return self.open_checked(
                    hit.path.clone(),
                    hit.line as u32,
                    hit.col as u32,
                    false,
                    Some(hit),
                );
            }
            if p.pending.is_empty() && (p.quick || !p.field.text().is_empty()) {
                p.pending.push((p.root.clone(), true));
                p.partial = false;
                self.say(&[b"Searching...   Esc cancel"]);
            }
        } else {
            let old = p.field.text().to_vec();
            let e = p.field.key(code, mods);
            field_clipboard(&mut p.field, e);
            if old != p.field.text() {
                p.pending.clear();
                p.hits = edit::Results::default();
                p.list.set_items(Vec::new());
                self.status = b"Enter search   Esc cancel".to_vec();
            }
        }
        self.project = Some(p);
    }

    fn key(&mut self, code: u32, mods: u32) {
        if mods & (MOD_ALT | MOD_SUPER) != 0 {
            return;
        }
        let ctrl = mods & MOD_CTRL != 0;
        let shift = mods & MOD_SHIFT != 0;
        let letter = |c: u8| ctrl && code | 0x20 == u32::from(c);
        if self.project.is_some() {
            return self.project_key(code, mods);
        }
        if letter(b'p') || (shift && letter(b'f')) {
            return self.project_start(letter(b'p'));
        }
        if code == ESC && self.bar.take().is_some() {
            self.layout();
            return;
        }
        if code == ESC {
            if self.may_leave() {
                debug(b"bye");
                exit(0);
            }
            return;
        }
        if letter(b'o') {
            return self.choose(false);
        }
        if self.path.is_empty() {
            return;
        }
        if letter(b'f') {
            let field = || TextField::new(Rect::new(0, 0, 0, 0), PATTERN_MAX);
            let b = self.bar.get_or_insert_with(|| Bar {
                find: field(),
                with: field(),
                focus: 0,
            });
            b.focus = 0;
            return self.layout();
        }
        // The bar's fields take the keys but for the editor's commands.
        let command = b"zysg".iter().any(|&c| letter(c));
        if let Some(b) = self.bar.as_mut().filter(|b| b.focus < 2 && !command) {
            if code == 9 {
                b.focus ^= 1;
                return;
            }
            let field = if b.focus == 0 {
                &mut b.find
            } else {
                &mut b.with
            };
            return match field.key(code, mods) {
                Edit::Enter => self.find_or_replace(),
                e => field_clipboard(field, e),
            };
        }
        if letter(b's') {
            if shift {
                self.choose(true);
            } else {
                self.save(self.path.clone(), false);
            }
            return;
        }
        if letter(b'g') {
            return self.follow();
        }
        let undo = letter(b'z') && !shift;
        let redo = letter(b'y') || letter(b'z') && shift;
        match self.area.key(code, mods) {
            Edit::Changed if undo => self.say(&[b"undo"]),
            Edit::Changed if redo => self.say(&[b"redo"]),
            Edit::None if redo => self.say(&[b"nothing to redo"]),
            e => self.clipboard(e),
        }
    }
    fn draw(&mut self) {
        self.px.fill(ui::pal().bg);
        let (w, h) = self.size;
        let Some(c) = Canvas::new(&mut self.px, w) else {
            return;
        };
        let mut c = c.styled(&mut self.look, 1);
        let cols = (w / 8).saturating_sub(1);
        if let Some(p) = &self.project {
            let label: &[u8] = if p.quick {
                b"Quick open   "
            } else {
                b"Find in project   "
            };
            c.text(4, 4, &[label, &p.root].concat(), cols, ui::pal().fg);
            p.field.draw(&mut c, self.active);
            p.list
                .draw(&mut c, self.active && p.list.selected().is_some());
        } else {
            let live = self.active && !self.path.is_empty();
            let focus = self.bar.as_ref().map_or(2, |b| b.focus);
            self.area
                .draw_source(&mut c, live && focus == 2, self.path.ends_with(b".rs"));
            if let Some(b) = &self.bar {
                for (i, f, label) in [(0, &b.find, &b"Find"[..]), (1, &b.with, b"Replace")] {
                    let (x, y, _, _) = f.r.parts();
                    c.text(x - LABEL_W + 4, y + 6, label, 7, ui::pal().fg);
                    f.draw(&mut c, live && focus == i);
                }
            }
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
            c.text(4, 4, &title, cols, ui::pal().fg);
        }
        c.text(4, h as i64 - 22, &self.status, cols, ui::pal().fg);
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
    ui::load_theme(settings_get);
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
        area: TextArea::new(Rect::new(0, 0, 0, 0), TEXT_MAX),
        active: true,
        status: Vec::new(),
        bar: None,
        project: None,
        pressed: false,
    };
    app.layout();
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
    'events: loop {
        app.draw();
        let ev = loop {
            match window_event(h) {
                Ok(Some(ev)) => break ev,
                Ok(None) => {
                    if let Some(p) = app.project.as_mut().filter(|p| !p.pending.is_empty()) {
                        p.advance();
                        if p.pending.is_empty() {
                            let message = p.finish();
                            app.say(&[&message]);
                            continue 'events;
                        }
                        continue;
                    }
                    wait_any(&[h]); // until an event is queued (GUI11)
                }
                Err(_) => return 1,
            }
        };
        match ev[0] {
            EV_KEY => app.key(ev[1], ev[2]),
            EV_POINTER => app.pointer(i64::from(ev[1] as i32), i64::from(ev[2] as i32), ev[3]),
            EV_WHEEL => {
                let (x, y, dz) = (
                    i64::from(ev[1] as i32),
                    i64::from(ev[2] as i32),
                    ev[3] as i32,
                );
                if app.project.is_none() && app.area.r.contains(x, y) {
                    app.area.wheel(dz);
                }
            }
            EV_FOCUS => app.active = ev[1] == 1,
            EV_RESIZE => app.resize(ev[1] as usize, ev[2] as usize),
            EV_CLOSE => app.key(ESC, 0),
            EV_SETTINGS => {
                ui::load_theme(settings_get);
            }
            _ => {}
        }
    }
}
