//! The USB input process of the modern profile (#761, docs/P7-USB-Runtime.md "Input process"):
//! what a keyboard's or mouse's report means is worked out in `tools/drivers/input.rs`, not
//! here. `usb` keeps the controller and hands over one report at a time; the process runs until
//! it answers, so no report or answer waits in a queue and none outlives its device.
//!
//! The process has no device grant and few system calls. When it crashes, hangs or answers
//! nonsense it is ended, the keys and buttons the desk holds for it are released from the
//! kernel's own record, and the next report starts another one, `STARTS` times in a boot.
use super::service::{self, Inst, Service};
use super::*;
use klib::hid::{Held, Kind as Hid};
use klib::hidchan::{Answer, Budget, Op, REPORT, Request};
use klib::usb::mouse::Mouse;

#[cfg(input_driver)]
static IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/input.elf"));
#[cfg(not(input_driver))]
static IMAGE: &[u8] = &[];
static SERVICE: Service = Service {
    image: IMAGE,
    name: "usb-input",
    label: "the USB input process",
    drive: false,
};

/// Processes started per boot, as many as the controller's own starts.
const STARTS: u32 = 4;
/// Between attempts to start a process while there is no slot or memory for one.
const RETRY_MS: i64 = 1000;

/// An attached keyboard or mouse.
struct Source {
    id: u32,
    kind: Hid,
    layout: Mouse,
    /// What the desk was told is down.
    held: Held,
    buttons: u8,
    /// When the held key repeats, in `now_ms`.
    due: i64,
}

#[derive(Default)]
pub(super) struct Driver {
    inst: Option<Inst>,
    starts: u32,
    /// When a failed start is retried, in `now_ms`; 0 when the last one did not fail.
    retry: i64,
    /// The running process's time.
    budget: Budget,
    stopping: bool,
    sources: Vec<Source>,
    last: u32,
}

/// Milliseconds of the HPET, the clock for key repeat: it runs while interrupts are off too,
/// unlike the tick count.
fn now_ms() -> i64 {
    crate::timer::us_since(0) / 1000
}

/// Whether `slot` holds the process. The scheduler never picks it: only a report runs it.
pub(super) fn is(k: &Kernel, slot: usize) -> bool {
    k.input.inst.is_some_and(|i| i.is(k, slot))
}

/// Whether the process is on the CPU: its ticks skip the desk, whose disk work would use up
/// its time.
pub(super) fn runs(k: &Kernel) -> bool {
    is(k, k.current)
}

/// Whether call `nr` is refused to the running process: it may only end, log, use its two
/// channels and get memory.
pub(super) fn refuses(k: &Kernel, nr: u64) -> bool {
    runs(k)
        && !matches!(
            nr,
            EXIT | DEBUG_WRITE | CHANNEL_SEND | CHANNEL_RECV | MAP_ANON | UNMAP
        )
}

/// The running process, started if there is none and one may still start.
fn serving(k: &mut Kernel) -> Option<Inst> {
    let d = &k.input;
    if d.inst.is_some() || d.stopping || d.starts >= STARTS {
        return d.inst;
    }
    let arg = match crate::usb::FAULT {
        Some("input-loop") => "input-loop",
        Some(f) if f.starts_with("input-") && d.starts == 0 => f,
        _ => "",
    };
    // Below the NVMe driver's and the start-up sound's pids.
    let pid = handle::TAGS - 32 - d.starts;
    let now = now_ms();
    if d.retry > now {
        return None;
    }
    let made = service::free_slot(k).and_then(|slot| service::start(k, &SERVICE, slot, pid, arg));
    match made {
        Ok(i) => {
            k.input.inst = Some(i);
            k.input.starts += 1;
            k.input.retry = 0;
            k.input.budget = Budget::default();
            log!("usb input: proc {pid} serves, start {}", k.input.starts);
        }
        Err(e) => {
            if core::mem::replace(&mut k.input.retry, now + RETRY_MS) == 0 {
                log!("usb input: not started: {e}; retried with later reports");
                crate::usb::tell(&format!("Input process not started: {e}"));
            }
        }
    }
    k.input.inst
}

/// Tells the desk that everything `s` held is up; returns how many codes and buttons.
fn release(s: &mut Source) -> usize {
    s.due = i64::MAX;
    let codes = s.held.release();
    let held = codes.iter().filter(|&&b| b != 0xE0).count() + usize::from(s.buttons != 0);
    if !codes.is_empty() {
        window::usb_detach(s.id.into(), &codes);
    }
    if core::mem::take(&mut s.buttons) != 0 {
        window::usb_mouse_detach((s.id.into(), 0));
    }
    held
}

