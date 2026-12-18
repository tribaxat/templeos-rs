//! GUI31. Installed workspace browser. AD10 commands keep their own image.
#![cfg_attr(not(test), no_std, no_main)]
#![allow(dead_code)]
#![cfg_attr(test, allow(unused_imports))]
extern crate alloc;
#[path = "../../klib/src/app.rs"]
mod app;
#[cfg(not(test))]
#[path = "../../desktop/src/display.rs"]
mod display;
#[path = "../../klib/src/elf.rs"]
mod elf;
#[cfg(not(test))]
#[path = "../../klib/src/font.rs"]
mod font;
#[path = "../../klib/src/gpt.rs"]
mod gpt;
#[cfg(not(test))]
#[path = "../../desktop/src/look.rs"]
mod look;
#[path = "../../klib/src/sys.rs"]
mod sys;
#[cfg(not(test))]
#[path = "../sdk/tos.rs"]
mod tos;
#[cfg(not(test))]
#[path = "../../desktop/src/ui.rs"]
mod ui;
use alloc::{format, vec, vec::Vec};
use sys::{FileInfo, WORKSPACE, WS_COPY, WS_DELETE, WS_MKDIR, WS_MOVE, WS_STAT};
#[cfg(not(test))]
use tos::*;
#[cfg(not(test))]
use ui::{Canvas, Dialog, DialogKind, Rect, Reply, TextField};

const ROOT: &[u8] = b"EveTrash";
const TRASH: &[u8] = b"EveTrash/GUI68";
const MARKER: &[u8] = b"EveTrash/GUI68/Format";
const MAGIC: &[u8] = b"Eve Files Trash v1";
const COLLISION: i64 = -100;
const INVALID_RECORD: i64 = -101;

fn in_trash(path: &[u8]) -> bool {
    path.split(|&c| c == b'/').next() == Some(ROOT)
}

// Decide mutations from the path alone, even in a window opened before
// initialization. Only read actions depend on recognizing the marker.
fn reserved_source(path: &[u8], key: u8) -> bool {
    in_trash(path) && matches!(key, b'm' | b'r' | b'd')
}

fn trash_name(path: &[u8]) -> Result<Vec<u8>, i64> {
    app::path(path)?;
    if in_trash(path) {
        return Err(sys::E_INVAL);
    }
    Ok(format!("T{:08x}", gpt::crc32(&[path])).into_bytes())
}

fn valid_record(name: &[u8], path: &[u8]) -> bool {
    trash_name(path).as_deref() == Ok(name)
}

#[test]
fn trash_paths() {
    let longest = [[b'_'; 37].as_slice(), b"/", &[b'_'; 37]].concat();
    for path in [
        b"a/b/a_s c.rs".as_slice(),
        b"a/b/c/d/e/f/g/h",
        &[b'x'; 37],
        &longest,
    ] {
        let Ok(name) = trash_name(path) else {
            panic!("valid path refused")
        };
        assert!(valid_record(&name, path));
        for i in 0..path.len() {
            let mut bad = path.to_vec();
            bad[i] ^= 1;
            assert!(!valid_record(&name, &bad));
        }
    }
    for path in [
        b"".as_slice(),
        b"/root",
        b"../x",
        b"a/../x",
        b"EveTrash/x",
        b"x.z",
        b"a/b/c/d/e/f/g/h/i",
        b"a//b",
        b"C:/escape",
        &[b'x'; 38],
        &[b'_'; 76],
    ] {
        let forged = format!("T{:08x}", gpt::crc32(&[path]));
        assert!(!valid_record(forged.as_bytes(), path));
    }
    assert!(in_trash(ROOT) && in_trash(MARKER) && !in_trash(b"EveTrash2"));
    for path in [ROOT, TRASH, MARKER] {
        for key in b"mrd" {
            assert!(reserved_source(path, *key));
            assert!(!reserved_source(b"EveTrash2", *key));
        }
        for key in b"ocp" {
            assert!(!reserved_source(path, *key));
        }
    }
}

#[cfg(not(test))]
fn mkdir(path: &[u8]) -> Result<(), i64> {
    let r = sc(
        WORKSPACE,
        path.as_ptr() as u64,
        path.len() as u64,
        0,
        WS_MKDIR,
    );
    if r < 0 { Err(r) } else { Ok(()) }
}

