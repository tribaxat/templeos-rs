//! Running generated code inside the test process on a Windows x64 host
//! (Track-D-Back-End.md 4.6, 8): executable memory, the entry and abort stubs, a
//! handler that turns a fault in generated code into the end of the program, and the
//! mock kernel functions.
use holyc::enc::{self, Enc, Rm, To};
use holyc::prs::{Prs, Shared};
use holyc::run::{Back, Host};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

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
/// An exception the next compiler output throws instead of printing (`Host::put`).
pub static PUT_THROW: Mutex<Option<u64>> = Mutex::new(None);
/// Why the current program ended early: an unbound function, a fault, a bad format.
pub static ENDED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ABORTED: AtomicBool = AtomicBool::new(false);
static ENTRY: AtomicU64 = AtomicU64::new(0);
static ABORT: AtomicU64 = AtomicU64::new(0);
static REGION: AtomicU64 = AtomicU64::new(0);
/// Bytes of the region handed out. Nothing is freed.
static USED: AtomicUsize = AtomicUsize::new(STUBS);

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

/// Argument `i`.
fn arg(a: *const i64, i: usize) -> i64 {
    // SAFETY: the thunk passes the caller's argument slots; mocks read only as many
    // as their declaration has.
    unsafe { *a.add(i) }
}

/// `MAlloc` and `CAlloc` on the host allocator, with the size in front of the block
/// for `MSize`. Blocks are never reused, so `Free` does nothing.
fn alloc_block(size: i64) -> i64 {
    let size = size.max(0) as usize;
    let v: &mut [u64] = Box::leak(vec![0u64; size.div_ceil(8) + 2].into_boxed_slice());
    v[1] = size as u64;
    v.as_mut_ptr() as i64 + 16
}

extern "win64" fn malloc(a: *const i64) -> i64 {
    alloc_block(arg(a, 0))
}

extern "win64" fn free(_: *const i64) -> i64 {
    0
}

extern "win64" fn msize(a: *const i64) -> i64 {
    match arg(a, 0) {
        0 => 0,
        // SAFETY: a block from `alloc_block` has its size 8 bytes in front.
        p => unsafe { *((p - 8) as *const i64) },
    }
}

/// # Safety
/// The HolyC caller passes `n` readable bytes at `p`, as on the original.
unsafe fn bytes<'a>(p: i64, n: i64) -> &'a mut [u8] {
    // SAFETY: as for this function.
    unsafe { std::slice::from_raw_parts_mut(p as *mut u8, n.max(0) as usize) }
}

extern "win64" fn mem_cpy(a: *const i64) -> i64 {
    let (d, s, n) = (arg(a, 0), arg(a, 1), arg(a, 2));
    // SAFETY: pointers from HolyC code; `copy` allows overlap, MemCpy goes forward.
    unsafe { std::ptr::copy(s as *const u8, d as *mut u8, n.max(0) as usize) };
    d
}

extern "win64" fn mem_set(a: *const i64) -> i64 {
    // SAFETY: as for `bytes`.
    unsafe { bytes(arg(a, 0), arg(a, 2)) }.fill(arg(a, 1) as u8);
    arg(a, 0)
}

extern "win64" fn str_cpy(a: *const i64) -> i64 {
    // SAFETY: as for `cstr`; the destination is the caller's buffer.
    unsafe {
        let s = cstr(arg(a, 1));
        std::ptr::copy(s.as_ptr(), arg(a, 0) as *mut u8, s.len());
        *((arg(a, 0) as *mut u8).add(s.len())) = 0;
    }
    0
}

/// -1, 0 or 1, as `_STRCMP` and `_MEMCMP` return (Kernel/StrA.HC:85, KUtils.HC:69).
fn sign(o: std::cmp::Ordering) -> i64 {
    o as i64
}

extern "win64" fn str_cmp(a: *const i64) -> i64 {
    // SAFETY: as for `cstr`.
    sign(unsafe { cstr(arg(a, 0)).cmp(cstr(arg(a, 1))) })
}

