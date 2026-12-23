//! The modern profile's descriptor tables, `syscall` entry, exception entry, user-copy routine
//! and kernel-stack switch (AD6, I54, docs/AD6-Process-Contract.md "Syscalls" and "Fault
//! containment"). The compatibility `CGDT` has no `STAR`-compatible pair, so this profile loads
//! a flat GDT: null, kernel code 0x08, kernel data 0x10, user data 0x1B, user code 0x23, TSS 0x28.
use super::Regs;
use core::arch::global_asm;
use core::sync::atomic::{AtomicU64, Ordering};
use x86_64::instructions::segmentation::{CS, DS, ES, FS, GS, SS, Segment};
use x86_64::instructions::tables::{lgdt, lidt, load_tss};
use x86_64::registers::control::Cr2;
use x86_64::registers::model_specific::Msr;
use x86_64::structures::gdt::SegmentSelector;

const USER_CS: u64 = 0x23;
const USER_SS: u64 = 0x1B;
/// The user's RFLAGS at entry: interrupts on, so the timer preempts it (#39), IOPL 0. `syscall`
/// clears IF and so does every gate; `proc::syscall` turns it on for the call itself (I107), where
/// a tick is only acknowledged and the PS/2 interrupt only fills the input ring.
const USER_RFLAGS: u64 = 0x202;
/// The local APIC timer's vector (I13), and the spurious vector `apic::init` programs.
const TIMER: u64 = klib::hc::I_TIMER as u64;
const SPURIOUS: usize = crate::apic::SPURIOUS_VECTOR as usize;
/// The keyboard's and the mouse's interrupts, IRQ 1 and 12 at the original's vectors (GUI12).
const PS2_KBD: u64 = crate::kbd::KBD_VECTOR as u64;
const PS2_MOUSE: u64 = crate::kbd::MOUSE_VECTOR as u64;
/// RFLAGS bits `syscall` clears: IF, TF, DF, NT and AC. A user-set NT left in the kernel
/// would make the next `iretq` fault.
const SFMASK: u64 = 0x4_4700;

/// The 64-bit TSS. The I/O map offset lies past the limit, so ring 3 reaches no port.
#[repr(C, packed(4))]
struct Tss {
    _r0: u32,
    rsp0: u64,
    _rsp12: [u64; 2],
    _r1: u64,
    ist1: u64,
    _ist: [u64; 6],
    _r2: u64,
    _r3: u16,
    iomap: u16,
}
const _: () = assert!(size_of::<Tss>() == 104);

static mut TSS: Tss = Tss {
    _r0: 0,
    rsp0: 0,
    _rsp12: [0; 2],
    _r1: 0,
    ist1: 0,
    _ist: [0; 6],
    _r2: 0,
    _r3: 0,
    iomap: 104,
};
static mut GDT: [u64; 7] = [
    0,
    0x00AF_9A00_0000_FFFF, // kernel code
    0x00CF_9200_0000_FFFF, // kernel data
    0x00CF_F200_0000_FFFF, // user data
    0x00AF_FA00_0000_FFFF, // user code
    0,                     // TSS, set by `init`
    0,
];
static mut IDT: [[u64; 2]; 256] = [[0; 2]; 256];
#[repr(C, align(4096))]
struct Stack([u8; 0x4000]);
static mut DF_STACK: Stack = Stack([0; 0x4000]);

/// What `swapgs` reaches at a `syscall`: the user's `rsp`, then the running process's kernel
/// stack top.
#[repr(C)]
struct PerCpu {
    user_rsp: u64,
    kstack: u64,
}
static mut PERCPU: PerCpu = PerCpu {
    user_rsp: 0,
    kstack: 0,
};

/// The registers at a `syscall`, as the entry stub pushes them; the top five are an `iretq`
/// frame. The handler returns its result in `rax`.
#[repr(C)]
pub struct SysFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub r9: u64,
    pub r8: u64,
    pub r10: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rax: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

