//! The parts of `Kernel/KDbg.HC` and `Kernel/KExcept.HC` that need no debugger: frame
//! walks, pointer checks, dumps, `Break` and `throw`. `Dbg` and `Panic` dump and halt
//! until the debugger of phase 5 (Track-F-TempleOS-On-UEFI.md 4.8).
use super::strs::{format, puts, puts_vec};
use super::{Free, blkdev, s};
use crate::{cpu, hc, task, timer};
use alloc::vec::Vec;
use core::ptr::null_mut;
use klib::hc::*;
use klib::que::{bt, lbtr, lbts};

/// The argument slots of the HolyC call being served. Each generated wrapper stores them
/// first, so `Caller` can walk the HolyC frames from the thunk's frame, which lies just
/// below: `[slots-16]` is the caller's RBP and `[slots-8]` its return address.
/// One per core: two cores serve HolyC calls at once.
static mut FRAMES: [*const i64; MP_PROCESSORS_NUM as usize] =
    [null_mut(); MP_PROCESSORS_NUM as usize];

pub fn frame(p: *const i64) {
    // SAFETY: this core's entry; tasks switch only inside HolyC code.
    unsafe { (&raw mut FRAMES[core()]).write(p) };
}

/// The frame this core's current kernel call stored.
fn frame_now() -> *const i64 {
    // SAFETY: as in `frame`.
    unsafe { (&raw const FRAMES[core()]).read() }
}

fn core() -> usize {
    // SAFETY: GS is this core's CCPU once HolyC code runs.
    (unsafe { (*cpu::gs()).num } as usize).min(MP_PROCESSORS_NUM as usize - 1)
}

/// `ChkOnStk` (KDbg.HC:16): whether `p` lies in the stack of `t`.
fn on_stk(p: *const u8, t: *mut CTask) -> bool {
    // SAFETY: a live task and its stack record.
    unsafe {
        let stk = (*t).stk;
        if stk.is_null() {
            return false;
        }
        let base = (&raw const (*stk).stk_base).cast::<u8>();
        base <= p && p < base.wrapping_add((*stk).stk_size as usize)
    }
}

/// Walks `num` frames up from `rbp` in the stack of `t` and returns the return address
/// stored above the frame reached.
fn walk(mut rbp: *const *const u8, mut num: i64, t: *mut CTask) -> *mut u8 {
    // SAFETY: each frame is checked to lie in the task's stack before it is read.
    unsafe {
        while num > 0 {
            num -= 1;
            if !on_stk(rbp.cast(), t) {
                return null_mut();
            }
            let next = *rbp as *const *const u8;
            if rbp >= next || !on_stk(next.cast(), t) {
                return null_mut();
            }
            rbp = next;
        }
        if !on_stk(rbp.cast(), t) {
            return null_mut();
        }
        *rbp.add(1) as *mut u8
    }
}

pub fn Caller(num: i64) -> *mut u8 {
    // SAFETY: read once; the thunk's frame of the current call.
    let rbp = frame_now().wrapping_sub(2) as *const *const u8;
    walk(rbp, num, cpu::fs())
}

pub fn TaskCaller(t: *mut CTask, num: i64, saved_context: bool) -> *mut u8 {
    let t = if t.is_null() { cpu::fs() } else { t };
    if !saved_context && t == cpu::fs() {
        return Caller(num + 1);
    }
    if !task::task_validate(t) {
        return null_mut();
    }
    // SAFETY: a valid task that is not running; its saved registers point into its stack.
    unsafe {
        if num == 0 {
            // A task that yielded resumes at a `RET`; the return address is on its stack.
            if (*t).rip != task::yield_ret() {
                return (*t).rip as *mut u8;
            }
            let rsp = (*t).rsp as *const *mut u8;
            return if on_stk(rsp.cast(), t) {
                *rsp
            } else {
                null_mut()
            };
        }
        walk((*t).rbp as *const *const u8, num - 1, t)
    }
}

/// `StrPrintJoin` of a format the kernel writes.
fn fmt(f: &core::ffi::CStr, argv: &[i64]) -> Vec<u8> {
    format(
        f.as_ptr().cast_mut().cast(),
        argv.len() as i64,
        argv.as_ptr(),
    )
}

/// `CallerRep` (KDbg.HC:152): the return address above each frame from `rbp` up.
pub fn CallerRep(rbp: *mut *mut u8, task: *mut CTask) {
    let task = if task.is_null() { cpu::fs() } else { task };
    let mut rbp = if !rbp.is_null() {
        rbp as *const *const u8
    } else if task == cpu::fs() {
        // SAFETY: read once; the thunk's frame of this call.
        frame_now().wrapping_sub(2).cast()
    } else {
        // SAFETY: a task's saved register.
        unsafe { (*task).rbp as *const *const u8 }
    };
    let mut out = b"CallerRep:\n".to_vec();
    while on_stk(rbp.cast(), task) {
        let ptr = rbp.wrapping_add(1);
        // SAFETY: `rbp` and the word above it lie in the task's stack.
        let (ret, next) = unsafe { (*ptr as i64, *rbp) };
        out.extend(fmt(c"%08X:%08tX:%P\n", &[ptr as i64, ret, ret]));
        if rbp as u64 >= next as u64 {
            break;
        }
        rbp = next.cast();
    }
    puts_vec(out);
}

