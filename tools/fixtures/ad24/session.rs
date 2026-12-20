//! Offline controller exercise only. Build a unique sample, never install or run it.
#![no_std]
#![no_main]
extern crate alloc;
mod sample;
#[path = "../../sdk/tos.rs"]
mod tos;

fn main() -> u32 {
    let Some(id) = tos::args().next() else {
        return 1;
    };
    sample::build(id)
}
