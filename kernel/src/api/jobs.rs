//! Jobs, messages and the command line for HolyC code (Kernel/Job.HC, KTask.HC,
//! SerialDev/Message.HC, Compiler/CMain.HC), on `crate::job` and `crate::kbd`.
use super::strs::{format, new};
use super::{Free, Print, PutKey, s};
use crate::{cpu, job, kbd, task};
use alloc::vec::Vec;
use core::ptr::null_mut;
use klib::hc::*;
use klib::que::{lbtr, lbts};

/// The function Adam installs to read a line in a document (`fp_getstr2`).
pub static mut fp_getstr2: usize = 0;
pub static mut sys_winmgr_task: *mut CTask = null_mut();

fn or_fs(task: *mut CTask) -> *mut CTask {
    if task.is_null() { cpu::fs() } else { task }
}

/// Writes `v` to a variable of the caller, if it gave one.
fn out(p: *mut i64, v: i64) {
    if !p.is_null() {
        // SAFETY: the caller's variable.
        unsafe { p.write_unaligned(v) }
    }
}

pub fn TaskExe(srv: *mut CTask, master: *mut CTask, data: *mut u8, flags: i64) -> *mut CJob {
    if data.is_null() {
        return null_mut();
    }
    job::task_exe(srv, master, s(data), flags)
}

pub fn TaskText(srv: *mut CTask, master: *mut CTask, data: *mut u8, flags: i64) -> *mut CJob {
    if data.is_null() {
        return null_mut();
    }
    job::task_text(srv, master, s(data), flags)
}

pub fn TaskMsg(
    srv: *mut CTask,
    master: *mut CTask,
    msg_code: i64,
    arg1: i64,
    arg2: i64,
    flags: i64,
) -> *mut CJob {
    kbd::task_msg(srv, master, msg_code, arg1, arg2, flags)
}

pub fn JobResScan(rqst: *mut CJob, _res: *mut i64) -> bool {
    let res = job::job_res_scan(rqst);
    out(_res, res.unwrap_or(0));
    res.is_some()
}

pub fn JobResGet(rqst: *mut CJob) -> i64 {
    job::job_res_get(rqst)
}

pub fn JobDel(tmpc: *mut CJob) {
    job::job_del(tmpc)
}

pub fn TaskWait(task: *mut CTask, cmd_line_pmt: bool) {
    job::task_wait(task, cmd_line_pmt)
}

pub fn PostMsg(task: *mut CTask, msg_code: i64, arg1: i64, arg2: i64, flags: i64) {
    job::post_msg(task, msg_code, arg1, arg2, flags)
}

pub fn PostMsgWait(task: *mut CTask, msg_code: i64, arg1: i64, arg2: i64, flags: i64) {
    job::post_msg(task, msg_code, arg1, arg2, flags);
    job::task_wait(task, false)
}

pub fn Msg(msg_code: i64, arg1: i64, arg2: i64, flags: i64) {
    job::post_msg(cpu::fs(), msg_code, arg1, arg2, flags)
}

/// `run_flags` is an RFLAGS value; bit 9 says whether jobs run with interrupts on.
pub fn JobsHndlr(run_flags: i64, task: *mut CTask) -> i64 {
    job::jobs_hndlr(run_flags >> 9 & 1 != 0, task)
}

pub fn PopUp(buf: *mut u8, parent: *mut CTask, _pu_task: *mut *mut CTask) -> i64 {
    job::pop_up(s(buf), parent, _pu_task)
}

pub fn PopUpPrint(fmt: *mut u8, argc: i64, argv: *const i64) -> i64 {
    job::pop_up(&format(fmt, argc, argv), cpu::fs(), null_mut())
}

pub fn Adam(fmt: *mut u8, argc: i64, argv: *const i64) -> i64 {
    job::holding(format(fmt, argc, argv), |t| job::adam(t))
}

/// Prints `text` in the Adam task (`AdamLog`, Job.HC:400).
fn adam_put(text: Vec<u8>) {
    if cpu::fs() == task::adam() {
        super::strs::puts_vec(text);
    } else {
        let st = super::strs::new_vec(text);
        let code = alloc::format!("\"%s\",{};", st as u64).into_bytes();
        job::holding(code, |c| job::adam(c));
        Free(st);
    }
}

pub fn AdamLog(fmt: *mut u8, argc: i64, argv: *const i64) {
    adam_put(format(fmt, argc, argv))
}

