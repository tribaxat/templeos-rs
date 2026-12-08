//! Pure conventional PCI configuration decoding. Supplied BAR probes must have
//! been collected under exclusive ownership with decoding disabled and restored;
//! this module performs no accesses and cannot establish those preconditions.
use alloc::vec::Vec;
use core::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidBdf,
    InvalidRegister,
    Truncated,
    Unsupported,
    /// PCIe Configuration Request Retry Status; caller needs a bounded retry policy.
    Retry,
    InvalidBar,
    Unassigned,
    AddressOverflow,
    NoMemory,
}

/// Segment zero, conventional 8-bit bus / 5-bit device / 3-bit function address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bdf {
    bus: u8,
    device: u8,
    function: u8,
}

impl Bdf {
    pub fn new(bus: u16, device: u16, function: u16) -> Result<Self, Error> {
        if bus > 255 || device > 31 || function > 7 {
            return Err(Error::InvalidBdf);
        }
        Ok(Self {
            bus: bus as u8,
            device: device as u8,
            function: function as u8,
        })
    }

    /// CF8 selector for an aligned DWORD below 0x100. Does not access CF8/CFC.
    pub fn config_address(self, offset: u16) -> Result<u32, Error> {
        if offset > 0xfc || !offset.is_multiple_of(4) {
            return Err(Error::InvalidRegister);
        }
        Ok(0x8000_0000
            | (u32::from(self.bus) << 16)
            | (u32::from(self.device) << 11)
            | (u32::from(self.function) << 8)
            | u32::from(offset))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Endpoint,
    Bridge,
}

impl Layout {
    pub fn bar_count(self) -> usize {
        match self {
            Self::Endpoint => 6,
            Self::Bridge => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Controller {
    Ahci,
    Nvme,
    Xhci,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub vendor: u16,
    pub device: u16,
    pub command: u16,
    pub revision: u8,
    /// Base class, subclass, programming interface (not wire byte order).
    pub class: [u8; 3],
    pub layout: Layout,
    pub multifunction: bool,
}

impl Header {
    /// First 64 bytes of an unshifted little-endian configuration snapshot. None
    /// means vendor FFFF (absent); no assumptions are made about the other bytes.
    pub fn decode(bytes: &[u8]) -> Result<Option<Self>, Error> {
        if bytes.len() < 64 {
            return Err(Error::Truncated);
        }
        let vendor = u16::from_le_bytes([bytes[0], bytes[1]]);
        if vendor == 0xffff {
            return Ok(None);
        }
        if vendor == 1 {
            return Err(Error::Retry);
        }
        let layout = match bytes[14] & 0x7f {
            0 => Layout::Endpoint,
            1 => Layout::Bridge,
            _ => return Err(Error::Unsupported),
        };
        Ok(Some(Self {
            vendor,
            device: u16::from_le_bytes([bytes[2], bytes[3]]),
            command: u16::from_le_bytes([bytes[4], bytes[5]]),
            revision: bytes[8],
            class: [bytes[11], bytes[10], bytes[9]],
            layout,
            multifunction: bytes[14] & 0x80 != 0,
        }))
    }

    /// Only type-0 functions are candidates for these controller drivers.
    pub fn controller(&self) -> Option<Controller> {
        if self.layout != Layout::Endpoint {
            return None;
        }
        match self.class {
            [1, 6, 1] => Some(Controller::Ahci),
            [1, 8, 2] => Some(Controller::Nvme),
            [0x0c, 3, 0x30] => Some(Controller::Xhci),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarKind {
    Io,
    Memory32,
    Memory64,
}

/// Validated address description, not a mapping or a DMA allocation. The exclusive
/// end must fit u64; a region ending at 2^64 is deliberately unsupported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    /// Lower DWORD index; the upper half of Memory64 is never a separate Bar.
    pub index: u8,
    pub kind: BarKind,
    pub prefetchable: bool,
    pub base: u64,
    pub size: u64,
    pub end: u64,
}

impl Bar {
    /// Whole extent within a caller-supplied bus-address aperture. This says
    /// nothing about CPU translation, cache attributes or resource ownership.
    pub fn within(&self, aperture: Range<u64>) -> bool {
        aperture.start <= self.base && self.end <= aperture.end
    }
}

/// Decode all ordinary BAR DWORDs from 0x10 onward. Each slice must have exactly
/// layout.bar_count() entries (6 for type 0, 2 for type 1). `probe` is the readback
/// after writing all ones to each complete BAR, including BOTH halves of Memory64.
/// Unimplemented (original=probe=0) slots are omitted. Base zero is rejected as
/// unassigned by project policy; no resources are assigned or reprogrammed here.
pub fn decode_bars(layout: Layout, original: &[u32], probe: &[u32]) -> Result<Vec<Bar>, Error> {
    let count = layout.bar_count();
    if original.len() < count || probe.len() < count {
        return Err(Error::Truncated);
    }
    if original.len() != count || probe.len() != count {
        return Err(Error::InvalidBar);
    }
    let mut bars = Vec::new();
    bars.try_reserve_exact(count).map_err(|_| Error::NoMemory)?;
    let mut i = 0;
    while i < count {
        let (raw, mask) = (original[i], probe[i]);
        if raw == 0 && mask == 0 {
            i += 1;
            continue;
        }
        let (kind, base, mask, width, prefetchable) = if raw & 1 != 0 {
            // I/O bit 1 is reserved; bits 31:16 may be hardwired zero.
            if raw & 2 != 0 || mask & 3 != 1 {
                return Err(Error::InvalidBar);
            }
            let width = if mask >> 16 == 0 {
                0xffff
            } else {
                u32::MAX as u64
            };
            (
                BarKind::Io,
                u64::from(raw & !3),
                u64::from(mask & !3),
                width,
                false,
            )
        } else {
            if raw & 15 != mask & 15 {
                return Err(Error::InvalidBar);
            }
            let prefetchable = raw & 8 != 0;
            match (raw >> 1) & 3 {
                0 => (
                    BarKind::Memory32,
                    u64::from(raw & !15),
                    u64::from(mask & !15),
                    u32::MAX as u64,
                    prefetchable,
                ),
                2 => {
                    if i + 1 >= count {
                        return Err(Error::Truncated);
                    }
                    (
                        BarKind::Memory64,
                        (u64::from(original[i + 1]) << 32) | u64::from(raw & !15),
                        (u64::from(probe[i + 1]) << 32) | u64::from(mask & !15),
                        u64::MAX,
                        prefetchable,
                    )
                }
                // Encoding 01 (legacy below-1-MiB) and 11 are unsupported.
                _ => return Err(Error::Unsupported),
            }
        };
        // Inversion in the BAR's address width must yield a contiguous low mask.
        let size = ((!mask) & width)
            .checked_add(1)
            .ok_or(Error::AddressOverflow)?;
        if !size.is_power_of_two() || mask == 0 || base & !mask != 0 {
            return Err(Error::InvalidBar);
        }
        if (kind == BarKind::Io && size > 256) || (kind == BarKind::Memory32 && size > (1 << 31)) {
            return Err(Error::Unsupported);
        }
        if base == 0 {
            return Err(Error::Unassigned);
        }
        let end = base.checked_add(size).ok_or(Error::AddressOverflow)?;
        bars.push(Bar {
            index: i as u8,
            kind,
            prefetchable,
            base,
            size,
            end,
        });
        i += if kind == BarKind::Memory64 { 2 } else { 1 };
    }
    Ok(bars)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(class: [u8; 3], layout: u8) -> [u8; 64] {
        let mut b = [0; 64];
        b[..12].copy_from_slice(&[
            0x86, 0x80, 0x22, 0x29, 7, 0, 0x10, 0, 2, class[2], class[1], class[0],
        ]);
        b[14] = layout;
        b
    }

    #[test]
    fn bdf_and_config_address() {
        assert_eq!(
            Bdf::new(0, 31, 2).unwrap().config_address(0x24),
            Ok(0x8000_fa24)
        );
        assert_eq!(
            Bdf::new(255, 31, 7).unwrap().config_address(0xfc),
            Ok(0x80ff_fffc)
        );
        for (bus, device, function) in [(256, 0, 0), (0, 32, 0), (0, 0, 8), (u16::MAX, 0, 0)] {
            assert_eq!(Bdf::new(bus, device, function), Err(Error::InvalidBdf));
        }
        for offset in [1, 2, 3, 0xff, 0x100, u16::MAX] {
            assert_eq!(
                Bdf::new(0, 0, 0).unwrap().config_address(offset),
                Err(Error::InvalidRegister)
            );
        }
    }

    #[test]
    fn header_layout_and_controller_classification() {
        for (class, controller) in [
            ([1, 6, 1], Controller::Ahci),
            ([1, 8, 2], Controller::Nvme),
            ([0x0c, 3, 0x30], Controller::Xhci),
        ] {
            let b = header(class, 0x80);
            let h = Header::decode(&b).unwrap().unwrap();
            assert_eq!(
                (h.vendor, h.device, h.command, h.revision),
                (0x8086, 0x2922, 7, 2)
            );
            assert!(h.multifunction);
            assert_eq!(h.controller(), Some(controller));
            for n in 0..64 {
                assert_eq!(Header::decode(&b[..n]), Err(Error::Truncated));
            }
            let bridge = Header::decode(&header(class, 1)).unwrap().unwrap();
            assert_eq!(bridge.controller(), None);
            assert_eq!(bridge.layout.bar_count(), 2);
        }
        assert_eq!(Header::decode(&[0xff; 64]), Ok(None));
        let mut b = header([1, 6, 0], 0);
        assert_eq!(Header::decode(&b).unwrap().unwrap().controller(), None);
        b[..2].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(Header::decode(&b), Err(Error::Retry));
        for layout in [2, 3, 0x7f, 0xff] {
            assert_eq!(
                Header::decode(&header([0; 3], layout)),
                Err(Error::Unsupported)
            );
        }
    }

    #[test]
    fn golden_memory_io_and_upper_bar_pair() {
        let bars = decode_bars(
            Layout::Endpoint,
            &[0x8000_000c, 0x12, 0xc001, 0xfebf_0000, 0, 0],
            &[0xffff_c00c, 0xffff_ffff, 0x0000_ff01, 0xffff_f000, 0, 0],
        )
        .unwrap();
        assert_eq!(
            bars,
            [
                Bar {
                    index: 0,
                    kind: BarKind::Memory64,
                    prefetchable: true,
                    base: 0x12_8000_0000,
                    size: 0x4000,
                    end: 0x12_8000_4000
                },
                Bar {
                    index: 2,
                    kind: BarKind::Io,
                    prefetchable: false,
                    base: 0xc000,
                    size: 0x100,
                    end: 0xc100
                },
                Bar {
                    index: 3,
                    kind: BarKind::Memory32,
                    prefetchable: false,
                    base: 0xfebf_0000,
                    size: 0x1000,
                    end: 0xfebf_1000
                },
            ]
        );
        assert!(bars[2].within(0..(1 << 32)));
        assert!(!bars[0].within(0..(1 << 32)));
        assert!(bars[0].within(bars[0].base..bars[0].end));
        assert!(!bars[0].within(bars[0].base + 1..bars[0].end));
        assert!(!bars[0].within(0..bars[0].end - 1));
        let io32 = decode_bars(Layout::Bridge, &[0x1234_0001, 0], &[0xffff_ff01, 0]).unwrap();
        assert_eq!((io32[0].base, io32[0].size), (0x1234_0000, 256));
        assert!(
            decode_bars(Layout::Endpoint, &[0; 6], &[0; 6])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn malformed_truncated_reserved_and_upper_bar() {
        for n in 0..6 {
            assert_eq!(
                decode_bars(Layout::Endpoint, &[0; 6][..n], &[0; 6]),
                Err(Error::Truncated)
            );
            assert_eq!(
                decode_bars(Layout::Endpoint, &[0; 6], &[0; 6][..n]),
                Err(Error::Truncated)
            );
        }
        assert_eq!(
            decode_bars(Layout::Bridge, &[0; 6], &[0; 6]),
            Err(Error::InvalidBar)
        );
        for (raw, probe, error) in [
            ([0, 4], [0, 0xffff_f004], Error::Truncated),
            ([0x1002, 0], [0xffff_f002, 0], Error::Unsupported),
            ([0x1006, 0], [0xffff_f006, 0], Error::Unsupported),
            ([0xc003, 0], [0xffff_ff01, 0], Error::InvalidBar),
            ([0xc001, 0], [0xffff_ff03, 0], Error::InvalidBar),
            ([0x1000, 0], [0xffff_f008, 0], Error::InvalidBar),
            ([0x1000, 0], [0xffff_d000, 0], Error::InvalidBar),
            ([0x1800, 0], [0xffff_f000, 0], Error::InvalidBar),
            ([0x1000, 0], [0, 0], Error::InvalidBar),
            ([0, 0], [0xffff_f000, 0], Error::Unassigned),
            ([0x10001, 0], [0xff01, 0], Error::InvalidBar),
            ([0xc001, 0], [0xffff_fc01, 0], Error::Unsupported),
            (
                [0xffff_f004, 0xffff_ffff],
                [0xffff_f004, 0xffff_ffff],
                Error::AddressOverflow,
            ),
            ([4, 0], [4, 0], Error::AddressOverflow),
        ] {
            assert_eq!(
                decode_bars(Layout::Bridge, &raw, &probe),
                Err(error),
                "{raw:x?} / {probe:x?}"
            );
        }
        let mut raw = [0; 6];
        let mut probe = [0; 6];
        raw[5] = 4;
        probe[5] = 0xffff_f004;
        assert_eq!(
            decode_bars(Layout::Endpoint, &raw, &probe),
            Err(Error::Truncated)
        );
    }

    #[test]
    fn extent_and_size_boundaries() {
        for (raw, probe, base, size, end) in [
            ([0xffff_fff0, 0], [0xffff_fff0, 0], 0xffff_fff0, 16, 1 << 32),
            (
                [0x8000_0000, 0],
                [0x8000_0000, 0],
                0x8000_0000,
                1 << 31,
                1 << 32,
            ),
            ([0xfffd, 0], [0xfffd, 0], 0xfffc, 4, 1 << 16),
            ([0xffff_fffd, 0], [0xffff_fffd, 0], 0xffff_fffc, 4, 1 << 32),
            ([4, 2], [4, 0xffff_ffff], 2 << 32, 1 << 32, 3 << 32),
            ([4, 4], [4, 0xffff_fffe], 4 << 32, 2 << 32, 6 << 32),
            ([0x14, 0], [0xffff_fff4, 0xffff_ffff], 16, 16, 32),
        ] {
            let b = decode_bars(Layout::Bridge, &raw, &probe).unwrap();
            assert_eq!((b[0].base, b[0].size, b[0].end), (base, size, end));
        }
        // A noncontiguous upper mask must not be mistaken for a small BAR.
        assert_eq!(
            decode_bars(Layout::Bridge, &[0x1004, 1], &[0xffff_f004, 0xffff_fffd]),
            Err(Error::InvalidBar)
        );
    }

    #[test]
    fn deterministic_mutation_never_panics() {
        let mut x = 0x1234_5678u32;
        for _ in 0..4096 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let mut raw = [0; 6];
            let mut probe = [0; 6];
            raw[x as usize % 6] = x;
            probe[x as usize % 6] = x.rotate_left(9);
            let _ = decode_bars(Layout::Endpoint, &raw, &probe);
            let _ = Header::decode(&[x as u8; 64]);
        }
    }
}