// Only the winner of the exclusive root creation can initialize a store.
// A cut before the marker leaves an ordinary collision, never an adopted project.
#[cfg(not(test))]
fn store(create: bool) -> Result<bool, i64> {
    match stat(ROOT) {
        Err(E_NOENT) if create => {
            mkdir(ROOT)?;
            mkdir(TRASH)?;
            let r = file_change(MARKER, None, Some(MAGIC));
            if r != 0 {
                return Err(r);
            }
        }
        Err(E_NOENT) => return Ok(false),
        Err(e) => return Err(e),
        Ok(info) if info[0] != 1 => return Err(COLLISION),
        _ => {}
    }
    match read_file(MARKER, MAGIC.len()) {
        Ok(bytes) if bytes == MAGIC => Ok(true),
        Err(E_IO) => Err(E_IO),
        _ => Err(COLLISION),
    }
}

// Index records are immutable. Retain them after restore or purge so that a
// concurrent move can never lose its record to another window's cleanup.
#[cfg(not(test))]
fn record(name: &[u8], prepare: Option<&[u8]>) -> Result<Vec<u8>, i64> {
    if name.len() != 9 || name[0] != b'T' || !name[1..].iter().all(u8::is_ascii_hexdigit) {
        return Err(INVALID_RECORD);
    }
    let mut index = join(TRASH, name);
    index[TRASH.len() + 1] = b'R';
    if prepare.is_some() {
        match stat(&join(TRASH, name)) {
            Ok(_) => return Err(E_EXIST),
            Err(E_NOENT) => {}
            Err(e) => return Err(e),
        }
        // Only call 59 may grow the shared directory. It serializes the
        // capacity check with insertion, including the final available slot.
        match mkdir(&index) {
            Ok(()) | Err(E_EXIST) => {}
            Err(e) => return Err(e),
        }
    }
    // Earlier flat records remain readable. Never create one with call 60.
    let info = stat(&index).map_err(|e| if e == E_NOENT { INVALID_RECORD } else { e })?;
    if info[0] == 1 {
        index = join(&index, b"Path");
        if let Some(path) = prepare {
            let r = file_change(&index, None, Some(path));
            if r != 0 && r != E_EXIST {
                return Err(r);
            }
        }
    }
    let path =
        read_file(&index, app::PATH_MAX).map_err(|e| if e == E_IO { e } else { INVALID_RECORD })?;
    if !valid_record(name, &path) || prepare.is_some_and(|p| p != path) {
        return Err(INVALID_RECORD);
    }
    Ok(path)
}

