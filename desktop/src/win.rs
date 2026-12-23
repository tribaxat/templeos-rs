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
use alloc::boxed::Box;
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
    /// Opens the power menu, or closes it when open (GUI20).
    Power,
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
            Act::Power => b"Shut down or restart",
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
    (SUPER, 0x1B, Act::Power), // Super+Esc, fixed as Alt+Tab is (GUI20)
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
    b"power",
];
pub const KEY_ROWS: usize = 36;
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
            None | Some(Act::NextWindow | Act::PrevWindow | Act::Power)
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
/// The panel's right end: the 64-pixel Agent button, a gap and the Power button (GUI20).
const POWER_W: i64 = 24;
const AGENT_W: i64 = 64 + 4 + POWER_W;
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

/// Launches waiting for the session to take them.
pub const LAUNCH_MAX: usize = 4;
/// Bytes of the panel's notice.
pub const NOTICE_MAX: usize = 64;
pub const NOTICE_TITLE: usize = 32;
const LIVE_WARNING: &[u8] = b"Live Eve: changes lost at power-off";
const LIVE_SHORT: &[u8] = b"Live: changes lost";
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
/// Rows a menu or the More list shows at once; more scroll.
const LAUNCHER_ROWS: i64 = 8;
/// A popup's title above its list.
const HEADER: i64 = 22;
const AGENT_BOX: (i64, i64) = (260, 92);
/// The installed agent panel (AD15, docs/AD15-Agent.md): `Agent` queues its launch.
pub const AGENT_PANEL: &[u8] = b"AgentPanel";
/// The installed task manager (GUI27): Ctrl+Shift+Esc queues its launch; the launcher does not
/// list it among the applications but as the system action `Task manager`.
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
    /// Apps, tasks, optional Alerts, the status indicators (GUI18), the optional clock, then
    /// Agent.
    Panel(usize),
    Calendar,
    More,
    Launcher,
    Agent,
    /// The key list of Super+K (GUI23).
    Keys,
    /// A task, pin or launcher row's context menu (GUI56).
    Menu,
    /// The power menu of Super+Esc and the panel's Power button (GUI20).
    Power,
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
    /// Its owner declared unsaved work (`WS_UNSAVED`): the power menu asks first (GUI20).
    unsaved: bool,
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
    drawer: Drawer,
    more: List,
    launches: VecDeque<Vec<u8>>,
    clock: Option<Calendar>,
    history: VecDeque<Notice>,
    live_session: bool,
    more_had_alerts: bool,
    quiet: bool,
    first_alert: usize,
    /// The faces and shapes the frames and the shell are drawn with.
    // Composition temporarily takes the cache. Keep both fonts off the 16 KiB syscall stack.
    look: Option<Box<Look>>,
    /// The desk's picture and its width in screen pixels (GUI45); without one, a gradient.
    wallpaper: Option<(usize, Vec<u32>)>,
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
    icons: Vec<(Vec<u8>, crate::app::Icon)>,
    directories: Option<Vec<Vec<u8>>>,
    menu: Option<PanelMenu>,
    menu_list: List,
    /// The power menu's rows, and the kind it asks about while windows hold unsaved work
    /// (GUI20).
    power_list: List,
    power_ask: Option<u64>,
    attention: Vec<u32>,
    /// The states of the status area as the kernel last reported them (GUI18).
    status: Status,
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
            icons: Vec::new(),
            directories: None,
            menu: None,
            menu_list: List::new(launcher_list(0), Vec::new()),
            power_list: List::new(power::list(0), Vec::new()),
            power_ask: None,
            attention: Vec::new(),
            status: Status::default(),
            usb_accent_source: 0,
            usb_owners: Default::default(),
            workspace_presses: Vec::new(),
            engaged: false,
            chrome: None,
            back: None,
            apps: Vec::new(),
            drawer: Drawer::new(w),
            more: List::new(launcher_list(0), Vec::new()),
            launches: VecDeque::new(),
            clock: None,
            history: VecDeque::new(),
            live_session: false,
            more_had_alerts: false,
            quiet: false,
            first_alert: 0,
            look: Some(Box::default()),
            wallpaper: None,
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
        self.look = Some(Box::new(look));
        self.damage((0, 0, self.w, self.h));
    }

    /// Draws the default wallpaper for a screen of `w` by `h` pixels. False when the memory is
    /// not there: the desk keeps its gradient.
    pub fn set_wallpaper(&mut self, w: usize, h: usize) -> bool {
        self.wallpaper = wallpaper::render(w, h).map(|px| (w, px));
        self.damage((0, 0, self.w, self.h));
        self.wallpaper.is_some()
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
}

mod compose;
mod drawer;
mod icons;
use drawer::Drawer;
pub use drawer::NO_MATCH;
mod input;
mod life;
mod panel;
mod pointer;
mod power;
pub use power::POWER_ROWS;
mod shell;
mod status;
mod wallpaper;
pub use status::{Agent, INDICATORS, Indicator, Net, Status, Update};
#[cfg(test)]
use status::{STATUS_W, px};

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

/// A menu's or the More list's height with `n` rows: its title and a list of 1 to 8 rows.
fn launcher_h(n: usize) -> i64 {
    HEADER + 6 + ui::ROW * (n as i64).clamp(1, LAUNCHER_ROWS)
}

/// The list inside a menu or the More list.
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
mod tests;

/// GUI56: pins, recent projects, attention and the hover tip.
#[cfg(test)]
mod gui56_tests;

/// GUI19: the application drawer.
#[cfg(test)]
mod gui19_tests;

/// GUI18: the status area.
#[cfg(test)]
mod gui18_tests;

/// GUI20: the power menu.
#[cfg(test)]
mod gui20_tests;
