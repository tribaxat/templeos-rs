//! Host control for the AD5 prototype: a Windows executable that provides the experimental
//! service table with `std` and runs `app.rs` unchanged. It demonstrates the application's
//! logic on the development host only; it says nothing about the guest.
//! Usage: proto_host <root-dir> [--version N]. Keys come from standard input, one byte each.
use std::io::{Read, Write};
use std::sync::OnceLock;

static ROOT: OnceLock<std::path::PathBuf> = OnceLock::new();

extern "C" fn write_text(x: u32, y: u32, ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || x >= 80 || y >= 60 || len > 80 - x as usize {
        return -1;
    }
    // SAFETY: the application passes a live slice of `len` bytes, checked non-null above.
    let s = unsafe { std::slice::from_raw_parts(ptr, len) };
    println!("text {x} {y}: {}", String::from_utf8_lossy(s));
    0
}

extern "C" fn read_file(name: *const u8, len: usize, buf: *mut u8, cap: usize) -> i64 {
    // RedSea names: at most 37 bytes; only plain characters, so no path can escape the root.
    if name.is_null() || buf.is_null() || len == 0 || len > 37 {
        return -2;
    }
    // SAFETY: non-null and at most 37 bytes, as the application promises.
    let name = unsafe { std::slice::from_raw_parts(name, len) };
    if !name
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'_')
    {
        return -2;
    }
    let path = ROOT.get().unwrap().join(std::str::from_utf8(name).unwrap());
    // Read at most `cap` bytes; the rest of a larger file is never read.
    let mut data = Vec::new();
    let Ok(file) = std::fs::File::open(path) else {
        return -1;
    };
    if file.take(cap as u64).read_to_end(&mut data).is_err() {
        return -1;
    }
    let n = data.len();
    // SAFETY: `buf` is non-null and holds `cap` writable bytes; `n <= cap`.
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), buf, n) };
    n as i64
}

extern "C" fn next_key() -> i64 {
    let mut b = [0u8; 1];
    match std::io::stdin().read(&mut b) {
        Ok(1) => b[0] as i64,
        _ => -1,
    }
}

extern "C" fn exit(status: i32) -> ! {
    std::io::stdout().flush().ok();
    std::process::exit(status)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(root) = args.get(1) else {
        eprintln!("usage: proto_host <root-dir> [--version N]");
        std::process::exit(64);
    };
    ROOT.set(root.into()).unwrap();
    let version = match args.get(2).map(String::as_str) {
        Some("--version") => args.get(3).and_then(|v| v.parse().ok()).unwrap_or(0),
        _ => app::VERSION,
    };
    let svc = app::Svc {
        version,
        size: std::mem::size_of::<app::Svc>() as u32,
        write_text,
        read_file,
        next_key,
        exit,
    };
    let status = app::run(&svc);
    (svc.exit)(status)
}
