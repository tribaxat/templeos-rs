//! The shared widgets of the modern profile (AD12, docs/AD12-Shell.md): a canvas of `0xRRGGBB`
//! pixels with the anti-aliased text and rounded shapes of `look.rs` (docs/AD12-Look.md),
//! buttons, choices, menus, lists, scroll views, sliders, progress bars, tooltips, labels
//! and a one-line text field with selection and clipboard actions. Interactive controls
//! share keyboard traversal and focus outlines. The kernel and applications share
//! this file, `font.rs`, `look.rs` and `display.rs` with `#[path]` beside `tools/sdk/tos.rs`, so both run the
//! same code.
//! Nothing here touches hardware or calls the kernel: a widget returns what the user asked for
//! (an activation, a copy, a paste) and its owner performs it.
use crate::display::Surface;
use crate::look::{CELL, Face, LINE, Look};
use alloc::vec::Vec;

/// Modifier bits of a key event, as `klib::win` queues them.
pub const SHIFT: u32 = 1;
pub const CTRL: u32 = 2;
pub const ALT: u32 = 4;
/// The Windows key, the modifier of the desk's window keys (D23).
pub const SUPER: u32 = 8;
/// Key codes beyond ASCII.
pub const K_UP: u32 = 0x100;
pub const K_DOWN: u32 = 0x101;
pub const K_LEFT: u32 = 0x102;
pub const K_RIGHT: u32 = 0x103;

/// The dark theme's palette of docs/AD12-Look.md. Draw with `pal()`, which follows the theme
/// (GUI33); these stay for tests and fixtures, which run in the default dark theme.
pub const BG: u32 = 0x23_2834;
pub const FG: u32 = 0xE8_EAEE;
/// Text of a disabled widget.
pub const DIM: u32 = 0x7C_8494;
/// Background of a list or text field.
pub const FIELD: u32 = 0x15_1920;
/// The selected row or text.
pub const SEL: u32 = 0x2C_5A9E;
/// A selected row of a list without the focus.
pub const SEL_IDLE: u32 = 0x3A_4250;
/// The focus indicator: a 2-pixel outline in this colour, where an unfocused widget has a
/// 1-pixel `EDGE` outline, so the two differ in shape as well as colour.
pub const FOCUS: u32 = 0x5B_9BFF;
pub const EDGE: u32 = 0x3E_4553;

/// The colours of the widgets and the desk (GUI33, docs/AD12-Look.md#themes): the widgets'
/// as above, then the frames, title bars, desk gradient and panel of `win.rs`, and the lit
/// close and title-bar buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub bg: u32,
    pub fg: u32,
    pub dim: u32,
    pub field: u32,
    pub sel: u32,
    pub sel_idle: u32,
    pub focus: u32,
    pub edge: u32,
    pub frame_on: u32,
    pub bar_on: u32,
    pub frame: u32,
    pub idle_bar: u32,
    pub desk_top: u32,
    pub desk_bottom: u32,
    pub panel_bg: u32,
    pub close_hot: u32,
    pub button_hot: u32,
    /// Text on a field that marks a fault, and a heading's text there (Logs, GUI36).
    pub fault: u32,
    pub heading: u32,
}

/// A theme and its name in the settings store: `theme=dark`, `light` or `high-contrast`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Dark,
    Light,
    Contrast,
}

/// An accent, `accent=blue` and so on: each theme's selection and focus colours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Blue,
    Green,
    Orange,
    Purple,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::Dark, Theme::Light, Theme::Contrast];
    const NAMES: [&'static str; 3] = ["dark", "light", "high-contrast"];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn from_name(name: &[u8]) -> Option<Theme> {
        Self::NAMES
            .iter()
            .position(|n| n.as_bytes() == name)
            .map(|i| Self::ALL[i])
    }
}

impl Accent {
    pub const ALL: [Accent; 4] = [Accent::Blue, Accent::Green, Accent::Orange, Accent::Purple];
    const NAMES: [&'static str; 4] = ["blue", "green", "orange", "purple"];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn from_name(name: &[u8]) -> Option<Accent> {
        Self::NAMES
            .iter()
            .position(|n| n.as_bytes() == name)
            .map(|i| Self::ALL[i])
    }
}

/// Dark with the blue accent is the palette the desk had before themes, colour for colour.
pub const DARK: Palette = Palette {
    bg: BG,
    fg: FG,
    dim: DIM,
    field: FIELD,
    sel: SEL,
    sel_idle: SEL_IDLE,
    focus: FOCUS,
    edge: EDGE,
    frame_on: 0x2E_3546,
    bar_on: 0x3B_4560,
    frame: 0x24_2934,
    idle_bar: 0x2A_303B,
    desk_top: 0x33_4766,
    desk_bottom: 0x0F_131B,
    panel_bg: 0x16_1A22,
    close_hot: 0xC4_2B1C,
    button_hot: 0x55_6380,
    fault: 0xFF_9988,
    heading: 0x90_BEFF,
};

const LIGHT: Palette = Palette {
    bg: 0xF2_F3F5,
    fg: 0x1D_2129,
    dim: 0x51_5867,
    field: 0xFF_FFFF,
    sel: 0xB9_D3F7,
    sel_idle: 0xD9_DDE4,
    focus: 0x1F_5FD1,
    edge: 0x9A_A1AE,
    frame_on: 0xCF_D5DF,
    bar_on: 0xC2_CBDA,
    frame: 0xE1_E4EA,
    idle_bar: 0xDA_DEE5,
    desk_top: 0x9D_B8DE,
    desk_bottom: 0xE6_ECF4,
    panel_bg: 0xE9_ECF0,
    close_hot: 0xC4_2B1C,
    button_hot: 0xB0_BBCF,
    fault: 0xB3_261E,
    heading: 0x1E_55B8,
};

/// Black and white with grey only for disabled text and idle frames; text on every
/// background, selection included, keeps a contrast of at least 7:1.
const CONTRAST: Palette = Palette {
    bg: 0x00_0000,
    fg: 0xFF_FFFF,
    dim: 0xC8_C8C8,
    field: 0x00_0000,
    sel: 0x1A_3FBF,
    sel_idle: 0x40_4040,
    focus: 0x6F_B6FF,
    edge: 0xFF_FFFF,
    frame_on: 0xFF_FFFF,
    bar_on: 0x00_0000,
    frame: 0x80_8080,
    idle_bar: 0x00_0000,
    desk_top: 0x00_0000,
    desk_bottom: 0x00_0000,
    panel_bg: 0x00_0000,
    close_hot: 0xC0_0000,
    button_hot: 0x40_4040,
    fault: 0xFF_8080,
    heading: 0x9C_C8FF,
};

/// `(sel, focus)` of each accent in each theme, in the order of `Theme::ALL` and `Accent::ALL`.
const ACCENTS: [[(u32, u32); 4]; 3] = [
    [
        (SEL, FOCUS),
        (0x2A_6E4A, 0x4F_D18B),
        (0x8A_4B1C, 0xFF_9F43),
        (0x5B_3A9E, 0xB1_8CFF),
    ],
    [
        (0xB9_D3F7, 0x1F_5FD1),
        (0xBD_E5CD, 0x17_803F),
        (0xF9_D3B0, 0xB0_5000),
        (0xD8_C8F5, 0x6B_3FC6),
    ],
    [
        (0x1A_3FBF, 0x6F_B6FF),
        (0x00_5A26, 0x3C_FF7A),
        (0x8F_3A00, 0xFF_B000),
        (0x5A_1FA8, 0xD5_9CFF),
    ],
];

pub fn palette(theme: Theme, accent: Accent) -> Palette {
    let base = [DARK, LIGHT, CONTRAST][theme as usize];
    let (sel, focus) = ACCENTS[theme as usize][accent as usize];
    Palette { sel, focus, ..base }
}

// The process's theme, `theme << 4 | accent`. Host tests run in threads, so each keeps its own
// and starts dark.
#[cfg(not(test))]
static THEME: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
#[cfg(test)]
extern crate std;
#[cfg(test)]
std::thread_local!(static THEME: core::cell::Cell<u8> = const { core::cell::Cell::new(0) });

fn theme_bits() -> u8 {
    #[cfg(not(test))]
    return THEME.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    THEME.with(core::cell::Cell::get)
}

/// The theme and accent this process draws with.
pub fn theme() -> (Theme, Accent) {
    let v = theme_bits();
    let t = Theme::ALL.get(usize::from(v >> 4)).copied();
    let a = Accent::ALL.get(usize::from(v & 15)).copied();
    (t.unwrap_or_default(), a.unwrap_or_default())
}

/// Sets this process's theme; true when it changed, so the caller repaints.
pub fn set_theme(theme: Theme, accent: Accent) -> bool {
    let v = (theme as u8) << 4 | accent as u8;
    let old = theme_bits();
    #[cfg(not(test))]
    THEME.store(v, core::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    THEME.with(|t| t.set(v));
    old != v
}

/// The palette of this process's theme.
pub fn pal() -> Palette {
    let (t, a) = theme();
    palette(t, a)
}

/// Read both keys before switching the palette. A missing key selects its
/// default. Other read failures leave the previous pair intact.
pub fn load_theme(mut read: impl FnMut(&[u8], &mut [u8]) -> i64) -> bool {
    // ui.rs is also included by standalone applications without klib::sys.
    const E_NOENT: i64 = -9;
    fn value<T: Default>(
        key: &[u8],
        read: &mut impl FnMut(&[u8], &mut [u8]) -> i64,
        parse: fn(&[u8]) -> Option<T>,
    ) -> Option<T> {
        let mut buf = [0; 64];
        let n = read(key, &mut buf);
        if n == E_NOENT {
            return Some(T::default());
        }
        let line = buf.get(..usize::try_from(n).ok()?)?;
        let name = line
            .strip_prefix(key)?
            .strip_prefix(b"=")?
            .strip_suffix(b"\n")?;
        Some(parse(name).unwrap_or_default())
    }
    let Some(t) = value(b"theme", &mut read, Theme::from_name) else {
        return false;
    };
    let Some(a) = value(b"accent", &mut read, Accent::from_name) else {
        return false;
    };
    set_theme(t, a)
}
/// Height of a list row: a line of text.
pub const ROW: i64 = LINE;
/// Radius of a widget's corners, and the radii `Canvas::chrome` draws: the outline's and its
/// inside's with either thickness.
const RADIUS: i64 = 4;
pub const RADII: [i64; 3] = [RADIUS, RADIUS - 1, RADIUS - 2];
/// Inner margin of a widget: the outline and a pixel.
pub const PAD: i64 = 3;
/// Rows one step of the mouse wheel scrolls (GUI9).
pub const WHEEL_ROWS: usize = 3;

/// The first row shown after `dz` wheel steps (positive toward the user, so later rows come
/// into view) from `top`, cut to `0..=most`.
pub fn wheel_top(top: usize, dz: i32, most: usize) -> usize {
    top.saturating_add_signed(dz as isize * WHEEL_ROWS as isize)
        .min(most)
}

/// The largest magnitude of a rectangle's position or size, so the arithmetic of the widgets
/// cannot overflow whatever rectangle an owner passes.
const LIMIT: i64 = 1 << 24;

/// A rectangle with each field cut to `-LIMIT..=LIMIT`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect {
    x: i64,
    y: i64,
    w: i64,
    h: i64,
}

