//! Process, log, update, install and boot-slot calls, and spawning.
use super::*;

pub(super) fn process_wait(h: u64) -> Result<i64, i64> {
    let t = cur(state())
        .handles
        .get(h, Kind::Process, handle::WAIT)?
        .obj as usize;
    loop {
        match state().procs[t].as_deref() {
            Some(p) if p.state == State::Ended => return Ok(p.code),
            Some(_) => block(Wait::Proc(t)),
            None => return Err(E_BADHANDLE), // a held handle keeps its record; never here
        }
    }
}

/// `handle_wait(ptr, n, flags)`: blocks until one of the `n` handles at `ptr` (1 to `WAIT_MAX`
/// `u64`) is ready and returns the index of the first ready one. A channel's receive end is
/// ready when a message is queued or its sender is gone, a send end when the queue has room
/// or its receiver is gone, a process (wait right) when it has ended, a window (read right)
/// when an event is queued or the window is gone (GUI11). Every handle is checked
/// before anything blocks, and again after each wake. With `flags` exactly `WAIT_POLL` it
/// never blocks and returns `n` when no handle is ready (I73). With `WAIT_TIMEOUT` it returns
/// `n` once `ms` milliseconds have passed with none ready (GUI27, `sys::wait_deadline`).
pub(super) fn handle_wait(ptr: u64, n: u64, flags: u64, ms: u64) -> Result<i64, i64> {
    let n = usize::try_from(n)
        .ok()
        .filter(|n| (1..=WAIT_MAX).contains(n))
        .ok_or(E_INVAL)?;
    let until = wait_deadline(flags, ms, now_ms(state()))?.unwrap_or(u64::MAX);
    let mut raw = [0u8; 8 * WAIT_MAX];
    copy_in(ptr, &mut raw[..8 * n])?;
    loop {
        let k = state();
        let mut waits = [Wait::Proc(0); WAIT_MAX];
        for (w, h) in waits.iter_mut().zip(raw[..8 * n].chunks(8)) {
            let h = u64::from_le_bytes(h.try_into().map_err(|_| E_INVAL)?);
            // The fixed session can wait on the launcher together with its panel.
            // No user handle has this tag. Other processes retain normal validation.
            if h == u64::MAX && k.current == 0 && k.restarts.is_some() {
                *w = Wait::Launch;
                continue;
            }
            let t = &cur(k).handles;
            *w = match t.get(h, Kind::Channel, handle::SEND | handle::RECV) {
                Ok(e) if e.rights & handle::SEND != 0 => Wait::Send(e.obj),
                Ok(e) => Wait::Recv(e.obj),
                Err(_) => match t.get(h, Kind::Window, handle::READ) {
                    Ok(e) => Wait::Window(e.obj),
                    Err(_) => Wait::Proc(t.get(h, Kind::Process, handle::WAIT)?.obj as usize),
                },
            };
        }
        if let Some(i) = waits[..n].iter().position(|&w| ready(k, w)) {
            return Ok(i as i64);
        }
        if flags == WAIT_POLL || now_ms(k) >= until {
            return Ok(n as i64);
        }
        cur(k).waits = waits;
        cur(k).until = until;
        block(Wait::Any(n));
    }
}

/// Ends the process `h` names, unless it has ended already, and returns at once. One core runs
/// processes, so the target is off the CPU while its canceller runs: runnable or blocked, it is
/// ended here without running any more of its code, and its address space and kernel stack are
/// freed before the call returns.
pub(super) fn process_cancel(h: u64) -> Result<i64, i64> {
    let k = state();
    let t = cur(k).handles.get(h, Kind::Process, handle::CANCEL)?.obj as usize;
    let start = crate::timer::hpet();
    match k.procs[t].as_deref() {
        Some(p) if p.state == State::Ended => return Ok(0), // the first cause stands
        Some(_) => {}
        None => return Err(E_BADHANDLE), // a held handle keeps its record; never here
    }
    if t == k.current {
        end(Cause::Cancel); // a process never holds its own handle; kept for safety
    }
    terminate(k, t, Cause::Cancel);
    free_space(k, t);
    let pid = k.procs[t].as_deref().map_or(0, |p| p.pid);
    let us = crate::timer::us_since(start);
    log!("proc {pid} cancel: not running at the request, released in {us} us");
    Ok(0)
}

