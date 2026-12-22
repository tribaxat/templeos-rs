//! #767 (docs/AD22-Driver-Agent.md "NVMe driver process"): the modern profile's NVMe driver
//! runs as a driver process behind `klib::blkchan`. The kernel starts it from the image
//! `build.rs` built into the kernel, with the `GRANT_DEVICE` right and two channels: handle 0
//! receives requests, handle 1 sends the hello and the answers. The kernel holds the other
//! ends in no handle table.
//!
//! The block layer calls [`io`] inside `klib::dsk` under the disk lock, often on the load
//! stack, with interrupts off at boot and on during a call's disk work (I107). A request is an upcall: it is committed to the request channel and
//! the driver runs on its own kernel stack and address space, switched to from here, until it
//! answers or the request's deadline passes; its `leave` and `end` return here because this
//! saves the scheduler's stack pointer for the time. No driver is started inside an upcall
//! (`load` uses the load stack): a request whose driver crashed, hung or broke the protocol
//! fails with `Throw::BlkDev`, and the scheduler starts a new instance between slices, with a
//! new generation in the link and a fresh grant token. The bounce buffer is the grant's only
//! buffer; the kernel copies to and from it only while the grant it named is still held.
use super::*;
use crate::nvme::grant as dev;
use klib::blkchan::{self as chan, Hello, Link, Req};
use klib::dsk::Throw;
use klib::nvmedrv::BOUNCE;

#[cfg(nvme_driver)]
static IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nvme.elf"));
#[cfg(not(nvme_driver))]
static IMAGE: &[u8] = &[];

/// A request's deadline: above the driver's own longest command, a flush (2 x 10 s).
const TIMEOUT_US: u64 = 30_000_000;
/// The hello's deadline: the controller's ready wait is capped at 30 s.
const HELLO_US: u64 = 40_000_000;
/// Instances started after the first, for the boot.
const RESTARTS: u32 = 8;

#[derive(Clone, Copy)]
struct Inst {
    slot: usize,
    pid: u32,
    /// The kernel's ends: the requests' send end and the answers' receive end.
    req: u32,
    ans: u32,
}

#[derive(Default)]
pub(super) struct Driver {
    link: Link,
    inst: Option<Inst>,
    /// The first instance's hello: a later instance must offer the same disk.
    first: Option<Hello>,
    restarts: u32,
    /// The last restart failed; it is retried between slices and logged once.
    failing: bool,
    /// The profile is ending: no instance is started again.
    stopping: bool,
}

fn now_us() -> u64 {
    crate::timer::us_since(0) as u64
}

/// Whether `slot` holds the live driver instance.
pub(super) fn is_driver(k: &Kernel, slot: usize) -> bool {
    k.blk.inst.is_some_and(|i| {
        i.slot == slot
            && (k.procs.get(slot).and_then(|p| p.as_deref())).is_some_and(|p| p.pid == i.pid)
    })
}

/// Whether the driver instance is on the CPU: its ticks skip the desk, whose disk work would
/// reuse the load stack an upcall runs on, and its calls are only those it needs.
pub(super) fn driver_runs(k: &Kernel) -> bool {
    is_driver(k, k.current)
}

/// Whether call `nr` is refused to the running process: the driver may only end, log, wait,
/// use its channels and memory, and take its grant and DMA buffer. A file call during an
/// upcall would take the disk lock the upcall holds.
pub(super) fn refuses(k: &Kernel, nr: u64) -> bool {
    driver_runs(k)
        && !matches!(
            nr,
            EXIT | DEBUG_WRITE
                | HANDLE_CLOSE
                | YIELD
                | CHANNEL_SEND
                | CHANNEL_RECV
                | HANDLE_WAIT
                | MAP_ANON
                | UNMAP
                | DEVICE_GRANT
                | DMA_ALLOC
        )
}

/// A modern boot of a driver build; the live installer keeps the kernel driver.
pub(super) fn enabled(live: bool) -> bool {
    dev::enabled() && !live
}

