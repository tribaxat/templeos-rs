//! The cores: targeted AP startup (`mp::start`), then each AP's Seth and idle task
//! (`mp::seths`), the interrupts between cores and the crash of an AP.
//! Originals: `Kernel/MultiProc.HC`, `Kernel/KInts.HC:150-164`, `Kernel/KDbg.HC:569-576`.
use crate::{ap_startup::Slot, apic, boot::BootInfo, cpu, log, paging, task, timer};
use core::sync::atomic::{AtomicPtr, AtomicU8, AtomicUsize, Ordering};
use klib::hc::*;
use uefi::boot::MemoryType;
use uefi::mem::memory_map::MemoryMap;

const MAX_APS: usize = MP_PROCESSORS_NUM as usize - 1;
static mut SLOTS: [Slot; MAX_APS] = [const { Slot::new(u32::MAX, 0, 0, 0) }; MAX_APS];
/// The cores that checked in, core 0 included.
static RUNNING: AtomicUsize = AtomicUsize::new(1);

extern "sysv64" fn ap_entry(slot: &Slot) -> ! {
    if !slot.claimed() {
        cpu::ap_park();
    }
    let c = slot.cpu as *mut CCPU;
    cpu::init_secondary(c, slot.idt);
    // Release makes initialized per-core state visible before the BSP counts it.
    // If timeout won, this AP stays excluded and still parks on its own stack.
    if cpu::gs() == c && apic::init_secondary(slot.apic_id).is_ok() && slot.check_in() {
        ap_run(c);
    }
    cpu::ap_park()
}

/// `seth_task` of a CCPU, which the BSP publishes once.
fn seth_cell(c: *mut CCPU) -> &'static AtomicPtr<CTask> {
    // SAFETY: the member is 8-byte aligned in the permanent, 8-aligned CCPU array.
    unsafe { &*(&raw mut (*c).seth_task).cast::<AtomicPtr<CTask>>() }
}

/// Each AP's hand-over: `seths` sets GO once the Seth task is published; the AP takes it
/// with RUN, or finds FENCED when `seths` gave up on it first and parks.
const GO: u8 = 1;
const RUN: u8 = 2;
const FENCED: u8 = 3;
/// What an AP stores before it halts for good: the acknowledgement `seths` waits for.
const PARKED: u8 = 4;
/// Test hooks of the hand-over, chosen at build time like the faults of `main`:
/// `ap_slow` holds the AP before it takes its task until it is fenced, `ap_stuck` holds it
/// after it took it, `ap_noack` does that and also withholds the acknowledgement.
const FAULT: Option<&str> = option_env!("KERNEL_FAULT");
static STATE: [AtomicU8; MP_PROCESSORS_NUM as usize] =
    [const { AtomicU8::new(0) }; MP_PROCESSORS_NUM as usize];

/// `MultiProc.HC:62-68` and `MPAPICInit` (`:171-190`): an AP waits for its Seth task,
/// takes the shared IDT and the interrupts of other cores, and runs it.
fn ap_run(c: *mut CCPU) -> ! {
    // SAFETY: the BSP wrote `num` before it started this AP.
    let state = &STATE[unsafe { (*c).num } as usize];
    while FAULT == Some("ap_slow") && state.load(Ordering::Acquire) != FENCED {
        core::hint::spin_loop();
    }
    loop {
        match state.compare_exchange(GO, RUN, Ordering::Acquire, Ordering::Relaxed) {
            Ok(_) => break,
            Err(FENCED) => park(),
            Err(_) => core::hint::spin_loop(),
        }
    }
    let seth = seth_cell(c).load(Ordering::Acquire);
    cpu::load_shared_idt();
    apic::accept_interrupts();
    if matches!(FAULT, Some("ap_stuck" | "ap_noack")) {
        loop {
            core::hint::spin_loop(); // until `seths`' NMI
        }
    }
    cpu::set_fs_base(seth);
    task::resume()
}

/// This AP halts for good, and says so to `seths` (an NMI, or a fence, ends here).
pub fn park() -> ! {
    // SAFETY: GS is this AP's CCPU from `cpu::init_secondary` on.
    let num = unsafe { (*cpu::gs()).num } as usize;
    if FAULT.is_some() {
        log!("MP: CPU {num} parks");
    }
    if FAULT != Some("ap_noack") {
        STATE[num.min(STATE.len() - 1)].store(PARKED, Ordering::Release);
    }
    cpu::ap_park()
}

