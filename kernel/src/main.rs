//! TempleOS kernel, a UEFI application. Phase 3 of docs/Implementation-Plan.md: take what is
//! needed from the firmware, leave boot services, run on our own GDT, IDT and page tables,
//! bring up the heap, the text console, the tick and the scheduler, and end at a prompt
//! that echoes the keyboard. Each step logs a line that `tools/scripts/test_kernel.py` checks.
#![no_std]
#![no_main]

extern crate alloc;

mod acpi;
mod acpi_span;
mod ad5;
mod ahci;
mod ap_startup;
mod api;
mod apic;
mod boot;
mod console;
mod cpu;
#[cfg(dev_debugkey_trace)]
mod debugkey_trace;
mod display;
mod dma;
#[rustfmt::skip]
mod exports;
mod hc;
mod hda;
mod install;
#[cfg(iommu)]
#[cfg_attr(
    not(debug_assertions),
    allow(
        dead_code,
        reason = "a release build confines USB behind an AMD unit alone"
    )
)]
mod iommu_probe;
/// Release builds but the look-only preview's have no IOMMU code: storage stays unconfined.
#[cfg(not(iommu))]
#[path = "iommu_probe/off.rs"]
mod iommu_probe;
mod job;
mod journal;
mod kbd;
mod mem;
mod mp;
mod ms;
mod net;
mod nvme;
mod paging;
mod pci;
mod proc;
mod ramdisk;
#[cfg(debug_assertions)]
mod rtl8139;
/// Release builds have no VT-d fixture: the NIC is never grantable.
#[cfg(not(debug_assertions))]
#[path = "rtl8139/off.rs"]
mod rtl8139;
mod serial;
#[cfg(dev_guest_events)]
mod serial_events;
mod snd;
mod task;
mod timer;
mod update;
mod usb;

