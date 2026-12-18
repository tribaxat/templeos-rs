//! GUI18 (#369) stand-in for the agent runtime: image 1 of `test_gui18_status.py`, run as
//! `Agent` so the status area sees an agent process. It waits on its standard input: `fault`
//! writes to a kernel address (a page fault), the end of the input exits 0.
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

fn main() -> u32 {
    let mut b = [0u8; CHUNK];
    loop {
        let n = stdin(&mut b);
        if n < 0 {
            return 0;
        }
        if b[..n as usize].starts_with(b"fault") {
            // SAFETY: none; the page fault is the test. Address 8 lies in the kernel half,
            // which ring 3 cannot reach.
            unsafe { (8 as *mut u8).write_volatile(1) };
        }
    }
}
