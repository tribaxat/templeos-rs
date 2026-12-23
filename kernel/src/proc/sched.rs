//! Process creation, loading, the scheduler, ending processes and ring 3 faults.
use super::*;

/// A new process `pid` from `img` (named `label` in the log) in slot `slot`, runnable, with
/// `handles` in its start block and at most `bound` frames.
pub(super) fn new_proc(
    pid: u32,
    slot: usize,
    img: &mut Img,
    label: &str,
    handles: [u64; 4],
    bound: u64,
) -> Result<Box<Proc>, i64> {
    let table = Table::new(pid).ok_or(E_LIMIT)?;
    let Img {
        elf: img,
        args,
        argc,
        name,
        module: _, // `spawn` hands it over
    } = img;
    // Every rule is checked before anything is made for the process (S11).
    let info = elf::check_app(&mut *img).map_err(|e| {
        log!("proc load refused: {label}: {e}");
        E_INVAL
    })?;
    let block = StartBlock::new(pid, handles)
        .with_args(args, *argc)
        .ok_or(E_INVAL)?;
    let segs: Vec<_> = elf::segments(&mut *img).map_err(|_| E_INVAL)?.collect();
    // The image is laid out straight into the process's frames, never whole in the kernel heap
    // (X1): only the frame of each page, 0 for a gap, up to 32 KiB for 16 MiB.
    let mut pages: Vec<u64> = Vec::new();
    pages
        .try_reserve_exact(info.size.div_ceil(PAGE as usize))
        .map_err(|_| E_LIMIT)?;
    let mut space = Space::new(bound)?;
    let mut fill = |space: &mut Space| -> Result<(), i64> {
        for i in 0..info.size.div_ceil(PAGE as usize) as u64 {
            let (lo, hi) = (i * PAGE, (i + 1) * PAGE);
            let on = segs.iter().filter(|s| s.0 < hi && lo < s.0 + s.1);
            let (x, w) = on.fold((None, false), |(x, w), s| {
                (Some(x.unwrap_or(false) | s.2), w | s.3)
            });
            let Some(x) = x else {
                pages.push(0); // a gap between segments stays unmapped
                continue;
            };
            if x && w {
                return Err(E_INVAL); // W^X: no page is both
            }
            pages.push(space.map(BASE + lo, w, x)?);
        }
        // Every byte `load` puts lies in a segment, so in a mapped page; checked anyway.
        let put = |at: usize, b: &[u8]| -> Result<(), &'static str> {
            let mut done = 0;
            while done < b.len() {
                let a = at + done;
                let f = pages.get(a / PAGE as usize).copied().filter(|&f| f != 0);
                let (o, f) = (a % PAGE as usize, f.ok_or("write outside the segments")?);
                let n = (PAGE as usize - o).min(b.len() - done);
                // SAFETY: `f` is a fresh, identity-mapped, zeroed frame of this space and
                // `o + n` is at most 4 KiB.
                unsafe {
                    core::ptr::copy_nonoverlapping(b[done..].as_ptr(), (f as *mut u8).add(o), n)
                };
                done += n;
            }
            Ok(())
        };
        elf::load(&mut *img, BASE, put).map_err(|e| {
            log!("proc load refused: {label}: {e}");
            E_INVAL
        })?;
        for va in (BLOCK - STACK..BLOCK).step_by(PAGE as usize) {
            space.map(va, true, false)?;
        }
        let f = space.map(BLOCK, false, false)?;
        // SAFETY: as above; `with_args` keeps the block within its 4 KiB page.
        unsafe { core::ptr::copy_nonoverlapping(block.as_ptr(), f as *mut u8, block.len()) };
        Ok(())
    };
    let ktop = fill(&mut space).and_then(|()| vm::kstack(slot));
    let ktop = match ktop {
        Ok(t) => t,
        Err(e) => {
            log!("proc load refused: {label}: mapping failed with {e}");
            space.free();
            return Err(e);
        }
    };
    let ksp = ring3::first_stack(ktop, BASE + info.entry as u64, BLOCK - 8, BLOCK);
    Ok(Box::new(Proc {
        pid,
        state: State::Runnable,
        space: Some(space),
        ktop,
        ksp,
        handles: table,
        code: 0,
        refs: 0,
        anon: Vec::new(),
        diags: 0,
        waits: [Wait::Proc(0); WAIT_MAX],
        until: u64::MAX,
        launcher: None,
        image_agent: false,
        confine: None,
        name: name.clone(),
        notifications: Default::default(),
        parent: 0,
        ms: 0,
        may_end: slot == 0, // the supervisor's slot, also after a restart (GUI24)
        may_write_settings: false,
        installed: false,
        may_drive: false,
    }))
}

