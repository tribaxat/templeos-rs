//! The application drawer (GUI19, docs/AD12-Shell.md#application-drawer-gui19): an overlay
//! over the desk with a search field and a grid of tiles, drawn by the window service, so no
//! application draws into it. The rule (filtering, selection, scrolling) is here; its keys,
//! presses and drawing are `Desk`'s.
use super::*;
use crate::ui::{Edit, TextField};

/// What a tile does when chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Pick {
    /// Queues this launcher entry: a name, or an application and a file joined by NUL.
    Launch(Vec<u8>),
    /// Shows the key list (GUI23).
    Keys,
    /// Empties the recent projects (GUI56).
    ClearRecent,
    /// Opens the power menu (GUI20).
    Power,
}

/// Bytes the search field holds.
pub(super) const QUERY_MAX: usize = 32;
/// The text shown when the search matches nothing.
pub const NO_MATCH: &[u8] = b"No applications match";
/// The field's top and height, and the grid's top, in logical pixels.
const FIELD_Y: i64 = 16;
const FIELD_H: i64 = 28;
pub(super) const GRID_Y: i64 = 60;
/// A tile, its icon square and the widest grid.
pub(super) const TILE_W: i64 = 96;
pub(super) const TILE_H: i64 = 84;
const ICON: i64 = 48;
/// Cells of a name under its icon: `TILE_W / look::CELL`, so `Task manager` fits.
const NAME_COLS: usize = 12;
const MAX_COLS: i64 = 8;
/// Recent launches remembered: as many as the scan can list.
const RECENT_MAX: usize = crate::app::APP_DIRS;

/// The grid on a desk of `w` by `h` logical pixels above the panel: its left edge, columns and
/// rows that fit, each at least one.
pub(super) fn grid(w: i64, h: i64) -> (i64, usize, usize) {
    let cols = ((w - 32) / TILE_W).clamp(1, MAX_COLS);
    let rows = ((h - GRID_Y - 8) / TILE_H).max(1);
    let n = |v: i64| usize::try_from(v).unwrap_or(1);
    (((w - cols * TILE_W) / 2).max(0), n(cols), n(rows))
}

/// The open drawer as `Desk::drawer_view` gives it.
pub type View<'a> = (&'a [u8], usize, Option<&'a [u8]>);

/// Whether `label` holds `query` anywhere, ignoring ASCII case.
pub(super) fn matches(label: &[u8], query: &[u8]) -> bool {
    query.is_empty()
        || label
            .windows(query.len())
            .any(|w| w.eq_ignore_ascii_case(query))
}

pub(super) struct Drawer {
    /// Every entry as label and action, in the order shown with an empty field.
    entries: Vec<(Vec<u8>, Pick)>,
    pub(super) field: TextField,
    /// Indices into `entries` that match the field.
    shown: Vec<usize>,
    /// The selected index into `shown`, and the first row drawn.
    sel: usize,
    top: usize,
    /// Applications by last launch, most recent first.
    recent: Vec<Vec<u8>>,
}

impl Drawer {
    /// A closed drawer for a desk `w` logical pixels wide.
    pub(super) fn new(w: i64) -> Drawer {
        let fw = (w - 32).clamp(1, 400);
        Drawer {
            entries: Vec::new(),
            field: TextField::new(Rect::new((w - fw) / 2, FIELD_Y, fw, FIELD_H), QUERY_MAX),
            shown: Vec::new(),
            sel: 0,
            top: 0,
            recent: Vec::new(),
        }
    }

    pub(super) fn query(&self) -> &[u8] {
        self.field.text()
    }

    /// The labels that match the field, in order.
    pub(super) fn shown(&self) -> impl Iterator<Item = &[u8]> {
        self.shown.iter().map(|&i| &self.entries[i].0[..])
    }

    pub(super) fn count(&self) -> usize {
        self.shown.len()
    }

    /// The selected index into the shown entries, `None` when nothing matches.
    pub(super) fn selected(&self) -> Option<usize> {
        (self.sel < self.shown.len()).then_some(self.sel)
    }

