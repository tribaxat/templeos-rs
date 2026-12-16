//! GUI28. Accept the original GUI16 file at boot. New files have a header
//! and require a final LF so no proper prefix can become another valid offset.
//! GUI32 adds the application for each file ending. GUI33 adds appearance.
use crate::app;
use crate::kbd::Layout;
use crate::sys::{E_INVAL, E_LIMIT, E_NOENT, SETTINGS_MAX};
use crate::ui::{Accent, Theme};
use crate::win::Bindings;
use alloc::format;
use alloc::vec::Vec;

pub const PATH: &[u8] = b"C:/Modern/Settings.TXT";
pub const INPUT: &[u8] = b"C:/Modern/Input.TXT";
const INPUT_HEADER: &[u8] = b"input=1\n";
const INPUT_KEYS: [&[u8]; 4] = [
    b"keyboard_layout",
    b"key_repeat_delay_ms",
    b"key_repeat_rate",
    b"pointer_speed_percent",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Input {
    pub layout: Layout,
    pub repeat_delay: u16,
    pub repeat_rate: u8,
    pub pointer_speed: u16,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            layout: Layout::Us,
            repeat_delay: 500,
            repeat_rate: 11,
            pointer_speed: 100,
        }
    }
}
pub const APPEARANCE: &[u8] = b"C:/Modern/Appearance.TXT";
/// The global keys that differ from their defaults (GUI55), in one block as `journal_blocks`
/// counts.
pub const KEYS: &[u8] = b"C:/Modern/Keys.TXT";
const KEYS_HEADER: &[u8] = b"keys=1\n";
const HEADER: &[u8] = b"settings=1\n";
const APPEARANCE_HEADER: &[u8] = b"appearance=1\ntheme=";

/// A development build put appearance first in the shared file. Never
/// implicitly drop those rows on a clock or file-choice write.
pub fn combined(prefix: &[u8]) -> bool {
    prefix
        .strip_prefix(HEADER)
        .is_some_and(|rest| rest.starts_with(b"theme=") || rest.starts_with(b"accent="))
}
pub const FILE_MAX: usize = 4096;
const BLOCK: usize = crate::hc::BLK_SIZE as usize;

/// Bitmap blocks touched when RedSea frees an old contiguous file. Its first
/// block can be the last bit in a bitmap block, leaving all but one to cover.
fn bitmap_blocks(blocks: usize) -> usize {
    match blocks {
        0 => 0,
        blocks => 1 + (blocks - 1).div_ceil(BLOCK * 8),
    }
}

/// One directory can move. Inserting Modern can grow the root. Otherwise
/// inserting Settings.TXT can grow Modern. Cover both runs' bitmap spans.
pub fn journal_blocks(blocks: usize, old_bytes: usize) -> usize {
    let growth = blocks + 1 + bitmap_blocks(blocks) + bitmap_blocks(blocks + 1);
    // Four more blocks cover either case: a new Modern, its bitmap, a
    // reused root slot and the boot pointer, or deletion and slot reuse
    // in Modern and up to two parent entries when it moves.
    let metadata = 4;
    // The new settings and their allocation bit each take one block.
    growth + metadata + 2 + bitmap_blocks(old_bytes.div_ceil(BLOCK))
}

/// Bytes of the offset line at most, with its line end; call lines may be longer (`SETTINGS_MAX`).
const OFFSET_MAX: usize = 32;
/// Default applications the settings keep at most (GUI32). With the longest offset line, each
/// choice's longest line (`open.`, 8 bytes, `=`, 37 bytes, LF) keeps the file in one block,
/// which `journal_blocks` counts.
pub const CHOICES_MAX: usize = 8;

/// The desk's theme, accent, clock offset in minutes east of UTC and application
/// chosen for each file ending that several applications open (GUI32), by lowercase ending,
/// in byte order, each ending once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub input: Input,
    pub offset: i16,
    pub theme: Theme,
    pub accent: Accent,
    pub keys: Bindings,
    choices: Vec<(Vec<u8>, Vec<u8>)>,
}

/// One line of call 57: an input value, offset, theme, accent or application for an ending (`None` clears
/// the choice).
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Layout(Layout),
    RepeatDelay(u16),
    RepeatRate(u8),
    PointerSpeed(u16),
    Theme(Theme),
    Accent(Accent),
    Offset(i16),
    Open(Vec<u8>, Option<Vec<u8>>),
    /// A global key's row and key, or its default (GUI55).
    Key(usize, Option<(u32, u32)>),
    /// Every global key at its default.
    KeysDefault,
}

impl Settings {
    /// The application chosen for the lowercase `ending`.
    pub fn choice(&self, ending: &[u8]) -> Option<&[u8]> {
        let i = self.choices.binary_search_by(|(e, _)| e[..].cmp(ending));
        i.ok().map(|i| &self.choices[i].1[..])
    }

