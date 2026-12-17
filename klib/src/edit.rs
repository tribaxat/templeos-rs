//! The editor model of the modern profile (AD12, issue #52): `TextArea`, a
//! multi-line text widget of the shared set `ui` with line numbers, a selection, the
//! clipboard's actions, undo, redo, find and replace-all (GUI35) and a modified state against
//! the saved file, and `location`, which
//! reads the source location at the start of a search result or a compiler diagnostic. Like
//! `ui`, it needs only `alloc`, calls nothing and touches no hardware; an application includes
//! it with `#[path]` beside `ui.rs` and `font.rs`, and performs what a key returns.
use crate::ui::{
    ALT, CTRL, Canvas, Edit, K_DOWN, K_LEFT, K_RIGHT, K_UP, PAD, ROW, Rect, SHIFT, SUPER, pal,
    wheel_top,
};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::ops::Range;

/// Columns of the line-number gutter: five digits and a space.
const GUTTER: usize = 6;
/// Undo records kept; past this the oldest is dropped.
pub const UNDO_MAX: usize = 256;

// One allocation for the entire frontier. The guest maps a page even for a tiny Vec.
const FRONTIER: usize = 128;
const VISITS: usize = 256;
const PATH_BYTES: usize = 76; // GUI30 service name plus the leading slash

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    bytes: [u8; PATH_BYTES],
    len: u8,
    pub dir: bool,
}

