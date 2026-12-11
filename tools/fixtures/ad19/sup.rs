//! The AD19 supervisor fixture of `test_ad19_stage.py` (U5, #310, docs/AD19-Update.md "The two
//! calls"), image 0 of `/Modern/Run.TXT`, built with the update public key in `AD19_UPDATE_KEY`
//! (130 hex digits, an uncompressed P-256 point). Its argument picks what it does:
//! - `stage`: reads the candidate `Upd.MAN`, `Upd.SIG`, `Upd.KER` and `Upd.IMG` from the file
//!   service, checks the signature with `tls::verify_p256` over the exact manifest bytes it then
//!   passes to `BEGIN`, checks the refusals, stages slot B (once aborted, once with a changed
//!   byte, once whole) and activates it;
//! - `candidate`: the candidate's own supervisor. On a trial boot it checks the refusals of a
//!   pending trial and confirms; otherwise it checks that it runs as the active, confirmed slot.
//!
//! Each row reports `test ad19.<row> pass|fail` to the debug log, and `ad19 status ...` lines
//! show the `STATUS` block.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use alloc::vec::Vec;
use tos::*;

const KEY_HEX: &str = env!("AD19_UPDATE_KEY");
const B: u64 = 1;

fn key() -> Vec<u8> {
    let h = KEY_HEX.as_bytes();
    let d = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
    h.chunks(2).map(|p| d(p[0]) << 4 | d(p[1])).collect()
}

