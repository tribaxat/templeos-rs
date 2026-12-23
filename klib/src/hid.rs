//! USB HID boot-protocol keyboards and mice (HID 1.11 appendix B), decoded into the input
//! the kernel already consumes. A keyboard report becomes the PS/2 scan-code set 1 bytes an
//! i8042 keyboard would send, so the kernel's byte FIFO, `kbd::kbd_build_sc`, lock keys and
//! `<CTRL-ALT>` handling stay unchanged. A mouse report becomes the button and delta values
//! that `kernel/src/ms.rs` `hndlr` computes from a PS/2 packet. Report bytes come from the
//! device and are untrusted: short reports are rejected, unknown usages ignored.
//!
//! PS/2 keyboards repeat in hardware, a HID keyboard does not: `Keyboard::held` names the
//! key to repeat and the kernel times `Keyboard::repeat`. No transport, LEDs or report
//! descriptor parsing is done here; see docs/P7-HID-Host-Logic.md.
use crate::usb::Error;
use crate::usb::descriptor::{Configuration, Endpoint};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyboard,
    Mouse,
}

/// A boot interface (class 3, subclass 1) and its first usable interrupt-IN endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boot {
    pub kind: Kind,
    pub interface: u8,
    pub endpoint: Endpoint,
}

/// The boot keyboards (protocol 1) and mice (protocol 2) of a validated configuration.
/// An interface without an IN endpoint large enough for its boot report is skipped.
pub fn boot_interfaces<'a>(config: &'a Configuration<'_>) -> impl Iterator<Item = Boot> + 'a {
    config.interfaces().filter_map(|i| {
        let (kind, min) = match (i.class, i.subclass, i.protocol) {
            (3, 1, 1) => (Kind::Keyboard, 8),
            (3, 1, 2) => (Kind::Mouse, 3),
            _ => return None,
        };
        let endpoint = *i
            .endpoints()
            .find(|e| e.address & 0x80 != 0 && e.packet_size >= min)?;
        Some(Boot {
            kind,
            interface: i.number,
            endpoint,
        })
    })
}

/// A class request to an interface (HID 1.11 section 7.2). EP0's transfer length for
/// `Endpoint::submit` is the setup packet's wLength, bytes 6 and 7.
fn class_request(in_: bool, request: u8, value: u16, interface: u8, length: u16) -> [u8; 8] {
    let [v0, v1] = value.to_le_bytes();
    let [l0, l1] = length.to_le_bytes();
    [
        if in_ { 0xA1 } else { 0x21 },
        request,
        v0,
        v1,
        interface,
        0,
        l0,
        l1,
    ]
}

/// SET_PROTOCOL(boot): no data stage.
pub fn set_protocol_boot(interface: u8) -> [u8; 8] {
    class_request(false, 0x0B, 0, interface, 0)
}

/// SET_IDLE for all reports; `duration` counts 4 ms, 0 reports only on change.
pub fn set_idle(interface: u8, duration: u8) -> [u8; 8] {
    class_request(false, 0x0A, u16::from(duration) << 8, interface, 0)
}

/// GET_REPORT(Input, ID 0) of `length` bytes.
pub fn get_report_input(interface: u8, length: u16) -> [u8; 8] {
    class_request(true, 0x01, 0x0100, interface, length)
}

const E0: u16 = 0x100;
/// Set 1 make code of each keyboard usage (HUT 1.12 chapter 10), bit 8 for the E0 prefix,
/// 0 for none. Print Screen (0x46) has a longer sequence, see `key`.
/// shortcut: Pause (0x48) is ignored: its PS/2 sequence `E1 1D 45 E1 9D C5` reaches
/// `kbd_build_sc`, which knows only E0, as ctrl and num lock keys; emit it once an E1
/// decoder exists.
#[rustfmt::skip]
const USAGE: [u16; 0x66] = [
    0, 0, 0, 0, 0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, // a-l
    0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C, // m-z
    0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, // 1-0
    0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27, 0x28, 0x29, // enter-`
    0x33, 0x34, 0x35, 0x3A, // , . / caps
    0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, // F1-F12
    0, 0x46, 0, // print screen, scroll lock, pause
    E0 | 0x52, E0 | 0x47, E0 | 0x49, E0 | 0x53, E0 | 0x4F, E0 | 0x51, // ins home pgup del end pgdn
    E0 | 0x4D, E0 | 0x4B, E0 | 0x50, E0 | 0x48, // right left down up
    0x45, E0 | 0x35, 0x37, 0x4A, 0x4E, E0 | 0x1C, // num lock, keypad / * - + enter
    0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49, 0x52, 0x53, // keypad 1-9 0 .
    0x56, E0 | 0x5D, // non-US \, application
];
/// Modifier byte bits 0-7: left ctrl, shift, alt, GUI, then the right ones.
const MODIFIER: [u16; 8] = [
    0x1D,
    0x2A,
    0x38,
    E0 | 0x5B,
    E0 | 0x1D,
    0x36,
    E0 | 0x38,
    E0 | 0x5C,
];

