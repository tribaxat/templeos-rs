//! Installed only in the GUI36 test image. Compiled inside the exported kit.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../sdk/tos.rs"]
mod tos;
use tos::*;

fn main() -> u32 {
    for line in 1..=12 {
        if diagnose(INFO, "sample.rs", line, 1, b"synthetic checkpoint") != 0 {
            return 1;
        }
    }
    let mut handles = [0; 4];
    if launch(
        b"\x01\0\0\0Logs\0/Base-Probe\0",
        LAUNCH_CONFINE | LAUNCH_READ_ONLY,
        &mut handles,
    ) != 0
        || wait(handles[0]) != 0
    {
        return 2;
    }
    // SAFETY: UD2 has no memory operands. The guest terminates this process
    // on the intentional invalid opcode (vector 6).
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
