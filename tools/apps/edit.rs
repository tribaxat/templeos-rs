//! AD12 editor. Ctrl+O opens a file, Ctrl+Shift+S saves under another name, Ctrl+F finds and
//! replaces (GUI35).
//! File selection, messages and destructive choices use one WS_MODAL child at a time.
#![no_std]
#![no_main]
extern crate alloc;

#[allow(dead_code)]
#[path = "../../desktop/src/display.rs"]
mod display;
#[allow(dead_code)]
#[path = "../../desktop/src/edit.rs"]
mod edit;
#[path = "../../klib/src/font.rs"]
mod font;
#[allow(dead_code)]
#[path = "../../desktop/src/look.rs"]
mod look;
// Only the totals record is used, for uptime and drive space.
#[allow(dead_code)]
#[path = "../../klib/src/procs.rs"]
mod procs;
// Only `join` is used: the rest of the shell's parser is dead code here.
#[allow(dead_code)]
#[path = "../../klib/src/shell/mod.rs"]
mod shell;
#[path = "../sdk/tos.rs"]
mod tos;
#[allow(dead_code)]
#[path = "../../desktop/src/ui.rs"]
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

/// Quiet time before unsaved text is written to its draft, and the longest a draft waits
/// while keys keep arriving (GUI71).
const AUTOSAVE_MS: u64 = 2000;
const DRAFT_RETRY: &[u8] = b"draft check unavailable; will retry";
const AUTOSAVE_MAX_MS: u64 = 10_000;

/// The draft of the current file (GUI71). Only `Ours` may be written or removed.
enum Slot {
    /// No draft known: the next autosave may create one.
    Free,
    /// The exact encoded draft this editor wrote or accepted for recovery.
    Ours(Vec<u8>),
    /// Another editor's, another path's or an unreadable draft: left alone, autosave off.
    Held,
    /// Autosave detected a conflict or could not verify the occupant.
    /// Keep this outcome until the user leaves the document.
    Blocked(Cleanup),
    /// The file service refuses drafts (a confined editor): autosave off.
    Off,
}

#[derive(Clone, Copy, PartialEq)]
enum Cleanup {
    Done,
    Kept,
    Directory,
    Failed,
}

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
    scan: edit::Scan,
    hits: edit::Results,
    list: ui::List,
}

struct Orphan {
    name: Vec<u8>,
    path: Vec<u8>,
    bytes: Vec<u8>,
}

struct Orphans {
    pending: Vec<edit::Entry>,
    rows: Vec<Orphan>,
    list: ui::List,
    skipped: bool,
}

impl Orphans {
    fn start() -> Result<Self, i64> {
        let mut pending = Vec::new();
        let mut skipped = false;
        let root = listing(b"")?;
        let store = match store_present() {
            Ok(true) => listing(edit::DRAFT_DIR)?,
            Ok(false) => Vec::new(),
            Err(_) => {
                skipped = true;
                Vec::new()
            }
        };
        skipped |= edit::draft_entries(b"", &root, &mut pending);
        skipped |= edit::draft_entries(edit::DRAFT_PREFIX, &store, &mut pending);
        pending.sort_unstable_by(|a, b| b.cmp(a));
        Ok(Self {
            pending,
            rows: Vec::new(),
            list: ui::List::new(Rect::new(0, 0, 0, 0), Vec::new()),
            skipped,
        })
    }

    // Keep exact snapshots for one page. Poll the window between reads.
    fn scanning(&self) -> bool {
        !self.pending.is_empty() && self.rows.len() < 16
    }

    fn advance(&mut self, current: &[u8]) {
        let Some(entry) = self.pending.pop() else {
            return;
        };
        let name = entry.path();
        let Ok(mut bytes) = read_file(name, TEXT_MAX + edit::DRAFT_HEAD) else {
            self.skipped = true;
            return;
        };
        let Some(path) = edit::orphan_path(name, &bytes, TEXT_MAX) else {
            self.skipped = true;
            return;
        };
        if path == current {
            return;
        }
        match document_status(path) {
            E_NOENT => {
                let path = path.to_vec();
                bytes.shrink_to_fit();
                self.rows.push(Orphan {
                    name: name.to_vec(),
                    path,
                    bytes,
                });
            }
            0 => {}
            _ => self.skipped = true,
        }
    }

    fn finish(&mut self) -> Vec<u8> {
        self.list.set_items(
            self.rows
                .iter()
                .map(|o| {
                    let kind: &[u8] = if o.name.starts_with(edit::DRAFT_PREFIX) {
                        b"Draft   "
                    } else {
                        b"Legacy  "
                    };
                    [kind, &o.path].concat()
                })
                .collect(),
        );
        let note = if self.skipped {
            "   Unverified entries skipped"
        } else {
            ""
        };
        let next = if self.pending.is_empty() {
            ""
        } else {
            "   N next page"
        };
        alloc::format!("Orphan drafts: {}{note}{next}", self.rows.len()).into_bytes()
    }
}

const MARKER: &[u8] = b"EditDrafts/Format";
const FORMAT: &[u8] = b"Eve Edit drafts v1";

/// Call 59 stat checks the full path, including folders and missing parents.
/// Only E_NOENT is evidence for offering or confirming removal.
fn document_status(path: &[u8]) -> i64 {
    let p = service(path);
    let mut record = [0u8; 40];
    sc(
        59,
        p.as_ptr() as u64,
        p.len() as u64,
        record.as_mut_ptr() as u64,
        0,
    )
}

fn listing(dir: &[u8]) -> Result<Vec<u8>, i64> {
    let mut buf = vec![0; LIST_MAX];
    let n = dir_list(dir, &mut buf);
    if n < 0 {
        return Err(n);
    }
    buf.truncate(n as usize);
    Ok(buf)
}