/// The results of a row's checks; the first false one is named in the verdict.
struct Row(&'static str, Vec<bool>);

impl Row {
    fn eq(&mut self, got: i64, want: i64) {
        if got != want {
            debug(format!("ad19 {} check {}: got {got}, want {want}", self.0, self.1.len()).as_bytes());
        }
        self.1.push(got == want);
    }

    fn done(self) -> bool {
        let ok = self.1.iter().all(|&x| x);
        let v = if ok { "pass" } else { "fail" };
        debug(format!("test ad19.{} {v}", self.0).as_bytes());
        ok
    }
}

/// `STATUS` decoded: booted slot, trial flag, the record's active, trial, tries and confirmed
/// bits, and per slot whether its header is valid and its version.
struct Status {
    booted: u8,
    trial_boot: bool,
    active: u8,
    trial: u8,
    tries: u8,
    confirmed: u8,
    valid: [bool; 2],
    version: [Vec<u8>; 2],
}

fn status() -> Option<Status> {
    let mut b = [0u8; STATUS_LEN];
    if boot_slot(SLOT_STATUS, 0, &mut b) != STATUS_LEN as i64 {
        return None;
    }
    let slot = |at: usize| (b[at] == 1, b[at + 16..at + 16 + usize::from(b[at + 1]).min(64)].to_vec());
    let (a, bb) = (slot(520), slot(600));
    let s = Status {
        booted: b[512],
        trial_boot: b[513] == 1,
        active: b[16],
        trial: b[17],
        tries: b[18],
        confirmed: b[19],
        valid: [a.0, bb.0],
        version: [a.1, bb.1],
    };
    debug(
        format!(
            "ad19 status booted {} trial_boot {} active {} trial {} tries {} confirmed {} A {} {} B {} {}",
            s.booted,
            s.trial_boot,
            s.active,
            s.trial,
            s.tries,
            s.confirmed,
            s.valid[0],
            core::str::from_utf8(&s.version[0]).unwrap_or("?"),
            s.valid[1],
            core::str::from_utf8(&s.version[1]).unwrap_or("?"),
        )
        .as_bytes(),
    );
    Some(s)
}

/// `BEGIN`'s bytes for `m` and `sig`.
fn begin(m: &[u8], sig: &[u8]) -> Vec<u8> {
    [&(m.len() as u32).to_le_bytes()[..], &(sig.len() as u32).to_le_bytes(), m, sig].concat()
}

/// Streams `Upd.KER` and then `Upd.IMG` to `DATA` in pieces of at most `READ_MAX`, the byte at
/// `flip` changed when given; the first error.
fn feed(flip: Option<usize>, stop_after: Option<usize>) -> i64 {
    let mut buf = alloc::vec![0u8; READ_MAX];
    let mut at = 0usize;
    let mut pieces = 0;
    for name in [&b"Upd.KER"[..], b"Upd.IMG"] {
        let Ok(h) = open(name, OPEN_READ) else {
            return E_NOENT;
        };
        let mut off = 0u64;
        loop {
            let n = read_at(h, off, &mut buf);
            if n <= 0 {
                close(h);
                if n < 0 {
                    return n;
                }
                break;
            }
            let n = n as usize;
            if let Some(f) = flip.filter(|f| (at..at + n).contains(f)) {
                buf[f - at] ^= 1;
            }
            let r = update_stage(STAGE_DATA, &buf[..n]);
            if r != 0 {
                close(h);
                return r;
            }
            off += n as u64;
            at += n;
            pieces += 1;
            if stop_after == Some(pieces) {
                close(h);
                return 0;
            }
        }
    }
    0
}

fn stage() -> bool {
    let (Ok(m), Ok(sig)) = (read_file(b"Upd.MAN", 4096), read_file(b"Upd.SIG", 72)) else {
        debug(b"ad19 the candidate files are missing");
        return false;
    };
    let mut st = [0u8; STATUS_LEN];
    let s = status();
    let mut r = Row("refuse", Vec::new());
    r.1.push(s.as_ref().is_some_and(|s| s.booted == 0 && !s.trial_boot && s.valid == [true, false]));
    r.eq(boot_slot(SLOT_CONFIRM, 0, &mut st), E_INVAL);
    r.eq(boot_slot(SLOT_ACTIVATE, 0, &mut st), E_INVAL);
    r.eq(boot_slot(SLOT_ACTIVATE, B, &mut st), E_INVAL);
    r.eq(boot_slot(SLOT_ACTIVATE, 5, &mut st), E_INVAL);
    r.eq(boot_slot(9, 0, &mut st), E_INVAL);
    r.eq(boot_slot(SLOT_STATUS, 0, &mut st[..100]), E_LIMIT);
    r.eq(update_stage(STAGE_DATA, &[0; 16]), E_INVAL);
    r.eq(update_stage(STAGE_END, &[]), E_INVAL);
    r.eq(update_stage(STAGE_ABORT, &[]), E_INVAL);
    r.eq(update_stage(9, &[]), E_INVAL);
    r.eq(update_stage(STAGE_DATA, &alloc::vec![0; READ_MAX + 1]), E_LIMIT);
    let other_abi = core::str::from_utf8(&m).unwrap_or("").replace("abi 1\n", "abi 2\n");
    r.eq(update_stage(STAGE_BEGIN, &begin(other_abi.as_bytes(), &sig)), E_INVAL);
    let mut short = begin(&m, &sig);
    short.pop();
    r.eq(update_stage(STAGE_BEGIN, &short), E_INVAL);
    r.eq(update_stage(STAGE_BEGIN, &begin(&m, &[0; 73])), E_LIMIT);
    let mut ok = r.done();

    let mut r = Row("signature", Vec::new());
    let mut forged = m.clone();
    forged[20] ^= 1;
    r.1.push(tls::verify_p256(&key(), &m, &sig));
    r.1.push(!tls::verify_p256(&key(), &forged, &sig));
    ok &= r.done();
    if !ok {
        return false;
    }

    // Aborted, then a byte changed in transit, then whole: only the last leaves a header.
    let mut r = Row("abort", Vec::new());
    r.eq(update_stage(STAGE_BEGIN, &begin(&m, &sig)), 0);
    r.eq(update_stage(STAGE_BEGIN, &begin(&m, &sig)), E_INVAL);
    r.eq(boot_slot(SLOT_ACTIVATE, B, &mut st), E_EXIST);
    r.eq(feed(None, Some(2)), 0);
    r.eq(update_stage(STAGE_ABORT, &[]), 0);
    r.1.push(status().is_some_and(|s| !s.valid[1]));
    ok &= r.done();
    let mut r = Row("digest", Vec::new());
    r.eq(update_stage(STAGE_BEGIN, &begin(&m, &sig)), 0);
    r.eq(feed(Some(100_000), None), 0);
    r.eq(update_stage(STAGE_END, &[]), E_INVAL);
    r.1.push(status().is_some_and(|s| !s.valid[1]));
    r.eq(boot_slot(SLOT_ACTIVATE, B, &mut st), E_INVAL);
    ok &= r.done();
    let mut r = Row("stage", Vec::new());
    r.eq(update_stage(STAGE_BEGIN, &begin(&m, &sig)), 0);
    r.eq(feed(None, None), 0);
    r.eq(update_stage(STAGE_END, &[]), 0);
    r.1.push(status().is_some_and(|s| s.valid == [true, true] && s.version[1] == b"u5-candidate"));
    ok &= r.done();
    let mut r = Row("activate", Vec::new());
    r.eq(boot_slot(SLOT_ACTIVATE, B, &mut st), 0);
    r.eq(boot_slot(SLOT_ACTIVATE, B, &mut st), E_EXIST);
    r.eq(update_stage(STAGE_BEGIN, &begin(&m, &sig)), E_EXIST);
    r.1.push(status().is_some_and(|s| (s.active, s.trial, s.tries, s.confirmed) == (0, 1, 2, 1)));
    ok &= r.done();
    ok
}

fn candidate() -> bool {
    debug(b"ad19 candidate running");
    let mut st = [0u8; STATUS_LEN];
    let Some(s) = status() else {
        return Row("status", alloc::vec![false]).done();
    };
    if s.trial_boot {
        let mut r = Row("confirm", Vec::new());
        r.1.push(s.booted == 1 && (s.active, s.trial, s.tries) == (0, 1, 1));
        let m = read_file(b"Upd.MAN", 4096).unwrap_or_default();
        r.eq(update_stage(STAGE_BEGIN, &begin(&m, &[])), E_EXIST);
        r.eq(boot_slot(SLOT_ACTIVATE, 0, &mut st), E_EXIST);
        r.eq(boot_slot(SLOT_CONFIRM, 0, &mut st), 0);
        r.eq(boot_slot(SLOT_CONFIRM, 0, &mut st), E_INVAL);
        r.1.push(status().is_some_and(|s| (s.active, s.trial, s.confirmed) == (1, 0xFF, 3)));
        r.done()
    } else {
        let mut r = Row("kept", Vec::new());
        r.1.push(s.booted == 1 && (s.active, s.trial, s.confirmed) == (1, 0xFF, 3));
        r.1.push(s.version[0] == b"installed" && s.version[1] == b"u5-candidate");
        r.eq(boot_slot(SLOT_CONFIRM, 0, &mut st), E_INVAL);
        r.done()
    }
}

fn main() -> u32 {
    let ok = match args().next() {
        Some(b"stage") => stage(),
        Some(b"candidate") => candidate(),
        _ => false,
    };
    debug(if ok { b"ad19 done ok" } else { b"ad19 done bad" });
    u32::from(!ok)
}