pub fn AdamErr(fmt: *mut u8, argc: i64, argv: *const i64) {
    // `format` first: it can throw `'StrPrint'`.
    let msg = format(fmt, argc, argv);
    let mut text = super::strs::define_text(b"ST_ERR_ST").unwrap_or_default();
    text.extend(msg);
    adam_put(text)
}

pub fn XTalk(task: *mut CTask, fmt: *mut u8, argc: i64, argv: *const i64) {
    let text = job::holding(format(fmt, argc, argv), |t| job::print_and_free(t));
    job::holding(text, |t| job::task_text(task, null_mut(), t, 0));
}

pub fn XTalkWait(task: *mut CTask, fmt: *mut u8, argc: i64, argv: *const i64) {
    XTalk(task, fmt, argc, argv);
    job::task_wait(task, false)
}

pub fn XTalkStr(task: *mut CTask, fmt: *mut u8, argc: i64, argv: *const i64) {
    job::task_text(task, null_mut(), &format(fmt, argc, argv), 0);
}

pub fn XTalkStrWait(task: *mut CTask, fmt: *mut u8, argc: i64, argv: *const i64) {
    XTalkStr(task, fmt, argc, argv);
    job::task_wait(task, false)
}

pub fn InStr(fmt: *mut u8, argc: i64, argv: *const i64) {
    job::holding(format(fmt, argc, argv), |t| job::in_str(t))
        .unwrap_or_else(|ch| crate::task::throw(ch))
}

pub fn In(fmt: *mut u8, argc: i64, argv: *const i64) {
    let text = job::holding(format(fmt, argc, argv), |t| job::print_and_free(t));
    job::holding(text, |t| job::in_str(t)).unwrap_or_else(|ch| crate::task::throw(ch))
}

pub fn SrvCmdLine() {
    job::srv_cmd_line(null_mut())
}

pub fn UserCmdLine() {
    job::user_cmd_line(null_mut())
}

pub fn SrvTaskCont() {
    job::srv_task_cont()
}

/// `User` (KTask.HC:424): a new terminal task, with text sent to it.
pub fn User(fmt: *mut u8, argc: i64, argv: *const i64) -> *mut CTask {
    let entry = job::user_cmd_line as extern "sysv64" fn(*mut u8);
    let task = task::spawn(
        entry as *const () as u64,
        null_mut(),
        b"Unnamed Task",
        null_mut(),
        0,
        true,
    );
    job::task_wait(task, false);
    if !fmt.is_null() {
        let text = job::holding(format(fmt, argc, argv), |t| job::print_and_free(t));
        job::holding(text, |t| job::task_text(task, null_mut(), t, 0));
    }
    task
}

/// `ExePutS`'s `filename`: NULL gives `blkdev.tmp_filename` (`Compiler/CMain.HC:578`).
fn exe_name<'a>(filename: *mut u8) -> Option<&'a [u8]> {
    (!filename.is_null()).then(|| s(filename))
}

// shortcut: `ccf_flags` is ignored and the "2" forms compile in the task's own table
// like the others; the original's give Adam's table. Upgrade when a caller depends on
// either.
pub fn ExePutS(
    buf: *mut u8,
    filename: *mut u8,
    _ccf_flags: i64,
    _htc: *mut CLexHashTableContext,
) -> i64 {
    job::exe_catch(s(buf), exe_name(filename), false).unwrap_or_else(|ch| crate::task::throw(ch))
}

pub fn ExePutS2(buf: *mut u8, filename: *mut u8, _ccf_flags: i64) -> i64 {
    job::exe_value(s(buf), exe_name(filename)).unwrap_or_else(|ch| crate::task::throw(ch))
}

pub fn ExePrint(fmt: *mut u8, argc: i64, argv: *const i64) -> i64 {
    // The text is dropped before an exception other than `'Compiler'` or `'Break'` is thrown.
    let text = format(fmt, argc, argv);
    let r = job::exe_catch(&text, None, false);
    drop(text);
    r.unwrap_or_else(|ch| crate::task::throw(ch))
}

pub fn ExePrint2(fmt: *mut u8, argc: i64, argv: *const i64) -> i64 {
    // The text is dropped before any exception of the compile or the run is thrown.
    job::holding(format(fmt, argc, argv), |t| job::exe_value(t, None))
        .unwrap_or_else(|ch| crate::task::throw(ch))
}

