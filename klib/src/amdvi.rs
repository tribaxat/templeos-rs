//! The AMD I/O virtualization tables (AMD-Vi) for driver processes behind an AMD IOMMU (#855,
//! D31): the ACPI table that describes the unit (IVRS), and the encodings of its device table,
//! page tables, commands and event log, after AMD's specification 48882 revision 2.62. The
//! kernel writes what this module computes; no memory or register is touched here.
//!
//! A device is blocked by a present page table that is empty. An entry that is not valid
//! (V=0) would let its DMA pass, and so does QEMU 11.1 for one with no page table (Mode=0),
//! even without its read and write permission.
use crate::vtd;

type Result<T> = core::result::Result<T, &'static str>;

const HEADER: usize = 48;
/// Present, for device table and page table entries.
const P: u64 = 1;
/// Read and write permission (IR, IW), at the same place in both kinds of entry.
const RW: u64 = 3 << 61;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

fn u16_at(t: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*t.get(at..)?.first_chunk()?))
}

fn u64_at(t: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*t.get(at..)?.first_chunk()?))
}

/// The devices one entry of a hardware block (IVHD) or a memory block (IVMD) names, both ends
/// included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Devices {
    first: u16,
    last: u16,
    /// The requester ID these devices use instead of their own.
    alias: Option<u16>,
    /// An I/O APIC or HPET, by the requester ID of its interrupts.
    special: bool,
}

impl Devices {
    fn has(&self, id: u16) -> bool {
        (self.first..=self.last).contains(&id)
    }
}

/// The next entry of an IVHD block, if it names devices, and the bytes after it. A range is
/// two entries, its start and its end.
fn entry(t: &[u8]) -> Result<(Option<Devices>, &[u8])> {
    const CUT: &str = "IVHD entry past its block";
    let kind = *t.first().ok_or(CUT)?;
    let len = match kind {
        0..=0x3f => 4,
        0x40..=0x7f => 8,
        _ => return Err("unknown IVHD entry"),
    };
    let (e, rest) = t.split_at_checked(len).ok_or(CUT)?;
    let id = u16_at(e, 1).ok_or(CUT)?;
    let alias = match kind {
        0x42 | 0x43 => Some(u16_at(e, 5).ok_or(CUT)?),
        _ => None,
    };
    let range = |first, last| Devices {
        first,
        last,
        alias,
        special: kind == 0x48,
    };
    match kind {
        0 => Ok((None, rest)),
        1 => Ok((Some(range(0, u16::MAX)), rest)),
        2 | 0x42 | 0x46 => Ok((Some(range(id, id)), rest)),
        0x48 => {
            let id = u16_at(e, 5).ok_or(CUT)?;
            Ok((Some(range(id, id)), rest))
        }
        3 | 0x43 | 0x47 => {
            let (end, rest) = rest.split_at_checked(4).ok_or(CUT)?;
            let last = u16_at(end, 1).ok_or(CUT)?;
            if end[0] != 4 || last < id {
                return Err("IVHD range without its end");
            }
            Ok((Some(range(id, last)), rest))
        }
        _ => Err("unknown IVHD entry"),
    }
}

/// The devices the entries of an IVHD block name; `parse` has checked them.
fn devices(mut t: &[u8]) -> impl Iterator<Item = Devices> {
    core::iter::from_fn(move || {
        while !t.is_empty() {
            let (d, rest) = entry(t).ok()?;
            t = rest;
            if d.is_some() {
                return d;
            }
        }
        None
    })
}

/// The next block of the table (type, length, contents) and the bytes after it.
fn block(t: &[u8]) -> Result<(&[u8], &[u8])> {
    let len = u16_at(t, 2).ok_or("IVRS block past the table")?;
    if len < 24 {
        return Err("IVRS block too short");
    }
    t.split_at_checked(usize::from(len))
        .ok_or("IVRS block past the table")
}

/// The devices of an IVMD block, whose memory they must reach untranslated.
fn memory(b: &[u8]) -> Result<Devices> {
    const BAD: &str = "invalid IVMD block";
    let id = u16_at(b, 4).ok_or(BAD)?;
    let (first, last) = match b[0] {
        0x20 => (0, u16::MAX),
        0x21 => (id, id),
        _ => (id, u16_at(b, 6).ok_or(BAD)?),
    };
    if b.len() != 32 || last < first {
        return Err(BAD);
    }
    Ok(Devices {
        first,
        last,
        alias: None,
        special: false,
    })
}

