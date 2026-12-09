//! HolyC in the kernel (plan step 4.2): the `holyc` compiler on the kernel's heaps, tasks
//! and export table. Every task compiles with the same symbol table and back end; a
//! compilation is one `Prs` (Track-F-TempleOS-On-UEFI.md 4.3).
use crate::{cpu, exports, log, mem, print, task};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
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
    // SAFETY: `STATE` is written once, before the first task compiles; tasks switch
    // only inside generated code, and no reference into the state outlives such a call.
    unsafe { (&raw mut STATE).as_mut()?.as_mut() }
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

/// An exception compiler output threw (`put`), to throw again once the compiler's Rust
/// frames have returned. 0 when there is none.
static mut PUT_THROW: u64 = 0;

/// `Host::put`: `PutS` inside a try, so that a throw out of a key device's HolyC callback
/// never drops the compiler's Rust frames. The compilation then ends, and its caller
/// throws the exception again (`rethrow`).
fn put(text: &[u8]) -> u64 {
    extern "sysv64" fn run(s: *mut u8) {
        crate::api::PutS(s);
    }
    let mut s = text.to_vec();
    s.push(0);
    // `s` lives in this frame, below the try, so a throw does not skip its destructor.
    if !task::try_call(run, s.as_mut_ptr()) {
        return 0;
    }
    // SAFETY: `Fs` is the running task; `try_call` left the exception in `except_ch`.
    let ch = unsafe { (*cpu::fs()).except_ch } as u64;
    // SAFETY: tasks switch only inside HolyC code; nothing else writes it meanwhile.
    unsafe { (&raw mut PUT_THROW).write(ch) };
    ch
}

/// Throws the exception `put` caught during a compilation, after `p` and `r` are dropped.
fn rethrow<T>(p: Prs, r: Result<T, Error>) -> Result<T, Error> {
    // SAFETY: as in `put`.
    let ch = unsafe { (&raw mut PUT_THROW).replace(0) };
    if ch != 0 {
        drop(p);
        drop(r);
        task::throw(ch);
    }
    r
}

fn call(addr: u64) -> Option<i64> {
    // SAFETY: the back end passes code it has just placed, taking no arguments.
    Some(unsafe { task::call(addr, &[]) })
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
    crate::ramdisk::read(name.as_bytes())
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

/// `ExePutS` (`Compiler/CMain.HC:621`): compiles and runs `text` in the running task, one
/// statement at a time. `name` is the file name errors show. Code that throws leaves
/// through the caller's try. With `just_load` (`CCF_JUST_LOAD`) nothing is called and
/// the value is 1 (`ExeCmdLine`, `KTask.HC:359`).
pub fn exe(name: &str, text: &[u8], just_load: bool) -> Result<i64, Error> {
    let Some(mut p) = prs() else {
        return Ok(0);
    };
    p.just_load = just_load;
    let r = p
        .text(name, text)
        .map(|_| if just_load { 1 } else { p.res });
    rethrow(p, r)
}

/// `CmpBuf` (`Compiler/CMain.HC:157`) without its output: compiles `text` the way `Cmp`
/// does, with the `#ifaot` branches, and runs nothing. The back end has no relocatable
/// output, so no module comes out of it.
pub fn cmp(text: &[u8]) -> Result<(), Error> {
    let Some(mut p) = prs() else {
        return Ok(());
    };
    p.aot = true;
    p.just_load = true;
    let r = p.text("/Cmp.HC", text).map(|_| ());
    rethrow(p, r)
}

/// The terminal loop of `UserTaskCont` (`KTask.HC:383`): compiles and runs what is
/// typed at the prompt, line after line. It returns only with a compile error.
pub fn cmd_line() -> Result<(), Error> {
    cmd_line_until(|| false)
}

/// `cmd_line` until `stop` says so before a line is read: the debugger's command line
/// ends with `G` (KDbg.HC:461).
pub fn cmd_line_until(stop: fn() -> bool) -> Result<(), Error> {
    let Some(mut p) = prs() else {
        return Ok(());
    };
    p.more = Some(Box::new(move || (!stop()).then(crate::api::cmd_line_pmt)));
    let r = p.text("CmdLine", b"").map(|_| ());
    rethrow(p, r)
}

/// A task's hash table is being deleted: the compiler forgets the symbols it held.
pub fn table_gone(table: *mut klib::hc::CHashTable) {
    if let Some((syms, _)) = state() {
        syms.drop_table(table as u64);
    }
}

/// A define made by running code (`DefineLoad`): the compiler expands it from now on.
pub fn define(name: &[u8], text: &[u8]) {
    if let Some((syms, _)) = state() {
        syms.add(name.to_vec(), holyc::sym::Sym::Define(text.to_vec()));
    }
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
        answer: Some(crate::api::answer),
        last_fun: Some(crate::api::last_fun),
        put,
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
    exe("/StartOS.HC", start.as_bytes(), false)
        .map(|_| ())
        .map_err(|e| alloc::format!("{}:{}: {}", e.file, e.line, e.msg))?;
    bind_call_stk_grow();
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
