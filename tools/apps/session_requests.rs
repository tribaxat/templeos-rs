//! I120. One binding per image panel. A request is one channel message, never a
//! substring of a transcript. Confirmation consumes the arm even on a mismatch.
extern crate alloc;
use alloc::vec::Vec;

pub fn name(p: &[u8]) -> bool {
    !p.is_empty()
        && p.len() <= 33
        && p[0] != b'.'
        && !p.ends_with(b".Z")
        && p.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(c))
}

#[derive(Default)]
pub struct Binding {
    project: Vec<u8>,
    armed: bool,
    launch: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum Action<'a> {
    None,
    Arm(&'a [u8]),
    Install(&'a [u8]),
    Launch(&'a [u8], &'a [u8]),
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
        if !name(p) || fields.next().is_some() {
            return Action::Reject;
        }
        if self.project.is_empty() && app.is_none() {
            match op {
                b"open" => self.project.extend_from_slice(p),
                b"export" | b"previous" | b"restore" => return Action::Desktop(op, p),
                _ => return Action::Reject,
            }
        } else if p == self.project {
            match (op, app) {
                (b"arm", None) if !armed => {
                    self.armed = true;
                    return Action::Arm(p);
                }
                (b"install", None) if armed => return Action::Install(p),
                (b"expect", Some(a)) if !armed && name(a) => self.launch.extend_from_slice(a),
                (b"launch", Some(a)) if !a.is_empty() && a == launch => return Action::Launch(p, a),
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
        for revoke in [
            b"cancel X".as_slice(),
            b"install Y",
            b"install X\n",
            b"arm X",
        ] {
            assert_eq!(b.request(b"arm X"), Arm(b"X"));
            b.request(revoke);
            assert_eq!(b.request(b"install X"), Reject);
        }
        assert_eq!(b.request(b"arm X"), Arm(b"X"));
        assert_eq!(b.request(b"install X"), Install(b"X"));
        assert_eq!(b.request(b"install X"), Reject);
        assert_eq!(b.request(b"launch X App"), Reject);
        assert_eq!(b.request(b"expect X App"), None);
        assert_eq!(b.request(b"launch X Other"), Reject);
        assert_eq!(b.request(b"launch X App"), Reject);
        assert_eq!(b.request(b"expect X App"), None);
        assert_eq!(b.request(b"cancel X"), None);
        assert_eq!(b.request(b"launch X App"), Reject);
        assert_eq!(b.request(b"expect X App"), None);
        assert_eq!(b.request(b"launch X App"), Launch(b"X", b"App"));
        assert_eq!(b.request(b"launch X App"), Reject);
        assert_eq!(b.request(b"end X"), None);
        assert_eq!(b.request(b"launch X App"), Reject);
        assert_eq!(b.request(b"previous App"), Desktop(b"previous", b"App"));
    }
}