fn code(c: u16, down: bool, emit: &mut impl FnMut(u8)) {
    if c == 0 {
        return;
    }
    if c & E0 != 0 {
        emit(0xE0);
    }
    emit(c as u8 | if down { 0 } else { 0x80 });
}

fn key(usage: u8, down: bool, emit: &mut impl FnMut(u8)) {
    let seq: &[u8] = match (usage, down) {
        (0x46, true) => &[0xE0, 0x2A, 0xE0, 0x37],
        (0x46, false) => &[0xE0, 0xB7, 0xE0, 0xAA],
        _ => {
            return code(
                USAGE.get(usize::from(usage)).copied().unwrap_or(0),
                down,
                emit,
            );
        }
    };
    seq.iter().for_each(|&b| emit(b));
}

/// Usages of a key array, each once; 0 to 3 are no key or error codes.
fn distinct(keys: &[u8; 6]) -> impl Iterator<Item = u8> + '_ {
    keys.iter()
        .enumerate()
        .filter(|&(i, &k)| k > 3 && !keys[..i].contains(&k))
        .map(|(_, &k)| k)
}

/// The keys a keyboard last reported down, to turn reports into presses and releases.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keyboard {
    modifiers: u8,
    keys: [u8; 6],
    /// The key that repeats while held: the last one pressed, 0 for none.
    last: u8,
}

impl Keyboard {
    /// One boot report: modifier byte, reserved byte, six key usages. Bytes past the
    /// eighth are ignored. Emits releases before presses, so a report that swaps shift for
    /// a key does not shift it. A report with ErrorRollOver, POSTFail or ErrorUndefined in
    /// the array (phantom state) updates only the modifiers; the held keys stay down.
    pub fn report(&mut self, report: &[u8], emit: &mut impl FnMut(u8)) -> Result<(), Error> {
        self.apply_report(report.first_chunk().ok_or(Error::Invalid)?, emit);
        Ok(())
    }

    /// As `apply_report`, for bytes that go straight to the desk. The desk commits on the
    /// last Alt break, so a report that swaps Alt sides presses the incoming Alt first.
    fn desktop_report(&mut self, r: &[u8; 8], emit: &mut impl FnMut(u8)) {
        const ALT: u8 = (1 << 2) | (1 << 6);
        let old = self.modifiers & ALT;
        let new = r[0] & ALT;
        if old != 0 && new != 0 && old & new == 0 {
            self.press_modifiers(new, emit);
        }
        self.apply_report(r, emit);
    }

    fn apply_report(&mut self, r: &[u8; 8], emit: &mut impl FnMut(u8)) {
        let mut keys = [0; 6];
        keys.copy_from_slice(&r[2..]);
        // Non-US # (0x32) is the backslash key's position (0x31): one key, one press.
        keys = keys.map(|k| if k == 0x32 { 0x31 } else { k });
        if keys.iter().any(|k| (1..=3).contains(k)) {
            keys = self.keys;
        }
        for k in distinct(&self.keys).filter(|k| !keys.contains(k)) {
            key(k, false, emit);
            if k == self.last {
                self.last = 0;
            }
        }
        let (old, new) = (self.modifiers, r[0]);
        for (bit, &c) in MODIFIER.iter().enumerate() {
            if old & !new & 1 << bit != 0 {
                code(c, false, emit);
            }
        }
        self.press_modifiers(new, emit);
        for k in distinct(&keys).filter(|k| !self.keys.contains(k)) {
            key(k, true, emit);
            // Pause and unknown usages emit nothing, so they leave the held key repeating.
            if k == 0x46 || USAGE.get(usize::from(k)).is_some_and(|&c| c != 0) {
                self.last = k;
            }
        }
        (self.modifiers, self.keys) = (new, keys);
    }

