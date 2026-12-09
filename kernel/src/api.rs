//! The kernel as HolyC code sees it: one function or static per name of
//! `kernel/exports.txt`, with the name and the arguments of its declaration in
//! `Kernel/KernelB.HH`, `Kernel/KernelC.HH` or `Compiler/CompilerB.HH`. The generated
//! wrappers of `exports.rs` call these. Pointers come from HolyC code, which can pass
//! anything; as on the original, a bad one faults.
#![allow(non_snake_case, non_upper_case_globals)]

mod cmp;
mod dbg;
mod desk;
pub mod dsk;
mod jobs;
mod lib;
mod strs;

pub use cmp::*;
pub use dbg::*;
pub use desk::*;
pub use dsk::*;
pub use jobs::*;
pub use lib::*;
pub use strs::*;

use crate::{cpu, mem, task};
use core::ptr::null_mut;
use klib::hc::*;

// Global variables that have no home in a device module (Kernel/KGlbls.HC, KernelB.HH).
// HolyC code reads and writes them; the kernel reads them by value.
pub static mut local_time_offset: i64 = 0;
/// The cores that run tasks: one until `mp::seths` counts the APs' Seth tasks.
pub static mut mp_cnt: i64 = 1;

/// `mp_cnt`, which an AP's crash writes while other cores read it.
fn mp_cnt_cell() -> &'static core::sync::atomic::AtomicI64 {
    // SAFETY: an aligned `i64` static that lives for good; HolyC code reads it plainly.
    unsafe { core::sync::atomic::AtomicI64::from_ptr(&raw mut mp_cnt) }
}

pub fn mp_cnt_get() -> i64 {
    mp_cnt_cell().load(core::sync::atomic::Ordering::Relaxed)
}

pub fn mp_cnt_set(n: i64) {
    mp_cnt_cell().store(n, core::sync::atomic::Ordering::Release);
}
pub static mut sys_run_level: u32 = 0;
pub static mut sys_boot_src: u32 = BOOT_SRC_RAM as u32;
pub static mut mem_boot_base: u32 = 0;
/// Every bus number is scanned: configuration space has no BIOS to ask for the last one.
pub static mut sys_pci_busses: u16 = 256;
pub static mut sys_compile_time: i64 = 0;
pub static mut mem_page_size: u64 = 0x20_0000;
/// The heap is never filled at allocation (`SYS_HEAP_INIT_FLAG`, KStart32.HC:21).
pub static mut sys_heap_init_flag: u8 = 0;
/// Set from CPUID by `cpu::init` (KMain.HC:7).
pub static mut sys_cache_line_width: i64 = 64;
pub static mut mem_heap_base: *mut u8 = null_mut();
pub static mut mem_heap_limit: *mut u8 = null_mut();
pub static mut mem_mapped_space: *mut u8 = null_mut();
pub static mut mem_physical_space: *mut u8 = null_mut();
// SAFETY: all-zero bytes are valid progress bars.
pub static mut sys_progresses: [CProgress; PROGRESS_BARS_NUM as usize] =
    unsafe { core::mem::zeroed() };
/// The functions Adam installs for the kernel to call (`EXT_*`), and `ext`, which points
/// at them.
pub static mut EXTS: [usize; EXT_EXTS_NUM as usize] = [0; EXT_EXTS_NUM as usize];
pub static mut ext: *mut usize = &raw mut EXTS as *mut usize;
pub static mut sys_code_bp: *mut CBlkPool = &raw mut mem::CODE_BP;
pub static mut rev_bits_table: *const u8 = &raw const REV_BITS as *const u8;
pub static mut set_bits_table: *const u8 = &raw const SET_BITS as *const u8;

/// `rev_bits_table` and `set_bits_table` (KMain.HC:28-40): each byte with its bits
/// reversed, and the number of bits set in each byte.
static REV_BITS: [u8; 256] = {
    let mut t = [0; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = (i as u8).reverse_bits();
        i += 1;
    }
    t
};
static SET_BITS: [u8; 256] = {
    let mut t = [0; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = (i as u8).count_ones() as u8;
        i += 1;
    }
    t
};

