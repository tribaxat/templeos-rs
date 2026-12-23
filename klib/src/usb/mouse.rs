//! Where a mouse's report holds its buttons and motion, read from its report descriptor
//! (HID 1.11 section 6.2.2). Boot mice may ignore SET_PROTOCOL(boot) and send their own format,
//! in which the bytes after the buttons are not the motion, so the boot format is only the
//! fallback. Descriptor and reports come from the device and are untrusted.
use crate::hid::MsPkt;
use alloc::vec::Vec;

/// Bytes at the start of a report in which the fields must lie, as far as `Field::at` counts.
pub const REPORT: usize = 32;
/// Bytes of an encoded `Mouse`.
pub const SIZE: usize = 9;
const BUTTONS: u8 = 5;
/// The widest signed field.
const WIDEST: u8 = 16;

/// `bits` bits of a report from bit `at` on, the lowest first; none when `bits` is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Field {
    at: u8,
    bits: u8,
}

impl Field {
    /// `None` when the report ends before the field. `bits` is at most `WIDEST`.
    fn get(self, report: &[u8]) -> Option<u32> {
        (0..self.bits).try_fold(0, |v, i| {
            let at = usize::from(self.at) + usize::from(i);
            let bit = report.get(at / 8)? >> (at % 8) & 1;
            Some(v | u32::from(bit) << i)
        })
    }

    fn signed(self, report: &[u8]) -> Option<i64> {
        let v = i64::from(self.get(report)?);
        let negative = self.bits > 0 && v >> (self.bits - 1) & 1 != 0;
        Some(if negative { v - (1 << self.bits) } else { v })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mouse {
    /// The report ID in a report's first byte; 0 when reports have none.
    id: u8,
    buttons: Field,
    x: Field,
    y: Field,
    wheel: Field,
}

impl Mouse {
    /// The boot report: buttons, dx, dy. Boot protocol leaves the bytes after them to the
    /// device; most mice send the wheel there.
    pub const BOOT: Mouse = Mouse {
        id: 0,
        buttons: Field {
            at: 0,
            bits: BUTTONS,
        },
        x: Field { at: 8, bits: 8 },
        y: Field { at: 16, bits: 8 },
        wheel: Field { at: 24, bits: 8 },
    };

    pub fn encode(&self) -> [u8; SIZE] {
        let [b, x, y, w] = [self.buttons, self.x, self.y, self.wheel];
        [
            self.id, b.at, b.bits, x.at, x.bits, y.at, y.bits, w.at, w.bits,
        ]
    }

    pub fn decode(m: &[u8; SIZE]) -> Option<Mouse> {
        let &[id, bat, bn, xat, xn, yat, yn, wat, wn] = m;
        let field = |at, bits, most| (bits <= most).then_some(Field { at, bits });
        Some(Mouse {
            id,
            buttons: field(bat, bn, BUTTONS)?,
            x: field(xat, xn, WIDEST)?,
            y: field(yat, yn, WIDEST)?,
            wheel: field(wat, wn, WIDEST)?,
        })
    }

    /// The buttons and motion of one report; `None` for one too short or with another ID.
    pub fn packet(&self, report: &[u8]) -> Option<MsPkt> {
        if self.id != 0 && report.first() != Some(&self.id) {
            return None;
        }
        let buttons = self.buttons.get(report)?;
        Some(MsPkt {
            bttns: [0, 1, 2, 3, 4].map(|i| (buttons >> i & 1) as i8),
            dx: self.x.signed(report)?,
            dy: self.y.signed(report)?,
            dz: -self.wheel.signed(report).unwrap_or(0).clamp(-128, 127),
        })
    }

    /// The first report of `descriptor` with buttons and relative X and Y. `None` when there
    /// is none, the descriptor is malformed, or a report is longer than `packet` bytes, the
    /// endpoint's packet, and so would arrive in pieces.
    pub fn parse(descriptor: &[u8], packet: u16) -> Option<Mouse> {
        let mut reports: Vec<(Mouse, u32)> = Vec::new();
        let mut global = Global::default();
        let mut saved = Vec::new();
        let (mut usages, mut first) = (Vec::new(), 0);
        let mut rest = descriptor;
        while let Some((&prefix, tail)) = rest.split_first() {
            if prefix == 0xFE {
                // A long item: its data size, a tag, the data.
                rest = tail.get(2 + usize::from(*tail.first()?)..)?;
                continue;
            }
            let size = [0, 1, 2, 4][usize::from(prefix & 3)];
            let (data, tail) = tail.split_at_checked(size)?;
            rest = tail;
            let value = data.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b));
            match prefix & 0xFC {
                0x04 => global.page = value & 0xFFFF,
                0x74 => global.size = value,
                0x84 => global.id = u8::try_from(value).ok().filter(|&id| id != 0)?,
                0x94 => global.count = value,
                0xA4 => saved.push(global),
                0xB4 => global = saved.pop()?,
                0x08 => usages.push((value, value)),
                0x18 => first = value,
                0x28 => usages.push((first, value)),
                0x80 => {
                    let known = reports.iter().position(|r| r.0.id == global.id);
                    let at = known.unwrap_or(reports.len());
                    if known.is_none() {
                        let id = global.id;
                        // The ID is the report's first byte.
                        let used = if id == 0 { 0 } else { 8 };
                        reports.push((
                            Mouse {
                                id,
                                ..Mouse::default()
                            },
                            used,
                        ));
                    }
                    let (mouse, used) = reports.get_mut(at)?;
                    let end = used.checked_add(global.size.checked_mul(global.count)?)?;
                    if end > u32::from(packet) * 8 {
                        return None;
                    }
                    mouse.input(&global, value, &usages, *used);
                    *used = end;
                    usages.clear();
                }
                // Output, Feature, Collection and End Collection.
                0x90 | 0xB0 | 0xA0 | 0xC0 => usages.clear(),
                _ => {}
            }
        }
        let whole = |m: &Mouse| m.buttons.bits > 0 && m.x.bits > 0 && m.y.bits > 0;
        reports.into_iter().map(|r| r.0).find(whole)
    }

