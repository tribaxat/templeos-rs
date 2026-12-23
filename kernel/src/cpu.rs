//! GDT, TSS, IDT, the interrupt stubs and the FS and GS bases. Only this module loads
//! descriptor tables.
//! Originals: `Kernel/KStart16.HC:39-49` (GDT), `Kernel/KInts.HC:97-213` (IDT and fault stubs),
//! `Kernel/KUtils.HC:432-456` (segment bases).
pub mod ring3;

use crate::{apic, console, log, serial, task};
use core::arch::{asm, global_asm, naked_asm};
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use klib::hc::{CCPU, CDevGlbls, CTSS, CTask, I_DBG, MP_PROCESSORS_NUM};
use x86_64::VirtAddr;
use x86_64::instructions::segmentation::{CS, DS, ES, FS, GS, SS, Segment};
use x86_64::instructions::tables::{lgdt, lidt, load_tss};
use x86_64::instructions::{hlt, interrupts};
use x86_64::registers::control::Cr2;
use x86_64::registers::model_specific::{FsBase, GsBase};
use x86_64::structures::DescriptorTablePointer;
use x86_64::structures::gdt::SegmentSelector;

// Selectors are member offsets of `CGDT` (`Kernel/KernelA.HH:348`). HolyC code names them
// (`Kernel/KInts.HC:120`, `Demo/Lectures/Ring3.HC:17-51`), so the layout is the original's.
const CS64: u16 = 0x40;
const DS64: u16 = 0x60;
const TR: u16 = 0x80;

const CPU_LIMIT: usize = MP_PROCESSORS_NUM as usize;
type Gdt = [[u64; 2]; 8 + 2 * CPU_LIMIT];
const fn initial_gdt() -> Gdt {
    let mut gdt = [[0; 2]; 8 + 2 * CPU_LIMIT];
    gdt[3][0] = 0x00CF_9A00_0000_FFFF;
    gdt[4][0] = 0x0020_9A00_0000_0000;
    gdt[5][0] = 0x0020_FA00_0000_0000;
    gdt[6][0] = 0x00CF_9200_0000_FFFF;
    gdt[7][0] = 0x00CF_F200_0000_FFFF;
    gdt
}
/// Original `CGDT` layout: fixed segments, then each core's TR and ring-3 TR.
static mut GDT: Gdt = initial_gdt();
// SAFETY: zero bytes are a valid generated CTSS, initialized before LTR.
static mut TSS: CTSS = unsafe { core::mem::zeroed() };
const DF_STACK_SIZE: usize = 0x4000;
#[repr(C, align(4096))]
struct FaultStack([u8; DF_STACK_SIZE]);
static mut DF_STACK: FaultStack = FaultStack([0; DF_STACK_SIZE]);
static mut IDT: [[u64; 2]; 256] = [[0; 2]; 256];
/// `dev`: HolyC code reads `dev.idt` and adds APIC register addresses to `dev.uncached_alias`,
/// which stays 0 because the low 4 GB are identity-mapped.
// SAFETY: all-zero bytes are a valid `CDevGlbls`: integers and null pointers.
pub static mut DEV: CDevGlbls = unsafe { core::mem::zeroed() };
/// What vectors 0x20 to 0xFF call before the end-of-interrupt. Set by `set_handler`.
static mut HANDLERS: [Option<fn()>; 256] = [None; 256];

/// What `fault_common` leaves on the stack.
#[repr(C)]
struct Regs {
    rax: u64,
    rbx: u64,
    rcx: u64,
    rdx: u64,
    rsi: u64,
    rdi: u64,
    rbp: u64,
    r8: u64,
    r9: u64,
    r10: u64,
    r11: u64,
    r12: u64,
    r13: u64,
    r14: u64,
    r15: u64,
    vector: u64,
    err: u64,
    rip: u64,
    cs: u64,
    rflags: u64,
    rsp: u64,
    ss: u64,
}

// One 16-byte stub per vector: push a zero where the CPU pushes no error code (mask
// 0x60227D00 has a bit for each exception that does), push the vector, join the common path.
// The original builds 7-byte stubs at run time (`IntFaultHndlrsNew`, `KInts.HC:166`).
global_asm!(
    r#"
.altmacro
.macro fault_stub n
    .balign 16
    .if \n >= 32 || ((0x60227D00 >> \n) & 1) == 0
    push 0
    .endif
    push \n
    jmp {common}
.endm
    .balign 16
.global fault_stubs
fault_stubs:
.set vector, 0
.rept 256
    fault_stub %vector
    .set vector, vector + 1
.endr
"#,
    common = sym fault_common,
);

