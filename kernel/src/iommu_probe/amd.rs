//! The AMD-Vi unit behind the device grants and the confined storage drivers (#855), with the
//! calls of the VT-d [`super::Unit`]. `klib::amdvi` reads the ACPI table and computes every
//! value; this module owns the registers, the device table, the command buffer and the event
//! log. Translation goes on with every device blocked, and a function gets its own domain
//! afterwards. A unit that firmware left on is refused. No interrupt remapping. Builds with
//! `KERNEL_IOMMU=qemu KERNEL_IOMMU_UNIT=amd` only: debug ones, and the look-only preview.
use super::{POLLS, Result, competing};
use crate::{acpi, boot::BootInfo, dma, log, paging};
use core::sync::atomic::{Ordering, fence};
use klib::amdvi::{self, Event, Ivrs, Requesters, command};
use klib::dma::Owner;
use klib::vtd;

/// The registers this module uses lie in the first 16 KiB.
const BYTES: u64 = 0x4000;
const DEVICES: usize = 0;
const COMMANDS: usize = 8;
const EVENTS: usize = 0x10;
const CONTROL: usize = 0x18;
const EXCLUSION: usize = 0x20;
const EXCLUSION_LIMIT: usize = 0x28;
const FEATURES: usize = 0x30;
const COMMAND_HEAD: usize = 0x2000;
const COMMAND_TAIL: usize = 0x2008;
const EVENT_HEAD: usize = 0x2010;
const EVENT_TAIL: usize = 0x2018;
const STATUS: usize = 0x2020;

/// CONTROL: translation, translation of tunnelled requests too, event log, snooped device
/// table reads and the command buffer. Every interrupt and optional feature stays off.
const ON: u64 = 1;
const LOG: u64 = 1 << 2;
const ENABLE: u64 = ON | 1 << 1 | LOG | 1 << 10 | 1 << 12;
/// STATUS: events were lost (write 1 to clear); the log runs; the command buffer runs.
const OVERFLOW: u64 = 1;
const LOG_RUNS: u64 = 1 << 3;
const COMMANDS_RUN: u64 = 1 << 4;
/// FEATURES: the unit has the command that empties every cache.
const INVALIDATE_ALL: u64 = 1 << 6;
/// A command buffer or event log of one page: 256 entries of 16 bytes.
const LENGTH: u64 = 8 << 56;
const RING: u64 = 4096;

/// The pages the unit reads and writes, pinned for the boot.
struct Tables {
    devices: dma::Region,
    /// The page table of every blocked device; stays zero.
    empty: dma::Region,
    /// The command buffer, then the page a completed wait is stored to.
    commands: dma::Region,
    events: dma::Region,
}

/// `pages` zeroed pages for the unit. The zeros are written back too: its reads need not snoop.
fn alloc(pages: usize) -> Result<dma::Region> {
    let r = dma::alloc(Owner::Hda, pages).map_err(|_| "AMD IOMMU allocation")?;
    for line in (0..r.bytes()).step_by(64) {
        // SAFETY: a line of the identity-mapped region just allocated; CLFLUSH only writes it
        // back, and every CPU the kernel supports has it (D3).
        unsafe { core::arch::x86_64::_mm_clflush((r.phys() as *const u8).wrapping_add(line)) };
    }
    Ok(r)
}

pub struct Unit {
    regs: *mut u8,
    ivrs: Ivrs<'static>,
    ids: vtd::Ids,
    /// Pages of the device table, which covers every function of the machine.
    pages: usize,
    tables: Option<Tables>,
    /// Each granted function's domain, its requester IDs and its pinned tables.
    domains: [Option<(vtd::Domain, Requesters, dma::Region)>; vtd::DOMAINS],
    /// Byte offsets of the next command and of the next event.
    tail: u64,
    head: u64,
    seq: u64,
    /// A command failed or never completed: what the unit caches is unknown, so no grant may
    /// rely on it again this boot.
    broken: bool,
    /// `KERNEL_GRANT_FAULT=wait`: the next commands are never handed to the unit.
    drop_wait: bool,
}