/// A checked IVRS table with one IOMMU.
#[derive(Clone, Copy, Debug)]
pub struct Ivrs<'a> {
    /// The physical address of the unit's registers.
    pub base: u64,
    /// The unit's own device ID and the offset of its PCI capability.
    pub id: u16,
    pub capability: u16,
    /// What the extended feature register must read, when the table says.
    pub features: Option<u64>,
    entries: &'a [u8],
    blocks: &'a [u8],
}

/// The IDs a granted device sends its requests with. Each needs the device's own table entry.
/// The alias is a listed device itself, as a rule the bridge above the granted device: what it
/// sends on its own behalf reaches the granted memory too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Requesters {
    pub own: u16,
    pub alias: Option<u16>,
}

impl Requesters {
    pub fn ids(self) -> impl Iterator<Item = u16> {
        core::iter::once(self.own).chain(self.alias)
    }

    /// `f` as a fault of the device's own ID when one of its IDs caused it.
    pub fn claim(self, f: vtd::Fault) -> Option<vtd::Fault> {
        self.ids().any(|id| id == f.sid()).then_some(vtd::Fault {
            high: f.high & !0xffff | u64::from(self.own),
            low: f.low,
        })
    }
}

/// Reads the whole IVRS `t`, whose checksum the caller has verified. Firmware describes one
/// unit in a block of type 10h, 11h or both, which must name the same devices. Refused: a second
/// unit, a block or entry this module does not know (type 40h, with devices named by ACPI IDs,
/// among them), and anything that does not fit.
pub fn parse(t: &[u8]) -> Result<Ivrs<'_>> {
    let len = t
        .get(4..8)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if t.len() < HEADER || !t.starts_with(b"IVRS") || len.map(|n| n as usize) != Some(t.len()) {
        return Err("invalid IVRS");
    }
    if !matches!(t[8], 1 | 2) {
        return Err("unknown IVRS revision");
    }
    // IVinfo[EFRSup]: without it the unit has no extended feature register.
    let has_features = t[36] & 1 != 0;
    let blocks = &t[HEADER..];
    let mut seen = [false; 2];
    let mut found: Option<Ivrs> = None;
    let mut rest = blocks;
    while !rest.is_empty() {
        let (b, after) = block(rest)?;
        rest = after;
        let header = match b[0] {
            0x10 => 24,
            0x11 => 40,
            0x20..=0x22 => {
                memory(b)?;
                continue;
            }
            _ => return Err("unknown IVRS block"),
        };
        const SHORT: &str = "IVHD block too short";
        let id = u16_at(b, 4).ok_or(SHORT)?;
        let capability = u16_at(b, 6).ok_or(SHORT)?;
        let base = u64_at(b, 8).ok_or(SHORT)?;
        let entries = b.get(header..).ok_or(SHORT)?;
        if u16_at(b, 16) != Some(0) {
            return Err("IOMMU outside PCI segment 0");
        }
        if base == 0 || base & !ADDRESS != 0 || !base.is_multiple_of(16384) {
            return Err("invalid IOMMU address");
        }
        if core::mem::replace(&mut seen[usize::from(b[0] & 1)], true) {
            return Err("duplicate IVHD block");
        }
        let mut e = entries;
        while !e.is_empty() {
            e = entry(e)?.1;
        }
        let features = u64_at(b, 24).filter(|_| b[0] == 0x11 && has_features);
        let unit = found.get_or_insert(Ivrs {
            base,
            id,
            capability,
            features,
            entries,
            blocks,
        });
        if (unit.id, unit.capability, unit.base) != (id, capability, base) {
            return Err("more than one IOMMU");
        }
        if unit.entries != entries {
            return Err("IVHD blocks that disagree");
        }
        unit.features = unit.features.or(features);
    }
    found.ok_or("no usable IVHD block")
}

