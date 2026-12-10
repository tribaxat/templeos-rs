//! Jobs and inter-task calls (plan step 4.10): `Kernel/Job.HC`, the command line tasks of
//! `Kernel/KTask.HC:352-435` and `InputFilterTask` of `Kernel/SerialDev/Message.HC:1`.
//! A job is a request in a task's `srv_ctrl` queue: text to compile, a function to call,
//! a task to spawn or a message.
use crate::kbd::{self, task_msg};
use crate::{cpu, hc, mem, task};
use alloc::vec::Vec;
use core::ptr::null_mut;
use klib::hc::*;
use klib::que::{bt, lbtr, lbts, que_ins, que_rem};
use x86_64::instructions::interrupts::{self, without_interrupts};

/// Runs `f` inside a try block. True if it threw; the exception is then caught. The
/// frames of `f` are dropped without their destructors.
pub fn tried<F: FnMut()>(mut f: F) -> bool {
    extern "sysv64" fn run<F: FnMut()>(data: *mut u8) {
        // SAFETY: `tried` passes a pointer to its closure, which outlives the call.
        unsafe { (*data.cast::<F>())() }
    }
    task::try_call(run::<F>, (&raw mut f).cast())
}

/// Runs `f` on `v`, which the caller gives up. A throw inside `f` drops `v` and is then
/// thrown on, so an owned value can cross a call into HolyC code without leaking.
/// shortcut: the try frame's own allocation runs the HeapLog hook before the try is set,
/// so a throw there still leaks `v`, and `sys_untry`'s `mem::free` runs the HeapLog free
/// hook after the frame is unlinked, so a throw there leaks `v` and `r`; upgrade if a hook
/// that throws becomes more than a test.
pub fn holding<T, R>(mut v: T, f: impl FnOnce(&mut T) -> R) -> R {
    if !task::started() {
        return f(&mut v);
    }
    let (mut f, mut r) = (Some(f), None);
    tried(|| r = f.take().map(|f| f(&mut v)));
    match r {
        Some(r) => r,
        None => {
            drop(v);
            // SAFETY: `Fs` is the running task; `tried` left the exception in `except_ch`.
            task::throw(unsafe { (*cpu::fs()).except_ch } as u64)
        }
    }
}

/// `SetRFlags` for the one flag that matters here: whether interrupts are on.
fn set_irqs(on: bool) {
    if on {
        interrupts::enable()
    } else {
        interrupts::disable()
    }
}

/// `while (LBts(&ctrl->flags,JOBCf_LOCKED)) PAUSE`
fn lock(ctrl: *mut CJobCtrl) {
    // SAFETY: the callers pass the job control of a task.
    while unsafe { lbts(&raw mut (*ctrl).flags, JOBCf_LOCKED) } {
        core::hint::spin_loop();
    }
}

fn unlock(ctrl: *mut CJobCtrl) {
    // SAFETY: as in `lock`.
    unsafe { lbtr(&raw mut (*ctrl).flags, JOBCf_LOCKED) };
}

/// `JobDel` (`Job.HC:1`).
pub fn job_del(job: *mut CJob) {
    // SAFETY: the job is out of its queue and nothing else refers to it.
    unsafe { mem::free((*job).aux_str) };
    mem::free(job.cast());
}

/// A new job on Adam's heap with a copy of `text`.
fn job_new(master: *mut CTask, code: i64, flags: i64, text: &[u8]) -> *mut CJob {
    let adam = mem::adam_heaps().1;
    let job = mem::calloc(size_of::<CJob>() as i64, adam) as *mut CJob;
    let st = mem::malloc(text.len() as i64 + 1, adam);
    // SAFETY: both blocks were just allocated with these sizes.
    unsafe {
        st.copy_from_nonoverlapping(text.as_ptr(), text.len());
        st.add(text.len()).write(0);
        (*job).master_task = master;
        (*job).job_code = code;
        (*job).flags = flags;
        (*job).aux_str = st;
    }
    job
}