impl Entry {
    pub fn path(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

#[derive(Default)]
pub struct Scan {
    pending: Vec<Entry>,
    scheduled: usize,
    pub partial: bool,
}

impl Scan {
    pub fn active(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn pop(&mut self) -> Option<Entry> {
        self.pending.pop()
    }

    pub fn stop(&mut self) {
        self.pending.clear();
        self.partial = true;
    }

    /// Charge once when queuing, including files that won't match. Continue with
    /// already scheduled entries when a limit prevents adding another child.
    pub fn children(&mut self, parent: &[u8], listing: &[u8]) {
        let start = self.pending.len();
        for row in listing.split(|&b| b == 0).filter(|r| r.len() > 1) {
            if self.pending.len() == FRONTIER || self.scheduled == VISITS {
                self.partial = true;
                break;
            }
            let len = parent.len() + row.len();
            if len > PATH_BYTES {
                self.partial = true;
                continue;
            }
            let mut bytes = [0; PATH_BYTES];
            bytes[..parent.len()].copy_from_slice(parent);
            bytes[parent.len()] = b'/';
            bytes[parent.len() + 1..len].copy_from_slice(&row[1..]);
            self.pending.push(Entry {
                bytes,
                len: len as u8,
                dir: row[0] == b'd',
            });
            self.scheduled += 1;
        }
        self.pending[start..].sort_unstable_by(|a, b| b.cmp(a));
    }
}

/// One row per matching line. All rows for a file share its exact saved bytes.
pub struct Hit {
    pub path: Vec<u8>,
    pub line: usize,
    pub col: usize,
    revision: Rc<Vec<u8>>,
}

impl Hit {
    pub fn current(&self, bytes: Option<&[u8]>) -> bool {
        bytes == Some(self.revision.as_slice())
    }
}

#[derive(Default)]
pub struct Results {
    pub rows: Vec<Hit>,
    retained: usize,
}

impl Results {
    /// None is quick-open. Stop before retaining more than 1 MiB of file data.
    pub fn add(&mut self, path: &[u8], bytes: Vec<u8>, query: Option<&[u8]>) -> bool {
        let revision = Rc::new(bytes);
        let mut first = true;
        for (i, line) in revision.split(|&b| b == b'\n').enumerate() {
            let col = match query {
                None => 1,
                Some([]) => return true,
                Some(q) => {
                    let Some(pos) = line.windows(q.len()).position(|s| s == q) else {
                        continue;
                    };
                    pos + 1
                }
            };
            if first {
                self.retained += revision.len();
                first = false;
            }
            if self.retained > 1 << 20 || self.rows.len() == 256 {
                return false;
            }
            self.rows.push(Hit {
                path: path.to_vec(),
                line: i + 1,
                col,
                revision: revision.clone(),
            });
            if query.is_none() {
                break;
            }
        }
        true
    }
}

/// A lifetime has no closing quote after its first scalar. Escapes may be longer.
fn character(s: &[u8]) -> Option<usize> {
    let end = match s.get(1..)? {
        [b'\\', b'x', ..] => 5,
        [b'\\', b'u', b'{', tail @ ..] => 5 + tail.iter().position(|&b| b == b'}')?,
        [b'\\', _, ..] => 3,
        [b'\'', ..] | [] => return None,
        _ => (2..=5).find(|&i| {
            s.get(i) == Some(&b'\'')
                && core::str::from_utf8(&s[1..i]).is_ok_and(|c| c.chars().count() == 1)
        })?,
    };
    (s.get(end) == Some(&b'\'')).then_some(end + 1)
}

pub(crate) fn source_ink(color: u32, selected: bool) -> u32 {
    if selected { pal().fg } else { color }
}

/// Line-local Rust tokens. Consume whole identifiers even across a horizontal scroll.
pub(crate) fn token(s: &[u8]) -> (usize, u32) {
    let (keyword, string, number, comment) = match crate::ui::theme().0 {
        crate::ui::Theme::Light => (pal().heading, 0x17613c, 0x884400, pal().dim),
        crate::ui::Theme::Dark => (0x79caff, 0x91d6a3, 0xffcd78, 0x99a5b8),
        crate::ui::Theme::Contrast => (pal().heading, 0x91d6a3, 0xffcd78, pal().dim),
    };
    if s.starts_with(b"//") {
        return (s.len(), comment);
    }
    if s[0] == b'\''
        && let Some(n) = character(s)
    {
        return (n, string);
    }
    if s[0] == b'"' {
        let mut escaped = false;
        for (i, &b) in s.iter().enumerate().skip(1) {
            if !escaped && b == b'"' {
                return (i + 1, string);
            }
            escaped = !escaped && b == b'\\';
        }
        return (s.len(), string);
    }
    let n = s
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
        .count();
    let color = match &s[..n] {
        b"fn" | b"let" | b"mut" | b"pub" | b"const" | b"struct" | b"impl" | b"enum" | b"match"
        | b"if" | b"else" | b"for" | b"in" | b"while" | b"loop" | b"return" | b"use" | b"mod"
        | b"trait" | b"type" | b"as" | b"unsafe" => keyword,
        [b'0'..=b'9', ..] => number,
        _ => pal().fg,
    };
    (n.max(1), color)
}

/// One change: at `at`, the bytes `gone` were replaced by `added`, with the cursor and anchor
/// as they were before it.
struct Undo {
    at: usize,
    gone: Vec<u8>,
    added: Vec<u8>,
    cur: usize,
    anchor: usize,
}

/// Lines of text, at most `max` bytes, with a cursor and a selection between the cursor and
/// its anchor, scrolled to keep the cursor in view.
pub struct TextArea {
    pub r: Rect,
    text: Vec<u8>,
    max: usize,
    cur: usize,
    anchor: usize,
    /// The column Up and Down keep across shorter lines.
    want: Option<usize>,
    /// The first line and the first column shown.
    top: usize,
    left: usize,
    undo: Vec<Undo>,
    /// Records undone since the last change, the next to redo last; a change clears them.
    redo: Vec<Undo>,
    /// The undo depth at which the text is the saved one; `None` once that state is lost.
    clean: Option<usize>,
    /// Whether a typed byte may join the last undo record.
    join: bool,
    /// While the left button is held: whether its press began inside the area.
    press: Option<bool>,
}

/// Whether `insert` keeps the byte: printable ASCII, tab, line feed and bytes of UTF-8.
fn kept(c: &u8) -> bool {
    matches!(*c, b'\t' | b'\n' | 0x20..=0x7E | 0x80..=0xFF)
}

/// Whether `c` continues a UTF-8 sequence.
fn cont(c: u8) -> bool {
    c & 0xC0 == 0x80
}

/// Drops a UTF-8 sequence left incomplete at the end of a truncated `b`.
fn whole(b: &mut Vec<u8>) {
    let Some(i) = b.iter().rposition(|&c| !cont(c)) else {
        return;
    };
    let need = match b[i] {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    };
    if b.len() - i < need {
        b.truncate(i);
    }
}

impl TextArea {
    pub fn new(r: Rect, max: usize) -> TextArea {
        TextArea {
            r,
            text: Vec::new(),
            max,
            cur: 0,
            anchor: 0,
            want: None,
            top: 0,
            left: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            clean: Some(0),
            join: false,
            press: None,
        }
    }

    /// Replaces the text with `t`, unmodified, with the cursor at the start and no undo; false,
    /// and nothing changes, when `t` is longer than the bound.
    pub fn load(&mut self, t: Vec<u8>) -> bool {
        if t.len() > self.max {
            return false;
        }
        *self = TextArea {
            text: t,
            ..TextArea::new(self.r, self.max)
        };
        true
    }

    pub fn text(&self) -> &[u8] {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cur
    }

    /// The selection as a range of bytes, empty when there is none.
    pub fn selection(&self) -> Range<usize> {
        self.cur.min(self.anchor)..self.cur.max(self.anchor)
    }

    pub fn selected(&self) -> &[u8] {
        &self.text[self.selection()]
    }

    /// Whether the text differs from the one loaded or last saved.
    pub fn modified(&self) -> bool {
        self.clean != Some(self.undo.len())
    }

    /// The current text is the saved one.
    pub fn mark_saved(&mut self) {
        self.clean = Some(self.undo.len());
        self.join = false;
    }

    fn line_start(&self, pos: usize) -> usize {
        self.text[..pos]
            .iter()
            .rposition(|&c| c == b'\n')
            .map_or(0, |i| i + 1)
    }

    /// The start of the character holding `pos`: back over at most three continuation bytes,
    /// so a stray continuation byte joins the character before it.
    fn start(&self, pos: usize) -> usize {
        let mut p = pos.min(self.text.len());
        for _ in 0..3 {
            if p > 0 && p < self.text.len() && cont(self.text[p]) {
                p -= 1;
            }
        }
        p
    }

    /// The start of the character before `pos`: a UTF-8 sequence is stepped over whole.
    fn prev(&self, pos: usize) -> usize {
        self.start(pos.saturating_sub(1))
    }

    /// The start of the character after `pos`.
    fn next(&self, pos: usize) -> usize {
        let mut p = (pos + 1).min(self.text.len());
        for _ in 0..3 {
            if p < self.text.len() && cont(self.text[p]) {
                p += 1;
            }
        }
        p
    }

    fn line_end(&self, pos: usize) -> usize {
        self.text[pos..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(self.text.len(), |i| pos + i)
    }

    fn line_of(&self, pos: usize) -> usize {
        self.text[..pos].iter().filter(|&&c| c == b'\n').count()
    }

    /// The start of line `n` (from 0), or of the last line when there are fewer.
    fn start_of(&self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        let mut lf = self.text.iter().enumerate().filter(|&(_, &c)| c == b'\n');
        match lf.nth(n - 1) {
            Some((i, _)) => i + 1,
            None => self.line_start(self.text.len()),
        }
    }

    /// The position in line `n`, column `col` (both from 0), cut to the line.
    fn at(&self, n: usize, col: usize) -> usize {
        let s = self.start_of(n);
        s + col.min(self.line_end(s) - s)
    }

    /// The cursor's line and column, both from 1.
    pub fn position(&self) -> (usize, usize) {
        let s = self.line_start(self.cur);
        (self.line_of(self.cur) + 1, self.cur - s + 1)
    }

    /// The line the cursor is on, without its line feed.
    pub fn current_line(&self) -> &[u8] {
        &self.text[self.line_start(self.cur)..self.line_end(self.cur)]
    }

    /// Puts the cursor at `line`, `col` (both from 1, cut to the text) with the line in view.
    /// The column counts bytes; one inside a UTF-8 character goes to the character's start.
    pub fn goto(&mut self, line: usize, col: usize) {
        let p = self.at(line.saturating_sub(1), col.saturating_sub(1));
        self.go(p, false);
    }

    fn rows(&self) -> usize {
        ((self.r.parts().3 - 2 * PAD) / ROW).max(1) as usize
    }

    fn cols(&self) -> usize {
        (((self.r.parts().2 - 2 * PAD) / 8).max(0) as usize)
            .saturating_sub(GUTTER)
            .max(1)
    }

    /// Moves the cursor to `pos`, cut to the text; the anchor follows unless `extend`.
    fn go(&mut self, pos: usize, extend: bool) {
        self.cur = self.start(pos);
        if !extend {
            self.anchor = self.cur;
        }
        self.want = None;
        self.join = false;
        let (line, col) = (self.line_of(self.cur), self.cur - self.line_start(self.cur));
        let (rows, cols) = (self.rows(), self.cols());
        if line < self.top {
            self.top = line;
        } else if line >= self.top + rows {
            self.top = line + 1 - rows;
        }
        if col < self.left {
            self.left = col;
        } else if col >= self.left + cols {
            self.left = col + 1 - cols;
        }
    }

    /// Moves the cursor `d` lines down (up when negative), keeping its column.
    fn vertical(&mut self, d: isize, extend: bool) {
        let col = self.want.unwrap_or(self.cur - self.line_start(self.cur));
        let line = self.line_of(self.cur).saturating_add_signed(d);
        let last = self.line_of(self.text.len());
        self.go(self.at(line.min(last), col), extend);
        self.want = Some(col);
    }

    /// Replaces `s` with `add`, recording the change for undo; typed bytes join one record.
    /// Every change ends redo.
    fn replace(&mut self, s: Range<usize>, add: &[u8]) {
        self.redo.clear();
        let saved_here = self.clean == Some(self.undo.len());
        let joins = self.join
            && s.is_empty()
            && add.len() == 1
            && !saved_here
            && matches!(self.undo.last(), Some(u) if u.gone.is_empty() && u.at + u.added.len() == s.start);
        match self.undo.last_mut() {
            Some(u) if joins => u.added.push(add[0]),
            _ => {
                // With redo cleared, the saved state above this depth can never come back.
                if self.clean.is_some_and(|c| c > self.undo.len()) {
                    self.clean = None;
                }
                if self.undo.len() == UNDO_MAX {
                    self.undo.remove(0);
                    self.clean = self.clean.and_then(|c| c.checked_sub(1));
                }
                self.undo.push(Undo {
                    at: s.start,
                    gone: self.text[s.clone()].to_vec(),
                    added: add.to_vec(),
                    cur: self.cur,
                    anchor: self.anchor,
                });
            }
        }
        self.text.splice(s.clone(), add.iter().copied());
        self.go(s.start + add.len(), false);
        self.join = add.len() == 1 && add[0] != b'\n';
    }

    /// Takes back the last change; whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some(u) = self.undo.pop() else {
            return false;
        };
        let end = (u.at + u.added.len()).min(self.text.len());
        self.text.splice(u.at.min(end)..end, u.gone.iter().copied());
        self.go(u.anchor, false);
        self.go(u.cur, true);
        self.redo.push(u);
        true
    }

    /// Whether an undone change can be made again.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Makes the last undone change again, with the cursor after it; whether there was one.
    pub fn redo(&mut self) -> bool {
        let Some(u) = self.redo.pop() else {
            return false;
        };
        let end = (u.at + u.gone.len()).min(self.text.len());
        self.text
            .splice(u.at.min(end)..end, u.added.iter().copied());
        self.go(u.at + u.added.len(), false);
        self.undo.push(u);
        true
    }

    /// Whether `p` is the start of a character or the end of the text.
    fn boundary(&self, p: usize) -> bool {
        self.text.get(p).is_none_or(|&c| !cont(c))
    }

    /// A pattern find and replace accept: not empty, only bytes `insert` keeps, whole UTF-8.
    fn pattern(pat: &[u8]) -> Result<(), &'static [u8]> {
        let mut w = pat.to_vec();
        whole(&mut w);
        match pat {
            [] => Err(b"empty pattern"),
            [c, ..] if cont(*c) || w.len() != pat.len() || !pat.iter().all(kept) => {
                Err(b"invalid pattern")
            }
            _ => Ok(()),
        }
    }

    /// Whether `pat` occurs at `p` on character boundaries.
    fn matches(&self, p: usize, pat: &[u8]) -> bool {
        self.text[p..].starts_with(pat) && self.boundary(p) && self.boundary(p + pat.len())
    }

    /// Selects the next occurrence of `pat` after the cursor or the selection, wrapping to
    /// the start; its line and column from 1. A refused pattern or no match changes nothing.
    pub fn find_next(&mut self, pat: &[u8]) -> Result<(usize, usize), &'static [u8]> {
        Self::pattern(pat)?;
        let from = self.selection().end;
        let p = (from..self.text.len())
            .chain(0..from)
            .find(|&p| self.matches(p, pat))
            .ok_or(&b"no match"[..])?;
        self.go(p, false);
        self.go(p + pat.len(), true);
        Ok((self.line_of(p) + 1, p - self.line_start(p) + 1))
    }

