//! Offline controller exercise only. Build a unique sample, never install or run it.
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

fn main() -> u32 {
    let Some(id) = args().next() else { return 1 };
    if id.len() != 32 || !id.iter().all(u8::is_ascii_hexdigit) {
        return 1;
    }
    let source = [
        b"#![no_std]\n#![no_main]\nmod tos;\nfn main() -> u32 { tos::debug(b\"" as &[u8],
        id,
        b"\"); 0 }\n",
    ]
    .concat();
    let Ok(file) = open(b"Local/main.rs", OPEN_WRITE) else {
        return 2;
    };
    let n = write(file, &source);
    if close(file) != 0 || n != source.len() as i64 {
        return 2;
    }
    debug(&[b"session " as &[u8], id, b" attempt 1"].concat());
    let mut h = [0; 4];
    let req = [&3u32.to_le_bytes()[..], b"build\0App\x001\0/Local\0"].concat();
    if launch(&req, LAUNCH_CONFINE, &mut h) != 0 {
        return 3;
    }
    let mut msg = [0; CHUNK];
    while recv(h[2], &mut msg) >= 0 {}
    let code = wait(h[0]);
    for handle in &h[..3] {
        close(*handle);
    }
    if code == 0 { 0 } else { 4 }
}
