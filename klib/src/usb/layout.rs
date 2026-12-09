//! Host-only layout over the merged DMA Pool's page indices. No memory access,
//! zeroing, DMA authority or Drop/free behavior. Pool ownership remains explicit.
//! One 4 KiB page per object satisfies xHCI 1.2 Table 6-1 alignment and boundaries.
use crate::dma::{self, Owner, Pool};

use super::{
    Error,
    capability::{Capabilities, require_4k},
    transfer::ContextSize,
};

const PAGE: u64 = 4096;
const RING_BYTES: usize = 256 * 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub address: u64,
    /// Used bytes; the full containing page remains charged to xHCI.
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub number: u8,
    pub device_context: Area,
    pub input_context: Area,
    pub ep0_ring: Area,
}

#[derive(Debug)]
pub struct Layout {
    first: usize,
    pages: usize,
    dcbaa_entries: u16,
    dcbaa: Area,
    command_ring: Area,
    event_ring: Area,
    erst: Area,
    scratchpad_array: Option<Area>,
    scratchpads: [Option<Area>; 31],
    slots: [Option<Slot>; 8],
}

impl Layout {
    /// Reserve ONE contiguous run in the production host bookkeeping, then
    /// compute offsets without further fallible work. `reservation_base` must
    /// describe the shared 256-page reservation, not a heap or arbitrary device
    /// address. Validating its numerical bounds does not prove actual RAM backing.
    /// All failures leave Pool unchanged. Pool::alloc includes quarantined pages
    /// in the owner cap; no parallel allocation/free/quarantine policy is added.
    pub fn reserve(
        pool: &mut Pool,
        reservation_base: u64,
        caps: &Capabilities,
        page_sizes: u32,
        slots: u8,
    ) -> Result<Self, Error> {
        require_4k(page_sizes)?;
        if !(1..=8).contains(&slots) || slots > caps.max_slots() {
            return Err(Error::Invalid);
        }
        let end = reservation_base
            .checked_add(dma::PAGES as u64 * PAGE)
            .ok_or(Error::Invalid)?;
        let address_limit = if caps.address_bits() == 32 {
            1u64 << 32
        } else {
            u64::MAX
        };
        // The merged shared reservation is below 4 GiB even for AC64 controllers.
        if reservation_base < 1 << 20
            || reservation_base & (PAGE - 1) != 0
            || end > 1 << 32
            || end > address_limit
        {
            return Err(Error::Invalid);
        }
        let scratch_count = usize::from(caps.scratchpads());
        let pages =
            4 + if scratch_count == 0 {
                0
            } else {
                scratch_count + 1
            } + usize::from(slots) * 3;
        if pages > Owner::Xhci.cap() {
            return Err(Error::Full);
        }
        let first = pool.alloc(Owner::Xhci, pages).map_err(|e| match e {
            dma::Error::NoMemory => Error::Full,
            dma::Error::Invalid => Error::Invalid,
        })?;
        Ok(Self::place(reservation_base, first, caps, slots, pages))
    }

    /// Compute the same layout inside a kernel-owned DMA Region, without a second
    /// allocation in shadow bookkeeping. Trailing pages may hold driver payloads.
    pub fn from_region(
        base: u64,
        bytes: usize,
        caps: &Capabilities,
        page_sizes: u32,
        slots: u8,
    ) -> Result<Self, Error> {
        require_4k(page_sizes)?;
        if !(1..=8).contains(&slots) || slots > caps.max_slots() {
            return Err(Error::Invalid);
        }
        let count = usize::from(caps.scratchpads());
        let pages = 4 + if count == 0 { 0 } else { count + 1 } + usize::from(slots) * 3;
        let end = base.checked_add(bytes as u64).ok_or(Error::Invalid)?;
        if base < 1 << 20
            || base & 4095 != 0
            || !bytes.is_multiple_of(4096)
            || bytes < pages * 4096
            || bytes / 4096 > Owner::Xhci.cap()
            || end > 1 << 32
        {
            return Err(Error::Invalid);
        }
        Ok(Self::place(base, 0, caps, slots, pages))
    }