/// A file-only lookup also returns E_NOENT for a folder. Require a
/// complete listing before treating an unoccupied leaf as absent.
fn occupant(name: &[u8], max: usize) -> Result<Option<Vec<u8>>, i64> {
    match read_file(name, max) {
        Err(E_NOENT) => {}
        other => return other.map(Some),
    }
    let (dir, leaf) = name
        .iter()
        .rposition(|&c| c == b'/')
        .map_or((&b""[..], name), |i| (&name[..i], &name[i + 1..]));
    let entries = listing(dir)?;
    for e in entries.split(|&b| b == 0) {
        if e.get(1..) == Some(leaf) {
            return match e[0] {
                b'd' => Err(E_EXIST),
                b'f' => read_file(name, max).map(Some),
                _ => Err(E_IO),
            };
        }
    }
    Ok(None)
}

fn store_present() -> Result<bool, i64> {
    match listing(edit::DRAFT_DIR) {
        Ok(_) => match read_file(MARKER, FORMAT.len()) {
            Ok(bytes) if bytes == FORMAT => Ok(true),
            _ => Err(E_IO),
        },
        Err(E_NOENT) => match occupant(edit::DRAFT_DIR, 0)? {
            None => Ok(false),
            Some(_) => Err(E_EXIST),
        },
        Err(e) => Err(e),
    }
}

/// Only the exclusive creator can initialize a store. Never adopt an
/// unmarked directory after a crash or a name collision.
fn create_store() -> Result<(), i64> {
    if store_present()? {
        return Ok(());
    }
    match directory_init(MARKER, FORMAT) {
        0 => Ok(()),
        E_EXIST if store_present()? => Ok(()),
        e => Err(e),
    }
}

impl Project {
    fn list_dir(scan: &mut edit::Scan, path: &[u8]) {
        let mut buf = vec![0; LIST_MAX];
        let n = dir_list(service(path), &mut buf);
        if n < 0 {
            scan.partial = true;
        } else {
            scan.children(path, &buf[..n as usize]);
        }
    }