/// Ends the process for `why`, if it still runs, and releases what it held on the desk.
fn lost(k: &mut Kernel, why: &str) {
    let Some(i) = k.input.inst.take() else { return };
    i.cancel(k);
    i.close(k);
    let held: usize = k.input.sources.iter_mut().map(release).sum();
    log!("usb input: proc {} lost: {why}; released {held}", i.pid);
    if k.input.starts >= STARTS && !k.input.stopping {
        log!("usb input: not restarted: {STARTS} starts; USB keyboards and mice stay off");
        crate::usb::tell("Off: its process ended too often");
    }
}

/// Asks the process about source `at` and gives the desk its answer.
fn ask(k: &mut Kernel, at: usize, op: Op, report: &[u8]) {
    let Some(s) = k.input.sources.get(at) else {
        return;
    };
    let n = report.len().min(REPORT);
    let mut request = Request {
        op,
        kind: s.kind,
        source: s.id,
        typematic: crate::kbd::typematic(), // the settings' repeat (GUI37)
        now: now_ms(),
        layout: s.layout,
        len: u8::try_from(n).unwrap_or_default(),
        report: [0; REPORT],
    };
    request.report[..n].copy_from_slice(&report[..n]);
    let Some(i) = serving(k) else { return };
    // An answer to nothing must not pass for this request's.
    if !matches!(k.chans.peek(i.ans), Ok(None)) || !i.send(k, &request.encode()) {
        return lost(k, "it ended or sent an answer to nothing");
    }
    let now = service::now_us();
    let left = k.input.budget.left(now);
    let answered = left > 0 && i.wait(now.saturating_add(left));
    let k = state();
    k.input.budget.spend(service::now_us());
    if !answered {
        let why = if i.live(k) { "no answer" } else { "it ended" };
        return lost(k, why);
    }
    let m = k.chans.pop(i.ans);
    let Some(answer) = Answer::decode(request.kind, &m) else {
        return lost(k, "malformed answer");
    };
    let Some(s) = k.input.sources.get_mut(at) else {
        return;
    };
    match answer {
        Answer::Keys { due, bytes } => {
            s.due = due;
            for b in bytes {
                s.held.feed(b);
                window::usb_key(s.id.into(), b);
            }
        }
        Answer::Pointer {
            dx,
            dy,
            dz,
            buttons,
        } => {
            s.buttons = buttons;
            window::usb_pointer(
                (s.id.into(), 0),
                dx.into(),
                dy.into(),
                buttons.into(),
                dz.into(),
            );
        }
    }
}

fn find(k: &Kernel, id: u32) -> Option<usize> {
    k.input.sources.iter().position(|s| s.id == id)
}

/// A new keyboard, or a mouse with reports of `layout`; its number, which no later one gets.
pub fn attach(kind: Hid, layout: Mouse) -> u32 {
    let k = state();
    k.input.last += 1;
    let id = k.input.last;
    k.input.sources.push(Source {
        id,
        kind,
        layout,
        held: Held::default(),
        buttons: 0,
        due: i64::MAX,
    });
    serving(k);
    id
}

/// A report of device `id`. One that is too short, or not the mouse's motion, is dropped.
pub fn report(id: u32, report: &[u8]) {
    let k = state();
    let Some(at) = find(k, id) else { return };
    let s = &k.input.sources[at];
    let whole = match s.kind {
        Hid::Keyboard => report.len() >= 8,
        Hid::Mouse => s.layout.packet(report).is_some(),
    };
    if whole {
        ask(k, at, Op::Report, report);
    }
}

/// Device `id` is gone: the desk drops what it held (GUI10).
pub fn detach(id: u32) {
    let k = state();
    let Some(at) = find(k, id) else { return };
    let keyboard = k.input.sources[at].kind == Hid::Keyboard;
    if keyboard && k.input.inst.is_some() {
        ask(k, at, Op::Detach, &[]);
    }
    // After the last answer, whatever it pressed. Also without a key down: the departing
    // keyboard cancels a preview.
    let mut s = state().input.sources.swap_remove(at);
    if release(&mut s) == 0 && keyboard {
        window::usb_detach(id.into(), &[]);
    }
}

/// Between slices: the repeats that are due. A process that something else ended is noticed
/// here, so its keys do not wait for the next report.
pub fn poll() {
    let k = state();
    if k.input.inst.is_some_and(|i| !i.live(k)) {
        lost(k, "it ended");
    }
    let now = now_ms();
    for at in 0..state().input.sources.len() {
        let k = state();
        if k.input.sources.get(at).is_some_and(|s| now >= s.due) {
            ask(k, at, Op::Poll, &[]);
        }
    }
}

/// The scheduler found nothing to run: the process must not outlive the session. False when
/// there is none.
pub(super) fn stop(k: &mut Kernel) -> bool {
    k.input.stopping = true;
    let runs = k.input.inst.is_some();
    lost(k, "the session ended");
    runs
}