/// The test that starts `TaskExe`, `TaskText` and `TaskMsg`.
fn can_serve(srv: *mut CTask, master: *mut CTask) -> bool {
    // SAFETY: both tasks are validated before their members are read.
    task::task_validate(srv)
        && (master.is_null() || task::task_validate(master))
        && unsafe {
            (*srv).popup_task.is_null() || bt(&raw const (*srv).task_flags, TASKf_FILTER_INPUT)
        }
}

/// Queues `job` for `srv`, or frees it if the task is gone. Interrupts are off.
fn enqueue(job: *mut CJob, srv: *mut CTask) -> *mut CJob {
    // SAFETY: `srv` is validated once its job control is locked.
    unsafe {
        let ctrl = &raw mut (*srv).srv_ctrl;
        (*job).ctrl = ctrl;
        lock(ctrl);
        if !task::task_validate(srv) {
            unlock(ctrl);
            job_del(job);
            return null_mut();
        }
        lbtr(&raw mut (*srv).task_flags, TASKf_IDLE);
        task::task_rst_awaiting_msg(srv);
        que_ins(job, (*ctrl).last_waiting);
        unlock(ctrl);
        job
    }
}

/// `TaskExe` (`Job.HC:39`): queues text for `srv` to compile and run.
pub fn task_exe(srv: *mut CTask, master: *mut CTask, text: &[u8], flags: i64) -> *mut CJob {
    if !can_serve(srv, master) {
        return null_mut();
    }
    let job = job_new(master, JOBT_EXE_STR, flags, text);
    let wake = flags >> JOBf_WAKE_MASTER & 1 != 0;
    without_interrupts(|| {
        // The master sleeps before the job is visible: a servant on another core could
        // finish it and wake the master before `Job.HC:66-69` suspends it, for good.
        if wake {
            task::suspend(master, true);
        }
        let job = enqueue(job, srv);
        if wake {
            if job.is_null() {
                task::suspend(master, false);
            } else {
                task::yield_now();
            }
        }
        job
    })
}

/// `TaskText` (`Job.HC:76`): queues text as the input of `srv`. It runs in an input
/// filter task, which stands in front of `srv` and feeds it the keys the text sends.
pub fn task_text(srv: *mut CTask, master: *mut CTask, text: &[u8], flags: i64) -> *mut CJob {
    if !can_serve(srv, master) {
        return null_mut();
    }
    let job = job_new(master, JOBT_TEXT_INPUT, flags, text);
    // SAFETY: `srv` was validated; the filter ring is changed with interrupts off.
    unsafe {
        let mut filter = (*srv).last_input_filter_task;
        let was_on = interrupts::are_enabled();
        if flags >> JOBf_HIGHEST_PRIORITY & 1 != 0 || filter == srv {
            if filter != srv {
                task_wait(srv, false);
            }
            let entry = input_filter_task as extern "sysv64" fn(*mut u8);
            filter = task::spawn(
                entry as *const () as u64,
                null_mut(),
                b"Input Filter",
                srv,
                0,
                true,
            );
            interrupts::disable();
            (*filter).next_input_filter_task = (*srv).next_input_filter_task;
            (*filter).last_input_filter_task = srv;
            (*srv).next_input_filter_task = filter;
            (*(*filter).next_input_filter_task).last_input_filter_task = filter;
        } else {
            interrupts::disable();
            filter = (*srv).next_input_filter_task;
        }
        let job = enqueue(job, filter);
        set_irqs(was_on);
        job
    }
}

/// `JobResScan` (`Job.HC:158`): takes a finished job out of the done queue. The result of
/// the job, if it was there.
pub fn job_res_scan(rqst: *mut CJob) -> Option<i64> {
    // SAFETY: `rqst` is null or a job the caller queued and has not taken back yet.
    unsafe {
        if !rqst.is_null() && !bt(&raw const (*rqst).flags, JOBf_DONE) {
            return None;
        }
        let ctrl = if rqst.is_null() || !(*rqst).master_task.is_null() {
            &raw mut (*cpu::fs()).srv_ctrl
        } else {
            (*rqst).ctrl
        };
        let found = without_interrupts(|| {
            lock(ctrl);
            let head: *mut CJob = (&raw mut (*ctrl).next_done).cast();
            let mut job = (*head).next;
            while job != head && !rqst.is_null() && rqst != job {
                job = (*job).next;
            }
            if job != head {
                que_rem(job);
            }
            unlock(ctrl);
            (job != head).then_some(job)
        })?;
        let res = (*found).res;
        job_del(found);
        Some(res)
    }
}