pub fn CallExtStr(name: *mut u8, argc: i64, argv: *const i64) -> i64 {
    // SAFETY: `argv` holds `argc` values.
    let args = unsafe { core::slice::from_raw_parts(argv, argc.max(0) as usize) };
    job::call_ext_str(s(name), args)
}

// Messages (SerialDev/Message.HC)

pub fn ScanMsg(_arg1: *mut i64, _arg2: *mut i64, mask: i64, task: *mut CTask) -> i64 {
    let (code, a1, a2) = kbd::scan_msg(mask, or_fs(task));
    out(_arg1, a1);
    out(_arg2, a2);
    code
}

pub fn GetMsg(_arg1: *mut i64, _arg2: *mut i64, mask: i64, task: *mut CTask) -> i64 {
    let (code, a1, a2) = kbd::get_msg(mask, or_fs(task));
    out(_arg1, a1);
    out(_arg2, a2);
    code
}

pub fn FlushMsgs(task: *mut CTask) -> i64 {
    let mut res = 0;
    while kbd::scan_msg(-2, or_fs(task)).0 != MSG_NULL {
        res += 1;
    }
    res
}

pub fn ScanKey(_ch: *mut i64, _scan_code: *mut i64, echo: bool) -> bool {
    let (code, ch, sc) = kbd::scan_msg(1 << MSG_KEY_DOWN, cpu::fs());
    let found = code != MSG_NULL;
    let (ch, sc) = if found { (ch, sc) } else { (0, 0) };
    out(_ch, ch);
    out(_scan_code, sc);
    if found && echo {
        PutKey(ch, sc);
    }
    found
}

pub fn ScanChar() -> i64 {
    let (code, ch, _) = kbd::scan_msg(1 << MSG_KEY_DOWN, cpu::fs());
    if code == MSG_NULL || ch == 0 {
        return 0;
    }
    while kbd::get_msg(1 << MSG_KEY_UP, cpu::fs()).1 == 0 {}
    ch
}

// shortcut: no blinking cursor for `raw_cursor`; add it with the debugger (phase 5).
pub fn GetKey(_scan_code: *mut i64, echo: bool, _raw_cursor: bool) -> i64 {
    let (ch, sc) = kbd::get_key();
    if echo {
        PutKey(ch, sc);
    }
    out(_scan_code, sc);
    ch
}

pub fn GetChar(_scan_code: *mut i64, echo: bool, raw_cursor: bool) -> i64 {
    let ch = loop {
        let ch = GetKey(_scan_code, false, raw_cursor);
        if ch != 0 {
            break ch;
        }
    };
    if echo {
        let fmt = b"$$PT$$%c$$FG$$\0";
        Print(fmt.as_ptr().cast_mut(), 1, &ch);
    }
    ch
}

/// `GetStr` (Message.HC:193): a line as a new string, read by the document code once
/// Adam has installed it and from the raw keyboard before.
pub fn GetStr(msg: *mut u8, dft: *mut u8, flags: i64) -> *mut u8 {
    if !msg.is_null() {
        Print(msg, 1, &(dft as i64));
    }
    // SAFETY: a read of a variable that HolyC code sets.
    let getstr2 = unsafe { (&raw const fp_getstr2).read() };
    let st = if getstr2 != 0 {
        // SAFETY: Adam installed a function that takes the flags and returns a string.
        unsafe { task::call(getstr2 as u64, &[flags]) as *mut u8 }
    } else {
        let mut line = [0; 255];
        let n = kbd::get_s(&mut line);
        new(&line[..n])
    };
    if s(st).is_empty() {
        Free(st);
        return new(s(dft));
    }
    st
}

pub fn GetS(buf: *mut u8, size: i64, allow_ext: bool) -> i64 {
    if size <= 0 || buf.is_null() {
        return 0;
    }
    // SAFETY: the caller's buffer of `size` bytes.
    let dst = unsafe { core::slice::from_raw_parts_mut(buf, size as usize) };
    let n = if allow_ext {
        let st = GetStr(null_mut(), null_mut(), 0);
        let text = s(st);
        let n = text.len().min(dst.len() - 1);
        dst[..n].copy_from_slice(&text[..n]);
        Free(st);
        n
    } else {
        let room = dst.len() - 1;
        kbd::get_s(&mut dst[..room])
    };
    dst[n] = 0;
    n as i64
}

