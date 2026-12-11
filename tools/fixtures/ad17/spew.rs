//! A stand-in for the runtime `wasi` in `test_ad17_local.py` (T8, #325, docs/AD17-Build.md),
//! installed under that name so `build` launches it. It first writes a stand-in image to its
//! last argument, the path `build` gives the linker's output, as the linker would; then 400
//! lines of 40 bytes, past the 12 KiB that `build` relays, then one line that never ends,
//! written without end. It never exits, so only a cancel or `build`'s 120-second bound stops it.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

fn main() -> u32 {
    // The guest path `/<project>/Link.TMP` of the runtime's map is `<project>/Link.TMP` here.
    if let Some(out) = tos::args().last().and_then(|a| a.strip_prefix(b"/")) {
        tos::files_write(&[(out, b"\x7fELF stand-in")]);
    }
    for i in 0..400 {
        tos::stdout(alloc::format!("spew line {i:03} of the relay bound....\n").as_bytes());
    }
    let chunk = [b'x'; tos::CHUNK];
    loop {
        tos::stdout(&chunk);
        tos::yield_now();
    }
}