pub(super) fn started(p: &Proc, label: &str, bound: u64) {
    let pid = p.pid;
    let frames = p.space.as_ref().map_or(0, Space::frames);
    note(
        pid,
        syslog::START,
        &p.name,
        &format!("proc {pid} start: {label}, {frames} frames of {bound}"),
    );
    serial::event("diagnostic", &["info", "proc.start", &format!("{pid}")]);
}

/// `new_proc` on a stack of its own: checking an ELF image takes more than 16 KiB of
/// stack in a debug build. The image is `app`, an installed application (AD8), or else image
/// `index` of `/Modern/Run.TXT`.
pub(super) fn load(
    k: &mut Kernel,
    slot: usize,
    app: Option<&mut Img>,
    index: usize,
    handles: [u64; 4],
    bound: u64,
) -> Result<Box<Proc>, i64> {
    let mut made = Err(E_LIMIT);
    let (top, pid) = (k.load_top, k.next_pid);
    // Only app_spawn and the disk branch of app_launch pass a manifest-checked file.
    // The authenticated Agent also supplies an Img, but runs from boot memory.
    let installed = app
        .as_ref()
        .is_some_and(|img| matches!(img.elf, Elf::File(_)));
    let (img, label) = match app {
        Some(img) => (img, String::from("an installed app")),
        None => (&mut k.images[index], format!("image {index}")),
    };
    // SAFETY: the load stack is heap memory used by nothing else, and one load runs at a time:
    // interrupts are off and a load never switches processes.
    unsafe {
        ring3::call_on(top, || {
            made = new_proc(pid, slot, img, &label, handles, bound)
        })
    };
    if let Ok(p) = &mut made {
        p.installed = installed;
    }
    if slot == 0
        && let Ok(p) = &made
    {
        started(p, &label, bound);
        k.next_pid += 1;
    }
    made
}

pub(super) fn runnable(k: &Kernel, s: usize) -> bool {
    let Some(p) = &k.procs[s] else { return false };
    match p.state {
        State::Runnable => true,
        State::Ended => false,
        State::Blocked(Wait::Any(n)) => {
            p.waits[..n].iter().any(|&w| ready(k, w)) || now_ms(k) >= p.until
        }
        State::Blocked(w) => ready(k, w),
    }
}

/// Milliseconds since the modern profile started, as `system_totals` reports its uptime.
pub(super) fn now_ms(k: &Kernel) -> u64 {
    (crate::timer::us_since(k.t0) / 1000) as u64
}

/// Whether a process blocked on `w` would stop waiting now.
pub(super) fn ready(k: &Kernel, w: Wait) -> bool {
    match w {
        Wait::Send(c) => k.chans.ready(c, true),
        Wait::Recv(c) => k.chans.ready(c, false),
        Wait::Proc(t) => k.procs[t].as_ref().is_none_or(|t| t.state == State::Ended),
        Wait::Window(s) => window::pending(s),
        Wait::Launch => window::launch_pending(),
        Wait::Any(_) => false, // never nested
    }
}

