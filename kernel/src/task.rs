//! Tasks, the cooperative scheduler and exceptions.
//! Originals: `Kernel/Sched.HC` (context switch, `Yield`, the task queue), `Kernel/KTask.HC`
//! (`TaskInit`, `Spawn`, `Exit`, `TaskEnd`), `Kernel/KExcept.HC`, `Kernel/KMisc.HC:142-157`
//! (`Sleep`), `Kernel/KStart64.HC:3-40` and `Kernel/MultiProc.HC:116` (Adam and core 0).
//!
//! Left out until their users exist: the breakpoint patching in the context switch and
//! `Exit`'s debugger branch (phase 5).
use crate::{console, cpu, mem, print, timer};
use core::arch::{asm, global_asm};
use core::mem::{offset_of, size_of};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, Ordering};
use klib::hc::*;
use klib::que::{bt, lbtr, lbts, que_init, que_ins, que_rem};
use x86_64::instructions::interrupts::{self, without_interrupts};

/// `adam_task` and core 0's `CCPU`. Both come from the code heap, which lies below 2 GB
/// as `TaskValidate` and 32-bit addresses in compiled code need.
pub static mut ADAM: *mut CTask = null_mut();
pub static mut CPU0: *mut CCPU = null_mut();
/// `CSysFixedArea.init_fpu_mmx`: the FXSAVE image every task starts with.
#[repr(align(16))]
struct Fpu([u8; size_of::<CFPU>()]);
static mut INIT_FPU: Fpu = Fpu([0; size_of::<CFPU>()]);
/// `sys_semas`: one lock word per cache line. `Yield` reads `SEMA_SINGLE_USER`.
pub static mut SYS_SEMAS: [[u64; DFT_CACHE_LINE_WIDTH as usize / 8]; SEMA_SEMAS_NUM as usize] =
    [[0; DFT_CACHE_LINE_WIDTH as usize / 8]; SEMA_SEMAS_NUM as usize];
/// `sys_num_spawned_tasks`.
static NUM_SPAWNED: core::sync::atomic::AtomicI64 = core::sync::atomic::AtomicI64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
/// `DYING_JIFFIES` (`KernelA.HH:3264`): how long a dead task's memory is kept.
const DYING_JIFFIES: i64 = JIFFY_FREQ / 5;
const FS_BASE_MSR: u32 = 0xC000_0100;

// The context switch pushes and pops the registers straight into the `CTask`.
const _: () = assert!(offset_of!(CTask, r15) - offset_of!(CTask, rcx) == 12 * 8);