unsafe extern "C" {
    static fault_stubs: u8;
}

#[unsafe(naked)]
extern "C" fn fault_common() {
    naked_asm!(
        r#"
    push r15; push r14; push r13; push r12; push r11; push r10; push r9; push r8
    push rbp; push rdi; push rsi; push rdx; push rcx; push rbx; push rax
    mov rdi, rsp
    mov rbp, rsp
    sub rsp, 512        // FXSAVE area: the handler is Rust code and may use SSE registers
    and rsp, -16
    fxsave64 [rsp]
    cld
    call {fault}
    fxrstor64 [rsp]
    mov rsp, rbp
    pop rax; pop rbx; pop rcx; pop rdx; pop rsi; pop rdi; pop rbp
    pop r8; pop r9; pop r10; pop r11; pop r12; pop r13; pop r14; pop r15
    add rsp, 16         // vector and error code
    iretq
"#,
        fault = sym interrupt,
    )
}

/// Every vector arrives here. `INT I_DBG` and an exception in HolyC code enter the
/// debugger in the running task (`debug`). A divide fault throws as `IntDivZero` does
/// (`KInts.HC:150`). Any other exception prints the register dump and halts, except the
/// breakpoint, which returns. The other vectors call their handler, if any, and
/// acknowledge the interrupt, which is all `IntNop` does (`KInts.HC:143`).
extern "sysv64" fn interrupt(r: &mut Regs) {
    static DUMPING: AtomicBool = AtomicBool::new(false);
    // SAFETY: once tasks exist, GS is this core's CCPU on every core that takes this IDT.
    if task::started() && unsafe { (*gs()).num } != 0 {
        // An AP halts on NMI (`MPHalt`, `I_NMI` is `_SYS_HLT`, KInts.HC:209) and reports
        // any exception to core 0 (`IntDivZero`, KInts.HC:150; `Dbg`, KDbg.HC:569).
        if r.vector == 2 {
            crate::mp::park();
        }
        if r.vector < 0x20 || r.vector == I_DBG as u64 {
            crate::mp::crash(r.vector, r.rip);
        }
    }
    let (lo, hi) = crate::mem::image();
    let in_holyc = !(lo..hi).contains(&r.rip);
    // A breakpoint or a single step stops where it was asked to, Rust code included.
    let stop = matches!(r.vector, 1 | 3) || r.vector == I_DBG as u64;
    if task::started()
        && !DUMPING.load(Ordering::Relaxed)
        && (stop || r.vector < 0x20 && r.vector != 8 && r.vector != 0 && in_holyc)
    {
        return debug(r);
    }
    // `INT I_DBG` that cannot enter the debugger dumps and halts below.
    if r.vector >= 0x20 && r.vector != I_DBG as u64 {
        IRQ_RIP.store(r.rip, Ordering::Relaxed);
        call_handler(r.vector);
        // A spurious interrupt of the local APIC has no in-service bit to clear.
        if r.vector != apic::SPURIOUS_VECTOR {
            apic::eoi();
        }
        return;
    }
    if r.vector == 0 && task::started() {
        // The name's `String` dies inside the statement, before the throw.
        crate::log!("divide fault at {:#x} in {}", r.rip, task::name(fs()));
        task::throw(u64::from_le_bytes(*b"DivZero\0"));
    }
    // The screen gets the dump too, unless the fault is inside an earlier dump.
    let nested = DUMPING.swap(true, Ordering::Relaxed);
    // The screen and the log under their lock; COM1 alone when the fault is inside an
    // earlier dump or another core keeps the lock too long (the only unlocked writer).
    if nested || serial::try_locked(|| report(r, &mut console::Console, nested)).is_none() {
        report(r, &mut serial::Serial, true);
    }
    if r.vector != 3 {
        halt();
    }
    DUMPING.store(false, Ordering::Relaxed);
}