/// Round robin over the slots, on the boot stack. A process runs until it blocks, yields, ends
/// or its slice runs out; back here, an ended process's address space and kernel stack are
/// freed, and its record too when no handle names it.
pub(super) fn schedule() -> ! {
    loop {
        crate::net::step(); // one bounded NIC step between slices; a no-op once it ended
        crate::usb::step(); // USB reports to the desk (GUI41)
        poll(state()); // an IOMMU fault ends the device grant's holder (AD22)
        storage::step(state()); // an ended NVMe driver process is replaced (#767)
        let k = state();
        // The status area's samples (GUI18); the desk repaints only on a change.
        let agent =
            (k.procs.iter().flatten()).any(|p| p.state != State::Ended && p.name == window::AGENT);
        window::set_status(|s| {
            s.net = desktop::win::Net::sample(crate::net::state());
            s.agent_runs(agent);
        });
        while let Some(pid) = window::take_end() {
            force_end(k, pid);
        }
        if let Some(r) = &mut k.relay {
            let done = crate::net::with_stack(|s, now| {
                let Some(t) = s.tcp() else {
                    r.end(&mut k.chans);
                    return true;
                };
                let done = r.pump(&mut k.chans, t);
                // An orphan must not hold the one TCP slot. A connection both sides closed
                // keeps running to send its queued bytes and FIN (LAST-ACK, TIME-WAIT).
                if done && r.orphaned() {
                    s.abort(now);
                }
                done
            });
            if done.is_none() {
                r.end(&mut k.chans); // the network went away: both directions end
            }
            if done != Some(false) {
                k.relay = None;
            }
        }
        let next = (1..=MAX_PROCS)
            .map(|i| (k.current + i) % MAX_PROCS)
            .find(|&s| runnable(k, s) && !input::is(k, s));
        let Some(s) = next else {
            // The driver processes, blocked on their requests, end only after the NIC run (#767).
            let ended = |(s, p): (usize, &Option<Box<Proc>>)| {
                p.as_deref().is_none_or(|p| p.state == State::Ended)
                    || storage::is_driver(k, s)
                    || input::is(k, s)
            };
            if k.procs.iter().enumerate().all(ended) {
                if let Some(mut r) = k.relay.take() {
                    r.end(&mut k.chans);
                }
                crate::net::end_service();
            }
            if crate::net::step() {
                // A release NIC stays attached for the whole session. When every
                // process sleeps, PS/2 still needs interrupts and the desk's tick.
                if k.restarts.is_some() && k.procs.iter().flatten().any(|p| p.waits_input()) {
                    window::idle();
                }
                continue; // the NIC run ends (and stops the device) before the machine does
            }
            // No NIC to step, and input can still wake a process that waits on a window or a
            // launch: halt until the next tick (GUI11).
            if k.procs.iter().flatten().any(|p| p.waits_input()) {
                window::idle();
                continue;
            }
            // The driver processes are told to end once they are all that is left (#767).
            if input::stop(k) || storage::stop(k) {
                continue;
            }
            finish()
        };
        k.current = s;
        k.slice = SLICE;
        let p = cur(k);
        p.state = State::Runnable;
        let (Some(space), ktop, ksp) = (&p.space, p.ktop, p.ksp) else {
            cpu::halt() // a runnable process has its space
        };
        ring3::set_kstack(ktop);
        vm::activate(space.root);
        let save = &raw mut k.sched_sp;
        // SAFETY: `ksp` is the process's saved or first stack, on which nothing runs.
        unsafe { ring3::switch(save, ksp) };
        vm::activate(vm::kernel_root());
        let k = state();
        let Some(p) = k.procs[s].as_deref_mut() else {
            continue;
        };
        if p.state == State::Ended {
            if let Some(space) = p.space.take() {
                space.free();
                vm::kstack_free(s);
            }
            if p.refs == 0 {
                k.procs[s] = None;
            }
            if s == 0 && k.procs[0].is_none() {
                restart(k);
            }
        }
    }
}

/// Ends `pid` as `process_cancel` does: the user asked again to close its window while it was
/// marked not responding (GUI4). The scheduler calls it, so no process is on the CPU. The
/// session supervisor is not ended, as `process_end` refuses it.
pub(super) fn force_end(k: &mut Kernel, pid: u32) {
    let live = |p: &Proc| p.pid == pid && p.state != State::Ended;
    let Some(t) = k.procs.iter().position(|p| p.as_deref().is_some_and(live)) else {
        return; // it ended meanwhile
    };
    if pid == k.sup_pid {
        return log!("proc {pid} force close refused: the session supervisor");
    }
    log!("proc {pid} force close: its window does not respond");
    // `terminate` spares `k.current` as its caller; here that is only the slot that ran last,
    // which may be anything `t` launched, at any depth. `terminate`, `release`, `note` and
    // `window::close` never read the current process.
    let ran = core::mem::replace(&mut k.current, usize::MAX);
    terminate(k, t, Cause::Cancel);
    k.current = ran;
    free_space(k, t);
    if k.procs[t].as_deref().is_some_and(|p| p.refs == 0) {
        k.procs[t] = None;
    }
}

