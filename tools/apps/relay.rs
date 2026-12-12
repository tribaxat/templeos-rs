//! How `build` (`build.rs`) relays the runtime's output, apart from the system calls so that
//! `wasirt/tests/relay.rs` tests it on the host.
use alloc::vec::Vec;

/// Bytes of compiler output relayed; later output is counted in bytes, not shown.
pub const RELAY_MAX: usize = 12 << 10;

/// The runtime's output as it is relayed: whole lines, the project's guest directory cut from
/// their start, at most `RELAY_MAX` bytes.
pub struct Relay {
    prefix: Vec<u8>,
    /// Writes a line to the reader; false when it was not taken.
    out: fn(&[u8]) -> bool,
    held: [Vec<u8>; 2],
    shown: usize,
    /// Set once a line does not fit; no later line is shown either.
    full: bool,
    /// Bytes of the runtime's output not shown: past `RELAY_MAX`, or lost because the reader did
    /// not take them.
    pub omitted: usize,
    /// The runtime's last own note, `wasirt: <module>: <end>`.
    pub last: Vec<u8>,
}

impl Relay {
    pub fn new(prefix: Vec<u8>, out: fn(&[u8]) -> bool) -> Self {
        Relay {
            prefix,
            out,
            held: [Vec::new(), Vec::new()],
            shown: 0,
            full: false,
            omitted: 0,
            last: Vec::new(),
        }
    }

    /// One line of output without its end; `ended` when a newline ended it, which counts.
    fn line(&mut self, whole: &[u8], ended: bool) {
        let l = whole.strip_prefix(&self.prefix[..]).unwrap_or(whole);
        if let Some(n) = l.strip_prefix(b"wasirt: ") {
            self.last = n.to_vec();
        }
        // A relayed line never passes for one of `build`'s own, such as a forged `build built:`,
        // or for `rbuild`'s, whose `rbuild Build location:` the agent panel shows.
        let forged = l.starts_with(b"build ") || l.starts_with(b"rbuild ");
        let indent: &[u8] = if forged { b" " } else { b"" };
        let shown = [indent, l, b"\n"].concat();
        self.full |= self.shown + shown.len() > RELAY_MAX;
        if !self.full && (self.out)(&shown) {
            self.shown += shown.len();
        } else {
            self.omitted += whole.len() + ended as usize;
        }
    }

    pub fn take(&mut self, k: usize, bytes: &[u8]) {
        self.held[k].extend_from_slice(bytes);
        while let Some(i) = self.held[k].iter().position(|&c| c == b'\n') {
            let l: Vec<u8> = self.held[k].drain(..=i).collect();
            self.line(&l[..i], true);
        }
        // A line that never ends is cut, so the runtime's output cannot exhaust this heap.
        if self.held[k].len() > RELAY_MAX {
            let l = core::mem::take(&mut self.held[k]);
            self.line(&l, false);
        }
    }

    pub fn flush(&mut self) {
        for k in 0..2 {
            let l = core::mem::take(&mut self.held[k]);
            if !l.is_empty() {
                self.line(&l, false);
            }
        }
    }
}
