//! Baseline control. Ask for 00:07.0 without touching a register.
#![no_std]
#![no_main]
#[path = "../ad6/common.rs"]
mod common;
use common::*;

#[unsafe(no_mangle)]
pub extern "C" fn _start(block: &StartBlock) -> ! {
    let mut msg = [0; 4];
    if recv(block.handles[1], &mut msg) != 32 {
        exit(1);
    }
    let mut info = [0u64; 3];
    let result = sc(61, 7 << 3, info.as_mut_ptr() as u64, 0);
    send(block.handles[0], &[1, 0, result as u64, 0]);
    exit(0)
}