fn lto() -> i64 {
    // SAFETY: a read of a variable that HolyC code sets (`HomeLocalize.HC:8`).
    unsafe { (&raw const local_time_offset).read() }
}

/// Text to the running task's output, through the key devices as `Print` sends it.
pub(crate) fn out(text: alloc::string::String) {
    strs::puts_vec(text.into_bytes())
}

/// A string argument: empty for NULL.
pub(crate) fn s<'a>(p: *const u8) -> &'a [u8] {
    // SAFETY: HolyC code passes NULL or a NUL-terminated string.
    unsafe { klib::cstr(p) }
}

/// A list argument: NUL-terminated entries up to an empty one, without the last NUL.
fn lst<'a>(p: *const u8) -> &'a [u8] {
    if p.is_null() {
        return &[];
    }
    let mut n = 0;
    // SAFETY: HolyC code passes a list that ends in an empty entry.
    unsafe {
        while *p.add(n) != 0 {
            n += klib::cstr(p.add(n)).len() + 1;
        }
        core::slice::from_raw_parts(p, n.saturating_sub(1))
    }
}

/// The heap a `mem_task` argument names: a task's data heap, `Fs`'s for NULL, or the heap
/// control itself, whose signature lies where a task's does (`MAllocFree.HC:16-22`).
fn heap(mem_task: *mut CTask) -> *mut CHeapCtrl {
    let t = if mem_task.is_null() {
        cpu::fs()
    } else {
        mem_task
    };
    // SAFETY: `t` is a task or a heap control; both have their signature at this offset.
    unsafe {
        if (*t).task_signature == TASK_SIGNATURE_VAL as u32 {
            (*t).data_heap
        } else {
            t.cast()
        }
    }
}

fn adam_heap() -> *mut CTask {
    task::adam()
}

/// `DirCur` as the prompt shows it.
fn dir_cur() -> alloc::vec::Vec<u8> {
    dsk::prompt_dir()
}

// Heap (Kernel/Mem/MAllocFree.HC)

pub fn MAlloc(size: i64, mem_task: *mut CTask) -> *mut u8 {
    mem::malloc(size, heap(mem_task))
}

pub fn CAlloc(size: i64, mem_task: *mut CTask) -> *mut u8 {
    mem::calloc(size, heap(mem_task))
}

pub fn Free(addr: *mut u8) {
    mem::free(addr)
}

pub fn MSize(src: *mut u8) -> i64 {
    mem::msize(src)
}

pub fn MSize2(src: *mut u8) -> i64 {
    // SAFETY: NULL or a live allocation.
    unsafe { klib::mem::msize2(src) }
}

pub fn MHeapCtrl(src: *mut u8) -> *mut CHeapCtrl {
    // SAFETY: NULL or a live allocation.
    unsafe { klib::mem::mheap_ctrl(src) }
}

pub fn MAllocIdent(src: *mut u8, mem_task: *mut CTask) -> *mut u8 {
    if src.is_null() {
        return src;
    }
    let size = mem::msize(src);
    let dst = MAlloc(size, mem_task);
    // SAFETY: both blocks hold `size` bytes.
    unsafe { dst.copy_from_nonoverlapping(src, size as usize) };
    dst
}

pub fn AMAlloc(size: i64) -> *mut u8 {
    MAlloc(size, adam_heap())
}

pub fn ACAlloc(size: i64) -> *mut u8 {
    CAlloc(size, adam_heap())
}

pub fn StrNew(buf: *mut u8, mem_task: *mut CTask) -> *mut u8 {
    mem::str_new(s(buf), heap(mem_task))
}

pub fn AStrNew(buf: *mut u8) -> *mut u8 {
    StrNew(buf, adam_heap())
}

// Memory and strings that are assembly in the original (Kernel/KUtils.HC, StrA.HC)

