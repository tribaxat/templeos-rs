//! EXPERIMENTAL AD5 prototype runner (issue #36), compiled in only by a debug build with
//! `KERNEL_AD5=qemu`; every other build boots the compatibility profile unchanged.
//! It loads `/Proto.ELF` from the RAM disk, a D15 static PIE ELF checked and relocated by
//! `klib::elf`, and calls its `proto_main` with the service table `Svc`, on a task of its own,
//! in ring 0 and the kernel's address space. Nothing is isolated: this is not AD6's kernel
//! entry, not AD7's loader and not an application ABI. `Svc` mirrors
//! `tools/prototypes/ad5/app.rs` and nothing else may depend on it.
use crate::{console, cpu, kbd, log, mem, ramdisk, serial, task};
use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};

/// True in the one build that runs the prototype instead of `StartOS.HC`.
pub fn enabled() -> bool {
    cfg!(debug_assertions) && option_env!("KERNEL_AD5") == Some("qemu")
}

/// `app::Svc`, version 1. The application's `extern "C"` is System V.
#[repr(C)]
struct Svc {
    version: u32,
    size: u32,
    write_text: extern "sysv64" fn(u32, u32, *const u8, usize) -> i32,
    read_file: extern "sysv64" fn(*const u8, usize, *mut u8, usize) -> i64,
    next_key: extern "sysv64" fn() -> i64,
    exit: extern "sysv64" fn(i32) -> !,
}

static SVC: Svc = Svc {
    version: 1,
    size: size_of::<Svc>() as u32,
    write_text,
    read_file,
    next_key,
    exit,
};

const COLS: u32 = 80;
const ROWS: u32 = 60;
/// What `exit` throws to leave the application's frames.
const EXIT: u64 = u64::from_le_bytes(*b"AD5Exit\0");
static STATUS: AtomicI64 = AtomicI64::new(0);
static ENTRY: AtomicU64 = AtomicU64::new(0);

/// Draws at most the rest of row `y` from column `x` on the raw console and logs it.
/// Bytes outside 0x20 to 0x7E become `?`. Returns 0, or -1 for a NULL text or a cell off screen.
extern "sysv64" fn write_text(x: u32, y: u32, ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || x >= COLS || y >= ROWS {
        return -1;
    }
    let mut line = [0u8; COLS as usize];
    let len = len.min((COLS - x) as usize);
    for (i, b) in line[..len].iter_mut().enumerate() {
        // SAFETY: the application passes `len` readable bytes at `ptr`, which is not NULL.
        // It runs in ring 0 without isolation, so this read trusts it no less than the rest.
        let c = unsafe { ptr.add(i).read() };
        *b = if (0x20..0x7f).contains(&c) { c } else { b'?' };
    }
    let line = &line[..len];
    // The raw console is shared by the cores; its users hold the serial lock (`console::put_char`).
    crate::serial::locked(|| {
        // SAFETY: plain data of the console, written only under this lock.
        unsafe {
            let text = &raw mut console::TEXT;
            (*text).raw_col = (y * COLS + x) as i64;
        }
        line.iter().for_each(|&c| console::raw_put_char(c));
    });
    log!(
        "ad5 text {x} {y}: {}",
        core::str::from_utf8(line).unwrap_or("")
    );
    0
}

/// Copies at most `cap` bytes of the root directory's file `name` into `buf`. Returns the
/// count, -1 when the file is missing, -2 for a NULL pointer or a name that is not 1 to 37
/// letters, digits, `.` and `_` starting with a letter or digit.
extern "sysv64" fn read_file(name: *const u8, len: usize, buf: *mut u8, cap: usize) -> i64 {
    if name.is_null() || buf.is_null() || !(1..=37).contains(&len) {
        return -2;
    }
    let mut path = [b'/'; 38];
    for i in 0..len {
        // SAFETY: the application passes `len` readable bytes at `name`, which is not NULL.
        let c = unsafe { name.add(i).read() };
        let first = i == 0 && !c.is_ascii_alphanumeric(); // no `.` or `..`
        if first || !(c.is_ascii_alphanumeric() || c == b'.' || c == b'_') {
            return -2;
        }
        path[i + 1] = c;
    }
    let Some(data) = ramdisk::read(&path[..len + 1]) else {
        return -1;
    };
    let n = data.len().min(cap);
    // SAFETY: the application passes `cap` writable bytes at `buf`, which is not NULL;
    // `copy` allows any overlap with the file's copy.
    unsafe { core::ptr::copy(data.as_ptr(), buf, n) };
    n as i64
}