global_asm!(
    r#"
// rax = the new FS base. Keeps every other register.
set_fs_base:
    push rcx
    push rdx
    mov rdx, rax
    shr rdx, 32
    mov ecx, {FS_BASE_MSR}
    wrmsr
    pop rdx
    pop rcx
    ret

// TASK_CONTEXT_SAVE (Sched.HC:53). Out: rsi = Fs. Interrupts are off.
task_context_save:
    push rsi
    pushfq
    mov rsi, fs:[{addr}]
    pop qword ptr [rsi + {rflags}]
    pop qword ptr [rsi + {rsi_}]
    mov [rsi + {rax_}], rax
    mov rax, rsp                    // push onto the task structure, as the original does
    lea rsp, [rsi + {r15} + 8]
    push r15
    push r14
    push r13
    push r12
    push r11
    push r10
    push r9
    push r8
    push rdi
    push rbp
    push rbx
    push rdx
    push rcx
    mov rsp, rax
    mov rax, [rsi + {fpu_mmx}]
    fxsave64 [rax]
    mov rdx, [rsi + {bpt_lst}]      // the task's breakpoints out of the code (Sched.HC:89)
3:  test rdx, rdx
    jz 4f
    mov rdi, [rdx + {bpt_addr}]
    mov al, [rdx + {bpt_val}]
    mov [rdi], al
    mov rdx, [rdx + {bpt_next}]
    jmp 3b
4:  ret

// _TASK_CONTEXT_RESTORE (Sched.HC:92): resumes the task Fs.
    .global task_context_restore
task_context_restore:
    inc qword ptr gs:[{cpu_swap_cnter}]
    mov rsi, fs:[{addr}]
    bt dword ptr [rsi + {rflags}], 9
    jnc 2f
    bts dword ptr gs:[{cpu_flags}], {RAN_A_TASK}
2:  bt qword ptr [rsi + {task_flags}], {DISABLE_BPTS}
    jc 4f
    mov rdx, [rsi + {bpt_lst}]      // and back in, as OC_BPT (Sched.HC:106)
3:  test rdx, rdx
    jz 4f
    mov rdi, [rdx + {bpt_addr}]
    mov byte ptr [rdi], 0xCC
    mov rdx, [rdx + {bpt_next}]
    jmp 3b
4:  inc qword ptr [rsi + {swap_cnter}]
    mov rax, [rsi + {fpu_mmx}]
    fxrstor64 [rax]
    mov rax, rsp
    lea rsp, [rsi + {rcx_}]
    pop rcx
    pop rdx
    pop rbx
    pop rbp
    pop rdi
    pop r8
    pop r9
    pop r10
    pop r11
    pop r12
    pop r13
    pop r14
    pop r15
    mov rsp, rax
    mov rax, [rsi + {rax_}]
    push 0x60                       // CGDT.ds
    push qword ptr [rsi + {rsp_}]
    push qword ptr [rsi + {rflags}]
    push 0x40                       // CGDT.cs64
    push qword ptr [rsi + {rip}]
    mov rsi, [rsi + {rsi_}]
    iretq

// END_RSI_TASK and _TASK_END_NOW (Sched.HC:140). The stack is given up, so it is only aligned.
end_rsi_task:
    mov rax, rsi
    call set_fs_base
    .global task_end_now
task_end_now:
    and rsp, -16
    cld
    call {task_end}
    test al, 1                      // set: the task runs on, its kill still pending
    jnz 6f
    mov rsi, rax
    call set_fs_base
    jmp restore_rsi_task
6:  and rax, -2
    mov rsi, rax
    call set_fs_base
    jmp restore_rsi_task3

// _YIELD (Sched.HC:150). Rust calls it as a function without arguments.
    .global task_yield
task_yield:
    pushfq
    test byte ptr [rip + {semas} + {SINGLE_USER}], 1
    jz 2f
    popfq                           // single user: the task is not changed
    ret
2:  cli
    call task_context_save
    lea rbx, [rip + 9f]
    mov [rsi + {rip}], rbx
    pop qword ptr [rsi + {rflags}]
    mov [rsi + {rsp_}], rsp
    mov rsi, [rsi + {next_task}]

// RESTORE_RSI_TASK (Sched.HC:166): runs the first ready task from rsi on.
restore_rsi_task:
    test qword ptr [rip + {ctrl_alt_flags}], {CTRL_ALT_ANY}
    jnz handle_ctrl_alt
restore_rsi_task2:
    bt qword ptr [rsi + {task_flags}], {KILL_TASK}
    jc end_rsi_task
restore_rsi_task3:
    test qword ptr [rsi + {task_flags}], {WAITING}
    jnz 4f
    mov rax, [rip + {cnts}]         // cnts.jiffies
    cmp [rsi + {wake_jiffy}], rax
    jg 4f
    mov rax, rsi
    call set_fs_base
    jmp task_context_restore
4:  mov rsi, [rsi + {next_task}]
    cmp gs:[{seth_task}], rsi
    jne restore_rsi_task
    btr dword ptr gs:[{cpu_flags}], {RAN_A_TASK}
    jc restore_rsi_task             // a task ran, so interrupts had their chance
    mov rax, gs:[{idle_task}]       // nothing is ready: wait for an interrupt as the idle task
    mov rsp, [rax + {stk}]
    add rsp, {IDLE_STK_TOP}
    call set_fs_base
    sti
    hlt
// SYS_IDLE_PT (Sched.HC:203): where an interrupt finds the idle task; the profiler and
// the debugger name it.
    .global sys_idle_pt
sys_idle_pt:
    cli
restore_seth_task_if_ready:
    mov rsi, gs:[{seth_task}]
    jmp restore_rsi_task
// _RET: where a task that yielded resumes; its stack holds the return address of `Yield`.
    .global task_yield_ret
task_yield_ret:
9:  ret

// HANDLE_SYSF_KEY_EVENT (Sched.HC:211): a <CTRL-ALT> key asked the scheduler for
// something. The task in rsi was saved, so the registers are free.
handle_ctrl_alt:
    and rsp, -16
    mov rdi, rsi
    call {ctrl_alt}
    mov rsi, rax
    jmp restore_rsi_task2

// Where a task's entry function returns to. The return leaves the stack 8 bytes off what
// Rust expects at a function's start.
    .global task_return
task_return:
    and rsp, -16
    call {exit}

// IRQ_TIMER (KInts.HC:15): the tick. It saves the task and goes back through the
// scheduler, which ends a task that was told to die and skips one that began to wait.
    .global irq_timer
irq_timer:
    call task_context_save
    cld
    mov rax, [rsp]
    mov [rsi + {rip}], rax
    mov rax, [rsp + 16]
    mov [rsi + {rflags}], rax
    mov rax, [rsp + 24]
    mov [rsi + {rsp_}], rax
    mov rdi, gs:[{cpu_addr}]
    lock inc qword ptr [rdi + {total_jiffies}]
    bt qword ptr [rsi + {task_flags}], {IDLE}
    jnc 2f
    lock inc qword ptr [rdi + {idle_pt_hits}]
2:  mov rax, [rdi + {profiler_timer_irq}]
    test rax, rax
    jz 3f
    push rsi
    call rax                        // ProfTimerInt(task), which removes its argument
3:  mov rbx, rsi
    and rsp, -16
    call {tick}
    mov rdi, [rbx + {rip}]          // USB keys enter at interrupt level, as IRQ 1 does
    call {usb_kbd}
    mov rsi, rbx
    cmp rsi, gs:[{idle_task}]
    je restore_seth_task_if_ready
    jmp restore_rsi_task

// The try block of Rust code. rdi = function, rsi = its argument. Returns 0 if the
// function returned and 1 if it threw. It does what compiled HolyC does around `try`:
// `SysTry` with a catch handler and a continuation, then `SysUntry` (KExcept.HC:66).
    .global sys_try_call
sys_try_call:
    push rbp
    mov rbp, rsp
    push rbx
    push r12
    push r13
    push r14
    push r15
    sub rsp, 8
    mov r12, rdi
    mov r13, rsi
    call {try_new}
    lea rcx, [rip + 7f]
    mov [rax + {hndlr_catch}], rcx
    lea rcx, [rip + 8f]
    mov [rax + {hndlr_untry}], rcx
    mov [rax + {e_rsp}], rsp
    mov [rax + {e_rbp}], rbp
    pushfq
    pop qword ptr [rax + {e_rflags}]
    mov rdi, r13
    call r12
    call {sys_untry}
    xor eax, eax
6:  add rsp, 8
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret
7:  mov rax, fs:[{addr}]            // the catch handler: it runs on the thrower's stack
    mov byte ptr [rax + {catch_except}], 1
    ret
8:  call {sys_untry}                // the continuation: rsp and rbp are the try's again
    mov eax, 1
    jmp 6b

// TestExcept and TakeExcept (KExcept.HC:3-24) for the frame in rdi: calls its catch
// handler with the registers of its try. Returns if the handler did not catch;
// otherwise continues behind the try and never returns.
    .global except_dispatch
except_dispatch:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    mov rax, rdi
    mov rbp, [rax + {e_rbp}]
    mov rsi, [rax + {e_rsi}]
    mov rdi, [rax + {e_rdi}]
    mov r10, [rax + {e_r10}]
    mov r11, [rax + {e_r11}]
    mov r12, [rax + {e_r12}]
    mov r13, [rax + {e_r13}]
    mov r14, [rax + {e_r14}]
    mov r15, [rax + {e_r15}]
    push qword ptr [rax + {e_rflags}]
    popfq
    call [rax + {hndlr_catch}]
    mov rax, fs:[{addr}]
    cmp byte ptr [rax + {catch_except}], 0
    jne 2f
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    ret
2:  mov rax, [rax + {last_except}]
    mov rsp, [rax + {e_rsp}]
    jmp [rax + {hndlr_untry}]

// SysTry(catch_start,untry_start) for HolyC code (KExcept.HC:66): arguments on the stack,
// 16 bytes removed on return. The frame gets the caller's rbp, its rsp after the call
// and the registers that hold its register variables (SaveExceptRegs).
    .global hc_sys_try
hc_sys_try:
    push rsi
    push rdi
    push r10
    push r11
    mov rax, rsp
    and rsp, -16
    push rax
    sub rsp, 8
    call {try_new}
    add rsp, 8
    pop rsp
    pop r11
    pop r10
    pop rdi
    pop rsi
    mov rcx, [rsp + 8]
    mov [rax + {hndlr_catch}], rcx
    mov rcx, [rsp + 16]
    mov [rax + {hndlr_untry}], rcx
    lea rcx, [rsp + 24]
    mov [rax + {e_rsp}], rcx
    mov [rax + {e_rbp}], rbp
    mov [rax + {e_rsi}], rsi
    mov [rax + {e_rdi}], rdi
    mov [rax + {e_r10}], r10
    mov [rax + {e_r11}], r11
    mov [rax + {e_r12}], r12
    mov [rax + {e_r13}], r13
    mov [rax + {e_r14}], r14
    mov [rax + {e_r15}], r15
    pushfq
    pop qword ptr [rax + {e_rflags}]
    ret 16

// SysUntry() for HolyC code, which keeps rsi, rdi, r10 and r11 across a call.
    .global hc_sys_untry
hc_sys_untry:
    push rsi
    push rdi
    push r10
    push r11
    mov rax, rsp
    and rsp, -16
    push rax
    sub rsp, 8
    call {sys_untry}
    add rsp, 8
    pop rsp
    pop r11
    pop r10
    pop rdi
    pop rsi
    ret

// throw(ch,no_log) for HolyC code. It does not return here.
    .global hc_throw
hc_throw:
    mov rdi, [rsp + 8]
    and rsp, -16
    call {throw}

// hc_call(addr, argc, argv): calls HolyC code with the arguments pushed right to left.
// HolyC code keeps rbp, rsi, rdi and r10 to r15; it removes its arguments unless it is
// variadic, so rsp is taken from rbp afterwards. The result is rax.
    .global hc_call
hc_call:
    push rbp
    mov rbp, rsp
    push rbx
    push r12
    push r13
    push r14
    push r15
3:  test rsi, rsi
    jz 4f
    dec rsi
    push qword ptr [rdx + rsi * 8]
    jmp 3b
4:  call rdi
    cld
    lea rsp, [rbp - 40]
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret

// hc_call on another stack, whose top is in rcx; rbp still leads back to this one.
    .global hc_call_on
hc_call_on:
    push rbp
    mov rbp, rsp
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov rsp, rcx
    jmp 3b

// CallStkGrow (KTask.HC:110) as HolyC code calls it: threshold, size, fp, argc and the
// arguments on the stack. It is argpop, so it removes them itself (decision I35). With
// enough stack left it drops its own four and jumps to fp, as the original does
// (KTask.HC:117-127); fp returns to the caller. Otherwise it calls the export's thunk,
// which grows the stack, on a copy of the arguments, and then removes them.
    .global call_stk_grow_fast
call_stk_grow_fast:
    mov rax, fs:[{addr}]
    mov rax, [rax + {stk}]
    lea rax, [rax + {stk_base}]
    mov rcx, rsp
    sub rcx, rax                    // UnusedStk (KDbg.HC:53)
    xor edx, edx
    mov rax, [rsp + 32]             // argc
    test rax, rax
    cmovg rdx, rax
    shl rdx, 3
    add rdx, {grow_need}            // the copied arguments and the grow's frames
    sub rcx, rdx
    cmp rcx, [rsp + 8]
    jl 7f
    pop rax                         // return address
    add rsp, 16                     // threshold, size
    pop rcx                         // fp
    add rsp, 8                      // argc
    push rax
    jmp rcx
7:
    push rbp
    mov rbp, rsp                    // [rbp+16] threshold .. [rbp+40] argc, [rbp+48] arguments
    // The thunk's RET removes five slots (three arguments, argc, argv), one more than the
    // four copied below when argc is 0. Without this pad RSP would return above [rbp], and
    // an interrupt could overwrite the saved RBP before `leave` (PR #168).
    push rax
    mov rcx, [rbp + 40]
    test rcx, rcx
    jle 6f
5:
    push qword ptr [rbp + 8*rcx + 40]
    dec rcx
    jnz 5b
6:
    push qword ptr [rbp + 40]
    push qword ptr [rbp + 32]
    push qword ptr [rbp + 24]
    mov rax, 0x7FFFFFFFFFFFFFFF     // a threshold the thunk's own check cannot meet
    push rax
    call qword ptr [rip + {stk_grow_slow}]
    leave                           // whatever the thunk removed, the copy is gone
    pop rcx                         // return address
    xor edx, edx
    mov r8, [rsp + 24]              // argc
    test r8, r8
    cmovg rdx, r8
    lea rsp, [rsp + 8*rdx + 32]
    jmp rcx
"#,
    stk_base = const offset_of!(CTaskStk, stk_base),
    grow_need = const 16 + GROW_FRAMES,
    stk_grow_slow = sym STK_GROW_SLOW,
    FS_BASE_MSR = const FS_BASE_MSR,
    bpt_lst = const offset_of!(CTask, bpt_lst),
    profiler_timer_irq = const offset_of!(CCPU, profiler_timer_irq),
    bpt_addr = const offset_of!(CBpt, addr),
    bpt_val = const offset_of!(CBpt, val),
    bpt_next = const offset_of!(CBpt, next),
    DISABLE_BPTS = const TASKf_DISABLE_BPTS,
    addr = const offset_of!(CTask, addr),
    rflags = const offset_of!(CTask, rflags),
    rip = const offset_of!(CTask, rip),
    rsp_ = const offset_of!(CTask, rsp),
    rsi_ = const offset_of!(CTask, rsi),
    rax_ = const offset_of!(CTask, rax),
    rcx_ = const offset_of!(CTask, rcx),
    r15 = const offset_of!(CTask, r15),
    fpu_mmx = const offset_of!(CTask, fpu_mmx),
    swap_cnter = const offset_of!(CTask, swap_cnter),
    next_task = const offset_of!(CTask, next_task),
    task_flags = const offset_of!(CTask, task_flags),
    wake_jiffy = const offset_of!(CTask, wake_jiffy),
    stk = const offset_of!(CTask, stk),
    catch_except = const offset_of!(CTask, catch_except),
    last_except = const offset_of!(CTask, last_except),
    KILL_TASK = const TASKf_KILL_TASK,
    IDLE = const TASKf_IDLE,
    WAITING = const 1 << TASKf_AWAITING_MSG | 1 << TASKf_SUSPENDED,
    IDLE_STK_TOP = const MEM_DFT_STK as usize + offset_of!(CTaskStk, stk_base),
    cpu_addr = const offset_of!(CCPU, addr),
    cpu_flags = const offset_of!(CCPU, cpu_flags),
    cpu_swap_cnter = const offset_of!(CCPU, swap_cnter),
    seth_task = const offset_of!(CCPU, seth_task),
    idle_task = const offset_of!(CCPU, idle_task),
    total_jiffies = const offset_of!(CCPU, total_jiffies),
    idle_pt_hits = const offset_of!(CCPU, idle_pt_hits),
    RAN_A_TASK = const CPUf_RAN_A_TASK,
    hndlr_catch = const offset_of!(CExcept, hndlr_catch),
    hndlr_untry = const offset_of!(CExcept, hndlr_untry),
    e_rsp = const offset_of!(CExcept, rsp),
    e_rbp = const offset_of!(CExcept, rbp),
    e_rflags = const offset_of!(CExcept, rflags),
    e_rsi = const offset_of!(CExcept, rsi),
    e_rdi = const offset_of!(CExcept, rdi),
    e_r10 = const offset_of!(CExcept, r10),
    e_r11 = const offset_of!(CExcept, r11),
    e_r12 = const offset_of!(CExcept, r12),
    e_r13 = const offset_of!(CExcept, r13),
    e_r14 = const offset_of!(CExcept, r14),
    e_r15 = const offset_of!(CExcept, r15),
    SINGLE_USER = const SEMA_SINGLE_USER * DFT_CACHE_LINE_WIDTH,
    semas = sym SYS_SEMAS,
    cnts = sym timer::CNTS,
    tick = sym timer::tick,
    usb_kbd = sym crate::kbd::usb_drain,
    exit = sym exit,
    task_end = sym task_end,
    ctrl_alt = sym ctrl_alt,
    ctrl_alt_flags = sym crate::api::sys_ctrl_alt_flags,
    CTRL_ALT_ANY = const 1 << CTRL_ALT_DEL | 1 << CTRL_ALT_TAB | 1 << CTRL_ALT_X | 1 << CTRL_ALT_C,
    try_new = sym try_new,
    sys_untry = sym sys_untry,
    throw = sym throw_sysv,
);