/// `StkRep` (KDbg.HC:104): 32 words of the stack, each named, the return addresses of
/// frames in red.
pub fn StkRep(task: *mut CTask) {
    const LEN: usize = 32; // STK_REP_LEN
    let task = if task.is_null() { cpu::fs() } else { task };
    if !task::task_validate(task) {
        return;
    }
    let mut my = [0i64; LEN];
    // SAFETY: the running task's thunk frame, or a stopped task's saved registers; the
    // words copied lie at the top of its stack, as in the original.
    let (rsp, mut rbp, mut addr) = unsafe {
        let (rsp, rbp) = if task == cpu::fs() {
            let f = frame_now();
            (f.wrapping_add(1), *f.wrapping_sub(2))
        } else {
            ((*task).rsp as *const i64, (*task).rbp)
        };
        core::ptr::copy_nonoverlapping(rsp, my.as_mut_ptr(), LEN);
        let addr = if (*task).rip == task::yield_ret() {
            *rsp
        } else {
            (*task).rip
        };
        (rsp, rbp, addr)
    };
    let fs = cpu::fs();
    // SAFETY: `Fs` is the running task; its table is swapped so `%P` names the
    // symbols of `task`, and put back below.
    let old = unsafe {
        let old = (*fs).hash_table;
        (*fs).hash_table = (*task).hash_table;
        old
    };
    let mut out = Vec::new();
    for i in 0..LEN {
        out.extend(fmt(
            c"%08X [RSP+%04X]: %016X ",
            &[rsp.wrapping_add(i) as i64, i as i64 * 8, my[i]],
        ));
        while on_stk(rbp as *const u8, task) {
            let j = (rbp - rsp as i64) >> 3;
            if j < 0 || j >= i as i64 {
                break;
            }
            addr = my[j as usize + 1];
            if rbp >= my[j as usize] {
                break;
            }
            rbp = my[j as usize];
        }
        if my[i] == addr {
            out.extend_from_slice(b"$RED$");
        }
        out.extend(fmt(c"%P$FG$\n", &[my[i]]));
    }
    out.push(b'\n');
    // SAFETY: as above.
    unsafe { (*fs).hash_table = old };
    puts_vec(out);
}

pub fn ChkPtr(p: *mut u8) -> bool {
    // Every page below `mem_mapped_space` is identity-mapped and present (`paging::init`),
    // so the page table the original asks has nothing more to say.
    // SAFETY: a read of a variable written once at boot.
    !p.is_null() && p < unsafe { (&raw const super::mem_mapped_space).read() }
}

pub fn UnusedStk(t: *mut CTask) -> i64 {
    let t = if t.is_null() { cpu::fs() } else { t };
    let rsp = if t == cpu::fs() {
        let r: u64;
        // SAFETY: reads RSP.
        unsafe { core::arch::asm!("mov {}, rsp", out(reg) r) };
        r as i64
    } else {
        // SAFETY: a live task.
        unsafe { (*t).rsp }
    };
    // SAFETY: a live task's stack record.
    rsp - unsafe { (&raw const (*(*t).stk).stk_base) } as i64
}

pub fn TaskRegAddr(t: *mut CTask, reg_num: i64) -> *mut i64 {
    // SAFETY: the caller passes a task; only addresses of its members are taken.
    unsafe {
        (match reg_num {
            0 => &raw mut (*t).rax,
            1 => &raw mut (*t).rcx,
            2 => &raw mut (*t).rdx,
            3 => &raw mut (*t).rbx,
            4 => &raw mut (*t).rsp,
            5 => &raw mut (*t).rbp,
            6 => &raw mut (*t).rsi,
            7 => &raw mut (*t).rdi,
            8 => &raw mut (*t).r8,
            9 => &raw mut (*t).r9,
            10 => &raw mut (*t).r10,
            11 => &raw mut (*t).r11,
            12 => &raw mut (*t).r12,
            13 => &raw mut (*t).r13,
            14 => &raw mut (*t).r14,
            15 => &raw mut (*t).r15,
            _ => return null_mut(),
        })
        .cast()
    }
}

pub fn RawPrint(ms: i64, fmt: *mut u8, argc: i64, argv: *const i64) {
    let text = format(fmt, argc, argv);
    let fs = cpu::fs();
    let was_raw = super::Raw(true);
    // SAFETY: the running task's flags.
    let filter = unsafe { lbtr(&raw mut (*fs).task_flags, TASKf_INPUT_FILTER_TASK) };
    puts_vec(text);
    timer::busy(ms << 10);
    if filter {
        // SAFETY: as above.
        unsafe { lbts(&raw mut (*fs).task_flags, TASKf_INPUT_FILTER_TASK) };
    }
    super::Raw(was_raw);
}

pub fn D(addr: *mut u8, cnt: i64, show_offset: bool) {
    if cnt > 0 {
        bad_addr(addr as u64, cnt as u64);
    }
    let mut out = alloc::vec::Vec::new();
    let mut at = 0i64;
    while at < cnt {
        let n = (cnt - at).min(16);
        let p = addr.wrapping_add(at as usize);
        if show_offset {
            out.extend_from_slice(alloc::format!("{at:08X} ").as_bytes());
        } else {
            out.extend_from_slice(alloc::format!("{:010X} ", p as u64).as_bytes());
        }
        // SAFETY: the caller asks for this memory, which `bad_addr` found mapped.
        let bytes = unsafe { core::slice::from_raw_parts(p, n as usize) };
        for b in bytes {
            out.extend_from_slice(alloc::format!("{b:02X} ").as_bytes());
        }
        out.resize(out.len() + 3 * (16 - n as usize), b' ');
        for &b in bytes {
            out.push(
                if b < CH_SHIFT_SPACE as u8 || b == CH_BACKSPACE as u8 || b == b'$' {
                    b'.'
                } else {
                    b
                },
            );
        }
        out.push(b'\n');
        at += n;
    }
    puts_vec(out);
}

pub fn Panic(msg: *mut u8, msg_num: i64, panic: bool) {
    if !task::started() {
        // No task to run the debugger in yet: say what it was and halt.
        let text = alloc::string::String::from_utf8_lossy(s(msg)).into_owned();
        task::panic(&text, msg_num as u64);
    }
    x86_64::instructions::interrupts::without_interrupts(|| {
        // SAFETY: plain stores into `dbg`.
        unsafe {
            let d = &raw mut super::dbg;
            (*d).msg = msg;
            (*d).msg_num = msg_num;
            (*d).panic = panic as i8;
        }
        cpu::int_dbg();
    })
}

pub fn Dbg(msg: *mut u8, msg_num: i64) {
    Panic(msg, msg_num, false)
}

// The debugger (KDbg.HC:443-652). It is a nested command line in the task that faulted,
// in raw mode, with single-user mode keeping the other tasks and the window manager out.

fn sema_bit(sema: i64, val: Option<bool>) -> bool {
    // SAFETY: an element of the semaphore array.
    unsafe {
        let p = (&raw mut task::SYS_SEMAS[sema as usize]).cast::<u8>();
        match val {
            Some(true) => lbts(p, 0),
            Some(false) => lbtr(p, 0),
            None => bt(p, 0),
        }
    }
}

