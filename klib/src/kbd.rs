//! Scan-code decoding, ported from Kernel/SerialDev/Keyboard.HC: the tables, `ScanCode2Char`,
//! `Char2ScanCode` and the state machine `KbdBuildSC`. The hardware side is the kernel's. Also
//! the modern profile's PS/2 input ring (GUI12, I107), which has no original.
use crate::hc::*;

const fn table(rows: [&[u8]; 4]) -> [u8; 0x50] {
    let mut t = [0; 0x50];
    let (mut at, mut r) = (0, 0);
    while r < 4 {
        let mut i = 0;
        while i < rows[r].len() {
            t[at] = rows[r][i];
            (at, i) = (at + 1, i + 1);
        }
        r += 1;
    }
    (t[0x4A], t[0x4E]) = (b'-', b'+'); // the keypad
    t
}

/// `NORMAL_KEY_SCAN_DECODE_TABLE` (Keyboard.HC:2).
const NORMAL: [u8; 0x50] = table([
    b"\0\x1B1234567890-=\x08\t",
    b"qwertyuiop[]\n\0as",
    b"dfghjkl;'`\0\\zxcv",
    b"bnm,./\0*\0 ",
]);
/// `SHIFT_KEY_SCAN_DECODE_TABLE` (Keyboard.HC:8); 0x1C is shift-escape, 0x1F shift-space.
const SHIFT: [u8; 0x50] = table([
    b"\0\x1C!@#$%^&*()_+\x08\t",
    b"QWERTYUIOP{}\n\0AS",
    b"DFGHJKL:\"~\0|ZXCV",
    b"BNM<>?\0*\0\x1F",
]);
/// `CTRL_KEY_SCAN_DECODE_TABLE` (Keyboard.HC:14): the letters give 1 to 26.
const CTRL: [u8; 0x50] = table([
    b"\0\x1B1234567890-=\x08\t",
    b"\x11\x17\x05\x12\x14\x19\x15\x09\x0F\x10[]\n\0\x01\x13",
    b"\x04\x06\x07\x08\x0A\x0B\x0C;'`\0\\\x1A\x18\x03\x16",
    b"\x02\x0E\x0D,./\0*\0 ",
]);

const fn map(entries: &[(u8, u8)], num_lock: bool) -> [u8; 0x100] {
    let mut m = [0; 0x100];
    let mut i = 0;
    while i < entries.len() {
        m[entries[i].0 as usize] = entries[i].1;
        i += 1;
    }
    if !num_lock {
        m[0x36] = SC_SHIFT as u8; // the right shift key
    }
    m
}

/// Codes with the E0 prefix, which sets bit 7: the keys that double a keypad key.
const EXTENDED: [(u8, u8); 15] = [
    (0x9C, SC_ENTER as u8),
    (0x9D, SC_CTRL as u8),
    (0xB5, 0x35),
    (0xB8, SC_ALT as u8),
    (0xC7, SC_HOME as u8),
    (0xC8, SC_CURSOR_UP as u8),
    (0xC9, SC_PAGE_UP as u8),
    (0xCB, SC_CURSOR_LEFT as u8),
    (0xCD, SC_CURSOR_RIGHT as u8),
    (0xCF, SC_END as u8),
    (0xD0, SC_CURSOR_DOWN as u8),
    (0xD1, SC_PAGE_DOWN as u8),
    (0xD2, SC_INS as u8),
    (0xD3, SC_DELETE as u8),
    (0xDC, SC_GUI as u8),
];
/// `scan_code_map` (Keyboard.HC:148).
const SCAN_CODE_MAP: [u8; 0x100] = map(&EXTENDED, false);
/// `num_lock_map` (Keyboard.HC:171): with num lock the keypad gives the digit keys.
const NUM_LOCK_MAP: [u8; 0x100] = {
    let mut m = map(&EXTENDED, true);
    let keypad = [8, 9, 10, 0, 5, 6, 7, 0, 2, 3, 4, 11, 0x34];
    let mut i = 0;
    while i < keypad.len() {
        m[0x47 + i] = keypad[i];
        i += 1;
    }
    m
};

/// The decode table for a scan code's flags.
fn table_of(ctrl: bool, shift: bool, caps: bool) -> &'static [u8; 0x50] {
    if ctrl {
        &CTRL
    } else if shift != caps {
        &SHIFT
    } else {
        &NORMAL
    }
}

