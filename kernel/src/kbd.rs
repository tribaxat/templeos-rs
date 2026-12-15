//! The PS/2 keyboard and the task messages that carry its keys. Only this module touches
//! ports 0x60 and 0x64.
//! Originals: `Kernel/SerialDev/Keyboard.HC` (`KbdInit`, `KbdPktRead`, `KbdHndlr`,
//! `KbdMsgsQue`), `Mouse.HC:313-354` (`KbdMsHndlr`, `KbdMsInit`), `Message.HC` (`ScanMsg`,
//! `GetMsg`, `GetKey`, `GetChar`, `GetS`) and `Kernel/Job.HC:119` (`TaskMsg`).
//!
//! Left out until their users exist: macro recording, and `JobsHndlr` inside `ScanMsg`.
//! The mouse is `ms`; the `<CTRL-ALT-...>` keys are dispatched here.
use crate::{console, cpu, log, mem, ms, task, timer};
use core::arch::x86_64::_rdtsc;
use core::mem::{size_of, zeroed};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use klib::hc::*;
use klib::hid::Keyboard;
use klib::kbd::{INPUT_RING, InputRing, Src, kbd_build_sc, scan_code2char};
use klib::que::{bt, fifo_i64, fifo_u8, lbtr, lbts, que_ins, que_rem};
use x86_64::instructions::interrupts::without_interrupts;
use x86_64::instructions::port::Port;

/// The keyboard's and the mouse's interrupt vectors: the original's (`KInts.HC:216`), in both
/// profiles.
pub const KBD_VECTOR: u8 = 0x21;
pub const MOUSE_VECTOR: u8 = 0x2C;
/// The IOAPIC routes `apic::init` takes for them: IRQ 1 and IRQ 12.
pub const PS2_ROUTES: [(u8, u8); 2] = [(1, KBD_VECTOR), (12, MOUSE_VECTOR)];

/// The generated class is packed; the wrapper aligns it for the bit operations.
#[repr(C, align(8))]
pub struct Kbd(pub CKbdStateGlbls);
/// `kbd`: HolyC code reads the scan code and the bit map of keys that are down.
// SAFETY: all-zero bytes are a valid `CKbdStateGlbls`.
pub static mut KBD: Kbd = Kbd(unsafe { zeroed() });
/// `sys_focus_task`: the task that gets the keys.
pub static mut SYS_FOCUS_TASK: *mut CTask = null_mut();
/// The last byte and scan code seen by the interrupt (`KbdPktRead`) and by the task
/// level (`KbdHndlr`); the two decode the same bytes at different times.
static mut IRQ_LAST: (u8, i64) = (0, 0);
static mut TASK_LAST_RAW: u8 = 0;

#[cfg(dev_debugkey_trace)]
pub(crate) unsafe fn trace_state() -> [i64; 5] {
    // SAFETY: trace caller masks IRQs; these are initialized keyboard records.
    unsafe {
        [
            KBD.0.scan_code,
            IRQ_LAST.1,
            TASK_LAST_RAW as i64,
            fifo_u8::cnt(KBD.0.fifo2),
            fifo_i64::cnt(KBD.0.scan_code_fifo),
        ]
    }
}

/// Whether the FADT reports an i8042. Without one no port of the controller is touched.
static PS2: AtomicBool = AtomicBool::new(true);

fn ps2() -> bool {
    PS2.load(Ordering::Relaxed)
}

fn status() -> u8 {
    // SAFETY: reading the controller's status register changes nothing.
    unsafe { Port::new(KBD_CTRL as u16).read() }
}

fn data() -> u8 {
    // SAFETY: reading the data port takes the byte the controller offers.
    unsafe { Port::new(KBD_PORT as u16).read() }
}

/// `KbdCmdSend` (`Keyboard.HC:22`): writes when the controller can take a byte, for at
/// most an eighth of a second. The original throws on a time-out; its callers catch it.
pub(crate) fn cmd_send(port: i64, val: u8) -> Result<(), ()> {
    if !ps2() {
        return Err(());
    }
    let end = timer::hpet_after(125_000);
    while timer::hpet() < end {
        if status() & 2 == 0 {
            // SAFETY: the controller's input buffer is empty, so it takes the byte.
            unsafe { Port::new(port as u16).write(val) };
            return Ok(());
        }
    }
    Err(())
}

/// `KbdCmdRead` (`Keyboard.HC:34`).
pub(crate) fn cmd_read() -> Result<u8, ()> {
    if !ps2() {
        return Err(());
    }
    let end = timer::hpet_after(125_000);
    while timer::hpet() < end {
        if status() & 1 != 0 {
            return Ok(data());
        }
    }
    Err(())
}

