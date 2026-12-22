//! GUI29 (#380, docs/AD12-Settings.md). Only the copy the session supervisor
//! starts from its fixed image holds the write right of call 57.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../desktop/src/display.rs"]
#[allow(dead_code)]
mod display;
#[path = "../../klib/src/font.rs"]
#[allow(dead_code)]
mod font;
#[path = "../../desktop/src/look.rs"]
#[allow(dead_code)]
mod look;
#[path = "../../klib/src/prefs.rs"]
mod prefs;
#[path = "../../klib/src/procs.rs"]
#[allow(dead_code)]
mod procs;
#[path = "../sdk/tos.rs"]
#[allow(dead_code)]
mod tos;
#[path = "../../desktop/src/ui.rs"]
#[allow(dead_code)]
mod ui;

use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use tos::*;
use ui::{Canvas, Edit, List, Rect, TextField};

const PAGES: [&str; 8] = [
    "Date and time",
    "Network",
    "About",
    "Appearance",
    "Keyboard and pointer",
    "Display",
    "Shortcuts",
    "Updates",
];
const APPEARANCE: usize = 3;
const DISPLAY: usize = 5;
const SHORTCUTS: usize = 6;
const UPDATES: usize = 7;
const INPUT: usize = 4;
const INPUT_KEYS: [&str; 4] = [
    "keyboard_layout",
    "key_repeat_delay_ms",
    "key_repeat_rate",
    "pointer_speed_percent",
];
const LAYOUTS: [&str; 4] = ["us", "uk", "de", "us-intl"];

fn input_value(row: usize) -> Option<String> {
    setting(INPUT_KEYS[row])
}

fn setting(key: &str) -> Option<String> {
    let mut buf = [0; SETTINGS_MAX];
    let n = usize::try_from(settings_get(key.as_bytes(), &mut buf)).ok()?;
    let line = core::str::from_utf8(buf.get(..n)?).ok()?;
    Some(line.strip_prefix(key)?.strip_prefix('=')?.trim_end().into())
}

fn step_button(row: usize, plus: bool) -> Rect {
    Rect::new(
        X + if plus { 294 } else { 140 },
        52 + row as i64 * 38,
        34,
        28,
    )
}

const DATE: usize = 0;
const NETWORK: usize = 1;
const ABOUT: usize = 2;
const LIST_W: i64 = 184;
const X: i64 = LIST_W + 28;

/// Focus order: the page list, then the active page’s controls.
const F_LIST: usize = 0;
const F_FIELD: usize = 1;
const F_APPLY: usize = 2;

fn stored() -> Option<i16> {
    let mut buf = [0; SETTINGS_MAX];
    let n = usize::try_from(settings_read(&mut buf)).ok()?;
    prefs::read(&buf[..n])
}

fn totals() -> Option<procs::Totals> {
    let mut buf = [0; procs::TOTALS];
    (system_totals(&mut buf) >= 0)
        .then(|| procs::Totals::parse(&buf))
        .flatten()
}

fn mib(bytes: u64) -> u64 {
    bytes >> 20
}

fn field_rect() -> Rect {
    Rect::new(X + 112, 140, 128, 28)
}

fn apply_rect() -> Rect {
    Rect::new(X + 252, 140, 76, 28)
}

fn new_field(offset: Option<i16>) -> TextField {
    let mut f = TextField::new(field_rect(), 16);
    if let Some(v) = offset {
        f.insert(prefs::zone(v).as_bytes());
    }
    f
}

