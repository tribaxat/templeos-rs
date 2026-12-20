//! Offline staging only. No model transport, credentials or generated program.
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    let n = write(h, data);
    close(h) == 0 && n == data.len() as i64
}

fn main() -> u32 {
    let mut params = args();
    if project_create(b"Pkg") != 0 || project_create(b"Local") != 0 {
        return 1;
    }
    for (i, name) in ["Agent", "wasi", "build"].iter().enumerate() {
        let (Some(size), Some(crc)) = (params.next(), params.next()) else {
            return 2;
        };
        let memory = if i == 1 { "memory=1024\n" } else { "" };
        let header = [
            b"name=",
            name.as_bytes(),
            b"\nabi=1\nversion=1\nsize=",
            size,
            b"\ncrc=",
            crc,
            b"\n",
            memory.as_bytes(),
        ]
        .concat();
        if !put(b"Pkg/App.TXT", &header) || app_install(b"Pkg", i as u64 + 1) != 0 {
            return 3;
        }
    }
    if !put(b"Local/tos.rs", include_bytes!("../../sdk/tos.rs"))
        || !put(b"Local/Task.txt", include_bytes!("Task.txt"))
        || !put(b"Local/Device.txt", include_bytes!("Device.txt"))
        || !open(b"Manifest.TXT", OPEN_SDK).is_ok_and(|h| close(h) == 0)
    {
        return 4;
    }
    debug(b"author workspace ready");
    0
}