impl Rect {
    pub fn new(x: i64, y: i64, w: i64, h: i64) -> Rect {
        let c = |v: i64| v.clamp(-LIMIT, LIMIT);
        Rect {
            x: c(x),
            y: c(y),
            w: c(w),
            h: c(h),
        }
    }

    /// Position and size: x, y, width, height.
    pub fn parts(&self) -> (i64, i64, i64, i64) {
        (self.x, self.y, self.w, self.h)
    }

    pub fn contains(&self, x: i64, y: i64) -> bool {
        let inside = |p: i64, o: i64, n: i64| p >= o && p.saturating_sub(o) < n;
        inside(x, self.x, self.w) && inside(y, self.y, self.h)
    }

    /// Monospace cells that fit inside the outline.
    fn cols(&self) -> usize {
        ((self.w - 2 * PAD) / CELL).max(0) as usize
    }
}

/// A window's content or a part of the shell: rows of pixels, drawn in logical pixels of `k`
/// by `k` pixels each, with the faces of a `Look` or, without one, the 8x8 font and square
/// corners. Every write is clipped to it, so a widget cannot draw outside its window's content
/// however its rectangle lies.
pub struct Canvas<'a> {
    /// `0xRRGGBB` as stored: the byte order in which a stored pixel is its colour.
    s: Surface<'a>,
    look: Option<&'a mut Look>,
    k: i64,
}

impl<'a> Canvas<'a> {
    /// `None` when `w` is 0 or does not divide the pixels into whole rows.
    pub fn new(px: &'a mut [u32], w: usize) -> Option<Canvas<'a>> {
        if w == 0 || !px.len().is_multiple_of(w) {
            return None;
        }
        let h = px.len() / w;
        Some(Canvas {
            s: Surface::new(w, h, w, true, px).ok()?,
            look: None,
            k: 1,
        })
    }

    /// Draws with `look`, each logical pixel `k` by `k` pixels (1 to 8).
    pub fn styled(mut self, look: &'a mut Look, k: usize) -> Canvas<'a> {
        self.look = Some(look);
        self.k = k.clamp(1, 8) as i64;
        self
    }

    #[cfg(test)]
    pub fn get(&self, x: usize, y: usize) -> u32 {
        self.s.get(x, y)
    }

    /// Physical pixel target for fixed-resolution artwork. Surface clips every blend.
    pub(crate) fn pixels(&mut self) -> &mut Surface<'a> {
        &mut self.s
    }

    pub fn fill(&mut self, r: Rect, c: u32) {
        let k = self.k;
        self.s.fill(r.x * k, r.y * k, r.w * k, r.h * k, c);
    }

    /// `r` filled with its corners rounded; square without a `Look`.
    pub fn round(&mut self, r: Rect, radius: i64, c: u32) {
        let k = self.k;
        let p = (r.x * k, r.y * k, r.w * k, r.h * k);
        match self.look.as_deref_mut() {
            Some(l) => l.round(&mut self.s, p, radius * k, c, true, true),
            None => {
                self.s.fill(p.0, p.1, p.2, p.3, c);
            }
        }
    }

    /// An outline `t` pixels thick along the inside of `r`.
    pub fn outline(&mut self, r: Rect, t: i64, c: u32) {
        let t = t.clamp(0, LIMIT);
        self.fill(Rect::new(r.x, r.y, r.w, t), c);
        self.fill(Rect::new(r.x, r.y + r.h - t, r.w, t), c);
        self.fill(Rect::new(r.x, r.y, t, r.h), c);
        self.fill(Rect::new(r.x + r.w - t, r.y, t, r.h), c);
    }

    /// `s` in `face` on the line of `LINE` pixels whose top is at `(x, y)`, as much of it as
    /// fits in `cols` cells of `CELL` pixels; the width drawn.
    fn face(&mut self, face: Face, (x, y): (i64, i64), s: &[u8], cols: usize, c: u32) -> i64 {
        let (x, y) = (x.clamp(-LIMIT, LIMIT), y.clamp(-LIMIT, LIMIT));
        let width = (cols as i64).clamp(0, LIMIT) * CELL;
        // Without a `Look`, one without faces: the 8x8 font.
        let mut none = Look::default();
        let l = self.look.as_deref_mut().unwrap_or(&mut none);
        l.text(&mut self.s, face, (x, y), self.k, s, width, c)
    }

    /// A label: `s` in the proportional face, at most `cols` cells wide; the width drawn.
    pub fn text(&mut self, x: i64, y: i64, s: &[u8], cols: usize, c: u32) -> i64 {
        self.face(Face::Sans, (x, y), s, cols, c)
    }

    /// At most `cols` characters of `s` in the monospace face, a cell of `CELL` pixels each.
    pub fn mono(&mut self, x: i64, y: i64, s: &[u8], cols: usize, c: u32) {
        self.face(Face::Mono, (x, y), s, cols, c);
    }

    /// The width of label `s`.
    pub fn width(&self, s: &[u8]) -> i64 {
        self.look
            .as_deref()
            .map_or(s.len() as i64 * CELL, |l| l.width(Face::Sans, s))
    }

    /// A widget's background and outline, its corners rounded: `FOCUS` and 2 pixels with the
    /// focus, else `EDGE` and 1.
    pub fn chrome(&mut self, r: Rect, bg: u32, focused: bool) {
        let (t, edge) = if focused {
            (2, pal().focus)
        } else {
            (1, pal().edge)
        };
        self.round(r, RADIUS, edge);
        self.round(
            Rect::new(r.x + t, r.y + t, r.w - 2 * t, r.h - 2 * t),
            RADIUS - t,
            bg,
        );
    }
}

/// Draws a button: its text from the left, grey when disabled.
pub fn button(c: &mut Canvas, r: Rect, text: &[u8], focused: bool, enabled: bool) {
    c.chrome(r, pal().bg, focused);
    let fg = if enabled { pal().fg } else { pal().dim };
    if r.h >= 8 {
        c.text(r.x + PAD + 2, r.y + (r.h - LINE) / 2, text, r.cols(), fg);
    }
}

/// Whether `code` activates a focused button: Enter or space.
pub fn activates(code: u32) -> bool {
    code == u32::from(b'\n') || code == u32::from(b' ')
}

/// The widget after `cur` in the focus order (before it with `back`), skipping disabled
/// ones and wrapping; `cur` when no other is enabled.
pub fn next_focus(cur: usize, enabled: &[bool], back: bool) -> usize {
    let n = enabled.len();
    if n == 0 {
        return cur;
    }
    let cur = cur % n;
    for i in 1..n {
        let j = if back {
            (cur + n - i) % n
        } else {
            (cur + i) % n
        };
        if enabled[j] {
            return j;
        }
    }
    cur
}

/// Toggle on a focused activation or a fresh primary press inside the rectangle.
pub struct CheckBox {
    pub r: Rect,
    pub checked: bool,
}

impl CheckBox {
    pub fn focusable(&self) -> bool {
        self.r.w >= MARKED_WIDTH && self.r.h >= LINE + 2 * PAD
    }

    pub fn key(&mut self, code: u32) {
        if self.focusable() && activates(code) {
            self.checked = !self.checked;
        }
    }

    pub fn click(&mut self, x: i64, y: i64) -> bool {
        if !self.focusable() || !self.r.contains(x, y) {
            return false;
        }
        self.checked = !self.checked;
        true
    }

    pub fn draw(&self, c: &mut Canvas, label: &[u8], focused: bool) {
        if self.focusable() {
            marked_label(c, self.r, label, focused, self.checked, 0);
        }
    }
}

// Leave one text cell beyond the mark and its margins.
const MARKED_WIDTH: i64 = 24 + CELL + PAD;

fn marked_label(c: &mut Canvas, r: Rect, label: &[u8], focused: bool, selected: bool, radius: i64) {
    c.chrome(r, pal().bg, focused);
    let x = r.x + 6;
    let y = r.y + (r.h - 12) / 2;
    c.round(Rect::new(x, y, 12, 12), radius, pal().fg);
    c.round(Rect::new(x + 1, y + 1, 10, 10), radius, pal().field);
    if selected {
        c.round(Rect::new(x + 3, y + 3, 6, 6), radius, pal().focus);
    }
    c.text(
        r.x + 24,
        r.y + (r.h - LINE) / 2,
        label,
        ((r.w - 24 - PAD) / CELL) as usize,
        pal().fg,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChoiceKind {
    Radio,
    Tabs,
}

/// A horizontal radio group or tab strip occupies one stop in the focus order.
/// Selection follows the arrows. The owner supplies the corresponding page for tabs.
pub struct Choice<'a> {
    pub r: Rect,
    kind: ChoiceKind,
    labels: &'a [&'a [u8]],
    index: usize,
}

impl<'a> Choice<'a> {
    pub fn new(r: Rect, kind: ChoiceKind, labels: &'a [&'a [u8]]) -> Self {
        Self {
            r,
            kind,
            labels,
            index: 0,
        }
    }

    pub fn selected(&self) -> Option<usize> {
        (!self.labels.is_empty()).then_some(self.index)
    }

    pub fn set_items(&mut self, labels: &'a [&'a [u8]]) {
        self.labels = labels;
        self.select(self.index);
    }

    pub fn select(&mut self, index: usize) {
        self.index = index.min(self.labels.len().saturating_sub(1));
    }

    /// Include in next_focus only when every cell can show the selection and focus.
    /// A temporary lack of space preserves the selection but disables input and paint.
    pub fn focusable(&self) -> bool {
        let (width, height) = match self.kind {
            ChoiceKind::Radio => (MARKED_WIDTH, LINE + 2 * PAD),
            ChoiceKind::Tabs => (CELL + 2 * PAD, LINE + 2 * PAD + 2),
        };
        !self.labels.is_empty()
            && self.r.h >= height
            && self.r.w / self.labels.len() as i64 >= width
    }

    pub fn key(&mut self, code: u32) {
        if !self.focusable() {
            return;
        }
        match code {
            K_UP | K_LEFT => self.select(self.index.saturating_sub(1)),
            K_DOWN | K_RIGHT => self.select(self.index + 1),
            _ => {}
        }
    }

    // Give leftover pixels to the first cells. Use the same partition for hits and paint.
    fn cells(&self) -> impl Iterator<Item = Rect> {
        let r = self.r;
        let n = self.labels.len().max(1) as i64;
        let (width, extra) = (r.w / n, r.w % n);
        let mut x = r.x;
        (0..self.labels.len()).map(move |i| {
            let w = width + i64::from((i as i64) < extra);
            let cell = Rect::new(x, r.y, w, r.h);
            x += w;
            cell
        })
    }

    pub fn click(&mut self, x: i64, y: i64) -> bool {
        if !self.focusable() {
            return false;
        }
        let hit = self.cells().position(|r| r.contains(x, y));
        if let Some(i) = hit {
            self.index = i;
        }
        hit.is_some()
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        if !self.focusable() {
            return;
        }
        for (i, (r, label)) in self.cells().zip(self.labels).enumerate() {
            let selected = i == self.index;
            let focus = selected && focused;
            if self.kind == ChoiceKind::Radio {
                marked_label(c, r, label, focus, selected, RADIUS);
            } else {
                c.chrome(r, if selected { pal().sel_idle } else { pal().bg }, focus);
                c.text(
                    r.x + PAD,
                    r.y + (r.h - LINE - 2) / 2,
                    label,
                    r.cols(),
                    pal().fg,
                );
                if selected {
                    c.fill(
                        Rect::new(r.x + PAD, r.y + r.h - 5, r.w - 2 * PAD, 2),
                        pal().fg,
                    );
                }
            }
        }
    }
}