/// The rows of a page other than the date page: a label and its value, or a
/// sentence with an empty label.
fn lines(page: usize) -> Vec<(&'static str, String)> {
    let t = totals();
    let say = |s: &str| vec![("", s.into())];
    match (page, t) {
        (NETWORK, Some(t)) if t.flags & procs::NET != 0 => vec![
            ("", "A network device is running.".into()),
            ("Frames received", format!("{}", t.net_rx)),
            ("Frames sent", format!("{}", t.net_tx)),
        ],
        (NETWORK, Some(_)) => say("No network device is running."),
        (ABOUT, Some(t)) => {
            let s = t.uptime_ms / 1000;
            let up = format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
            let mut v = vec![
                (
                    "",
                    "Eve, the modern profile of the TempleOS Rust port".into(),
                ),
                ("Up for", up),
                ("Free memory", format!("{} MiB", mib(t.free_frames * 4096))),
                ("Processes", format!("{}", t.procs)),
            ];
            if t.flags & procs::DRIVE_C != 0 {
                let free = format!("{} of {} MiB free", mib(t.drive_free), mib(t.drive_size));
                v.push(("Drive C", free));
            }
            v
        }
        (NETWORK | ABOUT, None) => say("System totals are unavailable."),
        _ => Vec::new(),
    }
}

/// The Updates page: both AD19 slots, or why they cannot be shown. Each read goes to the disk, so
/// the page reads once when it opens and not for every redraw.
fn slots() -> Vec<(&'static str, String)> {
    let mut v = Vec::new();
    for (key, name) in [("slot.a", "Slot A"), ("slot.b", "Slot B")] {
        let mut buf = [0; prefs::SLOT_MAX];
        let r = settings_get(key.as_bytes(), &mut buf);
        let reply = usize::try_from(r).ok().and_then(|n| buf.get(..n));
        let Some((state, version)) = reply.and_then(|b| prefs::slot(key, b)) else {
            debug(format!("settings {key} result {r}").as_bytes());
            return vec![("", prefs::slot_error(r).into())];
        };
        debug(format!("settings {key} {state}: {version}").as_bytes());
        v.push((name, state.into()));
        v.push(("Version", if version.is_empty() { "none" } else { version }.into()));
    }
    v
}

/// Labels at the left edge and values in one column beside them.
fn rows(c: &mut Canvas, rows: &[(&str, String)]) {
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = 56 + 24 * i as i64;
        let x = if label.is_empty() { X } else { X + 136 };
        c.text(X, y, label.as_bytes(), 17, ui::pal().fg);
        c.text(x, y, value.as_bytes(), 60, ui::pal().fg);
    }
}

struct DisplayPage {
    active: String,
    saved: Option<String>,
    fields: [TextField; 2],
    dirty: bool,
    status: &'static str,
}

fn display_y(row: usize) -> i64 {
    110 + row as i64 * 36
}

fn display_rect(row: usize) -> Rect {
    Rect::new(X + 136, display_y(row), 128, 28)
}

fn save_rect() -> Rect {
    Rect::new(X + 276, 146, 60, 28)
}

impl DisplayPage {
    fn new() -> Self {
        let active = setting("display_active").unwrap_or_default();
        let saved = setting("display");
        let mut fields = [
            TextField::new(display_rect(0), 12),
            TextField::new(display_rect(1), 3),
        ];
        if let Some((resolution, scale)) = saved.as_ref().unwrap_or(&active).split_once('@') {
            fields[0].insert(resolution.as_bytes());
            fields[1].insert(scale.as_bytes());
        }
        Self {
            active,
            saved,
            fields,
            dirty: false,
            status: "",
        }
    }

    fn refresh(&mut self) {
        let saved = setting("display");
        if saved != self.saved {
            if self.dirty {
                self.saved = saved;
                self.status = "Saved value changed. Check before saving.";
            } else {
                *self = Self::new();
            }
        }
    }

    fn save(&mut self) {
        let value = format!(
            "{}@{}",
            String::from_utf8_lossy(self.fields[0].text()),
            String::from_utf8_lossy(self.fields[1].text())
        );
        let r = settings_write(format!("display={value}").as_bytes());
        self.saved = setting("display");
        self.status = match r {
            0 => {
                self.dirty = false;
                "Saved. Restart to apply."
            }
            E_RIGHTS => "Not allowed. Open from the launcher.",
            E_INVAL => "Unsupported resolution or scale.",
            E_RECOVERY => "Interrupted. Restart and check.",
            _ => "Display setting not saved.",
        };
        debug(
            format!(
                "settings display {value} result {r} active {} saved {}",
                self.active,
                self.saved.as_deref().unwrap_or("none")
            )
            .as_bytes(),
        );
    }

