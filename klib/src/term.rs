//! The desktop terminal's text (AD12, #51, docs/AD12-Terminal.md): a scrollback of at most
//! `LINES` lines of at most `cols` bytes, with each line marked by the stream that wrote it, a
//! selection that stays on its text while output arrives and is cleared when that text is
//! evicted, the copy text of the selection, and a bounded recall of submitted command lines.
//! Like `ui`, it calls nothing: `tools/apps/term.rs` includes it with `#[path]` beside
//! `ui.rs` and `font.rs`, feeds it the shell's output and draws it into its window.
use crate::ui::{Canvas, EDGE, FG, FIELD, FOCUS, ROW, Rect, SEL, WHEEL_ROWS};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// Lines the scrollback keeps; the oldest goes first.
pub const LINES: usize = 1000;
/// The widest line; output wraps at the column count, which is cut to this.
pub const COLS_MAX: usize = 256;
/// Command lines the recall keeps, and the bytes of one: a longer line keeps its start.
pub const HISTORY: usize = 32;
pub const HISTORY_LINE: usize = 256;
pub const FIELD_MAX: usize = 240;
const HEADER: &[u8] = b"Term history 1\n";
pub const HISTORY_BYTES: usize = HEADER.len() + HISTORY * (FIELD_MAX + 1);
/// Text of standard error.
pub const ERR: u32 = 0xF0_7070;
// SGR 30..37 on the dark terminal surface, followed by the two stream defaults.
const INK: [u32; 10] = [
    0x89_92A5, ERR, 0x70_DBA0, 0xFF_D166, 0x78_ABFF, 0xE6_92ED, 0x63_DCE6, 0xFF_FFFF, FG, ERR,
];

#[derive(Default)]
struct Sgr {
    // Only ESC, ESC [, and up to two digits can be pending.
    prefix: Vec<u8>,
    colour: Option<u8>,
}
/// Inner margin: the outline and a pixel, as in `ui`.
const PAD: i64 = 3;
/// Position and size are cut to this magnitude, as `ui::Rect` cuts them, so no arithmetic here
/// overflows.
const LIMIT: i64 = 1 << 24;

/// A place in the scrollback: the line's number since the start (evicted lines included) and
/// a byte in it.
pub type Pos = (u64, usize);

/// The field along the bottom of a pane content `(w, h)`, left of the status. Its width
/// is never negative, however narrow the pane.
pub fn field_rect((w, h): (usize, usize)) -> Rect {
    let width = w as i64 - 8 - (w / 2).min(110) as i64;
    Rect::new(4, h as i64 - 28, width.max(0), 24)
}

/// Pane `i` of `n` (one or two) below a tab strip `top` pixels high in a `(w, h)`
/// window. Two panes split the rest side by side when `vertical`, else one above the
/// other, and together cover it exactly.
pub fn pane_area((w, h): (usize, usize), top: usize, n: usize, vertical: bool, i: usize) -> Rect {
    let mut r = (0, top.min(h), w, h.saturating_sub(top));
    if n == 2 {
        if vertical {
            r.0 = i * (w / 2);
            r.2 = if i == 0 { w / 2 } else { w - w / 2 };
        } else {
            let half = r.3 / 2;
            r.1 += i * half;
            r.3 = if i == 0 { half } else { r.3 - half };
        }
    }
    Rect::new(r.0 as i64, r.1 as i64, r.2 as i64, r.3 as i64)
}

/// Return the file to check and the single Edit argument. Keep spaces
/// literal and strip a compiler's trailing ": message".
pub fn location(input: &[u8]) -> Option<(&[u8], &[u8])> {
    let input = input.trim_ascii();
    if input.is_empty() || input.len() > FIELD_MAX || !input.iter().all(|b| (32..=126).contains(b))
    {
        return None;
    }
    let value = input
        .windows(2)
        .position(|s| s == b": ")
        .map_or(input, |i| &input[..i]);
    let mut parts = value.split(|&b| b == b':');
    let path = parts.next()?;
    if path.is_empty() || path.ends_with(b"/") {
        return None;
    }
    for (i, n) in parts.enumerate() {
        if i > 1
            || !n.iter().all(u8::is_ascii_digit)
            || core::str::from_utf8(n).ok()?.parse::<u32>().ok()? == 0
        {
            return None;
        }
    }
    Some((path, value))
}

struct Row {
    bytes: [u8; COLS_MAX],
    used: usize,
}

impl Row {
    fn from(data: &[u8]) -> Self {
        let mut bytes = [0; COLS_MAX];
        bytes[..data.len()].copy_from_slice(data);
        Self {
            bytes,
            used: data.len(),
        }
    }

    fn push(&mut self, byte: u8) {
        self.bytes[self.used] = byte;
        self.used += 1;
    }
}

impl core::ops::Deref for Row {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes[..self.used]
    }
}

struct Line {
    text: Row,
    ink: Row,
    /// Standard error wrote a byte of it.
    err: bool,
    /// It continues the line before it, which reached the column count.
    cont: bool,
}

pub struct Term {
    /// Position and size in the window's content.
    x: i64,
    y: i64,
    w: i64,
    h: i64,
    cols: usize,
    lines: VecDeque<Line>,
    streams: [Sgr; 2],
    /// The number of `lines[0]`.
    first: u64,
    /// The last line takes more bytes: no newline has ended it.
    open: bool,
    /// Anchor and moving end; equal ends select nothing.
    sel: Option<(Pos, Pos)>,
    /// Lines the view is scrolled up from the bottom.
    scroll: usize,
    /// While the left button is held: whether its press began inside.
    press: Option<bool>,
}

impl Term {
    /// A scrollback drawn at `(x, y)` in `w` by `h` pixels, whose lines wrap at the columns
    /// that fit, at least 1 and at most `COLS_MAX`.
    pub fn new(x: i64, y: i64, w: i64, h: i64) -> Term {
        let (x, y) = (x.clamp(-LIMIT, LIMIT), y.clamp(-LIMIT, LIMIT));
        let (w, h) = (w.clamp(0, LIMIT), h.clamp(0, LIMIT));
        let cols = (((w - 2 * PAD) / 8).max(1) as usize).min(COLS_MAX);
        Term {
            x,
            y,
            w,
            h,
            cols,
            lines: VecDeque::new(),
            streams: Default::default(),
            first: 0,
            open: false,
            sel: None,
            scroll: 0,
            press: None,
        }
    }

    /// Discard even an unfinished line and any drag anchored in the old view.
    pub fn clear(&mut self) {
        *self = Self::new(self.x, self.y, self.w, self.h);
    }

    fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Rows visible at once.
    pub fn rows(&self) -> usize {
        ((self.h - 2 * PAD) / ROW).max(1) as usize
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Gives the view `h` pixels: more or fewer rows show, the columns stay, and the view
    /// stays within the scrollback.
    pub fn set_height(&mut self, h: i64) {
        self.h = h.clamp(0, LIMIT);
        self.scroll = self
            .scroll
            .min(self.lines.len().saturating_sub(self.rows()));
    }

    /// Gives the view `w` by `h` pixels (GUI5). The columns follow the width, and when they
    /// change every line is wrapped again at the new count: a line and the ones continuing it
    /// make one text, which takes the stream mark of any part. The numbers of the lines
    /// therefore change, so the selection is cleared and the view goes to the bottom; past
    /// `LINES` the oldest lines go. `mark` is the first byte a reader of the finished lines,
    /// such as the terminal's log, has not read. Returns that byte's new place, or the start of
    /// line `done()` when the mark is past it, so the reader reads each byte of the parts that
    /// the new width finishes once: the part holding the mark from the mark's byte on (#523).
    /// A mark on an evicted line moves to the oldest line kept.
    pub fn set_size(&mut self, w: i64, h: i64, mark: Pos) -> Pos {
        self.w = w.clamp(0, LIMIT);
        let cols = (((self.w - 2 * PAD) / 8).max(1) as usize).min(COLS_MAX);
        let mut mark = if mark.0 < self.first {
            (self.first, 0)
        } else {
            mark
        };
        if cols != self.cols {
            self.cols = cols;
            // The guest allocator spends a page per allocation. Keep both
            // arrays inline and only one logical line of scratch during reflow.
            let mut old = core::mem::take(&mut self.lines);
            let mut text = Vec::new();
            let mut ink = Vec::new();
            let mut source = self.first;
            let mut target = self.first;
            let original = mark;
            mark = (u64::MAX, 0);
            while !old.is_empty() {
                text.clear();
                ink.clear();
                let mut err = false;
                while let Some(l) = old.pop_front() {
                    if original.0 == source {
                        let off = text.len() + original.1.min(l.text.len());
                        mark = (target + (off / cols) as u64, off % cols);
                    }
                    text.extend_from_slice(&l.text);
                    ink.extend_from_slice(&l.ink);
                    err |= l.err;
                    source += 1;
                    if !old.front().is_some_and(|l| l.cont) {
                        break;
                    }
                }
                for i in 0..text.len().div_ceil(cols).max(1) {
                    let part = i * cols..((i + 1) * cols).min(text.len());
                    self.lines.push_back(Line {
                        text: Row::from(&text[part.clone()]),
                        ink: Row::from(&ink[part]),
                        err,
                        cont: i != 0,
                    });
                    target += 1;
                    if self.lines.len() > LINES {
                        self.lines.pop_front();
                        self.first += 1;
                    }
                }
            }
            self.sel = None;
            self.scroll = 0;
        }
        self.set_height(h);
        if mark.0 > self.done() {
            (self.done(), 0)
        } else if mark.0 < self.first {
            (self.first, 0) // the reflow evicted it
        } else {
            mark
        }
    }

    /// The number one past the last line that a newline has ended.
    pub fn done(&self) -> u64 {
        self.first + self.lines.len() as u64 - u64::from(self.open)
    }

    /// The number of the oldest line kept.
    pub fn first(&self) -> u64 {
        self.first
    }

    /// Line `n`'s bytes and whether standard error wrote to it; `None` when evicted or not
    /// written yet.
    pub fn line(&self, n: u64) -> Option<(&[u8], bool)> {
        let i = usize::try_from(n.checked_sub(self.first)?).ok()?;
        self.lines.get(i).map(|l| (&l.text[..], l.err))
    }

    /// Starts a line, evicting the oldest past `LINES`; a selection that touched it is cleared.
    fn start(&mut self, cont: bool) {
        self.lines.push_back(Line {
            text: Row::from(&[]),
            ink: Row::from(&[]),
            err: false,
            cont,
        });
        self.open = true;
        if self.scroll > 0 {
            self.scroll += 1; // the view stays on the text it showed
        }
        if self.lines.len() > LINES {
            self.lines.pop_front();
            self.first += 1;
            if self.sel.is_some_and(|(a, b)| a.0.min(b.0) < self.first) {
                self.sel = None;
            }
        }
        self.scroll = self
            .scroll
            .min(self.lines.len().saturating_sub(self.rows()));
    }

    /// Parse only foreground and reset. Replay a rejected prefix as printable text
    /// and reconsider the offending byte, which might itself start an escape.
    pub fn push_shell(&mut self, data: &[u8], err: bool) {
        let stream = usize::from(err);
        let mut sgr = core::mem::take(&mut self.streams[stream]);
        for &b in data {
            match (sgr.prefix.as_slice(), b) {
                (b"\x1b", b'[') | (b"\x1b[" | b"\x1b[3", b'0'..=b'9') => {
                    sgr.prefix.push(b);
                    continue;
                }
                (b"\x1b[" | b"\x1b[0" | b"\x1b[39", b'm') => {
                    sgr.colour = None;
                    sgr.prefix.clear();
                    continue;
                }
                ([0x1b, b'[', b'3', digit @ b'0'..=b'7'], b'm') => {
                    sgr.colour = Some(digit - b'0');
                    sgr.prefix.clear();
                    continue;
                }
                _ => {}
            }
            let ink = sgr.colour.unwrap_or(8 + err as u8);
            for p in sgr.prefix.drain(..) {
                self.write_byte(p, err, ink);
            }
            if b == 0x1b {
                sgr.prefix.push(b);
            } else {
                self.write_byte(b, err, ink);
            }
        }
        self.streams[stream] = sgr;
    }

    /// A shell boundary ends any partial sequence before the next prompt.
    pub fn finish_stream(&mut self, err: bool) {
        let sgr = core::mem::take(&mut self.streams[usize::from(err)]);
        for b in sgr.prefix {
            self.write_byte(b, err, sgr.colour.unwrap_or(8 + err as u8));
        }
    }

    /// A deferred lookup follows the last output line and precedes the idle prompt.
    pub fn prompt(&mut self, cwd: &[u8], help: Option<&[u8]>) {
        if self.open {
            self.push(b"\n", false);
        }
        if let Some(text) = help {
            self.push(b"[Help]\n", false);
            self.push(text, false);
            self.scroll(usize::MAX, false);
        }
        self.push(cwd, false);
        self.push(b" $ ", false);
    }

    /// Display literal text for shared views, local echoes and diagnostics.
    pub fn push(&mut self, data: &[u8], err: bool) {
        for &b in data {
            self.write_byte(b, err, 8 + err as u8);
        }
    }

    fn write_byte(&mut self, b: u8, err: bool, ink: u8) {
        match b {
            b'\n' => {
                if !self.open {
                    self.start(false);
                }
                if let Some(l) = self.lines.back_mut() {
                    l.err |= err;
                }
                self.open = false;
            }
            b'\r' => {}
            b'\t' => {
                // To the next multiple of 8 within the line: at its end a tab adds nothing.
                let at = if self.open {
                    self.lines.back().map_or(0, |l| l.text.len())
                } else {
                    0
                };
                for _ in 0..(8 - at % 8).min(self.cols.saturating_sub(at)) {
                    self.put(b' ', err, ink);
                }
            }
            0x20..=0x7E => self.put(b, err, ink),
            _ => self.put(b'?', err, ink),
        }
    }

    fn put(&mut self, b: u8, err: bool, ink: u8) {
        if !self.open {
            self.start(false);
        } else if self.lines.back().is_some_and(|l| l.text.len() >= self.cols) {
            self.start(true);
        }
        if let Some(l) = self.lines.back_mut() {
            l.text.push(b);
            l.ink.push(ink);
            l.err |= err;
        }
    }

    /// Scrolls the view up (`up`) or down by `n` lines, within the scrollback.
    pub fn scroll(&mut self, n: usize, up: bool) {
        let most = self.lines.len().saturating_sub(self.rows());
        self.scroll = if up {
            self.scroll.saturating_add(n).min(most)
        } else {
            self.scroll.saturating_sub(n)
        };
    }

    /// Wheel steps (positive toward the user, so toward newer lines) scroll the view (GUI9).
    pub fn wheel(&mut self, dz: i32) {
        self.scroll(dz.unsigned_abs() as usize * WHEEL_ROWS, dz < 0);
    }

    /// Index in `lines` of the top row shown.
    fn top(&self) -> usize {
        let bottom = self.lines.len().saturating_sub(self.scroll);
        bottom.saturating_sub(self.rows())
    }

    /// The place under `(x, y)`, cut to the text shown.
    fn at(&self, x: i64, y: i64) -> Option<Pos> {
        if self.lines.is_empty() {
            return None;
        }
        let row = (y.saturating_sub(self.y + PAD).max(0) / ROW) as usize;
        let i = (self.top() + row.min(self.rows() - 1)).min(self.lines.len() - 1);
        let col = (x.saturating_sub(self.x + PAD).max(0) / 8) as usize;
        Some((self.first + i as u64, col.min(self.lines[i].text.len())))
    }

    /// Every pointer event of the window: a left press inside starts a selection there and
    /// moving with it held extends it; a press that began elsewhere changes nothing.
    pub fn pointer(&mut self, x: i64, y: i64, buttons: u32) {
        if buttons & 1 == 0 {
            self.press = None;
            return;
        }
        if self.press.is_none() {
            let inside = self.rect().contains(x, y);
            self.press = Some(inside);
            if inside {
                self.sel = self.at(x, y).map(|p| (p, p));
            }
        } else if self.press == Some(true)
            && let (Some((a, _)), Some(p)) = (self.sel, self.at(x, y))
        {
            self.sel = Some((a, p));
        }
    }

    /// Selects from `a` to `b`, each cut to a kept line and to its length; nothing when the
    /// scrollback is empty.
    pub fn select(&mut self, a: Pos, b: Pos) {
        self.sel = self.clamp(a).zip(self.clamp(b));
    }

    /// `p` cut to the lines kept and to its line's length.
    fn clamp(&self, p: Pos) -> Option<Pos> {
        let last = self.lines.len().checked_sub(1)?;
        let i = (p.0.saturating_sub(self.first)).min(last as u64) as usize;
        Some((self.first + i as u64, p.1.min(self.lines[i].text.len())))
    }

    pub fn clear_selection(&mut self) {
        self.sel = None;
    }

    /// The selection, ordered; `None` when empty.
    fn range(&self) -> Option<(Pos, Pos)> {
        let (a, b) = self.sel?;
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        (s != e).then_some((s, e))
    }

    /// The selected text: lines joined by a newline, except where a line continues the one
    /// before it; empty without a selection.
    pub fn selected(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let Some((s, e)) = self.range() else {
            return out;
        };
        for n in s.0..=e.0 {
            let Some(l) = n
                .checked_sub(self.first)
                .and_then(|i| self.lines.get(i as usize))
            else {
                break;
            };
            if n > s.0 && !l.cont {
                out.push(b'\n');
            }
            let len = l.text.len();
            let from = if n == s.0 { s.1.min(len) } else { 0 };
            let to = if n == e.0 { e.1.clamp(from, len) } else { len };
            out.extend_from_slice(&l.text[from..to]);
        }
        out
    }

    /// Map a selection by logical byte offset when changing pane geometry.
    pub fn layout(&mut self, w: i64, h: i64, mark: Pos) -> Pos {
        let cols = (((w.clamp(0, LIMIT) - 2 * PAD) / 8).max(1) as usize).min(COLS_MAX);
        let map = |(n, x): Pos| {
            let mut base = self.first;
            let mut bytes: usize = 0;
            for (i, l) in self.lines.iter().enumerate() {
                if i != 0 && !l.cont {
                    base += bytes.div_ceil(cols).max(1) as u64;
                    bytes = 0;
                }
                if self.first + i as u64 == n {
                    let offset = bytes + x;
                    let row = offset.saturating_sub(1) / cols;
                    return (base + row as u64, offset - row * cols);
                }
                bytes += l.text.len();
            }
            (n, x)
        };
        let selection = self.sel.map(|(a, b)| (map(a), map(b)));
        let next = self.set_size(w, h, mark);
        self.sel = selection.filter(|(a, b)| a.0.min(b.0) >= self.first);
        next
    }

    /// Search whole logical lines, newest first, including a soft wrap.
    pub fn find(&self, query: &[u8], mut skip: usize) -> Option<(Pos, Pos)> {
        if query.is_empty() {
            return None;
        }
        let mut end = self.lines.len();
        let mut text = Vec::new();
        while end > 0 {
            let mut start = end - 1;
            while start > 0 && self.lines[start].cont {
                start -= 1;
            }
            text.clear();
            for l in self.lines.range(start..end) {
                text.extend_from_slice(&l.text);
            }
            if let Some(i) = text
                .windows(query.len())
                .position(|s| s.eq_ignore_ascii_case(query))
            {
                if skip == 0 {
                    let n = self.first + start as u64;
                    let j = i + query.len() - 1;
                    return Some((
                        (n + (i / self.cols) as u64, i % self.cols),
                        (n + (j / self.cols) as u64, j % self.cols + 1),
                    ));
                }
                skip -= 1;
            }
            end = start;
        }
        None
    }

    pub fn reveal(&mut self, (a, b): (Pos, Pos)) {
        self.select(a, b);
        self.scroll = self
            .lines
            .len()
            .saturating_sub((a.0 - self.first) as usize + self.rows());
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        let r = self.rect();
        c.fill(r, FIELD);
        if focused {
            c.outline(r, 2, FOCUS);
        } else {
            c.outline(r, 1, EDGE);
        }
        let range = self.range();
        let top = self.top();
        let end = self.lines.len().min(top + self.rows());
        for (row, i) in (top..end).enumerate() {
            let l = &self.lines[i];
            let n = self.first + i as u64;
            let y = self.y + PAD + row as i64 * ROW;
            if let Some((s, e)) = range
                && (s.0..=e.0).contains(&n)
            {
                let from = if n == s.0 { s.1 } else { 0 };
                let to = if n == e.0 { e.1 } else { l.text.len().max(1) };
                if to > from {
                    let x = self.x + PAD + 8 * from as i64;
                    c.fill(Rect::new(x, y, 8 * (to - from) as i64, ROW), SEL);
                }
            }
            let mut x = 0;
            for run in l.ink.chunk_by(|a, b| a == b) {
                let end = x + run.len();
                c.mono(
                    self.x + PAD + 8 * x as i64,
                    y,
                    &l.text[x..end],
                    run.len(),
                    INK[run[0] as usize],
                );
                x = end;
            }
        }
        if self.lines.len() > self.rows() {
            // The scroll bar: its thumb's place and length show the visible part.
            let track = self.h - 2 * PAD;
            let n = self.lines.len() as i64;
            let y = self.y + PAD + track * top as i64 / n;
            let h = (track * self.rows() as i64 / n).max(2);
            c.fill(Rect::new(self.x + self.w - PAD - 2, y, 2, h), EDGE);
        }
    }
}

/// The command lines submitted last, at most `HISTORY`, and a place in them for Up and Down.
#[derive(Default)]
pub struct History {
    items: VecDeque<Vec<u8>>,
    draft: Vec<u8>,
    /// Entries newer than the displayed line when recall began. Delayed
    /// deliveries become visible on the next walk through history.
    newer: Option<core::ops::Range<usize>>,
}

impl History {
    pub fn find(&self, query: &[u8], skip: usize) -> Option<&[u8]> {
        if query.is_empty() {
            return None;
        }
        self.items
            .iter()
            .rev()
            .filter(|s| {
                s.windows(query.len())
                    .any(|w| w.eq_ignore_ascii_case(query))
            })
            .nth(skip)
            .map(Vec::as_slice)
    }
    /// Reject a foreign file, an interrupted record or text the field would silently change.
    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut history = Self::default();
        let records = data.strip_prefix(HEADER)?;
        if records.is_empty() {
            return Some(history);
        }
        let records = records.strip_suffix(b"\n")?;
        for (i, line) in records.split(|&c| c == b'\n').enumerate() {
            if i >= HISTORY
                || !(1..=FIELD_MAX).contains(&line.len())
                || !line.iter().all(|c| (32..=126).contains(c))
            {
                return None;
            }
            history.push(line);
        }
        Some(history)
    }