// `syscall`: switch to the process's kernel stack through the per-CPU area, save every user
// register and the FPU state, call the handler, and return by `sysret` when the saved `rip` is
// in the lower canonical half, otherwise by `iretq`. Exceptions 0 to 31, the timer at vector 32
// and every other vector up to 254: one stub each, as `fault_stubs` in `cpu.rs`, with `swapgs` on entry from and return to
// ring 3; an interrupt gate has cleared IF, TF and NT, and the common path clears AC and DF and
// saves the user's FPU state before Rust runs. The spurious vector returns at once and touches
// nothing. `ring3_copy` is the one place the kernel touches user memory, between `stac` and
// `clac`; a fault there resumes at the fixup. `ring3_switch` swaps kernel stacks; `ring3_enter`
// starts a process in ring 3 with clean registers.
global_asm!(
    r#"
.global ring3_syscall
ring3_syscall:
    swapgs
    mov gs:[0], rsp
    mov rsp, gs:[8]
.global ring3_syscall_stacked
ring3_syscall_stacked:
    push {uss}
    push qword ptr gs:[0]
    push r11
    push {ucs}
    push rcx
    push rax; push rdi; push rsi; push rdx; push r10; push r8; push r9
    push rbx; push rbp; push r12; push r13; push r14; push r15
    mov rbp, rsp
    sub rsp, 512
    and rsp, -16
    fxsave64 [rsp]
    call ring3_fpu_reset
    mov rdi, rbp
    call {syscall}
    fxrstor64 [rsp]
    mov rsp, rbp
    pop r15; pop r14; pop r13; pop r12; pop rbp; pop rbx
    pop r9; pop r8; pop r10; pop rdx; pop rsi; pop rdi; pop rax
    push rax
    mov rax, [rsp + 8]
    sar rax, 47
    pop rax
    jnz 2f
    pop rcx
    add rsp, 8
    pop r11
    swapgs
    mov rsp, [rsp]
    sysretq
    // Reached only for a non-canonical user `rip`, which `proc` never sets; `rcx` and `r11`
    // then hold the user's values popped above, not kernel ones.
2:  swapgs
    iretq

// The kernel's x87 control word and MXCSR, whatever the interrupted code left.
ring3_fpu_reset:
    fninit
    push 0x1F80
    ldmxcsr [rsp]
    add rsp, 8
    ret

.altmacro
.macro ring3_stub n
    .balign 16
    .if (\n > 31) || (((0x60227D00 >> \n) & 1) == 0)
    push 0
    .endif
    push \n
    jmp ring3_fault_common
.endm
    .balign 16
.global ring3_stubs
ring3_stubs:
.set ring3_vector, 0
.rept 255
    ring3_stub %ring3_vector
    .set ring3_vector, ring3_vector + 1
.endr

.global ring3_spurious
ring3_spurious:
    iretq

ring3_fault_common:
    clac
    test byte ptr [rsp + 24], 3
    jz 1f
    swapgs
1:  push r15; push r14; push r13; push r12; push r11; push r10; push r9; push r8
    push rbp; push rdi; push rsi; push rdx; push rcx; push rbx; push rax
    mov rdi, rsp
    mov rbp, rsp
    sub rsp, 512
    and rsp, -16
    fxsave64 [rsp]
    cld
    call ring3_fpu_reset
    call {fault}
    fxrstor64 [rsp]
    mov rsp, rbp
    pop rax; pop rbx; pop rcx; pop rdx; pop rsi; pop rdi; pop rbp
    pop r8; pop r9; pop r10; pop r11; pop r12; pop r13; pop r14; pop r15
    add rsp, 16
    test byte ptr [rsp + 8], 3
    jz 1f
    swapgs
1:  iretq

.global ring3_copy
ring3_copy:
    mov rcx, rdx
    stac
.global ring3_copy_insn
ring3_copy_insn:
    rep movsb
    clac
    xor eax, eax
    ret
.global ring3_copy_fixup
ring3_copy_fixup:
    clac
    mov eax, 1
    ret

.global ring3_switch
ring3_switch:
    push rbx; push rbp; push r12; push r13; push r14; push r15
    mov [rdi], rsp
    mov rsp, rsi
    pop r15; pop r14; pop r13; pop r12; pop rbp; pop rbx
    ret

.global ring3_call_on
ring3_call_on:
    push rbp
    mov rbp, rsp
    mov rsp, rdi
    and rsp, -16
    mov rdi, rdx
    call rsi
    mov rsp, rbp
    pop rbp
    ret

.global ring3_enter
ring3_enter:
    pop rdi
    xor eax, eax; xor ebx, ebx; xor ecx, ecx; xor edx, edx; xor esi, esi; xor ebp, ebp
    xor r8d, r8d; xor r9d, r9d; xor r10d, r10d; xor r11d, r11d
    xor r12d, r12d; xor r13d, r13d; xor r14d, r14d; xor r15d, r15d
    fninit
    push 0x1F80
    ldmxcsr [rsp]
    add rsp, 8
    pxor xmm0, xmm0; pxor xmm1, xmm1; pxor xmm2, xmm2; pxor xmm3, xmm3
    pxor xmm4, xmm4; pxor xmm5, xmm5; pxor xmm6, xmm6; pxor xmm7, xmm7
    pxor xmm8, xmm8; pxor xmm9, xmm9; pxor xmm10, xmm10; pxor xmm11, xmm11
    pxor xmm12, xmm12; pxor xmm13, xmm13; pxor xmm14, xmm14; pxor xmm15, xmm15
    swapgs
    iretq
"#,
    uss = const USER_SS,
    ucs = const USER_CS,
    syscall = sym crate::proc::syscall,
    fault = sym fault,
);