    fn press_modifiers(&mut self, bits: u8, emit: &mut impl FnMut(u8)) {
        for (bit, &c) in MODIFIER.iter().enumerate() {
            if bits & !self.modifiers & 1 << bit != 0 {
                code(c, true, emit);
                self.last = 0; // a new modifier stops the repeat, as on a PS/2 keyboard
            }
        }
        self.modifiers |= bits;
    }

    /// Releases every held key and modifier: call on detach, before a reconnected
    /// device's first report, so nothing stays down.
    pub fn release_all(&mut self, emit: &mut impl FnMut(u8)) {
        let _ = self.report(&[0; 8], emit); // cannot fail: eight bytes
    }

    /// The usage that repeats while held, 0 for none.
    pub fn held(&self) -> u8 {
        self.last
    }

    /// Emits the held key's make code again: one typematic repeat.
    pub fn repeat(&self, emit: &mut impl FnMut(u8)) {
        if self.last != 0 {
            key(self.last, true, emit);
        }
    }
}

/// The delay and period in milliseconds that a PS/2 keyboard gives the typematic byte of
/// command 0xF3 (`KbdTypeMatic`, Keyboard.HC:86). 0x2B is the keyboard's default.
pub fn typematic(byte: u8) -> (i64, i64) {
    let delay = (i64::from(byte >> 5 & 3) + 1) * 250;
    let period = (8 + i64::from(byte & 7)) * (1 << (byte >> 3 & 3)) * 1000 / 240;
    (delay, period)
}

/// The typematic byte for a delay of 250, 500, 750 or 1000 ms (others round down, at
/// least 250) and `rate` repeats a second (GUI37): the period nearest to 1000 / rate.
pub fn typematic_byte(delay_ms: u16, rate: u8) -> u8 {
    let delay = (delay_ms / 250).clamp(1, 4) as u8 - 1;
    let want = 1000 / i64::from(rate.max(1));
    let code = (0..32u8)
        .min_by_key(|&c| (typematic(c).1 - want).abs())
        .unwrap_or(0x0B);
    delay << 5 | code
}

/// A keyboard with the key repeat a PS/2 keyboard does itself, timed in milliseconds: the
/// modern profile's USB keyboards (GUI41), whose bytes go straight to the desk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Typist {
    kbd: Keyboard,
    /// The delay and the period of `typematic`.
    rate: (i64, i64),
    held: u8,
    /// When the held key repeats next.
    at: i64,
}

impl Typist {
    /// A keyboard with nothing held, repeating as the typematic byte says.
    pub fn new(typematic_byte: u8) -> Self {
        Self {
            kbd: Keyboard::default(),
            rate: typematic(typematic_byte),
            held: 0,
            at: 0,
        }
    }

    /// A new typematic byte from the settings (GUI37); the next repeat keeps its time.
    pub fn set_typematic(&mut self, byte: u8) {
        self.rate = typematic(byte);
    }

    /// Reports can arrive during port service, before this tick's repeat poll.
    pub fn report_with_timing(
        &mut self,
        r: &[u8],
        now: i64,
        byte: u8,
        emit: &mut impl FnMut(u8),
    ) -> Result<(), Error> {
        self.set_typematic(byte);
        self.report(r, now, emit)
    }

    /// One report at `now`, as `Keyboard::report`; a newly held key repeats after the delay.
    pub fn report(&mut self, r: &[u8], now: i64, emit: &mut impl FnMut(u8)) -> Result<(), Error> {
        self.kbd
            .desktop_report(r.first_chunk().ok_or(Error::Invalid)?, emit);
        if self.kbd.held() != self.held {
            (self.held, self.at) = (self.kbd.held(), now + self.rate.0);
        }
        Ok(())
    }