unsafe extern "sysv64" {
    fn task_yield();
    fn task_yield_ret();
    fn irq_timer();
    fn task_end_now() -> !;
    fn task_return() -> !;
    fn sys_try_call(f: extern "sysv64" fn(*mut u8), data: *mut u8) -> u64;
    fn except_dispatch(e: *mut CExcept);
    fn hc_sys_try();
    fn hc_sys_untry();
    fn hc_throw();
    fn hc_call(addr: u64, argc: usize, argv: *const i64) -> i64;
    fn hc_call_on(addr: u64, argc: usize, argv: *const i64, top: u64) -> i64;
    fn call_stk_grow_fast();
}

/// Where `call_stk_grow_fast` goes to grow the stack: the compiler's thunk to the export.
static mut STK_GROW_SLOW: u64 = 0;

/// Stack that `call_stk_grow_fast` keeps for the Rust frames of a grow (thunk, export,
/// `call_stk_grow`, `stk_new`, `malloc`, HeapLog's hook, an `OutMem` throw) on top of the
/// caller's threshold; the original grows in assembly and needs none. Painted stacks
/// under the debug kernel with `KERNEL_TRACE` used at most 2441 bytes for a grow, 2601
/// with HeapLog on and 4745 for an `OutMem` throw (#13, PR #164). Too little overwrites
/// the stack record below `stk_base`.
const GROW_FRAMES: usize = 0x2000;

