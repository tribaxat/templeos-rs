//! The modern profile's window service without the hardware (AD11, docs/AD11-Windows.md): the
//! windows with their content, stacking order and focus, the keyboard and pointer rules that
//! switch, move and resize them, each window's bounded event queue, and the composition of the
//! damaged area onto a `display::Surface`, with the desktop shell of AD12 (docs/AD12-Shell.md):
//! the panel, the launcher and the agent button (the agent panel's launch, else a placeholder,
//! docs/AD15-Agent.md), drawn with `klib::ui` and the anti-aliased text and rounded shapes of
//! `klib::look` (docs/AD12-Look.md). Geometry is
//! in logical pixels; the screen shows each one as `scale` by `scale` pixels
//! (`display::ui_scale`). The kernel owns the devices, the handles, the processes and the
//! installed applications; a window here is a slot index and an owner id.
use crate::date::Calendar;
use crate::display::{self, Area, Surface};
use crate::kbd::{Glyph, Layout};
use crate::look::{self, Face, LINE, Look};
use crate::pins::{self, Panel};
use crate::sys::{E_EXIST, E_INVAL, E_LIMIT, WS_CHILD, WS_MENU, WS_MODAL};
use crate::ui::{self, Canvas, List, Rect};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

pub const SHOT_LIMIT: usize = 9999;

/// Files and directories share one RedSea namespace. Only exact four-digit
/// names count. A populated directory costs one pass and a fixed-size bitmap.
pub fn screenshot_name(entries: &[Vec<Vec<u8>>; 2]) -> Option<alloc::string::String> {
    let mut used = alloc::vec![false; SHOT_LIMIT + 1];
    for name in entries.iter().flatten() {
        if let Some(digits) = name
            .strip_prefix(b"Shot")
            .and_then(|n| n.strip_suffix(b".PPM"))
            && digits.len() == 4
            && digits.iter().all(u8::is_ascii_digit)
        {
            let n = digits.iter().fold(0, |n, b| 10 * n + usize::from(b - b'0'));
            used[n] = true;
        }
    }
    (1..=SHOT_LIMIT)
        .find(|&n| !used[n])
        .map(|n| alloc::format!("Shot{n:04}.PPM"))
}

/// Windows on the desk, all owners together.
pub const MAX_WINDOWS: usize = 16;
/// Windows one owner may have.
pub const PER_OWNER: usize = 4;
/// The largest content width or height, in logical pixels.
pub const MAX_SIDE: usize = 2048;
/// Content pixels of all windows together: 16 MiB of `u32`.
pub const MAX_PIXELS: usize = 4 << 20;
/// The smallest content a resize leaves.
pub const MIN_W: usize = 16;
pub const MIN_H: usize = 8;
/// Events a window queues before new ones are dropped and counted.
pub const QUEUE: usize = 64;
/// The frame: a border on the left, right and bottom, and a title bar on top.
pub const BORDER: i64 = 3;
pub const TITLE: i64 = 24;
/// Logical pixels a keyboard move or resize takes.
pub const STEP: i64 = 8;
/// The pointer's shapes lie within this many logical pixels left of and above the pointer and
/// `2 * POINTER` right of and below it: the arrow from the pointer, the others around it.
const POINTER: i64 = 8;
/// How far along a frame's edge from a corner a press resizes both sides (GUI8).
const CORNER: i64 = 16;
/// Milliseconds an event waits unread before the pointer over its window shows `Cursor::Busy`.
pub const BUSY_MS: u64 = 1000;
/// Milliseconds a `Close` waits unread before its window is marked not responding, after which
/// a second close request ends its process (GUI4).
pub const HANG_MS: u64 = 5000;
/// What the title bar and the task button add to the title of a window marked so.
const HUNG: &[u8] = b" (not responding)";
/// The edges of a frame a press resizes (GUI8).
const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const TOP: u8 = 4;
const BOTTOM: u8 = 8;
/// The rounded corners of a frame, and the shadow around it, 2 pixels lower.
const RADIUS: i64 = 8;
const SHADOW: i64 = 8;
/// Bytes of a window's title at most (GUI1).
pub const TITLE_MAX: usize = 64;
/// Bytes of an event record (`Event::record`).
pub const EVENT_SIZE: usize = 16;
/// The close button at the right of a title bar (GUI3): its side, and its gap to the frame's
/// right edge and top.
const CLOSE: i64 = 18;
const CLOSE_GAP: i64 = 3;
/// Milliseconds and logical pixels within which a second press on a title bar is a double
/// click (GUI5).
const DOUBLE_MS: u64 = 500;
const DOUBLE_PX: i64 = 4;

/// Modifier bits and key codes beyond ASCII of a key event.
pub use crate::keys::K_F4;
use crate::keys::K_PRINT;
/// The name of a key as the key list shows it, such as `Alt+Shift+Tab`.
pub use crate::keys::name as key_name;
pub use crate::ui::{ALT, CTRL, K_DOWN, K_LEFT, K_RIGHT, K_UP, SHIFT, SUPER};

/// What a global key does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    /// Opens the launcher, or closes it when open.
    Launcher,
    /// Gives the keyboard focus to the panel's `Apps` button.
    Panel,
    /// Preview the next window in focus order.
    NextWindow,
    /// Preview the preceding window in focus order.
    PrevWindow,
    /// Moves the focused window by this many logical pixels.
    Move(i64, i64),
    /// Resizes the focused window by this many logical pixels.
    Grow(i64, i64),
    /// Asks the focused window to close: queues `Event::Close` (GUI3).
    Close,
    /// Maximises the focused window, or restores it when maximised (GUI5).
    Maximise,
    SnapLeft,
    SnapRight,
    /// Minimises the focused window; the focus passes to the next window (GUI6).
    Minimise,
    /// Shows the list of these keys, or hides it when shown (GUI23).
    Keys,
    Screenshot,
    WindowShot,
    /// Queues a launch of the task manager `TASKS` (GUI27).
    TaskManager,
    /// Queues a launch of this application (GUI55).
    Open(&'static [u8]),
    /// Does what the panel's Agent button does (GUI55).
    Agent,
    Workspace(u8),
    SendTo(u8),
}

impl Act {
    /// What the key list shows for the action.
    pub fn label(self) -> &'static [u8] {
        match self {
            Act::Launcher => b"Open or close the launcher",
            Act::Panel => b"Focus the panel",
            Act::NextWindow => b"Next window",
            Act::PrevWindow => b"Previous window",
            Act::Move(dx, _) if dx < 0 => b"Move window left",
            Act::Move(dx, _) if dx > 0 => b"Move window right",
            Act::Move(_, dy) if dy < 0 => b"Move window up",
            Act::Move(..) => b"Move window down",
            Act::Grow(dx, _) if dx < 0 => b"Make window narrower",
            Act::Grow(dx, _) if dx > 0 => b"Make window wider",
            Act::Grow(_, dy) if dy < 0 => b"Make window shorter",
            Act::Grow(..) => b"Make window taller",
            Act::Close => b"Ask window to close",
            Act::Maximise => b"Maximise or restore window",
            Act::SnapLeft => b"Snap window left",
            Act::SnapRight => b"Snap window right",
            Act::Minimise => b"Minimise window",
            Act::Keys => b"Show or hide this list",
            Act::Screenshot => b"Save screen",
            Act::WindowShot => b"Save focused window",
            Act::TaskManager => b"Open the task manager",
            Act::Open(TERMINAL) => b"Open the terminal",
            Act::Open(FILES) => b"Open files",
            Act::Open(SETTINGS) => b"Open settings",
            Act::Open(_) => b"Open an application",
            Act::Agent => b"Open the agent",
            Act::Workspace(n) => match n {
                1 => b"Switch to workspace 1",
                2 => b"Switch to workspace 2",
                3 => b"Switch to workspace 3",
                _ => b"Switch to workspace 4",
            },
            Act::SendTo(n) => match n {
                1 => b"Move to workspace 1",
                2 => b"Move to workspace 2",
                3 => b"Move to workspace 3",
                _ => b"Move to workspace 4",
            },
        }
    }
}

/// The applications of Super+Enter, Super+E and Super+I (D30 interaction guide).
const TERMINAL: &[u8] = b"Term";
const FILES: &[u8] = b"Files";
const SETTINGS: &[u8] = b"Settings";

/// The desk's global keys as (modifiers, code, action). A key whose modifiers of `SHIFT`,
/// `CTRL`, `ALT` and `SUPER` are exactly these does the action and reaches neither the shell
/// nor a window. Super binds the window keys (D23); the Alt keys of AD11 and AD12 stay.
pub const GLOBAL_KEYS: &[(u32, u32, Act)] = &[
    (SUPER, 0x20, Act::Launcher),
    (ALT, 0x20, Act::Launcher),
    (ALT, 0x70, Act::Panel),
    (ALT, 9, Act::NextWindow),
    (ALT | SHIFT, 9, Act::PrevWindow),
    (ALT, K_LEFT, Act::Move(-STEP, 0)),
    (ALT, K_RIGHT, Act::Move(STEP, 0)),
    (ALT, K_UP, Act::Move(0, -STEP)),
    (ALT, K_DOWN, Act::Move(0, STEP)),
    (ALT | SHIFT, K_LEFT, Act::Grow(-STEP, 0)),
    (ALT | SHIFT, K_RIGHT, Act::Grow(STEP, 0)),
    (ALT | SHIFT, K_UP, Act::Grow(0, -STEP)),
    (ALT | SHIFT, K_DOWN, Act::Grow(0, STEP)),
    (SUPER, 0x77, Act::Close), // Super+W
    (ALT, K_F4, Act::Close),
    (SUPER, K_UP, Act::Maximise),
    (SUPER, K_LEFT, Act::SnapLeft),
    (SUPER, K_RIGHT, Act::SnapRight),
    (SUPER, K_DOWN, Act::Minimise),
    (SUPER, 0x6B, Act::Keys), // Super+K
    (0, K_PRINT, Act::Screenshot),
    (ALT, K_PRINT, Act::WindowShot),
    (CTRL | SHIFT, 0x1B, Act::TaskManager),
    (SUPER, 10, Act::Open(TERMINAL)),   // Super+Enter
    (SUPER, 0x65, Act::Open(FILES)),    // Super+E
    (SUPER, 0x69, Act::Open(SETTINGS)), // Super+I
    (SUPER, 0x61, Act::Agent),          // Super+A
    (SUPER, 0x31, Act::Workspace(1)),
    (SUPER, 0x32, Act::Workspace(2)),
    (SUPER, 0x33, Act::Workspace(3)),
    (SUPER, 0x34, Act::Workspace(4)),
    (SUPER | SHIFT, 0x31, Act::SendTo(1)),
    (SUPER | SHIFT, 0x32, Act::SendTo(2)),
    (SUPER | SHIFT, 0x33, Act::SendTo(3)),
    (SUPER | SHIFT, 0x34, Act::SendTo(4)),
];

/// Each row of `GLOBAL_KEYS` by its name in `C:/Modern/Keys.TXT` and calls 56 and 57.
pub const KEY_NAMES: &[&[u8]] = &[
    b"launcher",
    b"launcher2",
    b"panel",
    b"next",
    b"previous",
    b"move_left",
    b"move_right",
    b"move_up",
    b"move_down",
    b"narrower",
    b"wider",
    b"shorter",
    b"taller",
    b"close",
    b"close2",
    b"maximise",
    b"snap_left",
    b"snap_right",
    b"minimise",
    b"keys",
    b"screen",
    b"window",
    b"tasks",
    b"terminal",
    b"files",
    b"settings",
    b"agent",
    b"workspace1",
    b"workspace2",
    b"workspace3",
    b"workspace4",
    b"send_to1",
    b"send_to2",
    b"send_to3",
    b"send_to4",
];
pub const KEY_ROWS: usize = 35;
const _: () = assert!(GLOBAL_KEYS.len() == KEY_ROWS && KEY_NAMES.len() == KEY_ROWS);

/// The key of each row of `GLOBAL_KEYS` as the user set it (GUI55). Every key is one row's at
/// most. A key that is not its row's default has Super or Alt, so a key without them, such
/// as a terminal's Ctrl+C, always reaches the focused window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bindings([(u32, u32); KEY_ROWS]);

const UNBOUND: (u32, u32) = (0, 0);
/// Only these rows could already own a shortcut when GUI22 added its defaults.
const PRE_GUI22_ROWS: usize = 27;

fn binding_name(key: (u32, u32)) -> Vec<u8> {
    if key == UNBOUND {
        b"Unbound".to_vec()
    } else {
        key_name(key.0, key.1)
    }
}

impl Default for Bindings {
    fn default() -> Self {
        Bindings(core::array::from_fn(|i| {
            (GLOBAL_KEYS[i].0, GLOBAL_KEYS[i].1)
        }))
    }
}

impl Bindings {
    pub fn row(name: &[u8]) -> Option<usize> {
        KEY_NAMES.iter().position(|&n| n == name)
    }

    /// The key of `row`, as (modifiers, code).
    pub fn key(&self, row: usize) -> (u32, u32) {
        let row = row % KEY_ROWS;
        let key = self.0[row];
        let (mods, code, act) = GLOBAL_KEYS[row];
        // Older rows precede GUI22. Keep a displaced default implicit so freeing
        // the saved shortcut restores it without writing an extra Keys.TXT line.
        if matches!(act, Act::Workspace(_) | Act::SendTo(_))
            && key == (mods, code)
            && self.0[..PRE_GUI22_ROWS].contains(&key)
        {
            UNBOUND
        } else {
            key
        }
    }

    /// The row whose key this is.
    pub fn action(&self, mods: u32, code: u32) -> Option<usize> {
        self.0.iter().position(|&k| k == (mods, code))
    }

    /// Alt+Tab and Alt+Shift+Tab end at the release of Alt, so they stay.
    pub fn fixed(row: usize) -> bool {
        matches!(
            GLOBAL_KEYS.get(row).map(|g| g.2),
            None | Some(Act::NextWindow | Act::PrevWindow)
        )
    }

    /// Whether `row` may take `key`, other rows aside: `E_INVAL` for a fixed row, or a key
    /// other than the row's default that lacks Super or Alt or a name of the key list.
    fn allowed(row: usize, key: (u32, u32)) -> Result<(), i64> {
        let default = Self::default().key(row);
        let name = key_name(key.0, key.1);
        let named = !name.ends_with(b"?") && name.len() <= KEY_COLS;
        if key == default || !Self::fixed(row) && key.0 & (SUPER | ALT) != 0 && named {
            Ok(())
        } else {
            Err(E_INVAL)
        }
    }

    /// Binds `row` to `key`, or to its default for `None`; whether that changed it. `E_EXIST`
    /// when another row has the key, else as `allowed`; an error changes nothing.
    pub fn set(&mut self, row: usize, key: Option<(u32, u32)>) -> Result<bool, i64> {
        if row >= KEY_ROWS {
            return Err(E_INVAL);
        }
        let key = key.unwrap_or(Self::default().0[row]);
        if key == self.key(row) && key != UNBOUND {
            return Ok(false);
        }
        Self::allowed(row, key)?;
        if self.action(key.0, key.1).is_some() {
            return Err(E_EXIST);
        }
        self.0[row] = key;
        Ok(true)
    }

    /// `key.<name>=<key>`, or an empty key for the default; `E_INVAL` otherwise.
    pub fn line(text: &[u8]) -> Result<(usize, Option<(u32, u32)>), i64> {
        let rest = text.strip_prefix(b"key.").ok_or(E_INVAL)?;
        let eq = rest.iter().position(|&c| c == b'=').ok_or(E_INVAL)?;
        let row = Self::row(&rest[..eq]).ok_or(E_INVAL)?;
        match &rest[eq + 1..] {
            [] => Ok((row, None)),
            k => Ok((row, Some(crate::keys::parse(k).ok_or(E_INVAL)?))),
        }
    }

    /// One `key.<name>=<key>` line with LF per row that differs from its default, in row order.
    pub fn encode(&self) -> Vec<u8> {
        let default = Self::default();
        let mut f = Vec::new();
        for (row, &key) in self.0.iter().enumerate() {
            if key != default.0[row] {
                f.extend_from_slice(&Self::text(row, key));
            }
        }
        f
    }

    pub fn text(row: usize, (mods, code): (u32, u32)) -> Vec<u8> {
        let name = KEY_NAMES[row % KEY_ROWS];
        [b"key.", name, b"=", &binding_name((mods, code)), b"\n"].concat()
    }

    /// The lines of `encode`. A line that is cut, unknown, not allowed or not after the
    /// previous row leaves its row at the default. Then any row that shares its key and is
    /// not at its default returns there; defaults never share a key, so this ends.
    pub fn load(body: &[u8]) -> Self {
        let default = Self::default();
        let mut b = default.clone();
        let mut next = 0;
        for l in body.split_inclusive(|&c| c == b'\n') {
            let Some(Ok((row, Some(key)))) = l.strip_suffix(b"\n").map(Self::line) else {
                continue;
            };
            if row >= next && Self::allowed(row, key).is_ok() {
                b.0[row] = key;
                next = row + 1;
            }
        }
        while let Some(row) = (0..KEY_ROWS).find(|&r| {
            b.0[r] != default.0[r] && (0..KEY_ROWS).any(|i| i != r && b.key(i) == b.0[r])
        }) {
            b.0[row] = default.0[row];
        }
        b
    }
}

/// The panel's height at the bottom of the screen.
pub const PANEL: i64 = 28;
/// The first task button's left edge and the step from one task button to the next.
const TASK_X: i64 = 76;
const TASK_W: i64 = 104;
const TASK_MIN: i64 = 80; // 76 pixels and the four-pixel gap
const AGENT_W: i64 = 64;
const CLOCK_W: i64 = 160;
const WORKSPACE_W: i64 = 4 * 24;

/// The panel reserves its last task position for More only when a task would be lost.
struct Tasks {
    step: i64,
    buttons: usize,
    visible: usize,
}

impl Tasks {
    fn fit(width: i64, count: usize) -> Self {
        let room = (width - AGENT_W - 4 - TASK_X).max(0);
        let buttons = count.min((room / TASK_MIN) as usize);
        Self {
            step: (room / buttons.max(1) as i64).min(TASK_W),
            buttons,
            visible: if buttons < count {
                buttons.saturating_sub(1)
            } else {
                count
            },
        }
    }
}

/// A task area entry (GUI56): a pinned application without a window, by its place among the
/// pins, or a top-level window, by its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Pin(usize),
    Task(usize),
}

/// What a context menu row does (GUI56).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Do {
    Open,
    Pin,
    Unpin,
    Left,
    Right,
    Close,
    ClearRecent,
}

impl Do {
    fn label(self) -> &'static [u8] {
        match self {
            Do::Open => b"Open",
            Do::Pin => b"Pin to panel",
            Do::Unpin => b"Unpin",
            Do::Left => b"Move left",
            Do::Right => b"Move right",
            Do::Close => b"Close window",
            Do::ClearRecent => b"Clear recent",
        }
    }
}

/// A context menu's subject: an application, the window it was opened on by id, the recent
/// project's path, and the menu's left edge and rows.
struct PanelMenu {
    app: Vec<u8>,
    window: Option<u32>,
    recent: Option<Vec<u8>>,
    x: i64,
    acts: Vec<Do>,
}

/// A logical rectangle as x, y, width and height.
type Box4 = (i64, i64, i64, i64);

/// The bits of `Desk::store`: the pins and the recent projects wait to be saved.
const STORE_PINS: u8 = 1;
const STORE_RECENT: u8 = 2;

/// The launcher row that clears the recent projects.
const CLEAR_RECENT: &[u8] = b"Clear recent projects";

/// Installed applications the launcher lists.
pub const APPS_MAX: usize = 17;
/// Launches waiting for the session to take them.
pub const LAUNCH_MAX: usize = 4;
/// Bytes of the panel's notice.
pub const NOTICE_MAX: usize = 64;
pub const NOTICE_TITLE: usize = 32;
const LIVE_WARNING: &[u8] = b"Live Eve: changes lost at power-off";
const TOAST_MS: u64 = 5000;
const ALERT_ROW: i64 = LINE * 3 + 8;
const ALERT_HEADER: i64 = 36;

#[derive(Default)]
pub struct NoticeRate(Option<u64>);

struct Notice {
    title: Vec<u8>,
    body: Vec<u8>,
    until: u64,
}

// The card holds two lines. Prefer a space only when the suffix still fits.
const ALERT_COLS: usize = 35;
fn alert_lines(body: &[u8]) -> (&[u8], &[u8]) {
    if body.len() <= ALERT_COLS {
        return (body, &[]);
    }
    if let Some(i) = body[..=ALERT_COLS].iter().rposition(|&b| b == b' ')
        && body.len() - i - 1 <= ALERT_COLS
    {
        return (&body[..i], &body[i + 1..]);
    }
    body.split_at(ALERT_COLS)
}
const LAUNCHER_W: i64 = 200;
/// Rows the launcher shows at once; more scroll.
const LAUNCHER_ROWS: i64 = 8;
/// The launcher's title above its list.
const HEADER: i64 = 22;
const AGENT_BOX: (i64, i64) = (260, 92);
/// The installed agent panel (AD15, docs/AD15-Agent.md): `Agent` queues its launch.
pub const AGENT_PANEL: &[u8] = b"AgentPanel";
/// The installed task manager (GUI27): Ctrl+Shift+Esc queues its launch; the launcher does not
/// list it, so it takes none of the `APPS_MAX` rows.
pub const TASKS: &[u8] = b"Tasks";
/// The agent area's text while the panel is not installed (docs/AD12-Shell.md).
pub const AGENT_TEXT: [&[u8]; 3] = [
    b"Agent: not available",
    b"Reason: not installed",
    b"Manual use is unaffected.",
];

/// The shell element with the keyboard focus, which then no window has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chrome {
    Alerts,
    /// Apps, tasks, optional Alerts and clock, then Agent.
    Panel(usize),
    Calendar,
    More,
    Launcher,
    Agent,
    /// The key list of Super+K (GUI23).
    Keys,
    /// A task, pin or launcher row's context menu (GUI56).
    Menu,
}

/// What a window's owner reads from its queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A key pressed while the window had the focus: ASCII or a `K_` code, and the modifiers.
    Key {
        code: u32,
        mods: u32,
    },
    /// The pointer over the content, or anywhere while a press that began in it is held, in
    /// content coordinates, with the buttons held (bit 0 left, 1 right, 2 middle).
    Pointer {
        x: i32,
        y: i32,
        buttons: u32,
    },
    Focus(bool),
    /// The user resized the window; the content is kept from the top left, the rest is black.
    Resize {
        w: u32,
        h: u32,
    },
    /// The user asked to close the window (its close button, Super+W, Alt+F4); the owner
    /// decides what to do, so it may ask about unsaved work first (GUI3).
    Close,
    /// Reread the committed desk settings (GUI28).
    Settings,
    /// Steps of the mouse wheel over the window, at the pointer in content coordinates
    /// (negative over the frame); `dz` is positive toward the user (GUI9).
    Wheel {
        x: i32,
        y: i32,
        dz: i32,
    },
}

impl Event {
    /// The record the kernel copies out: four little-endian `u32`, the kind (1 key, 2 pointer,
    /// 3 focus, 4 resize, 5 close, 6 wheel, 7 settings) and its fields in the order above.
    pub fn record(self) -> [u8; EVENT_SIZE] {
        let f = match self {
            Event::Key { code, mods } => [1, code, mods, 0],
            Event::Pointer { x, y, buttons } => [2, x as u32, y as u32, buttons],
            Event::Focus(on) => [3, on as u32, 0, 0],
            Event::Resize { w, h } => [4, w, h, 0],
            Event::Close => [5, 0, 0, 0],
            Event::Settings => [7, 0, 0, 0],
            Event::Wheel { x, y, dz } => [6, x as u32, y as u32, dz as u32],
        };
        let mut r = [0; EVENT_SIZE];
        for (d, v) in r.as_chunks_mut::<4>().0.iter_mut().zip(f) {
            *d = v.to_le_bytes();
        }
        r
    }
}

/// The pointer's shape (GUI8): an arrow, a resize shape for each pair of opposite edges and
/// corners, a text bar over an application's text area, and a busy mark over a window whose
/// application has left an event unread for `BUSY_MS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Arrow,
    /// Left or right edge.
    Ew,
    /// Top or bottom edge.
    Ns,
    /// Top left or bottom right corner.
    Nwse,
    /// Top right or bottom left corner.
    Nesw,
    Text,
    Busy,
}

impl Cursor {
    /// The shape of a resize of `edges`.
    fn of(edges: u8) -> Cursor {
        match edges {
            0 => Cursor::Arrow,
            LEFT | RIGHT => Cursor::Ew,
            TOP | BOTTOM => Cursor::Ns,
            e if e == LEFT | TOP || e == RIGHT | BOTTOM => Cursor::Nwse,
            _ => Cursor::Nesw,
        }
    }

    /// The drawing, its hot spot, and whether it is drawn transposed or mirrored left to right.
    fn art(self) -> (&'static [&'static [u8]], (i64, i64), bool, bool) {
        match self {
            Cursor::Arrow => (&ARROW, (0, 0), false, false),
            Cursor::Ew => (&EW, (7, 3), false, false),
            Cursor::Ns => (&EW, (7, 3), true, false),
            Cursor::Nwse => (&NWSE, (5, 5), false, false),
            Cursor::Nesw => (&NWSE, (5, 5), false, true),
            Cursor::Text => (&TEXT, (3, 7), false, false),
            Cursor::Busy => (&BUSY, (5, 6), false, false),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QueueKind {
    Press,
    Motion,
    Release,
    Other,
}

#[derive(Clone, Copy)]
struct Restore {
    x: i64,
    y: i64,
    w: usize,
    h: usize,
    maximised: bool,
}

pub struct Window {
    /// Numbered from 1 in creation order; shown in the title bar and the kernel's log.
    pub id: u32,
    pub owner: u32,
    /// Only the root's workspace is consulted, including for a later transient.
    workspace: u8,
    /// Lives with the owned surface, independent of focus and visibility.
    private_modal: bool,
    /// A transient belongs to one top-level window. The pair stays adjacent in z order.
    parent: Option<usize>,
    /// Requested frame displacement from the parent, before the screen clamp.
    offset: (i64, i64),
    kind: u64,
    /// The frame's top left corner.
    pub x: i64,
    pub y: i64,
    /// The content's size.
    pub w: usize,
    pub h: usize,
    px: Vec<u32>,
    queue: VecDeque<(Event, QueueKind)>,
    settings_pending: bool,
    /// Events dropped because the queue was full.
    dropped: u32,
    /// Shown in the title bar and the task button; empty until `Desk::set_title`.
    title: Vec<u8>,
    /// Floating geometry before the first snap or maximise.
    restore: Option<Restore>,
    /// Hidden: not composed and no input, until it takes the focus again (GUI6).
    minimised: bool,
    /// The smallest content a resize leaves, `MIN_W` by `MIN_H` unless the application set
    /// another (GUI8).
    min: (usize, usize),
    /// The part of the content, as x, y, width and height, over which the pointer is a text bar.
    text: (i64, i64, i64, i64),
    /// When the oldest event in the queue was queued, about: for the busy mark.
    since: u64,
    /// When the `Close` in the queue was first queued, unread since (GUI4).
    close_at: Option<u64>,
    /// Marked not responding: the `Close` waited `HANG_MS`, and the frame shows it.
    hung: bool,
    /// The installed application whose process owns it, for its pin (GUI56); empty when unknown.
    app: Vec<u8>,
}

impl Window {
    fn task_label<'a>(&'a self, buf: &'a mut [u8; 32], label: &'a mut [u8; LABEL]) -> &'a [u8] {
        let mut t = self.shown(buf);
        if self.title.is_empty() {
            // The panel's fallback omits the process number.
            t = t.rsplitn(3, |&b| b == b' ').nth(2).unwrap_or(t);
        }
        with_hung(t, self.hung, label)
    }

    /// The title the frame and the task button show: the one set, else `win <id> proc <owner>`.
    fn shown<'a>(&'a self, buf: &'a mut [u8; 32]) -> &'a [u8] {
        if self.title.is_empty() {
            let n = title_text(buf, self.id, self.owner);
            &buf[..n]
        } else {
            &self.title
        }
    }

    /// The frame as x, y, width and height.
    fn outer(&self) -> (i64, i64, i64, i64) {
        let (w, h) = (self.w as i64, self.h as i64);
        (self.x, self.y, w + 2 * BORDER, h + TITLE + BORDER)
    }

    fn contains(&self, (px, py): (i64, i64)) -> bool {
        let (x, y, w, h) = self.outer();
        (x..x + w).contains(&px) && (y..y + h).contains(&py)
    }

    /// The close button at the right of the title bar, on the screen, as x, y, width and height;
    /// none on a frame under three buttons wide, so its title bar can still be grabbed.
    fn close_box(&self) -> Option<(i64, i64, i64, i64)> {
        let (x, y, w, _) = self.outer();
        let bx = x + w - BORDER - CLOSE_GAP - CLOSE;
        (w >= 3 * CLOSE).then_some((bx, y + CLOSE_GAP, CLOSE, CLOSE))
    }

    fn on_close(&self, (px, py): (i64, i64)) -> bool {
        let close = self.close_box();
        close.is_some_and(|(x, y, w, h)| Rect::new(x, y, w, h).contains(px, py))
    }

    /// The maximise button left of the close button (GUI5); none on a frame under four
    /// buttons wide.
    fn max_box(&self) -> Option<(i64, i64, i64, i64)> {
        let (x, y, w, h) = self.close_box()?;
        (self.outer().2 >= 4 * CLOSE).then_some((x - CLOSE, y, w, h))
    }

    fn on_max(&self, (px, py): (i64, i64)) -> bool {
        let max = self.max_box();
        max.is_some_and(|(x, y, w, h)| Rect::new(x, y, w, h).contains(px, py))
    }

    /// Whether the window fills the area above the panel (GUI5), with its earlier geometry
    /// kept to restore.
    pub fn maximised(&self) -> bool {
        self.restore.is_some_and(|r| r.maximised)
    }

    fn save_geometry(&self, maximised: bool) -> Restore {
        if let Some(saved) = self.restore {
            return Restore { maximised, ..saved };
        }
        Restore {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
            maximised,
        }
    }

    /// The minimise button left of the maximise button (GUI6); none on a frame under five
    /// buttons wide.
    fn min_box(&self) -> Option<(i64, i64, i64, i64)> {
        let (x, y, w, h) = self.max_box()?;
        (self.outer().2 >= 5 * CLOSE).then_some((x - CLOSE, y, w, h))
    }

    fn on_min(&self, (px, py): (i64, i64)) -> bool {
        let min = self.min_box();
        min.is_some_and(|(x, y, w, h)| Rect::new(x, y, w, h).contains(px, py))
    }

    /// Whether the window is hidden by a minimise (GUI6).
    pub fn minimised(&self) -> bool {
        self.minimised
    }

    /// The edges a press at the point resizes (GUI8): `LEFT`, `RIGHT` and `BOTTOM` on the
    /// border, `TOP` on the title bar's first `BORDER` rows, and both sides of a corner within
    /// `CORNER` of it along the edge; 0 elsewhere or off the frame. On a frame under
    /// `2 * CORNER` the zones overlap and `LEFT` and `TOP` win.
    fn edges(&self, (px, py): (i64, i64)) -> u8 {
        let (x, y, w, h) = self.outer();
        if !self.contains((px, py)) {
            return 0;
        }
        let side = |p: i64, lo: i64, n: i64, d: i64, (a, b): (u8, u8)| {
            if p < lo + d {
                a
            } else if p >= lo + n - d {
                b
            } else {
                0
            }
        };
        let (ex, ey) = (
            side(px, x, w, BORDER, (LEFT, RIGHT)),
            side(py, y, h, BORDER, (TOP, BOTTOM)),
        );
        match (ex, ey) {
            (0, 0) => 0,
            (0, _) => ey | side(px, x, w, CORNER, (LEFT, RIGHT)),
            (_, 0) => ex | side(py, y, h, CORNER, (TOP, BOTTOM)),
            _ => ex | ey,
        }
    }

    /// Whether the content point `(x, y)` lies in the application's text area.
    fn in_text(&self, (x, y): (i64, i64)) -> bool {
        let (tx, ty, tw, th) = self.text;
        (tx..tx + tw).contains(&x) && (ty..ty + th).contains(&y)
    }

    /// The point relative to the content's top left.
    fn local(&self, (px, py): (i64, i64)) -> (i64, i64) {
        (px - self.x - BORDER, py - self.y - TITLE)
    }

    /// Unread transitions plus one future release per owned button must fit
    /// alongside focus, resize and close. A release alone spends at least one
    /// reservation, so only a report adding buttons can exceed this budget.
    fn transition_fits(&self, buttons: u32) -> bool {
        let needed = 1 + buttons.count_ones() as usize + 3;
        if self.queue.len() + needed <= QUEUE {
            return true;
        }
        let pending = self
            .queue
            .iter()
            .filter(|(_, kind)| matches!(kind, QueueKind::Press | QueueKind::Release))
            .count();
        pending + needed <= QUEUE
    }

    /// Queues `e`. A press keeps its own slot. Subsequent motion with the same buttons
    /// costs one more slot. A wheel event adds its steps to a queued last one.
    /// A resize replaces any queued resize, and a close request replaces any queued one.
    /// Returns whether the event was admitted. Only polling removes a transition.
    fn push(&mut self, e: Event, kind: QueueKind) -> bool {
        if let Event::Pointer { buttons, .. } = e
            && matches!(kind, QueueKind::Press | QueueKind::Release)
            && !self.transition_fits(buttons)
        {
            self.dropped = self.dropped.saturating_add(1);
            return false;
        }
        if let (Event::Pointer { buttons, .. }, Some((last @ Event::Pointer { .. }, prior))) =
            (e, self.queue.back_mut())
            && matches!(last, Event::Pointer { buttons: b, .. } if *b == buttons)
            && *prior == QueueKind::Motion
            && kind == QueueKind::Motion
        {
            *last = e;
            return true;
        }
        if let (
            Event::Wheel { x, y, dz },
            Some(Event::Wheel {
                x: lx,
                y: ly,
                dz: ld,
            }),
        ) = (e, self.queue.back_mut().map(|(event, _)| event))
        {
            (*lx, *ly, *ld) = (x, y, ld.saturating_add(dz));
            return true;
        }
        if matches!(e, Event::Resize { .. } | Event::Close) {
            let kind = core::mem::discriminant(&e);
            self.queue
                .retain(|(q, _)| core::mem::discriminant(q) != kind);
        }
        if self.queue.len() == QUEUE {
            self.dropped = self.dropped.saturating_add(1);
            if kind != QueueKind::Release
                && !matches!(e, Event::Focus(_) | Event::Resize { .. } | Event::Close)
            {
                return false;
            }
            // The transition budget leaves space for the latest window state.
            // Reclaim motion first, then ordinary input, then stale focus.
            let Some((i, _)) = self
                .queue
                .iter()
                .enumerate()
                .filter_map(|(i, entry)| match entry {
                    (_, QueueKind::Motion) => Some((i, 0)),
                    (Event::Key { .. } | Event::Wheel { .. }, _) => Some((i, 1)),
                    (Event::Focus(_), _) => Some((i, 2)),
                    _ => None,
                })
                .min_by_key(|&(_, priority)| priority)
            else {
                return false;
            };
            self.queue.remove(i);
        }
        self.queue.push_back((e, kind));
        true
    }
}

/// A content of `w` by `h` black pixels, or `E_LIMIT` when the heap has no room.
fn content(w: usize, h: usize) -> Result<Vec<u32>, i64> {
    let mut v = Vec::new();
    v.try_reserve_exact(w * h).map_err(|_| E_LIMIT)?;
    v.resize(w * h, 0);
    Ok(v)
}

/// The scan-code decoder of the modern profile: set 1 bytes, as the i8042 translates them, to
/// key presses with their modifiers.
#[derive(Default)]
pub struct Keys {
    e0: bool,
    print: bool,
    /// The modifiers held by the left keys and by the right ones, so releasing one of a pair
    /// keeps the other's bit.
    held: [u32; 2],
    /// The layout of the characters (GUI37), and a dead key's accent waiting for the next key.
    layout: Layout,
    dead: Option<u8>,
}

/// A byte's presses: a dead key's accent the byte released, then its own key.
type Presses = [Option<(u32, u32)>; 2];

impl Keys {
    /// A decoder for `layout`.
    pub fn new(layout: Layout) -> Self {
        Keys {
            layout,
            ..Keys::default()
        }
    }

    /// The key presses of byte `b`: none for a release, a modifier, a key without a code or
    /// a dead key; two when a dead key's accent comes out before the key.
    pub fn scan(&mut self, b: u8) -> impl Iterator<Item = (u32, u32)> + use<> {
        self.scan_with(b, [0; 2], None).into_iter().flatten()
    }

    /// A new layout drops a waiting accent, which the old layout gave.
    fn set_layout(&mut self, layout: Layout) {
        if layout != self.layout {
            (self.layout, self.dead) = (layout, None);
        }
    }

    fn mods(&self) -> u32 {
        self.held[0] | self.held[1]
    }

    fn scan_with(&mut self, b: u8, other: [u32; 2], owners: Option<&mut [[u8; 4]; 2]>) -> Presses {
        if b == 0xFF {
            // The keyboard's overrun code: a release may be lost, so no modifier stays held.
            *self = Keys::new(self.layout);
            if let Some(counts) = owners {
                *counts = Default::default();
            }
            return [None; 2];
        }
        if b == 0xE0 {
            self.e0 = true;
            return [None; 2];
        }
        let e0 = core::mem::take(&mut self.e0);
        let (code, up) = (b & 0x7F, b & 0x80 != 0);
        let m = match code {
            0x2A | 0x36 if e0 => return [None; 2], // the fake shifts around an extended key
            0x2A | 0x36 => SHIFT,
            0x1D => CTRL,
            0x38 => ALT,
            0x5B | 0x5C if e0 => SUPER, // the left and right Windows keys
            _ => 0,
        };
        if m != 0 {
            let right = matches!((e0, code), (_, 0x36 | 0x5C) | (true, 0x1D | 0x38));
            let side = usize::from(right);
            if let Some(counts) = owners {
                // Each USB pipe emits one make and one break per modifier hold, even
                // across repeated reports. PS/2 makes can repeat, so never count them.
                let n = &mut counts[side][m.trailing_zeros() as usize];
                *n = if up {
                    n.saturating_sub(1)
                } else {
                    n.saturating_add(1)
                };
                if up && *n != 0 {
                    return [None; 2];
                }
            }
            let h = &mut self.held[side];
            *h = if up { *h & !m } else { *h | m };
            return [None; 2];
        }
        let mods = self.mods() | other[0] | other[1];
        // Extended Print Screen, or SysRq with Alt. Leave keypad * alone.
        if (e0 && code == 0x37) || (!e0 && code == 0x54) {
            // USB Typists supply independent edges. Only PS/2 repeats makes.
            let held = owners.is_none() && core::mem::replace(&mut self.print, !up);
            return [None, (!up && !held).then_some((K_PRINT, mods))];
        }
        if up {
            return [None; 2];
        }
        let key = match (e0, code) {
            (true, 0x48) => K_UP,
            (true, 0x50) => K_DOWN,
            (true, 0x4B) => K_LEFT,
            (true, 0x4D) => K_RIGHT,
            (true, _) => return [None; 2],
            (false, 0x3E) => K_F4,
            _ => return self.character(code, mods, other),
        };
        [None, Some((key, mods))]
    }

    /// A character key of the layout (GUI37). AltGr is either source’s right Alt in a layout
    /// that has it; on a key with no AltGr character it stays Alt. A dead key waits for the
    /// next character: Space gives the accent alone, Escape drops it, any other character
    /// follows it, and a key without a character (an arrow, an ASCII-less letter) keeps it
    /// waiting. Composed letters outside ASCII need GUI38 (#389). With Ctrl, Alt or the
    /// Windows key held a dead key is its plain accent, so shortcuts work.
    fn character(&mut self, code: u8, mut mods: u32, other: [u32; 2]) -> Presses {
        // Shift+Esc is 0x1C in the original table. Keep the modifier but use
        // the Escape glyph so it also cancels a pending accent (GUI27, GUI37).
        let shift = mods & SHIFT != 0 && code != 0x01;
        let mut glyph = self.layout.glyph(code, shift, false);
        if self.layout.alt_gr() && (self.held[1] | other[1]) & ALT != 0 {
            let third = self.layout.glyph(code, shift, true);
            if third != Glyph::None {
                (glyph, mods) = (third, mods & !ALT | (self.held[0] | other[0]) & ALT);
            }
        }
        let shortcut = mods & (CTRL | ALT | SUPER) != 0;
        let c = match glyph {
            Glyph::Char(c) | Glyph::Dead(c) if shortcut => c,
            Glyph::Char(c) => c,
            Glyph::Dead(a) => {
                return match self.dead.take() {
                    Some(p) => [Some((u32::from(p), 0)), Some((u32::from(a), 0))],
                    None => {
                        self.dead = Some(a);
                        [None; 2]
                    }
                };
            }
            Glyph::None => return [None; 2],
        };
        if !matches!(c, 0x20..=0x7E | b'\t' | b'\n' | 8 | 0x1B) {
            return [None; 2];
        }
        let accent = match self.dead.take() {
            Some(_) if c == 0x1B => None,
            Some(p) if c == b' ' && !shortcut => return [Some((u32::from(p), 0)), None],
            p => p.map(|p| (u32::from(p), 0)),
        };
        [accent, Some((u32::from(c), mods))]
    }
}

enum Capture {
    Screen,
    Window(u32),
}

// PS/2 plus the modern USB driver's four slots of up to seven endpoints each.
const POINTER_SOURCES: usize = 1 + 4 * 7;
type PointerSource = Option<(u64, u8)>;

struct MouseButtons {
    source: PointerSource,
    physical: u32,
    routed: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    /// The title bar, held at this offset from the frame's corner.
    Move {
        slot: usize,
        source: PointerSource,
        origin: (i64, i64),
        moved: bool,
        dx: i64,
        dy: i64,
    },
    /// These edges of the frame (GUI8), pressed at this point with the frame at this place and
    /// the content at this size.
    Resize {
        slot: usize,
        edges: u8,
        at: (i64, i64),
        frame: (i64, i64, i64, i64),
    },
    Content(usize),
}

/// The windows of one screen.
pub struct Desk {
    /// The screen in logical pixels.
    w: i64,
    h: i64,
    scale: usize,
    wins: [Option<Window>; MAX_WINDOWS],
    workspace: u8,
    /// Window ids, not reusable slots. A plain child need not have its parent's focus.
    last_focus: [Option<u32>; 4],
    /// Only focus raises a window, so reading backwards gives MRU order, hidden ones included.
    z: Vec<usize>,
    /// Highlighted slot. Browsing leaves focus and stacking alone until the last Alt goes up.
    switching: Option<usize>,
    focus: Option<usize>,
    ptr: (i64, i64),
    buttons: u32,
    grab: Option<Grab>,
    /// One entry per mouse with any physical button down.
    mice: Vec<MouseButtons>,
    /// Only buttons whose presses the current content grab actually queued.
    owned_buttons: u32,
    /// Content pixels held by all windows.
    pixels: usize,
    next_id: u32,
    /// The logical area to compose again, as x0, y0, x1, y1.
    damage: Option<(i64, i64, i64, i64)>,
    ps2: Keys,
    capture: Option<Capture>,
    usb: Keys,
    // Transfer ring base, unique among live keyboard pipes.
    usb_accent_source: u64,
    usb_owners: [[u8; 4]; 2],
    /// Physical keys consumed by workspace actions until break (PS/2 or USB pipe, E0, scan).
    workspace_presses: Vec<(Option<u64>, bool, u8)>,
    /// See `engaged`.
    engaged: bool,
    chrome: Option<Chrome>,
    /// The window that had the focus before the shell took it, given it back after.
    back: Option<usize>,
    apps: Vec<Vec<u8>>,
    launcher: List,
    more: List,
    launches: VecDeque<Vec<u8>>,
    clock: Option<Calendar>,
    history: VecDeque<Notice>,
    live_session: bool,
    more_had_alerts: bool,
    quiet: bool,
    first_alert: usize,
    /// The faces and shapes the frames and the shell are drawn with.
    look: Look,
    /// The window and button last drawn under the pointer (`hot`).
    drawn_hot: Option<(usize, (i64, i64, i64, i64))>,
    /// Milliseconds as the kernel last gave them (`set_time`).
    now: u64,
    /// The last left press on a title bar: the window, when and where, for a double click.
    click: Option<(usize, u64, (i64, i64))>,
    /// A shell press or cancelled grab reaches no other target before the last release.
    swallow: bool,
    /// Buttons that dismissed a preview or menu stay invisible to a grab until released.
    dismissed: u32,
    /// The pointer's shape as last drawn.
    drawn_cursor: Cursor,
    drawn_snap: Option<(i64, i64, i64, i64)>,
    /// Owners to end, each of a window marked not responding that was asked again to close
    /// (GUI4); the kernel takes them with `take_end`.
    ends: Vec<u32>,
    /// Pointer motion in percent of the mouse's (GUI37), and the hundredths each axis carries.
    speed: Speed,
    /// The global keys as set (GUI55), and the key list's first row shown.
    keys: Bindings,
    keys_top: usize,
    /// The pins and recent projects (GUI56), the files to save (`STORE_PINS`, `STORE_RECENT`),
    /// every installed application, the open context menu and its rows, the windows that
    /// asked for attention by id.
    panel: Panel,
    store: u8,
    installed: Vec<Vec<u8>>,
    directories: Option<Vec<Vec<u8>>>,
    menu: Option<PanelMenu>,
    menu_list: List,
    attention: Vec<u32>,
}

/// Mouse motion scaled by a percentage (GUI37). The remainder of each axis carries to the
/// next report, so slow motion is not lost and a move and its reverse return home.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Speed {
    percent: i64,
    rest: (i64, i64),
}

impl Speed {
    pub fn new(percent: u16) -> Self {
        Speed {
            percent: i64::from(percent),
            rest: (0, 0),
        }
    }

    fn axis(percent: i64, d: i64, rest: &mut i64) -> i64 {
        let total = d.saturating_mul(percent).saturating_add(*rest);
        *rest = total % 100;
        total / 100
    }

    pub fn scale(&mut self, dx: i64, dy: i64) -> (i64, i64) {
        let p = self.percent;
        (
            Self::axis(p, dx, &mut self.rest.0),
            Self::axis(p, dy, &mut self.rest.1),
        )
    }
}

impl Desk {
    /// An empty desk on a screen of `width` by `height` pixels at `scale` (at least 1), with the
    /// pointer in the middle and everything to be drawn.
    pub fn new(width: usize, height: usize, scale: usize) -> Desk {
        let scale = scale.clamp(1, display::MAX_SCALE);
        let (w, h) = ((width / scale) as i64, (height / scale) as i64);
        Desk {
            w,
            h,
            scale,
            wins: Default::default(),
            workspace: 1,
            last_focus: [None; 4],
            z: Vec::with_capacity(MAX_WINDOWS),
            switching: None,
            focus: None,
            ptr: (w / 2, h / 2),
            buttons: 0,
            grab: None,
            mice: Vec::with_capacity(POINTER_SOURCES),
            owned_buttons: 0,
            pixels: 0,
            next_id: 1,
            damage: Some((0, 0, w, h)),
            ps2: Keys::default(),
            capture: None,
            usb: Keys::default(),
            speed: Speed::new(100),
            keys: Bindings::default(),
            keys_top: 0,
            panel: Panel::default(),
            store: 0,
            installed: Vec::new(),
            directories: None,
            menu: None,
            menu_list: List::new(launcher_list(0), Vec::new()),
            attention: Vec::new(),
            usb_accent_source: 0,
            usb_owners: Default::default(),
            workspace_presses: Vec::new(),
            engaged: false,
            chrome: None,
            back: None,
            apps: Vec::new(),
            launcher: List::new(launcher_list(0), Vec::new()),
            more: List::new(launcher_list(0), Vec::new()),
            launches: VecDeque::new(),
            clock: None,
            history: VecDeque::new(),
            live_session: false,
            more_had_alerts: false,
            quiet: false,
            first_alert: 0,
            look: Look::default(),
            drawn_hot: None,
            now: 0,
            click: None,
            swallow: false,
            dismissed: 0,
            drawn_cursor: Cursor::Arrow,
            drawn_snap: None,
            ends: Vec::new(),
        }
    }

    /// The time in milliseconds, for double clicks and waiting events; it only needs to grow.
    pub fn set_time(&mut self, ms: u64) {
        if self
            .history
            .iter()
            .take(3)
            .any(|n| self.now < n.until && n.until <= ms)
        {
            self.damage(self.toast_area());
        }
        self.now = ms;
        self.age();
    }

    /// Marks each window whose `Close` has waited `HANG_MS` unread as not responding, and one
    /// that read it as answering again (GUI4); its frame and task button are drawn again.
    fn age(&mut self) {
        for slot in 0..MAX_WINDOWS {
            let now = self.now;
            let Some(w) = self.wins[slot].as_mut() else {
                continue;
            };
            let hung = w.close_at.is_some_and(|t| now.saturating_sub(t) >= HANG_MS);
            if hung != w.hung {
                w.hung = hung;
                self.title_changed(slot);
            }
        }
    }

    /// Whether the window in `slot` is marked not responding (GUI4).
    pub fn hung(&self, slot: usize) -> bool {
        self.window(slot).is_some_and(|w| w.hung)
    }

    /// Asks `slot` to close (GUI3): queues `Event::Close`, or, when the window is marked not
    /// responding, queues its owner to be ended (GUI4).
    fn request_close(&mut self, slot: usize) {
        match self.window(slot) {
            Some(w) if w.hung => {
                if !self.ends.contains(&w.owner) {
                    self.ends.push(w.owner);
                }
            }
            Some(_) => self.send(slot, Event::Close),
            None => {}
        }
    }

    /// The owner of a window marked not responding that the user asked again to close, which
    /// the kernel ends as `process_cancel` does (GUI4). An owner whose windows all answered
    /// since, by reading their `Close`, is dropped.
    pub fn take_end(&mut self) -> Option<u32> {
        while let Some(o) = self.ends.pop() {
            if self.wins.iter().flatten().any(|w| w.owner == o && w.hung) {
                return Some(o);
            }
        }
        None
    }

    /// Draws with `look` from now on; a new desk draws with the 8x8 font. Everything the desk
    /// draws is rasterized here (`Look::warm`), so that composition only reads it.
    pub fn set_look(&mut self, mut look: Look) {
        let k = self.scale as i64;
        // The frames' corners, and the widgets' (`Canvas::chrome`).
        let [a, b, c] = ui::RADII.map(|r| r * k);
        look.warm(k, &[RADIUS * k, a, b, c]);
        self.look = look;
        self.damage((0, 0, self.w, self.h));
    }

    pub fn window(&self, slot: usize) -> Option<&Window> {
        self.wins.get(slot)?.as_ref()
    }

    /// Handles name ids because a dismissed child can outlive its slot in the handle table.
    pub fn slot(&self, id: u32) -> Option<usize> {
        self.stack().find(|(_, w)| w.id == id).map(|(s, _)| s)
    }

    fn root(&self, s: usize) -> usize {
        self.window(s).and_then(|w| w.parent).unwrap_or(s)
    }

    fn child(&self, parent: usize) -> Option<usize> {
        self.stack()
            .find(|(_, w)| w.parent == Some(parent))
            .map(|(s, _)| s)
    }

    fn target(&self, s: usize) -> usize {
        self.child(s)
            .filter(|&c| self.window(c).is_some_and(|w| w.kind != WS_CHILD))
            .unwrap_or(s)
    }

    /// The windows from the bottom of the stack to the top, with their slots.
    pub fn stack(&self) -> impl Iterator<Item = (usize, &Window)> + Clone {
        self.z.iter().filter_map(|&s| Some((s, self.window(s)?)))
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }

    /// The window id highlighted in the Alt+Tab preview, independent of keyboard focus.
    pub fn preview(&self) -> Option<u32> {
        self.window(self.switching?).map(|w| w.id)
    }

    pub fn chrome(&self) -> Option<Chrome> {
        self.chrome
    }

    pub fn apps(&self) -> &[Vec<u8>] {
        &self.apps
    }

    pub fn notice(&self) -> &[u8] {
        self.history.front().map_or(&[], |n| n.body.as_slice())
    }

    /// Build the launcher rows. Report whether any visible application did not fit.
    pub fn set_apps(&mut self, mut apps: Vec<Vec<u8>>, product: bool) -> bool {
        apps.retain(|a| a != TASKS); // Ctrl+Shift+Esc opens it; it takes no launcher row
        // Keep the product's Agent button reachable even before provisioning.
        if product && !apps.iter().take(APPS_MAX).any(|n| n == AGENT_PANEL) {
            apps.insert(apps.len().min(APPS_MAX - 1), AGENT_PANEL.to_vec());
        }
        let more = apps.len() > APPS_MAX;
        apps.truncate(APPS_MAX);
        self.damage_shell();
        self.apps = apps;
        self.refresh_launcher();
        self.damage_shell();
        more
    }

    /// The launcher's rows: the applications, then the recent projects and, with any, the
    /// row that clears them (GUI56).
    fn refresh_launcher(&mut self) {
        let mut rows = self.apps.clone();
        for (a, p) in self.panel.recent() {
            rows.push([&p[..], b" (", &a[..], b")"].concat());
        }
        if !self.panel.recent().is_empty() {
            rows.push(CLEAR_RECENT.to_vec());
        }
        self.launcher.r = launcher_list(rows.len());
        self.launcher.set_items(rows);
    }

    /// Only validated apps can be pinned. Only a complete directory listing can
    /// prove absence, including when the stores load after the first scan.
    pub fn set_installed(&mut self, apps: &[Vec<u8>], directories: Option<Vec<Vec<u8>>>) {
        self.installed = apps.to_vec();
        self.directories = directories.filter(|dirs| dirs.len() <= crate::app::APP_DIRS);
        self.prune(None);
    }

    /// A committed removal proves only this name is gone, regardless of the last scan.
    pub fn app_removed(&mut self, name: &[u8]) {
        self.installed.retain(|a| a != name);
        self.prune(Some(name));
    }

    fn prune(&mut self, removed: Option<&[u8]>) {
        let dirs = &self.directories;
        let (p, r) = self.panel.retain(|a| match removed {
            Some(name) => a != name,
            None => dirs
                .as_ref()
                .is_none_or(|names| names.iter().any(|n| n == a)),
        });
        self.store |= (u8::from(p) * STORE_PINS) | (u8::from(r) * STORE_RECENT);
        if p && self.chrome == Some(Chrome::More) {
            self.set_chrome(None);
        }
        self.damage_shell();
        self.refresh_launcher();
        self.damage_shell();
    }

    /// Whether the latest scan validated this application.
    fn is_installed(&self, app: &[u8]) -> bool {
        self.installed.iter().any(|a| a == app)
    }

    /// The pins and recent projects as the store gave them at start-up (GUI56); those of
    /// applications no longer installed go, and that is saved.
    pub fn set_panel(&mut self, panel: Panel) {
        self.panel = panel;
        self.prune(None);
    }

    pub fn panel(&self) -> &Panel {
        &self.panel
    }

    /// The next store file to write and its bytes, once per change: the kernel writes it.
    pub fn take_store(&mut self) -> Option<(&'static [u8], Vec<u8>)> {
        if self.store & STORE_PINS != 0 {
            self.store &= !STORE_PINS;
            return Some((pins::PINS, self.panel.encode_pins()));
        }
        if self.store & STORE_RECENT != 0 {
            self.store &= !STORE_RECENT;
            return Some((pins::RECENT, self.panel.encode_recent()));
        }
        None
    }

    /// Names the application of `slot`'s process, which its pin matches (GUI56).
    pub fn set_app(&mut self, slot: usize, app: &[u8]) {
        if let Some(w) = self.wins.get_mut(slot).and_then(Option::as_mut)
            && crate::app::name(app).is_ok()
        {
            w.app = app.to_vec();
            if self.active(slot) {
                self.damage_shell();
            }
        }
    }

    /// `owner` asked for the user's attention, by a notification: its windows without the
    /// focus are marked on their task buttons until they take it (GUI56).
    pub fn attention(&mut self, owner: u32) {
        let focused = self.focus.map(|s| self.root(s));
        let ids: Vec<u32> = self
            .z
            .iter()
            .copied()
            .filter(|&s| self.root(s) == s)
            .filter(|&s| Some(s) != focused)
            .filter_map(|s| self.window(s).filter(|w| w.owner == owner).map(|w| w.id))
            .collect();
        let live: Vec<u32> = self.wins.iter().flatten().map(|w| w.id).collect();
        self.attention.retain(|id| live.contains(id));
        for id in ids {
            if !self.attention.contains(&id) {
                self.attention.push(id);
            }
        }
        self.damage_shell();
    }

    /// Whether the window in `slot` wants attention.
    pub fn wants_attention(&self, slot: usize) -> bool {
        self.window(slot)
            .is_some_and(|w| self.attention.contains(&w.id))
    }

    pub fn set_notice(&mut self, text: &[u8]) {
        if !text.is_empty() {
            self.post(b"Shell", text);
        }
    }

    pub fn notify(&mut self, rate: &mut NoticeRate, title: &[u8], body: &[u8]) -> Result<(), i64> {
        if !(1..=NOTICE_TITLE).contains(&title.len())
            || !(1..=NOTICE_MAX).contains(&body.len())
            || !title.iter().chain(body).all(|b| (32..=126).contains(b))
        {
            return Err(E_INVAL);
        }
        if rate
            .0
            .is_some_and(|last| self.now.saturating_sub(last) < 1000)
        {
            return Err(E_LIMIT);
        }
        rate.0 = Some(self.now);
        self.post(title, body);
        Ok(())
    }

    /// Set at boot, before any windows or notifications.
    pub fn set_live_session(&mut self, live: bool) {
        self.live_session = live;
    }

    /// Called once when regular desktop composition replaces the startup screen.
    pub fn start_toasts(&mut self) {
        for n in self.history.iter_mut().take(3) {
            if n.until != 0 {
                n.until = self.now.saturating_add(TOAST_MS);
            }
        }
        self.damage(self.toast_area());
    }

    pub fn post(&mut self, title: &[u8], body: &[u8]) {
        self.damage_shell();
        let old_buttons = self.layout().buttons;
        self.history.truncate(31);
        self.history.push_front(Notice {
            // Faults use the full application name. notify checks its own smaller limit.
            title: title[..title.len().min(crate::app::NAME_MAX)].to_vec(),
            body: body[..body.len().min(NOTICE_MAX)].to_vec(),
            until: if self.quiet {
                0
            } else {
                self.now.saturating_add(TOAST_MS)
            },
        });
        if self.history.len() == 1 && self.chrome != Some(Chrome::More) {
            self.reconcile_panel(old_buttons, true);
        }
        self.damage(self.toast_area());
        self.damage_shell();
    }

    /// Redraw only on a minute change. The first valid sample reserves a button.
    pub fn set_clock(&mut self, date: Calendar) {
        if self.clock == Some(date) {
            return;
        }
        let old_buttons = self.layout().buttons;
        let agent = self.clock.is_none() && self.chrome == Some(Chrome::Panel(self.agent_index()));
        if self.clock.replace(date).is_none() {
            if agent {
                self.chrome = Some(Chrome::Panel(self.agent_index()));
            } else {
                self.reconcile_panel(old_buttons, false);
            }
        }
        self.damage_shell();
    }

    fn clock_room(&self) -> i64 {
        if self.clock.is_none() {
            0
        } else if self.live_session && self.w < 760 {
            60
        } else {
            CLOCK_W
        }
    }

    // Keep the visible task count and the selected overflow row stable until More closes.
    fn alerts_button(&self) -> bool {
        if self.chrome == Some(Chrome::More) {
            self.more_had_alerts
        } else {
            !self.history.is_empty()
        }
    }
    fn live_warning(&self) -> &'static [u8] {
        // Reserve room for More even on a 640-wide desktop with a clock and Alerts.
        let room = self.w
            - self.clock_room()
            - AGENT_W
            - 4
            - TASK_X
            - TASK_MIN
            - self.alerts_room()
            - WORKSPACE_W;
        if room >= LIVE_WARNING.len() as i64 * look::CELL + 8 {
            LIVE_WARNING
        } else {
            b"Live: changes lost"
        }
    }

    fn alerts_room(&self) -> i64 {
        if self.alerts_button() { 76 } else { 0 }
    }

    fn notice_room(&self) -> i64 {
        let warning = if self.live_session {
            self.live_warning().len() as i64 * look::CELL + 8
        } else {
            0
        };
        warning + self.alerts_room()
    }

    fn toast_area(&self) -> (i64, i64, i64, i64) {
        let h = 3 * ALERT_ROW;
        let bottom = self.h - PANEL - 6;
        if self.chrome == Some(Chrome::Calendar)
            && self.switching.is_none()
            && let Some((x, y, _, _)) = self.popup()
        {
            if y >= h + 6 {
                return (self.w - 308, y - 6 - h, 302, h);
            }
            // Short displays can fit the stack beside the calendar instead.
            return ((x - 308).max(0), bottom - h, 302, h);
        }
        (self.w - 308, bottom - h, 302, h)
    }

    fn alert_rows(&self) -> usize {
        ((self.h - PANEL - ALERT_HEADER - 10) / ALERT_ROW).clamp(1, 8) as usize
    }

    fn scroll_alerts(&mut self, delta: i32) {
        self.first_alert = self
            .first_alert
            .saturating_add_signed(delta as isize)
            .min(self.history.len().saturating_sub(self.alert_rows()));
        self.damage_shell();
    }

    fn silence(&mut self) {
        self.quiet = !self.quiet;
        for n in &mut self.history {
            n.until = 0;
        }
        self.damage_shell();
    }

    /// Removes and returns the oldest launch the launcher queued.
    pub fn take_launch(&mut self) -> Option<Vec<u8>> {
        self.launches.pop_front()
    }

    /// The next launch without removing it.
    pub fn next_launch(&self) -> Option<&[u8]> {
        self.launches.front().map(Vec::as_slice)
    }

    /// One entry per group, most recently focused first, including minimised groups.
    fn mru(&self) -> impl Iterator<Item = usize> + '_ {
        self.z
            .iter()
            .rev()
            .copied()
            .filter(|&s| self.root(s) == s && self.active(s))
    }

    /// All tasks in creation order, including those under More.
    pub fn tasks(&self) -> Vec<(usize, u32)> {
        let mut t: Vec<(usize, u32)> = self
            .mru()
            .filter_map(|s| Some((s, self.window(s)?.id)))
            .collect();
        t.sort_by_key(|&(_, id)| id);
        t
    }

    /// The task area in order (GUI56): each pin with its application's windows in creation
    /// order, or alone without one, then the other windows in creation order. Without pins
    /// this is `tasks`.
    pub fn items(&self) -> Vec<Item> {
        let tasks = self.tasks();
        let mut used = alloc::vec![false; tasks.len()];
        let mut out = Vec::with_capacity(tasks.len() + pins::PINS_MAX);
        for (p, app) in self.panel.pins().iter().enumerate() {
            let before = out.len();
            for (k, &(s, _)) in tasks.iter().enumerate() {
                if !used[k] && self.window(s).is_some_and(|w| &w.app == app) {
                    used[k] = true;
                    out.push(Item::Task(s));
                }
            }
            if out.len() == before {
                out.push(Item::Pin(p));
            }
        }
        let rest = tasks.iter().zip(used).filter(|(_, u)| !u);
        out.extend(rest.map(|(&(s, _), _)| Item::Task(s)));
        out
    }

    /// `items().len()` without allocating: window calls reach `layout` close to the end of a
    /// process's kernel stack.
    fn item_count(&self) -> usize {
        let idle = |p: &&Vec<u8>| {
            !self
                .mru()
                .any(|s| self.window(s).is_some_and(|w| &w.app == *p))
        };
        self.mru().count() + self.panel.pins().iter().filter(idle).count()
    }

    /// An entry's full label: a window's title, else the pinned application's name.
    fn item_label(&self, item: Item) -> Vec<u8> {
        match item {
            Item::Task(s) => self.window(s).map_or(Vec::new(), |w| {
                w.task_label(&mut [0; 32], &mut [0; LABEL]).to_vec()
            }),
            Item::Pin(p) => self.panel.pins().get(p).cloned().unwrap_or_default(),
        }
    }

    fn layout(&self) -> Tasks {
        Tasks::fit(
            self.w - self.clock_room() - self.notice_room() - WORKSPACE_W,
            self.item_count(),
        )
    }

    fn refresh_more(&mut self) {
        if self.chrome == Some(Chrome::More) {
            let labels = self
                .items()
                .into_iter()
                .skip(self.layout().visible)
                .map(|i| self.item_label(i))
                .collect::<Vec<_>>();
            self.more.r = launcher_list(labels.len());
            self.more.set_items(labels);
        }
    }

    /// Focuses a window entry or launches a pinned application.
    fn open_item(&mut self, item: Item) {
        match item {
            Item::Task(s) => self.set_focus(Some(s)),
            Item::Pin(p) => {
                if let Some(app) = self.panel.pins().get(p).cloned() {
                    self.open_app(app);
                }
            }
        }
    }

    /// Queues `entry` and leaves the shell; a notice when the queue is full.
    fn open_app(&mut self, entry: Vec<u8>) {
        if !self.queue_launch(entry) {
            self.set_notice(b"launches are waiting");
        }
        self.set_chrome(None);
    }

    /// Opens the context menu of a task area entry, with its left edge at `x` (GUI56).
    fn item_menu(&mut self, item: Item, x: i64) {
        let (app, window) = match item {
            Item::Pin(p) => (self.panel.pins().get(p).cloned().unwrap_or_default(), None),
            Item::Task(s) => match self.window(s) {
                Some(w) => (w.app.clone(), Some(w.id)),
                None => return,
            },
        };
        self.open_menu(app, window, None, x);
    }

    /// Opens a context menu with the rows its subject allows.
    fn open_menu(&mut self, app: Vec<u8>, window: Option<u32>, recent: Option<Vec<u8>>, x: i64) {
        let mut acts = Vec::new();
        let installed = self.is_installed(&app);
        let pinned = self.panel.pins().contains(&app);
        if installed {
            acts.push(Do::Open);
        }
        if recent.is_some() {
            acts.push(Do::ClearRecent);
        } else if pinned {
            acts.extend([Do::Unpin, Do::Left, Do::Right]);
        } else if installed {
            acts.push(Do::Pin);
        }
        if window.is_some() {
            acts.push(Do::Close);
        }
        if acts.is_empty() {
            return;
        }
        let labels = acts.iter().map(|a| a.label().to_vec()).collect::<Vec<_>>();
        self.menu_list.r = launcher_list(labels.len());
        self.menu_list.set_items(labels);
        self.menu = Some(PanelMenu {
            app,
            window,
            recent,
            x,
            acts,
        });
        if self.chrome == Some(Chrome::Menu) {
            self.chrome = None;
        }
        self.set_chrome(Some(Chrome::Menu));
    }

    /// Does the menu's row `i`, then closes the menu. A subject gone since the menu opened
    /// changes nothing: the pin moves by name and the window closes by id.
    fn menu_do(&mut self, i: usize) {
        let Some(m) = self.menu.take() else { return };
        let Some(&act) = m.acts.get(i) else {
            return self.set_chrome(None);
        };
        let mut store = 0;
        match act {
            Do::Open => match &m.recent {
                // The project opens only while the list still holds it, so a clear or a newer
                // file since the menu opened never opens another one.
                Some(p) if !self.panel.recent().contains(&(m.app.clone(), p.clone())) => {}
                Some(p) => return self.open_app([&m.app[..], b"\0", &p[..]].concat()),
                None => return self.open_app(m.app.clone()),
            },
            // Removed since the menu opened: nothing to pin.
            Do::Pin if !self.is_installed(&m.app) => {}
            Do::Pin => match self.panel.pin(&m.app) {
                Ok(true) => store = STORE_PINS,
                Ok(false) => {}
                Err(E_LIMIT) => self.set_notice(b"the panel holds 8 pins"),
                Err(_) => self.set_notice(b"this window has no application to pin"),
            },
            Do::Unpin => store = u8::from(self.panel.unpin(&m.app)) * STORE_PINS,
            Do::Left | Do::Right => {
                store = u8::from(self.panel.move_pin(&m.app, act == Do::Right)) * STORE_PINS;
            }
            Do::Close => {
                if let Some(s) = m.window.and_then(|id| self.slot(id)) {
                    self.request_close(self.target(s));
                }
            }
            Do::ClearRecent => self.clear_recent(),
        }
        self.store |= store;
        self.set_chrome(None);
    }

    /// Empties the recent projects; queued launches stay.
    fn clear_recent(&mut self) {
        if self.panel.clear_recent() {
            self.store |= STORE_RECENT;
            self.refresh_launcher();
        }
    }

    /// The hover or focus tip: the full label of the task area entry under the pointer, or
    /// with the keyboard focus, in a box above it (GUI56).
    fn tip(&self) -> Option<(Box4, Vec<u8>)> {
        if self.switching.is_some() || self.popup().is_some() {
            return None;
        }
        let layout = self.layout();
        let i = match self.chrome {
            Some(Chrome::Panel(i)) => i,
            None if self.grab.is_none() => {
                let py = self.ptr.1 - (self.h - PANEL);
                (1..=layout.visible)
                    .find(|&i| py >= 0 && self.element(i).contains(self.ptr.0, py))?
            }
            _ => return None,
        };
        if !(1..=layout.visible).contains(&i) {
            return None;
        }
        let label = self.item_label(*self.items().get(i - 1)?);
        let w = (label.len() as i64 * look::CELL + 12).min(self.w);
        let x = self.element(i).parts().0.clamp(0, (self.w - w).max(0));
        let h = LINE + 6;
        Some(((x, self.h - PANEL - 2 - h, w, h), label))
    }

    /// The band above the panel where a tip can be. Damaging it never computes the tip: window
    /// calls and the idle compose reach here close to the end of a process's kernel stack.
    fn damage_tip(&mut self) {
        let h = LINE + 8;
        self.damage((0, self.h - PANEL - h, self.w, h));
    }

    fn agent_index(&self) -> usize {
        self.layout().buttons
            + 1
            + usize::from(self.clock.is_some())
            + usize::from(self.alerts_button())
    }

    /// The panel's element in the panel's own coordinates.
    fn element(&self, i: usize) -> Rect {
        let Tasks { buttons, step, .. } = self.layout();
        if i == 0 {
            Rect::new(4, 4, TASK_X - 12, PANEL - 8)
        } else if i <= buttons {
            Rect::new(TASK_X + (i as i64 - 1) * step, 4, step - 4, PANEL - 8)
        } else if i == buttons + 1 && self.alerts_button() {
            Rect::new(self.w - self.clock_room() - AGENT_W - 80, 4, 72, PANEL - 8)
        } else if i < self.agent_index() {
            Rect::new(
                self.w - 4 - AGENT_W - self.clock_room(),
                4,
                self.clock_room() - 4,
                PANEL - 8,
            )
        } else {
            Rect::new(self.w - 4 - AGENT_W, 4, AGENT_W, PANEL - 8)
        }
    }

    fn workspace_button(&self, n: u8) -> Rect {
        let end = self.w - self.clock_room() - AGENT_W - self.notice_room() - 4;
        Rect::new(end - WORKSPACE_W + i64::from(n - 1) * 24, 4, 21, PANEL - 8)
    }

    fn switch_rows(&self) -> usize {
        let room = self.h - PANEL - 4 - HEADER - 6;
        self.mru().count().min((room / (LINE + 4)).max(1) as usize)
    }

    /// The visible shell popup on the screen, as x, y, width and height.
    fn popup(&self) -> Option<(i64, i64, i64, i64)> {
        let bottom = self.h - PANEL - 4;
        if self.switching.is_some() {
            let w = self.w.min(360);
            let h = HEADER + 6 + (LINE + 4) * self.switch_rows() as i64;
            return Some(((self.w - w) / 2, ((bottom - h) / 2).max(0), w, h));
        }
        match self.chrome? {
            Chrome::Alerts => {
                let h = ALERT_HEADER + ALERT_ROW * self.alert_rows().min(self.history.len()) as i64;
                Some((self.w - 308, bottom - h, 302, h))
            }
            Chrome::More => {
                let h = HEADER + self.more.r.parts().3;
                let x = self.w - self.clock_room() - AGENT_W - 8 - LAUNCHER_W - self.notice_room();
                Some((x.max(0), bottom - h, LAUNCHER_W, h))
            }
            Chrome::Launcher => {
                let h = HEADER + self.launcher.r.parts().3;
                Some((4, bottom - h, LAUNCHER_W, h))
            }
            Chrome::Calendar => Some((self.w - 244, bottom - 196, 240, 196)),
            Chrome::Agent => {
                let (w, h) = AGENT_BOX;
                Some((self.w - w - 4, bottom - h, w, h))
            }
            Chrome::Keys => {
                let (w, h) = keys_box(self.key_rows());
                // On a desk too small for it, cut at the right and bottom, never the left or top.
                Some((((self.w - w) / 2).max(0), ((bottom - h) / 2).max(0), w, h))
            }
            Chrome::Menu => {
                let h = HEADER + self.menu_list.r.parts().3;
                let x = self.menu.as_ref().map_or(0, |m| m.x);
                Some((
                    x.clamp(0, (self.w - LAUNCHER_W).max(0)),
                    bottom - h,
                    LAUNCHER_W,
                    h,
                ))
            }
            Chrome::Panel(_) => None,
        }
    }

    fn damage_shell(&mut self) {
        self.damage((0, self.h - PANEL, self.w, PANEL));
        self.damage_tip();
        // Both sides of a popup transition must repaint the active stack.
        if self.history.front().is_some_and(|n| self.now < n.until) {
            self.damage(self.toast_area());
        }
        if let Some(p) = self.popup() {
            self.damage(p);
        }
    }

    /// Gives the keyboard focus to a shell element, or with `None` back to the window that had
    /// it, else to the top window.
    fn set_chrome(&mut self, c: Option<Chrome>) {
        self.damage_shell();
        match (self.chrome, c) {
            (None, Some(_)) => {
                self.back = self.focus;
                self.chrome = c;
                self.set_focus(None);
            }
            (Some(_), None) => {
                self.chrome = None;
                let back = self.back.take().filter(|&s| self.shown(s));
                self.set_focus(back.or(self.top()));
            }
            _ => self.chrome = c,
        }
        if c == Some(Chrome::Menu) {
            self.menu_list.select(0);
        } else {
            self.menu = None;
        }
        if c == Some(Chrome::Keys) {
            self.keys_top = 0;
        } else if c == Some(Chrome::Launcher) {
            self.launcher.select(0);
        } else if c == Some(Chrome::Alerts) {
            self.first_alert = 0;
        } else if c == Some(Chrome::More) {
            self.more_had_alerts = !self.history.is_empty();
            self.refresh_more();
            self.more.select(0);
        }
        self.damage_shell();
    }

    /// Activates Apps, a task, More, Alerts, the calendar or Agent.
    fn activate(&mut self, i: usize) {
        let layout = self.layout();
        if i == 0 {
            self.set_chrome(Some(Chrome::Launcher));
        } else if i <= layout.visible {
            if let Some(&item) = self.items().get(i - 1) {
                self.open_item(item);
            }
        } else if i <= layout.buttons {
            self.set_chrome(Some(Chrome::More));
        } else if i == layout.buttons + 1 && self.alerts_button() {
            self.set_chrome(Some(Chrome::Alerts));
        } else if i < self.agent_index() {
            self.set_chrome(Some(Chrome::Calendar));
        } else if let Some(p) = self.apps.iter().position(|a| a == AGENT_PANEL) {
            self.launch(p);
        } else {
            self.set_chrome(Some(Chrome::Agent));
        }
    }

    /// Queues the launcher's row `i` for the session and leaves the shell: an application, a
    /// recent project's file or, last, the row that clears the recent projects (GUI56).
    fn launch(&mut self, i: usize) {
        let recent = (self.panel.recent().get(i.wrapping_sub(self.apps.len())))
            .map(|(a, p)| [&a[..], b"\0", &p[..]].concat());
        if let Some(name) = self.apps.get(i).cloned() {
            self.open_app(name);
        } else if let Some(entry) = recent {
            self.open_app(entry);
        } else {
            self.clear_recent();
            self.set_chrome(None);
        }
    }

    /// The context menu of the launcher's row `i`, right of the launcher (GUI56).
    fn launcher_menu(&mut self, i: usize) {
        let x = 4 + LAUNCHER_W + 4;
        if let Some(a) = self.apps.get(i).cloned() {
            self.open_menu(a, None, None, x);
        } else if let Some((a, p)) = self.panel.recent().get(i - self.apps.len()).cloned() {
            self.open_menu(a, None, Some(p), x);
        }
    }

    /// Queues a launcher entry, a name or a file to open (GUI32); false when `LAUNCH_MAX` wait.
    /// A file's project becomes the first recent project (GUI56).
    pub fn queue_launch(&mut self, entry: Vec<u8>) -> bool {
        let room = self.launches.len() < LAUNCH_MAX;
        if room {
            if let Some(nul) = entry.iter().position(|&c| c == 0)
                && self.panel.record(&entry[..nul], &entry[nul + 1..])
            {
                self.store |= STORE_RECENT;
                self.refresh_launcher();
                self.damage_shell();
            }
            self.launches.push_back(entry);
        }
        room
    }

    /// A key while a shell element has the focus.
    fn chrome_key(&mut self, c: Chrome, code: u32, mods: u32) {
        let esc = code == 0x1B;
        match c {
            Chrome::Panel(i) => {
                let n = self.agent_index() + 1;
                let back = code == K_LEFT || (code == u32::from(b'\t') && mods & SHIFT != 0);
                if esc {
                    self.set_chrome(None);
                } else if ui::activates(code) {
                    self.activate(i);
                } else if back {
                    self.set_chrome(Some(Chrome::Panel((i + n - 1) % n)));
                } else if code == K_RIGHT || code == u32::from(b'\t') {
                    self.set_chrome(Some(Chrome::Panel((i + 1) % n)));
                } else if code == K_UP
                    && (1..=self.layout().visible).contains(&i)
                    && let Some(&item) = self.items().get(i - 1)
                {
                    // Up opens the entry's context menu above it (GUI56).
                    self.item_menu(item, self.element(i).parts().0);
                }
            }
            Chrome::Launcher | Chrome::More | Chrome::Alerts | Chrome::Menu if esc => {
                self.set_chrome(None)
            }
            Chrome::Menu => {
                if let Some(i) = self.menu_list.key(code) {
                    self.menu_do(i);
                }
                self.damage_shell();
            }
            // Right opens the selected row's context menu (GUI56).
            Chrome::Launcher if code == K_RIGHT => {
                if let Some(i) = self.launcher.selected() {
                    self.launcher_menu(i);
                }
            }
            Chrome::Alerts => match code {
                K_UP => self.scroll_alerts(-1),
                K_DOWN => self.scroll_alerts(1),
                _ if ui::activates(code) => self.silence(),
                _ => {}
            },
            Chrome::More => {
                if let Some(i) = self.more.key(code)
                    && let Some(&item) = self.items().get(self.layout().visible + i)
                {
                    self.open_item(item);
                }
                self.damage_shell();
            }
            Chrome::Launcher => {
                if let Some(i) = self.launcher.key(code) {
                    self.launch(i);
                }
                self.damage_shell();
            }
            // The placeholder takes no input: its one button closes it.
            Chrome::Agent | Chrome::Keys | Chrome::Calendar if esc || ui::activates(code) => {
                self.set_chrome(None)
            }
            // Up and Down scroll a key list taller than the desk (GUI55).
            Chrome::Keys if matches!(code, K_UP | K_DOWN) => {
                let last = KEY_ROWS - self.key_rows();
                let top = self.keys_top;
                self.keys_top = if code == K_UP {
                    top.saturating_sub(1)
                } else {
                    (top + 1).min(last)
                };
                self.damage_shell();
            }
            Chrome::Agent | Chrome::Keys | Chrome::Calendar => {}
        }
    }

    /// A press of `ptr`'s buttons on the shell: whether the shell took it. A press outside an
    /// open launcher, agent area or key list closes it and goes on to the panel and the windows.
    fn shell_press(&mut self, pressed: u32) -> bool {
        let (px, py) = self.ptr;
        let was = self.chrome;
        let popup = self.popup();
        let panel_y = py - (self.h - PANEL);
        if let Some((x, y, w, h)) = popup
            && Rect::new(x, y, w, h).contains(px, py)
        {
            let (lx, ly) = (px - x, py - y);
            if was == Some(Chrome::More) {
                if let Some(i) = self.more.click(lx, ly)
                    && let Some(&item) = self.items().get(self.layout().visible + i)
                {
                    self.item_press(item, pressed, x);
                }
            } else if was == Some(Chrome::Launcher) && pressed == 2 {
                if let Some(i) = self.launcher.click(lx, ly) {
                    self.launcher_menu(i);
                }
            } else if pressed != 1 {
                return true;
            } else if was == Some(Chrome::Menu) {
                if let Some(i) = self.menu_list.click(lx, ly) {
                    self.menu_do(i);
                }
                self.damage_shell();
            } else if was == Some(Chrome::Alerts) && silence_button().contains(lx, ly) {
                self.silence();
            } else if was == Some(Chrome::Launcher) {
                if let Some(i) = self.launcher.click(lx, ly) {
                    self.launch(i);
                }
                self.damage_shell();
            } else if was == Some(Chrome::Agent) && agent_close().contains(lx, ly) {
                self.set_chrome(None);
            }
            return true;
        }
        if panel_y < 0 {
            if popup.is_some() {
                self.set_chrome(None);
            }
            return false;
        }
        // Closing More can reveal the first Alerts button. Hit-test the panel as drawn.
        if let Some(n) = (1..=4).find(|&n| self.workspace_button(n).contains(px, panel_y)) {
            if pressed == 1 {
                self.change_workspace(n, false);
            }
            return true;
        }
        let layout = self.layout();
        let n = layout.buttons;
        let agent = self.agent_index();
        let hit = (0..=agent).find(|&i| self.element(i).contains(px, panel_y));
        let item = hit
            .filter(|i| (1..=layout.visible).contains(i))
            .and_then(|i| self.items().get(i - 1).copied());
        if popup.is_some() {
            self.set_chrome(None);
        }
        if let Some(i) = hit {
            if let Some(item) = item {
                self.item_press(item, pressed, self.element(i).parts().0);
                return true;
            }
            let toggle = (i == 0 && was == Some(Chrome::Launcher))
                || (i == n && was == Some(Chrome::More))
                || (i == n + 1 && was == Some(Chrome::Alerts))
                || (i + 1 == agent && was == Some(Chrome::Calendar))
                || (i == agent && was == Some(Chrome::Agent));
            if !toggle && pressed == 1 {
                if i == agent {
                    self.activate(self.agent_index());
                } else if self.clock.is_some() && i + 1 == agent {
                    self.set_chrome(Some(Chrome::Calendar));
                } else {
                    self.activate(i);
                }
            }
        }
        true
    }

    /// A press on a task area entry: the right button opens its context menu at `x` (GUI56).
    fn item_press(&mut self, item: Item, pressed: u32, x: i64) {
        match (item, pressed) {
            (_, 2) => self.item_menu(item, x),
            (Item::Task(slot), _) => self.task_press(slot, pressed),
            (Item::Pin(_), 1) => self.open_item(item),
            _ => {}
        }
    }

    fn task_press(&mut self, slot: usize, pressed: u32) {
        match pressed {
            1 if self.focus.or(self.back).map(|s| self.root(s)) == Some(slot) => {
                self.minimise(slot);
                self.set_chrome(None);
            }
            1 => self.set_focus(Some(slot)),
            4 => {
                self.set_chrome(None);
                self.request_close(self.target(slot));
            }
            _ => {}
        }
    }

    // Keep the task and status drawing frames separate on the process kernel stack.
    fn draw_tasks(&self, c: &mut Canvas, at: Option<usize>) {
        let layout = self.layout();
        let n = layout.buttons;
        for (i, &item) in self.items().iter().take(layout.visible).enumerate() {
            let r = self.element(i + 1);
            let (x, _, w, _) = r.parts();
            let slot = match item {
                Item::Task(slot) => slot,
                Item::Pin(_) => {
                    // A pinned application without a window: no running line (GUI56).
                    ui::button(c, r, &self.item_label(item), at == Some(i + 1), true);
                    continue;
                }
            };
            let mut buf = [0u8; 32];
            let Some(win) = self.window(slot) else {
                continue;
            };
            let mut label = [0u8; LABEL];
            let t = win.task_label(&mut buf, &mut label);
            // A minimised window's task button is dim (GUI6).
            ui::button(c, r, t, at == Some(i + 1), !win.minimised);
            // Running: a line along the bottom; attention: a bar along the top (GUI56).
            c.fill(Rect::new(x + 4, PANEL - 6, w - 8, 1), ui::pal().dim);
            if self.wants_attention(slot) {
                c.fill(Rect::new(x + 4, 5, w - 8, 2), ui::pal().fault);
            }
            if self.focus.map(|s| self.root(s)) == Some(slot) {
                // The window with the keyboard focus: a bar under its task's name.
                c.fill(Rect::new(x + 10, PANEL - 3, w - 20, 2), ui::pal().focus);
            }
        }
        if n > layout.visible {
            ui::button(c, self.element(n), b"More", at == Some(n), true);
        }
    }

    fn draw_status(&self, c: &mut Canvas, at: Option<usize>) {
        if self.live_session {
            let warning = self.live_warning();
            c.mono(
                self.w - self.clock_room() - AGENT_W - self.notice_room(),
                (PANEL - LINE) / 2,
                warning,
                warning.len(),
                ui::pal().fg,
            );
        }
        if let Some(d) = self.clock {
            let label = alloc::format!(
                "{:02}:{:02}  {}-{:02}-{:02}",
                d.hour,
                d.minute,
                d.year,
                d.month,
                d.day
            );
            ui::button(
                c,
                self.element(self.agent_index() - 1),
                if self.clock_room() == CLOCK_W {
                    label.as_bytes()
                } else {
                    &label.as_bytes()[..5]
                },
                at == Some(self.agent_index() - 1) || self.chrome == Some(Chrome::Calendar),
                true,
            );
        }
        let agent = self.agent_index();
        ui::button(c, self.element(agent), b"Agent", at == Some(agent), true);
        if self.alerts_button() {
            let n = self.layout().buttons;
            ui::button(
                c,
                self.element(n + 1),
                if self.quiet { b"Muted" } else { b"Alerts" },
                at == Some(n + 1),
                true,
            );
        }
    }

    /// Draws the panel and open shell elements over the windows.
    fn draw_shell(&self, s: &mut Surface, look: &mut Look) {
        self.draw_box(s, look, (0, self.h - PANEL, self.w, PANEL), |c| {
            let at = match self.chrome {
                Some(Chrome::Panel(i)) => Some(i),
                _ => None,
            };
            c.fill(Rect::new(0, 0, self.w, PANEL), ui::pal().panel_bg);
            c.fill(Rect::new(0, 0, self.w, 1), ui::pal().edge);
            ui::button(c, self.element(0), b"Apps", at == Some(0), true);
            for n in 1..=4 {
                let r = self.workspace_button(n);
                let (x, _, width, _) = r.parts();
                c.chrome(r, ui::pal().bg, n == self.workspace);
                c.mono(
                    x + (width - look::CELL) / 2,
                    (PANEL - LINE) / 2,
                    &[b'0' + n],
                    1,
                    ui::pal().fg,
                );
            }
            self.draw_tasks(c, at);
            self.draw_status(c, at);
        });
        let alerts = self.chrome == Some(Chrome::Alerts) && self.switching.is_none();
        let (x, y, w, h) = self.toast_area();
        let start = if alerts { self.first_alert } else { 0 };
        let rows = if alerts { self.alert_rows() } else { 3 };
        if alerts && let Some(p) = self.popup() {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                c.text(12, 10, b"Notifications", 16, ui::pal().fg);
                ui::button(
                    c,
                    silence_button(),
                    if self.quiet { b"Unmute" } else { b"Silence" },
                    true,
                    true,
                );
            });
        }
        for (i, n) in self.history.iter().skip(start).take(rows).enumerate() {
            let top = if alerts {
                self.h - PANEL - 4 - (rows.min(self.history.len()) - i) as i64 * ALERT_ROW
            } else if self.now < n.until {
                y + h - (i + 1) as i64 * ALERT_ROW
            } else {
                break;
            };
            self.draw_box(s, look, (x, top, w, ALERT_ROW - 2), |c| {
                c.chrome(Rect::new(0, 0, w, ALERT_ROW - 2), ui::pal().bg, false);
                let inset = 10.min((w - n.title.len() as i64 * look::CELL) / 2);
                c.mono(inset, 3, &n.title, crate::app::NAME_MAX, ui::pal().focus);
                let (first, second) = alert_lines(&n.body);
                c.mono(10, 3 + LINE, first, ALERT_COLS, ui::pal().fg);
                c.mono(10, 3 + 2 * LINE, second, ALERT_COLS, ui::pal().fg);
            });
        }
        if alerts {
            return;
        }
        let Some(p) = self.popup() else {
            if let Some((r, label)) = self.tip() {
                self.draw_box(s, look, r, |c| {
                    c.chrome(Rect::new(0, 0, r.2, r.3), ui::pal().bg, false);
                    c.mono(6, 3, &label, label.len(), ui::pal().fg);
                });
            }
            return;
        };
        if let Some(selected) = self.switching {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                c.text(12, 3, b"Windows", 12, ui::pal().dim);
                let rows = self.switch_rows();
                let at = self.mru().position(|s| s == selected).unwrap_or(0);
                let first = (at + 1).saturating_sub(rows);
                for (i, slot) in self.mru().skip(first).take(rows).enumerate() {
                    let Some(win) = self.window(slot) else {
                        continue;
                    };
                    let y = HEADER + (LINE + 4) * i as i64;
                    if slot == selected {
                        c.fill(Rect::new(6, y, p.2 - 12, LINE + 4), ui::pal().sel);
                    }
                    let mut buf = [0; 32];
                    let cols = ((p.2 - 24) / look::CELL).max(0) as usize;
                    let label = win.shown(&mut buf);
                    if win.minimised {
                        c.text(p.2 - 100, y + 2, b"Minimised", 10, ui::pal().dim);
                    }
                    c.text(
                        12,
                        y + 2,
                        label,
                        cols.saturating_sub(if win.minimised { 12 } else { 0 }),
                        ui::pal().fg,
                    );
                }
            });
        } else if matches!(self.chrome, Some(Chrome::Launcher | Chrome::More)) {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                if self.chrome == Some(Chrome::More) {
                    c.text(8, 3, b"More windows", 24, ui::pal().dim);
                    self.more.draw(c, true);
                } else {
                    c.text(8, 3, b"Applications", 24, ui::pal().dim);
                    self.launcher.draw(c, true);
                }
            });
        } else if self.chrome == Some(Chrome::Menu) {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                let title = self.menu.as_ref().map_or(&[][..], |m| &m.app[..]);
                c.text(8, 3, title, 24, ui::pal().dim);
                self.menu_list.draw(c, true);
            });
        } else if self.chrome == Some(Chrome::Calendar)
            && let Some(d) = self.clock
        {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                let months = [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ];
                let title = alloc::format!("{} {}", months[usize::from(d.month - 1)], d.year);
                c.text(14, 8, title.as_bytes(), 24, ui::pal().fg);
                for (col, name) in [b"Su", b"Mo", b"Tu", b"We", b"Th", b"Fr", b"Sa"]
                    .iter()
                    .enumerate()
                {
                    c.mono(16 + col as i64 * 32, 32, *name, 2, ui::pal().dim);
                }
                for day in 1..=d.days {
                    let cell = i64::from(d.first + day - 1);
                    let (x, y) = (16 + cell % 7 * 32, 54 + cell / 7 * 23);
                    let fg = if day == d.day {
                        c.fill(Rect::new(x - 5, y - 2, 26, 20), ui::pal().focus);
                        ui::pal().bg
                    } else {
                        ui::pal().fg
                    };
                    let digits = [b'0' + day / 10, b'0' + day % 10];
                    if day < 10 {
                        c.mono(x + 4, y, &digits[1..], 1, fg);
                    } else {
                        c.mono(x, y, &digits, 2, fg);
                    }
                }
            });
        } else if self.chrome == Some(Chrome::Keys) {
            // Drawn from the table itself, so the list cannot go stale (GUI23).
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                c.text(12, 3, b"Keys", 24, ui::pal().dim);
                let rows = self.keys_top..self.keys_top + self.key_rows();
                for (i, row) in rows.enumerate() {
                    let ((mods, code), act) = (self.keys.key(row), GLOBAL_KEYS[row].2);
                    let y = HEADER + LINE * i as i64;
                    c.text(
                        12,
                        y,
                        &binding_name((mods, code)),
                        KEY_COLS,
                        ui::pal().focus,
                    );
                    let x = 12 + (KEY_COLS as i64 + 1) * look::CELL;
                    c.text(x, y, act.label(), LABEL_COLS, ui::pal().fg);
                }
            });
        } else {
            self.draw_box(s, look, p, |c| {
                c.chrome(Rect::new(0, 0, p.2, p.3), ui::pal().bg, false);
                for (i, line) in AGENT_TEXT.iter().enumerate() {
                    c.text(10, 6 + LINE * i as i64, line, 30, ui::pal().fg);
                }
                ui::button(c, agent_close(), b"Close", true, true);
            });
        }
    }

    /// Draws `f` into a box of `ui::BG` at `(x, y, w, h)`, at the screen's resolution with
    /// `look`, and copies it; nothing when the heap has no room for it.
    fn draw_box(
        &self,
        s: &mut Surface,
        look: &mut Look,
        (x, y, w, h): (i64, i64, i64, i64),
        f: impl FnOnce(&mut Canvas),
    ) {
        let k = self.scale;
        if misses(s.clip_area(), (x, y, w, h), k as i64) {
            return;
        }
        let (w, h) = (w.max(0) as usize * k, h.max(0) as usize * k);
        let mut px = Vec::new();
        if w == 0 || px.try_reserve_exact(w * h).is_err() {
            return;
        }
        px.resize(w * h, ui::pal().bg);
        if let Some(c) = Canvas::new(&mut px, w) {
            f(&mut c.styled(look, k));
        }
        s.blit(x * k as i64, y * k as i64, w, &px, 1);
    }

    fn damage(&mut self, (x, y, w, h): (i64, i64, i64, i64)) {
        let r = (x, y, x + w, y + h);
        self.damage = Some(match self.damage {
            Some(d) => (d.0.min(r.0), d.1.min(r.1), d.2.max(r.2), d.3.max(r.3)),
            None => r,
        });
    }

    /// The window's frame and its shadow.
    fn damage_window(&mut self, slot: usize) {
        if self.active(slot)
            && let Some((x, y, w, h)) = self.window(slot).map(Window::outer)
        {
            self.damage((x - SHADOW, y - SHADOW, w + 2 * SHADOW, h + 2 * SHADOW + 2));
        }
    }

    /// A new `w` by `h` window of `owner`, on top and focused; its slot. `E_INVAL` for a side
    /// of 0 or over `MAX_SIDE`; `E_LIMIT` when the owner has `PER_OWNER`, the desk
    /// `MAX_WINDOWS`, the pixels would pass `MAX_PIXELS` or the heap has no room.
    pub fn create(&mut self, owner: u32, w: usize, h: usize) -> Result<usize, i64> {
        self.open(owner, w, h, None)
    }

    /// A child frame at a signed offset from the parent's content origin (GUI13).
    pub fn create_child(
        &mut self,
        owner: u32,
        parent: usize,
        kind: u64,
        [x, y, w, h]: [i32; 4],
    ) -> Result<usize, i64> {
        let p = self.window(parent).ok_or(E_INVAL)?;
        if p.owner != owner
            || p.parent.is_some()
            || p.minimised
            || self.child(parent).is_some()
            || !matches!(kind, WS_CHILD | WS_MENU | WS_MODAL)
        {
            return Err(E_INVAL);
        }
        let offset = (BORDER + i64::from(x), TITLE + i64::from(y));
        self.open(owner, w as usize, h as usize, Some((parent, kind, offset)))
    }

    /// The kernel authenticates the fixed panel. Child creation checks
    /// parent ownership and binds protection before returning the handle.
    pub fn credential_modal(
        &mut self,
        owner: u32,
        parent: usize,
        rect: [i32; 4],
    ) -> Result<usize, i64> {
        let slot = self.create_child(owner, parent, WS_MODAL, rect)?;
        self.wins[slot].as_mut().ok_or(E_INVAL)?.private_modal = true;
        self.capture = None;
        Ok(slot)
    }

    fn capture_blocked(&self) -> bool {
        self.wins.iter().flatten().any(|w| w.private_modal)
    }

    fn open(
        &mut self,
        owner: u32,
        w: usize,
        h: usize,
        child: Option<(usize, u64, (i64, i64))>,
    ) -> Result<usize, i64> {
        if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
            return Err(E_INVAL);
        }
        let owned = self.wins.iter().flatten().filter(|x| x.owner == owner);
        if owned.count() >= PER_OWNER || self.pixels + w * h > MAX_PIXELS {
            return Err(E_LIMIT);
        }
        let slot = self.wins.iter().position(Option::is_none).ok_or(E_LIMIT)?;
        let insert_at = if let Some((parent, ..)) = child {
            self.z.iter().position(|&s| s == parent).ok_or(E_INVAL)? + 1
        } else {
            self.z.len()
        };
        let next = self.next_id.checked_add(1).ok_or(E_LIMIT)?;
        let px = content(w, h)?;
        // Centred above the panel, each next window 24 pixels lower right, eight in a cycle.
        let at = i64::from((self.next_id - 1) % 8) * 24;
        let (ow, oh) = (w as i64 + 2 * BORDER, h as i64 + TITLE + BORDER);
        let (dx, dy) = (self.w - ow, self.h - PANEL - oh);
        let (mut x, mut y) = ((dx / 2 + at).max(8), (dy / 2 + at).max(8));
        if dx >= 0 && dy >= 0 {
            x = x.min(dx);
            y = y.min(dy);
        }
        self.wins[slot] = Some(Window {
            id: self.next_id,
            workspace: self.workspace,
            private_modal: false,
            owner,
            parent: child.map(|c| c.0),
            offset: child.map_or((0, 0), |c| c.2),
            kind: child.map_or(0, |c| c.1),
            x,
            y,
            w,
            h,
            px,
            queue: VecDeque::new(),
            settings_pending: false,
            dropped: 0,
            title: Vec::new(),
            restore: None,
            minimised: false,
            min: (MIN_W, MIN_H),
            text: (0, 0, 0, 0),
            since: 0,
            close_at: None,
            hung: false,
            app: Vec::new(),
        });
        self.next_id = next;
        self.pixels += w * h;
        if let Some((parent, kind, _)) = child {
            // The validated parent is in the stack. Inserting beside it preserves the
            // foreground task, including any switcher preview, for a plain transient.
            self.z.insert(insert_at, slot);
            self.place_child(parent, slot);
            if kind != WS_CHILD && self.active(parent) {
                self.cancel_grab(parent);
                self.set_focus(Some(parent));
            }
        } else {
            self.set_focus(Some(slot));
        }
        if self.active(slot) {
            self.damage_shell();
        }
        Ok(slot)
    }

    /// Sets the title of `slot` (GUI1). `E_INVAL` unless it is 1 to `TITLE_MAX` bytes of
    /// printable ASCII (bytes beyond wait for GUI38) and `slot` holds a window; nothing changes
    /// then.
    pub fn set_title(&mut self, slot: usize, t: &[u8]) -> Result<(), i64> {
        let ok = (1..=TITLE_MAX).contains(&t.len()) && t.iter().all(|c| (0x20..=0x7E).contains(c));
        let win = self.wins.get_mut(slot).and_then(Option::as_mut);
        let win = win.filter(|_| ok).ok_or(E_INVAL)?;
        win.title = t.to_vec();
        self.title_changed(slot);
        Ok(())
    }

    fn title_changed(&mut self, slot: usize) {
        if self.active(slot) {
            self.refresh_more();
            self.damage_window(slot);
            self.damage_shell();
        }
    }

    /// Sets the smallest content a resize of `slot` leaves (GUI8); a window already smaller is
    /// not grown, as with the default `MIN_W` by `MIN_H`. `E_INVAL` unless each side is 1 to
    /// `MAX_SIDE` and `slot` holds a window; nothing changes then.
    pub fn set_min(&mut self, slot: usize, w: u64, h: u64) -> Result<(), i64> {
        let side = |v: u64| (1..=MAX_SIDE as u64).contains(&v).then_some(v as usize);
        let win = self.wins.get_mut(slot).and_then(Option::as_mut);
        let (Some(win), Some(w), Some(h)) = (win, side(w), side(h)) else {
            return Err(E_INVAL);
        };
        win.min = (w, h);
        Ok(())
    }

    /// The pointer over `(x, y, w, h)` of the content of `slot` is a text bar (GUI8); an empty
    /// area has none. `E_INVAL` unless each value is at most `MAX_SIDE` and `slot` holds a
    /// window; nothing changes then. The area may reach past the content.
    pub fn set_text_area(&mut self, slot: usize, r: [u64; 4]) -> Result<(), i64> {
        let win = self.wins.get_mut(slot).and_then(Option::as_mut);
        let win = win.filter(|_| r.iter().all(|&v| v <= MAX_SIDE as u64));
        win.ok_or(E_INVAL)?.text = (r[0] as i64, r[1] as i64, r[2] as i64, r[3] as i64);
        Ok(())
    }

    fn active(&self, slot: usize) -> bool {
        self.window(self.root(slot))
            .is_some_and(|w| w.workspace == self.workspace)
    }

    fn shown(&self, slot: usize) -> bool {
        self.active(slot) && self.window(slot).is_some_and(|w| !w.minimised)
    }

    /// The topmost window that is not minimised.
    fn top(&self) -> Option<usize> {
        self.z.iter().rev().copied().find(|&s| self.shown(s))
    }

    /// Removes the window in `slot`; the focus passes to the top window left.
    pub fn close(&mut self, slot: usize) {
        let active = self.active(slot);
        let old_buttons = self.layout().buttons;
        if active && self.switching.is_some() {
            self.damage_shell();
            if self.switching == Some(slot) {
                self.switching = None;
            }
        }
        if let Some(c) = self.child(slot) {
            self.remove(c);
        }
        self.remove(slot);
        if self.focus.is_some_and(|s| self.window(s).is_none()) {
            self.focus = None;
            self.set_focus(self.top());
        }
        if active {
            self.reconcile_panel(old_buttons, false);
        }
    }

    fn remove(&mut self, slot: usize) {
        if self.active(slot) {
            self.damage_shell();
        }
        self.damage_window(slot);
        let Some(win) = self.wins.get_mut(slot).and_then(Option::take) else {
            return;
        };
        self.pixels -= win.w * win.h;
        self.z.retain(|&s| s != slot);
        self.cancel_grab(slot);
        if self.back == Some(slot) {
            self.back = None;
        }
        if self.click.is_some_and(|c| c.0 == slot) {
            self.click = None; // a new window in this slot must not finish a double click
        }
    }

    /// A close or a change in notice width can shift the tasks under More.
    fn reconcile_panel(&mut self, old_buttons: usize, first_notice: bool) {
        if let Some(Chrome::Panel(i)) = self.chrome {
            let buttons = self.layout().buttons;
            let i = if self.history.is_empty() {
                i.min(self.agent_index())
            } else if i > old_buttons {
                buttons + (i - old_buttons) + usize::from(first_notice)
            } else {
                i.min(buttons)
            };
            self.chrome = Some(Chrome::Panel(i));
        } else if self.chrome == Some(Chrome::More) {
            // Never dispatch a click to a different window after the list shifts.
            self.set_chrome(None);
        }
    }

    /// Copies `src`, `w` by `h` pixels of `0xRRGGBB` line by line, into the content of `slot`
    /// at `(x, y)`. `E_INVAL` when the rectangle is not inside the content or `src` does not
    /// hold exactly its pixels; nothing changes then.
    pub fn draw(
        &mut self,
        slot: usize,
        (x, y, w, h): (usize, usize, usize, usize),
        src: &[u32],
    ) -> Result<(), i64> {
        let win = self
            .wins
            .get_mut(slot)
            .and_then(Option::as_mut)
            .ok_or(E_INVAL)?;
        let fits = |p: usize, n: usize, max: usize| p.checked_add(n).is_some_and(|e| e <= max);
        if !fits(x, w, win.w) || !fits(y, h, win.h) || w.checked_mul(h) != Some(src.len()) {
            return Err(E_INVAL);
        }
        if w > 0 {
            for (r, line) in src.chunks_exact(w).enumerate() {
                win.px[(y + r) * win.w + x..][..w].copy_from_slice(line);
            }
        }
        let (cx, cy) = (win.x + BORDER, win.y + TITLE);
        if self.shown(slot) {
            self.damage((cx + x as i64, cy + y as i64, w as i64, h as i64));
        }
        Ok(())
    }

    /// The settings' keyboard layout and pointer speed (GUI37). An unchanged speed keeps the
    /// remainders it carries.
    pub fn set_input(&mut self, layout: Layout, pointer_percent: u16) {
        self.ps2.set_layout(layout);
        self.usb.set_layout(layout);
        if self.speed.percent != i64::from(pointer_percent) {
            self.speed = Speed::new(pointer_percent);
        }
    }

    /// One coalesced wakeup per window, independent of the input queue's
    /// reservations for button releases, focus, resize and close. The whole desk repaints, in
    /// case the theme changed (GUI33).
    /// The global keys as the settings set them (GUI55); the next key press uses them.
    pub fn set_keys(&mut self, keys: &Bindings) {
        self.keys = keys.clone();
        self.keys_top = self.keys_top.min(KEY_ROWS - self.key_rows());
        self.damage_shell();
    }

    /// Rows of the key list that fit above the panel, at least one.
    fn key_rows(&self) -> usize {
        let room = (self.h - PANEL - HEADER - 6) / LINE;
        (room.max(1) as usize).min(KEY_ROWS)
    }

    pub fn settings_changed(&mut self) {
        for w in self.wins.iter_mut().flatten() {
            w.settings_pending = true;
        }
        self.damage((0, 0, self.w, self.h));
    }

    /// The next event of `slot`'s queue.
    pub fn event(&mut self, slot: usize) -> Option<Event> {
        let win = self.wins.get_mut(slot)?.as_mut()?;
        if core::mem::take(&mut win.settings_pending) {
            return Some(Event::Settings);
        }
        win.since = self.now; // the application reads: the next event has waited no longer
        let e = win.queue.pop_front().map(|(event, _)| event);
        if e == Some(Event::Close) {
            win.close_at = None;
            self.age();
        }
        e
    }

    /// Whether a wait on `slot` ends (`handle_wait`, GUI11): an event is queued, or the slot
    /// holds no window, so the waiter learns of it from `event` instead of sleeping for good.
    pub fn pending(&self, slot: usize) -> bool {
        self.wins
            .get(slot)
            .and_then(Option::as_ref)
            .is_none_or(|w| w.settings_pending || !w.queue.is_empty())
    }

    fn send(&mut self, slot: usize, e: Event) {
        self.enqueue(slot, e, QueueKind::Other);
    }

    fn enqueue(&mut self, slot: usize, e: Event, kind: QueueKind) -> bool {
        if let Some(w) = self.wins.get_mut(slot).and_then(Option::as_mut) {
            if w.queue.is_empty() {
                w.since = self.now;
            }
            if e == Event::Close {
                w.close_at.get_or_insert(self.now); // a repeated request replaces, not restarts
            }
            return w.push(e, kind);
        }
        false
    }

    fn raise(&mut self, slot: usize) {
        self.z.retain(|&s| s != slot);
        self.z.push(slot);
        self.damage_window(slot);
    }

    /// Raises `slot`, restoring it when minimised, and gives it the focus, which a shell element
    /// then loses; each side of a change gets a focus event.
    fn set_focus(&mut self, slot: Option<usize>) {
        self.dismiss_switcher();
        let slot = slot.map(|s| self.target(s));
        if let Some(s) = slot {
            let root = self.root(s);
            for member in [Some(root), self.child(root)].into_iter().flatten() {
                if let Some(win) = self.wins[member].as_mut().filter(|w| w.minimised) {
                    win.minimised = false;
                    self.damage_shell();
                }
                self.raise(member);
            }
            if self.chrome.is_some() {
                self.damage_shell();
                (self.chrome, self.back) = (None, None);
            }
        }
        if self.focus == slot {
            return;
        }
        if matches!(self.capture, Some(Capture::Window(_))) {
            self.capture = None;
        }
        self.damage_shell();
        if let Some(old) = self.focus {
            self.send(old, Event::Focus(false));
            self.damage_window(old);
        }
        if let Some(s) = slot {
            self.send(s, Event::Focus(true));
            // Taking the focus answers a request for attention (GUI56).
            let root = self.window(self.root(s)).map(|w| w.id);
            self.attention.retain(|&id| Some(id) != root);
        }
        self.focus = slot;
        self.engaged = false;
    }

    /// Whether the window with the focus has had a key or a button press from the user since
    /// it took the focus: the clipboard's condition, so opening a window, which takes the
    /// focus by itself, does not open the clipboard.
    pub fn engaged(&self) -> bool {
        self.focus.is_some() && self.engaged
    }

    /// Moves the frame of `slot` to `(x, y)`, kept where its title bar can still be grabbed,
    /// above the panel.
    fn move_to(&mut self, slot: usize, x: i64, y: i64) {
        if let Some(p) = self.window(slot).and_then(|w| self.window(w.parent?)) {
            let (px, py) = (p.x, p.y);
            if let Some(w) = &mut self.wins[slot] {
                // A grab reports the visible, possibly clamped position on untouched axes.
                if x != w.x {
                    w.offset.0 = x - px;
                }
                if y != w.y {
                    w.offset.1 = y - py;
                }
            }
        }
        self.place(slot, x, y);
        if let Some(c) = self.child(slot) {
            self.place_child(slot, c);
        }
    }

    fn place_child(&mut self, parent: usize, child: usize) {
        if let (Some(p), Some(w)) = (self.window(parent), self.window(child)) {
            self.place(child, p.x + w.offset.0, p.y + w.offset.1);
        }
    }

    fn place(&mut self, slot: usize, x: i64, y: i64) {
        let (sw, sh) = (self.w, self.h);
        self.damage_window(slot);
        if let Some(win) = self.wins[slot].as_mut() {
            let (_, _, w, h) = win.outer();
            if win.kind == WS_MENU {
                // Keep the rows accessible. Prefer the complete frame, then the
                // content if only the decorations would exceed the work area.
                let work = sh - PANEL;
                let left = (sw - w).clamp(-BORDER, 0);
                let top = (work - h).clamp(-TITLE, 0);
                win.x = x.clamp(left, (sw - w).max(left));
                win.y = y.clamp(top, (work - h).max(top));
            } else {
                let lo = 24 - w;
                win.x = x.clamp(lo, (sw - 24).max(lo));
                win.y = y.clamp(0, (sh - PANEL - TITLE).max(0));
            }
        }
        self.damage_window(slot);
    }

    /// Resizes the content of `slot`, clamped to `MAX_SIDE` and to the window's minimum, `MIN_W`
    /// by `MIN_H` unless its application set one (or the current side, if smaller, so a shrink
    /// never grows a small window); the content is kept from the top left. A size past the
    /// pixel bound, or one the heap has no room for, is refused and nothing changes. Whether the
    /// content has the clamped size now.
    fn resize(&mut self, slot: usize, w: i64, h: i64) -> bool {
        let Some(win) = self.wins[slot].as_ref() else {
            return false;
        };
        let w = w.clamp(win.min.0.min(win.w) as i64, MAX_SIDE as i64) as usize;
        let h = h.clamp(win.min.1.min(win.h) as i64, MAX_SIDE as i64) as usize;
        self.set_size(slot, w, h)
    }

    /// `resize` without the clamp, for a size the window had before (a restore).
    /// A restore therefore ignores a minimum that `set_min` raised meanwhile: the window gets
    /// back its own size, even below that minimum (#510).
    fn set_size(&mut self, slot: usize, w: usize, h: usize) -> bool {
        let Some(win) = self.wins[slot].as_ref() else {
            return false;
        };
        let (ow, oh) = (win.w, win.h);
        let menu_parent = win.parent.filter(|_| win.kind == WS_MENU);
        if (w, h) == (ow, oh) {
            return true;
        }
        if self.pixels - ow * oh + w * h > MAX_PIXELS {
            return false;
        }
        let Ok(mut px) = content(w, h) else {
            return false;
        };
        let (cw, ch) = (w.min(ow), h.min(oh));
        for r in 0..ch {
            px[r * w..][..cw].copy_from_slice(&win.px[r * ow..][..cw]);
        }
        self.damage_window(slot);
        if let Some(win) = self.wins[slot].as_mut() {
            (win.w, win.h, win.px) = (w, h, px);
        }
        self.pixels = self.pixels - ow * oh + w * h;
        if let Some(parent) = menu_parent {
            self.place_child(parent, slot);
        } else {
            self.damage_window(slot);
        }
        self.send(
            slot,
            Event::Resize {
                w: w as u32,
                h: h as u32,
            },
        );
        true
    }

    /// A resize by the pointer (GUI8): `edges` of `slot`'s frame, pressed at `at` with the frame
    /// at `(x, y)` and the content `w` by `h`, follow the pointer. The opposite edges stay
    /// where they were, also when the size is clamped; the top edge stops at the screen's top.
    /// shortcut: a shrink that would push the title bar off the screen's right or bottom is
    /// held there by `move_to`, so the opposite edge moves; bound the shrink if that matters.
    fn drag_edges(
        &mut self,
        slot: usize,
        edges: u8,
        at: (i64, i64),
        (x, y, w, h): (i64, i64, i64, i64),
    ) {
        let (dx, dy) = (self.ptr.0 - at.0, self.ptr.1 - at.1);
        let dw = if edges & LEFT != 0 {
            -dx
        } else {
            dx * i64::from(edges & RIGHT != 0)
        };
        let dh = if edges & TOP != 0 {
            (-dy).min(y.max(0))
        } else {
            dy * i64::from(edges & BOTTOM != 0)
        };
        let resized = self.resize(slot, w + dw, h + dh);
        let Some(win) = self.window(slot) else { return };
        let (nw, nh) = (win.w as i64, win.h as i64);
        let menu = win.kind == WS_MENU;
        // Use the grab frame even if set_size restored the menu's parent anchor.
        let (ox, oy) = if menu { (x, y) } else { (win.x, win.y) };
        let nx = if edges & LEFT != 0 { x + w - nw } else { ox };
        let ny = if edges & TOP != 0 { y + h - nh } else { oy };
        if menu {
            // Clamp without rewriting the offset used by keyboard resize.
            if resized && (nx, ny) != (win.x, win.y) {
                self.place(slot, nx, ny);
            }
        } else if edges & (LEFT | TOP) != 0 {
            self.move_to(slot, nx, ny);
        }
    }

    /// Where the pointer's shape is drawn around `(x, y)`.
    fn damage_pointer(&mut self, (x, y): (i64, i64)) {
        self.damage((x - POINTER, y - POINTER, 3 * POINTER, 3 * POINTER));
    }

    /// The pointer's shape (GUI8): during a resize the shape of its edges; else over a frame's
    /// edge that edge's, over a window whose application has left an event unread for `BUSY_MS`
    /// the busy mark, over a content's text area the text bar, and the arrow elsewhere, also
    /// during a move and over the panel.
    pub fn cursor(&self) -> Cursor {
        let slot = match self.grab {
            Some(Grab::Resize { edges, .. }) => return Cursor::of(edges),
            Some(Grab::Move { .. }) => return Cursor::Arrow,
            Some(Grab::Content(s)) => Some(s),
            None if self.swallow => return Cursor::Arrow,
            None => self.hit(),
        };
        let Some(win) = slot.and_then(|s| self.window(s)) else {
            return Cursor::Arrow;
        };
        let edges = win.edges(self.ptr);
        if edges != 0 && self.grab.is_none() {
            Cursor::of(edges)
        } else if !win.queue.is_empty() && self.now.saturating_sub(win.since) >= BUSY_MS {
            Cursor::Busy
        } else if win.in_text(win.local(self.ptr)) {
            Cursor::Text
        } else {
            Cursor::Arrow
        }
    }

    /// Split the outer frame, giving odd pixels to the right and bottom.
    fn side(&self, right: bool) -> (i64, i64, i64, i64) {
        let mid = self.w / 2;
        if right {
            (mid, 0, self.w - mid, self.h - PANEL)
        } else {
            (0, 0, mid, self.h - PANEL)
        }
    }

    fn snap_preview(&self) -> Option<(i64, i64, i64, i64)> {
        let Grab::Move {
            slot, moved: true, ..
        } = self.grab?
        else {
            return None;
        };
        let win = self.window(slot)?;
        if win.restore.is_some() {
            return None;
        }
        let (x, y) = self.ptr;
        let work = self.h - PANEL;
        let frame = if x == 0 || x == self.w - 1 {
            let (left, _, width, _) = self.side(x != 0);
            if y == 0 {
                (left, 0, width, work / 2)
            } else if y >= work - 1 {
                (left, work / 2, width, work - work / 2)
            } else {
                (left, 0, width, work)
            }
        } else if y == 0 {
            (0, 0, self.w, work)
        } else {
            return None;
        };
        self.snap_size(slot, frame).map(|_| frame)
    }

    // A clamped resize would disagree with the outline.
    fn snap_size(&self, slot: usize, (_, _, w, h): (i64, i64, i64, i64)) -> Option<(usize, usize)> {
        let win = self.window(slot)?;
        let (w, h) = ((w - 2 * BORDER) as usize, (h - TITLE - BORDER) as usize);
        (win.parent.is_none()
            && (win.min.0.min(win.w)..=MAX_SIDE).contains(&w)
            && (win.min.1.min(win.h)..=MAX_SIDE).contains(&h)
            && self.pixels - win.w * win.h + w * h <= MAX_PIXELS)
            .then_some((w, h))
    }

    fn snap(&mut self, slot: usize, frame: (i64, i64, i64, i64)) {
        let Some((w, h)) = self.snap_size(slot, frame) else {
            return;
        };
        let Some(win) = self.window(slot) else { return };
        let mut saved = win.save_geometry(frame.2 == self.w);
        if let Some(Grab::Move { origin, .. }) = self.grab {
            (saved.x, saved.y) = origin;
        }
        if self.set_size(slot, w, h) {
            self.move_to(slot, frame.0, frame.1);
            if let Some(win) = &mut self.wins[slot] {
                win.restore = Some(saved);
            }
        }
    }

    /// Maximises `slot` to fill the area above the panel, keeping its geometry, or restores
    /// that geometry when it is maximised (GUI5), also a size under the minimum. A size the
    /// pixel bound or the heap refuses changes nothing.
    fn toggle_max(&mut self, slot: usize) {
        let Some(win) = self.window(slot) else { return };
        let (keep, (x, y, w, h)) = match win.restore.filter(|r| r.maximised) {
            Some(r) => (None, (r.x, r.y, r.w as i64, r.h as i64)),
            None => {
                let full = (self.w - 2 * BORDER, self.h - PANEL - TITLE - BORDER);
                (Some(win.save_geometry(true)), (0, 0, full.0, full.1))
            }
        };
        let done = if keep.is_some() {
            self.resize(slot, w, h)
        } else {
            self.set_size(slot, w as usize, h as usize)
        };
        if done {
            self.move_to(slot, x, y);
            if let Some(win) = self.wins[slot].as_mut() {
                win.restore = keep;
            }
            self.damage_window(slot);
        }
    }

    fn end_grab(&mut self) {
        if self.grab.take().is_some() && self.ptr.1 >= self.h - PANEL {
            self.damage_tip();
        }
    }

    fn cancel_grab(&mut self, slot: usize) {
        if self.grab.is_some_and(|g| grab_slot(g) == slot) {
            // Release before hiding. A closed slot has already lost its event queue.
            if self.grab == Some(Grab::Content(slot)) {
                self.pointer_event(slot, 0, QueueKind::Release);
                self.owned_buttons = 0;
            }
            self.end_grab();
            self.swallow = true;
        }
    }

    /// Hides `slot` with its content and place kept (GUI6): it is not composed and takes no
    /// input, a grab of it ends, and its focus passes to the topmost window still shown.
    fn minimise(&mut self, slot: usize) {
        let slot = self.root(slot);
        for member in [Some(slot), self.child(slot)].into_iter().flatten() {
            self.cancel_grab(member);
            if let Some(win) = self.wins[member].as_mut() {
                win.minimised = true;
            }
            self.damage_window(member);
        }
        self.damage_shell();
        if self.focus.map(|s| self.root(s)) == Some(slot) {
            self.set_focus(self.top());
        }
    }

    /// A key byte from the controller.
    pub fn scan(&mut self, b: u8) {
        self.scan_from(None, b);
    }

    /// USB owns its prefix and both sides of each modifier, even with an i8042 present.
    #[cfg(test)]
    fn usb_scan(&mut self, b: u8) {
        self.usb_scan_from(0, b);
    }

    pub fn usb_scan_from(&mut self, source: u64, b: u8) {
        self.scan_from(Some(source), b);
    }

    /// Cancel before any synthetic Alt release. An idle pipe emits no bytes.
    pub fn usb_detach(&mut self, source: u64, keyboard: &mut crate::hid::Typist) {
        self.dismiss_switcher();
        if self.usb_accent_source == source {
            self.usb.dead = None;
        }
        keyboard.release_all(&mut |b| self.usb_scan_from(source, b));
        self.workspace_presses.retain(|k| k.0 != Some(source));
    }

    fn scan_from(&mut self, source: Option<u64>, b: u8) {
        let (decoder, other, owners) = if source.is_some() {
            (&mut self.usb, self.ps2.held, Some(&mut self.usb_owners))
        } else {
            (&mut self.ps2, self.usb.held, None)
        };
        let extended = decoder.e0;
        let physical = (source, extended, b & 0x7f);
        // Consume the prefix, but never feed a held workspace key to the layout:
        // a repeat after modifier release could take another keyboard's dead accent.
        if b & 0x80 == 0 && self.workspace_presses.contains(&physical) {
            decoder.e0 = false;
            return;
        }
        let pending = decoder.dead.is_some();
        let presses = decoder.scan_with(b, other, owners);
        if let Some(pipe) = source
            && !pending
            && decoder.dead.is_some()
        {
            self.usb_accent_source = pipe;
        }
        if b == 0xE0 {
            return;
        }
        if b == 0xFF {
            self.workspace_presses.retain(|k| k.0 != source);
            self.dismiss_switcher();
            return;
        }
        if b & 0x80 != 0 {
            self.workspace_presses.retain(|k| *k != physical);
            if b == 0xB8
                && (self.ps2.mods() | self.usb.mods()) & ALT == 0
                && let Some(slot) = self.switching
            {
                self.set_focus(Some(slot));
            }
            return;
        }
        if let Some((code, mods)) = presses[0] {
            self.key(code, mods);
        }
        // A saved glyph binding wins. Only workspace actions may alias a shifted
        // number-row key, including a layout with no ASCII glyph (UK Shift+3).
        let exact = presses[1].and_then(|(code, mods)| self.keys.action(mods, code));
        let alias = !extended
            && (2..=5).contains(&b)
            && (self.ps2.mods() | self.usb.mods()) == SUPER | SHIFT;
        let row = exact.or_else(|| {
            if alias {
                self.keys.action(SUPER | SHIFT, u32::from(b'1' + b - 2))
            } else {
                None
            }
        });
        if let Some(i) =
            row.filter(|&i| matches!(GLOBAL_KEYS[i].2, Act::Workspace(_) | Act::SendTo(_)))
        {
            self.workspace_presses.push(physical);
            // The switcher owns Escape even when it is a workspace binding.
            let (mods, code) = self.keys.key(i);
            self.key(code, mods);
        } else if let Some((code, mods)) = presses[1] {
            self.key(code, mods);
        }
    }

    fn dismiss_switcher(&mut self) {
        if self.switching.is_some() {
            self.damage_shell();
            self.switching = None;
            self.damage_shell();
        }
    }

    /// The switcher consumes all presses while open. Otherwise route global keys first.
    pub fn key(&mut self, code: u32, mods: u32) {
        let action = self.keys.action(mods, code).map(|row| GLOBAL_KEYS[row].2);
        if self.switching.is_some() && !matches!(action, Some(Act::NextWindow | Act::PrevWindow)) {
            if code == 0x1B {
                self.dismiss_switcher();
            }
            return;
        }
        if let Some(act) = action {
            return self.act(act);
        }
        if code == K_PRINT {
            return;
        }
        if let Some(c) = self.chrome {
            return self.chrome_key(c, code, mods);
        }
        if let Some(f) = self.focus {
            self.engaged = true;
            self.send(f, Event::Key { code, mods });
        }
    }

    fn change_workspace(&mut self, n: u8, moving: bool) {
        if !(1..=4).contains(&n) || n == self.workspace {
            return;
        }
        let moving_root = if moving {
            let Some(s) = self.focus else { return };
            Some(self.root(s))
        } else {
            None
        };
        self.click = None;
        if let Some(grab) = self.grab {
            self.cancel_grab(grab_slot(grab));
        }
        let next = if let Some(root) = moving_root {
            if let Some(w) = self.wins[root].as_mut() {
                w.workspace = n;
            }
            self.top()
        } else {
            self.last_focus[usize::from(self.workspace - 1)] = self
                .focus
                .or(self.back)
                .and_then(|s| self.window(s))
                .map(|w| w.id);
            self.workspace = n;
            self.last_focus[usize::from(n - 1)]
                .and_then(|id| self.slot(id))
                .filter(|&s| self.shown(s))
                .or_else(|| self.top())
        };
        if self.chrome.is_some() {
            self.back = next;
            self.set_chrome(None);
        } else {
            self.set_focus(next);
        }
        self.damage((0, 0, self.w, self.h));
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Screenshot | Act::WindowShot if self.capture_blocked() => {}
            Act::Workspace(n) => self.change_workspace(n, false),
            Act::SendTo(n) => self.change_workspace(n, true),
            Act::Screenshot => {
                self.capture.get_or_insert(Capture::Screen);
            }
            Act::WindowShot => {
                if let Some(w) = self.focus.and_then(|slot| self.window(slot)) {
                    let id = w.id;
                    self.capture.get_or_insert(Capture::Window(id));
                }
            }
            Act::Launcher if self.chrome == Some(Chrome::Launcher) => self.set_chrome(None),
            Act::Launcher => self.set_chrome(Some(Chrome::Launcher)),
            Act::Keys if self.chrome == Some(Chrome::Keys) => self.set_chrome(None),
            Act::Keys => self.set_chrome(Some(Chrome::Keys)),
            Act::TaskManager => {
                if !self.queue_launch(TASKS.to_vec()) {
                    self.set_notice(b"launches are waiting");
                }
                self.set_chrome(None);
            }
            Act::Open(app) => {
                if !self.queue_launch(app.to_vec()) {
                    self.set_notice(b"launches are waiting");
                }
                self.set_chrome(None);
            }
            Act::Agent => {
                self.set_chrome(None);
                self.activate(self.agent_index());
            }
            Act::Panel => self.set_chrome(Some(Chrome::Panel(0))),
            Act::NextWindow | Act::PrevWindow => {
                let n = self.mru().count();
                if n == 0 {
                    return;
                }
                let current = self
                    .switching
                    .or(self.focus)
                    .or(self.back)
                    .map(|s| self.root(s));
                let at = self.mru().position(|s| Some(s) == current);
                let next = if act == Act::NextWindow {
                    at.map_or(0, |i| (i + 1) % n)
                } else {
                    (at.unwrap_or(0) + n - 1) % n
                };
                self.damage_shell();
                let selected = self.mru().nth(next);
                self.switching = selected;
                self.damage_shell();
            }
            Act::Close => {
                if let Some(f) = self.focus {
                    self.request_close(f);
                }
            }
            Act::Maximise => {
                if let Some(f) = self.focus
                    && !matches!(self.grab, Some(Grab::Move { .. } | Grab::Resize { .. }))
                {
                    self.toggle_max(f);
                }
            }
            Act::SnapLeft | Act::SnapRight => {
                if let Some(f) = self.focus
                    && self.grab.is_none()
                {
                    self.snap(f, self.side(act == Act::SnapRight));
                }
            }
            Act::Minimise => {
                if let Some(f) = self.focus {
                    self.minimise(f);
                }
            }
            Act::Move(dx, dy) | Act::Grow(dx, dy) => {
                let Some(f) = self.focus else { return };
                let Some(win) = self.window(f) else { return };
                let (x, y, w, h) = (win.x, win.y, win.w as i64, win.h as i64);
                if let Act::Grow(..) = act {
                    self.resize(f, w + dx, h + dy);
                } else {
                    self.move_to(f, x + dx, y + dy);
                }
            }
        }
    }

    /// The topmost window whose frame holds the pointer, unless the panel or an open launcher
    /// or agent area covers it.
    fn frame_at_pointer(&self) -> Option<usize> {
        let (px, py) = self.ptr;
        let popup = self
            .popup()
            .is_some_and(|(x, y, w, h)| Rect::new(x, y, w, h).contains(px, py));
        if py >= self.h - PANEL || popup {
            return None;
        }
        self.z.iter().rev().copied().find(|&s| {
            self.window(s)
                .is_some_and(|w| self.shown(s) && w.contains(self.ptr))
        })
    }

    /// A modal blocks the parent's hover feedback, motion and wheel as well as its presses.
    fn hit(&self) -> Option<usize> {
        self.frame_at_pointer().filter(|&s| self.target(s) == s)
    }

    /// The window and its title-bar button under the pointer: the close button is drawn red,
    /// the others lighter (#432); none during a grab.
    fn hot(&self) -> Option<(usize, (i64, i64, i64, i64))> {
        if self.grab.is_some() {
            return None;
        }
        let s = self.hit()?;
        let win = self.window(s)?;
        let (px, py) = self.ptr;
        let on = |b: Option<(i64, i64, i64, i64)>| {
            b.filter(|&(x, y, w, h)| Rect::new(x, y, w, h).contains(px, py))
        };
        let b = on(win.close_box())
            .or(on(win.max_box()))
            .or(on(win.min_box()))?;
        Some((s, b))
    }

    /// The pointer in the content coordinates of the window in `slot`, as an event carries it.
    fn local_ptr(&self, slot: usize) -> Option<(i32, i32)> {
        let (x, y) = self.window(slot)?.local(self.ptr);
        let clamp = |v: i64| v.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        Some((clamp(x), clamp(y)))
    }

    fn pointer_event(&mut self, slot: usize, buttons: u32, kind: QueueKind) -> bool {
        let Some((x, y)) = self.local_ptr(slot) else {
            return false;
        };
        self.enqueue(slot, Event::Pointer { x, y, buttons }, kind)
    }

    /// Only the report that dismisses the preview loses its accompanying wheel steps.
    pub fn mouse_report(&mut self, dx: i64, dy: i64, buttons: u32, dz: i32) {
        self.mouse_report_from(None, dx, dy, buttons, dz);
    }

    fn pointer_buttons(&mut self, source: PointerSource, buttons: u32) -> Option<u32> {
        let foreign =
            matches!(self.grab, Some(Grab::Move { source: owner, .. }) if owner != source);
        let (physical, routed) =
            self.mice
                .iter()
                .position(|m| m.source == source)
                .map_or((0, 0), |i| {
                    let old = self.mice.swap_remove(i);
                    (old.physical, old.routed)
                });
        // A press on wallpaper owns no grab. Another mouse may start a drag
        // there or elsewhere, but the original hold must never become a press.
        if self.grab.is_none() && !self.swallow && self.dismissed == 0 {
            for m in &mut self.mice {
                m.routed = 0;
            }
            self.buttons &= routed;
        }
        let others = self.mice.iter().fold(0, |bits, m| bits | m.routed);
        let fresh = if foreign {
            0
        } else {
            buttons & !physical & !others
        };
        let routed = (routed & buttons) | fresh;
        if buttons != 0 {
            if self.mice.len() == POINTER_SOURCES {
                return None;
            }
            self.mice.push(MouseButtons {
                source,
                physical: buttons,
                routed,
            });
        }
        (!foreign).then_some(others | routed)
    }

    /// PS/2 uses None. USB identifies one endpoint of one device generation.
    pub fn mouse_report_from(
        &mut self,
        source: PointerSource,
        dx: i64,
        dy: i64,
        buttons: u32,
        dz: i32,
    ) {
        let Some(buttons) = self.pointer_buttons(source, buttons) else {
            return;
        };
        let preview = self.switching.is_some();
        let (dx, dy) = self.speed.scale(dx, dy);
        self.pointer_from(source, dx, dy, buttons);
        if !preview {
            self.wheel(dz);
        }
    }

    /// A lost mouse cannot confirm a snap. Content still receives its button release.
    pub fn usb_mouse_detach(&mut self, source: (u64, u8)) {
        if let Some(Grab::Move {
            slot,
            source: owner,
            ..
        }) = self.grab
            && owner == Some(source)
        {
            self.click = None;
            self.cancel_grab(slot);
        }
        self.mouse_report_from(Some(source), 0, 0, 0, 0);
    }

    /// Pointer motion by `(dx, dy)` logical pixels (y grows downwards) with `buttons` held.
    /// A left press on a frame raises and focuses its window and grabs the title bar (move),
    /// an edge (resize: every border, the title bar's top `BORDER` rows and the corner zones,
    /// `Window::edges`). A content press owns the grab through the last release. Buttons
    /// that dismiss a menu or the switcher never reach the grab owner.
    /// Without a grab the window whose content is under the pointer gets the events.
    pub fn pointer(&mut self, dx: i64, dy: i64, buttons: u32) {
        if let Some(buttons) = self.pointer_buttons(None, buttons) {
            self.pointer_from(None, dx, dy, buttons);
        }
    }

    fn pointer_from(&mut self, source: PointerSource, dx: i64, dy: i64, buttons: u32) {
        let old = self.ptr;
        self.ptr = (
            old.0.saturating_add(dx).clamp(0, (self.w - 1).max(0)),
            old.1.saturating_add(dy).clamp(0, (self.h - 1).max(0)),
        );
        if self.ptr != old {
            self.damage_pointer(old);
            self.damage_pointer(self.ptr);
            // Over the panel, or just leaving it, the tip may appear, change or go.
            if old.1.max(self.ptr.1) >= self.h - PANEL {
                self.damage_tip();
            }
        }
        let masked = self.dismissed;
        self.dismissed &= buttons;
        let pressed = buttons & !self.buttons & !self.dismissed;
        if pressed != 0 && self.switching.is_some() {
            self.dismiss_switcher();
            self.dismissed |= pressed;
        } else if pressed != 0 && !self.swallow {
            let menu = self.z.iter().rev().copied().find(|&s| {
                self.window(s)
                    .is_some_and(|w| w.kind == WS_MENU && self.shown(s))
            });
            if let Some(m) = menu
                && self.hit() != Some(m)
            {
                self.close(m);
                if self.grab.is_some() {
                    // Another task still owns the original buttons and their releases.
                    self.dismissed |= pressed;
                } else {
                    self.swallow = true;
                }
            }
        }
        let buttons = buttons & !self.dismissed;
        if (masked != 0 || self.dismissed != 0) && buttons == self.buttons && old == self.ptr {
            return;
        }
        let pressed = buttons & !self.buttons;
        self.buttons = buttons;
        if self.swallow {
            self.swallow = buttons != 0;
            return;
        }
        if pressed != 0 && self.grab.is_none() && self.shell_press(pressed) {
            self.swallow = true;
            return;
        }
        if pressed != 0
            && self.grab.is_none()
            && let Some(s) = self.frame_at_pointer()
        {
            self.set_focus(Some(s));
            if self.focus != Some(s) {
                self.swallow = true;
                return;
            }
            self.engaged = true;
            if let Some(win) = self.window(s) {
                let (lx, ly) = win.local(self.ptr);
                let (w, h, wx, wy) = (win.w, win.h, win.x, win.y);
                let origin = win.restore.map_or((wx, wy), |r| (r.x, r.y));
                let edges = win.edges(self.ptr);
                let bar = ly < 0 && edges == 0;
                let close = win.on_close(self.ptr);
                let max = win.on_max(self.ptr);
                let min = win.on_min(self.ptr);
                let (now, ptr) = (self.now, self.ptr);
                let double = bar
                    && self.click.is_some_and(|(c, t, (cx, cy))| {
                        c == s
                            && now.saturating_sub(t) <= DOUBLE_MS
                            && (cx - ptr.0).abs() <= DOUBLE_PX
                            && (cy - ptr.1).abs() <= DOUBLE_PX
                    });
                if pressed & 1 != 0 {
                    let button = close || max || min;
                    self.click = (bar && !button && !double).then_some((s, now, ptr));
                }
                self.grab = if (0..w as i64).contains(&lx) && (0..h as i64).contains(&ly) {
                    Some(Grab::Content(s))
                } else if pressed & 1 == 0 {
                    None
                } else if close {
                    self.request_close(s);
                    None
                } else if min {
                    self.minimise(s);
                    self.swallow = true;
                    None
                } else if max || double {
                    self.toggle_max(s);
                    None
                } else if edges != 0 {
                    Some(Grab::Resize {
                        slot: s,
                        edges,
                        at: self.ptr,
                        frame: (wx, wy, w as i64, h as i64),
                    })
                } else if bar {
                    Some(Grab::Move {
                        slot: s,
                        source,
                        origin,
                        moved: false,
                        dx: self.ptr.0 - wx,
                        dy: self.ptr.1 - wy,
                    })
                } else {
                    None
                };
            }
        }
        if self.swallow {
            return;
        }
        match self.grab {
            Some(Grab::Move {
                slot,
                source,
                origin,
                moved,
                mut dx,
                dy,
            }) => {
                if !moved && self.ptr != old && pressed & 1 == 0 {
                    self.click = None;
                    if let Some(win) = self.window(slot)
                        && let Some(r) = win.restore
                    {
                        // Keep the same fraction of the title bar beneath the pointer.
                        dx = dx * (r.w as i64 + 2 * BORDER) / win.outer().2;
                        if !self.set_size(slot, r.w, r.h) {
                            self.cancel_grab(slot);
                            self.swallow = buttons != 0;
                            return;
                        }
                        if let Some(win) = &mut self.wins[slot] {
                            win.restore = None;
                        }
                    }
                    self.grab = Some(Grab::Move {
                        slot,
                        source,
                        origin,
                        moved: true,
                        dx,
                        dy,
                    });
                }
                // The parent can move by keyboard during a child grab. Only apply
                // the pointer anchor on axes the pointer actually moved along.
                let (mut x, mut y) = (self.ptr.0 - dx, self.ptr.1 - dy);
                if let Some(w) = self.window(slot).filter(|w| w.parent.is_some()) {
                    if self.ptr.0 == old.0 {
                        x = w.x;
                    }
                    if self.ptr.1 == old.1 {
                        y = w.y;
                    }
                }
                self.move_to(slot, x, y);
                if buttons & 1 == 0
                    && let Some(frame) = self.snap_preview()
                {
                    self.snap(slot, frame);
                }
            }
            Some(Grab::Resize {
                slot,
                edges,
                at,
                frame,
            }) => self.drag_edges(slot, edges, at, frame),
            Some(Grab::Content(slot)) => {
                let held = self.owned_buttons & buttons;
                let kind = if held != self.owned_buttons {
                    QueueKind::Release
                } else if pressed != 0 {
                    QueueKind::Press
                } else {
                    QueueKind::Motion
                };
                if self.pointer_event(slot, held | pressed, kind) {
                    self.owned_buttons = held | pressed;
                } else if kind == QueueKind::Release && pressed != 0 {
                    // A mixed report may lack room for the new press. The
                    // release is already reserved at this report's position.
                    self.pointer_event(slot, held, QueueKind::Release);
                    self.owned_buttons = held;
                }
                if self.owned_buttons == 0 {
                    self.end_grab();
                }
                return;
            }
            None => {
                let over = self.hit().filter(|&s| {
                    self.window(s).is_some_and(|w| {
                        let (x, y) = w.local(self.ptr);
                        (0..w.w as i64).contains(&x) && (0..w.h as i64).contains(&y)
                    })
                });
                if let Some(s) = over {
                    // Held buttons from outside content or a rejected press are not ours.
                    self.pointer_event(s, 0, QueueKind::Motion);
                }
            }
        }
        if buttons & 1 == 0 {
            self.end_grab();
        }
    }

    /// `dz` steps of the mouse wheel (positive toward the user): during a press held in a
    /// content that window gets a wheel event and during a move or resize nobody; else an open
    /// launcher under the pointer scrolls its list, or the window under it gets a wheel event.
    /// Focus and stacking stay (GUI9).
    pub fn wheel(&mut self, dz: i32) {
        if dz == 0 || self.switching.is_some() {
            return;
        }
        let (px, py) = self.ptr;
        let target = match self.grab {
            Some(Grab::Content(s)) => Some(s),
            Some(_) => return,
            None => None,
        };
        if target.is_none()
            && matches!(
                self.chrome,
                Some(Chrome::Launcher | Chrome::More | Chrome::Alerts | Chrome::Menu)
            )
            && let Some((x, y, w, h)) = self.popup()
            && Rect::new(x, y, w, h).contains(px, py)
        {
            if self.chrome == Some(Chrome::Menu) {
                self.menu_list.wheel(dz); // a menu over a window keeps its wheel (GUI56)
            } else if self.chrome == Some(Chrome::Alerts) {
                self.first_alert = ui::wheel_top(
                    self.first_alert,
                    dz,
                    self.history.len().saturating_sub(self.alert_rows()),
                );
            } else if self.chrome == Some(Chrome::More) {
                self.more.wheel(dz);
            } else {
                self.launcher.wheel(dz);
            }
            return self.damage_shell();
        }
        if let Some(s) = target.or_else(|| self.hit())
            && let Some((x, y)) = self.local_ptr(s)
        {
            self.send(s, Event::Wheel { x, y, dz });
        }
    }

    /// Consume at most one request after composition, including frames without damage.
    /// The writer returns the name only after the guest drive commits the whole file.
    pub fn capture(
        &mut self,
        s: &Surface,
        save: impl FnOnce(&[u8]) -> Option<alloc::string::String>,
    ) {
        let Some(request) = self.capture.take() else {
            return;
        };
        if self.live_session || self.capture_blocked() {
            return;
        }
        let (x0, y0, x1, y1) = match request {
            Capture::Screen => (0, 0, s.width(), s.height()),
            Capture::Window(id) => {
                let Some(win) = self
                    .focus
                    .and_then(|slot| self.window(slot))
                    .filter(|w| w.id == id)
                else {
                    return;
                };
                let (x, y, w, h) = win.outer();
                let edge = |v: i64, end: usize| (v.max(0) as usize * self.scale).min(end);
                (
                    edge(x, s.width()),
                    edge(y, s.height()),
                    edge(x + w, s.width()),
                    edge(y + h, s.height()),
                )
            }
        };
        let (w, h) = (x1 - x0, y1 - y0);
        let mut ppm = alloc::format!("P6\n{w} {h}\n255\n").into_bytes();
        // Surface dimensions are bounded. Refuse images larger than one journal.
        let bytes = w * h * 3;
        use crate::journal::{BLK, MAX_BLKS, capacity};
        if bytes == 0
            || ppm.len() + bytes > capacity(MAX_BLKS) * BLK
            || ppm.try_reserve_exact(bytes).is_err()
        {
            return;
        }
        for y in y0..y1 {
            for &pixel in s.row(y, x0, x1) {
                ppm.extend_from_slice(&s.pack(pixel).to_be_bytes()[1..]);
            }
        }
        if let Some(name) = save(&ppm) {
            self.post(b"Screenshot saved", name.as_bytes());
        }
    }

    /// Composes the damaged area onto `s`, a surface of the screen's size: the background, the
    /// windows from the bottom up with their frames and contents, then the pointer. Returns the
    /// area changed, `None` when nothing was damaged.
    pub fn compose(&mut self, s: &mut Surface) -> Option<Area> {
        let snap = self.snap_preview();
        if snap != self.drawn_snap {
            for frame in [snap, self.drawn_snap].into_iter().flatten() {
                self.damage(frame);
            }
            self.drawn_snap = snap;
        }
        let hot = self.hot();
        if hot != self.drawn_hot {
            for (_, b) in [hot, self.drawn_hot].into_iter().flatten() {
                self.damage(b);
            }
            self.drawn_hot = hot;
        }
        let cursor = self.cursor();
        if cursor != self.drawn_cursor {
            self.damage_pointer(self.ptr);
            self.drawn_cursor = cursor;
        }
        let (x0, y0, x1, y1) = self.damage.take()?;
        let k = self.scale as i64;
        let (sw, sh) = (s.width() as i64, s.height() as i64);
        let a = Area {
            x0: (x0 * k).clamp(0, sw) as usize,
            y0: (y0 * k).clamp(0, sh) as usize,
            // The strip a screen size not divisible by the scale leaves is background.
            x1: if x1 >= self.w {
                sw
            } else {
                (x1 * k).clamp(0, sw)
            } as usize,
            y1: if y1 >= self.h {
                sh
            } else {
                (y1 * k).clamp(0, sh)
            } as usize,
        };
        if a.x0 >= a.x1 || a.y0 >= a.y1 {
            return None;
        }
        s.set_clip(Some(a));
        // The desk: a gradient from top to bottom, one colour a line.
        let pal = ui::pal();
        for row in a.y0..a.y1 {
            let t = (row * 255 / sh.max(1) as usize) as u8;
            s.fill(
                0,
                row as i64,
                sw,
                1,
                look::mix(pal.desk_top, pal.desk_bottom, t),
            );
        }
        let mut look = core::mem::take(&mut self.look);
        self.draw_windows(s, &mut look, a);
        if let Some((x, y, w, h)) = snap {
            let (x, y, w, h, t) = (x * k, y * k, w * k, h * k, 3 * k);
            s.fill(x, y, w, t, pal.focus);
            s.fill(x, y + h - t, w, t, pal.focus);
            s.fill(x, y, t, h, pal.focus);
            s.fill(x + w - t, y, t, h, pal.focus);
        }
        self.draw_shell(s, &mut look);
        self.look = look;
        // The pointer: white, black edged, its hot spot on the pointer.
        let (px, py) = self.ptr;
        let (art, hot, transpose, mirror) = cursor.art();
        for (row, line) in art.iter().enumerate() {
            for (col, &b) in line.iter().enumerate() {
                let c = match b {
                    b'X' => 0,
                    b'o' => 0xFF_FFFF,
                    _ => continue,
                };
                let (mut dx, mut dy) = (col as i64 - hot.0, row as i64 - hot.1);
                if transpose {
                    (dx, dy) = (dy, dx);
                }
                if mirror {
                    dx = -dx;
                }
                s.fill((px + dx) * k, (py + dy) * k, k, k, c);
            }
        }
        s.set_clip(None);
        Some(a)
    }

    // Return the frame painting locals before drawing the shell on a 16 KiB syscall stack.
    fn draw_windows(&self, s: &mut Surface, look: &mut Look, a: Area) {
        let k = self.scale as i64;
        let hot = self.drawn_hot;
        for (slot, win) in self.stack() {
            let (x, y, w, h) = win.outer();
            let shadowed = (x - SHADOW, y - SHADOW, w + 2 * SHADOW, h + 2 * SHADOW + 2);
            if !self.shown(slot) || misses(a, shadowed, k) {
                continue;
            }
            let p = (x * k, y * k, w * k, h * k);
            // The focused window: a lighter frame and title bar, bright title text and an
            // accent line under the title bar, so it differs in shape as well as colour.
            let on = self.focus == Some(slot);
            let (frame, bar, fg) = if on {
                (ui::pal().frame_on, ui::pal().bar_on, ui::pal().fg)
            } else {
                (ui::pal().frame, ui::pal().idle_bar, ui::pal().dim)
            };
            look::shadow(s, p, SHADOW * k, 2 * k);
            look.round(s, p, RADIUS * k, frame, true, true);
            look.round(s, (p.0, p.1, p.2, TITLE * k), RADIUS * k, bar, true, false);
            if on {
                s.fill(p.0, p.1 + (TITLE - 1) * k, p.2, k, ui::pal().focus);
            }
            let mut buf = [0u8; 32];
            let at = (x + 12, y + (TITLE - LINE) / 2);
            let close = win.close_box();
            let max = win.max_box();
            let min = win.min_box();
            let buttons = [max, min].iter().flatten().count() as i64 * CLOSE;
            let room = w - 24 - close.map_or(0, |_| CLOSE + CLOSE_GAP) - buttons;
            // A not-responding mark keeps its room; the title is cut before it (GUI4).
            let mark = if win.hung {
                look.width(Face::Sans, HUNG).min(room)
            } else {
                0
            };
            let drawn = look.text(s, Face::Sans, at, k, win.shown(&mut buf), room - mark, fg);
            if win.hung {
                look.text(
                    s,
                    Face::Sans,
                    (at.0 + drawn, at.1),
                    k,
                    HUNG,
                    room - drawn,
                    fg,
                );
            }
            // The button under the pointer: the close button white on red, the others on a
            // lighter square.
            let lit = |b: Option<(i64, i64, i64, i64)>| b.is_some_and(|b| hot == Some((slot, b)));
            for (bx, by, bw, _) in [max, min].into_iter().flatten().filter(|&b| lit(Some(b))) {
                s.fill(bx * k, by * k, bw * k, bw * k, ui::pal().button_hot);
            }
            // The close button: a cross.
            if let Some((bx, by, bw, _)) = close {
                let (bx, by, bw) = (bx * k, by * k, bw * k);
                let fg = if lit(close) {
                    s.fill(bx, by, bw, bw, ui::pal().close_hot);
                    0xFF_FFFF
                } else {
                    fg
                };
                let arm = bw / 2;
                let pad = (bw - arm - k) / 2;
                for i in 0..arm {
                    s.fill(bx + pad + i, by + pad + i, k + 1, k, fg);
                    s.fill(bx + bw - pad - k - 1 - i, by + pad + i, k + 1, k, fg);
                }
            }
            // The maximise button: a square, or two overlapping ones while maximised.
            if let Some((bx, by, bw, _)) = max {
                let (bx, by, bw) = (bx * k, by * k, bw * k);
                let square = |s: &mut Surface, x: i64, y: i64, d: i64| {
                    s.fill(x, y, d, k, fg);
                    s.fill(x, y + d - k, d, k, fg);
                    s.fill(x, y, k, d, fg);
                    s.fill(x + d - k, y, k, d, fg);
                };
                if win.maximised() {
                    let (d, o) = (bw * 3 / 8, bw / 8);
                    square(s, bx + bw / 4 + o, by + bw / 4, d);
                    square(s, bx + bw / 4, by + bw / 4 + o, d);
                } else {
                    square(s, bx + bw / 4, by + bw / 4, bw / 2);
                }
            }
            // The minimise button: a line along the bottom of where the square would be.
            if let Some((bx, by, bw, _)) = min {
                let (bx, by, bw) = (bx * k, by * k, bw * k);
                s.fill(bx + bw / 4, by + bw * 3 / 4 - k, bw / 2, k, fg);
            }
            s.blit(
                (x + BORDER) * k,
                (y + TITLE) * k,
                win.w,
                &win.px,
                self.scale,
            );
        }
    }
}

/// Whether the logical rectangle `(x, y, w, h)` at scale `k` lies wholly outside `a`.
fn misses(a: Area, (x, y, w, h): (i64, i64, i64, i64), k: i64) -> bool {
    let (x0, y0, x1, y1) = (x * k, y * k, (x + w) * k, (y + h) * k);
    x1 <= a.x0 as i64 || y1 <= a.y0 as i64 || x0 >= a.x1 as i64 || y0 >= a.y1 as i64
}

/// The pointer's arrow inside the `POINTER` square: `X` black, `o` white.
const ARROW: [&[u8]; 15] = [
    b"X",
    b"XX",
    b"XoX",
    b"XooX",
    b"XoooX",
    b"XooooX",
    b"XoooooX",
    b"XooooooX",
    b"XoooooooX",
    b"XooooXXXXX",
    b"XoXooX",
    b"XX XooX",
    b"X  XooX",
    b"    XooX",
    b"     XX",
];

/// The left and right resize shape; transposed, the top and bottom one.
const EW: [&[u8]; 7] = [
    b"    X     X",
    b"   XX     XX",
    b"  XoXXXXXXXoX",
    b" XoooooooooooX",
    b"  XoXXXXXXXoX",
    b"   XX     XX",
    b"    X     X",
];

/// The top left and bottom right resize shape; mirrored, the other diagonal.
const NWSE: [&[u8]; 11] = [
    b"XXXXX",
    b"XoooX",
    b"XooX",
    b"XoXoX",
    b"XX XoX",
    b"    XoX",
    b"     XoX XX",
    b"      XoXoX",
    b"       XooX",
    b"      XoooX",
    b"      XXXXX",
];

/// The text bar.
const TEXT: [&[u8]; 15] = [
    b"XXX XXX", b"XooXooX", b"XXXoXXX", b"  XoX", b"  XoX", b"  XoX", b"  XoX", b"  XoX", b"  XoX",
    b"  XoX", b"  XoX", b"  XoX", b"XXXoXXX", b"XooXooX", b"XXX XXX",
];

/// The busy mark, an hourglass.
const BUSY: [&[u8]; 13] = [
    b"XXXXXXXXXXX",
    b" XoooooooX",
    b" XoXXXXXoX",
    b"  XoXXXoX",
    b"   XoXoX",
    b"    XoX",
    b"    XoX",
    b"   XoooX",
    b"  XoooooX",
    b" XoooXoooX",
    b" XooXXXooX",
    b" XoXXXXXoX",
    b"XXXXXXXXXXX",
];

/// The launcher's height with `n` applications: its title and a list of 1 to 8 rows.
fn launcher_h(n: usize) -> i64 {
    HEADER + 6 + ui::ROW * (n as i64).clamp(1, LAUNCHER_ROWS)
}

/// The launcher's list inside the launcher.
fn launcher_list(n: usize) -> Rect {
    Rect::new(0, HEADER, LAUNCHER_W, launcher_h(n) - HEADER)
}

/// Cells of the key list's two columns: the key's name and what it does.
const KEY_COLS: usize = 16;
const LABEL_COLS: usize = 27;

fn silence_button() -> Rect {
    Rect::new(202, 5, 92, 26)
}

/// The key list's width and height: a title, then `rows` rows of global keys.
fn keys_box(rows: usize) -> (i64, i64) {
    let w = 24 + (KEY_COLS + 1 + LABEL_COLS) as i64 * look::CELL;
    (w, HEADER + 6 + LINE * rows as i64)
}

/// The agent area's `Close` button inside it.
fn agent_close() -> Rect {
    Rect::new(10, AGENT_BOX.1 - 30, 72, 24)
}

fn grab_slot(g: Grab) -> usize {
    match g {
        Grab::Move { slot, .. } | Grab::Resize { slot, .. } | Grab::Content(slot) => slot,
    }
}

/// Bytes of a title with `HUNG` after it.
const LABEL: usize = TITLE_MAX + HUNG.len();

/// `t`, with ` (not responding)` after it for a window marked so (GUI4); `t` is a title, at
/// most `TITLE_MAX` bytes.
fn with_hung<'a>(t: &'a [u8], hung: bool, buf: &'a mut [u8; LABEL]) -> &'a [u8] {
    if !hung {
        return t;
    }
    buf[..t.len()].copy_from_slice(t);
    buf[t.len()..][..HUNG.len()].copy_from_slice(HUNG);
    &buf[..t.len() + HUNG.len()]
}

/// `win <id> proc <owner>` into `buf`; its length, at most 30.
fn title_text(buf: &mut [u8; 32], id: u32, owner: u32) -> usize {
    let mut n = 0;
    let mut put = |b: &[u8]| {
        buf[n..n + b.len()].copy_from_slice(b);
        n += b.len();
    };
    let num = |v: u32, d: &mut [u8; 10]| {
        let mut i = d.len();
        let mut v = v;
        loop {
            i -= 1;
            d[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                return i;
            }
        }
    };
    let (mut a, mut b) = ([0; 10], [0; 10]);
    let (i, j) = (num(id, &mut a), num(owner, &mut b));
    put(b"win ");
    put(&a[i..]);
    put(b" proc ");
    put(&b[j..]);
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::DARK;
    // Tests draw in the default dark theme (GUI33).
    const FRAME_ON: u32 = DARK.frame_on;
    const BAR_ON: u32 = DARK.bar_on;
    const FRAME: u32 = DARK.frame;
    const IDLE_BAR: u32 = DARK.idle_bar;
    const DESK_TOP: u32 = DARK.desk_top;
    const DESK_BOTTOM: u32 = DARK.desk_bottom;
    const PANEL_BG: u32 = DARK.panel_bg;
    const CLOSE_HOT: u32 = DARK.close_hot;
    const BUTTON_HOT: u32 = DARK.button_hot;
    use alloc::vec;

    fn switch(d: &mut Desk, mods: u32) {
        d.scan(0x38);
        d.key(9, mods);
        d.scan(0xB8);
    }

    fn desk() -> Desk {
        Desk::new(640, 480, 1)
    }

    #[test]
    fn gui22_workspace_keys_and_panel() {
        let mut d = desk();
        d.act(Act::SendTo(2));
        assert_eq!((d.workspace, d.focus()), (1, None));
        let a = d.create(1, 100, 60).unwrap();
        let b = d.create(2, 100, 60).unwrap();
        events(&mut d, b);
        for n in [0, 1, 5] {
            d.act(Act::SendTo(n));
            d.act(Act::Workspace(n));
        }
        assert!(events(&mut d, b).is_empty());
        assert_eq!(d.focus(), Some(b));
        for byte in [0xe0, 0x5b, 0x2a, 0x03, 0x83, 0xaa, 0xe0, 0xdb] {
            d.scan(byte);
        }
        assert_eq!(d.tasks(), [(a, 1)]);
        assert_eq!(d.focus(), Some(a));
        assert_eq!(events(&mut d, b), [Event::Focus(false)]);
        switch(&mut d, ALT);
        assert_eq!(d.focus(), Some(a));
        for n in [2, 3, 4, 1] {
            let x = d.workspace_button(n).parts().0 + 10;
            d.pointer(x - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 1);
            d.pointer(0, 0, 0);
            assert_eq!(d.workspace, n);
            assert_eq!(
                d.focus(),
                match n {
                    1 => Some(a),
                    2 => Some(b),
                    _ => None,
                }
            );
        }
        let mut keys = Bindings::default();
        assert_eq!(
            keys.set(row(b"close"), Some((SUPER | SHIFT, 0x34))),
            Err(E_EXIST)
        );
        keys.set(row(b"workspace2"), Some((SUPER, 0x78))).unwrap();
        d.keys = Bindings::load(&keys.encode());
        d.key(0x32, SUPER);
        assert_eq!(d.workspace, 1);
        d.key(0x78, SUPER);
        assert_eq!(d.focus(), Some(b));
    }

    #[test]
    fn gui22_upgrade_preserves_saved_keys() {
        let close = row(b"close");
        let second = row(b"workspace2");
        let key = (SUPER, 0x32);
        let file = b"key.close=Super+2\n";
        let mut b = Bindings::load(file);
        assert_eq!(b.action(key.0, key.1), Some(close));
        assert_eq!(
            Bindings::text(second, b.key(second)),
            b"key.workspace2=Unbound\n"
        );
        assert_eq!(b.encode(), file);
        assert_eq!(b.set(second, None), Err(E_EXIST));
        let mut freed = b.clone();
        freed.set(close, None).unwrap();
        assert_eq!(freed, Bindings::default());
        b.set(second, Some((SUPER, 0x78))).unwrap();
        assert_eq!(Bindings::load(&b.encode()), b);
        assert_eq!(b.action(SUPER, 0x78), Some(second));
        assert_eq!(Bindings::load(b"").action(key.0, key.1), Some(second));
    }

    #[test]
    fn gui22_partial_workspace_swap_keeps_defaults() {
        for partial in [
            &b"key.workspace1=Super+2\nkey.workspace2=Super+1"[..],
            b"key.workspace2=Super+1\n",
        ] {
            assert_eq!(Bindings::load(partial), Bindings::default());
        }
        let swap = b"key.workspace1=Super+2\nkey.workspace2=Super+1\n";
        let keys = Bindings::load(swap);
        assert_eq!(keys.encode(), swap);
        assert_eq!(keys.action(SUPER, 0x31), Some(row(b"workspace2")));
        assert_eq!(keys.action(SUPER, 0x32), Some(row(b"workspace1")));
    }

    #[test]
    fn gui22_remapped_escape_cancels_preview() {
        let (mut d, a) = one_window();
        let b = d.create(2, 100, 50).unwrap();
        d.minimise(b);
        d.keys = Bindings::load(b"key.workspace2=Alt+Esc\n");
        for byte in [0x38, 0x0f, 0x8f] {
            d.scan(byte);
        }
        assert_eq!(d.switching, Some(b));
        d.scan(0x01);
        assert_eq!(d.switching, None);
        for byte in [0x01, 0x81, 0xb8] {
            d.scan(byte);
        }
        assert_eq!((d.workspace, d.focus()), (1, Some(a)));
        assert!(d.window(b).unwrap().minimised());
        for byte in [0x38, 0x01, 0x81, 0xb8] {
            d.scan(byte);
        }
        assert_eq!((d.workspace, d.focus()), (2, None));
    }

    #[test]
    fn gui22_suppressed_repeat_keeps_other_usb_accent() {
        let (mut d, a) = one_window();
        d.set_input(Layout::De, 100);
        // Hold the digit of Super+1 after releasing Super on the first keyboard.
        for byte in [0xe0, 0x5b, 0x02, 0xe0, 0xdb] {
            d.usb_scan_from(1, byte);
        }
        for byte in [0x29, 0xa9] {
            d.usb_scan_from(2, byte);
        }
        d.usb_scan_from(1, 0x02);
        d.usb_scan_from(1, 0x82);
        for byte in [0x1e, 0x1e, 0x9e] {
            d.usb_scan_from(2, byte);
        }
        assert_eq!(
            events(&mut d, a),
            [b'^', b'a', b'a'].map(|c| Event::Key {
                code: u32::from(c),
                mods: 0
            })
        );
    }

    #[test]
    fn gui22_suppressed_arrow_consumes_its_prefix() {
        let (mut d, a) = one_window();
        d.keys = Bindings::load(b"key.move_up=Alt+X\nkey.workspace1=Alt+Up\n");
        assert_eq!(d.keys.action(ALT, K_UP), Some(row(b"workspace1")));
        for byte in [0x38, 0xe0, 0x48, 0xb8, 0xe0, 0x48, 0x1e, 0x9e, 0xe0, 0xc8] {
            d.scan(byte);
        }
        assert_eq!(
            events(&mut d, a),
            [Event::Key {
                code: 0x61,
                mods: 0
            }]
        );
    }

    #[test]
    fn gui22_once_per_press() {
        for usb in [false, true] {
            for remap in [false, true] {
                let mut d = desk();
                let a = d.create(1, 100, 60).unwrap();
                d.create(2, 100, 60).unwrap();
                let make = if remap {
                    d.keys.set(row(b"send_to2"), Some((SUPER, 0x78))).unwrap();
                    0x2d
                } else {
                    d.scan(0x2a);
                    0x03
                };
                d.scan(0xe0);
                d.scan(0x5b);
                let press = |d: &mut Desk, b| {
                    if usb {
                        d.usb_scan_from(9, b)
                    } else {
                        d.scan(b)
                    }
                };
                press(&mut d, make);
                press(&mut d, make);
                assert_eq!(d.focus(), Some(a), "usb={usb}, remap={remap}");
                press(&mut d, make | 0x80);
                press(&mut d, make);
                assert_eq!(d.focus(), None);
            }
        }
    }

    #[test]
    fn gui22_switch_holds_are_per_keyboard() {
        let mut d = desk();
        d.scan(0xe0);
        d.scan(0x5b);
        d.usb_scan_from(7, 3);
        assert_eq!(d.workspace, 2);
        d.act(Act::Workspace(1));
        d.usb_scan_from(7, 3);
        assert_eq!(d.workspace, 1);
        d.usb_scan_from(8, 3);
        assert_eq!(d.workspace, 2);
        d.act(Act::Workspace(1));
        d.usb_scan_from(8, 0x83);
        d.usb_scan_from(7, 3);
        assert_eq!(d.workspace, 1);
        d.usb_detach(7, &mut crate::hid::Typist::new(0));
        d.usb_scan_from(7, 3);
        assert_eq!(d.workspace, 2);
        d.scan(2);
        assert_eq!(d.workspace, 1);
        d.scan(0xff);
        d.act(Act::Workspace(2));
        for b in [0xe0, 0x5b, 2] {
            d.scan(b);
        }
        assert_eq!(d.workspace, 1);
    }

    #[test]
    fn gui22_switch_releases_grab_and_forgets_closed_focus() {
        let (mut d, a) = one_window();
        d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
        d.act(Act::Workspace(2));
        assert_eq!(
            events(&mut d, a),
            [
                pointer_at_row_six(7, 1),
                pointer_at_row_six(7, 0),
                Event::Focus(false)
            ]
        );
        d.pointer(0, 0, 0);
        d.close(a);
        let reused = d.create(1, 100, 50).unwrap();
        assert_eq!(a, reused);
        d.act(Act::Workspace(1));
        assert_eq!(d.focus(), None);
        d.act(Act::Workspace(2));
        assert_eq!(d.focus(), Some(reused));
    }

    #[test]
    fn gui22_shifted_glyph_wins_over_digit_alias() {
        let mut d = desk();
        let a = d.create(1, 100, 60).unwrap();
        d.keys = Bindings::load(b"key.close=Super+Shift+!\n");
        events(&mut d, a);
        for b in [0xe0, 0x5b, 0x2a, 0x02, 0x82] {
            d.scan(b);
        }
        assert_eq!(events(&mut d, a), [Event::Close]);
        d.keys = Bindings::load(b"key.send_to1=Super+X\n");
        for b in [0x02, 0x02, 0x82] {
            d.scan(b);
        }
        assert_eq!(
            events(&mut d, a),
            [Event::Key {
                code: 0x21,
                mods: SUPER | SHIFT
            }; 2]
        );
        d.set_input(Layout::Uk, 100);
        d.scan(0x04); // UK Shift+3 has no ASCII glyph.
        assert_eq!(d.focus(), None);
        d.key(0x33, SUPER);
        assert_eq!(d.focus(), Some(a));
    }

    #[test]
    fn gui22_transients_and_hidden_damage() {
        for scale in [1, 2] {
            let (w, h) = (640 * scale, 480 * scale);
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut d = Desk::new(w, h, scale);
            let p = d.create(1, 160, 80).unwrap();
            put(&mut d, p, 20, 20);
            d.key(0x34, SUPER | SHIFT);
            let a = d.create(2, 100, 60).unwrap();
            d.compose(&mut s);
            let c = d.create_child(1, p, WS_MODAL, [20, 10, 80, 40]).unwrap();
            assert_eq!(d.focus(), Some(a));
            d.set_title(p, b"Hidden").unwrap();
            d.draw(p, (0, 0, 1, 1), &[0x123456]).unwrap();
            assert_eq!(d.compose(&mut s), None);
            d.pointer(23 - d.ptr.0, 44 - d.ptr.1, 0);
            assert_eq!(d.hit(), None);
            d.pointer(300, 200, 0);
            d.key(0x34, SUPER);
            assert_eq!(d.focus(), Some(c));
            d.compose(&mut s);
            assert_eq!(s.get(23 * scale, 44 * scale), 0x123456);
            d.key(0x32, SUPER | SHIFT);
            assert_eq!((d.focus(), d.tasks()), (None, vec![]));
            d.key(9, ALT);
            assert_eq!(d.preview(), None);
            d.key(0x32, SUPER);
            assert_eq!(d.tasks(), [(p, 1)]);
            assert_eq!(d.focus(), Some(c));
            events(&mut d, c);
            d.key(0x77, SUPER);
            assert_eq!(events(&mut d, c), [Event::Close]);
            d.close(c);
            assert_eq!(d.focus(), Some(p));
            d.key(0x31, SUPER);
            d.close(p);
            assert_eq!(d.focus(), Some(a));
            d.key(0x32, SUPER);
            assert_eq!(d.focus(), None);
        }
    }

    /// Puts the window of `slot` at `(x, y)`, where the tests below expect it.
    fn put(d: &mut Desk, slot: usize, x: i64, y: i64) {
        let w = d.wins[slot].as_mut().unwrap();
        (w.x, w.y) = (x, y);
        d.damage((0, 0, d.w, d.h));
    }

    #[test]
    fn new_windows_are_centred_and_cascade() {
        let mut d = desk();
        let a = d.create(1, 200, 100).unwrap();
        let w = d.window(a).unwrap();
        // 206 by 127 in 640 by 452 above the panel.
        assert_eq!((w.x, w.y), ((640 - 206) / 2, (480 - PANEL - 127) / 2));
        let b = d.create(1, 200, 100).unwrap();
        assert_eq!(d.window(b).unwrap().x, (640 - 206) / 2 + 24);
        let c = d.create(1, 1000, 1000).unwrap();
        assert_eq!((d.window(c).unwrap().x, d.window(c).unwrap().y), (8, 8));
    }

    #[test]
    fn cascade_respects_the_work_area_only_when_the_frame_fits() {
        let mut d = Desk::new(1920, 1080, 2);
        for _ in 0..7 {
            let slot = d.create(1, 20, 20).unwrap();
            d.close(slot);
        }
        let slot = d.create(1, 760, 420).unwrap();
        assert_eq!(d.window(slot).unwrap().outer(), (194, 65, 766, 447));
        d.close(slot);
        for (w, h, x, y) in [(954, 485, 0, 0), (953, 484, 1, 1), (955, 485, 48, 48)] {
            let slot = d.create(1, w, h).unwrap();
            let win = d.window(slot).unwrap();
            assert_eq!((win.x, win.y), (x, y));
            d.close(slot);
        }
    }

    fn events(d: &mut Desk, slot: usize) -> Vec<Event> {
        core::iter::from_fn(|| d.event(slot)).collect()
    }

    #[test]
    fn pending_wakes_a_waiter() {
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap();
        assert!(d.pending(a)); // its focus event
        events(&mut d, a);
        assert!(!d.pending(a));
        d.key(u32::from(b'x'), 0);
        assert!(d.pending(a));
        events(&mut d, a);
        assert!(!d.pending(a));
        d.close(a);
        assert!(d.pending(a)); // no window: the wait ends, `event` says why
        assert!(d.pending(99));
    }

    #[test]
    fn create_limits() {
        let mut d = desk();
        assert_eq!(d.create(1, 0, 5), Err(E_INVAL));
        assert_eq!(d.create(1, 5, MAX_SIDE + 1), Err(E_INVAL));
        assert_eq!(d.create(1, usize::MAX, 1), Err(E_INVAL));
        for _ in 0..PER_OWNER {
            d.create(1, 10, 10).unwrap();
        }
        assert_eq!(d.create(1, 10, 10), Err(E_LIMIT));
        for o in 2..5 {
            for _ in 0..PER_OWNER {
                d.create(o, 1, 1).unwrap();
            }
        }
        assert_eq!(d.create(9, 1, 1), Err(E_LIMIT)); // 16 windows
        let mut d = desk();
        d.create(1, MAX_SIDE, MAX_SIDE).unwrap(); // the whole pixel budget
        assert_eq!(d.create(2, 1, 1), Err(E_LIMIT));
        d.close(0);
        assert_eq!(d.create(2, 1, 1), Ok(0));
    }

    #[test]
    fn malformed_draws_change_nothing() {
        let mut d = desk();
        let s = d.create(1, 4, 3).unwrap();
        let all = vec![0x11; 12];
        d.draw(s, (0, 0, 4, 3), &all).unwrap();
        for (rect, n) in [
            ((1, 0, 4, 3), 12),             // past the right edge
            ((0, 3, 1, 1), 1),              // below the content
            ((0, 0, 2, 2), 3),              // a length that is not w * h
            ((usize::MAX, 0, 2, 1), 2),     // overflow
            ((0, 0, usize::MAX, 2), 2),     // overflow of w * h
            ((0, usize::MAX - 1, 1, 3), 3), // overflow of y + h
        ] {
            assert_eq!(d.draw(s, rect, &vec![0x22; n]), Err(E_INVAL), "{rect:?}");
        }
        assert_eq!(d.draw(5, (0, 0, 1, 1), &[0]), Err(E_INVAL)); // an empty slot
        assert_eq!(d.draw(99, (0, 0, 1, 1), &[0]), Err(E_INVAL));
        assert!(d.window(s).unwrap().px.iter().all(|&p| p == 0x11));
        d.draw(s, (1, 1, 2, 2), &[1, 2, 3, 4]).unwrap();
        d.draw(s, (3, 2, 0, 0), &[]).unwrap();
        let px = &d.window(s).unwrap().px;
        assert_eq!(&px[4..8], &[0x11, 1, 2, 0x11]);
        assert_eq!(&px[8..12], &[0x11, 3, 4, 0x11]);
    }

    #[test]
    fn keyboard_focus_and_navigation() {
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap();
        let b = d.create(2, 100, 50).unwrap();
        assert_eq!(d.focus(), Some(b));
        assert_eq!(events(&mut d, a), [Event::Focus(true), Event::Focus(false)]);
        assert_eq!(events(&mut d, b), [Event::Focus(true)]);
        d.key(u32::from(b'x'), 0);
        assert_eq!(events(&mut d, b), [Event::Key { code: 120, mods: 0 }]);
        // Alt+Tab returns to the previously focused window.
        switch(&mut d, ALT);
        assert_eq!(d.focus(), Some(a));
        assert_eq!(d.stack().map(|w| w.0).collect::<Vec<_>>(), [b, a]);
        assert_eq!(events(&mut d, a), [Event::Focus(true)]);
        assert_eq!(events(&mut d, b), [Event::Focus(false)]);
        switch(&mut d, ALT);
        assert_eq!(d.focus(), Some(b));
        // Alt+arrows move the focused window, Alt+Shift+arrows resize it.
        let (x, y) = (d.window(b).unwrap().x, d.window(b).unwrap().y);
        d.key(K_RIGHT, ALT);
        d.key(K_DOWN, ALT);
        assert_eq!(
            (d.window(b).unwrap().x, d.window(b).unwrap().y),
            (x + 8, y + 8)
        );
        d.draw(b, (0, 0, 1, 1), &[7]).unwrap();
        events(&mut d, b);
        d.key(K_RIGHT, ALT | SHIFT);
        d.key(K_UP, ALT | SHIFT);
        let w = d.window(b).unwrap();
        assert_eq!((w.w, w.h, w.px[0]), (108, 42, 7));
        // Two resizes before a read arrive as the last one.
        assert_eq!(events(&mut d, b), [Event::Resize { w: 108, h: 42 }]);
        // The size stops at the minimum, the position at the screen.
        for _ in 0..100 {
            d.key(K_LEFT, ALT | SHIFT);
            d.key(K_UP, ALT);
        }
        let w = d.window(b).unwrap();
        assert_eq!((w.w, w.y), (MIN_W, 0));
        // Other keys with Alt go to the window.
        d.key(u32::from(b'q'), ALT);
        assert_eq!(
            events(&mut d, b).last(),
            Some(&Event::Key {
                code: 113,
                mods: ALT
            })
        );
    }

    /// The characters typed with `bytes`, and every press's modifiers.
    fn typed(k: &mut Keys, bytes: &[u8]) -> (Vec<u8>, Vec<u32>) {
        bytes
            .iter()
            .flat_map(|&b| k.scan(b))
            .map(|(c, m)| (c as u8, m))
            .unzip()
    }

    #[test]
    fn gui37_layouts_and_dead_keys() {
        use crate::kbd::Layout;
        let mut de = Keys::new(Layout::De);
        // y and z swap; Shift+2 is a quote; AltGr+Q is @ without Alt; AltGr+A stays Alt+a.
        let (text, mods) = typed(&mut de, &[0x15, 0x2C, 0x2A, 0x03, 0xAA]);
        assert_eq!((&text[..], &mods[..]), (&b"zy\""[..], &[0, 0, SHIFT][..]));
        let (text, mods) = typed(&mut de, &[0xE0, 0x38, 0x10, 0x1E, 0xE0, 0xB8]);
        assert_eq!((&text[..], &mods[..]), (&b"@a"[..], &[0, ALT][..]));
        // Left Alt is never AltGr.
        assert_eq!(
            typed(&mut de, &[0x38, 0x10, 0xB8]),
            (b"q".to_vec(), vec![ALT])
        );
        // Dead ^: Space gives it alone, a letter follows it, Escape drops it, a second dead
        // key gives both, and a key without an ASCII character keeps it waiting.
        assert_eq!(typed(&mut de, &[0x29, 0xA9, 0x39]).0, b"^");
        assert_eq!(typed(&mut de, &[0x29, 0x1E]).0, b"^a");
        assert_eq!(typed(&mut de, &[0x29, 0x01]).0, b"\x1b");
        assert_eq!(
            typed(&mut de, &[0x29, 0x1D, 0x2A, 0x01, 0x81, 0xAA, 0x9D, 0x1E]),
            (b"\x1ba".to_vec(), vec![CTRL | SHIFT, 0])
        );
        assert_eq!(typed(&mut de, &[0x29, 0x2A, 0x0D, 0xAA]).0, b"^`");
        assert_eq!(
            typed(&mut de, &[0x29, 0x28, 0xE0, 0x48, 0x12]).0[1..],
            *b"^e"
        );
        // With Ctrl the dead key is its accent at once, for shortcuts.
        assert_eq!(
            typed(&mut de, &[0x1D, 0x29, 0x9D]),
            (b"^".to_vec(), vec![CTRL])
        );
        // A waiting accent survives modifiers and an overrun keeps the layout.
        assert_eq!(typed(&mut de, &[0x29, 0x2A, 0x12, 0xAA]).0, b"^E");
        assert_eq!(typed(&mut de, &[0xFF, 0x15]).0, b"z");
        let mut intl = Keys::new(Layout::UsIntl);
        assert_eq!(
            typed(&mut intl, &[0x28, 0x39, 0x2A, 0x28, 0xAA, 0x1E]).0,
            b"'\"a"
        );
        assert_eq!(
            typed(&mut intl, &[0x29, 0x29, 0x2A, 0x07, 0xAA, 0x39]).0,
            b"``^"
        );
        // US-International has no AltGr: right Alt stays Alt.
        assert_eq!(
            typed(&mut intl, &[0xE0, 0x38, 0x10, 0xE0, 0xB8]),
            (b"q".to_vec(), vec![ALT])
        );
        // A desk's layout reaches both decoders and drops a waiting accent.
        let mut d = desk();
        let a = d.create(1, 10, 10).unwrap();
        events(&mut d, a);
        d.set_input(Layout::De, 100);
        for b in [0x15, 0x95, 0x29, 0xA9] {
            d.scan(b);
        }
        d.set_input(Layout::Us, 100);
        d.usb_scan(0x15);
        d.scan(0x29);
        let keys: Vec<_> = events(&mut d, a)
            .into_iter()
            .filter_map(|e| match e {
                Event::Key { code, .. } => Some(code as u8),
                _ => None,
            })
            .collect();
        assert_eq!(keys, b"zy`");
    }

    #[test]
    fn gui37_usb_accent_detach_and_altgr() {
        let mut d = desk();
        let a = d.create(1, 10, 10).unwrap();
        events(&mut d, a);
        d.set_input(Layout::De, 100);
        let mut keyboard = crate::hid::Typist::new(0x2b);
        for departing in [2, 1] {
            d.usb_scan_from(1, 0x29);
            d.usb_scan_from(1, 0xa9);
            d.usb_detach(departing, &mut keyboard);
            d.usb_scan_from(1, 0x1e);
            d.usb_scan_from(1, 0x9e);
        }
        for (modifier, letter) in SOURCES {
            for right in [true, false] {
                if right {
                    modifier(&mut d, 0xe0);
                }
                modifier(&mut d, 0x38);
                letter(&mut d, 0x10);
                letter(&mut d, 0x90);
                if right {
                    modifier(&mut d, 0xe0);
                }
                modifier(&mut d, 0xb8);
            }
        }
        let keys: Vec<_> = events(&mut d, a)
            .into_iter()
            .filter_map(|e| match e {
                Event::Key { code, mods } => Some((code as u8, mods)),
                _ => None,
            })
            .collect();
        assert_eq!(
            keys,
            [
                (b'^', 0),
                (b'a', 0),
                (b'a', 0),
                (b'@', 0),
                (b'q', ALT),
                (b'@', 0),
                (b'q', ALT)
            ]
        );
    }

    #[test]
    fn gui37_pointer_speed() {
        let mut s = Speed::new(50);
        // Odd steps carry their half; a move and its reverse come home.
        let steps: Vec<_> = [1, 1, 1, -3, 127]
            .iter()
            .map(|&d| s.scale(d, -d).0)
            .collect();
        assert_eq!(steps, [0, 1, 0, -1, 63]);
        assert_eq!(s.scale(1, 0).0, 1);
        let mut fast = Speed::new(400);
        assert_eq!(fast.scale(-127, 3), (-508, 12));
        let mut s = Speed::new(25);
        assert_eq!((0..8).map(|_| s.scale(1, 1).1).sum::<i64>(), 2);
        assert_eq!(Speed::new(400).scale(i64::MAX, i64::MIN).0, i64::MAX / 100);
        let mut d = desk();
        d.mouse_report(-10_000, -10_000, 0, 0);
        d.set_input(crate::kbd::Layout::Us, 200);
        d.mouse_report(10, 7, 0, 0);
        assert_eq!(d.ptr, (20, 14));
        d.set_input(crate::kbd::Layout::Us, 50);
        d.mouse_report(5, 5, 0, 0);
        d.mouse_report(5, 5, 0, 0);
        assert_eq!(d.ptr, (25, 19));
    }

    #[test]
    fn scan_codes() {
        let mut k = Keys::default();
        let mut keys = |bytes: &[u8]| bytes.iter().flat_map(|&b| k.scan(b)).collect::<Vec<_>>();
        assert_eq!(keys(&[0x1E, 0x9E]), [(u32::from(b'a'), 0)]);
        assert_eq!(
            keys(&[0x2A, 0x1E, 0x9E, 0xAA, 0x1E]),
            [(65, SHIFT), (97, 0)]
        );
        assert_eq!(keys(&[0x38, 0x0F, 0x8F, 0xB8]), [(9, ALT)]);
        // An extended arrow with the fake shifts some keyboards send around it.
        assert_eq!(
            keys(&[0xE0, 0x2A, 0xE0, 0x4D, 0xE0, 0xCD, 0xE0, 0xAA]),
            [(K_RIGHT, 0)]
        );
        assert_eq!(keys(&[0x1D, 0x2E, 0x9D]), [(u32::from(b'c'), CTRL)]);
        // GUI27: Esc stays Esc under Shift and Ctrl, unlike the original's Shift table.
        assert_eq!(
            keys(&[0x1D, 0x2A, 0x01, 0x81, 0xAA, 0x9D]),
            [(0x1B, CTRL | SHIFT)]
        );
        assert_eq!(keys(&[0x3B, 0xE0, 0x5B]), []); // F1 has no code; a Windows key is a modifier
        assert_eq!(keys(&[0x39, 0xE0, 0xDB, 0x39]), [(0x20, SUPER), (0x20, 0)]);
        // The right Windows key, with Shift; a bare 0x5B is no Windows key.
        assert_eq!(
            keys(&[0xE0, 0x5C, 0x2A, 0x1E, 0xAA, 0xE0, 0xDC, 0x5B, 0x1E]),
            [(65, SUPER | SHIFT), (97, 0)]
        );
        // Releasing one of a pair keeps the other's bit; Ctrl and Alt have pairs too.
        assert_eq!(
            keys(&[0xE0, 0x5B, 0xE0, 0x5C, 0xE0, 0xDB, 0x39, 0xE0, 0xDC, 0x39]),
            [(0x20, SUPER), (0x20, 0)]
        );
        assert_eq!(
            keys(&[
                0x2A, 0x36, 0xAA, 0x1E, 0x1D, 0xE0, 0x1D, 0x9D, 0x1E, 0xB6, 0xE0, 0x9D
            ]),
            [(65, SHIFT), (65, SHIFT | CTRL)]
        );
        // An overrun releases every modifier.
        assert_eq!(keys(&[0x38, 0x2A, 0xFF, 0x1E]), [(97, 0)]);
    }

    #[test]
    fn credential_capture_lifetime() {
        for mods in [0, ALT] {
            let mut d = desk();
            let mut px = vec![0; 640 * 480];
            let mut s = Surface::new(640, 480, 640, true, &mut px).unwrap();
            let parent = d.create(7, 240, 128).unwrap();
            let rect = [8, 8, 96, 48];
            d.key(K_PRINT, mods);
            assert!(d.capture.is_some());
            assert_eq!(d.credential_modal(8, parent, rect), Err(E_INVAL));
            assert!(d.capture.is_some());
            let child = d.credential_modal(7, parent, rect).unwrap();
            assert!(d.capture.is_none());
            d.draw(child, (0, 0, 96, 48), &[0x17cf59; 96 * 48]).unwrap();
            d.compose(&mut s);
            d.key(K_PRINT, mods);
            assert!(d.capture.is_none());
            assert!(d.resize(child, 112, 64));
            let other = d.create(8, 144, 64).unwrap();
            d.key(K_PRINT, mods);
            assert!(d.capture.is_none());
            d.capture = Some(Capture::Screen);
            d.capture(&s, |_| panic!("capture during protection"));
            d.close(other);
            d.close(child);
            let reused = d.create_child(7, parent, WS_MODAL, rect).unwrap();
            assert_eq!(child, reused);
            d.compose(&mut s);
            d.key(K_PRINT, mods);
            let mut saved = false;
            d.capture(&s, |image| {
                let sentinel = [0x17, 0xcf, 0x59].repeat(4);
                assert!(!image.windows(12).any(|p| p == sentinel));
                saved = true;
                None
            });
            assert!(saved);
            d.close(reused);
            d.credential_modal(7, parent, rect).unwrap();
            d.key(K_PRINT, mods);
            d.close(parent);
            assert!(!d.capture_blocked());
            assert!(d.capture.is_none());
        }
    }

    #[test]
    fn screenshot_edges() {
        let mut d = desk();
        let mut px = vec![0; 640 * 480];
        let s = Surface::new(640, 480, 640, true, &mut px).unwrap();
        d.key(K_PRINT, ALT);
        let a = d.create(1, 80, 40).unwrap();
        d.capture(&s, |_| panic!("no focus at request"));
        d.key(K_PRINT, ALT);
        d.close(a);
        assert_eq!(d.create(1, 80, 40).unwrap(), a);
        d.capture(&s, |_| panic!("reused slot"));
        d.key(K_PRINT, ALT);
        d.key(0x6b, SUPER);
        d.key(0x1b, 0);
        d.capture(&s, |_| panic!("interrupted focus"));
        d.set_live_session(true);
        d.key(K_PRINT, 0);
        d.capture(&s, |_| panic!("no installed drive"));
        d.set_live_session(false);
        for b in [0xe0, 0x2a, 0xe0, 0x37] {
            d.scan(b);
        }
        d.key(K_PRINT, ALT); // cannot replace a pending screen
        let mut calls = 0;
        d.capture(&s, |p| {
            assert!(p.starts_with(b"P6\n640 480\n255\n"));
            calls += 1;
            None // failed commit
        });
        assert_eq!(calls, 1);
        assert!(d.history.is_empty());
        for b in [0xe0, 0x37, 0xe0, 0xb7, 0xe0, 0xaa] {
            d.scan(b);
        }
        d.capture(&s, |_| panic!("repeat or release"));
        for b in [0x38, 0x54, 0xd4, 0xb8] {
            d.scan(b);
        }
        assert_eq!(d.ps2.mods(), 0);
        d.capture(&s, |p| {
            assert!(p.starts_with(b"P6\n86 67\n255\n"));
            Some("Shot0001.PPM".into())
        });
        assert_eq!(d.notice(), b"Shot0001.PPM");
        assert_eq!(d.history.len(), 1);
        assert_eq!(d.history[0].title, b"Screenshot saved");
        d.capture(&s, |_| panic!("already consumed"));

        // Alt from PS/2 and Print Screen from USB share modifiers. Typematic
        // makes and the synthetic release on detach must not take another shot.
        let mut usb = crate::hid::Typist::new(0);
        d.scan(0x38);
        usb.report(&[0, 0, 0x46, 0, 0, 0, 0, 0], 0, &mut |b| d.usb_scan(b))
            .unwrap();
        assert!(matches!(d.capture.take(), Some(Capture::Window(_))));
        usb.poll(1000, &mut |b| d.usb_scan(b));
        d.usb_detach(0, &mut usb);
        d.scan(0xb8);
        assert!(d.capture.is_none());
        assert_eq!(d.usb.mods() | d.ps2.mods(), 0);
        for b in [0x1d, 0xe0, 0x37, 0xe0, 0xb7, 0x9d] {
            d.scan(b);
        }
        assert!(d.capture.is_none());
    }

    #[test]
    fn screenshot_names() {
        let mut entries = [
            vec![b"Shot0001.PPM".to_vec()],
            vec![
                b"Shot0003.PPM".to_vec(),
                b"Shot0002.PPM.tmp".to_vec(),
                b"Shot0002x.PPM".to_vec(),
                b"Shot0000.PPM".to_vec(),
                b"Shot-002.PPM".to_vec(),
            ],
        ];
        assert_eq!(screenshot_name(&entries).as_deref(), Some("Shot0002.PPM"));
        entries[1] = (2..=SHOT_LIMIT)
            .rev()
            .map(|n| alloc::format!("Shot{n:04}.PPM").into_bytes())
            .collect();
        assert_eq!(screenshot_name(&entries), None);
        entries[1].remove(0);
        assert_eq!(screenshot_name(&entries).as_deref(), Some("Shot9999.PPM"));
    }

    #[test]
    fn screenshot_two_keyboards() {
        let mut d = desk();
        let mut a = crate::hid::Typist::new(0);
        let mut b = crate::hid::Typist::new(0);
        let down = [0, 0, 0x46, 0, 0, 0, 0, 0];
        for keyboard in [&mut a, &mut b] {
            keyboard
                .report(&down, 0, &mut |byte| d.usb_scan(byte))
                .unwrap();
            assert!(matches!(d.capture.take(), Some(Capture::Screen)));
        }
        b.report(&[0; 8], 1, &mut |byte| d.usb_scan(byte)).unwrap();
        a.poll(1000, &mut |byte| d.usb_scan(byte));
        a.report(&down, 1001, &mut |byte| d.usb_scan(byte)).unwrap();
        d.usb_detach(0, &mut a);
        assert!(d.capture.is_none());
        a.report(&down, 1002, &mut |byte| d.usb_scan(byte)).unwrap();
        assert!(matches!(d.capture, Some(Capture::Screen)));
    }

    #[test]
    fn screenshot_pixels() {
        for scale in [1, 2] {
            let (w, h) = (320 * scale + 1, 240 * scale + 1);
            for bgr in [false, true] {
                let mut px = vec![0xDEADBEEF; (w + 7) * h];
                let mut s = Surface::new(w, h, w + 7, bgr, &mut px).unwrap();
                let mut d = Desk::new(w, h, scale);
                let a = d.create(1, 80, 40).unwrap();
                put(&mut d, a, -3, 19);
                d.compose(&mut s);
                for (mods, x1, y0, y1) in [(0, w, 0, h), (ALT, 83 * scale, 19 * scale, 86 * scale)]
                {
                    let mut want = alloc::format!("P6\n{x1} {}\n255\n", y1 - y0).into_bytes();
                    for y in y0..y1 {
                        for x in 0..x1 {
                            let rgb = s.get(x, y);
                            want.extend([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
                        }
                    }
                    d.key(K_PRINT, mods);
                    let mut saved = false;
                    d.capture(&s, |p| {
                        assert!(p == want);
                        saved = true;
                        Some("test.PPM".into())
                    });
                    assert!(saved);
                }
            }
        }
    }

    #[test]
    fn global_keys() {
        // One action per key, and only exact modifiers act.
        for (i, g) in GLOBAL_KEYS.iter().enumerate() {
            assert!(GLOBAL_KEYS[..i].iter().all(|h| (h.0, h.1) != (g.0, g.1)));
        }
        let (mut d, _a, b) = shell_desk();
        d.key(u32::from(b' '), SUPER);
        assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Launcher), None));
        d.key(u32::from(b' '), SUPER);
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        d.key(u32::from(b' '), ALT);
        d.key(u32::from(b' '), SUPER); // either binding closes what the other opened
        assert_eq!(d.chrome(), None);
        events(&mut d, b);
        for mods in [SUPER | SHIFT, ALT | CTRL, CTRL] {
            d.key(u32::from(b' '), mods);
        }
        d.key(9, ALT | CTRL);
        d.key(u32::from(b'x'), SUPER);
        assert_eq!(d.chrome(), None);
        assert_eq!(
            events(&mut d, b),
            [
                Event::Key {
                    code: 0x20,
                    mods: SUPER | SHIFT
                },
                Event::Key {
                    code: 0x20,
                    mods: ALT | CTRL
                },
                Event::Key {
                    code: 0x20,
                    mods: CTRL
                },
                Event::Key {
                    code: 9,
                    mods: ALT | CTRL
                },
                Event::Key {
                    code: u32::from(b'x'),
                    mods: SUPER
                },
            ]
        );
    }

    #[test]
    fn pointer_focus_move_resize_and_content() {
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap(); // frame at 16,16
        let b = d.create(2, 100, 50).unwrap(); // frame at 40,40, on top
        put(&mut d, a, 16, 16);
        put(&mut d, b, 40, 40);
        events(&mut d, a);
        events(&mut d, b);
        d.pointer(-1000, -1000, 0);
        assert_eq!(d.ptr, (0, 0));
        // Press on a's title bar where b does not cover it: a comes on top with the focus.
        d.pointer(20, 20, 1);
        assert_eq!(d.focus(), Some(a));
        assert_eq!(d.stack().last().map(|w| w.0), Some(a));
        // Dragging moves it; releasing ends the move.
        d.pointer(30, 5, 1);
        d.pointer(0, 0, 0);
        assert_eq!((d.window(a).unwrap().x, d.window(a).unwrap().y), (46, 21));
        d.pointer(10, 10, 0);
        assert_eq!(d.window(a).unwrap().x, 46);
        // The bottom right corner of a's frame: 46 + 106 - 1, 21 + 65 - 1.
        let at = d.ptr;
        d.pointer(151 - at.0, 85 - at.1, 1);
        d.pointer(20, 10, 1);
        d.pointer(0, 0, 0);
        let w = d.window(a).unwrap();
        assert_eq!((w.w, w.h), (120, 60));
        // A press in a's content: pointer events in content coordinates, also past the edge
        // while held, then the release.
        events(&mut d, a);
        let at = d.ptr;
        let (cx, cy) = (46 + BORDER, 21 + TITLE);
        d.pointer(cx + 5 - at.0, cy + 7 - at.1, 1);
        d.pointer(-10, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(
            events(&mut d, a),
            [
                Event::Pointer {
                    x: 5,
                    y: 7,
                    buttons: 1
                },
                Event::Pointer {
                    x: -5,
                    y: 7,
                    buttons: 1
                },
                Event::Pointer {
                    x: -5,
                    y: 7,
                    buttons: 0
                },
            ]
        );
        assert_eq!(events(&mut d, b), [Event::Focus(false)]);
        // Hovering over b's content goes to b without focusing it; motion is coalesced.
        let bw = d.window(b).unwrap();
        let (bx, by) = (
            bw.x + BORDER + bw.w as i64 - 2,
            bw.y + TITLE + bw.h as i64 - 2,
        );
        let at = d.ptr;
        d.pointer(bx - at.0, by - at.1, 0);
        d.pointer(-1, 0, 0);
        assert_eq!(
            events(&mut d, b),
            [Event::Pointer {
                x: 97,
                y: 48,
                buttons: 0
            }]
        );
        assert_eq!(d.focus(), Some(a));
    }

    #[test]
    fn queued_slider_drags_keep_the_press_and_last_motion() {
        let mut d = desk();
        let w = d.create(1, 416, 284).unwrap();
        let (x, y, _, _) = geometry(&d, w);
        to_at(&mut d, (x + BORDER + 24, y + TITLE + 161));
        events(&mut d, w);
        // Neither drag is polled until after both releases. Only the first
        // starts inside the slider (16..400).
        for dx in [193, -193] {
            d.pointer(0, 0, 1);
            d.pointer(dx, 0, 1);
            d.pointer(dx, 0, 1);
            d.pointer(0, 0, 0);
        }
        let pointer = |x, buttons| Event::Pointer { x, y: 161, buttons };
        assert_eq!(
            events(&mut d, w),
            [
                pointer(24, 1),
                pointer(410, 1),
                pointer(410, 0),
                pointer(410, 1),
                pointer(24, 1),
                pointer(24, 0),
            ]
        );
        assert!(d.grab.is_none());
    }

    #[test]
    fn slider_release_displaces_motion_at_capacity() {
        for keys in [QUEUE - 3, QUEUE - 2] {
            let mut d = desk();
            let w = d.create(1, 416, 284).unwrap();
            put(&mut d, w, 16, 16);
            to_at(&mut d, (19 + 24, 40 + 161));
            events(&mut d, w);
            for _ in 0..keys {
                d.key(u32::from(b'k'), 0);
            }
            d.pointer(0, 0, 1);
            d.pointer(90, 0, 1);
            d.pointer(90, 0, 1);
            d.pointer(1, 0, 0);
            let got = events(&mut d, w);
            let pointer = |x, buttons| Event::Pointer { x, y: 161, buttons };
            assert_eq!(got.len(), QUEUE);
            assert!(got[..keys].iter().all(|e| matches!(e, Event::Key { .. })));
            assert_eq!(got[keys], pointer(24, 1));
            if keys == QUEUE - 3 {
                assert_eq!(got[keys + 1], pointer(204, 1));
            }
            assert_eq!(got[QUEUE - 1], pointer(205, 0));
            assert_eq!(d.window(w).unwrap().dropped, u32::from(keys == QUEUE - 2));
        }
    }

    #[test]
    fn wallpaper_hold_over_slider_is_hover_until_a_content_press() {
        let mut d = desk();
        let w = d.create(1, 416, 284).unwrap();
        put(&mut d, w, 16, 16);
        events(&mut d, w);
        let pointer = |x, buttons| Event::Pointer { x, y: 161, buttons };
        d.pointer(-1000, -1000, 1);
        d.pointer(19 + 24, 40 + 161, 1);
        assert_eq!(events(&mut d, w), [pointer(24, 0)]);
        assert_eq!(d.focus(), Some(w));
        let other = d.create(2, 40, 40).unwrap();
        d.pointer(10, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(events(&mut d, w), [Event::Focus(false), pointer(34, 0)]);
        assert_eq!(d.focus(), Some(other));
        d.pointer(0, 0, 1);
        d.pointer(410, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(
            events(&mut d, w),
            [
                Event::Focus(true),
                pointer(34, 1),
                pointer(444, 1),
                pointer(444, 0)
            ]
        );
        assert!(d.grab.is_none());
    }

    fn pointer_at_row_six(x: i32, buttons: u32) -> Event {
        Event::Pointer { x, y: 6, buttons }
    }

    #[test]
    fn pointer_boundary_release_after_press_and_keys() {
        let (mut d, w) = one_window();
        d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
        for _ in 0..QUEUE - 1 {
            d.key(u32::from(b'k'), 0);
        }
        d.pointer(20, 0, 0);
        let got = events(&mut d, w);
        assert_eq!(got.len(), QUEUE);
        assert_eq!(got[0], pointer_at_row_six(7, 1));
        assert_eq!(got[QUEUE - 1], pointer_at_row_six(27, 0));
        assert_eq!(d.window(w).unwrap().dropped, 1);
    }

    #[test]
    fn pointer_boundary_mixed_release_takes_motion_slot() {
        let (mut d, w) = one_window();
        for _ in 0..QUEUE - 2 {
            d.key(u32::from(b'k'), 0);
        }
        d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
        d.pointer(10, 0, 1);
        d.pointer(10, 0, 2);
        let got = events(&mut d, w);
        assert_eq!(got.len(), QUEUE);
        assert_eq!(got[QUEUE - 2], pointer_at_row_six(7, 1));
        assert_eq!(got[QUEUE - 1], pointer_at_row_six(27, 2));
        d.pointer(1, 0, 0);
        assert_eq!(events(&mut d, w), [pointer_at_row_six(28, 0)]);
    }

    #[test]
    fn saturated_swaps_keep_first_release_and_decline_new_presses() {
        let (mut d, w) = one_window();
        let p = pointer_at_row_six;
        d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
        assert_eq!(events(&mut d, w), [p(7, 1)]);
        // The reader stops after primary down. Each swap may need a release
        // and a new press at the same position.
        for i in 0..=QUEUE {
            d.pointer(1, 0, if i % 2 == 0 { 2 } else { 4 });
        }
        let got = events(&mut d, w);
        // Sixty mixed transitions leave room for the last owed release
        // and three window state events. Further presses are declined.
        assert_eq!(got.len(), 61);
        for (i, event) in got[..60].iter().enumerate() {
            assert_eq!(*event, p(8 + i as i32, if i % 2 == 0 { 2 } else { 4 }));
        }
        assert_eq!(got[60], p(68, 0));
        // Draining the queue cannot revive the last rejected press.
        d.pointer(1, 0, 2);
        d.pointer(1, 0, 0);
        d.pointer(1, 0, 2);
        d.pointer(1, 0, 0);
        assert_eq!(events(&mut d, w), [p(74, 0), p(75, 2), p(76, 0)]);
    }

    #[test]
    fn saturated_swaps_keep_unread_press_and_remaining_release() {
        let (mut d, w) = one_window();
        let p = pointer_at_row_six;
        d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
        d.pointer(20, 0, 3);
        for i in 0..QUEUE - 1 {
            d.pointer(0, 0, if i % 2 == 0 { 5 } else { 3 });
        }
        // The original primary stays held across all swaps. Its release
        // must still fit, even with competing state events and no polling.
        d.request_close(w);
        d.send(w, Event::Resize { w: 100, h: 50 });
        d.create(2, 40, 40).unwrap();
        d.pointer(1, 0, 0);
        let got = events(&mut d, w);
        assert_eq!(&got[..2], &[p(7, 1), p(27, 3)]);
        assert_eq!(got.len(), QUEUE);
        assert_eq!(got[59], p(27, 1));
        assert!(got.ends_with(&[
            Event::Close,
            Event::Resize { w: 100, h: 50 },
            Event::Focus(false),
            p(28, 0)
        ]));
        assert!(d.grab.is_none());
    }

    #[test]
    fn pointer_boundary_grab_only_owns_content_presses() {
        for (outside, inside) in [(1, 2), (2, 1)] {
            let (mut d, w) = one_window();
            d.pointer(-1000, -1000, outside);
            d.pointer(130, 130, outside | inside);
            d.pointer(1, 0, outside | inside);
            d.pointer(1, 0, outside);
            let p = pointer_at_row_six;
            assert_eq!(events(&mut d, w), [p(27, inside), p(28, inside), p(29, 0)]);
            assert!(d.grab.is_none());
            d.pointer(1, 0, 0);
            d.pointer(1, 0, outside);
            d.pointer(1, 0, 0);
            assert_eq!(events(&mut d, w), [p(30, 0), p(31, outside), p(32, 0)]);
        }
    }

    #[test]
    fn pointer_boundary_rejected_press_stays_rejected_until_release() {
        let (mut d, w) = one_window();
        for _ in 0..QUEUE {
            d.key(u32::from(b'k'), 0);
        }
        d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
        assert_eq!(events(&mut d, w).len(), QUEUE);
        d.pointer(20, 0, 1);
        d.pointer(1, 0, 3);
        d.pointer(1, 0, 0);
        let p = pointer_at_row_six;
        assert_eq!(events(&mut d, w), [p(27, 0), p(28, 2), p(29, 0)]);
        d.pointer(1, 0, 1);
        d.pointer(1, 0, 0);
        assert_eq!(events(&mut d, w), [p(30, 1), p(31, 0)]);
    }

    #[test]
    fn pointer_boundary_hover_cannot_move_release() {
        let (mut d, w) = one_window();
        d.pointer(110 - d.ptr.0, 130 - d.ptr.1, 1);
        d.pointer(10, 0, 0);
        d.pointer(10, 0, 0);
        d.pointer(10, 0, 0);
        let p = pointer_at_row_six;
        assert_eq!(events(&mut d, w), [p(7, 1), p(17, 0), p(37, 0)]);
    }

    #[test]
    fn queue_bound_and_close() {
        let mut d = desk();
        let a = d.create(1, 10, 10).unwrap();
        let b = d.create(2, 10, 10).unwrap();
        events(&mut d, b);
        for _ in 0..QUEUE + 6 {
            d.key(u32::from(b'k'), 0);
        }
        assert_eq!(d.window(b).unwrap().dropped, 6);
        assert_eq!(events(&mut d, b).len(), QUEUE);
        events(&mut d, a);
        // The focus passes to the window left.
        d.close(b);
        assert_eq!(d.focus(), Some(a));
        assert_eq!(events(&mut d, a), [Event::Focus(true)]);
        d.close(b);
        assert_eq!(d.event(b), None);
        assert_eq!(d.create(2, MAX_SIDE, MAX_SIDE - 1), Ok(b));
    }

    #[test]
    fn settings_wakes_every_window_even_with_full_input() {
        let (mut d, a) = one_window();
        let b = d.create(2, 20, 20).unwrap();
        events(&mut d, a);
        events(&mut d, b);
        for _ in 0..QUEUE {
            d.key(b'x' as u32, 0);
        }
        d.send(b, Event::Close);
        for _ in 0..QUEUE {
            d.settings_changed();
        }
        assert!(d.pending(a));
        assert_eq!(events(&mut d, a), [Event::Settings]);
        assert!(!d.pending(a));
        assert_eq!(d.event(b), Some(Event::Settings));
        let input = events(&mut d, b);
        assert_eq!(input.len(), QUEUE);
        assert_eq!(input.last(), Some(&Event::Close));
        assert!(!input.contains(&Event::Settings));
        assert_eq!(Event::Settings.record(), 7u128.to_le_bytes());
    }

    /// A theme change repaints the whole desk in the new palette at either scale (GUI33).
    #[test]
    fn theme_change_repaints_desk() {
        for k in [1, 2] {
            let (w, h) = (640 * k, 480 * k);
            let mut d = Desk::new(w, h, k);
            let a = d.create(1, 200, 100).unwrap();
            put(&mut d, a, 40, 40);
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            d.compose(&mut s).unwrap();
            assert_eq!(d.compose(&mut s), None);
            events(&mut d, a);
            let p = ui::palette(ui::Theme::Light, ui::Accent::Purple);
            ui::set_theme(ui::Theme::Light, ui::Accent::Purple);
            d.settings_changed();
            let area = d.compose(&mut s).unwrap();
            ui::set_theme(ui::Theme::Dark, ui::Accent::Blue);
            assert_eq!((area.x0, area.y0, area.x1, area.y1), (0, 0, w, h));
            assert_eq!(s.get(w - 1, 0), p.desk_top);
            assert_eq!(s.get(w - 1, h - 1), p.panel_bg);
            let bar = ((40 + 4) * k, (40 + TITLE as usize - 4) * k);
            assert_eq!(s.get(bar.0, bar.1), p.bar_on);
            let line = (40 + TITLE as usize - 1) * k;
            assert_eq!(s.get(bar.0, line), p.focus);
            assert_eq!(events(&mut d, a), [Event::Settings]);
            // Back in dark, a full repaint matches the palette from before themes.
            d.settings_changed();
            d.compose(&mut s).unwrap();
            assert_eq!(s.get(w - 1, h - 1), PANEL_BG);
            assert_eq!(s.get(bar.0, bar.1), BAR_ON);
        }
    }

    /// A full queue keeps the last size and every focus change; old input makes room.
    #[test]
    fn state_events_kept() {
        let mut d = desk();
        let a = d.create(1, 20, 20).unwrap();
        events(&mut d, a);
        for _ in 0..70 {
            d.key(K_RIGHT, ALT | SHIFT);
        }
        assert_eq!(events(&mut d, a), [Event::Resize { w: 580, h: 20 }]);
        for _ in 0..70 {
            d.key(u32::from(b'k'), 0);
        }
        d.create(2, 10, 10).unwrap(); // a loses the focus with a full queue
        assert_eq!(d.window(a).unwrap().dropped, 7); // six keys, then one for the focus
        let got = events(&mut d, a);
        assert_eq!((got.len(), got.last()), (QUEUE, Some(&Event::Focus(false))));
    }

    /// A move or resize grab ends with its window: later motion changes no other window.
    #[test]
    fn grabs_end_on_close() {
        for at in [(20, 20), (30, 80)] {
            // a's title bar, then a's bottom border left of b
            let mut d = desk();
            let a = d.create(1, 100, 50).unwrap();
            let b = d.create(2, 100, 50).unwrap();
            put(&mut d, a, 16, 16);
            put(&mut d, b, 40, 40);
            d.pointer(-1000, -1000, 0);
            d.pointer(at.0, at.1, 1);
            assert_eq!(d.focus(), Some(a));
            d.close(a);
            events(&mut d, b);
            d.pointer(30, 30, 1);
            d.pointer(0, 0, 0);
            let w = d.window(b).unwrap();
            assert_eq!((w.x, w.y, w.w, w.h), (40, 40, 100, 50));
        }
    }

    #[test]
    fn resize_bounds() {
        let mut d = desk();
        let a = d.create(1, MAX_SIDE, MAX_SIDE - 8).unwrap();
        let b = d.create(2, 128, 128).unwrap(); // the pixel budget is now full
        switch(&mut d, ALT);
        events(&mut d, a);
        d.key(K_DOWN, ALT | SHIFT); // 16,384 more: refused
        assert_eq!((d.window(a).unwrap().h, d.event(a)), (MAX_SIDE - 8, None));
        d.close(a);
        d.close(b);
        let a = d.create(1, MAX_SIDE - 6, 10).unwrap();
        d.key(K_RIGHT, ALT | SHIFT);
        assert_eq!(d.window(a).unwrap().w, MAX_SIDE); // clamped
        d.close(a);
        // A window below the minimum never grows on a shrink.
        let a = d.create(1, 10, 5).unwrap();
        d.key(K_LEFT, ALT | SHIFT);
        d.key(K_UP, ALT | SHIFT);
        assert_eq!((d.window(a).unwrap().w, d.window(a).unwrap().h), (10, 5));
        d.key(K_RIGHT, ALT | SHIFT);
        d.key(K_LEFT, ALT | SHIFT);
        assert_eq!(d.window(a).unwrap().w, MIN_W);
    }

    #[test]
    fn pointer_routing() {
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap(); // frame 16,16, content from 19,40
        let b = d.create(2, 100, 50).unwrap(); // frame 40,40 on top, content from 43,64
        put(&mut d, a, 16, 16);
        put(&mut d, b, 40, 40);
        events(&mut d, a);
        events(&mut d, b);
        d.pointer(-1000, -1000, 0);
        // a's content under b's frame: b takes the press.
        d.pointer(60, 82, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.focus(), Some(b));
        assert!(events(&mut d, a).is_empty());
        assert_eq!(
            events(&mut d, b)[0],
            Event::Pointer {
                x: 17,
                y: 18,
                buttons: 1
            }
        );
        // A second button during a move is ignored: b moves, nobody gets pointer events.
        d.pointer(-10, -25, 1); // b's title bar at 50,57
        d.pointer(5, 0, 3);
        d.pointer(5, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!((d.window(b).unwrap().x, d.window(b).unwrap().y), (50, 40));
        assert!(events(&mut d, a).is_empty() && events(&mut d, b).is_empty());
        // A left press on a's left border focuses a and resizes it from the left only (GUI8).
        d.pointer(17 - d.ptr.0, 40 - d.ptr.1, 1);
        d.pointer(30, 30, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.focus(), Some(a));
        let w = d.window(a).unwrap();
        assert_eq!((w.x, w.y, w.w, w.h), (46, 16, 70, 50));
        assert_eq!(
            events(&mut d, a),
            [Event::Focus(true), Event::Resize { w: 70, h: 50 }]
        );
    }

    /// The wheel goes to the window under the pointer whatever has the focus, adds up in the
    /// queue, reaches nobody over the panel or the background, and scrolls an open launcher
    /// under the pointer (GUI9).
    #[test]
    fn wheel_routing() {
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap();
        let b = d.create(2, 100, 50).unwrap();
        put(&mut d, a, 16, 16);
        put(&mut d, b, 200, 200);
        events(&mut d, a);
        events(&mut d, b);
        d.pointer(-1000, -1000, 0);
        d.pointer(30, 50, 0); // a's content at 11,10; b has the focus
        events(&mut d, a);
        d.wheel(1);
        d.wheel(2);
        d.wheel(0);
        assert_eq!(
            events(&mut d, a),
            [Event::Wheel {
                x: 11,
                y: 10,
                dz: 3
            }]
        );
        assert!(events(&mut d, b).is_empty());
        assert_eq!(d.focus(), Some(b));
        assert_eq!(
            Event::Wheel {
                x: -1,
                y: 2,
                dz: -1
            }
            .record(),
            [
                6, 0, 0, 0, 255, 255, 255, 255, 2, 0, 0, 0, 255, 255, 255, 255
            ]
        );
        // Over the title bar the window still gets it, at a negative y.
        d.pointer(0, -15, 0);
        events(&mut d, a);
        d.wheel(-1);
        assert_eq!(
            events(&mut d, a),
            [Event::Wheel {
                x: 11,
                y: -5,
                dz: -1
            }]
        );
        // The background and the panel take none.
        d.pointer(400, 0, 0);
        d.wheel(1);
        d.pointer(0, 1000, 0);
        d.wheel(1);
        assert!(events(&mut d, a).is_empty() && events(&mut d, b).is_empty());
        // Twelve applications in a launcher of eight rows: the wheel over it scrolls the list.
        let apps: Vec<Vec<u8>> = (0..12u8).map(|i| vec![b'A' + i]).collect();
        d.set_apps(apps, false);
        d.key(u32::from(b' '), ALT);
        d.pointer(-1000, -1000, 0);
        d.pointer(10, 400, 0);
        d.wheel(1);
        assert_eq!(d.launcher.click(10, HEADER + 4), Some(3));
        d.pointer(20, -350, 0); // outside the launcher, over a's content: a gets it
        events(&mut d, a);
        d.wheel(1);
        assert_eq!(d.launcher.click(10, HEADER + 4), Some(3));
        assert_eq!(events(&mut d, a).len(), 1);
        // A press held in a's content keeps the wheel on a over b; a move grab takes none.
        d.key(0x1B, 0);
        d.pointer(0, 0, 1); // a's content at 11,10
        d.pointer(200, 190, 1); // over b's content
        events(&mut d, a);
        events(&mut d, b);
        d.wheel(1);
        assert_eq!(
            events(&mut d, a),
            [Event::Wheel {
                x: 211,
                y: 200,
                dz: 1
            }]
        );
        assert!(events(&mut d, b).is_empty());
        d.pointer(0, 0, 0);
        d.pointer(-200, -215, 1); // a's title bar
        d.pointer(0, 0, 1);
        d.wheel(1);
        d.pointer(0, 0, 0);
        assert!(
            !events(&mut d, a)
                .iter()
                .any(|e| matches!(e, Event::Wheel { .. }))
        );
    }

    #[test]
    fn focus_after_close_and_alt_tab_edges() {
        let mut d = desk();
        d.key(9, ALT);
        assert_eq!((d.popup(), d.focus()), (None, None));
        let a = d.create(1, 10, 10).unwrap();
        events(&mut d, a);
        d.scan(0x38);
        d.scan(0x0F);
        assert_eq!(d.switching, Some(a));
        d.scan(0xB8);
        assert_eq!((d.focus(), d.event(a)), (Some(a), None));
        let b = d.create(2, 10, 10).unwrap();
        let c = d.create(3, 10, 10).unwrap();
        events(&mut d, b);
        events(&mut d, c);
        d.close(a); // not focused: c keeps the focus
        assert_eq!((d.focus(), d.event(c)), (Some(c), None));
        d.close(c); // focused: the top of the stack left, b, takes it
        assert_eq!(
            (d.focus(), events(&mut d, b)),
            (Some(b), vec![Event::Focus(true)])
        );
    }

    /// Composing only the damaged areas after each change gives the same screen as composing
    /// everything at the end, at scales 1 and 2; the pixels land where the geometry says.
    #[test]
    fn compose_damage_equals_full() {
        for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut d = Desk::new(w, h, scale);
            d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
            let mut frames = 0;
            let mut step = |d: &mut Desk, s: &mut Surface| frames += d.compose(s).is_some() as u32;
            step(&mut d, &mut s);
            let a = d.create(1, 64, 32).unwrap();
            put(&mut d, a, 16, 16);
            let pattern: Vec<u32> = (0..64 * 32).map(|i| i * 0x0103).collect();
            d.draw(a, (0, 0, 64, 32), &pattern).unwrap();
            step(&mut d, &mut s);
            let b = d.create(2, 40, 40).unwrap();
            put(&mut d, b, 40, 40);
            d.draw(b, (0, 0, 40, 40), &vec![0x00_FF00; 1600]).unwrap();
            step(&mut d, &mut s);
            d.pointer(-1000, -1000, 0);
            d.pointer(25, 25, 1); // a's title bar, left of b
            d.pointer(92, -5, 1);
            d.pointer(0, 0, 0);
            step(&mut d, &mut s);
            switch(&mut d, ALT);
            d.key(K_DOWN, ALT | SHIFT);
            d.pointer(-1000, -1000, 0);
            step(&mut d, &mut s);
            assert_eq!(frames, 5);
            assert_eq!(d.compose(&mut s), None); // nothing damaged
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            let (hs, hf) = (s.hash(), f.hash());
            assert_eq!(hs, hf, "scale {scale}");
            // a's first content pixel and b's, on screen.
            let k = scale;
            let wa = d.window(a).unwrap();
            let (ax, ay) = ((wa.x + BORDER) as usize * k, (wa.y + TITLE) as usize * k);
            assert_eq!(s.get(ax + 2 * k, ay), pattern[2]);
            assert_eq!(s.get(ax + 2 * k + k - 1, ay + k - 1), pattern[2]);
            let wb = d.window(b).unwrap();
            let (bx, by) = ((wb.x + BORDER) as usize * k, (wb.y + TITLE) as usize * k);
            assert_eq!(s.get(bx, by), 0x00_FF00);
            // b has the focus (Alt+Tab), so its title bar is the focused colour, left of the
            // title and below the rounded corner.
            assert_eq!(d.focus(), Some(b));
            let bar = |w: &Window| (w.x as usize + 4) * k..(w.x as usize + 5) * k;
            let y = |w: &Window| (w.y + TITLE - 4) as usize * k;
            assert!(bar(wb).all(|x| s.get(x, y(wb)) == BAR_ON));
            assert!(bar(wa).all(|x| s.get(x, y(wa)) == IDLE_BAR));
            // The accent line under the focused title bar only.
            assert_eq!(
                s.get(bar(wb).start, (wb.y + TITLE - 1) as usize * k),
                ui::FOCUS
            );
            assert_eq!(
                s.get(bar(wa).start, (wa.y + TITLE - 1) as usize * k),
                IDLE_BAR
            );
            // The desk's gradient, right of the windows, and the panel.
            let row = h - PANEL as usize * k - 1;
            let desk = look::mix(DESK_TOP, DESK_BOTTOM, (row * 255 / h) as u8);
            assert_eq!(s.get(w - 1, row), desk);
            assert_eq!(s.get(w - 1, 0), DESK_TOP);
            assert_eq!(s.get(w - 1, h - 1), PANEL_BG, "the panel");
        }
    }

    fn names(v: &[&[u8]]) -> Vec<Vec<u8>> {
        v.iter().map(|n| n.to_vec()).collect()
    }

    /// A desk with the launcher's three applications and windows a (owner 1) and b (owner 2).
    fn shell_desk() -> (Desk, usize, usize) {
        let mut d = desk();
        d.set_apps(names(&[b"Gone", b"Notes", b"Pad"]), false);
        let a = d.create(1, 40, 20).unwrap();
        let b = d.create(2, 40, 20).unwrap();
        events(&mut d, a);
        events(&mut d, b);
        (d, a, b)
    }

    #[test]
    fn panel_clock() {
        let (mut d, _, b) = shell_desk();
        // Local midnight arrives an hour before UTC midnight.
        let midnight = 1_709_251_200 - 3600;
        let leap = Calendar::local(midnight - 1, 60).unwrap();
        d.set_clock(leap);
        d.key(u32::from(b'p'), ALT);
        d.key(K_LEFT, 0);
        d.key(K_LEFT, 0);
        d.key(u32::from(b' '), 0);
        assert_eq!(d.chrome(), Some(Chrome::Calendar));
        assert_eq!(
            (leap.month, leap.day, leap.days, leap.first),
            (2, 29, 29, 4)
        );
        d.damage = None;
        d.set_clock(leap);
        assert!(d.damage.is_none());
        d.set_clock(Calendar::local(midnight, 60).unwrap());
        assert_eq!(d.chrome(), Some(Chrome::Calendar));
        let march = d.clock.unwrap();
        assert_eq!(
            (march.month, march.day, march.days, march.first),
            (3, 1, 31, 5)
        );
        assert!(d.damage.is_some());
        d.key(0x1b, 0);
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
    }

    #[test]
    fn first_clock_keeps_agent_selected() {
        let (mut d, _, _) = shell_desk();
        d.key(u32::from(b'p'), ALT);
        d.key(K_LEFT, 0);
        assert_eq!(d.chrome(), Some(Chrome::Panel(d.agent_index())));
        d.set_clock(Calendar::local(1_709_251_200, 0).unwrap());
        d.key(32, 0);
        assert_eq!(d.chrome(), Some(Chrome::Agent));
    }

    #[test]
    fn panel_clock_with_overflow() {
        let mut d = desk();
        for i in 0..MAX_WINDOWS {
            d.create(i as u32, 40, 20).unwrap();
        }
        let before = d.layout().buttons;
        d.set_clock(Calendar::local(1_704_067_200, -30).unwrap());
        let layout = d.layout();
        assert!(layout.buttons < before);
        assert_eq!(layout.visible + 1, layout.buttons);
        let (more, _, mw, _) = d.element(layout.buttons).parts();
        let (clock, _, cw, _) = d.element(layout.buttons + 1).parts();
        assert!(more + mw <= clock && clock + cw <= d.element(d.agent_index()).parts().0);
        d.activate(layout.buttons);
        assert_eq!(d.chrome(), Some(Chrome::More));
        d.key(0x1b, 0);
        d.pointer(clock + 10 - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.chrome(), Some(Chrome::Calendar));
        let date = d.clock.unwrap();
        assert_eq!((date.year, date.month, date.day), (2023, 12, 31));
    }

    #[test]
    fn engagement_needs_user_input() {
        let (mut d, a, b) = shell_desk();
        assert!(!d.engaged(), "a new window took the focus by itself");
        d.key(u32::from(b'x'), 0);
        assert!(d.engaged());
        let c = d.create(3, 40, 20).unwrap();
        assert!(!d.engaged() && d.focus() == Some(c));
        switch(&mut d, ALT | SHIFT); // focus to a: no input yet
        assert!(!d.engaged() && d.focus() == Some(a));
        let wb = d.window(b).map(|w| (w.x, w.y)).unwrap();
        d.pointer(-2000, -2000, 0);
        d.pointer(wb.0 + BORDER + 2, wb.1 + TITLE + 2, 0);
        assert!(!d.engaged(), "motion alone");
        d.pointer(0, 0, 1);
        assert!(d.engaged() && d.focus() == Some(b));
        d.pointer(0, 0, 0);
        d.key(u32::from(b'p'), ALT);
        assert!(!d.engaged());
        d.key(0x1B, 0);
        assert!(!d.engaged() && d.focus() == Some(b));
    }

    #[test]
    fn launcher_keys() {
        let (mut d, a, b) = shell_desk();
        d.key(u32::from(b' '), ALT);
        assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Launcher), None));
        assert_eq!(events(&mut d, b), [Event::Focus(false)]);
        d.key(K_DOWN, 0);
        d.key(K_DOWN, 0);
        d.key(K_DOWN, 0);
        d.key(u32::from(b'\n'), 0);
        assert_eq!(d.take_launch().as_deref(), Some(&b"Pad"[..]));
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        assert_eq!(events(&mut d, b), [Event::Focus(true)]);
        // Each opening starts at the first row; Esc and a second Alt+Space close it.
        d.key(u32::from(b' '), ALT);
        d.key(u32::from(b'\n'), 0);
        assert_eq!(d.take_launch().as_deref(), Some(&b"Gone"[..]));
        d.key(u32::from(b' '), ALT);
        d.key(0x1B, 0);
        d.key(u32::from(b' '), ALT);
        d.key(u32::from(b' '), ALT);
        assert_eq!(
            (d.chrome(), d.focus(), d.take_launch()),
            (None, Some(b), None)
        );
        assert!(events(&mut d, a).is_empty());
        // The queue holds LAUNCH_MAX; one more is refused with a notice.
        for _ in 0..=LAUNCH_MAX {
            d.key(u32::from(b' '), ALT);
            d.key(u32::from(b'\n'), 0);
        }
        assert_eq!(d.next_launch(), Some(&b"Gone"[..]));
        assert_eq!(core::iter::from_fn(|| d.take_launch()).count(), LAUNCH_MAX);
        assert_eq!(d.notice(), b"launches are waiting");
        // No applications: Enter launches nothing.
        d.set_apps(Vec::new(), false);
        d.key(u32::from(b' '), ALT);
        d.key(u32::from(b'\n'), 0);
        assert_eq!(d.take_launch(), None);
        d.set_notice(&[b'x'; 100]);
        assert_eq!(d.notice().len(), NOTICE_MAX);
        assert!(d.set_apps(vec![b"x".to_vec(); 40], false));
        assert_eq!(d.apps().len(), APPS_MAX);
    }

    #[test]
    fn panel_keys_agent_and_reverse_switching() {
        let (mut d, a, b) = shell_desk();
        d.key(u32::from(b'p'), ALT);
        assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Panel(0)), None));
        d.key(K_RIGHT, 0);
        assert_eq!(d.chrome(), Some(Chrome::Panel(1)));
        d.key(u32::from(b'\n'), 0); // task 1: window a, the first created
        assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
        // From the first element, Left wraps to the agent's button: elements Apps, a, b, Agent.
        d.key(u32::from(b'p'), ALT);
        d.key(K_LEFT, 0);
        assert_eq!(d.chrome(), Some(Chrome::Panel(3)));
        d.key(u32::from(b'\t'), SHIFT);
        assert_eq!(d.chrome(), Some(Chrome::Panel(2)));
        d.key(u32::from(b'\t'), 0);
        d.key(u32::from(b' '), 0);
        assert_eq!(d.chrome(), Some(Chrome::Agent));
        events(&mut d, a);
        events(&mut d, b);
        // The placeholder takes no key, and no key reaches a window.
        for k in [u32::from(b'x'), K_DOWN, u32::from(b'v')] {
            d.key(k, 0);
        }
        d.key(u32::from(b'v'), CTRL);
        assert_eq!(d.chrome(), Some(Chrome::Agent));
        assert!(events(&mut d, a).is_empty() && events(&mut d, b).is_empty());
        d.key(0x1B, 0);
        assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
        // From the panel, advance from its return window.
        d.key(u32::from(b'p'), ALT);
        switch(&mut d, ALT);
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        // Alt+Shift+Tab goes the other way.
        switch(&mut d, ALT | SHIFT);
        assert_eq!(d.focus(), Some(a));
        switch(&mut d, ALT | SHIFT);
        assert_eq!(d.focus(), Some(b));
        // The window to go back to closed meanwhile: the top window takes the focus.
        d.key(u32::from(b'p'), ALT);
        d.close(b);
        d.key(0x1B, 0);
        assert_eq!(d.focus(), Some(a));
        assert_eq!(d.tasks(), [(a, 1)]);
        // A focused task button whose window closes leaves the panel on `Agent`.
        let c = d.create(3, 40, 20).unwrap();
        d.key(u32::from(b'p'), ALT);
        d.key(K_RIGHT, 0);
        d.key(K_RIGHT, 0);
        assert_eq!(d.chrome(), Some(Chrome::Panel(2)));
        d.close(c);
        assert_eq!(d.chrome(), Some(Chrome::Panel(2)));
        d.key(K_LEFT, 0);
        d.close(a);
        assert_eq!(d.chrome(), Some(Chrome::Panel(1)));
        d.key(0x1B, 0);
        let a = d.create(1, 40, 20).unwrap();
        // No window: Esc leaves the shell with nobody focused.
        d.close(a);
        d.key(u32::from(b'p'), ALT);
        d.key(0x1B, 0);
        assert_eq!((d.chrome(), d.focus()), (None, None));
        switch(&mut d, ALT | SHIFT);
        assert_eq!(d.focus(), None);
    }

    #[test]
    fn agent_opens_the_installed_panel() {
        let (mut d, a, _) = shell_desk();
        d.set_apps(names(&[b"AgentPanel", b"Notes"]), false);
        d.set_focus(Some(a));
        // By keyboard: Left from Apps wraps to `Agent`; its launch is queued, no area opens.
        d.key(u32::from(b'p'), ALT);
        d.key(K_LEFT, 0);
        d.key(u32::from(b'\n'), 0);
        assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
        assert_eq!(d.take_launch().as_deref(), Some(AGENT_PANEL));
        // By pointer, the same.
        d.pointer(-2000, -2000, 0);
        d.pointer(640 - 10, 480 - PANEL / 2, 0);
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(
            (d.chrome(), d.take_launch().as_deref()),
            (None, Some(AGENT_PANEL))
        );
        // Removed again: the placeholder.
        d.set_apps(names(&[b"Notes"]), false);
        d.key(u32::from(b'p'), ALT);
        d.key(K_LEFT, 0);
        d.key(u32::from(b'\n'), 0);
        assert_eq!((d.chrome(), d.take_launch()), (Some(Chrome::Agent), None));
    }

    #[test]
    fn task_button_limits() {
        let fit = |room| Tasks::fit(TASK_X + room + AGENT_W + 4, 4);
        let wide = fit(500);
        assert_eq!((wide.step, wide.visible), (104, 4));
        let exact = fit(320);
        assert_eq!((exact.step, exact.buttons, exact.visible), (80, 4, 4));
        let short = fit(319);
        assert_eq!((short.step, short.buttons, short.visible), (104, 3, 2));
        assert_eq!((fit(80).buttons, fit(80).visible), (1, 0));
        assert_eq!(fit(79).buttons, 0);
        assert_eq!(Tasks::fit(640, 0).buttons, 0);
    }

    #[test]
    fn task_presses_stay_in_the_shell() {
        let (mut d, a, b) = shell_desk();
        let press = |d: &mut Desk, button| {
            d.pointer(TASK_X + 10 - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, button);
            d.pointer(0, 0, 0);
        };
        // The right button opens the task's context menu (GUI56); Esc gives the focus back.
        press(&mut d, 2);
        assert_eq!(d.chrome(), Some(Chrome::Menu));
        d.key(0x1B, 0);
        assert_eq!(d.focus(), Some(b));
        assert!(events(&mut d, a).is_empty());
        press(&mut d, 1);
        assert_eq!(d.focus(), Some(a));
        assert!(!d.engaged());
        events(&mut d, b);
        d.pointer(0, 0, 1);
        let w = d.window(b).unwrap();
        d.pointer(w.x + BORDER - d.ptr.0, w.y + TITLE - d.ptr.1, 1);
        d.pointer(0, 0, 0);
        assert_eq!(events(&mut d, b), [Event::Focus(true)]);
        assert!(d.window(a).unwrap().minimised());
        events(&mut d, a);
        press(&mut d, 4);
        assert_eq!(d.focus(), Some(b));
        assert_eq!(events(&mut d, a), [Event::Close]);
        assert!(d.window(a).unwrap().minimised());
        press(&mut d, 1);
        assert_eq!(d.focus(), Some(a));
        assert!(!d.window(a).unwrap().minimised());
        press(&mut d, 4);
        d.set_time(HANG_MS);
        press(&mut d, 4);
        assert_eq!(d.take_end(), Some(1));
    }

    #[test]
    fn overflow_rows_follow_live_tasks() {
        let mut d = Desk::new(736, 480, 1);
        for i in 0..MAX_WINDOWS {
            d.create(i as u32, 40, 20).unwrap();
        }
        let layout = d.layout();
        assert_eq!((layout.buttons, layout.visible), (6, 5));
        let more = d.element(6).parts().0 + 10;
        let click = |d: &mut Desk, x, y, button| {
            d.pointer(x - d.ptr.0, y - d.ptr.1, button);
            d.pointer(0, 0, 0);
        };
        click(&mut d, more, 466, 1);
        assert_eq!((d.chrome(), d.focus()), (Some(Chrome::More), None));
        let (x, y, _, _) = d.popup().unwrap();
        d.set_title(5, b"Document").unwrap();
        d.pointer(x + 10 - d.ptr.0, y + HEADER + 8 - d.ptr.1, 0);
        d.wheel(1);
        // Selection is offscreen. Neither a title change nor the hung mark may
        // move the row under the stationary pointer back to the selection.
        d.set_title(8, b"Renamed").unwrap();
        d.request_close(9);
        d.set_time(HANG_MS);
        assert!(d.hung(9));
        click(&mut d, x + 10, y + HEADER + 8, 1);
        assert_eq!(d.focus(), Some(8));
        d.key(u32::from(b'p'), ALT);
        d.key(K_LEFT, 0);
        d.key(K_LEFT, 0);
        d.key(32, 0);
        assert_eq!(d.chrome(), Some(Chrome::More));
        d.key(K_DOWN, 0);
        d.key(32, 0);
        assert_eq!(d.focus(), Some(6));
        events(&mut d, 5);
        click(&mut d, more, 466, 1);
        click(&mut d, x + 10, y + HEADER + 8, 4);
        assert_eq!(events(&mut d, 5), [Event::Close]);
        assert_eq!(d.focus(), Some(6));
        click(&mut d, more, 466, 1);
        d.close(5);
        assert_eq!(d.chrome(), None);
        assert_eq!(d.tasks()[5].1, 7);
    }

    #[test]
    fn notice_reflows_full_panel() {
        let mut d = Desk::new(736, 480, 1);
        for i in 0..MAX_WINDOWS {
            d.create(i as u32, 40, 20).unwrap();
        }
        d.set_chrome(Some(Chrome::Panel(6)));
        let notice = b"launch Gone failed: not installed";
        d.set_notice(notice);
        assert_eq!(d.chrome(), Some(Chrome::Panel(d.layout().buttons)));
        d.key(27, 0);
        let Tasks {
            buttons,
            step,
            visible,
        } = d.layout();
        assert!(visible > 0 && visible + 1 == buttons && step >= TASK_MIN);
        let end = d.element(buttons + 1).parts().0;
        assert!(end >= TASK_X + buttons as i64 * step);
        d.activate(buttons);
        d.key(32, 0);
        assert_eq!(d.focus(), Some(visible));
        d.set_chrome(Some(Chrome::Panel(0)));
        d.key(K_LEFT, 0);
        assert_eq!(d.chrome(), Some(Chrome::Panel(buttons + 2)));
        d.key(K_LEFT, 0);
        d.key(32, 0);
        assert_eq!(d.chrome(), Some(Chrome::Alerts));
        d.key(27, 0);
        assert_eq!(d.focus(), Some(visible));
        let mut d = desk();
        d.set_chrome(Some(Chrome::Panel(1)));
        d.set_notice(notice);
        d.key(32, 0);
        assert_eq!(d.chrome(), Some(Chrome::Agent));
    }

    #[test]
    fn alert_preserves_panel_pointer_targets() {
        for (pending, agent) in [(false, false), (true, false), (true, true)] {
            let mut d = desk();
            for i in 0..MAX_WINDOWS {
                d.create(i as u32, 40, 20).unwrap();
            }
            let click = |d: &mut Desk, x, button| {
                d.pointer(x - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, button);
                d.pointer(0, 0, 0);
            };
            let more = d.element(d.layout().buttons).parts().0 + 30;
            click(&mut d, more, 1);
            assert_eq!(d.chrome(), Some(Chrome::More));
            if pending {
                d.set_notice(b"Background");
            }
            let x = if agent { d.w - 20 } else { more };
            click(&mut d, x, 1);
            assert_eq!(d.chrome(), agent.then_some(Chrome::Agent));
            assert_eq!(d.alerts_button(), pending);
        }
    }

    #[test]
    fn alert_reflow_keeps_clock_and_agent_clicks() {
        // At 956 both layouts fit six buttons. Alerts shifts the clock and Agent indices.
        for (x, expected) in [(936, Chrome::Agent), (816, Chrome::Calendar)] {
            let mut d = Desk::new(956, 600, 1);
            d.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
            for i in 0..MAX_WINDOWS {
                d.create(i as u32, 40, 20).unwrap();
            }
            d.activate(d.layout().buttons);
            assert_eq!(d.chrome(), Some(Chrome::More));
            let agent = d.agent_index();
            d.set_notice(b"Background");
            d.pointer(x - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 1);
            d.pointer(0, 0, 0);
            assert_eq!(d.agent_index(), agent + 1);
            assert_eq!(d.chrome(), Some(expected));
        }
    }

    #[test]
    fn alert_middle_click_closes_the_displayed_task() {
        let mut d = desk();
        for i in 0..MAX_WINDOWS {
            d.create(i as u32, 40, 20).unwrap();
        }
        d.activate(d.layout().buttons);
        d.set_notice(b"Background");
        // After the panel reflows this edge belongs to the previous task.
        let x = d.element(4).parts().0 + 1;
        let tasks = d.tasks();
        let (previous, target) = (tasks[2].0, tasks[3].0);
        events(&mut d, previous);
        events(&mut d, target);
        d.pointer(x - d.ptr.0, d.h - PANEL / 2 - d.ptr.1, 4);
        d.pointer(0, 0, 0);
        assert_eq!(d.chrome(), None);
        assert_eq!(events(&mut d, target), [Event::Close]);
        assert!(events(&mut d, previous).is_empty());
    }

    #[test]
    fn alert_does_not_retarget_more() {
        let mut d = desk();
        for i in 0..MAX_WINDOWS {
            d.create(i as u32, 40, 20).unwrap();
        }
        d.activate(d.layout().buttons);
        d.key(K_DOWN, 0);
        let selected = d.tasks()[d.layout().visible + 1].0;
        let popup = d.popup();
        d.notify(&mut NoticeRate::default(), b"Background", b"Done")
            .unwrap();
        assert_eq!((d.chrome(), d.focus()), (Some(Chrome::More), None));
        assert_eq!(d.popup(), popup);
        assert!(!d.alerts_button());
        d.key(32, 0);
        assert_eq!(d.focus(), Some(selected));
        assert!(d.alerts_button());
        d.activate(d.layout().buttons);
        assert!(d.alerts_button());
        d.key(32, 0);
        assert_eq!(d.focus(), Some(d.tasks()[d.layout().visible].0));
    }

    #[test]
    fn alert_live_clock_leaves_room_for_more() {
        let mut d = desk();
        d.set_live_session(true);
        d.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
        for i in 0..MAX_WINDOWS {
            d.create(i as u32, 40, 20).unwrap();
        }
        d.set_notice(b"Background");
        assert_eq!(d.live_warning(), b"Live: changes lost");
        let layout = d.layout();
        assert_eq!(layout.buttons, layout.visible + 1);
        let (x, _, w, _) = d.element(layout.buttons).parts();
        let alerts = d.element(layout.buttons + 1).parts().0;
        let (last, _, width, _) = d.workspace_button(4).parts();
        assert!(x + w <= d.workspace_button(1).parts().0);
        assert!(last + width + d.live_warning().len() as i64 * look::CELL <= alerts);
        d.activate(layout.buttons);
        assert_eq!(d.chrome(), Some(Chrome::More));
    }

    #[test]
    fn alert_live_warning_survives_expiry_and_silence() {
        for live in [false, true] {
            let mut d = Desk::new(736, 480, 1);
            d.set_live_session(live);
            let mut px = vec![0; 736 * 480];
            let mut s = Surface::new(736, 480, 736, true, &mut px).unwrap();
            d.set_notice(b"Ordinary");
            d.set_time(TOAST_MS);
            for muted in [false, true] {
                if muted {
                    d.silence();
                    d.set_notice(b"Silent");
                }
                d.compose(&mut s).unwrap();
                let x = 736 - AGENT_W as usize - 76 - 8 - LIVE_WARNING.len() * 8;
                for (i, &byte) in LIVE_WARNING.iter().enumerate() {
                    let ink = (458..474).any(|y| (0..8).any(|j| s.get(x + 8 * i + j, y) == ui::FG));
                    if live || x + 8 * i < d.workspace_button(1).parts().0 as usize {
                        assert_eq!(ink, live && byte != b' ', "warning cell {i}");
                    }
                }
                assert_eq!(d.history.len(), 1 + usize::from(muted));
            }
        }
    }

    #[test]
    fn alert_startup_lifetime_and_rate_are_independent() {
        let mut d = desk();
        let mut rate = NoticeRate::default();
        d.notify(&mut rate, b"Early", b"Ready").unwrap();
        d.set_time(9000);
        d.start_toasts();
        assert_eq!(d.history[0].until, 14000);
        d.set_time(9100);
        d.notify(&mut rate, b"Later", b"Done").unwrap();
        assert_eq!(d.history[0].until, 14100);
        assert_eq!(d.history[1].until, 14000);
        let mut px = vec![0; 640 * 480];
        let mut s = Surface::new(640, 480, 640, true, &mut px).unwrap();
        d.compose(&mut s);
        let both = s.hash();
        d.set_time(13999);
        assert!(d.compose(&mut s).is_none());
        d.set_time(14000);
        d.compose(&mut s).unwrap();
        assert_ne!(s.hash(), both);
        let one = s.hash();
        d.set_time(14100);
        d.compose(&mut s).unwrap();
        assert_ne!(s.hash(), one);

        let mut d = desk();
        d.set_notice(b"Dismissed");
        d.silence();
        d.set_notice(b"Muted");
        d.set_time(9000);
        d.start_toasts();
        assert!(d.history.iter().all(|n| n.until == 0));
    }

    #[test]
    fn alert_fault_history_draws_the_last_name_byte() {
        let mut name = [b'A'; crate::app::NAME_MAX];
        let mut d = desk();
        assert_eq!(
            d.notify(&mut NoticeRate::default(), &name, b"x"),
            Err(E_INVAL)
        );
        let mut px = vec![0; 640 * 480];
        let mut s = Surface::new(640, 480, 640, true, &mut px).unwrap();
        let mut render = |last| {
            *name.last_mut().unwrap() = last;
            crate::app::name(&name).unwrap();
            let mut d = desk();
            d.post(&name, b"Fault 14: page fault");
            assert_eq!(d.history[0].title, name);
            d.set_chrome(Some(Chrome::Alerts));
            d.compose(&mut s);
            s.hash()
        };
        assert_ne!(render(b'X'), render(b'Y'));
    }

    #[test]
    fn alert_wrap_keeps_the_last_byte() {
        let message = b"launch Gone failed: not installed";
        assert_eq!(alert_lines(message), (message.as_slice(), &[][..]));
        let (a, b) = alert_lines(b"Another notification has just arrived");
        assert_eq!(a, b"Another notification has just");
        assert_eq!(b, b"arrived");
        let mut full = [b'x'; NOTICE_MAX];
        full[5] = b' ';
        assert_eq!(alert_lines(&full), full.split_at(ALERT_COLS));
    }

    #[test]
    fn calendar_keeps_background_toasts_readable() {
        for scale in [1, 2] {
            let (w, h) = (640 * scale, 480 * scale);
            let mut d = Desk::new(w, h, scale);
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            d.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
            d.set_notice(b"Earlier");
            d.set_time(TOAST_MS);
            d.set_chrome(Some(Chrome::Calendar));
            d.compose(&mut s).unwrap();
            let idle = s.hash();
            for title in [b"One", b"Two", b"End"] {
                d.post(title, &[b'X'; NOTICE_MAX]);
            }
            d.compose(&mut s).unwrap();
            assert_eq!(d.chrome(), Some(Chrome::Calendar));
            let open = s.hash();
            let stack = |s: &Surface, bottom: i64| {
                let mut pixels = Vec::new();
                for y in (bottom - 3 * ALERT_ROW) as usize * scale..bottom as usize * scale {
                    for x in w - 308 * scale..w - 6 * scale {
                        // The gaps between cards expose a position-dependent gradient.
                        pixels.push(matches!(s.get(x, y), ui::FOCUS | ui::FG));
                    }
                }
                pixels
            };
            let (_, y, _, height) = d.toast_area();
            let raised = stack(&s, y + height);
            d.key(27, 0);
            d.compose(&mut s).unwrap();
            let normal = stack(&s, 480 - PANEL - 6);
            assert!(normal.iter().any(|&ink| ink));
            assert!(
                raised == normal,
                "calendar obscured toast pixels at scale {scale}"
            );
            let restored = s.hash();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut s).unwrap();
            assert_eq!(s.hash(), restored);
            d.set_chrome(Some(Chrome::Calendar));
            d.compose(&mut s).unwrap();
            assert_eq!(s.hash(), open);
            d.set_time(2 * TOAST_MS - 1);
            d.compose(&mut s);
            assert_eq!(s.hash(), open);
            d.set_time(2 * TOAST_MS);
            d.compose(&mut s).unwrap();
            assert_eq!(s.hash(), idle);
            assert_eq!(d.chrome(), Some(Chrome::Calendar));
            assert_eq!(d.history.len(), 4);
        }
        let mut short = Desk::new(640, 360, 1);
        short.set_clock(Calendar::local(1_704_067_200, 0).unwrap());
        short.set_chrome(Some(Chrome::Calendar));
        let (x, y, width, _) = short.toast_area();
        assert!(x >= 0 && y >= 0 && x + width <= short.popup().unwrap().0);
    }

    #[test]
    fn alerts_pointer_and_expiry_redraw() {
        for scale in [1, 2] {
            let (w, h) = (640 * scale, 480 * scale);
            let mut d = Desk::new(w, h, scale);
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            d.compose(&mut s);
            for _ in 0..12 {
                d.set_notice(b"Older");
            }
            d.compose(&mut s).unwrap();
            d.pointer(530 - d.ptr.0, 466 - d.ptr.1, 1);
            d.pointer(0, 0, 0);
            assert_eq!(d.chrome(), Some(Chrome::Alerts));
            let (x, y, _, _) = d.popup().unwrap();
            d.pointer(x + 220 - d.ptr.0, y + 14 - d.ptr.1, 0);
            d.wheel(1);
            assert!(d.first_alert > 0);
            d.pointer(0, 0, 1);
            d.pointer(0, 0, 0);
            assert!(d.quiet);
            d.key(32, 0);
            d.key(27, 0);
            d.compose(&mut s).unwrap();
            let idle = s.hash();
            d.set_notice(b"Here");
            d.compose(&mut s).unwrap();
            assert_ne!(idle, s.hash());
            d.set_time(5000);
            d.compose(&mut s).unwrap();
            assert_eq!(idle, s.hash());
        }
    }

    #[test]
    fn alerts_rate_history_and_silence() {
        let mut d = desk();
        let mut a = NoticeRate::default();
        let mut b = NoticeRate::default();
        assert_eq!(d.notify(&mut a, b"x", b""), Err(E_INVAL));
        assert_eq!(d.notify(&mut a, &[b'y'; 32], &[b'x'; 64]), Ok(()));
        d.set_time(999);
        assert_eq!(d.notify(&mut a, b"a", b"x"), Err(E_LIMIT));
        assert_eq!(d.notify(&mut b, b"b", b"x"), Ok(()));
        d.set_time(1000);
        assert_eq!(d.notify(&mut a, b"a", b"x"), Ok(()));
        for i in 0..40 {
            d.set_notice(&[b'A' + i]);
        }
        assert_eq!(d.history.len(), 32);
        assert_eq!(d.history[31].body, b"I");
        d.set_chrome(Some(Chrome::Alerts));
        for _ in 0..40 {
            d.key(K_DOWN, 0);
        }
        assert_eq!(d.first_alert + d.alert_rows(), 32);
        d.key(32, 0);
        d.set_notice(b"quiet");
        assert_eq!(d.notice(), b"quiet");
        assert!(d.history.iter().all(|n| n.until == 0));
        d.key(32, 0);
        d.set_notice(b"visible");
        assert_eq!(d.history[0].until, 6000);
        d.damage = None;
        d.set_time(5999);
        assert!(d.damage.is_none());
        d.set_time(6000);
        assert!(d.damage.is_some());
    }

    #[test]
    fn alert_33_drops_only_the_oldest() {
        let mut d = desk();
        for i in 0..32 {
            d.set_notice(&[b'A' + i]);
        }
        assert_eq!(
            (d.history.len(), d.history[31].body.as_slice()),
            (32, &b"A"[..])
        );
        let kept: Vec<Vec<u8>> = d.history.iter().take(31).map(|n| n.body.clone()).collect();
        let mut rate = NoticeRate::default();
        assert_eq!(d.notify(&mut rate, b"App", b"newest"), Ok(()));
        assert_eq!(d.history.len(), 32);
        assert_eq!(
            (d.history[0].title.as_slice(), d.notice()),
            (&b"App"[..], &b"newest"[..])
        );
        assert!(d.history.iter().skip(1).map(|n| &n.body).eq(kept.iter()));
    }

    #[test]
    fn alert_refusals_leave_history_and_rate_alone() {
        let mut d = desk();
        let mut rate = NoticeRate::default();
        for (title, body) in [
            (&[b'a'; NOTICE_TITLE + 1][..], &b"x"[..]),
            (b"x", &[b'a'; NOTICE_MAX + 1]),
            (b"", b"x"),
            (b"x", b""),
            (b"x\n", b"x"),
            (b"x", b"\x7f"),
        ] {
            assert_eq!(d.notify(&mut rate, title, body), Err(E_INVAL));
        }
        assert!(d.history.is_empty());
        d.set_time(10);
        assert_eq!(d.notify(&mut rate, b"x", b"first"), Ok(()));
        // A refusal does not restart the second.
        for (ms, want) in [
            (1009, Err(E_LIMIT)),
            (1010, Ok(())),
            (1011, Err(E_LIMIT)),
            (2500, Ok(())),
        ] {
            d.set_time(ms);
            assert_eq!(d.notify(&mut rate, b"x", b"next"), want, "{ms}");
        }
        assert_eq!(d.history.len(), 3);
    }

    #[test]
    fn alerts_keep_focus_and_stay_hidden_when_silenced() {
        let (w, h) = (640, 480);
        let mut d = desk();
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let slot = d.create(1, 40, 20).unwrap();
        d.set_focus(Some(slot));
        d.set_notice(b"launch Gone failed");
        assert_eq!(d.history[0].title, b"Shell");
        assert_eq!((d.focus(), d.chrome()), (Some(slot), None));
        d.set_chrome(Some(Chrome::Launcher));
        d.post(b"Crasher", b"Fault 14: page fault");
        assert_eq!(d.chrome(), Some(Chrome::Launcher));
        d.set_chrome(None);
        assert_eq!(d.focus(), Some(slot));
        d.silence();
        d.compose(&mut s);
        let muted = s.hash();
        d.set_notice(b"unseen");
        d.compose(&mut s);
        assert_eq!((muted, d.history.len()), (s.hash(), 3));
        d.silence();
        d.set_notice(b"seen");
        d.compose(&mut s);
        assert_ne!(muted, s.hash());
    }

    #[test]
    fn content_owns_chord_until_release_or_cancellation() {
        for (first, second) in [(2, 1), (4, 1), (1, 4)] {
            let (mut d, a, b) = shell_desk();
            put(&mut d, b, 16, 16);
            d.pointer(25 - d.ptr.0, 45 - d.ptr.1, first);
            d.pointer(TASK_X + 10 - d.ptr.0, 466 - d.ptr.1, first | second);
            d.pointer(0, 0, first);
            d.pointer(0, 0, 0);
            let buttons: Vec<_> = events(&mut d, b)
                .into_iter()
                .filter_map(|e| match e {
                    Event::Pointer { buttons, .. } => Some(buttons),
                    _ => None,
                })
                .collect();
            assert_eq!(buttons, [first, first | second, first, 0]);
            assert_eq!(d.focus(), Some(b));
            assert!(events(&mut d, a).is_empty());

            d.pointer(25 - d.ptr.0, 45 - d.ptr.1, first);
            d.key(K_DOWN, SUPER);
            assert!(events(&mut d, b).contains(&Event::Pointer {
                x: 6,
                y: 5,
                buttons: 0
            }));
            events(&mut d, a);
            d.pointer(TASK_X + 10 - d.ptr.0, 466 - d.ptr.1, first | second);
            d.pointer(0, 0, 0);
            assert!(events(&mut d, a).is_empty());
            assert_eq!(d.focus(), Some(a));

            put(&mut d, a, 16, 16);
            d.pointer(25 - d.ptr.0, 45 - d.ptr.1, first);
            d.close(a);
            let replacement = d.create(3, 40, 20).unwrap();
            assert_eq!(replacement, a);
            put(&mut d, replacement, 16, 16);
            events(&mut d, replacement);
            d.pointer(0, 0, first | second);
            d.pointer(0, 0, 0);
            assert!(events(&mut d, replacement).is_empty());
        }
    }

    #[test]
    fn task_titles_clip_at_both_scales() {
        for k in [1, 2] {
            let (w, h) = (640 * k, 480 * k);
            let mut d = Desk::new(w, h, k);
            d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
            for i in 0..7 {
                d.create(i, 40, 20).unwrap();
            }
            let mut pixels = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut pixels).unwrap();
            let panel = |s: &Surface| {
                (h - PANEL as usize * k..h)
                    .flat_map(|y| (0..w).map(move |x| s.get(x, y)))
                    .collect::<Vec<_>>()
            };
            d.compose(&mut s);
            let before = panel(&s);
            d.set_title(0, &[b'W'; TITLE_MAX]).unwrap();
            d.compose(&mut s);
            let after = panel(&s);
            assert_ne!(before, after);
            let (x, _, width, _) = d.element(1).parts();
            for (i, pixel) in after.iter().enumerate() {
                if !(x..x + width).contains(&((i % w / k) as i64)) {
                    assert_eq!(*pixel, before[i]);
                }
            }
            d.set_title(0, b"WWWWWWWWWWWWWWWWWWWWdifferent").unwrap();
            d.compose(&mut s);
            assert_eq!(after, panel(&s));
            d.activate(6);
            d.compose(&mut s);
            let open = s.hash();
            d.set_title(5, b"Changed").unwrap();
            d.compose(&mut s);
            assert_ne!(s.hash(), open);
            d.close(5);
            d.compose(&mut s);
            let closed = s.hash();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut s);
            assert_eq!(s.hash(), closed);
        }
    }

    #[test]
    fn panel_and_popup_pointer() {
        let (mut d, a, b) = shell_desk();
        let y = 480 - PANEL / 2;
        let to = |d: &mut Desk, x: i64, y: i64, buttons: u32| {
            d.pointer(-2000, -2000, buttons);
            d.pointer(x, y, buttons);
        };
        let click = |d: &mut Desk, x: i64, y: i64| {
            to(d, x, y, 0);
            d.pointer(0, 0, 1);
            d.pointer(0, 0, 0);
        };
        click(&mut d, TASK_X + 10, y); // task a
        assert_eq!(d.focus(), Some(a));
        click(&mut d, TASK_X + TASK_W + 10, y); // task b
        assert_eq!(d.focus(), Some(b));
        click(&mut d, 10, y); // Apps
        assert_eq!(d.chrome(), Some(Chrome::Launcher));
        click(&mut d, 10, y); // Apps again closes it
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        click(&mut d, 10, y);
        let (px, py, _, _) = d.popup().unwrap();
        click(&mut d, px + 10, py + HEADER + 3 + ui::ROW + 2); // row 1
        assert_eq!(d.take_launch().as_deref(), Some(&b"Notes"[..]));
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        click(&mut d, 640 - 10, y); // Agent
        assert_eq!(d.chrome(), Some(Chrome::Agent));
        let (px, py, _, _) = d.popup().unwrap();
        click(&mut d, px + 5, py + 5); // inside, not on Close
        assert_eq!(d.chrome(), Some(Chrome::Agent));
        click(&mut d, px + 10, py + AGENT_BOX.1 - 10); // Close
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        // A press on a window outside an open launcher closes it and focuses the window.
        click(&mut d, 10, y);
        let (ax, ay) = d.window(a).map(|w| (w.x, w.y)).unwrap();
        click(&mut d, ax + BORDER + 2, ay + TITLE + 2);
        assert_eq!((d.chrome(), d.focus()), (None, Some(a)));
        // A window moved down stops with its title bar above the panel, and the pointer over
        // the panel sends it nothing.
        for _ in 0..80 {
            d.key(K_DOWN, ALT);
        }
        let (ax, ay) = d.window(a).map(|w| (w.x, w.y)).unwrap();
        assert_eq!(ay, 480 - PANEL - TITLE);
        events(&mut d, a);
        to(&mut d, ax + BORDER + 2, 480 - PANEL + 2, 0);
        assert!(events(&mut d, a).is_empty());
    }

    #[test]
    fn shell_composition() {
        let (w, h) = (640, 480);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        let (mut d, a, b) = shell_desk();
        d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
        d.compose(&mut s);
        // The panel: its background, the focused task's bar, the Apps and Agent outlines.
        for n in 1..=4 {
            let x = d.workspace_button(n).parts().0 as usize;
            let y = h - PANEL as usize;
            let bg = s.get(x + 3, y + 6);
            assert!(
                (6..22).any(|dy| (5..16).any(|dx| s.get(x + dx, y + dy) != bg)),
                "blank workspace {n}"
            );
        }
        assert_eq!(
            s.get(TASK_X as usize + 3 * TASK_W as usize, 480 - 1),
            PANEL_BG
        );
        let bar = (480 - 3) as usize;
        let tb = TASK_X as usize + TASK_W as usize + 12;
        assert_eq!(s.get(tb, bar), ui::FOCUS, "b's task has the focus bar");
        assert_ne!(s.get(TASK_X as usize + 12, bar), ui::FOCUS);
        assert_eq!(s.get(4, 480 - PANEL as usize + 14), ui::EDGE);
        // The focused window's frame is lighter, the other's is not.
        let (wa, wb) = (d.window(a).unwrap(), d.window(b).unwrap());
        let frame = |w: &Window| (w.x as usize + 1, (w.y + TITLE + 2) as usize);
        let (fa, fb) = (frame(wa), frame(wb));
        assert_eq!(s.get(fb.0, fb.1), FRAME_ON);
        assert_eq!(s.get(fa.0, fa.1), FRAME);
        // With the launcher open, the panel's damage equals a full composition.
        d.key(u32::from(b' '), ALT);
        d.key(K_DOWN, 0);
        d.set_notice(b"launch Gone failed: not installed");
        d.compose(&mut s);
        let (lx, ly, _, lh) = d.popup().unwrap();
        assert_eq!(s.get(lx as usize + 10, (ly + lh - 1) as usize), ui::FOCUS);
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash());
        // Closing it redraws what was under it.
        d.key(0x1B, 0);
        d.compose(&mut s);
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash());
        assert_eq!(
            s.get(lx as usize + 1, (ly + lh - 1) as usize),
            look::mix(DESK_TOP, DESK_BOTTOM, ((ly + lh - 1) * 255 / 480) as u8)
        );
    }

    #[test]
    fn titles() {
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap();
        let b = d.create(2, 100, 50).unwrap();
        let mut buf = [0; 32];
        assert_eq!(d.window(a).unwrap().shown(&mut buf), b"win 1 proc 1");
        let (w, h) = (640, 480);
        let mut px = vec![0; w * h];
        let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
        d.compose(&mut s).unwrap();
        let before = s.hash();
        assert_eq!(d.set_title(a, b"Term"), Ok(()));
        assert_eq!(d.window(a).unwrap().shown(&mut buf), b"Term");
        // The frame and the task button are drawn again, and they differ.
        d.compose(&mut s).unwrap();
        assert_ne!(s.hash(), before);
        let long = [b'x'; TITLE_MAX + 1];
        for bad in [&b""[..], &long, b"a\nb", b"caf\xC3\xA9", b"\x7F", b"\0"] {
            assert_eq!(d.set_title(a, bad), Err(E_INVAL));
        }
        assert_eq!(d.window(a).unwrap().title, b"Term"); // unchanged
        assert!(d.compose(&mut s).is_none()); // and nothing to draw
        assert_eq!(d.set_title(b, &long[..TITLE_MAX]), Ok(()));
        assert_eq!(d.window(b).unwrap().title.len(), TITLE_MAX);
        // A free slot or one past the desk.
        assert_eq!(d.set_title(2, b"x"), Err(E_INVAL));
        assert_eq!(d.set_title(MAX_WINDOWS, b"x"), Err(E_INVAL));
        // A redraw of the whole screen shows the same: the damage covered every change.
        d.compose(&mut s).unwrap();
        let mut fresh = vec![0; w * h];
        let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
        d.damage((0, 0, d.w, d.h));
        d.compose(&mut f).unwrap();
        assert_eq!(s.hash(), f.hash());
    }

    /// Super+W, Alt+F4 and the close button queue `Close` for the window, which stays open
    /// (GUI3); one close request waits at a time and a full queue keeps it.
    #[test]
    fn close_requests() {
        let mut k = Keys::default();
        let got: Vec<_> = [0x38, 0x3E, 0xBE, 0xB8, 0xE0, 0x3E, 0x3E]
            .iter()
            .flat_map(|&b| k.scan(b))
            .collect();
        assert_eq!(got, [(K_F4, ALT), (K_F4, 0)]); // an extended 0x3E is no F4
        let (mut d, a, b) = shell_desk();
        d.key(u32::from(b'w'), SUPER);
        d.key(K_F4, ALT);
        d.key(K_F4, 0);
        d.key(u32::from(b'W'), SUPER | SHIFT);
        // The two requests wait as one.
        assert_eq!(
            events(&mut d, b),
            [
                Event::Close,
                Event::Key {
                    code: K_F4,
                    mods: 0
                },
                Event::Key {
                    code: u32::from(b'W'),
                    mods: SUPER | SHIFT
                }
            ]
        );
        assert_eq!(d.stack().count(), 2);
        // With the launcher open no window has the focus, and nobody gets the request.
        d.key(u32::from(b' '), SUPER);
        d.key(u32::from(b'w'), SUPER);
        assert_eq!(d.chrome(), Some(Chrome::Launcher));
        d.key(0x1B, 0);
        events(&mut d, b);
        assert!(events(&mut d, a).is_empty());
        // A click on a's close button, where b does not cover it: a takes the focus and the
        // request, and the press grabs nothing.
        put(&mut d, a, 200, 16);
        put(&mut d, b, 16, 200);
        // A frame of 46 has no button: all of its title bar moves it.
        assert_eq!(d.window(a).unwrap().close_box(), None);
        d.pointer(-1000, -1000, 0);
        d.pointer(200 + 40, 20, 1);
        d.pointer(0, 0, 0);
        assert_eq!(events(&mut d, a), [Event::Focus(true)]);
        d.resize(a, 100, 20);
        events(&mut d, a);
        let (x, y, _, _) = d.window(a).unwrap().close_box().unwrap();
        switch(&mut d, ALT); // b takes the focus again
        events(&mut d, b);
        events(&mut d, a);
        d.pointer(-1000, -1000, 0);
        d.pointer(x + 2, y + 2, 1);
        d.pointer(30, 30, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.focus(), Some(a));
        assert_eq!(events(&mut d, a), [Event::Focus(true), Event::Close]);
        assert_eq!(d.window(a).unwrap().x, 200);
        // Left of the buttons the title bar still moves the window.
        let at = d.ptr;
        d.pointer(x - 2 * CLOSE - 4 - at.0, y + 2 - at.1, 1);
        d.pointer(-10, 0, 0);
        assert_eq!(d.window(a).unwrap().x, 190);
        assert!(events(&mut d, a).is_empty());
        // Repeated requests and a full queue.
        for _ in 0..QUEUE {
            d.key(u32::from(b'k'), 0);
        }
        d.key(u32::from(b'w'), SUPER);
        d.key(K_F4, ALT);
        let got = events(&mut d, a);
        assert_eq!((got.len(), got.last()), (QUEUE, Some(&Event::Close)));
        assert_eq!(got.iter().filter(|e| **e == Event::Close).count(), 1);
    }

    /// GUI4: a `Close` left unread for `HANG_MS` marks the window not responding, from the first
    /// request on, not the last; reading it ends the mark; a request to a marked window, by key
    /// or button, queues its owner to be ended once and no new `Close`. The title bar and the
    /// task button show the mark, and composition by damage equals a full one at scales 1 and 2.
    #[test]
    fn force_close() {
        for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut d = Desk::new(w, h, scale);
            d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
            let b = d.create(2, 100, 50).unwrap();
            let a = d.create(1, 200, 50).unwrap();
            put(&mut d, b, 16, 200);
            put(&mut d, a, 16, 16);
            d.set_time(1000);
            events(&mut d, a);
            d.key(u32::from(b'w'), SUPER);
            d.set_time(3000);
            d.key(K_F4, ALT); // replaces the request, keeps its time
            d.set_time(1000 + HANG_MS - 1);
            assert!(!d.hung(a));
            d.compose(&mut s).unwrap();
            let before = s.hash();
            d.set_time(1000 + HANG_MS);
            assert!(d.hung(a) && !d.hung(b));
            d.compose(&mut s).unwrap();
            assert_ne!(s.hash(), before);
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {scale}");
            // The application answers: the mark goes, and the frame is as before.
            assert_eq!(events(&mut d, a), [Event::Close]);
            assert!(!d.hung(a));
            d.compose(&mut s).unwrap();
            assert_eq!(s.hash(), before);
            assert_eq!(d.take_end(), None);
            // A late answer: the second request queues the owner, but the application reads its
            // `Close` before the kernel takes it, so nobody is ended.
            d.key(u32::from(b'w'), SUPER);
            d.set_time(1000 + 2 * HANG_MS);
            assert!(d.hung(a));
            d.key(u32::from(b'w'), SUPER);
            assert_eq!(events(&mut d, a), [Event::Close]);
            assert_eq!(d.take_end(), None);
            // It does not answer again: a second request by key, then by the button, ends it.
            d.key(u32::from(b'w'), SUPER);
            d.set_time(1000 + 3 * HANG_MS);
            assert!(d.hung(a));
            d.key(u32::from(b'w'), SUPER);
            let (x, y, _, _) = d.window(a).unwrap().close_box().unwrap();
            d.pointer(-1000, -1000, 0);
            d.pointer(x + 2, y + 2, 1);
            d.pointer(0, 0, 0);
            assert_eq!((d.take_end(), d.take_end()), (Some(1), None));
            assert_eq!(events(&mut d, a), [Event::Close]); // the first request only
            assert!(d.window(a).is_some()); // the desk closes nothing itself
            // The kernel ends the owner, which closes its window.
            d.close(a);
            assert_eq!(d.take_end(), None);
        }
        let mut buf = [0u8; LABEL];
        assert_eq!(with_hung(b"Term", true, &mut buf), b"Term (not responding)");
        let long = [b'x'; TITLE_MAX];
        assert_eq!(with_hung(&long, true, &mut buf).len(), LABEL);
        assert_eq!(with_hung(b"Term", false, &mut buf), b"Term");
    }

    /// The close button turns red under the pointer, and composition by damage still equals a
    /// full one as the pointer enters and leaves it.
    #[test]
    fn close_button_hover() {
        for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut d = Desk::new(w, h, scale);
            d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
            let a = d.create(1, 100, 50).unwrap();
            put(&mut d, a, 16, 16);
            d.compose(&mut s).unwrap();
            let (x, y, side, _) = d.window(a).unwrap().close_box().unwrap();
            let k = scale as i64;
            let corner = |s: &Surface| s.get((x * k) as usize, (y * k) as usize);
            assert_eq!(corner(&s), BAR_ON);
            d.pointer(-1000, -1000, 0);
            d.pointer(x + side - 1, y + 1, 0);
            d.compose(&mut s).unwrap();
            assert_eq!(corner(&s), CLOSE_HOT);
            d.pointer(1, 0, 0); // just right of the button
            d.compose(&mut s).unwrap();
            assert_eq!(corner(&s), BAR_ON);
            // Not red while a press held in b's content passes over it, red at the release.
            let b = d.create(2, 100, 50).unwrap();
            put(&mut d, b, 200, 200);
            let at = d.ptr;
            d.pointer(200 + 10 - at.0, 200 + TITLE + 10 - at.1, 1);
            let at = d.ptr;
            d.pointer(x + 2 - at.0, y + 2 - at.1, 1);
            d.compose(&mut s).unwrap();
            assert_eq!(corner(&s), IDLE_BAR);
            d.pointer(0, 0, 0);
            d.compose(&mut s).unwrap();
            assert_eq!(corner(&s), CLOSE_HOT);
            d.pointer(-3, 0, 0);
            d.compose(&mut s).unwrap();
            // The maximise and minimise buttons turn lighter, one at a time (#432).
            let (mx, nx) = {
                let win = d.window(a).unwrap();
                (win.max_box().unwrap().0, win.min_box().unwrap().0)
            };
            let at = d.ptr;
            d.pointer(mx + 1 - at.0, y + 1 - at.1, 0);
            d.compose(&mut s).unwrap();
            let lit = |s: &Surface, bx: i64| s.get((bx * k) as usize, (y * k) as usize);
            assert_eq!(
                (lit(&s, mx), lit(&s, nx), corner(&s)),
                (BUTTON_HOT, IDLE_BAR, IDLE_BAR)
            );
            d.pointer(nx - mx, 0, 0);
            d.compose(&mut s).unwrap();
            assert_eq!((lit(&s, mx), lit(&s, nx)), (IDLE_BAR, BUTTON_HOT));
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {scale}");
        }
    }

    #[test]
    fn snap_silent_hold_before_title_drag() {
        let usb = Some((2, 3));
        for (owner, other, detach) in [
            (None, usb, false),
            (usb, None, false),
            (usb, None, true),
            (usb, Some((3, 3)), true),
        ] {
            let (mut d, s) = one_window();
            to_at(&mut d, (40, 110));
            d.mouse_report_from(other, 0, 0, 1, 0); // held on wallpaper
            d.mouse_report_from(owner, 90, 0, 0, 0);
            d.mouse_report_from(owner, 0, 0, 1, 0);
            d.mouse_report_from(owner, 20, 0, 1, 0);
            assert_eq!(geometry(&d, s), (120, 100, 100, 50));
            if detach {
                d.usb_mouse_detach(owner.unwrap());
            } else {
                d.mouse_report_from(owner, 0, 0, 0, 0);
            }
            // No report from the wallpaper mouse since before the title press.
            d.mouse_report_from(other, 1, 0, 1, 0);
            assert!(d.grab.is_none(), "{owner:?} {other:?} {detach}");
            d.mouse_report_from(other, -151, 0, 1, 0);
            assert_eq!(d.snap_preview(), None);
            d.mouse_report_from(other, 0, 0, 0, 0);
            assert_eq!(geometry(&d, s), (120, 100, 100, 50));
            d.mouse_report_from(other, 150, 0, 1, 0);
            d.mouse_report_from(other, -150, 0, 1, 0);
            d.mouse_report_from(other, 0, 0, 0, 0);
            assert_eq!(geometry(&d, s), (0, 0, 314, 425));
        }
    }

    #[test]
    fn snap_masked_motion_preserves_content_release() {
        let usb = Some((2, 3));
        for (owner, other, detach) in [
            (None, usb, false),
            (usb, None, false),
            (usb, None, true),
            (usb, Some((3, 3)), true),
        ] {
            let (mut d, s) = one_window();
            to_at(&mut d, (130, 110));
            d.mouse_report_from(owner, 0, 0, 1, 0);
            d.mouse_report_from(other, 0, 0, 1, 0);
            d.mouse_report_from(owner, 10, 0, 0, 0);
            d.mouse_report_from(owner, 0, 30, 1, 0);
            assert!(matches!(d.grab, Some(Grab::Content(_))));
            events(&mut d, s);
            d.mouse_report_from(other, 5, 0, 1, 0);
            assert_eq!(d.owned_buttons, 1, "{owner:?} {other:?} {detach}");
            assert_eq!(
                events(&mut d, s),
                [Event::Pointer {
                    x: 32,
                    y: 16,
                    buttons: 1
                }]
            );
            if detach {
                d.usb_mouse_detach(owner.unwrap());
            } else {
                d.mouse_report_from(owner, 0, 0, 0, 0);
            }
            assert_eq!(
                events(&mut d, s),
                [Event::Pointer {
                    x: 32,
                    y: 16,
                    buttons: 0
                }]
            );
            assert!(d.grab.is_none());
        }
    }

    #[test]
    fn snap_content_chord_keeps_each_sources_buttons() {
        let (mut d, s) = one_window();
        let usb = (2, 3);
        to_at(&mut d, (130, 110));
        d.mouse_report(0, 0, 1, 0);
        d.mouse_report_from(Some(usb), 0, 0, 1, 0);
        d.mouse_report(10, 0, 0, 0);
        d.mouse_report(0, 30, 1, 0);
        events(&mut d, s);
        // USB left is still masked. Its fresh right joins the PS/2 content press.
        d.mouse_report_from(Some(usb), 0, 0, 3, 0);
        d.mouse_report_from(Some(usb), 0, 0, 2, 0);
        d.mouse_report(0, 0, 0, 0);
        assert_eq!(d.owned_buttons, 2);
        d.usb_mouse_detach(usb);
        assert_eq!(d.owned_buttons, 0);
        assert!(d.mice.is_empty());
        assert!(matches!(
            events(&mut d, s).as_slice(),
            [
                Event::Pointer { buttons: 3, .. },
                Event::Pointer { buttons: 3, .. },
                Event::Pointer { buttons: 2, .. },
                Event::Pointer { buttons: 0, .. },
            ]
        ));
        d.mouse_report_from(Some((3, 3)), 0, 0, 1, 0);
        assert_eq!(d.owned_buttons, 1);
    }

    #[test]
    fn snap_foreign_hold_needs_its_own_release() {
        let usb = Some((2, 3));
        let second = Some((3, 3));
        for (owner, other, detach) in [
            (None, usb, false),
            (usb, None, false),
            (usb, None, true),
            (usb, second, false),
            (usb, second, true),
        ] {
            let (mut d, s) = one_window();
            to_at(&mut d, (130, 110));
            d.mouse_report_from(owner, 0, 0, 1, 0);
            d.mouse_report_from(owner, 20, 0, 1, 0);
            d.mouse_report_from(other, 0, 0, 1, 0);
            if detach {
                d.usb_mouse_detach(owner.unwrap());
            } else {
                d.mouse_report_from(owner, 0, 0, 0, 0);
            }
            // Still held over the title, then moved to the edge and released.
            d.mouse_report_from(other, 1, 0, 1, 0);
            assert!(d.grab.is_none(), "{owner:?} {other:?} {detach}");
            d.mouse_report_from(other, -1000, 0, 1, 0);
            assert_eq!(d.snap_preview(), None);
            d.mouse_report_from(other, 0, 0, 0, 0);
            assert_eq!(geometry(&d, s), (120, 100, 100, 50));
            to_at(&mut d, (150, 110));
            d.mouse_report_from(other, 0, 0, 1, 0);
            d.mouse_report_from(other, -150, 0, 1, 0);
            assert_eq!(d.snap_preview(), Some(d.side(false)));
            d.mouse_report_from(other, 0, 0, 0, 0);
            assert_eq!(geometry(&d, s), (0, 0, 314, 425));
        }
    }

    #[test]
    fn snap_suppresses_only_buttons_seen_during_drag() {
        let (mut d, s) = one_window();
        let other = Some((2, 3));
        to_at(&mut d, (130, 110));
        d.mouse_report(0, 0, 1, 0);
        d.mouse_report(-130, 0, 1, 0);
        d.mouse_report_from(other, 0, 0, 3, 0);
        d.mouse_report(0, 0, 0, 0);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
        d.mouse_report_from(other, 120, -100, 3, 0);
        assert!(d.grab.is_none());
        // Releasing left alone makes a new left drag eligible while right stays masked.
        d.mouse_report_from(other, 0, 0, 2, 0);
        d.mouse_report_from(other, 0, 0, 3, 0);
        assert_eq!(d.buttons, 1);
        d.mouse_report_from(other, 520, 100, 3, 0);
        assert_eq!(d.snap_preview(), Some(d.side(true)));
        d.mouse_report_from(other, 0, 0, 2, 0);
        assert_eq!(geometry(&d, s), (320, 0, 314, 425));
        d.mouse_report_from(other, 0, 0, 0, 0);
        assert!(d.mice.is_empty());
    }

    #[test]
    fn snap_foreign_detach_and_replacement() {
        let (mut d, s) = one_window();
        to_at(&mut d, (130, 110));
        d.mouse_report(0, 0, 1, 0);
        d.mouse_report(20, 0, 1, 0);
        // Repeated replacements on one endpoint cannot exhaust suppression slots.
        for generation in 2..66 {
            d.mouse_report_from(Some((generation, 3)), 0, 0, 1, 0);
            d.usb_mouse_detach((generation, 3));
            assert_eq!(d.mice.len(), 1); // Only the PS/2 owner remains.
        }
        let other = Some((66, 5));
        d.mouse_report_from(other, 0, 0, 1, 0);
        d.mouse_report_from(Some((66, 3)), 0, 0, 1, 0);
        d.usb_mouse_detach((66, 3));
        d.mouse_report(0, 0, 0, 0);
        d.mouse_report_from(other, 0, 0, 1, 0);
        assert!(d.grab.is_none());
        let replacement = Some((67, 3));
        d.mouse_report_from(replacement, 0, 0, 1, 0);
        d.mouse_report_from(other, 0, 0, 0, 0);
        d.mouse_report_from(replacement, -150, 0, 1, 0);
        d.mouse_report_from(replacement, 0, 0, 0, 0);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
    }

    #[test]
    fn snap_only_drag_owner_can_release() {
        let usb = Some((2, 3));
        for (owner, other) in [
            (None, usb),
            (usb, None),
            (usb, Some((3, 3))),
            (usb, Some((2, 5))),
        ] {
            let (mut d, s) = one_window();
            to_at(&mut d, (130, 110));
            d.mouse_report_from(owner, 0, 0, 1, 0);
            d.mouse_report_from(owner, -130, 0, 1, 0);
            d.mouse_report_from(other, 0, 0, 0, 0);
            assert_eq!(geometry(&d, s), (-30, 100, 100, 50));
            assert_eq!(d.snap_preview(), Some(d.side(false)));
            if let Some(source) = other {
                d.mouse_report_from(other, 50, 20, 1, 0);
                d.usb_mouse_detach(source);
                assert_eq!(d.snap_preview(), Some(d.side(false)));
            }
            d.mouse_report_from(owner, 0, 0, 0, 0);
            assert_eq!(geometry(&d, s), (0, 0, 314, 425));
            assert_eq!(d.snap_preview(), None);
        }
    }

    #[test]
    fn snap_mouse_disconnect() {
        let (mut d, s) = one_window();
        to_at(&mut d, (130, 110));
        let first = (2, 3);
        let replacement = (3, 3);
        d.mouse_report_from(Some(first), 0, 0, 1, 0);
        d.mouse_report_from(Some(first), -130, 0, 1, 0);
        assert_eq!(d.snap_preview(), Some(d.side(false)));
        d.usb_mouse_detach(first);
        assert_eq!(d.snap_preview(), None);
        assert_eq!(geometry(&d, s), (-30, 100, 100, 50));
        d.mouse_report_from(Some(replacement), 8, 0, 0, 0);
        assert_eq!(geometry(&d, s), (-30, 100, 100, 50));
        d.mouse_report_from(Some(replacement), 0, 0, 1, 0);
        d.mouse_report_from(Some(replacement), -8, 0, 1, 0);
        assert_eq!(d.snap_preview(), Some(d.side(false)));
        d.usb_mouse_detach(first);
        assert_eq!(d.snap_preview(), Some(d.side(false)));
        d.usb_mouse_detach(replacement);
        to_at(&mut d, (20, 140));
        events(&mut d, s);
        d.mouse_report_from(Some(replacement), 0, 0, 1, 0);
        d.usb_mouse_detach(replacement);
        assert!(matches!(
            events(&mut d, s).as_slice(),
            [
                Event::Pointer { buttons: 1, .. },
                Event::Pointer { buttons: 0, .. }
            ]
        ));
    }

    #[test]
    fn snap_return_to_press_edge() {
        let (mut d, s) = one_window();
        put(&mut d, s, -30, 100);
        to_at(&mut d, (0, 110));
        d.pointer(0, 0, 1);
        assert_eq!(d.snap_preview(), None);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, s), (-30, 100, 100, 50));
        d.set_time(DOUBLE_MS + 1);
        d.pointer(0, 0, 1);
        d.pointer(50, 0, 1);
        d.pointer(-50, 0, 1);
        assert_eq!(d.snap_preview(), Some(d.side(false)));
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
    }

    #[test]
    fn snap_resize_owns_geometry() {
        let (mut d, s) = one_window();
        d.key(K_LEFT, SUPER);
        to_at(&mut d, (319, 100));
        d.pointer(0, 0, 1);
        d.key(K_UP, SUPER);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
        assert!(!d.window(s).unwrap().maximised());
        d.key(K_UP, SUPER);
        assert_eq!(geometry(&d, s), (0, 0, 634, 425));
        assert!(d.window(s).unwrap().maximised());
    }

    #[test]
    fn snap_retile_preserves_floating_origin() {
        let (mut d, s) = one_window();
        d.key(K_RIGHT, SUPER);
        to_at(&mut d, (480, 10));
        d.pointer(0, 0, 1);
        d.pointer(-160, -10, 1);
        d.pointer(0, 0, 0);
        assert!(d.window(s).unwrap().maximised());
        d.key(K_UP, SUPER);
        assert_eq!(geometry(&d, s), (100, 100, 100, 50));
    }

    #[test]
    fn snap_edges_and_corners() {
        for scale in [1, 2] {
            for (edge, frame) in [
                ((0, 1), (0, 0, 320, 453)),
                ((640, 451), (320, 0, 321, 453)),
                ((0, 0), (0, 0, 320, 226)),
                ((640, 0), (320, 0, 321, 226)),
                ((0, 452), (0, 226, 320, 227)),
                ((640, 480), (320, 226, 321, 227)),
                ((1, 0), (0, 0, 641, 453)),
            ] {
                let mut d = Desk::new(641 * scale, 481 * scale, scale);
                let s = d.create(1, 100, 50).unwrap();
                put(&mut d, s, 100, 100);
                to_at(&mut d, (130, 110));
                d.pointer(0, 0, 1);
                events(&mut d, s);
                to_at(&mut d, edge);
                assert_eq!(d.snap_preview(), Some(frame));
                assert_eq!(d.window(s).unwrap().outer().2, 106);
                assert!(events(&mut d, s).is_empty());
                d.pointer(0, 0, 0);
                let win = d.window(s).unwrap();
                assert_eq!(win.outer(), frame);
                assert_eq!(win.maximised(), frame.2 == 641);
                assert_eq!(d.snap_preview(), None);
                assert_eq!(
                    events(&mut d, s),
                    [Event::Resize {
                        w: (frame.2 - 6) as u32,
                        h: (frame.3 - 27) as u32,
                    }]
                );
                to_at(&mut d, (frame.0 + 30, frame.1 + 10));
                d.pointer(0, 0, 1);
                assert_eq!(d.window(s).unwrap().outer(), frame);
                to_at(&mut d, (220, 170));
                d.pointer(0, 0, 0);
                assert_eq!(geometry(&d, s), (220 - 30 * 106 / frame.2, 160, 100, 50));
            }
        }
    }

    #[test]
    fn snap_keys_and_refusals() {
        let (mut d, s) = one_window();
        to_at(&mut d, (130, 110));
        d.pointer(0, 0, 1);
        d.pointer(100, -110, 0);
        assert!(d.window(s).unwrap().maximised());
        d.key(K_UP, SUPER);
        assert_eq!(geometry(&d, s), (100, 100, 100, 50));
        events(&mut d, s);
        d.key(K_LEFT, SUPER);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
        d.key(K_RIGHT, SUPER);
        d.key(K_RIGHT, SUPER);
        assert_eq!(geometry(&d, s), (320, 0, 314, 425));
        assert_eq!(events(&mut d, s), [Event::Resize { w: 314, h: 425 }]);
        d.set_min(s, 400, 300).unwrap();
        d.key(K_UP, SUPER);
        d.key(K_LEFT, SUPER);
        assert_eq!(geometry(&d, s), (0, 0, 634, 425));
        d.key(K_UP, SUPER);
        assert_eq!(geometry(&d, s), (100, 100, 100, 50));
        let mut d = Desk::new(2048, 2048, 1);
        let big = d.create(1, 2048, 1500).unwrap();
        let s = d.create(2, 100, 50).unwrap();
        let start = geometry(&d, s);
        events(&mut d, s);
        d.key(K_RIGHT, SUPER);
        assert_eq!(geometry(&d, s), start);
        assert!(events(&mut d, s).is_empty());
        d.close(big);
        d.key(K_RIGHT, SUPER);
        assert_eq!(geometry(&d, s), (1024, 0, 1018, 1993));
    }

    #[test]
    fn snap_restore_retries_after_pixel_pressure() {
        let mut d = desk();
        let s = d.create(1, 1600, 1400).unwrap();
        d.key(K_LEFT, SUPER);
        let big = d.create(2, 1600, 1400).unwrap();
        // The second window covers the desk below y=8.
        to_at(&mut d, (80, 6));
        d.pointer(0, 0, 1);
        events(&mut d, s);
        d.pointer(30, 60, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, s), (0, 0, 314, 425));
        assert!(events(&mut d, s).is_empty());
        d.close(big);
        to_at(&mut d, (80, 10));
        d.pointer(0, 0, 1);
        d.pointer(30, 60, 0);
        assert_eq!(geometry(&d, s), (-291, 60, 1600, 1400));
    }

    #[test]
    fn snap_preview_damage_and_cancellation() {
        let (mut d, s) = one_window();
        let mut px = vec![0; 640 * 480];
        let mut surface = Surface::new(640, 480, 640, true, &mut px).unwrap();
        for close in [false, true] {
            to_at(&mut d, (130, 110));
            d.pointer(0, 0, 1);
            to_at(&mut d, (0, 150));
            d.compose(&mut surface).unwrap();
            assert_eq!(surface.get(319, 350), ui::pal().focus);
            d.key(K_RIGHT, SUPER);
            assert_eq!(d.snap_preview(), Some((0, 0, 320, 452)));
            if close {
                d.close(s);
            } else {
                d.pointer(130, -40, 0);
                assert_eq!(geometry(&d, s), (100, 100, 100, 50));
            }
            d.compose(&mut surface).unwrap();
            let partial = surface.hash();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut surface).unwrap();
            assert_eq!(partial, surface.hash());
        }
    }

    /// Super+Up, the maximise button and a double click on the title bar fill the area above
    /// the panel and restore the geometry kept (GUI5); each change queues `Resize`.
    #[test]
    fn maximise_and_restore() {
        let full = |d: &Desk| (d.w - 2 * BORDER, d.h - PANEL - TITLE - BORDER);
        let geo = |d: &Desk, s: usize| {
            let w = d.window(s).unwrap();
            (w.x, w.y, w.w as i64, w.h as i64, w.maximised())
        };
        let mut d = desk();
        let a = d.create(1, 200, 100).unwrap();
        put(&mut d, a, 30, 40);
        events(&mut d, a);
        let (fw, fh) = full(&d);
        assert_eq!((fw, fh), (634, 425));
        // Super+Up, twice.
        d.key(K_UP, SUPER);
        assert_eq!(geo(&d, a), (0, 0, fw, fh, true));
        assert_eq!(
            events(&mut d, a),
            [Event::Resize {
                w: fw as u32,
                h: fh as u32
            }]
        );
        d.key(K_UP, SUPER);
        assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
        assert_eq!(events(&mut d, a), [Event::Resize { w: 200, h: 100 }]);
        // Super+Shift+Up is no global key: it reaches the window.
        d.key(K_UP, SUPER | SHIFT);
        assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
        events(&mut d, a);
        // The button, at the press; the press grabs nothing.
        let (x, y, _, _) = d.window(a).unwrap().max_box().unwrap();
        d.pointer(-1000, -1000, 0);
        d.pointer(x + 2, y + 2, 1);
        d.pointer(40, 40, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geo(&d, a), (0, 0, fw, fh, true));
        let (x, y, _, _) = d.window(a).unwrap().max_box().unwrap();
        assert_eq!(x, 640 - BORDER - 3 - 2 * CLOSE);
        d.pointer(-1000, -1000, 0);
        d.pointer(x + 2, y + 2, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
        // A double click on the title bar within DOUBLE_MS and DOUBLE_PX.
        let click = |d: &mut Desk, ms: u64, dx: i64| {
            d.set_time(ms);
            d.pointer(dx, 0, 1);
            d.pointer(0, 0, 0);
        };
        d.pointer(-1000, -1000, 0);
        d.pointer(60, 50, 0);
        click(&mut d, 1000, 0);
        click(&mut d, 1000 + DOUBLE_MS, DOUBLE_PX);
        assert_eq!(geo(&d, a), (0, 0, fw, fh, true));
        d.pointer(-1000, -1000, 0);
        d.pointer(60, 10, 0);
        click(&mut d, 2000, 0);
        click(&mut d, 2001, 0);
        assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
        // Too slow, too far, or in the content: no double click.
        d.pointer(-1000, -1000, 0);
        d.pointer(60, 50, 0);
        click(&mut d, 5000, 0);
        click(&mut d, 5001 + DOUBLE_MS, 0);
        click(&mut d, 5002 + DOUBLE_MS, DOUBLE_PX + 1);
        let at = d.ptr;
        d.pointer(0, 80 - at.1, 0);
        click(&mut d, 5003 + DOUBLE_MS, 0);
        click(&mut d, 5004 + DOUBLE_MS, 0);
        assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
        // A maximised window that is moved and resized still restores what was kept.
        d.key(K_UP, SUPER);
        d.key(K_RIGHT, ALT);
        d.key(K_LEFT, ALT | SHIFT);
        assert_eq!(geo(&d, a), (STEP, 0, fw - STEP, fh, true));
        d.key(K_UP, SUPER);
        assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
        // While the launcher has the focus, Super+Up does nothing.
        d.key(u32::from(b' '), SUPER);
        d.key(K_UP, SUPER);
        assert_eq!(geo(&d, a), (30, 40, 200, 100, false));
        d.key(0x1B, 0);
        // A frame under four buttons wide has no maximise button.
        let n = d.create(1, 60, 20).unwrap();
        assert!(d.window(n).unwrap().close_box().is_some());
        assert_eq!(d.window(n).unwrap().max_box(), None);
        // A window under the minimum size comes back at its own size (#432).
        let t = d.create(1, MIN_W - 6, MIN_H - 4).unwrap();
        d.key(K_UP, SUPER);
        assert!(geo(&d, t).4);
        d.key(K_UP, SUPER);
        let size = (MIN_W as i64 - 6, MIN_H as i64 - 4);
        assert_eq!(
            (geo(&d, t).2, geo(&d, t).3, geo(&d, t).4),
            (size.0, size.1, false)
        );
        // A maximise past the pixel bound changes nothing.
        let mut d = Desk::new(4000, 2200, 1);
        let big = d.create(1, 2048, 2000).unwrap();
        let s = d.create(2, 100, 100).unwrap();
        let was = geo(&d, s);
        events(&mut d, s);
        d.key(K_UP, SUPER);
        assert_eq!(geo(&d, s), was);
        assert!(events(&mut d, s).is_empty());
        d.close(big);
        d.key(K_UP, SUPER);
        assert!(geo(&d, s).4);
    }

    /// The maximise button, a square or two, drawn by damage as a full composition draws it,
    /// at scales 1 and 2.
    #[test]
    fn maximise_composition() {
        for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut d = Desk::new(w, h, scale);
            d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
            let a = d.create(1, 100, 50).unwrap();
            let b = d.create(2, 100, 50).unwrap();
            put(&mut d, a, 16, 16);
            put(&mut d, b, 300, 200);
            d.compose(&mut s).unwrap();
            let (x, y, side, _) = d.window(b).unwrap().max_box().unwrap();
            let k = scale as i64;
            // The square's top left corner, a quarter of the button in.
            let mark = |s: &Surface, x: i64, y: i64| {
                s.get(
                    (x * k + side * k / 4) as usize,
                    (y * k + side * k / 4) as usize,
                )
            };
            assert_eq!(mark(&s, x, y), ui::FG);
            d.key(K_UP, SUPER);
            d.compose(&mut s).unwrap();
            let (x, y, _, _) = d.window(b).unwrap().max_box().unwrap();
            // Maximised: the front square starts lower, so that corner is the bar's.
            assert_eq!(mark(&s, x, y), BAR_ON);
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash());
            d.key(K_UP, SUPER);
            d.compose(&mut s).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash());
        }
    }

    #[test]
    fn switcher_tracks_focus_and_commits_on_last_alt_release() {
        let mut d = desk();
        let a = d.create(1, 40, 20).unwrap();
        let b = d.create(2, 40, 20).unwrap();
        let c = d.create(3, 40, 20).unwrap();
        d.set_focus(Some(a));
        d.key(K_DOWN, SUPER);
        assert_eq!(d.focus(), Some(c));
        for slot in [a, b, c] {
            events(&mut d, slot);
        }
        for scan in [0x38, 0xE0, 0x38, 0x0F, 0x8F] {
            d.scan(scan);
        }
        assert_eq!(d.switching, Some(a));
        d.scan(0x0F);
        assert_eq!(d.switching, Some(b));
        d.scan(0x0F);
        assert_eq!(d.switching, Some(c));
        for scan in [0x2A, 0x0F, 0xAA, 0x0F, 0x0F, 0xB8, 0x1E, 0x3E] {
            d.scan(scan);
        }
        assert_eq!((d.switching, d.focus()), (Some(a), Some(c)));
        assert!(d.window(a).unwrap().minimised());
        for slot in [a, b, c] {
            assert!(events(&mut d, slot).is_empty());
        }
        d.scan(0xE0);
        d.scan(0xB8);
        assert_eq!((d.switching, d.focus()), (None, Some(a)));
        assert!(!d.window(a).unwrap().minimised());
        assert_eq!(events(&mut d, c), [Event::Focus(false)]);
        assert_eq!(events(&mut d, a), [Event::Focus(true)]);
        switch(&mut d, ALT);
        assert_eq!(d.focus(), Some(c));
    }

    #[test]
    fn switcher_redraws_over_the_launcher() {
        for k in [1, 2] {
            let (w, h) = (640 * k, 480 * k);
            let mut d = Desk::new(w, h, k);
            let a = d.create(1, 80, 40).unwrap();
            let b = d.create(2, 80, 40).unwrap();
            d.key(0x20, ALT);
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            d.compose(&mut s).unwrap();
            let before = s.hash();
            d.key(9, ALT);
            d.compose(&mut s).unwrap();
            let (x, y, _, _) = d.popup().unwrap();
            let selected = |s: &Surface, row| {
                s.get(
                    (x as usize + 8) * k,
                    (y as usize + HEADER as usize + 8 + row * (LINE as usize + 4)) * k,
                )
            };
            assert_eq!(selected(&s, 1), ui::SEL);
            d.key(9, ALT);
            d.compose(&mut s).unwrap();
            assert_eq!(selected(&s, 0), ui::SEL);
            assert_ne!(selected(&s, 1), ui::SEL);
            d.key(0x1B, ALT);
            d.compose(&mut s).unwrap();
            assert_eq!(s.hash(), before);
            assert_eq!((d.focus(), d.chrome()), (None, Some(Chrome::Launcher)));
            assert_eq!(d.z, [a, b]);
        }
    }

    type Scan = fn(&mut Desk, u8);
    const SOURCES: [(Scan, Scan); 2] = [(Desk::scan, Desk::usb_scan), (Desk::usb_scan, Desk::scan)];

    use crate::hid::Typist;

    fn report(d: &mut Desk, k: &mut Typist, mods: u8, key: u8) {
        k.report(&[mods, 0, key, 0, 0, 0, 0, 0], 0, &mut |b| d.usb_scan(b))
            .unwrap();
    }

    #[test]
    fn usb_alt_handoff_keeps_preview_until_all_up() {
        for (from, to) in [(4, 64), (64, 4)] {
            let (mut d, a, b) = shell_desk();
            d.minimise(b);
            let mut k = Typist::new(0x2B);
            report(&mut d, &mut k, from, 43);
            assert_eq!(d.switching, Some(b));
            assert!(k.report(&[to, 0, 43], 0, &mut |_| panic!()).is_err());
            report(&mut d, &mut k, to, 43); // Tab stays down across the handoff
            assert_eq!((d.switching, d.focus()), (Some(b), Some(a)));
            assert!(d.window(b).unwrap().minimised());
            report(&mut d, &mut k, 0, 0);
            assert_eq!((d.switching, d.focus()), (None, Some(b)));
            assert!(!d.window(b).unwrap().minimised());
        }
    }

    #[test]
    fn idle_usb_detach_cancels_preview_but_preserves_held_alt() {
        let (mut d, a, b) = shell_desk();
        d.minimise(b);
        let mut first = Typist::new(0x2B);
        let mut idle = Typist::new(0x2B);
        report(&mut d, &mut first, 4, 43);
        assert_eq!(d.switching, Some(b));
        d.usb_detach(0, &mut idle);
        assert_eq!((d.switching, d.focus()), (None, Some(a)));
        assert!(d.window(b).unwrap().minimised());
        report(&mut d, &mut first, 4, 0);
        report(&mut d, &mut first, 4, 43); // no new Alt make
        assert_eq!(d.switching, Some(b));
        report(&mut d, &mut first, 0, 0);
        assert_eq!(d.focus(), Some(b));
    }

    #[test]
    fn usb_detach_releases_only_the_departing_keyboards_holds() {
        let (mut d, a, b) = shell_desk();
        let mut first = Typist::new(0x2B);
        let mut second = Typist::new(0x2B);
        report(&mut d, &mut first, 2, 0); // left Shift
        d.usb_detach(0, &mut second); // idle
        report(&mut d, &mut first, 2, 4);
        report(&mut d, &mut first, 0, 0);
        report(&mut d, &mut first, 0, 4);
        assert_eq!(
            events(&mut d, b),
            [
                Event::Key {
                    code: 65,
                    mods: SHIFT
                },
                Event::Key { code: 97, mods: 0 },
            ]
        );
        d.minimise(b);
        for alt in [4, 64] {
            // both keyboards use the same left or right Alt
            report(&mut d, &mut first, alt, 0);
            d.usb_detach(0, &mut second);
            report(&mut d, &mut second, alt, 43); // Tab
            report(&mut d, &mut second, alt, 43); // duplicate report
            assert_eq!(d.switching, Some(b));
            d.usb_detach(0, &mut second);
            assert_eq!((d.switching, d.focus()), (None, Some(a)));
            assert!(d.window(b).unwrap().minimised());
            report(&mut d, &mut second, 0, 43); // first Alt survived the detach
            assert_eq!(d.switching, Some(b));
            report(&mut d, &mut second, alt, 0);
            report(&mut d, &mut first, 0, 0);
            assert_eq!((d.switching, d.focus()), (Some(b), Some(a)));
            report(&mut d, &mut second, 0, 0); // ordinary last release restores
            assert_eq!(d.focus(), Some(b));
            assert!(!d.window(b).unwrap().minimised());
            d.minimise(b);
        }
    }

    #[test]
    fn mixed_keyboards_commit_only_on_last_alt() {
        for (first, last) in SOURCES {
            let (mut d, a, b) = shell_desk();
            d.minimise(b);
            first(&mut d, 0x38);
            last(&mut d, 0x38);
            first(&mut d, 0x0F);
            first(&mut d, 0xB8);
            assert_eq!((d.switching, d.focus()), (Some(b), Some(a)));
            assert!(d.window(b).unwrap().minimised());
            last(&mut d, 0xB8);
            assert_eq!((d.switching, d.focus()), (None, Some(b)));
            assert!(!d.window(b).unwrap().minimised());
        }
    }

    #[test]
    fn mixed_keyboard_loss_cancels_without_clearing_the_other_source() {
        for (lost, kept) in SOURCES {
            let (mut d, a, b) = shell_desk();
            d.minimise(b);
            events(&mut d, a);
            kept(&mut d, 0x38);
            lost(&mut d, 0x38);
            lost(&mut d, 0x0F);
            assert_eq!(d.switching, Some(b));
            kept(&mut d, 0x2A);
            lost(&mut d, 0x1D);
            kept(&mut d, 0xE0);
            lost(&mut d, 0xFF);
            assert_eq!((d.switching, d.focus()), (None, Some(a)));
            assert!(d.window(b).unwrap().minimised());
            lost(&mut d, 0x1E);
            kept(&mut d, 0x5B); // left Super completes the other source's prefix
            lost(&mut d, 0x1E);
            kept(&mut d, 0xE0);
            kept(&mut d, 0xDB);
            kept(&mut d, 0xB8);
            kept(&mut d, 0xAA);
            lost(&mut d, 0x1E);
            assert_eq!(
                events(&mut d, a),
                [
                    Event::Key {
                        code: u32::from(b'A'),
                        mods: ALT | SHIFT
                    },
                    Event::Key {
                        code: u32::from(b'A'),
                        mods: ALT | SHIFT | SUPER
                    },
                    Event::Key {
                        code: u32::from(b'a'),
                        mods: 0
                    },
                ]
            );
            assert!(d.window(b).unwrap().minimised());
        }
    }

    #[test]
    fn dismissal_report_preserves_content_grab_and_later_wheel() {
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap();
        put(&mut d, a, 300, 208);
        d.mouse_report(0, 0, 1, 0);
        events(&mut d, a);
        d.key(9, ALT);
        d.mouse_report(0, 0, 3, 1);
        assert_eq!(d.switching, None);
        assert!(events(&mut d, a).is_empty());
        d.mouse_report(1, 0, 3, 2);
        assert!(matches!(
            events(&mut d, a).as_slice(),
            [
                Event::Pointer { buttons: 1, .. },
                Event::Wheel { dz: 2, .. }
            ]
        ));
        d.mouse_report(0, 0, 2, 0);
        d.mouse_report(0, 0, 0, 0);
        assert!(matches!(
            events(&mut d, a).as_slice(),
            [Event::Pointer { buttons: 0, .. }]
        ));
        assert!(d.grab.is_none());

        // A held panel press suppresses clicks, not wheel reports over a window.
        d.mouse_report(-1000, 1000, 1, 0);
        events(&mut d, a);
        d.mouse_report(320, 240 - d.h + 1, 1, -1);
        assert!(matches!(
            events(&mut d, a).as_slice(),
            [Event::Wheel { dz: -1, .. }]
        ));
    }

    #[test]
    fn keyboard_loss_after_queued_alt_tab() {
        use crate::kbd::{INPUT_RING, InputRing, Src};
        for mouse in [true, false] {
            let mut d = desk();
            let a = d.create(1, 40, 20).unwrap();
            let b = d.create(2, 40, 20).unwrap();
            events(&mut d, b);
            let mut ring = InputRing::new();
            for _ in 0..INPUT_RING - 3 {
                ring.push(false, 0x9E); // harmless key releases
            }
            for byte in [0x38, 0x0F, 0xE0] {
                ring.push(false, byte);
            }
            ring.push(mouse, 0xB8); // mouse loss or a lost Alt release
            for _ in 0..INPUT_RING {
                let (src, byte) = ring.pop().unwrap();
                assert_eq!(src, Src::Kbd);
                d.scan(byte);
            }
            assert_eq!(d.switching, Some(a));
            if mouse {
                assert_eq!(ring.pop(), None);
                d.scan(0xB8); // extended release leaves left Alt held
                assert_eq!(d.switching, Some(a));
                d.scan(0xB8);
                assert_eq!(d.focus(), Some(a));
            } else {
                ring.push(false, 0x1E);
                while let Some((Src::Kbd, byte)) = ring.pop() {
                    d.scan(byte);
                }
                assert_eq!((d.switching, d.focus()), (None, Some(b)));
                assert_eq!(events(&mut d, b), [Event::Key { code: 97, mods: 0 }]);
            }
        }
    }

    #[test]
    fn switcher_keeps_selection_on_short_screen() {
        let mut d = Desk::new(320, 200, 1);
        for owner in 1..=MAX_WINDOWS {
            d.create(owner as u32, 40, 20).unwrap();
        }
        let mut px = vec![0; 320 * 200];
        let mut s = Surface::new(320, 200, 320, true, &mut px).unwrap();
        for _ in 0..MAX_WINDOWS {
            d.key(9, ALT);
            d.compose(&mut s).unwrap();
            let (x, y, _, h) = d.popup().unwrap();
            assert!(y + h <= d.h - PANEL);
            assert!(
                (y + HEADER..y + h).any(|row| s.get((x + 8) as usize, row as usize) == ui::SEL)
            );
        }
    }

    #[test]
    fn switcher_cancel_close_and_slot_reuse() {
        let mut d = desk();
        let a = d.create(1, 40, 20).unwrap();
        let b = d.create(2, 40, 20).unwrap();
        let c = d.create(3, 40, 20).unwrap();
        for cancel in [0x01, 0xFF] {
            for scan in [0x38, 0x0F, cancel, 0xB8] {
                d.scan(scan);
            }
            assert_eq!((d.switching, d.focus()), (None, Some(c)));
        }
        put(&mut d, c, 300, 208); // the pointer is in c's content, under the preview
        events(&mut d, c);
        d.scan(0x38);
        d.scan(0x0F);
        d.mouse_report(0, 0, 1, 1);
        d.pointer(0, 0, 0);
        d.scan(0xB8);
        assert_eq!((d.switching, d.focus()), (None, Some(c)));
        assert!(events(&mut d, c).is_empty());
        d.scan(0x38);
        d.scan(0x0F);
        d.close(a);
        assert_eq!(d.switching, Some(b));
        d.close(b);
        assert_eq!(d.switching, None);
        let new = d.create(4, 40, 20).unwrap();
        d.set_focus(Some(c));
        d.scan(0xB8);
        assert_eq!(d.focus(), Some(c));
        d.minimise(c);
        d.minimise(new);
        switch(&mut d, ALT);
        assert_eq!(d.focus(), Some(new));
    }

    /// Super+Down and the minimise button hide a window, which then takes no input and passes
    /// the focus on; its task button, the keyboard's panel and a focus change bring it back
    /// with its content and place (GUI6).
    #[test]
    fn minimise_and_restore() {
        let geo = |d: &Desk, s: usize| {
            let w = d.window(s).unwrap();
            (w.x, w.y, w.w, w.h, w.minimised(), w.px[5 * w.w + 7])
        };
        let mut d = desk();
        let a = d.create(1, 200, 100).unwrap();
        let b = d.create(2, 200, 100).unwrap();
        put(&mut d, a, 30, 40);
        put(&mut d, b, 300, 200);
        d.draw(a, (7, 5, 1, 1), &[0x12_3456]).unwrap();
        let shown = (30, 40, 200, 100, false, 0x12_3456);
        switch(&mut d, ALT); // a takes the focus
        events(&mut d, a);
        events(&mut d, b);
        // Super+Down: a hides and b takes the focus.
        d.key(K_DOWN, SUPER);
        assert_eq!(geo(&d, a), (30, 40, 200, 100, true, 0x12_3456));
        assert_eq!(d.focus(), Some(b));
        assert_eq!(events(&mut d, a), [Event::Focus(false)]);
        assert_eq!(events(&mut d, b), [Event::Focus(true)]);
        // No input: keys go to b; a press or motion where a was reaches neither window.
        d.key(u32::from(b'k'), 0);
        d.pointer(-1000, -1000, 0);
        d.pointer(30 + 10, 40 + 5, 0);
        d.pointer(0, 0, 1);
        d.pointer(20, 0, 1);
        d.pointer(0, 30, 0);
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
        assert!(events(&mut d, a).is_empty());
        assert_eq!(
            events(&mut d, b),
            [Event::Key {
                code: 0x6B,
                mods: 0
            }]
        );
        assert_eq!(
            (geo(&d, a), d.focus()),
            ((30, 40, 200, 100, true, 0x12_3456), Some(b))
        );
        // The task list keeps a. Cancelling the preview leaves it hidden.
        d.key(9, ALT);
        assert_eq!(d.switching, Some(a));
        d.key(0x1B, ALT);
        assert_eq!(d.tasks(), [(a, 1), (b, 2)]);
        assert_eq!((d.focus(), &d.z[..]), (Some(b), &[a, b][..]));
        // A click on a's task button restores it on top with the focus.
        d.pointer(-1000, -1000, 0);
        d.pointer(TASK_X + 10, d.h - PANEL / 2, 1);
        d.pointer(0, 0, 0);
        assert_eq!(
            (geo(&d, a), d.focus(), d.z.last()),
            (shown, Some(a), Some(&a))
        );
        assert_eq!(events(&mut d, a), [Event::Focus(true)]);
        // The button hides it at the press, which grabs nothing.
        let (x, y, _, _) = d.window(a).unwrap().min_box().unwrap();
        assert_eq!(d.window(a).unwrap().max_box().unwrap().0, x + CLOSE);
        d.pointer(-1000, -1000, 0);
        d.pointer(x + 2, y + 2, 1);
        d.pointer(40, 40, 1);
        d.pointer(0, 0, 0);
        assert_eq!((geo(&d, a).4, d.focus()), (true, Some(b)));
        assert_eq!(d.window(b).unwrap().x, 300);
        // The keyboard's panel restores it: Alt+P, Right, Enter.
        d.key(u32::from(b'p'), ALT);
        d.key(K_RIGHT, 0);
        d.key(u32::from(b'\n'), 0);
        assert_eq!((geo(&d, a), d.focus(), d.chrome()), (shown, Some(a), None));
        // A maximised window stays maximised through a minimise.
        d.key(K_UP, SUPER);
        d.key(K_DOWN, SUPER);
        assert!(d.window(a).unwrap().maximised() && geo(&d, a).4);
        d.key(u32::from(b'p'), ALT);
        d.key(K_RIGHT, 0);
        d.key(u32::from(b'\n'), 0);
        assert!(d.window(a).unwrap().maximised() && !geo(&d, a).4);
        d.key(K_UP, SUPER);
        assert_eq!(geo(&d, a), shown);
        // Both hidden: cancelling the preview leaves both hidden.
        d.key(K_DOWN, SUPER);
        d.key(K_DOWN, SUPER);
        events(&mut d, a);
        events(&mut d, b);
        assert_eq!(d.focus(), None);
        d.key(u32::from(b'k'), 0);
        d.key(9, ALT);
        d.key(0x1B, ALT);
        d.key(u32::from(b' '), SUPER);
        d.key(K_DOWN, SUPER);
        d.key(0x1B, 0);
        assert_eq!(d.focus(), None);
        assert!(events(&mut d, a).is_empty() && events(&mut d, b).is_empty());
        // Super+Down while the launcher has the focus does nothing.
        d.pointer(-1000, -1000, 0);
        d.pointer(TASK_X + TASK_W + 10, d.h - PANEL / 2, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.focus(), Some(b));
        d.key(u32::from(b' '), SUPER);
        d.key(K_DOWN, SUPER);
        d.key(0x1B, 0);
        assert_eq!((geo(&d, b).4, d.focus()), (false, Some(b)));
        // Closing a hidden window keeps the focus.
        d.close(a);
        assert_eq!(d.focus(), Some(b));
        // A frame under five buttons wide has a maximise button but no minimise button.
        let n = d.create(1, 70, 20).unwrap();
        assert!(d.window(n).unwrap().max_box().is_some());
        assert_eq!(d.window(n).unwrap().min_box(), None);
    }

    /// A press on the minimise button reaches no window that was beneath it, also while held
    /// and at the release; the pointer reaches windows again after the release (GUI6).
    #[test]
    fn minimise_press_reaches_no_window_beneath() {
        let mut d = desk();
        let b = d.create(2, 200, 100).unwrap();
        let a = d.create(1, 200, 100).unwrap();
        put(&mut d, b, 30, 40);
        put(&mut d, a, 40, 50);
        events(&mut d, a);
        events(&mut d, b);
        let (x, y, _, _) = d.window(a).unwrap().min_box().unwrap();
        d.pointer(-1000, -1000, 0);
        d.pointer(x + 2, y + 13, 1); // over b's content, below a's title bar
        assert!(d.window(b).unwrap().local(d.ptr).1 >= 0);
        d.pointer(5, 5, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.focus(), Some(b));
        assert_eq!(events(&mut d, b), [Event::Focus(true)]);
        d.pointer(1, 0, 0);
        assert!(matches!(
            events(&mut d, b)[..],
            [Event::Pointer { buttons: 0, .. }]
        ));
    }

    /// A window closed after a press on its title bar leaves no half double click for the next
    /// window in its slot (#432).
    #[test]
    fn double_click_not_carried_to_a_new_window() {
        let mut d = desk();
        let a = d.create(1, 200, 100).unwrap();
        put(&mut d, a, 30, 40);
        d.set_time(1000);
        d.pointer(-1000, -1000, 0);
        d.pointer(60, 50, 1);
        d.pointer(0, 0, 0);
        d.close(a);
        let n = d.create(1, 200, 100).unwrap();
        assert_eq!(n, a);
        put(&mut d, n, 30, 40);
        d.set_time(1001);
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
        assert!(!d.window(n).unwrap().maximised());
    }

    /// A minimised window is not composed and its task button is dim; composition by damage
    /// equals a full one, and the minimise button's line is drawn, at scales 1 and 2.
    #[test]
    fn minimise_composition() {
        for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
            let k = scale as i64;
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut bare = vec![0; w * h];
            let mut e = Surface::new(w, h, w, true, &mut bare).unwrap();
            Desk::new(w, h, scale).compose(&mut e).unwrap();
            let mut d = Desk::new(w, h, scale);
            let a = d.create(1, 100, 50).unwrap();
            let b = d.create(2, 100, 50).unwrap();
            put(&mut d, a, 16, 16);
            put(&mut d, b, 300, 200);
            d.compose(&mut s).unwrap();
            let (x, y, side, _) = d.window(b).unwrap().min_box().unwrap();
            let line = (x * k + side * k / 2, y * k + side * k * 3 / 4 - 1);
            assert_eq!(s.get(line.0 as usize, line.1 as usize), ui::FG);
            // The 8x8 font draws whole pixels of the text colour: FG while shown, DIM hidden.
            let task = |s: &Surface| {
                let mut c = alloc::collections::BTreeSet::new();
                for py in ((h as i64 / k - PANEL + 8) * k)..((h as i64 / k - 8) * k) {
                    for px in ((TASK_X + 8) * k)..((TASK_X + TASK_W - 8) * k) {
                        c.insert(s.get(px as usize, py as usize));
                    }
                }
                c
            };
            assert!(task(&s).contains(&ui::FG));
            switch(&mut d, ALT);
            d.key(K_DOWN, SUPER);
            d.compose(&mut s).unwrap();
            let seen = task(&s);
            assert!(seen.contains(&ui::DIM) && !seen.contains(&ui::FG));
            // Where a was, the desk shows through.
            for (px, py) in [(20, 20), (60, 40), (110, 70)] {
                let (px, py) = ((px * k) as usize, (py * k) as usize);
                assert_eq!(s.get(px, py), e.get(px, py));
            }
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash());
            // Restored by its task button, it is drawn again as a full composition draws it.
            d.pointer(-1000, -1000, 0);
            d.pointer(TASK_X + 10, d.h - PANEL / 2, 1);
            d.pointer(0, 0, 0);
            d.compose(&mut s).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash());
            assert_ne!(
                s.get((20 * k) as usize, (20 * k) as usize),
                e.get((20 * k) as usize, (20 * k) as usize)
            );
        }
    }

    #[test]
    fn event_records() {
        let r = Event::Pointer {
            x: -1,
            y: 2,
            buttons: 1,
        }
        .record();
        assert_eq!(r, [2, 0, 0, 0, 255, 255, 255, 255, 2, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(Event::Focus(true).record()[..8], [3, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(
            Event::Close.record(),
            [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        let mut t = [0; 32];
        let n = title_text(&mut t, 12, 3);
        assert_eq!(&t[..n], b"win 12 proc 3");
        let n = title_text(&mut t, u32::MAX, u32::MAX);
        assert_eq!(&t[..n], b"win 4294967295 proc 4294967295");
    }

    /// Moves the pointer to `at`.
    fn to_at(d: &mut Desk, at: (i64, i64)) {
        let p = d.ptr;
        d.pointer(at.0 - p.0, at.1 - p.1, d.buttons);
    }

    /// A desk with one 100 by 50 window, frame at 100,100 (106 by 77), its events read.
    fn one_window() -> (Desk, usize) {
        let mut d = desk();
        let a = d.create(1, 100, 50).unwrap();
        put(&mut d, a, 100, 100);
        events(&mut d, a);
        (d, a)
    }

    fn geometry(d: &Desk, s: usize) -> (i64, i64, usize, usize) {
        let w = d.window(s).unwrap();
        (w.x, w.y, w.w, w.h)
    }

    #[test]
    fn switcher_restores_modal_group() {
        let (mut d, p) = one_window();
        let c = d.create_child(1, p, WS_MODAL, [0, 0, 80, 40]).unwrap();
        let b = d.create(2, 40, 20).unwrap();
        let a = d.create(3, 40, 20).unwrap();
        assert_eq!(d.mru().collect::<Vec<_>>(), [a, b, p]);
        switch(&mut d, ALT | SHIFT);
        assert_eq!(d.focus(), Some(c));
        assert_eq!(d.z, [b, a, p, c]);
        assert_eq!(d.switch_rows(), 3);
        d.minimise(c);
        assert_eq!(d.focus(), Some(a));
        switch(&mut d, ALT);
        assert_eq!(d.focus(), Some(c));
        assert!(d.shown(p) && d.shown(c));
        events(&mut d, p);
        events(&mut d, c);
        d.key(65, 0);
        assert_eq!(events(&mut d, c), [Event::Key { code: 65, mods: 0 }]);
        assert!(!d.pending(p));
        switch(&mut d, ALT);
        assert_eq!(d.focus(), Some(a));
        d.scan(0x38);
        d.scan(0x0f);
        assert_eq!(d.switching, Some(p));
        d.close(c);
        d.scan(0xb8);
        assert_eq!(d.focus(), Some(p));
    }

    #[test]
    fn menu_drag_keeps_opposite_edges_until_work_area_clamps() {
        let bottom = 480 - PANEL;
        let x = 640 - 192 - 2 * BORDER;
        let y = bottom - 62 - TITLE - BORDER;
        for (at, dx, dy, left, top) in [
            ((x + 50, bottom - 1), 0, -8, 0, 0),
            ((x + 50, y + 1), 0, 8, 0, 8),
            ((639, y + 40), -8, 0, 0, 0),
            ((x + 1, y + 40), 8, 0, 8, 0),
            ((639, bottom - 1), -8, -8, 0, 0),
            ((x + 1, bottom - 1), 8, -8, 8, 0),
            ((639, y + 1), -8, 8, 0, 8),
            ((x + 1, y + 1), 8, 8, 8, 8),
        ] {
            let (mut d, p) = one_window();
            let m = d.create_child(1, p, WS_MENU, [500, 300, 184, 54]).unwrap();
            d.key(K_DOWN, ALT | SHIFT);
            d.key(K_RIGHT, ALT | SHIFT);
            assert_eq!(geometry(&d, m), (x, y, 192, 62));
            to_at(&mut d, at);
            d.pointer(0, 0, 1);
            d.pointer(dx, dy, 1);
            let shrunk = (
                x + left,
                y + top,
                192 - dx.unsigned_abs() as usize,
                62 - dy.unsigned_abs() as usize,
            );
            assert_eq!(geometry(&d, m), shrunk, "{at:?}");
            d.pointer(-dx, -dy, 1);
            assert_eq!(geometry(&d, m), (x, y, 192, 62), "{at:?}");
            d.pointer(dx, dy, 1);
            d.pointer(0, 0, 0);
            assert_eq!(geometry(&d, m), shrunk, "{at:?}");
        }
    }

    #[test]
    fn menu_bottom_drag_clamps_then_returns_to_grab_frame() {
        for kind in [WS_MENU, WS_CHILD, WS_MODAL] {
            let (mut d, p) = one_window();
            let m = d.create_child(1, p, kind, [20, 20, 184, 54]).unwrap();
            let (x, y, _, _) = geometry(&d, m);
            to_at(&mut d, (x + 50, y + TITLE + 54 + BORDER - 1));
            d.pointer(0, 0, 1);
            d.pointer(0, 8, 1);
            assert_eq!(geometry(&d, m), (x, y, 184, 62));
            let extra = 480 - PANEL - (y + TITLE + 62 + BORDER) + 8;
            d.pointer(0, extra, 1);
            let shift = if kind == WS_MENU { 8 } else { 0 };
            assert_eq!(geometry(&d, m), (x, y - shift, 184, 62 + extra as usize));
            d.pointer(0, -extra, 1);
            d.pointer(0, 0, 0);
            assert_eq!(geometry(&d, m), (x, y, 184, 62));
        }
    }

    #[test]
    fn menu_resize_reclamps_without_changing_anchor() {
        let (mut d, p) = one_window();
        let x = 640 - 184 - 2 * BORDER;
        let y = 480 - PANEL - TITLE - 54 - BORDER;
        let rect = [(x - 100 - BORDER) as i32, (y - 100 - TITLE) as i32, 184, 54];
        for kind in [WS_CHILD, WS_MODAL, WS_MENU] {
            let m = d.create_child(1, p, kind, rect).unwrap();
            assert_eq!(geometry(&d, m), (x, y, 184, 54));
            d.damage = None;
            assert!(d.resize(m, 192, 62));
            let shift = if kind == WS_MENU { 8 } else { 0 };
            assert_eq!(geometry(&d, m), (x - shift, y - shift, 192, 62));
            let (left, top, right, bottom) = d.damage.take().unwrap();
            assert!(left <= x - shift && top <= y - shift && right >= 640 && bottom >= 480 - PANEL);
            assert!(d.set_size(m, 184, 54));
            assert_eq!(geometry(&d, m), (x, y, 184, 54));
            let (left, top, _, _) = d.damage.take().unwrap();
            assert!(left <= x - shift && top <= y - shift);
            d.close(m);
        }
    }

    #[test]
    fn menu_press_survives_queued_motion_and_release() {
        use crate::ui::{Menu, MenuKind, Rect};
        let (mut d, p) = one_window();
        let mut menu = Menu::new(
            Rect::new(0, 0, 184, 32),
            MenuKind::Context,
            vec![
                b"Open".to_vec(),
                b"Copy path".to_vec(),
                b"Properties".to_vec(),
            ],
        );
        menu.open_key(32).unwrap();
        let m = d.create_child(1, p, WS_MENU, [0, 32, 184, 54]).unwrap();
        let (x, y, _, _) = geometry(&d, m);
        to_at(&mut d, (x + BORDER + 30, y + TITLE + 9));
        events(&mut d, m);
        d.pointer(0, 0, 1);
        d.pointer(0, 18, 1);
        d.pointer(0, 18, 1);
        d.pointer(0, 0, 0);
        let pointer = |y, buttons| Event::Pointer { x: 30, y, buttons };
        let queued = events(&mut d, m);
        assert_eq!(queued, [pointer(9, 1), pointer(45, 1), pointer(45, 0)]);
        let Event::Pointer { x, y, .. } = queued[0] else {
            unreachable!()
        };
        assert_eq!(menu.click(x.into(), y.into()), Some(0));
        assert!(d.grab.is_none());
    }

    #[test]
    fn menu_rows_stay_above_panel_and_follow_parent_back() {
        let (mut d, p) = one_window();
        let rect = [50, 60, 184, 54];
        d.move_to(p, 616, 420);
        for kind in [WS_CHILD, WS_MODAL] {
            let child = d.create_child(1, p, kind, rect).unwrap();
            assert_eq!(geometry(&d, child), (616, 480 - PANEL - TITLE, 184, 54));
            d.close(child);
        }
        let m = d.create_child(1, p, WS_MENU, rect).unwrap();
        let x = 640 - 184 - 2 * BORDER;
        let y = 480 - PANEL - TITLE - 54 - BORDER;
        assert_eq!(geometry(&d, m), (x, y, 184, 54));
        assert_eq!(d.focus(), Some(m));
        to_at(&mut d, (x + BORDER + 30, y + TITLE + 48));
        d.pointer(0, 0, 1);
        assert!(matches!(
            events(&mut d, m).last(),
            Some(Event::Pointer {
                x: 30,
                y: 48,
                buttons: 1
            })
        ));
        d.pointer(0, 0, 0);
        d.move_to(p, 100, 100);
        assert_eq!(geometry(&d, m), (150 + BORDER, 160 + TITLE, 184, 54));
        d.move_to(m, -200, -200);
        assert_eq!(geometry(&d, m), (0, 0, 184, 54));
        d.close(m);
        let m = d
            .create_child(1, p, WS_MENU, [0, 0, 640, (480 - PANEL) as i32])
            .unwrap();
        assert_eq!(
            geometry(&d, m),
            (-BORDER, -TITLE, 640, (480 - PANEL) as usize)
        );
    }

    #[test]
    fn child_offset_survives_clamping() {
        let (mut d, p) = one_window();
        let c = d.create_child(1, p, WS_CHILD, [50, 60, 80, 40]).unwrap();
        let start = geometry(&d, c);
        d.move_to(p, 616, 400);
        assert_eq!(geometry(&d, c), (616, 480 - PANEL - TITLE, 80, 40));
        to_at(&mut d, (630, 440));
        d.pointer(0, 0, 1);
        assert!(matches!(d.grab, Some(Grab::Move { slot, .. }) if slot == c));
        d.pointer(0, 0, 0);
        d.move_to(p, 100, 100);
        assert_eq!(geometry(&d, c), start);
        d.move_to(p, 616, 400);
        to_at(&mut d, (623, 440));
        d.pointer(0, 0, 1);
        d.pointer(0, -40, 1);
        d.pointer(0, 0, 0);
        d.move_to(p, 100, 100);
        assert_eq!(geometry(&d, c), (start.0, 88, 80, 40));
        to_at(&mut d, (start.0 + 14, 100));
        d.pointer(0, 0, 1);
        d.pointer(60 - start.0, -18, 1);
        d.pointer(0, 0, 0);
        d.move_to(p, 0, 0);
        d.move_to(p, 100, 100);
        assert_eq!(geometry(&d, c), (60, 70, 80, 40));
    }

    #[test]
    fn child_grab_preserves_keyboard_parent_move() {
        for dy in [0, 12] {
            let (mut d, p) = one_window();
            let c = d.create_child(1, p, WS_CHILD, [50, 60, 80, 40]).unwrap();
            let (x, y, w, h) = geometry(&d, c);
            to_at(&mut d, (x + 14, y + 12));
            d.pointer(0, 0, 1);
            d.create(2, 100, 50).unwrap();
            switch(&mut d, ALT);
            assert_eq!(d.focus(), Some(p));
            assert!(matches!(d.grab, Some(Grab::Move { slot, .. }) if slot == c));
            d.key(K_RIGHT, ALT);
            assert_eq!(geometry(&d, c), (x + STEP, y, w, h));
            d.pointer(0, dy, 0);
            assert_eq!(geometry(&d, c), (x + STEP, y + dy, w, h));
            d.key(K_LEFT, ALT);
            assert_eq!(geometry(&d, c), (x, y + dy, w, h));
        }
    }

    #[test]
    fn background_child_keeps_focus_and_order() {
        let (mut d, p) = one_window();
        let a = d.create(2, 60, 40).unwrap();
        let b = d.create(3, 80, 60).unwrap();
        events(&mut d, p);
        events(&mut d, b);
        let c = d.create_child(1, p, WS_CHILD, [10, 10, 60, 30]).unwrap();
        assert_eq!(d.z, [p, c, a, b]);
        assert_eq!(d.mru().collect::<Vec<_>>(), [b, a, p]);
        assert_eq!(d.focus(), Some(b));
        d.key(65, 0);
        assert_eq!(events(&mut d, b), [Event::Key { code: 65, mods: 0 }]);
        assert!(!d.pending(p) && !d.pending(c));
        d.close(c);
        let dialog = d.create_child(1, p, WS_MODAL, [10, 10, 60, 30]).unwrap();
        assert_eq!(d.z, [a, b, p, dialog]);
        assert_eq!(d.focus(), Some(dialog));
    }

    #[test]
    fn outside_chord_dismisses_grabbed_menu() {
        let (mut d, p) = one_window();
        let menu = d.create_child(1, p, WS_MENU, [60, 10, 120, 60]).unwrap();
        to_at(&mut d, (175, 165));
        d.pointer(0, 0, 1);
        assert!(d.grab == Some(Grab::Content(menu)));
        to_at(&mut d, (110, 130));
        d.pointer(0, 0, 3);
        assert!(d.window(menu).is_none() && d.grab.is_none());
        assert_eq!(d.focus(), Some(p));
        d.pointer(0, 0, 2);
        d.pointer(0, 0, 0);
        assert_eq!(events(&mut d, p), [Event::Focus(false), Event::Focus(true)]);
        d.pointer(0, 0, 1);
        assert!(d.grab == Some(Grab::Content(p)));
    }

    #[test]
    fn outside_chord_keeps_other_tasks_grab() {
        let (mut d, a) = one_window();
        let b = d.create(2, 100, 50).unwrap();
        to_at(&mut d, (120, 140));
        d.pointer(0, 0, 1);
        assert!(d.grab == Some(Grab::Content(a)));
        let menu = d.create_child(2, b, WS_MENU, [0, 0, 80, 40]).unwrap();
        events(&mut d, a);
        d.pointer(0, 0, 3);
        assert!(d.window(menu).is_none());
        assert!(d.grab == Some(Grab::Content(a)));
        d.pointer(0, 0, 2);
        d.pointer(0, 0, 0);
        assert!(matches!(
            events(&mut d, a).as_slice(),
            [Event::Pointer { buttons: 0, .. }]
        ));
        assert!(d.grab.is_none());
        d.pointer(0, 0, 2);
        assert!(d.grab == Some(Grab::Content(a)));
        assert!(matches!(
            events(&mut d, a).last(),
            Some(Event::Pointer { buttons: 2, .. })
        ));
    }

    #[test]
    fn stale_child_id_misses_reused_slot() {
        let (mut d, p) = one_window();
        let r = [0, 0, 8, 8];
        let old = d.create_child(1, p, WS_MENU, r).unwrap();
        let old_id = d.window(old).unwrap().id;
        assert_eq!(d.slot(old_id), Some(old));
        d.close(old);
        let new = d.create_child(1, p, WS_CHILD, r).unwrap();
        assert_eq!(new, old);
        assert_eq!(d.slot(old_id), None);
        assert_eq!(d.slot(d.window(new).unwrap().id), Some(new));
    }

    #[test]
    fn transient_group() {
        let (mut d, p) = one_window();
        let r = [-10, 8, 72, 40];
        for (owner, parent, kind, rect) in [
            (2, p, WS_MODAL, r),
            (1, 99, WS_CHILD, r),
            (1, p, 0, r),
            (1, p, WS_CHILD, [0, 0, -1, 1]),
            (1, p, WS_CHILD, [0, 0, 1, 2049]),
        ] {
            assert_eq!(d.create_child(owner, parent, kind, rect), Err(E_INVAL));
        }
        assert_eq!(d.pixels, 5000);
        assert!(!d.pending(p));
        let c = d.create_child(1, p, WS_CHILD, r).unwrap();
        assert_eq!(geometry(&d, c), (93, 132, 72, 40));
        assert_eq!(d.focus(), Some(p));
        assert_eq!(d.tasks(), [(p, 1)]);
        for slot in [p, c] {
            assert_eq!(d.create_child(1, slot, WS_MODAL, r), Err(E_INVAL));
        }
        d.move_to(p, 120, 90);
        assert_eq!(geometry(&d, c), (113, 122, 72, 40));
        let other = d.create(2, 50, 50).unwrap();
        d.set_focus(Some(p));
        assert_eq!(d.z, [other, p, c]);
        d.minimise(c);
        assert_eq!(d.focus(), Some(other));
        assert!(!d.shown(p) && !d.shown(c));
        d.set_focus(Some(p));
        assert!(d.shown(p) && d.shown(c));
        d.close(p);
        assert_eq!(d.focus(), Some(other));
        assert_eq!(d.pixels, 2500);
        assert_eq!(d.z, [other]);
        assert!(d.slot(2).is_none());
    }

    #[test]
    fn child_bounds_and_id_exhaustion() {
        let (mut d, p) = one_window();
        let rect = [i32::MAX, i32::MIN, 16, 8];
        d.minimise(p);
        assert_eq!(d.create_child(1, p, WS_CHILD, rect), Err(E_INVAL));
        d.set_focus(Some(p));
        let c = d.create_child(1, p, WS_CHILD, rect).unwrap();
        assert_eq!(geometry(&d, c), (616, 0, 16, 8));
        d.close(c);
        d.next_id = u32::MAX;
        assert_eq!(d.create_child(1, p, WS_MENU, rect), Err(E_LIMIT));
        assert_eq!(d.pixels, 5000);
        assert_eq!(d.focus(), Some(p));
    }

    #[test]
    fn modal_and_menu_input() {
        let (mut d, p) = one_window();
        to_at(&mut d, (110, 130));
        d.pointer(0, 0, 1);
        let r = [60, 10, 120, 60];
        let c = d.create_child(1, p, WS_MODAL, r).unwrap();
        d.pointer(0, 0, 0);
        assert!(matches!(
            events(&mut d, p).as_slice(),
            [.., Event::Pointer { buttons: 0, .. }, Event::Focus(false)]
        ));
        d.set_focus(Some(p));
        to_at(&mut d, (101, 135));
        assert!(d.hit().is_none());
        assert_eq!(d.cursor(), Cursor::Arrow);
        to_at(&mut d, (110, 130));
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
        d.wheel(1);
        d.key(65, 0);
        assert_eq!(
            events(&mut d, c),
            [Event::Focus(true), Event::Key { code: 65, mods: 0 }]
        );
        assert!(!d.pending(p));
        d.close(c);
        assert_eq!(events(&mut d, p), [Event::Focus(true)]);
        let menu = d.create_child(1, p, WS_MENU, r).unwrap();
        d.pointer(0, 0, 2);
        assert!(d.window(menu).is_none());
        assert_eq!(d.focus(), Some(p));
        d.pointer(0, 0, 3);
        d.pointer(0, 0, 0);
        assert_eq!(events(&mut d, p), [Event::Focus(false), Event::Focus(true)]);
        let c = d.create_child(1, p, WS_MODAL, r).unwrap();
        to_at(&mut d, (175, 165));
        d.pointer(0, 0, 1);
        assert!(d.grab == Some(Grab::Content(c)));
        d.close(p);
        assert!(d.grab.is_none());
        assert_eq!(d.focus(), None);
        assert_eq!(d.pixels, 0);
    }

    /// GUI8: each border and corner resizes, with the opposite edges kept, and shows its shape.
    #[test]
    fn resize_from_every_edge_and_corner() {
        use Cursor::*;
        let cases = [
            ((101, 140), (-10, 0), (90, 100, 110, 50), Ew), // left
            ((205, 140), (10, 0), (100, 100, 110, 50), Ew), // right
            ((150, 101), (0, -10), (100, 90, 100, 60), Ns), // top
            ((150, 176), (0, 10), (100, 100, 100, 60), Ns), // bottom
            ((100, 100), (-10, -10), (90, 90, 110, 60), Nwse), // top left
            ((205, 176), (10, 10), (100, 100, 110, 60), Nwse), // bottom right
            ((205, 100), (10, -10), (100, 90, 110, 60), Nesw), // top right
            ((100, 176), (-10, 10), (90, 100, 110, 60), Nesw), // bottom left
            ((101, 110), (-10, -10), (90, 90, 110, 60), Nwse), // the left border near the top
            ((200, 101), (10, -10), (100, 90, 110, 60), Nesw), // the top edge near the right
            ((101, 175), (-10, 10), (90, 100, 110, 60), Nesw), // the left border near the bottom
            ((120, 110), (5, 5), (105, 105, 100, 50), Arrow), // the title bar still moves
        ];
        for (at, by, want, shape) in cases {
            let (mut d, a) = one_window();
            to_at(&mut d, at);
            assert_eq!(d.cursor(), shape, "{at:?}");
            d.pointer(0, 0, 1);
            d.pointer(by.0, by.1, 1);
            assert_eq!(d.cursor(), shape, "{at:?} held");
            d.pointer(0, 0, 0);
            assert_eq!(geometry(&d, a), want, "{at:?}");
            let resized = (want.2, want.3) != (100, 50);
            let got = events(&mut d, a);
            assert_eq!(got.len(), usize::from(resized), "{at:?}");
        }
        // The top edge stops at the screen's top; a shrink from the left stops at the minimum
        // with the right edge kept.
        let (mut d, a) = one_window();
        put(&mut d, a, 100, 5);
        to_at(&mut d, (150, 6));
        d.pointer(0, 0, 1);
        d.pointer(0, -50, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, a), (100, 0, 100, 55));
        to_at(&mut d, (101, 40));
        d.pointer(0, 0, 1);
        d.pointer(200, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, a), (184, 0, MIN_W, 55));
        // The documented shortcut: a shrink from the left near the screen's right edge is held
        // by `move_to`, so the right edge moves in (from 706 to 692).
        let (mut d, a) = one_window();
        put(&mut d, a, 600, 100);
        to_at(&mut d, (601, 140));
        d.pointer(0, 0, 1);
        d.pointer(30, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, a), (640 - 24, 100, 70, 50));
        // On a frame under two corner zones wide the zones overlap, and the left one wins.
        let mut d = desk();
        let s = d.create(1, MIN_W, MIN_H).unwrap();
        put(&mut d, s, 100, 100);
        to_at(&mut d, (100 + 15, 100));
        assert_eq!(d.cursor(), Cursor::Nwse);
        // The buttons are not edges: the close button still asks to close.
        let (mut d, a) = one_window();
        let (bx, by, _, _) = d.window(a).unwrap().close_box().unwrap();
        to_at(&mut d, (bx + 2, by + 2));
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(events(&mut d, a), [Event::Close]);
    }

    /// GUI8: an application's minimum size bounds the pointer's and the keyboard's resizes.
    #[test]
    fn minimum_size() {
        let (mut d, a) = one_window();
        for (s, w, h) in [
            (a, 0, 5),
            (a, 5, MAX_SIDE as u64 + 1),
            (a, u64::MAX, 5),
            (99, 10, 10),
            (3, 10, 10),
        ] {
            assert_eq!(d.set_min(s, w, h), Err(E_INVAL));
        }
        assert_eq!(d.window(a).unwrap().min, (MIN_W, MIN_H));
        d.set_min(a, 60, 40).unwrap();
        to_at(&mut d, (205, 176));
        d.pointer(0, 0, 1);
        d.pointer(-100, -100, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, a), (100, 100, 60, 40));
        d.key(K_LEFT, ALT | SHIFT);
        assert_eq!(geometry(&d, a), (100, 100, 60, 40));
        // From the top left, the bottom right corner stays.
        d.key(K_RIGHT, ALT | SHIFT);
        to_at(&mut d, (100, 100));
        d.pointer(0, 0, 1);
        d.pointer(50, 50, 1);
        d.pointer(0, 0, 0);
        assert_eq!(geometry(&d, a), (108, 100, 60, 40));
        // A window below its minimum is not grown by a shrink, and may grow.
        d.set_min(a, 1, 1).unwrap();
        d.key(K_LEFT, ALT | SHIFT);
        d.set_min(a, 200, 200).unwrap();
        d.key(K_UP, ALT | SHIFT);
        assert_eq!(geometry(&d, a), (108, 100, 52, 40));
        d.key(K_DOWN, ALT | SHIFT);
        assert_eq!(geometry(&d, a).3, 48);
    }

    /// GUI8: the text bar over a text area, the busy mark over a window that leaves an event
    /// unread, and the arrow elsewhere.
    #[test]
    fn cursor_shapes() {
        let (mut d, a) = one_window();
        let b = d.create(2, 40, 20).unwrap();
        put(&mut d, b, 300, 300);
        events(&mut d, b);
        switch(&mut d, ALT); // a has the focus again
        events(&mut d, a);
        events(&mut d, b);
        let (cx, cy) = (100 + BORDER, 100 + TITLE); // a's content
        to_at(&mut d, (10, 10));
        assert_eq!(d.cursor(), Cursor::Arrow);
        to_at(&mut d, (cx + 15, cy + 15));
        assert_eq!(d.cursor(), Cursor::Arrow);
        for bad in [[MAX_SIDE as u64 + 1, 0, 1, 1], [0, 0, 1, u64::MAX]] {
            assert_eq!(d.set_text_area(a, bad), Err(E_INVAL));
        }
        assert_eq!(d.set_text_area(99, [0, 0, 1, 1]), Err(E_INVAL));
        d.set_text_area(a, [10, 10, 20, 10]).unwrap();
        assert_eq!(d.cursor(), Cursor::Text);
        to_at(&mut d, (cx + 5, cy + 15));
        assert_eq!(d.cursor(), Cursor::Arrow);
        // A press in the content that leaves the text area: the arrow; back over it, the bar.
        d.pointer(0, 0, 1);
        d.pointer(10, 0, 1);
        assert_eq!(d.cursor(), Cursor::Text);
        d.pointer(-200, 0, 1);
        assert_eq!(d.cursor(), Cursor::Arrow);
        d.pointer(0, 0, 0);
        events(&mut d, a);
        // The panel and an empty text area: the arrow.
        to_at(&mut d, (cx + 15, 480 - 2));
        assert_eq!(d.cursor(), Cursor::Arrow);
        d.set_text_area(a, [0, 0, 0, 0]).unwrap();
        to_at(&mut d, (cx + 15, cy + 15));
        assert_eq!(d.cursor(), Cursor::Arrow);
        events(&mut d, a);
        // Busy: an event that has waited `BUSY_MS` unread; reading it ends the mark. Hover
        // events queue too, so b's application, which reads nothing, is busy under the pointer.
        d.set_time(5000);
        d.key(u32::from(b'k'), 0);
        d.set_time(5000 + BUSY_MS - 1);
        assert_eq!(d.cursor(), Cursor::Arrow);
        d.set_time(5000 + BUSY_MS);
        assert_eq!(d.cursor(), Cursor::Busy);
        to_at(&mut d, (101, 140)); // an edge of a busy window still resizes
        assert_eq!(d.cursor(), Cursor::Ew);
        to_at(&mut d, (cx + 15, cy + 15));
        events(&mut d, a);
        assert_eq!(d.cursor(), Cursor::Arrow);
        to_at(&mut d, (310, 335));
        d.set_time(9000);
        assert_eq!(d.cursor(), Cursor::Busy);
        // A move shows the arrow, also over a busy window.
        to_at(&mut d, (310, 310));
        d.pointer(0, 0, 1);
        assert_eq!(d.cursor(), Cursor::Arrow);
        d.pointer(0, 0, 0);
    }

    /// GUI8: each shape drawn, and composition by damage equal to a full one at scales 1 and 2.
    #[test]
    fn cursor_composition() {
        for (w, h, scale) in [(640, 480, 1), (1280, 960, 2)] {
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut d = Desk::new(w, h, scale);
            d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
            let a = d.create(1, 100, 50).unwrap();
            put(&mut d, a, 100, 100);
            d.set_text_area(a, [0, 0, 100, 50]).unwrap();
            d.compose(&mut s);
            let k = scale;
            // A point of each shape left of its hot spot: black for all but the arrow, which
            // is drawn right of the pointer.
            for (at, shape, off) in [
                ((10, 10), Cursor::Arrow, (1, 1)),
                ((101, 140), Cursor::Ew, (-6, 0)),
                ((150, 101), Cursor::Ns, (0, 6)),
                ((100, 100), Cursor::Nwse, (-5, -5)),
                ((205, 100), Cursor::Nesw, (5, -5)),
                ((150, 150), Cursor::Text, (-3, -7)),
            ] {
                to_at(&mut d, at);
                assert_eq!(d.cursor(), shape);
                d.compose(&mut s).unwrap();
                let (x, y) = ((at.0 + off.0) as usize * k, (at.1 + off.1) as usize * k);
                assert_eq!(s.get(x, y), 0, "{shape:?} at scale {scale}");
                assert_eq!(
                    s.get(at.0 as usize * k + k - 1, at.1 as usize * k),
                    if shape == Cursor::Arrow { 0 } else { 0xFF_FFFF },
                    "{shape:?}"
                );
            }
            // The busy mark comes with time alone, with no motion.
            d.set_time(100);
            d.key(u32::from(b'k'), 0);
            d.compose(&mut s);
            d.set_time(100 + BUSY_MS);
            assert_eq!(d.cursor(), Cursor::Busy);
            d.compose(&mut s).unwrap();
            assert_eq!(s.get(145 * k, 144 * k), 0, "the hourglass's top");
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {scale}");
        }
    }

    /// GUI23: every global key has a name and a label that fit the key list's columns.
    #[test]
    fn key_names() {
        assert_eq!(key_name(ALT | SHIFT, 9), b"Alt+Shift+Tab");
        assert_eq!(key_name(SUPER, 0x6B), b"Super+K");
        assert_eq!(key_name(CTRL, K_RIGHT), b"Ctrl+Right");
        assert_eq!(key_name(0, 0x7F), b"?");
        for &(mods, code, act) in GLOBAL_KEYS {
            let name = key_name(mods, code);
            assert!(!name.ends_with(b"?") && name.len() <= KEY_COLS, "{name:?}");
            assert!(act.label().len() <= LABEL_COLS, "{act:?}");
        }
        // Each row says something different, so no two keys read alike unless they act alike.
        for (i, g) in GLOBAL_KEYS.iter().enumerate() {
            for h in &GLOBAL_KEYS[..i] {
                assert!(
                    g.2.label() != h.2.label() || g.2 == h.2,
                    "{:?} {:?}",
                    g.2,
                    h.2
                );
            }
        }
    }

    #[test]
    fn product_launcher_reserves_agent_after_hiding_tasks() {
        let mut d = desk();
        let mut apps = vec![TASKS.to_vec()];
        let slot = APPS_MAX - 2;
        apps.extend((0..slot).map(|i| vec![b'A' + i as u8]));
        apps.push(b"Settings".to_vec());
        assert!(!d.set_apps(apps.clone(), true));
        assert_eq!(d.apps().len(), APPS_MAX);
        assert_eq!(&d.apps()[slot..], names(&[b"Settings", AGENT_PANEL]));
        d.launch(slot);
        assert_eq!(d.take_launch().as_deref(), Some(&b"Settings"[..]));
        apps.insert(1, AGENT_PANEL.to_vec());
        assert!(!d.set_apps(apps, true));
        assert_eq!(d.apps()[0], AGENT_PANEL);
        assert_eq!(d.apps()[slot + 1], b"Settings");
    }

    /// GUI27: Ctrl+Shift+Esc queues the task manager even when the launcher does not list it,
    /// closes the launcher and reaches no window; other modifiers on Esc stay the window's.
    #[test]
    fn task_manager_key() {
        let (mut d, a, b) = shell_desk();
        assert_eq!(key_name(CTRL | SHIFT, 0x1B), b"Ctrl+Shift+Esc");
        // The launcher never lists it, so all other rows still fit.
        let mut many: Vec<Vec<u8>> = (0..APPS_MAX).map(|i| alloc::vec![b'a' + i as u8]).collect();
        many.insert(0, TASKS.to_vec());
        assert!(!d.set_apps(many, false));
        assert!(d.apps().len() == APPS_MAX && !d.apps().iter().any(|a| a == TASKS));
        d.key(0x1B, CTRL | SHIFT);
        assert_eq!(d.take_launch(), Some(TASKS.to_vec()));
        d.set_apps(names(&[b"Gone", b"Notes", b"Pad"]), false);
        d.key(u32::from(b' '), ALT);
        d.key(0x1B, CTRL | SHIFT);
        assert_eq!((d.chrome(), d.take_launch()), (None, Some(TASKS.to_vec())));
        d.key(0x1B, CTRL);
        d.key(0x1B, SHIFT | ALT);
        assert_eq!(d.take_launch(), None);
        assert!(events(&mut d, a).is_empty());
        let keys: Vec<_> = events(&mut d, b)
            .into_iter()
            .filter(|e| matches!(e, Event::Key { .. }))
            .collect();
        assert_eq!(
            keys,
            [
                Event::Key {
                    code: 0x1B,
                    mods: CTRL
                },
                Event::Key {
                    code: 0x1B,
                    mods: SHIFT | ALT
                }
            ]
        );
        for _ in 0..=LAUNCH_MAX {
            d.key(0x1B, CTRL | SHIFT);
        }
        assert_eq!(core::iter::from_fn(|| d.take_launch()).count(), LAUNCH_MAX);
        assert_eq!(d.notice(), b"launches are waiting");
    }

    /// GUI23: Super+K shows the key list, which takes the keys and closes like the agent area.
    #[test]
    fn key_list_opens_and_closes() {
        let (mut d, _a, b) = shell_desk();
        d.key(0x6B, SUPER);
        assert_eq!((d.chrome(), d.focus()), (Some(Chrome::Keys), None));
        d.key(u32::from(b'x'), 0);
        d.key(K_DOWN, 0);
        assert_eq!(d.chrome(), Some(Chrome::Keys));
        d.key(0x1B, 0);
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        assert_eq!(
            events(&mut d, b),
            [Event::Focus(false), Event::Focus(true)],
            "a key reached the window"
        );
        d.key(0x6B, SUPER);
        d.key(0x6B, SUPER);
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        events(&mut d, b);
        // Super+Shift+K is no global key.
        d.key(0x4B, SUPER | SHIFT);
        assert_eq!(d.chrome(), None);
        assert_eq!(
            events(&mut d, b),
            [Event::Key {
                code: 0x4B,
                mods: SUPER | SHIFT
            }]
        );
        // Another global key goes from the list to its own shell element.
        d.key(0x6B, SUPER);
        d.key(u32::from(b' '), SUPER);
        assert_eq!(d.chrome(), Some(Chrome::Launcher));
        d.key(0x6B, SUPER);
        assert_eq!(d.chrome(), Some(Chrome::Keys));
        // A press inside keeps it, a press outside closes it.
        let (x, y, w, h) = d.popup().unwrap();
        to_at(&mut d, (x + w / 2, y + h / 2));
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.chrome(), Some(Chrome::Keys));
        to_at(&mut d, (x - 2, y));
        d.pointer(0, 0, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.chrome(), None);
    }

    /// GUI23: the list holds every row on the smallest screens of the tests, at scales 1 and
    /// 2, and is drawn with text, by damage as a full composition draws it.
    #[test]
    fn key_list_drawn() {
        for (w, h, scale) in [(640, 480, 1), (1280, 960, 2), (1920, 1080, 2)] {
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut d = Desk::new(w, h, scale);
            d.set_look(Look::new(look::tests::SANS, look::tests::MONO));
            d.compose(&mut s);
            d.key(0x6B, SUPER);
            d.compose(&mut s).unwrap();
            let (x, y, bw, bh) = d.popup().unwrap();
            assert!(x >= 0 && y >= 0 && x + bw <= d.w && y + bh <= d.h - PANEL);
            let k = scale;
            let at = |s: &Surface, lx: i64, ly: i64| s.get(lx as usize * k, ly as usize * k);
            assert_eq!(at(&s, x + bw - 12, y + 4), ui::BG, "scale {scale}");
            let mut colours = alloc::collections::BTreeSet::new();
            for ly in y + HEADER..y + bh - 6 {
                for lx in x + 12..x + bw - 12 {
                    colours.insert(at(&s, lx, ly));
                }
            }
            assert!(colours.len() >= 8, "{} colours", colours.len());
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {scale}");
            // Closing it repaints the desk beneath.
            d.key(0x1B, 0);
            d.compose(&mut s).unwrap();
            assert_ne!(at(&s, x + bw - 12, y + 4), ui::BG);
        }
    }

    fn row(name: &[u8]) -> usize {
        Bindings::row(name).unwrap()
    }

    /// GUI55: a key goes to one row only; a remap keeps Super or Alt; a refusal changes nothing.
    #[test]
    fn gui55_bindings_refuse_conflicts() {
        let mut b = Bindings::default();
        let j = (SUPER, u32::from(b'j'));
        assert_eq!(b.set(row(b"keys"), Some(j)), Ok(true));
        assert_eq!(b.set(row(b"keys"), Some(j)), Ok(false));
        let before = b.clone();
        // Another desk row's key, an application's key, a key without a short name, a fixed row.
        assert_eq!(b.set(row(b"close"), Some(j)), Err(E_EXIST));
        assert_eq!(b.set(row(b"close"), Some((SUPER, K_UP))), Err(E_EXIST));
        assert_eq!(
            b.set(row(b"close"), Some((CTRL, u32::from(b'c')))),
            Err(E_INVAL)
        );
        assert_eq!(
            b.set(row(b"close"), Some((0, u32::from(b'q')))),
            Err(E_INVAL)
        );
        assert_eq!(b.set(row(b"close"), Some((SHIFT, K_PRINT))), Err(E_INVAL));
        assert_eq!(b.set(row(b"close"), Some((SUPER, 0x200))), Err(E_INVAL));
        let long = (SUPER | CTRL | ALT | SHIFT, K_PRINT);
        assert_eq!(b.set(row(b"close"), Some(long)), Err(E_INVAL));
        assert_eq!(b.set(row(b"next"), Some((SUPER, 9))), Err(E_INVAL));
        // The switcher's keys stay its own, and its rows stay fixed.
        assert_eq!(b.set(row(b"close"), Some((ALT, 9))), Err(E_EXIST));
        assert_eq!(b.set(row(b"close"), Some((ALT | SHIFT, 9))), Err(E_EXIST));
        let q = (ALT | SHIFT, u32::from(b'Q'));
        assert_eq!(b.set(row(b"previous"), Some(q)), Err(E_INVAL));
        assert_eq!(b.set(row(b"next"), None), Ok(false));
        assert!(Bindings::fixed(row(b"next")) && Bindings::fixed(row(b"previous")));
        // Only its own default may lack Super or Alt.
        assert_eq!(b.set(row(b"tasks"), Some((0, K_PRINT))), Err(E_INVAL));
        assert_eq!(
            b.set(row(b"screen"), Some((CTRL | SHIFT, 0x1B))),
            Err(E_INVAL)
        );
        assert_eq!(b.set(KEY_ROWS, None), Err(E_INVAL));
        assert_eq!(b, before);
        // The freed Super+K can go to Close; then Keys cannot return to its default.
        assert_eq!(b.set(row(b"close"), Some((SUPER, 0x6B))), Ok(true));
        assert_eq!(b.set(row(b"keys"), None), Err(E_EXIST));
        assert_eq!(b.set(row(b"close"), None), Ok(true));
        assert_eq!(b.set(row(b"keys"), None), Ok(true));
        assert_eq!(b, Bindings::default());
        // Alt alone is enough, and Print moves back to its own default.
        assert_eq!(
            b.set(row(b"screen"), Some((ALT, u32::from(b's')))),
            Ok(true)
        );
        assert_eq!(b.set(row(b"screen"), Some((0, K_PRINT))), Ok(true));
        // Defaults keep Super or Alt except Print Screen and Ctrl+Shift+Esc.
        for r in 0..KEY_ROWS {
            let (mods, code) = Bindings::default().key(r);
            assert!(mods & (SUPER | ALT) != 0 || code == K_PRINT || code == 0x1B);
            assert!(KEY_NAMES[r].len() <= 10, "{:?}", KEY_NAMES[r]);
        }
    }

    /// GUI55: lines of the file. Bad lines keep their row's default; shared keys go back.
    #[test]
    fn gui55_bindings_load() {
        let mut swapped = Bindings::default();
        // A swap passes through a free key, and loads although each line alone conflicts.
        swapped
            .set(row(b"close"), Some((SUPER, u32::from(b'q'))))
            .unwrap();
        swapped.set(row(b"keys"), Some((SUPER, 0x77))).unwrap();
        swapped.set(row(b"close"), Some((SUPER, 0x6B))).unwrap();
        let text = swapped.encode();
        assert_eq!(text, b"key.close=Super+K\nkey.keys=Super+W\n");
        assert_eq!(Bindings::load(&text), swapped);
        for n in 0..text.len() {
            // A cut line keeps its default, so close's override goes back: no shared key.
            let cut = Bindings::load(&text[..n]);
            assert_eq!(cut, Bindings::default(), "cut at {n}");
            let keys: Vec<_> = (0..KEY_ROWS).map(|r| cut.key(r)).collect();
            for (i, k) in keys.iter().enumerate() {
                assert!(!keys[..i].contains(k), "cut at {n}");
            }
        }
        let j = (SUPER, u32::from(b'j'));
        let mut want = Bindings::default();
        want.set(row(b"keys"), Some(j)).unwrap();
        for bad in [
            &b"key.keys=Super+J\nkey.keys=Super+L\n"[..], // a row twice: the first
            b"key.keys=Super+J\nkey.snap_left=Super+L\n", // out of row order
            b"key.keys=Super+J\nkey.nope=Super+L\nkey.next=Super+N\nkey.close=Ctrl+C\n",
            b"key.keys=Super+J\nkey.close=super+x\nkey.close\nkey.screen=\n\nrubbish",
            b"key.keys=Super+J\nkey.close=Super+J\n", // close's override goes back
            // A stale key that a later row's default now holds (Files' Super+E) goes back.
            b"key.close=Super+E\nkey.keys=Super+J\n",
            // NUL, control and non-ASCII bytes name no key and no row.
            b"key.keys=Super+J\nkey.screen=Alt+\0\nkey.window=Alt+\x01\nkey.tasks=Alt+\xC3\xA9\n",
            b"key.keys=Super+J\nkey.agent\0=Super+T\nkey.ag\xC3\xA9nt=Super+T\n",
        ] {
            assert_eq!(Bindings::load(bad), want, "{:?}", core::str::from_utf8(bad));
        }
    }

    /// GUI55: the desk acts on the keys as set. A key no row has, or an application's key,
    /// reaches the focused window; a change takes effect at the next press, Super held or not.
    #[test]
    fn gui55_desk_routes_bound_keys() {
        let (mut d, _a, b) = shell_desk();
        let mut keys = Bindings::default();
        keys.set(row(b"keys"), Some((SUPER, u32::from(b'j'))))
            .unwrap();
        d.set_keys(&keys);
        d.key(0x6B, SUPER);
        d.key(u32::from(b'c'), CTRL);
        assert_eq!(
            events(&mut d, b),
            [
                Event::Key {
                    code: 0x6B,
                    mods: SUPER
                },
                Event::Key {
                    code: u32::from(b'c'),
                    mods: CTRL
                }
            ]
        );
        d.key(u32::from(b'j'), SUPER);
        assert_eq!(d.chrome(), Some(Chrome::Keys));
        // Super stays down while the settings return to the defaults.
        d.set_keys(&Bindings::default());
        d.key(u32::from(b'j'), SUPER);
        assert_eq!(d.chrome(), Some(Chrome::Keys));
        d.key(0x6B, SUPER);
        assert_eq!((d.chrome(), d.focus()), (None, Some(b)));
        events(&mut d, b);
        d.key(u32::from(b'j'), SUPER);
        assert_eq!(
            events(&mut d, b),
            [Event::Key {
                code: u32::from(b'j'),
                mods: SUPER
            }]
        );
        // The interaction guide's launch keys.
        for (code, app) in [(10, TERMINAL), (0x65, FILES), (0x69, SETTINGS)] {
            d.key(code, SUPER);
            assert_eq!(d.take_launch().as_deref(), Some(app));
        }
        d.key(0x61, SUPER);
        assert_eq!(d.chrome(), Some(Chrome::Agent));
        d.set_apps(names(&[b"Pad", AGENT_PANEL]), true);
        d.key(0x1B, 0);
        d.key(0x61, SUPER);
        assert_eq!(d.take_launch().as_deref(), Some(AGENT_PANEL));
        assert!(
            events(&mut d, b)
                .iter()
                .all(|e| !matches!(e, Event::Key { .. }))
        );
    }

    /// GUI55: a key list taller than the desk scrolls with Up and Down, within its rows.
    #[test]
    fn gui55_key_list_scrolls() {
        let mut d = desk();
        d.key(0x6B, SUPER);
        let shown = d.key_rows();
        assert!(shown < KEY_ROWS);
        assert_eq!(d.popup().unwrap().3, keys_box(shown).1);
        d.key(K_UP, 0);
        assert_eq!(d.keys_top, 0);
        for _ in 0..KEY_ROWS {
            d.key(K_DOWN, 0);
        }
        assert_eq!(d.keys_top, KEY_ROWS - shown);
        d.key(K_UP, 0);
        assert_eq!(d.keys_top, KEY_ROWS - shown - 1);
        d.key(0x1B, 0);
        d.key(0x6B, SUPER);
        assert_eq!(d.keys_top, 0);
        let big = Desk::new(1920, 1080, 1);
        assert_eq!(big.key_rows(), KEY_ROWS);
    }
}

/// GUI56: pins, recent projects, attention and the hover tip.
#[cfg(test)]
mod gui56_tests {
    use super::*;
    use alloc::vec;

    fn v(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }

    /// A desk with Edit, Files and Term installed, an Edit window and a Term window.
    /// A complete scan, as the kernel passes it (`listed`).
    fn listed(d: &mut Desk, apps: &[&str]) {
        let apps: Vec<Vec<u8>> = apps.iter().map(|a| v(a)).collect();
        d.set_installed(&apps, Some(apps.clone()));
        d.set_apps(apps, false);
    }

    fn pinned_desk(w: usize, h: usize, k: usize) -> (Desk, usize, usize) {
        let mut d = Desk::new(w, h, k);
        listed(&mut d, &["Edit", "Files", "Term"]);
        let e = d.create(1, 40, 20).unwrap();
        d.set_app(e, b"Edit");
        let t = d.create(2, 40, 20).unwrap();
        d.set_app(t, b"Term");
        (d, e, t)
    }

    /// Right-presses the panel entry `i` (from 1) and picks the menu row labelled `label`.
    fn menu(d: &mut Desk, i: usize, label: &[u8]) {
        let (x, y, ..) = d.element(i).parts();
        let y = d.h - PANEL + y + 2;
        d.pointer(x + 4 - d.ptr.0, y - d.ptr.1, 2);
        d.pointer(0, 0, 0);
        assert_eq!(d.chrome(), Some(Chrome::Menu), "menu on entry {i}");
        let acts = &d.menu.as_ref().unwrap().acts;
        let row = acts.iter().position(|a| a.label() == label);
        let row = row.unwrap_or_else(|| panic!("no row {label:?}"));
        for _ in 0..row {
            d.key(K_DOWN, 0);
        }
        d.key(10, 0);
    }

    fn saved(d: &mut Desk) -> Vec<(&'static [u8], Vec<u8>)> {
        core::iter::from_fn(|| d.take_store()).collect()
    }

    fn row_of(d: &Desk, act: Do) -> usize {
        let acts = &d.menu.as_ref().unwrap().acts;
        acts.iter().position(|&a| a == act).unwrap()
    }

    #[test]
    fn pin_reorder_unpin_and_launch() {
        let (mut d, e, t) = pinned_desk(640, 480, 1);
        assert_eq!(
            d.items(),
            [Item::Task(e), Item::Task(t)],
            "control: no pins"
        );
        menu(&mut d, 2, b"Pin to panel");
        assert_eq!(d.panel().pins(), [v("Term")]);
        assert_eq!(d.items(), [Item::Task(t), Item::Task(e)], "pins come first");
        assert_eq!(saved(&mut d), [(pins::PINS, v("pins=1\npin=Term\n"))]);
        assert!(saved(&mut d).is_empty(), "saved once");
        // Files is pinned from the launcher's row menu: no window, so a launch button.
        d.key(u32::from(b' '), ALT);
        assert_eq!(d.chrome(), Some(Chrome::Launcher));
        d.key(K_DOWN, 0);
        d.key(K_RIGHT, 0);
        assert_eq!(d.chrome(), Some(Chrome::Menu));
        assert_eq!(d.menu.as_ref().unwrap().app, v("Files"));
        d.key(K_DOWN, 0);
        d.key(10, 0);
        assert_eq!(d.items(), [Item::Task(t), Item::Pin(1), Item::Task(e)]);
        menu(&mut d, 2, b"Move left");
        assert_eq!(d.panel().pins(), [v("Files"), v("Term")]);
        // A stale menu: opened on Term, Term unpinned meanwhile, then Move right.
        let x = d.element(2).parts().0;
        d.item_menu(Item::Task(t), x);
        let right = row_of(&d, Do::Right);
        d.panel.unpin(b"Term");
        d.menu_do(right);
        assert_eq!(d.panel().pins(), [v("Files")], "nothing moved");
        // The pin's button launches.
        saved(&mut d);
        let (px, py, ..) = d.element(1).parts();
        d.pointer(px + 4 - d.ptr.0, d.h - PANEL + py + 2 - d.ptr.1, 1);
        d.pointer(0, 0, 0);
        assert_eq!(d.take_launch(), Some(v("Files")));
        // Unpinning a running application leaves its window an ordinary task.
        d.panel.pin(b"Edit").unwrap();
        assert_eq!(d.items(), [Item::Pin(0), Item::Task(e), Item::Task(t)]);
        assert_eq!(d.item_count(), 3, "the count layout uses");
        menu(&mut d, 2, b"Unpin");
        assert_eq!(d.items(), [Item::Pin(0), Item::Task(e), Item::Task(t)]);
        assert_eq!(d.panel().pins(), [v("Files")]);
        assert!(d.window(e).is_some());
        assert_eq!(saved(&mut d), [(pins::PINS, v("pins=1\npin=Files\n"))]);
    }

    #[test]
    fn pin_limit_and_unknown_application() {
        let (mut d, e, _) = pinned_desk(640, 480, 1);
        for i in 0..pins::PINS_MAX {
            d.panel.pin(alloc::format!("P{i}").as_bytes()).unwrap();
        }
        let x = d.element(1).parts().0;
        d.item_menu(Item::Task(e), x);
        d.menu_do(row_of(&d, Do::Pin));
        assert_eq!(d.notice(), b"the panel holds 8 pins");
        assert!(!d.panel().pins().contains(&v("Edit")));
        assert!(saved(&mut d).is_empty(), "a refused pin saves nothing");
        // A window of no installed application offers neither Pin nor Open.
        let n = d.create(3, 20, 20).unwrap();
        d.item_menu(Item::Task(n), 0);
        assert_eq!(d.menu.as_ref().unwrap().acts, [Do::Close]);
    }

    #[test]
    fn overflow_keeps_pins_reachable() {
        let mut d = Desk::new(400, 300, 1);
        let apps: Vec<Vec<u8>> = (0..pins::PINS_MAX)
            .map(|i| alloc::format!("A{i}").into_bytes())
            .collect();
        d.set_apps(apps.clone(), false);
        for a in &apps {
            d.panel.pin(a).unwrap();
        }
        let layout = d.layout();
        assert!(layout.visible < pins::PINS_MAX, "they do not all fit");
        d.activate(layout.buttons);
        assert_eq!(d.chrome(), Some(Chrome::More));
        for _ in 0..pins::PINS_MAX - 1 - layout.visible {
            d.key(K_DOWN, 0);
        }
        d.key(10, 0);
        let last = apps[pins::PINS_MAX - 1].clone();
        assert_eq!(d.take_launch(), Some(last), "the last pin");
    }

    #[test]
    fn directory_membership_survives_failed_image_reads() {
        let dirs = vec![v("Edit"), v("Files")];
        let mut apps = dirs.clone();
        crate::app::catalogue(&mut apps, |a| a != b"Edit").unwrap();
        let mut d = Desk::new(640, 480, 1);
        d.set_installed(&apps, Some(dirs.clone()));
        let mut panel = Panel::default();
        panel.pin(b"Edit").unwrap();
        panel.record(b"Edit", b"w/a.txt");
        d.set_panel(panel.clone());
        assert!(!d.is_installed(b"Edit"));
        assert_eq!(d.panel(), &panel);
        d.set_installed(&dirs, Some(dirs.clone()));
        assert!(d.is_installed(b"Edit"));
        assert_eq!(d.panel(), &panel);
        assert!(saved(&mut d).is_empty());
    }

    #[test]
    fn confirmed_removal_survives_incomplete_refresh() {
        let overflow = (0..=crate::app::APP_DIRS)
            .map(|i| alloc::format!("A{i}").into_bytes())
            .collect::<Vec<_>>();
        for dirs in [None, Some(overflow)] {
            let (mut d, ..) = pinned_desk(640, 480, 1);
            for a in [b"Edit", b"Term"] {
                d.panel.pin(a).unwrap();
            }
            d.panel.record(b"Edit", b"w/a.txt");
            d.panel.record(b"Term", b"v/b.txt");
            let original = d.panel.clone();
            d.set_installed(&[], dirs.clone());
            assert_eq!(d.panel(), &original);
            assert!(saved(&mut d).is_empty());
            d.app_removed(b"Edit");
            d.set_installed(&[], dirs);
            assert_eq!(d.panel.pins(), [v("Term")]);
            assert_eq!(d.panel.recent(), [(v("Term"), v("v/b.txt"))]);
            assert_eq!(saved(&mut d).len(), 2);
            d.app_removed(b"Edit");
            assert!(saved(&mut d).is_empty());
        }
    }

    #[test]
    fn pruning_an_idle_pin_dismisses_more_before_activation() {
        for click in [false, true] {
            let mut d = Desk::new(400, 300, 1);
            let apps = (0..pins::PINS_MAX)
                .map(|i| alloc::format!("A{i}").into_bytes())
                .collect::<Vec<_>>();
            for a in &apps {
                d.panel.pin(a).unwrap();
            }
            d.set_installed(&apps, Some(apps.clone()));
            d.activate(d.layout().buttons);
            assert_eq!(d.chrome(), Some(Chrome::More));
            let (x, y, ..) = d.popup().unwrap();
            if click {
                d.app_removed(&apps[0]);
            } else {
                d.set_installed(&apps[1..], Some(apps[1..].to_vec()));
            }
            assert!(d.layout().visible < d.item_count());
            assert_eq!(d.chrome(), None);
            if click {
                d.pointer(x + 10 - d.ptr.0, y + HEADER + 8 - d.ptr.1, 1);
                d.pointer(0, 0, 0);
            } else {
                d.key(10, 0);
            }
            assert_eq!(d.take_launch(), None);
        }
    }

    #[test]
    fn stationary_release_and_shorter_launcher_repaint_at_both_scales() {
        for k in [1, 2] {
            let (w, h) = (640 * k, 480 * k);
            let (mut d, _, t) = pinned_desk(w, h, k);
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            let win = d.window(t).unwrap();
            d.pointer(win.x + BORDER + 2 - d.ptr.0, win.y + TITLE + 2 - d.ptr.1, 1);
            assert!(d.grab == Some(Grab::Content(t)));
            let (x, y, ..) = d.element(1).parts();
            d.pointer(x + 4 - d.ptr.0, d.h - PANEL + y + 2 - d.ptr.1, 1);
            assert!(d.tip().is_none());
            d.compose(&mut s);
            d.pointer(0, 0, 0);
            assert!(d.tip().is_some());
            d.compose(&mut s).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {k}: stationary release");

            d.queue_launch(v("Edit\0w/a.txt"));
            d.set_chrome(Some(Chrome::Launcher));
            d.compose(&mut s);
            let old = d.popup().unwrap();
            d.set_installed(&[v("Term")], Some(vec![v("Term")]));
            assert!(d.popup().unwrap().1 > old.1);
            d.compose(&mut s).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {k}: shorter launcher");
        }
    }

    #[test]
    fn removed_application_leaves_no_pin() {
        let (mut d, ..) = pinned_desk(640, 480, 1);
        d.panel.pin(b"Files").unwrap();
        d.panel.pin(b"Term").unwrap();
        d.queue_launch(v("Edit\0w/a.txt"));
        saved(&mut d);
        // An unreadable drive C or an overflowing catalogue: the launcher's list changes but
        // no complete scan arrives, so nothing goes.
        d.set_apps(vec![], false);
        d.set_apps(vec![v("Term")], false);
        assert_eq!(
            d.panel().pins().len(),
            2,
            "an incomplete scan removes nothing"
        );
        assert_eq!(d.panel().recent().len(), 1);
        assert!(saved(&mut d).is_empty());
        listed(&mut d, &["Term"]);
        assert_eq!(d.panel().pins(), [v("Term")]);
        assert!(d.panel().recent().is_empty());
        assert_eq!(
            saved(&mut d),
            [
                (pins::PINS, v("pins=1\npin=Term\n")),
                (pins::RECENT, v("recent=1\n"))
            ]
        );
        // The last application removed: a complete, empty scan leaves no pin.
        listed(&mut d, &[]);
        assert!(d.panel().pins().is_empty());
        assert_eq!(saved(&mut d), [(pins::PINS, v("pins=1\n"))]);
    }

    #[test]
    fn stale_menus_pin_and_open_nothing_else() {
        let (mut d, e, _) = pinned_desk(640, 480, 1);
        // Pin: Edit is removed while its window's menu is open.
        d.item_menu(Item::Task(e), 0);
        let pin = row_of(&d, Do::Pin);
        listed(&mut d, &["Files", "Term"]);
        d.menu_do(pin);
        assert!(
            d.panel().pins().is_empty(),
            "a removed application is not pinned"
        );
        assert!(saved(&mut d).is_empty());
        // Open: the recent list changes while a project's menu is open.
        d.queue_launch(v("Term\0w/a.txt"));
        d.take_launch();
        d.launcher_menu(d.apps.len());
        assert_eq!(d.menu.as_ref().unwrap().recent, Some(v("w/a.txt")));
        let open = row_of(&d, Do::Open);
        d.queue_launch(v("Term\0w/b.txt")); // the same project, a newer file
        d.take_launch();
        d.menu_do(open);
        assert_eq!(d.take_launch(), None, "the older file is no longer listed");
        // Control: an unchanged list opens the listed file.
        d.launcher_menu(d.apps.len());
        d.menu_do(row_of(&d, Do::Open));
        assert_eq!(d.take_launch(), Some(v("Term\0w/b.txt")));
    }

    #[test]
    fn recent_projects_and_clear_during_a_launch() {
        let (mut d, ..) = pinned_desk(640, 480, 1);
        assert!(d.queue_launch(v("Edit\0w/a.txt")));
        assert!(d.queue_launch(v("Edit")), "a name records nothing");
        assert_eq!(d.panel().recent(), [(v("Edit"), v("w/a.txt"))]);
        let file = v("recent=1\nrecent.Edit=w/a.txt\n");
        assert_eq!(saved(&mut d), [(pins::RECENT, file)]);
        // The launcher lists the applications, the project and the row that clears.
        d.key(u32::from(b' '), ALT);
        assert_eq!(d.launcher.selected(), Some(0));
        for _ in 0..4 {
            d.key(K_DOWN, 0);
        }
        d.key(10, 0);
        assert!(d.panel().recent().is_empty(), "Clear recent projects");
        assert_eq!(saved(&mut d), [(pins::RECENT, v("recent=1\n"))]);
        // The launches queued before the clear stay.
        assert_eq!(d.take_launch(), Some(v("Edit\0w/a.txt")));
        assert_eq!(d.take_launch(), Some(v("Edit")));
        // A recent row reopens its file.
        d.queue_launch(v("Term\0v/b.txt"));
        d.take_launch();
        d.key(u32::from(b' '), ALT);
        for _ in 0..3 {
            d.key(K_DOWN, 0);
        }
        d.key(10, 0);
        assert_eq!(d.take_launch(), Some(v("Term\0v/b.txt")));
    }

    #[test]
    fn reboot_restores_the_panel() {
        let (mut d, ..) = pinned_desk(640, 480, 1);
        d.panel.pin(b"Term").unwrap();
        d.panel.pin(b"Files").unwrap();
        d.queue_launch(v("Edit\0w/a.txt"));
        let (p, r) = (d.panel.encode_pins(), d.panel.encode_recent());
        let mut loaded = Panel::default();
        loaded.load_pins(&p);
        loaded.load_recent(&r);
        let (mut n, ..) = pinned_desk(640, 480, 1);
        n.set_panel(loaded);
        assert_eq!(n.items(), d.items());
        assert_eq!(n.panel(), d.panel());
        assert!(
            saved(&mut n).is_empty(),
            "nothing to prune, nothing written"
        );
        // A pin of an application removed while off goes at start-up, and that is saved.
        let mut gone = Panel::default();
        gone.load_pins(b"pins=1\npin=Gone\npin=Term\n");
        n.set_panel(gone);
        assert_eq!(n.panel().pins(), [v("Term")]);
        assert_eq!(saved(&mut n), [(pins::PINS, v("pins=1\npin=Term\n"))]);
    }

    #[test]
    fn attention_until_focus() {
        let (mut d, e, t) = pinned_desk(640, 480, 1);
        assert_eq!(d.focus(), Some(t));
        d.attention(2);
        assert!(!d.wants_attention(t), "control: the focused window");
        d.attention(1);
        assert!(d.wants_attention(e));
        d.set_focus(Some(e));
        assert!(!d.wants_attention(e));
    }

    #[test]
    fn tip_and_attention_by_damage_at_both_scales() {
        for k in [1, 2] {
            let (mut d, e, _) = pinned_desk(640 * k, 480 * k, k);
            let long = b"A title much longer than the task button can show";
            d.set_title(e, long).unwrap();
            d.attention(1);
            let (w, h) = (640 * k, 480 * k);
            let mut px = vec![0; w * h];
            let mut s = Surface::new(w, h, w, true, &mut px).unwrap();
            d.compose(&mut s);
            assert!(d.tip().is_none(), "control: no hover");
            let (x, y, ..) = d.element(1).parts();
            d.pointer(x + 4 - d.ptr.0, d.h - PANEL + y + 2 - d.ptr.1, 0);
            let (r, label) = d.tip().unwrap();
            assert_eq!(label, long);
            d.compose(&mut s);
            let mut fresh = vec![0; w * h];
            let mut f = Surface::new(w, h, w, true, &mut fresh).unwrap();
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {k}: tip by damage");
            // Text in the tip: some pixel inside differs from its corner's background.
            let at = |x: i64, y: i64| s.get(x as usize * k, y as usize * k);
            let bg = at(r.0 + 2, r.1 + 2);
            let text =
                (r.1 + 3..r.1 + r.3 - 2).any(|y| (r.0 + 6..r.0 + 60).any(|x| at(x, y) != bg));
            assert!(text, "scale {k}: the tip has text");
            // The attention bar along the task's top, in the fault colour.
            assert_eq!(at(x + 10, d.h - PANEL + 5), ui::pal().fault);
            // Moving away removes it, by damage too.
            d.pointer(0, -200, 0);
            assert!(d.tip().is_none());
            d.compose(&mut s);
            d.damage((0, 0, d.w, d.h));
            d.compose(&mut f).unwrap();
            assert_eq!(s.hash(), f.hash(), "scale {k}: tip removed by damage");
        }
    }

    #[test]
    fn keyboard_menu_from_the_panel() {
        let (mut d, e, _) = pinned_desk(640, 480, 1);
        d.set_chrome(Some(Chrome::Panel(1)));
        assert_eq!(
            d.tip().unwrap().1,
            v("win 1"),
            "the focused untitled entry's tip"
        );
        d.key(K_UP, 0);
        assert_eq!(d.chrome(), Some(Chrome::Menu));
        assert_eq!(
            d.menu.as_ref().unwrap().window,
            Some(d.window(e).unwrap().id)
        );
        d.key(K_DOWN, 0);
        d.key(10, 0);
        assert_eq!(d.panel().pins(), [v("Edit")]);
    }
}
