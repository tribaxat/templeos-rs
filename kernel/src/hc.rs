//! HolyC in the kernel (plan step 4.2): the `holyc` compiler on the kernel's heaps, tasks
//! and export table. Every task compiles with the same symbol table and back end; a
//! compilation is one `Prs` (Track-F-TempleOS-On-UEFI.md 4.3).
use crate::{cpu, exports, log, mem, print, task};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};
use holyc::prs::{Error, Prs, Shared};
use holyc::run::{Back, Host};
use holyc::sym::Syms;

/// What every compilation shares. Written once by `init`.
static mut STATE: Option<(Shared<Syms>, Shared<Back>)> = None;

/// The unassembler's tables, built by `init` from the opcode tables.
static mut UASM: Option<holyc::uasm::Tables> = None;

pub fn uasm() -> Option<&'static holyc::uasm::Tables> {
    // SAFETY: written once by `init`, before any other task exists; only read afterwards.
    unsafe { (&raw const UASM).as_ref()?.as_ref() }
}

fn state() -> Option<&'static mut (Shared<Syms>, Shared<Back>)> {
    // SAFETY: `STATE` is written once, before the first task compiles. Every user holds
    // the compiler lock, which no task holds while generated code runs, and no reference
    // into the state outlives such a call.
    unsafe { (&raw mut STATE).as_mut()?.as_mut() }
}

/// The compiler lock. The compiler's state is one, shared by every task on every core
/// (I19); the original's compiler state is per task, so it has no such lock. One task at a
/// time runs a compiler operation: from a kernel entry into the compiler to its return.
/// The owner may enter again. It gives the lock up while generated code or a callback that
/// runs HolyC code executes (`unlocked`), so that code may compile in its turn, and when
/// it throws or ends itself (`release`): a throw drops Rust frames without their destructors.
///
/// The word holds the owner's address (aligned to 8) and, in bit 1, a <CTRL-ALT-C> that came
/// while the owner was inside an operation. Giving the lock up takes both in one swap, so a
/// pending break always stays with its own task. A kill of the owner needs no record: its
/// `TASKf_KILL_TASK` stays set and the scheduler passes over the kill until the owner has
/// given the lock up (`defer_end`), so `Kill(task,TRUE)` keeps waiting until the task ends.
static OWNER: AtomicU64 = AtomicU64::new(0);
const BREAK: u64 = 2;
/// The owner's depth of nested operations. Only the owner reads or writes it.
static DEPTH: AtomicU32 = AtomicU32::new(0);
/// The task whose deferred break core 0's next <CTRL-ALT-C> applies (`task::ctrl_alt`).
pub static BREAK_TARGET: AtomicPtr<klib::hc::CTask> = AtomicPtr::new(core::ptr::null_mut());

fn owner() -> *mut klib::hc::CTask {
    (OWNER.load(Ordering::Acquire) & !7) as *mut klib::hc::CTask
}

/// Whether the scheduler must pass over the kill of `task`: true while `task` is inside a
/// compiler operation. Interrupts are off.
pub fn defer_end(task: *mut klib::hc::CTask) -> bool {
    !task.is_null() && owner() == task
}