/// Starts an instance with `arg` (a fixture's fault, or nothing) in the first free slot after
/// the supervisor's. Its pid counts down from the top of the pid range, so the supervisor and
/// what it spawns keep theirs.
fn spawn(k: &mut Kernel, arg: &str) -> Result<(), &'static str> {
    if k.blk.inst.is_some() {
        return Err("an instance runs");
    }
    if k.grant.poisoned() {
        return Err("the controller is quarantined");
    }
    let slot = (1..MAX_PROCS)
        .find(|&s| k.procs[s].is_none())
        .ok_or("no process slot")?;
    let lost = k.blk.link.open();
    debug_assert!(lost.is_none(), "an instance ended with a request in flight");
    let pid = handle::TAGS - k.blk.link.generation();
    let req = k.chans.create(pid).map_err(|_| "no channel")?;
    let ans = match k.chans.create(pid) {
        Ok(c) => c,
        Err(_) => {
            k.chans.close(req, true);
            k.chans.close(req, false);
            return Err("no channel");
        }
    };
    let close = |k: &mut Kernel| {
        for c in [req, ans] {
            k.chans.close(c, true);
            k.chans.close(c, false);
        }
    };
    let Some(mut table) = Table::new(pid) else {
        close(k);
        return Err("no handle table");
    };
    let start = [
        table.insert(net::chan_end(req, handle::RECV)).unwrap_or(0),
        table.insert(net::chan_end(ans, handle::SEND)).unwrap_or(0),
        0,
        0,
    ];
    let mut img = Img {
        elf: Elf::Mem(IMAGE.to_vec()),
        args: if arg.is_empty() {
            Vec::new()
        } else {
            [arg.as_bytes(), b"\0"].concat()
        },
        argc: u32::from(!arg.is_empty()),
        name: b"nvme".to_vec(),
        module: None,
    };
    // `load` names the process `next_pid`; the driver's pid lies outside that sequence.
    let next = core::mem::replace(&mut k.next_pid, pid);
    let made = load(k, slot, Some(&mut img), 0, start, vm::PROC_FRAMES);
    k.next_pid = next;
    let mut p = match made {
        Ok(p) => p,
        Err(_) => {
            close(k);
            return Err("the driver image does not load");
        }
    };
    p.handles = table;
    p.may_drive = true;
    started(&p, "the NVMe driver", vm::PROC_FRAMES);
    k.procs[slot] = Some(p);
    k.blk.inst = Some(Inst {
        slot,
        pid,
        req,
        ans,
    });
    Ok(())
}

/// Whether the instance still runs; once it ended, frees what it left and closes the link.
pub(super) fn reap(k: &mut Kernel) -> bool {
    let Some(i) = k.blk.inst else { return false };
    let p = k.procs[i.slot].as_deref().filter(|p| p.pid == i.pid);
    if p.is_some_and(|p| p.state != State::Ended) {
        return true;
    }
    if p.is_some() {
        // Ended during an upcall: no scheduler switched back to free it.
        free_space(k, i.slot);
        if k.procs[i.slot].as_deref().is_some_and(|p| p.refs == 0) {
            k.procs[i.slot] = None;
        }
    }
    k.chans.close(i.req, true);
    k.chans.close(i.ans, false);
    if let Some(seq) = k.blk.link.close() {
        log!("nvme driver: request {seq:#x} failed with proc {}", i.pid);
    }
    k.blk.inst = None;
    log!("nvme driver: proc {} ended", i.pid);
    false
}

/// Ends the instance for `why`: its grant's release stops the controller with bus mastering
/// off before its pages are freed.
fn kill(k: &mut Kernel, why: &str) {
    let Some(i) = k.blk.inst else { return };
    if k.procs[i.slot]
        .as_deref()
        .is_some_and(|p| p.pid == i.pid && p.state != State::Ended)
    {
        log!("nvme driver: ending proc {}: {why}", i.pid);
        // As `force_end`: no process of `terminate`'s caller may be spared.
        let ran = core::mem::replace(&mut k.current, usize::MAX);
        terminate(k, i.slot, Cause::Cancel);
        k.current = ran;
    }
    reap(k);
}