/// `CallStkGrow` as HolyC code calls it, growing through `slow`, the address HolyC code
/// called before: the compiler's thunk to the `CallStkGrow` export.
pub fn stk_grow_entry(slow: u64) -> u64 {
    // SAFETY: written once in Adam, before the entry is bound and any HolyC code calls it.
    unsafe { (&raw mut STK_GROW_SLOW).write(slow) };
    call_stk_grow_fast as unsafe extern "sysv64" fn() as usize as u64
}

extern "sysv64" fn throw_sysv(ch: u64) -> ! {
    throw(ch)
}

/// `SysTry`, `SysUntry` and `throw` as HolyC code calls them.
pub fn hc_except() -> [u64; 3] {
    [
        hc_sys_try as unsafe extern "sysv64" fn() as usize as u64,
        hc_sys_untry as unsafe extern "sysv64" fn() as usize as u64,
        hc_throw as unsafe extern "sysv64" fn() as usize as u64,
    ]
}

/// Calls HolyC code at `addr` with `args` and returns what it left in RAX.
///
/// # Safety
/// `addr` is code of a HolyC function that takes `args.len()` arguments. It can read and
/// write any memory and can throw, which drops the Rust frames above the catching try.
pub unsafe fn call(addr: u64, args: &[i64]) -> i64 {
    // SAFETY: as for this function; `hc_call` keeps the registers Rust expects.
    unsafe { hc_call(addr, args.len(), args.as_ptr()) }
}

/// `TaskStkNew` (`KTask.HC:100`): a stack record of at least `size` bytes in `heap`. With
/// `whole`, the stack is every whole page of the block the heap gave, as the original's
/// `MSize` is (`KTask.HC:104`); otherwise it is `size` rounded up to pages (decision I37).
fn stk_new(size: i64, heap: *mut CHeapCtrl, whole: bool) -> *mut CTaskStk {
    let base = offset_of!(CTaskStk, stk_base) as i64;
    // The heap uses 512-byte blocks. Neither stack edge may share a 4 KiB page
    // with JIT code: TCG treats stack writes there as self-modifying code.
    const PAGE: i64 = 4096;
    if !(0..=i64::MAX - base - 2 * PAGE).contains(&size) {
        throw(u64::from_le_bytes(*b"OutMem\0\0"));
    }
    let reserved = (size + base + PAGE - 1) & !(PAGE - 1);
    // Inline MAllocAligned's offset header (MAllocFree.HC:423-432): its extra Rust
    // call frames exhaust the 0x800-byte growth threshold used by StkGrow.
    let raw = mem::malloc(reserved + PAGE + 7, heap);
    let stk = ((raw as usize + PAGE as usize + 7) & !(PAGE as usize - 1)) as *mut CTaskStk;
    // SAFETY: [stk-8, stk+reserved) lies in the allocation. The negative offset
    // lets Free recover `raw`; the stack itself owns whole hardware pages. MSize
    // counts from `raw`, the live allocation, so `raw + msize` ends the block, and its
    // last whole page is at or above `stk + reserved`.
    unsafe {
        let top = if whole {
            (raw as i64 + klib::mem::msize(raw)) & !(PAGE - 1)
        } else {
            stk as i64 + reserved
        };
        stk.cast::<i64>()
            .sub(1)
            .write_unaligned(raw as i64 - stk as i64);
        (*stk).next_stk = null_mut();
        (*stk).stk_ptr = 0;
        (*stk).stk_size = top - stk as i64 - base;
    }
    stk
}

/// The first address above a stack record's stack.
fn stk_top(stk: *mut CTaskStk) -> u64 {
    // SAFETY: a record made by `stk_new`.
    unsafe { &raw const (*stk).stk_base as u64 + (*stk).stk_size as u64 }
}

/// `CallStkGrow` (`KTask.HC:110`): calls `addr` with `args`, on a new stack of `size` bytes
/// in the task's data heap when less than `threshold` bytes of the current one are left.
///
/// # Safety
/// As for `call`. A throw out of `addr` leaves the new stack in `Fs->stk`, as in the
/// original.
pub unsafe fn call_stk_grow(threshold: i64, size: i64, addr: u64, args: &[i64]) -> i64 {
    if crate::api::UnusedStk(null_mut()) >= threshold {
        // SAFETY: as for this function.
        return unsafe { call(addr, args) };
    }
    let task = cpu::fs();
    // The original's grown stack is the whole block `TaskStkNew` got, its `MSize`
    // (KTask.HC:101-105): about twice a big request. StkGrow's exact grows rely on it.
    // A negative or unallocatable size stays as it is, for `stk_new` to refuse.
    let base = offset_of!(CTaskStk, stk_base) as i64;
    let size = match size.checked_add(base).and_then(klib::mem::msize_for) {
        Some(m) if size >= 0 => m - base,
        _ => size,
    };
    // SAFETY: `Fs` is the running task; the new record goes on its list of stacks while
    // the call runs on it, so `UnusedStk` measures the right one.
    unsafe {
        let stk = stk_new(size, (*task).data_heap, true);
        (*stk).next_stk = (*task).stk;
        (*task).stk = stk;
        let res = hc_call_on(addr, args.len(), args.as_ptr(), stk_top(stk) & !15);
        (*task).stk = (*stk).next_stk;
        mem::free(stk.cast());
        res
    }
}

/// True from the moment `Fs` is a task, so that `throw` has a chain to walk.
pub fn started() -> bool {
    STARTED.load(Ordering::Relaxed)
}

/// `adam_task`.
pub fn adam() -> *mut CTask {
    // SAFETY: written once by `init`.
    unsafe { (&raw const ADAM).read() }
}