pub fn SingleUser(val: bool) -> bool {
    sema_bit(SEMA_SINGLE_USER, Some(val))
}

pub fn IsSingleUser() -> bool {
    sema_bit(SEMA_SINGLE_USER, None)
}

pub fn DbgMode(val: bool) -> bool {
    sema_bit(SEMA_DBG_MODE, Some(val))
}

pub fn IsDbgMode() -> bool {
    sema_bit(SEMA_DBG_MODE, None)
}

/// Set by `G` in the debugger; the debugger's command line ends before its next line.
static mut DBG_GO: bool = false;
/// How many debugger command lines run, one inside the other.
static mut DBG_DEPTH: i64 = 0;

fn dbg_go() -> bool {
    // SAFETY: read and cleared by the running task only; tasks do not switch in the
    // debugger.
    unsafe { (&raw mut DBG_GO).replace(false) }
}

/// `BptFind` (KDbg.HC:343): the breakpoint of `task` at `addr`, taken out of its list
/// with `rem`.
fn bpt_find(addr: u64, task: *mut CTask, rem: bool) -> Option<*mut CBpt> {
    x86_64::instructions::interrupts::without_interrupts(|| {
        let mut res = None;
        // SAFETY: a valid task; its breakpoint list holds records this module made.
        unsafe {
            let mut link = &raw mut (*task).bpt_lst;
            let mut b = (*task).bpt_lst;
            while !b.is_null() {
                let next = (*b).next;
                if (*b).addr as u64 == addr {
                    res = Some(b);
                    if rem {
                        link.write_unaligned(next);
                    } else {
                        link = &raw mut (*b).next;
                    }
                } else {
                    link = &raw mut (*b).next;
                }
                b = next;
            }
        }
        res
    })
}

pub fn BptFind(needle_addr: *mut u8, haystack_task: *mut CTask, rem: bool) -> *mut CBpt {
    let task = if haystack_task.is_null() {
        cpu::fs()
    } else {
        haystack_task
    };
    bpt_find(needle_addr as u64, task, rem).unwrap_or(null_mut())
}

/// `BptS` (KDbg.HC:366): TRUE if there was one already.
pub fn BptS(addr: *mut u8, task: *mut CTask, live: bool) -> bool {
    let task = if task.is_null() { cpu::fs() } else { task };
    bad_addr(addr as u64, 1);
    x86_64::instructions::interrupts::without_interrupts(|| {
        if bpt_find(addr as u64, task, false).is_some() {
            return true;
        }
        let b = super::CAlloc(size_of::<CBpt>() as i64, task) as *mut CBpt;
        // SAFETY: a fresh record; `addr` is code the caller names, as in the original.
        unsafe {
            (*b).addr = addr;
            (*b).val = *addr;
            (*b).next = (*task).bpt_lst;
            (*task).bpt_lst = b;
            if task == cpu::fs() && live {
                *addr = OC_BPT as u8;
            }
        }
        false
    })
}

/// `BptR` (KDbg.HC:387): TRUE if there was one.
pub fn BptR(addr: *mut u8, task: *mut CTask, live: bool, rem: bool) -> bool {
    let task = if task.is_null() { cpu::fs() } else { task };
    x86_64::instructions::interrupts::without_interrupts(|| {
        let Some(b) = bpt_find(addr as u64, task, rem) else {
            return false;
        };
        // SAFETY: a record of the list; its address held the byte it keeps.
        unsafe {
            if task == cpu::fs() && live {
                *(*b).addr = (*b).val;
            }
        }
        if rem {
            Free(b.cast());
        }
        true
    })
}

/// `B` (KDbg.HC:404): toggles a breakpoint; TRUE if it was removed.
pub fn B(addr: *mut u8, task: *mut CTask, live: bool) -> bool {
    let task = if task.is_null() { cpu::fs() } else { task };
    x86_64::instructions::interrupts::without_interrupts(|| {
        if bpt_find(addr as u64, task, false).is_some() {
            BptR(addr, task, live, true)
        } else {
            BptS(addr, task, live);
            false
        }
    })
}

/// `B2` (KDbg.HC:419): removes all breakpoints of `task`; returns how many.
pub fn B2(task: *mut CTask, live: bool) -> i64 {
    let task = if task.is_null() { cpu::fs() } else { task };
    x86_64::instructions::interrupts::without_interrupts(|| {
        let mut n = 0;
        // SAFETY: a valid task; its list holds records this module made.
        unsafe {
            let mut b = (*task).bpt_lst;
            (*task).bpt_lst = null_mut();
            while !b.is_null() {
                let next = (*b).next;
                if task == cpu::fs() && live {
                    *(*b).addr = (*b).val;
                }
                Free(b.cast());
                b = next;
                n += 1;
            }
        }
        n
    })
}

/// The breakpoints of `task` into its code (`OC_BPT`), or the original bytes back, as the
/// scheduler does when it switches the task in and out (Sched.HC:89, :106).
pub fn bpts_live(task: *mut CTask, live: bool) {
    // SAFETY: a valid task; its list holds records this module made.
    unsafe {
        let mut b = (*task).bpt_lst;
        while !b.is_null() {
            *(*b).addr = if live { OC_BPT as u8 } else { (*b).val };
            b = (*b).next;
        }
    }
}

/// `S` (KDbg.HC:479): runs one instruction of `task`, with its breakpoints out.
pub fn S(ip: *mut u8, task: *mut CTask) {
    let task = if task.is_null() { cpu::fs() } else { task };
    x86_64::instructions::interrupts::without_interrupts(|| {
        // SAFETY: a valid task; plain members.
        unsafe {
            if ip as i64 != INVALID_PTR {
                (*task).rip = ip as i64;
            }
            lbts(&raw mut (*task).task_flags, TASKf_DISABLE_BPTS);
            lbts(&raw mut (*task).rflags, RFLAGf_TRAP);
        }
        task::suspend(task, false);
        if task == cpu::fs() {
            // SAFETY: as for `dbg_go`.
            if IsDbgMode() && unsafe { DBG_DEPTH } > 0 {
                // SAFETY: as above.
                unsafe { DBG_GO = true };
            }
        } else {
            super::Exit();
        }
    })
}