const TOOLS: &[(u8, &[u8], i64)] = &[
    (b'u', b"Up", 46),
    (b'o', b"Open", 62),
    (b'n', b"New", 52),
    (b'c', b"Copy", 62),
    (b'm', b"Move", 62),
    (b'r', b"Rename", 78),
    (b'd', b"Delete", 74),
    (b't', b"Trash", 62),
    (b'p', b"Properties", 98),
    (b'f', b"Refresh", 80),
];
const TOP: i64 = 104;
const ROW: i64 = 24;
#[cfg(not(test))]
fn buttons(trash: bool) -> impl Iterator<Item = (u8, &'static [u8], Rect)> {
    let mut x = 12;
    const RECOVERY: &[(u8, &[u8], i64)] = &[
        (b'u', b"Back", 62),
        (b'o', b"Restore", 86),
        (b'd', b"Delete forever", 136),
        (b'f', b"Refresh", 80),
    ];
    let tools = if trash { RECOVERY } else { TOOLS };
    tools.iter().map(move |&(key, label, w)| {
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
#[cfg(not(test))]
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
    target: Option<Vec<u8>>,
}
#[cfg(not(test))]
struct App {
    win: u64,
    w: usize,
    h: usize,
    look: look::Look,
    px: Vec<u32>,
    pressed: bool,
    dir: Vec<u8>,
    previous: Option<Vec<u8>>,
    uncertain: bool,
    rows: Vec<Row>,
    sel: usize,
    top: usize,
    status: Vec<u8>,
    input: Option<(u8, TextField)>,
}
#[cfg(not(test))]
impl App {
    fn progress(&mut self, message: &[u8]) -> Result<(), i64> {
        self.status = message.to_vec();
        let r = self.draw();
        if r < 0 { Err(r) } else { Ok(()) }
    }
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
        let trash = self.previous.is_some();
        if trash {
            store(false)?;
        }
        let mut data = vec![0; 2 * 4096 * 39];
        let n = sc(
            WORKSPACE,
            dir.as_ptr() as u64,
            dir.len() as u64,
            data.as_mut_ptr() as u64,
            sys::WS_LIST | ((data.len() as u64) << 8),
        );
        let n = if n == E_NOENT && dir == TRASH && self.previous.is_some() {
            0
        } else {
            n
        };
        if n < 0 {
            return Err(n);
        }
        let mut rows: Vec<Row> = data[..n as usize]
            .split(|&c| c == 0)
            .filter(|r| r.len() > 1)
            .filter(|r| {
                !trash
                    || (r[1..] != *b"Format"
                        && !(r.len() == 10
                            && r[1] == b'R'
                            && r[2..].iter().all(u8::is_ascii_hexdigit)))
            })
            .map(|r| Row {
                name: r[1..].to_vec(),
                info: None,
                target: None,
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
        if self.previous.is_some() {
            self.status =
                b"Enter restores to the path shown    D deletes forever    Backspace returns"
                    .to_vec();
        }
        debug(format!("files list /{} {}", text(&self.dir), self.rows.len()).as_bytes());
        Ok(())
    }
    fn run(&mut self, key: u8, value: Option<&[u8]>) -> Result<(), i64> {
        let name = self
            .rows
            .get(self.sel)
            .map(|r| r.name.clone())
            .unwrap_or_default();
        let trash = self.previous.is_some();
        if trash && key == b'u' {
            let previous = self.previous.take().ok_or(E_INVAL)?;
            if let Err(e) = self.browse(previous.clone(), b"") {
                self.previous = Some(previous);
                return Err(e);
            }
            return Ok(());
        }
        if trash && !matches!(key, b'f' | b'o' | b'd') {
            return Err(E_INVAL);
        }
        if key == b't' {
            self.previous = Some(self.dir.clone());
            if let Err(e) = self.browse(TRASH.to_vec(), b"") {
                self.previous = None;
                return Err(e);
            }
            return Ok(());
        }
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
        if !trash && in_trash(&path) && key != b'n' {
            if reserved_source(&path, key) {
                return Err(COLLISION);
            }
            match store(false) {
                Ok(true) => return Err(COLLISION),
                Ok(false) | Err(COLLISION) => {}
                Err(e) => return Err(e),
            }
        }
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
            if in_trash(&dest) {
                return Err(COLLISION);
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
            if trash {
                if !store(false)?
                    || info[0] != 0
                    || self.rows[self.sel].target.as_ref() != Some(&record(&name, None)?)
                {
                    return Err(INVALID_RECORD);
                }
            }
            match key {
                b'o' if trash => {
                    dest = self.rows[self.sel].target.clone().ok_or(INVALID_RECORD)?;
                    self.progress(b"Restoring without replacing existing files...")?;
                }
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
                b'd' if trash => {
                    let target = self.rows[self.sel].target.clone().ok_or(INVALID_RECORD)?;
                    let d = Dialog::new(
                        DialogKind::Confirm(b"Delete"),
                        format!(
                            "Delete the Trash copy forever?\nOriginal location: /{}",
                            text(&target)
                        )
                        .into_bytes(),
                        Vec::new(),
                    );
                    if self.modal(d) != Reply::Accept {
                        debug(format!("files cancel {}", text(&path)).as_bytes());
                        self.status = b"Delete cancelled".to_vec();
                        return Ok(());
                    }
                    if !store(false)? || record(&name, None)? != target {
                        return Err(INVALID_RECORD);
                    }
                    self.progress(b"Deleting permanently...")?;
                }
                b'd' if info[0] == 1 => {
                    if self.modal(Dialog::new(
                        DialogKind::Confirm(b"Remove"),
                        format!("Remove empty folder permanently?\n/{}", text(&path)).into_bytes(),
                        Vec::new(),
                    )) != Reply::Accept
                    {
                        debug(format!("files cancel {}", text(&path)).as_bytes());
                        self.status = b"Folder removal cancelled".to_vec();
                        return Ok(());
                    }
                    self.progress(b"Removing empty folder...")?;
                }
                b'd' => {
                    let leaf = trash_name(&path)?;
                    dest = join(TRASH, &leaf);
                    if self.modal(Dialog::new(
                        DialogKind::Confirm(b"Trash"),
                        format!("Move /{} to Trash?\nUse Trash to restore it.", text(&path))
                            .into_bytes(),
                        Vec::new(),
                    )) != Reply::Accept
                    {
                        debug(format!("files cancel {}", text(&path)).as_bytes());
                        self.status = b"Move cancelled".to_vec();
                        return Ok(());
                    }
                    self.progress(b"Moving to Trash...")?;
                    store(true)?;
                    record(&leaf, Some(&path))?;
                }
                _ => {}
            }
            let op = match key {
                b'd' if trash || info[0] == 1 => WS_DELETE,
                b'd' | b'o' => WS_MOVE,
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
        if trash && key == b'o' {
            self.browse(TRASH.to_vec(), b"")?;
            self.status = format!("Restored /{}", text(&dest)).into_bytes();
            return Ok(());
        }
        let focus = dest.rsplit(|&c| c == b'/').next().unwrap_or_default();
        self.browse(self.dir.clone(), focus)?;
        self.status = match key {
            b'n' => b"Folder created".as_slice(),
            b'c' => b"Copied",
            b'm' => b"Moved",
            b'r' => b"Renamed",
            b'd' if trash => b"Deleted permanently",
            b'd' if dest.is_empty() => b"Empty folder removed",
            _ => b"Moved to Trash. Press T to restore.",
        }
        .to_vec();
        Ok(())
    }
    fn action(&mut self, key: u8) {
        if self.uncertain {
            return;
        }
        let input = self.input.take();
        if let Err(e) = self.run(key, input.as_ref().map(|(_, field)| field.text())) {
            self.status = match e {
                COLLISION => b"/EveTrash reserved. Press T or inspect a name conflict in Terminal."
                    .as_slice(),
                INVALID_RECORD => {
                    b"Invalid or changed Trash record. Inspect /EveTrash in Terminal."
                }
                E_INVAL => b"Invalid name, path or destination inside the source".as_slice(),
                E_EXIST if self.previous.is_some() => {
                    b"Destination occupied or item changed. Check Trash and original path."
                }
                E_EXIST => {
                    b"Name taken, selection changed or folder not empty. Refresh and check Trash."
                }
                E_NOENT => b"Missing item or parent. Refresh and try again.",
                E_RIGHTS => b"Access denied or project has checkpoints",
                E_NOSYS => b"Files is read-only in the live session. Use an installed system.",
                E_LIMIT => b"Check folder entries, transfer size and journal space.",
                E_IO => {
                    self.uncertain = true;
                    self.rows.clear();
                    b"Storage error. Reboot and inspect Trash and original before retry."
                }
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
        let trash = self.previous.is_some();
        if trash {
            for row in self.rows.iter_mut().skip(self.top).take(count) {
                if row.info.is_none() {
                    row.info = stat(&join(TRASH, &row.name)).ok();
                    row.target = record(&row.name, None).ok();
                }
            }
        }
        let heading = if trash {
            self.rows
                .get(self.sel)
                .and_then(|row| row.target.as_deref())
                .unwrap_or(b"Trash")
        } else {
            &self.dir
        };
        c.fill(Rect::new(12, 8, w - 24, 26), p.field);
        c.mono(
            20,
            13,
            &[b"/".as_slice(), heading].concat(),
            ((w - 40) / 8) as usize,
            p.fg,
        );
        for (k, label, r) in buttons(trash) {
            ui::button(
                &mut c,
                r,
                label,
                false,
                !self.uncertain
                    && self.input.is_none()
                    && (!self.rows.is_empty() || matches!(k, b'n' | b'u' | b'f' | b't')),
            )
        }
        for (x, s) in [
            (
                20,
                if trash {
                    b"Restore to".as_slice()
                } else {
                    b"Name"
                },
            ),
            (w - 310, b"Size"),
            (w - 148, b"Modified"),
        ] {
            c.text(x, 80, s, 14, p.dim);
        }
        if self.rows.is_empty() {
            c.text(
                20,
                TOP + 6,
                if self.uncertain {
                    b"Storage state unknown"
                } else if trash {
                    b"Trash is empty"
                } else {
                    b"Empty folder"
                },
                18,
                p.dim,
            );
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
            if trash {
                label = match (&row.target, row.info) {
                    (Some(path), Some(info)) if info[0] == 0 => [b"/".as_slice(), path].concat(),
                    _ => b"Invalid entry - inspect in Terminal".to_vec(),
                };
            }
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
        for (k, _, r) in buttons(self.previous.is_some()) {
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
#[cfg(not(test))]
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
        previous: None,
        uncertain: false,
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