/// Runs the instance in `slot` until it leaves the CPU, from wherever the caller is: the
/// boot, the scheduler, or a call's disk work on the load stack, which may run with
/// interrupts on (`files::disk_on`). The caller's process, slice, open call, address space
/// and interrupt flag are restored afterwards.
fn enter(slot: usize) {
    let on = x86_64::instructions::interrupts::are_enabled();
    let k = state();
    let Some(p) = k.procs[slot].as_deref_mut() else {
        return;
    };
    let (Some(space), ktop, ksp) = (&p.space, p.ktop, p.ksp) else {
        return;
    };
    let root = space.root;
    p.state = State::Runnable;
    let (current, sched_sp, slice) = (k.current, k.sched_sp, k.slice);
    let call = finish_call(k); // the caller's call is charged up to here
    let (cr3, _) = x86_64::registers::control::Cr3::read();
    k.current = slot;
    k.slice = SLICE;
    ring3::set_kstack(ktop);
    vm::activate(root);
    // SAFETY: `ksp` is the instance's saved or first stack, on which nothing runs; its
    // `leave` and `end` switch back to the stack saved in `sched_sp`, this one, which stays
    // alive and unused until then. No reference to the state crosses the switch.
    unsafe { ring3::switch(&raw mut k.sched_sp, ksp) };
    vm::activate(cr3.start_address().as_u64());
    let k = state();
    k.current = current;
    k.sched_sp = sched_sp;
    k.slice = slice;
    if let Some(p) = k.procs.get(current).and_then(|p| p.as_deref()) {
        ring3::set_kstack(p.ktop);
    }
    if call {
        k.call = Some(ring3::TICKS.load(core::sync::atomic::Ordering::Relaxed));
    }
    // `ring3::switch` turned them off; a call's disk work keeps taking PS/2 input (I107).
    if on {
        x86_64::instructions::interrupts::enable();
    }
}

/// Runs the instance until the answers channel holds a message, it ended, or `deadline`
/// passed; returns whether a message is there.
fn serve_until(deadline: u64) -> bool {
    loop {
        let k = state();
        if !reap(k) {
            return false;
        }
        let Some(i) = k.blk.inst else { return false };
        if matches!(k.chans.peek(i.ans), Ok(Some(_))) {
            return true;
        }
        if now_us() >= deadline {
            return false;
        }
        if runnable(k, i.slot) {
            enter(i.slot);
        } else {
            core::hint::spin_loop(); // a timed wait of the driver's
        }
    }
}

/// The instance's next message, after which a protocol error has ended it.
fn take(k: &mut Kernel) -> Option<Vec<u8>> {
    let i = k.blk.inst?;
    Some(k.chans.pop(i.ans))
}

/// Waits for the instance's hello and checks it: a disk the block layer can use, a bounce
/// buffer within the grant's buffer, and after a restart the same disk as before.
fn greet(k: &mut Kernel) -> Result<Hello, &'static str> {
    if let Some(h) = k.blk.link.hello() {
        return Ok(h);
    }
    if !serve_until(now_us().saturating_add(HELLO_US)) {
        let k = state();
        kill(k, "no hello");
        return Err("no hello");
    }
    let k = state();
    let m = take(k).unwrap_or_default();
    let h = match k.blk.link.greet(&m) {
        Ok(h) => h,
        Err(_) => {
            kill(k, "malformed hello");
            return Err("malformed hello");
        }
    };
    let fits = bounce(k)
        .is_ok_and(|(_, len)| u64::from(h.max_blocks) * u64::from(h.blk_size) <= len as u64);
    if !fits || k.blk.first.is_some_and(|f| f != h) {
        kill(k, "hello out of bounds or of another disk");
        return Err("hello refused");
    }
    k.blk.first = Some(h);
    log!(
        "nvme driver: proc {} serves blocks={} sdk={} blk={} max={} generation {}",
        k.blk.inst.map_or(0, |i| i.pid),
        h.blocks,
        h.sdk_blocks,
        h.blk_size,
        h.max_blocks,
        k.blk.link.generation()
    );
    Ok(h)
}

/// The bounce buffer of the instance's grant: its identity address and length. Only while the
/// instance holds the grant and its one buffer of `grant::PAGES` pages.
fn bounce(k: &Kernel) -> Result<(u64, usize), &'static str> {
    let i = k.blk.inst.ok_or("no driver")?;
    let (token, h) = k.grant.current().ok_or("no grant")?;
    if (h.slot, h.pid) != (i.slot, i.pid) {
        return Err("grant held by another");
    }
    let b = k.grant.first(token).ok_or("no buffer")?;
    if b.pages != klib::grant::PAGES {
        return Err("buffer of another size");
    }
    let at = BOUNCE as u64 * PAGE;
    let len = usize::try_from(b.pages * PAGE - at).map_err(|_| "buffer size")?;
    Ok((b.iova + at, len))
}