pub fn Dm(addr: *mut u8, cnt: i64) {
    D(addr, cnt, false)
}

/// `Da` (KDbg.HC:209): words of memory with their symbols.
/// Where the original faults on a bad address and enters the debugger, the port reads in
/// Rust code, where a fault halts the machine; it throws `'BadAddr'` instead. Nothing
/// owned is held by the callers at this point.
fn bad_addr(addr: u64, len: u64) {
    if !addr_ok(addr, len) {
        task::throw(u64::from_le_bytes(*b"BadAddr\0"));
    }
}

/// Whether the `len` bytes at `addr` lie in mapped memory, without wrapping.
fn addr_ok(addr: u64, len: u64) -> bool {
    let last = addr.checked_add(len.max(1) - 1);
    ChkPtr(addr as *mut u8) && last.is_some_and(|l| ChkPtr(l as *mut u8))
}

pub fn Da(addr: *mut *mut u8, cnt: i64) {
    bad_addr(addr as u64, (cnt.max(1) as u64).saturating_mul(8));
    let mut out = Vec::new();
    for i in 0..cnt.max(0) as usize {
        let p = addr.wrapping_add(i);
        // SAFETY: the words are mapped (`bad_addr`).
        let v = unsafe { p.read_unaligned() } as i64;
        out.extend(fmt(c"%08X:%08X,%P\n", &[p as i64, v, v]));
    }
    puts_vec(out);
}

/// `Dr` (KDbg.HC:328): the registers a task saved.
pub fn Dr(task: *mut CTask) {
    let task = if task.is_null() { cpu::fs() } else { task };
    let mut out = Vec::new();
    for i in 0..16 {
        // SAFETY: a register slot of a valid task.
        let v = unsafe { *TaskRegAddr(task, i) };
        out.extend(fmt(c"%3Z:%016X\n", &[i, c"ST_U64_REGS".as_ptr() as i64, v]));
    }
    // SAFETY: as above.
    out.extend(fmt(c"RIP:%016X\n", &[unsafe { (*task).rip }]));
    puts_vec(out);
}

/// `Help` (StrB.HC:115).
pub fn Help() {
    if IsDbgMode() {
        DbgHelp();
    } else {
        let mut cmd = *b"Type(\"::/Doc/HelpIndex.DD\");DocTop;View;\0";
        super::PopUp(cmd.as_mut_ptr(), null_mut(), null_mut());
    }
}

/// `G` (KDbg.HC:443): resumes `task`, at `ip` unless it is `INVALID_PTR`.
pub fn G(ip: *mut u8, task: *mut CTask) {
    let task = if task.is_null() { cpu::fs() } else { task };
    // SAFETY: the debugger's task or one the caller names; plain members.
    unsafe {
        if ip as i64 != INVALID_PTR {
            (*task).rip = ip as i64;
        }
        if bpt_find((*task).rip as u64, task, false).is_some() {
            puts(
                b"\nDo one of the following, first:\n\
                >S;\t\t\t//Single step\n\
                >B2;\t\t\t//Clear all break points\n\
                >G2;\t\t\t//Clear all break points and Go\n\n\
                After resuming, <CTRL-ALT-n> next focus task\n\
                After resuming, <CTRL-ALT-v> flushes scrn VGA cache\n",
            );
            return;
        }
        lbtr(&raw mut (*task).task_flags, TASKf_DISABLE_BPTS);
        lbtr(&raw mut (*task).rflags, RFLAGf_TRAP); // no single step
    }
    task::suspend(task, false);
    if task == cpu::fs() {
        // SAFETY: as for `dbg_go`.
        if IsDbgMode() && unsafe { DBG_DEPTH } > 0 {
            puts(b"Exit Dbg\n");
            // SAFETY: as for `dbg_go`.
            unsafe { DBG_GO = true };
        }
    } else {
        super::Exit();
    }
}

/// `G2` (KDbg.HC:469): removes all breakpoints, gives the focus back and goes.
pub fn G2(ip: *mut u8, task: *mut CTask) {
    let task = if task.is_null() { cpu::fs() } else { task };
    B2(task, true);
    // SAFETY: `ext` holds the functions Adam installed.
    let focus = unsafe { super::EXTS[EXT_WIN_FOCUS as usize] };
    if focus != 0 {
        // SAFETY: Adam's `WinFocus` takes the task; `dbg` is a kernel global.
        unsafe {
            task::call(
                focus as u64,
                &[(&raw const super::dbg.focus_task).read_unaligned() as i64],
            )
        };
    }
    super::VGAFlush();
    G(ip, task);
}

pub fn DbgHelp() {
    puts(
        b"\n\
        The cmd line is basically the same as normal.\tHere are some common\n\
        debugging commands.\n\n\
        >EdLite(\"FileName\");\t\t//Edit file.\n\
        >D(0x100000);\t\t\t//Dump page tables.\n\
        >Dm(0x100000);\t\t\t//Dump page tables.\n\
        >Dm(Fs,sizeof(CTask));\t\t//Dump current task record.\n\
        >ClassRep(Fs,\"CTask\",1);\t//Dump current task record.\n\
        >ClassRep(Fs,,1);\t\t//(It knows lastclass.)\n\
        >CallerRep;\t\t\t//Stack trace report.\n\
        >Da(_RSP);\t\t\t//Dump stk.\n\
        >Dr;\t\t\t\t//Dump Regs.\n\
        >1+2*3+&Print;\t\t\t//Show calculation res.\n\
        >*(0x70000)(I64 *)=0x123456789;\t//Assign value to 0x70000-0x70007.\n\
        >_RAX=0x1234;\t\t\t//Set RAX to 0x1234.\n\
        >_RIP=&Break;\t\t//Set RIP.\n\
        >I64 i;\t\t\t\t//Declare variable.\n\
        >i=_RCX+_RDX;\t\t\t//Assign to variable.\n\
        >U(&Print+0x8);\t\t\t//Unassemble Print.\n\
        >Uf(\"Print\");\t\t\t//Unassembler function \"Print\".\n\
        >Man(\"Print\");\t\t\t//Edit Src for \"Print\".\n\
        >E(_RIP);\t\t\t//Edit Src Code.\n\
        >Fix;\t\t\t\t//Edit Last Err Src Code.\n\
        >B(&Main+0x20);\t\t\t//Toggle break point.\n\
        >B2;\t\t\t\t//Clear all break points.\n\
        >S;\t\t\t\t//Single step.\n\
        >G;\t\t\t\t//Resume execution.\n\
        >G2;\t\t\t\t//B2;VGAFlush;WinFocus;G;\n\
        >Exit;\t\t\t\t//Exit (kill) task.\n\n\
        After resuming, <CTRL-ALT-n> next focus task.\n\
        After resuming, <CTRL-ALT-v> flushes scrn VGA cache.\n\n",
    );
}

