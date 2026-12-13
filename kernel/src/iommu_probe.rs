//! One-shot q35 legacy VT-d fixture. No interrupt remapping, reuse or live table edits.
use crate::{acpi, boot::BootInfo, dma, log, paging};
use core::sync::atomic::{Ordering, fence};
use klib::dma::Owner;

type Result<T> = core::result::Result<T, &'static str>;
const BASE: u64 = 0xfed9_0000;
const TE: u32 = 1 << 31;
const SRTP: u32 = 1 << 30;
const SID: usize = 6 << 3;

fn check_dmar(t: &[u8]) -> Result<()> {
    // One DRHD, segment zero, with explicit one-hop device scopes.
    if !(72..=256).contains(&t.len())
        || !t.len().is_multiple_of(8)
        || t[36] != 38
        || t[37] != 0
        || t[38..48] != [0; 10]
        || t[48..56] != [0, 0, (t.len() - 48) as u8, 0, 0, 0, 0, 0]
        || t[56..64] != BASE.to_le_bytes()
    {
        return Err("unsupported DMAR");
    }
    // Only the fresh q35 fixture: host bridge, VGA, HDA, LPC, SATA and
    // SMBus. No hotplug, no additional requester or subordinate bridge.
    let expected = [[0, 0], [1, 0], [6, 0], [31, 0], [31, 2], [31, 3]];
    let mut seen = [false; 6];
    for scope in t[64..].chunks_exact(8) {
        if scope == [3, 8, 0, 0, 0, 255, 0, 0] {
            continue;
        }
        if scope[..6] != [1, 8, 0, 0, 0, 0] || scope[6] > 31 || scope[7] > 7 {
            return Err("invalid DMAR scope");
        }
        let index = expected
            .iter()
            .position(|e| scope[6..] == *e)
            .ok_or("unexpected DMA endpoint")?;
        if core::mem::replace(&mut seen[index], true) {
            return Err("duplicate controller scope");
        }
    }
    if !seen.into_iter().all(|present| present) {
        return Err("incomplete fixture scopes");
    }
    Ok(())
}

pub struct Unit {
    regs: *mut u8,
    fault: usize,
    tables: Option<dma::Region>,
}

impl Unit {
    pub fn new(boot: &BootInfo, top: u64) -> Result<Self> {
        // The temporary root covers the entire unit, including drivers
        // which attach later but can be active by the time Adam runs.
        if [
            option_env!("KERNEL_NVME"),
            option_env!("KERNEL_AHCI"),
            option_env!("KERNEL_USB"),
            option_env!("KERNEL_NET"),
        ]
        .contains(&Some("qemu"))
        {
            return Err("competing DMA driver");
        }
        let t = acpi::dmar(boot, top)?;
        log!(
            "iommu: DMAR len={} body={:02x?}",
            t.len(),
            &t[36..t.len().min(256)]
        );
        check_dmar(t)?;
        // SAFETY: boot CPU before APs, fixed q35 VT-d aperture verified above,
        // no other owner. map_mmio rejects aliases of RAM and reserved pools.
        let regs = unsafe { paging::map_mmio(BASE, 4096, boot)? };
        let mut u = Self {
            regs,
            fault: 0,
            tables: None,
        };
        let cap = u.read64(8);
        let ecap = u.read64(16);
        let ver = u.read(0);
        log!(
            "iommu: segment=0 scope=00:06.0 base={BASE:#x} ver={ver:#x} cap={cap:#x} ecap={ecap:#x}"
        );
        u.fault = ((cap >> 24) as usize & 0x3ff) * 16;
        if ver != 0x10
            || cap & (1 << 9) == 0
            || (cap >> 16) & 63 < 38
            || u.fault != 0x220
            || u.read(0x1c) != 0
            || u.read64(0x20) != 0
            || u.read(0x34) != 0
        {
            return Err("unsupported or active VT-d");
        }
        Ok(u)
    }

    fn read(&self, off: usize) -> u32 {
        assert!(off <= 4092 && off.is_multiple_of(4));
        // SAFETY: aligned register in the owned UC page.
        unsafe { self.regs.add(off).cast::<u32>().read_volatile() }
    }

