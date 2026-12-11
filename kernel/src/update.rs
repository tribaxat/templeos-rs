//! AD19 in the running kernel (docs/AD19-Update.md "Hand-over to the kernel"): what the boot
//! selector handed over, and the confirmation of a trial boot, the one write the kernel makes
//! to the boot-state record. A boot without the hand-over, and a boot that is not a trial,
//! never write it.
use crate::{log, nvme};
use klib::update::{self, Handover};

/// Set by `main` before any task runs.
static mut HANDOVER: Option<Handover> = None;

pub fn set(h: Option<Handover>) {
    // SAFETY: called once by `main` before tasks run.
    unsafe { (&raw mut HANDOVER).write(h) };
}

pub fn handover() -> Option<Handover> {
    // SAFETY: written once before tasks run, only read afterwards.
    unsafe { (&raw const HANDOVER).read() }
}

/// Confirms this boot's trial: reads both record copies of the hand-over's disk and, if the
/// winner still names the booted slot as the trial with the booted stamp, writes the record
/// that makes it active and confirmed. The compatibility profile calls it once `StartOS.HC`
/// has run; the modern profile's supervisor will through call 38 (U5). On CPU0.
pub fn confirm() {
    let Some(h) = handover().filter(|h| h.trial) else {
        return;
    };
    let letter = if h.slot == 0 { 'A' } else { 'B' };
    let done = crate::api::dsk::locked(|| {
        nvme::update_io(&h.disk, |io| {
            let st = update::read_state(&mut |r| io(r)).ok_or("the record cannot be read")?;
            let w = st.winner.ok_or("there is no valid record")?.1;
            let r = update::confirm(&w, h.slot, h.stamp)
                .ok_or("the record no longer names this boot as the trial")?;
            if !update::write_record(&st, &r, &mut |q| io(q)) {
                return Err("the record write failed");
            }
            st.next_seq.ok_or("the record is terminal")
        })
        .and_then(|r| r)
    });
    match done {
        Ok(seq) => log!("update: slot {letter} confirmed, record sequence {seq}"),
        Err(e) => log!("update: slot {letter} not confirmed: {e}"),
    }
}