    /// Notes the fields of one Input item, which starts at bit `start`.
    fn input(&mut self, global: &Global, flags: u32, usages: &[(u32, u32)], start: u32) {
        // Only variables, not constants or arrays.
        if flags & 3 != 2 {
            return;
        }
        let relative = flags & 4 != 0;
        // No mouse has its fields later in an item than this, so a long item costs little.
        for i in 0..global.count.min(64) {
            let Some(usage) = nth(usages, i) else { return };
            let from = start + i * global.size;
            if from + global.size > u32::from(u8::MAX) + 1 {
                return;
            }
            let (Ok(at), Ok(bits)) = (u8::try_from(from), u8::try_from(global.size)) else {
                return;
            };
            // A usage without a page has the page set when its item ends.
            let usage = if usage > 0xFFFF {
                usage
            } else {
                global.page << 16 | usage
            };
            let axis = match usage {
                0x0009_0001..=0x0009_0005 if bits == 1 => {
                    let before = u8::try_from(usage - 0x0009_0001).unwrap_or(BUTTONS);
                    let b = &mut self.buttons;
                    if before == 0 && b.bits == 0 {
                        *b = Field { at, bits };
                    } else if before == b.bits && b.at.checked_add(before) == Some(at) {
                        b.bits += 1;
                    }
                    continue;
                }
                0x0001_0030 => &mut self.x,
                0x0001_0031 => &mut self.y,
                0x0001_0038 => &mut self.wheel,
                _ => continue,
            };
            if relative && axis.bits == 0 && bits <= WIDEST {
                *axis = Field { at, bits };
            }
        }
    }
}

/// The global items that matter here.
#[derive(Clone, Copy, Default)]
struct Global {
    page: u32,
    size: u32,
    count: u32,
    id: u8,
}