/// The character of the next key that goes down; 0 for a key without one.
extern "sysv64" fn next_key() -> i64 {
    kbd::get_key().0
}

/// Ends the application: the throw unwinds its frames to the try in `run`.
extern "sysv64" fn exit(status: i32) -> ! {
    STATUS.store(status as i64, Ordering::Relaxed);
    task::throw(EXIT)
}

extern "sysv64" fn call(_: *mut u8) {
    // SAFETY: `run` stored the relocated entry of a checked image; D15's `proto_main` takes
    // the table in the System V convention and returns a status.
    let entry: extern "sysv64" fn(*const Svc) -> i32 =
        unsafe { core::mem::transmute(ENTRY.load(Ordering::Relaxed) as usize) };
    STATUS.store(entry(&SVC) as i64, Ordering::Relaxed);
}

/// Loads `/Proto.ELF` into Adam's code heap and relocates it. Returns its base and entry.
fn load() -> Result<(*mut u8, u64), &'static str> {
    // `file` is owned across `malloc_aligned`, whose out-of-memory throw finds no try on this
    // task and panics the kernel, so no frame with it is ever skipped.
    let file = ramdisk::read(b"/Proto.ELF").ok_or("no /Proto.ELF")?;
    let img = klib::elf::check(&file[..])?;
    let base = mem::malloc_aligned(
        img.size as i64,
        klib::elf::ALIGN as i64,
        mem::adam_heaps().0,
    );
    // SAFETY: `malloc_aligned` returned `img.size` writable bytes that nothing else uses;
    // they are zeroed first, so the slice covers initialised memory.
    let dest = unsafe {
        base.write_bytes(0, img.size);
        core::slice::from_raw_parts_mut(base, img.size)
    };
    match klib::elf::load_into(&file, dest, base as u64) {
        Ok(relocs) => {
            log!(
                "ad5 loaded {} bytes at {base:p}, entry {:#x}, {relocs} relocations",
                img.size,
                base as u64 + img.entry as u64
            );
            Ok((base, base as u64 + img.entry as u64))
        }
        Err(e) => {
            mem::free(base);
            Err(e)
        }
    }
}

/// The task that runs the prototype and then stops the machine.
pub extern "sysv64" fn run(_: *mut u8) {
    let (base, entry) = match load() {
        Ok(loaded) => loaded,
        Err(e) => {
            log!("ad5 load: {e}");
            cpu::halt()
        }
    };
    ENTRY.store(entry, Ordering::Relaxed);
    console::clear();
    // SAFETY: a pointer HolyC code also sets; no window manager runs in this build.
    unsafe { (&raw mut kbd::SYS_FOCUS_TASK).write(cpu::fs()) };
    serial::event("ready", &["ad5"]);
    // No owned value lives across this call: `exit` and faults throw through it.
    let threw = task::try_call(call, core::ptr::null_mut());
    // SAFETY: `Fs` is the running task.
    let ch = unsafe { (*cpu::fs()).except_ch } as u64;
    mem::free(base);
    if threw && ch != EXIT {
        let ch = ch.to_le_bytes();
        let n = ch.iter().position(|&c| c == 0).unwrap_or(8);
        log!(
            "ad5 threw {}",
            core::str::from_utf8(&ch[..n]).unwrap_or("?")
        );
    } else {
        log!("ad5 exit {}", STATUS.load(Ordering::Relaxed));
    }
    cpu::halt()
}
