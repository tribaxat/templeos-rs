//! GUI31. Installed workspace browser. AD10 commands keep their own image.
#![no_std]
#![no_main]
#![allow(dead_code)]
extern crate alloc;
#[path = "../../klib/src/display.rs"]
mod display;
#[path = "../../klib/src/font.rs"]
mod font;
#[path = "../../klib/src/look.rs"]
mod look;
#[path = "../../klib/src/sys.rs"]
mod sys;
#[path = "../sdk/tos.rs"]
mod tos;
#[path = "../../klib/src/ui.rs"]
mod ui;
use alloc::{format, vec, vec::Vec};
use sys::{FileInfo, WORKSPACE, WS_COPY, WS_DELETE, WS_MKDIR, WS_MOVE, WS_STAT};
use tos::*;
use ui::{Canvas, Dialog, DialogKind, Rect, Reply, TextField};

const TOOLS: &[(u8, &[u8], i64)] = &[
    (b'u', b"Up", 46),
    (b'o', b"Open", 62),
    (b'n', b"New folder", 102),
    (b'c', b"Copy", 62),
    (b'm', b"Move", 62),
    (b'r', b"Rename", 78),
    (b'd', b"Delete", 74),
    (b'p', b"Properties", 98),
    (b'f', b"Refresh", 80),
];
const TOP: i64 = 104;
const ROW: i64 = 24;
fn buttons() -> impl Iterator<Item = (u8, &'static [u8], Rect)> {
    let mut x = 12;
    TOOLS.iter().map(move |&(key, label, w)| {
        let r = Rect::new(x, 42, w, 28);
        x += w + 5;
        (key, label, r)
    })
}
fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    if dir.is_empty() {
        name.to_vec()
    } else {
        [dir, b"/", name].concat()
    }
}
fn text(s: &[u8]) -> &str {
    core::str::from_utf8(s).unwrap_or("?")
}
fn stat(p: &[u8]) -> Result<FileInfo, i64> {
    let mut info = [0; 40];
    let r = sc(
        WORKSPACE,
        p.as_ptr() as u64,
        p.len() as u64,
        info.as_mut_ptr() as u64,
        WS_STAT,
    );
    if r < 0 { Err(r) } else { Ok(info) }
}
fn details(info: &FileInfo) -> (alloc::string::String, alloc::string::String) {
    let word = |i: usize| {
        let mut b = [0; 8];
        b.copy_from_slice(&info[i..i + 8]);
        u64::from_le_bytes(b)
    };
    let day = word(32);
    let date = if day == 0 {
        "Unknown".into()
    } else {
        format!("{:04}-{:02}-{:02}", day / 10000, day / 100 % 100, day % 100)
    };
    let size = if info[0] == 1 {
        "Folder".into()
    } else {
        format!("{} bytes", word(8))
    };
    (size, date)
}
struct Row {
    name: Vec<u8>,
    info: Option<FileInfo>,
}
struct App {
    win: u64,
    w: usize,
    h: usize,
    look: look::Look,
    px: Vec<u32>,
    pressed: bool,
    dir: Vec<u8>,
    rows: Vec<Row>,
    sel: usize,
    top: usize,
    status: Vec<u8>,
    input: Option<(u8, TextField)>,
}
impl App {
    fn visible(&self) -> usize {
        ((self.h as i64 - TOP - 42) / ROW).max(1) as usize
    }
    fn reveal(&mut self) {
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
        self.top = self
            .top
            .min(self.sel)
            .max((self.sel + 1).saturating_sub(self.visible()));
    }
    fn browse(&mut self, dir: Vec<u8>, focus: &[u8]) -> Result<(), i64> {
        let mut data = vec![0; 2 * 4096 * 39];
        let n = sc(
            WORKSPACE,
            dir.as_ptr() as u64,
            dir.len() as u64,
            data.as_mut_ptr() as u64,
            sys::WS_LIST | ((data.len() as u64) << 8),
        );
        if n < 0 {
            return Err(n);
        }
        let mut rows: Vec<Row> = data[..n as usize]
            .split(|&c| c == 0)
            .filter(|r| r.len() > 1)
            .map(|r| Row {
                name: r[1..].to_vec(),
                info: None,
            })
            .collect();
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        self.sel = rows.iter().position(|r| r.name == focus).unwrap_or(0);
        self.top = 0;
        self.rows = rows;
        self.dir = dir;
        self.reveal();
        self.status = format!(
            "{} items    |    Enter opens    Backspace goes up    Esc closes",
            self.rows.len()
        )
        .into_bytes();
        debug(format!("files list /{} {}", text(&self.dir), self.rows.len()).as_bytes());
        Ok(())
    }
    fn run(&mut self, key: u8, value: Option<&[u8]>) -> Result<(), i64> {
        let name = self
            .rows
            .get(self.sel)
            .map(|r| r.name.clone())
            .unwrap_or_default();
        if key == b'u' {
            let dir = self.dir.clone();
            let mut parts = dir.rsplitn(2, |&c| c == b'/');
            let old = parts.next().unwrap_or_default();
            return self.browse(parts.next().unwrap_or_default().to_vec(), old);
        }
        if key == b'f' {
            return self.browse(self.dir.clone(), &name);
        }
        if key != b'n' && name.is_empty() {
            return Err(E_NOENT);
        }
        if matches!(key, b'n' | b'c' | b'm' | b'r') && value.is_none() {
            self.input = Some((key, TextField::new(Rect::new(0, 0, 0, 0), 128)));
            return Ok(());
        }
        let path = join(&self.dir, &name);
        let mut dest = Vec::new();
        if let Some(s) = value {
            if s.is_empty() || matches!(key, b'n' | b'r') && s.contains(&b'/') {
                return Err(E_INVAL);
            }
            dest = if let Some(abs) = s.strip_prefix(b"/") {
                abs.to_vec()
            } else {
                join(&self.dir, s)
            };
            if dest.is_empty() || dest.len() > 75 {
                return Err(E_INVAL);
            }
        }
        let result = if key == b'n' {
            sc(
                WORKSPACE,
                dest.as_ptr() as u64,
                dest.len() as u64,
                0,
                WS_MKDIR,
            )
        } else {
            let info = self.rows[self.sel].info.ok_or(E_NOENT)?;
            if stat(&path)? != info {
                return Err(E_EXIST);
            }
            let (size, date) = details(&info);
            match key {
                b'o' if info[0] == 1 => return self.browse(path, b""),
                b'o' => {
                    let r = app_open(&path);
                    debug(format!("files open {} {r}", text(&path)).as_bytes());
                    self.status = match r {
                        0 => b"Opening file".to_vec(),
                        E_NOENT => b"No registered application for this file type".to_vec(),
                        _ => return Err(r),
                    };
                    return Ok(());
                }
                b'p' => {
                    debug(format!("files properties {} {size} {date}", text(&path)).as_bytes());
                    self.modal(Dialog::new(
                        DialogKind::Message,
                        format!("/{}\n{size}\nModified  {date}", text(&path)).into_bytes(),
                        Vec::new(),
                    ));
                    return Ok(());
                }
                b'd' => {
                    let d = Dialog::new(
                        DialogKind::Confirm(b"Delete"),
                        format!(
                            "Permanently delete {}?\nThis cannot be undone.",
                            text(&name)
                        )
                        .into_bytes(),
                        Vec::new(),
                    );
                    if self.modal(d) != Reply::Accept {
                        debug(format!("files cancel {}", text(&path)).as_bytes());
                        self.status = b"Delete cancelled".to_vec();
                        return Ok(());
                    }
                }
                _ => {}
            }
            let op = match key {
                b'd' => WS_DELETE,
                b'c' => WS_COPY,
                b'm' | b'r' => WS_MOVE,
                _ => return Err(E_INVAL),
            };
            let request = [&info[..], &dest].concat();
            sc(
                WORKSPACE,
                path.as_ptr() as u64,
                path.len() as u64,
                request.as_ptr() as u64,
                op | ((dest.len() as u64) << 8),
            )
        };
        debug(
            format!(
                "files {} {} -> {} {result}",
                key as char,
                text(&path),
                text(&dest)
            )
            .as_bytes(),
        );
        if result < 0 {
            return Err(result);
        }
        let focus = dest.rsplit(|&c| c == b'/').next().unwrap_or_default();
        self.browse(self.dir.clone(), focus)?;
        self.status = match key {
            b'n' => b"Folder created".as_slice(),
            b'c' => b"Copied",
            b'm' => b"Moved",
            b'r' => b"Renamed",
            _ => b"Deleted",
        }
        .to_vec();
        Ok(())
    }
    fn action(&mut self, key: u8) {
        let input = self.input.take();
        if let Err(e) = self.run(key, input.as_ref().map(|(_, field)| field.text())) {
            self.status = match e {
                E_INVAL => b"Invalid name, path or destination inside the source".as_slice(),
                E_EXIST => b"Name taken, selection changed or folder not empty. Refresh and retry.",
                E_NOENT => b"Missing item or parent. Refresh and try again.",
                E_RIGHTS => b"Access denied or project has checkpoints",
                E_NOSYS => b"Files is read-only in the live session. Use an installed system.",
                E_LIMIT => b"Check folder entries, transfer size and journal space.",
                _ => b"Storage error. Check drive space and refresh.",
            }
            .to_vec();
            debug(format!("files error {e}").as_bytes());
        }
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
        if window_title(child, b"Files") < 0 {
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

    fn draw(&mut self) -> i64 {
        let (w, h) = (self.w as i64, self.h as i64);
        let count = self.visible();
        let p = ui::pal();
        self.px.resize(self.w * self.h, p.bg);
        self.px.fill(p.bg);
        let Some(c) = Canvas::new(&mut self.px, self.w) else {
            return E_INVAL;
        };
        let mut c = c.styled(&mut self.look, 1);
        c.fill(Rect::new(12, 8, w - 24, 26), p.field);
        c.mono(
            20,
            13,
            &[b"/".as_slice(), &self.dir].concat(),
            ((w - 40) / 8) as usize,
            p.fg,
        );
        for (k, label, r) in buttons() {
            ui::button(
                &mut c,
                r,
                label,
                false,
                self.input.is_none() && (!self.rows.is_empty() || matches!(k, b'n' | b'u' | b'f')),
            )
        }
        for (x, s) in [
            (20, b"Name".as_slice()),
            (w - 310, b"Size"),
            (w - 148, b"Modified"),
        ] {
            c.text(x, 80, s, 14, p.dim);
        }
        if self.rows.is_empty() {
            c.text(20, TOP + 6, b"Empty folder", 18, p.dim);
        }
        for (i, row) in self.rows.iter_mut().enumerate().skip(self.top).take(count) {
            let y = TOP + ROW * (i - self.top) as i64;
            if i == self.sel {
                c.fill(Rect::new(12, y, w - 24, ROW), p.sel);
            }
            if row.info.is_none() {
                row.info = stat(&join(&self.dir, &row.name)).ok();
            }
            let mut label = row.name.clone();
            if let Some(info) = row.info {
                if info[0] == 1 {
                    label.push(b'/');
                }
                let (size, date) = details(&info);
                c.mono(w - 310, y + 4, size.as_bytes(), 19, p.fg);
                c.mono(w - 148, y + 4, date.as_bytes(), 14, p.fg);
            }
            c.mono(20, y + 4, &label, 38, p.fg);
        }
        if let Some((key, field)) = &mut self.input {
            let prompt = match key {
                b'n' => b"New folder name".as_slice(),
                b'r' => b"New name",
                b'c' => b"Copy to path",
                _ => b"Move to path",
            };
            c.text(14, h - 29, prompt, 16, p.fg);
            field.r = Rect::new(154, h - 36, w - 330, 28);
            field.draw(&mut c, true);
            ui::button(
                &mut c,
                Rect::new(w - 166, h - 36, 72, 28),
                b"Apply",
                true,
                true,
            );
            ui::button(
                &mut c,
                Rect::new(w - 88, h - 36, 76, 28),
                b"Cancel",
                false,
                true,
            );
        } else {
            c.text(16, h - 29, &self.status, 80, p.fg);
        }
        window_draw(self.win, 0, 0, self.w as u32, &self.px)
    }
    fn pointer(&mut self, x: i64, y: i64, b: u32) {
        let first = b & 1 != 0 && !self.pressed;
        self.pressed = b & 1 != 0;
        if let Some((key, field)) = &mut self.input {
            field.pointer(x, y, b);
            let k = *key;
            let (w, h) = (self.w as i64, self.h as i64);
            if first && Rect::new(w - 166, h - 36, 72, 28).contains(x, y) {
                self.action(k)
            } else if first && Rect::new(w - 88, h - 36, 76, 28).contains(x, y) {
                self.input = None;
            }
            return;
        }
        if !first {
            return;
        }
        for (k, _, r) in buttons() {
            if r.contains(x, y) {
                self.action(k);
                return;
            }
        }
        if y >= TOP && y < TOP + ROW * self.visible() as i64 && x >= 12 && x < self.w as i64 - 12 {
            let i = self.top + ((y - TOP) / ROW) as usize;
            if i < self.rows.len() {
                self.sel = i;
            }
        }
    }
    fn key(&mut self, k: u32, mods: u32) -> bool {
        if let Some((action, field)) = &mut self.input {
            let a = *action;
            match k {
                27 => self.input = None,
                10 => self.action(a),
                _ => {
                    field.key(k, mods);
                }
            }
        } else {
            match k {
                27 => return false,
                ui::K_UP => {
                    self.sel = self.sel.saturating_sub(1);
                    self.reveal()
                }
                ui::K_DOWN => {
                    self.sel += 1;
                    self.reveal()
                }
                8 => self.action(b'u'),
                10 => self.action(b'o'),
                97..=122 if mods == 0 && TOOLS.iter().any(|t| t.0 == k as u8) => {
                    self.action(k as u8)
                }
                _ => {}
            }
        }
        true
    }
}
fn main() -> u32 {
    ui::load_theme(settings_get);
    let Ok(win) = window_create(760, 400) else {
        return 1;
    };
    if sc(50, win, 1, 730, 242) < 0 || window_title(win, b"Files") < 0 {
        return 1;
    }
    let mut app = App {
        win,
        w: 760,
        h: 400,
        px: Vec::new(),
        look: look::Look::new(
            include_bytes!("../fonts/Sans.TTF"),
            include_bytes!("../fonts/Mono.TTF"),
        ),
        pressed: false,
        dir: Vec::new(),
        rows: Vec::new(),
        sel: 0,
        top: 0,
        status: Vec::new(),
        input: None,
    };
    app.action(b'f');
    loop {
        let r = app.draw();
        if r < 0 && r != E_INVAL {
            return 1;
        }
        loop {
            let ev = match window_event(win) {
                Ok(Some(e)) => e,
                Ok(None) => {
                    if wait_any(&[win]) < 0 {
                        return 1;
                    }
                    continue;
                }
                Err(_) => return 1,
            };
            match ev[0] {
                EV_CLOSE => return 0,
                EV_RESIZE => {
                    (app.w, app.h) = (ev[1] as usize, ev[2] as usize);
                    app.reveal()
                }
                EV_SETTINGS => {
                    ui::load_theme(settings_get);
                }
                EV_WHEEL if app.input.is_none() => {
                    app.top = ui::wheel_top(
                        app.top,
                        ev[3] as i32,
                        app.rows.len().saturating_sub(app.visible()),
                    );
                    app.sel = app
                        .sel
                        .clamp(app.top, app.top + app.visible() - 1)
                        .min(app.rows.len().saturating_sub(1));
                }
                EV_KEY => {
                    if !app.key(ev[1], ev[2]) {
                        return 0;
                    }
                }
                EV_POINTER => {
                    let pressed = app.pressed;
                    app.pointer(ev[1] as i32 as i64, ev[2] as i32 as i64, ev[3]);
                    if pressed == app.pressed && app.input.is_none() {
                        continue;
                    }
                }
                _ => continue,
            }
            break;
        }
    }
}
