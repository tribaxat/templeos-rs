//! Targeted AP startup only. APs check in after descriptor/base initialization,
//! then park with IF clear. Seth tasks, scheduling and cross-core jobs are #20.
use crate::{ap_startup::Slot, apic, boot::BootInfo, cpu, log, paging, task, timer};
use klib::hc::{CCPU, MP_PROCESSORS_NUM};
use uefi::boot::MemoryType;
use uefi::mem::memory_map::MemoryMap;

const MAX_APS: usize = MP_PROCESSORS_NUM as usize - 1;
static mut SLOTS: [Slot; MAX_APS] = [const { Slot::new(u32::MAX, 0, 0, 0) }; MAX_APS];

extern "sysv64" fn ap_entry(slot: &Slot) -> ! {
    if !slot.claimed() {
        cpu::ap_park();
    }
    let c = slot.cpu as *mut CCPU;
    cpu::init_secondary(c, slot.idt);
    if cpu::gs() == c && apic::init_secondary(slot.apic_id).is_ok() {
        // Release makes initialized per-core state visible before the BSP counts it.
        // If timeout won, this AP stays excluded and still parks on its own stack.
        slot.check_in();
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
    // mp_cnt stays at one: HolyC iterates it expecting live Seth/idle tasks and
    // working remote Spawn/JobQue. Parked hardware becomes usable only in #20.
    log!(
        "MP: running={running} parked={} selected={selected} truncated={truncated} online_capable={online_capable} excluded={}",
        running - 1,
        selected.saturating_sub(running)
    );
    log_state(running);
}

fn log_state(running: usize) {
    // SAFETY: the BSP reads its initialized HolyC-visible scheduling count.
    let visible = unsafe { (&raw const crate::api::mp_cnt).read() };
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
    // read. APs are parked; these CCPU fields have no later writers here.
    unsafe {
        let c = task::CPU0.add(i);
        log!("ref {prefix}.cpu.{i}.num={}", { (*c).num });
        log!("ref {prefix}.cpu.{i}.self={}", ((*c).addr == c) as u8);
        log!("ref {prefix}.cpu.{i}.tr={:X}", { (*c).tr });
        log!("ref {prefix}.cpu.{i}.tss_tr={:X}", { (*(*c).tss).tr });
        if prefix == "mp" {
            log!("ref mp.cpu.0.seth={}", (!(*c).seth_task.is_null()) as u8);
            log!("ref mp.cpu.0.idle={}", (!(*c).idle_task.is_null()) as u8);
        }
        let id = (&raw const cpu::DEV.mp_apic_ids).cast::<u8>().add(i).read();
        log!("ref {prefix}.apic.{id}=1");
    }
}