/// `KbdCmdFlush` (`Keyboard.HC:43`): throws away what arrives in 30 ms.
pub(crate) fn cmd_flush() {
    if !ps2() {
        return;
    }
    let end = timer::hpet_after(30_000);
    while timer::hpet() < end {
        data();
    }
}

/// Disabling the keyboard clock does not drain a scan byte already buffered.
/// All intervening keys share the mouse reply's original timeout.
fn mouse_reply() -> Option<u8> {
    let end = timer::hpet_after(125_000);
    input(|ring| {
        ring.mouse_reply(|| {
            while timer::hpet() < end {
                let st = status();
                if st & 1 != 0 {
                    return Some((st, data()));
                }
            }
            None
        })
    })
}

/// The modern profile's set-up (AD11, docs/AD11-Windows.md): the keyboard and the mouse
/// enabled with their interrupts on, which `modern_irq` takes into a ring (GUI12, I107); translation to
/// scan code set 1 on, the mouse reporting 4-byte IntelliMouse packets with the wheel when it
/// gives id 3, or 3-byte packets after id 0 or a confirmed reset (GUI9).
/// `None` without a controller or when a step is not acknowledged, else whether the wheel is on.
pub fn modern_init(ps2: bool) -> Option<bool> {
    PS2.store(ps2, Ordering::Relaxed);
    let acked = || cmd_read() == Ok(0xFA);
    let set_up = || -> Result<bool, ()> {
        cmd_send(KBD_CTRL, 0xAD)?; // both ports off while the controller is set up
        cmd_send(KBD_CTRL, 0xA7)?;
        cmd_flush();
        cmd_send(KBD_CTRL, 0x20)?;
        let cfg = cmd_read()?;
        cmd_send(KBD_CTRL, 0x60)?;
        // Both interrupts (bits 0 and 1), both clocks running (4 and 5), translation (6).
        cmd_send(KBD_PORT, cfg & !0x30 | 0x43)?;
        cmd_send(KBD_CTRL, 0xAE)?;
        cmd_send(KBD_CTRL, 0xA8)?;
        cmd_send(KBD_PORT, 0xF0)?; // scan code set 2, which the controller translates
        let mut ok = acked();
        cmd_send(KBD_PORT, 0x02)?;
        ok &= acked();
        if !ok {
            return Err(());
        }
        // Keep scan codes out of the mouse replies (Mouse.HC:131,171).
        cmd_send(KBD_CTRL, 0xAD)?;
        let wheel = klib::kbd::mouse_setup(
            |b| {
                cmd_send(KBD_CTRL, 0xD4).ok()?;
                cmd_send(KBD_PORT, b).ok()
            },
            || {
                let reply = mouse_reply()?;
                #[cfg(debug_assertions)]
                if reply == 3 && option_env!("KERNEL_FAULT") == Some("mouse_id") {
                    log!("PS/2 test: dropped wheel id");
                    return None;
                }
                Some(reply)
            },
        );
        cmd_send(KBD_CTRL, 0xAE)?;
        wheel.ok_or(())
    };
    // A controller that failed its set-up is left alone: nothing polls it.
    let wheel = if ps2 { set_up().ok() } else { None };
    input(|ring| ring.finish_setup(wheel));
    PS2.store(wheel.is_some(), Ordering::Relaxed);
    wheel
}

/// The modern profile's bytes not yet handed on (GUI12).
static mut INPUT: InputRing = InputRing::new();

fn input<T>(f: impl FnOnce(&mut InputRing) -> T) -> T {
    let ring = &raw mut INPUT;
    // SAFETY: one core, and every user runs with interrupts off (initial setup, the PS/2
    // interrupt, the tick and the supervisor's `busy`). No caller re-enters while `f` runs.
    f(unsafe { &mut *ring })
}

/// The modern profile's PS/2 interrupt, also run by each tick in case an edge was missed: moves
/// every byte the controller holds into the ring, each with whether it came from the mouse.
/// Bounded, so a controller that never empties cannot hold the core.
pub fn modern_irq() {
    if !ps2() {
        return;
    }
    for _ in 0..INPUT_RING {
        let st = status();
        if st & 1 == 0 {
            return;
        }
        input(|r| r.push(st & 0x20 != 0, data()));
    }
}

/// The oldest byte the interrupt took in the modern profile, and where it came from.
pub fn modern_take() -> Option<(Src, u8)> {
    input(InputRing::pop)
}

/// How many bytes wait in the ring, and how many a full ring dropped.
pub fn modern_input() -> (usize, u64) {
    input(|r| (r.len(), r.dropped))
}

/// `KbdLEDsSet` (`Keyboard.HC:50`).
fn leds_set(sc: i64) {
    let lock = |flag, bit| ((sc & flag != 0) as u8) << bit;
    let v = lock(SCF_SCROLL, 0) | lock(SCF_NUM, 1) | lock(SCF_CAPS, 2);
    let _ = cmd_send(KBD_PORT, 0xED).and_then(|()| cmd_send(KBD_PORT, v));
}