/// `JobResGet` (`Job.HC:191`): waits for a job, or for any job, and returns its result.
pub fn job_res_get(rqst: *mut CJob) -> i64 {
    let fs = cpu::fs();
    // SAFETY: `Fs` is the running task; `rqst` is as for `job_res_scan`.
    unsafe {
        let head: *mut CJob = (&raw mut (*fs).srv_ctrl.next_done).cast();
        while if rqst.is_null() {
            (*head).next == head
        } else {
            !bt(&raw const (*rqst).flags, JOBf_DONE)
        } {
            lbts(&raw mut (*fs).task_flags, TASKf_IDLE);
            task::yield_now();
        }
        lbtr(&raw mut (*fs).task_flags, TASKf_IDLE);
    }
    job_res_scan(rqst).unwrap_or(0)
}

/// `TaskWait` (`Job.HC:214`): waits until `task` has nothing queued and is idle.
pub fn task_wait(task: *mut CTask, cmd_line_pmt: bool) {
    let task = if task.is_null() { cpu::fs() } else { task };
    if !task::task_validate(task) {
        return;
    }
    without_interrupts(|| {
        loop {
            // SAFETY: the tasks are validated before their members are read.
            unsafe {
                let last = (*task).last_input_filter_task;
                if last == cpu::fs() || !task::task_validate(last) {
                    break;
                }
                let head: *mut CJob = (&raw mut (*last).srv_ctrl.next_waiting).cast();
                if (*head).next == head
                    && bt(&raw const (*last).task_flags, TASKf_IDLE)
                    && (!cmd_line_pmt || bt(&raw const (*last).task_flags, TASKf_CMD_LINE_PMT))
                {
                    break;
                }
            }
            task::yield_now();
        }
    })
}

/// `PostMsg` (`Job.HC:235`).
pub fn post_msg(task: *mut CTask, msg_code: i64, arg1: i64, arg2: i64, flags: i64) {
    if !task::task_validate(task) {
        return;
    }
    // SAFETY: a validated task.
    unsafe {
        if bt(&raw const (*task).task_flags, TASKf_INPUT_FILTER_TASK) {
            let to = (*task).last_input_filter_task;
            let flags = flags | 1 << JOBf_DONT_FILTER;
            task_msg(to, null_mut(), msg_code, arg1, arg2, flags);
        } else {
            task_msg(task, null_mut(), msg_code, arg1, arg2, flags);
        }
    }
}

/// `ExePrint("%s",text)` inside a try block, as the job runners do.
fn exe_caught(text: &[u8]) -> i64 {
    let mut res = 0;
    tried(|| res = exe(text));
    res
}

/// `ExePutS` (`Compiler/CMain.HC:621`): compiles and runs text in the running task. A
/// compile error is printed and ends it, as `LexExcept` does through `throw('Compiler')`.
pub fn exe(text: &[u8]) -> i64 {
    exe_value(text).unwrap_or_else(|ch| task::throw(ch))
}

/// `exe` for a caller that owns buffers: the value, or the exception to throw once they
/// are dropped. A compile error is printed and becomes `'Compiler'`.
pub fn exe_value(text: &[u8]) -> Result<i64, u64> {
    hc::exe(tmp_filename(), text, false).map_err(error_ch)
}

/// `blkdev.tmp_filename`, the name `ExePutS` gives its text (`Compiler/CMain.HC:578`).
fn tmp_filename<'a>() -> &'a str {
    // SAFETY: a string or NULL that lives as long as the system: `ramdisk::init` sets it,
    // as `KMain.HC:14` does, and no 5.03 code frees or replaces it. `hc::exe` copies it
    // before running any code.
    let name =
        unsafe { klib::cstr((&raw const crate::ramdisk::BLKDEV.tmp_filename).read_unaligned()) };
    core::str::from_utf8(name).unwrap_or_default()
}