fn reserved_low_page(boot: &BootInfo) -> bool {
    crate::ap_startup::low_page_valid(boot.low_page)
        && boot.map.entries().any(|d| {
            d.ty == MemoryType::LOADER_DATA
                && d.phys_start <= boot.low_page
                && boot.low_page + 4096 <= d.phys_start + d.page_count * 4096
        })
}

/// One BSP invocation after task::init, with interrupts off. No resource handed
/// to an AP is freed/reused, including for an AP that misses its deadline.
pub fn start(boot: &BootInfo, top: u64, madt: &[u8]) {
    let mut running = 1;
    let mut selected = 1;
    let (mut truncated, mut online_capable) = (0, 0);
    let result = (|| -> Result<(), &'static str> {
        let topology = klib::madt::topology(madt, apic::id())?;
        selected = topology.processors().len();
        truncated = topology.truncated;
        online_capable = topology.online_capable;
        if topology.aps().next().is_none() {
            return Ok(());
        }
        if !reserved_low_page(boot) {
            return Err("no reserved low page; single-core fallback");
        }

        let mut prepared = 0;
        for processor in topology.aps() {
            if processor.apic_id >= 255 {
                log!(
                    "MP: APIC {} unsupported in xAPIC mode; excluded",
                    processor.apic_id
                );
                continue;
            }
            // SAFETY: task::init allocated the full generated CCPU array. Every
            // entry is assigned once; the successful prefix stays contiguous.
            let c = unsafe { task::CPU0.add(prepared + 1) };
            let (stack_top, idt) = match cpu::prepare_ap(c, prepared + 1) {
                Ok(resources) => resources,
                Err(why) => {
                    log!("MP: preparation stopped: {why}");
                    break;
                }
            };
            // SAFETY: no AP has started yet; these slots are published once and
            // all immutable fields and their resources then live until reset.
            unsafe {
                (&raw mut SLOTS)
                    .cast::<Slot>()
                    .add(prepared)
                    .write(Slot::new(processor.apic_id, stack_top, c as u64, idt));
            }
            prepared += 1;
        }
        if prepared == 0 {
            return Ok(());
        }
        for index in 0..prepared {
            // SAFETY: all immutable slot fields and resources were initialized;
            // this release precedes any AP claim, and slots are never republished.
            unsafe {
                (&*(&raw const SLOTS).cast::<Slot>().add(index)).publish();
            }
        }
        paging::prepare_ap_page(
            boot.low_page,
            top,
            &raw const SLOTS as u64,
            prepared,
            ap_entry as *const () as u64,
            apic::base(),
        )?;
        paging::seal_mmio_for_aps();
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        for index in 0..prepared {
            // SAFETY: the slots were initialized above and are never overwritten.
            let slot = unsafe { &*(&raw const SLOTS).cast::<Slot>().add(index) };
            let sent = apic::start_ap(slot.apic_id, boot.low_page);
            if sent.is_ok() {
                timer::wait_until(500_000, || slot.parked());
            }
            let joined = slot.finish_or_abandon();
            if joined {
                running += 1;
                RUNNING.store(running, Ordering::Relaxed);
                // SAFETY: this AP released its mailbox after initializing its
                // state, and the BSP alone writes the compatibility ID array.
                unsafe {
                    (&raw mut cpu::DEV.mp_apic_ids)
                        .cast::<u8>()
                        .add(index + 1)
                        .write(slot.apic_id as u8);
                }
                log!(
                    "MP: CPU {} APIC {} checked in and parked",
                    index + 1,
                    slot.apic_id
                );
            }
            if !joined || sent.is_err() {
                let reason = match sent {
                    Ok(()) => "AP check-in deadline or clock observation budget expired",
                    Err(why) => why,
                };
                log!(
                    "MP: APIC {} startup stopped: {reason}; joined={joined}",
                    slot.apic_id,
                );
                // Do not create holes in the logical CPU array, or reuse a
                // timed-out core's resources. Remaining prepared APs stay offline.
                for rest in index + 1..prepared {
                    // SAFETY: same immutable, permanent slot array.
                    unsafe {
                        (&*(&raw const SLOTS).cast::<Slot>().add(rest)).finish_or_abandon();
                    }
                }
                break;
            }
        }
        Ok(())
    })();
    if let Err(why) = result {
        log!("MP: {why}");
    }
    // mp_cnt stays at one until `seths` gives each core its Seth and idle task.
    log!(
        "MP: running={running} parked={} selected={selected} truncated={truncated} online_capable={online_capable} excluded={}",
        running - 1,
        selected.saturating_sub(running)
    );
}

