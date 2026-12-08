//! Pure xHCI capability-envelope and resource validation. Input is a copied
//! little-endian register snapshot, never an MMIO slice. A successful parse is
//! metadata, not permission to claim/map a device or activate DMA.
//! Fields: xHCI 1.2b sections 5.3–5.5; policy: P7-USB-Integration.md.
use core::ops::Range;

use crate::pci::{Bar, BarKind};

use super::{Error, transfer::ContextSize};

pub const MAX_SCRATCHPADS: u16 = 31;
pub const DMA_PAGE_CAP: u16 = crate::dma::Owner::Xhci.cap() as u16;

pub(super) fn require_4k(page_sizes: u32) -> Result<(), Error> {
    if page_sizes & 1 == 0 {
        return Err(Error::Unsupported);
    }
    if page_sizes & 0xffff_0000 != 0 {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registers {
    pub capability: Range<u64>,
    pub operational: Range<u64>,
    pub ports: Range<u64>,
    pub runtime: Range<u64>,
    pub doorbells: Range<u64>,
    /// Only this header is range-checked here. Its chain/payloads still require
    /// the bounded extended-capability walker before controller activation.
    pub first_extended: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capabilities {
    bar_size: u64,
    version: u16,
    max_slots: u8,
    max_interrupters: u16,
    max_ports: u8,
    scratchpads: u16,
    address_bits: u8,
    context_size: ContextSize,
    registers: Registers,
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    // Private: parse validates the complete fixed snapshot before any access.
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn span(offset: u64, bytes: u64, bar: &Bar) -> Result<Range<u64>, Error> {
    let end = offset.checked_add(bytes).ok_or(Error::Invalid)?;
    if offset & 3 != 0 || end > bar.size {
        return Err(Error::Invalid);
    }
    bar.base.checked_add(end).ok_or(Error::Invalid)?;
    Ok(offset..end)
}

fn overlaps(a: &Range<u64>, b: &Range<u64>) -> bool {
    a.start < b.end && b.start < a.end
}

impl Capabilities {
    /// Snapshot includes through RTSOFF (28 bytes) for 1.0 and HCCPARAMS2
    /// (32 bytes) for 1.1/1.2. Extra captured bytes are ignored. Reuses PCI's
    /// whole-BAR aperture check; no destructive sizing or resource assignment.
    pub fn parse(bytes: &[u8], bar: &Bar, aperture: Range<u64>) -> Result<Self, Error> {
        if bytes.len() < 0x1c
            || bar.index != 0
            || bar.kind == BarKind::Io
            || bar.base == 0
            || bar.base & 3 != 0
            || bar.size < 0x20
            || bar.base.checked_add(bar.size) != Some(bar.end)
            || aperture.start >= aperture.end
            || !bar.within(aperture)
            || bar.end > 1 << 47
        {
            return Err(Error::Invalid);
        }
        let version = (word(bytes, 0) >> 16) as u16;
        // Named released revisions, not arbitrary values between BCD revisions.
        if !matches!(version, 0x0100 | 0x0110 | 0x0120) {
            return Err(Error::Unsupported);
        }
        if version >= 0x0110 && bytes.len() < 0x20 {
            return Err(Error::Invalid);
        }
        let length = u64::from(bytes[0]);
        if length < 0x20 || length & 3 != 0 {
            return Err(Error::Invalid);
        }
        let hcs1 = word(bytes, 4);
        let max_slots = hcs1 as u8;
        let max_interrupters = ((hcs1 >> 8) & 0x7ff) as u16;
        let max_ports = (hcs1 >> 24) as u8;
        if max_slots == 0 || !(1..=1024).contains(&max_interrupters) || max_ports == 0 {
            return Err(Error::Invalid);
        }
        if max_ports > 16 {
            return Err(Error::Unsupported);
        }
        let hcs2 = word(bytes, 8);
        let scratchpads = ((((hcs2 >> 21) & 31) << 5) | ((hcs2 >> 27) & 31)) as u16;
        if scratchpads > MAX_SCRATCHPADS {
            return Err(Error::Unsupported);
        }
        let hcc1 = word(bytes, 0x10);
        let db = u64::from(word(bytes, 0x14));
        let rt = u64::from(word(bytes, 0x18));
        if db & 3 != 0 || rt & 31 != 0 {
            return Err(Error::Invalid);
        }
        let capability = span(0, length, bar)?;
        // Exclude the entire operational region, including reserved holes up
        // to the first port register. Holes are not spare capability storage.
        let operational = span(length, 0x400, bar)?;
        let ports = span(length + 0x400, 16 * u64::from(max_ports), bar)?;
        let runtime = span(rt, 0x20 + 0x20 * u64::from(max_interrupters), bar)?;
        let doorbells = span(db, 4 * (u64::from(max_slots) + 1), bar)?;
        let regions = [&capability, &operational, &ports, &runtime, &doorbells];
        for (i, a) in regions.iter().enumerate() {
            if regions[i + 1..].iter().any(|b| overlaps(a, b)) {
                return Err(Error::Invalid);
            }
        }
        let extended = u64::from(hcc1 >> 16) * 4;
        let first_extended = (extended != 0).then_some(extended);
        let caps = Self {
            bar_size: bar.size,
            version,
            max_slots,
            max_interrupters,
            max_ports,
            scratchpads,
            address_bits: if hcc1 & 1 != 0 { 64 } else { 32 },
            context_size: if hcc1 & 4 != 0 {
                ContextSize::Bytes64
            } else {
                ContextSize::Bytes32
            },
            registers: Registers {
                capability,
                operational,
                ports,
                runtime,
                doorbells,
                first_extended,
            },
        };
        if let Some(offset) = first_extended {
            caps.extended_range(offset, 4)?;
        }
        Ok(caps)
    }

    pub fn version(&self) -> u16 {
        self.version
    }
    pub fn max_slots(&self) -> u8 {
        self.max_slots
    }
    pub fn max_interrupters(&self) -> u16 {
        self.max_interrupters
    }
    pub fn max_ports(&self) -> u8 {
        self.max_ports
    }
    pub fn scratchpads(&self) -> u16 {
        self.scratchpads
    }
    pub fn address_bits(&self) -> u8 {
        self.address_bits
    }
    pub fn context_size(&self) -> ContextSize {
        self.context_size
    }
    pub fn registers(&self) -> &Registers {
        &self.registers
    }

    /// Shared first-header/full-record envelope check for copied extended data.
    pub(super) fn extended_range(&self, offset: u64, bytes: u64) -> Result<Range<u64>, Error> {
        let end = offset.checked_add(bytes).ok_or(Error::Invalid)?;
        let range = offset..end;
        let r = &self.registers;
        if offset < 0x20
            || offset & 3 != 0
            || end > self.bar_size
            || [&r.operational, &r.ports, &r.runtime, &r.doorbells]
                .iter()
                .any(|r| overlaps(&range, r))
        {
            return Err(Error::Invalid);
        }
        Ok(range)
    }

    /// Called only after a separately acquired Operational.PAGESIZE snapshot.
    /// Does not read it or prove that the caller has safely obtained MMIO access.
    pub fn admit(&self, page_sizes: u32, resources: Resources) -> Result<u16, Error> {
        require_4k(page_sizes)?;
        resources.pages(self)
    }
}

/// Peak allocation plan, with one page per input/output context, ring and bounce
/// buffer. Includes quarantined pages and an additional recovery bounce page.
/// This is not the unpublished allocator interface, nor a live budget counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resources {
    pub slots: u8,
    /// Includes EP0; one ring page per endpoint, per slot.
    pub endpoints_per_slot: u8,
    pub transfers: u8,
    pub quarantined_pages: u16,
}

impl Resources {
    fn pages(self, caps: &Capabilities) -> Result<u16, Error> {
        if !(1..=8).contains(&self.slots)
            || self.slots > caps.max_slots
            || !(1..=8).contains(&self.endpoints_per_slot)
            || !(1..=32).contains(&self.transfers)
            || u16::from(self.transfers)
                > u16::from(self.slots) * u16::from(self.endpoints_per_slot)
        {
            return Err(Error::Invalid);
        }
        // DCBAA + ERST + command/event rings + reserved recovery payload.
        let fixed = 5 + if caps.scratchpads == 0 {
            0
        } else {
            caps.scratchpads + 1
        };
        let active = fixed
            + u16::from(self.slots) * (2 + u16::from(self.endpoints_per_slot))
            + u16::from(self.transfers);
        let total = active
            .checked_add(self.quarantined_pages)
            .ok_or(Error::Full)?;
        if total > DMA_PAGE_CAP {
            return Err(Error::Full);
        }
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(bytes: &mut [u8; 32], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn fixture() -> [u8; 32] {
        let mut bytes = [0; 32];
        set(&mut bytes, 0, 0x0100_0040);
        set(&mut bytes, 4, (4 << 24) | (1 << 8) | 8);
        set(&mut bytes, 0x10, (8 << 16) | 1); // xECP at 0x20, AC64.
        set(&mut bytes, 0x14, 0x2000);
        set(&mut bytes, 0x18, 0x1000);
        bytes
    }
    fn bar() -> Bar {
        Bar {
            index: 0,
            kind: BarKind::Memory64,
            prefetchable: false,
            base: 0x8000_0000,
            size: 0x4000,
            end: 0x8000_4000,
        }
    }
    fn parse(bytes: &[u8]) -> Result<Capabilities, Error> {
        Capabilities::parse(bytes, &bar(), 0..(1 << 32))
    }
    fn resources() -> Resources {
        Resources {
            slots: 2,
            endpoints_per_slot: 2,
            transfers: 4,
            quarantined_pages: 0,
        }
    }

    #[test]
    fn decodes_snapshot_and_register_envelopes() {
        let caps = parse(&fixture()).unwrap();
        assert_eq!(
            (
                caps.version(),
                caps.max_slots(),
                caps.max_interrupters(),
                caps.max_ports()
            ),
            (0x100, 8, 1, 4)
        );
        assert_eq!(caps.address_bits(), 64);
        assert_eq!(caps.context_size(), ContextSize::Bytes32);
        assert_eq!(
            caps.registers(),
            &Registers {
                capability: 0..0x40,
                operational: 0x40..0x440,
                ports: 0x440..0x480,
                runtime: 0x1000..0x1040,
                doorbells: 0x2000..0x2024,
                first_extended: Some(0x20)
            }
        );
        assert_eq!(caps.admit(1, resources()), Ok(17));
        let mut bytes = fixture();
        set(&mut bytes, 0, 0x0120_0040);
        set(&mut bytes, 0x10, 4);
        let caps = parse(&bytes).unwrap();
        assert_eq!(caps.version(), 0x120);
        assert_eq!(caps.address_bits(), 32);
        assert_eq!(caps.context_size(), ContextSize::Bytes64);
        assert_eq!(caps.registers().first_extended, None);
    }

    #[test]
    fn truncated_versions_and_controller_counts() {
        for version in [0x100u32, 0x110, 0x120] {
            let mut bytes = fixture();
            set(&mut bytes, 0, (version << 16) | 0x40);
            let required = if version == 0x100 { 28 } else { 32 };
            for length in 0..required {
                assert!(parse(&bytes[..length]).is_err());
            }
            assert!(parse(&bytes[..required]).is_ok());
        }
        for version in [0, 0x90, 0x105, 0x130, 0xffff] {
            let mut bytes = fixture();
            set(&mut bytes, 0, (version << 16) | 0x40);
            assert_eq!(parse(&bytes), Err(Error::Unsupported));
        }
        for hcs1 in [
            0,
            (4 << 24) | (1 << 8),
            (4 << 24) | 8,
            (1 << 8) | 8,
            (4 << 24) | (1025 << 8) | 8,
        ] {
            let mut bytes = fixture();
            set(&mut bytes, 4, hcs1);
            assert!(parse(&bytes).is_err());
        }
        let mut bytes = fixture();
        set(&mut bytes, 4, (16 << 24) | (1024 << 8) | 255);
        set(&mut bytes, 0x14, 0x10000);
        let large = Bar {
            size: 0x20000,
            end: bar().base + 0x20000,
            ..bar()
        };
        let caps = Capabilities::parse(&bytes, &large, 0..(1 << 32)).unwrap();
        assert_eq!(
            (caps.max_slots(), caps.max_interrupters(), caps.max_ports()),
            (255, 1024, 16)
        );
        set(&mut bytes, 4, (17 << 24) | (1 << 8) | 8);
        assert_eq!(parse(&bytes), Err(Error::Unsupported));
    }

    #[test]
    fn offsets_require_alignment_nonoverlap_and_complete_extents() {
        for (offset, value) in [
            (0, 0x0100_001c),
            (0, 0x0100_0021),
            (0x14, 0x2001),
            (0x18, 0x1004),
            (0x14, 0),
            (0x18, 0x40),
            (0x14, 0x440),
            (0x14, 0x1000),
            (0x18, 0x2000),
            (0x14, 0x3ffc),
            (0x18, 0x3fe0),
            (0x14, 0xffff_fffc),
            (0x18, 0xffff_ffe0),
            (0x10, 7 << 16),
            (0x10, 0x10 << 16),
            (0x10, 0x110 << 16),
            (0x10, 0x400 << 16),
            (0x10, 0x800 << 16),
            (0x10, 0x1000 << 16),
        ] {
            let mut bytes = fixture();
            set(&mut bytes, offset, value);
            assert!(parse(&bytes).is_err(), "offset={offset:x} value={value:x}");
        }
        let mut bytes = fixture();
        set(&mut bytes, 0x14, 0x3fdc); // exactly ends at BAR boundary.
        assert!(parse(&bytes).is_ok());
        set(&mut bytes, 0x14, 0x3fe0);
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn bar_aperture_and_address_overflow() {
        let bytes = fixture();
        for bad in [
            Bar {
                kind: BarKind::Io,
                ..bar()
            },
            Bar { index: 2, ..bar() },
            Bar { base: 0, ..bar() },
            Bar {
                base: bar().base + 1,
                ..bar()
            },
            Bar {
                end: bar().end - 1,
                ..bar()
            },
            Bar {
                base: u64::MAX - 0x3fff,
                end: 0,
                ..bar()
            },
            Bar {
                base: 1 << 47,
                end: (1 << 47) + 0x4000,
                ..bar()
            },
            Bar {
                size: 0x10,
                end: bar().base + 0x10,
                ..bar()
            },
        ] {
            assert!(Capabilities::parse(&bytes, &bad, 0..u64::MAX).is_err());
        }
        for aperture in [bar().base + 4..bar().end, bar().base..bar().end - 1, 1..1] {
            assert!(Capabilities::parse(&bytes, &bar(), aperture).is_err());
        }
        assert!(Capabilities::parse(&bytes, &bar(), bar().base..bar().end).is_ok());
    }

    #[test]
    fn operational_reserved_holes_are_not_other_register_regions() {
        for offset in [0x7c, 0x100, 0x43c] {
            let mut bytes = fixture();
            set(&mut bytes, 0x10, (offset / 4) << 16);
            assert_eq!(parse(&bytes), Err(Error::Invalid));
        }
        for register in [0x14, 0x18] {
            let mut bytes = fixture();
            set(&mut bytes, register, 0x200);
            assert_eq!(parse(&bytes), Err(Error::Invalid));
        }
        let mut bytes = fixture();
        set(&mut bytes, 0x10, (0x480 / 4) << 16);
        assert!(parse(&bytes).is_ok()); // after the complete operational/port area.
    }

    #[test]
    fn scratchpad_page_sizes_and_resource_budget() {
        let mut bytes = fixture();
        set(&mut bytes, 8, 31 << 27);
        let caps = parse(&bytes).unwrap();
        assert_eq!(caps.scratchpads(), 31);
        assert_eq!(caps.admit(1, resources()), Ok(49));
        assert_eq!(caps.admit(0, resources()), Err(Error::Unsupported));
        assert_eq!(caps.admit(2, resources()), Err(Error::Unsupported));
        assert_eq!(caps.admit(0x10001, resources()), Err(Error::Invalid));
        assert!(caps.admit(3, resources()).is_ok()); // 4 KiB plus another supported size.
        let exact = Resources {
            slots: 8,
            endpoints_per_slot: 4,
            transfers: 26,
            quarantined_pages: 1,
        };
        assert_eq!(caps.admit(1, exact), Ok(112));
        assert_eq!(
            caps.admit(
                1,
                Resources {
                    quarantined_pages: 2,
                    ..exact
                }
            ),
            Err(Error::Full)
        );
        assert_eq!(
            caps.admit(
                1,
                Resources {
                    quarantined_pages: u16::MAX,
                    ..exact
                }
            ),
            Err(Error::Full)
        );
        for count in [32u32, 33, 1023] {
            set(&mut bytes, 8, ((count >> 5) << 21) | ((count & 31) << 27));
            assert_eq!(parse(&bytes), Err(Error::Unsupported));
        }
    }

    #[test]
    fn resource_limits_are_not_silently_clamped() {
        let caps = parse(&fixture()).unwrap();
        for bad in [
            Resources {
                slots: 0,
                ..resources()
            },
            Resources {
                slots: 9,
                ..resources()
            },
            Resources {
                endpoints_per_slot: 0,
                ..resources()
            },
            Resources {
                endpoints_per_slot: 9,
                ..resources()
            },
            Resources {
                transfers: 0,
                ..resources()
            },
            Resources {
                transfers: 33,
                ..resources()
            },
            Resources {
                transfers: 5,
                ..resources()
            },
        ] {
            assert_eq!(caps.admit(1, bad), Err(Error::Invalid));
        }
        assert_eq!(
            caps.admit(
                1,
                Resources {
                    slots: 8,
                    endpoints_per_slot: 8,
                    transfers: 32,
                    quarantined_pages: 0
                }
            ),
            Err(Error::Full)
        );
        let mut bytes = fixture();
        set(&mut bytes, 4, (4 << 24) | (1 << 8) | 1);
        assert_eq!(
            parse(&bytes).unwrap().admit(1, resources()),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn malformed_snapshot_sweep_never_panics_or_returns_invalid_ranges() {
        for offset in 0..32 {
            for value in 0..=255 {
                let mut bytes = fixture();
                bytes[offset] = value;
                if let Ok(caps) = parse(&bytes) {
                    let r = caps.registers();
                    for span in [
                        &r.capability,
                        &r.operational,
                        &r.ports,
                        &r.runtime,
                        &r.doorbells,
                    ] {
                        assert!(span.start < span.end && span.end <= bar().size);
                    }
                    // A mutation may reduce MaxSlots below this requested plan.
                    if let Ok(pages) = caps.admit(1, resources()) {
                        assert!(pages <= DMA_PAGE_CAP);
                    }
                }
            }
        }
    }
}
