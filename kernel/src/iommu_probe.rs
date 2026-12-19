//! The q35 legacy VT-d fixture: the one-shot compatibility probe (#315) and the AD22 device
//! grants' unit (#642, #759): a shared root with one domain per granted function, whose
//! leaves change live. Each change runs the invalidations `vtd::Caps::plan` names (write
//! buffer, context cache, domain IOTLB), through the invalidation queue when the unit offers
//! one and the register interface otherwise, with bounded waits. No interrupt remapping.
use crate::{acpi, boot::BootInfo, dma, log, paging};
use core::sync::atomic::{Ordering, fence};
use klib::dma::Owner;
use klib::vtd;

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
    // Only the fresh q35 fixture: host bridge, VGA, HDA, LPC, SATA and SMBus, and the
    // second domain's `edu` at 00:08.0 when that build asks for it. No hotplug, no
    // additional requester or subordinate bridge.
    let expected = [[0, 0], [1, 0], [6, 0], [31, 0], [31, 2], [31, 3], [8, 0]];
    // As `hda::grant::edu::enabled`, which this layer cannot call: edu needs the HDA grant.
    let edu = option_env!("KERNEL_IOMMU_EDU") == Some("qemu")
        && option_env!("KERNEL_HDA") == Some("qemu");
    let wanted = if edu { 7 } else { 6 };
    let mut seen = [false; 7];
    for scope in t[64..].chunks_exact(8) {
        if scope == [3, 8, 0, 0, 0, 255, 0, 0] {
            continue;
        }
        if scope[..6] != [1, 8, 0, 0, 0, 0] || scope[6] > 31 || scope[7] > 7 {
            return Err("invalid DMAR scope");
        }
        let index = expected[..wanted]
            .iter()
            .position(|e| scope[6..] == *e)
            .ok_or("unexpected DMA endpoint")?;
        if core::mem::replace(&mut seen[index], true) {
            return Err("duplicate controller scope");
        }
    }
    if !seen[..wanted].iter().all(|present| *present) {
        return Err("incomplete fixture scopes");
    }
    Ok(())
}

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

impl Unit {
    pub fn new(boot: &BootInfo, top: u64) -> Result<Self> {
        // The temporary root covers the entire unit, including drivers which attach later
        // but can be active by the time Adam runs. None of these drivers has a domain yet
        // (#760, #761): a build that enables one is refused.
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
    /// for the boot; `add_domain` gives a function its own domain.
    pub fn enable_root(&mut self) -> Result<()> {
        if self.tables.is_some() {
            return Err("VT-d already enabled");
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

    /// Gives the bus-0 function `devfn` its own domain over the window `base..end`, with a
    /// new domain ID and no leaf, and makes its context entry present. Refused with nothing
    /// written when the function already has one or the IDs are exhausted.
    pub fn add_domain(&mut self, devfn: u8, base: u64, end: u64) -> Result<vtd::Domain> {
        self.enforced()?;
        let root = self
            .tables
            .as_ref()
            .map(dma::Region::phys)
            .ok_or("no root")?;
        if self
            .domains
            .iter()
            .flatten()
            .any(|(d, _)| d.devfn() == devfn)
        {
            return Err("function already has a domain");
        }
        let slot = self
            .domains
            .iter()
            .position(Option::is_none)
            .ok_or("domain IDs exhausted")?;
        let did = self.ids.peek().ok_or("domain IDs exhausted")?;
        let tables = dma::alloc(Owner::Hda, vtd::TABLES).map_err(|_| "VT-d allocation")?;
        let d = vtd::Domain::new(tables.phys(), base, end, devfn, did)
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
    /// queued in that order and submitted together with one wait.
    fn run(&mut self, d: &vtd::Domain, plan: vtd::Plan) -> Result<()> {
        let queued = self.queue.is_some();
        let mut descs = [[0; 2]; 2];
        let mut n = 0;
        for step in plan.steps() {
            match step {
                vtd::Step::WriteBuffer => self.flush_write_buffer()?,
                vtd::Step::Context if queued => {
                    descs[n] = vtd::qi::context_device(d.sid());
                    n += 1;
                }
                vtd::Step::Iotlb if queued => {
                    descs[n] = vtd::qi::iotlb_domain(d.did());
                    n += 1;
                }
                vtd::Step::Context => self.flush_context(vtd::ccmd_device(d.sid()))?,
                vtd::Step::Iotlb => self.flush_iotlb(vtd::iotlb_domain(d.did()))?,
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
