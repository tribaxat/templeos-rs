//! The NVMe controller logic (docs/P7-DMA-Integration.md, #767): the reset to a stopped
//! controller, the admin queue, Identify, one I/O queue pair and one polled command at a
//! time through the bounce buffer. The compatibility profile's kernel driver and the modern
//! profile's driver process both run it; each gives it the controller's registers, its DMA
//! region and a clock through [`Regs`] and [`Hw`].
//!
//! Every value read from the controller is checked by `crate::nvme`, and every DMA address
//! given to the controller lies in the region: page [`ASQ`] to [`PRP`] are the queues, the
//! Identify page and the PRP list, the bounce buffer starts at page [`BOUNCE`]. A failure
//! other than an error status takes the controller offline: bus mastering goes off and the
//! caller keeps every page it could reach.
use crate::blkchan::{self as chan, Hello, Req};
use crate::nvme::{self as n, Cap, Cqe, Ctrl, Ns, Queue, Sqe};

/// Region pages: admin SQ and CQ, Identify, I/O SQ and CQ, PRP list, then the bounce buffer.
pub const ASQ: usize = 0;
pub const ACQ: usize = 1;
pub const IDENT: usize = 2;
pub const IOSQ: usize = 3;
pub const IOCQ: usize = 4;
pub const PRP: usize = 5;
pub const BOUNCE: usize = 6;
/// Namespace 1 holds the data disk; namespace 2, when present, the read-only AD17 SDK volume.
pub const DATA_NSID: u32 = 1;
pub const SDK_NSID: u32 = 2;

/// The error of a completion with a non-success status: the queues stay consistent.
pub const STATUS: &str = "command failed";
/// The error of a wait that reached its deadline.
pub const TIMED_OUT: &str = "command timed out";
pub const OFFLINE: &str = "offline";
/// A command during which the controller made a DMA access its domain refused
/// (`iommu_probe::FAULTED`): the command fails, the controller stays online.
pub const FAULTED: &str = "DMA fault";

/// Consecutive identical clock readings that mean a stopped clock. The kernel's HPET runs at
/// 10 MHz or more (HPET 1.0a, 2.3.9.1) and every poll reads a register, so a million polls
/// within one microsecond cannot happen on a running clock; this never shortens a deadline.
const FROZEN: u32 = 1_000_000;

/// A development fault for one I/O command (`KERNEL_NVME_FAULT`, docs/P7-DMA-Integration.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Never rings the doorbell.
    Timeout,
    /// As `Timeout`, and the wait reads a stopped clock.
    Frozen,
    /// Rings the doorbell only in the second wait, so the command completes late (I99).
    Slow,
    /// Alters the completion's command identifier.
    Cid,
    /// Names a namespace that does not exist, so the controller answers with an error status.
    Status,
    /// Takes the controller offline before the command.
    Offline,
    /// A read whose first PRP names the Identify page, which no read maps.
    Forge,
}

impl Fault {
    pub const ALL: [Fault; 7] = [
        Fault::Timeout,
        Fault::Frozen,
        Fault::Slow,
        Fault::Cid,
        Fault::Status,
        Fault::Offline,
        Fault::Forge,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Fault::Timeout => "timeout",
            Fault::Frozen => "frozen",
            Fault::Slow => "slow",
            Fault::Cid => "cid",
            Fault::Status => "status",
            Fault::Offline => "offline",
            Fault::Forge => "forge",
        }
    }

    pub fn parse(s: &str) -> Option<Fault> {
        Fault::ALL.into_iter().find(|f| f.name() == s)
    }
}

/// The controller's registers, a clock and a log.
pub trait Regs {
    /// A 32-bit register of BAR0 at `off`: below 0x1000, or a doorbell that
    /// `Cap::doorbell` checked against the BAR's length.
    fn r32(&mut self, off: usize) -> u32;
    fn w32(&mut self, off: usize, v: u32);
    /// A monotonic clock in microseconds.
    fn now_us(&mut self) -> u64;
    fn log(&mut self, line: core::fmt::Arguments);
}

