//! The panel's pinned applications and recent projects (GUI56, docs/AD12-Shell.md#pins-and-recent-projects-gui56),
//! kept in two files of the settings store (GUI28) on drive C. The desk changes them from the
//! user's presses and keys; the kernel writes the file that changed and reads both at start-up.
//!
//! Invariant: at most `PINS_MAX` pins, each an application name (`app::name`) once; at most
//! `RECENT_MAX` recent entries, most recent first, each an application and a path of the file
//! service (`app::path`), one entry per project (the path's first component). Each file stays
//! within one block, which `settings::journal_blocks` counts.
use crate::app;
use crate::sys::E_LIMIT;
use alloc::vec::Vec;

pub const PINS: &[u8] = b"C:/Modern/Pins.TXT";
pub const RECENT: &[u8] = b"C:/Modern/Recent.TXT";
const PINS_HEADER: &[u8] = b"pins=1\n";
const RECENT_HEADER: &[u8] = b"recent=1\n";
/// Pins at most: each line is `pin=`, a name of up to 37 bytes and LF, 42 bytes.
pub const PINS_MAX: usize = 8;
/// Recent projects at most: each line is `recent.`, a name, `=`, a path of up to 75 bytes
/// and LF, 121 bytes, so four and the header fit one block of 512 bytes.
pub const RECENT_MAX: usize = 4;

/// The pins and the recent projects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Panel {
    pins: Vec<Vec<u8>>,
    recent: Vec<(Vec<u8>, Vec<u8>)>,
}

/// A path's project: its first component.
pub fn project(path: &[u8]) -> &[u8] {
    path.split(|&c| c == b'/').next().unwrap_or(path)
}

impl Panel {
    pub fn pins(&self) -> &[Vec<u8>] {
        &self.pins
    }

    /// The recent entries as (application, path), most recent first.
    pub fn recent(&self) -> &[(Vec<u8>, Vec<u8>)] {
        &self.recent
    }

    /// Pins `app` last; `Ok(false)` when it is pinned already. `E_INVAL` for a name the
    /// service refuses, `E_LIMIT` at `PINS_MAX`; neither changes anything.
    pub fn pin(&mut self, app: &[u8]) -> Result<bool, i64> {
        app::name(app)?;
        if self.pins.iter().any(|p| p == app) {
            return Ok(false);
        }
        if self.pins.len() == PINS_MAX {
            return Err(E_LIMIT);
        }
        self.pins.push(app.to_vec());
        Ok(true)
    }

    /// Whether `app` was pinned. Its running windows stay, as ordinary tasks.
    pub fn unpin(&mut self, app: &[u8]) -> bool {
        let before = self.pins.len();
        self.pins.retain(|p| p != app);
        self.pins.len() != before
    }

    /// Moves the pin of `app` one place left or right. Named rather than indexed, so a menu
    /// opened before another change cannot move the wrong pin; false when `app` is no longer
    /// pinned or already at that end.
    pub fn move_pin(&mut self, app: &[u8], right: bool) -> bool {
        let Some(i) = self.pins.iter().position(|p| p == app) else {
            return false;
        };
        let j = if right { i + 1 } else { i.wrapping_sub(1) };
        if j >= self.pins.len() {
            return false;
        }
        self.pins.swap(i, j);
        true
    }

    /// Records that `app` opened `path`: first in the list, replacing the entry of the same
    /// project, the oldest dropped past `RECENT_MAX`. False, and nothing changes, for an
    /// entry the service refuses.
    pub fn record(&mut self, app: &[u8], path: &[u8]) -> bool {
        if app::name(app).is_err() || app::path(path).is_err() {
            return false;
        }
        let entry = (app.to_vec(), path.to_vec());
        if self.recent.first() == Some(&entry) {
            return false;
        }
        self.recent.retain(|(_, p)| project(p) != project(path));
        self.recent.insert(0, entry);
        self.recent.truncate(RECENT_MAX);
        true
    }

    /// Whether there was a recent entry.
    pub fn clear_recent(&mut self) -> bool {
        let had = !self.recent.is_empty();
        self.recent.clear();
        had
    }