/// `Dbg2` (KDbg.HC:535): the command line, reading the keyboard by polling.
fn dbg2() {
    let fs = cpu::fs();
    // SAFETY: `dbg` is a kernel global.
    let d = &raw mut super::dbg;
    // SAFETY: as above; `Fs` is the running task.
    unsafe {
        if (*d).panic != 0 {
            let rip = (*fs).rip as u64;
            // The original faults again on a bad `rip`; here `ui` would throw out of the
            // fault entry, so the line is left out.
            if addr_ok(rip, 32) {
                if super::IsRaw() {
                    puts_vec(ui(rip, 64, false).0);
                } else {
                    unasm(rip, 1, 64, false);
                }
            }
        } else {
            (*d).panic = 1;
        }
    }
    // SAFETY: `Fs` is the running task; the other members are kernel globals. Tasks do not
    // switch here, so nothing else changes them in between.
    let (old_waiting, old_inhibit, old_getstr2) = unsafe {
        let w = lbtr(&raw mut (*fs).task_flags, TASKf_AWAITING_MSG);
        let i = (*fs).win_inhibit;
        (*fs).win_inhibit = WIG_USER_TASK_DFT as u32;
        crate::kbd::SYS_FOCUS_TASK = fs;
        #[cfg(dev_debugkey_trace)]
        crate::debugkey_trace::record(crate::debugkey_trace::Site::ResetBefore, 0, 0, 0);
        crate::kbd::debugger_reset();
        #[cfg(dev_debugkey_trace)]
        crate::debugkey_trace::record(crate::debugkey_trace::Site::ResetAfter, 0, 0, 0);
        // NULL makes `GetStr` read a raw line, which is `SysGetStr2` (KDbg.HC:337).
        let g = (&raw mut super::fp_getstr2).replace(0);
        (w, i, g)
    };
    let old_single = SingleUser(false);
    // SAFETY: a counter the mouse driver writes.
    while unsafe { (&raw const super::ms_hard.install_attempts).read_unaligned() } == 0 {
        task::yield_now();
    }
    SingleUser(old_single);
    // UserTaskCont (KTask.HC:383), until `G`.
    // SAFETY: as for `dbg_go`.
    unsafe { DBG_DEPTH += 1 };
    loop {
        let mut done = false;
        if crate::job::tried(|| match hc::cmd_line_until(dbg_go) {
            Ok(()) => done = true,
            Err(e) => crate::job::print_error(crate::job::rethrow(e)),
        }) {
            task::put_except(true);
        }
        if done {
            break;
        }
    }
    // SAFETY: as above.
    unsafe {
        DBG_DEPTH -= 1;
        (&raw mut super::fp_getstr2).write(old_getstr2);
        (*fs).win_inhibit = old_inhibit;
        if old_waiting {
            lbts(&raw mut (*fs).task_flags, TASKf_AWAITING_MSG);
        } else {
            lbtr(&raw mut (*fs).task_flags, TASKf_AWAITING_MSG);
        }
    }
}

/// `Fault3` (KDbg.HC:567): the banner, the message of `Dbg` or `Panic`, the callers.
/// Like its `PUSHFD CLI` .. `POPFD`, interrupts are off whatever gate entered (#161).
fn fault3(fault_num: i64) {
    x86_64::instructions::interrupts::without_interrupts(|| fault3_body(fault_num));
}

fn fault3_body(fault_num: i64) {
    puts(b"\n\tTempleOS Debugger\n\n>Help;\t//For help.\n\n");
    super::Beep(62, true);
    // SAFETY: `dbg` is a kernel global.
    let (msg, num, panic) = unsafe {
        let d = &raw const super::dbg;
        ((*d).msg, (*d).msg_num, (*d).panic)
    };
    if fault_num == I_DBG && !msg.is_null() {
        let mut t = b"\n!!!".to_vec();
        t.extend_from_slice(s(msg));
        if num != 0 {
            t.extend(alloc::format!("{num:016X}").bytes());
        }
        t.extend_from_slice(b"!!!\n\n");
        puts_vec(t);
    }
    if panic != 0 {
        // SAFETY: the task's saved frame pointer, from the fault.
        CallerRep(unsafe { (*cpu::fs()).rbp } as *mut *mut u8, null_mut());
    }
    dbg2();
}