use core::arch::asm;
use core::sync::atomic::{AtomicU32, Ordering};
use uefi::boot::MemoryType;
use uefi::mem::memory_map::MemoryMap;
use uefi::prelude::*;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    log!("panic: {info}");
    serial::event(
        "diagnostic",
        &["error", "kernel.panic", "panic handler entered"],
    );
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

    let mut boot = match boot::collect_and_exit(display::arm) {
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
    update::set(boot.handover);
    if update::handover().is_some() {
        update::fault("halt");
    }
    if select_profile(boot.profile, boot.display.take()) == klib::profile::Profile::Modern {
        proc::run(boot)
    }

    // Before paging::init and mem::init: see dma.rs.
    match dma::init(&mut boot) {
        Ok(()) => log!("DMA: 1 MiB reserved at {:#x}", dma::range().0),
        Err(e) => log!("DMA: {e}; no controller will be started"),
    }
    let top = match paging::init(&mut boot) {
        Ok(top) => top,
        Err(e) => {
            log!("paging error: {e}");
            cpu::halt()
        }
    };
    // SAFETY: written once, before any task runs.
    unsafe { (&raw mut api::mem_mapped_space).write(top as *mut u8) };
    log!(
        "page tables active: identity map of {:#x} bytes in 2 MB pages at {:#x}",
        top,
        x86_64::registers::control::Cr3::read()
            .0
            .start_address()
            .as_u64()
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
    if let Err(e) = console::init(boot.fb) {
        log!("console error: {e}");
        cpu::halt()
    }
    print!("TempleOS kernel\n");
    let madt_bytes = match bring_up(&boot, top) {
        Ok(bytes) => bytes,
        Err(e) => {
            print!("error: {e}\n");
            cpu::halt()
        }
    };

    // A deliberate fault, chosen at build time. `tools/scripts/test_kernel.py` sets
    // KERNEL_FAULT to reach the stubs with and without an error code and the double-fault stack.
    // SAFETY: each arm faults on purpose and the handler halts, so nothing runs afterwards.
    unsafe {
        match option_env!("KERNEL_FAULT") {
            Some("de") => {
                asm!("div {0}", in(reg) 0u64, inout("rax") 1u64 => _, inout("rdx") 0u64 => _)
            }
            Some("ud") => asm!("ud2"),
            Some("gp") => (0x8000_0000_0000_0000u64 as *mut u8).write_volatile(0), // not canonical
            Some("df") => asm!("mov rsp, {0}", "push rax", in(reg) top + 0x1000), // no stack for the page fault
            Some("pf") => {
                log!("writing to unmapped address {:#x}", top);
                (top as *mut u8).write_volatile(0)
            }
            _ => {}
        }
    }

    // SAFETY: no task runs yet.
    unsafe { (&raw mut TEST).write(boot.test) };
    install::set_source(boot.install, boot.live);
    task::init();
    pci::set_bus_count();
    if iommu_probe::CONFINED {
        // #760: the unit's registers are mapped before the APs share the page tables; a
        // refusal leaves the drivers unconfined in this profile, which the drivers log.
        let _ = iommu_probe::share(&boot, top, false, pci::last_requester());
    }
    nvme::attach(&boot); // before the APs share the page tables
    if boot.live {
        log!("ahci: skipped for live session");
    } else {
        ahci::attach(&boot);
    }
    usb::attach(&boot);
    hda::attach(&boot, top);
    // The compatibility profile has no network; only a debug build runs the NIC's self-tests (I119).
    if cfg!(debug_assertions) {
        net::attach(&boot);
    }
    mp::start(&boot, top, madt_bytes);
    match boot.image.take().map(ramdisk::init) {
        Some(Ok(())) => log!("RAM disk mounted"),
        Some(Err(e)) => {
            log!("RAM disk: {e:?}");
            cpu::halt()
        }
        None => {
            log!("no TempleOS.IMG on the boot volume");
            cpu::halt()
        }
    }
    log!("Adam task ready");
    task::run_on_adam_stack(if boot.live {
        adam::<true>
    } else {
        adam::<false>
    })
}

/// The profile `\Profile.TXT` selects (I54). The modern profile first shows its status screen
/// (`display`, AD11). An unknown or unusable file halts here: an unknown name never falls back
/// to either profile.
fn select_profile(
    file: Result<Option<&[u8]>, &'static str>,
    screen: Option<boot::Display>,
) -> klib::profile::Profile {
    match file.and_then(boot::profile) {
        Ok(klib::profile::Profile::Compatibility) => {
            let how = if file == Ok(None) {
                "default"
            } else {
                "Profile.TXT"
            };
            log!("boot profile: compatibility ({how})");
            klib::profile::Profile::Compatibility
        }
        Ok(klib::profile::Profile::Modern) => {
            log!("boot profile: modern");
            if let Some(d) = screen {
                display::show(d);
            }
            klib::profile::Profile::Modern
        }
        Err(e) => {
            log!("boot profile refused: Profile.TXT {e}");
            serial::event("diagnostic", &["error", "profile.invalid", e]);
            cpu::halt()
        }
    }
}

/// Steps 3.6, 3.8 and 3.9: the heap, the ACPI tables, the interrupt controllers and the tick.
fn bring_up(boot: &boot::BootInfo, top: u64) -> Result<&'static [u8], &'static str> {
    mem::init(boot)?;
    let (_, heap) = mem::adam_heaps();
    let a = mem::malloc(100, heap);
    let size = mem::msize(a);
    mem::free(a);
    let b = mem::malloc(100, heap);
    mem::free(b);
    log!(
        "heap: 100 bytes take {size}; the freed block is used again: {}",
        a == b
    );

    let tables = acpi::read(boot, top)?;
    let madt = &tables.madt;
    log!(
        "ACPI: {} processors, local APIC {:#x}, {} IOAPIC, HPET {:x?}, PCI Express {:x?}",
        madt.cpus,
        madt.lapic,
        madt.ioapic_cnt,
        tables.hpet,
        tables.mcfg.map(|m| m.base)
    );
    log!("ACPI: FADT {:x?}", tables.fadt);
    // The keyboard and the mouse keep the original's vectors (`KInts.HC:216`).
    apic::init(madt, top, &kbd::PS2_ROUTES)?;
    timer::init(tables.hpet?, top)?;
    log!("tick started");
    // Without an i8042 the keyboard and mouse records still exist and input comes from
    // USB, which only the development admission build can drive.
    let i8042 = !tables.fadt.is_some_and(|f| !f.i8042);
    if !i8042 && !usb::admitted_build() {
        return Err("the machine has no PS/2 keyboard controller");
    }
    kbd::init(i8042);
    ms::init();
    Ok(tables.madt_bytes)
}

/// How many letter tasks have finished.
static DONE: AtomicU32 = AtomicU32::new(0);

/// A task of the scheduler check: prints its letter three times and yields in between.
extern "sysv64" fn letter(data: *mut u8) {
    for _ in 0..3 {
        print!("{}", data as u8 as char);
        task::yield_now();
    }
    DONE.fetch_add(1, Ordering::Relaxed);
}

extern "sysv64" fn thrower(data: *mut u8) {
    task::throw(data as u64)
}

extern "sysv64" fn divider(data: *mut u8) {
    // SAFETY: the divide fault is the point; the handler throws 'DivZero'.
    unsafe { asm!("div {0}", in(reg) data as u64, inout("rax") 1u64 => _, inout("rdx") 0u64 => _) }
}

/// An inner try catches the first exception; the second one passes it to the caller's try.
extern "sysv64" fn nested(_: *mut u8) {
    if task::try_call(thrower, u64::from_le_bytes(*b"Inner\0\0\0") as *mut u8) {
        task::throw(u64::from_le_bytes(*b"Outer\0\0\0"));
    }
}

/// A task of the message check: waits for a command message and logs it.
extern "sysv64" fn waiter(_: *mut u8) {
    let (code, arg1, arg2) = kbd::get_msg(1 << klib::hc::MSG_CMD, cpu::fs());
    log!("msg: code {code} with {arg1} and {arg2}");
    DONE.fetch_add(1, Ordering::Relaxed);
}

/// `\Test.HC` of the boot volume (`boot::BootInfo::test`). Written before the first task runs.
static mut TEST: Option<&'static [u8]> = None;

/// Compiles and runs the text `data` points at, as a file called `name`, and prints a
/// compile error. An exception the code throws passes to the caller's try; one its
/// output threw is returned, for the caller to throw once its buffers are dropped.
fn exe(name: &str, text: &[u8]) -> Result<bool, u64> {
    if let Err(e) = hc::exe(Some(name.as_bytes()), text, false) {
        if let Some(ch) = e.throw {
            return Err(ch);
        }
        e.text().into_iter().for_each(console::put_char);
        serial::event(
            "diagnostic",
            &["error", "test.compile", "compilation failed"],
        );
        Ok(false)
    } else {
        Ok(true)
    }
}

/// Runs `f(data)` and reports an exception nobody inside caught.
fn guarded(f: extern "sysv64" fn(*mut u8), data: *mut u8) -> bool {
    let threw = task::try_call(f, data);
    if threw {
        task::put_except(true);
    }
    !threw
}

fn test_name(part: &[u8]) -> (&str, usize) {
    let eol = part.iter().position(|&c| c == b'\n').unwrap_or(part.len());
    (core::str::from_utf8(&part[..eol]).unwrap_or("Test"), eol)
}

/// One program of `\Test.HC`: its name, a line end, its text.
extern "sysv64" fn exe_part(data: *mut u8) {
    // SAFETY: `test` passes a pointer to the part, which outlives the task.
    let part = unsafe { *data.cast::<&[u8]>() };
    let (name, eol) = test_name(part);
    serial::event("diagnostic", &["info", "test.start", name]);
    log!("\n=== {name}"); // a line of its own, whatever the last program printed
    let file = alloc::format!("/Home/{name}.HC");
    let r = exe(&file, &part[eol..]);
    drop(file);
    let passed = r.unwrap_or_else(|ch| task::throw(ch));
    serial::event("test", &[name, if passed { "pass" } else { "fail" }]);
}

extern "sysv64" fn test_part(data: *mut u8) {
    if !guarded(exe_part, data) {
        // SAFETY: the spawning test task retains this slice until DONE is incremented below.
        let part = unsafe { *data.cast::<&[u8]>() };
        serial::event("test", &[test_name(part).0, "fail"]);
    }
    DONE.fetch_add(1, Ordering::Relaxed);
}

/// The task that runs `\Test.HC`, for the tests: programs that each start with a byte 1
/// and a name line. Every program runs in a task of its own, so its symbols are gone
/// when it ends. The machine stops after the last one.
extern "sysv64" fn test(_: *mut u8) {
    // SAFETY: written once, before tasks ran.
    let text = unsafe { (&raw const TEST).read() }.unwrap_or_default();
    for mut part in text.split(|&c| c == 1).filter(|p| !p.is_empty()) {
        let done = DONE.load(Ordering::Relaxed);
        task::spawn(
            test_part as *const () as usize as u64,
            (&raw mut part).cast(),
            b"Test",
            cpu::fs(),
            0,
            true,
        );
        while DONE.load(Ordering::Relaxed) == done {
            task::sleep(1);
        }
    }
    log!("\n=== end");
    cpu::halt()
}

/// Logs what `Spawn` and `TaskInit` wrote as `ref key=value` lines, the format of
/// `tools/scripts/probes/CpuState.HC`.
fn log_task(task: *mut klib::hc::CTask) {
    // SAFETY: both tasks are alive.
    unsafe {
        let adam = task::adam();
        log!("ref adam.name={}", task::name(adam));
        log!("ref adam.stk_size={:X}", { (*(*adam).stk).stk_size });
        log!("ref task.name={}", task::name(task));
        log!("ref task.stk_size={:X}", { (*(*task).stk).stk_size });
        let win = (
            (*task).win_left,
            (*task).win_right,
            (*task).win_top,
            (*task).win_bottom,
        );
        log!("ref task.win={} {} {} {}", win.0, win.1, win.2, win.3);
        log!("ref task.win_inhibit={:X}", { (*task).win_inhibit });
        log!("ref task.text_attr={:X}", { (*task).text_attr });
        log!("ref task.title_src={}", { (*task).title_src });
        log!("ref task.hash_mask={:X}", { (*(*task).hash_table).mask });
        log!("ref task.parent={}", task::name((*task).parent_task));
    }
}

/// The exception code of the running task as text.
fn except_ch() -> alloc::string::String {
    // SAFETY: `Fs` is the running task.
    let ch = unsafe { (*cpu::fs()).except_ch }.to_le_bytes();
    ch.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as char)
        .collect()
}