    /// Keep this window's recall independent. Merge only this submission into a fresh
    /// snapshot so a second window never writes its whole stale session back on close.
    pub fn record(
        &mut self,
        line: &[u8],
        load: impl FnOnce() -> Option<Self>,
        save: impl FnOnce(&[u8]) -> bool,
    ) -> bool {
        self.push(line);
        if line.is_empty() {
            return true;
        }
        let Some(mut disk) = load() else { return false };
        if disk.items.back().is_some_and(|last| last == line) {
            return true;
        }
        disk.push(line);
        let mut data = HEADER.to_vec();
        for item in disk.items {
            data.extend_from_slice(&item);
            data.push(b'\n');
        }
        save(&data)
    }

    pub fn reset_recall(&mut self) {
        self.newer = None;
        self.draft.clear();
    }

    /// Delivery may happen after Up has already saved the next draft.
    pub fn push(&mut self, line: &[u8]) {
        let line = &line[..line.len().min(HISTORY_LINE)];
        if !line.is_empty() && self.items.back().is_none_or(|l| l != line) {
            if self.items.len() == HISTORY {
                self.items.pop_front();
                if let Some(newer) = &mut self.newer {
                    // If the displayed entry expired, Down visits the first
                    // survivor. If the whole walk expired, it restores the draft.
                    newer.start = newer.start.saturating_sub(1);
                    newer.end = newer.end.saturating_sub(1);
                }
            }
            self.items.push_back(line.to_vec());
        }
    }