/// `Fault2` (KDbg.HC:593), which `cpu::debug` calls with the task's registers saved in it.
pub fn fault2(fault_num: i64, err: i64) {
    let fs = cpu::fs();
    let was_single = SingleUser(true);
    // SAFETY: kernel globals; `Fs` is the running task.
    unsafe {
        if !IsDbgMode() {
            (&raw mut super::dbg.focus_task).write_unaligned(crate::kbd::SYS_FOCUS_TASK);
        }
        crate::kbd::SYS_FOCUS_TASK = null_mut();
        if fault_num == I_BPT {
            (*fs).rip -= 1;
        }
    }
    bpts_live(fs, false); // TASK_CONTEXT_SAVE takes them out (Sched.HC:89)
    // shortcut: `Fs->dbg_task` (EXT_DBG_RESUME) is not honoured; nothing in the tree sets it.
    let was_raw = super::Raw(true);
    let was_silent = super::Silent(false);
    // SAFETY: only the address of a kernel global is taken.
    let flags = unsafe { &raw mut crate::console::TEXT.raw_flags };
    // SAFETY: the console's flags; the generated class is packed.
    let old_flags = unsafe { flags.read_unaligned() };
    // SAFETY: as above.
    unsafe { flags.write_unaligned(old_flags | RWF_SHOW_DOLLAR | RWF_SCROLL) };
    let mut t = b"Task \"".to_vec();
    // SAFETY: `Fs` is the running task; its title is a NUL-terminated array.
    t.extend_from_slice(unsafe { klib::cstr((&raw const (*fs).task_title).cast()) });
    t.extend_from_slice(b"\"\n");
    t.extend(fmt(
        c"Fault:0x%02X %Z\t\tErr Code:%08X\n",
        &[fault_num, fault_num, c"ST_INT_NAMES".as_ptr() as i64, err],
    ));
    puts_vec(t);
    let was_in_dbg = DbgMode(true);
    // SAFETY: as above.
    let (rip, rsp) = unsafe { ((*fs).rip, (*fs).rsp) };
    puts_vec(fmt(c"RIP:%08X", &[rip]));
    puts_vec(fmt(c":%pRSP:%08X\n", &[rip, rsp]));
    if fault_num == I_PAGE_FAULT {
        let a = x86_64::registers::control::Cr2::read_raw() as i64;
        puts_vec(fmt(c"Fault Addr:%08X:%p\n", &[a, a]));
    }
    fault3(fault_num);
    DbgMode(was_in_dbg);
    super::Silent(was_silent);
    super::Raw(was_raw);
    // SAFETY: as above.
    unsafe { flags.write_unaligned(old_flags) };
    SingleUser(was_single);
    // SAFETY: `Fs` is the running task.
    if unsafe { lbtr(&raw mut (*fs).task_flags, TASKf_KILL_AFTER_DBG) } {
        super::Exit();
    }
    // The task resumes as `_TASK_CONTEXT_RESTORE` would let it (Sched.HC:106).
    // SAFETY: as above.
    if !unsafe { bt(&raw const (*fs).task_flags, TASKf_DISABLE_BPTS) } {
        bpts_live(fs, true);
    }
}

/// `DrvsRelease` and `BlkDevsRelease` (DskDrv.HC:27, DskBlkDev.HC:114): the locks `t`
/// holds. `TaskEnd` calls this with interrupts off, so it unlocks without the `Yield` of
/// `DrvUnlock`; the RAM disk needs no reset (`rst`).
pub fn drvs_release(t: *mut CTask) {
    // SAFETY: the drive and device arrays that `ramdisk::init` allocated, or NULL.
    unsafe {
        let b = &raw const blkdev;
        if !(*b).drvs.is_null() {
            for i in 0..DRVS_NUM as usize {
                let dv = (*b).drvs.add(i);
                if (*dv).owning_task == t && (*dv).dv_signature == DRV_SIGNATURE_VAL as u32 {
                    (*dv).owning_task = null_mut();
                    lbtr(&raw mut (*dv).locked_flags, DVlf_LOCKED);
                }
            }
        }
        if !(*b).blkdevs.is_null() {
            for i in 0..BLKDEVS_NUM as usize {
                let bd = (*b).blkdevs.add(i);
                if (*bd).owning_task == t && (*bd).bd_signature == BD_SIGNATURE_VAL as u32 {
                    (*bd).owning_task = null_mut();
                    lbtr(&raw mut (*bd).locked_flags, BDlf_LOCKED);
                }
            }
        }
    }
}

pub fn Break() {
    let fs = cpu::fs();
    // SAFETY: the running task.
    unsafe {
        if bt(&raw const (*fs).task_flags, TASKf_BREAK_TO_SHIFT_ESC) {
            super::Msg(MSG_KEY_DOWN, CH_SHIFT_ESC, 0x20100000201, 0);
            return;
        }
        (*fs).wake_jiffy = 0;
    }
    task::task_rst_awaiting_msg(fs);
    drvs_release(fs);
    super::FlushMsgs(null_mut());
    task::throw(u64::from_le_bytes(*b"Break\0\0\0"))
}

/// Where a task resumes that `<CTRL-ALT-C>` or a `BreakUnlock` of another task breaks.
pub extern "sysv64" fn break_entry() {
    Break()
}

pub fn BreakLock(t: *mut CTask) -> bool {
    let t = if t.is_null() { cpu::fs() } else { t };
    // SAFETY: a live task's flags.
    !unsafe { lbts(&raw mut (*t).task_flags, TASKf_BREAK_LOCKED) }
}

pub fn BreakUnlock(t: *mut CTask) -> bool {
    let t = if t.is_null() { cpu::fs() } else { t };
    // SAFETY: a live task's flags.
    unsafe {
        let res = lbtr(&raw mut (*t).task_flags, TASKf_BREAK_LOCKED);
        if lbtr(&raw mut (*t).task_flags, TASKf_PENDING_BREAK) {
            if t == cpu::fs() {
                Break();
            } else {
                task::redirect(t, break_entry);
            }
        }
        res
    }
}

pub fn throw(ch: i64, _no_log: bool) {
    task::throw(ch as u64)
}

