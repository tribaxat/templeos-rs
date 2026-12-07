//! The parts of `Kernel/KDbg.HC` and `Kernel/KExcept.HC` that need no debugger: frame
//! walks, pointer checks, dumps, `Break` and `throw`. `Dbg` and `Panic` dump and halt
//! until the debugger of phase 5 (Track-F-TempleOS-On-UEFI.md 4.8).
use super::strs::{format, puts};
use super::{blkdev, s};
use crate::{cpu, task, timer};
use core::ptr::null_mut;
use klib::hc::*;
use klib::que::{bt, lbtr, lbts};

/// The argument slots of the HolyC call being served. Each generated wrapper stores them
/// first, so `Caller` can walk the HolyC frames from the thunk's frame, which lies just
/// below: `[slots-16]` is the caller's RBP and `[slots-8]` its return address.
static mut FRAME: *const i64 = null_mut();

pub fn frame(p: *const i64) {
    // SAFETY: one store; tasks switch only inside HolyC code.
    unsafe { FRAME = p };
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
    let rbp = unsafe { FRAME }.wrapping_sub(2) as *const *const u8;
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
    puts(&text);
    timer::busy(ms << 10);
    if filter {
        // SAFETY: as above.
        unsafe { lbts(&raw mut (*fs).task_flags, TASKf_INPUT_FILTER_TASK) };
    }
    super::Raw(was_raw);
}

pub fn D(addr: *mut u8, cnt: i64, show_offset: bool) {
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
        // SAFETY: the caller asks for this memory; a bad address faults, as on the original.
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
    puts(&out);
}

pub fn Panic(msg: *mut u8, msg_num: i64, panic: bool) {
    // SAFETY: plain stores into `dbg`.
    unsafe {
        let d = &raw mut super::dbg;
        (*d).msg = msg;
        (*d).msg_num = msg_num;
        (*d).panic = panic as i8;
    }
    let text = alloc::string::String::from_utf8_lossy(s(msg)).into_owned();
    task::panic(&text, msg_num as u64)
}

pub fn Dbg(msg: *mut u8, msg_num: i64) {
    Panic(msg, msg_num, false)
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
/// the running task's tables that starts closest below `addr`, at most 0xFFFF before it.
fn fun_seg_find(addr: u64) -> Option<*mut CHashSrcSym> {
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
    res
}

/// `SrcEdLink` (FunSeg.HC:300): `FL:file,line` of the source of `addr`, from the
/// `src_link` of its function. Line tables (`CDbgInfo`) are phase 5.
pub fn SrcEdLink(addr: *mut u8, _cnt: i64, mem_task: *mut CTask) -> *mut u8 {
    let Some(h) = fun_seg_find(addr as u64) else {
        return null_mut();
    };
    // SAFETY: an entry found above; its link is a string or NULL.
    let link = unsafe {
        if i64::from((*h).r#type) & (HTT_FUN | HTT_EXPORT_SYS_SYM) == 0 {
            return null_mut();
        }
        s((*h).src_link)
    };
    if link.is_empty() {
        return null_mut();
    }
    let mut text = link.to_vec();
    text.push(0);
    super::StrNew(text.as_mut_ptr(), mem_task)
}