/// `process_list(buf, cap)` (GUI26, call 43): the header and the records of `klib::procs` for
/// every process the caller sees, as many as `cap` bytes hold; a confined process sees only
/// itself (AD16). Returns the records written; `E_LIMIT` below the header.
pub(super) fn process_list(buf: u64, cap: u64) -> Result<i64, i64> {
    let k = state();
    let (me, confined) = (cur(k).pid, cur(k).confine.is_some());
    let entries: Vec<procs::Entry> = k
        .procs
        .iter()
        .flatten()
        .filter(|p| procs::visible(me, confined, p.pid))
        .map(|p| {
            procs::Entry {
                pid: p.pid,
                parent: p.parent,
                state: match p.state {
                    State::Runnable => procs::RUNNABLE,
                    State::Blocked(_) => procs::BLOCKED,
                    State::Ended => procs::ENDED,
                },
                flags: procs::flags(p.confine.is_some(), p.may_end, window::hung(p.pid)),
                cpu_ms: p.ms,
                frames: p.space.as_ref().map_or(0, Space::frames),
                handles: p.handles.held() as u32,
                windows: window::owned(p.pid),
                ..procs::Entry::default()
            }
            .named(&p.name)
        })
        .collect();
    let out = procs::list(&entries, cap.min(procs::LIST_BYTES as u64))?;
    writable(k, buf, out.len() as u64)?;
    copy_out(buf, &out)?;
    Ok(((out.len() - procs::HEAD) / procs::RECORD) as i64)
}

/// `log_read(buf, cap, from)` (AD25, call 48): the header and, from sequence `from` on, the
/// records of `klib::syslog` the caller sees, as many as `cap` bytes hold; a confined process
/// sees only its own (I113). Returns the records written; `E_LIMIT` below the header.
pub(super) fn log_read(buf: u64, cap: u64, from: u64) -> Result<i64, i64> {
    let k = state();
    let (me, confined) = (cur(k).pid, cur(k).confine.is_some());
    // SAFETY: as in `note`.
    let out = unsafe {
        (&raw const SYSLOG)
            .as_ref_unchecked()
            .read(me, confined, from, cap)?
    };
    writable(k, buf, out.len() as u64)?;
    copy_out(buf, &out)?;
    Ok(i64::from(u32::from_le_bytes([
        out[4], out[5], out[6], out[7],
    ])))
}

/// `system_totals(out, cap)` (GUI26, call 45): `klib::procs::Totals` to `out`; `E_LIMIT` when
/// `cap` is smaller, `E_RIGHTS` for a confined process, which sees nothing beyond itself (AD16).
/// Returns its length.
pub(super) fn system_totals(out: u64, cap: u64) -> Result<i64, i64> {
    unconfined()?;
    if cap < procs::TOTALS as u64 {
        return Err(E_LIMIT);
    }
    writable(state(), out, procs::TOTALS as u64)?;
    // Drive C's free and total blocks; a boot without it reports none.
    // SAFETY: `disk`'s context, under the disk lock; the call reads the drive's free list, and
    // builds it from the bitmap first when no call has yet.
    let drive = disk(|cx| unsafe { dsk::red_sea_free(cx, b'C') }).ok();
    let net = crate::net::frames();
    let k = state();
    // A corrupt drive header may count any number of blocks: the bytes saturate.
    let bytes =
        |blks: i64| u64::try_from(blks).map_or(0, |b| b.saturating_mul(klib::hc::BLK_SIZE as u64));
    let t = procs::Totals {
        uptime_ms: (crate::timer::us_since(k.t0) / 1000) as u64,
        busy_ms: k.busy,
        free_frames: vm::free_frames(),
        drive_free: drive.map_or(0, |d| bytes(d.1)),
        drive_size: drive.map_or(0, |d| bytes(d.2)),
        net_rx: net.map_or(0, |n| n[0] as u64),
        net_tx: net.map_or(0, |n| n[1] as u64),
        procs: k.procs.iter().flatten().count() as u32,
        flags: ((drive.is_some() as u32) * procs::DRIVE_C) | ((net.is_some() as u32) * procs::NET),
    };
    copy_out(out, &t.bytes())?;
    Ok(procs::TOTALS as i64)
}