    /// The held key's repeat when it is due at `now`, then one each period. A caller that
    /// polls late gets one repeat, not the ones it missed.
    pub fn poll(&mut self, now: i64, emit: &mut impl FnMut(u8)) {
        // Print Screen is edge-triggered on Eve. Each pipe already emits its
        // own make and break. Never synthesize a second make for a held key.
        if !matches!(self.held, 0 | 0x46) && now >= self.at {
            self.kbd.repeat(emit);
            self.at = now + self.rate.1;
        }
    }

    /// When `poll` repeats the held key; `i64::MAX` for never.
    pub fn due(&self) -> i64 {
        if matches!(self.held, 0 | 0x46) {
            i64::MAX
        } else {
            self.at
        }
    }

    /// Releases every held key and modifier: the device is gone.
    pub fn release_all(&mut self, emit: &mut impl FnMut(u8)) {
        self.kbd.release_all(emit);
        self.held = 0;
    }
}

/// The keys a stream of set 1 bytes left down, for a receiver that cannot ask the sender: the
/// kernel's record of what its USB input process pressed (#761).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// A bit for each make code, those with an E0 prefix from 128.
    down: [u64; 4],
    prefix: bool,
}

impl Held {
    pub fn feed(&mut self, b: u8) {
        if b == 0xE0 {
            self.prefix = true;
            return;
        }
        let i = usize::from(b & 0x7F) + if self.prefix { 128 } else { 0 };
        self.prefix = false;
        if b & 0x80 == 0 {
            self.down[i / 64] |= 1 << (i % 64);
        } else {
            self.down[i / 64] &= !(1 << (i % 64));
        }
    }

    /// The bytes that release everything still down, modifiers last; nothing is down then.
    pub fn release(&mut self) -> Vec<u8> {
        let was = core::mem::take(self);
        let mut out = Vec::new();
        for last in [false, true] {
            for i in (0..256u16).filter(|i| was.down[usize::from(i / 64)] >> (i % 64) & 1 != 0) {
                let c = (i & 0x7F) | if i < 128 { 0 } else { E0 };
                if last == MODIFIER.iter().any(|m| m & 0x7F == c & 0x7F) {
                    code(c, false, &mut |b| out.push(b));
                }
            }
        }
        out
    }
}

/// What `kernel/src/ms.rs` `hndlr` derives from a PS/2 packet: buttons left, right,
/// middle, 4 and 5, and the deltas added to `ms_hard.prescale` (y grows downwards, z
/// grows when the wheel turns towards the user).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MsPkt {
    pub bttns: [i8; 5],
    pub dx: i64,
    pub dy: i64,
    pub dz: i64,
}