/// `ScanCode2Char` (Keyboard.HC:133): the character of a scan code with its flags, 0 for
/// a key that has none.
pub fn scan_code2char(sc: i64) -> u8 {
    if sc & SCF_E0_PREFIX != 0 {
        return 0;
    }
    let t = table_of(sc & SCF_CTRL != 0, sc & SCF_SHIFT != 0, sc & SCF_CAPS != 0);
    t.get((sc & 0x7F) as usize).copied().unwrap_or(0)
}

/// `Char2ScanCode` (Keyboard.HC:95): a scan code that gives the character.
pub fn char2scan_code(ch: i64, sc_flags: i64) -> i64 {
    let find = |t: &[u8; 0x50]| t.iter().position(|&c| i64::from(c) == ch).map(|i| i as i64);
    if sc_flags != 0 {
        let shift = sc_flags & SCF_SHIFT != 0 || (i64::from(b'A')..=i64::from(b'Z')).contains(&ch);
        let t = table_of(
            sc_flags & SCF_CTRL != 0 || ch < 26,
            shift,
            sc_flags & SCF_CAPS != 0,
        );
        find(t).unwrap_or(0) | sc_flags
    } else {
        find(&NORMAL)
            .or_else(|| find(&SHIFT).map(|i| i | SCF_SHIFT))
            .or_else(|| find(&CTRL).map(|i| i | SCF_CTRL))
            .unwrap_or(0)
    }
}

/// `KbdBuildSC` (Keyboard.HC:283): takes one byte from the keyboard and updates the scan
/// code in `last_sc`, whose upper half is the same code without the key mapping. Returns
/// true when a lock key changed, so the caller sets the LEDs.
///
/// A letter typed with `<CTRL-ALT>` is not a new key; it goes to `last_down`, and the
/// original then calls the handler registered for it. Those handlers and `CtrlAltDel`
/// belong to Adam's key device and come with phase 4.
pub fn kbd_build_sc(
    raw_byte: u8,
    last_raw_byte: &mut u8,
    last_sc: &mut i64,
    last_down: &mut i64,
) -> bool {
    if raw_byte == 0xE0 {
        *last_sc &= !0x1FF;
        *last_raw_byte = raw_byte;
        return false;
    }
    let mut sc = i64::from(raw_byte & 0x7F);
    if *last_raw_byte == 0xE0 {
        sc |= SCF_E0_PREFIX;
    }
    if raw_byte & 0x80 != 0 {
        sc |= SCF_KEY_UP;
    }
    *last_raw_byte = raw_byte;
    let mut sc_flags = *last_sc & 0xFFFF_FFFF & !0x1FF;
    let sc_raw = sc;
    let map = if sc_flags & SCF_NUM != 0 {
        &NUM_LOCK_MAP
    } else {
        &SCAN_CODE_MAP
    };
    match map[(sc & 0xFF) as usize] {
        0 => {}
        mapped => sc = sc & !0xFF | i64::from(mapped),
    }

    let (mut new_key, mut set_leds) = (SCF_NEW_KEY, false);
    if sc & SCF_KEY_UP != 0 {
        match sc & !SCF_KEY_UP {
            SC_SHIFT => sc_flags &= !SCF_SHIFT,
            SC_CTRL => sc_flags &= !SCF_CTRL,
            SC_ALT => sc_flags &= !SCF_ALT,
            SC_DELETE => sc_flags &= !SCF_DELETE,
            SC_INS => sc_flags &= !SCF_INS,
            SC_CAPS => (sc_flags, set_leds) = (sc_flags ^ SCF_CAPS, true),
            SC_NUM => (sc_flags, set_leds) = (sc_flags ^ SCF_NUM, true),
            SC_SCROLL => (sc_flags, set_leds) = (sc_flags ^ SCF_SCROLL, true),
            _ => {}
        }
    } else {
        let flag = match sc {
            SC_SHIFT => SCF_SHIFT,
            SC_CTRL => SCF_CTRL,
            SC_ALT => SCF_ALT,
            SC_DELETE => SCF_DELETE,
            SC_INS => SCF_INS,
            _ => 0,
        };
        if flag & (SCF_SHIFT | SCF_CTRL | SCF_ALT) & sc_flags != 0 {
            new_key = 0; // a shift key that repeats
        }
        sc_flags |= flag;
    }

    sc_flags |= new_key;
    sc |= sc_flags | (sc_flags | sc_raw) << 32;
    let ctrl_alt = sc_flags & SCF_CTRL != 0 && sc_flags & SCF_ALT != 0 && sc & SCF_KEY_UP == 0;
    if ctrl_alt && (sc & 255 != SC_DELETE || sc_flags & SCF_SHIFT != 0) {
        let ch = match sc & 255 {
            SC_ESC => b't',
            SC_TAB => b'n',
            key => scan_code2char(key),
        };
        if ch.is_ascii_lowercase() {
            sc &= !(SCF_NEW_KEY | SCF_NEW_KEY << 32);
            *last_down = sc;
        }
    }
    *last_sc = sc;
    set_leds
}