/// `KbdMsInit` and `KbdInit` (`Mouse.HC:348`, `Keyboard.HC:372`) for the keyboard. The
/// interrupt arrives through the IOAPIC, which `apic::init` has set up.
pub fn init(ps2: bool) {
    PS2.store(ps2, Ordering::Relaxed);
    let heap = mem::adam_heaps().1;
    // SAFETY: runs once, before the interrupt handler is installed.
    unsafe {
        let kbd = &raw mut KBD.0;
        kbd.write(zeroed());
        (*kbd).fifo = mem::must(fifo_u8::new(8, heap));
        (*kbd).fifo2 = mem::must(fifo_u8::new(0x1000, heap));
        (*kbd).scan_code_fifo = mem::must(fifo_i64::new(0x1000, heap));
    }
    cmd_flush();
    let set_up = || {
        cmd_send(KBD_CTRL, 0xA7)?; // disable the mouse
        cmd_send(KBD_CTRL, 0xAE)?; // enable the keyboard
        // The original inherits the controller's set-up from the BIOS. UEFI firmware may
        // leave it otherwise, so the interrupt and the translation to scan code set 1
        // are switched on here and the keyboard's clock is released.
        cmd_send(KBD_CTRL, 0x20)?;
        let cfg = cmd_read()?;
        cmd_send(KBD_CTRL, 0x60)?;
        cmd_send(KBD_PORT, cfg & !0x10 | 0x41)?;
        cmd_send(KBD_PORT, 0xF0)?; // scan code set 2, which the controller translates
        cmd_send(KBD_PORT, 0x02)
    };
    if !ps2 {
        log!("keyboard: no PS/2 controller; USB input only");
    } else if set_up().is_err() {
        cmd_flush();
    }
    leds_set(0);
    cpu::set_handler(KBD_VECTOR, irq_kbd);
    cpu::set_handler(MOUSE_VECTOR, irq_ms);
}

/// `IRQKbd` (`Keyboard.HC:359`).
fn irq_kbd() {
    // SAFETY: only this handler and `init` write the flag.
    unsafe { (&raw mut KBD.0.irqs_working).write(1) };
    pkt_read(true);
}

/// `KbdPktRead` (`Keyboard.HC:339`): takes one byte from the controller. A byte goes on to
/// the task level at once, except the prefix 0xE0, which waits for the byte it belongs to.
/// Called with interrupts off.
fn pkt_read(_in_irq: bool) {
    // SAFETY: interrupts are off, so nothing else uses the keyboard state or the FIFOs.
    unsafe {
        let kbd = &raw mut KBD.0;
        let tsc = _rdtsc() as i64;
        if tsc > (*kbd).timestamp + ((&raw const timer::CNTS.0.time_stamp_freq).read() >> 3) {
            fifo_u8::flush((*kbd).fifo); // a prefix that is an eighth of a second old
        }
        (*kbd).timestamp = tsc;
    }
    let raw = data();
    #[cfg(dev_debugkey_trace)]
    crate::debugkey_trace::record(
        if _in_irq {
            crate::debugkey_trace::Site::RawIrq
        } else {
            crate::debugkey_trace::Site::RawPoll
        },
        raw as i64,
        0,
        0,
    );
    inject(raw);
}

/// A USB boot keyboard: reports queued by the USB task, decoded by `usb_drain`.
struct UsbKbd {
    reports: [[u8; 8]; 16],
    head: usize,
    len: usize,
    detach: bool,
    kbd: Keyboard,
    held: u8,
    repeat_at: i64,
}

/// At most one per USB slot. The USB task inserts with interrupts off; the timer drains.
static mut USB_KBDS: [Option<UsbKbd>; 4] = [const { None }; 4];
/// The queues. Safety: callers hold interrupts off on CPU0, as every user does.
unsafe fn usb_kbds() -> &'static mut [Option<UsbKbd>; 4] {
    let p = &raw mut USB_KBDS;
    // SAFETY: the caller's guarantee above; no other reference is live.
    unsafe { &mut *p }
}
static USB_KBD_LIVE: AtomicBool = AtomicBool::new(false);
/// The last `KbdTypeMatic` byte; 0x2B is a PS/2 keyboard's default.
static TYPEMATIC: AtomicU8 = AtomicU8::new(0x2B);

/// The last typematic byte, of `KbdTypeMatic` or the modern settings (GUI37).
pub fn typematic() -> u8 {
    TYPEMATIC.load(Ordering::Relaxed)
}