/// Starts the fixed session supervisor again in slot 0 after it ended, with the argument
/// `restart`, so it does not start the start-up applications twice (I106). What it started
/// runs on: `app_spawn`'s children do not end with it.
pub(super) fn restart(k: &mut Kernel) {
    let Some(left) = k.restarts else { return };
    if left == 0 {
        log!(
            "modern: the session supervisor ended {} times; not restarted",
            RESTARTS + 1
        );
        serial::event(
            "diagnostic",
            &["error", "proc.session", "supervisor not restarted"],
        );
        k.restarts = None;
        return;
    }
    k.restarts = Some(left - 1);
    k.images[0].args = b"restart\0".to_vec();
    k.images[0].argc = 1;
    match load(k, 0, None, 0, [0; 4], vm::PROC_FRAMES) {
        Ok(p) => {
            log!("modern: session supervisor restarted as proc {}", p.pid);
            k.sup_pid = p.pid;
            k.procs[0] = Some(p);
        }
        Err(e) => {
            log!("modern: the session supervisor cannot restart: {e}");
            serial::event(
                "diagnostic",
                &["error", "proc.session", "supervisor not restarted"],
            );
        }
    }
}

/// No process can run: every one has ended, or the rest wait on each other.
pub(super) fn finish() -> ! {
    let blocked = state()
        .procs
        .iter()
        .flatten()
        .any(|p| p.state != State::Ended);
    log_counts("end");
    log!(
        "modern: syscall entry traps dropped {}",
        ring3::ENTRY_TRAPS.load(core::sync::atomic::Ordering::Relaxed)
    );
    log!(
        "modern: stray interrupts {}",
        ring3::STRAYS.load(core::sync::atomic::Ordering::Relaxed)
    );
    log!(
        "modern: calls that used up the slice {}",
        state().call_preempts
    );
    if blocked {
        log!("modern: every process left is blocked");
        serial::event(
            "diagnostic",
            &["error", "proc.deadlock", "every process is blocked"],
        );
    } else {
        log!("modern: every process has ended");
    }
    // A test's processes end on purpose, and it compares the last frame. In a release the
    // session never ends, so the reason must reach the screen.
    if !cfg!(debug_assertions) {
        cpu::show_halt();
    }
    serial::qemu_exit();
    loop {
        x86_64::instructions::hlt();
    }
}

pub(super) fn start_call() {
    state().call = Some(ring3::TICKS.load(core::sync::atomic::Ordering::Relaxed));
    interrupts::enable();
}

pub(super) fn charge_cpu(k: &mut Kernel, n: u64) {
    k.busy = k.busy.saturating_add(n);
    let p = cur(k);
    p.ms = p.ms.saturating_add(n);
    k.slice = k.slice.saturating_sub(u32::try_from(n).unwrap_or(u32::MAX));
}

/// With interrupts off, consume this interval once. A ring-3 tick, fault or switch after
/// charging a call's return has no open interval.
pub(super) fn finish_call(k: &mut Kernel) -> bool {
    let Some(start) = k.call.take() else {
        return false;
    };
    let now = ring3::TICKS.load(core::sync::atomic::Ordering::Relaxed);
    charge_cpu(k, now.wrapping_sub(start));
    true
}

/// Gives the CPU to the scheduler in state `s`: blocked until its wait may have changed, or
/// runnable at the end of the round.
pub(super) fn leave(s: State) {
    interrupts::disable();
    let k = state();
    let resume_call = finish_call(k);
    let load = k.sched_sp;
    let p = cur(k);
    p.state = s;
    let save = &raw mut p.ksp;
    // SAFETY: the scheduler's stack waits in its own `switch`.
    unsafe { ring3::switch(save, load) }
    if resume_call {
        // The scheduler supplied a fresh slice. Exclude all ticks while off the CPU.
        start_call();
    }
}

pub(super) fn block(w: Wait) {
    leave(State::Blocked(w))
}

/// A timer tick taken in ring 3 (`ring3::fault`), on the process's kernel stack: a process
/// whose slice is used up goes to the end of the round, and the tick returns when it runs again.
pub fn tick() {
    // The NVMe driver may run inside an upcall on the load stack, under the disk lock: the
    // desk's disk work (saves, screenshots) waits for another process's tick (#767). The USB
    // input process answers against a deadline, which that work would use up (#761).
    if !storage::driver_runs(state()) && !input::runs(state()) {
        window::tick();
    }
    let k = state();
    charge_cpu(k, 1);
    if k.slice == 0 {
        leave(State::Runnable);
    }
}