    pub(super) fn top(&self) -> usize {
        self.top
    }

    pub(super) fn icon_target(&self, i: usize) -> Option<&[u8]> {
        match self.pick(i)? {
            Pick::Launch(entry) => entry.split(|&b| b == 0).next(),
            _ => None,
        }
    }

    /// The shown entry `i`'s action.
    pub(super) fn pick(&self, i: usize) -> Option<&Pick> {
        self.shown.get(i).map(|&e| &self.entries[e].1)
    }

    /// The applications last launched, most recent first.
    pub(super) fn recent(&self) -> &[Vec<u8>] {
        &self.recent
    }

    /// Records a launch of application `name`: it moves to the front of the recent ones.
    pub(super) fn note(&mut self, name: &[u8]) {
        self.recent.retain(|r| r != name);
        self.recent.insert(0, name.to_vec());
        self.recent.truncate(RECENT_MAX);
    }

    /// Replaces the entries after an install, a removal or a launch; the field stays, the
    /// selection stays on the same index cut to the new list.
    pub(super) fn set_entries(&mut self, entries: Vec<(Vec<u8>, Pick)>, rows: (usize, usize)) {
        self.entries = entries;
        self.filter();
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
        self.top = self.top.min(self.last_top(rows));
        self.keep(rows);
    }

    /// An empty field, the first entry selected, the first row at the top.
    pub(super) fn open(&mut self) {
        self.field = TextField::new(self.field.r, QUERY_MAX);
        self.filter();
        self.sel = 0;
        self.top = 0;
    }

    /// The entries that hold the field's text; one whose whole label it is comes first, so a
    /// typed name and Enter launch that name.
    fn filter(&mut self) {
        let q = self.field.text();
        self.shown = (0..self.entries.len())
            .filter(|&i| matches(&self.entries[i].0, q))
            .collect();
        let whole = |&i: &usize| !(self.entries[i].0.eq_ignore_ascii_case(q));
        self.shown.sort_by_key(whole);
    }

    /// A key for the field: typing filters at once and selects the first match; whether the
    /// text changed.
    pub(super) fn type_key(&mut self, code: u32, mods: u32) -> bool {
        if self.field.key(code, mods) != Edit::Changed {
            return false;
        }
        self.filter();
        self.sel = 0;
        self.top = 0;
        true
    }

    /// The first row that can be at the top on a grid of `(cols, rows)`.
    fn last_top(&self, (cols, rows): (usize, usize)) -> usize {
        self.shown.len().div_ceil(cols).saturating_sub(rows)
    }

    /// Scrolls so that the selection's row is drawn.
    fn keep(&mut self, (cols, rows): (usize, usize)) {
        let row = self.sel / cols;
        if row < self.top {
            self.top = row;
        } else if row >= self.top + rows {
            self.top = row + 1 - rows;
        }
    }

    /// An arrow on a grid of `(cols, rows)`: Left and Right go on across the row ends, Up and
    /// Down by a row, Down from above a shorter last row to its last tile; the ends stop it.
    pub(super) fn step(&mut self, code: u32, (cols, rows): (usize, usize)) {
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        let s = self.sel;
        self.sel = match code {
            K_LEFT => s.saturating_sub(1),
            K_RIGHT => (s + 1).min(n - 1),
            K_UP if s >= cols => s - cols,
            K_DOWN if s + cols < n => s + cols,
            K_DOWN if s / cols < (n - 1) / cols => n - 1,
            _ => s,
        };
        self.keep((cols, rows));
    }

    /// Steps of the wheel move the rows shown; a selection scrolled out moves in its column to
    /// the nearest row shown, so Enter never launches a tile the user cannot see.
    pub(super) fn wheel(&mut self, dz: i32, (cols, rows): (usize, usize)) {
        self.top = ui::wheel_top(self.top, dz, self.last_top((cols, rows)));
        if let Some(last) = self.shown.len().checked_sub(1) {
            let row = (self.sel / cols).clamp(self.top, self.top + rows - 1);
            self.sel = (row * cols + self.sel % cols).min(last);
        }
    }

