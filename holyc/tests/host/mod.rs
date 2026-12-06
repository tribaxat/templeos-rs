//! Running generated code inside the test process on a Windows x64 host
//! (Track-D-Back-End.md 4.6, 8): executable memory, the entry and abort stubs, a
//! handler that turns a fault in generated code into the end of the program, and the
//! mock kernel functions.
use holyc::enc::{self, Enc, Rm, To};
use holyc::prs::Prs;
use holyc::run::{Back, Host};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(addr: *mut c_void, size: usize, ty: u32, protect: u32) -> *mut c_void;
    fn AddVectoredExceptionHandler(
        first: u32,
        f: extern "system" fn(*mut *mut u8) -> i32,
    ) -> *mut c_void;
}

const HEAP: usize = 64 << 20;
const STUBS: usize = 4096;

/// What the program printed.
pub static OUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());
/// Why the current program ended early: an unbound function, a fault, a bad format.
pub static ENDED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ABORTED: AtomicBool = AtomicBool::new(false);
static ENTRY: AtomicU64 = AtomicU64::new(0);
static ABORT: AtomicU64 = AtomicU64::new(0);
static REGION: AtomicU64 = AtomicU64::new(0);

/// The root of the extracted source, if present.
pub fn root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../extracted/TempleOS");
    root.exists().then_some(root)
}

fn put(b: &[u8]) {
    OUT.lock().unwrap().extend_from_slice(b);
}

fn end(why: String) {
    ENDED.lock().unwrap().push(why);
}

/// # Safety
/// `p` is null or points to a NUL-terminated string; the HolyC caller decides.
unsafe fn cstr<'a>(p: i64) -> &'a [u8] {
    // SAFETY: as for this function.
    unsafe { klib::cstr(p as *const u8) }
}

// The mock kernel. Each gets a pointer to its argument slots.

extern "win64" fn put_chars(a: *const i64) -> i64 {
    // SAFETY: the thunk passes the address of the caller's argument slots.
    let ch = unsafe { *a };
    let b = ch.to_le_bytes();
    put(&b[..b.iter().position(|&c| c == 0).unwrap_or(8)]);
    0
}

extern "win64" fn put_s(a: *const i64) -> i64 {
    // SAFETY: argument slot as above; the string pointer comes from HolyC code.
    put(unsafe { cstr(*a) });
    0
}

/// `Print(U8 *fmt,...)`: fmt, then argc, then argv.
extern "win64" fn print(a: *const i64) -> i64 {
    // SAFETY: a variadic call pushes the format, the count and that many arguments.
    let (fmt, argv) = unsafe {
        let argc = (*a.add(1)).clamp(0, 1 << 16) as usize;
        (cstr(*a), std::slice::from_raw_parts(a.add(2), argc))
    };
    // SAFETY: string arguments come from HolyC code, as on the original.
    match unsafe { klib::str_print_join(fmt, argv) } {
        Ok(s) => put(&s),
        Err(e) => end(format!("Print: {e:?}")),
    }
    0
}

extern "win64" fn option(_: *const i64) -> i64 {
    0
}

extern "win64" fn trap(a: *const i64) -> i64 {
    // SAFETY: the trap stub pushes the address of the function's name.
    let name = unsafe { cstr(*a) };
    end(format!("unbound {}", String::from_utf8_lossy(name)));
    ABORTED.store(true, Ordering::SeqCst);
    0
}

type Mock = extern "win64" fn(*const i64) -> i64;

const MOCKS: &[(&str, Mock)] = &[
    ("PutChars", put_chars),
    ("PutS", put_s),
    ("Print", print),
    ("Option", option),
];

fn fun(name: &[u8]) -> Option<u64> {
    MOCKS
        .iter()
        .find(|m| m.0.as_bytes() == name)
        .map(|m| m.1 as usize as u64)
}

fn data(_: &[u8]) -> Option<u64> {
    None
}

/// HolyC code does not probe the stack, and Windows commits it one guard page at a
/// time, so the pages are touched first.
#[inline(never)]
fn touch_stack() {
    let mut a = [0u8; 1 << 20];
    std::hint::black_box(&mut a);
}

fn call(addr: u64) -> Option<i64> {
    touch_stack();
    ABORTED.store(false, Ordering::SeqCst);
    // SAFETY: the entry stub has the win64 signature `fn(code) -> i64`, and `addr` is
    // code the back end placed in the heap.
    let f: extern "win64" fn(u64) -> i64 =
        unsafe { std::mem::transmute(ENTRY.load(Ordering::SeqCst) as usize) };
    let r = f(addr);
    (!ABORTED.swap(false, Ordering::SeqCst)).then_some(r)
}

/// Turns a fault inside the code region into the end of the program.
extern "system" fn on_fault(ep: *mut *mut u8) -> i32 {
    // SAFETY: Windows passes EXCEPTION_POINTERS; the record starts with the code and
    // the x64 CONTEXT holds RIP at 0xF8.
    unsafe {
        let code = *(*ep as *const u32);
        let ctx = *ep.add(1);
        let rip = ctx.add(0xF8) as *mut u64;
        let base = REGION.load(Ordering::SeqCst);
        if *rip < base || *rip >= base + (HEAP as u64) {
            return 0; // EXCEPTION_CONTINUE_SEARCH
        }
        end(format!("fault {code:#X} at {:#X}", *rip - base));
        ABORTED.store(true, Ordering::SeqCst);
        *rip = ABORT.load(Ordering::SeqCst);
        -1 // EXCEPTION_CONTINUE_EXECUTION
    }
}

