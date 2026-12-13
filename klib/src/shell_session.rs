//! AD9 shell stdout protocol (GUI48). A boundary precedes each prompt. The count
//! includes the command and its terminal input, but excludes queued commands.

use alloc::vec::Vec;

fn boundary(lines: u64) -> [u8; 9] {
    let mut msg = [0; 9];
    msg[1..].copy_from_slice(&lines.to_le_bytes());
    msg
}

/// Both writes must succeed before the shell can take another command.
pub fn announce(lines: u64, cwd: &[u8], mut write: impl FnMut(&[u8]) -> i64) -> bool {
    write(&boundary(lines)) == 0 && write(&[cwd, b" $ "].concat()) == 0
}

pub fn completed(msg: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(msg.strip_prefix(&[0])?.try_into().ok()?))
}

/// One child message, already within the channel limit. Split a lookalike
/// across two messages so the bytes survive and neither part is a boundary.
pub fn relay(msg: &[u8], mut write: impl FnMut(&[u8])) {
    if completed(msg).is_some() {
        write(&msg[..1]);
        write(&msg[1..]);
    } else {
        write(msg);
    }
}

#[derive(Default)]
pub struct Pending {
    lines: u64,
    cancelled: bool,
    expect_prompt: bool,
    cwd: Vec<u8>,
}

impl Pending {
    pub fn submit(&mut self) {
        self.lines += 1;
    }

    /// Returns true for a control message, which never goes to the display.
    pub fn consume(&mut self, msg: &[u8]) -> bool {
        // Only the stdout message immediately after a boundary belongs to the shell.
        // Keep displaying it, and never infer a directory from ordinary child output.
        if core::mem::take(&mut self.expect_prompt) {
            if let Some(path) = msg.strip_suffix(b" $ ").filter(|p| p.starts_with(b"/")) {
                self.cwd.extend_from_slice(path);
            }
            return false;
        }
        let Some(n) = completed(msg) else {
            return false;
        };
        self.cwd.clear();
        self.expect_prompt = true;
        if n > 0 && n <= self.lines {
            self.lines -= n;
            self.cancelled = false;
        }
        true
    }

    pub fn idle_directory(&self) -> Option<&[u8]> {
        (self.lines == 0 && !self.cwd.is_empty()).then_some(&self.cwd)
    }

    /// None at idle. A second cancel of the same command forces a restart.
    pub fn cancel(&mut self) -> Option<bool> {
        (self.lines != 0).then(|| core::mem::replace(&mut self.cancelled, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn failed_announcement_stops_at_the_failed_write() {
        for fail in [1, 2, 3] {
            let mut sent = Vec::new();
            let ok = announce(3, b"/t", |msg| {
                sent.push(msg.to_vec());
                if sent.len() == fail { -5 } else { 0 }
            });
            assert_eq!(ok, fail == 3);
            assert_eq!(sent.len(), fail.min(2));
            assert_eq!(completed(&sent[0]), Some(3));
            if fail != 1 {
                assert_eq!(sent[1], b"/t $ ");
            }
        }
    }

    #[test]
    fn output_cannot_complete_a_line() {
        let mut p = Pending::default();
        p.submit();
        assert_eq!(p.cancel(), Some(false));
        assert!(p.consume(&boundary(0))); // late startup
        for m in [b"$ ".as_slice(), b"/t $ ", &boundary(1), &[0; 8], &[0; 10]] {
            let mut bytes = Vec::new();
            relay(m, |part| {
                assert!(!p.consume(part));
                bytes.extend_from_slice(part);
            });
            assert_eq!(bytes, m);
        }
        assert_eq!(p.cancel(), Some(true));
    }

    #[test]
    fn queued_commands_and_typed_input() {
        let mut p = Pending::default();
        p.submit();
        p.submit();
        assert_eq!(p.cancel(), Some(false));
        assert!(p.consume(&boundary(1)));
        assert_eq!(p.idle_directory(), None);
        assert!(!p.consume(b"/t $ "));
        assert_eq!(p.idle_directory(), None);
        assert_eq!(p.cancel(), Some(false));
        assert_eq!(p.cancel(), Some(true)); // second command still outstanding
        p.submit();
        p.submit();
        assert!(p.consume(&boundary(3))); // command and two stdin lines
        assert!(!p.consume(b"/t/src $ "));
        assert!(!p.consume(b"/fake $ "));
        assert_eq!(p.idle_directory(), Some(b"/t/src".as_slice()));
        assert_eq!(p.cancel(), None);
        assert_eq!(p.cancel(), None);
    }
}