    fn draw(&mut self, c: &mut Canvas, focus: usize) {
        for (i, (label, value)) in [
            ("Active", self.active.as_str()),
            ("Saved", self.saved.as_deref().unwrap_or("Automatic")),
        ]
        .iter()
        .enumerate()
        {
            let y = 48 + 24 * i as i64;
            c.text(X, y, label.as_bytes(), 16, ui::pal().fg);
            c.text(
                X + 136,
                y,
                value.replace('@', "  scale ").as_bytes(),
                32,
                ui::pal().fg,
            );
        }
        for (i, label) in ["Resolution", "Scale"].iter().enumerate() {
            c.text(X, display_y(i) + 6, label.as_bytes(), 16, ui::pal().fg);
            self.fields[i].draw(c, focus == i + 1);
        }
        ui::button(c, save_rect(), b"Save", focus == 3, true);
        c.text(X, 188, self.status.as_bytes(), 48, ui::pal().fg);
        c.text(
            X,
            218,
            b"Example: 1920x1080, scale 1 or 2.",
            48,
            ui::pal().dim,
        );
        c.text(
            X,
            238,
            b"Changes apply on the next boot.",
            48,
            ui::pal().dim,
        );
    }
}

/// A key as the desk names it. shortcut: copies `klib::keys::name`, which the SDK does not
/// export; call 57 refuses any other text, so a drift shows as a refusal. Share it through
/// `sdk/shared` when the SDK gains the module.
fn key_text(mods: u32, code: u32) -> String {
    let mut s = String::new();
    for (bit, name) in [
        (ui::SUPER, "Super+"),
        (ui::CTRL, "Ctrl+"),
        (ui::ALT, "Alt+"),
        (ui::SHIFT, "Shift+"),
    ] {
        if mods & bit != 0 {
            s.push_str(name);
        }
    }
    match code {
        0x20 => s.push_str("Space"),
        9 => s.push_str("Tab"),
        10 => s.push_str("Enter"),
        0x1B => s.push_str("Esc"),
        K_UP => s.push_str("Up"),
        K_DOWN => s.push_str("Down"),
        K_LEFT => s.push_str("Left"),
        K_RIGHT => s.push_str("Right"),
        0x104 => s.push_str("F4"),
        0x105 => s.push_str("Print Screen"),
        0x21..0x7F => s.push((code as u8).to_ascii_uppercase() as char),
        _ => s.push('?'),
    }
    s
}

/// Keys the terminal takes while it has the focus (tools/apps/term.rs). shortcut: listed by
/// hand; derive them from the applications when they declare their keys.
const APP_KEYS: [(&str, &str); 15] = [
    ("Ctrl+C", "copy or cancel"),
    ("Ctrl+D", "end of input"),
    ("Ctrl+Left, Right", "word left or right"),
    ("Ctrl+T", "new tab"),
    ("Ctrl+W", "close pane"),
    ("Ctrl+Tab", "next tab"),
    ("Ctrl+Shift+Tab", "previous tab"),
    ("Ctrl++, Ctrl+=", "larger text"),
    ("Ctrl+-, Ctrl+0", "normal text"),
    ("Ctrl+H, Ctrl+J", "split pane"),
    ("Ctrl+O", "next pane"),
    ("Ctrl+R", "search history"),
    ("Ctrl+F", "find"),
    ("Ctrl+G", "open location"),
    ("Ctrl+Q", "quit"),
];

/// The Shortcuts page (GUI55): the desk's keys that can change, then the terminal's keys,
/// which the desk never takes. Enter waits for a new key, Backspace restores the default.
struct KeysPage {
    /// Each row's name and key, as call 56 gives them (`keys.<n>`).
    rows: Vec<(String, String)>,
    list: List,
    recording: bool,
    status: String,
}