/// A new USB keyboard's queue, or None when all are in use.
pub fn usb_attach() -> Option<usize> {
    without_interrupts(|| {
        // SAFETY: interrupts are off; the timer's drain is the only other user.
        let kbds = unsafe { usb_kbds() };
        let i = kbds.iter().position(Option::is_none)?;
        kbds[i] = Some(UsbKbd {
            reports: [[0; 8]; 16],
            head: 0,
            len: 0,
            detach: false,
            kbd: Keyboard::default(),
            held: 0,
            repeat_at: 0,
        });
        USB_KBD_LIVE.store(true, Ordering::Relaxed);
        Some(i)
    })
}

/// Queues one report. A boot report is the whole keyboard state, so when the queue is
/// full the newest report is replaced: a later state, releases included, is never lost.
pub fn usb_report(i: usize, report: &[u8; 8]) {
    without_interrupts(|| {
        // SAFETY: as in `usb_attach`.
        let Some(Some(k)) = (unsafe { usb_kbds() }).get_mut(i) else {
            return;
        };
        if k.len == k.reports.len() {
            k.reports[(k.head + k.len - 1) % k.reports.len()] = *report;
        } else {
            k.reports[(k.head + k.len) % k.reports.len()] = *report;
            k.len += 1;
        }
    })
}

/// The keyboard is gone: its queued reports are decoded, then every key it held is
/// released and the queue is freed. A flag, so a full queue cannot lose it.
pub fn usb_detach(i: usize) {
    without_interrupts(|| {
        // SAFETY: as in `usb_attach`.
        if let Some(Some(k)) = unsafe { usb_kbds() }.get_mut(i) {
            k.detach = true;
        }
    })
}

/// Called by the timer interrupt on CPU0 after each tick, with interrupts off and `rip`
/// where the tick stopped the task. USB keys go through `inject` here, in interrupt
/// context like IRQ 1, so `in_irq` <CTRL-ALT> keys break a task that never yields and
/// <CTRL-ALT-D> finds the interrupted address (`KeyDev.HC:138`).
pub extern "sysv64" fn usb_drain(rip: u64) {
    // An in-IRQ <CTRL-ALT> callback must not enable interrupts or yield, as with IRQ 1.
    // If one does, a nested tick skips; if one throws, `ms_hndlr` clears the flag.
    if !USB_KBD_LIVE.load(Ordering::Relaxed) || DRAINING.swap(true, Ordering::Acquire) {
        return;
    }
    drain(rip);
    DRAINING.store(false, Ordering::Release);
}

static DRAINING: AtomicBool = AtomicBool::new(false);

fn drain(rip: u64) {
    // SAFETY: interrupts are off on CPU0; the USB task only changes the queues with
    // interrupts off. `kbd::init` ran before any USB keyboard was attached.
    unsafe {
        let kbd = &raw mut KBD.0;
        let freq = (&raw const timer::CNTS.0.time_stamp_freq).read();
        if fifo_u8::cnt((*kbd).fifo) != 0 {
            // A PS/2 prefix waits for its second byte. One older than an eighth of a
            // second never gets it; drop it here, since no PS/2 byte may come to do so.
            if (_rdtsc() as i64) <= (*kbd).timestamp + (freq >> 3) {
                return;
            }
            fifo_u8::flush((*kbd).fifo);
            let last = &raw mut IRQ_LAST;
            (*last).0 = 0;
        }
        cpu::set_irq_rip(rip);
        let now = timer::jiffies();
        let (delay, period) = klib::hid::typematic(TYPEMATIC.load(Ordering::Relaxed));
        let mut live = false;
        for slot in usb_kbds().iter_mut() {
            let Some(k) = slot else { continue };
            let mut emit = |b| inject(b);
            for _ in 0..4 {
                if k.len == 0 {
                    break;
                }
                let report = k.reports[k.head];
                (k.head, k.len) = ((k.head + 1) % k.reports.len(), k.len - 1);
                let _ = k.kbd.report(&report, &mut emit); // eight bytes: cannot fail
                (*kbd).timestamp = _rdtsc() as i64;
                // Checked per report, so a key released and pressed again restarts the delay.
                if k.kbd.held() != k.held {
                    (k.held, k.repeat_at) = (k.kbd.held(), now + delay);
                }
            }
            if k.detach && k.len == 0 {
                k.kbd.release_all(&mut emit);
                *slot = None;
                continue;
            }
            live = true;
            if k.held != 0 && now >= k.repeat_at {
                k.kbd.repeat(&mut emit);
                (*kbd).timestamp = _rdtsc() as i64;
                k.repeat_at = now + period;
            }
        }
        USB_KBD_LIVE.store(live, Ordering::Relaxed);
    }
}

