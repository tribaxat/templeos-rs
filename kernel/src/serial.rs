//! Debug log on COM1 (a 16550 UART) and the QEMU exit device.
//! Only this module touches ports 0x3F8-0x3FF and 0xF4.
//! The original has no UART code; this is a QEMU aid, and real UEFI machines often lack COM1.
use core::fmt;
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

/// Writes one byte; a line feed gets its carriage return.
pub fn put_char(byte: u8) {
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
    x86_64::instructions::interrupts::without_interrupts(|| {
        // One CPU runs tasks today; IRQ masking keeps a frame from being interleaved locally.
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

/// Writes one line to the serial log.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let _ = writeln!($crate::serial::Serial, $($arg)*);
    }};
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
