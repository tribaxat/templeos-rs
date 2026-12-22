//! AD19 in the running kernel (docs/AD19-Update.md "Hand-over to the kernel" and "The two
//! calls"): what the boot selector handed over, the confirmation of a trial boot, and the
//! supervisor's staging and activation calls 37 and 38. A boot without the hand-over never
//! writes the disk here, and only the confirmation, the staging and the activation write it.
use crate::{cpu, log, nvme};
use klib::journal::Io;
use klib::sys::{E_EXIST, E_INVAL, E_IO, E_NOENT};
use klib::update::{self, Handover, NONE, Record, SLOTS, Stage, State};

/// Set by `main` before any task runs.
static mut HANDOVER: Option<Handover> = None;
/// The staging in progress (call 37). Only the supervisor's calls touch it, one at a time with
/// interrupts off, and `abort` when the supervisor ends.
static mut STAGE: Option<Stage> = None;

pub fn set(h: Option<Handover>) {
    // SAFETY: called once by `main` before tasks run.
    unsafe { (&raw mut HANDOVER).write(h) };
}

pub fn handover() -> Option<Handover> {
    // SAFETY: written once before tasks run, only read afterwards.
    unsafe { (&raw const HANDOVER).read() }
}

const FAULT: Option<&str> = if cfg!(debug_assertions) {
    option_env!("KERNEL_UPDATE_FAULT")
} else {
    None
};
const FAULTS: [&str; 6] = [
    "halt",
    "slot",
    "state",
    "state-flushed",
    "confirm",
    "confirm-flushed",
];

// An unknown `KERNEL_UPDATE_FAULT` fails a debug build instead of injecting nothing (#340, U5-4).
const _: () = if let Some(f) = FAULT {
    let mut i = 0;
    while i < FAULTS.len() && !nvme::same(f, FAULTS[i]) {
        i += 1;
    }
    assert!(i < FAULTS.len(), "unknown KERNEL_UPDATE_FAULT");
};

/// Development fault points for the U6 cut fixtures (`KERNEL_UPDATE_FAULT`, debug builds only):
/// `halt` at a boot the selector started; `slot` after the staged body's flush, before its
/// header; `state` and `state-flushed` before the activation's record write and after its flush;
/// `confirm` and `confirm-flushed` likewise for the confirmation. The kernel logs the point and
/// halts there.
pub fn fault(point: &str) {
    if FAULT.is_some_and(|f| nvme::same(f, point)) {
        log!("update: fault point {point}, halting");
        cpu::halt()
    }
}

type Disk<'a> = &'a mut dyn FnMut(Io) -> Result<(), ()>;

/// Runs `f` on the hand-over's disk, which may also be written in slot `slot`'s partition;
/// `E_NOENT` without a hand-over or a disk with exactly the layout.
fn on_disk<T>(slot: Option<u8>, f: impl FnOnce(Disk) -> Result<T, i64>) -> Result<T, i64> {
    let h = handover().ok_or(E_NOENT)?;
    nvme::update_io(&h.disk, slot, f).map_err(|e| {
        log!("update: {e}");
        E_NOENT
    })?
}

/// Both record copies and the winner; `E_IO` when they cannot be read or neither is valid.
fn record(io: Disk) -> Result<(State, Record), i64> {
    let st = update::read_state(&mut |r| io(r)).ok_or(E_IO)?;
    let w = st.winner.ok_or(E_IO)?.1;
    Ok((st, w))
}

/// Writes `r` over the losing copy: `Err` with the reason when the record is terminal or the
/// device failed (#340), else the sequence number written.
fn write(st: &State, r: &Record, io: Disk) -> Result<u64, &'static str> {
    let seq = st.next_seq.ok_or("the record is terminal")?;
    if !update::write_record(st, r, &mut |q| io(q)) {
        return Err("the record write failed");
    }
    Ok(seq)
}