extern "win64" fn str_n_cmp(a: *const i64) -> i64 {
    let n = arg(a, 2).max(0) as usize;
    // SAFETY: as for `cstr`.
    let (x, y) = unsafe { (cstr(arg(a, 0)), cstr(arg(a, 1))) };
    sign(x[..n.min(x.len())].cmp(&y[..n.min(y.len())]))
}

extern "win64" fn mem_cmp(a: *const i64) -> i64 {
    // SAFETY: as for `bytes`.
    sign(unsafe { bytes(arg(a, 0), arg(a, 2)).cmp(&bytes(arg(a, 1), arg(a, 2))) })
}

extern "win64" fn trap(a: *const i64) -> i64 {
    // SAFETY: the trap stub pushes the address of the function's name.
    let name = unsafe { cstr(*a) };
    end(format!("unbound {}", String::from_utf8_lossy(name)));
    ABORTED.store(true, Ordering::SeqCst);
    0
}

type Mock = extern "win64" fn(*const i64) -> i64;

/// The maths functions that are x87 assembly in the original (Kernel/KMathA.HC).
fn f64_fn(a: *const i64, f: fn(f64) -> f64) -> i64 {
    f(f64::from_bits(arg(a, 0) as u64)).to_bits() as i64
}

extern "win64" fn pow10(a: *const i64) -> i64 {
    f64_fn(a, klib::pow10)
}

extern "win64" fn log10(a: *const i64) -> i64 {
    f64_fn(a, klib::log10)
}

extern "win64" fn round(a: *const i64) -> i64 {
    f64_fn(a, klib::round)
}

extern "win64" fn floor(a: *const i64) -> i64 {
    f64_fn(a, klib::floor)
}

extern "win64" fn ceil(a: *const i64) -> i64 {
    f64_fn(a, klib::ceil)
}

const MOCKS: &[(&str, Mock)] = &[
    ("Pow10", pow10),
    ("Log10", log10),
    ("Round", round),
    ("Floor", floor),
    ("Ceil", ceil),
    ("PutChars", put_chars),
    ("PutS", put_s),
    ("MAlloc", malloc),
    ("CAlloc", malloc),
    ("Free", free),
    ("MSize", msize),
    ("MemCpy", mem_cpy),
    ("MemSet", mem_set),
    ("StrCpy", str_cpy),
    ("StrCmp", str_cmp),
    ("StrNCmp", str_n_cmp),
    ("MemCmp", mem_cmp),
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

fn alloc(size: usize, _task: bool) -> Option<u64> {
    let start = (USED.load(Ordering::SeqCst) + 7) & !7;
    let end = start.checked_add(size).filter(|&e| e <= HEAP)?;
    USED.store(end, Ordering::SeqCst);
    Some(REGION.load(Ordering::SeqCst) + start as u64)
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
        alloc,
        fun,
        data,
        call,
        fs,
        trap: trap as Mock as usize as u64,
        abort,
        except: None,
        answer: None,
        last_fun: None,
        serve: None,
        task: None,
        put: |b| {
            if let Some(ch) = PUT_THROW.lock().unwrap().take() {
                return Some(ch);
            }
            put(b);
            None
        },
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
    p.back = Some(Shared::new(Back::new(host).expect("helper routines")));
    let start = "public extern I8i Option(I64i num,I8i val);\nOption(0,0);\n\
                 #include \"/Kernel/KernelA.HH\"\n#include \"/Compiler/CompilerA.HH\"\n\
                 #include \"/Kernel/KernelB.HH\"\n#include \"/Kernel/KernelC.HH\"\n\
                 #include \"/Compiler/CompilerB.HH\"\n\
                 F64 *pow10_I64;\n#include \"/Kernel/KMathB.HC\"\n\
                 U0 Pow10Init()\n{\n  I64 i;\n  pow10_I64=CAlloc(sizeof(F64)*(308+308+2));\n\
                 for (i=-308;i<309;i++)\n    pow10_I64[i+309]=Pow10(i);\n}\nPow10Init;\n";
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
        if let Some(ch) = e.throw {
            ended.push(format!("thrown {ch:#X}"));
        }
        if e.msg != holyc::run::ENDED {
            ended.push(format!("{}:{}: {}", e.file, e.line, e.msg));
        }
        p.reset();
    }
    (std::mem::take(&mut *OUT.lock().unwrap()), ended)
}