// HolyC code may name any address, 0 included, which Rust's `copy` and `write_bytes` do
// not allow; those go through `REP MOVSB` and `REP STOSB`, as the original's (StrA.HC).
// The rest use Rust's, which QEMU's emulation runs much faster.
pub fn MemCpy(dst: *mut u8, src: *mut u8, cnt: i64) -> *mut u8 {
    let n = cnt.max(0) as usize;
    if dst.is_null() || src.is_null() {
        // SAFETY: the caller's buffers, as in the original; it copies forward.
        unsafe {
            core::arch::asm!("rep movsb", inout("rdi") dst => _, inout("rsi") src => _,
                inout("rcx") n => _, options(nostack, preserves_flags));
        }
    } else {
        // SAFETY: the caller's buffers; `copy` allows overlap, where MemCpy goes forward.
        unsafe { core::ptr::copy(src, dst, n) };
    }
    dst
}

pub fn MemSet(dst: *mut u8, val: i64, cnt: i64) -> *mut u8 {
    let n = cnt.max(0) as usize;
    if dst.is_null() {
        // SAFETY: the caller's buffer, as in the original.
        unsafe {
            core::arch::asm!("rep stosb", inout("rdi") dst => _, in("al") val as u8,
                inout("rcx") n => _, options(nostack, preserves_flags));
        }
    } else {
        // SAFETY: the caller's buffer.
        unsafe { dst.write_bytes(val as u8, n) };
    }
    dst
}

pub fn MemSetU16(dst: *mut u16, val: i64, cnt: i64) -> *mut u16 {
    for i in 0..cnt.max(0) as usize {
        // SAFETY: the caller's buffer of `cnt` values.
        unsafe { dst.add(i).write_unaligned(val as u16) };
    }
    dst
}

pub fn MemSetU32(dst: *mut u32, val: i64, cnt: i64) -> *mut u32 {
    for i in 0..cnt.max(0) as usize {
        // SAFETY: the caller's buffer of `cnt` values.
        unsafe { dst.add(i).write_unaligned(val as u32) };
    }
    dst
}

pub fn MemSetI64(dst: *mut i64, val: i64, cnt: i64) -> *mut i64 {
    for i in 0..cnt.max(0) as usize {
        // SAFETY: the caller's buffer of `cnt` values.
        unsafe { dst.add(i).write_unaligned(val) };
    }
    dst
}

pub fn CallStkGrow(
    stk_size_threshold: i64,
    stk_size: i64,
    fp_addr: usize,
    argc: i64,
    argv: *const i64,
) -> i64 {
    // SAFETY: the caller passes `argc` arguments for the function at `fp_addr`.
    unsafe {
        let args = core::slice::from_raw_parts(argv, argc.max(0) as usize);
        task::call_stk_grow(stk_size_threshold, stk_size, fp_addr as u64, args)
    }
}