/// The rest of `KbdPktRead` for one byte, from the controller or from a USB keyboard:
/// the interrupt-level decode with its `in_irq` <CTRL-ALT> keys, then the prefix FIFO.
/// Called with interrupts off.
fn inject(raw: u8) {
    // SAFETY: interrupts are off, so nothing else uses the keyboard state or the FIFOs.
    unsafe {
        let kbd = &raw mut KBD.0;
        let (last, mut down) = (&raw mut IRQ_LAST, (*kbd).last_down_scan_code);
        kbd_build_sc(raw, &mut (*last).0, &mut (*last).1, &mut down);
        (*kbd).last_down_scan_code = down;
        ctrl_alt_key((*last).1, true);
        let waiting = fifo_u8::cnt((*kbd).fifo) != 0;
        fifo_u8::ins((*kbd).fifo, raw);
        if waiting || raw != 0xE0 {
            while let Some(b) = fifo_u8::rem((*kbd).fifo) {
                fifo_u8::ins((*kbd).fifo2, b);
            }
        }
    }
}

/// The <CTRL-ALT> part of `KbdBuildSC` (`Keyboard.HC:333`): Del asks the scheduler to
/// reboot; a letter runs its callback at the level (`in_irq`) it was registered for.
fn ctrl_alt_key(sc: i64, in_irq: bool) {
    if sc & SCF_CTRL == 0 || sc & SCF_ALT == 0 || sc & SCF_KEY_UP != 0 {
        return;
    }
    let key = sc & 255;
    if key == SC_DELETE && sc & SCF_SHIFT == 0 {
        // SAFETY: a bit of the flags the scheduler reads.
        unsafe { lbts(&raw mut crate::api::sys_ctrl_alt_flags, CTRL_ALT_DEL) };
        return;
    }
    let ch = match key {
        SC_ESC => b't',
        SC_TAB => b'n',
        k => scan_code2char(k),
    };
    if ch.is_ascii_lowercase() {
        crate::api::ctrl_alt_cb((ch - b'a') as usize, sc, in_irq);
    }
}

/// One step of `KbdHndlr` (`Keyboard.HC:389`): decodes a byte at task level.
fn build(raw: u8) {
    #[cfg(dev_debugkey_trace)]
    crate::debugkey_trace::record(crate::debugkey_trace::Site::BuildBefore, raw as i64, 0, 0);
    // SAFETY: the task-level state is used only by the task that polls the keyboard;
    // interrupts are off while the key that both levels write is copied in and out.
    let (set_leds, sc) = without_interrupts(|| unsafe {
        let kbd = &raw mut KBD.0;
        let (mut sc, mut down) = ((*kbd).scan_code, (*kbd).last_down_scan_code);
        let mut last = (&raw const TASK_LAST_RAW).read();
        let set_leds = kbd_build_sc(raw, &mut last, &mut sc, &mut down);
        (&raw mut TASK_LAST_RAW).write(last);
        ((*kbd).scan_code, (*kbd).last_down_scan_code) = (sc, down);
        (set_leds, sc)
    });
    #[cfg(dev_debugkey_trace)]
    crate::debugkey_trace::record(crate::debugkey_trace::Site::BuildAfter, raw as i64, sc, 0);
    ctrl_alt_key(sc, false);
    if set_leds {
        leds_set(sc);
    }
}

/// `KbdHndlr` (`Keyboard.HC:389`): turns the bytes of one key into a scan code in
/// `kbd.scan_code_fifo` and keeps the bit maps of the keys that are down.
fn hndlr() {
    // SAFETY: as in `build`; the FIFO that the interrupt fills is read with interrupts off.
    unsafe {
        let kbd = &raw mut KBD.0;
        let next = || without_interrupts(|| fifo_u8::rem((*kbd).fifo2));
        let Some(raw) = next() else { return };
        build(raw);
        if raw == 0xE0
            && let Some(raw) = next()
        {
            build(raw);
        }
        let sc = (*kbd).scan_code;
        if sc & SCF_NEW_KEY == 0 {
            return;
        }
        let sc = sc & !(SCF_NEW_KEY | SCF_NEW_KEY << 32);
        (*kbd).scan_code = sc;
        (*kbd).new_key_timestamp = (*kbd).timestamp;
        fifo_i64::ins((*kbd).scan_code_fifo, sc);
        (*kbd).cnt += 1;
        let (key, raw_key) = (sc & 0xFF, sc >> 32 & 0xFF);
        if sc & SCF_KEY_UP == 0 {
            (*kbd).last_down_scan_code = sc;
            lbts(&raw mut (*kbd).down_bitmap, key);
            lbts(&raw mut (*kbd).down_bitmap2, raw_key);
        } else {
            lbtr(&raw mut (*kbd).down_bitmap, key);
            lbtr(&raw mut (*kbd).down_bitmap2, raw_key);
        }
    }
}