/// `process_end(pid)` (GUI26, call 46): ends another process as `process_cancel` does, by pid,
/// for the supervisor or a process it granted `GRANT_END` (`procs::may_end`). `E_NOENT` for a
/// pid with no process; 0 for one that has ended already.
///
/// Ending a process that launched the caller would end the caller too (I66), but no caller
/// that passes `may_end` has such a launcher other than the supervisor, which `may_end`
/// refuses: the supervisor has none, and a granted process was started by the supervisor,
/// which alone held the handle `process_grant` takes, as handles never move between processes.
pub(super) fn process_end(pid: u64) -> Result<i64, i64> {
    let k = state();
    let me = cur(k);
    // No process has pid 0, so a pid past 32 bits is refused as one that does not exist.
    let pid = u32::try_from(pid).unwrap_or(0);
    procs::may_end(me.pid, me.may_end, me.confine.is_some(), pid, k.sup_pid)?;
    let t = k
        .procs
        .iter()
        .position(|p| p.as_deref().is_some_and(|p| p.pid == pid))
        .ok_or(E_NOENT)?;
    if k.procs[t]
        .as_deref()
        .is_some_and(|p| p.state == State::Ended)
    {
        return Ok(0);
    }
    log!("proc {pid} ended by proc {}", cur(k).pid);
    terminate(k, t, Cause::Cancel);
    free_space(k, t);
    // A record no handle names is freed here; the scheduler frees only the running one's.
    if k.procs[t].as_deref().is_some_and(|p| p.refs == 0) {
        k.procs[t] = None;
    }
    Ok(0)
}

/// Call 47. Only the supervisor can grant a right to a live child.
pub(super) fn process_grant(h: u64, right: u64) -> Result<i64, i64> {
    supervisor()?;
    if !matches!(right, procs::GRANT_END | GRANT_SETTINGS | GRANT_DEVICE) {
        return Err(E_INVAL);
    }
    let k = state();
    let t = cur(k).handles.get(h, Kind::Process, handle::WAIT)?.obj as usize;
    match k.procs[t].as_deref_mut() {
        Some(p) if p.state != State::Ended => {
            if right == GRANT_SETTINGS || right == GRANT_DEVICE {
                if p.confine.is_some() {
                    return Err(E_RIGHTS);
                }
                if right == GRANT_DEVICE {
                    p.may_drive = true;
                    log!("proc {} granted device_grant", p.pid);
                } else {
                    p.may_write_settings = true;
                }
            } else {
                p.may_end = true;
                log!("proc {} granted process_end", p.pid);
            }
            Ok(0)
        }
        _ => Err(E_INVAL),
    }
}

/// Closes both ends of channels `process_spawn` made.
pub(super) fn close_chans(k: &mut Kernel, chans: &[u32]) {
    for &c in chans {
        k.chans.close(c, true);
        k.chans.close(c, false);
    }
}

/// Image `index` of `/Modern/Run.TXT` other than the supervisor's; `E_INVAL` otherwise.
pub(super) fn image(index: u64) -> Result<usize, i64> {
    let n = state().images.len();
    let index = usize::try_from(index).ok().filter(|&i| i > 0 && i < n);
    index.ok_or(E_INVAL)
}

pub(super) fn process_spawn(index: u64, out: u64, flags: u64) -> Result<i64, i64> {
    supervisor()?;
    spawn(None, image(index)?, out, flags, None, None, vm::PROC_FRAMES)
}

/// `update_stage(op, ptr, len)` (AD19, call 37), the supervisor only: `BEGIN` takes at most
/// 8 + 4,096 + 72 bytes at `ptr`, `DATA` at most 64 KiB (`E_LIMIT` beyond, nothing read);
/// `END` and `ABORT` read nothing. docs/AD19-Update.md.
pub(super) fn update_stage(op: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    use klib::update::{BEGIN, DATA, DATA_MAX, MANIFEST_MAX, SIG_MAX};
    supervisor()?;
    let max = match op {
        BEGIN => 8 + MANIFEST_MAX + SIG_MAX,
        DATA => DATA_MAX,
        _ => 0,
    };
    if len > max as u64 && max > 0 {
        return Err(E_LIMIT);
    }
    let mut buf = Vec::new();
    let n = if max > 0 { len as usize } else { 0 };
    buf.try_reserve_exact(n).map_err(|_| E_LIMIT)?;
    buf.resize(n, 0);
    if n > 0 {
        copy_in(ptr, &mut buf)?;
    }
    on_load_stack(|| crate::update::stage(op, &buf))
}