/// What a key gives in a layout (GUI37): a character, a dead key's ASCII accent, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    None,
    Char(u8),
    Dead(u8),
}

/// The modern profile's keyboard layouts (GUI37). The compatibility profile keeps the
/// fixed US table of `scan_code2char`. Keys whose letter lies outside ASCII give nothing
/// until GUI38 (#389), and a dead key followed by a letter gives the accent and the letter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Us,
    Uk,
    De,
    UsIntl,
}

use Glyph::{Char as C, Dead as D, None as N};

/// (set 1 code, unshifted, shifted, AltGr) entries that differ from the US table.
type Keys = &'static [(u8, Glyph, Glyph, Glyph)];
const UK: Keys = &[
    (0x03, C(b'2'), C(b'"'), N),
    (0x04, C(b'3'), N, N), // the pound sign
    (0x28, C(b'\''), C(b'@'), N),
    (0x29, C(b'`'), N, N), // the not sign
    (0x2B, C(b'#'), C(b'~'), N),
    (0x56, C(b'\\'), C(b'|'), N),
];
const DE: Keys = &[
    (0x03, C(b'2'), C(b'"'), N),
    (0x04, C(b'3'), N, N),
    (0x07, C(b'6'), C(b'&'), N),
    (0x08, C(b'7'), C(b'/'), C(b'{')),
    (0x09, C(b'8'), C(b'('), C(b'[')),
    (0x0A, C(b'9'), C(b')'), C(b']')),
    (0x0B, C(b'0'), C(b'='), C(b'}')),
    (0x0C, N, C(b'?'), C(b'\\')), // sharp s
    (0x0D, N, D(b'`'), N),        // the acute accent, then the grave one
    (0x10, C(b'q'), C(b'Q'), C(b'@')),
    (0x15, C(b'z'), C(b'Z'), N),
    (0x1A, N, N, N), // u umlaut
    (0x1B, C(b'+'), C(b'*'), C(b'~')),
    (0x27, N, N, N), // o umlaut
    (0x28, N, N, N), // a umlaut
    (0x29, D(b'^'), N, N),
    (0x2B, C(b'#'), C(b'\''), N),
    (0x2C, C(b'y'), C(b'Y'), N),
    (0x33, C(b','), C(b';'), N),
    (0x34, C(b'.'), C(b':'), N),
    (0x35, C(b'-'), C(b'_'), N),
    (0x56, C(b'<'), C(b'>'), C(b'|')),
];
/// US-International's ASCII dead keys; its AltGr letters all lie outside ASCII.
const US_INTL: Keys = &[
    (0x07, C(b'6'), D(b'^'), N),
    (0x28, D(b'\''), D(b'"'), N),
    (0x29, D(b'`'), D(b'~'), N),
];

impl Layout {
    /// The settings' names (`keyboard_layout`), in this order.
    pub const NAMES: [(&'static str, Layout); 4] = [
        ("us", Layout::Us),
        ("uk", Layout::Uk),
        ("de", Layout::De),
        ("us-intl", Layout::UsIntl),
    ];

    pub fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|n| n.1 == self)
            .map_or("us", |n| n.0)
    }

    pub fn from_name(name: &[u8]) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|n| n.0.as_bytes() == name)
            .map(|n| n.1)
    }

    /// Whether the right Alt key is AltGr.
    pub fn alt_gr(self) -> bool {
        self == Layout::De
    }

    /// What set 1 code `code` (without the E0 prefix) gives with Shift and AltGr. AltGr
    /// gives `Glyph::None` for a key that has no third level.
    pub fn glyph(self, code: u8, shift: bool, alt_gr: bool) -> Glyph {
        let keys = match self {
            Layout::Us => &[][..],
            Layout::Uk => UK,
            Layout::De => DE,
            Layout::UsIntl => US_INTL,
        };
        match keys.iter().find(|k| k.0 == code) {
            Some(&(_, _, _, g)) if alt_gr => g,
            Some(&(_, normal, shifted, _)) => {
                if shift {
                    shifted
                } else {
                    normal
                }
            }
            None if alt_gr => N,
            None => match scan_code2char(i64::from(code) | if shift { SCF_SHIFT } else { 0 }) {
                0 => N,
                c => C(c),
            },
        }
    }
}