/// The register dump of a fault, and the faulting instruction unless `nested`.
fn report(r: &Regs, out: &mut dyn Write, nested: bool) {
    let _ = writeln!(
        out,
        "fault {:#04x} err={:#x} rip={:#018x} rsp={:#018x} cr2={:#018x} rflags={:#x} cs={:#x} ss={:#x}",
        r.vector,
        r.err,
        r.rip,
        r.rsp,
        Cr2::read_raw(),
        r.rflags,
        r.cs,
        r.ss
    );
    let _ = writeln!(
        out,
        " rax={:016x} rbx={:016x} rcx={:016x} rdx={:016x}\n rsi={:016x} rdi={:016x} rbp={:016x}  r8={:016x}",
        r.rax, r.rbx, r.rcx, r.rdx, r.rsi, r.rdi, r.rbp, r.r8
    );
    let _ = writeln!(
        out,
        "  r9={:016x} r10={:016x} r11={:016x} r12={:016x}\n r13={:016x} r14={:016x} r15={:016x}",
        r.r9, r.r10, r.r11, r.r12, r.r13, r.r14, r.r15
    );
    // Decoding allocates; after the registers are out, a fault or hang in it costs nothing.
    // A fault inside an earlier dump does not decode again, which could fault again.
    if let Some(ins) = (!nested).then(|| crate::api::fault_ins(r.rip)).flatten() {
        let ins = ins
            .iter()
            .map(|&c| if c == b'\t' { ' ' } else { c as char });
        let _ = writeln!(out, " {}", ins.collect::<alloc::string::String>());
    }
}

/// `INT_FAULT` (`KInts.HC:61`): the registers go into the running task's `CTask`, where
/// `Fault2` runs the debugger on the task's own stack and the debugger shows and changes
/// them; the interrupt returns to what they hold then. The FPU state is kept by
/// `fault_common`. A double fault, a fault in Rust code and a fault while dumping keep
/// the dump of `interrupt`: the kernel's own state is not to be trusted there.
fn debug(r: &mut Regs) {
    let t = fs();
    // SAFETY: `Fs` is the running task; its register members are plain data that the
    // scheduler reads only when the task is switched out, which single-user mode stops.
    unsafe {
        (*t).rax = r.rax as i64;
        (*t).rbx = r.rbx as i64;
        (*t).rcx = r.rcx as i64;
        (*t).rdx = r.rdx as i64;
        (*t).rsi = r.rsi as i64;
        (*t).rdi = r.rdi as i64;
        (*t).rbp = r.rbp as i64;
        (*t).r8 = r.r8 as i64;
        (*t).r9 = r.r9 as i64;
        (*t).r10 = r.r10 as i64;
        (*t).r11 = r.r11 as i64;
        (*t).r12 = r.r12 as i64;
        (*t).r13 = r.r13 as i64;
        (*t).r14 = r.r14 as i64;
        (*t).r15 = r.r15 as i64;
        (*t).rip = r.rip as i64;
        (*t).rflags = r.rflags as i64;
        (*t).rsp = r.rsp as i64;
        (*t).fault_num = r.vector as i64;
        (*t).fault_err_code = r.err as i64;
    }
    crate::api::fault2(r.vector as i64, r.err as i64);
    // SAFETY: as above.
    unsafe {
        r.rax = (*t).rax as u64;
        r.rbx = (*t).rbx as u64;
        r.rcx = (*t).rcx as u64;
        r.rdx = (*t).rdx as u64;
        r.rsi = (*t).rsi as u64;
        r.rdi = (*t).rdi as u64;
        r.rbp = (*t).rbp as u64;
        r.r8 = (*t).r8 as u64;
        r.r9 = (*t).r9 as u64;
        r.r10 = (*t).r10 as u64;
        r.r11 = (*t).r11 as u64;
        r.r12 = (*t).r12 as u64;
        r.r13 = (*t).r13 as u64;
        r.r14 = (*t).r14 as u64;
        r.r15 = (*t).r15 as u64;
        r.rip = (*t).rip as u64;
        r.rflags = (*t).rflags as u64;
        r.rsp = (*t).rsp as u64;
    }
}

/// Where the interrupt being handled stopped the running task: what `<CTRL-ALT-d>` puts
/// a breakpoint on (`keydev.ctrl_alt_ret_addr`, KeyDev.HC:144).
static IRQ_RIP: AtomicU64 = AtomicU64::new(0);

pub fn irq_rip() -> u64 {
    IRQ_RIP.load(Ordering::Relaxed)
}

/// For the timer's USB key drain, whose interrupt bypasses `interrupt` above.
pub fn set_irq_rip(rip: u64) {
    IRQ_RIP.store(rip, Ordering::Relaxed);
}