const SAVED: [u8; 8] = [
    enc::RBX,
    enc::RBP,
    enc::RSI,
    enc::RDI,
    enc::R12,
    enc::R13,
    enc::R14,
    enc::R15,
];

/// The entry and abort stubs and the cells they share, in the first page of the region.
fn stubs(base: u64) -> (u64, u64, u64) {
    let cell = base; // RSP of the innermost entry, for abort
    let fs = base + 8;
    let mut e = Enc::new();
    let restore = |e: &mut Enc| {
        e.pop(enc::RCX);
        e.store(Rm::Rip(To::Abs(cell)), enc::RCX, 8);
        for &r in SAVED.iter().rev() {
            e.pop(r);
        }
        e.ret(0);
    };
    // entry(code): saves what win64 keeps, remembers RSP, calls the code.
    let entry = 16;
    e.buf.resize(entry, 0);
    for r in SAVED {
        e.push(r);
    }
    e.load(enc::RAX, Rm::Rip(To::Abs(cell)), 8, true);
    e.push(enc::RAX);
    e.store(Rm::Rip(To::Abs(cell)), enc::RSP, 8);
    e.call_rm(Rm::R(enc::RCX));
    restore(&mut e);
    let abort = e.buf.len();
    e.load(enc::RSP, Rm::Rip(To::Abs(cell)), 8, true);
    restore(&mut e);
    let code = e.finish(base).unwrap().to_vec();
    assert!(code.len() <= STUBS);
    // SAFETY: the region is ours and at least STUBS bytes long.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), base as *mut u8, code.len()) };
    (base + entry as u64, base + abort as u64, fs)
}

/// A parser with a back end over the extracted tree, after the kernel headers have
/// been compiled as `StartOS.HC` does (Track-D-Back-End.md 4.8).
pub fn system(root: &Path) -> Prs<'static> {
    // SAFETY: a fresh private allocation, read-write-execute (MEM_COMMIT|MEM_RESERVE,
    // PAGE_EXECUTE_READWRITE).
    let base = unsafe { VirtualAlloc(std::ptr::null_mut(), HEAP, 0x3000, 0x40) } as u64;
    assert!(base != 0, "VirtualAlloc failed");
    REGION.store(base, Ordering::SeqCst);
    let (entry, abort, fs) = stubs(base);
    ENTRY.store(entry, Ordering::SeqCst);
    ABORT.store(abort, Ordering::SeqCst);
    // SAFETY: the handler only touches the context of faults inside the region.
    unsafe { AddVectoredExceptionHandler(1, on_fault) };
    let host = Host {
        heap: (base + STUBS as u64) as *mut u8,
        heap_len: HEAP - STUBS,
        fun,
        data,
        call,
        fs,
        trap: trap as Mock as usize as u64,
        abort,
    };
    let root2 = root.to_path_buf();
    let mut p = Prs::new(
        Box::new(move |name: &str| {
            let name = name.strip_suffix(".Z").unwrap_or(name);
            std::fs::read(root2.join(name.trim_start_matches('/'))).ok()
        }),
        false,
    );
    let ops = std::fs::read(root.join("Compiler/OpCodes.DD")).unwrap();
    p.syms.load_opcodes(&ops).unwrap();
    p.back = Some(Box::new(Back::new(host).expect("helper routines")));
    let start = "public extern I8i Option(I64i num,I8i val);\nOption(0,0);\n\
                 #include \"/Kernel/KernelA.HH\"\n#include \"/Compiler/CompilerA.HH\"\n\
                 #include \"/Kernel/KernelB.HH\"\n#include \"/Kernel/KernelC.HH\"\n\
                 #include \"/Compiler/CompilerB.HH\"\n";
    if let Err(e) = p.text("/StartOS.HC", start.as_bytes()) {
        panic!("{}:{}: {}", e.file, e.line, e.msg);
    }
    // The current task: a zeroed CTask, its size from the parsed header (4.7).
    let task = p
        .syms
        .class_of(b"CTask")
        .map_or(0, |c| p.syms.classes[c].size);
    let task = Box::leak(vec![0u8; task.max(8) as usize].into_boxed_slice());
    // SAFETY: `fs` is a cell in the stub page.
    unsafe { *(fs as *mut u64) = task.as_ptr() as u64 };
    p
}

/// Runs one program in a symbol layer of its own. Returns what it printed and why it
/// ended early, if it did.
pub fn run(p: &mut Prs, name: &str, src: &[u8]) -> (Vec<u8>, Vec<String>) {
    OUT.lock().unwrap().clear();
    ENDED.lock().unwrap().clear();
    p.syms.push_layer();
    let r = p.text(name, src);
    p.syms.pop_layer();
    let mut ended = std::mem::take(&mut *ENDED.lock().unwrap());
    if let Err(e) = r {
        if e.msg != holyc::run::ENDED {
            ended.push(format!("{}:{}: {}", e.file, e.line, e.msg));
        }
        p.reset();
    }
    (std::mem::take(&mut *OUT.lock().unwrap()), ended)
}