/// `CmdLinePmt` (Compiler/CMisc.HC:127): prints the last answer and the prompt, reads a
/// line and returns it as the lexer wants it.
pub fn cmd_line_pmt() -> Vec<u8> {
    let fs = cpu::fs();
    // SAFETY: `Fs` is the running task.
    unsafe {
        if (*fs).new_answer != 0 {
            let (ans, time) = ((*fs).answer, (*fs).answer_time.to_bits() as i64);
            let (fmt, args): (&[u8], &[i64]) = match (*fs).answer_type {
                2 | 3 => {
                    (*fs).answer = 0;
                    (b"%8.6fs\n\0", &[time])
                }
                14 => (b"%8.6fs ansf=%15.7g\n\0", &[time, ans]),
                _ => (b"%8.6fs ans=0x%08X=%d\n\0", &[time, ans, ans]),
            };
            Print(fmt.as_ptr().cast_mut(), args.len() as i64, args.as_ptr());
            (*fs).new_answer = 0;
        }
        super::strs::puts_vec(super::dir_cur());
        super::strs::puts(b">");
        lbts(&raw mut (*fs).task_flags, TASKf_CMD_LINE_PMT);
        // On the desktop the prompt is in a document; tests wait for this line instead.
        if !super::IsRaw() {
            crate::mem::log_use();
            crate::log!("prompt");
            // Which terminal prompted, so the runner can tell the one it opened from the others (I47).
            crate::serial::task_event("prompt.task", (*fs).task_num);
            crate::serial::event("ready", &["prompt"]);
        } else if super::IsDbgMode() {
            crate::log!("dbg prompt");
        }
        let st = GetStr(null_mut(), null_mut(), GSF_SHIFT_ESC_EXIT);
        lbtr(&raw mut (*fs).task_flags, TASKf_CMD_LINE_PMT);
        let mut line = s(st).trim_ascii_end().to_vec();
        Free(st);
        if line.last() == Some(&b';') {
            line.push(b';'); // the lexer reads one token beyond
        }
        line.push(b'\n'); // a #define goes to the line end
        line
    }
}

// Tasks (KTask.HC, Sched.HC)

pub fn BirthWait(_task: *mut *mut CTask, task_num: i64) -> i64 {
    loop {
        // SAFETY: the caller's variable; the task is validated before it is read.
        unsafe {
            let t = _task.read_unaligned();
            if task::task_validate(t) && (*t).task_num != task_num {
                return (*t).task_num;
            }
        }
        task::yield_now();
    }
}

pub fn DeathWait(_task: *mut *mut CTask, send_exit: bool) {
    // SAFETY: the caller's variable.
    let read = || unsafe { _task.read_unaligned() };
    if send_exit && task::task_validate(read()) {
        job::task_wait(read(), true);
        let text = job::print_and_free(b"Exit;\n");
        job::task_text(read(), null_mut(), &text, 0);
    }
    while task::task_validate(read()) {
        task::yield_now();
    }
}

pub fn TaskKillDying() {
    task::task_kill_dying()
}

pub fn TaskRstAwaitingMsg(task: *mut CTask) {
    task::task_rst_awaiting_msg(or_fs(task))
}

/// The answer of a top-level statement (`ExeCmdLine`, KTask.HC:343-348).
// shortcut: `answer_time` is 0; time the statement when `tS` exists (step F9).
pub fn answer(res: i64, raw_type: u8) {
    let fs = cpu::fs();
    // SAFETY: `Fs` is the running task.
    unsafe {
        (*fs).answer = res;
        (*fs).answer_type = raw_type;
        (*fs).answer_time = 0.0;
        (*fs).new_answer = 1;
    }
}

/// `MPInt` (MultiProc.HC:132): before `RLf_MP` a core that is not there is ignored; after
/// it, it throws.
pub fn MPInt(num: u8, cpu_num: i64) {
    // SAFETY: HolyC-visible globals.
    let (n, mp) = (
        super::mp_cnt_get(),
        unsafe { super::sys_run_level } >> RLf_MP & 1 != 0,
    );
    if !(0..n).contains(&cpu_num) {
        if mp {
            task::throw(u64::from_le_bytes(*b"MultCore"));
        }
        return;
    }
    crate::mp::int(num, cpu_num as usize);
}

pub fn MPIntAll(num: u8) {
    crate::mp::int_all(num);
}

pub fn MPNMInt() {
    x86_64::instructions::interrupts::without_interrupts(|| crate::apic::ipi(0, 0xC4400));
}

pub fn MPHalt() {
    crate::mp::halt_others();
}