/// The confirmation of this boot's trial ("Confirmation"): reads both record copies and, if the
/// winner still names the booted slot as the trial with the booted stamp, writes the record that
/// makes it active and confirmed. `E_INVAL` when this boot is not a trial or the record no longer
/// names it, `E_IO` when the write fails.
fn confirm_trial(h: &Handover) -> Result<u64, (i64, &'static str)> {
    if !h.trial {
        return Err((E_INVAL, "this boot is not a trial"));
    }
    let r = on_disk(None, |io| {
        let (st, w) = record(io)?;
        let Some(r) = update::confirm(&w, h.slot, h.stamp) else {
            return Ok(Err((
                E_INVAL,
                "the record no longer names this boot as the trial",
            )));
        };
        fault("confirm");
        let seq = write(&st, &r, io).map_err(|e| (E_IO, e));
        if seq.is_ok() {
            fault("confirm-flushed");
        }
        Ok(seq)
    });
    r.map_err(|e| {
        let why = if e == E_NOENT {
            "the hand-over's disk is not found"
        } else {
            "the boot-state record cannot be read"
        };
        (e, why)
    })?
}

fn letter(s: u8) -> char {
    if s == 0 { 'A' } else { 'B' }
}

/// The compatibility profile's confirmation, once `StartOS.HC` has run. On CPU0.
pub fn confirm() {
    let Some(h) = handover().filter(|h| h.trial) else {
        return;
    };
    match crate::api::dsk::locked(|| confirm_trial(&h)) {
        Ok(seq) => log!(
            "update: slot {} confirmed, record sequence {seq}",
            letter(h.slot)
        ),
        Err((_, e)) => log!("update: slot {} not confirmed: {e}", letter(h.slot)),
    }
}

/// Ends a staging the supervisor left open: the slot stays without a header.
pub fn abort() {
    // SAFETY: see `STAGE`; the supervisor has ended, so none of its calls runs. The assignment
    // drops the old staging's buffers.
    unsafe { STAGE = None };
}

/// `update_stage(op, ptr, len)` (call 37) for the supervisor, with `b` the `len` bytes at `ptr`
/// for `BEGIN` and `DATA`: writes a candidate into the slot that is not running.
pub fn stage(op: u64, b: &[u8]) -> Result<i64, i64> {
    // SAFETY: see `STAGE`.
    let cur = unsafe { (&raw mut STAGE).as_mut() }.ok_or(E_IO)?;
    let h = handover().ok_or(E_NOENT)?;
    let target = 1 - h.slot;
    let refused = |what: &str, (code, e): (i64, &str)| {
        log!("update: {what} refused: {e}");
        code
    };
    match op {
        update::BEGIN => {
            if cur.is_some() {
                return Err(E_INVAL);
            }
            let (m, s) = begin_args(b).ok_or(E_INVAL)?;
            let st =
                Stage::new(SLOTS[usize::from(target)], m, s).map_err(|e| refused("stage", e))?;
            on_disk(Some(target), |io| {
                let (_, w) = record(io)?;
                if !update::may_stage(&w, h.slot, h.stamp) {
                    return Err(E_EXIST);
                }
                st.begin(&mut |r| io(r)).map_err(|e| refused("stage", e))
            })?;
            log!("update: staging slot {}", letter(target));
            *cur = Some(st);
            Ok(0)
        }
        update::DATA => {
            let st = cur.as_mut().ok_or(E_INVAL)?;
            let r = on_disk(Some(target), |io| {
                st.data(b, &mut |r| io(r)).map_err(|e| refused("data", e))
            });
            if r == Err(E_IO) || r == Err(E_NOENT) {
                *cur = None;
            }
            r.map(|()| 0)
        }
        update::END => {
            let mut st = cur.take().ok_or(E_INVAL)?;
            let h = on_disk(Some(target), |io| {
                st.body(&mut |r| io(r)).map_err(|e| refused("end", e))?;
                fault("slot");
                // A new stamp for every write of the slot, never the one the record holds.
                let (_, w) = record(io)?;
                let old = w.stamps[usize::from(target)];
                // SAFETY: RDTSC has no preconditions.
                let tsc = unsafe { core::arch::x86_64::_rdtsc() };
                let mut stamp = cpu::rdrand64().unwrap_or(tsc).max(1);
                if stamp == old {
                    stamp = stamp.wrapping_add(1).max(1);
                }
                st.seal(stamp, &mut |r| io(r))
                    .map_err(|e| refused("end", e))
            })?;
            log!(
                "update: slot {} staged, stamp {:#x}",
                letter(target),
                h.stamp
            );
            Ok(0)
        }
        update::ABORT => {
            cur.take().ok_or(E_INVAL)?;
            log!("update: staging of slot {} aborted", letter(target));
            Ok(0)
        }
        _ => Err(E_INVAL),
    }
}