fn keys_h(h: usize) -> i64 {
    (h as i64 - 150).max(60)
}

fn keys_rect(h: usize) -> Rect {
    Rect::new(X, 48, 360, keys_h(h))
}

/// The top of `Reset all`, below the list.
fn reset_y(h: usize) -> i64 {
    48 + keys_h(h) + 8
}

fn reset_rect(h: usize) -> Rect {
    Rect::new(X, reset_y(h), 96, 28)
}

impl KeysPage {
    fn new(h: usize) -> Self {
        let mut p = Self {
            rows: Vec::new(),
            list: List::new(keys_rect(h), Vec::new()),
            recording: false,
            status: String::new(),
        };
        p.reload(h);
        p
    }

    fn reload(&mut self, h: usize) {
        self.rows.clear();
        // `keys.<n>` answers `key.<name>=<key>`; E_NOENT ends the rows.
        for n in 0..64 {
            let mut buf = [0; SETTINGS_MAX];
            let got = settings_get(format!("keys.{n}").as_bytes(), &mut buf);
            let Some(text) = usize::try_from(got)
                .ok()
                .and_then(|n| core::str::from_utf8(buf.get(..n)?).ok())
            else {
                break;
            };
            let Some((name, key)) = text.trim_end().strip_prefix("key.").and_then(|t| t.split_once('='))
            else {
                break;
            };
            self.rows.push((name.into(), key.into()));
        }
        let sel = self.list.selected().unwrap_or(0);
        let mut items: Vec<Vec<u8>> = self
            .rows
            .iter()
            .map(|(name, key)| format!("{key:<15} {}", name.replace('_', " ")).into_bytes())
            .collect();
        for (key, what) in APP_KEYS {
            items.push(format!("{key:<15} Terminal: {what}").into_bytes());
        }
        self.list = List::new(keys_rect(h), items);
        self.list.select(sel);
    }

    fn write(&mut self, row: usize, key: Option<String>, h: usize) {
        let line = match (&key, self.rows.get(row)) {
            (_, None) => "keys=default".into(),
            (Some(k), Some((name, _))) => format!("key.{name}={k}"),
            (None, Some((name, _))) => format!("key.{name}="),
        };
        let r = settings_write(line.as_bytes());
        // A key another row holds does that row's action and never arrives here, so
        // E_EXIST comes only from a reset whose default another row took.
        self.status = match r {
            0 => "Saved. It stays after a restart.",
            E_EXIST => "The default is taken. Change that key first.",
            E_INVAL => "Use Super or Alt with a key.",
            E_LIMIT => "Too many changes. Reset one first.",
            E_RIGHTS => "Not allowed. Use the launcher.",
            E_RECOVERY => "Interrupted. Restart and check.",
            _ => "Not saved. Nothing changed.",
        }
        .into();
        debug(format!("settings key {line} result {r}").as_bytes());
        self.reload(h);
    }

    /// A key while the list has the focus. Tab and Esc reach it only while recording.
    fn key(&mut self, code: u32, mods: u32, h: usize) {
        let row = self.list.selected().unwrap_or(0);
        if self.recording {
            self.recording = false;
            if code == 0x1B && mods == 0 {
                self.status = "Cancelled.".into();
            } else {
                self.write(row, Some(key_text(mods, code)), h);
            }
            return;
        }
        let desk = row < self.rows.len();
        match code {
            10 if desk => {
                self.recording = true;
                self.status = "Press the new key. Esc cancels.".into();
            }
            8 if desk => self.write(row, None, h),
            10 | 8 => self.status = "The terminal keeps this key.".into(),
            _ => {
                self.list.key(code);
            }
        }
    }