    fn place(
        reservation_base: u64,
        first: usize,
        caps: &Capabilities,
        slots: u8,
        pages: usize,
    ) -> Self {
        let scratch_count = usize::from(caps.scratchpads());
        // The caller validated this extent through Pool or from_region.
        // Each page-local object <=4096 fits every alignment
        // and cannot cross a 4 KiB or 64 KiB boundary. No fallible work follows.
        let mut next = first;
        let mut area = |bytes| {
            let result = Area {
                address: reservation_base + next as u64 * PAGE,
                bytes,
            };
            next += 1;
            result
        };
        // Logical table is CONFIG.MaxSlotsEn+1, not hardware backing capacity.
        let dcbaa_entries = u16::from(slots) + 1;
        let dcbaa = area(usize::from(dcbaa_entries) * 8);
        let command_ring = area(RING_BYTES);
        let event_ring = area(RING_BYTES);
        let erst = area(16);
        let scratchpad_array = (scratch_count != 0).then(|| area(scratch_count * 8));
        let mut scratchpads = [None; 31];
        for entry in scratchpads.iter_mut().take(scratch_count) {
            *entry = Some(area(PAGE as usize));
        }
        let context_bytes = match caps.context_size() {
            ContextSize::Bytes32 => 32,
            ContextSize::Bytes64 => 64,
        };
        let mut slot_layouts = [None; 8];
        for (index, entry) in slot_layouts.iter_mut().take(usize::from(slots)).enumerate() {
            *entry = Some(Slot {
                number: index as u8 + 1,
                device_context: area(32 * context_bytes),
                input_context: area(33 * context_bytes),
                ep0_ring: area(RING_BYTES),
            });
        }
        Self {
            first,
            pages,
            dcbaa_entries,
            dcbaa,
            command_ring,
            event_ring,
            erst,
            scratchpad_array,
            scratchpads,
            slots: slot_layouts,
        }
    }

    pub fn first_page(&self) -> usize {
        self.first
    }
    pub fn pages(&self) -> usize {
        self.pages
    }
    pub fn dcbaa(&self) -> Area {
        self.dcbaa
    }
    pub fn command_ring(&self) -> Area {
        self.command_ring
    }
    pub fn event_ring(&self) -> Area {
        self.event_ring
    }
    pub fn erst(&self) -> Area {
        self.erst
    }
    pub fn scratchpad_array(&self) -> Option<Area> {
        self.scratchpad_array
    }
    pub fn scratchpads(&self) -> impl Iterator<Item = &Area> {
        self.scratchpads.iter().flatten()
    }
    pub fn slots(&self) -> impl Iterator<Item = &Slot> {
        self.slots.iter().flatten()
    }

    pub fn dcbaa_entry(&self, index: u16) -> Result<u64, Error> {
        if index >= self.dcbaa_entries {
            return Err(Error::Invalid);
        }
        if index == 0 {
            return Ok(self.scratchpad_array.map_or(0, |a| a.address));
        }
        Ok(self
            .slots()
            .find(|s| u16::from(s.number) == index)
            .map_or(0, |s| s.device_context.address))
    }