    /// Replaces every occurrence of `pat`, left to right without overlap, with `with`, as one
    /// change; the count. Nothing changes unless at least one is replaced and the result fits.
    pub fn replace_all(&mut self, pat: &[u8], with: &[u8]) -> Result<usize, &'static [u8]> {
        Self::pattern(pat)?;
        if !with.iter().all(kept) {
            return Err(b"invalid replacement");
        }
        if with == pat {
            return Err(b"no change");
        }
        // The replaced text from the first match to the end of the last.
        let (mut out, mut n, mut first, mut end, mut i) = (Vec::new(), 0, None, 0, 0);
        while i < self.text.len() {
            // The result holds at least `out`: refuse before it grows past the bound.
            if out.len() > self.max {
                return Err(b"no room");
            }
            if self.matches(i, pat) {
                first.get_or_insert(i);
                out.extend_from_slice(with);
                i += pat.len();
                end = i;
                n += 1;
                continue;
            }
            if first.is_some() {
                out.push(self.text[i]);
            }
            i += 1;
        }
        let Some(first) = first else {
            return Err(b"no match");
        };
        out.truncate(out.len() - (self.text.len() - end));
        if self.text.len() - (end - first) + out.len() > self.max {
            return Err(b"no room");
        }
        self.replace(first..end, &out);
        Ok(n)
    }

    /// Removes the selection; whether there was one.
    pub fn delete_selection(&mut self) -> bool {
        let s = self.selection();
        if s.is_empty() {
            return false;
        }
        self.replace(s, b"");
        true
    }

    /// Replaces the selection with the bytes of `b` that `kept` admits, as many as the bound
    /// leaves room for; whether the text changed. Without such a byte nothing changes.
    pub fn insert(&mut self, b: &[u8]) -> bool {
        if !b.iter().any(kept) {
            return false;
        }
        let s = self.selection();
        let room = self.max.saturating_sub(self.text.len() - s.len());
        let mut add: Vec<u8> = b
            .iter()
            .copied()
            .filter(kept)
            .take(room.saturating_add(1))
            .collect();
        if add.len() > room {
            add.truncate(room);
            whole(&mut add);
        }
        // Nothing fits: the selection stays rather than being deleted.
        if add.is_empty() {
            return false;
        }
        self.replace(s, &add);
        true
    }

    /// Replaces the text with `t` as one change, so undo shows the text before it and redo
    /// `t` again (GUI71). Only the differing middle is recorded, and the cursor ends after it.
    /// False, and nothing changes, when `t` is the text already or longer than the bound.
    pub fn restore(&mut self, t: &[u8]) -> bool {
        if t.len() > self.max || t == &self.text[..] {
            return false;
        }
        let head = common(&self.text, t);
        let tail = common_end(&self.text[head..], &t[head..]);
        self.replace(head..self.text.len() - tail, &t[head..t.len() - tail]);
        true
    }

    /// Printable keys and Enter type; Backspace deletes; the arrows move, and with Shift
    /// select; Ctrl+Left and Ctrl+Right go to the line's start and end, Ctrl+Up and Ctrl+Down
    /// a page; Ctrl+A selects all, Ctrl+Z undoes, Ctrl+Y and Ctrl+Shift+Z redo; Ctrl+C, Ctrl+X
    /// and Ctrl+V ask for the clipboard as `ui::TextField` does. Tab types a tab byte like any
    /// printable key; Shift+Tab and Esc are the owner's.
    pub fn key(&mut self, code: u32, mods: u32) -> Edit {
        let changed = |b: bool| if b { Edit::Changed } else { Edit::None };
        let shift = mods & SHIFT != 0;
        let page = self.rows() as isize;
        if mods & (CTRL | ALT | SUPER) == CTRL {
            let some = !self.selection().is_empty();
            match code {
                K_LEFT => self.go(self.line_start(self.cur), shift),
                K_RIGHT => self.go(self.line_end(self.cur), shift),
                K_UP => self.vertical(-page, shift),
                K_DOWN => self.vertical(page, shift),
                0x41 | 0x61 => {
                    self.go(0, false);
                    self.go(self.text.len(), true);
                }
                0x43 | 0x63 if some => return Edit::Copy(self.selected().to_vec()),
                0x58 | 0x78 if some => return Edit::Cut(self.selected().to_vec()),
                0x56 | 0x76 => return Edit::Paste,
                0x5A | 0x7A if shift => return changed(self.redo()),
                0x5A | 0x7A => return changed(self.undo()),
                0x59 | 0x79 => return changed(self.redo()),
                _ => {}
            }
            return Edit::None;
        }
        if mods & (ALT | SUPER) != 0 {
            return Edit::None;
        }
        match code {
            0x20..=0x7E | 0x0A | 9 if !shift || code != 9 => {
                return changed(self.insert(&[code as u8]));
            }
            8 if self.delete_selection() => return Edit::Changed,
            8 if self.cur > 0 => {
                self.replace(self.prev(self.cur)..self.cur, b"");
                return Edit::Changed;
            }
            // Without Shift, a selection collapses to the edge the arrow points to.
            K_LEFT if !shift && !self.selection().is_empty() => {
                self.go(self.selection().start, false)
            }
            K_RIGHT if !shift && !self.selection().is_empty() => {
                self.go(self.selection().end, false)
            }
            K_LEFT => self.go(self.prev(self.cur), shift),
            K_RIGHT => self.go(self.next(self.cur), shift),
            K_UP => self.vertical(-1, shift),
            K_DOWN => self.vertical(1, shift),
            _ => {}
        }
        Edit::None
    }

    /// Wheel steps scroll the lines, at most until the last line is the bottom row; the cursor
    /// stays, and the next move of it scrolls it back into view (GUI9).
    pub fn wheel(&mut self, dz: i32) {
        let most = (self.line_of(self.text.len()) + 1).saturating_sub(self.rows());
        self.top = wheel_top(self.top, dz, most);
    }

    /// Every pointer event of the window, at `(x, y)` with `buttons`: a left press inside the
    /// area puts the cursor under it, and moving with that press held selects up to the
    /// pointer. A press that began elsewhere changes nothing until it is released.
    pub fn pointer(&mut self, x: i64, y: i64, buttons: u32) {
        if buttons & 1 == 0 {
            self.press = None;
            return;
        }
        let first = self.press.is_none();
        if first {
            self.press = Some(self.r.contains(x, y));
        }
        if self.press == Some(true) {
            let (rx, ry, _, _) = self.r.parts();
            let off = |p: i64, o: i64, pad: i64, unit: i64| {
                (p.saturating_sub(o).saturating_sub(pad).max(0) / unit) as usize
            };
            let row = self.top.saturating_add(off(y, ry, PAD, ROW));
            let col = self
                .left
                .saturating_add(off(x, rx, PAD + GUTTER as i64 * 8, 8));
            let last = self.line_of(self.text.len());
            self.go(self.at(row.min(last), col), !first);
        }
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        self.draw_source(c, focused, false);
    }

    pub fn draw_source(&self, c: &mut Canvas, focused: bool, rust: bool) {
        c.chrome(self.r, pal().field, focused);
        let (rx, ry, _, _) = self.r.parts();
        let (cols, sel) = (self.cols(), self.selection());
        let tx = rx + PAD + GUTTER as i64 * 8;
        let cur_line = self.line_of(self.cur);
        let mut start = self.start_of(self.top);
        for n in 0..self.rows() {
            let li = self.top + n;
            let end = self.line_end(start);
            let y = ry + PAD + n as i64 * ROW;
            let mut num = [b' '; 5];
            let mut v = li + 1;
            for d in num.iter_mut().rev() {
                *d = b'0' + (v % 10) as u8;
                v /= 10;
                if v == 0 {
                    break;
                }
            }
            let fg = if li == cur_line { pal().fg } else { pal().dim };
            c.mono(rx + PAD + 1, y, &num, 5, fg);
            // The line's bytes from column `left`, and its line feed as one cell.
            let shown = (start + self.left..=end).take(cols);
            let (mut next, mut color) = (start, pal().fg);
            for (i, p) in shown.enumerate() {
                let cx = tx + i as i64 * 8;
                if sel.contains(&p) {
                    c.fill(Rect::new(cx, y, 8, ROW), pal().sel);
                }
                if p < end {
                    while rust && next <= p {
                        let (len, fg) = token(&self.text[next..end]);
                        next += len;
                        color = fg;
                    }
                    // Keep the CR cell for byte positions without displaying a fallback '?'.
                    if !self.text[p..].starts_with(b"\r\n") {
                        c.mono(
                            cx,
                            y,
                            &self.text[p..p + 1],
                            1,
                            source_ink(color, sel.contains(&p)),
                        );
                    }
                }
                if focused && p == self.cur {
                    c.fill(Rect::new(cx, y, 1, ROW), pal().focus);
                }
            }
            if end == self.text.len() {
                break;
            }
            start = end + 1;
        }
    }
}