    /// Applies `c`; whether anything changed. `E_LIMIT` for a choice past `CHOICES_MAX`, which
    /// changes nothing.
    pub fn apply(&mut self, c: Change) -> Result<bool, i64> {
        match c {
            Change::Layout(v) => Ok(core::mem::replace(&mut self.input.layout, v) != v),
            Change::RepeatDelay(v) => Ok(core::mem::replace(&mut self.input.repeat_delay, v) != v),
            Change::RepeatRate(v) => Ok(core::mem::replace(&mut self.input.repeat_rate, v) != v),
            Change::PointerSpeed(v) => {
                Ok(core::mem::replace(&mut self.input.pointer_speed, v) != v)
            }
            Change::Theme(t) => Ok(core::mem::replace(&mut self.theme, t) != t),
            Change::Accent(a) => Ok(core::mem::replace(&mut self.accent, a) != a),
            Change::Offset(o) => Ok(core::mem::replace(&mut self.offset, o) != o),
            Change::Key(row, key) => {
                let mut keys = self.keys.clone();
                let changed = keys.set(row, key)?;
                if keys_file(&keys).len() > BLOCK {
                    return Err(E_LIMIT);
                }
                self.keys = keys;
                Ok(changed)
            }
            Change::KeysDefault => {
                Ok(core::mem::replace(&mut self.keys, Bindings::default()) != Bindings::default())
            }
            Change::Open(e, app) => {
                let at = self.choices.binary_search_by(|(k, _)| k.cmp(&e));
                match (at, app) {
                    (Ok(i), Some(a)) => {
                        Ok(core::mem::replace(&mut self.choices[i].1, a.clone()) != a)
                    }
                    (Ok(i), None) => {
                        self.choices.remove(i);
                        Ok(true)
                    }
                    (Err(_), None) => Ok(false),
                    (Err(_), Some(_)) if self.choices.len() == CHOICES_MAX => Err(E_LIMIT),
                    (Err(i), Some(a)) => {
                        self.choices.insert(i, (e, a));
                        Ok(true)
                    }
                }
            }
        }
    }

    /// Call 56 returns the offset for an empty key, a named input or appearance value, or a line for
    /// `open.<ending>` (`E_NOENT` when none is made), `E_INVAL` for another key.
    pub fn read(&self, key: &[u8]) -> Result<Vec<u8>, i64> {
        match key {
            b"keyboard_layout" => {
                return Ok(format!("keyboard_layout={}\n", self.input.layout.name()).into_bytes());
            }
            b"key_repeat_delay_ms" => {
                return Ok(
                    format!("key_repeat_delay_ms={}\n", self.input.repeat_delay).into_bytes()
                );
            }
            b"key_repeat_rate" => {
                return Ok(format!("key_repeat_rate={}\n", self.input.repeat_rate).into_bytes());
            }
            b"pointer_speed_percent" => {
                return Ok(
                    format!("pointer_speed_percent={}\n", self.input.pointer_speed).into_bytes(),
                );
            }
            b"" => return Ok(text(self.offset).into_bytes()),
            b"theme" => return Ok(format!("theme={}\n", self.theme.name()).into_bytes()),
            b"accent" => return Ok(format!("accent={}\n", self.accent.name()).into_bytes()),
            _ => {}
        }
        // GUI55: `key.<name>`, or `keys.<n>` for the nth row that is not fixed.
        if let Some(name) = key.strip_prefix(b"key.") {
            let row = Bindings::row(name).ok_or(E_INVAL)?;
            return Ok(Bindings::text(row, self.keys.key(row)));
        }
        if let Some(n) = key.strip_prefix(b"keys.") {
            let n: usize = core::str::from_utf8(n)
                .ok()
                .and_then(|n| n.parse().ok())
                .ok_or(E_INVAL)?;
            let row = (0..crate::win::KEY_ROWS)
                .filter(|&r| !Bindings::fixed(r))
                .nth(n)
                .ok_or(E_NOENT)?;
            return Ok(Bindings::text(row, self.keys.key(row)));
        }
        let e = key.strip_prefix(b"open.").filter(|e| app::ending_ok(e));
        let e = e.ok_or(E_INVAL)?;
        let a = self.choice(e).ok_or(E_NOENT)?;
        Ok(choice_line(e, a))
    }

    /// Keep the shared file writable by the previous AD19 slot.
    pub fn encode(&self) -> Vec<u8> {
        let mut f = HEADER.to_vec();
        for (e, a) in &self.choices {
            f.extend_from_slice(&choice_line(e, a));
        }
        f.extend_from_slice(text(self.offset).as_bytes());
        f
    }