/// `ExePutS` (`Compiler/CMain.HC:571`): compiles and runs `text` inside a try. A
/// `'Compiler'` or `'Break'`, thrown or returned, gives 0 (`:590-594`); any other
/// exception comes back for the caller to throw once it has dropped its buffers.
pub fn exe_catch(text: &[u8], just_load: bool) -> Result<i64, u64> {
    let mut r = Ok(0);
    if tried(|| r = hc::exe(tmp_filename(), text, just_load).map_err(error_ch)) {
        // SAFETY: `Fs` is the running task; `tried` left the exception in `except_ch`.
        r = Err(unsafe { (*cpu::fs()).except_ch } as u64);
    }
    match r {
        Err(ch)
            if ch == u64::from_le_bytes(*b"Compiler")
                || ch == u64::from_le_bytes(*b"Break\0\0\0") =>
        {
            Ok(0)
        }
        r => r,
    }
}

/// The exception a compilation that failed with `e` ends in: the one its output threw,
/// or `'Compiler'` after printing the error.
pub fn error_ch(e: holyc::prs::Error) -> u64 {
    match e.throw {
        Some(ch) => ch,
        None => {
            print_error(e);
            u64::from_le_bytes(*b"Compiler")
        }
    }
}

/// Throws the exception compiler output threw (`Error::throw`), after dropping `e`;
/// otherwise gives `e` back.
pub fn rethrow(e: holyc::prs::Error) -> holyc::prs::Error {
    if let Some(ch) = e.throw {
        drop(e);
        task::throw(ch);
    }
    e
}

/// Prints a compile error and throws `'Compiler'` (`LexExcept`, `Compiler/CExcept.HC:32`).
pub fn compile_error(e: holyc::prs::Error) -> ! {
    task::throw(error_ch(e))
}

/// Prints a compile error as `LexExcept` does. `e` is dropped first: printing runs the
/// key devices, which can throw.
pub fn print_error(e: holyc::prs::Error) {
    let text = alloc::format!("{}:{}: {}{}\n", e.file, e.line, e.msg, e.tok);
    drop(e);
    crate::api::out(text);
}

/// Throws `'Compiler'` once the error is printed.
pub fn compile_error_quiet() -> ! {
    task::throw(u64::from_le_bytes(*b"Compiler"))
}

const JOB_DONE: i64 = 0;
const JOB_CONT: i64 = 1;
const JOB_EXIT: i64 = 2;

/// `JobRunOne` (`Job.HC:254`): runs the first waiting job of `ctrl`, which is locked and
/// not empty. `irqs` is whether the job runs with interrupts on.
fn job_run_one(irqs: bool, ctrl: *mut CJobCtrl) -> i64 {
    let was_on = interrupts::are_enabled();
    let fs = cpu::fs();
    // SAFETY: the queue is locked and not empty; the job is taken out before it runs.
    unsafe {
        let job = (*ctrl).next_waiting;
        let flags = (*job).flags;
        let mut res = if flags >> JOBf_EXIT_ON_COMPLETE & 1 != 0 {
            JOB_EXIT
        } else {
            JOB_CONT
        };
        let code = (*job).job_code;
        if matches!(code, JOBT_SPAWN_TASK | JOBT_CALL | JOBT_EXE_STR) {
            que_rem(job);
            lbts(&raw mut (*job).flags, JOBf_DISPATCHED);
            unlock(ctrl);
        }
        match code {
            JOBT_SPAWN_TASK => {
                let name = (*job).aux_str;
                let name = if name.is_null() {
                    b"Unnamed"
                } else {
                    klib::cstr(name)
                };
                (*job).spawned_task = task::spawn(
                    (*job).addr as u64,
                    (*job).fun_arg,
                    name,
                    (*job).aux1 as *mut CTask,
                    (*job).aux2,
                    flags >> JOBf_ADD_TO_QUE & 1 != 0,
                );
            }
            JOBT_CALL | JOBT_EXE_STR => {
                set_irqs(irqs);
                lbtr(&raw mut (*fs).task_flags, TASKf_IDLE);
                tried(|| {
                    (*job).res = if code == JOBT_CALL {
                        task::call((*job).addr as u64, &[(*job).fun_arg as i64])
                    } else {
                        exe(klib::cstr((*job).aux_str))
                    }
                });
                set_irqs(was_on);
            }
            _ => res = JOB_DONE,
        }
        if res != JOB_DONE {
            let master = (*job).master_task;
            let free = flags >> JOBf_FREE_ON_COMPLETE & 1 != 0;
            // The job goes to the done queue of its master, or of the task it ran in.
            let done = if !master.is_null() {
                &raw mut (*master).srv_ctrl
            } else {
                ctrl
            };
            if !free {
                interrupts::disable();
                lock(done);
                que_ins(job, (*done).last_done);
                lbts(&raw mut (*job).flags, JOBf_DONE);
                unlock(done);
                set_irqs(was_on);
            }
            if !master.is_null() {
                if flags >> JOBf_FOCUS_MASTER & 1 != 0
                    && !bt(&raw const (*master).win_inhibit, WIf_SELF_FOCUS)
                {
                    (&raw mut kbd::SYS_FOCUS_TASK).write(master);
                }
                if flags >> JOBf_WAKE_MASTER & 1 != 0 {
                    task::suspend(master, false);
                }
            }
            if free {
                job_del(job);
            }
        }
        res
    }
}