/// `INT I_DBG`, which `Panic` and `Dbg` raise to enter the debugger (KDbg.HC:640).
pub fn int_dbg() {
    // SAFETY: the vector's stub saves and restores every register.
    unsafe { asm!("int {n}", n = const I_DBG) };
}

/// Makes `handler` run, with interrupts off, each time `vector` arrives.
pub fn set_handler(vector: u8, handler: fn()) {
    interrupts::without_interrupts(|| {
        // SAFETY: interrupts are off, so `interrupt` is not reading the table.
        unsafe {
            (&raw mut HANDLERS)
                .cast::<Option<fn()>>()
                .add(vector as usize)
                .write(Some(handler))
        }
    })
}

/// Runs what `set_handler` set for `vector`, from its interrupt.
pub fn call_handler(vector: u64) {
    let Ok(vector) = u8::try_from(vector) else {
        return;
    };
    let slot = (&raw const HANDLERS).cast::<Option<fn()>>();
    // SAFETY: the table has 256 entries and is written only by `set_handler`, with interrupts off.
    if let Some(handler) = unsafe { slot.add(vector as usize).read() } {
        handler();
    }
}

/// Points `vector` at `handler` on the 64-bit code segment through an interrupt gate
/// (type 0x8E, `IDTET_IRQ`).
pub fn set_gate(vector: u8, handler: u64, ist: u64) {
    write_gate(vector, handler, ist, 0x8E);
}

/// `IntEntrySet` (`KInts.HC:109`): points `vector` at `handler` with gate type `ty`
/// (`IDTET_IRQ` or `IDTET_TRAP`) and privilege `dpl`, and returns the old handler. The
/// stack index of the old entry stays, so the double fault keeps its own stack.
pub fn int_entry_set(vector: u8, handler: u64, ty: u8, dpl: u8) -> u64 {
    // SAFETY: the entry is inside the static table.
    let [lo, hi] = unsafe {
        (&raw const IDT)
            .cast::<[u64; 2]>()
            .add(vector as usize)
            .read()
    };
    write_gate(
        vector,
        handler,
        lo >> 32 & 7,
        0x80 | (ty & 0x1F) | (dpl & 3) << 5,
    );
    lo & 0xFFFF | (lo >> 48 & 0xFFFF) << 16 | hi << 32
}

fn write_gate(vector: u8, handler: u64, ist: u64, attr: u8) {
    let entry = [
        handler & 0xFFFF
            | (CS64 as u64) << 16
            | ist << 32
            | (attr as u64) << 40
            | (handler >> 16 & 0xFFFF) << 48,
        handler >> 32,
    ];
    interrupts::without_interrupts(|| {
        // SAFETY: the entry is inside the static table; with interrupts off the CPU does not
        // read a half-written entry.
        unsafe {
            (&raw mut IDT)
                .cast::<[u64; 2]>()
                .add(vector as usize)
                .write(entry)
        }
    })
}

/// `Fs`: the current task, read from the self pointer at the start of its `CTask`.
pub fn fs() -> *mut CTask {
    let task;
    // SAFETY: the FS base points at a `CTask` from `set_fs_base` on; `mem::init` sets Adam's.
    unsafe { asm!("mov {}, fs:[0]", out(reg) task, options(nostack, readonly, preserves_flags)) };
    task
}

/// `Gs`: this core's `CCPU`, read from its self pointer.
pub fn gs() -> *mut CCPU {
    let cpu;
    // SAFETY: the GS base points at a `CCPU` from `set_gs_base` on; `task::init` sets it.
    unsafe { asm!("mov {}, gs:[0]", out(reg) cpu, options(nostack, readonly, preserves_flags)) };
    cpu
}

pub fn set_fs_base(task: *mut CTask) {
    FsBase::write(VirtAddr::from_ptr(task));
}

pub fn set_gs_base(cpu: *mut CCPU) {
    GsBase::write(VirtAddr::from_ptr(cpu));
}