/// [`Regs`] with the controller's DMA region and its bus mastering.
pub trait Hw: Regs {
    /// The device address of the region's first page; the pages are contiguous.
    fn base(&self) -> u64;
    /// The region's length in pages, at least `BOUNCE + 1`.
    fn pages(&self) -> usize;
    /// The 32-bit word at byte `at` of the region (volatile). Offsets lie in the region.
    fn mem32(&mut self, at: usize) -> u32;
    fn set_mem32(&mut self, at: usize, v: u32);
    /// Copies the region's bytes from `at` into `out`.
    fn mem(&mut self, at: usize, out: &mut [u8]);
    /// Turns bus mastering on, after the admin queue registers hold region pages.
    fn enable_master(&mut self) -> Result<(), &'static str>;
    /// Turns bus mastering off and reads it back, or disables the function.
    fn disable_master(&mut self);
    /// Makes `pages`, besides the queues, reachable for one command (IOMMU leaves).
    fn map(&mut self, _pages: &[u64]) -> Result<(), &'static str> {
        Ok(())
    }
    /// Makes `pages` unreachable again after the command completed or bus mastering went
    /// off; [`FAULTED`] when the controller faulted meanwhile.
    fn release(&mut self, _pages: &[u64]) -> Result<(), &'static str> {
        Ok(())
    }
    /// [`Fault::Forge`]: the page the forged read names, which no leaf may map: the Identify
    /// page, unmapped after Identify in a confined build. A driver process whose region stays
    /// mapped names the grant's sentinel instead.
    fn forge_target(&self) -> u64 {
        self.base() + (IDENT * n::PAGE) as u64
    }
    /// [`Fault::Forge`]: marks `page` so a later check shows whether the controller wrote it.
    fn forge(&mut self, _page: u64) {}
    /// [`Fault::Forge`]: checks and logs the page [`Hw::forge`] marked.
    fn forged(&mut self, _page: u64) {}
}

/// The register values the reset reached, before any DMA memory is given to the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stopped {
    cap: Cap,
    entries: u16,
    aqa: u32,
}

/// Polls `ready` until it is true, for up to `us` of the clock. A clock that stops (or reads
/// stopped with `freeze`) fails the wait instead of making it last forever.
fn wait<R: Regs + ?Sized>(
    r: &mut R,
    freeze: bool,
    us: u64,
    mut ready: impl FnMut(&mut R) -> bool,
) -> Result<(), &'static str> {
    let end = r.now_us().saturating_add(us);
    let (mut last, mut same) = (r.now_us(), 0);
    loop {
        if ready(r) {
            return Ok(());
        }
        let now = if freeze { last } else { r.now_us() };
        if now >= end {
            return Err(TIMED_OUT);
        }
        if now != last {
            (last, same) = (now, 0);
        } else if same == FROZEN {
            r.log(format_args!("nvme: the HPET is frozen"));
            return Err("the HPET is frozen");
        } else {
            same += 1;
        }
        core::hint::spin_loop();
    }
}

/// Waits up to `ms` for `CSTS.RDY` to read `rdy`. A fatal status, a vanished function, a
/// frozen clock or the deadline fails.
fn wait_rdy<R: Regs + ?Sized>(r: &mut R, rdy: bool, ms: u32) -> Result<(), &'static str> {
    let mut seen = Ok(false);
    let ok = wait(r, false, u64::from(ms) * 1000, |r| {
        seen = n::ready(r.r32(n::REG_CSTS));
        seen != Ok(!rdy)
    })
    .is_ok();
    match seen {
        Ok(v) if ok && v == rdy => Ok(()),
        Err(n::Error::Fault) => Err("CSTS.CFS"),
        Err(_) => Err("register reads all ones"),
        _ => Err("CSTS.RDY wait timed out"),
    }
}

fn r64<R: Regs + ?Sized>(r: &mut R, off: usize) -> u64 {
    u64::from(r.r32(off)) | u64::from(r.r32(off + 4)) << 32
}

/// The low and high dword of a 64-bit value.
#[allow(
    clippy::cast_possible_truncation,
    reason = "the two halves of a 64-bit value"
)]
fn halves(v: u64) -> (u32, u32) {
    (v as u32, (v >> 32) as u32)
}

fn w64<R: Regs + ?Sized>(r: &mut R, off: usize, v: u64) {
    let (lo, hi) = halves(v);
    r.w32(off, lo);
    r.w32(off + 4, hi);
}