impl Unit {
    pub fn new(boot: &BootInfo, top: u64, last: u16) -> Result<Self> {
        if competing() {
            return Err("competing DMA driver");
        }
        let ivrs = amdvi::parse(acpi::ivrs(boot, top)?)?;
        // SAFETY: the boot CPU before any AP or process; the registers of the one unit the
        // checksummed table names, which nothing else drives. map_mmio rejects aliases of RAM
        // and of the reserved pools.
        let regs = unsafe { paging::map_mmio(ivrs.base, BYTES, boot)? };
        let interrupt = ivrs.last_interrupt().unwrap_or(0);
        let u = Self {
            regs,
            ivrs,
            // An AMD domain ID has 16 bits; CAP.ND of 6 is VT-d's name for that.
            ids: vtd::Ids::new(6),
            pages: amdvi::table_pages(last.max(interrupt)),
            tables: None,
            domains: [const { None }; vtd::DOMAINS],
            tail: 0,
            head: 0,
            seq: 0,
            broken: false,
            drop_wait: false,
        };
        let (features, control, status) = (u.read(FEATURES), u.read(CONTROL), u.read(STATUS));
        log!(
            "iommu: amd id={:04x} base={:#x} features={features:#x} table={:x?} control={control:#x} status={status:#x}",
            ivrs.id,
            ivrs.base,
            ivrs.features
        );
        // Firmware's copy of the register may differ from it. The one feature used must be in
        // both, and without a copy there may be no such register.
        if ivrs.features.unwrap_or(0) & features & INVALIDATE_ALL == 0 {
            return Err("unsupported AMD IOMMU");
        }
        if interrupt > u.last() {
            return Err("interrupt controller outside the device table");
        }
        // Changing the tables of a running unit would open a window (edge case 7 of #855).
        if control & (ON | LOG | 1 << 12) != 0 || status & (LOG_RUNS | COMMANDS_RUN) != 0 {
            return Err("AMD IOMMU already on");
        }
        Ok(u)
    }

    fn read(&self, off: usize) -> u64 {
        assert!(off as u64 <= BYTES - 8 && off.is_multiple_of(8));
        // SAFETY: an aligned register in the owned uncached pages.
        unsafe { self.regs.wrapping_add(off).cast::<u64>().read_volatile() }
    }

    fn write(&self, off: usize, v: u64) {
        assert!(off as u64 <= BYTES - 8 && off.is_multiple_of(8));
        // SAFETY: as `read`; callers name a register whose write the unit's state allows.
        unsafe { self.regs.wrapping_add(off).cast::<u64>().write_volatile(v) }
    }