/// A decimal number of 1 to 9 digits at the start of `s`, and the rest.
fn number(s: &[u8]) -> Option<(u32, &[u8])> {
    let n = s.iter().take_while(|c| c.is_ascii_digit()).count();
    if n == 0 || n > 9 {
        return None;
    }
    let v = s[..n]
        .iter()
        .fold(0u32, |v, &d| v * 10 + u32::from(d - b'0'));
    Some((v, &s[n..]))
}

/// The source location at the start of `line`: `grep -n`'s `path:line:` (docs/AD10-Text-
/// Contract.md) or a compiler's `path:line:column:`, either after leading blanks and rustc's
/// `--> `, which may end the line after the line or column. The path (without a colon, as no
/// name holds one), the line from 1 and the column, 0 when absent. A match whose text begins
/// with digits and a colon reads them as a column; the line is right either way.
pub fn location(line: &[u8]) -> Option<(&[u8], u32, u32)> {
    let s = line.trim_ascii_start();
    let s = s.strip_prefix(b"--> ").unwrap_or(s);
    let colon = s.iter().position(|&c| c == b':')?;
    let (path, rest) = (&s[..colon], &s[colon + 1..]);
    let (ln, rest) = number(rest)?;
    if path.is_empty() || ln == 0 {
        return None;
    }
    match rest {
        [] => Some((path, ln, 0)),
        [b':', tail @ ..] => match number(tail) {
            Some((col, [] | [b':', ..])) => Some((path, ln, col)),
            _ => Some((path, ln, 0)),
        },
        _ => None,
    }
}

/// Bytes `a` and `b` share at their start.
fn common(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// Bytes `a` and `b` share at their end.
fn common_end(a: &[u8], b: &[u8]) -> usize {
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
}

/// Bytes of a draft's header at most: four lines with a path of `PATH_BYTES` (GUI71).
pub const DRAFT_HEAD: usize = 160;

/// FNV-1a, 64 bits: a draft's name and its checksums.
pub fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325, |h, &c| {
        (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3)
    })
}

fn hex(v: u64) -> [u8; 16] {
    core::array::from_fn(|i| b"0123456789abcdef"[(v >> (60 - 4 * i)) as usize & 15])
}

fn decimal(v: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut v = v;
    loop {
        out.insert(0, b'0' + (v % 10) as u8);
        v /= 10;
        if v == 0 {
            return out;
        }
    }
}

/// The file service name of the draft of the absolute `path`: a top-level file, which belongs
/// to no project (GUI30). Two paths can share a name; the draft's own path line tells them apart.
pub fn legacy_draft(path: &[u8]) -> Vec<u8> {
    [&b"EditDraft-"[..], &hex(fnv(path)), b".TXT"].concat()
}

pub const DRAFT_DIR: &[u8] = b"EditDrafts";
pub const DRAFT_PREFIX: &[u8] = b"EditDrafts/";

/// Exactly 256 possible leaves, independent of concurrent creators. A
/// collision is a held slot, never permission to replace another path.
pub fn draft_name(path: &[u8]) -> Vec<u8> {
    [DRAFT_PREFIX, b"EditDraft-", &hex(fnv(path))[14..], b".TXT"].concat()
}

pub fn draft_candidate(name: &[u8]) -> bool {
    let (leaf, len) = match name.strip_prefix(DRAFT_PREFIX) {
        Some(leaf) => (leaf, 2),
        None => (name, 16),
    };
    leaf.strip_prefix(b"EditDraft-")
        .and_then(|s| s.strip_suffix(b".TXT"))
        .is_some_and(|s| s.len() == len && s.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Reuse the inline search entry so a full legacy listing does not need
/// one guest page per name. Only the two exact filename shapes qualify.
pub fn draft_entries(prefix: &[u8], listing: &[u8], pending: &mut Vec<Entry>) -> bool {
    let mut skipped = false;
    for row in listing.split(|&b| b == 0).filter(|row| !row.is_empty()) {
        let len = prefix.len() + row.len() - 1;
        if len > PATH_BYTES {
            skipped = true;
            continue;
        }
        let mut bytes = [0; PATH_BYTES];
        bytes[..prefix.len()].copy_from_slice(prefix);
        bytes[prefix.len()..len].copy_from_slice(&row[1..]);
        if draft_candidate(&bytes[..len]) {
            if row[0] == b'f' {
                pending.push(Entry {
                    bytes,
                    len: len as u8,
                    dir: false,
                });
            } else {
                skipped = true;
            }
        }
    }
    skipped
}

/// An orphan must name an ordinary document, not another recovery file.
/// The service still validates the path and permissions on lookup.
pub fn orphan_path<'a>(name: &[u8], bytes: &'a [u8], max: usize) -> Option<&'a [u8]> {
    let d = draft_decode(bytes, max).ok()?;
    let path = d.path.strip_prefix(b"/")?;
    if path.starts_with(DRAFT_PREFIX)
        || path == DRAFT_DIR
        || draft_candidate(path)
        || path
            .split(|&b| b == b'/')
            .any(|s| s.is_empty() || s.starts_with(b"."))
        || (name != draft_name(d.path) && name != legacy_draft(d.path))
    {
        return None;
    }
    Some(d.path)
}

/// A decoded draft: the file it belongs to, the length and checksum of the saved file it
/// started from (`None` for a file that did not exist), and the unsaved text.
#[derive(Debug, PartialEq)]
pub struct Draft<'a> {
    pub path: &'a [u8],
    pub base: Option<(usize, u64)>,
    pub text: &'a [u8],
}

/// The bytes of a draft of `text` for `path`, started from the saved bytes `base`.
pub fn draft_encode(path: &[u8], base: Option<&[u8]>, text: &[u8]) -> Vec<u8> {
    let sum = |b: &[u8]| [&decimal(b.len())[..], b" ", &hex(fnv(b))].concat();
    let base = base.map_or(b"-".to_vec(), sum);
    [
        &b"edit-draft 1\npath "[..],
        path,
        b"\nbase ",
        &base,
        b"\ntext ",
        &sum(text),
        b"\n",
        text,
    ]
    .concat()
}

/// The value of the header line `key` at the start of `rest`, which then follows the line.
fn field<'a>(rest: &mut &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let end = rest.iter().take(DRAFT_HEAD).position(|&c| c == b'\n')?;
    let v = rest[..end].strip_prefix(key)?.strip_prefix(b" ")?;
    *rest = &rest[end + 1..];
    Some(v)
}

/// `<decimal length> <16 hex digits>`, as `draft_encode` writes it.
fn sum(v: &[u8]) -> Option<(usize, u64)> {
    let (len, h) = (v.get(..v.len().checked_sub(17)?)?, &v[v.len() - 17..]);
    // Only the digits `decimal` writes: no leading zero, so one length has one spelling.
    let digits = len.iter().all(u8::is_ascii_digit) && (len == b"0" || len.first() != Some(&b'0'));
    if len.is_empty() || len.len() > 9 || !digits || h[0] != b' ' {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).filter(|_| !c.is_ascii_uppercase());
    let h = h[1..]
        .iter()
        .try_fold(0u64, |a, &c| Some(a << 4 | u64::from(digit(c)?)))?;
    let len = len.iter().fold(0, |a, &d| a * 10 + usize::from(d - b'0'));
    Some((len, h))
}

/// Reads a draft, refusing anything `draft_encode` would not write for text of at most `max`
/// bytes: `unknown format`, `bad header`, `oversize`, `torn` for a text of another length, and
/// `corrupt` for a text with another checksum.
pub fn draft_decode(b: &[u8], max: usize) -> Result<Draft<'_>, &'static [u8]> {
    let mut rest = b;
    if field(&mut rest, b"edit-draft") != Some(b"1") {
        return Err(b"unknown format");
    }
    let path = field(&mut rest, b"path").ok_or(&b"bad header"[..])?;
    if !path.starts_with(b"/")
        || path.len() > PATH_BYTES
        || !path.iter().all(|c| (0x20..0x7F).contains(c))
    {
        return Err(b"bad header");
    }
    let base = match field(&mut rest, b"base") {
        Some(b"-") => None,
        Some(v) => Some(sum(v).ok_or(&b"bad header"[..])?),
        None => return Err(b"bad header"),
    };
    let (len, h) = field(&mut rest, b"text")
        .and_then(sum)
        .ok_or(&b"bad header"[..])?;
    if len > max {
        return Err(b"oversize");
    }
    if rest.len() != len {
        return Err(b"torn");
    }
    if fnv(rest) != h {
        return Err(b"corrupt");
    }
    Ok(Draft {
        path,
        base,
        text: rest,
    })
}