impl Ivrs<'_> {
    /// The IDs to confine when `device` is granted. Refused: the unit itself, a device it does
    /// not serve, one with a reserved memory region, one whose ID an I/O APIC or HPET sends
    /// with, and one that another device uses as its alias or that shares an alias, because the
    /// unit cannot tell the two apart. Entries may overlap, so every one that names the device
    /// counts.
    pub fn requesters(&self, device: u16) -> Result<Requesters> {
        let served = |id| devices(self.entries).any(|d| !d.special && d.has(id));
        if device == self.id || !served(device) {
            return Err("device outside the IOMMU");
        }
        let mut alias = None;
        for d in devices(self.entries).filter(|d| d.has(device)) {
            if let Some(a) = d.alias.filter(|&a| a != device)
                && alias.replace(a).is_some_and(|other| other != a)
            {
                return Err("device with two aliases");
            }
        }
        if alias.is_some_and(|a| a == self.id || !served(a)) {
            return Err("alias outside the IOMMU");
        }
        let used = |id| id == device || Some(id) == alias;
        for d in devices(self.entries) {
            if d.special && used(d.first) {
                return Err("requester ID of an interrupt controller");
            }
            let alone = d.first == device && d.last == device;
            if d.alias.is_some_and(used) && !alone {
                return Err("requester ID shared with another device");
            }
        }
        let mut rest = self.blocks;
        while let Ok((b, after)) = block(rest) {
            rest = after;
            if (0x20..=0x22).contains(&b[0]) {
                let m = memory(b)?;
                if m.has(device) || alias.is_some_and(|a| m.has(a)) {
                    return Err("device with a reserved memory region");
                }
            }
        }
        Ok(Requesters { own: device, alias })
    }

    /// The highest ID an I/O APIC or HPET sends its interrupts with. The device table must
    /// cover it: the unit refuses the interrupts of an ID past the table's end.
    pub fn last_interrupt(&self) -> Option<u16> {
        let special = devices(self.entries).filter(|d| d.special);
        special.map(|d| d.last).max()
    }
}

/// A device table entry, as its four words. Bits 63:0 decide whether DMA passes.
pub type Dte = [u64; 4];
pub const DTE_BYTES: u64 = 32;
/// Three levels of page tables, 39 bits.
const LEVELS: u64 = 3;
/// The requester IDs one page of the device table covers.
pub const TABLE_IDS: usize = 4096 / size_of::<Dte>();
/// The pages of a device table that covers every requester ID up to `last`, and bus 0 at
/// least, but no more than [`TABLE_PAGES_MAX`]. The unit refuses the requests of an ID past the
/// table's end.
pub fn table_pages(last: u16) -> usize {
    (usize::from(last.max(0xff)) + 1)
        .div_ceil(TABLE_IDS)
        .min(TABLE_PAGES_MAX)
}
/// Buses 0 to 11. With the unit's 4 other pages and every domain's tables that is what the
/// DMA reservation gives the unit.
pub const TABLE_PAGES_MAX: usize = 24;
const _: () =
    assert!(TABLE_PAGES_MAX + 4 + vtd::DOMAINS * vtd::TABLES <= crate::dma::Owner::Hda.cap());
/// The domain of every blocked device.
pub const BLOCKED: u16 = 0;

fn dte(root: u64, domain: u16, permissions: u64) -> Dte {
    let translate = P | 1 << 1 | LEVELS << 9;
    [root | translate | permissions, u64::from(domain), 0, 0]
}

/// The entry of a device nobody was granted: its page table is the zeroed page `empty`, so
/// every access faults. Its interrupts pass, because the kernel's own timer and interrupt
/// controller use this table too: a blocked device that still masters the bus can raise any
/// interrupt, so its bus mastering stays off. Its faults are not logged (SA=1): firmware may
/// leave a device sending, and a full log would lose the faults of the granted ones.
pub fn blocked(empty: u64) -> Dte {
    let mut e = dte(empty & ADDRESS, BLOCKED, 0);
    e[1] |= 1 << 34;
    e
}

/// The order in which the words of an entry in memory become `new`, as (word, value): the
/// word that decides about DMA comes last when it opens the entry, and first when it blocks
/// it. The unit may read the entry between any two writes.
pub fn replace(new: Dte) -> [(usize, u64); 4] {
    if new[0] & RW == 0 {
        [0, 1, 2, 3].map(|i| (i, new[i]))
    } else {
        [3, 2, 1, 0].map(|i| (i, new[i]))
    }
}

/// A present page table entry; `next` is the level of the table it names, 0 for a page.
fn pte(address: u64, next: u64) -> u64 {
    address & ADDRESS | next << 9 | RW | P
}

/// A granted device's domain: the same tables and window as a VT-d domain, in AMD's encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Domain(vtd::Domain);

impl Domain {
    pub fn of(domain: vtd::Domain) -> Domain {
        Domain(domain)
    }

