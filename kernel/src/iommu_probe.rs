//! The q35 legacy VT-d fixture: the one-shot compatibility probe (#315) and the unit the AD22
//! device grants (#642, #759) and the confined NVMe and AHCI drivers (#760) share through
//! [`share`]: a shared root with one domain per function, whose leaves change live. Each
//! change runs the invalidations `vtd::Caps::plan` names (write buffer, context cache, domain
//! IOTLB), through the invalidation queue when the unit offers one and the register interface
//! otherwise, with bounded waits. No interrupt remapping. In a build with
//! `KERNEL_IOMMU_UNIT=amd` the shared unit is the AMD IOMMU of `amd` instead (#855); only the
//! one-shot probe still looks for VT-d there.
use crate::{acpi, boot::BootInfo, dma, log, paging};
use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicBool, Ordering, fence};
use klib::dma::Owner;
use klib::pci::Bdf;
use klib::vtd;

#[cfg(amd_iommu)]
mod amd;
/// The unit the grants and the storage drivers share.
#[cfg(amd_iommu)]
pub use amd::Unit as SharedUnit;
#[cfg(not(amd_iommu))]
pub type SharedUnit = Unit;

type Result<T> = core::result::Result<T, &'static str>;
const BASE: u64 = 0xfed9_0000;
const GCMD: usize = 0x18;
const GSTS: usize = 0x1c;
const RTADDR: usize = 0x20;
const CCMD: usize = 0x28;
const FSTS: usize = 0x34;
const IQT: usize = 0x88;
const IQA: usize = 0x90;
const TE: u32 = 1 << 31;
const SRTP: u32 = 1 << 30;
const WBF: u32 = 1 << 27;
const QIE: u32 = 1 << 26;
/// GSTS bits that are not one-shot commands, so a GCMD write keeps them (TES, QIES, IRES, CFIS).
const PERSIST: u32 = 0x96ff_ffff;
/// FSTS: invalidation queue error, invalidation completion error, invalidation time-out error.
const QI_ERRORS: u32 = 1 << 4 | 1 << 5 | 1 << 6;
const SID: usize = 6 << 3;
/// Polls of a register or the wait status before a command counts as failed.
const POLLS: u32 = 100_000;
/// Descriptors in the one-page invalidation queue (IQA.QS=0, 128-bit descriptors).
const QUEUE: usize = 256;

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
    // Only the fresh q35 fixture: host bridge, VGA, LPC, SATA and SMBus; HDA when the build
    // enables it, the second domain's `edu` at 00:08.0, and the confined storage
    // controllers at their fixed addresses (#760): NVMe at 00:04.0, the AHCI disk's
    // controller at 00:05.0, the AD24 NIC at 00:07.0 and the xHCI at 00:09.0 (#761). No hotplug, no additional requester
    // or subordinate bridge.
    let hda = option_env!("KERNEL_HDA") == Some("qemu");
    // As `hda::grant::edu::enabled`, which this layer cannot call: edu needs the HDA grant.
    let edu = option_env!("KERNEL_IOMMU_EDU") == Some("qemu") && hda;
    // As `rtl8139::enabled`: the AD24 NIC at 00:07.0.
    let nic = option_env!("KERNEL_NIC") == Some("qemu");
    let expected = [
        ([0, 0], true),
        ([1, 0], true),
        ([6, 0], hda),
        ([31, 0], true),
        ([31, 2], true),
        ([31, 3], true),
        ([8, 0], edu),
        ([7, 0], nic),
        ([NVME_DEVFN >> 3, NVME_DEVFN & 7], STORAGE && NVME),
        ([AHCI_DEVFN >> 3, AHCI_DEVFN & 7], STORAGE && AHCI),
        ([USB_DEVFN >> 3, USB_DEVFN & 7], USB),
    ];
    let mut seen = [false; 11];
    for scope in t[64..].chunks_exact(8) {
        if scope == [3, 8, 0, 0, 0, 255, 0, 0] {
            continue;
        }
        if scope[..6] != [1, 8, 0, 0, 0, 0] || scope[6] > 31 || scope[7] > 7 {
            return Err("invalid DMAR scope");
        }
        let index = expected
            .iter()
            .position(|(e, wanted)| *wanted && scope[6..] == *e)
            .ok_or("unexpected DMA endpoint")?;
        if core::mem::replace(&mut seen[index], true) {
            return Err("duplicate controller scope");
        }
    }
    if expected
        .iter()
        .zip(seen)
        .any(|((_, wanted), s)| *wanted && !s)
    {
        return Err("incomplete fixture scopes");
    }
    Ok(())
}