/// What happened to the saved file since a draft was taken.
#[derive(Debug, PartialEq)]
pub enum Since {
    /// It holds the bytes the draft started from.
    Same,
    /// Another writer changed it, or created it.
    Changed,
    /// It no longer exists.
    Missing,
}

/// The line and column, from 1, where the draft's text first differs from the saved bytes
/// (`None` for a missing file), and what happened to the file since the draft; `None` when
/// the draft holds exactly the saved bytes.
pub fn draft_compare(d: &Draft, saved: Option<&[u8]>) -> Option<(usize, usize, Since)> {
    let file = saved.unwrap_or_default();
    if saved == Some(d.text) {
        return None;
    }
    let p = common(d.text, file);
    let line = d.text[..p].iter().filter(|&&c| c == b'\n').count() + 1;
    let col = p - d.text[..p]
        .iter()
        .rposition(|&c| c == b'\n')
        .map_or(0, |i| i + 1)
        + 1;
    let since = match (saved, d.base) {
        (None, _) => Since::Missing,
        (Some(f), Some(base)) if base == (f.len(), fnv(f)) => Since::Same,
        _ => Since::Changed,
    };
    Some((line, col, since))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{DIM, FG, FIELD, FOCUS, SEL};
    use alloc::vec;

    fn area(text: &[u8]) -> TextArea {
        let mut t = TextArea::new(Rect::new(0, 0, 200, 70), 64);
        assert!(t.load(text.to_vec()));
        t
    }

    fn typed(t: &mut TextArea, s: &[u8]) {
        for &b in s {
            t.key(u32::from(b), 0);
        }
    }

    #[test]
    fn locations_of_results_and_diagnostics() {
        type Case = (&'static [u8], Option<(&'static [u8], u32, u32)>);
        let cases: [Case; 14] = [
            (b"w/a.txt:12:hit", Some((b"w/a.txt", 12, 0))),
            (
                b"tree/sub/b space.txt:2:hit B",
                Some((b"tree/sub/b space.txt", 2, 0)),
            ),
            (b"w/a.txt:3:", Some((b"w/a.txt", 3, 0))),
            (b"src/main.rs:4:5: error: x", Some((b"src/main.rs", 4, 5))),
            (b"  --> src/main.rs:4:5", Some((b"src/main.rs", 4, 5))),
            (b"--> /w/b.txt:7", Some((b"/w/b.txt", 7, 0))),
            (b"w/a.txt:12:3 apples", Some((b"w/a.txt", 12, 0))),
            (b"w/a.txt:12:34:x", Some((b"w/a.txt", 12, 34))),
            (b"error[E0308]: mismatched types", None),
            (b"12:only a line", None),
            (b":3:x", None),
            (b"a.txt:0:x", None),
            (b"a.txt:1234567890:x", None),
            (b"", None),
        ];
        for (line, want) in cases {
            assert_eq!(location(line), want, "{:?}", core::str::from_utf8(line));
        }
        assert_eq!(location(b"a.txt:x"), None);
        assert_eq!(location(b"C:/x.rs:3:1"), None);
    }

    #[test]
    fn typing_moving_and_lines() {
        let mut t = area(b"");
        typed(&mut t, b"ab\ncde\nf");
        assert_eq!(t.text(), b"ab\ncde\nf");
        assert_eq!(t.position(), (3, 2));
        t.key(K_UP, 0);
        assert_eq!(t.position(), (2, 2));
        t.key(K_RIGHT, CTRL);
        assert_eq!((t.position(), t.current_line()), ((2, 4), &b"cde"[..]));
        // Up keeps the column across a shorter line.
        t.key(K_UP, 0);
        assert_eq!(t.position(), (1, 3));
        t.key(K_DOWN, 0);
        assert_eq!(t.position(), (2, 4));
        t.key(K_LEFT, CTRL);
        assert_eq!(t.position(), (2, 1));
        t.key(K_DOWN, CTRL);
        assert_eq!(t.position(), (3, 1));
        t.key(K_UP, CTRL);
        assert_eq!(t.position(), (1, 1));
        t.goto(2, 3);
        assert_eq!(t.cursor(), 5);
        t.goto(99, 99);
        assert_eq!(t.cursor(), 8);
        t.goto(0, 0);
        assert_eq!(t.cursor(), 0);
        // Backspace joins lines; the bound stops typing.
        t.goto(2, 1);
        t.key(8, 0);
        assert_eq!(t.text(), b"abcde\nf");
        let mut s = TextArea::new(Rect::new(0, 0, 200, 70), 3);
        typed(&mut s, b"abcd");
        assert_eq!(s.text(), b"abc");
        assert!(!s.load(b"abcd".to_vec()));
        assert_eq!(s.text(), b"abc");
        // Control bytes other than tab and line feed are dropped from a paste.
        let mut p = area(b"");
        assert!(!p.insert(b"\r\x01"));
        assert!(p.insert(b"a\r\n\tb\xC3\xA9"));
        assert_eq!(p.text(), b"a\n\tb\xC3\xA9");
        // A UTF-8 character moves and deletes whole, and a paste never ends inside one.
        p.key(K_LEFT, 0);
        assert_eq!(p.cursor(), 4);
        p.key(K_RIGHT, 0);
        assert_eq!(p.cursor(), 6);
        p.key(8, 0);
        assert_eq!(p.text(), b"a\n\tb");
        let mut u = TextArea::new(Rect::new(0, 0, 200, 70), 4);
        u.insert(b"ab");
        assert!(!u.insert(b"\xE2\x82\xAC"));
        assert!(u.insert(b"\xC3\xA9"));
        assert_eq!(u.text(), b"ab\xC3\xA9");
        // A column or a move into a character lands on its start.
        let mut e = area(b"\xC3\xA9\xC3\xA9");
        e.goto(1, 2);
        typed(&mut e, b"x");
        assert_eq!(e.text(), b"x\xC3\xA9\xC3\xA9");
        let mut e = area(b"\xC3\xA9\xC3\xA9\nabc");
        e.goto(2, 2);
        e.key(K_UP, 0);
        assert_eq!(e.cursor(), 0);
        // A character that does not fit leaves the selection in place.
        let mut f = TextArea::new(Rect::new(0, 0, 200, 70), 4);
        f.insert(b"abcd");
        f.goto(1, 2);
        f.key(K_RIGHT, SHIFT);
        assert!(!f.insert(b"\xE2\x82\xAC"));
        assert_eq!((f.text(), f.selected()), (&b"abcd"[..], &b"b"[..]));
        assert_eq!(p.key(u32::from(b'q'), CTRL | ALT), Edit::None);
        assert_eq!(p.key(u32::from(b'q'), SUPER), Edit::None);
        assert_eq!(p.key(u32::from(b'v'), CTRL | SUPER), Edit::None);
        assert_eq!(p.key(8, SUPER), Edit::None);
        assert_eq!(p.key(9, SHIFT), Edit::None);
        assert_eq!(p.key(9, CTRL), Edit::None);
    }

    #[test]
    fn typed_tab() {
        // An empty buffer, then the cursor at the end: one byte each, joined into one record.
        let mut t = area(b"");
        assert_eq!(t.key(9, 0), Edit::Changed);
        typed(&mut t, b"a");
        t.key(9, 0);
        assert_eq!((t.text(), t.cursor()), (&b"\ta\t"[..], 3));
        assert!(t.undo());
        assert_eq!(t.text(), b"");
        assert!(t.redo());
        assert_eq!(t.text(), b"\ta\t");
        // Over a selection it replaces it; at the bound it changes nothing.
        t.key(u32::from(b'a'), CTRL);
        t.key(9, 0);
        assert_eq!(t.text(), b"\t");
        let mut f = TextArea::new(Rect::new(0, 0, 200, 70), 2);
        typed(&mut f, b"ab");
        assert_eq!(f.key(9, 0), Edit::None);
        assert_eq!(f.text(), b"ab");
    }

    #[test]
    fn redo_follows_undo_and_ends_with_a_change() {
        let mut t = area(b"base");
        assert_eq!(t.key(u32::from(b'y'), CTRL), Edit::None);
        t.key(K_RIGHT, CTRL);
        typed(&mut t, b"!\n?");
        t.mark_saved();
        t.undo();
        t.undo();
        assert_eq!(t.text(), b"base");
        assert!(t.modified());
        assert_eq!(t.key(u32::from(b'y'), CTRL), Edit::Changed);
        assert_eq!((t.text(), t.cursor()), (&b"base!\n"[..], 6));
        assert_eq!(t.key(u32::from(b'Z'), CTRL | SHIFT), Edit::Changed);
        assert_eq!(t.text(), b"base!\n?");
        // Back at the saved depth through redo, the text is unmodified.
        assert!(!t.modified());
        assert!(!t.redo());
        // A new change after undoing drops the redo records and the saved state above it.
        t.undo();
        typed(&mut t, b"x");
        assert!(!t.redo());
        assert_eq!(t.text(), b"base!\nx");
        assert!(t.modified());
        t.undo();
        assert!(t.modified());
        // A cut undone and redone; the selection goes, the cursor follows the change.
        let mut c = area(b"abc");
        c.key(K_RIGHT, SHIFT);
        c.delete_selection();
        c.undo();
        assert!(c.redo());
        assert_eq!(
            (c.text(), c.cursor(), c.selection().is_empty()),
            (&b"bc"[..], 0, true)
        );
        // Undo then redo of all 256 records restores the text.
        let mut b = TextArea::new(Rect::new(0, 0, 200, 70), 4096);
        for _ in 0..UNDO_MAX + 2 {
            typed(&mut b, b"x\n");
        }
        let full = b.text().to_vec();
        while b.undo() {}
        while b.redo() {}
        assert_eq!(b.text(), &full[..]);
        assert_eq!(b.undo.len(), UNDO_MAX);
    }

    #[test]
    fn find_next_selects_and_wraps() {
        let mut t = area(b"cat dog\ncat");
        assert_eq!(t.find_next(b"cat"), Ok((1, 1)));
        assert_eq!(t.selection(), 0..3);
        assert_eq!(t.find_next(b"cat"), Ok((2, 1)));
        assert_eq!(t.selection(), 8..11);
        // Past the last match it wraps to the first.
        assert_eq!(t.find_next(b"cat"), Ok((1, 1)));
        // Refusals change nothing.
        for (pat, why) in [
            (&b""[..], &b"empty pattern"[..]),
            (b"cow", b"no match"),
            (b"\x01", b"invalid pattern"),
            (b"\xA9", b"invalid pattern"),
            (b"\xC3", b"invalid pattern"),
        ] {
            assert_eq!(t.find_next(pat), Err(why));
            assert_eq!((t.text(), t.selection()), (&b"cat dog\ncat"[..], 0..3));
        }
        // A match never ends inside a character: the first é carries a stray continuation byte.
        let mut u = area(b"\xC3\xA9\xA9 \xC3\xA9");
        assert_eq!(u.find_next(b"\xC3\xA9"), Ok((1, 5)));
        assert_eq!(u.find_next(b"\xC3\xA9"), Ok((1, 5)));
        // An empty buffer and a very long line scrolled into view.
        assert_eq!(area(b"").find_next(b"a"), Err(&b"no match"[..]));
        let mut long = TextArea::new(Rect::new(0, 0, 200, 70), TEXT_LONG + 8);
        let mut text = vec![b'a'; TEXT_LONG];
        text.extend_from_slice(b"zz");
        long.load(text);
        assert_eq!(long.find_next(b"zz"), Ok((1, TEXT_LONG + 1)));
        assert!(long.left > TEXT_LONG - long.cols());
    }

    const TEXT_LONG: usize = 64 << 10;

    #[test]
    fn replace_all_is_one_change_or_none() {
        let mut t = area(b"cat dog cat\ncatcat");
        t.key(u32::from(b'y'), CTRL);
        assert_eq!(t.replace_all(b"cat", b"cow"), Ok(4));
        assert_eq!(t.text(), b"cow dog cow\ncowcow");
        assert!(t.modified());
        // One record: one undo restores the text and its selection, redo makes it again.
        assert!(t.undo());
        assert_eq!(t.text(), b"cat dog cat\ncatcat");
        assert!(!t.modified());
        assert!(t.redo());
        assert_eq!(t.text(), b"cow dog cow\ncowcow");
        // Non-overlapping, left to right; to nothing; to a longer text.
        let mut o = area(b"aaa");
        assert_eq!(o.replace_all(b"aa", b"b"), Ok(1));
        assert_eq!(o.text(), b"ba");
        assert_eq!(o.replace_all(b"b", b""), Ok(1));
        assert_eq!(o.text(), b"a");
        // Refusals leave the text, the cursor, undo and redo as they were.
        let mut r = area(b"one two");
        typed(&mut r, b"x");
        r.undo();
        let before = (r.text().to_vec(), r.cursor(), r.undo.len(), r.redo.len());
        for (pat, with, why) in [
            (&b""[..], &b"z"[..], &b"empty pattern"[..]),
            (b"three", b"z", b"no match"),
            (b"\r", b"z", b"invalid pattern"),
            (b"one", b"\x1B", b"invalid replacement"),
            (b"o", &[b'z'; 64][..], b"no room"),
            (b"one", b"one", b"no change"),
        ] {
            assert_eq!(r.replace_all(pat, with), Err(why));
            assert_eq!(
                (r.text().to_vec(), r.cursor(), r.undo.len(), r.redo.len()),
                before
            );
        }
        // A full 64 KiB buffer of `a` with a 256-byte replacement is refused unchanged. The
        // guard inside the loop stops it within the bound instead of building 16 MiB first.
        let mut big = TextArea::new(Rect::new(0, 0, 200, 70), TEXT_LONG);
        assert!(big.load(vec![b'a'; TEXT_LONG]));
        let before = (big.cursor(), big.undo.len(), big.redo.len());
        assert_eq!(big.replace_all(b"a", &[b'z'; 256]), Err(&b"no room"[..]));
        assert_eq!(big.text(), &vec![b'a'; TEXT_LONG][..]);
        assert_eq!((big.cursor(), big.undo.len(), big.redo.len()), before);
        // Exactly at the bound it fits; a successful replace ends redo.
        assert_eq!(r.replace_all(b"one", &[b'z'; 60]), Ok(1));
        assert_eq!(r.text().len(), 64);
        assert!(!r.redo());
    }

    #[test]
    fn selection_and_clipboard_actions() {
        let mut t = area(b"one\ntwo");
        assert_eq!(t.key(u32::from(b'c'), CTRL), Edit::None);
        t.key(K_RIGHT, SHIFT);
        t.key(K_DOWN, SHIFT);
        assert_eq!(t.selected(), b"one\nt");
        assert_eq!(t.key(u32::from(b'c'), CTRL), Edit::Copy(b"one\nt".to_vec()));
        assert_eq!(t.key(u32::from(b'x'), CTRL), Edit::Cut(b"one\nt".to_vec()));
        // The owner deletes after its copy succeeded.
        assert_eq!(t.text(), b"one\ntwo");
        assert!(t.delete_selection());
        assert_eq!(t.text(), b"wo");
        assert_eq!(t.key(u32::from(b'v'), CTRL), Edit::Paste);
        t.key(u32::from(b'a'), CTRL);
        assert_eq!(t.selected(), b"wo");
        // Typing replaces the selection; an arrow collapses one.
        typed(&mut t, b"Z");
        assert_eq!(t.text(), b"Z");
        t.key(u32::from(b'a'), CTRL);
        t.key(K_LEFT, 0);
        assert_eq!((t.cursor(), t.selection().is_empty()), (0, true));
        t.key(u32::from(b'a'), CTRL);
        t.key(K_RIGHT, 0);
        assert_eq!((t.cursor(), t.selection().is_empty()), (1, true));
    }

    #[test]
    fn rejected_open_preserves_dirty_selection_and_undo() {
        let mut t = area(b"old");
        typed(&mut t, b"x");
        t.key(K_RIGHT, SHIFT);
        let before = (t.cursor(), t.selection());
        assert!(!t.load(vec![b'a'; 65]));
        assert_eq!(t.text(), b"xold");
        assert_eq!((t.cursor(), t.selection()), before);
        assert!(t.modified());
        assert!(t.undo());
        assert_eq!(t.text(), b"old");
        assert!(t.load(vec![b'a'; 64]));
        assert!(!t.modified());
        assert_eq!(t.cursor(), 0);
        assert!(!t.undo());
    }

    #[test]
    fn undo_and_the_saved_state() {
        let mut t = area(b"base");
        assert!(!t.modified());
        assert_eq!(t.key(u32::from(b'z'), CTRL), Edit::None);
        t.key(K_RIGHT, CTRL);
        typed(&mut t, b" one");
        typed(&mut t, b"\n");
        typed(&mut t, b"two");
        assert!(t.modified());
        // Typing joins one record per run, a line feed ends it.
        assert_eq!(t.key(u32::from(b'z'), CTRL), Edit::Changed);
        assert_eq!(t.text(), b"base one\n");
        t.undo();
        t.undo();
        assert_eq!((t.text(), t.cursor()), (&b"base"[..], 4));
        assert!(!t.modified());
        // A save marks the state; undo past it and back is modified, a new edit after undoing
        // below the save never comes back clean.
        typed(&mut t, b"!");
        t.mark_saved();
        assert!(!t.modified());
        typed(&mut t, b"?");
        assert!(t.modified());
        t.undo();
        assert!(!t.modified());
        t.undo();
        assert!(t.modified());
        typed(&mut t, b"!");
        assert_eq!(t.text(), b"base!");
        assert!(t.modified());
        // The selection comes back with an undone cut.
        let mut c = area(b"abc");
        c.key(K_RIGHT, SHIFT);
        c.key(K_RIGHT, SHIFT);
        c.delete_selection();
        c.undo();
        assert_eq!((c.text(), c.selected()), (&b"abc"[..], &b"ab"[..]));
        // The oldest record goes past the bound; the saved state with it.
        let mut b = TextArea::new(Rect::new(0, 0, 200, 70), 4096);
        for _ in 0..UNDO_MAX + 2 {
            typed(&mut b, b"x\n");
        }
        assert_eq!(b.undo.len(), UNDO_MAX);
        while b.undo() {}
        assert_eq!(b.text().len(), 4);
        assert!(b.modified());
    }

    #[test]
    fn pointer_selects_and_scrolls() {
        let text: Vec<u8> = (0..20).flat_map(|i| vec![b'a' + i, b'\n']).collect();
        let mut t = area(&text);
        // Four rows show; the cursor at line 10 scrolls them.
        t.goto(10, 1);
        assert_eq!(t.top, 6);
        // A press on the second row, column 1, then a drag to the next row.
        let x = PAD + GUTTER as i64 * 8 + 8 + 1;
        t.pointer(x, PAD + ROW + 1, 1);
        assert_eq!(t.position(), (8, 2));
        t.pointer(x - 8, PAD + 2 * ROW + 1, 1);
        assert_eq!(t.selected(), b"\n");
        t.pointer(0, 0, 0);
        // A press outside, dragged in, changes nothing; extreme positions do not overflow.
        t.pointer(500, 500, 1);
        t.pointer(x, PAD + 1, 1);
        assert_eq!(t.selected(), b"\n");
        t.pointer(0, 0, 0);
        t.pointer(5, 5, 1);
        t.pointer(i64::MAX, i64::MAX, 1);
        t.pointer(i64::MIN, i64::MIN, 1);
        t.pointer(0, 0, 0);
        // The wheel scrolls the lines and leaves the cursor; 21 lines, four rows (GUI9).
        t.goto(1, 1);
        t.wheel(1);
        assert_eq!((t.top, t.position()), (3, (1, 1)));
        t.wheel(9);
        assert_eq!(t.top, 17);
        t.wheel(-2);
        assert_eq!(t.top, 11);
        t.wheel(i32::MIN);
        assert_eq!(t.top, 0);
        // Columns scroll too.
        let mut w = area(b"");
        typed(&mut w, &[b'w'; 40]);
        assert_eq!(w.left, 40 + 1 - w.cols());
    }

    #[test]
    fn wide_and_sparse_project_limits() {
        let mut scan = Scan::default();
        let mut wide = Vec::new();
        for i in 0..4000 {
            wide.extend_from_slice(alloc::format!("f{i:04}\0").as_bytes());
        }
        scan.children(b"/w", &wide);
        assert!(scan.partial);
        assert_eq!(scan.pending.len(), FRONTIER);
        assert!(scan.pending.capacity() * core::mem::size_of::<Entry>() <= 12 * 1024);
        let mut hits = Results::default();
        while let Some(entry) = scan.pop() {
            assert!(hits.add(entry.path(), b"ok".to_vec(), Some(b"ok")));
        }
        assert_eq!(hits.rows.len(), FRONTIER);
        assert_eq!(hits.rows[0].path, b"/w/0000");

        let mut scan = Scan::default();
        let mut misses = Results::default();
        for i in 0..VISITS {
            let dir = alloc::format!("/w/d{i}");
            scan.children(dir.as_bytes(), b"fa.rs\0");
            let entry = scan.pop().unwrap();
            assert!(misses.add(entry.path(), b"x".to_vec(), Some(b"absent")));
        }
        assert!(!scan.partial && misses.rows.is_empty());
        scan.children(b"/w", b"fone-more\0");
        assert!(scan.partial && !scan.active());
    }

    #[test]
    fn rust_character_does_not_swallow_comment_or_lifetime() {
        for literal in [
            "'\"'",
            "'é'",
            "'🦀'",
            r"'\''",
            r"'\\'",
            r"'\x22'",
            r"'\u{22}'",
        ] {
            let s = alloc::format!("{literal}; // note");
            let (len, ink) = token(s.as_bytes());
            assert_eq!(len, literal.len());
            assert_eq!(ink, token(b"\"s\"").1);
            assert_eq!(token(&s.as_bytes()[len + 2..]), token(b"// note"));
        }
        assert_eq!(token(b"'a str"), (1, pal().fg));
        assert_eq!(token(b"'static str"), (1, pal().fg));
    }

    #[test]
    fn project_results_and_source_paint() {
        let mut bytes = vec![b' '; 65536];
        bytes[..3].copy_from_slice(b"fn\n");
        bytes[65534..].copy_from_slice(b"fn");
        let mut r = Results::default();
        assert!(r.add(b"/w/src/a.rs", bytes.clone(), Some(b"fn")));
        assert_eq!(r.rows.len(), 2);
        assert_eq!((r.rows[0].line, r.rows[0].col), (1, 1));
        let last = &r.rows[1];
        assert_eq!((last.line, last.col), (2, 65532));
        assert!(last.current(Some(&bytes)));
        assert!(!last.current(None));
        bytes[0] = b'x';
        assert!(!last.current(Some(&bytes)));
        assert!(r.add(b"/w/empty", Vec::new(), None));
        assert!(r.rows[2].current(Some(b"")));
        assert!(!r.add(b"/w/many", b"x\n".repeat(257), Some(b"x")));
        assert_eq!(r.rows.len(), 256);

        let src = b"fn foo() { let n = 12; } // note\r\n";
        let t = area(src);
        let mut px = vec![0; 200 * 70];
        t.draw_source(&mut Canvas::new(&mut px, 200).unwrap(), true, true);
        assert!(px.contains(&0x79caff));
        assert_eq!(t.text(), src);
        assert!(!t.modified());
        assert_eq!(token(b"fn2 "), (3, pal().fg));
        assert_eq!(token(br#""a\"b"//"#), (6, 0x91d6a3));
    }

    #[test]
    fn drawing() {
        let mut px = vec![0u32; 200 * 70];
        let mut c = Canvas::new(&mut px, 200).unwrap();
        let mut t = area(b"ab\ncd");
        t.key(K_RIGHT, SHIFT);
        t.draw(&mut c, true);
        let text_x = (PAD + GUTTER as i64 * 8) as usize;
        let y = PAD as usize;
        // The selected byte, the cursor after it, the gutter's number and the focus outline.
        assert_eq!(c.get(text_x + 7, y), SEL);
        assert_eq!(c.get(text_x + 8, y), FOCUS);
        assert_eq!(c.get(0, 0), FOCUS);
        let digit = |c: &Canvas, row: usize, colour: u32| {
            (0..8).any(|dy| {
                (0..8).any(|dx| c.get(PAD as usize + 1 + 32 + dx, row + 4 + dy) == colour)
            })
        };
        assert!(digit(&c, y, FG));
        assert!(digit(&c, y + ROW as usize, DIM));
        // Without the focus: no cursor and the thin outline.
        let mut px = vec![0u32; 200 * 70];
        let mut c = Canvas::new(&mut px, 200).unwrap();
        t.draw(&mut c, false);
        assert_eq!(c.get(text_x + 8, y), FIELD);
        assert_ne!(c.get(1, 1), FOCUS);
        // Extreme rectangles draw nothing and do not overflow.
        let mut px = vec![0u32; 20 * 10];
        let mut c = Canvas::new(&mut px, 20).unwrap();
        for r in [
            Rect::new(i64::MAX - 3, 0, 100, 10),
            Rect::new(i64::MIN, i64::MIN, i64::MAX, 5),
        ] {
            let mut t = TextArea::new(r, 8);
            t.insert(b"ab\ncd");
            t.key(K_DOWN, 0);
            t.draw(&mut c, true);
        }
        assert!(px.iter().all(|&p| p == 0));
    }

    #[test]
    fn drafts_round_trip_and_refuse_damage() {
        let d = draft_encode(b"/w/r.txt", Some(b"one\n"), b"one\ntwo\n");
        assert_eq!(
            draft_decode(&d, 64),
            Ok(Draft {
                path: b"/w/r.txt",
                base: Some((4, fnv(b"one\n"))),
                text: b"one\ntwo\n",
            })
        );
        // A new file, an empty text and text that looks like a header.
        let d2 = draft_encode(b"/n", None, b"");
        assert_eq!(
            draft_decode(&d2, 64).map(|d| (d.base, d.text)),
            Ok((None, &b""[..]))
        );
        let d3 = draft_encode(b"/n", None, b"text 1 x\n");
        assert_eq!(
            draft_decode(&d3, 64).map(|d| d.text),
            Ok(&b"text 1 x\n"[..])
        );
        // Every cut of a written draft is refused: a torn write never restores.
        for n in 0..d.len() {
            assert!(draft_decode(&d[..n], 64).is_err(), "prefix {n}");
        }
        assert_eq!(
            draft_decode(&[&d[..], b"x"].concat(), 64),
            Err(&b"torn"[..])
        );
        let mut bad = d.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(draft_decode(&bad, 64), Err(&b"corrupt"[..]));
        assert_eq!(draft_decode(&d, 7), Err(&b"oversize"[..]));
        for b in [
            &b""[..],
            b"edit-draft 2\n",
            b"edit-draft 1\npath w\nbase -\ntext 0 cbf29ce484222325\n",
            b"edit-draft 1\npath /w\nbase x\ntext 0 cbf29ce484222325\n",
            b"edit-draft 1\npath /w\nbase -\ntext 0 CBF29CE484222325\n",
            b"edit-draft 1\npath /w\nbase -\ntext 9999999999 cbf29ce484222325\n",
            b"edit-draft 1\npath /a\x01\nbase -\ntext 0 cbf29ce484222325\n",
            b"edit-draft 1\npath /w\nbase -\ntext 00 cbf29ce484222325\n",
            b"edit-draft 1\npath /w\nbase 01 cbf29ce484222325\ntext 0 cbf29ce484222325\n",
        ] {
            assert!(draft_decode(b, 64).is_err(), "{b:?}");
        }
        assert_eq!(
            draft_decode(
                b"edit-draft 1\npath /w\nbase -\ntext 0 cbf29ce484222325\n",
                64
            )
            .map(|d| d.path),
            Ok(&b"/w"[..])
        );
        let long = [&b"/"[..], &[b'a'; PATH_BYTES]].concat();
        assert_eq!(
            draft_decode(&draft_encode(&long, None, b""), 64),
            Err(&b"bad header"[..])
        );
    }

    #[test]
    fn shared_slot_without_a_decoded_path_has_no_owner() {
        // The guest collision boot uses this pair. An empty or truncated
        // occupant yields no path, so neither editor may claim the slot.
        assert_eq!(draft_name(b"/w/56.txt"), draft_name(b"/w/a.txt"));
        let d = draft_encode(b"/w/a.txt", Some(b"A"), b"AB");
        let path = d.windows(8).position(|w| w == b"/w/a.txt").unwrap() + 8;
        for torn in [&d[..0], &d[..path], &d[..d.len() - 1]] {
            assert!(draft_decode(torn, 64).is_err(), "{torn:?}");
        }
    }

    #[test]
    fn legacy_draft_names_are_top_level_service_names() {
        let n = legacy_draft(b"/w/a.txt");
        assert_eq!(n.len(), 30);
        assert!(n.starts_with(b"EditDraft-") && n.ends_with(b".TXT"));
        assert!(!n.contains(&b'/'));
        assert_ne!(n, legacy_draft(b"/w/b.txt"));
        assert_eq!(n, legacy_draft(b"/w/a.txt"));
    }

    #[test]
    fn draft_listing_packs_both_generations_and_skips_folders() {
        let mut root = Vec::new();
        for i in 0..4096 {
            root.extend_from_slice(alloc::format!("fEditDraft-{i:016x}.TXT\0").as_bytes());
        }
        let mut pending = Vec::new();
        assert!(!draft_entries(b"", &root, &mut pending));
        assert_eq!(pending.len(), 4096);
        assert_eq!(pending[4095].path(), b"EditDraft-0000000000000fff.TXT");
        assert!(draft_entries(
            DRAFT_PREFIX,
            b"dEditDraft-00.TXT\0fFormat\0fEditDraft-ff.TXT\0",
            &mut pending
        ));
        assert_eq!(pending.len(), 4097);
        assert_eq!(pending[4096].path(), b"EditDrafts/EditDraft-ff.TXT");
        assert!(pending.len() * core::mem::size_of::<Entry>() < 512 * 1024);
    }

    #[test]
    fn bounded_draft_slots_and_orphan_identity() {
        let mut names = alloc::collections::BTreeSet::new();
        for i in 0..=255 {
            let name = draft_name(&[b'/', i]);
            assert!(draft_candidate(&name));
            names.insert(name);
        }
        assert_eq!(names.len(), 256);
        let p = b"/w/a.txt";
        let bytes = draft_encode(p, None, b"recover");
        for name in [draft_name(p), legacy_draft(p)] {
            assert!(draft_candidate(&name));
            assert_eq!(orphan_path(&name, &bytes, 10), Some(p.as_slice()));
            assert!(orphan_path(&name, &bytes[..bytes.len() - 1], 10).is_none());
            assert!(orphan_path(&name, &bytes, 6).is_none());
        }
        for path in [
            b"/w/../a".as_slice(),
            b"/",
            b"/EditDrafts/private",
            b"/w//a",
        ] {
            assert!(orphan_path(&draft_name(path), &draft_encode(path, None, b"x"), 10).is_none());
        }
        assert!(!draft_candidate(b"EditDrafts/EditDraft-AA.TXT"));
        assert!(orphan_path(b"EditDrafts/EditDraft-AA.TXT", &bytes, 10).is_none());
    }

    #[test]
    fn drafts_compare_with_the_saved_file() {
        let d = draft_encode(b"/w/r", Some(b"ab\ncd\n"), b"ab\ncX\n");
        let d = draft_decode(&d, 64).unwrap();
        assert_eq!(
            draft_compare(&d, Some(b"ab\ncd\n")),
            Some((2, 2, Since::Same))
        );
        assert_eq!(
            draft_compare(&d, Some(b"ab\ncdd\n")),
            Some((2, 2, Since::Changed))
        );
        assert_eq!(draft_compare(&d, None), Some((1, 1, Since::Missing)));
        // A draft equal to the file needs no question, whatever happened since.
        assert_eq!(draft_compare(&d, Some(b"ab\ncX\n")), None);
        let n = draft_encode(b"/w/r", None, b"new");
        let n = draft_decode(&n, 64).unwrap();
        assert_eq!(
            draft_compare(&n, Some(b"other")),
            Some((1, 1, Since::Changed))
        );
        assert_eq!(draft_compare(&n, Some(b"ne")), Some((1, 3, Since::Changed)));
    }

    #[test]
    fn restore_is_one_undoable_change() {
        let mut t = area(b"one\ntwo\nthree\n");
        assert!(!t.restore(b"one\ntwo\nthree\n"));
        assert!(!t.modified());
        assert!(!t.restore(&[b'x'; 65]));
        assert!(t.restore(b"one\nTWO!\nthree\n"));
        assert!(t.modified());
        assert_eq!(t.cursor(), 8);
        assert!(!t.can_redo());
        assert!(t.undo());
        assert_eq!(t.text(), b"one\ntwo\nthree\n");
        // Unmodified, yet the restored text is reachable only by redo: Edit keeps its draft.
        assert!(!t.modified() && t.can_redo());
        assert!(t.redo());
        assert!(!t.can_redo());
        assert_eq!(t.text(), b"one\nTWO!\nthree\n");
        // Shared start and end bytes overlapping: still the draft exactly.
        let mut t = area(b"aaa");
        assert!(t.restore(b"aa"));
        assert_eq!(t.text(), b"aa");
        assert!(t.restore(b"aaaa"));
        assert_eq!(t.text(), b"aaaa");
        assert!(t.restore(b""));
        assert_eq!(t.text(), b"");
    }
}