/// 64 bits from RDRAND, or `None` when CPUID.1:ECX bit 30 is clear or ten tries fail
/// (Intel's DRNG guide, 5.2.1).
pub fn rdrand64() -> Option<u64> {
    if core::arch::x86_64::__cpuid(1).ecx & (1 << 30) == 0 {
        return None;
    }
    for _ in 0..10 {
        let (v, ok): (u64, u8);
        // SAFETY: CPUID says RDRAND exists; it writes only the two named registers.
        unsafe {
            asm!("rdrand {v}", "setc {ok}", v = out(reg) v, ok = out(reg_byte) ok, options(nomem, nostack))
        };
        if ok == 1 {
            return Some(v);
        }
    }
    None
}

/// What `halt` calls to show the newest log lines on the screen (`display::arm`).
static mut HALT_SCREEN: Option<fn()> = None;

/// Sets what `halt` calls, before any interrupt is enabled and while one core runs.
pub fn on_halt(show: fn()) {
    // SAFETY: as the function's contract says, nothing reads it at the same time.
    unsafe { (&raw mut HALT_SCREEN).write(Some(show)) }
}

/// Shows why the machine stopped, when a screen is armed.
pub fn show_halt() {
    // SAFETY: written before interrupts and other cores start (`on_halt`).
    if let Some(show) = unsafe { (&raw const HALT_SCREEN).read() } {
        show();
    }
}

/// Stops this core for good. Under QEMU it also ends the run.
pub fn halt() -> ! {
    interrupts::disable();
    log!("halted");
    show_halt();
    serial::qemu_exit();
    loop {
        hlt();
    }
}

/// Resets the machine by a triple fault: with an empty IDT, a breakpoint cannot be
/// delivered, nor can the double fault that follows. The last way `acpi::reset` tries.
pub fn triple_fault() -> ! {
    interrupts::disable();
    let empty = DescriptorTablePointer {
        limit: 0,
        base: VirtAddr::zero(),
    };
    // SAFETY: interrupts are off, and the next instruction faults on purpose; nothing runs
    // after it.
    unsafe {
        lidt(&empty);
        asm!("int3");
    }
    halt()
}

fn table_pointer<T>(table: *const T) -> DescriptorTablePointer {
    DescriptorTablePointer {
        limit: (size_of::<T>() - 1) as u16,
        base: VirtAddr::from_ptr(table),
    }
}

/// Replaces the firmware's GDT and IDT with ours. Interrupts stay disabled.
pub fn init() {
    interrupts::disable();
    // SAFETY: CPUID exists on every x86-64 CPU; leaf 1 gives the CLFLUSH line size in
    // 8-byte units (KMain.HC:7). Runs before other tasks exist.
    unsafe {
        crate::api::sys_cache_line_width =
            i64::from(core::arch::x86_64::__cpuid(1).ebx >> 8 & 0xFF) * 8;
    }
    // SAFETY: runs once on the boot core with interrupts off, so nothing else reads or writes
    // these statics. The tables are static, so they stay valid after they are loaded.
    // The selectors loaded below name the code, data and TSS descriptors written here.
    unsafe {
        let tss = &raw mut TSS;
        // Double faults get their own stack, so a stack overflow is reported instead of resetting.
        (*tss).ist1 = &raw const DF_STACK as i64 + DF_STACK_SIZE as i64;
        (*tss).io_map_offset = core::mem::offset_of!(CTSS, io_map) as u16;
        (&raw mut (*tss).io_map)
            .cast::<u8>()
            .write_bytes(0xFF, 8192);
        (*tss).tr = TR;
        (*tss).tr_ring3 = TR + CPU_LIMIT as u16 * 16;
        let gdt = &raw mut GDT;
        (*gdt)[TR as usize / 16] = crate::ap_startup::tss_descriptor(tss as u64, false);
        (*gdt)[(*tss).tr_ring3 as usize / 16] = crate::ap_startup::tss_descriptor(tss as u64, true);
        lgdt(&table_pointer(gdt));
        CS::set_reg(SegmentSelector(CS64));
        SS::set_reg(SegmentSelector(DS64));
        DS::set_reg(SegmentSelector(DS64));
        ES::set_reg(SegmentSelector(DS64));
        FS::set_reg(SegmentSelector(DS64));
        GS::set_reg(SegmentSelector(DS64));
        load_tss(SegmentSelector(TR));

        for vector in 0..=255u8 {
            // Double faults get the stack of their own.
            set_gate(
                vector,
                &raw const fault_stubs as u64 + 16 * vector as u64,
                (vector == 8) as u64,
            );
        }
        let idt = &raw mut IDT;
        (&raw mut DEV.idt).write_unaligned(idt.cast()); // the generated class is packed
        lidt(&table_pointer(idt));
    }
}

