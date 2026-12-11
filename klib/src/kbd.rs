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

/// The bytes the modern profile's PS/2 interrupt takes, in arrival order, each with whether it
/// came from the mouse, until the timer tick hands them on (GUI12, I107). Fixed size, so the
/// interrupt never allocates; when it is full the newest byte is dropped and counted.
pub struct InputRing {
    buf: [(bool, u8); INPUT_RING],
    head: usize,
    len: usize,
    pub dropped: u64,
}

/// About four seconds of a fast-moving mouse with keys typed.
pub const INPUT_RING: usize = 4096;

impl InputRing {
    pub const fn new() -> Self {
        Self {
            buf: [(false, 0); INPUT_RING],
            head: 0,
            len: 0,
            dropped: 0,
        }
    }

    pub fn push(&mut self, mouse: bool, b: u8) {
        if self.len == INPUT_RING {
            self.dropped += 1;
            return;
        }
        self.buf[(self.head + self.len) % INPUT_RING] = (mouse, b);
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<(bool, u8)> {
        let v = (self.len > 0).then(|| self.buf[self.head])?;
        self.head = (self.head + 1) % INPUT_RING;
        self.len -= 1;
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
                assert_eq!(r.pop(), Some((i % 3 == 0, (i as u32 + round) as u8)));
            }
            assert!(r.is_empty() && r.pop().is_none());
            r.push(true, 7); // the head is now mid-buffer: the next round wraps
            assert_eq!(r.pop(), Some((true, 7)));
        }
    }
}