/// Where a byte of the input ring came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Src {
    Kbd,
    Mouse,
    /// A mouse byte after mouse bytes that a full ring dropped: the packet it belongs to may
    /// have lost its start, so the mouse's packets start afresh (`Mouse::byte`).
    MouseAfterGap,
}

/// The bytes the modern profile's PS/2 interrupt takes, in arrival order, each with where it
/// came from, until the timer tick hands them on (GUI12, I107). Fixed size, so the interrupt
/// never allocates; when it is full the newest byte is dropped and counted.
pub struct InputRing {
    buf: [(Src, u8); INPUT_RING],
    head: usize,
    len: usize,
    pub dropped: u64,
    /// Whether a mouse byte was dropped since the last mouse byte kept.
    mouse_gap: bool,
    /// Queue a keyboard overrun behind all bytes kept before the loss.
    key_gap: bool,
}

/// About four seconds of a fast-moving mouse with keys typed.
pub const INPUT_RING: usize = 4096;

impl InputRing {
    pub const fn new() -> Self {
        Self {
            buf: [(Src::Kbd, 0); INPUT_RING],
            head: 0,
            len: 0,
            dropped: 0,
            mouse_gap: false,
            key_gap: false,
        }
    }

    /// Read a mouse reply from (controller status, data) pairs under one deadline.
    pub fn mouse_reply(&mut self, mut next: impl FnMut() -> Option<(u8, u8)>) -> Option<u8> {
        while let Some((status, byte)) = next() {
            if status & 0x20 != 0 {
                return Some(byte);
            }
            self.push(false, byte);
        }
        None
    }

    /// Failed setup disables further reads, so a buffered modifier may never be released.
    pub fn finish_setup(&mut self, wheel: Option<bool>) {
        if wheel.is_none() {
            self.len = 0;
            self.key_gap = false;
            self.mouse_gap = false;
        }
    }