/// Attach the generated TSS to core zero's HolyC-visible generated CCPU.
pub fn attach_bsp(c: *mut CCPU) {
    let heap = crate::mem::adam_heaps().1;
    let tss = crate::mem::calloc(size_of::<CTSS>() as i64, heap).cast::<CTSS>();
    // SAFETY: task::init calls once with interrupts off, a live Adam FS/GS and
    // fresh allocations. Replace the early static TSS before publishing it to
    // HolyC: MemRep's TSSSize calls MSize2 on the TSS and each privilege stack.
    unsafe {
        tss.write((&raw const TSS).read_unaligned());
        (*tss).st0 = crate::mem::malloc_aligned(DF_STACK_SIZE as i64, 4096, heap).cast();
        (*tss).st1 = crate::mem::malloc_aligned(DF_STACK_SIZE as i64, 4096, heap).cast();
        (*tss).st2 = crate::mem::malloc_aligned(DF_STACK_SIZE as i64, 4096, heap).cast();
        (*tss).rsp0 = (*tss).st0 as i64 + DF_STACK_SIZE as i64;
        (*tss).rsp1 = (*tss).st1 as i64 + DF_STACK_SIZE as i64;
        (*tss).rsp2 = (*tss).st2 as i64 + DF_STACK_SIZE as i64;
        let gdt = (&raw mut GDT).cast::<[u64; 2]>();
        gdt.add(TR as usize / 16)
            .write(crate::ap_startup::tss_descriptor(tss as u64, false));
        gdt.add((*tss).tr_ring3 as usize / 16)
            .write(crate::ap_startup::tss_descriptor(tss as u64, true));
        load_tss(SegmentSelector(TR));
        (*c).tss = tss;
        (&raw mut DEV.mp_apic_ids)
            .cast::<u8>()
            .write(apic::id() as u8);
    }
}

const AP_STACK_SIZE: usize = 0x1_0000;

/// Prepare an AP without executing anything on it. All allocations are permanent
/// once published, including on timeout. `MultiProc.HC:76-130`, with I37 stacks.
pub fn prepare_ap(c: *mut CCPU, num: usize) -> Result<(u64, u64), &'static str> {
    if num == 0 || num >= CPU_LIMIT {
        return Err("AP CPU index exceeds the GDT");
    }
    let stacks = crate::mem::try_calloc(AP_STACK_SIZE + 4 * DF_STACK_SIZE, 4096);
    if stacks.is_null() {
        return Err("no memory for AP stacks");
    }
    let tss = crate::mem::try_calloc(size_of::<CTSS>(), 8).cast::<CTSS>();
    if tss.is_null() {
        crate::mem::free(stacks);
        return Err("no memory for AP TSS");
    }
    let idt = crate::mem::try_calloc(4096, 4096).cast::<[u64; 2]>();
    if idt.is_null() {
        crate::mem::free(tss.cast());
        crate::mem::free(stacks);
        return Err("no memory for AP IDT");
    }
    // SAFETY: fresh disjoint allocations, an unused CCPU array entry and unused
    // GDT descriptors; the BSP publishes them before it sends any INIT/SIPI.
    unsafe {
        let tr = TR + num as u16 * 16;
        let ring3 = tr + CPU_LIMIT as u16 * 16;
        (*tss).st0 = stacks.add(AP_STACK_SIZE).cast();
        (*tss).st1 = stacks.add(AP_STACK_SIZE + DF_STACK_SIZE).cast();
        (*tss).st2 = stacks.add(AP_STACK_SIZE + 2 * DF_STACK_SIZE).cast();
        (*tss).rsp0 = (*tss).st0 as i64 + DF_STACK_SIZE as i64;
        (*tss).rsp1 = (*tss).st1 as i64 + DF_STACK_SIZE as i64;
        (*tss).rsp2 = (*tss).st2 as i64 + DF_STACK_SIZE as i64;
        (*tss).ist1 = stacks as i64 + (AP_STACK_SIZE + 4 * DF_STACK_SIZE) as i64;
        (*tss).io_map_offset = core::mem::offset_of!(CTSS, io_map) as u16;
        (&raw mut (*tss).io_map)
            .cast::<u8>()
            .write_bytes(0xFF, 8192);
        (*tss).tr = tr;
        (*tss).tr_ring3 = ring3;
        let gdt = (&raw mut GDT).cast::<[u64; 2]>();
        gdt.add(tr as usize / 16)
            .write(crate::ap_startup::tss_descriptor(tss as u64, false));
        gdt.add(ring3 as usize / 16)
            .write(crate::ap_startup::tss_descriptor(tss as u64, true));
        (*c).addr = c;
        (*c).num = num as i64;
        (*c).idle_factor = 0.01;
        klib::que::que_init(&raw mut (*c).next_dying);
        (*c).tss = tss;
        // AP exceptions halt only that AP; they must not enter BSP task/debug code
        // or the QEMU exit device. No task/FS exists on parked processors.
        let handler = ap_park as *const () as u64;
        for vector in 0..256 {
            idt.add(vector).write([
                handler & 0xFFFF
                    | (CS64 as u64) << 16
                    | ((vector == 8) as u64) << 32
                    | 0x8E << 40
                    | (handler >> 16 & 0xFFFF) << 48,
                handler >> 32,
            ]);
        }
    }
    Ok((stacks as u64 + AP_STACK_SIZE as u64, idt as u64))
}