pub fn IntEntrySet(irq: i64, fp_new_hndlr: usize, r#type: i64, dpl: i64) -> *mut u8 {
    let Ok(irq) = u8::try_from(irq) else {
        return null_mut();
    };
    cpu::int_entry_set(irq, fp_new_hndlr as u64, r#type as u8, dpl as u8) as *mut u8
}

pub fn MemCmp(ptr1: *mut u8, ptr2: *mut u8, cnt: i64) -> i64 {
    let n = cnt.max(0) as usize;
    // SAFETY: the caller's buffers of `cnt` bytes.
    let (a, b) = unsafe {
        (
            core::slice::from_raw_parts(ptr1, n),
            core::slice::from_raw_parts(ptr2, n),
        )
    };
    a.cmp(b) as i64
}

pub fn StrCpy(dst: *mut u8, src: *mut u8) {
    if dst.is_null() {
        return;
    }
    let src = s(src);
    // SAFETY: the caller's buffer holds the string and its NUL.
    unsafe {
        core::ptr::copy(src.as_ptr(), dst, src.len());
        dst.add(src.len()).write(0);
    }
}

pub fn StrCmp(st1: *mut u8, st2: *mut u8) -> i64 {
    klib::str::str_cmp(s(st1), s(st2))
}

pub fn StrICmp(st1: *mut u8, st2: *mut u8) -> i64 {
    klib::str::str_icmp(s(st1), s(st2))
}

pub fn StrNCmp(st1: *mut u8, st2: *mut u8, n: i64) -> i64 {
    klib::str::str_ncmp(s(st1), s(st2), n)
}

pub fn StrNICmp(st1: *mut u8, st2: *mut u8, n: i64) -> i64 {
    klib::str::str_nicmp(s(st1), s(st2), n)
}

// Maths that is x87 assembly in the original (Kernel/KMathA.HC)

pub fn Pow10(d: f64) -> f64 {
    klib::pow10(d)
}

pub fn Log10(d: f64) -> f64 {
    klib::log10(d)
}

pub fn Log2(d: f64) -> f64 {
    klib::math::log2(d)
}

pub fn Ln(d: f64) -> f64 {
    klib::math::ln(d)
}

pub fn Exp(d: f64) -> f64 {
    klib::math::exp(d)
}

pub fn Round(d: f64) -> f64 {
    klib::round(d)
}

pub fn Floor(d: f64) -> f64 {
    klib::floor(d)
}

pub fn Ceil(d: f64) -> f64 {
    klib::ceil(d)
}

pub fn Trunc(d: f64) -> f64 {
    klib::math::trunc(d)
}

pub fn Sign(d: f64) -> f64 {
    klib::math::sign(d)
}

pub fn Arg(x: f64, y: f64) -> f64 {
    klib::math::arg(x, y)
}

// Tasks (Kernel/KTask.HC, Sched.HC, KMisc.HC)

pub fn Yield() {
    task::yield_now()
}

pub fn Sleep(mS: i64) {
    task::sleep(mS)
}

pub fn SleepUntil(wake_jiffy: i64) {
    task::sleep_until(wake_jiffy)
}

/// `Spawn` (KTask.HC:242): a `target_cpu` of 0 or more spawns through that core's Seth task.
pub fn Spawn(
    fp_start_addr: usize,
    data: *mut u8,
    task_name: *mut u8,
    target_cpu: i64,
    parent: *mut CTask,
    stk_size: i64,
    flags: i64,
) -> *mut CTask {
    // SAFETY: GS is this core's CCPU.
    let own_seth = unsafe { (*cpu::gs()).seth_task } == cpu::fs();
    // `SpawnQue` through the target's Seth task (KTask.HC:251), except where that task is
    // the caller: it would wait for itself.
    if target_cpu >= 0 && !(own_seth && unsafe { (*cpu::gs()).num } == target_cpu) {
        return crate::job::spawn_que(
            fp_start_addr,
            data,
            task_name,
            target_cpu,
            parent,
            stk_size,
            flags,
        );
    }
    let name = if task_name.is_null() {
        b"Unnamed Task"
    } else {
        s(task_name)
    };
    let queue = flags >> JOBf_ADD_TO_QUE & 1 != 0;
    task::spawn(fp_start_addr as u64, data, name, parent, stk_size, queue)
}

/// `Exit` (KTask.HC:1): in the debugger, the task ends once the debugger returns.
pub fn Exit() {
    // SAFETY: a read of a kernel global.
    if cpu::fs() == unsafe { crate::kbd::SYS_FOCUS_TASK } && IsDbgMode() {
        // SAFETY: `Fs` is the running task.
        unsafe { klib::que::lbts(&raw mut (*cpu::fs()).task_flags, TASKf_KILL_AFTER_DBG) };
        G(INVALID_PTR as *mut u8, null_mut());
        return;
    }
    if !IsDbgMode() {
        SingleUser(false);
    }
    task::exit()
}

// shortcut: `just_break` kills as well; the break path needs `Break`, with step F7.
pub fn Kill(task: *mut CTask, wait: bool, _just_break: bool) -> bool {
    task::kill(task, wait)
}

pub fn Suspend(task: *mut CTask, state: bool) -> bool {
    task::suspend(task, state)
}

pub fn TaskValidate(task: *mut CTask) -> bool {
    task::task_validate(task)
}

pub fn PutExcept(catch_it: bool) {
    task::put_except(catch_it)
}

pub fn IsRaw() -> bool {
    // SAFETY: `Fs` is the running task.
    unsafe { (*cpu::fs()).display_flags >> DISPLAYf_NOT_RAW & 1 == 0 }
}
