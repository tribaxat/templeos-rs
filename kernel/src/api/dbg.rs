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
    // shortcut: everything below 4 GB is identity-mapped and present (decision I3);
    // the original asks the page table.
    !p.is_null() && (p as u64) < 0x1_0000_0000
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

/// `DrvsRelease` and `BlkDevsRelease` (DskDrv.HC:27, DskBlkDev.HC:114): the locks the
/// running task holds.
pub fn drvs_release() {
    let fs = cpu::fs();
    // SAFETY: the drive and device arrays that `ramdisk::init` allocated, or NULL.
    unsafe {
        let b = &raw const blkdev;
        for i in 0..DRVS_NUM as usize {
            let dv = (*b).drvs.add(i);
            if !(*b).drvs.is_null()
                && (*dv).owning_task == fs
                && (*dv).dv_signature == DRV_SIGNATURE_VAL as u32
            {
                super::DrvUnlock(dv, true);
            }
        }
        for i in 0..BLKDEVS_NUM as usize {
            let bd = (*b).blkdevs.add(i);
            if !(*b).blkdevs.is_null()
                && (*bd).owning_task == fs
                && (*bd).bd_signature == BD_SIGNATURE_VAL as u32
            {
                super::BlkDevUnlock(bd, true);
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
    drvs_release();
    super::FlushMsgs(null_mut());
    task::throw(u64::from_le_bytes(*b"Break\0\0\0"))
}

/// Where a task that a `BreakUnlock` of another task found a pending break resumes.
extern "sysv64" fn break_entry() -> ! {
    Break();
    task::exit()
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