/// Lets go of what a handle named.
pub(super) fn release(k: &mut Kernel, e: Entry) {
    match e.kind {
        Kind::Channel => k.chans.close(e.obj, e.rights & handle::SEND != 0),
        Kind::Process => {
            let t = e.obj as usize;
            if let Some(p) = k.procs[t].as_deref_mut() {
                p.refs -= 1;
                if p.refs == 0 && p.state == State::Ended && p.space.is_none() {
                    k.procs[t] = None;
                }
            }
        }
        // A file not closed by its owner: what was written is discarded, the disk unchanged.
        Kind::File => k.files[e.obj as usize] = None,
        Kind::Window => window::close(e.obj),
        Kind::Device => release_grant(k, e.obj),
    }
}

pub(super) enum Cause {
    Exit(u32),
    Fault {
        vector: u64,
        err: u64,
        rip: u64,
        cr2: u64,
    },
    Cancel,
    /// A recorded IOMMU fault of the device it holds (AD22).
    Device {
        reason: u8,
        page: u64,
    },
}

/// Commits the terminal record of the process in `slot` for `cause` and closes its handles in
/// slot order. The caller has checked that it has not ended: the first cause committed stands.
pub(super) fn terminate(k: &mut Kernel, slot: usize, cause: Cause) {
    let Some(pid) = k.procs[slot].as_deref().map(|p| p.pid) else {
        return;
    };
    // What it launched ends first: its handles are the only ones that can cancel them (I66).
    for c in 0..MAX_PROCS {
        let launched = k.procs[c].as_deref().is_some_and(|p| {
            p.launcher == Some((slot, pid)) && p.state != State::Ended && c != k.current
        });
        if launched {
            log!("proc {pid} ends: cancelling what it launched");
            terminate(k, c, Cause::Cancel);
            free_space(k, c);
        }
    }
    let Some(p) = k.procs[slot].as_deref_mut() else {
        return;
    };
    let (pid, name) = (p.pid, p.name.clone());
    p.code = match cause {
        Cause::Exit(status) => {
            note(
                pid,
                syslog::EXIT,
                &name,
                &format!("proc {pid} exit {status}"),
            );
            status as i64
        }
        Cause::Fault {
            vector,
            err,
            rip,
            cr2,
        } => {
            let line = format!("proc {pid} fault {vector} err {err:#x} rip {rip:#x} cr2 {cr2:#x}");
            note(pid, syslog::FAULT, &name, &line);
            window::fault_notice(&name, vector);
            FAULT_BASE - vector as i64
        }
        Cause::Device { reason, page } => {
            let line = format!("proc {pid} device fault reason {reason} page {page:#x}");
            note(pid, syslog::FAULT, &name, &line);
            DEVICE_FAULT
        }
        Cause::Cancel => {
            note(pid, syslog::CANCEL, &name, &format!("proc {pid} cancelled"));
            CANCELLED
        }
    };
    p.state = State::Ended;
    if slot == 0 {
        crate::update::abort(); // a staging the supervisor left open (AD19)
    }
    let held: Vec<Entry> = p.handles.drain().collect();
    for e in held {
        release(k, e);
    }
    serial::event("diagnostic", &["info", "proc.end", &format!("{pid}")]);
}

/// Frees the address space and kernel stack of the ended process in `slot`, not running.
pub(super) fn free_space(k: &mut Kernel, slot: usize) {
    if let Some(space) = k.procs[slot].as_deref_mut().and_then(|p| p.space.take()) {
        space.free();
        vm::kstack_free(slot);
    }
}

/// Ends the running process with its terminal record and leaves its kernel stack for good;
/// the scheduler frees the rest.
pub(super) fn end(cause: Cause) -> ! {
    let k = state();
    terminate(k, k.current, cause);
    // Include cleanup in the exiting call. A ring-3 fault has no call to charge.
    interrupts::disable();
    finish_call(k);
    let load = k.sched_sp;
    let save = &raw mut cur(k).ksp;
    // SAFETY: the scheduler's stack waits in its own `switch`; an ended process is never
    // switched to again, so this stack is abandoned and freed by the scheduler.
    unsafe { ring3::switch(save, load) };
    cpu::halt()
}

/// An exception in ring 3 (`ring3::fault`), on the process's kernel stack, or for #DB on the
/// shared exception stack, which nothing resumes once this switches away.
pub fn user_fault(vector: u64, err: u64, rip: u64, cr2: u64) -> ! {
    end(Cause::Fault {
        vector,
        err,
        rip,
        cr2,
    })
}