/// A build setting of `qemu`, in a constant (`str` has no const `==`).
const fn qemu(v: Option<&str>) -> bool {
    match v {
        Some(v) => matches!(v.as_bytes(), b"qemu"),
        None => false,
    }
}
const NVME: bool = qemu(option_env!("KERNEL_NVME"));
const AHCI: bool = qemu(option_env!("KERNEL_AHCI"));
/// The build confines the xHCI driver to its own domain (#761).
const USB: bool = qemu(option_env!("KERNEL_IOMMU")) && qemu(option_env!("KERNEL_USB"));
/// The build confines the kernel's NVMe or AHCI driver to its own domain on the shared unit
/// (#760). Debug builds only, as this module.
const STORAGE: bool = qemu(option_env!("KERNEL_IOMMU")) && (NVME || AHCI);
/// Where a confined build expects QEMU's NVMe controller and the AHCI disk's controller.
pub const NVME_DEVFN: u8 = 4 << 3;
pub const AHCI_DEVFN: u8 = 5 << 3;
const USB_DEVFN: u8 = 9 << 3;
/// A kernel driver of this build needs the unit before it attaches.
pub const CONFINED: bool = STORAGE || USB;

/// The invalidation queue: its descriptor page, then the page the wait descriptors' status
/// is written to.
struct Queue {
    region: dma::Region,
    tail: usize,
    seq: u32,
}

pub struct Unit {
    regs: *mut u8,
    fault: usize,
    /// Fault recording registers (CAP.NFR + 1).
    records: usize,
    /// The IOTLB invalidation register, from ECAP.IRO.
    iotlb: usize,
    caps: vtd::Caps,
    ids: vtd::Ids,
    /// The probe's five tables, or the grants' root and context tables; pinned for the boot.
    tables: Option<dma::Region>,
    /// Each granted function's domain and its pinned tables.
    domains: [Option<(vtd::Domain, dma::Region)>; vtd::DOMAINS],
    queue: Option<Queue>,
    /// An invalidation failed or never completed: what the unit caches is unknown, so no
    /// grant may rely on it again this boot.
    broken: bool,
    /// `KERNEL_GRANT_FAULT=wait`: the next queued wait is never submitted.
    drop_wait: bool,
}

/// Whether the build enables the network driver, whose device has no domain.
fn competing() -> bool {
    option_env!("KERNEL_NET") == Some("qemu")
}

#[cfg_attr(amd_iommu, allow(dead_code, reason = "the grants use `amd::Unit`"))]
impl Unit {
    /// `shared`: the unit the grants and the kernel's drivers share ([`share`]), where NVMe,
    /// AHCI (#760) and xHCI (#761) get their own domains; otherwise the one-shot probe, whose root covers
    /// only HD Audio.
    pub fn new(boot: &BootInfo, top: u64, shared: bool) -> Result<Self> {
        // The root covers the entire unit, including drivers which attach later but can be
        // active by the time Adam runs. The network has no domain: a build that enables it is
        // refused, and so are the other drivers beside the one-shot probe.
        if competing() || (!shared && (NVME || AHCI || USB)) {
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
            records: 1,
            iotlb: 0,
            caps: vtd::Caps::default(),
            ids: vtd::Ids::new(7),
            tables: None,
            domains: [const { None }; vtd::DOMAINS],
            queue: None,
            broken: false,
            drop_wait: false,
        };
        let cap = u.read64(8);
        let ecap = u.read64(16);
        let ver = u.read(0);
        log!(
            "iommu: segment=0 scope=00:06.0 base={BASE:#x} ver={ver:#x} cap={cap:#x} ecap={ecap:#x}"
        );
        u.fault = ((cap >> 24) as usize & 0x3ff) * 16;
        u.iotlb = ((ecap >> 8) as usize & 0x3ff) * 16 + 8;
        u.records = usize::from(cap.to_le_bytes()[5]) + 1;
        u.caps = vtd::Caps::new(cap, ecap);
        u.ids = vtd::Ids::new(cap);
        if u.fault + 16 * u.records > 4096 {
            return Err("unsupported or active VT-d");
        }
        // QEMU's IRO is 0xf: IVA at 0xf0, IOTLB at 0xf8.
        if ver != 0x10
            || u.iotlb != 0xf8
            || cap & (1 << 9) == 0
            || (cap >> 16) & 63 < 38
            || u.fault != 0x220
            || u.read(GSTS) != 0
            || u.read64(RTADDR) != 0
            || u.read(FSTS) != 0
        {
            return Err("unsupported or active VT-d");
        }
        Ok(u)
    }

