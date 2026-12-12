//! I120. One binding per image panel. A request is one channel message, never a
//! substring of a transcript. Confirmation consumes the arm even on a mismatch.
extern crate alloc;
use alloc::vec::Vec;

pub fn app_name(p: &[u8]) -> bool {
    !p.is_empty()
        && p.len() <= 37
        && p[0] != b'.'
        && !p
            .last_chunk::<2>()
            .is_some_and(|s| s.eq_ignore_ascii_case(b".Z"))
        && p.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(c))
}

pub fn name(p: &[u8]) -> bool {
    p.len() <= 33 && app_name(p)
}

pub fn export_path(app: &[u8]) -> Vec<u8> {
    if app.len() <= 31 {
        return [app, b".XFILE"].concat();
    }
    // The file service caps a component at 37 bytes. No collision can overwrite a file.
    let hash = app.iter().fold(2166136261u32, |h, &c| {
        (h ^ u32::from(c)).wrapping_mul(16777619)
    });
    [&app[..22], alloc::format!("-{hash:08x}.XFILE").as_bytes()].concat()
}

fn number(s: &[u8]) -> Option<u64> {
    if s.is_empty() || !s.iter().all(u8::is_ascii_digit) || s[0] == b'0' {
        return None;
    }
    core::str::from_utf8(s).ok()?.parse().ok()
}