/// `TaskInit` (`KTask.HC:190`) for a task whose heaps `HeapCtrlInit` has just set up, which
/// is why the original's first lines, which empty the heaps' block queues, are not here.
fn task_init(task: *mut CTask, stk_size: i64) {
    // SAFETY: `task` is a zeroed `CTask` with heaps; every member is written by value.
    unsafe {
        (*task).addr = task;
        (*task).next_task = task;
        (*task).last_task = task;
        (*task).next_input_filter_task = task;
        (*task).last_input_filter_task = task;
        // `sys_num_spawned_tasks++` (KTask.HC:197), locked: two cores spawn.
        (*task).task_num = NUM_SPAWNED.fetch_add(1, Ordering::Relaxed);
        (*task).rflags = RFLAGG_NORMAL;
        (*task).win_inhibit = WIG_TASK_DFT as u32;
        // An empty ring of children: the head is where a child's sibling links would be.
        let children = (&raw mut (*task).next_child_task)
            .byte_sub(offset_of!(CTask, next_sibling_task))
            .cast();
        (*task).next_child_task = children;
        (*task).last_child_task = children;
        que_init(&raw mut (*task).srv_ctrl.next_waiting); // JobCtrlInit (Job.HC:18)
        que_init(&raw mut (*task).srv_ctrl.next_done);
        que_init(&raw mut (*task).next_cc);
        que_init(&raw mut (*task).next_except);
        que_init(&raw mut (*task).next_ctrl);
        que_init(&raw mut (*task).next_ode);

        let heap = (*task).data_heap;
        let fpu = mem::malloc_aligned(size_of::<CFPU>() as i64, 16, heap);
        fpu.copy_from_nonoverlapping((&raw const INIT_FPU.0).cast(), size_of::<CFPU>());
        (*task).fpu_mmx = fpu.cast();
        let table = mem::logged(|| klib::hash::hash_table_new(TASK_HASH_TABLE_SIZE, heap));
        (*task).hash_table = mem::must(table);

        let stk = stk_new(
            if stk_size == 0 { MEM_DFT_STK } else { stk_size },
            heap,
            false,
        );
        (*task).stk = stk;
        (*task).rsp = stk_top(stk) as i64;

        let text = &raw const console::TEXT;
        (*task).text_attr = (WHITE << 4 | BLUE) as u8;
        // `DrvTextAttrGet(':')` without drives (BlkDev/DskDrv.HC:328); drives are step 4.5.
        (*task).border_attr = (BLACK << 4 | WHITE) as u8;
        (*task).win_left = 1;
        (*task).win_right = (*text).cols - 2;
        (*task).win_top = 13;
        (*task).win_bottom = (*text).rows - 2;
        // The home directory, once there is a drive (`KTask.HC:231-235`).
        let home = (&raw const crate::ramdisk::BLKDEV.home_dir).read_unaligned();
        let dir = if home.is_null() {
            &b"/Home"[..]
        } else {
            let drv = (&raw const crate::ramdisk::BLKDEV.let_to_drv).read_unaligned();
            (*task).cur_dv = drv[usize::from(*home - b'A') & 31];
            &klib::cstr(home)[2..]
        };
        (*task).cur_dir = mem::str_new(dir, heap);
        // Seed(,task) (KMathB.HC:147)
        let (mut seed, mut flags) = ((*task).rand_seed, (*task).task_flags);
        klib::math::seed(
            &mut seed,
            &mut flags,
            0,
            core::arch::x86_64::_rdtsc() as i64,
        );
        ((*task).rand_seed, (*task).task_flags) = (seed, flags);
    }
}

/// `TaskQueIns` (`Sched.HC:258`): puts `task` in the run queue before `pred`.
pub fn task_que_ins(task: *mut CTask, pred: *mut CTask) {
    // SAFETY: both are tasks; interrupts are off, so the scheduler sees whole links.
    without_interrupts(|| unsafe {
        let last = (*pred).last_task;
        (*last).next_task = task;
        (*pred).last_task = task;
        (*task).last_task = last;
        (*task).next_task = pred;
    })
}

/// `TaskQueInsChild` (`Sched.HC:284`): makes `task` the last child of its parent.
fn task_que_ins_child(task: *mut CTask) {
    // SAFETY: as in `task_que_ins`; the parent's child ring was set up by `task_init`.
    without_interrupts(|| unsafe {
        let pred = (*(*task).parent_task).last_child_task;
        let last = (*pred).last_sibling_task;
        (*last).next_sibling_task = task;
        (*pred).last_sibling_task = task;
        (*task).last_sibling_task = last;
        (*task).next_sibling_task = pred;
    })
}

/// A heap control for `task` on `pool` (`HeapCtrlInit`, `Mem/HeapCtrl.HC:1`).
fn heap_new(task: *mut CTask, pool: *mut CBlkPool) -> *mut CHeapCtrl {
    let hc = mem::calloc(size_of::<CHeapCtrl>() as i64, mem::adam_heaps().1).cast();
    // SAFETY: `hc` is zeroed and writable; the pool is one of the two system pools.
    unsafe { klib::mem::heap_ctrl_init(hc, task, pool) };
    hc
}

/// `Spawn` (`KTask.HC:242`) on this core. `entry` is the address of the function the task
/// starts in, a Rust `extern "sysv64" fn(*mut u8)` or a HolyC function; the idle task has 0. It gets `data` in rdi and, as HolyC code expects it, on the stack, and returns to `Exit`.
/// A null `parent` is the core's first task. A task that is not queued never runs.
pub fn spawn(
    entry: u64,
    data: *mut u8,
    name: &[u8],
    parent: *mut CTask,
    stk_size: i64,
    queue: bool,
) -> *mut CTask {
    // SAFETY: the new task is ours until it is queued; every member is written by value.
    unsafe {
        let task = mem::calloc(size_of::<CTask>() as i64, (*adam()).code_heap) as *mut CTask;
        (*task).task_signature = TASK_SIGNATURE_VAL as u32;
        let parent = if parent.is_null() {
            (*cpu::gs()).seth_task
        } else {
            parent
        };
        (*task).parent_task = parent;
        (*task).gs = (*parent).gs;
        (*task).code_heap = heap_new(task, &raw mut mem::CODE_BP);
        let data_bp = (&raw const mem::DATA_BP).read();
        (*task).data_heap = if data_bp.is_null() {
            (*task).code_heap
        } else {
            heap_new(task, data_bp)
        };
        task_init(task, stk_size);
        (*task).rip = entry as i64;
        (*task).rdi = data as i64;
        // Rust code needs the stack 16-byte aligned before the call that the return address
        // stands for, so the argument is pushed a second time when that takes it.
        let mut rsp = (*task).rsp as *mut u64;
        for _ in 0..2 - (rsp as usize / 8) % 2 {
            rsp = rsp.sub(1);
            rsp.write(data as u64);
        }
        rsp = rsp.sub(1);
        rsp.write(task_return as unsafe extern "sysv64" fn() -> ! as usize as u64);
        (*task).rsp = rsp as i64;
        (*(*task).hash_table).next = (*parent).hash_table;
        let name = &name[..name.len().min(TASK_NAME_LEN as usize - 1)];
        (&raw mut (*task).task_name)
            .cast::<u8>()
            .copy_from(name.as_ptr(), name.len());
        (&raw mut (*task).task_title)
            .cast::<u8>()
            .copy_from(name.as_ptr(), name.len());
        (*task).title_src = TTS_TASK_NAME as u8;
        if queue {
            without_interrupts(|| {
                task_que_ins_child(task);
                task_que_ins(task, cpu::fs());
            });
        }
        task
    }
}