/// `FunSegFind` (FunSeg.HC:55) outside debug mode: the function or exported symbol of
/// the running task's tables that starts closest below `addr`, at most 0xFFFF before it,
/// and how far before.
fn fun_seg_find(addr: u64) -> Option<(*mut CHashSrcSym, u64)> {
    let (mut best, mut res, mut has_lower) = (0xFFFFu64, None, false);
    // SAFETY: the running task's table chain; entries are read by their type bits.
    unsafe {
        let mut table = (*cpu::fs()).hash_table;
        while !table.is_null() {
            for i in 0..=(*table).mask as usize {
                let mut h = *(*table).body.add(i);
                while !h.is_null() {
                    let t = i64::from((*h).r#type);
                    let start = if t & HTT_FUN != 0 {
                        let f = h.cast::<CHashFun>();
                        let flags = (*f).flags;
                        if flags >> Cf_EXTERN & 1 == 0 && flags >> Ff_INTERNAL & 1 == 0 {
                            (*f).exe_addr as u64
                        } else {
                            0
                        }
                    } else if t & HTT_EXPORT_SYS_SYM != 0 {
                        (*h.cast::<CHashExport>()).val as u64
                    } else {
                        0
                    };
                    let j = addr.wrapping_sub(start);
                    if start != 0 && j <= best {
                        let lower = s((*h).str).iter().any(u8::is_ascii_lowercase);
                        let prefer = j < best
                            || !has_lower
                            || t & HTT_FUN != 0
                                && res.is_some_and(|r: *mut CHashSrcSym| {
                                    i64::from((*r).r#type) & HTT_EXPORT_SYS_SYM != 0
                                });
                        if prefer {
                            (best, res, has_lower) = (j, Some(h.cast()), lower);
                        }
                    }
                    h = (*h).next;
                }
            }
            table = (*table).next;
        }
    }
    res.map(|r| (r, best))
}

/// A `CDbgInfo`: the first line, and the entries (see `holyc::codegen::Gen::dbg_info`).
type LineTable = (i64, &'static [u32]);

/// The function or exported symbol `addr` lies in, with its source link and its line
/// table: the first line and the entries, the last of which is the end of the code.
fn src_sym(addr: u64) -> Option<(&'static [u8], Option<LineTable>)> {
    let (h, _) = fun_seg_find(addr)?;
    // SAFETY: an entry found above; its link is a string or NULL, and a line table the
    // compiler wrote has `max_line - min_line + 2` entries.
    unsafe {
        if i64::from((*h).r#type) & (HTT_FUN | HTT_EXPORT_SYS_SYM) == 0 {
            return None;
        }
        let d = (*h).dbg_info;
        let table = (!d.is_null()).then(|| {
            let (min, max) = ((*d).min_line, (*d).max_line);
            let n = max.wrapping_sub(min).wrapping_add(2) as usize;
            let body = core::slice::from_raw_parts((&raw const (*d).body).cast::<u32>(), n);
            (i64::from(min), body)
        });
        Some((s((*h).src_link), table))
    }
}

/// `SrcLineNum` (FunSeg.HC:206): the line whose code starts at `addr`, or within `cnt`
/// bytes after it; without a line table, the line of the definition. -1 if unknown.
pub fn SrcLineNum(addr: *mut u8, cnt: i64) -> i64 {
    let addr = addr as i64;
    let Some((link, table)) = src_sym(addr as u64) else {
        return -1;
    };
    let Some((min, body)) = table else {
        let at = link
            .iter()
            .rposition(|&c| c == b',')
            .map_or(link.len(), |i| i + 1);
        return klib::scan::str2i64(&link[at..], 10).0;
    };
    let b = |i: usize| i64::from(body[i]);
    let lines = body.len() - 1;
    let Some(first) = (0..lines).find(|&i| body[i] != 0) else {
        return -1;
    };
    let mut last = lines - 1;
    while body[last] == 0 && last > first {
        last -= 1;
    }
    // Interpolate a guess, then move to the line that starts at or after `addr`.
    let guess =
        (addr - b(first)) as f64 * (last - first + 1) as f64 / (b(last) - b(first) + 1) as f64;
    let mut cur = (guess as i64).clamp(first as i64, last as i64) as usize;
    while (body[cur] == 0 || b(cur) >= addr) && cur > first {
        cur -= 1;
    }
    while (body[cur] == 0 || b(cur) < addr) && cur < last {
        cur += 1;
    }
    if addr < b(cur) + cnt {
        cur as i64 + min
    } else {
        -1
    }
}

/// `SrcFileName` (FunSeg.HC:256) without the copy: the file of the definition of `addr`.
/// With a line table, only when a line starts within `cnt` bytes before `addr` and its
/// code reaches `addr`.
fn src_file_name(addr: u64, cnt: i64) -> Option<&'static [u8]> {
    let (link, table) = src_sym(addr)?;
    if let Some((_, body)) = table {
        let addr = addr as i64;
        let hit = (0..body.len() - 1).any(|i| {
            let start = i64::from(body[i]);
            start > 0
                && start <= addr
                && addr < start + cnt
                && body[i + 1..]
                    .iter()
                    .find(|&&x| x != 0)
                    .is_some_and(|&x| addr < i64::from(x))
        });
        if !hit {
            return None;
        }
    }
    let link = link.get(link.iter().position(|&c| c == b':')? + 1..)?;
    Some(&link[..link.iter().rposition(|&c| c == b',').unwrap_or(link.len())])
}

/// `SrcEdLink` (FunSeg.HC:296): `FL:file,line` of the source of `addr`.
fn src_ed_link(addr: u64, cnt: i64) -> Option<Vec<u8>> {
    let file = src_file_name(addr, cnt)?;
    let line = SrcLineNum(addr as *mut u8, cnt).max(1);
    let mut t = b"FL:".to_vec();
    t.extend_from_slice(file);
    t.extend(alloc::format!(",{line}").bytes());
    Some(t)
}

pub fn SrcEdLink(addr: *mut u8, cnt: i64, mem_task: *mut CTask) -> *mut u8 {
    let Some(mut text) = src_ed_link(addr as u64, cnt) else {
        return null_mut();
    };
    text.push(0);
    super::StrNew(text.as_mut_ptr(), mem_task)
}

/// `StrPrintFunSeg` (FunSeg.HC:134) without `PRTF_COMMA` and the cache, which only
/// holds functions with line tables: `addr` as `&Fun+0x0010` or `Sym+0x0010`, else in
/// hex. `field_len` is the width of `%*tp`, or 0 for `%p`.
fn fun_seg_text(addr: u64, field_len: i64) -> Vec<u8> {
    let found = if addr == 0 { None } else { fun_seg_find(addr) };
    let Some((h, offset)) = found else {
        return if field_len != 0 {
            fmt(c"%*tX", &[field_len, addr as i64])
        } else {
            fmt(c"%X", &[addr as i64])
        };
    };
    // SAFETY: an entry found above, with its name.
    let (is_fun, name) = unsafe { (i64::from((*h).r#type) & HTT_FUN != 0, s((*h).str)) };
    let mut st = if is_fun { b"&".to_vec() } else { Vec::new() };
    st.extend_from_slice(name);
    st.push(0);
    let offset = offset.min(0xFFFF) as i64;
    if field_len > 7 {
        fmt(c"%*ts+0x%04X", &[field_len - 7, st.as_ptr() as i64, offset])
    } else {
        fmt(c"%s+0x%04X", &[st.as_ptr() as i64, offset])
    }
}

/// `PutSrcLink` (FunSeg.HC:317) into a buffer: a link to the source of `addr`.
fn src_link(addr: u64) -> Option<Vec<u8>> {
    let src = src_ed_link(addr, 1)?;
    let mut t = b"$LK,\"".to_vec();
    t.extend(fun_seg_text(addr, 0));
    t.extend_from_slice(b"\",A=\"");
    t.extend(src);
    t.extend_from_slice(b"\"$");
    Some(t)
}

/// `%p`, and `%P`, which links to the address unless the output is raw (StrPrint.HC:414).
/// shortcut: the original also links in raw mode when it prints into a given buffer
/// (`StrPrint`); upgrade if a raw `StrPrint` of `%P` shows up.
pub(super) fn fun_seg(addr: i64, field_len: i64, link: bool) -> Vec<u8> {
    let text = fun_seg_text(addr as u64, field_len);
    if !link || super::IsRaw() {
        return text;
    }
    let mut t = b"$LK,\"".to_vec();
    t.extend(text);
    t.extend(alloc::format!("\",A=\"AD:0x{addr:X}\"$").bytes());
    t
}

/// The text of a branch target in `Ui` (UAsm.HC:559-564): `%p` in the debugger, else its
/// source link, else `%P`.
fn branch_text(dst: u64) -> Vec<u8> {
    if IsDbgMode() {
        return fun_seg(dst as i64, 0, false);
    }
    src_link(dst).unwrap_or_else(|| fun_seg(dst as i64, 0, true))
}

/// `Ui` (UAsm.HC:240): the text of the instruction at `rip`, the address after it and the
/// branch target, or -1.
fn ui(rip: u64, seg_size: i64, just_ins: bool) -> (Vec<u8>, u64, i64) {
    bad_addr(rip, 32);
    // SAFETY: the 32 bytes are mapped (`bad_addr`). No instruction with its prefixes is
    // longer than this in practice.
    let code = unsafe { core::slice::from_raw_parts(rip as *const u8, 32) };
    let hex = |b: &[u8]| -> Vec<u8> {
        b.iter()
            .flat_map(|b| alloc::format!("{b:02X}").into_bytes())
            .collect()
    };
    let mut line1 = Vec::new();
    if !super::IsRaw()
        && let Some(link) = src_link(rip)
    {
        line1 = link;
        line1.push(b'\n');
    }
    line1.extend(fun_seg_text(rip, 24));
    line1.push(b' ');
    let area1 = line1.len();
    line1.extend(hex(&code[..6]));
    line1.push(b' ');
    let mut line2 = fun_seg_text(rip.wrapping_add(6), 24);
    line2.push(b' ');
    let area2 = line2.len();
    line2.extend(hex(&code[6..12]));
    let Some(tables) = crate::hc::uasm() else {
        return (Vec::new(), rip.wrapping_add(1), -1);
    };
    let ins = tables.ui(code, rip, seg_size, &mut branch_text);
    if just_ins {
        line1.clear();
    }
    line1.extend(ins.text);
    line1.push(b'\n');
    line2.push(b'\n');
    if !just_ins {
        for i in ins.len..6 {
            line1[area1 + 2 * i..area1 + 2 * i + 2].fill(b' ');
        }
        for i in ins.len.max(6)..12 {
            line2[area2 + 2 * (i - 6)..area2 + 2 * (i - 6) + 2].fill(b' ');
        }
        if ins.len > 6 {
            line1.extend(line2);
        }
    }
    let dst = ins.jmp_dst.map_or(-1, |d| d as i64);
    (line1, rip.wrapping_add(ins.len as u64), dst)
}

pub fn Ui(buf: *mut u8, _rip: *mut *mut u8, seg_size: i64, _jmp_dst: *mut i64, just_ins: bool) {
    // SAFETY: the caller's variables, as for the original.
    unsafe {
        let (text, next, dst) = ui(_rip.read_unaligned() as u64, seg_size, just_ins);
        super::strs::put(buf, &text);
        _rip.write_unaligned(next as *mut u8);
        if !_jmp_dst.is_null() {
            _jmp_dst.write_unaligned(dst);
        }
    }
}

/// `U` and `Un` (UAsm.HC:653-682): `cnt` instructions, or the instructions in `cnt` bytes.
fn unasm(mut rip: u64, cnt: i64, seg_size: i64, bytes: bool) -> (u64, i64) {
    if seg_size == 16 {
        super::PrintWarn(
            c"16-bit unassembly is not well supported.\n"
                .as_ptr()
                .cast_mut()
                .cast(),
            0,
            null_mut(),
        );
    }
    puts(b"$HL,1$");
    let (end, mut i) = (rip.wrapping_add(cnt as u64), 0);
    while if bytes { rip < end } else { i < cnt } {
        let (text, next, _) = ui(rip, seg_size, false);
        rip = next;
        puts_vec(text);
        i += 1;
    }
    puts(b"$HL,0$");
    (rip, i)
}

pub fn U(rip: *mut u8, cnt: i64, seg_size: i64) -> *mut u8 {
    unasm(rip as u64, cnt, seg_size, false).0 as *mut u8
}

pub fn Un(rip: *mut u8, cnt: i64, seg_size: i64) -> i64 {
    unasm(rip as u64, cnt, seg_size, true).1
}

/// The instruction at `rip` for a fault dump, when its bytes are mapped.
pub fn fault_ins(rip: u64) -> Option<Vec<u8>> {
    let mapped = |a: u64| ChkPtr(a as *mut u8);
    let tables = crate::hc::uasm()?;
    if !mapped(rip) || !mapped(rip.wrapping_add(32)) {
        return None;
    }
    // SAFETY: the 32 bytes lie below `mem_mapped_space`, so they are mapped.
    let code = unsafe { core::slice::from_raw_parts(rip as *const u8, 32) };
    Some(
        tables
            .ui(code, rip, 64, &mut |d| alloc::format!("{d:X}").into_bytes())
            .text,
    )
}