/// The AP half of `Core0StartMP` (`MultiProc.HC:336-351`) and `CPUStructInit`
/// (`:116-130`): each AP that checked in gets its Seth task, which waits for jobs, and its
/// idle task; then `mp_cnt` counts them and `RLf_MP` is set. Adam calls it once, with the
/// heaps, the drives and the shared IDT ready.
pub fn seths() {
    let running = RUNNING.load(Ordering::Relaxed);
    let heap = crate::mem::adam_heaps().1;
    // `Core0Init` (MultiProc.HC:362): where a crashing AP leaves its report.
    let crash = crate::mem::calloc(size_of::<CMPCrash>() as i64, heap);
    // SAFETY: Adam alone writes the debugger's globals here.
    unsafe { (&raw mut crate::api::dbg.mp_crash).write_unaligned(crash.cast()) };
    cpu::set_handler(I_WAKE as u8, || {}); // INT_WAKE (KInts.HC:5): the EOI is all
    cpu::set_handler(I_MP_CRASH as u8, mp_crash);
    let mut ready = 1;
    for (i, state) in STATE.iter().enumerate().take(running).skip(1) {
        // SAFETY: entries 1..running of the CCPU array were prepared by `start` and their
        // APs wait in `ap_run` for `seth_task`; nothing else writes them before that.
        unsafe {
            let c = task::CPU0.add(i);
            let name = alloc::format!("Seth Task CPU{i:02X}");
            let entry = crate::job::seth_task as extern "sysv64" fn(*mut u8) as usize as u64;
            let seth = task::spawn(
                entry,
                core::ptr::null_mut(),
                name.as_bytes(),
                core::ptr::null_mut(),
                MEM_SETH_STK,
                false,
            );
            drop(name);
            (*seth).gs = c;
            let idle = task::spawn(0, core::ptr::null_mut(), b"Idle Task", seth, 0, false);
            klib::que::lbts(&raw mut (*idle).task_flags, TASKf_IDLE);
            (*c).idle_task = idle;
            // MemRep's TSSSize sizes each privilege stack with MSize2: give them blocks
            // of their own. The AP runs in ring 0, so none is in use.
            let tss = (*c).tss;
            for (st, rsp) in [
                (&raw mut (*tss).st0, &raw mut (*tss).rsp0),
                (&raw mut (*tss).st1, &raw mut (*tss).rsp1),
                (&raw mut (*tss).st2, &raw mut (*tss).rsp2),
            ] {
                let stk = crate::mem::malloc_aligned(MEM_INTERRUPT_STK, 4096, heap);
                st.write_unaligned(stk.cast());
                rsp.write_unaligned(stk as i64 + MEM_INTERRUPT_STK);
            }
            seth_cell(c).store(seth, Ordering::Release);
            state.store(GO, Ordering::Release);
            // `Core0StartMP` waits until each Seth task waits for jobs (MultiProc.HC:346-348).
            // One AP at a time: after one that fails, none runs a Seth task `mp_cnt` hides.
            let waiting = || klib::que::bt(&raw const (*seth).task_flags, TASKf_AWAITING_MSG);
            if !timer::wait_until(500_000, waiting) {
                // Fenced before it took its task, the AP parks; one that took it but did not
                // reach its loop is halted by an NMI (`MPHalt`'s, KInts.HC:209).
                let fenced = state
                    .compare_exchange(GO, FENCED, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok();
                if !fenced {
                    let id = (&raw const cpu::DEV.mp_apic_ids).cast::<u8>().add(i).read();
                    apic::ipi(u32::from(id) << 24, 0x4400);
                    // Fail closed: an AP that may still run a task no count covers stops
                    // the machine.
                    if !timer::wait_until(100_000, || state.load(Ordering::Acquire) == PARKED) {
                        log!("MP: CPU {i} took its Seth task and did not park");
                        task::panic("MP: an AP did not park", i as u64);
                    }
                }
                log!(
                    "MP: CPU {i} Seth task did not start (fenced={fenced}, parked); mp_cnt={ready}"
                );
                break;
            }
            ready += 1;
        }
    }
    // SAFETY: HolyC-visible globals, written by Adam before any HolyC code runs.
    unsafe {
        crate::api::mp_cnt_set(ready as i64);
        if ready > 1 {
            klib::que::lbts(&raw mut crate::api::sys_run_level, RLf_MP);
        }
    }
    log!("MP: mp_cnt={ready}");
    log_state(running);
}

/// `MPInt` (`MultiProc.HC:132`): interrupt `vector` on core `cpu`, which the caller
/// checked. Interrupts stay off around the ICR.
pub fn int(vector: u8, cpu: usize) {
    // SAFETY: the BSP filled the APIC IDs of every counted core before `mp_cnt` grew.
    let id = unsafe {
        (&raw const cpu::DEV.mp_apic_ids)
            .cast::<u8>()
            .add(cpu)
            .read()
    };
    x86_64::instructions::interrupts::without_interrupts(|| {
        apic::ipi(u32::from(id) << 24, 0x4000 + u32::from(vector))
    });
}

/// `MPIntAll` (`:149`): every core but this one.
pub fn int_all(vector: u8) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        apic::ipi(0, 0xC4800 + u32::from(vector))
    });
}