/// A list of rows that scrolls to keep its selection in view; it shows `(empty)` with no rows.
/// Its rectangle holds at least one row: `ROW + 6` pixels high, else rows overlap the outline.
pub struct List {
    pub r: Rect,
    items: Vec<Vec<u8>>,
    sel: usize,
    top: usize,
}

impl List {
    pub fn new(r: Rect, items: Vec<Vec<u8>>) -> List {
        List {
            r,
            items,
            sel: 0,
            top: 0,
        }
    }

    /// The selected row, `None` when the list is empty.
    pub fn selected(&self) -> Option<usize> {
        (self.sel < self.items.len()).then_some(self.sel)
    }

    /// Replacing labels in place keeps the wheel position, even with the selection offscreen.
    pub fn set_items(&mut self, items: Vec<Vec<u8>>) {
        let resized = items.len() != self.items.len();
        self.items = items;
        if resized {
            self.select(self.sel);
        }
    }

    /// Rows visible at once.
    fn rows(&self) -> usize {
        ((self.r.h - 2 * PAD) / ROW).max(1) as usize
    }

    /// Selects row `i`, cut to the last row, and scrolls it into view.
    pub fn select(&mut self, i: usize) {
        self.sel = i.min(self.items.len().saturating_sub(1));
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + self.rows() {
            self.top = self.sel + 1 - self.rows();
        }
    }

    /// Up and Down move the selection; Enter or space returns the selected row.
    pub fn key(&mut self, code: u32) -> Option<usize> {
        match code {
            K_UP => self.select(self.sel.saturating_sub(1)),
            K_DOWN => self.select(self.sel + 1),
            c if activates(c) => return self.selected(),
            _ => {}
        }
        None
    }

    /// Wheel steps scroll the rows within the list; the selection stays.
    pub fn wheel(&mut self, dz: i32) {
        let most = self.items.len().saturating_sub(self.rows());
        self.top = wheel_top(self.top, dz, most);
    }

    /// A press at `(x, y)` selects the row under it and returns it.
    pub fn click(&mut self, x: i64, y: i64) -> Option<usize> {
        if !self.r.contains(x, y) || y < self.r.y + PAD {
            return None;
        }
        let i = self.top + ((y - self.r.y - PAD) / ROW) as usize;
        if i >= self.items.len() || i >= self.top + self.rows() {
            return None;
        }
        self.select(i);
        Some(i)
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        c.chrome(self.r, pal().field, focused);
        let (x, cols) = (self.r.x + PAD, self.r.cols());
        if self.items.is_empty() {
            c.text(x + 2, self.r.y + PAD, b"(empty)", cols, pal().dim);
            return;
        }
        let bar = self.items.len() > self.rows();
        // With a scroll bar, rows end a character before it.
        let (cols, w) = if bar {
            (cols.saturating_sub(1), self.r.w - 2 * PAD - 3)
        } else {
            (cols, self.r.w - 2 * PAD)
        };
        let end = self.items.len().min(self.top + self.rows());
        for (n, i) in (self.top..end).enumerate() {
            let y = self.r.y + PAD + n as i64 * ROW;
            if i == self.sel {
                let bg = if focused { pal().sel } else { pal().sel_idle };
                c.fill(Rect::new(x, y, w, ROW), bg);
            }
            c.text(x + 2, y, &self.items[i], cols, pal().fg);
        }
        if bar {
            // The scroll bar: its thumb's place and length show the visible part.
            let track = self.r.h - 2 * PAD;
            let n = self.items.len() as i64;
            let y = self.r.y + PAD + track * self.top as i64 / n;
            let h = (track * self.rows() as i64 / n).max(2);
            c.fill(
                Rect::new(self.r.x + self.r.w - PAD - 2, y, 2, h),
                pal().edge,
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    DropDown,
    Commands,
    Context,
}

/// One GUI13 menu. The owner creates a WS_MENU child at the returned parent-relative
/// rectangle, then forwards child events only. Call dismiss on creation failure,
/// lost focus, close or a stale handle. Release the child handle on every exit.
pub struct Menu {
    trigger: Rect,
    kind: MenuKind,
    list: List,
    value: usize,
    open: bool,
}

impl Menu {
    pub fn new(trigger: Rect, kind: MenuKind, items: Vec<Vec<u8>>) -> Self {
        let height = 2 * PAD + ROW * items.len().min(8) as i64;
        Self {
            trigger,
            kind,
            list: List::new(Rect::new(0, 0, trigger.w, height), items),
            value: 0,
            open: false,
        }
    }

    fn fits(&self) -> bool {
        (2 * PAD + 4 * CELL..=2048).contains(&self.trigger.w) && self.trigger.h >= 2 * PAD + LINE
    }

    pub fn focusable(&self) -> bool {
        self.fits() && !self.list.items.is_empty()
    }

    /// Only a drop-down retains a value. Commands return their index once.
    pub fn selected(&self) -> Option<usize> {
        (self.kind == MenuKind::DropDown && !self.list.items.is_empty()).then_some(self.value)
    }

    pub fn highlighted(&self) -> Option<usize> {
        self.open.then_some(self.list.sel)
    }

    fn open_at(&mut self, x: i64, y: i64) -> Option<Rect> {
        if self.open || !self.focusable() {
            return None;
        }
        self.open = true;
        self.list.top = 0;
        self.list.select(self.value);
        Some(Rect::new(x, y, self.list.r.w, self.list.r.h))
    }

    /// Enter, Space or Down on the focused trigger. Keyboard context menus open below it.
    pub fn open_key(&mut self, code: u32) -> Option<Rect> {
        if !activates(code) && code != K_DOWN {
            return None;
        }
        self.open_at(self.trigger.x, self.trigger.y + self.trigger.h)
    }

    /// A fresh button press in parent coordinates. Context menus use the secondary button.
    pub fn open_press(&mut self, x: i64, y: i64, button: u32) -> Option<Rect> {
        if !self.trigger.contains(x, y) {
            return None;
        }
        match (self.kind, button) {
            (MenuKind::Context, 2) => self.open_at(x, y),
            (MenuKind::Commands | MenuKind::DropDown, 1) => {
                self.open_at(self.trigger.x, self.trigger.y + self.trigger.h)
            }
            _ => None,
        }
    }

    pub fn dismiss(&mut self) {
        self.open = false;
    }

    fn commit(&mut self, index: usize) -> Option<usize> {
        if self.kind == MenuKind::DropDown {
            self.value = index;
        }
        self.dismiss();
        Some(index)
    }

    pub fn key(&mut self, code: u32) -> Option<usize> {
        if !self.open {
            return None;
        }
        if matches!(code, 0x1B | 9) {
            self.dismiss();
            return None;
        }
        let index = self.list.key(code)?;
        self.commit(index)
    }

    /// Scroll long menus without leaving an invisible row armed for Enter.
    pub fn wheel(&mut self, dz: i32) {
        if self.open {
            self.list.wheel(dz);
            let top = self.list.top;
            self.list
                .select(self.list.sel.clamp(top, top + self.list.rows() - 1));
        }
    }

    /// A fresh primary press in child content coordinates. Ignore the outline and bar.
    pub fn click(&mut self, x: i64, y: i64) -> Option<usize> {
        let r = self.list.r;
        if !self.open || !r.contains(x, y) {
            return None;
        }
        let bar = if self.list.items.len() > self.list.rows() {
            3
        } else {
            0
        };
        if x < PAD || x >= r.w - PAD - bar || y >= r.h - PAD {
            return None;
        }
        let index = self.list.click(x, y)?;
        self.commit(index)
    }

    pub fn draw(&self, c: &mut Canvas, label: &[u8], focused: bool) {
        let r = self.trigger;
        if !self.fits() {
            return;
        }
        let enabled = self.focusable();
        c.chrome(r, pal().bg, enabled && focused && !self.open);
        let text = self.selected().map_or(label, |i| &self.list.items[i]);
        let y = r.y + (r.h - LINE) / 2;
        let color = if enabled { pal().fg } else { pal().dim };
        c.text(r.x + PAD, y, text, r.cols() - 2, color);
        let x = r.x + r.w - PAD - CELL;
        if self.kind == MenuKind::Context {
            for i in 0..3 {
                c.fill(Rect::new(x - 6 + i * 4, y + 7, 2, 2), color);
            }
        } else {
            for i in 0..4 {
                c.fill(Rect::new(x - 4 + i, y + 6 + i, 8 - 2 * i, 1), color);
            }
        }
    }

    pub fn draw_child(&self, c: &mut Canvas) {
        if self.open {
            self.list.draw(c, true);
        }
    }
}

/// A read-only viewport over borrowed rows. No selection moves with the viewport.
pub struct ScrollView<'a> {
    r: Rect,
    lines: &'a [&'a [u8]],
    top: usize,
}

impl<'a> ScrollView<'a> {
    pub fn new(r: Rect, lines: &'a [&'a [u8]]) -> Self {
        Self { r, lines, top: 0 }
    }

    fn rows(&self) -> usize {
        ((self.r.h - 2 * PAD) / ROW).max(0) as usize
    }

    fn last(&self) -> usize {
        self.lines.len().saturating_sub(self.rows())
    }

    pub fn focusable(&self) -> bool {
        self.r.cols() >= 2 && self.rows() > 0 && self.last() > 0
    }

    pub fn top(&self) -> usize {
        self.top
    }

    pub fn layout(&mut self, r: Rect, lines: &'a [&'a [u8]]) {
        self.r = r;
        self.lines = lines;
        self.top = self.top.min(self.last());
    }

    pub fn key(&mut self, code: u32) {
        if self.focusable() {
            match code {
                K_UP => self.top = self.top.saturating_sub(1),
                K_DOWN => self.top = (self.top + 1).min(self.last()),
                _ => {}
            }
        }
    }

    pub fn wheel(&mut self, dz: i32) {
        if self.focusable() {
            self.top = wheel_top(self.top, dz, self.last());
        }
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        let r = self.r;
        if r.cols() < 2 || self.rows() == 0 {
            return;
        }
        let bar = self.focusable();
        c.chrome(r, pal().field, focused && bar);
        for (i, line) in self.lines[self.top..].iter().take(self.rows()).enumerate() {
            c.text(
                r.x + PAD,
                r.y + PAD + i as i64 * ROW,
                line,
                r.cols() - usize::from(bar),
                pal().fg,
            );
        }
        if bar {
            let track = r.h - 2 * PAD;
            let thumb = (track * self.rows() as i64 / self.lines.len() as i64).max(2);
            let offset = (track - thumb) * self.top as i64 / self.last() as i64;
            c.fill(
                Rect::new(r.x + r.w - PAD - 3, r.y + PAD + offset, 3, thumb),
                pal().dim,
            );
        }
    }
}