/// Finish buffered keys before `Dbg2` clears task-level modifiers (KDbg.HC:551).
/// Otherwise Ctrl/Alt can be decoded before the reset and their queued d after it,
/// bypassing KbdBuildSC's Ctrl-Alt-letter suppression (Keyboard.HC:359-378).
pub fn debugger_reset() {
    loop {
        // SAFETY: the null guard handles entry before FIFO initialization. With
        // interrupts off, the empty check and scan-code reset cannot race an IRQ.
        if without_interrupts(|| unsafe {
            if KBD.0.fifo2.is_null() || fifo_u8::cnt(KBD.0.fifo2) == 0 {
                KBD.0.scan_code = 0;
                true
            } else {
                false
            }
        }) {
            break;
        }
        // hndlr can reach HolyC callbacks and LED commands. Leave them outside
        // this helper's interrupt-masking scope, preserving the caller's IF.
        // The original decodes these bytes in the command loop, whose `UserTaskCont`
        // (KTask.HC:383) reports a callback's throw and goes on; one escaping here
        // would skip `Fault2`'s restores and leave single-user mode on (#161).
        if crate::job::tried(hndlr) {
            task::put_except(true);
        }
    }
}

/// `IRQMsHard` (`Mouse.HC:96`).
fn irq_ms() {
    // SAFETY: plain stores into the mouse record and the keyboard flags.
    unsafe {
        crate::api::ms_hard.irqs_working = 1;
        if ms::install_in_progress() || !ms::installed() {
            KBD.0.rst = 1; // the controller's state is unknown; KbdMsHndlr starts over
            return;
        }
    }
    ms::pkt_read(data());
}

/// `KbdMsRst` (`Mouse.HC:303`).
pub fn ms_rst() {
    cmd_flush();
    // SAFETY: the FIFOs are emptied with interrupts off.
    without_interrupts(|| unsafe {
        let kbd = &raw mut KBD.0;
        fifo_u8::flush((*kbd).fifo2);
        fifo_i64::flush((*kbd).scan_code_fifo);
        (*kbd).scan_code = 0;
        (*kbd).rst = 0;
    });
    ms::flush();
}

/// Reads what the controller holds: a byte with the auxiliary bit is the mouse's.
fn read_pending(kbd_too: bool, ms_too: bool) {
    if !kbd_too && !ms_too || !ps2() {
        return;
    }
    without_interrupts(|| {
        loop {
            let st = status();
            if st & 1 == 0 {
                break;
            }
            let aux = st & 0x20 != 0;
            if !(if aux { ms_too } else { kbd_too }) {
                break; // the other device's interrupt takes it
            }
            if aux {
                ms::pkt_read(data())
            } else {
                pkt_read(false)
            }
        }
    });
}

/// `KbdMsHndlr` (`Mouse.HC:325`): decodes what the interrupts collected, polling the
/// controller for a device whose interrupt has not been seen.
pub fn ms_hndlr(poll_kbd: bool, poll_ms: bool) {
    if ms::install_in_progress() {
        task::yield_now();
        return;
    }
    // SAFETY: the flags are plain data.
    let (rst, kbd_irqs, ms_irqs) = unsafe {
        (
            KBD.0.rst != 0,
            KBD.0.irqs_working != 0,
            crate::api::ms_hard.irqs_working != 0,
        )
    };
    if rst {
        return ms_rst();
    }
    read_pending(
        poll_kbd || !kbd_irqs,
        (poll_ms || ms::installed()) && !ms_irqs,
    );
    // SAFETY: as above.
    if unsafe { KBD.0.rst } != 0 {
        return ms_rst();
    }
    // SAFETY: the FIFO is read with interrupts off.
    while without_interrupts(|| unsafe { fifo_u8::cnt(KBD.0.fifo2) }) != 0 {
        hndlr();
    }
    while ms::pending() {
        if ms::installed() {
            ms::hndlr();
        } else {
            ms_rst();
        }
    }
    ms::usb_drain();
    // Task level: no drain is on this CPU's stack, so a flag left by a throw is stale.
    DRAINING.store(false, Ordering::Relaxed);
}

/// `KbdMsgsQue` (`Keyboard.HC:467`): sends the decoded keys to the focus task.
pub fn msgs_que() -> i64 {
    let mut code = MSG_NULL;
    // SAFETY: the focus task is validated by `task_msg`; the FIFO is the task level's.
    unsafe {
        let focus = (&raw const SYS_FOCUS_TASK).read();
        while !focus.is_null()
            && let Some(sc) = fifo_i64::rem(KBD.0.scan_code_fifo)
        {
            code = if sc & SCF_KEY_UP != 0 {
                MSG_KEY_UP
            } else {
                MSG_KEY_DOWN
            };
            #[cfg(dev_debugkey_trace)]
            crate::debugkey_trace::record(
                crate::debugkey_trace::Site::Message,
                i64::from(scan_code2char(sc)),
                sc,
                focus as u64,
            );
            task_msg(
                focus,
                null_mut(),
                code,
                i64::from(scan_code2char(sc)),
                sc,
                0,
            );
        }
    }
    code
}

