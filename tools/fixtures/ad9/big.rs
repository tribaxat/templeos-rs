//! An application `test_ad9_shell.py` installs as `big` (AD9, #44): its image passes the
//! loader's checks, but with its stack it needs more than a process's 16 MiB, so every launch
//! is refused for lack of resources (the shell's status 126).
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;

static mut BIG: [u8; (16 << 20) - (32 << 10)] = [0; (16 << 20) - (32 << 10)];

fn main() -> u32 {
    // SAFETY: the only access; it keeps the array in the image.
    unsafe { core::ptr::write_volatile(&raw mut BIG[0], 1) };
    0
}