/// Brings the controller of a BAR0 of `bar_len` bytes to `EN=0, RDY=0` and checks what the
/// driver needs, touching no DMA memory. Bus mastering must be off.
pub fn stop(r: &mut impl Regs, bar_len: usize) -> Result<Stopped, &'static str> {
    let cap = match Cap::decode(r64(r, n::REG_CAP)) {
        Ok(c) if c.doorbell(1, true, bar_len).is_ok() => c,
        Ok(_) => return Err("BAR0 too small for the I/O doorbells"),
        Err(_) => return Err("CAP refused"),
    };
    if n::version(r.r32(n::REG_VS)).is_err() {
        return Err("VS refused");
    }
    let (cc, csts) = (r.r32(n::REG_CC), r.r32(n::REG_CSTS));
    let raw = r64(r, n::REG_CAP);
    r.log(format_args!("nvme: cap={raw:#x} cc={cc:#x} csts={csts:#x}"));
    if csts == u32::MAX || (csts >> 2) & 3 != 0 {
        return Err("shutdown state or all ones");
    }
    // Clearing EN while EN=1 and RDY=0 is undefined (NVMe 2.0a Figure 46), so an enable in
    // progress is waited out first.
    let ms = cap.ready_ms();
    if cc & 1 != 0 {
        wait_rdy(r, true, ms)?;
        r.w32(n::REG_CC, cc & !1);
    }
    wait_rdy(r, false, ms)?;
    let entries = cap.entries(n::MAX_ENTRIES).map_err(|_| "MQES refused")?;
    let aqa = n::aqa(entries, entries).map_err(|_| "AQA refused")?;
    Ok(Stopped { cap, entries, aqa })
}

/// One started controller: its queues and what Identify reported.
pub struct Ctl {
    cap: Cap,
    admin: Queue,
    io: Queue,
    pub ctrl: Ctrl,
    pub ns: Ns,
    /// Namespace [`SDK_NSID`], when present.
    pub sdk: Option<Ns>,
    pub offline: bool,
    /// The development fault, taken by the first I/O command after `armed` is set.
    pub inject: Option<Fault>,
    pub armed: bool,
    freeze: bool,
}