/// `CoreAPSethTask` (`MultiProc.HC:194`): an AP's Seth task runs the jobs `JobQue`
/// gives it and frees the core's dead tasks. It says it waits for a message while its
/// queue is still locked, so `JobQue`, which wakes it only then, cannot miss it.
pub extern "sysv64" fn seth_task(_: *mut u8) {
    let fs = cpu::fs();
    // SAFETY: `Fs` is this core's Seth task, which never dies; its queue is locked as in
    // the original. A job runs inside a try (`job_run_one`); nothing here is owned.
    unsafe {
        let ctrl = &raw mut (*fs).srv_ctrl;
        loop {
            interrupts::enable();
            loop {
                task::task_kill_dying();
                lock(ctrl);
                if (*ctrl).next_waiting == ctrl.cast() || job_run_one(true, ctrl) == JOB_DONE {
                    break;
                }
            }
            interrupts::disable();
            lbts(&raw mut (*fs).task_flags, TASKf_AWAITING_MSG);
            unlock(ctrl);
            lbts(&raw mut (*fs).task_flags, TASKf_IDLE);
            task::yield_now();
            lbtr(&raw mut (*fs).task_flags, TASKf_IDLE);
        }
    }
}

/// `SpawnQue` (`MultiProc.HC:247`): spawns a task on core `target` through its Seth task
/// and waits for it.
pub fn spawn_que(
    entry: usize,
    data: *mut u8,
    name: *mut u8,
    target: i64,
    parent: *mut CTask,
    stk_size: i64,
    flags: i64,
) -> *mut CTask {
    let job = crate::api::JobQue(
        entry,
        data,
        target,
        flags,
        JOBT_SPAWN_TASK,
        name,
        parent as i64,
        stk_size,
    );
    let fs = cpu::fs();
    // SAFETY: the job stays in the Seth task's done queue until it is taken out here;
    // that queue is locked as in the original.
    unsafe {
        while !bt(&raw const (*job).flags, JOBf_DONE) {
            lbts(&raw mut (*fs).task_flags, TASKf_IDLE);
            task::yield_now();
        }
        lbtr(&raw mut (*fs).task_flags, TASKf_IDLE);
        let (res, ctrl) = ((*job).spawned_task, (*job).ctrl);
        without_interrupts(|| {
            while lbts(&raw mut (*ctrl).flags, JOBCf_LOCKED) {
                task::yield_now();
            }
            que_rem(job);
            unlock(ctrl);
        });
        job_del(job);
        res
    }
}

/// `JobsHndlr` (`Job.HC:331`): runs every waiting job of `task` and returns how many.
pub fn jobs_hndlr(irqs: bool, task: *mut CTask) -> i64 {
    let task = if task.is_null() { cpu::fs() } else { task };
    let was_on = interrupts::are_enabled();
    let mut cnt = 0;
    // SAFETY: the caller passes a live task; its queue is read locked, interrupts off.
    unsafe {
        let ctrl = &raw mut (*task).srv_ctrl;
        loop {
            interrupts::disable();
            lock(ctrl);
            if (*ctrl).next_waiting == ctrl.cast() {
                break;
            }
            match job_run_one(irqs, ctrl) {
                JOB_CONT => cnt += 1,
                JOB_EXIT => task::exit(),
                _ => break,
            }
        }
        unlock(ctrl);
    }
    set_irqs(was_on);
    cnt
}