/// One boot mouse report: buttons, dx, dy, then a wheel byte if present. Boot protocol
/// leaves bytes past the third device-specific; most mice send the wheel there.
pub fn mouse(report: &[u8]) -> Result<MsPkt, Error> {
    let [b, x, y, rest @ ..] = report else {
        return Err(Error::Invalid);
    };
    Ok(MsPkt {
        bttns: [0, 1, 2, 3, 4].map(|i| (b >> i & 1) as i8),
        dx: i64::from(*x as i8),
        dy: i64::from(*y as i8),
        dz: rest.first().map_or(0, |&w| -i64::from(w as i8)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hc::*;
    use crate::kbd::{kbd_build_sc, scan_code2char};
    use crate::usb::descriptor::{Speed, configuration};
    use alloc::vec::Vec;

    fn bytes(kbd: &mut Keyboard, report: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        kbd.report(report, &mut |b| out.push(b)).unwrap();
        out
    }

    /// Feeds bytes through the kernel's decoder; returns the characters of new key downs.
    fn typed(raw: &[u8], state: &mut (u8, i64, i64)) -> Vec<u8> {
        let mut out = Vec::new();
        for &b in raw {
            kbd_build_sc(b, &mut state.0, &mut state.1, &mut state.2);
            let sc = state.1;
            if sc & SCF_KEY_UP == 0 && sc & SCF_NEW_KEY != 0 {
                out.push(scan_code2char(sc & 0xFFFF_FFFF));
            }
        }
        out
    }

    #[test]
    fn letters_digits_and_shift_through_the_existing_decoder() {
        let mut kbd = Keyboard::default();
        let mut state = (0, 0, 0);
        let mut text = Vec::new();
        for usage in 4..=0x27u8 {
            let raw = bytes(&mut kbd, &[0, 0, usage, 0, 0, 0, 0, 0]);
            text.extend(typed(&raw, &mut state));
            let raw = bytes(&mut kbd, &[0; 8]);
            assert!(typed(&raw, &mut state).is_empty());
        }
        assert_eq!(text, b"abcdefghijklmnopqrstuvwxyz1234567890");
        let raw = bytes(&mut kbd, &[2, 0, 4, 0, 0, 0, 0, 0]);
        assert_eq!(raw, [0x2A, 0x1E]);
        assert_eq!(typed(&raw, &mut state), [0, b'A']); // shift itself has no character
    }

    #[test]
    fn release_order_extended_keys_and_duplicates() {
        let mut kbd = Keyboard::default();
        bytes(&mut kbd, &[2, 0, 4, 0, 0, 0, 0, 0]);
        // shift+a to b: a up, shift up, then b down unshifted.
        assert_eq!(
            bytes(&mut kbd, &[0, 0, 5, 0, 0, 0, 0, 0]),
            [0x9E, 0xAA, 0x30]
        );
        assert_eq!(
            bytes(&mut kbd, &[0x10, 0, 0x52, 0x52, 0, 0, 0, 0]),
            [0xB0, 0xE0, 0x1D, 0xE0, 0x48] // right ctrl, up arrow once
        );
        assert_eq!(
            bytes(&mut kbd, &[0x10, 0, 0, 0x52, 0, 0, 0, 0]),
            [] // the duplicate moved; still down
        );
        let mut out = Vec::new();
        kbd.release_all(&mut |b| out.push(b));
        assert_eq!(out, [0xE0, 0xC8, 0xE0, 0x9D]);
        assert_eq!(kbd, Keyboard::default());
    }

    #[test]
    fn phantom_state_keeps_keys_and_short_reports_fail() {
        let mut kbd = Keyboard::default();
        bytes(&mut kbd, &[0, 0, 4, 5, 0, 0, 0, 0]);
        assert_eq!(bytes(&mut kbd, &[1, 0, 1, 1, 1, 1, 1, 1]), [0x1D]);
        assert_eq!(bytes(&mut kbd, &[1, 0, 4, 2, 0, 0, 0, 0]), []);
        assert_eq!(bytes(&mut kbd, &[1, 0, 4, 0, 0, 0, 0, 0, 9]), [0xB0]);
        let before = kbd;
        for n in 0..8 {
            assert_eq!(
                kbd.report(&[0x80; 8][..n], &mut |_| panic!()),
                Err(Error::Invalid)
            );
        }
        assert_eq!(kbd, before);
    }

    #[test]
    fn print_screen_sequence_and_pause_ignored() {
        let mut kbd = Keyboard::default();
        assert_eq!(
            bytes(&mut kbd, &[0, 0, 0x46, 0x48, 0, 0, 0, 0]),
            [0xE0, 0x2A, 0xE0, 0x37]
        );
        assert_eq!(bytes(&mut kbd, &[0; 8]), [0xE0, 0xB7, 0xE0, 0xAA]);
    }

    /// Pause with modifiers held leaves the decoder's flags alone (PR77-F1: its E1
    /// sequence released ctrl and toggled num lock in `kbd_build_sc`).
    #[test]
    fn pause_keeps_held_modifiers_in_the_decoder() {
        for (mods, flags) in [
            (0x01, SCF_CTRL),
            (0x02, SCF_SHIFT),
            (0x05, SCF_CTRL | SCF_ALT),
            (0x10, SCF_CTRL),
        ] {
            let mut kbd = Keyboard::default();
            let mut state = (0, 0, 0);
            let mut feed = |r: &[u8; 8]| {
                for b in bytes(&mut kbd, r) {
                    kbd_build_sc(b, &mut state.0, &mut state.1, &mut state.2);
                }
                state.1 & (SCF_CTRL | SCF_SHIFT | SCF_ALT | SCF_NUM)
            };
            assert_eq!(feed(&[mods, 0, 0, 0, 0, 0, 0, 0]), flags);
            assert_eq!(feed(&[mods, 0, 0x48, 0, 0, 0, 0, 0]), flags, "{mods:x}");
            assert_eq!(feed(&[mods, 0, 0x48, 4, 0, 0, 0, 0]), flags);
            assert_eq!(feed(&[mods, 0, 0, 0, 0, 0, 0, 0]), flags);
            assert_eq!(feed(&[0; 8]), 0);
        }
    }

    /// Backslash and non-US # are one key position (PR77-F2): one make, one break.
    #[test]
    fn backslash_aliases_are_one_key() {
        let mut kbd = Keyboard::default();
        assert_eq!(bytes(&mut kbd, &[0, 0, 0x31, 0x32, 0, 0, 0, 0]), [0x2B]);
        assert_eq!(bytes(&mut kbd, &[0, 0, 0x31, 0, 0, 0, 0, 0]), []);
        assert_eq!(bytes(&mut kbd, &[0, 0, 0x32, 0, 0, 0, 0, 0]), []);
        assert_eq!(bytes(&mut kbd, &[0; 8]), [0xAB]);
    }

    /// Every make has a matching break and none repeats; release_all leaves nothing down.
    #[test]
    fn mutation_sweep_keeps_presses_balanced() {
        let mut kbd = Keyboard::default();
        let mut down: Vec<u16> = Vec::new();
        let mut prefix = 0u16;
        let mut track = |b: u8| {
            assert_ne!(b, 0xE1);
            if b == 0xE0 {
                prefix = E0;
            } else {
                let c = prefix | u16::from(b & 0x7F);
                prefix = 0;
                if b & 0x80 == 0 {
                    assert!(!down.contains(&c), "{c:x} pressed twice");
                    down.push(c);
                } else {
                    let at = down
                        .iter()
                        .position(|&d| d == c)
                        .expect("break without make");
                    down.swap_remove(at);
                }
            }
        };
        let base = [0x22, 0, 4, 0x46, 0x52, 0x31, 0x48, 0x65];
        for index in 0..8 {
            for value in 0..=255 {
                let mut r = base;
                r[index] = value;
                kbd.report(&r, &mut track).unwrap();
                r[(index + 3) % 8] ^= value;
                kbd.report(&r, &mut track).unwrap();
            }
        }
        kbd.release_all(&mut track);
        drop(track);
        assert!(down.is_empty());
    }

    #[test]
    fn every_usage_has_a_code_except_the_long_sequences() {
        for (usage, &c) in USAGE.iter().enumerate().skip(4) {
            assert_eq!(c == 0, matches!(usage, 0x46 | 0x48), "{usage:x}");
            // Only backslash and non-US # share a key position (0x2B).
            let same = USAGE.iter().filter(|&&d| d == c).count();
            assert!(c == 0 || same == 1 || c == 0x2B, "{usage:x}");
        }
        let mut out = Vec::new();
        for usage in 0x66..=0xFF {
            key(usage, true, &mut |b| out.push(b));
        }
        assert!(out.is_empty());
    }

    #[test]
    fn repeat_target_follows_the_last_press() {
        let mut kbd = Keyboard::default();
        bytes(&mut kbd, &[0, 0, 4, 0, 0, 0, 0, 0]);
        assert_eq!(kbd.held(), 4);
        bytes(&mut kbd, &[0, 0, 4, 5, 0, 0, 0, 0]);
        assert_eq!(kbd.held(), 5);
        let mut out = Vec::new();
        kbd.repeat(&mut |b| out.push(b));
        assert_eq!(out, [0x30]);
        bytes(&mut kbd, &[0, 0, 4, 0, 0, 0, 0, 0]); // b released: nothing repeats
        assert_eq!(kbd.held(), 0);
        bytes(&mut kbd, &[0, 0, 4, 0x52, 0, 0, 0, 0]);
        bytes(&mut kbd, &[0, 0, 1, 1, 1, 1, 1, 1]); // phantom keeps it
        assert_eq!(kbd.held(), 0x52);
        out.clear();
        kbd.repeat(&mut |b| out.push(b));
        assert_eq!(out, [0xE0, 0x48]);
        bytes(&mut kbd, &[0, 0, 4, 0x52, 0x48, 0x70, 0, 0]); // Pause, unknown: no change
        assert_eq!(kbd.held(), 0x52);
        bytes(&mut kbd, &[2, 0, 4, 0x52, 0, 0, 0, 0]); // shift down stops it
        assert_eq!(kbd.held(), 0);
        bytes(&mut kbd, &[2, 0, 4, 0x52, 6, 0, 0, 0]);
        assert_eq!(kbd.held(), 6);
        let mut out = Vec::new();
        kbd.release_all(&mut |b| out.push(b));
        assert_eq!(kbd, Keyboard::default());
        out.clear();
        kbd.repeat(&mut |b| out.push(b));
        assert!(out.is_empty());
    }

    #[test]
    fn typematic_bytes() {
        // GUI37: the defaults give the keyboard's own byte, and the extremes its limits.
        assert_eq!(typematic_byte(500, 11), 0x2B);
        assert_eq!(typematic_byte(250, 30), 0);
        assert_eq!(typematic_byte(1000, 2), 0x7F);
        assert_eq!(typematic_byte(0, 0), 0x1F);
        for delay in [250, 500, 750, 1000] {
            for rate in 2..=30u8 {
                let (d, period) = typematic(typematic_byte(delay, rate));
                let want = 1000 / i64::from(rate);
                assert_eq!(d, i64::from(delay));
                assert!((0..32).all(|c| (typematic(c).1 - want).abs() >= (period - want).abs()));
            }
        }
        assert_eq!(typematic(0x2B), (500, 91));
        assert_eq!(typematic(0), (250, 33));
        assert_eq!(typematic(0x7F), (1000, 500));
    }

    #[test]
    fn mouse_reports() {
        let m = mouse(&[0x1F, 0xFF, 5, 1]).unwrap();
        assert_eq!(m.bttns, [1, 1, 1, 1, 1]);
        assert_eq!((m.dx, m.dy, m.dz), (-1, 5, -1));
        let m = mouse(&[0xE2, 0x80, 0x7F]).unwrap();
        assert_eq!(m.bttns, [0, 1, 0, 0, 0]);
        assert_eq!((m.dx, m.dy, m.dz), (-128, 127, 0));
        assert_eq!(mouse(&[0, 0, 0, 0x80]).unwrap().dz, 128);
        for n in 0..3 {
            assert_eq!(mouse(&[0; 3][..n]), Err(Error::Invalid));
        }
    }

    /// Both directions of an Alt swap press before they release, and a short report
    /// between them changes neither the state nor the output.
    #[test]
    fn desktop_alt_swap_is_atomic_and_short_reports_do_nothing() {
        for (from, to, bytes) in [(4, 64, [0xe0, 0x38, 0xb8]), (64, 4, [0x38, 0xe0, 0xb8])] {
            let mut t = Typist::new(0x2b);
            let mut keys = [from, 0, 43, 0, 0, 0, 0, 0];
            assert_eq!(t.report(&keys, 0, &mut |_| {}), Ok(()));
            keys[0] = to;
            let before = t;
            let mut out = alloc::vec::Vec::new();
            assert_eq!(
                t.report(&keys[..7], 1, &mut |b| out.push(b)),
                Err(Error::Invalid)
            );
            assert_eq!(t, before);
            assert_eq!(t.report(&keys, 2, &mut |b| out.push(b)), Ok(()));
            assert_eq!(out, bytes);
        }
    }

    /// The modern profile's repeat (GUI41): after the delay, then each period; a late poll
    /// gives one repeat; a release, a new modifier and a detach stop it.
    #[test]
    fn gui37_first_report_uses_current_delay() {
        let mut t = Typist::new(0x2b);
        let mut out = Vec::new();
        for (key, now, byte, delay) in [(4, 0, 0x7f, 1000), (5, 2000, 0x2b, 500)] {
            let report = [0, 0, key, 0, 0, 0, 0, 0];
            t.report_with_timing(&report, now, byte, &mut |_| {})
                .unwrap();
            t.report_with_timing(&report, now + 1, 0, &mut |_| {})
                .unwrap();
            out.clear();
            t.poll(now + delay - 1, &mut |b| out.push(b));
            assert!(out.is_empty());
            t.poll(now + delay, &mut |b| out.push(b));
            assert_eq!(out.len(), 1);
            t.poll(now + delay + 33, &mut |b| out.push(b));
            assert_eq!(out.len(), 2);
        }
    }

    #[test]
    fn typist_repeats() {
        let mut t = Typist::new(0x2B); // 500 ms, then 11 * 2 * 1000 / 240 = 91 ms
        let (delay, period) = typematic(0x2B);
        // The bytes one call emits.
        let report = |t: &mut Typist, r: &[u8], now| {
            let mut out = Vec::new();
            t.report(r, now, &mut |b| out.push(b)).unwrap();
            out
        };
        let poll = |t: &mut Typist, now| {
            let mut out = Vec::new();
            t.poll(now, &mut |b| out.push(b));
            out
        };
        assert_eq!(report(&mut t, &[0, 0, 4, 0, 0, 0, 0, 0], 1000), [0x1E]); // a down
        assert!(poll(&mut t, 1000 + delay - 1).is_empty());
        assert_eq!(poll(&mut t, 1000 + delay), [0x1E]);
        assert!(poll(&mut t, 1000 + delay + period - 1).is_empty());
        assert_eq!(poll(&mut t, 1000 + delay + period), [0x1E]);
        // Late: one repeat, not eight, and the next a period after it.
        let late = 1000 + delay + 10 * period;
        assert_eq!(poll(&mut t, late), [0x1E]);
        assert!(poll(&mut t, late + period - 1).is_empty());
        // Shift pressed: no repeat, as on a PS/2 keyboard.
        assert_eq!(report(&mut t, &[2, 0, 4, 0, 0, 0, 0, 0], 9000), [0x2A]);
        assert!(poll(&mut t, 20_000).is_empty());
        // b down repeats after the delay from its own press.
        assert_eq!(report(&mut t, &[2, 0, 4, 5, 0, 0, 0, 0], 30_000), [0x30]);
        assert!(poll(&mut t, 30_000 + delay - 1).is_empty());
        assert_eq!(poll(&mut t, 30_000 + delay), [0x30]);
        // Detach releases a, b and shift, and the repeat stops.
        let mut out = Vec::new();
        t.release_all(&mut |b| out.push(b));
        assert_eq!(out, [0x9E, 0xB0, 0xAA]);
        assert!(poll(&mut t, 90_000).is_empty());
        // A short report is refused and emits nothing.
        assert_eq!(t.report(&[0; 7], 0, &mut |_| panic!()), Err(Error::Invalid));
    }

    #[test]
    fn requests() {
        assert_eq!(set_protocol_boot(2), [0x21, 0x0B, 0, 0, 2, 0, 0, 0]);
        assert_eq!(set_idle(0, 0), [0x21, 0x0A, 0, 0, 0, 0, 0, 0]);
        assert_eq!(set_idle(1, 125), [0x21, 0x0A, 0, 125, 1, 0, 0, 0]);
        assert_eq!(get_report_input(1, 8), [0xA1, 0x01, 0, 1, 1, 0, 8, 0]);
    }

    #[test]
    fn selects_boot_keyboard_and_mouse() {
        // Keyboard (interface 0, EP 0x81) and mouse (interface 1, EP 0x82) in one device.
        let mut config = Vec::from([9, 2, 0, 0, 3, 1, 0, 0x80, 50]);
        for (n, protocol, ep, size) in [(0u8, 1u8, 0x81u8, 8u8), (1, 2, 0x82, 4), (2, 1, 0x83, 4)] {
            config.extend([9, 4, n, 0, 1, 3, 1, protocol, 0]);
            config.extend([9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0]);
            config.extend([7, 5, ep, 3, size, 0, 10]);
        }
        config[2] = config.len() as u8;
        let config = configuration(&config, Speed::Full).unwrap();
        let found: Vec<_> = boot_interfaces(&config)
            .map(|b| (b.kind, b.interface, b.endpoint.address))
            .collect();
        // Interface 2's 4-byte endpoint cannot carry an 8-byte keyboard report.
        assert_eq!(found, [(Kind::Keyboard, 0, 0x81), (Kind::Mouse, 1, 0x82)]);
    }
}