    /// The writes that build the empty domain, as `vtd::Domain::build`.
    pub fn build(&self) -> [(u64, u64); 4] {
        // The level 3 and the level 2 entry of the first page, then of the last.
        let next = [2, 1, 2, 1];
        let writes = self.0.build();
        core::array::from_fn(|i| (writes[i].0, pte(writes[i].1, next[i])))
    }

    /// The offset and value of the leaf that maps `iova` to itself, as `vtd::Domain::leaf`.
    pub fn leaf(&self, iova: u64) -> core::result::Result<(u64, u64), vtd::Error> {
        self.0.leaf(iova).map(|(at, v)| (at, pte(v, 0)))
    }

    /// The device table entry of each of the device's requester IDs. Its interrupts are
    /// refused (IV=1, IntCtl=0): the kernel polls the devices it grants.
    pub fn dte(&self) -> Dte {
        let mut e = dte(self.0.tables(), self.0.did(), RW);
        e[2] = 1;
        e
    }
}

/// Commands, as the two words of a command buffer entry.
pub mod command {
    /// Once every earlier command completed, the unit writes `data` to the 8-byte aligned
    /// `store`, and only then starts a later command.
    pub fn wait(store: u64, data: u64) -> [u64; 2] {
        [store & 0x000f_ffff_ffff_fff8 | 1 << 2 | 1 | 1 << 60, data]
    }
    /// Drops the cached device table entry of `device`.
    pub fn device(device: u16) -> [u64; 2] {
        [u64::from(device) | 2 << 60, 0]
    }
    /// Drops every cached translation of `domain`, page directories included.
    pub fn domain(domain: u16) -> [u64; 2] {
        [u64::from(domain) << 32 | 3 << 60, 0x7fff_ffff_ffff_f003]
    }
    /// Drops everything the unit caches. Only for a unit whose feature register has IASup.
    pub const ALL: [u64; 2] = [8 << 60, 0];
}

/// An event log entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event(pub [u64; 2]);