#[derive(Default)]
pub struct Binding {
    project: Vec<u8>,
    last: u64,
    armed: Option<(u64, u64)>,
    launch: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum Action<'a> {
    None,
    Arm(&'a [u8]),
    Install(&'a [u8], u64, u64),
    Launch(&'a [u8], &'a [u8], u64, &'a [u8]),
    Desktop(&'a [u8], &'a [u8]),
    Reject,
}

impl Binding {
    pub fn request<'a>(&mut self, data: &'a [u8]) -> Action<'a> {
        let armed = core::mem::take(&mut self.armed);
        let launch = core::mem::take(&mut self.launch);
        let mut fields = data.split(|&c| c == b' ');
        let (Some(op), Some(p)) = (fields.next(), fields.next()) else {
            return Action::Reject;
        };
        let app = fields.next();
        if matches!(op, b"expect" | b"launch") {
            let (Some(a), Some(_invocation), Some(until), Some(seq)) = (
                app,
                fields.next().and_then(number),
                fields.next().and_then(number),
                fields.next().and_then(number),
            ) else {
                return Action::Reject;
            };
            if p != self.project
                || p.is_empty()
                || !app_name(a)
                || fields.next().is_some()
                || armed.is_some()
            {
                return Action::Reject;
            }
            let ticket = &data[op.len() + 1..];
            if op == b"expect" && seq > self.last {
                self.last = seq;
                self.launch.extend_from_slice(ticket);
                return Action::None;
            }
            return if op == b"launch" && ticket == launch {
                Action::Launch(p, a, until, ticket)
            } else {
                Action::Reject
            };
        }
        let deadline = fields.next();
        if !app_name(p) || fields.next().is_some() || (op != b"arm" && deadline.is_some()) {
            return Action::Reject;
        }
        if self.project.is_empty() && op == b"export" {
            let Some(id) = app.and_then(number).filter(|id| *id > self.last) else {
                return Action::Reject;
            };
            self.last = id;
            return Action::Desktop(op, p);
        }
        if self.project.is_empty() && app.is_none() {
            match op {
                b"open" if name(p) => self.project.extend_from_slice(p),
                b"previous" | b"restore" => return Action::Desktop(op, p),
                _ => return Action::Reject,
            }
        } else if p == self.project {
            match (op, app) {
                (b"arm", Some(seq)) if armed.is_none() => {
                    let (Some(id), Some(until)) = (number(seq), deadline.and_then(number)) else {
                        return Action::Reject;
                    };
                    if id <= self.last {
                        return Action::Reject;
                    }
                    self.last = id;
                    // Exercise an expired approval with a real staged build and an
                    // Agent still waiting for the response on the test image.
                    #[cfg(session_short_approval)]
                    let until = until.min(crate::tos::clock_time().unwrap_or(0).saturating_add(2));
                    self.armed = Some((id, until));
                    return Action::Arm(p);
                }
                (b"install", Some(seq)) => {
                    if let Some((id, until)) = armed
                        && number(seq) == Some(id)
                    {
                        return Action::Install(p, id, until);
                    }
                    return Action::Reject;
                }
                (b"cancel", None) => (),
                (b"end", None) => self.project.clear(),
                _ => return Action::Reject,
            }
        } else {
            return Action::Reject;
        }
        Action::None
    }
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Binding};
    #[test]
    fn authority_ends_with_the_request() {
        let mut b = Binding::default();
        assert_eq!(b.request(b"install X"), Reject);
        assert_eq!(b.request(b"launch X App"), Reject);
        assert_eq!(b.request(b"open ../X"), Reject);
        assert_eq!(b.request(b"open X"), None);
        for bad in [
            b"open Y".as_slice(),
            b"install X",
            b"arm Y",
            b"previous App",
            b"launch Y App",
            b"launch X App extra",
            b"panel agent install X",
        ] {
            assert_eq!(b.request(bad), Reject);
        }
        for (i, revoke) in [
            b"cancel X".as_slice(),
            b"install Y 2",
            b"install X 3\n",
            b"arm X 4 20",
            b"install X 4",
        ]
        .iter()
        .enumerate()
        {
            let id = i + 1;
            assert_eq!(
                b.request(alloc::format!("arm X {id} 20").as_bytes()),
                Arm(b"X")
            );
            b.request(revoke);
            assert_eq!(
                b.request(alloc::format!("install X {id}").as_bytes()),
                Reject
            );
        }
        assert_eq!(b.request(b"arm X 6 20"), Arm(b"X"));
        assert_eq!(b.request(b"install X 6"), Install(b"X", 6, 20));
        assert_eq!(b.request(b"install X 6"), Reject);
        assert_eq!(b.request(b"arm X 6 30"), Reject);
        assert_eq!(b.request(b"launch X App"), Reject);
        assert_eq!(b.request(b"expect X App 1 60 7"), None);
        assert_eq!(b.request(b"launch X Other 1 60 7"), Reject);
        assert_eq!(b.request(b"launch X App 1 60 7"), Reject);
        assert_eq!(b.request(b"expect X App 2 60 8"), None);
        assert_eq!(b.request(b"cancel X"), None);
        assert_eq!(b.request(b"launch X App 2 60 8"), Reject);
        assert_eq!(b.request(b"expect X App 3 60 9"), None);
        assert_eq!(
            b.request(b"launch X App 3 60 9"),
            Launch(b"X", b"App", 60, b"X App 3 60 9")
        );
        assert_eq!(b.request(b"launch X App 3 60 9"), Reject);
        assert_eq!(b.request(b"expect X App 4 60 10"), None);
        assert_eq!(b.request(b"launch X App 3 60 10"), Reject);
        assert_eq!(b.request(b"expect X App 5 60 11"), None);
        assert_eq!(b.request(b"launch X App 5 61 11"), Reject);
        assert_eq!(b.request(b"end X"), None);
        assert_eq!(b.request(b"launch X App"), Reject);
        assert_eq!(b.request(b"previous App"), Desktop(b"previous", b"App"));
        assert_eq!(b.request(b"export App"), Reject);
        assert_eq!(b.request(b"export App 12"), Desktop(b"export", b"App"));
        assert_eq!(b.request(b"export Other 12"), Reject);
    }

    #[test]
    fn bounded_export() {
        assert_eq!(super::export_path(b"Find"), b"Find.XFILE");
        for n in 31..=37 {
            let p = super::export_path(&[b'A'; 37][..n]);
            assert!(super::app_name(&p) && p.ends_with(b".XFILE"));
        }
    }
}