    /// Waits a bounded time until the bits `mask` of STATUS read `want`.
    fn settle(&self, mask: u64, want: u64) -> Result<()> {
        for _ in 0..POLLS {
            if self.read(STATUS) & mask == want {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("AMD IOMMU status timeout")
    }

    /// Writes one word of the unit's pinned tables, then writes its cache line back: page
    /// walks need not snoop.
    fn store(&self, addr: u64, value: u64) {
        let p = addr as *mut u64;
        // SAFETY: every caller passes an aligned address within the regions of `Tables` or of
        // a domain, which this unit allocated, zeroed and pinned; identity-mapped below 4 GiB.
        // An aligned 64-bit store is atomic for the unit's reads.
        unsafe { p.write_volatile(value) };
        // SAFETY: `p` is that identity-mapped word; CLFLUSH only writes the line back, and
        // SSE2 (with CLFLUSH) is a CPU requirement (D3).
        unsafe { core::arch::x86_64::_mm_clflush(p.cast::<u8>()) };
    }

    /// Writes the device table entry of `id` in the order that opens nothing on the way.
    fn enter(&self, devices: u64, id: u16, entry: amdvi::Dte) {
        let at = devices + u64::from(id) * amdvi::DTE_BYTES;
        for (word, value) in amdvi::replace(entry) {
            self.store(at + word as u64 * 8, value);
        }
    }

    /// Blocks every device, sets up the command buffer and the event log and turns translation
    /// on. The tables stay pinned for the boot. Later calls only check that translation still
    /// enforces them.
    pub fn enable_root(&mut self) -> Result<()> {
        if self.tables.is_some() {
            return self.enforced();
        }
        let t = Tables {
            devices: alloc(self.pages)?,
            empty: alloc(1)?,
            commands: alloc(2)?,
            events: alloc(1)?,
        };
        let blocked = amdvi::blocked(t.empty.phys());
        for id in 0..=self.last() {
            self.enter(t.devices.phys(), id, blocked);
        }
        fence(Ordering::SeqCst);
        // No range that bypasses translation.
        self.write(EXCLUSION, 0);
        self.write(EXCLUSION_LIMIT, 0);
        self.write(DEVICES, t.devices.phys() | (self.pages as u64 - 1));
        self.write(COMMANDS, t.commands.phys() | LENGTH);
        self.write(EVENTS, t.events.phys() | LENGTH);
        for off in [COMMAND_HEAD, COMMAND_TAIL, EVENT_HEAD, EVENT_TAIL] {
            self.write(off, 0);
        }
        self.write(STATUS, OVERFLOW);
        let root = t.devices.phys();
        self.tables = Some(t);
        self.write(CONTROL, ENABLE);
        // Firmware may have used the unit before: empty its caches before any grant.
        let started = self
            .settle(LOG_RUNS | COMMANDS_RUN, LOG_RUNS | COMMANDS_RUN)
            .and_then(|()| self.submit(&[command::ALL]));
        if let Err(e) = started {
            self.broken = true;
            return Err(e);
        }
        log!(
            "iommu: TE=1 amd devices={root:#x} ids={} domains=0",
            self.pages * amdvi::TABLE_IDS
        );
        self.enforced()
    }

    /// The last requester ID the device table covers; the unit denies those past it.
    fn last(&self) -> u16 {
        u16::try_from(self.pages * amdvi::TABLE_IDS - 1).unwrap_or(u16::MAX)
    }

    /// Gives the function `sid` its own domain over the window `base..end`, with a new
    /// domain ID and no leaf, under every ID it sends requests with. Refused with nothing
    /// written when the table does not let it be confined, one of its IDs has a domain, or the
    /// domain IDs are exhausted.
    pub fn add_domain(&mut self, sid: u16, base: u64, end: u64) -> Result<vtd::Domain> {
        self.enforced()?;
        let devices = self
            .tables
            .as_ref()
            .ok_or("no device table")?
            .devices
            .phys();
        let r = self.ivrs.requesters(sid)?;
        if r.ids().any(|id| id > self.last()) {
            return Err("requester outside the device table");
        }
        let taken = |id| {
            let mut all = self.domains.iter().flatten().flat_map(|(_, r, _)| r.ids());
            all.any(|other| other == id)
        };
        if r.ids().any(taken) {
            return Err("function already has a domain");
        }
        let slot = self
            .domains
            .iter()
            .position(Option::is_none)
            .ok_or("domain IDs exhausted")?;
        let did = self.ids.peek().ok_or("domain IDs exhausted")?;
        let tables = alloc(vtd::TABLES)?;
        let d = vtd::Domain::new(tables.phys(), base, end, sid, did)
            .map_err(|_| "DMA reservation outside the domain")?;
        // Spent only once the domain exists; the tables are still unpublished.
        self.ids.take();
        let amd = amdvi::Domain::of(d);
        for (off, value) in amd.build() {
            self.store(d.tables() + off, value);
        }
        fence(Ordering::SeqCst);
        for id in r.ids() {
            self.enter(devices, id, amd.dte());
        }
        self.domains[slot] = Some((d, r, tables));
        self.invalidate(&d, r.ids().map(command::device))?;
        log!(
            "iommu: domain={did} sid={:04x} tables={:#x} leaves=0",
            d.sid(),
            d.tables()
        );
        Ok(d)
    }

    /// Whether translation still enforces the grants' domains: on, the device table latched,
    /// the command buffer running and every invalidation so far completed.
    pub fn enforced(&self) -> Result<()> {
        match &self.tables {
            _ if self.broken => Err("AMD IOMMU invalidation failed"),
            Some(t)
                if self.read(CONTROL) & ON != 0
                    && self.read(DEVICES) == t.devices.phys() | (self.pages as u64 - 1)
                    && self.read(STATUS) & COMMANDS_RUN != 0 =>
            {
                Ok(())
            }
            _ => Err("translation is not enforced"),
        }
    }

    /// As [`super::Unit::set_leaf`].
    pub fn set_leaf(&self, domain: &vtd::Domain, iova: u64, present: bool) -> Result<()> {
        if present {
            self.enforced()?;
        }
        if !self.domains.iter().flatten().any(|(d, ..)| d == domain) {
            return Err("not this unit's domain");
        }
        let leaf = amdvi::Domain::of(*domain).leaf(iova);
        let (off, value) = leaf.map_err(|_| "IOVA outside the window")?;
        self.store(domain.tables() + off, if present { value } else { 0 });
        Ok(())
    }

    /// As [`super::Unit::commit`]. Added leaves are invalidated too: a unit may cache entries
    /// that are not present (NpCache).
    pub fn commit(&mut self, domain: &vtd::Domain, _present: bool) -> Result<()> {
        self.enforced()?;
        self.invalidate(domain, core::iter::empty())
    }

    /// Runs `first` and drops every cached translation of `d`, then waits for both.
    fn invalidate(&mut self, d: &vtd::Domain, first: impl Iterator<Item = [u64; 2]>) -> Result<()> {
        let mut list = [[0; 2]; 3];
        let mut n = 0;
        for c in first.chain([command::domain(d.did())]) {
            *list.get_mut(n).ok_or("too many commands")? = c;
            n += 1;
        }
        let r = self.submit(&list[..n]);
        self.broken |= r.is_err();
        r
    }

    /// Queues `commands` and a wait, then waits a bounded time for the wait's store. Commands
    /// that never complete, or stop the buffer, fail: the caller quarantines.
    fn submit(&mut self, commands: &[[u64; 2]]) -> Result<()> {
        let drop_wait = core::mem::take(&mut self.drop_wait);
        let ring = self.tables.as_ref().ok_or("no command buffer")?;
        let ring = ring.commands.phys();
        self.seq += 1;
        let done = (ring + RING) as *const u64;
        for c in commands
            .iter()
            .chain([&command::wait(ring + RING, self.seq)])
        {
            self.store(ring + self.tail, c[0]);
            self.store(ring + self.tail + 8, c[1]);
            self.tail = (self.tail + 16) % RING;
        }
        fence(Ordering::SeqCst);
        if !drop_wait {
            self.write(COMMAND_TAIL, self.tail);
        }
        for _ in 0..POLLS {
            // SAFETY: the first word of the buffer's second page, which this unit owns and
            // only the wait above makes the IOMMU write.
            if unsafe { done.read_volatile() } == self.seq {
                return Ok(());
            }
            if self.read(STATUS) & COMMANDS_RUN == 0 {
                return Err("AMD IOMMU command error");
            }
            core::hint::spin_loop();
        }
        Err("invalidation wait timeout")
    }

    /// As [`super::Unit::drop_next_wait`].
    pub fn drop_next_wait(&mut self) {
        self.drop_wait = true;
    }

    /// Reads every logged event and gives the first fault of each requester to `each`, under
    /// the device's own ID when it used its alias: one bad transfer can log hundreds. Returns whether events were lost. A log that filled up counts
    /// as lost, because QEMU 11.1 does not report the overflow.
    pub fn take_faults(&mut self, mut each: impl FnMut(vtd::Fault)) -> bool {
        let Some(log) = self.tables.as_ref().map(|t| t.events.phys()) else {
            return false;
        };
        // Reserved bits must not keep the loop below from its end.
        let tail = self.read(EVENT_TAIL) & (RING - 16);
        let mut lost = (tail + RING - self.head) % RING == RING - 16;
        let mut seen = [None; 8];
        while self.head != tail {
            let e = self.event(log + self.head);
            self.head = (self.head + 16) % RING;
            let e = e.map(|e| {
                let f = e.fault()?;
                let mut held = self.domains.iter().flatten();
                Some(held.find_map(|(_, r, _)| r.claim(f)).unwrap_or(f))
            });
            match e {
                Some(Some(f)) => match seen.iter_mut().find(|s| s.is_none_or(|id| id == f.sid())) {
                    Some(s) if s.is_some() => {}
                    Some(s) => {
                        *s = Some(f.sid());
                        each(f);
                    }
                    None => lost = true,
                },
                // An event of the unit itself: a command it refused or could not finish.
                Some(None) => {
                    self.broken = true;
                    lost = true;
                }
                None => lost = true,
            }
        }
        self.write(EVENT_HEAD, self.head);
        // Lost events, or a log that stopped for another reason.
        if self.read(STATUS) & (OVERFLOW | LOG_RUNS) != LOG_RUNS {
            lost = true;
            self.restart_log();
        }
        lost
    }

    /// The event at `at`, cleared for the next round; `None` when it never arrives.
    fn event(&self, at: u64) -> Option<Event> {
        for _ in 0..POLLS {
            // SAFETY: an aligned word of the owned event log page; the unit writes an entry
            // before it moves the tail past it, and not again before the head passes it.
            let low = unsafe { (at as *const u64).read_volatile() };
            // SAFETY: as above, the entry's second word.
            let high = unsafe { ((at + 8) as *const u64).read_volatile() };
            let e = Event([low, high]);
            if e.code() != 0 {
                self.store(at, 0);
                return Some(e);
            }
            core::hint::spin_loop();
        }
        None
    }

    /// The restart after an overflow (2.5.1 of the specification). The log is turned off before
    /// the wait for its end, because EventLogRun may stay set after an overflow. A log that
    /// does not restart makes the unit unusable: faults would go unseen.
    fn restart_log(&mut self) {
        self.write(CONTROL, ENABLE & !LOG);
        let stopped = self.settle(LOG_RUNS, 0);
        self.head = 0;
        if let Some(t) = &self.tables {
            // An entry logged after the drain must not pass for a new one later.
            for at in (0..RING).step_by(16) {
                self.store(t.events.phys() + at, 0);
            }
            // Clears the head and the tail register.
            self.write(EVENTS, t.events.phys() | LENGTH);
        }
        self.write(STATUS, OVERFLOW);
        self.write(CONTROL, ENABLE);
        let runs = self.settle(LOG_RUNS, LOG_RUNS);
        self.broken |= stopped.and(runs).is_err();
    }
}