/// <CTRL-ALT-C> of `task`, which is not running (the scheduler's `ctrl_alt` on its core):
/// true means `task` is inside a compiler operation, and the break is kept for it until it
/// gives the lock up.
pub fn defer_break(task: *mut klib::hc::CTask) -> bool {
    let t = task as u64;
    !task.is_null()
        && (OWNER
            .compare_exchange(t, t | BREAK, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            || OWNER.load(Ordering::Acquire) == t | BREAK)
}

/// `task` gave the lock up with `word` as its last value: a break kept for it is handed to
/// core 0's scheduler with the task's identity (`BREAK_TARGET`). One slot is enough while
/// the scheduler takes it at its next pass; a second break that finds it full is dropped,
/// as a key press would be.
fn freed(task: *mut klib::hc::CTask, word: u64) {
    if word & BREAK != 0
        && BREAK_TARGET
            .compare_exchange(
                core::ptr::null_mut(),
                task,
                Ordering::AcqRel,
                Ordering::Relaxed,
            )
            .is_ok()
    {
        // SAFETY: a flag word HolyC code and the keyboard share.
        unsafe {
            klib::que::lbts(
                &raw mut crate::api::sys_ctrl_alt_flags,
                klib::hc::CTRL_ALT_C,
            )
        };
    }
}

pub fn lock() {
    let me = cpu::fs();
    if owner() == me {
        DEPTH.fetch_add(1, Ordering::Relaxed);
        return;
    }
    while OWNER
        .compare_exchange(0, me as u64, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        task::yield_now();
    }
    DEPTH.store(1, Ordering::Relaxed);
}

pub fn unlock() {
    if DEPTH.fetch_sub(1, Ordering::Relaxed) == 1 {
        let word = OWNER.swap(0, Ordering::Release);
        freed(cpu::fs(), word);
    }
}

/// Gives up the lock `task` holds, whatever its depth: a throw or the task's end.
pub fn release(task: *mut klib::hc::CTask) -> u32 {
    if owner() != task {
        return 0;
    }
    let depth = DEPTH.swap(0, Ordering::Relaxed);
    let word = OWNER.swap(0, Ordering::Release);
    freed(task, word);
    depth
}

/// One compiler operation.
pub fn op<T>(f: impl FnOnce() -> T) -> T {
    lock();
    let r = f();
    unlock();
    r
}

/// Runs `f`, which may run HolyC code, outside the lock the running task holds.
pub fn unlocked<T>(f: impl FnOnce() -> T) -> T {
    let depth = release(cpu::fs());
    let r = f();
    if depth > 0 {
        lock();
        DEPTH.store(depth, Ordering::Relaxed);
    }
    r
}

/// Code-heap memory: the running task's, or Adam's for what must outlive the task.
fn alloc(size: usize, of_task: bool) -> Option<u64> {
    // SAFETY: `Fs` and Adam are live tasks.
    let hc = unsafe {
        if of_task {
            (*cpu::fs()).code_heap
        } else {
            (*task::adam()).code_heap
        }
    };
    Some(mem::malloc(size.max(8) as i64, hc) as u64)
}

fn fun(name: &[u8]) -> Option<u64> {
    exports::fun(name).map(|f| f as usize as u64)
}

/// `Host::put`: `PutS` inside a try, so that a throw out of a key device's HolyC callback
/// never drops the compiler's Rust frames. The compilation then ends with the exception
/// in its error (`Error::throw`), and the owner of the compilation throws it.
fn put(text: &[u8]) -> Option<u64> {
    extern "sysv64" fn run(s: *mut u8) {
        crate::api::PutS(s);
    }
    let mut s = text.to_vec();
    s.push(0);
    // `s` lives in this frame, below the try, so a throw does not skip its destructor.
    if !unlocked(|| task::try_call(run, s.as_mut_ptr())) {
        return None;
    }
    // SAFETY: `Fs` is the running task; `try_call` left the exception in `except_ch`.
    Some(unsafe { (*cpu::fs()).except_ch } as u64)
}

fn call(addr: u64) -> Option<i64> {
    // SAFETY: the back end passes code it has just placed, taking no arguments.
    Some(unlocked(|| unsafe { task::call(addr, &[]) }))
}

/// The answer of a top-level statement is printed by HolyC-visible code.
fn answer(res: i64, raw_type: u8) {
    unlocked(|| crate::api::answer(res, raw_type))
}

/// What a kernel function runs that the kernel does not have: it names the function and
/// throws.
extern "C" fn trap(a: *const i64) -> i64 {
    // SAFETY: the trap stub pushes the address of the function's name.
    let name = unsafe { klib::cstr(*a as *const u8) };
    unbound(&String::from_utf8_lossy(name))
}

/// Names a kernel function the kernel does not have, or not in this form, and throws.
pub fn unbound(name: &str) -> ! {
    log!("unbound: {name}");
    print!("Unbound kernel function {name}\n");
    task::throw(u64::from_le_bytes(*b"Unbound\0"))
}

/// `Fs->hash_table`: the table a compilation defines its symbols in.
fn scope() -> u64 {
    // SAFETY: `Fs` is the running task.
    unsafe { (*cpu::fs()).hash_table as u64 }
}

/// A source file by its absolute name, from the boot drive.
fn read(name: &str) -> Option<Vec<u8>> {
    log!("file {name}"); // a failure during start-up then names the file it stopped in
    // Test hook (`test_mp_faults.py`): with KERNEL_FAULT=cmp_pause, an include of a file
    // named Pause.HC holds the compiler lock for two seconds, then reads as empty.
    if option_env!("KERNEL_FAULT") == Some("cmp_pause") && name.ends_with("/Pause.HC") {
        task::sleep(2000);
        log!("cmp_pause: done in {}", task::name(cpu::fs()));
        return Some(Vec::new());
    }
    let r = crate::ramdisk::read(name.as_bytes());
    // `FileRead` yields when it unlocks the drive (BlkDev/DskBlkDev.HC:25); the compiler's
    // `#include` reads through it in the original. The task keeps the compiler meanwhile.
    task::yield_now();
    r
}

/// `Fs->cur_dir`
fn cwd() -> String {
    // SAFETY: `Fs` is the running task; its directory is a string or NULL.
    String::from_utf8_lossy(unsafe { klib::cstr((*cpu::fs()).cur_dir) }).into_owned()
}

/// A compilation on the shared state.
pub fn prs() -> Option<Prs<'static>> {
    let (syms, back) = state()?;
    let mut p = Prs::new(Box::new(read), false);
    p.syms = syms.clone();
    p.cwd = Some(cwd);
    p.back = Some(back.clone());
    Some(p)
}