    pub fn appearance(&self) -> Vec<u8> {
        [
            APPEARANCE_HEADER,
            self.theme.name().as_bytes(),
            b"\naccent=",
            self.accent.name().as_bytes(),
            b"\n",
        ]
        .concat()
    }

    pub fn encode_input(&self) -> Result<Vec<u8>, i64> {
        let mut file = INPUT_HEADER.to_vec();
        for key in INPUT_KEYS {
            file.extend(self.read(key)?);
        }
        Ok(file)
    }

    pub fn encode_keys(&self) -> Vec<u8> {
        keys_file(&self.keys)
    }

    /// Takes the global keys of a file with the header and at most `FILE_MAX` bytes; a cut,
    /// unknown or conflicting line leaves its key at the default (`Bindings::load`).
    pub fn load_keys(&mut self, file: &[u8]) {
        if file.len() <= FILE_MAX
            && let Some(body) = file.strip_prefix(KEYS_HEADER)
        {
            self.keys = Bindings::load(body);
        }
    }

    /// Require all four rows in order before publishing any input value.
    pub fn load_input(&mut self, file: &[u8]) {
        let Some(body) = file.strip_prefix(INPUT_HEADER) else {
            return;
        };
        let mut lines = body.split_inclusive(|&b| b == b'\n');
        let mut next = Settings::default();
        for key in INPUT_KEYS {
            let Some(line) = lines.next() else { return };
            if !line.ends_with(b"\n")
                || !line.strip_prefix(key).is_some_and(|v| v.starts_with(b"="))
            {
                return;
            }
            if change(line).and_then(|c| next.apply(c)).is_err() {
                return;
            }
        }
        if lines.next().is_none() {
            self.input = next.input;
        }
    }

    /// A complete pair overrides any experimental inline values. Never
    /// take a partial pair from a truncated or structurally invalid file.
    pub fn load_appearance(&mut self, file: &[u8]) {
        let Some(body) = file
            .strip_prefix(APPEARANCE_HEADER)
            .and_then(|b| b.strip_suffix(b"\n"))
        else {
            return;
        };
        let mut lines = body.split(|&b| b == b'\n');
        if let (Some(t), Some(a), None) = (lines.next(), lines.next(), lines.next())
            && let Some(a) = a.strip_prefix(b"accent=")
        {
            self.theme = Theme::from_name(t).unwrap_or_default();
            self.accent = Accent::from_name(a).unwrap_or_default();
        }
    }
}

fn keys_file(keys: &Bindings) -> Vec<u8> {
    [KEYS_HEADER, &keys.encode()].concat()
}

fn choice_line(e: &[u8], a: &[u8]) -> Vec<u8> {
    [b"open.", e, b"=", a, b"\n"].concat()
}

/// Reads call 57's line: input, theme or accent by name, `utc_offset_minutes=<n>` as `parse`,
/// or `open.<ending>=<app>`, the
/// ending `app::ending_ok` and the application `app::name`, or empty to clear the choice. An
/// optional LF or CRLF ends it. `E_LIMIT` past `SETTINGS_MAX` bytes, `E_INVAL` otherwise.
pub fn change(line: &[u8]) -> Result<Change, i64> {
    if line.len() > SETTINGS_MAX {
        return Err(E_LIMIT);
    }
    let bare = line
        .strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\n"))
        .unwrap_or(line);
    if let Some(v) = bare.strip_prefix(b"theme=") {
        return Theme::from_name(v).map(Change::Theme).ok_or(E_INVAL);
    }
    if let Some(v) = bare.strip_prefix(b"accent=") {
        return Accent::from_name(v).map(Change::Accent).ok_or(E_INVAL);
    }
    if let Some(v) = bare.strip_prefix(b"keyboard_layout=") {
        return Layout::from_name(v).map(Change::Layout).ok_or(E_INVAL);
    }
    if bare == b"keys=default" {
        return Ok(Change::KeysDefault);
    }
    if bare.starts_with(b"key.") {
        return Bindings::line(bare).map(|(row, key)| Change::Key(row, key));
    }
    let number = |v: &[u8]| core::str::from_utf8(v).ok()?.parse::<u16>().ok();
    if let Some(v) = bare.strip_prefix(b"key_repeat_delay_ms=") {
        return number(v)
            .filter(|n| matches!(n, 250 | 500 | 750 | 1000))
            .map(Change::RepeatDelay)
            .ok_or(E_INVAL);
    }
    if let Some(v) = bare.strip_prefix(b"key_repeat_rate=") {
        return number(v)
            .filter(|n| (2..=30).contains(n))
            .map(|n| Change::RepeatRate(n as u8))
            .ok_or(E_INVAL);
    }
    if let Some(v) = bare.strip_prefix(b"pointer_speed_percent=") {
        return number(v)
            .filter(|n| (25..=400).contains(n))
            .map(Change::PointerSpeed)
            .ok_or(E_INVAL);
    }
    let Some(rest) = bare.strip_prefix(b"open.") else {
        return parse(line).map(Change::Offset);
    };
    let eq = rest.iter().position(|&c| c == b'=').ok_or(E_INVAL)?;
    let (e, a) = (&rest[..eq], &rest[eq + 1..]);
    if !app::ending_ok(e) {
        return Err(E_INVAL);
    }
    if a.is_empty() {
        return Ok(Change::Open(e.to_vec(), None));
    }
    app::name(a)?;
    Ok(Change::Open(e.to_vec(), Some(a.to_vec())))
}