/// One request of at most the hello's `max_blocks`: `bytes` bytes of `data` go to the bounce
/// buffer before a write and come back from it after a read. Any failure is `Throw::BlkDev`.
///
/// # Safety
/// `klib::dsk`'s caller contract: the disk lock held, `data` valid for `bytes` bytes; no
/// reference to the kernel state is used across this call. Interrupts may be on: a tick taken
/// in ring 0 is only acknowledged, and one taken by the driver skips the desk.
pub(super) unsafe fn io(req: Req, data: *mut u8, bytes: usize) -> Result<(), Throw> {
    let k = state();
    // The driver itself never gets here: its calls are few (`refuses`) and its ticks skip the
    // desk. `k.current` may still name it on the scheduler's idle path, which may save.
    if !reap(k) {
        return Err(Throw::BlkDev);
    }
    greet(k).map_err(|_| Throw::BlkDev)?;
    let k = state();
    // After a hello the grant holds the buffer; without it (the driver went offline and
    // released it) the instance cannot serve and is replaced.
    let Ok((buf, len)) = bounce(k) else {
        kill(k, "no bounce buffer");
        return Err(Throw::BlkDev);
    };
    if bytes > len {
        return Err(Throw::BlkDev);
    }
    if matches!(req, Req::Write { .. }) {
        // SAFETY: `buf` is the held grant's buffer in the identity-mapped DMA reservation,
        // `len` bytes from it, and `data` holds `bytes` as the caller says.
        unsafe { core::ptr::copy_nonoverlapping(data, buf as *mut u8, bytes) };
    }
    let Some(i) = k.blk.inst else {
        return Err(Throw::BlkDev);
    };
    let sent = k
        .blk
        .link
        .submit(req, now_us(), TIMEOUT_US)
        .map_err(|_| ())
        .and_then(|m| match k.chans.reserve(i.req, chan::MSG) {
            Ok(true) => {
                k.chans.commit(i.req, chan::MSG, m.to_vec());
                Ok(())
            }
            _ => Err(()),
        });
    if sent.is_err() {
        kill(k, "request not delivered");
        return Err(Throw::BlkDev);
    }
    let deadline = now_us().saturating_add(TIMEOUT_US);
    loop {
        if !serve_until(deadline) {
            let k = state();
            if k.blk.inst.is_some() {
                k.blk.link.expired(u64::MAX);
                kill(k, "request timed out");
            }
            return Err(Throw::BlkDev);
        }
        let k = state();
        let m = take(k).unwrap_or_default();
        match k.blk.link.take(&m) {
            Ok(Some(0)) => {
                // QEMU completes a command whose DMA its domain refused with success, as the
                // kernel driver's `Storage::release` knows: a fault of the controller since the
                // request fails it, and the scheduler's poll ends the holder here and now.
                while poll(state()) {}
                if !reap(state()) {
                    log!("nvme driver: request failed: the controller faulted");
                    return Err(Throw::BlkDev);
                }
                break;
            }
            Ok(Some(s)) => {
                log!("nvme driver: request failed with status {s}");
                if s == chan::E_OFFLINE {
                    // Its controller stopped: only a new instance can serve again.
                    kill(k, "controller offline");
                }
                return Err(Throw::BlkDev);
            }
            Ok(None) => {} // an earlier instance's: stale
            Err(_) => {
                kill(k, "malformed answer");
                return Err(Throw::BlkDev);
            }
        }
    }
    if matches!(req, Req::Read { .. }) {
        // The driver may have released its grant meanwhile: its pages would be freed.
        if bounce(state()) != Ok((buf, len)) {
            kill(state(), "grant released during a read");
            return Err(Throw::BlkDev);
        }
        // SAFETY: as for the write, the other way; the grant still holds the buffer.
        unsafe { core::ptr::copy_nonoverlapping(buf as *const u8, data, bytes) };
    }
    Ok(())
}

/// The boot: admits the controller for grants, starts the first instance and waits for its
/// hello. `None` when there is no controller; a driver that never serves stops the boot.
pub(super) fn start(k: &mut Kernel, live: bool) -> Option<Hello> {
    if !enabled(live) || !crate::nvme::admit_driver() {
        return None;
    }
    k.blk.restarts = RESTARTS;
    let started = spawn(k, "").and_then(|()| greet(state()));
    match started {
        Ok(h) => Some(h),
        Err(e) => refuse(
            "profile.modern",
            &format!("the NVMe driver process did not start: {e}"),
        ),
    }
}