    // Do one service entry between event polls so Esc can interrupt traversal.
    fn advance(&mut self) {
        let Some(entry) = self.scan.pop() else {
            return;
        };
        let path = entry.path();
        let query = self.field.text();
        if entry.dir {
            Self::list_dir(&mut self.scan, path);
        } else {
            if self.quick
                && !query.is_empty()
                && !path[self.root.len() + 1..]
                    .windows(query.len())
                    .any(|s| s == query)
            {
                return;
            }
            let Ok(mut bytes) = read_file(service(path), TEXT_MAX) else {
                self.scan.partial = true;
                return;
            };
            bytes.shrink_to_fit();
            if !self.hits.add(path, bytes, (!self.quick).then_some(query)) {
                self.scan.stop();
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
        let suffix = if self.scan.partial { " (partial)" } else { "" };
        let count = self.hits.rows.len();
        let noun = if count == 1 { "result" } else { "results" };
        alloc::format!("{count} {noun}{suffix}   Up/Down select   Enter open   Esc cancel")
            .into_bytes()
    }
}

struct App {
    h: u64,
    rejected_size: bool,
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
    orphans: Option<Orphans>,
    legacy: bool,
    /// Whether the left button is held, so that only its press moves the focus.
    pressed: bool,
    slot: Slot,
    /// The checksum of the text the last autosave tried, and the clock when one became due.
    tried: u64,
    due_since: Option<u64>,
    /// Restored over a file that changed or vanished since the draft: Save asks first.
    confirm: bool,
    /// Empty recovery has no undo entry. Undoing later typing still leaves a file to create.
    pending_create: bool,
    /// What the window last declared to the power menu (GUI20): unsaved text or none.
    declared: bool,
    /// The last autosave failed: the title says so until a draft is written or dropped.
    draft_err: bool,
}

fn totals() -> Option<procs::Totals> {
    let mut b = [0u8; procs::TOTALS];
    if system_totals(&mut b) < 0 {
        return None;
    }
    procs::Totals::parse(&b)
}

/// Leave headroom for explicit saves. Call 40 checks actual allocation and journal capacity.
fn room_for(len: usize) -> bool {
    totals().is_some_and(|t| {
        t.flags & procs::DRIVE_C != 0 && t.drive_free >= 2 * len as u64 + (1 << 20)
    })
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
fn snapshot(path: &[u8], max: usize) -> Result<Option<Vec<u8>>, i64> {
    match read_file(service(path), max) {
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
        self.rejected_size = false;
        self.size = (w, h);
        self.px = vec![0; w * h];
        self.layout();
    }

    /// The text area above the status line, and the find bar between them while it is open.
    fn layout(&mut self) {
        let (w, h) = (self.size.0 as i64, self.size.1 as i64);
        if let Some(o) = &mut self.orphans {
            o.list.r = Rect::new(4, 32, w - 8, (h - 58).max(0));
        }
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
        if let Some(o) = &mut self.orphans {
            if buttons & 1 != 0 && !self.pressed {
                o.list.click(x, y);
            }
            self.pressed = buttons & 1 != 0;
            return;
        }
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
    fn modal(&mut self, title: &[u8], d: Dialog) -> Reply {
        self.try_modal(title, d, false).unwrap_or(Reply::Cancel)
    }

    fn try_modal(&mut self, title: &[u8], mut d: Dialog, notice: bool) -> Option<Reply> {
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
            return None;
        };
        let result = self.run_dialog(child, title, &mut d, notice);
        let closed = close(child);
        if closed != 0 || result.is_err() {
            self.say(&[b"dialog unavailable"]);
            return None;
        }
        result.ok()
    }

    fn run_dialog(
        &mut self,
        child: u64,
        title: &[u8],
        d: &mut Dialog,
        notice: bool,
    ) -> Result<Reply, i64> {
        if window_title(child, title) < 0 {
            return Err(E_BADHANDLE);
        }
        let mut px = Vec::new();
        let mut rejected_size = false;
        let mut armed = false;
        'dialog: loop {
            // Drain pre-modal parent input. Preserve geometry and focus, never replay a close.
            let mut repaint = false;
            while let Some(ev) = self.event()? {
                self.service_deadline();
                match ev[0] {
                    EV_RESIZE => {
                        repaint |= self.rejected_size;
                        self.resize(ev[1] as usize, ev[2] as usize);
                    }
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
            let mut pending = None;
            while let Some(ev) = window_event(child)? {
                self.service_deadline();
                // Always feed pointer edges to the widget. A suppressed press
                // must remain held across redraws until the button goes up.
                let reply = match ev[0] {
                    EV_KEY => d.key(ev[1], ev[2]),
                    EV_POINTER => d.pointer(ev[1] as i32 as i64, ev[2] as i32 as i64, ev[3]),
                    EV_CLOSE => Some(Reply::Cancel),
                    EV_RESIZE => {
                        d.layout(ev[1] as i64, ev[2] as i64);
                        // Desk may coalesce shrink/key/grow into key/resize.
                        pending = None;
                        armed = false;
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
                    if !notice {
                        return Ok(r);
                    }
                    if armed && pending.is_none() {
                        // Match ui::Dialog::fits for Message. Dismissing the
                        // enlarge prompt must keep the parent document open.
                        let (w, h) = d.size();
                        pending = Some(if w >= 344 && h >= 152 {
                            Ok(r)
                        } else {
                            Err(E_INVAL)
                        });
                    }
                }
            }
            if let Some(result) = pending {
                return result;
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
                armed = false;
                continue;
            }
            if drawn < 0 {
                return Err(drawn);
            }
            if notice && !armed {
                // A successful copy is not a compositor acknowledgement.
                // Discard replies queued while building or copying this frame.
                while let Some(ev) = window_event(child)? {
                    self.service_deadline();
                    match ev[0] {
                        EV_POINTER => {
                            d.pointer(ev[1] as i32 as i64, ev[2] as i32 as i64, ev[3]);
                        }
                        EV_RESIZE => {
                            d.layout(ev[1] as i64, ev[2] as i64);
                            continue 'dialog;
                        }
                        _ => {}
                    }
                }
                armed = true;
            }
            let handles = [child, self.h];
            let delay = self.service_deadline();
            // Either repaint or autosave may have raced another parent resize.
            if self.rejected_size {
                continue;
            }
            let r = if let Some(ms) = delay {
                let ready = wait_timeout(&handles, ms);
                if ready == handles.len() as i64 {
                    self.autosave();
                }
                ready
            } else {
                wait_any(&handles)
            };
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
                let _ = self.save(target, true);
            } else {
                self.open(target, 1, 1, false);
            }
            return;
        }
    }

    fn update_title(&self) {
        let prefix: &[u8] = if matches!(self.slot, Slot::Held | Slot::Blocked(_) | Slot::Off) {
            b"(autosave off) "
        } else if self.draft_err {
            b"(draft not saved) "
        } else {
            b""
        };
        let keep = self.path.len().saturating_sub(TITLE_MAX - 7 - prefix.len());
        if window_title(self.h, &[prefix, &self.path[keep..], b" - Edit"].concat()) < 0 {
            debug(b"title failed");
        }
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
        let data = match snapshot(&path, TEXT_MAX) {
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
        self.legacy = false;
        self.area.goto(line as usize, col as usize);
        self.path = path.clone();
        (self.slot, self.tried, self.confirm, self.draft_err) = (Slot::Free, 0, false, false);
        self.pending_create = false;
        self.update_title();
        if self.original.is_none() {
            self.say(&[b"new ", &path]);
        } else {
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
        self.recover();
        if matches!(self.slot, Slot::Held | Slot::Off) {
            self.update_title();
        }
    }

    /// The service name of the current file's draft.
    fn draft_name(&self) -> Vec<u8> {
        if self.legacy {
            edit::legacy_draft(&self.path)
        } else {
            edit::draft_name(&self.path)
        }
    }

    /// A missing marker is never evidence that an existing slot is free.
    fn read_draft(&self) -> Result<Option<Vec<u8>>, i64> {
        if !self.legacy && !store_present()? {
            return Ok(None);
        }
        occupant(&self.draft_name(), TEXT_MAX + edit::DRAFT_HEAD)
    }

    /// After a file is opened: offer a draft an earlier session left for it. Restore loads
    /// the draft as one unsaved change over the file, Discard removes it, and Cancel keeps it
    /// and leaves it alone while this file stays open. The saved file is never written here.
    fn recover(&mut self) {
        let p = self.path.clone();
        self.legacy = true;
        let draft = match self.read_draft() {
            Ok(None) => {
                self.legacy = false;
                self.read_draft()
            }
            other => other,
        };
        let bytes = match draft {
            Ok(None) => return,
            Ok(Some(b)) => b,
            Err(E_RIGHTS) => {
                self.slot = Slot::Off;
                debug(b"autosave off: permission-denied");
                return;
            }
            Err(E_EXIST) => return self.block_draft(Cleanup::Directory),
            Err(e) => return self.unreadable(&p, class(e), None),
        };
        let d = match edit::draft_decode(&bytes, TEXT_MAX) {
            Ok(d) if d.path == &p[..] => d,
            Ok(d) => {
                self.slot = Slot::Held;
                let other = d.path.to_vec();
                return self.say(&[b"draft name of ", &p, b" holds ", &other, b"; autosave off"]);
            }
            Err(why) => return self.unreadable(&p, why, Some(bytes)),
        };
        let Some((l, c, since)) = edit::draft_compare(&d, self.original.as_deref()) else {
            // It holds the saved text: nothing to recover.
            self.slot = Slot::Ours(bytes);
            self.drop_draft();
            return;
        };
        let text = d.text.to_vec();
        let at = [&b" line "[..], &num(l as i64), b" col ", &num(c as i64)].concat();
        let file: &[u8] = match since {
            edit::Since::Same => b"differs from the file at",
            edit::Since::Changed => {
                b"differs from the file, which changed on disk after the draft was taken, at"
            }
            edit::Since::Missing => b"belongs to a file that no longer exists; it has",
        };
        let undo: &[u8] = if since == edit::Since::Missing {
            b" Restore opens it unsaved, and Save creates the file again. Discard deletes it."
        } else {
            b" Restore opens it unsaved; Ctrl+Z then shows the file. Discard deletes it."
        };
        let prompt = [
            &b"Unsaved draft of "[..],
            &p,
            b" (",
            &num(text.len() as i64),
            if text.len() == 1 {
                b" byte) "
            } else {
                b" bytes) "
            },
            file,
            if since == edit::Since::Missing {
                b" no saved text"
            } else {
                &at
            },
            b".",
            undo,
        ]
        .concat();
        self.say(&[
            b"draft found ",
            &p,
            b" at ",
            &num(l as i64),
            b":",
            &num(c as i64),
        ]);
        match self.modal(
            b"Recover draft",
            Dialog::new(
                DialogKind::Choice(b"Restore", b"Discard"),
                prompt,
                Vec::new(),
            ),
        ) {
            Reply::Accept => {
                // The prompt may have been open while another editor saved or discarded.
                if !matches!(self.read_draft(), Ok(Some(current)) if current == bytes) {
                    self.slot = Slot::Held;
                    return self.say(&[b"draft changed or unavailable; reopen to recover"]);
                }
                self.pending_create = self.original.is_none() && text.is_empty();
                if !self.pending_create && !self.area.restore(&text) {
                    self.slot = Slot::Held;
                    return self.say(&[b"cannot restore draft; autosave off"]);
                }
                self.slot = Slot::Ours(bytes);
                self.tried = edit::fnv(self.area.text());
                // The file is not the one the draft started from: Save asks first.
                self.confirm = since != edit::Since::Same;
                self.say(&[b"restored draft of ", &p]);
            }
            Reply::Discard => {
                self.slot = Slot::Ours(bytes);
                if self.drop_draft() == Cleanup::Done {
                    self.say(&[b"discarded draft of ", &p]);
                }
            }
            _ => {
                self.slot = Slot::Held;
                self.say(&[b"kept draft of ", &p, b"; autosave off"]);
            }
        }
    }

    /// A draft that cannot be read or decoded: offer to delete it (only when its bytes are
    /// known), otherwise leave it and autosave off.
    fn unreadable(&mut self, p: &[u8], why: &[u8], bytes: Option<Vec<u8>>) {
        self.slot = Slot::Held;
        // A shared name identifies only a hash bucket. Without a decoded
        // path even an exact byte comparison cannot authorize removal.
        if !self.legacy {
            return self.say(&[b"shared draft unreadable: ", why, b"; autosave off"]);
        }
        self.say(&[b"draft of ", p, b" unreadable: ", why]);
        let Some(bytes) = bytes else {
            return;
        };
        let prompt = [
            &b"The draft of "[..],
            p,
            b" is unreadable (",
            why,
            b"). Discard it? Cancel keeps it and turns autosave off for this file.",
        ]
        .concat();
        let d = Dialog::new(DialogKind::Confirm(b"Discard"), prompt, Vec::new());
        if self.modal(b"Draft unreadable", d) == Reply::Accept {
            self.slot = Slot::Ours(bytes);
            if self.drop_draft() == Cleanup::Done {
                self.say(&[b"discarded draft of ", p]);
            }
        }
    }

    fn unsaved(&self) -> bool {
        self.area.modified() || self.pending_create
    }

    /// Whether an autosave is due: unsaved text this editor may draft, changed since the last
    /// try.
    fn autosave_due(&self) -> bool {
        !self.path.is_empty()
            && matches!(self.slot, Slot::Free | Slot::Ours(_))
            && self.unsaved()
            && edit::fnv(self.area.text()) != self.tried
    }

    /// Both event loops use the same deadline, including while draining a busy
    /// queue. Return the longest idle wait until the next draft attempt.
    fn service_deadline(&mut self) -> Option<u64> {
        if !self.autosave_due() {
            self.due_since = None;
            return None;
        }
        let now = totals().map_or(0, |t| t.uptime_ms);
        let since = *self.due_since.get_or_insert(now);
        let left = AUTOSAVE_MAX_MS.saturating_sub(now.saturating_sub(since));
        if left == 0 {
            debug(b"autosave deadline");
            self.autosave();
            return None;
        }
        Some(left.min(AUTOSAVE_MS))
    }

    /// Another editor may discard the very draft we restored. Recheck an idle dirty
    /// buffer even when its text has not changed, without rewriting an intact draft.
    fn check_draft(&mut self) {
        let Slot::Ours(old) = &self.slot else { return };
        match self.read_draft() {
            Ok(Some(b)) if b == *old => self.clear_draft_retry(),
            Ok(Some(_)) => self.block_draft(Cleanup::Kept),
            Ok(None) => {
                self.slot = Slot::Free;
                self.autosave();
            }
            Err(E_EXIST) => self.block_draft(Cleanup::Directory),
            // A temporary read failure is not evidence of a competing
            // writer. Keep the old bytes for the next conditional write.
            Err(_) => self.say(&[DRAFT_RETRY]),
        }
    }

    fn clear_draft_retry(&mut self) {
        if self.status == DRAFT_RETRY {
            self.status.clear();
            self.draw();
            debug(b"draft retry cleared");
        }
    }

    fn block_draft(&mut self, reason: Cleanup) {
        self.slot = Slot::Blocked(reason);
        self.update_title();
        let p = self.path.clone();
        match reason {
            Cleanup::Kept => self.say(&[b"draft of ", &p, b" changed elsewhere; autosave off"]),
            Cleanup::Directory => self.say(&[b"folder at draft path; autosave off"]),
            _ => self.say(&[b"cannot check draft; autosave off"]),
        }
        self.draw();
    }

    /// Writes unsaved text to the draft, never to the file. A draft this editor did not write
    /// is left alone. A failure says so and is tried again after the next change.
    fn autosave(&mut self) {
        self.due_since = None;
        self.tried = edit::fnv(self.area.text());
        let p = self.path.clone();
        // No trusted base after a conflicting restore. A second interruption must
        // still ask for Replace, even if the external file has not changed again.
        let base = if self.confirm {
            None
        } else {
            self.original.as_deref()
        };
        let bytes = edit::draft_encode(&p, base, self.area.text());
        let expected = match &self.slot {
            Slot::Free if !room_for(bytes.len()) => return self.draft_failed(E_LIMIT),
            Slot::Free => {
                match create_store() {
                    Ok(()) => self.legacy = false,
                    Err(E_NOSYS) => self.legacy = true,
                    Err(e) => return self.draft_failed(e),
                }
                None
            }
            Slot::Ours(old) => {
                if !self.legacy && store_present() != Ok(true) {
                    return self.draft_failed(E_IO);
                }
                Some(old.as_slice())
            }
            Slot::Off | Slot::Held | Slot::Blocked(_) => return,
        };
        let name = self.draft_name();
        let mut result = file_change(&name, expected, Some(&bytes));
        if result == E_EXIST && expected.is_some() {
            match self.read_draft() {
                Ok(None) => {}
                Ok(Some(_)) => return self.block_draft(Cleanup::Kept),
                Err(E_EXIST) => return self.block_draft(Cleanup::Directory),
                Err(_) => return self.block_draft(Cleanup::Failed),
            }
            // Another editor removed our draft before the idle check. A writer
            // reclaiming the name during this one retry must still win.
            self.slot = Slot::Free;
            if !room_for(bytes.len()) {
                return self.draft_failed(E_LIMIT);
            }
            debug(b"draft missing; retry create");
            result = file_change(&name, None, Some(&bytes));
        }
        match result {
            E_EXIST => match self.read_draft() {
                Ok(Some(_)) => self.block_draft(Cleanup::Kept),
                Err(E_EXIST) => self.block_draft(Cleanup::Directory),
                Ok(None) => self.draft_failed(E_IO),
                Err(_) => self.block_draft(Cleanup::Failed),
            },
            0 => {
                self.draft_err = false;
                self.update_title();
                let len = bytes.len();
                self.slot = Slot::Ours(bytes);
                self.clear_draft_retry();
                debug(&[&b"draft "[..], &p, b" ", &num(len as i64), b" bytes"].concat());
            }
            e => self.draft_failed(e),
        }
    }

    fn draft_failed(&mut self, e: i64) {
        if e == E_RIGHTS {
            self.slot = Slot::Off;
            self.update_title();
            debug(b"autosave off: permission-denied");
            return;
        }
        let p = self.path.clone();
        let why: &[u8] = if e == E_LIMIT { b"low space" } else { class(e) };
        self.draft_err = true;
        self.update_title();
        self.say(&[b"draft not saved: ", why, b"; ", &p, b" unchanged"]);
        // A modal or the main loop may block again before the next input.
        self.draw();
    }

    /// Only remove the exact owned draft. Absence already satisfies cleanup.
    fn drop_draft(&mut self) -> Cleanup {
        if let Slot::Blocked(reason) = self.slot {
            return reason;
        }
        let Slot::Ours(old) = &self.slot else {
            return Cleanup::Done;
        };
        let p = self.path.clone();
        if !self.legacy && store_present() != Ok(true) {
            return Cleanup::Failed;
        }
        let r = file_change(&self.draft_name(), Some(old), None);
        if r == E_EXIST {
            match self.read_draft() {
                Ok(None) => {}
                Ok(Some(_)) => {
                    self.slot = Slot::Blocked(Cleanup::Kept);
                    self.update_title();
                    self.say(&[
                        b"draft of ",
                        &p,
                        b" changed meanwhile; competing draft kept",
                    ]);
                    return Cleanup::Kept;
                }
                Err(E_EXIST) => {
                    self.slot = Slot::Held;
                    self.update_title();
                    self.say(&[b"folder at draft path; left untouched"]);
                    return Cleanup::Directory;
                }
                Err(e) => {
                    self.slot = Slot::Held;
                    self.update_title();
                    self.say(&[b"cannot check draft of ", &p, b": ", class(e)]);
                    return Cleanup::Failed;
                }
            }
        } else if r != 0 {
            self.say(&[b"draft of ", &p, b" not removed: ", class(r)]);
            return Cleanup::Failed;
        }
        (self.slot, self.tried, self.draft_err) = (Slot::Free, 0, false);
        Cleanup::Done
    }

    /// Whether the current text may be left: saved, or the user saved or discarded it. A
    /// draft this editor wrote goes with it; Cancel keeps both.
    fn may_leave(&mut self) -> bool {
        let (saved, cleanup) = if self.unsaved() {
            let p = self.path.clone();
            self.say(&[b"unsaved ", &p]);
            let prompt = [&b"Save changes to "[..], &p, b"?"].concat();
            match self.modal(
                b"Unsaved changes",
                Dialog::new(DialogKind::Unsaved, prompt, Vec::new()),
            ) {
                Reply::Accept => match self.save(p, false) {
                    Some(result) => (true, result),
                    None => return false,
                },
                Reply::Discard => (false, self.drop_draft()),
                _ => return false,
            }
        } else if self.area.can_redo() && !matches!(self.slot, Slot::Blocked(_)) {
            // Restored and undone back to the file: the draft is the only copy of that text.
            return true;
        } else {
            (false, self.drop_draft())
        };
        // The parent status will disappear on close or navigation. An autosave
        // can also discover a competing draft while Unsaved changes has focus.
        let notice: &[u8] = if cleanup == Cleanup::Failed {
            b"Could not remove the draft."
        } else if cleanup == Cleanup::Directory {
            b"Folder at draft path left untouched."
        } else if cleanup == Cleanup::Kept {
            if saved {
                b"File saved. Competing draft kept."
            } else {
                b"Competing draft kept."
            }
        } else {
            return true;
        };
        self.say(&[notice]);
        if self
            .try_modal(
                b"Draft cleanup",
                Dialog::new(DialogKind::Message, notice.to_vec(), Vec::new()),
                true,
            )
            .is_none()
        {
            self.slot = Slot::Blocked(cleanup);
            self.update_title();
            self.say(&[notice]);
            return false;
        }
        self.slot = Slot::Held;
        true
    }

    fn save(&mut self, p: Vec<u8>, save_as: bool) -> Option<Cleanup> {
        let result = self.write_target(&p, save_as);
        match result {
            Ok(true) => {
                // The text is saved: this editor's draft of the old name has served.
                let cleanup = self.drop_draft();
                if p != self.path {
                    (self.slot, self.tried) = (Slot::Free, 0);
                    self.legacy = false;
                }
                self.path = p.clone();
                self.draft_err = false;
                self.update_title();
                self.confirm = false;
                self.pending_create = false;
                self.original = Some(self.area.text().to_vec());
                self.area.mark_saved();
                self.say(&[
                    b"saved ",
                    &p,
                    b" ",
                    &num(self.area.text().len() as i64),
                    if self.area.text().len() == 1 {
                        b" byte"
                    } else {
                        b" bytes"
                    },
                    match cleanup {
                        Cleanup::Kept => b"; competing draft kept",
                        Cleanup::Directory => b"; folder at draft path kept",
                        Cleanup::Failed => b"; draft cleanup failed",
                        Cleanup::Done => b"",
                    },
                ]);
                Some(cleanup)
            }
            Ok(false) => None,
            Err(e) => {
                let why: &[u8] = if e == E_EXIST {
                    b"target changed. Retry Save."
                } else {
                    class(e)
                };
                self.error(&[b"save failed ", &p, b": ", why]);
                None
            }
        }
    }

    fn write_target(&mut self, p: &[u8], save_as: bool) -> Result<bool, i64> {
        let choose = save_as && !(self.confirm && p == self.path);
        let now = snapshot(p, if choose { FILE_MAX } else { TEXT_MAX })?;
        if choose && now.is_some() {
            let prompt = [&b"Replace "[..], p, b"?"].concat();
            if self.modal(
                b"Replace file",
                Dialog::new(DialogKind::Confirm(b"Replace"), prompt, Vec::new()),
            ) != Reply::Accept
            {
                return Ok(false);
            }
        } else if !choose && (now != self.original || self.confirm) {
            let what: &[u8] = match &now {
                None => b" is missing. Create it with this text?",
                Some(_) if now == self.original => {
                    b" differs from the draft's original. Replace it?"
                }
                Some(_) => b" changed on disk. Replace it with this text?",
            };
            self.say(&[b"external change ", p]);
            let prompt = [p, what].concat();
            let reply = self.modal(
                b"File changed",
                Dialog::new(DialogKind::Confirm(b"Replace"), prompt, Vec::new()),
            );
            if reply != Reply::Accept {
                self.say(&[b"save cancelled ", p]);
                return Ok(false);
            }
        }
        // The service compares the exact version the user was asked about,
        // including absence, in the same transaction that publishes the new text.
        match file_change(service(p), now.as_deref(), Some(self.area.text())) {
            0 => Ok(true),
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
            scan: edit::Scan::default(),
            hits: edit::Results::default(),
            list: ui::List::new(r, Vec::new()),
        });
        self.layout();
        self.say(&[b"Enter search   Esc cancel"]);
    }

    fn project_key(&mut self, code: u32, mods: u32) {
        let Some(mut p) = self.project.take() else {
            return;
        };
        if code == ESC {
            if p.scan.active() {
                return self.say(&[b"Active project search cancelled"]);
            }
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
            if !p.scan.active() && (p.quick || !p.field.text().is_empty()) {
                p.scan = edit::Scan::default();
                Project::list_dir(&mut p.scan, &p.root);
                if p.scan.active() {
                    self.say(&[b"Searching...   Esc cancel"]);
                } else {
                    self.say(&[&p.finish()]);
                }
            }
        } else {
            let old = p.field.text().to_vec();
            let e = p.field.key(code, mods);
            field_clipboard(&mut p.field, e);
            if old != p.field.text() {
                if p.scan.active() {
                    debug(b"Active project search superseded");
                }
                p.scan = edit::Scan::default();
                p.hits = edit::Results::default();
                p.list.set_items(Vec::new());
                self.status = b"Enter search   Esc cancel".to_vec();
            }
        }
        self.project = Some(p);
    }

    fn orphan_key(&mut self, code: u32) {
        if code == ESC {
            self.orphans = None;
            return self.say(&[b"Draft list closed"]);
        }
        let Some(o) = &mut self.orphans else { return };
        if o.scanning() {
            return;
        }
        if code | 32 == u32::from(b'n') && !o.pending.is_empty() {
            o.rows.clear();
            o.list.set_items(Vec::new());
            return self.say(&[b"Checking drafts..."]);
        }
        let Some(i) = o.list.key(code) else { return };
        let prompt = [
            &b"Remove the unsaved draft for "[..],
            &o.rows[i].path,
            b"? This cannot be undone.",
        ]
        .concat();
        let dialog = Dialog::new(DialogKind::Confirm(b"Remove"), prompt, Vec::new());
        debug(b"confirm orphan removal");
        if self.try_modal(b"Remove orphan draft", dialog, true) != Some(Reply::Accept) {
            return self.say(&[b"Draft kept"]);
        }
        let Some(o) = self.orphans.take() else { return };
        let row = &o.rows[i];
        if row.name.starts_with(edit::DRAFT_PREFIX) && store_present() != Ok(true) {
            return self.say(&[b"Draft store unavailable; draft kept"]);
        }
        if document_status(&row.path) != E_NOENT {
            return self.say(&[b"Saved path present or unverified; draft kept"]);
        }
        match file_change(&row.name, Some(&row.bytes), None) {
            0 => self.say(&[b"Removed orphan draft for ", &row.path]),
            E_EXIST => self.say(&[b"Draft changed; nothing removed"]),
            _ => self.say(&[b"Cannot remove draft; check again"]),
        }
    }

    fn key(&mut self, code: u32, mods: u32) {
        if mods & (MOD_ALT | MOD_SUPER) != 0 {
            return;
        }
        let ctrl = mods & MOD_CTRL != 0;
        let shift = mods & MOD_SHIFT != 0;
        let letter = |c: u8| ctrl && code | 0x20 == u32::from(c);
        if shift && letter(b'd') {
            return match Orphans::start() {
                Ok(mut o) => {
                    self.project = None;
                    let status = if o.scanning() {
                        b"Checking drafts...".to_vec()
                    } else {
                        o.finish()
                    };
                    self.orphans = Some(o);
                    self.layout();
                    self.say(&[&status]);
                }
                Err(e) => self.say(&[b"Cannot list drafts: ", class(e)]),
            };
        }
        if self.orphans.is_some() {
            return self.orphan_key(code);
        }
        if letter(b'p') || (shift && letter(b'f')) {
            return self.project_start(letter(b'p'));
        }
        if self.project.is_some() {
            return self.project_key(code, mods);
        }
        if code == ESC && self.bar.take().is_some() {
            self.layout();
            return;
        }
        if code == ESC {
            let h = self.h;
            if let Some(result) = self.confirm_exit(|| window_event(h).ok().flatten()) {
                Self::report_draw(result);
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
                let _ = self.save(self.path.clone(), false);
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
    fn report_draw(r: i64) {
        if r < 0 {
            debug(&[&b"draw failed "[..], &num(r)].concat());
        }
    }

    fn draw(&mut self) {
        // Keep dispatching input against its original layout until Resize.
        // Desk may coalesce several resizes, even a shrink followed by a grow.
        if !self.rejected_size {
            let r = self.frame();
            self.rejected_size = r == E_INVAL;
            if !self.rejected_size {
                Self::report_draw(r);
            }
        }
    }

    fn event(&mut self) -> Result<Option<[u32; 4]>, i64> {
        let event = window_event(self.h);
        if !matches!(event, Ok(Some(_))) {
            Self::report_draw(self.settled_draw());
        }
        event
    }

    // No resize accounted for the refusal. Report it once before waiting.
    fn settled_draw(&mut self) -> i64 {
        if core::mem::take(&mut self.rejected_size) {
            E_INVAL
        } else {
            0
        }
    }

    // Close may precede the resize that explains a refused frame. Only
    // after confirming exit can we discard later input without dispatching
    // it. Check at most one Desk queue (64) plus the settings wake.
    fn confirm_exit(&mut self, mut next: impl FnMut() -> Option<[u32; 4]>) -> Option<i64> {
        if !self.may_leave() {
            return None;
        }
        let result = self.settled_draw();
        if result == E_INVAL {
            for _ in 0..65 {
                let Some(ev) = next() else { break };
                if ev[0] == EV_RESIZE {
                    return Some(0);
                }
            }
        }
        Some(result)
    }

    fn frame(&mut self) -> i64 {
        self.px.fill(ui::pal().bg);
        let (w, h) = self.size;
        let unsaved = self.unsaved();
        // Every change of the text redraws, so the power menu learns of it here (GUI20).
        if unsaved != self.declared && window_unsaved(self.h, unsaved) == 0 {
            self.declared = unsaved;
        }
        let Some(c) = Canvas::new(&mut self.px, w) else {
            return E_INVAL;
        };
        let mut c = c.styled(&mut self.look, 1);
        let cols = (w / 8).saturating_sub(1);
        if let Some(o) = &self.orphans {
            c.text(
                4,
                5,
                b"Orphan drafts    Up/Down select    Enter review    Esc close",
                cols,
                ui::pal().fg,
            );
            o.list.draw(&mut c, self.active);
        } else if let Some(p) = &self.project {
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
                b"Ctrl+O  Open a file    Ctrl+Shift+D  Orphan drafts".to_vec()
            } else {
                let mark: &[u8] = if unsaved { b" *" } else { b"" };
                [
                    &self.path[..],
                    mark,
                    b"  ",
                    &num(l as i64),
                    b":",
                    &num(col as i64),
                    b"    Ctrl+Shift+D  Orphan drafts",
                ]
                .concat()
            };
            c.text(4, 4, &title, cols, ui::pal().fg);
        }
        c.text(4, h as i64 - 22, &self.status, cols, ui::pal().fg);
        window_draw(self.h, 0, 0, w as u32, &self.px)
    }
}

fn main() -> u32 {
    #[cfg(editor_resize_test)]
    if args().next() == Some(b"exit-supervisor") {
        for image in [1, 2] {
            let mut child = [0; 4];
            assert_eq!(spawn(image, 0, &mut child), 0);
            assert_eq!(wait(child[0]), 0);
        }
        debug(b"exit controls done");
        return 0;
    }
    let Ok(h) = window_create(W as u64, H as u64) else {
        return 1;
    };
    ui::load_theme(settings_get);
    let cwd = cwd().unwrap_or(b"/").to_vec();
    let mut app = App {
        h,
        rejected_size: false,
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
        orphans: None,
        legacy: false,
        pressed: false,
        slot: Slot::Free,
        tried: 0,
        due_since: None,
        confirm: false,
        pending_create: false,
        declared: false,
        draft_err: false,
    };
    app.layout();
    #[cfg(editor_resize_test)]
    if let Some(mode @ (b"exit-stable" | b"exit-resize")) = args().next() {
        while let Ok(Some(_)) = window_event(h) {}
        app.resize(W + 8, H);
        app.draw();
        assert!(app.rejected_size);
        debug(&[&b"ready "[..], mode].concat());
        assert_eq!(wait_any(&[h]), 0);
        let Ok(Some(ev @ [EV_KEY, ESC, ..])) = app.event() else {
            panic!("expected Escape");
        };
        if mode == b"exit-resize" {
            // Hold Escape until the host has queued a shrink behind it.
            debug(b"queue shrink");
            assert_eq!(wait_any(&[h]), 0);
        }
        app.input(ev);
        panic!("Escape did not exit");
    }
    #[cfg(editor_resize_test)]
    if args().nth(1).is_none() {
        // The real surface is W by H. A stale width forces a real refusal.
        assert_eq!(app.frame(), 0);
        app.resize(W + 8, H);
        app.draw();
        assert_eq!(app.settled_draw(), E_INVAL);
        assert_eq!(app.settled_draw(), 0);
        // A clean close arrives before the empty poll. Later keys must
        // neither run nor excuse the refusal, but a queued resize can.
        app.draw();
        let mut tail = [[EV_KEY, 97, 0, 0]].into_iter();
        assert_eq!(app.confirm_exit(|| tail.next()), Some(E_INVAL));
        assert_eq!(app.confirm_exit(|| panic!()), Some(0));
        app.draw();
        assert!(app.rejected_size);
        let mut tail = [[EV_SETTINGS, 0, 0, 0], [EV_RESIZE, W as u32, H as u32, 0]].into_iter();
        assert_eq!(app.confirm_exit(|| tail.next()), Some(0));
        assert_eq!(app.size, (W + 8, H));
        debug(b"edit close refusal passed");
        app.h = u64::MAX;
        assert_eq!(app.frame(), E_BADHANDLE);
        app.h = h;

        app.path = b"/test".to_vec();
        app.key(b'f' as u32, MOD_CTRL);
        app.resize(W + 16, H);
        app.draw();
        assert!(app.rejected_size);
        // The first shrink ends a full queue. Another key precedes the
        // second shrink. A click at y=340 changes target only after it.
        for _ in 0..63 {
            app.input([EV_FOCUS, 1, 0, 0]);
            app.draw();
        }
        app.input([EV_RESIZE, W as u32 + 8, H as u32, 0]);
        assert!(!app.rejected_size);
        app.draw();
        assert!(app.rejected_size);
        app.input([EV_KEY, 9, 0, 0]);
        app.input([EV_POINTER, 80, 340, 1]);
        app.input([EV_POINTER, 80, 340, 0]);
        assert_eq!(app.bar.as_ref().map(|b| b.focus), Some(2));
        app.input([EV_RESIZE, W as u32, H as u32 - 8, 0]);
        app.draw();
        assert!(!app.rejected_size);
        app.input([EV_POINTER, 80, 340, 1]);
        app.input([EV_POINTER, 80, 340, 0]);
        app.input([EV_KEY, 97, 0, 0]);
        assert!(app.bar.as_ref().is_some_and(|b| b.find.text() == b"a"));
        app.bar = None;
        app.path.clear();

        // A coalesced grow can supersede the shrink before the next poll.
        app.resize(W + 8, H);
        app.draw();
        assert!(app.rejected_size);
        app.input([EV_RESIZE, W as u32 + 16, H as u32, 0]);
        assert!(!app.rejected_size);
        app.draw();
        assert!(app.rejected_size);
        app.input([EV_RESIZE, W as u32, H as u32, 0]);
        app.draw();
        assert!(!app.rejected_size);
        assert_eq!(app.size, (W, H));
        debug(b"edit ordered resize retry passed");
    }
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
            let delay = app.service_deadline();
            match app.event() {
                Ok(Some(ev)) => break ev,
                Ok(None) => {
                    if let Some(o) = app.orphans.as_mut().filter(|o| o.scanning()) {
                        o.advance(&app.path);
                        if !o.scanning() {
                            let status = o.finish();
                            app.say(&[&status]);
                            continue 'events;
                        }
                        continue;
                    }
                    if let Some(p) = app.project.as_mut().filter(|p| p.scan.active()) {
                        p.advance();
                        if !p.scan.active() {
                            let message = p.finish();
                            app.say(&[&message]);
                            continue 'events;
                        }
                        continue;
                    }
                    if let Some(ms) = delay {
                        if wait_timeout(&[h], ms) == 1 {
                            app.autosave();
                            continue 'events;
                        }
                    } else if app.unsaved() && matches!(app.slot, Slot::Ours(_)) && !app.draft_err {
                        if wait_timeout(&[h], AUTOSAVE_MAX_MS) == 1 {
                            app.check_draft();
                            continue 'events;
                        }
                    } else {
                        wait_any(&[h]);
                    }
                }
                Err(_) => return 1,
            }
        };
        app.input(ev);
    }
}

impl App {
    fn input(&mut self, ev: [u32; 4]) {
        match ev[0] {
            EV_KEY => self.key(ev[1], ev[2]),
            EV_POINTER => self.pointer(i64::from(ev[1] as i32), i64::from(ev[2] as i32), ev[3]),
            EV_WHEEL => {
                let (x, y, dz) = (
                    i64::from(ev[1] as i32),
                    i64::from(ev[2] as i32),
                    ev[3] as i32,
                );
                if let Some(o) = &mut self.orphans {
                    o.list.wheel(dz);
                } else if self.project.is_none() && self.area.r.contains(x, y) {
                    self.area.wheel(dz);
                }
            }
            EV_FOCUS => self.active = ev[1] == 1,
            EV_RESIZE => self.resize(ev[1] as usize, ev[2] as usize),
            EV_CLOSE => self.key(ESC, 0),
            EV_SETTINGS => {
                ui::load_theme(settings_get);
            }
            _ => {}
        }
    }
}
