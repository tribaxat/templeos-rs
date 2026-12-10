//! AD13 protected process for `test_ad13_net.py modern` (#53): the only process of the
//! modern-profile run, CPU-bound and never blocking. It logs `spin <n>` through `debug`
//! every 2^23 time stamp counter cycles, 400 times, then exits 0, so the test can see it
//! progress before, during and after the kernel's NIC reset between its time slices.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use tos::*;

fn tsc() -> u64 {
    // SAFETY: `rdtsc` reads a counter; CR4.TSD is clear, so ring 3 may.
    unsafe { core::arch::x86_64::_rdtsc() }
}

fn main() -> u32 {
    let mut next = tsc();
    for n in 0..400u32 {
        next += 1 << 23;
        while tsc() < next {
            core::hint::spin_loop();
        }
        debug(format!("spin {n}").as_bytes());
    }
    0
}