    /// Wire bytes to copy into an owned/zeroed ERST page later; no memory write.
    pub fn erst_entry(&self) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&self.event_ring.address.to_le_bytes());
        bytes[8..12].copy_from_slice(&256u32.to_le_bytes());
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        pci::{Bar, BarKind},
        usb::{
            ring::{ProducerRing, RingKind},
            transfer::InputContext,
        },
    };
    use alloc::vec::Vec;

    fn caps(scratchpads: u8, large_context: bool, ac64: bool, slots: u8) -> Capabilities {
        let mut bytes = [0; 32];
        for (offset, value) in [
            (0, 0x0100_0040),
            (4, (4 << 24) | (1 << 8) | u32::from(slots)),
            (8, u32::from(scratchpads) << 27),
            (0x10, u32::from(ac64) | (u32::from(large_context) << 2)),
            (0x14, 0x2000),
            (0x18, 0x1000),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let bar = Bar {
            index: 0,
            kind: BarKind::Memory64,
            prefetchable: false,
            base: 0x80000000,
            size: 0x4000,
            end: 0x80004000,
        };
        Capabilities::parse(&bytes, &bar, 0..(1 << 32)).unwrap()
    }

    fn areas(layout: &Layout) -> Vec<Area> {
        let mut result = alloc::vec![
            layout.dcbaa(),
            layout.command_ring(),
            layout.event_ring(),
            layout.erst()
        ];
        result.extend(layout.scratchpad_array());
        result.extend(layout.scratchpads().copied());
        for slot in layout.slots() {
            result.extend([slot.device_context, slot.input_context, slot.ep0_ring]);
        }
        result
    }

    #[test]
    fn every_object_fits_page_alignment_and_64k_for_both_csz() {
        for large in [false, true] {
            for scratch in [0, 1, 31] {
                for start_page in 0..16 {
                    let mut pool = Pool::new();
                    if start_page != 0 {
                        pool.alloc(Owner::Nvme, start_page).unwrap();
                    }
                    let caps = caps(scratch, large, true, 255);
                    let layout = Layout::reserve(&mut pool, 0x100000, &caps, 1, 8).unwrap();
                    let expected = 28
                        + if scratch == 0 {
                            0
                        } else {
                            usize::from(scratch) + 1
                        };
                    assert_eq!(layout.pages(), expected);
                    assert_eq!(layout.first_page(), start_page);
                    assert_eq!(pool.used(Owner::Xhci), expected);
                    assert_eq!(layout.dcbaa().bytes, 9 * 8);
                    assert_eq!(
                        layout.scratchpad_array().map(|a| a.bytes),
                        (scratch != 0).then_some(usize::from(scratch) * 8)
                    );
                    assert_eq!(layout.scratchpads().count(), usize::from(scratch));
                    let all = areas(&layout);
                    assert_eq!(all.len(), layout.pages());
                    for (i, area) in all.iter().enumerate() {
                        assert_eq!(area.address, 0x100000 + (start_page + i) as u64 * PAGE);
                        assert_eq!(area.address & 63, 0);
                        assert!(area.bytes > 0 && area.bytes <= PAGE as usize);
                        assert_eq!(
                            area.address / PAGE,
                            (area.address + area.bytes as u64 - 1) / PAGE
                        );
                        assert_eq!(
                            area.address / 65536,
                            (area.address + area.bytes as u64 - 1) / 65536
                        );
                    }
                    assert!(
                        ProducerRing::new(1, layout.command_ring().address, 256, RingKind::Command)
                            .is_ok()
                    );
                    for slot in layout.slots() {
                        assert_eq!(slot.device_context.bytes, if large { 2048 } else { 1024 });
                        assert_eq!(slot.input_context.bytes, if large { 2112 } else { 1056 });
                        assert!(
                            InputContext::new(slot.input_context.address, caps.context_size())
                                .is_ok()
                        );
                        assert!(
                            ProducerRing::new(
                                u64::from(slot.number),
                                slot.ep0_ring.address,
                                256,
                                RingKind::Transfer
                            )
                            .is_ok()
                        );
                        assert_eq!(
                            layout.dcbaa_entry(u16::from(slot.number)),
                            Ok(slot.device_context.address)
                        );
                    }
                    assert_eq!(
                        layout.dcbaa_entry(0),
                        Ok(layout.scratchpad_array().map_or(0, |a| a.address))
                    );
                    assert_eq!(layout.dcbaa_entry(255), Err(Error::Invalid));
                    assert_eq!(layout.dcbaa_entry(256), Err(Error::Invalid));
                }
            }
        }
    }

    #[test]
    fn minimal_layout_and_erst_golden_bytes() {
        let mut pool = Pool::new();
        let layout = Layout::reserve(&mut pool, 0x100000, &caps(0, false, false, 1), 1, 1).unwrap();
        assert_eq!(layout.pages(), 7);
        assert_eq!(layout.command_ring().address, 0x101000);
        assert_eq!(layout.event_ring().address, 0x102000);
        assert_eq!(layout.erst().address, 0x103000);
        assert_eq!(layout.erst().bytes, 16);
        assert_eq!(layout.dcbaa().bytes, 16);
        assert_eq!(layout.dcbaa_entry(2), Err(Error::Invalid));
        assert_eq!(
            layout.erst_entry(),
            [0, 0x20, 0x10, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn kernel_region_placement_matches_pool_layout_and_checks_extent() {
        for large in [false, true] {
            let caps = caps(31, large, true, 255);
            let mut pool = Pool::new();
            let planned = Layout::reserve(&mut pool, 0x100000, &caps, 1, 4).unwrap();
            let placed =
                Layout::from_region(0x100000, planned.pages() * 4096, &caps, 1, 4).unwrap();
            assert_eq!(areas(&planned), areas(&placed));
            assert_eq!(placed.dcbaa().bytes, 5 * 8);
            assert_eq!(placed.dcbaa_entry(5), Err(Error::Invalid));
            for (base, bytes, pages, slots) in [
                (0x100001, 48 * 4096, 1, 4),
                (0x100000, planned.pages() * 4096 - 4096, 1, 4),
                (0x100000, 48 * 4096 - 1, 1, 4),
                (0xfffff000, 48 * 4096, 1, 4),
                (0x100000, 48 * 4096, 2, 4),
                (0x100000, 48 * 4096, 1, 0),
            ] {
                assert!(Layout::from_region(base, bytes, &caps, pages, slots).is_err());
            }
        }
    }

    #[test]
    fn reservation_bounds_include_exact_32_bit_end_and_ac64_policy() {
        for wide in [false, true] {
            let caps = caps(31, true, wide, 8);
            let mut pool = Pool::new();
            pool.alloc(Owner::Nvme, Owner::Nvme.cap()).unwrap();
            pool.alloc(Owner::Ahci, Owner::Ahci.cap()).unwrap();
            let prior = Owner::Xhci.cap() - 60;
            let first = pool.alloc(Owner::Xhci, prior).unwrap();
            let base = (1u64 << 32) - dma::PAGES as u64 * PAGE;
            let layout = Layout::reserve(&mut pool, base, &caps, 1, 8).unwrap();
            assert_eq!(layout.first_page(), first + prior);
            assert_eq!(layout.pages(), 60);
            assert_eq!(pool.used(Owner::Xhci), Owner::Xhci.cap());
            let last = areas(&layout).last().copied().unwrap();
            assert!(last.address + PAGE <= 1u64 << 32);
            for bad in [
                0,
                0xff000,
                0x100001,
                base + PAGE,
                1u64 << 32,
                u64::MAX - 4095,
            ] {
                let mut empty = Pool::new();
                assert!(Layout::reserve(&mut empty, bad, &caps, 1, 8).is_err());
                assert_eq!(empty.used(Owner::Xhci), 0);
            }
        }
    }

    #[test]
    fn invalid_requests_do_not_change_pool() {
        let caps = caps(0, false, false, 1);
        let mut pool = Pool::new();
        for slots in [0, 2, 9, 255] {
            assert!(Layout::reserve(&mut pool, 0x100000, &caps, 1, slots).is_err());
            assert_eq!(pool.used(Owner::Xhci), 0);
        }
        for pages in [0, 2, 0x10001, u32::MAX] {
            assert!(Layout::reserve(&mut pool, 0x100000, &caps, pages, 1).is_err());
            assert_eq!(pool.used(Owner::Xhci), 0);
        }
        assert!(Layout::reserve(&mut pool, 0x100000, &caps, 3, 1).is_ok());
    }

    #[test]
    fn owner_cap_and_quarantine_are_enforced_by_shared_pool() {
        assert_eq!(Owner::Xhci.cap(), 112);
        let caps = caps(31, true, true, 8);
        for prior in [52, 53] {
            let mut pool = Pool::new();
            let first = pool.alloc(Owner::Xhci, prior).unwrap();
            pool.quarantine(Owner::Xhci, first, prior).unwrap();
            let result = Layout::reserve(&mut pool, 0x100000, &caps, 1, 8);
            if prior == 52 {
                assert_eq!(result.unwrap().pages(), 60);
                assert_eq!(pool.used(Owner::Xhci), 112);
            } else {
                assert!(matches!(result, Err(Error::Full)));
                assert_eq!(pool.used(Owner::Xhci), 53);
            }
        }
    }

    #[test]
    fn fragmented_run_failure_is_atomic() {
        let mut pool = Pool::new();
        let xhci_cap = Owner::Xhci.cap();
        let layout_pages = 60;
        pool.alloc(Owner::Xhci, xhci_cap).unwrap();
        pool.alloc(Owner::Nvme, Owner::Nvme.cap()).unwrap();
        pool.alloc(Owner::Ahci, Owner::Ahci.cap()).unwrap();

        // Other classes may leave an unassigned/free tail (including pages for
        // future owners). Move xHCI pages from isolated holes into that tail
        // until it cannot satisfy this layout, without naming any new owner.
        let tail = dma::PAGES - xhci_cap - Owner::Nvme.cap() - Owner::Ahci.cap();
        let moved = if tail >= layout_pages {
            (tail - layout_pages + 1).max(2)
        } else {
            0
        };
        assert!(moved <= xhci_cap.div_ceil(2));
        for first in (0..xhci_cap).step_by(2).take(moved) {
            pool.free(Owner::Xhci, first, 1).unwrap();
        }
        if moved != 0 {
            assert_eq!(pool.alloc(Owner::Xhci, moved), Ok(dma::PAGES - tail));
        }
        // Release exactly the requested page count in the prefix, preserving
        // barriers between free runs. Owner quota permits the request, but no
        // contiguous run does; even the largest remaining tail is too short.
        let even_pages = xhci_cap.div_ceil(2) - moved;
        let odd_pages = layout_pages - even_pages;
        for first in (0..xhci_cap)
            .step_by(2)
            .skip(moved)
            .chain((1..xhci_cap).step_by(2).take(odd_pages))
        {
            pool.free(Owner::Xhci, first, 1).unwrap();
        }
        let used_before = pool.used(Owner::Xhci);
        assert_eq!(used_before, xhci_cap - layout_pages);
        assert!(matches!(
            Layout::reserve(&mut pool, 0x100000, &caps(31, true, true, 8), 1, 8),
            Err(Error::Full)
        ));
        assert_eq!(pool.used(Owner::Xhci), used_before);
        assert_eq!(pool.used(Owner::Nvme), Owner::Nvme.cap());
        assert_eq!(pool.used(Owner::Ahci), Owner::Ahci.cap());
        assert_eq!(pool.alloc(Owner::Xhci, 1), Ok(0));
    }
}