/// `blkdev.tmp_filename`, the name `ExePutS` gives its text (`Compiler/CMain.HC:578`),
/// copied at once; `~/Tmp.DD.Z` (`KMain.HC:14`) when it is empty or not UTF-8.
fn tmp_filename() -> String {
    // SAFETY: a string or NULL, as `KernelA.HH` declares it. It is copied before any
    // call into HolyC code, which could free or replace it.
    let name =
        unsafe { klib::cstr((&raw const crate::ramdisk::BLKDEV.tmp_filename).read_unaligned()) };
    let name = core::str::from_utf8(name).ok().filter(|s| !s.is_empty());
    String::from(name.unwrap_or("~/Tmp.DD.Z"))
}

/// `ExePutS` (`Compiler/CMain.HC:621`): compiles and runs `text` in the running task, one
/// statement at a time. `name` (`ExePutS`'s default, `blkdev.tmp_filename`, when `None`),
/// made absolute as `CmpCtrlNew` does (`Lex.HC:48`), is the file name errors show. Code
/// that throws leaves through the caller's try. With `just_load` (`CCF_JUST_LOAD`)
/// nothing is called and the value is 1 (`ExeCmdLine`, `KTask.HC:359`).
pub fn exe(name: Option<&[u8]>, text: &[u8], just_load: bool) -> Result<i64, Error> {
    op(|| {
        let name = name.map_or_else(tmp_filename, |n| String::from_utf8_lossy(n).into_owned());
        let Some(mut p) = prs() else {
            return Ok(0);
        };
        p.just_load = just_load;
        let name = p.abs_name(&name);
        p.text(&name, text)?;
        Ok(if just_load { 1 } else { p.res })
    })
}

/// `CmpBuf` (`Compiler/CMain.HC:157`) without its output: compiles `text` the way `Cmp`
/// does, with the `#ifaot` branches, and runs nothing. The back end has no relocatable
/// output, so no module comes out of it.
pub fn cmp(text: &[u8]) -> Result<(), Error> {
    op(|| {
        let Some(mut p) = prs() else {
            return Ok(());
        };
        p.aot = true;
        p.just_load = true;
        p.text("/Cmp.HC", text).map(|_| ())
    })
}

/// The terminal loop of `UserTaskCont` (`KTask.HC:383`): compiles and runs what is
/// typed at the prompt, line after line. It returns only with a compile error.
pub fn cmd_line() -> Result<(), Error> {
    cmd_line_until(|| false)
}

/// `cmd_line` until `stop` says so before a line is read: the debugger's command line
/// ends with `G` (KDbg.HC:461).
pub fn cmd_line_until(stop: fn() -> bool) -> Result<(), Error> {
    op(|| {
        let Some(mut p) = prs() else {
            return Ok(());
        };
        p.more = Some(Box::new(move || {
            unlocked(|| (!stop()).then(crate::api::cmd_line_pmt))
        }));
        p.text("CmdLine", b"").map(|_| ())
    })
}

/// A task's hash table is being deleted: the compiler forgets the symbols it held.
pub fn table_gone(table: *mut klib::hc::CHashTable) {
    op(|| {
        if let Some((syms, _)) = state() {
            syms.drop_table(table as u64);
        }
    })
}