    fn draw(&self, c: &mut Canvas, focus: usize, h: usize) {
        self.list.draw(c, focus == 1);
        ui::button(c, reset_rect(h), b"Reset all", focus == 2, true);
        let y = reset_y(h) + 36;
        c.text(X, y, self.status.as_bytes(), 48, ui::pal().fg);
        c.text(
            X,
            y + 20,
            b"Enter waits for a key; a used key acts instead.",
            48,
            ui::pal().dim,
        );
        c.text(
            X,
            y + 38,
            b"Backspace resets. Use Super or Alt.",
            48,
            ui::pal().dim,
        );
    }
}

struct App {
    keys: KeysPage,
    page: usize,
    focus: usize,
    saved: Option<i16>,
    field: TextField,
    dirty: bool,
    status: String,
    input_status: &'static str,
    appearance_result: Option<i64>,
    display: DisplayPage,
    slots: Vec<(&'static str, String)>,
}

impl App {
    fn save_step(page: &str, key: &str, next: &str) -> i64 {
        let r = settings_write(format!("{key}={next}").as_bytes());
        debug(format!("settings {page} {key}={next} result {r}").as_bytes());
        r
    }

    fn step_status(r: i64) -> &'static str {
        match r {
            0 => "Saved. It stays after a restart.",
            E_RIGHTS => "Not allowed. Use the launcher.",
            E_RECOVERY => "Interrupted. Restart and check.",
            _ => "Not saved. Nothing changed.",
        }
    }

    fn record_appearance(&mut self, result: i64) {
        // A pending journal entry can still replay even if a repeated step fails.
        if self.appearance_result != Some(E_RECOVERY) {
            self.appearance_result = Some(result);
        }
    }

    fn change_appearance(&mut self, row: usize, plus: bool) {
        // Read again in case another writer committed before its event arrived.
        ui::load_theme(settings_get);
        let (theme, accent) = ui::theme();
        let step = |i: usize, len: usize| (i + if plus { 1 } else { len - 1 }) % len;
        let (key, next) = if row == 0 {
            let choices = ui::Theme::ALL;
            ("theme", choices[step(theme as usize, choices.len())].name())
        } else {
            let choices = ui::Accent::ALL;
            (
                "accent",
                choices[step(accent as usize, choices.len())].name(),
            )
        };
        self.record_appearance(Self::save_step("appearance", key, next));
        ui::load_theme(settings_get);
    }

    fn adjust(&mut self, row: usize, plus: bool, fast: bool) {
        if self.page == APPEARANCE {
            return self.change_appearance(row, plus);
        }
        let Some(value) = input_value(row) else {
            self.input_status = "Cannot read this setting.";
            return;
        };
        let direction = if plus { 1 } else { -1 };
        let next = if row == 0 {
            let Some(i) = LAYOUTS.iter().position(|&l| l == value) else {
                return;
            };
            LAYOUTS[(i as i32 + direction).rem_euclid(4) as usize].into()
        } else {
            let Ok(n) = value.parse::<i32>() else { return };
            let (step, min, max) = match row {
                1 => (250, 250, 1000),
                2 => (1, 2, 30),
                _ => (5, 25, 400),
            };
            let amount = if fast && row == 3 {
                50
            } else if fast {
                max - min
            } else {
                step
            };
            (n + direction * amount).clamp(min, max).to_string()
        };
        self.input_status = Self::step_status(Self::save_step("input", INPUT_KEYS[row], &next));
    }