/// Between slices: an ended instance is replaced, while restarts are left.
pub(super) fn step(k: &mut Kernel) {
    if k.blk.first.is_none() || k.blk.stopping || reap(k) {
        return;
    }
    if k.blk.restarts == 0 {
        if core::mem::take(&mut k.blk.first).is_some() {
            log!("nvme driver: not restarted; the disk stays offline");
        }
        return;
    }
    // Only a loaded instance uses a restart: no free slot or frames now is retried later.
    match spawn(k, "") {
        Ok(()) => {
            k.blk.restarts -= 1;
            k.blk.failing = false;
            log!(
                "nvme driver: restarted as proc {}",
                k.blk.inst.map_or(0, |i| i.pid)
            );
        }
        Err(e) if k.grant.poisoned() => {
            k.blk.restarts = 0;
            log!("nvme driver: restart failed: {e}");
        }
        Err(e) => {
            if !core::mem::replace(&mut k.blk.failing, true) {
                log!("nvme driver: restart failed: {e}; retried between slices");
            }
        }
    }
}

/// The scheduler found nothing to run: when the driver is all that is left, it is told to end
/// (its request channel closes) and the scheduler goes on. False when there is no driver.
pub(super) fn stop(k: &mut Kernel) -> bool {
    if !reap(k) {
        return false;
    }
    let Some(i) = k.blk.inst else { return false };
    let others = k
        .procs
        .iter()
        .enumerate()
        .any(|(s, p)| s != i.slot && p.as_deref().is_some_and(|p| p.state != State::Ended));
    if others {
        return false;
    }
    if core::mem::replace(&mut k.blk.stopping, true) {
        kill(k, "it did not end"); // already told once and still blocked
    } else {
        log!("nvme driver: proc {} told to end", i.pid);
        k.chans.close(i.req, true);
    }
    true
}

/// The durability fixtures of #767 (`KERNEL_NVME_FAULT` `crash-data` or `crash-home`): the
/// instance that serves the processes crashes with a write's doorbell rung, on its first write
/// or on the first of a journal commit's home writes. Its restart is the scheduler's.
pub(super) fn arm(fault: &str) {
    kill(state(), "fixture");
    let r = spawn(
        state(),
        if fault == "crash-data" {
            "crash"
        } else {
            fault
        },
    );
    log!("nvme driver: fixture {fault}: armed instance {r:?}");
}

/// The development fixtures of #767 (`KERNEL_NVME_FAULT` `crash`, `hang` or `forge`): with
/// the drives mounted, a new instance armed with the fault fails one request, then a third
/// instance reads block 0 as the first did.
pub(super) fn fixture(fault: &str) {
    let mut before = [0u8; 512];
    let mut after = [0u8; 512];
    let read = |b: &mut [u8; 512]| {
        let req = Req::Read {
            nsid: 1,
            lba: 0,
            blocks: 1,
        };
        // SAFETY: the boot before any process: interrupts are off and nothing else does I/O.
        unsafe { io(req, b.as_mut_ptr(), 512) }
    };
    let first = read(&mut before);
    log!("nvme driver: fixture {fault}: first read {first:?}");
    kill(state(), "fixture");
    let armed = spawn(state(), fault);
    log!("nvme driver: fixture {fault}: armed instance {armed:?}");
    let r = if fault == "forge" {
        read(&mut after)
    } else {
        let req = Req::Write {
            nsid: 1,
            lba: 0,
            blocks: 1,
        };
        // SAFETY: as for the reads; the write puts back what the first read found.
        unsafe { io(req, before.as_mut_ptr(), 512) }
    };
    log!("nvme driver: fixture {fault}: request {r:?}");
    // A fault left over ends the holder as between slices.
    while poll(state()) {}
    let k = state();
    if reap(k) {
        kill(k, "fixture over");
    }
    let again = spawn(state(), "");
    after.fill(0);
    let last = read(&mut after);
    log!(
        "nvme driver: fixture {fault}: restarted {again:?} read {last:?} same {}",
        first.is_ok() && last.is_ok() && before == after
    );
}