/// `PopUp` (`Job.HC:359`): runs text in a new servant task. With a parent it waits for
/// the result; without one it returns at once and the task ends itself.
pub fn pop_up(text: &[u8], parent: *mut CTask, pu_task: *mut *mut CTask) -> i64 {
    let entry = srv_cmd_line as extern "sysv64" fn(*mut u8);
    let task = task::spawn(
        entry as *const () as u64,
        null_mut(),
        b"Servant",
        parent,
        0,
        true,
    );
    let set = |t: *mut CTask| {
        if !pu_task.is_null() {
            // SAFETY: the caller's variable.
            unsafe { pu_task.write_unaligned(t) };
        }
    };
    if parent.is_null() {
        let flags = 1 << JOBf_EXIT_ON_COMPLETE | 1 << JOBf_FREE_ON_COMPLETE;
        task_exe(task, parent, text, flags);
        set(task);
        return 0;
    }
    // SAFETY: `Fs` is the running task.
    unsafe { (*cpu::fs()).popup_task = task };
    let flags = 1 << JOBf_WAKE_MASTER | 1 << JOBf_FOCUS_MASTER;
    let job = task_exe(task, parent, text, flags);
    set(task);
    let res = job_res_scan(job).unwrap_or(0);
    // SAFETY: as above.
    unsafe { (*cpu::fs()).popup_task = null_mut() };
    task::kill(task, true);
    set(null_mut());
    res
}

/// `Adam` (`Job.HC:386`): makes the Adam task compile and run text, and waits for it.
pub fn adam(text: &[u8]) -> i64 {
    let (fs, adam) = (cpu::fs(), task::adam());
    let job = if fs == adam {
        let job = task_exe(adam, fs, text, 0);
        jobs_hndlr(interrupts::are_enabled(), null_mut());
        job
    } else {
        task_wait(adam, false);
        task_exe(adam, fs, text, 1 << JOBf_WAKE_MASTER)
    };
    job_res_scan(job).unwrap_or(0)
}

/// Text that prints `text` and frees its copy, as `XTalk` and `In` send it
/// (`Job.HC:419-422`).
pub fn print_and_free(text: &[u8]) -> Vec<u8> {
    let adam = mem::adam_heaps().1;
    let st = mem::malloc(text.len() as i64 + 1, adam);
    // SAFETY: the block holds the text and its NUL.
    unsafe {
        st.copy_from_nonoverlapping(text.as_ptr(), text.len());
        st.add(text.len()).write(0);
    }
    alloc::format!("\"%s\",{0};Free({0});", st as u64).into_bytes()
}

/// `InStr` (`Job.HC:438`): sends code to the running task's own input. In an input
/// filter task it runs at once; the exception it ends in is returned, for the caller to
/// throw once its buffers are dropped.
pub fn in_str(text: &[u8]) -> Result<(), u64> {
    let fs = cpu::fs();
    // SAFETY: `Fs` is the running task.
    if unsafe { bt(&raw const (*fs).task_flags, TASKf_INPUT_FILTER_TASK) } {
        exe_value(text).map(|_| ())
    } else {
        task_text(fs, null_mut(), text, 1 << JOBf_HIGHEST_PRIORITY);
        Ok(())
    }
}

/// `FlushMsgs` (`Message.HC:113`): drops the messages waiting for the running task.
pub fn flush_msgs() {
    while kbd::scan_msg(-2, cpu::fs()).0 != MSG_NULL {}
}