    fn draw_steps(&self, c: &mut Canvas) {
        let mut draw_row = |row: usize, label: &str, value: &str| {
            let y = 58 + row as i64 * 38;
            c.text(X, y, label.as_bytes(), 16, ui::pal().fg);
            c.text(X + 188, y, value.as_bytes(), 13, ui::pal().fg);
            for plus in [false, true] {
                ui::button(
                    c,
                    step_button(row, plus),
                    if plus { b"+" } else { b"-" },
                    self.focus == row + 1,
                    true,
                );
            }
        };
        let status = if self.page == APPEARANCE {
            let (theme, accent) = ui::theme();
            draw_row(0, "Theme", theme.name());
            draw_row(1, "Accent", accent.name());
            self.appearance_result.map_or("", Self::step_status)
        } else {
            for (row, label) in ["Layout", "Repeat delay", "Repeat rate", "Pointer speed"]
                .iter()
                .enumerate()
            {
                let value = match input_value(row) {
                    None => "Unavailable".into(),
                    Some(v) => match row {
                        0 => match v.as_str() {
                            "us" => "US",
                            "uk" => "UK",
                            "de" => "German",
                            _ => "US Intl",
                        }
                        .into(),
                        1 => format!("{v} ms"),
                        2 => format!("{v} / sec"),
                        _ => format!("{v}%"),
                    },
                };
                draw_row(row, label, &value);
            }
            self.input_status
        };
        c.text(X, 204, status.as_bytes(), 40, ui::pal().fg);
        c.text(
            X,
            230,
            b"Tab to select. Left / Right to change.",
            44,
            ui::pal().dim,
        );
    }

    fn apply(&mut self) {
        let r = match prefs::parse_zone(self.field.text()) {
            Ok(v) => {
                let r = settings_write(prefs::line(v).as_bytes());
                self.status = prefs::write_status(r).into();
                r
            }
            Err(e) => {
                self.status = if e == "range" {
                    "Out of range: use -12:00 to +14:00. Nothing changed.".into()
                } else {
                    "Type an offset such as +5:30. Nothing changed.".into()
                };
                E_INVAL
            }
        };
        self.saved = stored();
        debug(format!("settings write {r} stored {:?}", self.saved).as_bytes());
        if r == 0 {
            self.field = new_field(self.saved);
            self.dirty = false;
        }
    }

    fn draw(&mut self, c: &mut Canvas, list: &List, h: usize) {
        list.draw(c, self.focus == F_LIST);
        c.text(X, 16, PAGES[self.page].as_bytes(), 60, ui::pal().fg);
        c.fill(Rect::new(X, 38, 360, 1), ui::pal().edge);
        if matches!(self.page, INPUT | APPEARANCE) {
            return self.draw_steps(c);
        }
        if self.page == DISPLAY {
            return self.display.draw(c, self.focus);
        }
        if self.page == SHORTCUTS {
            return self.keys.draw(c, self.focus, h);
        }
        if self.page == UPDATES {
            rows(c, &self.slots);
            for (y, text) in [
                (176, "An update goes to the slot that is not running."),
                (196, "If it fails to start, the other slot runs again."),
            ] {
                c.text(X, y, text.as_bytes(), 60, ui::pal().dim);
            }
            return;
        }
        if self.page != DATE {
            rows(c, &lines(self.page));
            return;
        }
        let now = clock_time();
        let at = |offset| now.map_or("unavailable".into(), |t| prefs::clock(t, offset));
        let zone = self.saved.map_or("unknown".into(), prefs::zone);
        rows(
            c,
            &[
                ("Local time", at(self.saved.unwrap_or(0))),
                ("UTC", at(0)),
                ("Time zone", zone),
            ],
        );
        c.text(X, 146, b"New offset", 14, ui::pal().fg);
        self.field.draw(c, self.focus == F_FIELD);
        ui::button(c, apply_rect(), b"Apply", self.focus == F_APPLY, true);
        c.text(X, 184, self.status.as_bytes(), 60, ui::pal().fg);
        if h > 240 {
            c.text(
                X,
                212,
                b"From -12:00 to +14:00. Applies now",
                60,
                ui::pal().dim,
            );
            c.text(X, 232, b"and after a restart.", 60, ui::pal().dim);
        }
    }
}