/// A versioned file has the header, up to `CHOICES_MAX`
/// choices sorted by ending and the offset last. Each line ends in LF. Invalid structure
/// or excess size selects all defaults. A GUI16 file supplies only the offset.
pub fn load(file: &[u8]) -> Settings {
    if file.len() > FILE_MAX {
        return Settings::default();
    }
    if let Some(rest) = file.strip_prefix(HEADER) {
        return versioned(rest).unwrap_or_default();
    }
    Settings {
        offset: legacy(file),
        ..Settings::default()
    }
}

fn versioned(rest: &[u8]) -> Option<Settings> {
    // The offset line comes last and ends in LF, so no proper prefix of a file reads as other
    // settings: a cut inside a line lacks its LF, a cut between lines the offset.
    let body = rest.strip_suffix(b"\n")?;
    let (choices, last) = match body.iter().rposition(|&b| b == b'\n') {
        Some(i) => (&rest[..=i], &rest[i + 1..]),
        None => (&rest[..0], rest),
    };
    let mut s = Settings {
        offset: parse(last).ok()?,
        ..Settings::default()
    };
    // Read-only compatibility for experimental combined files.
    let mut lines = choices.split_inclusive(|&b| b == b'\n').peekable();
    // Unknown names fall back independently. Duplicates or misplaced keys
    // reach the strict choice parser below and invalidate the whole file.
    if let Some(l) = lines.next_if(|l| l.starts_with(b"theme=")) {
        s.theme = Theme::from_name(&l[6..l.len() - 1]).unwrap_or_default();
    }
    if let Some(l) = lines.next_if(|l| l.starts_with(b"accent=")) {
        s.accent = Accent::from_name(&l[7..l.len() - 1]).unwrap_or_default();
    }
    for l in lines {
        let Ok(Change::Open(e, Some(a))) = change(l) else {
            return None;
        };
        let ordered = s.choices.last().is_none_or(|(p, _)| *p < e);
        if !ordered || s.choices.len() == CHOICES_MAX {
            return None;
        }
        s.choices.push((e, a));
    }
    Some(s)
}

fn legacy(file: &[u8]) -> i16 {
    // Legacy GUI16 files may contain unrelated keys. A version marker
    // must never fall through to this more permissive lookup.
    let mut offset = None;
    for raw in file.split_inclusive(|&b| b == b'\n') {
        let line = raw.trim_ascii();
        if line.is_empty() {
            continue;
        }
        let Some(eq) = line.iter().position(|&b| b == b'=') else {
            return 0;
        };
        match &line[..eq] {
            b"" | b"settings" => return 0,
            b"utc_offset_minutes" => {
                if offset.is_some() || raw.len() > OFFSET_MAX {
                    return 0;
                }
                offset = Some(crate::date::utc_offset(line));
            }
            _ => {}
        }
    }
    offset.unwrap_or_default()
}

pub fn parse(line: &[u8]) -> Result<i16, i64> {
    if line.len() > OFFSET_MAX {
        return Err(E_LIMIT);
    }
    let line = line
        .strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\n"))
        .unwrap_or(line);
    let value = line.strip_prefix(b"utc_offset_minutes=").ok_or(E_INVAL)?;
    core::str::from_utf8(value)
        .ok()
        .and_then(|v| v.parse::<i16>().ok())
        .filter(|v| (-720..=840).contains(v))
        .ok_or(E_INVAL)
}

