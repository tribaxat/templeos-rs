//! GUI24 supervisor that ends (#375), laid in as `/Modern/Session.ELF` by
//! `test_gui24_session.py`. Started without arguments, it starts the installed `Notes`, logs
//! `first` and exits 3. Started again by the kernel with the argument `restart`, it logs
//! `restarted <pid>` and the verdict `test gui24.restarted pass`, which becomes an AD2 `test`
//! event only when the kernel counts it as the supervisor. Then it faults on a write to address
//! 16, which no process may touch. The kernel restarts it 8 times and then gives up (I106),
//! while `Notes` keeps running.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use tos::*;

fn main() -> u32 {
    if !args().next().is_some_and(|a| a == b"restart") {
        let mut out = [0u64; 4];
        let r = app_spawn(b"Notes", 0, &mut out);
        debug(format!("first {r}").as_bytes());
        return 3;
    }
    debug(format!("restarted {}", block().pid).as_bytes());
    debug(b"test gui24.restarted pass");
    // SAFETY: none: the write faults, which is the point. Address 16, not 0, so the debug
    // build's null check does not turn the fault into a panic.
    unsafe { core::ptr::write_volatile(16 as *mut u8, 1) };
    0
}