/// `SrvTaskCont` (`KTask.HC:352`): serves jobs for ever.
pub fn srv_task_cont() -> ! {
    let fs = cpu::fs();
    let was_on = interrupts::are_enabled();
    flush_msgs();
    loop {
        interrupts::disable();
        // SAFETY: `Fs` is the running task.
        unsafe {
            if jobs_hndlr(was_on, null_mut()) != 0 && i64::from((*fs).title_src) == TTS_TASK_NAME {
                (&raw mut (*fs).task_title)
                    .cast::<u8>()
                    .copy_from((&raw const (*fs).task_name).cast(), TASK_NAME_LEN as usize);
            }
            flush_msgs();
            lbts(&raw mut (*fs).task_flags, TASKf_IDLE);
            lbts(&raw mut (*fs).task_flags, TASKf_AWAITING_MSG);
        }
        task::yield_now();
        set_irqs(was_on);
    }
}

/// Calls the HolyC function `name` of the running task's symbol table, if it is there
/// (`CallExtStr`, `KUtils.HC`). The original faults when it is missing.
pub fn call_ext_str(name: &[u8], args: &[i64]) -> i64 {
    // SAFETY: the table chain of the running task; a function entry holds code that
    // takes these arguments.
    unsafe {
        let table = (*cpu::fs()).hash_table;
        let h = klib::hash::hash_find(name, table, HTT_FUN, 1) as *mut CHashFun;
        if h.is_null() {
            return 0;
        }
        task::call((*h).exe_addr as u64, args)
    }
}

/// `SrvCmdLine` (`KTask.HC:402`): the entry of a servant task.
pub extern "sysv64" fn srv_cmd_line(_: *mut u8) {
    // SAFETY: `Fs` is the running task.
    unsafe { (*cpu::fs()).win_inhibit = WIG_USER_TASK_DFT as u32 };
    call_ext_str(b"SrvStartUp", &[]);
    srv_task_cont()
}

/// `UserCmdLine` (`KTask.HC:410`): the entry of a terminal task.
pub extern "sysv64" fn user_cmd_line(_: *mut u8) {
    let fs = cpu::fs();
    // SAFETY: `Fs` is the running task.
    unsafe {
        (*fs).win_inhibit = WIG_USER_TASK_DFT as u32;
        call_ext_str(b"UserStartUp", &[]);
        lbts(&raw mut (*fs).display_flags, DISPLAYf_SHOW);
    }
    // UserTaskCont (KTask.HC:383): the terminal's read, compile and run loop.
    loop {
        if tried(|| {
            if let Err(e) = hc::cmd_line() {
                compile_error(e);
            }
        }) {
            task::put_except(true);
        }
    }
}

/// `InputFilterTask` (`Message.HC:1`): runs the text jobs queued for the task behind it,
/// whose keys it sends on as messages, and then leaves the ring of filters.
extern "sysv64" fn input_filter_task(_: *mut u8) {
    let fs = cpu::fs();
    let was_on = interrupts::are_enabled();
    // SAFETY: `Fs` is the running task; the filter ring was linked by `task_text` and
    // is changed with interrupts off.
    unsafe {
        (*fs).win_inhibit = WIG_USER_TASK_DFT as u32;
        lbts(&raw mut (*fs).task_flags, TASKf_INPUT_FILTER_TASK);
        let last = (*fs).last_input_filter_task;
        let old_filter = lbts(&raw mut (*last).task_flags, TASKf_FILTER_INPUT);
        if old_filter {
            lbts(&raw mut (*fs).task_flags, TASKf_FILTER_INPUT);
        } else {
            lbtr(&raw mut (*fs).task_flags, TASKf_FILTER_INPUT);
        }
        loop {
            interrupts::disable();
            jobs_hndlr(was_on, null_mut());
            let head: *mut CJob = (&raw mut (*fs).srv_ctrl.next_waiting).cast();
            let job = (*head).next;
            if job == head || (*job).job_code != JOBT_TEXT_INPUT {
                break;
            }
            que_rem(job);
            set_irqs(was_on);
            exe_caught(klib::cstr((*job).aux_str));
            job_del(job);
        }
        let (next, last) = ((*fs).next_input_filter_task, (*fs).last_input_filter_task);
        (*next).last_input_filter_task = last;
        (*last).next_input_filter_task = next;
        if !old_filter {
            lbtr(&raw mut (*last).task_flags, TASKf_FILTER_INPUT);
        }
    }
    set_irqs(was_on);
}