    fn read64(&self, off: usize) -> u64 {
        assert!(off <= 4088 && off.is_multiple_of(8));
        // SAFETY: aligned register in the owned UC page.
        unsafe { self.regs.add(off).cast::<u64>().read_volatile() }
    }

    fn command(&self, cmd: u32, mask: u32) -> Result<()> {
        // SAFETY: aligned GCMD in the owned register page.
        unsafe { self.regs.add(0x18).cast::<u32>().write_volatile(cmd) };
        for _ in 0..100_000 {
            if self.read(0x1c) & mask == cmd & mask {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("VT-d command timeout")
    }

    pub fn enable(&mut self, buffers: &dma::Region) -> Result<()> {
        let page = buffers.phys();
        if self.tables.is_some()
            || buffers.bytes() != 8192
            || page & 4095 != 0
            || page.checked_add(8192).is_none_or(|end| end > 1 << 32)
        {
            return Err("invalid probe buffers");
        }
        let tables = dma::alloc(Owner::Hda, 5).map_err(|_| "VT-d allocation")?;
        let root = tables.phys();
        // Five zeroed pages below 4 GiB. Domain 1, AW=1 (39 bits).
        let entry = |n: usize, slot: usize, value: u64| {
            let offset = n * 4096 + slot * 8;
            // SAFETY: fixed page numbers 0..5 and indices below 512. CPU owns
            // the zeroed region until publication, no DMA maps these pages.
            unsafe { ((root as *mut u8).add(offset) as *mut u64).write(value) };
        };
        entry(0, 0, (root + 4096) | 1);
        entry(1, SID * 2, (root + 8192) | 1);
        entry(1, SID * 2 + 1, (1 << 8) | 1);
        for (n, shift) in [(2, 30), (3, 21), (4, 12)] {
            let target = if n == 4 {
                page
            } else {
                root + (n as u64 + 1) * 4096
            };
            entry(n, ((page >> shift) & 511) as usize, target | 3);
        }
        self.tables = Some(tables);
        fence(Ordering::SeqCst);
        // SAFETY: aligned RTADDR, fresh inactive unit, tables pinned until teardown.
        unsafe { self.regs.add(0x20).cast::<u64>().write_volatile(root) };
        self.command(SRTP, SRTP)?;
        self.command(TE, TE)?;
        log!("iommu: TE=1 sid=0030 domain=1 page={page:#x}");
        if option_env!("KERNEL_IOMMU_ABORT") == Some("after-enable") {
            return Err("interrupted after enable");
        }
        Ok(())
    }

    pub fn mapped(&self) -> Result<()> {
        if self.read(0x1c) & TE == 0
            || self.read(0x34) != 0
            || self.read64(self.fault + 8) >> 63 != 0
        {
            return Err("mapped fault");
        }
        log!("iommu: mapped codec=1af40022 faults=0");
        Ok(())
    }

    pub fn denied(&self, page: u64) -> Result<()> {
        let status = self.read(0x34);
        let high = self.read64(self.fault + 8);
        let low = self.read64(self.fault);
        log!("iommu: FSTS={status:#x} FRCD={high:#x}/{low:#x}");
        // F=1, T=0 (write), FR=5, SID=00:06.0, first record only.
        if self.read(0x1c) & TE == 0 || status != 2 || high != 0x8000_0005_0000_0030 || low != page
        {
            return Err("unexpected fault");
        }
        // SAFETY: fault offset validated against this unit's page. W1C F.
        unsafe {
            self.regs
                .add(self.fault + 12)
                .cast::<u32>()
                .write_volatile(1 << 31)
        };
        if self.read(0x34) != 0 {
            return Err("fault pending");
        }
        Ok(())
    }

    pub fn finish(self) -> Result<()> {
        if self.tables.is_some() {
            self.command(0, TE)?;
            // No second domain or handoff. Quarantine the latched root and
            // subordinate tables until the disposable VM exits.
            log!("iommu: TE=0 tables pinned until reset");
        }
        Ok(())
    }
}
