//! TempleOS kernel, a UEFI application. Steps 3.1 to 3.5 of docs/Implementation-Plan.md:
//! take what is needed from the firmware, leave boot services, run on our own GDT, IDT and
//! page tables, and report a deliberate fault on the serial port.
#![no_std]
#![no_main]

mod boot;
mod cpu;
mod paging;
mod serial;

use core::arch::asm;
use uefi::boot::MemoryType;
use uefi::mem::memory_map::MemoryMap;
use uefi::prelude::*;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    log!("panic: {info}");
    cpu::halt()
}

/// Inverts a byte and reads it back, then restores it. True when the memory holds what was written.
fn memory_works(addr: u64) -> bool {
    let p = addr as *mut u8;
    // SAFETY: the callers pass addresses inside the identity map that no live object occupies.
    unsafe {
        let old = p.read_volatile();
        p.write_volatile(!old);
        let held = p.read_volatile() == !old;
        p.write_volatile(old);
        held
    }
}

#[entry]
fn main() -> Status {
    let _ =
        uefi::system::with_stdout(|out| out.output_string(cstr16!("TempleOS kernel started\r\n")));
    serial::init();
    log!("serial log ready");

    let mut boot = match boot::collect_and_exit() {
        Ok(boot) => boot,
        Err(e) => {
            log!("boot error: {e}");
            cpu::halt()
        }
    };
    boot.log();
    log!("boot services exited");

    cpu::init();
    log!("GDT, TSS and IDT loaded");

    let top = match paging::init(&mut boot) {
        Ok(top) => top,
        Err(e) => {
            log!("paging error: {e}");
            cpu::halt()
        }
    };
    log!(
        "page tables active: identity map of {:#x} bytes in 2 MB pages",
        top
    );

    cpu::log_state();
    paging::log_state(&[0, 0x20_0000, 0x7FE0_0000, 0xFEE0_0000]);
    if let Some(t) = &boot.time {
        log!(
            "ref time={}-{:02}-{:02} {:02}:{:02}:{:02}",
            t.year(),
            t.month(),
            t.day(),
            t.hour(),
            t.minute(),
            t.second()
        );
    }

    x86_64::instructions::interrupts::int3();
    log!("continued after breakpoint");

    // The last byte of every usable region, so the whole of RAM is known to be mapped and writable.
    let regions = boot
        .map
        .entries()
        .filter(|d| d.ty == MemoryType::CONVENTIONAL && d.page_count > 0);
    let (mut count, mut bad) = (0, 0);
    for d in regions {
        count += 1;
        bad += !memory_works(d.phys_start + d.page_count * 4096 - 1) as u32;
    }
    log!("usable regions: {count} checked, {bad} bad");
    let ram_end = boot.usable().1;
    log!(
        "byte at top of RAM {:#x}: {}",
        ram_end - 1,
        memory_works(ram_end - 1)
    );
    log!(
        "byte in frame buffer {:#x}: {}",
        boot.fb.base,
        memory_works(boot.fb.base)
    );
    boot.fb.fill(0, 0, 0xAA);
    log!("screen filled");

    // The final deliberate fault. `tools/scripts/test_kernel.py` builds with KERNEL_FAULT set to
    // reach the other stubs: with and without an error code, and the double-fault stack.
    // SAFETY: each arm faults on purpose and the handler halts, so nothing runs afterwards.
    unsafe {
        match option_env!("KERNEL_FAULT") {
            Some("de") => {
                asm!("div {0}", in(reg) 0u64, inout("rax") 1u64 => _, inout("rdx") 0u64 => _)
            }
            Some("ud") => asm!("ud2"),
            Some("gp") => (0x8000_0000_0000_0000u64 as *mut u8).write_volatile(0), // not canonical
            Some("df") => asm!("mov rsp, {0}", "push rax", in(reg) top + 0x1000), // no stack for the page fault
            _ => {
                log!("writing to unmapped address {:#x}", top);
                (top as *mut u8).write_volatile(0)
            }
        }
    }
    log!("error: the deliberate fault did not happen");
    cpu::halt()
}