/// `BEGIN`'s bytes: the manifest length (`u32`), the signature length (`u32`), the manifest and
/// the signature, nothing after them.
fn begin_args(b: &[u8]) -> Option<(&[u8], &[u8])> {
    let m = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
    let s = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize;
    let rest = b.get(8..)?;
    (rest.len() == m.checked_add(s)?).then(|| rest.split_at(m))
}

/// `boot_slot(op, slot, ...)` (call 38) for the supervisor, but `STATUS`, which is [`status`].
pub fn boot_slot(op: u64, slot: u64) -> Result<i64, i64> {
    let h = handover().ok_or(E_NOENT)?;
    match op {
        update::ACTIVATE => {
            let s = u8::try_from(slot)
                .ok()
                .filter(|&s| s <= 1 && s != h.slot)
                .ok_or(E_INVAL)?;
            // SAFETY: see `STAGE`.
            if unsafe { (&raw const STAGE).as_ref() }.is_some_and(Option::is_some) {
                return Err(E_EXIST);
            }
            let seq = on_disk(None, |io| {
                let (st, w) = record(io)?;
                if w.trial != NONE {
                    return Err(E_EXIST);
                }
                // R06: the whole slot again, immediately before the switch.
                let at = SLOTS[usize::from(s)];
                let v = update::verify(|l, b| io(Io::Read(at + l, b)).is_ok()).map_err(|e| {
                    log!("update: slot {} does not verify: {e}", letter(s));
                    E_INVAL
                })?;
                fault("state");
                let seq = write(&st, &update::activate(&w, s, v.stamp), io).map_err(|e| {
                    log!("update: activation of slot {} failed: {e}", letter(s));
                    E_IO
                })?;
                fault("state-flushed");
                Ok(seq)
            })?;
            log!(
                "update: slot {} is the trial, record sequence {seq}",
                letter(s)
            );
            Ok(0)
        }
        update::CONFIRM => match confirm_trial(&h) {
            Ok(seq) => {
                log!(
                    "update: slot {} confirmed, record sequence {seq}",
                    letter(h.slot)
                );
                Ok(0)
            }
            Err((code, e)) => {
                log!("update: slot {} not confirmed: {e}", letter(h.slot));
                Err(code)
            }
        },
        _ => Err(E_INVAL),
    }
}

fn slot_status(s: usize, io: Disk) -> Result<update::SlotStatus, i64> {
    update::slot_status(SLOTS[s], &mut |r| io(r)).ok_or(E_IO)
}

/// Call 56's line for slot `s`, 0 or 1 (GUI29): reads the record and that slot, writes nothing.
/// `E_NOENT` only without a hand-over; a disk that fails or is refused is `E_IO`.
pub fn slot_line(s: u8) -> Result<alloc::vec::Vec<u8>, i64> {
    let h = handover().ok_or(E_NOENT)?;
    on_disk(None, |io| {
        let (_, w) = record(io)?;
        let slot = slot_status(usize::from(s), io)?;
        Ok(update::slot_line(&w, h.slot, s, &slot))
    })
    .map_err(|e| if e == E_NOENT { E_IO } else { e })
}

/// `boot_slot(STATUS)`: the status block of `klib::update::status`.
pub fn status() -> Result<[u8; update::STATUS_LEN], i64> {
    let h = handover().ok_or(E_NOENT)?;
    on_disk(None, |io| {
        let (_, w) = record(io)?;
        let slots = [slot_status(0, io)?, slot_status(1, io)?];
        Ok(update::status(Some(&w), h.slot, h.trial, &slots))
    })
}