unsafe extern "sysv64" {
    static ring3_syscall: u8;
    static ring3_syscall_stacked: u8;
    static ring3_stubs: u8;
    static ring3_spurious: u8;
    static ring3_copy_insn: u8;
    static ring3_copy_fixup: u8;
    static ring3_enter: u8;
    fn ring3_copy(dst: *mut u8, src: *const u8, len: usize) -> u64;
    fn ring3_switch(save: *mut u64, load: u64);
    fn ring3_call_on(top: u64, f: u64, arg: u64);
}

/// Single-step traps dropped at the `syscall` entry, before its stack switch.
pub static ENTRY_TRAPS: AtomicU64 = AtomicU64::new(0);
/// Interrupts at vectors 33 to 254 but the PS/2 ones, which nothing in this profile routes.
pub static STRAYS: AtomicU64 = AtomicU64::new(0);
/// Timer ticks taken, from either ring; an idle halt waits on it (GUI12).
pub static TICKS: AtomicU64 = AtomicU64::new(0);

/// An exception, a PS/2 interrupt or a timer tick. A PS/2 interrupt moves the controller's bytes
/// into the input ring. A tick is acknowledged and, in ring 3, counted against the
/// process's slice (`proc::tick`). An exception taken in ring 3 ends that process
/// (`proc::user_fault`, never returns); a page or protection fault on the copy instruction
/// resumes at its fixup. A `syscall` run with
/// TF set traps at CPL 0 on the entry's first instructions, still on the user's `rsp` and GS;
/// #DB has its own stack, and the trap is dropped (`syscall` already cleared TF). Anything
/// else, and a double fault, NMI or machine check from either ring, is a kernel failure: dump
/// and halt.
extern "sysv64" fn fault(r: &mut Regs) {
    if matches!(r.vector, PS2_KBD | PS2_MOUSE) {
        crate::kbd::modern_irq(); // from ring 3, an idle halt or a call (GUI12, I107)
        crate::apic::eoi();
        return;
    }
    if r.vector == TIMER {
        crate::apic::eoi();
        TICKS.fetch_add(1, Ordering::Relaxed);
        super::call_handler(TIMER); // a 32-bit HPET is read on every tick
        // A tick in ring 3 may switch to another process and return here when this one runs
        // again; one taken during a call is only acknowledged, and the call's return charges it
        // (`proc::syscall`, #466).
        if r.cs & 3 == 3 {
            crate::proc::tick();
        }
        return;
    }
    if r.vector > TIMER {
        // Nothing should send another vector; one that comes is counted and acknowledged (an
        // EOI with nothing in service does nothing), never blamed on the interrupted process.
        STRAYS.fetch_add(1, Ordering::Relaxed);
        crate::apic::eoi();
        return;
    }
    let entry = &raw const ring3_syscall as u64..&raw const ring3_syscall_stacked as u64;
    if klib::uaccess::entry_trap(r.vector, r.cs, r.rip, entry) {
        ENTRY_TRAPS.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if r.cs & 3 == 3 && !matches!(r.vector, 2 | 8 | 18) {
        // Only a page fault sets CR2; any other value is an older fault's.
        let cr2 = if r.vector == 14 { Cr2::read_raw() } else { 0 };
        crate::proc::user_fault(r.vector, r.err, r.rip, cr2);
    }
    if matches!(r.vector, 13 | 14) && r.rip == &raw const ring3_copy_insn as u64 {
        r.rip = &raw const ring3_copy_fixup as u64;
        return;
    }
    super::report(r, &mut crate::serial::Serial, true);
    super::halt()
}

/// Copies `len` bytes from `src` to `dst`, one of which is user memory; false when that
/// faulted. The caller checked the user range with `klib::uaccess::check`.
///
/// # Safety
/// The kernel side is valid for `len` bytes and does not overlap the user side.
pub unsafe fn copy(dst: *mut u8, src: *const u8, len: usize) -> bool {
    // SAFETY: the routine moves `len` bytes; a fault on the user side resumes at the fixup,
    // and the kernel side is valid as the caller promises.
    unsafe { ring3_copy(dst, src, len) == 0 }
}

/// Switches to the kernel stack `load`, saving the current one's top in `save`; returns when
/// something switches back to it.
///
/// # Safety
/// `load` is a stack `ring3_switch` saved or `first_stack` made, which nothing runs on.
pub unsafe fn switch(save: *mut u64, load: u64) {
    // A call runs with interrupts on (I107); the scheduler and every switch run with them off.
    x86_64::instructions::interrupts::disable();
    // SAFETY: as the caller promises; the routine saves and restores the callee-saved registers.
    unsafe { ring3_switch(save, load) }
}

/// Runs `f` on the stack below `top` and returns to this one.
///
/// # Safety
/// The memory below `top` is an unused, mapped stack deep enough for `f`.
pub unsafe fn call_on<F: FnOnce()>(top: u64, f: F) {
    extern "sysv64" fn run<F: FnOnce()>(f: *mut Option<F>) {
        // SAFETY: `call_on` passes its own `Option`, alive until the call returns.
        if let Some(f) = unsafe { (*f).take() } {
            f()
        }
    }
    let mut f = Some(f);
    // SAFETY: as the caller promises; the routine restores this stack before returning.
    unsafe { ring3_call_on(top, run::<F> as *const () as u64, (&raw mut f) as u64) }
}

/// Lays out a new process's kernel stack below `top` so that switching to it enters `entry` in
/// ring 3 with `rsp` and `rdi`; returns the stack pointer to switch to.
pub fn first_stack(top: u64, entry: u64, rsp: u64, rdi: u64) -> u64 {
    let enter = &raw const ring3_enter as u64;
    // r15, r14, r13, r12, rbp, rbx, return address, rdi, then the iretq frame.
    let words = [
        0,
        0,
        0,
        0,
        0,
        0,
        enter,
        rdi,
        entry,
        USER_CS,
        USER_RFLAGS,
        rsp,
        USER_SS,
    ];
    let sp = top - 8 * words.len() as u64;
    // SAFETY: `top` is the top of a freshly mapped, unused kernel stack of 32 KiB.
    unsafe { core::ptr::copy_nonoverlapping(words.as_ptr(), sp as *mut u64, words.len()) };
    sp
}

/// Makes `top` the stack an interrupt or `syscall` from ring 3 lands on.
pub fn set_kstack(top: u64) {
    // SAFETY: interrupts are off; the TSS and the per-CPU area are read by the CPU and the
    // entry stubs only when ring 3 enters the kernel, which cannot happen during this write.
    unsafe {
        (&raw mut TSS.rsp0).write_unaligned(top);
        (&raw mut PERCPU.kstack).write(top);
    }
}

/// Loads this profile's GDT, TSS and IDT and programs `syscall`. Runs once with interrupts off,
/// after which `cpu::fs` and `cpu::gs` name nothing.
pub fn init() {
    let tss = &raw const TSS as u64;
    let limit = size_of::<Tss>() as u64 - 1;
    let stubs = &raw const ring3_stubs as u64;
    // SAFETY: runs once on the boot core with interrupts off, so nothing else reads or writes
    // these statics; they are static, so they outlive their loading. The selectors name the
    // descriptors written here, and the MSRs are architectural on every CPU `proc` admitted.
    unsafe {
        // shortcut: no guard page below DF_STACK; every user of it but the ring-3 #DB path
        // halts, and that path runs `proc::end`, whose depth on these 16 KiB is unmeasured. Add
        // a guard page or measure it before `proc::end` grows.
        (&raw mut TSS.ist1).write_unaligned(&raw const DF_STACK as u64 + 0x4000);
        let gdt = &raw mut GDT;
        (*gdt)[5] = limit | (tss & 0xFF_FFFF) << 16 | 0x89 << 40 | (tss >> 24 & 0xFF) << 56;
        (*gdt)[6] = tss >> 32;
        lgdt(&super::table_pointer(gdt));
        CS::set_reg(SegmentSelector(0x08));
        SS::set_reg(SegmentSelector(0x10));
        DS::set_reg(SegmentSelector(0x10));
        ES::set_reg(SegmentSelector(0x10));
        FS::set_reg(SegmentSelector(0));
        GS::set_reg(SegmentSelector(0));
        load_tss(SegmentSelector(0x28));
        let idt = &raw mut IDT;
        let spurious = &raw const ring3_spurious as u64;
        for (v, e) in (*idt).iter_mut().enumerate() {
            let h = match v {
                SPURIOUS => spurious,
                _ => stubs + 16 * v as u64,
            };
            // #DB, NMI, #DF and #MC can arrive with no usable stack (a #DB at the `syscall`
            // entry is still on the user's `rsp`); every one but that #DB halts, so they share.
            // The timer takes the process's own kernel stack from `RSP0`, never this one.
            let ist = matches!(v, 1 | 2 | 8 | 18) as u64;
            *e = [
                h & 0xFFFF | 0x08 << 16 | ist << 32 | 0x8E << 40 | (h >> 16 & 0xFFFF) << 48,
                h >> 32,
            ];
        }
        lidt(&super::table_pointer(idt));
        // STAR: syscall base 0x08; sysret base 0x13, so CS 0x23 and SS 0x1B. The RPL 3 in the
        // base matters on AMD, whose `sysret` does not force it on SS: an SS of 0x18 made the
        // next `iretq` to ring 3, after a timer tick, fault.
        Msr::new(0xC000_0081).write(0x0013_0008 << 32);
        Msr::new(0xC000_0082).write(&raw const ring3_syscall as u64); // LSTAR
        Msr::new(0xC000_0084).write(SFMASK);
        Msr::new(0xC000_0101).write(&raw const PERCPU as u64); // GS base, the kernel's
        Msr::new(0xC000_0102).write(0); // kernel GS base: the user's, swapped in at entry
    }
}