/// Makes the Adam task and core 0's structure, as `KStart64.HC:3-40`, `KMain.HC:139-150`
/// and `Core0Init` (`MultiProc.HC:354`) do, and points the timer interrupt at the
/// scheduler. The caller is Adam from here on, still on the firmware's stack.
pub fn init() {
    let (code_heap, data_heap) = mem::adam_heaps();
    // SAFETY: runs once on the boot core with interrupts off, after `mem::init`.
    unsafe {
        asm!("fninit", "fxsave64 [{}]", in(reg) &raw mut INIT_FPU, options(nostack));
        // SSE starts with every exception masked.
        (&raw mut INIT_FPU).cast::<u32>().byte_add(24).write(0x1F80);

        let c = mem::calloc(
            (size_of::<CCPU>() * MP_PROCESSORS_NUM as usize) as i64,
            code_heap,
        ) as *mut CCPU;
        let task = mem::calloc(size_of::<CTask>() as i64, code_heap) as *mut CTask;
        (*c).addr = c; // CPUStructInit (MultiProc.HC:116)
        (*c).idle_factor = 0.01;
        que_init(&raw mut (*c).next_dying);
        (*c).seth_task = task;
        cpu::set_gs_base(c);

        (*code_heap).mem_task = task;
        (*data_heap).mem_task = task;
        ((*task).code_heap, (*task).data_heap) = (code_heap, data_heap);
        (*task).task_signature = TASK_SIGNATURE_VAL as u32;
        (*task).gs = c;
        task_init(task, MEM_ADAM_STK);
        cpu::set_fs_base(task);
        cpu::attach_bsp(c);
        let name = b"Adam Task CPU00";
        (&raw mut (*task).task_name)
            .cast::<u8>()
            .copy_from(name.as_ptr(), name.len());
        (&raw mut (*task).task_title)
            .cast::<u8>()
            .copy_from(name.as_ptr(), name.len());
        (*task).title_src = TTS_TASK_NAME as u8;
        (*task).win_top += 1;
        (&raw mut ADAM).write(task);
        (&raw mut CPU0).write(c);
        STARTED.store(true, Ordering::Relaxed);

        // The idle task only lends its stack and its `CTask` to the halt in the scheduler.
        let idle = spawn(0, null_mut(), b"Idle Task", task, 0, false);
        lbts(&raw mut (*idle).task_flags, TASKf_IDLE);
        (*c).idle_task = idle;
    }
    cpu::set_gate(
        I_TIMER as u8,
        irq_timer as unsafe extern "sysv64" fn() as usize as u64,
        0,
    );
}

/// Runs `Fs` on this core from its saved context: an AP enters its Seth task this way
/// (`MultiProc.HC:66-68`). Interrupts are off; the current stack is given up.
pub fn resume() -> ! {
    // SAFETY: FS and GS name this core's task and CCPU; `task_context_restore` loads
    // every register of the task and never returns.
    unsafe {
        asm!(
            "and rsp, -16",
            "jmp task_context_restore",
            options(noreturn)
        )
    }
}

/// Leaves the firmware's stack for Adam's and calls `f` there (`KStart64.HC:37`).
pub fn run_on_adam_stack(f: extern "sysv64" fn() -> !) -> ! {
    // SAFETY: Adam's stack is unused and its top is 8-byte aligned; nothing of the old
    // stack is used again.
    unsafe {
        asm!("mov rsp, {sp}", "xor ebp, ebp", "call {f}", "ud2",
            sp = in(reg) (*adam()).rsp & !15, f = in(reg) f, options(noreturn))
    }
}

/// `Yield`: lets the other tasks run.
pub fn yield_now() {
    // SAFETY: `Fs` is a queued task; the scheduler restores every register.
    unsafe { task_yield() }
}

/// `SleepUntil` (`KMisc.HC:142`).
pub fn sleep_until(wake_jiffy: i64) {
    let task = cpu::fs();
    // SAFETY: `Fs` is the running task.
    unsafe {
        let old_idle = lbts(&raw mut (*task).task_flags, TASKf_IDLE);
        (*task).wake_jiffy = wake_jiffy;
        yield_now();
        if !old_idle {
            lbtr(&raw mut (*task).task_flags, TASKf_IDLE);
        }
    }
}

/// `Sleep` (`KMisc.HC:150`).
pub fn sleep(ms: i64) {
    if ms == 0 {
        yield_now()
    } else {
        sleep_until(timer::jiffies() + ms * JIFFY_FREQ / 1000)
    }
}

/// `_RET`: where a task that yielded resumes (`StkRep`, KDbg.HC:122).
pub fn yield_ret() -> i64 {
    task_yield_ret as *const () as usize as i64
}

/// Makes `task`, which is not running, continue at `f`, as `task->rip=&Break` does
/// (`KExcept.HC:146`, `Sched.HC:248`). A task that yielded resumes at a `RET`, so `f`
/// takes its place and returns from `Yield` when it is done, as in the original. A task
/// stopped elsewhere gets an aligned stack under `f` that ends the task if `f` returns.
pub fn redirect(task: *mut CTask, f: extern "sysv64" fn()) {
    // SAFETY: a task that is not running; its saved stack pointer is in its stack.
    without_interrupts(|| unsafe {
        if (*task).rip != yield_ret() {
            let rsp = ((*task).rsp as u64 & !15) as *mut u64;
            let rsp = rsp.sub(1);
            rsp.write(task_return as unsafe extern "sysv64" fn() -> ! as usize as u64);
            (*task).rsp = rsp as i64;
        }
        (*task).rip = f as usize as i64;
    })
}

/// `Exit` (`KTask.HC:1`): ends the running task. A task's entry function returns to it.
pub extern "sysv64" fn exit() -> ! {
    interrupts::disable();
    crate::hc::release(cpu::fs()); // ending itself, the task leaves any compiler operation
    // SAFETY: `Fs` is the running task; `task_end_now` gives up this stack.
    unsafe {
        lbts(&raw mut (*cpu::fs()).task_flags, TASKf_KILL_TASK);
        task_end_now()
    }
}

/// `TaskValidate` (`KTask.HC:22`).
pub fn task_validate(task: *mut CTask) -> bool {
    // SAFETY: an address in the low 2 GB is identity-mapped, so the two members can be read.
    (1..=i32::MAX as usize).contains(&(task as usize))
        && unsafe { (*task).addr == task && (*task).task_signature == TASK_SIGNATURE_VAL as u32 }
}

/// `Kill` (`KTask.HC:48`) without the break variant: tells the scheduler to end `task`.
pub fn kill(task: *mut CTask, wait: bool) -> bool {
    // SAFETY: the task is validated before each use.
    unsafe {
        // No core's Seth task dies (KTask.HC:62-64).
        let n = crate::api::mp_cnt_get().clamp(1, MP_PROCESSORS_NUM);
        if !task_validate(task) || (0..n as usize).any(|i| (*CPU0.add(i)).seth_task == task) {
            return false;
        }
        lbts(&raw mut (*task).task_flags, TASKf_KILL_TASK);
        while wait && task_validate(task) && bt(&raw const (*task).task_flags, TASKf_KILL_TASK) {
            yield_now();
        }
    }
    true
}

/// `Suspend` (`KTask.HC:78`): the scheduler skips a suspended task. Returns the old state.
pub fn suspend(task: *mut CTask, state: bool) -> bool {
    // SAFETY: the task is validated first; interrupts are off in between.
    without_interrupts(|| unsafe {
        if !task_validate(task) {
            false
        } else if state {
            lbts(&raw mut (*task).task_flags, TASKf_SUSPENDED)
        } else {
            lbtr(&raw mut (*task).task_flags, TASKf_SUSPENDED)
        }
    })
}

/// `TaskRstAwaitingMsg` (`Job.HC:25`): wakes a task that waits for a message, and its pop-ups.
pub fn task_rst_awaiting_msg(mut task: *mut CTask) {
    // SAFETY: each task is validated before use.
    without_interrupts(|| unsafe {
        while task_validate(task) {
            lbtr(&raw mut (*task).task_flags, TASKf_AWAITING_MSG);
            task = (*task).popup_task;
        }
    })
}