/// An inclusive horizontal range. An empty or reversed range is disabled.
pub struct Slider {
    pub r: Rect,
    min: i32,
    max: i32,
    value: i32,
}

impl Slider {
    pub fn new(r: Rect, min: i32, max: i32, value: i32) -> Self {
        let max = max.max(min);
        Self {
            r,
            min,
            max,
            value: value.clamp(min, max),
        }
    }

    pub fn value(&self) -> i32 {
        self.value
    }

    pub fn focusable(&self) -> bool {
        self.max > self.min && self.r.w >= 24 && self.r.h >= 2 * PAD + LINE
    }

    pub fn key(&mut self, code: u32) {
        if self.focusable() {
            match code {
                K_LEFT | K_DOWN => self.value = self.value.saturating_sub(1).max(self.min),
                K_RIGHT | K_UP => self.value = self.value.saturating_add(1).min(self.max),
                _ => {}
            }
        }
    }

    /// Pass a primary press inside the control, then the captured drag until release.
    pub fn drag(&mut self, x: i64) {
        if self.focusable() {
            let span = self.r.w - 16;
            let dx = x.saturating_sub(self.r.x + 8).clamp(0, span);
            let range = i64::from(self.max) - i64::from(self.min);
            self.value = (i64::from(self.min) + (dx * range + span / 2) / span) as i32;
        }
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        let r = self.r;
        if !self.focusable() {
            return;
        }
        c.chrome(r, pal().field, focused);
        let y = r.y + r.h / 2;
        let span = r.w - 16;
        let range = i64::from(self.max) - i64::from(self.min);
        let dx = (span * (i64::from(self.value) - i64::from(self.min)) + range / 2) / range;
        c.fill(Rect::new(r.x + 8, y - 2, span, 4), pal().edge);
        c.fill(Rect::new(r.x + 8, y - 2, dx, 4), pal().focus);
        c.round(Rect::new(r.x + 3 + dx, y - 7, 10, 14), 4, pal().fg);
    }
}

/// A determinate progress bar. A nonpositive total leaves the track empty.
pub fn progress(c: &mut Canvas, r: Rect, done: i32, total: i32) {
    if r.w <= 2 * PAD || r.h <= 2 * PAD {
        return;
    }
    c.chrome(r, pal().field, false);
    if total > 0 {
        let width = (r.w - 2 * PAD) * i64::from(done.clamp(0, total)) / i64::from(total);
        c.fill(
            Rect::new(r.x + PAD, r.y + PAD, width, r.h - 2 * PAD),
            pal().focus,
        );
    }
}

/// Wrap fixed-width text at cell boundaries. Preserve explicit blank lines and
/// draw only complete rows. Like TextField, input is single-byte text.
pub fn multiline(c: &mut Canvas, r: Rect, text: &[u8], colour: u32) {
    let cols = (r.w / CELL).max(0) as usize;
    if cols == 0 || r.h < LINE {
        return;
    }
    let mut y = r.y;
    for line in text.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            y += LINE;
        }
        for part in line.chunks(cols) {
            if y + LINE > r.y + r.h {
                return;
            }
            c.mono(r.x, y, part, cols, colour);
            y += LINE;
        }
        if y >= r.y + r.h {
            return;
        }
    }
}

/// Help belongs to one focus stop and never takes focus itself.
#[derive(Default)]
pub struct Tooltip {
    owner: Option<usize>,
}

impl Tooltip {
    pub fn show(&mut self, owner: usize) {
        self.owner = Some(owner);
    }

    /// Call on every focus transition (None for an inactive window) and Escape.
    pub fn update(&mut self, focus: Option<usize>, cancel: bool) {
        if cancel || self.owner != focus {
            self.owner = None;
        }
    }

    pub fn visible(&self) -> bool {
        self.owner.is_some()
    }

    pub fn draw(&self, c: &mut Canvas, r: Rect, text: &[u8]) {
        if self.visible() && r.cols() > 0 && r.h >= 2 * PAD + LINE {
            c.chrome(r, pal().sel, false);
            multiline(
                c,
                Rect::new(r.x + PAD, r.y + PAD, r.w - 2 * PAD, r.h - 2 * PAD),
                text,
                pal().fg,
            );
        }
    }
}

/// What a key did to a text field.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Edit {
    None,
    Changed,
    Enter,
    /// Ctrl+C with a selection: put these bytes on the clipboard.
    Copy(Vec<u8>),
    /// Ctrl+X with a selection: put these bytes on the clipboard and, when that succeeded,
    /// call `delete_selection`; a refused copy then loses nothing.
    Cut(Vec<u8>),
    /// Ctrl+V: read the clipboard and `insert` it.
    Paste,
}

/// One line of printable ASCII, at most `max` bytes, with a cursor and a selection between the
/// cursor and its anchor.
pub struct TextField {
    pub r: Rect,
    text: Vec<u8>,
    max: usize,
    cur: usize,
    anchor: usize,
    /// The first byte shown.
    scroll: usize,
    /// While the left button is held: whether its press began inside the field.
    press: Option<bool>,
}

impl TextField {
    pub fn new(r: Rect, max: usize) -> TextField {
        TextField {
            r,
            text: Vec::new(),
            max,
            cur: 0,
            anchor: 0,
            scroll: 0,
            press: None,
        }
    }

    pub fn text(&self) -> &[u8] {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cur
    }

    /// The selection as a range of bytes, empty when there is none.
    pub fn selection(&self) -> core::ops::Range<usize> {
        self.cur.min(self.anchor)..self.cur.max(self.anchor)
    }

    pub fn selected(&self) -> &[u8] {
        &self.text[self.selection()]
    }

    /// Moves the cursor to `pos`, cut to the text; the anchor follows unless `extend`.
    fn go(&mut self, pos: usize, extend: bool) {
        self.cur = pos.min(self.text.len());
        if !extend {
            self.anchor = self.cur;
        }
        let cols = self.r.cols().max(1);
        if self.cur < self.scroll {
            self.scroll = self.cur;
        } else if self.cur >= self.scroll + cols {
            self.scroll = self.cur + 1 - cols;
        }
    }

    /// Removes the selection; whether there was one.
    pub fn delete_selection(&mut self) -> bool {
        let s = self.selection();
        if s.is_empty() {
            return false;
        }
        self.text.drain(s.clone());
        self.go(s.start, false);
        true
    }

    /// Replaces the selection with the printable bytes of `b`, as many as `max` leaves room
    /// for; whether the text changed. Without a printable byte nothing changes, so a paste of
    /// control bytes keeps the selection.
    pub fn insert(&mut self, b: &[u8]) -> bool {
        let printable = |c: &u8| (0x20..=0x7E).contains(c);
        if !b.iter().any(printable) {
            return false;
        }
        let gone = self.delete_selection();
        let room = self.max.saturating_sub(self.text.len());
        let add: Vec<u8> = b.iter().copied().filter(printable).take(room).collect();
        let at = self.cur;
        self.text.splice(at..at, add.iter().copied());
        self.go(at + add.len(), false);
        gone || !add.is_empty()
    }

    /// Printable keys type; Backspace deletes; Left and Right move, and with Shift select;
    /// Ctrl+A selects all; Ctrl+C, Ctrl+X and Ctrl+V ask for the clipboard; Enter is returned.
    pub fn key(&mut self, code: u32, mods: u32) -> Edit {
        let changed = |b: bool| if b { Edit::Changed } else { Edit::None };
        if mods & (CTRL | ALT | SUPER) == CTRL {
            let some = !self.selection().is_empty();
            return match code | 0x20 {
                0x61 => {
                    self.anchor = 0;
                    self.go(self.text.len(), true);
                    Edit::None
                }
                0x63 if some => Edit::Copy(self.selected().to_vec()),
                0x78 if some => Edit::Cut(self.selected().to_vec()),
                0x76 => Edit::Paste,
                _ => Edit::None,
            };
        }
        if mods & (ALT | SUPER) != 0 {
            return Edit::None;
        }
        let shift = mods & SHIFT != 0;
        match code {
            0x20..=0x7E => changed(self.insert(&[code as u8])),
            8 if self.delete_selection() => Edit::Changed,
            8 if self.cur > 0 => {
                self.text.remove(self.cur - 1);
                self.go(self.cur - 1, false);
                Edit::Changed
            }
            // Without Shift, a selection collapses to the edge the arrow points to.
            K_LEFT if !shift && !self.selection().is_empty() => {
                self.go(self.selection().start, false);
                Edit::None
            }
            K_RIGHT if !shift && !self.selection().is_empty() => {
                self.go(self.selection().end, false);
                Edit::None
            }
            K_LEFT => {
                self.go(self.cur.saturating_sub(1), shift);
                Edit::None
            }
            K_RIGHT => {
                self.go(self.cur + 1, shift);
                Edit::None
            }
            0x0A => Edit::Enter,
            _ => Edit::None,
        }
    }

    /// Every pointer event of the window, at `(x, y)` with `buttons`: a left press inside the
    /// field puts the cursor under it, and moving with that press held selects up to the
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
            let col = (x.saturating_sub(self.r.x).saturating_sub(PAD).max(0) / CELL) as usize;
            self.go(self.scroll.saturating_add(col), !first);
        }
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        c.chrome(self.r, pal().field, focused);
        if self.r.h < 8 {
            return;
        }
        let cols = self.r.cols();
        let (x, y) = (self.r.x + PAD, self.r.y + (self.r.h - LINE) / 2);
        // The selection and the cursor span the height inside the focus outline.
        let band = |cx: i64, w: i64| Rect::new(cx, self.r.y + 2, w, self.r.h - 4);
        let shown = &self.text[self.scroll.min(self.text.len())..];
        let s = self.selection();
        for (i, &b) in shown.iter().take(cols).enumerate() {
            let at = self.scroll + i;
            let cx = x + i as i64 * CELL;
            if s.contains(&at) {
                c.fill(band(cx, CELL), pal().sel);
            }
            c.mono(cx, y, &[b], 1, pal().fg);
        }
        if focused {
            let cx = x + (self.cur - self.scroll) as i64 * CELL;
            c.fill(band(cx, 1), pal().focus);
        }
    }
}

/// A modal returns a request to its owner. Only the owner resolves paths or performs I/O.
#[derive(Debug, PartialEq)]
pub enum Reply {
    Cancel,
    Accept,
    Discard,
    Path(Vec<u8>),
}

