//! AD7 services crasher (#41), a second application built on the SDK `tools/sdk/tos.rs`. It
//! opens `Crash.TXT` to write and writes to it, then, by its argument, panics (`panic`: the
//! SDK reports the panic at its source line and exits 101) or writes to a kernel address
//! (`fault`: page fault). Its file is never closed, so the disk never gets it.
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

fn main() -> u32 {
    if let Ok(h) = open(b"Crash.TXT", OPEN_WRITE) {
        write(h, b"never on the disk\n");
    }
    let table = core::hint::black_box([1u8, 2, 3]);
    match args().next() {
        Some(b"panic") => {
            let i = core::hint::black_box(7);
            table[i] as u32 // LINE-OF-PANIC: test_ad7_services.py expects this line
        }
        Some(b"fault") => {
            // SAFETY: none; the page fault is the test. Address 8 lies in the kernel half,
            // which ring 3 cannot reach (null itself would trip a debug precondition first).
            unsafe { (8 as *mut u8).write_volatile(1) };
            4
        }
        _ => 5,
    }
}