/// `TaskEnd` (`KTask.HC:442`): takes the task `Fs` out of the queues and returns the task
/// to run next. Called by the scheduler with interrupts off.
extern "sysv64" fn task_end() -> *mut CTask {
    let task = cpu::fs();
    // A task inside a compiler operation runs on until the operation ends (`hc::freed`).
    // Its `TASKf_KILL_TASK` stays set, so `Kill(task,TRUE)` keeps waiting; bit 0 of the
    // result tells the scheduler to run it all the same (`task_end_now`).
    if crate::hc::defer_end(task) {
        return task.wrapping_byte_add(1);
    }
    // SAFETY: `Fs` is a valid task and its rings are well formed; interrupts are off.
    unsafe {
        if task == (&raw const crate::api::sys_task_being_scrn_updated).read() {
            lbts(&raw mut (*task).task_flags, TASKf_KILL_TASK);
            return (*task).next_task;
        }
        if (*task).task_end_cb != 0 {
            (*task).wake_jiffy = 0;
            lbtr(&raw mut (*task).task_flags, TASKf_KILL_TASK);
            task_rst_awaiting_msg(task);
            suspend(task, false);
            (*task).rip = (*task).task_end_cb as i64;
            (*task).task_end_cb = 0;
            return task;
        }
        let parent = (*task).parent_task;
        if !parent.is_null() && (*parent).popup_task == task {
            (*parent).popup_task = null_mut();
            kill(parent, false);
            return parent;
        }
        crate::api::drvs_release(task);
        // A task with children dies after them.
        let children: *mut CTask = (&raw mut (*task).next_child_task)
            .byte_sub(offset_of!(CTask, next_sibling_task))
            .cast();
        let mut child = (*children).next_sibling_task;
        if child != children {
            while child != children {
                lbts(&raw mut (*child).task_flags, TASKf_KILL_TASK);
                child = (*child).next_sibling_task;
            }
            return (*task).next_task;
        }
        if lbtr(&raw mut (*task).display_flags, DISPLAYf_SHOW) {
            lbts(&raw mut SYS_SEMAS[SEMA_UPDATE_WIN_Z_BUF as usize], 0);
        }
        while lbts(&raw mut (*task).task_flags, TASKf_TASK_LOCK) {
            core::hint::spin_loop();
        }
        let ctrl = &raw mut (*task).srv_ctrl;
        while lbts(&raw mut (*ctrl).flags, JOBCf_LOCKED) {
            core::hint::spin_loop();
        }
        // JobQueDel (Job.HC:9) of both queues.
        for head in [&raw mut (*ctrl).next_waiting, &raw mut (*ctrl).next_done] {
            let head = head.cast::<CJob>();
            let mut job = (*head).next;
            while job != head {
                let next = (*job).next;
                que_rem(job);
                crate::job::job_del(job);
                job = next;
            }
        }
        if !bt(&raw const (*task).display_flags, DISPLAYf_NOT_RAW) {
            lbts(&raw mut SYS_SEMAS[SEMA_FLUSH_VGA_IMAGE as usize], 0); // IsRaw: VGAFlush
        }
        if (&raw const crate::kbd::SYS_FOCUS_TASK).read() == task {
            lbtr(&raw mut SYS_SEMAS[SEMA_SINGLE_USER as usize], 0);
            (&raw mut crate::kbd::SYS_FOCUS_TASK).write(null_mut());
            let f = (&raw const crate::api::fp_set_std_palette).read();
            if f != 0 {
                call(f as u64, &[]);
            }
        }
        (*task).task_signature = 0;
        (*task).win_inhibit = 0;
        let (next, last) = (
            (*task).next_input_filter_task,
            (*task).last_input_filter_task,
        );
        (*last).next_input_filter_task = next;
        (*next).last_input_filter_task = last;
        let (next, last) = ((*task).next_sibling_task, (*task).last_sibling_task);
        (*last).next_sibling_task = next;
        (*next).last_sibling_task = last;
        let (next, last) = ((*task).next_task, (*task).last_task);
        (*last).next_task = next; // TaskQueRem (Sched.HC:272)
        (*next).last_task = last;
        lbtr(&raw mut (*ctrl).flags, JOBCf_LOCKED);
        lbtr(&raw mut (*task).task_flags, TASKf_TASK_LOCK);

        // The memory is freed later, in case a pointer to the task lingers.
        (*task).wake_jiffy = timer::jiffies() + DYING_JIFFIES;
        let c = cpu::gs();
        while lbts(&raw mut (*c).cpu_flags, CPUf_DYING_TASK_QUE) {
            core::hint::spin_loop();
        }
        que_ins(task, (*c).last_dying);
        lbtr(&raw mut (*c).cpu_flags, CPUf_DYING_TASK_QUE);
        next
    }
}

/// `TaskFocusNext` (`Sched.HC:38`): the next task after the focus task that takes focus.
pub fn task_focus_next() {
    // SAFETY: tasks of the run ring; the window manager's function is HolyC code.
    unsafe {
        let focus = &raw mut crate::kbd::SYS_FOCUS_TASK;
        let mut from = focus.read();
        focus.write(null_mut());
        if from.is_null() {
            from = adam();
        }
        let mut t = (*from).next_task;
        loop {
            if !bt(&raw const (*t).win_inhibit, WIf_SELF_FOCUS) {
                focus.write(t);
                let to_top = *crate::api::ext.add(EXT_WIN_TO_TOP as usize);
                if to_top != 0 {
                    call(to_top as u64, &[t as i64, 1]);
                }
                return;
            }
            t = (*t).next_task;
            if t == from {
                return;
            }
        }
    }
}

/// `HANDLE_SYSF_KEY_EVENT` (`Sched.HC:211`): Del reboots, Tab moves the focus, X ends and
/// C breaks the focus task. Returns the task to run. Interrupts are off.
extern "sysv64" fn ctrl_alt(rsi: *mut CTask) -> *mut CTask {
    cpu::set_fs_base(rsi);
    // Only core 0 handles the keys (Sched.HC:214-217).
    // SAFETY: GS is this core's CCPU.
    if unsafe { (*cpu::gs()).num } != 0 {
        return rsi;
    }
    let flags = &raw mut crate::api::sys_ctrl_alt_flags;
    // SAFETY: the flags, and tasks of the run ring.
    unsafe {
        if lbtr(flags, CTRL_ALT_DEL) {
            crate::acpi::reset();
        }
        if rsi == (*cpu::gs()).idle_task {
            return (*cpu::gs()).seth_task;
        }
        if lbtr(flags, CTRL_ALT_TAB) {
            task_focus_next();
            return rsi;
        }
        let focus = (&raw const crate::kbd::SYS_FOCUS_TASK).read();
        if lbtr(flags, CTRL_ALT_X) {
            task_focus_next();
            if focus.is_null() {
                return (*cpu::gs()).seth_task;
            }
            if !bt(&raw const (*focus).win_inhibit, WIf_SELF_FOCUS) {
                lbts(&raw mut (*focus).task_flags, TASKf_KILL_TASK);
            }
            // A task of another core may be running there: its own core ends it.
            return if (*focus).gs == cpu::gs() { focus } else { rsi };
        }
        if !lbtr(flags, CTRL_ALT_C) {
            return rsi;
        }
        // A break kept for a task while it compiled goes to that task (`hc::freed`).
        let kept = crate::hc::BREAK_TARGET.swap(null_mut(), core::sync::atomic::Ordering::AcqRel);
        let focus = if task_validate(kept) { kept } else { focus };
        if focus.is_null() {
            return (*cpu::gs()).seth_task;
        }
        // `Break` rewrites a stopped task's context; one of another core may be running.
        // shortcut: <CTRL-ALT-C> does not break a task of another core; it would need its
        // core to redirect it.
        if bt(&raw const (*focus).win_inhibit, WIf_SELF_FOCUS)
            || (*focus).gs != cpu::gs()
            || crate::hc::defer_break(focus)
        {
            return rsi;
        }
        if lbtr(&raw mut (*focus).task_flags, TASKf_BREAK_LOCKED) {
            lbts(&raw mut (*focus).task_flags, TASKf_PENDING_BREAK);
            return rsi;
        }
        redirect(focus, crate::api::break_entry);
        if !bt(&raw const (*focus).task_flags, TASKf_BREAK_TO_SHIFT_ESC) {
            (*focus).wake_jiffy = 0;
            task_rst_awaiting_msg(focus);
        }
        rsi
    }
}