    /// The shown entry under `(x, y)` on a desk of `w` by `h`, if a tile is there.
    pub(super) fn hit(&self, x: i64, y: i64, w: i64, h: i64) -> Option<usize> {
        let (gx, cols, rows) = grid(w, h);
        let (cx, cy) = (x - gx, y - GRID_Y);
        if cx < 0 || cy < 0 || cx >= cols as i64 * TILE_W || cy >= rows as i64 * TILE_H {
            return None;
        }
        let n = |v: i64| usize::try_from(v).unwrap_or(0);
        let i = (self.top + n(cy / TILE_H)) * cols + n(cx / TILE_W);
        (i < self.shown.len()).then_some(i)
    }
}

impl Desk {
    /// The open drawer's search text, how many entries match it and the first of them.
    pub fn drawer_view(&self) -> Option<View<'_>> {
        (self.chrome == Some(Chrome::Launcher)).then(|| {
            (
                self.drawer.query(),
                self.drawer.count(),
                self.drawer.shown().next(),
            )
        })
    }

    /// The drawer's columns and rows on this desk.
    pub(super) fn drawer_grid(&self) -> (usize, usize) {
        let (_, cols, rows) = drawer::grid(self.w, self.h - PANEL);
        (cols, rows)
    }

    /// The drawer's entries: the applications, most recently launched first, the recent
    /// projects (GUI56), then the system actions and, with recent projects, the row that
    /// clears them. Settings is an action only when no application of that name is listed.
    pub(super) fn refresh_launcher(&mut self) {
        let mut rows: Vec<(Vec<u8>, Pick)> = Vec::new();
        let recent = self
            .drawer
            .recent()
            .iter()
            .filter(|r| self.apps.contains(r));
        let rest = self
            .apps
            .iter()
            .filter(|a| !self.drawer.recent().contains(a));
        for a in recent.chain(rest) {
            rows.push((a.clone(), Pick::Launch(a.clone())));
        }
        for (a, p) in self.panel.recent() {
            let label = [&p[..], b" (", &a[..], b")"].concat();
            rows.push((label, Pick::Launch([&a[..], b"\0", &p[..]].concat())));
        }
        if !self.apps.iter().any(|a| a == SETTINGS) {
            rows.push((b"Settings".to_vec(), Pick::Launch(SETTINGS.to_vec())));
        }
        rows.push((b"Task manager".to_vec(), Pick::Launch(TASKS.to_vec())));
        rows.push((b"Key list".to_vec(), Pick::Keys));
        rows.push((b"Power".to_vec(), Pick::Power));
        if !self.panel.recent().is_empty() {
            rows.push((CLEAR_RECENT.to_vec(), Pick::ClearRecent));
        }
        let grid = self.drawer_grid();
        self.drawer.set_entries(rows, grid);
    }

    /// Does the drawer's shown entry `i`: queues a launch and leaves the shell, shows the key
    /// list, or clears the recent projects.
    pub(super) fn launch(&mut self, i: usize) {
        match self.drawer.pick(i).cloned() {
            Some(Pick::Launch(entry)) => self.open_app(entry),
            Some(Pick::Keys) => self.set_chrome(Some(Chrome::Keys)),
            Some(Pick::Power) => self.toggle_power(),
            Some(Pick::ClearRecent) => {
                self.clear_recent();
                self.set_chrome(None);
            }
            None => {}
        }
    }

    /// The context menu of the drawer's shown entry `i` (GUI56): an application's or a
    /// recent project's; a system action has none.
    pub(super) fn launcher_menu(&mut self, i: usize) {
        let Some(Pick::Launch(e)) = self.drawer.pick(i).cloned() else {
            return;
        };
        let x = 4;
        match e.iter().position(|&c| c == 0) {
            Some(nul) => self.open_menu(e[..nul].to_vec(), None, Some(e[nul + 1..].to_vec()), x),
            None if self.apps.contains(&e) => self.open_menu(e, None, None, x),
            None => {}
        }
    }

    /// A key while the drawer is open. Esc clears the field, or with it empty closes the
    /// drawer; Enter launches the selected entry and Shift+Enter opens its context menu; the
    /// arrows move the selection; other keys edit the field.
    pub(super) fn drawer_key(&mut self, code: u32, mods: u32) {
        let grid = self.drawer_grid();
        match code {
            0x1B if self.drawer.query().is_empty() => return self.set_chrome(None),
            0x1B => self.drawer.open(),
            0x0A if mods & SHIFT != 0 => {
                if let Some(i) = self.drawer.selected() {
                    self.launcher_menu(i);
                }
                return;
            }
            0x0A => {
                if let Some(i) = self.drawer.selected() {
                    self.launch(i);
                }
                return;
            }
            K_UP | K_DOWN | K_LEFT | K_RIGHT => self.drawer.step(code, grid),
            _ => {
                self.drawer.type_key(code, mods);
            }
        }
        self.damage_shell();
    }

    /// A press while the drawer is open, at `(px, py)` above the panel: a tile launches with the
    /// left button or opens its menu with the right one; the field keeps the drawer; any other
    /// place closes it.
    pub(super) fn drawer_press(&mut self, px: i64, py: i64, pressed: u32) {
        match self.drawer.hit(px, py, self.w, self.h - PANEL) {
            Some(i) if pressed == 1 => self.launch(i),
            Some(i) if pressed == 2 => self.launcher_menu(i),
            Some(_) => {}
            None if self.drawer.field.r.contains(px, py) => {}
            None => self.set_chrome(None),
        }
    }

    /// Draws the open drawer: the overlay, the field, the visible tiles and, without any,
    /// `NO_MATCH`.
    pub(super) fn draw_drawer(&self, s: &mut Surface, look: &mut Look) {
        let k = self.scale as i64;
        let (w, h) = (self.w, self.h - PANEL);
        s.fill(0, 0, w * k, h * k, ui::pal().bg);
        self.draw_box(s, look, (0, 0, w, GRID_Y), |c| {
            self.drawer.field.draw(c, true);
        });
        let (gx, cols, rows) = drawer::grid(w, h);
        if self.drawer.count() == 0 {
            let tw = NO_MATCH.len() as i64 * look::CELL + 16;
            self.draw_box(s, look, ((w - tw) / 2, GRID_Y + 8, tw, LINE), |c| {
                c.text(8, 0, NO_MATCH, NO_MATCH.len(), ui::pal().dim);
            });
            return;
        }
        let first = self.drawer.top() * cols;
        let visible = self
            .drawer
            .shown()
            .enumerate()
            .skip(first)
            .take(cols * rows);
        for (i, label) in visible {
            let (col, row) = ((i % cols) as i64, (i / cols - self.drawer.top()) as i64);
            let at = (gx + col * TILE_W, GRID_Y + row * TILE_H, TILE_W, TILE_H);
            let sel = self.drawer.selected() == Some(i);
            let target = self.drawer.icon_target(i);
            self.draw_box(s, look, at, |c| draw_tile(self, c, label, target, sel));
        }
    }
}

/// Keep the original initial for applications without artwork.
fn draw_tile(d: &Desk, c: &mut Canvas, label: &[u8], target: Option<&[u8]>, selected: bool) {
    let pal = ui::pal();
    if selected {
        c.round(Rect::new(2, 2, TILE_W - 4, TILE_H - 4), 6, pal.sel);
    }
    if !target.is_some_and(|name| d.app_icon(c.pixels(), name, (TILE_W - 32) / 2, 14, 32)) {
        let ix = (TILE_W - ICON) / 2;
        c.round(Rect::new(ix, 6, ICON, ICON), 8, pal.focus);
        let letter = [label.first().map_or(b'?', u8::to_ascii_uppercase)];
        c.mono(
            ix + (ICON - look::CELL) / 2,
            6 + (ICON - LINE) / 2,
            &letter,
            1,
            pal.bg,
        );
    }
    let tw = (label.len().min(NAME_COLS) as i64) * look::CELL;
    c.mono((TILE_W - tw) / 2, 6 + ICON + 6, label, NAME_COLS, pal.fg);
}