/// What the window manager does with the keyboard and the mouse; until it runs, the
/// Adam task calls this (decision I16).
pub fn poll() {
    ms_hndlr(false, false);
    msgs_que();
}

/// `TaskMsg` (`Job.HC:119`): puts a message in a task's queue and wakes the task. A
/// negative code sends the message and the one after it, a key down and its key up.
pub fn task_msg(
    srv: *mut CTask,
    master: *mut CTask,
    msg_code: i64,
    arg1: i64,
    arg2: i64,
    flags: i64,
) -> *mut CJob {
    // SAFETY: both tasks are validated before use, and again once interrupts are off.
    unsafe {
        if !task::task_validate(srv)
            || !master.is_null() && !task::task_validate(master)
            || !(*srv).popup_task.is_null() && !bt(&raw const (*srv).task_flags, TASKf_FILTER_INPUT)
        {
            return null_mut();
        }
        let mut job = mem::calloc(size_of::<CJob>() as i64, mem::adam_heaps().1) as *mut CJob;
        (*job).master_task = master;
        (*job).job_code = JOBT_MSG;
        (*job).msg_code = msg_code.abs();
        ((*job).aux1, (*job).aux2, (*job).flags) = (arg1, arg2, flags);
        without_interrupts(|| {
            let mut to = srv;
            while bt(&raw const (*to).task_flags, TASKf_FILTER_INPUT)
                && flags >> JOBf_DONT_FILTER & 1 == 0
            {
                to = (*to).next_input_filter_task;
            }
            let ctrl = &raw mut (*to).srv_ctrl;
            (*job).ctrl = ctrl;
            while lbts(&raw mut (*ctrl).flags, JOBCf_LOCKED) {
                core::hint::spin_loop();
            }
            if task::task_validate(to) {
                lbtr(&raw mut (*to).task_flags, TASKf_IDLE);
                task::task_rst_awaiting_msg(to);
                que_ins(job, (*ctrl).last_waiting);
                lbtr(&raw mut (*ctrl).flags, JOBCf_LOCKED);
            } else {
                crate::job::job_del(job);
                job = null_mut();
            }
        });
        if msg_code < 0 {
            task_msg(srv, master, -msg_code + 1, arg1, arg2, flags);
        }
        job
    }
}

/// `ScanMsg` (`Message.HC:38`): takes the first message of `task` whose code has its bit
/// in `mask` and throws away the ones before it. Returns the code and the two arguments,
/// or `MSG_NULL`. A pop-up also reads its parent's messages.
pub fn scan_msg(mask: i64, task: *mut CTask) -> (i64, i64, i64) {
    let irqs = x86_64::instructions::interrupts::are_enabled();
    // SAFETY: `task` is a live task; its queue is changed with interrupts off.
    unsafe {
        let head: *mut CJob = (&raw mut (*task).srv_ctrl.next_waiting).cast();
        loop {
            // A task reading its own messages runs the jobs queued before them first
            // (`Message.HC:51`), or a `TaskExe` job blocks every key behind it (issue #14).
            if task == cpu::fs() {
                crate::job::jobs_hndlr(irqs, task);
            }
            let job = without_interrupts(|| {
                let job = (*head).next;
                // The original spins here on a job `JobsHndlr` leaves, such as text input;
                // returning lets the other tasks run.
                if job == head || (*job).job_code != JOBT_MSG {
                    return null_mut();
                }
                que_rem(job);
                job
            });
            if job.is_null() {
                break;
            }
            let res = ((*job).msg_code, (*job).aux1, (*job).aux2);
            crate::job::job_del(job);
            let described = res.0 == MSG_KEY_DOWN
                && res.2 & SCF_KEY_DESC != 0
                && bt(&raw const (*task).win_inhibit, WIf_SELF_KEY_DESC);
            if !described && (0..64).contains(&res.0) && mask >> res.0 & 1 != 0 {
                #[cfg(dev_debugkey_trace)]
                if crate::api::IsDbgMode() {
                    // The actual queue owner, including a popup's parent fallback.
                    crate::debugkey_trace::record(
                        crate::debugkey_trace::Site::MessageRead,
                        res.1,
                        res.2,
                        task as u64,
                    );
                }
                return res;
            }
        }
        let parent = (*task).parent_task;
        if !parent.is_null() && (*parent).popup_task == task {
            return scan_msg(mask, parent);
        }
        (MSG_NULL, 0, 0)
    }
}

