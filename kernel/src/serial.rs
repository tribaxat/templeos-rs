//! Debug log on COM1 (a 16550 UART) and the QEMU exit device.
//! Only this module touches ports 0x3F8-0x3FF and 0xF4.
//! The original has no UART code; this is a QEMU aid, and real UEFI machines often lack COM1.
use core::fmt;
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use x86_64::instructions::port::Port;

const COM1: u16 = 0x3F8;
const NL: u8 = 10;
const CR: u8 = 13;

fn out(reg: u16, value: u8) {
    // SAFETY: writes to the COM1 registers only change the UART's own state.
    unsafe { Port::new(COM1 + reg).write(value) }
}

pub fn init() {
    out(1, 0x00); // no interrupts: output is polled
    out(3, 0x80); // divisor latch on
    out(0, 0x01); // divisor 1: 115,200 baud
    out(1, 0x00);
    out(3, 0x03); // 8 data bits, no parity, 1 stop bit
    out(2, 0xC7); // FIFOs on and cleared
    out(4, 0x03); // DTR and RTS
}

/// The newest log text, which the halt screen shows: a real PC often has no COM1.
const TAIL: usize = 2048;
static NEWEST: [AtomicU8; TAIL] = [const { AtomicU8::new(0) }; TAIL];
static WRITTEN: AtomicUsize = AtomicUsize::new(0);

/// The newest log text, oldest byte first; zeros stand for bytes not written yet.
pub fn tail() -> [u8; TAIL] {
    let end = WRITTEN.load(Ordering::Relaxed);
    core::array::from_fn(|i| NEWEST[end.wrapping_add(i) % TAIL].load(Ordering::Relaxed))
}

/// Writes one byte; a line feed gets its carriage return.
pub fn put_char(byte: u8) {
    let at = WRITTEN.fetch_add(1, Ordering::Relaxed);
    NEWEST[at % TAIL].store(byte, Ordering::Relaxed);
    if byte == NL {
        put(CR);
    }
    put(byte);
}

fn put(byte: u8) {
    // Bounded wait for "transmit register empty", so a machine without COM1 cannot hang the log.
    for _ in 0..100_000 {
        // SAFETY: reading the line status register has no side effect on the machine.
        if unsafe { Port::<u8>::new(COM1 + 5).read() } & 0x20 != 0 {
            break;
        }
    }
    out(0, byte);
}

/// Zero-sized writer; it does not allocate or lock, so fault handlers can use it.
pub struct Serial;

impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        s.bytes().for_each(put_char);
        Ok(())
    }
}

/// Opt-in development evidence only. No allocation, callback, input channel or release emission.
pub fn event(_kind: &str, _fields: &[&str]) {
    #[cfg(dev_guest_events)]
    locked(|| {
        if crate::serial_events::write(&mut Serial, _kind, _fields).is_err() {
            let _ = crate::serial_events::write(
                &mut Serial,
                "diagnostic",
                &["error", "event.invalid", "event fields rejected"],
            );
        }
    });
}

/// A `diagnostic info <code> <task number>` event; the runner matches terminals by these numbers (I47).
pub fn task_event(code: &str, task_num: i64) {
    let (mut buf, mut n, mut i) = ([0u8; 20], task_num.unsigned_abs(), 20);
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    event(
        "diagnostic",
        &["info", code, core::str::from_utf8(&buf[i..]).unwrap_or("0")],
    );
}

/// The core (its initial APIC ID, plus one) that writes to COM1 or the raw console.
static OWNER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Runs `f`, which writes to COM1 or the raw console, with interrupts off and the other
/// cores kept out, so log lines, events and raw text do not interleave. The same core may
/// enter again.
pub fn locked<T>(f: impl FnOnce() -> T) -> T {
    x86_64::instructions::interrupts::without_interrupts(|| {
        let owned = acquire(usize::MAX);
        let r = f();
        release(owned);
        r
    })
}

/// `locked` with a bounded wait, for the fault report: None when another core kept the
/// lock that long, and the report then goes to COM1 alone (`cpu::interrupt`).
pub fn try_locked<T>(f: impl FnOnce() -> T) -> Option<T> {
    x86_64::instructions::interrupts::without_interrupts(|| {
        let owned = acquire(10_000_000)?;
        let r = f();
        release(Some(owned));
        Some(r)
    })
}

/// Takes the lock for this core within `spins` tries: Some(true) when taken now,
/// Some(false) when this core held it already. Interrupts are off.
fn acquire(spins: usize) -> Option<bool> {
    use core::sync::atomic::Ordering;
    // CPUID leaf 1 works before GS names a CCPU.
    let me = (core::arch::x86_64::__cpuid(1).ebx >> 24) + 1;
    if OWNER.load(Ordering::Relaxed) == me {
        return Some(false);
    }
    (0..spins)
        .any(|_| {
            core::hint::spin_loop();
            OWNER
                .compare_exchange(0, me, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
        })
        .then_some(true)
}

fn release(owned: Option<bool>) {
    if owned == Some(true) {
        OWNER.store(0, core::sync::atomic::Ordering::Release);
    }
}

/// One whole log line.
pub fn line(args: fmt::Arguments) {
    locked(|| {
        let _ = fmt::Write::write_fmt(&mut Serial, format_args!("{args}\n"));
    })
}

/// Writes one line to the serial log.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::serial::line(format_args!($($arg)*))
    };
}

/// Ends a QEMU run through the `isa-debug-exit` device. Without the device the write is ignored.
pub fn qemu_exit() {
    event(
        "diagnostic",
        &["info", "termination.halt", "halt requested"],
    );
    // SAFETY: port 0xF4 is the debug-exit device under QEMU and unassigned on a PC otherwise.
    unsafe { Port::new(0xF4).write(0u8) }
}