    /// Drops the pins and recent entries of applications not in `installed`: (pins changed,
    /// recent changed).
    pub fn retain(&mut self, installed: &[Vec<u8>]) -> (bool, bool) {
        let (p, r) = (self.pins.len(), self.recent.len());
        self.pins.retain(|a| installed.contains(a));
        self.recent.retain(|(a, _)| installed.contains(a));
        (self.pins.len() != p, self.recent.len() != r)
    }

    pub fn encode_pins(&self) -> Vec<u8> {
        let mut f = PINS_HEADER.to_vec();
        for p in &self.pins {
            f.extend_from_slice(&[b"pin=", &p[..], b"\n"].concat());
        }
        f
    }

    pub fn encode_recent(&self) -> Vec<u8> {
        let mut f = RECENT_HEADER.to_vec();
        for (a, p) in &self.recent {
            f.extend_from_slice(&[b"recent.", &a[..], b"=", &p[..], b"\n"].concat());
        }
        f
    }

    /// Takes the pins of a file with the header and at most `settings::FILE_MAX` bytes, else
    /// none. Lines without LF, unknown, invalid or repeated lines and those past `PINS_MAX`
    /// are ignored.
    pub fn load_pins(&mut self, file: &[u8]) {
        self.pins.clear();
        for line in lines(file, PINS_HEADER) {
            if let Some(name) = line.strip_prefix(b"pin=") {
                let _ = self.pin(name);
            }
        }
    }

    /// Takes the recent entries as `load_pins` takes pins, in the file's order.
    pub fn load_recent(&mut self, file: &[u8]) {
        self.recent.clear();
        for line in lines(file, RECENT_HEADER) {
            let Some(rest) = line.strip_prefix(b"recent.") else {
                continue;
            };
            let Some(eq) = rest.iter().position(|&c| c == b'=') else {
                continue;
            };
            let (a, p) = (&rest[..eq], &rest[eq + 1..]);
            let known = self.recent.iter().any(|(_, q)| project(q) == project(p));
            if self.recent.len() < RECENT_MAX
                && !known
                && app::name(a).is_ok()
                && app::path(p).is_ok()
            {
                self.recent.push((a.to_vec(), p.to_vec()));
            }
        }
    }
}