/// `GetMsg` (`Message.HC:95`): waits for a message with its bit in `mask`.
pub fn get_msg(mask: i64, task: *mut CTask) -> (i64, i64, i64) {
    // SAFETY: `task` is a live task.
    unsafe {
        lbtr(&raw mut (*task).task_flags, TASKf_IDLE);
        loop {
            let res = scan_msg(mask, task);
            if res.0 != MSG_NULL {
                lbtr(&raw mut (*task).task_flags, TASKf_IDLE);
                return res;
            }
            lbts(&raw mut (*task).task_flags, TASKf_IDLE);
            task::yield_now();
        }
    }
}

/// `GetKey` (`Message.HC:146`) without the echo and the cursor: sleeps until a key goes
/// down and returns its character, 0 for a key without one, and its scan code.
pub fn get_key() -> (i64, i64) {
    let fs = cpu::fs();
    #[cfg(dev_debugkey_trace)]
    let (mut trace_scan, mut trace_poll) = (false, false);
    loop {
        // SAFETY: `Fs` is the running task. `TASKf_AWAITING_MSG` is set after `TASKf_IDLE`
        // and only just before the yield, as in the original: a timer tick skips a task
        // that has it set, and one caught in `scan_msg` with it would sleep not idle, so
        // `TaskWait` on it would never return (issue #14). Messages are queued at task
        // level only, so none can arrive between the scan and the yield.
        unsafe {
            // `ScanKey` (`Message.HC:127`)
            #[cfg(dev_debugkey_trace)]
            if crate::api::IsDbgMode() && !trace_scan {
                trace_scan = true;
                crate::debugkey_trace::record(crate::debugkey_trace::Site::KeyScan, 0, 0, 0);
            }
            let (code, ch, sc) = scan_msg(1 << MSG_KEY_DOWN, fs);
            if code != MSG_NULL {
                #[cfg(dev_debugkey_trace)]
                if crate::api::IsDbgMode() {
                    // target=0: first scan returned a queued message; 1: polling preceded it.
                    crate::debugkey_trace::record(
                        crate::debugkey_trace::Site::KeyReturn,
                        ch,
                        sc,
                        u64::from(trace_poll),
                    );
                    crate::debugkey_trace::dump();
                }
                return (ch, sc);
            }
            lbts(&raw mut (*fs).task_flags, TASKf_IDLE);
            if crate::api::IsDbgMode() {
                #[cfg(dev_debugkey_trace)]
                if !trace_poll {
                    trace_poll = true;
                    crate::debugkey_trace::record(crate::debugkey_trace::Site::KeyPoll, 0, 0, 0);
                }
                // The debugger runs with interrupts off and reads the keyboard by polling
                // (`Message.HC:159`).
                without_interrupts(|| {
                    ms_hndlr(true, false);
                    msgs_que();
                });
            } else {
                lbts(&raw mut (*fs).task_flags, TASKf_AWAITING_MSG);
                task::yield_now();
            }
            lbtr(&raw mut (*fs).task_flags, TASKf_IDLE);
        }
    }
}

/// `GetChar` (`Message.HC:185`) without the echo: waits for a key that has a character.
pub fn get_char() -> u8 {
    loop {
        let (ch, _) = get_key();
        if ch != 0 {
            return ch as u8;
        }
    }
}

/// `GetS` (`Message.HC:214`) with `allow_ext` off, the variant that needs no document:
/// reads a line into `buf` with echo and backspace. Returns its length.
pub fn get_s(buf: &mut [u8]) -> usize {
    let mut i = 0;
    loop {
        match get_char() {
            b'\n' => {
                console::put_char(b'\n');
                return i;
            }
            8 if i > 0 => {
                i -= 1;
                console::put_char(8);
            }
            8 => {}
            ch if i < buf.len() => {
                buf[i] = ch;
                i += 1;
                console::put_char(ch);
            }
            _ => {}
        }
    }
}

/// Pulses the reset line through the keyboard controller's command 0xFE, the second way
/// `acpi::reset` tries. Returns if the controller does not take the command or the pulse
/// does not reset the machine.
pub fn reset_pulse() {
    let _ = cmd_send(KBD_CTRL, 0xFE);
}

/// `KbdTypeMatic` (`Keyboard.HC:86`): the repeat rate and delay of held keys.
pub fn type_matic(delay: u8) {
    TYPEMATIC.store(delay, Ordering::Relaxed); // USB keyboards repeat in software
    let set = || {
        cmd_send(KBD_CTRL, 0xA7)?; // disable the mouse
        cmd_send(KBD_CTRL, 0xAE)?; // enable the keyboard
        cmd_send(KBD_PORT, 0xF3)?;
        cmd_send(KBD_PORT, delay)?;
        cmd_send(KBD_CTRL, 0xA8) // enable the mouse
    };
    if without_interrupts(set).is_err() {
        cmd_flush();
    }
}