fn main() -> u32 {
    let (mut w, mut h) = (600usize, 300usize);
    let Ok(win) = window_create(w as u64, h as u64) else {
        return 1;
    };
    // GUI8 window_set(WS_MIN): the list and the date page's controls.
    if sc(50, win, 1, 560, 260) < 0 {
        return 1;
    }
    window_title(win, b"Settings");
    ui::load_theme(settings_get);
    let mut look = look::Look::new(
        include_bytes!("../fonts/Sans.TTF"),
        include_bytes!("../fonts/Mono.TTF"),
    );
    let mut pixels = vec![ui::pal().bg; w * h];
    let list_rect = |h: usize| Rect::new(12, 12, LIST_W, h as i64 - 24);
    let names = PAGES.iter().map(|p| p.as_bytes().to_vec()).collect();
    let mut list = List::new(list_rect(h), names);
    let saved = stored();
    debug(format!("settings stored {saved:?}").as_bytes());
    let mut app = App {
        keys: KeysPage::new(h),
        page: DATE,
        focus: F_LIST,
        saved,
        field: new_field(saved),
        dirty: false,
        status: String::new(),
        input_status: "",
        appearance_result: None,
        display: DisplayPage::new(),
        slots: Vec::new(),
    };
    #[cfg(gui29_probe)]
    {
        app.record_appearance(E_RECOVERY);
        app.record_appearance(E_IO);
        assert_eq!(app.appearance_result, Some(E_RECOVERY));
    }
    let mut pressed = false;
    loop {
        pixels.fill(ui::pal().bg);
        let Some(c) = Canvas::new(&mut pixels, w) else {
            return 1;
        };
        let mut c = c.styled(&mut look, 1);
        app.draw(&mut c, &list, h);
        let draw = window_draw(win, 0, 0, w as u32, &pixels);
        if draw >= 0 {
            debug(format!("settings page {} focus {}", app.page, app.focus).as_bytes());
            // Only the GUI29 probe has a supervisor listening for completed client draws.
            #[cfg(gui29_probe)]
            {
                let (theme, accent) = ui::theme();
                let field = core::str::from_utf8(app.field.text()).unwrap_or("?");
                stdout(
                    format!(
                        "{} {} {} {} {field} {:?}",
                        app.page,
                        app.focus,
                        theme.name(),
                        accent.name(),
                        app.saved
                    )
                    .as_bytes(),
                );
            }
        } else if draw != E_INVAL {
            return 1;
        }
        let ev = loop {
            match window_event(win) {
                Ok(Some(ev)) => break ev,
                Ok(None) if draw == E_INVAL => return 1,
                Ok(None) => {
                    wait_any(&[win]);
                }
                Err(_) => return 1,
            }
        };
        let page = app.page;
        let date = page == DATE;
        let input = app.page == INPUT;
        let appearance = app.page == APPEARANCE;
        let display = app.page == DISPLAY;
        let keys = app.page == SHORTCUTS;
        match ev[0] {
            EV_CLOSE => return 0,
            EV_SETTINGS => {
                ui::load_theme(settings_get);
                app.display.refresh();
                app.keys.reload(h);
                let current = stored();
                if prefs::refresh_field(app.dirty, app.saved, current) {
                    app.field = new_field(current);
                    if date && app.focus == F_FIELD {
                        app.field.key(u32::from(b'a'), ui::CTRL);
                    }
                }
                if current != app.saved {
                    app.status.clear();
                }
                app.saved = current;
                #[cfg(gui29_probe)]
                {
                    assert_eq!(
                        app.appearance_result.map_or("", App::step_status),
                        "Interrupted. Restart and check."
                    );
                    debug(b"appearance recovery retained");
                }
            }
            EV_RESIZE => {
                (w, h) = (ev[1] as usize, ev[2] as usize);
                pixels.resize(w * h, ui::pal().bg);
                let sel = list.selected().unwrap_or(0);
                list = List::new(
                    list_rect(h),
                    PAGES.iter().map(|p| p.as_bytes().to_vec()).collect(),
                );
                list.select(sel);
                app.keys.reload(h);
            }
            EV_KEY => {
                let (code, mods) = (ev[1], ev[2]);
                // A key waited for, Tab and Esc included, is the new binding (GUI55).
                if keys && app.focus == 1 && app.keys.recording {
                    app.keys.key(code, mods, h);
                } else if code == u32::from(b'\t') {
                    app.focus = ui::next_focus(
                        app.focus,
                        &[
                            true,
                            date || input || appearance || display || keys,
                            date || input || appearance || display || keys,
                            input || display,
                            input,
                        ],
                        mods & ui::SHIFT != 0,
                    );
                    if date && app.focus == F_FIELD {
                        // Typing replaces the whole offset.
                        app.field.key(u32::from(b'a'), ui::CTRL);
                    } else if display && (1..=2).contains(&app.focus) {
                        app.display.fields[app.focus - 1].key(u32::from(b'a'), ui::CTRL);
                    }
                } else if code == 27 {
                    return 0;
                } else {
                    match app.focus {
                        F_LIST => {
                            list.key(code);
                            app.page = list.selected().unwrap_or(0);
                        }
                        1 if keys => {
                            app.keys.key(code, mods, h);
                        }
                        2 if keys => {
                            if ui::activates(code) {
                                app.keys.write(usize::MAX, None, h);
                            }
                        }
                        focus if input || appearance => {
                            if matches!(code, K_LEFT | K_RIGHT) {
                                app.adjust(focus - 1, code == K_RIGHT, mods & ui::SHIFT != 0);
                            }
                        }
                        3 if display => {
                            if ui::activates(code) {
                                app.display.save();
                            }
                        }
                        focus if display => match app.display.fields[focus - 1].key(code, mods) {
                            Edit::Changed => {
                                app.display.dirty = true;
                                app.display.status = "";
                            }
                            Edit::Enter => app.display.save(),
                            _ => {}
                        },
                        F_FIELD => match app.field.key(code, mods) {
                            Edit::Changed => app.dirty = true,
                            Edit::Enter => app.apply(),
                            _ => {}
                        },
                        _ if ui::activates(code) => app.apply(),
                        _ => {}
                    }
                }
            }
            EV_POINTER => {
                let (x, y) = (ev[1] as i32 as i64, ev[2] as i32 as i64);
                let down = ev[3] & 1 != 0;
                let click = down && !pressed;
                pressed = down;
                if date {
                    app.field.pointer(x, y, ev[3]);
                } else if display {
                    for field in &mut app.display.fields {
                        field.pointer(x, y, ev[3]);
                    }
                }
                if click {
                    app.keys.recording = false;
                    if let Some(i) = list.click(x, y) {
                        app.page = i;
                        app.focus = F_LIST;
                    } else if display {
                        for i in 0..2 {
                            if display_rect(i).contains(x, y) {
                                app.focus = i + 1;
                            }
                        }
                        if save_rect().contains(x, y) {
                            app.focus = 3;
                            app.display.save();
                        }
                    } else if keys {
                        if app.keys.list.click(x, y).is_some() {
                            app.focus = 1;
                        } else if reset_rect(h).contains(x, y) {
                            app.focus = 2;
                            app.keys.write(usize::MAX, None, h);
                        }
                    } else if input || appearance {
                        let count = if appearance { 2 } else { INPUT_KEYS.len() };
                        for row in 0..count {
                            for plus in [false, true] {
                                if step_button(row, plus).contains(x, y) {
                                    app.focus = row + 1;
                                    app.adjust(row, plus, false);
                                }
                            }
                        }
                    } else if date && field_rect().contains(x, y) {
                        app.focus = F_FIELD;
                    } else if date && apply_rect().contains(x, y) {
                        app.focus = F_APPLY;
                        app.apply();
                    }
                }
            }
            EV_WHEEL if keys && app.focus == 1 => app.keys.list.wheel(ev[3] as i32),
            EV_WHEEL => list.wheel(ev[3] as i32),
            _ => {}
        }
        if app.page == UPDATES && page != UPDATES {
            app.slots = slots();
        }
    }
}