pub enum DialogKind {
    Message,
    Confirm(&'static [u8]),
    Unsaved,
    /// A choice with its own accept and discard labels, as `Unsaved` with Save and Discard.
    Choice(&'static [u8], &'static [u8]),
    Open,
    SaveAs,
}

pub struct Dialog {
    kind: DialogKind,
    prompt: Vec<u8>,
    list: List,
    name: TextField,
    focus: usize,
    pressed: bool,
    size: (i64, i64),
}

impl Dialog {
    /// File rows end in '/' for directories. Confirmations start on Cancel.
    pub fn new(kind: DialogKind, prompt: Vec<u8>, rows: Vec<Vec<u8>>) -> Self {
        let focus = match kind {
            DialogKind::Open => 0,
            DialogKind::SaveAs => 1,
            DialogKind::Message => 2,
            _ => 4,
        };
        let r = Rect::new(0, 0, 0, 0);
        let mut d = Self {
            kind,
            prompt,
            list: List::new(r, rows),
            name: TextField::new(r, 256),
            focus,
            pressed: false,
            size: (0, 0),
        };
        d.layout(448, if d.file() { 304 } else { 152 });
        d
    }

    pub fn size(&self) -> (i64, i64) {
        self.size
    }

    fn file(&self) -> bool {
        matches!(self.kind, DialogKind::Open | DialogKind::SaveAs)
    }

    pub fn layout(&mut self, w: i64, h: i64) {
        self.size = (w, h);
        self.list.r = Rect::new(12, 52, w - 24, h - 138);
        self.name.r = Rect::new(12, h - 78, w - 24, 28);
        if let Some(i) = self.list.selected() {
            self.list.select(i);
        }
    }

    fn fits(&self) -> bool {
        self.size.0 >= 344 && self.size.1 >= if self.file() { 176 } else { 152 }
    }

    fn enabled(&self) -> [bool; 5] {
        [
            self.list.selected().is_some() && self.file(),
            self.file(),
            !self.file() || !self.name.text().is_empty() || self.list.selected().is_some(),
            matches!(self.kind, DialogKind::Unsaved | DialogKind::Choice(..)),
            !matches!(self.kind, DialogKind::Message),
        ]
    }

    fn button_rect(&self, i: usize) -> Rect {
        let (w, h) = self.size;
        let after = self.enabled()[i + 1..].iter().filter(|&&v| v).count() as i64;
        Rect::new(w - 112 - 108 * after, h - 40, 100, 28)
    }

    fn activate(&self, i: usize) -> Option<Reply> {
        match i {
            4 => Some(Reply::Cancel),
            3 => Some(Reply::Discard),
            2 if !self.file() => Some(Reply::Accept),
            0 => Some(Reply::Path(
                self.list.items.get(self.list.selected()?)?.clone(),
            )),
            2 if self.name.text().is_empty() => self.activate(0),
            _ if !self.name.text().is_empty() => Some(Reply::Path(self.name.text().to_vec())),
            _ => None,
        }
    }

    pub fn key(&mut self, code: u32, mods: u32) -> Option<Reply> {
        if code == 27 {
            return Some(Reply::Cancel);
        }
        if !self.fits() || mods & (ALT | SUPER) != 0 {
            return None;
        }
        if code == 9 {
            self.focus = next_focus(self.focus, &self.enabled(), mods & SHIFT != 0);
        } else if self.focus == 1 {
            if self.name.key(code, mods) == Edit::Enter {
                return self.activate(1);
            }
        } else if mods & CTRL == 0 {
            if self.focus == 0 {
                self.list.key(code)?;
            } else if !activates(code) {
                return None;
            }
            return self.activate(self.focus);
        }
        None
    }

    pub fn pointer(&mut self, x: i64, y: i64, buttons: u32) -> Option<Reply> {
        let down = buttons & 1 != 0;
        let first = down && !self.pressed;
        self.pressed = down;
        if !self.fits() {
            return None;
        }
        if self.file() {
            self.name.pointer(x, y, buttons);
        }
        if !first {
            return None;
        }
        if self.file() && self.name.r.contains(x, y) {
            self.focus = 1;
        } else if self.file() && self.list.click(x, y).is_some() {
            return self.activate(0);
        } else {
            for i in 2..=4 {
                if self.enabled()[i] && self.button_rect(i).contains(x, y) {
                    return self.activate(i);
                }
            }
        }
        None
    }

    pub fn wheel(&mut self, dz: i32) {
        self.list.wheel(dz);
    }