impl Ctl {
    /// Enables the stopped controller with its admin queue in `hw`'s region, identifies it
    /// and namespace 1 (and [`SDK_NSID`] when present) and creates the I/O queue pair. The
    /// queue pages must already be reachable for the controller. On failure after bus
    /// mastering went on, the region's pages must be kept, never reused: `EN=1` with `RDY=0`
    /// has no legal stop.
    pub fn start(hw: &mut impl Hw, s: Stopped) -> Result<Self, &'static str> {
        if hw.pages() <= BOUNCE {
            return Err("no DMA memory");
        }
        let base = hw.base();
        let page = |i: usize| base + (i * n::PAGE) as u64;
        hw.w32(n::REG_AQA, s.aqa);
        w64(hw, n::REG_ASQ, page(ASQ));
        w64(hw, n::REG_ACQ, page(ACQ));
        hw.enable_master()?;
        hw.w32(n::REG_CC, n::CC_ENABLE);
        wait_rdy(hw, true, s.cap.ready_ms())?;
        let (Ok(admin), Ok(io)) = (Queue::new(0, s.entries), Queue::new(1, s.entries)) else {
            return Err("queue size refused");
        };
        let mut d = Ctl {
            cap: s.cap,
            admin,
            io,
            ctrl: Ctrl {
                serial: Default::default(),
                model: Default::default(),
                firmware: Default::default(),
                max_transfer: n::PAGE,
                namespaces: 0,
                volatile_cache: false,
            },
            ns: Ns {
                blocks: 0,
                blk_size: 512,
            },
            sdk: None,
            offline: false,
            inject: None,
            armed: false,
            freeze: false,
        };
        let ident = page(IDENT);
        let mut buf = alloc::vec![0u8; n::PAGE];
        d.cmd(hw, true, false, &[ident], |cid| {
            Sqe::identify(cid, 0, n::CNS_CONTROLLER, ident)
        })?;
        hw.mem(IDENT * n::PAGE, &mut buf);
        d.ctrl = n::identify_ctrl(&buf).map_err(|_| "Identify Controller refused")?;
        if d.ctrl.namespaces >= SDK_NSID {
            // An inactive namespace reads as zeros, which `identify_ns` refuses.
            match d.cmd(hw, true, false, &[ident], |cid| {
                Sqe::identify(cid, SDK_NSID, n::CNS_NAMESPACE, ident)
            }) {
                Ok(_) => {
                    hw.mem(IDENT * n::PAGE, &mut buf);
                    d.sdk = n::identify_ns(&buf).ok();
                }
                Err(STATUS) => {}
                Err(e) => return Err(e),
            }
        }
        d.cmd(hw, true, false, &[ident], |cid| {
            Sqe::identify(cid, DATA_NSID, n::CNS_NAMESPACE, ident)
        })?;
        hw.mem(IDENT * n::PAGE, &mut buf);
        d.ns = n::identify_ns(&buf).map_err(|_| "Identify Namespace refused")?;
        let (cq, sq) = (page(IOCQ), page(IOSQ));
        let e = s.entries;
        d.cmd(hw, true, false, &[], |cid| Sqe::create_cq(cid, 1, e, cq))?;
        d.cmd(hw, true, false, &[], |cid| Sqe::create_sq(cid, 1, e, 1, sq))?;
        Ok(d)
    }

    /// The namespace `nsid` names: 1, or [`SDK_NSID`] when present; the bool says read-only.
    pub fn namespace(&self, nsid: u32) -> Option<(Ns, bool)> {
        match nsid {
            DATA_NSID => Some((self.ns, false)),
            SDK_NSID => self.sdk.map(|s| (s, true)),
            _ => None,
        }
    }

    /// Blocks of namespace `ns` one [`Ctl::transfer`] moves at most: the controller's limit
    /// and the bounce buffer's. 0 when the bounce buffer holds no block.
    pub fn max_blocks(&self, hw: &impl Hw, ns: &Ns) -> u32 {
        let capacity = hw.pages().saturating_sub(BOUNCE) * n::PAGE / ns.blk_size.max(1);
        if capacity == 0 {
            return 0;
        }
        ns.max_blocks(&self.ctrl)
            .min(u32::try_from(capacity).unwrap_or(u32::MAX))
    }

    /// One Read or Write of `blocks` blocks from `lba` of namespace `nsid` between the disk
    /// and the bounce buffer. Refuses a write to the SDK namespace, blocks outside the
    /// namespace and more than [`Ctl::max_blocks`].
    pub fn transfer(
        &mut self,
        hw: &mut impl Hw,
        nsid: u32,
        write: bool,
        lba: u64,
        blocks: u32,
    ) -> Result<(), &'static str> {
        if self.offline {
            return Err(OFFLINE);
        }
        let (ns, read_only) = self.namespace(nsid).ok_or("no such namespace")?;
        if write && read_only {
            return Err("namespace is read-only");
        }
        let end = lba.checked_add(u64::from(blocks));
        if blocks == 0 || blocks > self.max_blocks(hw, &ns) || end.is_none_or(|e| e > ns.blocks) {
            return Err("request out of range");
        }
        let base = hw.base();
        let (bounce, list) = (
            base + (BOUNCE * n::PAGE) as u64,
            base + (PRP * n::PAGE) as u64,
        );
        let bytes = blocks as usize * ns.blk_size;
        let p = n::prp(bounce, bytes, list).map_err(|_| "PRP refused")?;
        for (i, e) in p.list.iter().enumerate() {
            let (at, (lo, hi)) = (PRP * n::PAGE + i * 8, halves(*e));
            hw.set_mem32(at, lo);
            hw.set_mem32(at + 4, hi);
        }
        self.cmd(hw, false, !write, &p.pages(), |cid| {
            Sqe::rw(write, cid, nsid, lba, blocks, &p)
        })
        .map(|_| ())
    }

    /// Flushes namespace 1's volatile write cache, when the controller has one.
    pub fn flush(&mut self, hw: &mut impl Hw) -> Result<(), &'static str> {
        if !self.ctrl.volatile_cache {
            return Ok(());
        }
        self.cmd(hw, false, false, &[], |cid| Ok(Sqe::flush(cid, DATA_NSID)))
            .map(|_| ())
    }

    /// The driver process's first message on the block channel (#767). An SDK namespace with
    /// another block size than namespace 1's is not offered.
    pub fn hello(&self, hw: &impl Hw) -> Hello {
        let sdk = self.sdk.filter(|s| s.blk_size == self.ns.blk_size);
        let max = sdk.map_or(u32::MAX, |s| self.max_blocks(hw, &s));
        Hello {
            blocks: self.ns.blocks,
            sdk_blocks: sdk.map_or(0, |s| s.blocks),
            blk_size: u32::try_from(self.ns.blk_size).unwrap_or(0),
            max_blocks: self.max_blocks(hw, &self.ns).min(max),
        }
    }

    /// Serves one block channel request with the data in the bounce buffer, and returns its
    /// answer; `None` for a malformed request. A flush of the SDK namespace has nothing to do.
    pub fn serve(&mut self, hw: &mut impl Hw, m: &[u8]) -> Option<[u8; chan::MSG]> {
        let (seq, req) = Req::decode(m).ok()?;
        let r = match req {
            Req::Read { nsid, lba, blocks } => {
                self.transfer(hw, u32::from(nsid), false, lba, blocks)
            }
            Req::Write { nsid, lba, blocks } => {
                self.transfer(hw, u32::from(nsid), true, lba, blocks)
            }
            Req::Flush { nsid } if u32::from(nsid) == DATA_NSID => self.flush(hw),
            Req::Flush { .. } => Ok(()),
        };
        let status = match r {
            Ok(()) => 0,
            Err(_) if self.offline => chan::E_OFFLINE,
            Err(_) => chan::E_IO,
        };
        Some(chan::answer(seq, status))
    }

    pub fn go_offline(&mut self, hw: &mut impl Hw) {
        if !self.offline {
            self.offline = true;
            self.freeze = false;
            hw.disable_master();
            hw.log(format_args!("nvme: offline; its pages stay quarantined"));
        }
    }

    /// The fault for this command, once. `forge` waits for a read, so no forged write
    /// reaches the disk.
    fn take_fault(&mut self, admin: bool, read: bool) -> Option<Fault> {
        let f = self.inject?;
        (!admin && (read || f != Fault::Forge) && core::mem::take(&mut self.armed)).then_some(f)
    }

    /// Runs one command to completion. A timeout or a protocol failure takes the controller
    /// offline; an error status leaves it consistent and only fails the command. `pages`,
    /// every page the command names besides the queues, are mapped before the doorbell and
    /// released after the completion, or after bus mastering went off; a fault of the
    /// controller in between fails the command.
    fn cmd<H: Hw>(
        &mut self,
        hw: &mut H,
        admin: bool,
        read: bool,
        pages: &[u64],
        sqe: impl FnOnce(u16) -> Result<Sqe, n::Error>,
    ) -> Result<Cqe, &'static str> {
        if self.offline {
            return Err(OFFLINE);
        }
        let fault = self.take_fault(admin, read);
        if let Some(f) = fault {
            hw.log(format_args!("nvme: injecting fault {}", f.name()));
        }
        if fault == Some(Fault::Offline) {
            self.go_offline(hw);
            return Err(OFFLINE);
        }
        if let Err(e) = hw.map(pages) {
            hw.log(format_args!("nvme: IOMMU map: {e}"));
            self.go_offline(hw);
            return Err(e);
        }
        let forged = (fault == Some(Fault::Forge)).then(|| hw.forge_target());
        if let Some(p) = forged {
            hw.forge(p);
        }
        let r = self.cmd_once(hw, admin, sqe, fault, forged);
        if r.is_err_and(|e| e != STATUS) {
            self.go_offline(hw); // bus mastering off before the leaves go
        }
        let r = match hw.release(pages) {
            Ok(()) => r,
            Err(FAULTED) => r.and(Err(FAULTED)),
            Err(e) => {
                hw.log(format_args!("nvme: IOMMU release: {e}"));
                self.go_offline(hw);
                Err(e)
            }
        };
        if let Some(p) = forged {
            hw.forged(p);
        }
        r
    }

    fn cmd_once<H: Hw>(
        &mut self,
        hw: &mut H,
        admin: bool,
        sqe: impl FnOnce(u16) -> Result<Sqe, n::Error>,
        fault: Option<Fault>,
        forged: Option<u64>,
    ) -> Result<Cqe, &'static str> {
        let (q, sqp, cqp, qid) = if admin {
            (&mut self.admin, ASQ, ACQ, 0)
        } else {
            (&mut self.io, IOSQ, IOCQ, 1)
        };
        let s = q.submit().map_err(|_| "queue full")?;
        let mut sqe = sqe(s.cid).map_err(|_| "command refused")?;
        if fault == Some(Fault::Status) {
            sqe.0[1] = 0xFFFF; // a namespace ID the controller does not have
        }
        if let Some(p) = forged {
            // PRP1, dwords 6 and 7: after the pages the command named were mapped.
            (sqe.0[6], sqe.0[7]) = halves(p);
        }
        // Slots are below the queue size: at most 64 entries of 64 and 16 bytes, in a page.
        let at = sqp * n::PAGE + usize::from(s.slot) * 64;
        for (i, w) in sqe.0.iter().enumerate() {
            hw.set_mem32(at + i * 4, *w);
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
        let cap = self.cap;
        let db = |cq: bool| cap.doorbell(qid, cq, usize::MAX).unwrap_or(0x1000);
        if !matches!(fault, Some(Fault::Timeout | Fault::Frozen | Fault::Slow)) {
            hw.w32(db(false), u32::from(s.tail));
        }
        self.freeze = fault == Some(Fault::Frozen);
        let mut got: Result<Option<(Cqe, u16)>, &'static str> = Ok(None);
        let slot = cqp * n::PAGE + usize::from(q.cq_slot()) * 16;
        let ms = n::wait_ms(&sqe, admin);
        let mut poll = |hw: &mut H| {
            // Dword 3 first, for the phase tag, then the rest after an acquire fence.
            let dw3 = hw.mem32(slot + 12);
            core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
            let w = [hw.mem32(slot), hw.mem32(slot + 4), hw.mem32(slot + 8), dw3];
            let mut b = [0u8; 16];
            for (c, w) in b.as_chunks_mut::<4>().0.iter_mut().zip(w) {
                c.copy_from_slice(&w.to_le_bytes());
            }
            let mut c = Cqe::decode(&b);
            if let (Ok(c), Some(Fault::Cid)) = (&mut c, fault) {
                c.cid = c.cid.wrapping_add(1);
            }
            got = match c {
                Ok(c) => match q.complete(&c) {
                    Ok(None) => Ok(None),
                    Ok(Some(head)) => Ok(Some((c, head))),
                    Err(_) => Err("completion refused"),
                },
                Err(_) => Err("completion refused"),
            };
            got != Ok(None)
        };
        // A wait that reaches its deadline gets one more (I99). The command stays the same
        // submission, so a late completion is still its own, matched by `Queue::complete`;
        // the doorbell is written again with the same tail, which adds no command.
        let us = u64::from(ms) * 1000;
        let mut waited = wait(hw, self.freeze, us, &mut poll);
        for _ in 1..n::WAITS {
            if waited != Err(TIMED_OUT) {
                break;
            }
            hw.log(format_args!(
                "nvme: {} opcode {:#x} cid {}: no completion in {ms} ms; waiting once more",
                if admin { "admin" } else { "I/O" },
                sqe.0[0].to_le_bytes()[0],
                s.cid
            ));
            if fault != Some(Fault::Timeout) {
                hw.w32(db(false), u32::from(s.tail));
            }
            waited = wait(hw, self.freeze, us, &mut poll);
        }
        self.freeze = false;
        let (c, head) = match got? {
            Some(done) => done,
            None => return Err(waited.err().unwrap_or(TIMED_OUT)),
        };
        hw.w32(db(true), u32::from(head));
        if c.cid != s.cid {
            return Err("completion for another command");
        }
        if !c.status.ok() {
            hw.log(format_args!(
                "nvme: status sct={} sc={:#x} dnr={}",
                c.status.sct, c.status.sc, c.status.dnr
            ));
            return Err(STATUS);
        }
        Ok(c)
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "the simulator's offsets, queue indices and dwords fit their fields"
)]
pub(crate) mod sim;
#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "test seeds and block counts fit their types"
)]
mod tests;