    pub fn push(&mut self, mouse: bool, b: u8) {
        if self.len == INPUT_RING {
            self.dropped += 1;
            self.mouse_gap |= mouse;
            self.key_gap |= !mouse;
            return;
        }
        let src = match (mouse, self.mouse_gap) {
            (false, _) => Src::Kbd,
            (true, false) => Src::Mouse,
            (true, true) => Src::MouseAfterGap,
        };
        self.mouse_gap &= !mouse;
        self.buf[(self.head + self.len) % INPUT_RING] = (src, b);
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<(Src, u8)> {
        let v = (self.len > 0).then(|| self.buf[self.head])?;
        self.head = (self.head + 1) % INPUT_RING;
        self.len -= 1;
        if core::mem::take(&mut self.key_gap) {
            // Use the first freed slot even if the lost release was the last input.
            self.push(false, 0xFF);
        }
        Some(v)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for InputRing {
    fn default() -> Self {
        Self::new()
    }
}

/// Negotiate a PS/2 mouse. Returns whether reports include the wheel, or None on failure.
pub fn mouse_setup(
    mut send: impl FnMut(u8) -> Option<()>,
    mut read: impl FnMut() -> Option<u8>,
) -> Option<bool> {
    send(0xF6)?; // No defaults ACK: don't wait for a missing mouse at every step.
    if read() != Some(0xFA) {
        return None;
    }
    // Finish each rate pair even if the first ACK was lost. A reset must not become a rate.
    let mut knock = true;
    for rate in [200, 100, 80] {
        send(0xF3)?;
        knock &= read() == Some(0xFA);
        send(rate)?;
        knock &= read() == Some(0xFA);
        if !knock {
            break;
        }
    }
    let mut id = None;
    if knock {
        send(0xF2)?;
        if read() == Some(0xFA) {
            id = read();
        }
    }
    let wheel = match id {
        Some(3) => true,
        Some(0) => false,
        _ => {
            send(0xFF)?;
            if read() != Some(0xFA) || read() != Some(0xAA) || read() != Some(0) {
                return None;
            }
            false
        }
    };
    for b in [0xF3, 100, 0xF4] {
        send(b)?;
        if read() != Some(0xFA) {
            return None;
        }
    }
    Some(wheel)
}

/// The PS/2 mouse's packets (AD11, GUI9): 3 bytes of buttons and 9-bit signed motion, or 4
/// with the IntelliMouse wheel's signed steps in the last byte once the mouse has given id 3.
pub struct Mouse {
    size: usize,
    packet: [u8; 4],
    got: usize,
}

impl Mouse {
    /// Packets of 4 bytes with `wheel`, else 3.
    pub const fn new(wheel: bool) -> Self {
        Self {
            size: if wheel { 4 } else { 3 },
            packet: [0; 4],
            got: 0,
        }
    }

    /// The next byte, `gap` when bytes before it were lost. A whole packet gives the motion
    /// (y downwards), the buttons (bit 0 left, 1 right, 2 middle) and the wheel's steps
    /// (positive toward the user). A first byte without bit 3 is out of step and skipped, so a
    /// stream that lost bytes comes back in step; a packet with an overflowed motion gives no
    /// motion but keeps its buttons and wheel steps.
    pub fn byte(&mut self, b: u8, gap: bool) -> Option<(i64, i64, u32, i32)> {
        if gap {
            self.got = 0;
        }
        if self.got == 0 && b & 8 == 0 {
            return None;
        }
        self.packet[self.got] = b;
        self.got += 1;
        if self.got < self.size {
            return None;
        }
        self.got = 0;
        let [f, x, y, z] = self.packet; // a 3-byte packet leaves `z` at 0
        let (dx, dy) = if f & 0xC0 != 0 {
            (0, 0) // an overflowed motion is meaningless
        } else {
            let dx = i64::from(x) - (i64::from(f & 0x10) << 4);
            (dx, (i64::from(f & 0x20) << 3) - i64::from(y))
        };
        Some((dx, dy, u32::from(f & 7), i32::from(z as i8)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    /// Recomputes what `tools/scripts/probes/KbdRef.HC` printed on the reference machine.
    #[test]
    fn reference() {
        let (mut last_raw, mut last_sc, mut last_down, mut lines) = (0, 0, 0, 0);
        for line in include_str!("../tests/ref/Kbd.txt").lines() {
            let (call, want) = line.split_once(")=").unwrap();
            let (name, args) = call.split_once('(').unwrap();
            let a: alloc::vec::Vec<i64> = args
                .split(',')
                .map(|x| i64::from_str_radix(x, 16).unwrap())
                .collect();
            let got = match name {
                "ScanCode2Char" => i64::from(scan_code2char(a[0])),
                "Char2ScanCode" => char2scan_code(a[0], a[1]),
                "KbdBuildSC" => {
                    kbd_build_sc(a[0] as u8, &mut last_raw, &mut last_sc, &mut last_down);
                    last_sc
                }
                _ => panic!("{line}"),
            };
            assert_eq!(format!("{got:X}"), want, "{line}");
            lines += 1;
        }
        assert!(lines > 1000);
    }

    #[test]
    fn ctrl_alt_letter_is_not_a_new_key() {
        let (mut last_raw, mut sc, mut down) = (0, 0, 0);
        for raw in [0x1D, 0x38] {
            kbd_build_sc(raw, &mut last_raw, &mut sc, &mut down);
        }
        assert!(!kbd_build_sc(0x2E, &mut last_raw, &mut sc, &mut down)); // c
        assert_eq!(sc & 0xFFFF_FFFF, 0x2E | SCF_CTRL | SCF_ALT);
        assert_eq!(down, sc);
        kbd_build_sc(0x02, &mut last_raw, &mut sc, &mut down); // 1 is no letter
        assert_ne!(sc & SCF_NEW_KEY, 0);
        assert!(kbd_build_sc(0xBA, &mut last_raw, &mut sc, &mut down)); // caps lock released
    }

    /// The four fresh-VM results of probes/DbgKeyRef.HC (issue #17).
    #[test]
    fn debugger_reset_preserves_reference_input_orderings() {
        fn feed(raw: u8, state: &mut (u8, i64, i64), chars: &mut alloc::vec::Vec<u8>) {
            kbd_build_sc(raw, &mut state.0, &mut state.1, &mut state.2);
            if state.1 & SCF_NEW_KEY != 0 {
                let ch = scan_code2char(state.1);
                if state.1 & SCF_KEY_UP == 0 && ch != 0 {
                    chars.push(ch);
                }
                // KbdHndlr queues only NEW_KEY events and clears both copies.
                state.1 &= !(SCF_NEW_KEY | SCF_NEW_KEY << 32);
            }
        }

        let chord = [0x1D, 0x38, 0x20]; // Ctrl, Alt, d make bytes.
        for (decoded, repeat, want) in [
            (0, false, &b"g"[..]),
            (2, false, &b"dg"[..]),
            (3, false, &b"g"[..]),
            (3, true, &b"dg"[..]),
        ] {
            let (mut state, mut chars) = ((0, 0, 0), alloc::vec::Vec::new());
            for &raw in &chord[..decoded] {
                feed(raw, &mut state, &mut chars);
            }
            state.1 = 0; // Dbg2 resets task state, not the pending raw FIFO.
            for &raw in &chord[decoded..] {
                feed(raw, &mut state, &mut chars);
            }
            if repeat {
                feed(0x20, &mut state, &mut chars);
            }
            // Release d/Alt/Ctrl, then type and release the next ordinary key.
            for raw in [0xA0, 0xB8, 0x9D, 0x22, 0xA2] {
                feed(raw, &mut state, &mut chars);
            }
            assert_eq!(chars, want, "decoded={decoded}, repeat={repeat}");
            assert_eq!(state.1 & (SCF_CTRL | SCF_ALT), 0);
        }
    }

    /// The input ring keeps arrival order across the wrap, and a full ring drops the newest
    /// byte, counts it and takes bytes again once one is read (GUI12).
    #[test]
    fn input_ring() {
        let mut r = InputRing::new();
        assert_eq!(r.pop(), None);
        for round in 0..3u32 {
            for i in 0..INPUT_RING + 5 {
                r.push(i % 3 == 0, (i as u32 + round) as u8);
            }
            assert_eq!((r.len(), r.dropped), (INPUT_RING, 5 * u64::from(round + 1)));
            for i in 0..INPUT_RING {
                let src = if i % 3 == 0 { Src::Mouse } else { Src::Kbd };
                assert_eq!(r.pop(), Some((src, (i as u32 + round) as u8)));
            }
            assert_eq!(r.pop(), Some((Src::Kbd, 0xFF)));
            assert!(r.is_empty() && r.pop().is_none());
            // Mouse bytes were dropped: the next mouse byte kept carries the gap, a key not.
            r.push(false, 6);
            r.push(true, 7); // the head is now mid-buffer: the next round wraps
            r.push(true, 8);
            assert_eq!(r.pop(), Some((Src::Kbd, 6)));
            assert_eq!(r.pop(), Some((Src::MouseAfterGap, 7)));
            assert_eq!(r.pop(), Some((Src::Mouse, 8)));
        }
        // Keys alone dropped leave the mouse in step.
        let mut r = InputRing::new();
        for _ in 0..=INPUT_RING {
            r.push(false, 1);
        }
        r.pop(); // the overrun takes the first free slot
        r.pop();
        r.push(true, 9);
        assert_eq!(r.dropped, 1);
        while let Some(e) = r.pop() {
            assert_ne!(e.0, Src::MouseAfterGap);
        }
    }

    const ACK: Option<u8> = Some(0xFA);
    const IDENTIFY: &[u8] = &[0xF6, 0xF3, 200, 0xF3, 100, 0xF3, 80, 0xF2];
    const ENABLE: &[u8] = &[0xF3, 100, 0xF4];

    fn setup(replies: &[Option<u8>], commands: &[u8]) -> Option<bool> {
        let mut sent = alloc::vec::Vec::new();
        let mut replies = replies.iter().copied();
        let result = mouse_setup(
            |b| {
                sent.push(b);
                Some(())
            },
            || replies.next().unwrap(),
        );
        assert_eq!(sent, commands);
        assert_eq!(replies.len(), 0);
        result
    }

    #[test]
    fn mouse_reply_preserves_keys() {
        let mut ring = InputRing::new();
        // A make and break straddle the ACK. Neither is an AUX reply.
        let mut bytes = [(1, 0x1E), (0x21, 0xFA), (1, 0x9E), (0x21, 3)].into_iter();
        assert_eq!(ring.mouse_reply(|| bytes.next()), ACK);
        assert_eq!(ring.mouse_reply(|| bytes.next()), Some(3));
        assert_eq!(ring.pop(), Some((Src::Kbd, 0x1E)));
        assert_eq!(ring.pop(), Some((Src::Kbd, 0x9E)));
        assert!(ring.is_empty());

        // A keyboard byte equal to ACK cannot make an absent mouse answer.
        let mut bytes = [(1, 0xFA)].into_iter();
        assert_eq!(ring.mouse_reply(|| bytes.next()), None);
        assert_eq!(ring.pop(), Some((Src::Kbd, 0xFA)));
        for reply in [0xFA, 0xFE] {
            let mut bytes = [(0x21, reply)].into_iter();
            assert_eq!(ring.mouse_reply(|| bytes.next()), Some(reply));
            assert!(ring.is_empty());
        }
    }

    #[test]
    fn startup_modifier_requires_working_controller() {
        for wheel in [None, Some(false), Some(true)] {
            let mut ring = InputRing::new();
            let mut bytes = [(1, 0x2A), (0x21, 0xFA)].into_iter();
            assert_eq!(ring.mouse_reply(|| bytes.next()), ACK);
            ring.finish_setup(wheel);
            assert_eq!(ring.pop(), wheel.map(|_| (Src::Kbd, 0x2A)));
            assert!(ring.is_empty());
        }
    }

    #[test]
    fn mouse_known_modes() {
        for id in [0, 3] {
            let mut replies = [ACK; 12];
            replies[8] = Some(id);
            assert_eq!(setup(&replies, &[IDENTIFY, ENABLE].concat()), Some(id == 3));
        }
    }

    #[test]
    fn mouse_defaults_refused() {
        for reply in [None, Some(0xFE)] {
            assert_eq!(setup(&[reply], &[0xF6]), None);
        }
    }

    #[test]
    fn mouse_unknown_mode() {
        for id in [None, Some(4)] {
            let mut replies = [ACK; 15];
            replies[8] = id;
            replies[10] = Some(0xAA);
            replies[11] = Some(0);
            assert_eq!(
                setup(&replies, &[IDENTIFY, &[0xFF], ENABLE].concat()),
                Some(false)
            );
        }
    }

    #[test]
    fn mouse_reset_requires_complete_reply() {
        let commands = [IDENTIFY, &[0xFF]].concat();
        for reset in [
            &[None][..],
            &[Some(0xFE)],
            &[Some(3)], // late id, not an ACK
            &[ACK, None],
            &[ACK, Some(0xFC)],
            &[ACK, Some(0xAA), None],
            &[ACK, Some(0xAA), Some(3)],
        ] {
            assert_eq!(
                setup(&[&[ACK; 8][..], &[None], reset].concat(), &commands),
                None
            );
        }
    }

    #[test]
    fn mouse_refused_knock_or_identify() {
        for (n, refused) in [(3, 1), (3, 2), (8, 7)] {
            let mut replies = alloc::vec![ACK; n];
            replies[refused] = Some(0xFE);
            replies.extend([ACK, Some(0xAA), Some(0), ACK, ACK, ACK]);
            let commands = [&IDENTIFY[..n], &[0xFF], ENABLE].concat();
            assert_eq!(setup(&replies, &commands), Some(false));
        }
    }

    #[test]
    fn mouse_enable_requires_ack() {
        for n in 1..=3 {
            let mut replies = alloc::vec![ACK; 9 + n];
            replies[8] = Some(3);
            replies[8 + n] = None;
            assert_eq!(setup(&replies, &[IDENTIFY, &ENABLE[..n]].concat()), None);
        }
    }

    /// Feeds `bytes` to `m`, with a gap before the byte at `gap`; the packets it gives.
    fn packets(m: &mut Mouse, bytes: &[u8], gap: usize) -> alloc::vec::Vec<(i64, i64, u32, i32)> {
        let feed = bytes.iter().enumerate();
        feed.filter_map(|(i, &b)| m.byte(b, i == gap)).collect()
    }

    /// 3- and 4-byte packets: signed motion with y turned downwards, buttons, the wheel's
    /// signed steps, overflow, and coming back in step after lost bytes (GUI9).
    #[test]
    fn mouse_packets() {
        let mut m = Mouse::new(false);
        // Left held, x +5, y -3 (0x20 sign), then right held, x -2 (0x10 sign), y +1.
        let p = packets(&mut m, &[0x29, 5, 0xFD, 0x1A, 0xFE, 1], 99);
        assert_eq!(p, [(5, 3, 1, 0), (-2, -1, 2, 0)]);
        // A 4-byte stream: wheel one step away from the user, then one toward.
        let mut w = Mouse::new(true);
        let p = packets(&mut w, &[0x08, 0, 0, 0xFF, 0x0C, 1, 0, 1], 99);
        assert_eq!(p, [(0, 0, 0, -1), (1, 0, 4, 1)]);
        // An overflowed packet gives no motion, keeps its buttons and steps and stays in step.
        let p = packets(&mut w, &[0x49, 9, 9, 0xFE, 0x08, 2, 0, 0], 99);
        assert_eq!(p, [(0, 0, 1, -2), (2, 0, 0, 0)]);
        // A stream that starts mid-packet skips bytes without bit 3 until a first byte.
        let p = packets(&mut w, &[0, 0, 0x08, 3, 0, 0], 99);
        assert_eq!(p, [(3, 0, 0, 0)]);
        // A gap after two bytes of a packet: the stray half never joins the next packet.
        let p = packets(&mut w, &[0x08, 7, 0x08, 4, 0, 0xFF], 2);
        assert_eq!(p, [(4, 0, 0, -1)]);
        // Without the gap mark the same bytes are misread, which the mark prevents.
        let p = packets(&mut w, &[0x08, 7, 0x08, 4, 0, 0xFF], 99);
        assert_ne!(p, [(4, 0, 0, -1)]);
        // A gap mid-packet whose next byte is not a first byte waits for one.
        let p = packets(&mut w, &[0x08, 1, 0, 0x08, 0, 5, 0, 0], 2);
        assert_eq!(p, [(0, -5, 0, 0)]);
    }

    #[test]
    fn layouts() {
        use super::{Glyph, Layout};
        // US keeps every character of the compatibility table and has no AltGr level.
        for code in 0..0x80u8 {
            for shift in [false, true] {
                let c = scan_code2char(i64::from(code) | if shift { SCF_SHIFT } else { 0 });
                let want = if c == 0 { Glyph::None } else { Glyph::Char(c) };
                assert_eq!(Layout::Us.glyph(code, shift, false), want);
                assert_eq!(Layout::Us.glyph(code, shift, true), Glyph::None);
            }
        }
        let g = |l: Layout, code, shift, alt| l.glyph(code, shift, alt);
        assert_eq!(g(Layout::De, 0x15, false, false), Glyph::Char(b'z'));
        assert_eq!(g(Layout::De, 0x2C, true, false), Glyph::Char(b'Y'));
        assert_eq!(g(Layout::De, 0x10, false, true), Glyph::Char(b'@'));
        assert_eq!(g(Layout::De, 0x1E, false, true), Glyph::None); // AltGr+a has nothing
        assert_eq!(g(Layout::De, 0x29, false, false), Glyph::Dead(b'^'));
        assert_eq!(g(Layout::De, 0x28, false, false), Glyph::None); // a umlaut: GUI38
        assert_eq!(g(Layout::De, 0x1C, false, false), Glyph::Char(b'\n'));
        assert_eq!(g(Layout::Uk, 0x03, true, false), Glyph::Char(b'"'));
        assert_eq!(g(Layout::Uk, 0x2B, true, false), Glyph::Char(b'~'));
        assert_eq!(g(Layout::UsIntl, 0x28, true, false), Glyph::Dead(b'"'));
        assert_eq!(g(Layout::UsIntl, 0x07, false, false), Glyph::Char(b'6'));
        assert_eq!(g(Layout::UsIntl, 0x10, false, false), Glyph::Char(b'q'));
        assert!(Layout::De.alt_gr() && !Layout::UsIntl.alt_gr());
        for (name, l) in Layout::NAMES {
            assert_eq!(
                (l.name(), Layout::from_name(name.as_bytes())),
                (name, Some(l))
            );
        }
        assert_eq!(Layout::from_name(b"US"), None);
        assert_eq!(Layout::from_name(b""), None);
    }
}