/// The usage of an item's field `i`: the ranges in order, then the last usage again.
fn nth(usages: &[(u32, u32)], mut i: u32) -> Option<u32> {
    for &(first, last) in usages {
        let more = last.saturating_sub(first);
        if i <= more {
            return Some(first + i);
        }
        i -= more + 1;
    }
    usages.last().map(|u| u.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// QEMU's usb-mouse: three buttons, then X, Y and the wheel in a byte each.
    #[rustfmt::skip]
    const QEMU: [u8; 52] = [
        0x05, 1, 0x09, 2, 0xA1, 1, 0x09, 1, 0xA1, 0, 0x05, 9, 0x19, 1, 0x29, 3, 0x15, 0, 0x25, 1,
        0x95, 3, 0x75, 1, 0x81, 2, 0x95, 1, 0x75, 5, 0x81, 1, 0x05, 1, 0x09, 0x30, 0x09, 0x31,
        0x09, 0x38, 0x15, 0x81, 0x25, 0x7F, 0x75, 8, 0x95, 3, 0x81, 6, 0xC0, 0xC0,
    ];
    /// The fields Windows reports for the Phase 8 PC's mouse (1532:0099): five buttons, two
    /// bytes of other use, the wheel, then X and Y in 16 bits each.
    #[rustfmt::skip]
    const WIDE: [u8; 77] = [
        0x05, 1, 0x09, 2, 0xA1, 1, 0x09, 1, 0xA1, 0, 0x05, 9, 0x19, 1, 0x29, 5, 0x15, 0, 0x25, 1,
        0x75, 1, 0x95, 5, 0x81, 2, 0x75, 3, 0x95, 1, 0x81, 3, 0x06, 0, 0xFF, 0x09, 0x40, 0x75, 8,
        0x95, 2, 0x15, 0x81, 0x25, 0x7F, 0x81, 2, 0x05, 1, 0x09, 0x38, 0x95, 1, 0x81, 6, 0x09, 0x30,
        0x09, 0x31, 0x16, 0, 0x80, 0x26, 0xFF, 0x7F, 0x75, 16, 0x95, 2, 0x81, 6, 0xC0, 0xB1, 0,
        0xC0, 0xC0, 0xC0,
    ];

    fn motion(p: MsPkt) -> ([i8; 5], i64, i64, i64) {
        (p.bttns, p.dx, p.dy, p.dz)
    }

    #[test]
    fn boot_reports() {
        let m = |r: &[u8]| Mouse::BOOT.packet(r).map(motion);
        assert_eq!(m(&[0x1F, 0xFF, 5, 1]), Some(([1; 5], -1, 5, -1)));
        assert_eq!(
            m(&[0xE2, 0x80, 0x7F]),
            Some(([0, 1, 0, 0, 0], -128, 127, 0))
        );
        assert_eq!(m(&[0, 0, 0, 0x80]), Some(([0; 5], 0, 0, 128)));
        for n in 0..3 {
            assert_eq!(m(&[0; 3][..n]), None);
        }
    }

    #[test]
    fn a_byte_for_each_axis_is_the_boot_format() {
        let m = Mouse::parse(&QEMU, 4).unwrap();
        let three = Field { at: 0, bits: 3 };
        assert_eq!(
            m,
            Mouse {
                buttons: three,
                ..Mouse::BOOT
            }
        );
        assert_eq!(Mouse::parse(&QEMU, 3), None); // the report would arrive in two pieces
    }

    /// Read as a boot report this one has clicks and a wheel but no motion, as on that PC.
    #[test]
    fn sixteen_bit_motion_after_the_wheel() {
        let m = Mouse::parse(&WIDE, 8).unwrap();
        let report = [0b10001, 0, 0, 0xFF, 0x2C, 0x01, 0xFE, 0xFF];
        let want = ([1, 0, 0, 0, 1], 300, -2, 1);
        assert_eq!(m.packet(&report).map(motion), Some(want));
        assert_eq!(
            Mouse::BOOT.packet(&report).map(motion),
            Some(([1, 0, 0, 0, 1], 0, 0, 1))
        );
        assert_eq!(m.packet(&report[..7]), None);
        assert_eq!(Mouse::decode(&m.encode()), Some(m));
    }

    /// Twelve-bit axes, reports with IDs, a usage before its page, and saved globals.
    #[test]
    fn numbered_reports_and_split_bytes() {
        #[rustfmt::skip]
        let d = [
            0x85, 1, 0x05, 7, 0x19, 0, 0x29, 0x65, 0x75, 8, 0x95, 6, 0x81, 0,
            0x85, 2, 0x05, 9, 0x19, 1, 0x29, 8, 0x75, 1, 0x95, 8, 0x81, 2,
            0xA4, 0x09, 0x30, 0x09, 0x31, 0x05, 1, 0x75, 12, 0x95, 2, 0x81, 6, 0xB4,
            0x0B, 0x38, 0, 1, 0, 0x81, 6,
        ];
        let m = Mouse::parse(&d, 8).unwrap();
        // The wheel is one bit wide here: the saved size and count, of which it is the first.
        let report = [2, 0b100, 0xFF, 0x2F, 0x00, 1];
        let want = ([0, 0, 1, 0, 0], -1, 2, 1);
        assert_eq!(m.packet(&report).map(motion), Some(want));
        assert_eq!(m.packet(&[1, 0, 0, 0, 0, 0]), None);
        assert_eq!(m.packet(&[]), None);
    }

    #[test]
    fn unusable_descriptors_are_refused() {
        let mut tablet = QEMU;
        tablet[49] = 2; // absolute X and Y
        assert_eq!(Mouse::parse(&tablet, 8), None);
        for bad in [
            &[][..],
            &[0xB4],                                       // nothing saved
            &[0x85, 0],                                    // report ID 0
            &[0xFE, 9, 0],                                 // a long item past the end
            &[0x77, 255, 255, 255, 255, 0x95, 2, 0x81, 2], // sizes that overflow
            &[0x75, 1, 0x97, 0, 0, 0, 1, 0x81, 2],         // longer than a packet
        ] {
            assert_eq!(Mouse::parse(bad, 1024), None, "{bad:02x?}");
        }
        for n in 0..WIDE.len() - 12 {
            assert_eq!(Mouse::parse(&WIDE[..n], 8), None, "{n}");
        }
        for (at, bits) in [(2, 6), (4, 17), (6, 255), (8, 17)] {
            let mut m = Mouse::BOOT.encode();
            m[at] = bits;
            assert_eq!(Mouse::decode(&m), None);
        }
    }

    /// Whatever a descriptor says, its layout survives the channel and reads any report.
    #[test]
    fn changed_descriptors_do_no_harm() {
        for at in 0..WIDE.len() {
            for value in 0..=255 {
                let mut d = WIDE;
                d[at] = value;
                for packet in [8, 1024] {
                    let Some(m) = Mouse::parse(&d, packet) else {
                        continue;
                    };
                    assert_eq!(Mouse::decode(&m.encode()), Some(m));
                    for n in 0..=REPORT {
                        if let Some(p) = m.packet(&[0xA5; REPORT][..n]) {
                            assert!([p.dx, p.dy].iter().all(|&v| i16::try_from(v).is_ok()));
                        }
                    }
                }
            }
        }
    }
}