pub fn text(offset: i16) -> alloc::string::String {
    format!("utc_offset_minutes={offset}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(file: &[u8]) -> i16 {
        super::load(file).offset
    }

    fn encode(offset: i16) -> Vec<u8> {
        let s = Settings {
            offset,
            ..Settings::default()
        };
        s.encode()
    }

    fn open(e: &str, a: Option<&str>) -> Change {
        Change::Open(e.into(), a.map(Into::into))
    }

    #[test]
    fn choice_lines() {
        assert_eq!(change(b"open.txt=Pad"), Ok(open("txt", Some("Pad"))));
        assert_eq!(change(b"open.txt=Pad\r\n"), Ok(open("txt", Some("Pad"))));
        assert_eq!(change(b"open.md=\n"), Ok(open("md", None)));
        assert_eq!(change(b"utc_offset_minutes=60\n"), Ok(Change::Offset(60)));
        let longest = [b"open.12345678=", &[b'A'; app::NAME_MAX][..], b"\r\n"].concat();
        assert_eq!(longest.len(), 53);
        assert!(change(&longest).is_ok());
        for bad in [
            &b"open.TXT=Pad"[..],
            b"open.=Pad",
            b"open.txt",
            b"open.123456789=Pad",
            b"open.txt=../Pad",
            b"open.txt=Pad Two",
            b"open.txt=Pad.Z",
            b"open.t.x=Pad",
            b"open.txt=Pad\n\n",
            b"Open.txt=Pad",
            b"utc_offset_minutes=000000000000000060",
        ] {
            let r = change(bad);
            assert!(matches!(r, Err(E_INVAL) | Err(E_LIMIT)), "{bad:?} {r:?}");
        }
        assert_eq!(change(&[b'o'; SETTINGS_MAX + 1]), Err(E_LIMIT));
    }

    #[test]
    fn choices_apply_and_read() {
        let mut s = Settings::default();
        assert_eq!(s.read(b"open.txt"), Err(E_NOENT));
        assert_eq!(s.apply(open("txt", Some("Pad"))), Ok(true));
        assert_eq!(s.apply(open("txt", Some("Pad"))), Ok(false));
        assert_eq!(s.apply(open("md", Some("Edit"))), Ok(true));
        assert_eq!(s.choice(b"txt"), Some(&b"Pad"[..]));
        assert_eq!(s.read(b"open.txt"), Ok(b"open.txt=Pad\n".to_vec()));
        assert_eq!(s.read(b""), Ok(b"utc_offset_minutes=0\n".to_vec()));
        for bad in [
            &b"open.TXT"[..],
            b"open.",
            b"utc_offset_minutes",
            b"open.txt=",
        ] {
            assert_eq!(s.read(bad), Err(E_INVAL));
        }
        assert_eq!(s.apply(open("txt", Some("View"))), Ok(true));
        assert_eq!(s.apply(Change::Offset(60)), Ok(true));
        assert_eq!(s.apply(Change::Offset(60)), Ok(false));
        let file = s.encode();
        assert_eq!(
            file,
            b"settings=1\nopen.md=Edit\nopen.txt=View\nutc_offset_minutes=60\n"
        );
        assert_eq!(super::load(&file), s);
        // Clearing: once a change, then none.
        assert_eq!(s.apply(open("txt", None)), Ok(true));
        assert_eq!(s.apply(open("txt", None)), Ok(false));
        assert_eq!(s.choice(b"txt"), None);
        assert_eq!(s.choice(b"md"), Some(&b"Edit"[..]));
    }

    #[test]
    fn choices_bound_and_one_block() {
        let mut s = Settings {
            offset: -720,
            ..Settings::default()
        };
        let app = "A".repeat(app::NAME_MAX);
        for i in 0..CHOICES_MAX {
            let e = format!("{i:08}");
            assert_eq!(s.apply(open(&e, Some(&app))), Ok(true));
        }
        let before = s.clone();
        assert_eq!(s.apply(open("zz", Some("Pad"))), Err(E_LIMIT));
        assert_eq!(s, before);
        let file = s.encode();
        assert!(file.len() <= BLOCK, "{}", file.len());
        assert_eq!(super::load(&file), s);
        let mut full = s.clone();
        for line in [
            &b"keyboard_layout=us-intl\n"[..],
            b"key_repeat_delay_ms=1000\n",
            b"key_repeat_rate=30\n",
            b"pointer_speed_percent=400\n",
            b"theme=high-contrast\n",
            b"accent=purple\n",
        ] {
            let key = line.split(|&b| b == b'=').next().unwrap();
            assert_eq!(full.apply(change(line).unwrap()), Ok(true));
            assert_eq!(full.apply(change(line).unwrap()), Ok(false));
            assert_eq!(full.read(key).unwrap(), line);
        }
        assert_eq!(full.read(b"").unwrap(), b"utc_offset_minutes=-720\n");
        assert_eq!(full.read(b"utc_offset_minutes"), Err(E_INVAL));
        assert_eq!(full.encode(), file);
        let input = full.encode_input().unwrap();
        assert!(input.len() <= BLOCK && full.appearance().len() <= BLOCK);
        assert!(file.len() + input.len() - INPUT_HEADER.len() > BLOCK);
        let mut restored = super::load(&file);
        restored.load_appearance(&full.appearance());
        let baseline = restored.clone();
        for n in 0..input.len() {
            restored.load_input(&input[..n]);
            assert_eq!(restored, baseline, "{n}");
        }
        restored.load_input(&[&input[..], b"keyboard_layout=de\n"].concat());
        assert_eq!(restored, baseline);
        restored.load_input(&input);
        assert_eq!(restored, full);
        assert_eq!(restored.apply(Change::Offset(330)), Ok(true));
        assert_eq!(restored.encode_input().unwrap(), input);
        assert_eq!(restored.appearance(), full.appearance());
        // No proper prefix of the file is settings, nor one with a choice too many.
        for n in 0..file.len() {
            assert_eq!(super::load(&file[..n]), Settings::default(), "{n}");
        }
        assert_eq!(s.apply(open("00000000", Some("Pad"))), Ok(true));
        let at = file.len() - text(-720).len();
        let extra = [&file[..at], b"open.zz=Pad\n", &file[at..]].concat();
        assert_eq!(super::load(&extra), Settings::default());
    }

    #[test]
    fn appearance_preserves_choices_and_legacy_read() {
        let mut s = super::load(b"settings=1\nopen.md=Edit\nutc_offset_minutes=60\n");
        let original = s.encode();
        for line in [&b"theme=light\r\n"[..], b"accent=green"] {
            assert_eq!(change(line).and_then(|c| s.apply(c)), Ok(true));
            assert_eq!(change(line).and_then(|c| s.apply(c)), Ok(false));
        }
        assert_eq!(s.encode(), original);
        assert_eq!(s.appearance(), b"appearance=1\ntheme=light\naccent=green\n");
        assert_eq!(s.read(b""), Ok(b"utc_offset_minutes=60\n".to_vec()));
        assert_eq!(s.read(b"theme"), Ok(b"theme=light\n".to_vec()));
        assert_eq!(s.read(b"accent"), Ok(b"accent=green\n".to_vec()));
        assert_eq!(s.apply(Change::Theme(Theme::Dark)), Ok(true));
        assert_eq!(s.apply(Change::Accent(Accent::Blue)), Ok(true));
        assert_eq!(s.encode(), original);
        let fallback = super::load(
            b"settings=1\ntheme=unknown\naccent=green\nopen.md=Edit\nutc_offset_minutes=60\n",
        );
        assert_eq!(
            fallback,
            Settings {
                accent: Accent::Green,
                ..s
            }
        );
        for bad in [
            &b"accent=green\ntheme=light\n"[..],
            b"theme=light\ntheme=dark\n",
            b"open.md=Edit\naccent=green\n",
        ] {
            assert_eq!(
                super::load(&[HEADER, bad, b"utc_offset_minutes=60\n"].concat()),
                Settings::default()
            );
        }
    }

    #[test]
    fn rollback_and_combined_file_protection() {
        let old = b"settings=1\nopen.txt=Edit\nutc_offset_minutes=330\n";
        let mut s = super::load(old);
        assert!(!combined(old));
        for t in Theme::ALL {
            for a in Accent::ALL {
                s.theme = t;
                s.accent = a;
                let appearance = s.appearance();
                assert!(appearance.len() <= BLOCK);
                assert_eq!(s.encode(), old);
                for n in 0..appearance.len() {
                    let mut partial = super::load(old);
                    partial.load_appearance(&appearance[..n]);
                    assert_eq!(partial, super::load(old));
                }
                let mut back = super::load(b"settings=1\nopen.txt=Edit\nutc_offset_minutes=-60\n");
                back.load_appearance(&appearance);
                assert_eq!((back.theme, back.accent, back.offset), (t, a, -60));
                assert_eq!(back.choice(b"txt"), Some(&b"Edit"[..]));
            }
        }
        for key in [&b"theme=light\n"[..], b"accent=green\n"] {
            let file = [HEADER, key, &old[HEADER.len()..]].concat();
            assert!(combined(&file[..18]));
            let parsed = super::load(&file);
            assert_eq!(parsed.offset, 330);
            assert_eq!(parsed.choice(b"txt"), Some(&b"Edit"[..]));
        }
    }

    #[test]
    fn versioned_choices_strict() {
        let ok = b"settings=1\nopen.md=Edit\nutc_offset_minutes=60\n";
        assert_eq!(super::load(ok).choice(b"md"), Some(&b"Edit"[..]));
        for bad in [
            // after the offset, out of order, repeated, cleared, or malformed
            &b"settings=1\nutc_offset_minutes=60\nopen.md=Edit\n"[..],
            b"settings=1\nopen.txt=Pad\nopen.md=Edit\nutc_offset_minutes=60\n",
            b"settings=1\nopen.md=Edit\nopen.md=Pad\nutc_offset_minutes=60\n",
            b"settings=1\nopen.md=\nutc_offset_minutes=60\n",
            b"settings=1\nopen.MD=Edit\nutc_offset_minutes=60\n",
            b"settings=1\nother=1\nutc_offset_minutes=60\n",
            b"settings=1\n\nutc_offset_minutes=60\n",
        ] {
            assert_eq!(super::load(bad), Settings::default(), "{bad:?}");
        }
        // GUI16 files keep only their offset.
        let legacy = super::load(b"open.md=Edit\nutc_offset_minutes=60\n");
        assert_eq!((legacy.offset, legacy.choice(b"md")), (60, None));
    }

    #[test]
    fn root_growth_admission() {
        let required = journal_blocks(24, 0);
        assert_eq!(required, crate::journal::capacity(37));
        assert!(required > crate::journal::capacity(36));
        assert_eq!(journal_blocks(1, 48 << 20), 36);
    }

    #[test]
    fn gui16_multiline() {
        let file = b"other=x\nutc_offset_minutes=+345\r\n";
        assert_eq!(crate::date::utc_offset(file), 345);
        assert_eq!(load(file), 345);
        assert_eq!(parse(file), Err(E_LIMIT));
        assert_eq!(load(b"a=1\nutc_offset_minutes=60\nb=2"), 60);
        assert_eq!(load(b"other=x\r\n utc_offset_minutes=-720\t"), -720);
        assert_eq!(load(b"other=x\nutc_offset_minutes=841\n"), 0);
        assert_eq!(
            load(b"utc_offset_minutes=60\nx=1\nutc_offset_minutes=30"),
            0
        );
        assert_eq!(load(b"settings=1\na=1\nutc_offset_minutes=60\n"), 0);
        assert_eq!(parse(b"a=1\nutc_offset_minutes=60"), Err(E_INVAL));
        let mut full = b"utc_offset_minutes=60\nother=".to_vec();
        full.resize(FILE_MAX, b'x');
        assert_eq!(load(&full), 60);
        full.push(b'x');
        assert_eq!(load(&full), 0);
    }

    #[test]
    fn release_includes_unaligned_first_block() {
        for (size, expected) in [
            (0, 0),
            (1, 1),
            (512, 1),
            (513, 2),
            (4097 * 512, 2),
            (4097 * 512 + 1, 3),
            (48 << 20, 25),
        ] {
            assert_eq!(bitmap_blocks((size as usize).div_ceil(BLOCK)), expected);
        }
    }

    #[test]
    fn gui16_control() {
        assert_eq!(super::load(b"utc_offset_minutes=780").offset, 780);
    }

    #[test]
    fn legacy_whitespace() {
        assert_eq!(load(b" \tutc_offset_minutes=+345 \r\n"), 345);
        assert_eq!(load(b"\tutc_offset_minutes=-720\t"), -720);
        assert_eq!(load(b"  utc_offset_minutes=60             "), 0);
        assert_eq!(load(b" utc_offset_minutes=60\n x"), 0);
        assert_eq!(load(b"settings=1\n utc_offset_minutes=60\n"), 0);
        assert_eq!(parse(b" utc_offset_minutes=60 "), Err(E_INVAL));
    }

    #[test]
    fn reject_duplicate() {
        assert_eq!(
            super::load(b"utc_offset_minutes=780\nutc_offset_minutes=1").offset,
            0
        );
    }

    #[test]
    fn bounds_and_round_trip() {
        let longest = b"utc_offset_minutes=000000000840\n";
        assert_eq!(longest.len(), OFFSET_MAX);
        assert_eq!(parse(longest), Ok(840));
        assert_eq!(load(b""), 0);
        assert_eq!(load(b"settings=2\nutc_offset_minutes=60\n"), 0);
        assert_eq!(load(b"utc_offset_minutes=60\nx"), 0);
        for v in [-720, 840, 345, 0] {
            let file = encode(v);
            assert_eq!(load(&file), v);
            for n in 0..file.len() {
                assert_eq!(load(&file[..n]), 0);
            }
        }
        let extra = b"utc_offset_minutes=2\nunknown=3";
        assert_eq!(parse(extra), Err(E_INVAL));
        assert_eq!(load(extra), 2);
        for v in ["-721", "841", "", "9x", "32768", "1\0"] {
            let line = format!("utc_offset_minutes={v}");
            assert_eq!(parse(line.as_bytes()), Err(E_INVAL));
            assert_eq!(load(line.as_bytes()), 0);
        }
        assert_eq!(parse(&[0; OFFSET_MAX + 1]), Err(E_LIMIT));
        assert_eq!(parse(b"utc_offset_minutes=+60\r\n"), Ok(60));
    }

    /// GUI55: call 57 sets, resets and refuses global keys; Keys.TXT keeps them in one block
    /// and a bad file leaves the defaults.
    #[test]
    fn gui55_keys() {
        use crate::sys::E_EXIST;
        let mut s = Settings::default();
        let set = |s: &mut Settings, l: &[u8]| change(l).and_then(|c| s.apply(c));
        assert_eq!(s.read(b"key.keys").unwrap(), b"key.keys=Super+K\n");
        assert_eq!(set(&mut s, b"key.keys=Super+J\n"), Ok(true));
        assert_eq!(set(&mut s, b"key.close=Super+J"), Err(E_EXIST));
        for bad in [
            &b"key.close=Ctrl+C"[..],
            b"key.next=Super+N",
            b"key.nope=Super+N",
            b"key.close=Super+",
            b"key.close",
            b"keys=defaults",
        ] {
            assert_eq!(set(&mut s, bad), Err(E_INVAL), "{bad:?}");
        }
        assert_eq!(s.read(b"key.keys").unwrap(), b"key.keys=Super+J\n");
        assert_eq!(s.read(b"key.nope"), Err(E_INVAL));
        // keys.<n> lists the rows that are not fixed: Alt+Tab and Alt+Shift+Tab are skipped.
        assert_eq!(s.read(b"keys.3").unwrap(), b"key.move_left=Alt+Left\n");
        assert_eq!(s.read(b"keys.24").unwrap(), b"key.agent=Super+A\n");
        for (i, expected) in [
            "key.workspace1=Super+1\n",
            "key.workspace2=Super+2\n",
            "key.workspace3=Super+3\n",
            "key.workspace4=Super+4\n",
            "key.send_to1=Super+Shift+1\n",
            "key.send_to2=Super+Shift+2\n",
            "key.send_to3=Super+Shift+3\n",
            "key.send_to4=Super+Shift+4\n",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(
                s.read(format!("keys.{}", 25 + i).as_bytes()).unwrap(),
                expected.as_bytes()
            );
        }
        assert_eq!(s.read(b"keys.33"), Err(E_NOENT));
        let mut upgraded = Settings::default();
        let old = b"keys=1\nkey.close=Super+2\n";
        upgraded.load_keys(old);
        assert_eq!(upgraded.read(b"key.close").unwrap(), b"key.close=Super+2\n");
        assert_eq!(
            upgraded.read(b"keys.26").unwrap(),
            b"key.workspace2=Unbound\n"
        );
        assert_eq!(upgraded.encode_keys(), old);
        assert_eq!(set(&mut upgraded, b"key.workspace2="), Err(E_EXIST));
        assert_eq!(set(&mut upgraded, b"key.workspace2=Super+X"), Ok(true));
        let mut again = Settings::default();
        again.load_keys(&upgraded.encode_keys());
        assert_eq!(again.keys, upgraded.keys);
        assert_eq!(s.read(b"keys.x"), Err(E_INVAL));
        let file = s.encode_keys();
        assert_eq!(file, b"keys=1\nkey.keys=Super+J\n");
        let mut back = Settings::default();
        back.load_keys(&file);
        assert_eq!(back.keys, s.keys);
        // No header, or past FILE_MAX: all defaults.
        for bad in [
            &file[1..],
            &[&file[..], &[b'\n'; FILE_MAX][..]].concat()[..],
        ] {
            let mut back = Settings::default();
            back.load_keys(bad);
            assert_eq!(back.keys, Bindings::default());
        }
        assert_eq!(set(&mut s, b"keys=default\r\n"), Ok(true));
        assert_eq!(set(&mut s, b"keys=default"), Ok(false));
        assert_eq!(s.encode_keys(), b"keys=1\n");
        // Each change keeps the file in one block; the one past it is refused and changes nothing.
        let mut refused = 0;
        for (i, name) in crate::win::KEY_NAMES.iter().enumerate() {
            let line = [
                b"key.",
                *name,
                b"=Super+Ctrl+Alt+",
                &[b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"[i]],
            ]
            .concat();
            let before = s.clone();
            match set(&mut s, &line) {
                Ok(true) => {}
                Err(E_LIMIT) => {
                    refused += 1;
                    assert_eq!(s, before);
                }
                r => assert_eq!(r, Err(E_INVAL), "{line:?}"), // Alt+Tab and Alt+Shift+Tab
            }
            assert!(s.encode_keys().len() <= BLOCK);
        }
        assert!(refused > 0);
        // A reset needs no room.
        assert_eq!(set(&mut s, b"key.launcher="), Ok(true));
    }
}