pub(super) fn system_install(op: u64, disk: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    supervisor()?;
    if !crate::install::live() {
        return Err(E_RIGHTS);
    }
    let index = usize::try_from(disk)
        .ok()
        .filter(|&i| i < 9)
        .ok_or(E_INVAL)?;
    let profile = match op {
        0 => {
            let row = on_load_stack(|| {
                crate::nvme::start();
                crate::nvme::describe(index).ok_or(E_NOENT)
            })?;
            if cap < row.len() as u64 {
                return Err(E_LIMIT);
            }
            writable(state(), ptr, row.len() as u64)?;
            copy_out(ptr, row.as_bytes())?;
            return Ok(row.len() as i64);
        }
        // Adam installs only from the KERNEL_ADAM=dev test kernel (#775).
        1 if crate::boot::ADAM => crate::install::ADAM,
        2 => crate::install::EVE,
        _ => return Err(E_INVAL),
    };
    on_load_stack(|| {
        let outcome = crate::install::run(index, Some(profile)).map_err(|why| {
            log!("install: refused or failed: {why}");
            E_IO
        })?;
        if matches!(outcome, crate::install::Outcome::Uncertain) {
            return Err(E_RECOVERY);
        }
        log!("install: done");
        Ok(0)
    })
}

/// `boot_slot(op, slot, ptr, cap)` (AD19, call 38), the supervisor only: `STATUS` copies the
/// status block to `ptr` (`E_LIMIT` when `cap` is smaller) and returns its length.
pub(super) fn boot_slot(op: u64, slot: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    use klib::update::{STATUS, STATUS_LEN};
    supervisor()?;
    if op != STATUS {
        let r = on_load_stack(|| crate::update::boot_slot(op, slot));
        // The status area (GUI18): an activation waits for a restart; a confirmation ends
        // this boot's trial.
        if r.is_ok()
            && let Some(update) = desktop::win::Update::after(op)
        {
            super::window::set_status(|s| s.update = update);
        }
        return r;
    }
    if cap < STATUS_LEN as u64 {
        return Err(E_LIMIT);
    }
    writable(state(), ptr, STATUS_LEN as u64)?;
    let b = on_load_stack(crate::update::status)?;
    copy_out(ptr, &b)?;
    Ok(STATUS_LEN as i64)
}

/// `process_spawn_grant(index, out, flags, mib)` (X2): `process_spawn` with a bound of `mib` MiB
/// instead of 16; the supervisor only, so no other process, confined or not, raises a bound.
/// `E_INVAL` below 16 MiB.
pub(super) fn process_spawn_grant(index: u64, out: u64, flags: u64, mib: u64) -> Result<i64, i64> {
    supervisor()?;
    let index = image(index)?;
    let bound = mib
        .checked_mul(1 << 20)
        .map(|b| b / PAGE)
        .filter(|&b| b >= vm::PROC_FRAMES)
        .ok_or(E_INVAL)?;
    spawn(None, index, out, flags, None, None, bound)
}