    fn read(&self, off: usize) -> u32 {
        assert!(off <= 4092 && off.is_multiple_of(4));
        // SAFETY: aligned register in the owned UC page.
        unsafe { self.regs.wrapping_add(off).cast::<u32>().read_volatile() }
    }

    fn read64(&self, off: usize) -> u64 {
        assert!(off <= 4088 && off.is_multiple_of(8));
        // SAFETY: aligned register in the owned UC page.
        unsafe { self.regs.wrapping_add(off).cast::<u64>().read_volatile() }
    }

    fn write(&self, off: usize, v: u32) {
        assert!(off <= 4092 && off.is_multiple_of(4));
        // SAFETY: aligned register in the owned UC page; callers name a register whose
        // write the unit's state allows.
        unsafe { self.regs.wrapping_add(off).cast::<u32>().write_volatile(v) }
    }

    fn write64(&self, off: usize, v: u64) {
        assert!(off <= 4088 && off.is_multiple_of(8));
        // SAFETY: as `write`.
        unsafe { self.regs.wrapping_add(off).cast::<u64>().write_volatile(v) }
    }

    /// Sets (`on`) or clears a GCMD bit, keeping the other enables, and waits for GSTS to
    /// follow. A one-shot command (SRTP) reports completion by setting its status bit.
    fn command(&self, bit: u32, on: bool) -> Result<()> {
        let keep = self.read(GSTS) & PERSIST;
        self.write(GCMD, if on { keep | bit } else { keep & !bit });
        for _ in 0..POLLS {
            if (self.read(GSTS) & bit != 0) == on {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("VT-d command timeout")
    }

    pub fn enable(&mut self, buffers: &dma::Region) -> Result<()> {
        let page = buffers.phys();
        // The one-shot probe writes its tables without invalidating anything.
        if self.caps.rwbf || self.caps.cm {
            return Err("unsupported or active VT-d");
        }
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
        self.write64(RTADDR, root);
        self.command(SRTP, true)?;
        self.command(TE, true)?;
        log!("iommu: TE=1 sid=0030 domain=1 page={page:#x}");
        if option_env!("KERNEL_IOMMU_ABORT") == Some("after-enable") {
            return Err("interrupted after enable");
        }
        Ok(())
    }

    pub fn mapped(&self) -> Result<()> {
        if self.read(GSTS) & TE == 0
            || self.read(FSTS) != 0
            || self.read64(self.fault + 8) >> 63 != 0
        {
            return Err("mapped fault");
        }
        log!("iommu: mapped codec=1af40022 faults=0");
        Ok(())
    }

    pub fn denied(&self, page: u64) -> Result<()> {
        let status = self.read(FSTS);
        let high = self.read64(self.fault + 8);
        let low = self.read64(self.fault);
        log!("iommu: FSTS={status:#x} FRCD={high:#x}/{low:#x}");
        // F=1, T=0 (write), FR=5, SID=00:06.0, first record only.
        if self.read(GSTS) & TE == 0 || status != 2 || high != 0x8000_0005_0000_0030 || low != page
        {
            return Err("unexpected fault");
        }
        // W1C F of the record validated against this unit's page.
        self.write(self.fault + 12, 1 << 31);
        if self.read(FSTS) != 0 {
            return Err("fault pending");
        }
        Ok(())
    }

    /// AD22: publishes a root whose bus-0 context table is empty, so every request of every
    /// function faults, sets up queued invalidation where the unit offers it (unless the
    /// build sets `KERNEL_IOMMU_QI=off`) and turns translation on. The tables stay pinned
    /// for the boot; `add_domain` gives a function its own domain. The second and later calls
    /// on a shared unit (the grant after a storage driver, #760) only check that translation
    /// still enforces the root.
    pub fn enable_root(&mut self) -> Result<()> {
        if self.tables.is_some() {
            return self.enforced();
        }
        let tables = dma::alloc(Owner::Hda, vtd::ROOT_TABLES).map_err(|_| "VT-d allocation")?;
        let root = tables.phys();
        let (off, value) = vtd::root_entry(root);
        self.store(root + off, value);
        self.tables = Some(tables);
        fence(Ordering::SeqCst);
        if self.caps.rwbf {
            self.flush_write_buffer()?;
        }
        self.write64(RTADDR, root);
        self.command(SRTP, true)?;
        if self.caps.qi && option_env!("KERNEL_IOMMU_QI") != Some("off") {
            self.enable_queue()?;
        }
        // A new root: drop whatever the unit cached before translation goes on.
        match self.queue {
            Some(_) => self.submit(&[vtd::qi::CONTEXT_GLOBAL, vtd::qi::IOTLB_GLOBAL])?,
            None => {
                self.flush_context(vtd::CCMD_GLOBAL)?;
                self.flush_iotlb(vtd::IOTLB_GLOBAL)?;
            }
        }
        self.command(TE, true)?;
        log!(
            "iommu: TE=1 root={root:#x} qi={} cm={} rwbf={} domains=0",
            self.queue.is_some(),
            self.caps.cm,
            self.caps.rwbf
        );
        Ok(())
    }

    /// Gives the function `sid` its own domain over the window `base..end`, with a new domain
    /// ID and no leaf, and makes its context entry present. Refused with nothing written when
    /// the function is not on bus 0, already has one or the IDs are exhausted.
    pub fn add_domain(&mut self, sid: u16, base: u64, end: u64) -> Result<vtd::Domain> {
        self.enforced()?;
        if sid > 0xff {
            return Err("function outside the root tables");
        }
        let root = self
            .tables
            .as_ref()
            .map(dma::Region::phys)
            .ok_or("no root")?;
        if self.domains.iter().flatten().any(|(d, _)| d.sid() == sid) {
            return Err("function already has a domain");
        }
        let slot = self
            .domains
            .iter()
            .position(Option::is_none)
            .ok_or("domain IDs exhausted")?;
        let did = self.ids.peek().ok_or("domain IDs exhausted")?;
        let tables = dma::alloc(Owner::Hda, vtd::TABLES).map_err(|_| "VT-d allocation")?;
        let d = vtd::Domain::new(tables.phys(), base, end, sid, did)
            .map_err(|_| "DMA reservation outside the domain")?;
        // Spent only once the domain exists; the tables are still unpublished.
        self.ids.take();
        for (off, value) in d.build() {
            self.store(d.tables() + off, value);
        }
        for (off, value) in d.context() {
            self.store(root + off, value);
        }
        self.domains[slot] = Some((d, tables));
        self.sync(&d, vtd::Change::Context)?;
        log!(
            "iommu: domain={did} sid={:04x} tables={:#x} leaves=0",
            d.sid(),
            d.tables()
        );
        Ok(d)
    }

    /// Writes one entry of the pinned tables or the invalidation queue, then writes its line
    /// back when the unit's walks do not snoop (ECAP.C clear, as in QEMU's model, which reads
    /// memory directly anyway).
    fn store(&self, addr: u64, value: u64) {
        let p = addr as *mut u64;
        // SAFETY: every caller passes an aligned address within the root tables, a domain's
        // tables (at an offset `vtd` computed) or the queue's descriptor page, which this unit
        // allocated, zeroed and pinned; identity-mapped below 4 GiB. An aligned 64-bit store
        // is atomic for the unit's walk.
        unsafe { p.write_volatile(value) };
        if !self.caps.coherent {
            // SAFETY: `p` is that identity-mapped entry; CLFLUSH only writes the line back,
            // and SSE2 (with CLFLUSH) is a CPU requirement (D3).
            unsafe { core::arch::x86_64::_mm_clflush(p.cast::<u8>()) };
        }
    }

    /// Whether translation still enforces the grants' domains: on, the root latched and every
    /// invalidation so far completed.
    pub fn enforced(&self) -> Result<()> {
        match &self.tables {
            _ if self.broken => Err("VT-d invalidation failed"),
            Some(t) if self.read(GSTS) & TE != 0 && self.read64(RTADDR) == t.phys() => Ok(()),
            _ => Err("translation is not enforced"),
        }
    }

    /// Makes the leaf of the page `iova` in `domain` map that page, or nothing. The change
    /// reaches the unit only at the next `commit`. Clearing works on a broken unit too, so a
    /// failed teardown still removes what it can.
    pub fn set_leaf(&self, domain: &vtd::Domain, iova: u64, present: bool) -> Result<()> {
        if present {
            self.enforced()?;
        }
        if !self.domains.iter().flatten().any(|(d, _)| d == domain) {
            return Err("not this unit's domain");
        }
        let (off, value) = domain.leaf(iova).map_err(|_| "IOVA outside the window")?;
        self.store(domain.tables() + off, if present { value } else { 0 });
        Ok(())
    }

    /// Makes the leaves `set_leaf` changed in `domain` visible to the unit: `present` after
    /// leaves were added, before the device is told about them; otherwise after leaves were
    /// cleared, before their pages are reused. Returns once every step completed.
    pub fn commit(&mut self, domain: &vtd::Domain, present: bool) -> Result<()> {
        self.enforced()?;
        let change = if present {
            vtd::Change::Map
        } else {
            vtd::Change::Unmap
        };
        self.sync(domain, change)
    }

    fn sync(&mut self, d: &vtd::Domain, change: vtd::Change) -> Result<()> {
        fence(Ordering::SeqCst);
        let plan = self.caps.plan(change);
        let r = self.run(d, plan);
        if r.is_err() {
            self.broken = true;
        }
        r
    }

    /// Runs the plan's steps in `Plan::steps` order. With the queue, the invalidations are
    /// queued in that order and submitted together with one wait; a fenced wait between the
    /// context and the IOTLB invalidation keeps a unit that processes descriptors out of
    /// order from refilling the IOTLB through a stale context entry.
    fn run(&mut self, d: &vtd::Domain, plan: vtd::Plan) -> Result<()> {
        let fence = self.queue.as_ref().map(|q| q.region.phys() + 4096 + 4);
        let mut descs = [[0; 2]; 3];
        let mut n = 0;
        for step in plan.steps() {
            match (step, fence) {
                (vtd::Step::WriteBuffer, _) => self.flush_write_buffer()?,
                (vtd::Step::Context, Some(_)) => {
                    descs[n] = vtd::qi::context_device(d.sid());
                    n += 1;
                }
                (vtd::Step::Iotlb, Some(status)) => {
                    if n > 0 {
                        descs[n] = vtd::qi::fence(status);
                        n += 1;
                    }
                    descs[n] = vtd::qi::iotlb_domain(d.did());
                    n += 1;
                }
                (vtd::Step::Context, None) => self.flush_context(vtd::ccmd_device(d.sid()))?,
                (vtd::Step::Iotlb, None) => self.flush_iotlb(vtd::iotlb_domain(d.did()))?,
            }
        }
        if n == 0 {
            return Ok(());
        }
        self.submit(&descs[..n])
    }

    /// GCMD.WBF: the unit has seen every table write once GSTS.WBFS clears.
    fn flush_write_buffer(&self) -> Result<()> {
        self.write(GCMD, self.read(GSTS) & PERSIST | WBF);
        for _ in 0..POLLS {
            if self.read(GSTS) & WBF == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("write-buffer flush timeout")
    }

    /// A context-cache invalidation through CCMD (register interface only).
    fn flush_context(&self, cmd: u64) -> Result<()> {
        self.write64(CCMD, cmd);
        for _ in 0..POLLS {
            let v = self.read64(CCMD);
            if v >> 63 == 0 {
                // CAIG 00 means the unit refused the request.
                return if v >> 59 & 3 == 0 {
                    Err("context invalidation refused")
                } else {
                    Ok(())
                };
            }
            core::hint::spin_loop();
        }
        Err("context invalidation timeout")
    }

    /// An IOTLB invalidation through the register `new` checked at 0xf8 (register
    /// interface only).
    fn flush_iotlb(&self, cmd: u64) -> Result<()> {
        self.write64(self.iotlb, cmd);
        for _ in 0..POLLS {
            let v = self.read64(self.iotlb);
            if v >> 63 == 0 {
                // IAIG 00 means the unit refused the request.
                return if v >> 57 & 3 == 0 {
                    Err("IOTLB invalidation refused")
                } else {
                    Ok(())
                };
            }
            core::hint::spin_loop();
        }
        Err("IOTLB invalidation timeout")
    }

    fn enable_queue(&mut self) -> Result<()> {
        let region = dma::alloc(Owner::Hda, 2).map_err(|_| "VT-d allocation")?;
        self.write64(IQT, 0);
        // 4 KiB, 256 128-bit descriptors: QS=0, DW=0.
        self.write64(IQA, region.phys());
        self.command(QIE, true)?;
        self.queue = Some(Queue {
            region,
            tail: 0,
            seq: 0,
        });
        Ok(())
    }

    /// Queues `descs` and a wait descriptor, then waits a bounded time for the wait's status.
    /// A wait that never completes, or a queue error, fails: the caller quarantines.
    fn submit(&mut self, descs: &[[u64; 2]]) -> Result<()> {
        let drop_wait = core::mem::take(&mut self.drop_wait);
        let Some(q) = self.queue.as_mut() else {
            return Err("no invalidation queue");
        };
        if descs.len() + 1 >= QUEUE {
            return Err("too many descriptors");
        }
        q.seq = q.seq.wrapping_add(1);
        let (seq, ring) = (q.seq, q.region.phys());
        let status = (ring + 4096) as *mut u32;
        // SAFETY: the first word of the queue's second page, which only this unit owns and
        // only the wait descriptor below makes the unit write.
        unsafe { status.write_volatile(0) };
        let mut tail = q.tail;
        for d in descs.iter().chain([&vtd::qi::wait(ring + 4096, seq)]) {
            let at = ring + tail as u64 * 16;
            self.store(at, d[0]);
            self.store(at + 8, d[1]);
            tail = (tail + 1) % QUEUE;
        }
        if let Some(q) = self.queue.as_mut() {
            q.tail = tail;
        }
        fence(Ordering::SeqCst);
        if !drop_wait {
            self.write64(IQT, tail as u64 * 16);
        }
        for _ in 0..POLLS {
            // SAFETY: as above; the unit writes the word once the wait is reached.
            if unsafe { status.read_volatile() } == seq {
                return Ok(());
            }
            if self.read(FSTS) & QI_ERRORS != 0 {
                return Err("invalidation queue error");
            }
            core::hint::spin_loop();
        }
        Err("invalidation wait timeout")
    }

    /// `KERNEL_GRANT_FAULT=wait`: the next queued invalidation is never handed to the unit,
    /// so its wait times out (edge case 5 of #759).
    pub fn drop_next_wait(&mut self) {
        self.drop_wait = self.queue.is_some();
    }

    /// Clears every pending primary fault, from the record FSTS.FRI names on, and gives each
    /// to `each`; then clears an overflow, which it returns.
    pub fn take_faults(&self, mut each: impl FnMut(vtd::Fault)) -> bool {
        let status = self.read(FSTS);
        for i in vtd::records(status, self.records) {
            // Records below NFR + 1, checked against the register page in `new`.
            let at = self.fault + 16 * i;
            let f = vtd::Fault {
                high: self.read64(at + 8),
                low: self.read64(at),
            };
            if f.pending() {
                // W1C its F.
                self.write(at + 12, 1 << 31);
                each(f);
            }
        }
        let overflow = vtd::overflow(status);
        if overflow {
            // W1C PFO; PPF follows the records' F.
            self.write(FSTS, vtd::PFO);
        }
        overflow
    }

    pub fn finish(self) -> Result<()> {
        if self.tables.is_some() {
            self.command(TE, false)?;
            // No second domain or handoff. Quarantine the latched root and
            // subordinate tables until the disposable VM exits.
            log!("iommu: TE=0 tables pinned until reset");
        }
        Ok(())
    }
}

/// The unit for the boot, shared by the AD22 device grants and the confined storage drivers
/// (#760), with the faults drained from it and not yet taken.
struct Shared {
    unit: core::result::Result<SharedUnit, &'static str>,
    /// The modern profile: a storage driver without its domain is refused, never unconfined.
    required: bool,
    faults: VecDeque<vtd::Fault>,
}

/// Set once by the first [`share`], before any process or AP exists; then reached only under
/// `BUSY`.
static mut SHARED: Option<Shared> = None;
static BUSY: AtomicBool = AtomicBool::new(false);

/// `f` on the shared state; `None` before [`share`] and while another caller holds it. The
/// compatibility profile's storage runs on CPU0 with interrupts off; the modern profile's
/// grants and storage run in system calls and the scheduler on its one CPU; no interrupt
/// handler reaches here. `BUSY` turns a nested or concurrent call into a refusal.
fn state<T>(f: impl FnOnce(&mut Shared) -> T) -> Option<T> {
    if BUSY.swap(true, Ordering::Acquire) {
        return None;
    }
    // SAFETY: `BUSY` is held, so this is the only reference; none outlives `f`.
    let r = unsafe { (&raw mut SHARED).as_mut_unchecked() }
        .as_mut()
        .map(f);
    BUSY.store(false, Ordering::Release);
    r
}

/// Claims the unit for the boot on the first call and returns whether it was admitted; later
/// calls return the first result. Maps its registers, so the first call runs on the boot CPU
/// before the APs start. Translation goes on at the first [`Unit::enable_root`]. `last` is
/// the highest requester ID of the machine (`pci::last_requester`), which sizes the AMD
/// unit's device table.
pub fn share(boot: &BootInfo, top: u64, required: bool, last: u16) -> Result<()> {
    #[cfg(not(amd_iommu))]
    let _ = last;
    // SAFETY: the boot CPU before any AP, process or interrupt handler; the only writer.
    let s = unsafe { (&raw mut SHARED).as_mut_unchecked() };
    let s = s.get_or_insert_with(|| Shared {
        #[cfg(not(amd_iommu))]
        unit: Unit::new(boot, top, true),
        #[cfg(amd_iommu)]
        unit: SharedUnit::new(boot, top, last),
        required,
        faults: VecDeque::new(),
    });
    s.unit.as_ref().map(|_| ()).map_err(|e| *e)
}

/// `f` on the shared unit, or why there is none.
pub fn with<T>(f: impl FnOnce(&mut SharedUnit) -> Result<T>) -> Result<T> {
    state(|s| match &mut s.unit {
        Ok(u) => f(u),
        Err(e) => Err(*e),
    })
    .unwrap_or(Err("IOMMU busy or absent"))
}

/// The next drained fault, of any requester. Once the last one drained is handed out, every
/// record the unit holds is read and cleared at once, and an overflow is logged.
pub fn next_fault() -> Option<vtd::Fault> {
    state(|s| {
        if s.faults.is_empty() {
            drain(s);
        }
        s.faults.pop_front()
    })
    .flatten()
}

/// Moves every pending record into the queue and clears it; returns whether the unit lost
/// records (PFO), which it logs.
fn drain(s: &mut Shared) -> bool {
    let Ok(u) = &mut s.unit else {
        return false;
    };
    let q = &mut s.faults;
    let overflow = u.take_faults(|f| q.push_back(f));
    if overflow {
        log!("iommu: fault overflow: records were lost");
    }
    overflow
}

/// Faults kept for [`next_fault`]. The compatibility profile has no scheduler poll, so the
/// faults of a requester without a storage domain would otherwise pile up there.
const FAULTS_KEPT: usize = 64;

/// Drains every record, then removes the faults of requester `sid`, oldest first, into
/// `each`. Faults of other requesters stay for [`next_fault`], at most [`FAULTS_KEPT`].
/// Returns whether the command fails: `sid` faulted, or records were lost (`vtd::take_of`).
pub fn take_faults_of(sid: u16, mut each: impl FnMut(vtd::Fault)) -> bool {
    state(|s| {
        let overflow = drain(s);
        let t = vtd::take_of(&mut s.faults, sid, FAULTS_KEPT, overflow);
        t.mine.into_iter().for_each(&mut each);
        if t.dropped > 0 && STORAGE_LINES.fetch_add(1, Ordering::Relaxed) < 64 {
            log!(
                "iommu: {} older faults of other requesters dropped",
                t.dropped
            );
        }
        t.faulted
    })
    .unwrap_or(true)
}

/// The pattern of a page no domain maps and the CPU wrote last: a write the domain should
/// have refused shows up as a changed byte.
pub const POISON: u8 = 0xa5;

/// Fills whole pages of the DMA reservation from `phys` with [`POISON`]; refuses anything
/// else. The caller owns those pages and no leaf of any domain maps them.
pub fn poison(phys: u64, bytes: usize) -> Result<()> {
    let (base, end) = dma::range();
    let last = phys.checked_add(bytes as u64);
    if !phys.is_multiple_of(4096) || phys < base || last.is_none_or(|l| l > end) {
        return Err("pages outside the reservation");
    }
    // SAFETY: checked above to lie in the identity-mapped reservation, which the dma module
    // keeps out of every heap; as the caller states, neither a device nor a process reaches
    // these pages, so the CPU write races nothing.
    unsafe { (phys as *mut u8).write_bytes(POISON, bytes) };
    Ok(())
}

/// Whether every byte of the reservation page `page` still holds [`POISON`].
pub fn page_intact(page: u64) -> Result<()> {
    let (base, end) = dma::range();
    if !page.is_multiple_of(4096) || page < base || page >= end {
        return Err("page outside the reservation");
    }
    let p = page as *const u8;
    for i in 0..4096 {
        // SAFETY: within an identity-mapped page of the reservation, which the dma module
        // keeps out of every heap; a read has no effect on its owner.
        if unsafe { p.wrapping_add(i).read_volatile() } != POISON {
            return Err("page changed");
        }
    }
    Ok(())
}

/// The error of a storage command whose controller faulted: the command fails, the
/// controller stays online.
pub const FAULTED: &str = "DMA fault";
/// Pages one storage command maps at most: NVMe's 32 bounce pages and its PRP list.
pub const COMMAND_PAGES: usize = 33;
/// Storage fault lines logged per boot.
static STORAGE_LINES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// A kernel storage driver's own domain on the shared unit (#760). Its queue pages stay
/// mapped while the controller runs; every other page is mapped only while a command that
/// names it is in flight, and cleared and invalidated before the driver reuses it.
pub struct Storage {
    domain: vtd::Domain,
}

impl Storage {
    /// The domain of the function `bdf` over the DMA reservation, with no leaf. `None`
    /// in a build that does not confine the driver, and in the compatibility profile when the
    /// unit was not admitted: translation is then off, and the driver runs unconfined, which
    /// is logged. Refused when the unit was not admitted in the modern profile, and whenever
    /// translation is on but the function cannot get its domain.
    pub fn attach(name: &str, bdf: Bdf) -> Result<Option<Storage>> {
        let (enabled, fixed) = match name {
            "nvme" => (STORAGE, NVME_DEVFN),
            "ahci" => (STORAGE, AHCI_DEVFN),
            _ => (USB, USB_DEVFN),
        };
        if !enabled {
            log!("{name}: DMA unconfined: build has no KERNEL_IOMMU=qemu");
            return Ok(None);
        }
        let admitted = state(|s| (s.required, s.unit.as_ref().map(|_| ()).map_err(|e| *e)));
        let (required, admitted) = admitted.unwrap_or((true, Err("no VT-d unit")));
        if let Err(e) = admitted {
            if required {
                return Err(e);
            }
            log!("{name}: DMA unconfined: {e}");
            return Ok(None);
        }
        let sid = bdf.requester();
        // The DMAR check and the storage grants name fixed addresses. The AMD unit's table is
        // parsed for the device, so the USB controller may lie anywhere there.
        let anywhere = cfg!(amd_iommu) && name == "usb";
        if sid != u16::from(fixed) && !anywhere {
            return Err("controller outside the DMAR fixture");
        }
        let (base, end) = dma::range();
        let domain = with(|u| {
            u.enable_root()?;
            u.add_domain(sid, base, end)
        })?;
        Ok(Some(Storage { domain }))
    }

    /// Makes `pages` translate to themselves before the controller learns of them; all or
    /// nothing. First drains the unit, so a stale record of another requester does not hold
    /// the record register this command's fault would need (QEMU has one). Nothing may yield
    /// or drain the unit between `map` and `release`, or a fault of this command would be lost.
    pub fn map(&self, pages: &[u64]) -> Result<()> {
        if pages.len() > COMMAND_PAGES {
            return Err("command maps too many pages");
        }
        state(drain);
        with(|u| {
            for (i, &p) in pages.iter().enumerate() {
                if let Err(e) = u.set_leaf(&self.domain, p, true) {
                    for &q in &pages[..i] {
                        let _ = u.set_leaf(&self.domain, q, false);
                    }
                    u.commit(&self.domain, false)?;
                    return Err(e);
                }
            }
            u.commit(&self.domain, true)
        })
    }

    /// Clears the leaves of `pages` and invalidates the domain, then fails with [`FAULTED`]
    /// when the controller faulted since the last release, or the unit lost fault records. Any other error means the unit no
    /// longer proves what the controller reaches: the driver takes it offline and keeps its
    /// pages. Runs after the command completed, or after bus mastering was turned off.
    pub fn release(&self, pages: &[u64]) -> Result<()> {
        with(|u| {
            let mut leaves = Ok(());
            for &p in pages {
                leaves = leaves.and(u.set_leaf(&self.domain, p, false));
            }
            leaves.and(u.commit(&self.domain, false))
        })?;
        if self.faulted() { Err(FAULTED) } else { Ok(()) }
    }

    /// Whether the controller faulted, or the unit lost fault records, since the last call or
    /// [`Storage::release`]. Logs the faults.
    pub fn faulted(&self) -> bool {
        take_faults_of(self.domain.sid(), |f| {
            let n = STORAGE_LINES.fetch_add(1, Ordering::Relaxed);
            if n < 64 {
                log!(
                    "iommu: fault sid={:04x} reason={} {} page={:#x} record={:#x}/{:#x}",
                    f.sid(),
                    f.reason(),
                    if f.write() { "write" } else { "read" },
                    f.page(),
                    f.high,
                    f.low
                );
            }
        })
    }
}