    pub fn draw(&mut self, c: &mut Canvas) {
        let (w, h) = self.size;
        if !self.fits() {
            c.text(
                4,
                4,
                b"Enlarge dialog or press Esc",
                (w / CELL) as usize,
                pal().fg,
            );
            return;
        }
        multiline(
            c,
            Rect::new(12, 10, w - 24, if self.file() { 40 } else { h - 54 }),
            &self.prompt,
            pal().fg,
        );
        if self.file() {
            self.list.draw(c, self.focus == 0);
            self.name.draw(c, self.focus == 1);
        }
        let primary: &[u8] = match self.kind {
            DialogKind::Message => b"OK",
            DialogKind::Confirm(label) | DialogKind::Choice(label, _) => label,
            DialogKind::Open => b"Open",
            _ => b"Save",
        };
        let discard: &[u8] = match self.kind {
            DialogKind::Choice(_, label) => label,
            _ => b"Discard",
        };
        for (i, label) in [(2, primary), (3, discard), (4, b"Cancel")] {
            if self.enabled()[i] {
                button(c, self.button_rect(i), label, self.focus == i, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// WCAG 2 contrast ratio of two `0xRRGGBB` colours, times 100.
    fn contrast(a: u32, b: u32) -> u32 {
        fn lum(c: u32) -> f64 {
            let ch = |s: u32| {
                let v = f64::from(c >> s & 0xFF) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    std::primitive::f64::powf((v + 0.055) / 1.055, 2.4)
                }
            };
            0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
        }
        let (x, y) = (lum(a), lum(b));
        ((x.max(y) + 0.05) / (x.min(y) + 0.05) * 100.0) as u32
    }

    #[test]
    fn dark_blue_is_the_old_palette() {
        assert_eq!(palette(Theme::Dark, Accent::Blue), DARK);
        assert_eq!(pal(), DARK);
        assert_eq!(theme(), (Theme::Dark, Accent::Blue));
    }

    #[test]
    fn themes_keep_text_readable() {
        for t in Theme::ALL {
            let min = if t == Theme::Contrast { 700 } else { 450 };
            for a in Accent::ALL {
                let p = palette(t, a);
                set_theme(t, a);
                for src in [
                    b"fn".as_slice(),
                    b"12",
                    b"\"s\"",
                    b"'a'",
                    b"// note",
                    b"name",
                ] {
                    let (_, color) = crate::edit::token(src);
                    for (selected, bg) in [(false, p.field), (true, p.sel)] {
                        let ink = crate::edit::source_ink(color, selected);
                        assert!(contrast(ink, bg) >= min, "{t:?} {a:?} {src:?} on {bg:06X}");
                    }
                }
                for bg in [p.bg, p.field, p.sel, p.sel_idle, p.panel_bg, p.bar_on] {
                    assert!(contrast(p.fg, bg) >= min, "{t:?} {a:?} {bg:06X}");
                }
                // Dim text lies on these: disabled widgets, idle titles, panel and list labels.
                // Dark keeps its pre-theme dim text, which meets only 3:1 on its background.
                let (dim, under) = match t {
                    Theme::Dark => (300, &[p.bg][..]),
                    _ => (
                        450,
                        &[p.bg, p.field, p.sel, p.sel_idle, p.idle_bar, p.panel_bg][..],
                    ),
                };
                for &bg in under {
                    assert!(contrast(p.dim, bg) >= dim, "{t:?} dim on {bg:06X}");
                }
                for c in [p.fault, p.heading] {
                    assert!(contrast(c, p.field) >= min, "{t:?} log text {c:06X}");
                }
                // The focus outline against what it surrounds (WCAG non-text, 3:1).
                for bg in [p.bg, p.field, p.panel_bg] {
                    assert!(contrast(p.focus, bg) >= 300, "{t:?} {a:?} focus {bg:06X}");
                }
            }
        }
    }

    #[test]
    fn keyed_settings_set_theme() {
        let read = |key: &[u8], buf: &mut [u8]| {
            assert_eq!(buf.len(), crate::sys::SETTINGS_MAX);
            let line: &[u8] = match key {
                b"theme" => b"theme=light\n",
                b"accent" => b"accent=orange\n",
                _ => panic!("unexpected key"),
            };
            buf[..line.len()].copy_from_slice(line);
            line.len() as i64
        };
        assert!(load_theme(read));
        assert!(!load_theme(read));
        assert!(!load_theme(|key, _| if key == b"theme" { -9 } else { -8 }));
        assert!(!load_theme(|_, _| 65));
        assert_eq!(theme(), (Theme::Light, Accent::Orange));
        assert!(load_theme(|_, _| crate::sys::E_NOENT));
        assert_eq!(pal(), DARK);
        // Other threads, the other tests, still draw dark.
        std::thread::spawn(|| assert_eq!(pal(), DARK))
            .join()
            .unwrap();
        set_theme(Theme::Dark, Accent::Blue);
    }

    #[test]
    fn modal_choices_are_explicit() {
        use DialogKind::*;
        let mut d = Dialog::new(Unsaved, vec![], vec![]);
        assert_eq!(d.key(10, 0), Some(Reply::Cancel));
        d.key(9, SHIFT);
        assert_eq!(d.key(10, 0), Some(Reply::Discard));
        d.key(9, SHIFT);
        assert_eq!(d.key(10, 0), Some(Reply::Accept));
        let mut d = Dialog::new(Confirm(b"Replace"), vec![], vec![]);
        assert_eq!(d.key(10, 0), Some(Reply::Cancel));
        assert_eq!(d.pointer(230, 120, 1), Some(Reply::Accept));
        assert_eq!(d.pointer(350, 120, 1), None);
        d.pointer(0, 0, 0);
        assert_eq!(d.pointer(350, 120, 1), Some(Reply::Cancel));
        d.layout(343, 152);
        assert_eq!(d.key(10, 0), None);
        assert_eq!(d.key(27, 0), Some(Reply::Cancel));
        let mut d = Dialog::new(Message, vec![], vec![]);
        assert_eq!(d.key(10, 0), Some(Reply::Accept));
        let mut d = Dialog::new(Choice(b"Restore", b"Delete"), vec![], vec![]);
        assert_eq!(d.key(10, 0), Some(Reply::Cancel));
        d.key(9, SHIFT);
        assert_eq!(d.key(10, 0), Some(Reply::Discard));
        d.key(9, SHIFT);
        assert_eq!(d.key(10, 0), Some(Reply::Accept));
    }

    #[test]
    fn file_dialog_keeps_paths_separate_from_navigation() {
        let mut d = Dialog::new(
            DialogKind::Open,
            vec![],
            vec![b"../".to_vec(), b"src".to_vec()],
        );
        assert_eq!(d.key(10, 0), Some(Reply::Path(b"../".to_vec())));
        d.key(K_DOWN, 0);
        assert_eq!(d.key(10, 0), Some(Reply::Path(b"src".to_vec())));
        let mut d = Dialog::new(DialogKind::SaveAs, vec![], vec![]);
        assert_eq!(d.key(10, 0), None);
        for &b in b"../new file" {
            d.key(b as u32, 0);
        }
        assert_eq!(d.key(10, 0), Some(Reply::Path(b"../new file".to_vec())));
        assert_eq!(d.key(27, 0), Some(Reply::Cancel));
    }

    #[test]
    fn scroll_view_bounds_layout_and_focus() {
        let r = Rect::new(0, 0, 80, 38);
        let lines: [&[u8]; 6] = [b"a", b"b", b"c", b"d", b"e", b"last"];
        let mut v = ScrollView::new(r, &lines);
        let mut px = [0; 80 * 38];
        let mut c = Canvas::new(&mut px, 80).unwrap();
        v.key(K_UP);
        assert_eq!(v.top(), 0);
        v.key(K_DOWN);
        assert_eq!(v.top(), 1);
        v.wheel(i32::MAX);
        v.key(K_DOWN);
        assert_eq!(v.top(), 4);
        for want in [[b"e".as_slice(), b"last"], [b"d", b"e"]] {
            v.draw(&mut c, true);
            if v.top() == 4 {
                assert_eq!((c.get(1, 16), c.get(75, 34)), (FOCUS, DIM));
            }
            let mut expected = [FIELD; 80 * 38];
            let mut e = Canvas::new(&mut expected, 80).unwrap();
            for (row, text) in want.iter().enumerate() {
                e.text(PAD, PAD + row as i64 * ROW, text, 8, FG);
            }
            for y in 3..35 {
                for x in 3..74 {
                    assert_eq!(c.get(x, y), e.get(x, y), "row {} at {x},{y}", v.top());
                }
            }
            v.key(K_UP);
        }
        v.wheel(i32::MIN);
        assert_eq!(v.top(), 0);
        v.wheel(1);
        assert_eq!(v.top(), WHEEL_ROWS);
        v.layout(r, &lines[..3]);
        assert_eq!(v.top(), 1);
        v.layout(r, &[]);
        v.key(K_DOWN);
        v.wheel(1);
        assert!(!v.focusable());
        assert_eq!(v.top(), 0);
        v.draw(&mut c, true);
        assert_eq!(count(&c, FG) + count(&c, FOCUS) + count(&c, DIM), 0);
        v.layout(r, &lines[..2]);
        assert!(!v.focusable());
        v.layout(Rect::new(0, 0, 80, 21), &lines);
        assert!(!v.focusable());
    }

    #[test]
    fn slider_keys_drag_and_focus() {
        let r = Rect::new(0, 0, 96, 24);
        let mut s = Slider::new(r, -2, 2, -9);
        let mut px = [0; 96 * 24];
        let mut c = Canvas::new(&mut px, 96).unwrap();
        for (key, want) in [(K_LEFT, -2), (K_UP, -1), (K_RIGHT, 0)] {
            s.key(key);
            assert_eq!(s.value(), want);
        }
        s.draw(&mut c, true);
        assert_eq!((c.get(1, 12), c.get(48, 12)), (FOCUS, FG));
        s.drag(i64::MAX);
        s.key(K_RIGHT);
        assert_eq!(s.value(), 2);
        s.key(K_DOWN);
        assert_eq!(s.value(), 1);
        s.drag(i64::MIN);
        assert_eq!(s.value(), -2);
        s.drag(48);
        assert_eq!(s.value(), 0);
        let mut full = Slider::new(r, i32::MIN, i32::MAX, 0);
        full.drag(88);
        full.key(K_UP);
        assert_eq!(full.value(), i32::MAX);
        full.drag(8);
        full.key(K_LEFT);
        assert_eq!(full.value(), i32::MIN);
        assert!(!Slider::new(r, 2, 1, 0).focusable());
        s.r = Rect::new(0, 0, 15, 24);
        s.drag(99);
        s.key(K_RIGHT);
        assert_eq!(s.value(), 0);
    }

    #[test]
    fn progress_clamps_and_clears_old_fill() {
        let mut px = [0; 106 * 10];
        let mut c = Canvas::new(&mut px, 106).unwrap();
        let r = Rect::new(0, 0, 106, 10);
        for (done, total, width) in [
            (1, 4, 25),
            (i32::MAX, 4, 100),
            (-1, 4, 0),
            (1, 0, 0),
            (1, -1, 0),
        ] {
            progress(&mut c, r, 4, 4);
            assert_eq!(count(&c, FOCUS), 400);
            progress(&mut c, r, done, total);
            assert_eq!(count(&c, FOCUS), width * 4);
        }
    }

    #[test]
    fn tooltip_dismissal_is_sticky() {
        let mut help = Tooltip::default();
        let mut px = [0; 80 * 24];
        let mut c = Canvas::new(&mut px, 80).unwrap();
        let r = Rect::new(0, 0, 80, 24);
        for (focus, cancel) in [(Some(1), false), (None, false), (Some(0), true)] {
            help.show(0);
            help.update(Some(0), false);
            help.draw(&mut c, r, b"Help");
            assert!(count(&c, FG) > 0);
            help.update(focus, cancel);
            help.update(Some(0), false);
            c.fill(r, BG);
            help.draw(&mut c, r, b"Help");
            assert!(!help.visible());
            assert_eq!(count(&c, BG), 80 * 24);
        }
    }

    #[test]
    fn multiline_wraps_and_clips_to_complete_cells() {
        let mut px = [0; 32 * 80];
        let mut expected = px;
        let mut c = Canvas::new(&mut px, 32).unwrap();
        let mut e = Canvas::new(&mut expected, 32).unwrap();
        multiline(
            &mut c,
            Rect::new(4, 3, 19, 4 * LINE + 7),
            b"ABC\r\n\nDE\nF",
            FG,
        );
        e.mono(4, 3, b"AB", 2, FG);
        e.mono(4, 3 + LINE, b"C", 2, FG);
        e.mono(4, 3 + 3 * LINE, b"DE", 2, FG);
        multiline(&mut c, Rect::new(0, 0, CELL - 1, 80), b"X", FG);
        assert!(count(&c, FG) > 0);
        assert_eq!(px, expected);
    }

    #[test]
    fn check_box_activation_and_focus() {
        let mut check = CheckBox {
            r: Rect::new(1, 1, 48, 24),
            checked: false,
        };
        check.key(K_RIGHT);
        assert!(!check.click(49, 1));
        assert!(!check.checked);
        check.key(32);
        assert!(check.checked);
        check.key(10);
        assert!(!check.checked);
        assert!(check.click(48, 24));
        let mut px = [0; 50 * 26];
        let mut c = Canvas::new(&mut px, 50).unwrap();
        check.draw(&mut c, b"long label", true);
        assert_eq!((c.get(2, 12), c.get(13, 13)), (FOCUS, FOCUS));
        assert!(check.click(1, 1));
        check.draw(&mut c, b"long label", false);
        assert_eq!((c.get(2, 12), c.get(13, 13)), (BG, FIELD));
        assert_eq!(c.get(49, 12), 0);
    }

    #[test]
    fn choice_focus_requires_room_for_every_cell() {
        let mut check = CheckBox {
            r: Rect::new(0, 0, 35, 22),
            checked: false,
        };
        assert!(check.focusable());
        check.r = Rect::new(0, 0, 34, 22);
        check.key(32);
        assert!(!check.click(0, 0));
        assert!(!check.checked);
        for (kind, w, h) in [(ChoiceKind::Radio, 35, 22), (ChoiceKind::Tabs, 14, 24)] {
            let full = Rect::new(0, 0, 2 * w, h);
            let mut group = Choice::new(full, kind, &[]);
            let stops = |g: &Choice| [true, g.focusable(), check.focusable(), true];
            assert_eq!(next_focus(0, &stops(&group), false), 3);
            group.set_items(&[b"A", b"B"]);
            group.key(K_RIGHT);
            assert_eq!(group.selected(), Some(1));
            for rect in [
                Rect::new(0, 0, 1, h),
                Rect::new(0, 0, 2 * w - 1, h),
                Rect::new(0, 0, 2 * w, h - 1),
            ] {
                group.r = rect;
                assert_eq!(next_focus(0, &stops(&group), false), 3);
                assert_eq!(next_focus(3, &stops(&group), true), 0);
                group.key(K_LEFT);
                assert!(!group.click(0, 0));
                assert_eq!(group.selected(), Some(1));
                let mut px = [0; 70 * 24];
                let mut canvas = Canvas::new(&mut px, 70).unwrap();
                group.draw(&mut canvas, true);
                assert_eq!(count(&canvas, FOCUS), 0);
            }
            group.r = full;
            assert_eq!(next_focus(0, &stops(&group), false), 1);
            assert_eq!(next_focus(3, &stops(&group), true), 1);
            let mut px = [0; 70 * 24];
            let mut canvas = Canvas::new(&mut px, 70).unwrap();
            group.draw(&mut canvas, true);
            assert_eq!(canvas.get(w as usize + 1, 10), FOCUS);
            assert!(group.click(w - 1, 0));
            assert_eq!(group.selected(), Some(0));
        }
    }

    #[test]
    fn choice_edges_focus_and_replacement() {
        for kind in [ChoiceKind::Radio, ChoiceKind::Tabs] {
            let mut group = Choice::new(Rect::new(1, 1, 101, 24), kind, &[b"One", b"Two"]);
            group.key(K_LEFT);
            assert_eq!(group.selected(), Some(0));
            group.key(K_RIGHT);
            group.key(K_DOWN);
            assert_eq!(group.selected(), Some(1));
            assert!(!group.click(102, 1));
            assert!(!group.click(1, 25));
            assert_eq!(group.selected(), Some(1));
            group.key(K_UP);
            assert_eq!(group.selected(), Some(0));
            assert!(group.click(52, 1));
            assert_eq!(group.selected(), Some(1));
            let mut px = [0; 104 * 26];
            let mut c = Canvas::new(&mut px, 104).unwrap();
            group.draw(&mut c, true);
            assert_eq!((c.get(1, 10), c.get(53, 10)), (EDGE, FOCUS));
            if kind == ChoiceKind::Tabs {
                assert_eq!((c.get(8, 20), c.get(60, 20)), (BG, FG));
            } else {
                assert_eq!((c.get(13, 13), c.get(64, 13)), (FIELD, FOCUS));
            }
            group.draw(&mut c, false);
            assert_eq!(
                (c.get(52, 10), c.get(53, 10)),
                (
                    EDGE,
                    if kind == ChoiceKind::Tabs {
                        SEL_IDLE
                    } else {
                        BG
                    }
                )
            );
            assert_eq!(c.get(102, 10), 0);
            assert!(group.click(51, 24));
            assert_eq!(group.selected(), Some(0));
            group.select(usize::MAX);
            assert_eq!(group.selected(), Some(1));
            group.set_items(&[b"Only"]);
            assert_eq!(group.selected(), Some(0));
            group.set_items(&[]);
            group.key(K_DOWN);
            assert!(!group.click(1, 1));
            assert_eq!(group.selected(), None);
            group.draw(&mut c, true);
            group.set_items(&[b"long label"]);
            group.r = Rect::new(-30, -21, 40, 24);
            let mut tiny = [0; 16 * 8];
            let mut canvas = Canvas::new(&mut tiny, 16).unwrap();
            group.draw(&mut canvas, true);
            assert_eq!(canvas.get(8, 1), FOCUS);
            assert_eq!(canvas.get(10, 0), 0);
            assert_eq!(canvas.get(0, 3), 0);
        }
    }

    #[test]
    fn menu_focus_bounds_and_cancel() {
        let trigger = Rect::new(2, 2, 96, 24);
        for kind in [MenuKind::DropDown, MenuKind::Commands, MenuKind::Context] {
            for (r, items) in [
                (trigger, vec![]),
                (Rect::new(0, 0, 37, 22), vec![b"A".to_vec()]),
                (Rect::new(0, 0, 38, 21), vec![b"A".to_vec()]),
                (Rect::new(0, 0, 2049, 24), vec![b"A".to_vec()]),
            ] {
                let mut menu = Menu::new(r, kind, items);
                assert!(!menu.focusable());
                assert_eq!(menu.open_key(10), None);
                assert_eq!(menu.open_press(2, 2, 1), None);
                assert_eq!(menu.open_press(2, 2, 2), None);
                assert_eq!(menu.highlighted(), None);
                let mut px = [0; 100 * 28];
                let mut c = Canvas::new(&mut px, 100).unwrap();
                menu.draw(&mut c, b"Empty", true);
                assert_eq!(count(&c, FOCUS), 0);
            }
            let mut menu = Menu::new(trigger, kind, vec![b"A".to_vec(), b"B".to_vec()]);
            let initial = (kind == MenuKind::DropDown).then_some(0);
            assert!(menu.focusable());
            let mut px = [0; 100 * 40];
            let mut c = Canvas::new(&mut px, 100).unwrap();
            menu.draw(&mut c, b"Menu", true);
            assert_eq!(c.get(3, 12), FOCUS);
            assert_eq!(menu.open_key(K_LEFT), None);
            assert_eq!(menu.open_key(32), Some(Rect::new(2, 26, 96, 38)));
            assert_eq!(menu.open_key(10), None);
            menu.draw(&mut c, b"Menu", true);
            assert_eq!(c.get(3, 12), BG);
            menu.key(K_UP);
            assert_eq!(menu.highlighted(), Some(0));
            menu.key(K_DOWN);
            menu.key(K_DOWN);
            assert_eq!(menu.highlighted(), Some(1));
            assert_eq!(menu.selected(), initial);
            let mut child = [0; 100 * 40];
            let mut c = Canvas::new(&mut child, 100).unwrap();
            menu.draw_child(&mut c);
            assert_eq!(
                (c.get(1, 12), c.get(80, 20), c.get(96, 20)),
                (FOCUS, SEL, 0)
            );
            assert_eq!(menu.key(27), None);
            assert_eq!(menu.highlighted(), None);
            assert_eq!(menu.key(10), None);
            assert_eq!(menu.click(4, 20), None);
            assert_eq!(menu.selected(), initial);
            menu.open_key(K_DOWN);
            assert_eq!(menu.highlighted(), Some(0));
            menu.key(K_DOWN);
            assert_eq!(menu.key(10), Some(1));
            assert_eq!(menu.key(10), None);
            let saved = (kind == MenuKind::DropDown).then_some(1);
            assert_eq!(menu.selected(), saved);
            menu.open_key(10);
            assert_eq!(menu.highlighted(), Some(saved.unwrap_or(0)));
            menu.key(K_UP);
            menu.dismiss();
            assert_eq!(menu.selected(), saved);
            assert_eq!(menu.highlighted(), None);
        }
    }

    #[test]
    fn menu_press_origin_scroll_and_edges() {
        for kind in [MenuKind::DropDown, MenuKind::Commands, MenuKind::Context] {
            let mut menu = Menu::new(Rect::new(4, 5, 38, 22), kind, vec![vec![b'A']; 10]);
            let context = kind == MenuKind::Context;
            let button = if context { 2 } else { 1 };
            assert_eq!(menu.open_press(42, 5, button), None);
            assert_eq!(menu.open_press(4, 27, button), None);
            assert_eq!(menu.open_press(41, 26, 3 - button), None);
            let (x, y) = if context { (41, 26) } else { (4, 27) };
            assert_eq!(
                menu.open_press(41, 26, button),
                Some(Rect::new(x, y, 38, 134))
            );
            menu.wheel(i32::MAX);
            assert_eq!(menu.highlighted(), Some(2));
            menu.wheel(i32::MIN);
            assert_eq!(menu.click(3, 3), Some(0));
            menu.wheel(1);
            assert_eq!(menu.highlighted(), None);
            menu.open_key(10);
            for _ in 0..12 {
                menu.key(K_DOWN);
            }
            for (x, y) in [(2, 3), (32, 3), (3, 2), (3, 131), (i64::MAX, i64::MIN)] {
                assert_eq!(menu.click(x, y), None);
                assert_eq!(menu.highlighted(), Some(9));
            }
            assert_eq!(menu.click(31, 130), Some(9));
            assert_eq!(menu.click(31, 130), None);
            menu.open_key(10);
            menu.wheel(i32::MAX);
            assert_eq!(menu.click(31, 130), Some(9));
            menu.open_key(10);
            menu.key(9);
            assert_eq!(menu.highlighted(), None);
            menu.open_key(10);
            for _ in 0..10 {
                menu.key(K_UP);
            }
            assert_eq!(menu.click(3, 3), Some(0));
        }
    }

    fn count(c: &Canvas, colour: u32) -> usize {
        let (w, h) = (c.s.width(), c.s.height());
        (0..h)
            .flat_map(|y| c.s.row(y, 0, w))
            .filter(|&&p| p == colour)
            .count()
    }

    fn typed(f: &mut TextField, s: &[u8]) {
        for &b in s {
            f.key(u32::from(b), 0);
        }
    }

    #[test]
    fn canvas_clips_every_write() {
        assert!(Canvas::new(&mut [0; 10], 3).is_none());
        assert!(Canvas::new(&mut [0; 10], 0).is_none());
        let mut px = vec![0u32; 20 * 10];
        let mut c = Canvas::new(&mut px, 20).unwrap();
        c.fill(Rect::new(-5, -5, 10, 10), 1);
        assert_eq!(count(&c, 1), 25);
        c.fill(Rect::new(15, 8, i64::MAX, i64::MAX), 2);
        assert_eq!(count(&c, 2), 10);
        c.fill(Rect::new(i64::MAX, i64::MIN, 4, 4), 3);
        c.fill(Rect::new(3, 3, -4, 4), 3);
        assert_eq!(count(&c, 3), 0);
        // Text and widgets hanging off every side stay inside.
        c.text(-4, -4, b"WWWWWW", 6, 4);
        c.text(16, 6, b"WW", 2, 4);
        assert!(count(&c, 4) > 0);
        button(&mut c, Rect::new(-30, 5, 100, 30), b"OK", true, true);
        assert_eq!((c.s.width(), c.s.height()), (20, 10));
        // Extreme rectangles and positions neither overflow nor draw.
        let mut px = vec![0u32; 20 * 10];
        let mut c = Canvas::new(&mut px, 20).unwrap();
        for r in [
            Rect::new(i64::MAX - 3, 0, 100, 10),
            Rect::new(i64::MIN, i64::MIN, i64::MAX, 5),
        ] {
            button(&mut c, r, b"OK", true, true);
            c.outline(r, i64::MAX, 5);
            List::new(r, vec![b"a".to_vec(); 9]).draw(&mut c, true);
            let mut f = TextField::new(r, 4);
            f.insert(b"abcd");
            f.key(u32::from(b'a'), CTRL);
            f.draw(&mut c, true);
        }
        c.text(i64::MAX, i64::MIN, b"W", 1, 5);
        assert!(px.iter().all(|&p| p == 0));
        // A short field or button draws no text over its neighbours.
        let mut px = vec![0u32; 40 * 20];
        let mut c = Canvas::new(&mut px, 40).unwrap();
        button(&mut c, Rect::new(0, 10, 40, 4), b"WW", false, true);
        let mut f = TextField::new(Rect::new(0, 10, 40, 4), 4);
        f.insert(b"WW");
        f.draw(&mut c, true);
        assert!(px[..40 * 10].iter().all(|&p| p == 0));
    }

    #[test]
    fn edge_cases() {
        // One row: keys stay on it, Enter returns it.
        let mut l = List::new(Rect::new(0, 0, 60, 16), vec![b"x".to_vec()]);
        l.key(K_DOWN);
        l.key(K_UP);
        assert_eq!(l.key(u32::from(b' ')), Some(0));
        assert_eq!(l.click(10, 4), Some(0));
        // Ctrl+Alt and Super chords are no shortcut and type or edit nothing.
        let mut f = TextField::new(Rect::new(0, 0, 60, 14), 8);
        assert_eq!(f.key(u32::from(b'v'), CTRL | ALT), Edit::None);
        assert_eq!(f.key(u32::from(b'a'), CTRL | ALT), Edit::None);
        assert_eq!(f.key(u32::from(b'v'), CTRL | SUPER), Edit::None);
        assert_eq!(f.key(u32::from(b'x'), SUPER), Edit::None);
        assert_eq!(f.text(), b"");
        f.insert(b"ab");
        assert_eq!(f.key(8, SUPER), Edit::None);
        assert_eq!(f.key(K_LEFT, SUPER), Edit::None);
        assert_eq!(f.text(), b"ab");
        let mut f = TextField::new(Rect::new(0, 0, 60, 14), 8);
        // Select all on empty text selects nothing.
        f.key(u32::from(b'a'), CTRL);
        assert!(f.selection().is_empty());
        assert_eq!(f.key(u32::from(b'x'), CTRL), Edit::None);
        // A cut at the end, then its deletion.
        typed(&mut f, b"abc");
        f.key(K_LEFT, SHIFT);
        assert_eq!(f.key(u32::from(b'x'), CTRL), Edit::Cut(b"c".to_vec()));
        f.delete_selection();
        assert_eq!((f.text(), f.cursor()), (&b"ab"[..], 2));
        // Without Shift, an arrow collapses a selection to its edge.
        f.key(u32::from(b'a'), CTRL);
        f.key(K_LEFT, 0);
        assert_eq!((f.cursor(), f.selection().is_empty()), (0, true));
        f.key(u32::from(b'a'), CTRL);
        f.key(K_RIGHT, 0);
        assert_eq!((f.cursor(), f.selection().is_empty()), (2, true));
        // A paste of control bytes alone keeps the selection.
        f.key(u32::from(b'a'), CTRL);
        assert!(!f.insert(b"\n\x01"));
        assert_eq!(f.selected(), b"ab");
        // Pointer positions at the far ends of i64 neither overflow nor select.
        let mut g = TextField::new(Rect::new(0, 0, 60, 14), 8);
        g.insert(b"abc");
        g.pointer(5, 5, 1);
        g.pointer(i64::MIN, 5, 1);
        g.pointer(i64::MAX, 5, 1);
        assert_eq!(g.selected(), b"abc");
        // A current index past the end wraps.
        assert_eq!(next_focus(usize::MAX, &[true, true, true], false), 1);
        assert_eq!(next_focus(usize::MAX, &[true, true, true], true), 2);
    }

    #[test]
    fn ctrl_keys_as_the_window_service_decodes_them() {
        // Ctrl down, C, Ctrl up, as klib::win's decoder queues them: the letter with CTRL.
        let mut k = crate::win::Keys::default();
        assert_eq!(k.scan(0x1D).next(), None);
        let (code, mods) = k.scan(0x2E).next().unwrap();
        let mut f = TextField::new(Rect::new(0, 0, 60, 14), 8);
        f.insert(b"ab");
        f.key(u32::from(b'a'), CTRL);
        assert_eq!(f.key(code, mods), Edit::Copy(b"ab".to_vec()));
    }

    #[test]
    fn text_matches_the_font() {
        // Without a `Look`: the 8x8 font, centred in the line.
        let mut px = vec![0u32; 16 * 16];
        let mut c = Canvas::new(&mut px, 16).unwrap();
        c.text(0, 0, b"AB", 1, 7);
        let g = crate::font::FONT[b'A' as usize];
        for y in 0..16 {
            for x in 0..16 {
                let lit = x < 8 && (4..12).contains(&y) && (g >> ((y - 4) * 8 + x)) & 1 != 0;
                assert_eq!(c.get(x, y) == 7, lit, "{x},{y}");
            }
        }
    }

    #[test]
    fn focus_indicator_differs_in_shape() {
        let r = Rect::new(2, 2, 40, 14);
        let mut a = vec![0u32; 48 * 20];
        let mut b = vec![0u32; 48 * 20];
        button(&mut Canvas::new(&mut a, 48).unwrap(), r, b"Go", true, true);
        button(&mut Canvas::new(&mut b, 48).unwrap(), r, b"Go", false, true);
        // The second ring of pixels is outline only with the focus.
        let ring = |px: &[u32]| px[3 * 48 + 3];
        assert_eq!(ring(&a), FOCUS);
        assert_eq!(ring(&b), BG);
        assert_eq!(a[2 * 48 + 2], FOCUS);
        assert_eq!(b[2 * 48 + 2], EDGE);
        // Disabled text is grey, enabled text is not.
        let mut d = vec![0u32; 48 * 20];
        button(
            &mut Canvas::new(&mut d, 48).unwrap(),
            r,
            b"Go",
            false,
            false,
        );
        assert!(d.contains(&DIM) && !d.contains(&FG));
        assert!(b.contains(&FG) && !b.contains(&DIM));
    }

    #[test]
    fn focus_order_skips_disabled() {
        let en = [true, false, true, true];
        assert_eq!(next_focus(0, &en, false), 2);
        assert_eq!(next_focus(3, &en, false), 0);
        assert_eq!(next_focus(0, &en, true), 3);
        assert_eq!(next_focus(2, &en, true), 0);
        assert_eq!(next_focus(1, &[false, true], false), 1);
        assert_eq!(next_focus(0, &[], false), 0);
        assert!(activates(u32::from(b'\n')) && activates(32) && !activates(u32::from(b'a')));
    }

    #[test]
    fn list_keys_scroll_and_clicks() {
        // Room for 3 rows: 54 - 6 = 48.
        let items: Vec<Vec<u8>> = (0..5u8).map(|i| vec![b'a' + i]).collect();
        let mut l = List::new(Rect::new(0, 0, 60, 54), items);
        assert_eq!(l.selected(), Some(0));
        assert_eq!(l.key(K_UP), None);
        assert_eq!(l.selected(), Some(0));
        for _ in 0..3 {
            l.key(K_DOWN);
        }
        assert_eq!((l.selected(), l.top), (Some(3), 1));
        for _ in 0..9 {
            l.key(K_DOWN);
        }
        assert_eq!((l.selected(), l.top), (Some(4), 2));
        assert_eq!(l.key(u32::from(b'\n')), Some(4));
        // The rows shown are 2, 3 and 4: a click on the first shown selects 2.
        assert_eq!(l.click(10, 4), Some(2));
        assert_eq!(l.click(10, 1), None);
        assert_eq!(l.click(70, 4), None);
        l.key(K_UP);
        l.key(K_UP);
        assert_eq!((l.selected(), l.top), (Some(0), 0));
        // Fewer rows cut the selection; none shows the empty state.
        l.select(4);
        l.set_items(vec![b"x".to_vec(), b"y".to_vec()]);
        assert_eq!(l.selected(), Some(1));
        l.set_items(Vec::new());
        assert_eq!((l.selected(), l.key(u32::from(b'\n'))), (None, None));
        assert_eq!(l.click(10, 4), None);
        // The wheel scrolls the rows within the list and keeps the selection (GUI9).
        let items: Vec<Vec<u8>> = (0..10u8).map(|i| vec![b'a' + i]).collect();
        l.set_items(items);
        l.wheel(1);
        assert_eq!((l.selected(), l.top), (Some(0), 3));
        l.set_items(vec![b"updated".to_vec(); 10]);
        assert_eq!((l.selected(), l.top), (Some(0), 3));
        assert_eq!(l.click(10, 4), Some(3));
        l.wheel(5);
        assert_eq!(l.top, 7);
        l.wheel(-1);
        assert_eq!(l.top, 4);
        l.wheel(-9);
        assert_eq!(l.top, 0);
        l.set_items(Vec::new());
        l.wheel(1);
        assert_eq!(l.top, 0);
        let mut px = vec![0u32; 60 * 54];
        let mut c = Canvas::new(&mut px, 60).unwrap();
        l.draw(&mut c, true);
        assert!(px.contains(&DIM));
    }

    #[test]
    fn list_draw_marks_selection_and_scroll() {
        let items: Vec<Vec<u8>> = (0..6u8).map(|i| vec![b'0' + i]).collect();
        let mut l = List::new(Rect::new(0, 0, 60, 54), items);
        l.select(1);
        let mut px = vec![0u32; 60 * 54];
        l.draw(&mut Canvas::new(&mut px, 60).unwrap(), true);
        // Row 1 is the selected one, from y 19 on; the thumb is at the right edge.
        assert_eq!(px[20 * 60 + 4], SEL);
        assert_eq!(px[4 * 60 + 4], FIELD);
        assert_eq!(px[4 * 60 + 55], EDGE);
        l.draw(&mut Canvas::new(&mut px, 60).unwrap(), false);
        assert_eq!(px[20 * 60 + 4], SEL_IDLE);
    }

    #[test]
    fn text_field_editing_and_selection() {
        let mut f = TextField::new(Rect::new(0, 0, 60, 14), 8);
        typed(&mut f, b"hello");
        assert_eq!((f.text(), f.cursor()), (&b"hello"[..], 5));
        f.key(K_LEFT, SHIFT);
        f.key(K_LEFT, SHIFT);
        assert_eq!(f.selected(), b"lo");
        assert_eq!(f.key(u32::from(b'c'), CTRL), Edit::Copy(b"lo".to_vec()));
        assert_eq!(
            f.key(u32::from(b'X'), CTRL | SHIFT),
            Edit::Cut(b"lo".to_vec())
        );
        assert_eq!(f.text(), b"hello", "a cut deletes only when told");
        assert!(f.delete_selection());
        assert_eq!(f.text(), b"hel");
        // No selection: copy and cut do nothing.
        assert_eq!(f.key(u32::from(b'c'), CTRL), Edit::None);
        assert_eq!(f.key(u32::from(b'x'), CTRL), Edit::None);
        assert_eq!(f.key(u32::from(b'v'), CTRL), Edit::Paste);
        // Paste replaces the selection, keeps printable bytes and the length bound.
        f.key(u32::from(b'a'), CTRL);
        assert_eq!(f.selected(), b"hel");
        assert!(f.insert(b"ab\x01\ncdefghijk"));
        assert_eq!((f.text(), f.cursor()), (&b"abcdefgh"[..], 8));
        assert_eq!(f.key(u32::from(b'z'), 0), Edit::None);
        assert!(!f.insert(b"z"));
        // Backspace, moves that collapse the selection, Alt and Enter.
        assert_eq!(f.key(8, 0), Edit::Changed);
        assert_eq!(f.text(), b"abcdefg");
        f.key(K_LEFT, 0);
        f.key(K_RIGHT, SHIFT);
        assert_eq!(f.selected(), b"g");
        f.key(K_LEFT, 0);
        assert!(f.selection().is_empty());
        assert_eq!(f.key(u32::from(b'q'), ALT), Edit::None);
        assert_eq!(f.key(10, 0), Edit::Enter);
        let mut e = TextField::new(Rect::new(0, 0, 60, 14), 8);
        assert_eq!(e.key(8, 0), Edit::None);
        assert_eq!(e.key(K_LEFT, 0), Edit::None);
    }

    #[test]
    fn text_field_scrolls_and_pointer_selects() {
        // 40 wide: 4 columns inside the outline.
        let mut f = TextField::new(Rect::new(10, 0, 40, 14), 32);
        typed(&mut f, b"abcdefgh");
        assert_eq!(f.scroll, 5);
        f.key(K_LEFT, 0);
        f.key(K_LEFT, 0);
        f.key(K_LEFT, 0);
        f.key(K_LEFT, 0);
        assert_eq!((f.cursor(), f.scroll), (4, 4));
        // Press at column 1 (byte 5), drag to column 3 (byte 7).
        f.pointer(10 + 3 + 9, 5, 1);
        assert_eq!(f.cursor(), 5);
        f.pointer(10 + 3 + 25, 5, 1);
        assert_eq!(f.selected(), b"fg");
        f.pointer(0, 5, 0);
        assert_eq!(f.selected(), b"fg", "a release keeps the selection");
        // A press outside, then a drag across the field, changes nothing.
        f.pointer(0, 5, 1);
        f.pointer(10 + 3 + 1, 5, 1);
        f.pointer(10 + 3 + 17, 5, 1);
        assert_eq!(f.selected(), b"fg");
        f.pointer(10 + 3 + 17, 5, 0);
        f.pointer(10 + 3 + 17, 5, 1);
        assert_eq!((f.cursor(), f.selected()), (6, &b""[..]));
        f.key(K_LEFT, SHIFT);
        let mut px = vec![0u32; 60 * 14];
        f.draw(&mut Canvas::new(&mut px, 60).unwrap(), true);
        assert!(px.contains(&SEL) && px.contains(&FOCUS));
        f.draw(&mut Canvas::new(&mut px, 60).unwrap(), false);
        assert!(!px.contains(&FOCUS));
    }
}