/// `PassTrace` (CMisc.HC:50-56), on the compiler's services (`Svc::pass_trace`).
pub fn pass_trace(i: i64) -> i64 {
    op(|| state().map_or(0, |(_, back)| back.svc.pass_trace(i)))
}

/// A define made by running code (`DefineLoad`): the compiler expands it from now on.
pub fn define(name: &[u8], text: &[u8]) {
    op(|| {
        if let Some((syms, _)) = state() {
            syms.add(name.to_vec(), holyc::sym::Sym::Define(text.to_vec()));
        }
    })
}

/// `SysDefinesLoad` (`KDefine.HC:96`): the lists `Print` reads for `%Z`, in Adam's table
/// and in the compiler's.
fn sys_defines() {
    // SAFETY: runs in Adam before other tasks; the table and its entries are Adam's.
    unsafe {
        let table = (*task::adam()).hash_table;
        if !klib::hash::sys_defines_load(table, (*task::adam()).data_heap) {
            return;
        }
        for i in 0..=(*table).mask {
            let mut h = *(*table).body.add(i as usize);
            while !h.is_null() {
                if i64::from((*h).r#type) & klib::hc::HTT_DEFINE_STR != 0 {
                    define(klib::cstr((*h).str), &klib::hash::define_bytes(h.cast()));
                }
                h = (*h).next;
            }
        }
    }
}

/// Makes the compiler and compiles the kernel headers, as `StartOS.HC:1-12` does, and the
/// header of the port's own functions; the patched `StartOS.HC` leaves them out.
pub fn init() -> Result<(), String> {
    let host = Host {
        alloc,
        fun,
        data: exports::data,
        call,
        fs: 0,
        trap: trap as *const () as usize as u64,
        abort: 0,
        except: Some(task::hc_except()),
        answer: Some(answer),
        last_fun: Some(crate::api::last_fun),
        put,
        serve: Some(|on| if on { lock() } else { unlock() }),
        task: Some(|| cpu::fs() as u64),
    };
    let mut syms = Syms::new();
    syms.scope = Some(scope);
    for (name, addr) in crate::api::labels() {
        syms.add(name.to_vec(), holyc::sym::Sym::Export(addr));
    }
    let ops = read("/Compiler/OpCodes.DD").unwrap_or_default();
    syms.load_opcodes(&ops).map_err(|e| String::from(e.msg))?;
    let tables = holyc::uasm::Tables::new(&syms);
    // SAFETY: runs once in Adam, before any other task exists.
    unsafe { (&raw mut UASM).write(Some(tables)) };
    let back = Back::new(host).ok_or("no code heap for the compiler")?;
    // SAFETY: runs once in Adam, before any other task exists.
    unsafe { (&raw mut STATE).write(Some((Shared::new(syms), Shared::new(back)))) };
    sys_defines();
    let start = "public extern I8i Option(I64i num,I8i val);\nOption(0,0);\n\
                 #include \"/Kernel/KernelA.HH\"\n#include \"/Compiler/CompilerA.HH\"\n\
                 #include \"/Kernel/KernelB.HH\"\n#include \"/Kernel/KernelC.HH\"\n\
                 #include \"/Compiler/CompilerB.HH\"\n#include \"/Kernel/KernelUEFI.HH\"\n";
    exe(Some(b"/StartOS.HC"), start.as_bytes(), false)
        .map(|_| ())
        .map_err(|e| String::from_utf8_lossy(e.text().trim_ascii_end()).into_owned())?;
    op(bind_call_stk_grow);
    Ok(())
}

/// Points `CallStkGrow`'s slot, and `HashFind`'s entry, at the kernel's HolyC-convention
/// entry, which grows through the thunk the slot held. Without the slot the thunk stays.
fn bind_call_stk_grow() {
    let Some((syms, back)) = state() else { return };
    let name = b"CallStkGrow";
    let Some(&holyc::sym::Sym::Fun(f)) = syms.find(name) else {
        log!("CallStkGrow: no declaration, the thunk stays");
        return;
    };
    let Some(slow) = back.fun_addr(f) else {
        log!("CallStkGrow: no export, the thunk stays");
        return;
    };
    let entry = task::stk_grow_entry(slow);
    if back.bind(f, entry).is_ok() {
        back.publish(syms, name, &holyc::sym::Sym::Fun(f), entry);
    }
}