    /// The line before the place (Up); `None` at the oldest.
    pub fn back(&mut self, field: &[u8]) -> Option<&[u8]> {
        let previous = match &self.newer {
            Some(newer) => newer.start.checked_sub(2)?,
            None => self.items.len().checked_sub(1)?,
        };
        if let Some(newer) = &mut self.newer {
            newer.start -= 1;
        } else {
            self.draft.clear();
            self.draft
                .extend_from_slice(&field[..field.len().min(FIELD_MAX)]);
            self.newer = Some(self.items.len()..self.items.len());
        }
        self.items.get(previous).map(Vec::as_slice)
    }

    /// Down returns to the draft once, then leaves the field alone.
    pub fn forward(&mut self) -> Option<&[u8]> {
        if let Some(index) = self.newer.as_mut()?.next() {
            return self.items.get(index).map(Vec::as_slice);
        }
        self.newer = None;
        Some(&self.draft)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// A terminal of 10 columns (86 pixels wide) and 3 rows (54 pixels high).
    fn small() -> Term {
        Term::new(0, 0, 86, 54)
    }

    #[test]
    fn pane_geometry_stays_inside_narrow_and_zoomed_panes() {
        for w in 0..=260 {
            let (x, _, fw, fh) = field_rect((w, 30)).parts();
            assert!(fw >= 0 && fh == 24 && (w < 8 || x + fw <= w as i64), "{w}");
        }
        assert_eq!(field_rect((640, 400)).parts(), (4, 372, 522, 24));
        // Window sizes from nothing through the 16-pixel minimum and a small window.
        for (w, h) in [(0, 0), (1, 1), (16, 16), (17, 25), (160, 90)] {
            for top in [0, 24] {
                for vertical in [false, true] {
                    let parts: Vec<_> = (0..2)
                        .map(|i| pane_area((w, h), top, 2, vertical, i).parts())
                        .collect();
                    let (a, b) = (parts[0], parts[1]);
                    assert!(a.2 >= 0 && a.3 >= 0 && b.2 >= 0 && b.3 >= 0);
                    if vertical {
                        assert_eq!((a.0 + a.2, a.2 + b.2, a.1, b.1), (b.0, w as i64, b.1, a.1));
                    } else {
                        assert_eq!(
                            (a.1 + a.3, a.3 + b.3, a.0, b.0),
                            (b.1, h.saturating_sub(top) as i64, 0, 0)
                        );
                    }
                    // Zoom 2 halves the content; the field still has no negative width.
                    for (_, _, pw, ph) in parts {
                        let content = (pw as usize / 2, ph as usize / 2);
                        assert!(field_rect(content).parts().2 >= 0);
                    }
                }
                let (_, y, pw, ph) = pane_area((w, h), top, 1, false, 0).parts();
                assert_eq!(
                    (y, pw, ph),
                    (top.min(h) as i64, w as i64, h.saturating_sub(top) as i64)
                );
            }
        }
    }

    #[test]
    fn diagnostic_target_is_one_argument() {
        assert_eq!(
            location(b"new file:2:3: error"),
            Some((b"new file".as_slice(), b"new file:2:3".as_slice()))
        );
        assert_eq!(
            location(b"/p/a"),
            Some((b"/p/a".as_slice(), b"/p/a".as_slice()))
        );
        for bad in [
            b"file:0".as_slice(),
            b"file:1:2:3",
            b"x:4294967296",
            b"a\nb",
            b"a\0b",
            b":5",
            b"",
        ] {
            assert_eq!(location(bad), None);
        }
    }

    #[test]
    fn pane_search_and_reflow() {
        let mut t = small();
        t.push(b"123456789Needle\nother\nNEEDLE\n", false);
        assert_eq!(t.find(b"", 0), None);
        assert_eq!(t.find(b"miss", 0), None);
        assert_eq!(t.find(b"needle", 2), None);
        t.reveal(t.find(b"needle", 1).unwrap());
        assert_eq!(t.selected(), b"Needle");
        t.layout(38, 120, (0, 0));
        assert_eq!(t.selected(), b"Needle");
        let mut h = History::default();
        h.push(b"echo first");
        h.push(b"echo second");
        assert_eq!(h.find(b"", 0), None);
        assert_eq!(h.find(b"ECHO", 1), Some(b"echo first".as_slice()));
        assert_eq!(h.find(b"echo", 2), None);
        assert_eq!(h.back(b"draft"), Some(b"echo second".as_slice()));
        assert_eq!(h.forward(), Some(b"draft".as_slice()));
    }

    #[test]
    fn clear_keeps_geometry_and_starts_a_fresh_line() {
        let mut t = small();
        t.push(b"a\nb\nc\nd\nold", true);
        t.scroll(2, true);
        t.select((0, 0), (1, 1));
        t.clear();
        assert!(t.lines.is_empty() && t.sel.is_none());
        assert_eq!((t.scroll, t.cols(), t.rows()), (0, 10, 3));
        t.push(b"/t $ ", false);
        assert_eq!(t.line(0), Some((b"/t $ ".as_slice(), false)));
    }

    #[test]
    fn persistent_recall_and_competing_windows() {
        let (mut a, mut b) = (History::default(), History::default());
        let mut file = Vec::new();
        for i in 0..HISTORY + 2 {
            let mut line = [b'x'; FIELD_MAX];
            line[0] = b'A' + i as u8;
            let previous = if i == 0 {
                Some(History::default())
            } else {
                History::decode(&file)
            };
            let window = if i % 2 == 0 { &mut a } else { &mut b };
            assert!(window.record(
                &line,
                || previous,
                |data| {
                    file = data.to_vec();
                    true
                }
            ));
        }
        assert_eq!(file.len(), HISTORY_BYTES);
        let mut restart = History::decode(&file).unwrap();
        assert_eq!(restart.len(), HISTORY);
        assert_eq!(restart.back(b"").unwrap()[0], b'b');
        assert_eq!(restart.back(b"").unwrap()[0], b'a');
        assert_eq!(restart.forward().unwrap()[0], b'b');
        restart.reset_recall();
        assert_eq!(restart.forward(), None);
        for i in (2..HISTORY + 2).rev() {
            assert_eq!(restart.back(b"").unwrap()[0], b'A' + i as u8);
        }
        assert_eq!(restart.back(b""), None);
        assert!(History::decode(&file[..file.len() - 1]).is_none());
        file.extend_from_slice(b"x\n");
        assert!(History::decode(&file).is_none());
    }

    #[test]
    fn empty_history_can_persist_its_first_line() {
        let mut h = History::decode(HEADER).unwrap();
        assert_eq!(h.back(b""), None);
        let mut file = Vec::new();
        assert!(h.record(
            b"args first",
            || History::decode(HEADER),
            |data| {
                file.extend_from_slice(data);
                true
            }
        ));
        let mut reopened = History::decode(&file).unwrap();
        assert_eq!(reopened.back(b""), Some(b"args first".as_slice()));
        assert_eq!(reopened.back(b""), None);
        for malformed in [b"\n".as_slice(), b"unfinished", b"one\n\n"] {
            assert!(History::decode(&[HEADER, malformed].concat()).is_none());
        }
    }

    #[test]
    fn refusal_keeps_local_recall() {
        let mut h = History::default();
        assert!(!h.record(b"one", || None, |_| panic!("read refused")));
        assert!(!h.record(b"two", || Some(History::default()), |_| false));
        assert_eq!(h.back(b""), Some(b"two".as_slice()));
        assert_eq!(h.back(b""), Some(b"one".as_slice()));
        for bad in [
            b"foreign\n".as_slice(),
            b"Term history 1\nbad\0\n",
            b"Term history 1\n\n",
        ] {
            assert!(History::decode(bad).is_none());
        }
    }

    fn texts(t: &Term) -> Vec<Vec<u8>> {
        (t.first()..t.first() + t.lines.len() as u64)
            .map(|n| t.line(n).unwrap().0.to_vec())
            .collect()
    }

    #[test]
    fn output_wraps_and_ends_lines() {
        let mut t = small();
        assert_eq!((t.cols(), t.rows()), (10, 3));
        t.push(b"$ ", false);
        assert_eq!(t.done(), 0);
        t.push(b"ls\nabcdefghijkl\n\nx", false);
        assert_eq!(t.done(), 4);
        assert_eq!(
            texts(&t),
            vec![
                b"$ ls".to_vec(),
                b"abcdefghij".to_vec(),
                b"kl".to_vec(),
                vec![],
                b"x".to_vec()
            ]
        );
        assert!(t.lines[2].cont && !t.lines[1].cont && !t.lines[3].cont);
    }

    #[test]
    fn direct_output_is_literal_even_across_reflow() {
        let mut t = small();
        t.push(b"ab\x1b[3", false);
        t.push(b"2mplain\x1b[0m", false);
        t.set_size(46, 54, (0, 0));
        t.select((0, 0), (t.done(), 100));
        assert_eq!(t.selected(), b"ab?[32mplain?[0m");
        assert!(t.lines.iter().all(|l| l.ink.iter().all(|&i| i == 8)));
    }

    #[test]
    fn stderr_commands_cannot_complete_each_others_colours() {
        use crate::shell_session::{Pending, announce};
        for stdout_first in [false, true] {
            let mut t = small();
            let mut pending = Pending::default();
            pending.submit();
            let mut messages = Vec::new();
            let mut marker = Vec::new();
            assert!(announce(
                1,
                b"/",
                Some(|m: &[u8]| {
                    marker.extend_from_slice(m);
                    0
                }),
                |m| {
                    messages.push(m.to_vec());
                    0
                }
            ));
            t.push_shell(b"\x1b[3", true);
            for stdout in [stdout_first, !stdout_first] {
                if !stdout {
                    // Old stderr can still be queued when stdout completes.
                    t.push_shell(b"2mG\x1b[3", true);
                }
                let msg = if stdout { &messages[0] } else { &marker };
                assert!(pending.consume(msg, !stdout));
                t.finish_stream(!stdout);
            }
            t.push_shell(b"2mplain", true);
            t.select((0, 0), (t.done(), 100));
            assert_eq!(t.selected(), b"G?[32mplain");
            assert_eq!(t.lines[0].ink[..4], [2; 4]);
            assert_eq!(t.lines[0].ink[4..], [9; 6]);
            assert_eq!(t.lines[1].ink[..], [9]);
            t.push_shell(b"\x1b[31m\x1b[", true);
            t.finish_stream(true); // EOF without a marker
            t.push_shell(b"X", true);
            assert_eq!(&t.lines[1].text[..], b"n?[X");
            assert_eq!(t.lines[1].ink[..], [9, 1, 1, 9]);
        }
    }

    #[test]
    fn foreground_across_chunks_and_reflow() {
        let data = b"x\x1b[32mabcdefghijk\x1b[0mz";
        for split in 0..=data.len() {
            let mut t = small();
            t.push_shell(&data[..split], false);
            t.push_shell(&data[split..], false);
            for cols in [10, 3, 20, 10] {
                t.set_size(6 + cols * 8, 54, (0, 0));
                t.select((0, 0), (t.done(), 100));
                assert_eq!(t.selected(), b"xabcdefghijkz");
                let ink: Vec<_> = t.lines.iter().flat_map(|l| l.ink.iter().copied()).collect();
                assert_eq!(ink, [8, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 8]);
            }
        }
    }

    #[test]
    fn independent_foregrounds_and_boundaries() {
        let mut t = small();
        for n in 0..8 {
            t.push_shell(alloc::format!("\x1b[3{n}mx").as_bytes(), false);
        }
        t.push_shell(b"\x1b[mx\x1b[3", false);
        t.push_shell(b"e\x1b[34m", true);
        t.push_shell(b"6mc", false);
        t.push(b"p", false);
        t.push_shell(b"b\x1b[39me", true);
        t.push_shell(b"c", false);
        t.finish_stream(false);
        t.push_shell(b"x", false);
        assert_eq!(t.lines[0].ink[..], [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(t.lines[1].ink[..], [6, 8, 4, 9, 6, 8]);
        t.push_shell(b"\x1b[32m\x1b[3", false);
        t.push_shell(b"\x1b[35m", true);
        t.clear();
        t.push_shell(b"1m", false);
        t.push_shell(b"e", true);
        assert_eq!(t.lines[0].ink[..], [8, 8, 9]);
    }

    #[test]
    fn rejected_and_partial_controls_are_text() {
        let mut t = small();
        t.push_shell(b"a\x1b[2Jb\x1b[31;9mc\x1b\x1b[31md\x1b[3", false);
        t.finish_stream(false);
        t.push_shell(b"2me", false);
        t.select((0, 0), (t.done(), 100));
        assert_eq!(t.selected(), b"a?[2Jb?[31;9mc?d?[32me");
        for _ in 0..4096 {
            t.push_shell(b"\x1b[333333333", false);
            assert!(t.streams[0].prefix.len() <= 4);
        }
        assert_eq!(t.lines.len(), LINES);
        assert!(t.lines.iter().all(|l| l.ink.len() == l.text.len()));
    }

    #[test]
    fn controls_tabs_and_streams() {
        let mut t = small();
        t.push(b"a\tb\r\x1b[1m\x00\xff\n", false);
        assert_eq!(t.line(0), Some((&b"a       b?[1m??"[..10], false)));
        t.push(b"ok ", false);
        t.push(b"bad\n", true);
        assert_eq!(t.line(2), Some((&b"ok bad"[..], true)));
        // A tab at the last column moves one column; at a full line it adds nothing.
        let mut t = small();
        t.push(b"123456789\t|\n", false);
        assert_eq!(texts(&t), vec![b"123456789 ".to_vec(), b"|".to_vec()]);
        let mut t = small();
        t.push(b"0123456789\t|\n", false);
        assert_eq!(texts(&t), vec![b"0123456789".to_vec(), b"|".to_vec()]);
        assert!(t.lines[1].cont);
    }

    #[test]
    fn scrollback_is_bounded() {
        let mut t = small();
        for i in 0..LINES + 5 {
            t.push(alloc::format!("{i}\n").as_bytes(), false);
        }
        assert_eq!(t.lines.len(), LINES);
        assert_eq!(t.first(), 5);
        assert_eq!(t.line(4), None);
        assert_eq!(t.line(5).unwrap().0, b"5");
        // One enormous line without a newline stays within LINES lines of `cols` bytes.
        t.push(&vec![b'y'; 100 * LINES], false);
        assert_eq!(t.lines.len(), LINES);
        assert!(t.lines.iter().all(|l| l.text.len() <= t.cols()));
    }

    #[test]
    fn selection_copies_and_survives_output() {
        let mut t = small();
        t.push(b"hello\nabcdefghijkl\nend\n", false);
        // Lines: 0 hello, 1 abcdefghij, 2 kl (continued), 3 end.
        t.select((0, 3), (3, 2));
        let want = b"lo\nabcdefghijkl\nen".to_vec();
        assert_eq!(t.selected(), want);
        t.push(b"more\nlines\n", false);
        assert_eq!(t.selected(), want);
        // Backwards gives the same text; an empty selection none.
        t.select((3, 2), (0, 3));
        assert_eq!(t.selected(), want);
        t.select((1, 4), (1, 4));
        assert!(t.selected().is_empty());
        t.clear_selection();
        assert!(t.selected().is_empty());
    }

    #[test]
    fn eviction_clears_the_selection() {
        let mut t = small();
        t.push(b"a\nb\n", false);
        t.select((0, 0), (1, 1));
        for _ in 0..LINES - 2 {
            t.push(b"x\n", false);
        }
        assert_eq!(t.selected(), b"a\nb".to_vec());
        t.push(b"y\n", false); // line 0 goes
        assert!(t.sel.is_none() && t.selected().is_empty());
    }

    #[test]
    fn pointer_selects_what_it_drags_over() {
        let mut t = small();
        t.push(b"one\ntwo\nthree\nfour\n", false);
        // Shown: two, three, four (rows at y 3, 19, 35).
        t.pointer(3 + 8, 20, 1);
        t.pointer(3 + 8 * 3, 36, 1);
        assert_eq!(t.selected(), b"hree\nfou".to_vec());
        t.pointer(3 + 8 * 3, 36, 0);
        // Past the text cuts to it; a press outside changes nothing until released.
        t.pointer(80, 4, 1);
        t.pointer(80, 4, 0);
        t.pointer(200, 4, 1);
        t.pointer(3, 36, 1);
        assert!(t.selected().is_empty());
        t.pointer(3, 36, 0);
        // An empty scrollback selects nothing.
        let mut e = small();
        e.pointer(5, 5, 1);
        assert!(e.sel.is_none());
    }

    #[test]
    fn scrolling_keeps_the_view() {
        let mut t = small();
        for i in 0..10 {
            t.push(alloc::format!("{i}\n").as_bytes(), false);
        }
        assert_eq!(t.top(), 7);
        t.scroll(2, true);
        assert_eq!(t.top(), 5);
        t.push(b"10\n11\n", false);
        assert_eq!(t.top(), 5);
        t.scroll(100, true);
        assert_eq!(t.top(), 0);
        // At the oldest line, more output keeps the view there without piling up scroll.
        t.push(b"12\n13\n", false);
        assert_eq!((t.top(), t.scroll), (0, 11));
        t.scroll(1, false);
        assert_eq!(t.top(), 1);
        t.scroll(100, false);
        assert_eq!(t.top(), 11);
        // A wheel step away from the user shows older lines, one toward the user newer (GUI9).
        t.wheel(-1);
        assert_eq!(t.top(), 8);
        t.wheel(-100);
        assert_eq!(t.top(), 0);
        t.wheel(2);
        assert_eq!(t.top(), 6);
        t.wheel(i32::MAX);
        assert_eq!(t.top(), 11);
    }

    #[test]
    fn draw_shows_text_selection_streams_and_focus() {
        let mut t = small();
        let count = |px: &[u32], c: u32| px.iter().filter(|&&p| p == c).count();
        let mut px = vec![0u32; 86 * 54];
        t.push(b"ok\n", false);
        t.push(b"no\n", true);
        t.select((0, 0), (0, 1));
        let mut c = Canvas::new(&mut px, 86).unwrap();
        t.draw(&mut c, true);
        assert!(count(&px, FG) > 0 && count(&px, ERR) > 0 && count(&px, SEL) > 0);
        assert_eq!(count(&px, FOCUS), 2 * 86 * 2 + 2 * 50 * 2);
        let mut c = Canvas::new(&mut px, 86).unwrap();
        t.draw(&mut c, false);
        assert_eq!(count(&px, FOCUS), 0);
        // A scroll bar once the lines outnumber the rows; drawing clips at any place.
        t.push(b"1\n2\n3\n", false);
        let mut c = Canvas::new(&mut px, 86).unwrap();
        t.draw(&mut c, false);
        // Five lines, three rows, the bottom shown: the thumb is rows 22 to 49 at x 81 and 82.
        assert!(px[30 * 86 + 81] == EDGE && px[30 * 86 + 82] == EDGE && px[10 * 86 + 81] != EDGE);
        let mut c = Canvas::new(&mut px, 86).unwrap();
        Term::new(i64::MIN, i64::MAX, i64::MAX, -1).draw(&mut c, true);
        let mut far = Term::new(-500, -500, 1 << 40, 1 << 40);
        far.push(b"x\n", false);
        let mut c = Canvas::new(&mut px, 86).unwrap();
        far.draw(&mut c, true);
        assert_eq!(far.cols(), COLS_MAX);
    }

    #[test]
    fn draft_is_local_and_only_submission_changes_history() {
        let mut h = History::default();
        assert_eq!(h.back(b"none"), None);
        h.push(b"one");
        h.push(b"two");
        let draft = [b'x'; FIELD_MAX + 1];
        assert_eq!(h.back(&draft), Some(b"two".as_slice()));
        assert_eq!(h.back(b"two"), Some(b"one".as_slice()));
        assert_eq!(h.back(b"one"), None);
        assert_eq!(h.forward(), Some(b"two".as_slice()));
        assert_eq!(h.forward(), Some(&draft[..FIELD_MAX]));
        assert_eq!(h.forward(), None);
        h.back(b"discard");
        h.reset_recall(); // editing the recalled line makes it the new draft
        assert_eq!(h.forward(), None);
        assert_eq!(h.back(b"two!"), Some(b"two".as_slice()));
        assert_eq!(h.forward(), Some(b"two!".as_slice()));
        h.back(b"discard");
        let mut file = [HEADER, b"one\ntwo\n"].concat();
        let old = file.clone();
        h.reset_recall(); // Enter accepts the line before its delivery.
        assert!(h.record(
            b"two!",
            || History::decode(&old),
            |data| {
                file = data.to_vec();
                true
            }
        ));
        assert_eq!(file, [HEADER, b"one\ntwo\ntwo!\n"].concat());
        assert_eq!(h.forward(), None);
        assert_eq!(h.back(b""), Some(b"two!".as_slice()));
        assert_eq!(h.forward(), Some(b"".as_slice()));
    }

    #[test]
    fn recall_tracks_survivors_and_expiry_during_delivery() {
        let mut h = History::default();
        for i in 0..HISTORY {
            h.push(&[i as u8]);
        }
        for i in (0..HISTORY).rev() {
            assert_eq!(h.back(b"draft"), Some([i as u8].as_slice()));
        }
        h.push(b"late");
        assert_eq!(h.back(b"oldest"), None);
        assert_eq!(h.forward(), Some([1].as_slice()));
        h.push(b"later");
        assert_eq!(h.forward(), Some([2].as_slice()));
        for i in 0..HISTORY {
            h.push(&[i as u8]);
        }
        assert_eq!(h.forward(), Some(b"draft".as_slice()));
        assert_eq!(h.forward(), None);
        assert_eq!(h.back(b"draft"), Some([(HISTORY - 1) as u8].as_slice()));
    }

    #[test]
    fn history_is_bounded_and_walks() {
        let mut h = History::default();
        assert_eq!(h.back(b""), None);
        for l in [&b"a"[..], b"b", b"b", b""] {
            h.push(l);
        }
        assert_eq!(h.len(), 2);
        assert_eq!(h.back(b""), Some(&b"b"[..]));
        assert_eq!(h.back(b""), Some(&b"a"[..]));
        assert_eq!(h.back(b""), None);
        assert_eq!(h.forward(), Some(&b"b"[..]));
        assert_eq!(h.forward(), Some(&b""[..]));
        assert_eq!(h.forward(), None);
        for i in 0..HISTORY + 3 {
            h.push(alloc::format!("{i}").as_bytes());
        }
        assert_eq!(h.len(), HISTORY);
        assert_eq!(
            h.back(b""),
            Some(alloc::format!("{}", HISTORY + 2).as_bytes())
        );
    }

    #[test]
    fn select_cuts_to_the_text_kept() {
        let mut t = small();
        t.select((0, 0), (0, 5));
        assert!(t.sel.is_none());
        t.push(b"abc\nde\n", false);
        // A column far past the text: cut to the line, and drawing does not overflow.
        t.select((0, 0), (0, usize::MAX / 4));
        assert_eq!(t.sel, Some(((0, 0), (0, 3))));
        let mut px = vec![0u32; 86 * 54];
        t.draw(&mut Canvas::new(&mut px, 86).unwrap(), true);
        // The band ends after the third column (row 3 is above the glyphs).
        assert!(px[3 * 86 + 3 + 8 * 2] == SEL && px[3 * 86 + 3 + 8 * 3] != SEL);
        // A line past the last is the last line.
        t.select((0, 1), (u64::MAX, usize::MAX));
        assert_eq!(t.selected(), b"bc\nde".to_vec());
        // A start already evicted is the oldest line kept.
        for _ in 0..LINES + 1 {
            t.push(b"x\n", false);
        }
        t.select((0, 0), (t.first() + 1, 1));
        assert_eq!(t.sel.unwrap().0, (t.first(), 0));
        assert_eq!(t.selected(), b"x\nx".to_vec());
    }

    #[test]
    fn eviction_keeps_a_scrolled_view_on_its_text() {
        let mut t = small();
        for i in 0..LINES {
            t.push(alloc::format!("{i}\n").as_bytes(), false);
        }
        t.scroll(5, true);
        let shown = t.first() + t.top() as u64;
        t.push(b"new\n", false);
        assert_eq!(t.first(), 1);
        assert_eq!(t.first() + t.top() as u64, shown);
    }

    #[test]
    fn set_height_changes_the_rows_only() {
        let mut t = small();
        for i in 0..10 {
            t.push(alloc::format!("{i}\n").as_bytes(), false);
        }
        t.scroll(100, true);
        assert_eq!((t.rows(), t.top()), (3, 0));
        t.set_height(7 * 16 + 6);
        assert_eq!((t.rows(), t.cols(), t.top()), (7, 10, 0));
        assert_eq!(t.scroll, 3);
        t.set_height(-5);
        assert_eq!(t.rows(), 1);
        let mut px = vec![0u32; 86 * 54];
        t.draw(&mut Canvas::new(&mut px, 86).unwrap(), true);
    }

    #[test]
    fn set_size_reflows() {
        let mut t = small();
        t.push(b"abcdefghijkl\n", false);
        t.push(b"0123456789", true);
        t.push(b"xyz\n\n", false);
        t.push(b"open", false);
        t.select((0, 0), (1, 1));
        t.scroll(2, true);
        // 10 columns: abcdefghij, kl, 0123456789, xyz, (empty), open.
        assert_eq!(t.lines.len(), 6);
        // Wider, 20 columns: each text on one line, the stream mark kept.
        assert_eq!(t.set_size(8 * 20 + 6, 54, (3, 0)), (1, 10));
        assert_eq!(t.cols(), 20);
        assert_eq!(
            texts(&t),
            vec![
                b"abcdefghijkl".to_vec(),
                b"0123456789xyz".to_vec(),
                vec![],
                b"open".to_vec()
            ]
        );
        assert!(t.lines.iter().all(|l| !l.cont));
        assert_eq!((t.line(1).unwrap().1, t.line(0).unwrap().1), (true, false));
        assert!(t.sel.is_none() && t.scroll == 0);
        assert_eq!(t.done(), 3);
        // The open line takes more bytes; narrower, 4 columns, wraps again.
        t.push(b"!\n", false);
        assert_eq!(t.set_size(8 * 4 + 6, 54, (4, 0)), (10, 0));
        assert_eq!(t.lines.len(), 3 + 4 + 1 + 2);
        assert_eq!(t.line(5).unwrap(), (&b"89xy"[..], true));
        assert!(t.lines[1].cont && !t.lines[3].cont && t.lines[4].cont);
        assert_eq!(t.selected(), Vec::<u8>::new());
        // The same width changes the rows only; the mark stays.
        assert_eq!(t.set_size(8 * 4 + 6, 7 * 16 + 6, (6, 1)), (6, 1));
        assert_eq!((t.cols(), t.rows(), t.lines.len()), (4, 7, 10));
        // Past LINES the oldest lines go.
        let mut t = Term::new(0, 0, 8 * 20 + 6, 54);
        for _ in 0..LINES {
            t.push(b"abcdefghijklmnopqrst\n", false);
        }
        // A mark the reflow evicts moves to the oldest line kept.
        assert_eq!(t.set_size(8 * 10 + 6, 54, (0, 0)), (LINES as u64, 0));
        assert_eq!((t.lines.len(), t.first()), (LINES, LINES as u64));
        assert!(!t.lines[0].cont && t.lines[1].cont);
        // Wider again: each two lines make one.
        t.set_size(8 * 20 + 6, 54, (0, 0));
        assert_eq!(t.lines.len(), LINES / 2);
    }

    /// An open line that a narrower width splits: the mark moves to the part holding the
    /// first byte not yet read, so the finished parts after it are still read (#432).
    #[test]
    fn set_size_moves_the_mark() {
        let mut t = Term::new(0, 0, 8 * 10 + 6, 54);
        t.push(b"done\n", false);
        t.push(b"abcdefghijkl", false);
        // abcdefghij is finished and read; kl is open.
        assert_eq!(t.done(), 2);
        // 4 columns: abcd, efgh, ijkl (open); ijkl holds byte 10, the first unread.
        assert_eq!(t.set_size(8 * 4 + 6, 54, (2, 0)), (3, 2));
        assert_eq!(t.line(3).unwrap().0, b"ijkl");
        assert_eq!(t.done(), 3);
        // A mark on the first part of a text: 3 columns split done into don and e first.
        assert_eq!(t.set_size(8 * 3 + 6, 54, (1, 0)), (2, 0));
        assert_eq!(t.line(2).unwrap().0, b"abc");
        assert_eq!(t.set_size(8 * 20 + 6, 54, (0, 0)), (0, 0));
        // Wider: abcdefghijkl joins one open line; a mark past it becomes done().
        assert_eq!(t.set_size(8 * 30 + 6, 54, (9, 0)), (t.done(), 0));
        assert_eq!(t.done(), 1);
    }

    /// The bytes a reader of the finished lines takes from `mark` on, as the terminal's log
    /// does, and the mark after them.
    fn read_from(t: &Term, mark: Pos) -> (Vec<u8>, Pos) {
        let mut out = Vec::new();
        for n in mark.0.max(t.first())..t.done() {
            let l = t.line(n).unwrap().0;
            out.extend_from_slice(&l[if n == mark.0 { mark.1.min(l.len()) } else { 0 }..]);
        }
        let next = if t.done() > mark.0 {
            (t.done(), 0)
        } else {
            mark
        };
        (out, next)
    }

    /// #510 item 1: after a reflow the reader takes each byte once, across several resizes
    /// while the line stays open (#523).
    #[test]
    fn set_size_reads_each_byte_once() {
        let mut t = Term::new(0, 0, 8 * 10 + 6, 54);
        t.push(b"abcdefghijkl", false);
        let (mut got, mut mark) = read_from(&t, (0, 0));
        assert_eq!((&got[..], mark), (&b"abcdefghij"[..], (1, 0)));
        // 4 columns: abcd, efgh, ijkl (open); byte 10, the first unread, is ijkl's k.
        mark = t.set_size(8 * 4 + 6, 54, mark);
        assert_eq!(mark, (2, 2));
        // Wider and narrower again before the line ends: the mark stays on byte 10.
        assert_eq!(t.set_size(8 * 10 + 6, 54, mark), (1, 0));
        mark = t.set_size(8 * 3 + 6, 54, (1, 0));
        assert_eq!((mark, t.line(3).unwrap().0), ((3, 1), &b"jkl"[..]));
        t.push(b"mn\n", false);
        let (tail, end) = read_from(&t, mark);
        got.extend_from_slice(&tail);
        assert_eq!((&got[..], end), (&b"abcdefghijklmn"[..], (5, 0)));
        // A mark on an evicted line moves to the oldest line kept.
        let mut t = small();
        for _ in 0..LINES + 2 {
            t.push(b"x\n", false);
        }
        assert_eq!(t.set_size(8 * 4 + 6, 54, (0, 1)), (2, 0));
    }

    #[test]
    fn one_column() {
        let mut t = Term::new(0, 0, 8, 36);
        assert_eq!(t.cols(), 1);
        t.push(b"ab\tc\n", false);
        assert_eq!(texts(&t), vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]);
        t.select((0, 0), (2, 1));
        assert_eq!(t.selected(), b"abc".to_vec());
        let mut h = History::default();
        h.push(&vec![b'y'; 1 << 20]);
        assert_eq!(h.back(b"").map(<[u8]>::len), Some(HISTORY_LINE));
    }
}