/// Load only this AP's descriptors and bases. No task is created or scheduled.
pub fn init_secondary(c: *mut CCPU, idt: u64) {
    // SAFETY: `prepare_ap` allocated all tables and stacks before this AP claimed
    // its immutable mailbox; the shared code/data descriptors are already loaded
    // by the BSP, and this AP alone loads its private TSS descriptor.
    unsafe {
        lgdt(&table_pointer(&raw const GDT));
        CS::set_reg(SegmentSelector(CS64));
        SS::set_reg(SegmentSelector(DS64));
        DS::set_reg(SegmentSelector(DS64));
        ES::set_reg(SegmentSelector(DS64));
        FS::set_reg(SegmentSelector(DS64));
        GS::set_reg(SegmentSelector(DS64));
        FsBase::write(VirtAddr::zero());
        set_gs_base(c);
        load_tss(SegmentSelector((*(*c).tss).tr));
        lidt(&DescriptorTablePointer {
            limit: 4095,
            base: VirtAddr::new(idt),
        });
    }
}

/// An AP leaves its private halt-only IDT for the shared one (`IntInit1`, KInts.HC:180).
pub fn load_shared_idt() {
    // SAFETY: the shared IDT is complete before any AP gets a Seth task, and lives forever.
    unsafe { lidt(&table_pointer(&raw const IDT)) }
}

/// Park this AP permanently, without serial I/O or the machine-wide halt path.
#[unsafe(naked)]
pub extern "sysv64" fn ap_park() -> ! {
    // SAFETY: ring-0 AP entry/IDT paths only; never returns, uses no stack or
    // task state, and cannot touch the BSP's serial/QEMU exit path.
    naked_asm!("cli", "2:", "hlt", "jmp 2b")
}

/// Logs selectors and descriptors as `ref key=value` lines, the format of `tools/scripts/probes/CpuState.HC`.
pub fn log_state() {
    let tr: u16;
    // SAFETY: STR only copies the task register into a general register.
    unsafe { asm!("str {0:x}", out(reg) tr, options(nomem, nostack, preserves_flags)) };
    log!("ref sel.cs={:X}", CS::get_reg().0);
    log!("ref sel.ss={:X}", SS::get_reg().0);
    log!("ref sel.ds={:X}", DS::get_reg().0);
    log!("ref sel.es={:X}", ES::get_reg().0);
    log!("ref sel.tr={:X}", tr);
    // SAFETY: the tables are written only by `init`, which has finished; the CPU itself only sets accessed bits.
    let (gdt, idt) = unsafe {
        (
            (&raw const GDT).read_volatile(),
            (&raw const IDT).read_volatile(),
        )
    };
    let names = ["cs32", "cs64", "cs64_ring3", "ds", "ds_ring3"];
    for (name, entry) in names.iter().zip(&gdt[3..8]) {
        log!("ref gdt.{name}={:X}", entry[0]);
    }
    log!("ref gdt.tr.type={:X}", gdt[8][0] >> 40 & 0xFF);
    for vector in [3, 13, 14, 0x40] {
        // Selector and flags of the entry.
        log!(
            "ref idt.{vector:X}={:X}",
            idt[vector][0] >> 16 & 0xFFFF_FFFF
        );
    }
}