/// `TaskKillDying` (`KTask.HC:528`): frees the tasks that died more than `DYING_JIFFIES` ago.
pub fn task_kill_dying() {
    let (c, now) = (cpu::gs(), timer::jiffies());
    // SAFETY: the dying queue holds whole `CTask`s that nothing else refers to. Interrupts
    // are off while the queue is locked: `task_end` waits for the lock with interrupts
    // off, and only this core's tasks use this core's queue, so nobody could release it.
    without_interrupts(|| unsafe {
        if (*c).kill_jiffy >= now {
            return;
        }
        while lbts(&raw mut (*c).cpu_flags, CPUf_DYING_TASK_QUE) {
            core::hint::spin_loop();
        }
        let head: *mut CTaskDying = (&raw mut (*c).next_dying).cast();
        let mut task = (*c).next_dying;
        while task != head && (*task).wake_jiffy < now {
            let next = (*task).next.cast();
            que_rem(task);
            let dead = task as *mut CTask; // TaskDel (KTask.HC:434)
            let (code_heap, data_heap) = ((*dead).code_heap, (*dead).data_heap);
            mem::heap_ctrl_del(code_heap);
            if data_heap != code_heap {
                mem::heap_ctrl_del(data_heap);
            }
            mem::free(dead.cast());
            task = next;
        }
        lbtr(&raw mut (*c).cpu_flags, CPUf_DYING_TASK_QUE);
        (*c).kill_jiffy = now + DYING_JIFFIES;
    })
}

/// The first half of `SysTry` (`KExcept.HC:66`): a new frame at the end of `Fs`'s chain.
extern "sysv64" fn try_new() -> *mut CExcept {
    let task = cpu::fs();
    // SAFETY: `Fs` is the running task.
    unsafe {
        let e = mem::malloc(size_of::<CExcept>() as i64, (*task).data_heap) as *mut CExcept;
        que_ins(e, (*task).last_except);
        e
    }
}

/// `SysUntry` (`KExcept.HC:79`): drops the newest frame.
extern "sysv64" fn sys_untry() {
    // SAFETY: called only between `try_new` and the end of that try.
    unsafe {
        let e = (*cpu::fs()).last_except;
        que_rem(e);
        mem::free(e.cast());
    }
}

/// Calls `f(data)` inside a try block. True if it threw; `Fs->except_ch` then says what.
/// The frames between the throw and here are dropped without their destructors, so `f`
/// must not own anything across a call that can throw.
pub fn try_call(f: extern "sysv64" fn(*mut u8), data: *mut u8) -> bool {
    // SAFETY: `Fs` is a task; `sys_try_call` keeps the registers Rust expects.
    unsafe { sys_try_call(f, data) != 0 }
}

/// `throw` (`KExcept.HC:86`): offers the exception `ch`, up to eight characters, to each
/// catch handler from the newest on. Without a taker the kernel panics. The callers are
/// recorded as zero: Rust code has no frame-pointer chain to walk.
pub fn throw(ch: u64) -> ! {
    if !started() {
        let ch = ch.to_le_bytes();
        panic(
            core::str::from_utf8(&ch).unwrap_or("exception before the first task"),
            0,
        );
    }
    let task = cpu::fs();
    // `AdamLog("Except:...")` of the original (KExcept.HC:95), to the serial log when the
    // kernel is built with KERNEL_TRACE set; it would split program output otherwise.
    if option_env!("KERNEL_TRACE").is_some() {
        let code = ch.to_le_bytes();
        let code = &code[..code.iter().position(|&c| c == 0).unwrap_or(8)];
        crate::log!("throw {} in {}", ascii(code), name(task));
    }
    // A throw leaves every compiler operation of this task (`hc::lock`).
    crate::hc::release(task);
    // SAFETY: `Fs` is the running task and its exception chain holds frames of live trys.
    unsafe {
        (*task).except_ch = ch as i64;
        (*task).except_callers = [null_mut(); TASK_EXCEPT_CALLERS as usize];
        (*task).except_rbp = 0;
        (*task).catch_except = 0;
        while (*task).next_except != (&raw mut (*task).next_except).cast() {
            let e = (*task).last_except;
            except_dispatch(e);
            que_rem(e);
            mem::free(e.cast());
        }
    }
    // `Raw(ON)` first, as the original does (`KExcept.HC:104-106`).
    crate::api::Raw(true);
    put_except(false);
    panic("Unhandled Exception", 0)
}

/// `PutExcept` (`KExcept.HC:44`): prints the exception and says whether it is caught. The
/// original prints the callers as symbols (`%P`), which need the symbol table of phase 4.
pub fn put_except(catch_it: bool) {
    let task = cpu::fs();
    // SAFETY: `Fs` is the running task.
    let (ch, callers) = unsafe { (((*task).except_ch).to_le_bytes(), (*task).except_callers) };
    // A stack buffer and a direct `PutS`: nothing owned or allocated on the way to an
    // unhandled throw's report, which an unhandled `'OutMem'` reaches too.
    let mut buf = [0u8; 128];
    let mut n = 0;
    let mut push = |c: u8| {
        if n < buf.len() - 1 {
            buf[n] = c;
            n += 1;
        }
    };
    b"Except:".iter().for_each(|&c| push(c));
    ch.iter().take_while(|&&c| c != 0).for_each(|&c| push(c));
    for &caller in &callers[..6] {
        push(b':');
        let v = caller as u64;
        for i in (0..(64 - v.leading_zeros()).div_ceil(4).max(1)).rev() {
            push(b"0123456789ABCDEF"[(v >> (4 * i)) as usize & 15]);
        }
    }
    push(b'\n');
    crate::api::PutS(buf.as_mut_ptr());
    // SAFETY: as above.
    unsafe { (*task).catch_except = catch_it as i8 };
}

/// `Panic` (`KDbg.HC:638`). The original enters the debugger, which is phase 5; this
/// prints the message and stops the machine.
pub fn panic(msg: &str, num: u64) -> ! {
    interrupts::disable();
    print!("\nPanic: {msg} {num:#X}\n");
    cpu::halt()
}

/// `task`'s name as text for the log. `task` must be a live task.
pub fn name(task: *mut CTask) -> alloc::string::String {
    // SAFETY: the caller passes a live task; its name is a NUL-terminated array.
    ascii(unsafe { klib::cstr((&raw const (*task).task_name).cast()) })
}

/// Bytes as text for the log; anything but printable ASCII shows as `.`.
fn ascii(b: &[u8]) -> alloc::string::String {
    b.iter()
        .map(|&c| {
            if (32..127).contains(&c) {
                c as char
            } else {
                '.'
            }
        })
        .collect()
}