/// `KMain.HC:213-225`: Adam runs `StartOS.HC`, which builds the desktop, and then serves.
fn start_os() {
    log!("StartOS");
    let threw = job::tried(|| {
        job::exe(b"Cd(\"/\");#include \"/StartOS\";");
    });
    if threw {
        api::Raw(true);
        api::Silent(false);
        task::put_except(true);
    } else {
        update::confirm(); // AD19: the compatibility desktop is up
    }
    // SAFETY: a bit of a variable HolyC code reads.
    unsafe { klib::que::lbts(&raw mut api::sys_run_level, klib::hc::RLf_ADAM_SERVER) };
    log!("Adam serves");
}

/// Carry the live choice across the switch to the argument-free Adam stack entry.
extern "sysv64" fn adam<const LIVE: bool>() -> ! {
    x86_64::instructions::interrupts::enable();
    nvme::start(); // on Adam, after task::init and the RAM disk, with interrupts on
    if !LIVE {
        ahci::start();
    }
    serve_adam()
}

/// The Adam task: checks steps 3.9 to 3.12 and then serves the machine.
fn serve_adam() -> ! {
    usb::start();
    hda::start();
    net::start();
    api::desk_init(); // KeyDevInit runs early too (`KMain.HC:13`), before anything prints
    mp::seths(); // `Core0StartMP` (KMain.HC:196-201), before the compiler runs
    let start = timer::jiffies();
    timer::busy(100_000);
    log!("tick: {} jiffies in 100 ms", timer::jiffies() - start);

    // SAFETY: the pool and the heap are read while no other task runs.
    let used = || unsafe {
        (
            (&raw const mem::CODE_BP.used_u8s).read_unaligned(),
            (*(*task::adam()).code_heap).used_u8s,
        )
    };
    let before = used();
    let spawn = |f: extern "sysv64" fn(*mut u8), data: u8, name| {
        task::spawn(
            f as usize as u64,
            data as *mut u8,
            name,
            core::ptr::null_mut(),
            0,
            true,
        )
    };
    let a = spawn(letter, b'a', b"Probe");
    log_task(a);
    spawn(letter, b'b', b"Letter b");
    while DONE.load(Ordering::Relaxed) < 2 {
        task::yield_now();
    }
    print!("\n");
    log!("tasks: two tasks took turns");
    let start = timer::jiffies();
    task::sleep(50);
    log!("sleep: 50 ms took {} jiffies", timer::jiffies() - start);
    task::sleep(250);
    task::task_kill_dying();
    log!(
        "tasks: dead tasks freed: {}",
        !task::task_validate(a) && used() == before
    );

    let caught = task::try_call(thrower, u64::from_le_bytes(*b"TestExc\0") as *mut u8);
    log!("except: caught {caught} {}", except_ch());
    let caught = task::try_call(nested, core::ptr::null_mut());
    log!("except: nested {caught} {}", except_ch());
    let caught = task::try_call(divider, core::ptr::null_mut());
    log!("except: divide {caught} {}", except_ch());
    if option_env!("KERNEL_FAULT") == Some("throw") {
        task::throw(u64::from_le_bytes(*b"Uncaught"));
    }

    let waiter = spawn(waiter, 0, b"Waiter");
    task::yield_now();
    kbd::task_msg(
        waiter,
        core::ptr::null_mut(),
        klib::hc::MSG_KEY_DOWN,
        9,
        9,
        0,
    ); // not what it waits for
    kbd::task_msg(waiter, core::ptr::null_mut(), klib::hc::MSG_CMD, 1, 2, 0);
    while DONE.load(Ordering::Relaxed) < 3 {
        task::yield_now();
    }

    task::spawn(
        ms::install as *const () as usize as u64,
        core::ptr::null_mut(),
        b"Mouse Driver",
        core::ptr::null_mut(),
        0,
        true,
    );
    match hc::init() {
        Ok(()) => log!("compiler ready"),
        Err(e) => {
            print!("compiler: {e}\n");
            cpu::halt()
        }
    }
    // SAFETY: written before the first task ran.
    let has_test = unsafe { (&raw const TEST).read() }.is_some();
    if ad5::enabled() {
        spawn(ad5::run, 0, b"AD5");
    } else if has_test {
        spawn(test, 0, b"Test");
    } else {
        start_os();
    }
    // What the window manager does once Adam runs (`Adam/WinMgr.HC:241,309,442`), and
    // Adam's own work as the server of `Adam()` jobs (`SrvTaskCont`, `KTask.HC:352`).
    loop {
        // SAFETY: a read of a pointer that HolyC code sets.
        if unsafe { (&raw const api::sys_winmgr_task).read() }.is_null() {
            kbd::poll();
        }
        task::task_kill_dying();
        job::jobs_hndlr(true, core::ptr::null_mut());
        task::sleep(10);
    }
}
