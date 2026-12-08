//! AD5 prototype application: reads `Proto.TXT`, draws its first line and a prompt, waits for
//! one key, draws its code and exits. `no_std`, no allocator, no dependencies.
//! EXPERIMENTAL: `Svc` is a local adapter for this measurement only, not a settled application
//! interface; no loader or other consumer may depend on it before the AD5 selection is reviewed.
#![no_std]

/// Version of the experimental service table this build expects.
pub const VERSION: u32 = 1;

/// Service table handed to the entry point by whatever runs the application.
#[repr(C)]
pub struct Svc {
    pub version: u32,
    /// `size_of::<Svc>()` of the provider, so a shorter table is rejected.
    pub size: u32,
    /// Draws `len` bytes at text cell (`x`, `y`). Returns 0, or a negative error.
    pub write_text: extern "C" fn(x: u32, y: u32, ptr: *const u8, len: usize) -> i32,
    /// Copies at most `cap` bytes of the named file into `buf`. Returns the count, or -1 if
    /// the file is missing and -2 if the name or buffer is rejected.
    pub read_file: extern "C" fn(name: *const u8, len: usize, buf: *mut u8, cap: usize) -> i64,
    /// Returns the next key code, or a negative value when no key will come.
    pub next_key: extern "C" fn() -> i64,
    pub exit: extern "C" fn(status: i32) -> !,
}

/// Status codes the prototype exits with.
pub const OK: i32 = 0;
pub const NO_FILE: i32 = 1;
pub const BAD_SVC: i32 = 2;
pub const NO_KEY: i32 = 3;

const LINE_MAX: usize = 80;

fn text(svc: &Svc, y: u32, s: &[u8]) {
    (svc.write_text)(0, y, s.as_ptr(), s.len());
}

/// Runs the application and returns its exit status.
pub fn run(svc: &Svc) -> i32 {
    if svc.version != VERSION || (svc.size as usize) < core::mem::size_of::<Svc>() {
        return BAD_SVC;
    }
    let name = b"Proto.TXT";
    let mut buf = [0u8; 256];
    let n = (svc.read_file)(name.as_ptr(), name.len(), buf.as_mut_ptr(), buf.len());
    if n < 0 {
        text(svc, 0, b"no file");
        return NO_FILE;
    }
    let data = &mut buf[..(n as usize).min(256)];
    let end = data.iter().position(|&b| b == b'\n').unwrap_or(data.len());
    let line = &mut data[..end.min(LINE_MAX)];
    for b in line.iter_mut() {
        // shortcut: ASCII only, until AD11 defines the text service and Unicode policy.
        if !(0x20..0x7f).contains(b) {
            *b = b'?';
        }
    }
    text(svc, 0, line);
    text(svc, 1, b"press a key");
    let key = (svc.next_key)();
    if key < 0 {
        text(svc, 2, b"no key");
        return NO_KEY;
    }
    let mut msg = *b"key 0x0000";
    for i in 0..4 {
        msg[9 - i] = b"0123456789abcdef"[((key as u64 >> (4 * i)) & 15) as usize];
    }
    text(svc, 2, &msg);
    OK
}