/// `MPHalt` (`:164`): one core from now on, and an NMI halts the others.
pub fn halt_others() {
    // SAFETY: a HolyC-visible global.
    crate::api::mp_cnt_set(1);
    x86_64::instructions::interrupts::without_interrupts(|| apic::ipi(0, 0xC4400));
    timer::busy(10_000);
}

/// An exception on an AP (`IntDivZero`, KInts.HC:152-161, and `Dbg`, KDbg.HC:569-576):
/// one core from now on, the report for core 0, and this core halts.
pub fn crash(vector: u64, rip: u64) -> ! {
    // SAFETY: HolyC-visible globals; the report was allocated by `seths`.
    unsafe {
        crate::api::mp_cnt_set(1);
        let m = (&raw const crate::api::dbg.mp_crash).read_unaligned();
        if !m.is_null() {
            (*m).cpu_num = (*cpu::gs()).num;
            (*m).task = cpu::fs();
            (*m).rip = rip as i64;
            (*m).msg = if vector == 0 {
                c"Div Zero"
            } else {
                c"Exception"
            }
            .as_ptr() as *mut u8;
            (*m).msg_num = if vector == 0 { 0 } else { vector as i64 };
        }
    }
    int(I_MP_CRASH as u8, 0);
    cpu::ap_park()
}

/// `IntMPCrash` (`MultiProc.HC:379`) on core 0.
fn mp_crash() {
    apic::eoi();
    // SAFETY: the report an AP filled before it sent the interrupt.
    unsafe {
        crate::api::mp_cnt_set(1);
        let m = (&raw const crate::api::dbg.mp_crash).read_unaligned();
        if m.is_null() {
            task::panic("MP Crash", 0);
        }
        let (num, t, rip, msg, msg_num) =
            ((*m).cpu_num, (*m).task, (*m).rip, (*m).msg, (*m).msg_num);
        crate::api::Raw(true);
        crate::print!(
            "MP Crash CPU{num:02X} Task:{:08X}\nRIP:{:X}\n",
            t as u64,
            rip as u64
        );
        log!(
            "MP Crash CPU{num:02X} Task:{:08X} RIP:{:X}",
            t as u64,
            rip as u64
        );
        let msg = core::str::from_utf8(klib::cstr(msg)).unwrap_or("MP Crash");
        task::panic(msg, msg_num as u64)
    }
}

fn log_state(running: usize) {
    // SAFETY: the BSP reads its initialized HolyC-visible scheduling count.
    let visible = crate::api::mp_cnt_get();
    log!("ref mp.count={visible}");
    log_cpu("mp", 0);
    // Hardware evidence must still match the original CPU count and ID set;
    // it is separate from the intentionally single-core compatibility view.
    log!("ref hwmp.count={running}");
    for i in 0..running {
        log_cpu("hwmp", i);
    }
}

fn log_cpu(prefix: &str, i: usize) {
    // SAFETY: only checked-in entries of the permanent generated array are
    // read. These CCPU fields have no later writers.
    unsafe {
        let c = task::CPU0.add(i);
        log!("ref {prefix}.cpu.{i}.num={}", { (*c).num });
        log!("ref {prefix}.cpu.{i}.self={}", ((*c).addr == c) as u8);
        log!("ref {prefix}.cpu.{i}.tr={:X}", { (*c).tr });
        log!("ref {prefix}.cpu.{i}.tss_tr={:X}", { (*(*c).tss).tr });
        log!(
            "ref {prefix}.cpu.{i}.seth={}",
            (!(*c).seth_task.is_null()) as u8
        );
        log!(
            "ref {prefix}.cpu.{i}.idle={}",
            (!(*c).idle_task.is_null()) as u8
        );
        let id = (&raw const cpu::DEV.mp_apic_ids).cast::<u8>().add(i).read();
        log!("ref {prefix}.apic.{id}=1");
    }
}