/// Starts a child of the caller (the supervisor, or any process for `app_launch`) from `app`
/// or else image `index`, with its channels and at most `bound` frames, and writes the
/// parent's handles to `out` (AD6 `process_spawn`); all or nothing. A bound above the default
/// that the pool's free frames cannot cover is refused with `E_LIMIT` before anything is made
/// (X2); it is a bound, not a reservation.
pub(super) fn spawn(
    mut app: Option<&mut Img>,
    index: usize,
    out: u64,
    flags: u64,
    launch_deadline: Option<u64>,
    confine: Option<Confine>,
    bound: u64,
) -> Result<i64, i64> {
    let k = state();
    if bound > vm::PROC_FRAMES && bound > vm::free_frames() {
        log!(
            "proc grant refused: {} MiB, the pool has {} MiB free",
            (bound * PAGE) >> 20,
            (vm::free_frames() * PAGE) >> 20
        );
        return Err(E_LIMIT);
    }
    // Exactly `SPAWN_STDERR` adds a third channel for the child's standard error (AD7); any
    // other value is AD6's spawn, since callers before #41 left `rdx` unset.
    let n = if flags == SPAWN_STDERR { 3 } else { 2 };
    writable(k, out, 8 * (n as u64 + 1))?;
    if cur(k).handles.free() < n + 1 {
        return Err(E_LIMIT);
    }
    let slot = k.procs.iter().position(Option::is_none).ok_or(E_LIMIT)?;
    // A handle carries its owner's pid in 26 bits (I55).
    if k.next_pid >= handle::TAGS {
        return Err(E_LIMIT);
    }
    let module = app.as_mut().and_then(|a| a.module.take());
    let file = match module {
        Some(_) => {
            let free = (0u32..).zip(&k.files).find(|(_, f)| f.is_none());
            Some(free.ok_or(E_LIMIT)?.0)
        }
        None => None,
    };
    // Parent to child, child to parent, then standard error; all count against the child.
    let child_pid = k.next_pid;
    let mut chans = [0u32; 3];
    for i in 0..n {
        match k.chans.create(child_pid) {
            Ok(c) => chans[i] = c,
            Err(e) => {
                close_chans(k, &chans[..i]);
                return Err(e);
            }
        }
    }
    let [down, up, err] = chans;
    // A fresh table has 64 free slots.
    let Some(mut child_handles) = Table::new(child_pid) else {
        close_chans(k, &chans[..n]);
        return Err(E_LIMIT);
    };
    let mut start = [0u64; 4];
    start[STDOUT] = child_handles
        .insert(chan_end(up, handle::SEND))
        .unwrap_or(0);
    start[STDIN] = child_handles
        .insert(chan_end(down, handle::RECV))
        .unwrap_or(0);
    if n == 3 {
        start[STDERR] = child_handles
            .insert(chan_end(err, handle::SEND))
            .unwrap_or(0);
    }
    if let Some(f) = file {
        let read = Entry {
            kind: Kind::File,
            rights: handle::READ,
            obj: f,
        };
        start[MODULE] = child_handles.insert(read).unwrap_or(0);
    }
    let installed = app.is_some();
    let mut child = match load(k, slot, app, index, start, bound) {
        Ok(c) => c,
        Err(e) => {
            close_chans(k, &chans[..n]);
            return Err(e);
        }
    };
    child.handles = child_handles;
    child.image_agent = k.restarts.is_some() && matches!(index, 1 | 2);
    child.refs = 1;
    child.launcher = launch_deadline.map(|_| (k.current, cur(k).pid));
    child.confine = confine;
    child.parent = cur(k).pid;
    // No switch during staging. Until this check there is no published child,
    // start record, consumed pid or parent handle. Zero is an ordinary launch.
    if let Some(deadline) = launch_deadline.filter(|d| *d != 0) {
        let (reg, reg_b) = crate::timer::cmos_time();
        let now = klib::date::unix_time(reg, reg_b);
        // Test kernel only. Advance the final clock sample after successful mapping.
        #[cfg(x4_publication_test)]
        let now = now.map(|t| {
            if t < deadline {
                log!("test: launch valid through mapping");
            }
            t.max(deadline)
        });
        if !app::approval_valid(now, deadline) {
            if let Some(space) = child.space.take() {
                space.free();
            }
            vm::kstack_free(slot);
            close_chans(k, &chans[..n]);
            log!("proc launch expired after mapping; child discarded");
            return Err(E_RIGHTS);
        }
    }
    k.next_pid += 1;
    let p = cur(k);
    let wait = Entry {
        kind: Kind::Process,
        rights: handle::WAIT | handle::CANCEL,
        obj: slot as u32,
    };
    // `n + 1` slots were free, so these succeed.
    let hp = p.handles.insert(wait).unwrap_or(0);
    let hs = p.handles.insert(chan_end(down, handle::SEND)).unwrap_or(0);
    let hr = p.handles.insert(chan_end(up, handle::RECV)).unwrap_or(0);
    let he = if n == 3 {
        p.handles.insert(chan_end(err, handle::RECV)).unwrap_or(0)
    } else {
        0
    };
    if let Some(f) = file {
        k.files[f as usize] = module; // only now: a refused start leaves no open file
    }
    k.procs[slot] = Some(child);
    copy_out(out, &words(&[hp, hs, hr, he][..n + 1]))?;
    if let Some(p) = &k.procs[slot] {
        if installed {
            started(p, "an installed app", bound);
        } else {
            started(p, &format!("image {index}"), bound);
        }
    }
    Ok(0)
}
