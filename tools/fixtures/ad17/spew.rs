//! A stand-in for the runtime `wasi` in `test_ad17_local.py` (T8, #325, docs/AD17-Build.md),
//! installed under that name so `build` launches it: 400 lines of 40 bytes, past the 12 KiB
//! that `build` relays, then one line that never ends, written without end. It never exits,
//! so only `build`'s 120-second bound stops it.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

fn main() -> u32 {
    for i in 0..400 {
        tos::stdout(alloc::format!("spew line {i:03} of the relay bound....\n").as_bytes());
    }
    let chunk = [b'x'; tos::CHUNK];
    loop {
        tos::stdout(&chunk);
        tos::yield_now();
    }
}