/// The complete lines after `header`, without their LF; none for a file without it or past
/// `settings::FILE_MAX`.
fn lines<'a>(file: &'a [u8], header: &[u8]) -> impl Iterator<Item = &'a [u8]> {
    let body = file
        .strip_prefix(header)
        .filter(|_| file.len() <= crate::settings::FILE_MAX)
        .unwrap_or_default();
    body.split_inclusive(|&c| c == b'\n')
        .filter_map(|l| l.strip_suffix(b"\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::E_INVAL;
    use alloc::vec;

    fn v(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }

    #[test]
    fn pin_bound_order_and_stale_move() {
        let mut p = Panel::default();
        assert_eq!(p.pin(b"Edit"), Ok(true));
        assert_eq!(p.pin(b"Edit"), Ok(false));
        assert_eq!(p.pin(b"bad name"), Err(E_INVAL));
        assert_eq!(p.pin(b""), Err(E_INVAL));
        for i in 1..PINS_MAX {
            assert_eq!(p.pin(alloc::format!("A{i}").as_bytes()), Ok(true));
        }
        let full = p.clone();
        assert_eq!(p.pin(b"Term"), Err(E_LIMIT));
        assert_eq!(p, full, "a refused pin changes nothing");
        assert!(p.move_pin(b"A1", false));
        assert_eq!(&p.pins()[..2], [v("A1"), v("Edit")]);
        assert!(!p.move_pin(b"A1", false), "already first");
        assert!(!p.move_pin(b"A7", true), "already last");
        assert!(p.unpin(b"A1"));
        assert!(!p.move_pin(b"A1", true), "a stale menu moves nothing");
        assert!(!p.unpin(b"A1"));
        assert_eq!(p.pins().len(), PINS_MAX - 1);
    }

    #[test]
    fn recent_bound_project_and_clear() {
        let mut p = Panel::default();
        assert!(p.record(b"Edit", b"w/a.txt"));
        assert!(!p.record(b"Edit", b"w/a.txt"), "already first");
        assert!(p.record(b"Pad", b"w/b.txt"), "same project replaces");
        assert_eq!(p.recent(), [(v("Pad"), v("w/b.txt"))]);
        assert!(!p.record(b"Edit", b"/abs.txt"), "no project");
        for i in 0..RECENT_MAX + 2 {
            p.record(b"Edit", alloc::format!("p{i}/x.rs").as_bytes());
        }
        assert_eq!(p.recent().len(), RECENT_MAX);
        assert_eq!(p.recent()[0].1, v("p5/x.rs"), "most recent first");
        assert_eq!(p.recent()[RECENT_MAX - 1].1, v("p2/x.rs"), "oldest dropped");
        assert!(!p.record(b"no such", b"w/a.txt"));
        assert!(p.clear_recent());
        assert!(!p.clear_recent());
        assert!(p.recent().is_empty());
    }

    #[test]
    fn removed_application_leaves_nothing() {
        let mut p = Panel::default();
        p.pin(b"Edit").ok();
        p.pin(b"Term").ok();
        p.record(b"Edit", b"w/a.txt");
        p.record(b"Term", b"v/b.txt");
        assert_eq!(p.retain(&[v("Term"), v("Files")]), (true, true));
        assert_eq!(p.pins(), [v("Term")]);
        assert_eq!(p.recent(), [(v("Term"), v("v/b.txt"))]);
        assert_eq!(
            p.retain(&[v("Term")]),
            (false, false),
            "control: nothing to drop"
        );
    }

    #[test]
    fn files_round_trip_and_fit_one_block() {
        let mut p = Panel::default();
        let long = |c: u8, n: usize| vec![c; n];
        for i in 0..PINS_MAX {
            let mut name = long(b'a', crate::app::NAME_MAX - 1);
            name.push(b'0' + i as u8);
            p.pin(&name).unwrap_or_default();
        }
        for i in 0..RECENT_MAX {
            let mut path = long(b'p', crate::app::NAME_MAX - 1);
            path.push(b'0' + i as u8);
            path.push(b'/');
            path.extend(long(b'f', crate::app::NAME_MAX));
            assert!(p.record(&long(b'E', crate::app::NAME_MAX), &path));
        }
        let (pins, recent) = (p.encode_pins(), p.encode_recent());
        assert!(
            pins.len() <= 512 && recent.len() <= 512,
            "{} {}",
            pins.len(),
            recent.len()
        );
        let mut q = Panel::default();
        q.load_pins(&pins);
        q.load_recent(&recent);
        assert_eq!(q, p);
        assert_eq!(q.encode_pins(), pins, "canonical");
    }

    #[test]
    fn corrupt_files_give_defaults_or_valid_lines() {
        let mut p = Panel::default();
        p.load_pins(b"pin=Edit\n");
        assert!(p.pins().is_empty(), "no header");
        p.load_pins(b"pins=2\npin=Edit\n");
        assert!(p.pins().is_empty(), "another version");
        let mut big = PINS_HEADER.to_vec();
        big.resize(crate::settings::FILE_MAX + 1, b'\n');
        p.load_pins(&big);
        assert!(p.pins().is_empty(), "oversize");
        p.load_pins(
            b"pins=1\npin=Edit\nx=1\npin=bad name\npin=Edit\npin=Term\r\npin=Files\npin=Cut",
        );
        assert_eq!(
            p.pins(),
            [v("Edit"), v("Files")],
            "unknown, invalid, repeated and cut lines"
        );
        let mut many = PINS_HEADER.to_vec();
        for i in 0..PINS_MAX + 3 {
            many.extend(alloc::format!("pin=A{i}\n").bytes());
        }
        p.load_pins(&many);
        assert_eq!(p.pins().len(), PINS_MAX);
        p.load_recent(b"recent=1\nrecent.Edit=w/a.txt\nrecent.Pad=w/b.txt\nrecent.Edit=../x\nrecent.Edit\nrecent.Term=v/c.txt\n");
        assert_eq!(
            p.recent(),
            [(v("Edit"), v("w/a.txt")), (v("Term"), v("v/c.txt"))]
        );
        p.load_recent(b"");
        assert!(p.recent().is_empty(), "missing file");
    }

    #[test]
    fn project_is_first_component() {
        assert_eq!(project(b"w/a/b.txt"), b"w");
        assert_eq!(project(b"w"), b"w");
    }
}