impl Event {
    /// The kind of event; 0 is no event.
    pub fn code(&self) -> u8 {
        self.0[0].to_be_bytes()[0] >> 4
    }
    /// The refused request the event reports, as the VT-d record the kernel handles, with the
    /// event's code as its reason. `None` for an event of the unit itself, about a command. A
    /// request counts as a write only when the unit says so, which it does only for a present
    /// page. QEMU 11.1 always reports the address 0.
    pub fn fault(&self) -> Option<vtd::Fault> {
        let code = self.code();
        if !matches!(code, 1..=4 | 8 | 9) {
            return None;
        }
        let write = self.0[0] >> 52 & 3 == 3;
        Some(vtd::Fault {
            high: 1 << 63 | u64::from(!write) << 62 | u64::from(code) << 32 | self.0[0] & 0xffff,
            low: self.0[1] & !0xfff,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn the_device_table_covers_the_machine_within_its_bound() {
        for (last, pages) in [
            (0, 2),
            (0xff, 2),
            (0x100, 3),
            (0x17f, 3),
            (0x180, 4),
            (0x0803, 17),
            (0x0bff, 24),
            (0x0c00, 24),
            (0xffff, 24),
        ] {
            assert_eq!(table_pages(last), pages, "{last:#x}");
        }
        let at = |b, d, f| crate::pci::Bdf::new(b, d, f).unwrap().requester();
        assert_eq!(
            (at(2, 0, 0), at(0, 9, 0), at(8, 0, 3)),
            (0x200, 0x48, 0x803)
        );
    }

    /// The entry kinds AM4 firmware uses: a range, a range with an alias, the HPET and two I/O
    /// APICs. The numbers are made up.
    const AM4: [u8; 48] = [
        3, 8, 0, 0, 4, 0xfe, 0xff, 0, 0x43, 0, 0xff, 0, 0, 0x90, 0, 0, 4, 0xff, 0xff, 0, 0, 0, 0,
        0, 0x48, 0, 0, 0, 0, 0x98, 0, 2, 0x48, 0, 0, 0xd7, 0x20, 0x98, 0, 1, 0x48, 0, 0, 0, 0x21,
        1, 0, 1,
    ];
    const EFR: u64 = 0x0123_4567_89ab_cdef;

    fn ivhd(kind: u8, base: u64, entries: &[u8]) -> Vec<u8> {
        let mut b = vec![kind, 0xb0, 0, 0, 2, 0, 0x40, 0];
        b.extend(base.to_le_bytes());
        b.extend([0; 8]);
        if kind != 0x10 {
            b.extend(EFR.to_le_bytes());
            b.extend([0; 8]);
        }
        b.extend(entries);
        let len = u16::try_from(b.len()).unwrap().to_le_bytes();
        b[2..4].copy_from_slice(&len);
        b
    }

    fn ivmd(kind: u8, id: u16, aux: u16) -> Vec<u8> {
        let mut b = vec![kind, 1, 32, 0];
        b.extend(id.to_le_bytes());
        b.extend(aux.to_le_bytes());
        b.resize(32, 0);
        b
    }

    fn table(blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut t = b"IVRS\0\0\0\0\x02".to_vec();
        t.resize(HEADER, 0);
        t[36] = 1;
        t.extend(blocks.concat());
        let len = u32::try_from(t.len()).unwrap().to_le_bytes();
        t[4..8].copy_from_slice(&len);
        t
    }

    fn am4() -> Vec<u8> {
        table(&[ivhd(0x10, 0xfeb8_0000, &AM4), ivhd(0x11, 0xfeb8_0000, &AM4)])
    }

    #[test]
    fn reads_an_am4_table() {
        let t = am4();
        assert_eq!(t.len(), 208);
        let u = parse(&t).unwrap();
        assert_eq!((u.base, u.id, u.capability), (0xfeb8_0000, 2, 0x40));
        assert_eq!(u.features, Some(EFR));
        // The USB controller's bus, and both ends of the plain range outside the alias range.
        for own in [0x0200, 8, 0xfeff] {
            assert_eq!(u.requesters(own), Ok(Requesters { own, alias: None }));
        }
        // The IOMMU itself is not served. ff00 to ffff all send as 0090.
        assert_eq!(u.requesters(2), Err("device outside the IOMMU"));
        for id in [0xff00, 0xffff, 0x90] {
            assert_eq!(
                u.requesters(id),
                Err("requester ID shared with another device")
            );
        }
        // The HPET and the first I/O APIC send as 0098, which the plain range includes.
        assert_eq!(
            u.requesters(0x98),
            Err("requester ID of an interrupt controller")
        );
        assert!(u.requesters(0x97).is_ok() && u.requesters(0x99).is_ok());
        // Of the HPET and the two I/O APICs; the plain ranges do not count.
        assert_eq!(u.last_interrupt(), Some(0x98));
    }

    /// The blocks QEMU 11.1 writes for `-M q35 -device amd-iommu -device edu,addr=08.0`.
    #[test]
    fn reads_the_table_of_qemu() {
        let e = [
            2, 0, 0, 0, 2, 8, 0, 0, 2, 0x10, 0, 0, 2, 0x40, 0, 0, 2, 0xf8, 0, 0, 2, 0xfa, 0, 0, 2,
            0xfb, 0, 0, 0x48, 0, 0, 0, 0, 0xa0, 0, 1,
        ];
        let mut b = [ivhd(0x10, 0xfed8_0000, &e), ivhd(0x11, 0xfed8_0000, &e)];
        for b in &mut b {
            b[4] = 0x10;
        }
        b[1][24..32].copy_from_slice(&0x29d3u64.to_le_bytes());
        let t = table(&b);
        assert_eq!(t.len(), 184);
        let u = parse(&t).unwrap();
        assert_eq!((u.id, u.features), (0x10, Some(0x29d3)));
        assert!(u.requesters(0x40).is_ok());
        assert!(u.requesters(0x48).is_err());
    }

    #[test]
    fn only_type_10h_has_no_features() {
        let t = table(&[ivhd(0x10, 0xfed8_0000, &[1, 0, 0, 0])]);
        let u = parse(&t).unwrap();
        assert_eq!((u.features, u.last_interrupt()), (None, None));
        assert!(u.requesters(0xffff).is_ok());
        // Without EFRSup the field of type 11h is reserved.
        let mut t = table(&[ivhd(0x11, 0xfed8_0000, &AM4)]);
        assert_eq!(parse(&t).unwrap().features, Some(EFR));
        t[36] = 0;
        assert_eq!(parse(&t).unwrap().features, None);
        // The order of the two blocks does not matter.
        let t = table(&[ivhd(0x11, 0xfed8_0000, &AM4), ivhd(0x10, 0xfed8_0000, &AM4)]);
        assert_eq!(parse(&t).unwrap().features, Some(EFR));
    }

    #[test]
    fn an_alias_of_one_device_is_confined_with_it() {
        // Device 0100 sends as 0008, which is listed as a device too.
        let e = [2, 8, 0, 0, 0x42, 0, 1, 0, 0, 8, 0, 0];
        let t = table(&[ivhd(0x11, 0x4000, &e)]);
        let u = parse(&t).unwrap();
        let want = Requesters {
            own: 0x100,
            alias: Some(8),
        };
        assert_eq!(u.requesters(0x100), Ok(want));
        assert_eq!(want.ids().collect::<Vec<_>>(), [0x100, 8]);
        let fault = |id: u64| Event([0x2020_0007_0000_0000 | id, 0x5000]).fault().unwrap();
        assert_eq!(want.claim(fault(8)), Some(fault(0x100)));
        assert_eq!(want.claim(fault(0x100)), Some(fault(0x100)));
        assert_eq!(want.claim(fault(9)), None);
        // 0008 cannot be granted alone: 0100 sends as it.
        assert!(u.requesters(8).is_err());
        // An alias nothing lists, and one that is the unit's own ID.
        for (listed, alias) in [(9, 8), (2, 2)] {
            let e = [2, listed, 0, 0, 0x42, 0, 1, 0, 0, alias, 0, 0];
            let t = table(&[ivhd(0x11, 0x4000, &e)]);
            assert_eq!(
                parse(&t).unwrap().requesters(0x100),
                Err("alias outside the IOMMU")
            );
        }
        // A second device with the alias, a second alias for the device, and an I/O APIC that
        // sends as the alias or as the device.
        let e = [&e[..], &[2, 9, 0, 0]].concat();
        let interrupts = "requester ID of an interrupt controller";
        for (more, why) in [
            (
                [0x42, 1, 1, 0, 0, 8, 0, 0],
                "requester ID shared with another device",
            ),
            ([0x42, 0, 1, 0, 0, 9, 0, 0], "device with two aliases"),
            ([0x48, 0, 0, 0, 0x20, 8, 0, 1], interrupts),
            ([0x48, 0, 0, 0, 0x20, 0, 1, 1], interrupts),
        ] {
            let t = table(&[ivhd(0x11, 0x4000, &[&e[..], &more].concat())]);
            assert_eq!(parse(&t).unwrap().requesters(0x100), Err(why));
        }
    }

    #[test]
    fn a_reserved_region_refuses_its_devices() {
        let all = [3, 0, 0, 0, 4, 0xff, 0xff, 0];
        let refused = |m: Vec<u8>, id| {
            let t = table(&[ivhd(0x11, 0x4000, &all), m]);
            parse(&t).unwrap().requesters(id).is_err()
        };
        assert!(refused(ivmd(0x20, 0, 0), 0x200));
        assert!(refused(ivmd(0x21, 0x200, 0), 0x200));
        assert!(!refused(ivmd(0x21, 0x200, 0), 0x201));
        assert!(refused(ivmd(0x22, 0x1ff, 0x200), 0x200));
        assert!(!refused(ivmd(0x22, 0x1ff, 0x200), 0x201));
        // A region of the alias counts too.
        let e = [2, 8, 0, 0, 0x42, 0, 1, 0, 0, 8, 0, 0];
        let t = table(&[ivhd(0x11, 0x4000, &e), ivmd(0x21, 8, 0)]);
        assert!(parse(&t).unwrap().requesters(0x100).is_err());
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        let ok = [1, 0, 0, 0];
        let one = |b: Vec<u8>| parse(&table(&[b])).map(|_| ());
        assert_eq!(one(ivhd(0x11, 0x4000, &ok)), Ok(()));
        for entries in [
            &[5, 0, 0, 0][..],
            &[0x45, 0, 0, 0, 0, 0, 0, 0],
            &[0xf0, 0, 0, 0],
            // An end without a start, a start without an end, and an end before its start.
            &[4, 0, 0, 0],
            &[3, 0, 0, 0],
            &[3, 0, 0, 0, 2, 9, 0, 0],
            &[3, 9, 0, 0, 4, 8, 0, 0],
            // Cut short.
            &[2, 0, 0],
            &[0x42, 0, 0, 0],
        ] {
            assert!(one(ivhd(0x11, 0x4000, entries)).is_err(), "{entries:x?}");
        }
        for base in [0, 0x1000, 1 << 52] {
            assert!(one(ivhd(0x11, base, &ok)).is_err(), "{base:x}");
        }
        assert!(one(ivmd(0x21, 8, 0)).is_err());
        assert!(one(ivhd(0x40, 0x4000, &ok)).is_err());
        let two = |a, b| parse(&table(&[a, b])).map(|_| ());
        let u = || ivhd(0x11, 0x4000, &ok);
        assert_eq!(two(u(), ivhd(0x10, 0x4000, &ok)), Ok(()));
        assert_eq!(two(u(), u()), Err("duplicate IVHD block"));
        let other = ivhd(0x10, 0x8000, &ok);
        assert_eq!(two(u(), other), Err("more than one IOMMU"));
        let other = ivhd(0x10, 0x4000, &[2, 0, 0, 0]);
        assert_eq!(two(u(), other), Err("IVHD blocks that disagree"));
        assert!(two(u(), ivhd(0x40, 0x4000, &ok)).is_err());
        let mut long = ivmd(0x21, 8, 0);
        long.resize(40, 0);
        long[2] = 40;
        assert!(two(u(), long).is_err());
        for (at, v) in [(0, b'X'), (4, 0), (8, 3)] {
            let mut t = table(&[u()]);
            t[at] = v;
            assert!(parse(&t).is_err(), "byte {at}");
        }
        assert!(two(u(), ivmd(0x23, 0, 0)).is_err());
        assert!(two(u(), ivmd(0x22, 9, 8)).is_err());
        let mut segment = u();
        segment[16] = 1;
        assert!(one(segment).is_err());
    }

    /// No cut, and no changed byte, makes the parser read outside the table or panic.
    #[test]
    fn survives_corrupt_tables() {
        let more = [
            0x46, 0, 1, 0, 0, 0, 0, 0, 0x42, 1, 1, 0, 0, 0x90, 0, 0, 0x47, 0, 2, 0, 0, 0, 0, 0, 4,
            0xff, 2, 0,
        ];
        let e = [&AM4[..], &more].concat();
        let t = table(&[
            ivhd(0x10, 0xfeb8_0000, &e),
            ivmd(0x22, 1, 9),
            ivhd(0x11, 0xfeb8_0000, &e),
        ]);
        assert!(parse(&t).unwrap().requesters(0x200).is_ok());
        for n in 0..t.len() {
            assert!(parse(&t[..n]).is_err());
            let mut cut = t[..n].to_vec();
            if n >= 8 {
                cut[4..8].copy_from_slice(&u32::try_from(n).unwrap().to_le_bytes());
            }
            let _ = parse(&cut);
        }
        for at in 0..t.len() {
            for v in 0..=255 {
                let mut bad = t.clone();
                bad[at] = v;
                if let Ok(u) = parse(&bad) {
                    for id in [0, 0x200, 0xff00, 0xffff] {
                        let _ = u.requesters(id);
                    }
                }
            }
        }
    }

    const EMPTY: u64 = 0x9000;
    const TABLES: u64 = 0x10_0000;
    const BASE: u64 = 0x3ff0_0000;
    const END: u64 = BASE + (2 << 20);

    /// What the unit does with an access, after 2.2.3 and tables 7, 8, 17 and 18: the physical
    /// address, or `None` for a fault. An entry with a wrong level or a reserved bit faults.
    fn walk(memory: &BTreeMap<u64, u64>, e: Dte, address: u64, permission: u64) -> Option<u64> {
        assert_eq!(e[0] & 3, 3, "V and TV");
        assert_eq!(e[0] & 0x1fc, 0, "reserved");
        let mut level = e[0] >> 9 & 7;
        let (mut table, mut allowed) = (e[0] & ADDRESS, e[0]);
        if address >> (12 + 9 * level) != 0 {
            return None;
        }
        while level > 0 {
            let slot = address >> (3 + 9 * level) & 511;
            let v = *memory.get(&(table + slot * 8)).unwrap_or(&0);
            let next = v >> 9 & 7;
            if v & P == 0 || next + 1 != level || v >> 52 & 0x7f != 0 {
                return None;
            }
            allowed &= v;
            table = v & ADDRESS;
            level = next;
        }
        (allowed & permission == permission).then_some(table | address & 0xfff)
    }

    fn domain() -> (Domain, BTreeMap<u64, u64>) {
        let d = Domain::of(vtd::Domain::new(TABLES, BASE, END, 0, 7).unwrap());
        let memory = d.build().map(|(at, v)| (TABLES + at, v));
        (d, memory.into_iter().collect())
    }

    #[test]
    fn a_domain_reaches_only_its_leaves() {
        // The window crosses a 1 GiB boundary, so every table is used.
        let (d, mut memory) = domain();
        let pages = [BASE, 0x3fff_f000, 0x4000_0000, END - 4096];
        for (i, &page) in pages.iter().enumerate() {
            assert_eq!(walk(&memory, d.dte(), page, RW), None, "no leaf yet");
            let (at, v) = d.leaf(page).unwrap();
            memory.insert(TABLES + at, v);
            for (j, &other) in pages.iter().enumerate() {
                let want = (j <= i).then_some(other | 0xabc);
                assert_eq!(walk(&memory, d.dte(), other | 0xabc, RW), want);
            }
        }
        for outside in [BASE - 4096, BASE + 4096, END, 0, 1 << 39, BASE + (1 << 39)] {
            assert_eq!(walk(&memory, d.dte(), outside, RW), None, "{outside:x}");
        }
        assert!(d.leaf(END).is_err() && d.leaf(BASE + 1).is_err());
        assert!(vtd::Domain::new(TABLES, BASE, END, 0, BLOCKED).is_err());
    }

    /// The unit may read an entry between two writes of its words. Granting and blocking open
    /// nothing on the way, and a blocked device reaches nothing.
    #[test]
    fn an_entry_never_opens_early() {
        let (d, mut memory) = domain();
        let (at, v) = d.leaf(BASE).unwrap();
        memory.insert(TABLES + at, v);
        let (mut e, open) = (blocked(EMPTY), |e| walk(&memory, e, BASE, RW).is_some());
        assert!(!open(e));
        for (n, (word, value)) in replace(d.dte()).into_iter().enumerate() {
            e[word] = value;
            assert_eq!(open(e), n == 3);
            // Its domain and its refused interrupts are there before its memory.
            assert!(!open(e) || e == d.dte());
        }
        for (word, value) in replace(blocked(EMPTY)) {
            e[word] = value;
            assert!(!open(e));
        }
        assert_eq!(e, blocked(EMPTY));
    }

    /// The fields of tables 7, 36 to 38 and 57 at their bit positions.
    #[test]
    fn encodings() {
        // Mode 3, TV, V; domain 0 and SA, bit 98.
        assert_eq!(blocked(EMPTY), [0x9603, 1 << 34, 0, 0]);
        let (d, _) = domain();
        // IW, IR, Mode 3, TV, V; domain 7; IV=1 with IntCtl=0 and no pass bit.
        assert_eq!(d.dte(), [0x6000_0000_0010_0603, 7, 1, 0]);
        assert_eq!(d.build()[0].1, 0x6000_0000_0010_1401);
        assert_eq!(d.build()[1].1, 0x6000_0000_0010_3201);
        assert_eq!(d.leaf(BASE).unwrap().1, 0x6000_0000_3ff0_0001);

        let wait = command::wait(0x12_3456_7888, 9);
        assert_eq!(wait, [0x1000_0012_3456_788d, 9]);
        assert_eq!(command::device(0x200), [0x2000_0000_0000_0200, 0]);
        let pages = command::domain(7);
        assert_eq!(pages, [0x3000_0007_0000_0000, 0x7fff_ffff_ffff_f003]);

        assert_eq!(command::ALL, [0x8000_0000_0000_0000, 0]);

        // A write to a present page without permission: PE, RW and PR.
        let f = Event([0x2070_0007_0000_0200, 0x3ff0_1040]).fault().unwrap();
        assert!(f.pending() && f.write());
        assert_eq!((f.sid(), f.reason(), f.page()), (0x200, 2, 0x3ff0_1000));
        // RW says nothing about a page that is not present. What QEMU logs for a stray write.
        for e in [0x2020_0007_0000_0200, 0x200a_0000_0000_0040] {
            assert!(!Event([e, 0]).fault().unwrap().write());
        }
        // An illegal device table entry is the device's fault; a refused command is not.
        assert_eq!(
            Event([0x1000_0000_0000_0040, 0]).fault().unwrap().sid(),
            0x40
        );
        assert!(Event([0x9000_0000_0000_0040, 0]).fault().is_some());
        for command in [
            0x5000_0000_0000_0000,
            0x6000_0000_0000_0000,
            0x7000_0000_0000_0040,
        ] {
            assert_eq!(Event([command, 0x1000]).fault(), None);
        }
        assert_eq!(Event([0; 2]).code(), 0);
    }
}
