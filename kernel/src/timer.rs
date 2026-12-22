//! The clocks: the HPET, the 1,000 Hz tick of the local APIC timer and the time stamp
//! counter's frequency. Only this module touches the HPET's registers.
//! Originals: `TimersInit` (`Kernel/KMain.HC:89`), `IntCore0TimerHndlr`, `HPET`, `TimeCal`
//! and `Busy` (`Kernel/KMisc.HC:47-140`). The original's tick is the 8254's.
use crate::{apic, log};
use core::arch::x86_64::_rdtsc;
use core::mem::zeroed;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use klib::hc::{CCntsGlbls, I_TIMER, JIFFY_FREQ, MP_PROCESSORS_NUM, SYS_TIMER0_PERIOD};

/// `cnts`: HolyC code reads the counters and frequencies by member.
/// The generated class is packed; the wrapper aligns it, so its counters can be read whole.
#[repr(C, align(8))]
pub struct Cnts(pub CCntsGlbls);
// SAFETY: all-zero bytes are a valid `CCntsGlbls`.
pub static mut CNTS: Cnts = Cnts(unsafe { zeroed() });
/// The HPET's registers; zero until `init`.
static mut HPET_BASE: u64 = 0;
const GCAP_ID: u64 = 0x00;
const GEN_CONF: u64 = 0x10;
const MAIN_CNT: u64 = 0xF0;

fn hpet_reg(offset: u64) -> *mut u64 {
    // SAFETY: the address is written once by `init`, with interrupts off.
    (unsafe { (&raw const HPET_BASE).read() } + offset) as *mut u64
}

/// Set by `init` when the main counter has only 32 bits, which `WIDE` then extends.
static NARROW: AtomicBool = AtomicBool::new(false);
static WIDE: klib::hpet::Wide = klib::hpet::Wide::new();

/// `HPET` (`KMisc.HC:79`): the main counter, always as 64 bits.
pub fn hpet() -> i64 {
    if NARROW.load(Ordering::Relaxed) {
        // SAFETY: `init` checked that the HPET is there, inside the identity map.
        return WIDE.read(|| unsafe { hpet_reg(MAIN_CNT).cast::<u32>().read_volatile() }) as i64;
    }
    // SAFETY: as above.
    unsafe { hpet_reg(MAIN_CNT).read_volatile() as i64 }
}

/// Every tick reads a 32-bit counter, so no wrap passes unseen however long nothing else asks
/// for the time. Both profiles' timer interrupts call it.
pub fn keep_wide() {
    if NARROW.load(Ordering::Relaxed) {
        let now = hpet();
        if WRAP_TEST {
            log_wrap(now);
        }
    }
}

/// `KERNEL_HPET=32`, debug builds only: QEMU's counter has 64 bits, so this build uses its low
/// half and starts it ten seconds before the wrap (tools/scripts/test_preview.py).
const WRAP_TEST: bool = match option_env!("KERNEL_HPET") {
    Some(v) => cfg!(debug_assertions) && matches!(v.as_bytes(), b"32"),
    None => false,
};
static TSC_START: AtomicU64 = AtomicU64::new(0);

/// Logs, once and five seconds after the wrap, the time since `init` by both clocks.
fn log_wrap(now: i64) {
    static DONE: AtomicBool = AtomicBool::new(false);
    // SAFETY: `init` wrote the frequencies before the first tick.
    let (freq, khz) = unsafe {
        let cnts = &raw const CNTS.0;
        ((*cnts).HPET_freq, (*cnts).time_stamp_kHz_freq)
    };
    if now < (1 << 32) + 5 * freq || DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    // SAFETY: as above.
    let start = unsafe { (&raw const CNTS.0.HPET_initial).read() };
    // SAFETY: RDTSC only reads the counter.
    let tsc = unsafe { _rdtsc() } - TSC_START.load(Ordering::Relaxed);
    log!(
        "HPET: past the wrap, {} ms since the start, {} ms by the time stamp counter",
        us_since(start) / 1000,
        tsc / khz.max(1) as u64
    );
}

/// `cnts.jiffies`, which core 0's tick writes and every core reads.
fn jiffies_cell() -> &'static core::sync::atomic::AtomicI64 {
    // SAFETY: `jiffies` is at offset 0 of the 8-aligned `Cnts`, and lives for good.
    unsafe { core::sync::atomic::AtomicI64::from_ptr(&raw mut CNTS.0.jiffies) }
}

/// `cnts.jiffies`: milliseconds since the tick started.
pub fn jiffies() -> i64 {
    jiffies_cell().load(core::sync::atomic::Ordering::Relaxed)
}

/// The value the HPET's counter has `us` microseconds from now.
pub fn hpet_after(us: i64) -> i64 {
    // SAFETY: `HPET_freq` is written once by `init`.
    let freq = unsafe { (&raw const CNTS.0.HPET_freq).read() };
    hpet().saturating_add(klib::math::mul_div(us, freq, 1_000_000))
}

/// Microseconds since the HPET's counter read `start`.
pub fn us_since(start: i64) -> i64 {
    // SAFETY: `HPET_freq` is written once by `init`, which checked it is not 0.
    klib::math::mul_div(hpet() - start, 1_000_000, unsafe {
        (&raw const CNTS.0.HPET_freq).read()
    })
}

/// `Busy` (`KMisc.HC:130`): waits `us` microseconds without yielding.
pub fn busy(us: i64) {
    let end = hpet_after(us);
    while hpet() < end {
        core::hint::spin_loop();
    }
}

// Startup must also terminate when the HPET stops. These observations do not
// replace elapsed time for the minimum INIT/SIPI delays.
const STARTUP_POLLS: u32 = 10_000_000;

fn startup_wait(us: u32) -> crate::ap_startup::Wait {
    // SAFETY: the frequency is initialized once before any AP startup.
    let freq = unsafe { (&raw const CNTS.0.HPET_freq).read() } as u64;
    crate::ap_startup::Wait::new(
        hpet() as u64,
        (freq * u64::from(us)).div_ceil(1_000_000),
        STARTUP_POLLS,
    )
}

/// Waits for a startup condition, bounded by both HPET time and observations.
pub fn wait_until(us: u32, mut ready: impl FnMut() -> bool) -> bool {
    let mut wait = startup_wait(us);
    loop {
        if ready() {
            return true;
        }
        if !wait.poll(hpet() as u64) {
            return false;
        }
        core::hint::spin_loop();
    }
}

/// A minimum startup delay. A frozen or too-slow clock fails instead of issuing
/// the next IPI early or waiting forever.
pub fn startup_delay(us: u32) -> bool {
    let mut wait = startup_wait(us);
    loop {
        let now = hpet() as u64;
        if wait.elapsed(now) {
            return true;
        }
        if !wait.poll(now) {
            return false;
        }
        core::hint::spin_loop();
    }
}

/// `IntCore0TimerHndlr` (`KMisc.HC:47`). Called by the timer interrupt, which the scheduler
/// owns, with interrupts off. Only core 0 has the timer; it passes each tick on to the
/// other cores (`KMisc.HC:56-57`), which only acknowledge it (`KInts.HC:45-53`).
pub extern "sysv64" fn tick() {
    // SAFETY: GS is this core's CCPU. Only core 0's handler writes the two counters, and
    // it cannot interrupt itself; other cores only read `jiffies`.
    unsafe {
        if (*crate::cpu::gs()).num == 0 {
            keep_wide();
            let cnts = &raw mut CNTS.0;
            jiffies_cell().fetch_add(1, core::sync::atomic::Ordering::Relaxed); // lock cnts.jiffies++
            (*cnts).timer += SYS_TIMER0_PERIOD + 1;
            for i in 1..crate::api::mp_cnt_get().clamp(1, MP_PROCESSORS_NUM) {
                crate::mp::int(I_TIMER as u8, i as usize);
            }
        }
    }
    apic::eoi();
}

/// Starts the HPET, measures the local APIC timer and the time stamp counter against it
/// and starts the tick. The caller has pointed vector `I_TIMER` at its handler.
pub fn init(hpet_base: u64, top: u64) -> Result<(), &'static str> {
    if hpet_base & 7 != 0 || hpet_base >= top - 0x400 {
        return Err("the HPET lies outside the mapped memory");
    }
    // SAFETY: runs once on the boot core with interrupts off. The HPET's registers are
    // inside the identity map. Only this function writes the frequencies.
    unsafe {
        (&raw mut HPET_BASE).write(hpet_base);
        // The upper half is the counter's period in femtoseconds (`KMain.HC:109-113`).
        let cap = hpet_reg(GCAP_ID).read_volatile();
        let period = (cap >> 32) as i64;
        if !(100_000 < period && period < 1_000_000_000) {
            return Err("the HPET reports an impossible period");
        }
        let cnts = &raw mut CNTS.0;
        (*cnts).HPET_freq = 1_000_000_000_000_000 / period;
        (*cnts).HPET_kHz_freq = 1_000_000_000_000 / period;
        if cap & 1 << 13 == 0 || WRAP_TEST {
            NARROW.store(true, Ordering::Relaxed);
            log!("HPET: 32-bit counter, extended to 64 bits");
        }
        if WRAP_TEST {
            // The counter takes a write only while it is stopped.
            hpet_reg(GEN_CONF).write_volatile(hpet_reg(GEN_CONF).read_volatile() & !1);
            hpet_reg(MAIN_CNT).write_volatile((1 << 32) - 10 * (*cnts).HPET_freq as u64);
            TSC_START.store(_rdtsc(), Ordering::Relaxed);
        }
        hpet_reg(GEN_CONF).write_volatile(hpet_reg(GEN_CONF).read_volatile() | 1);
        (*cnts).HPET_initial = hpet();

        // 20 ms of HPET time: long enough for one part in 2,000, short enough to boot fast.
        let ticks = (*cnts).HPET_freq / 50;
        let (start, tsc) = (hpet(), _rdtsc());
        apic::timer_start_count();
        let mut reads = 0u32;
        while hpet() - start < ticks {
            reads += 1;
            if reads == 1 << 26 {
                return Err("the HPET does not count");
            }
        }
        let (steps, tsc, took) = (apic::timer_counted(), _rdtsc() - tsc, hpet() - start);
        // As `TimeCal` computes it (`KMisc.HC:91-104`).
        (*cnts).time_stamp_freq = ((*cnts).HPET_freq as i128 * tsc as i128 / took as i128) as i64;
        (*cnts).time_stamp_kHz_freq = (*cnts).time_stamp_freq / 1000;
        (*cnts).time_stamp_freq_initial = (*cnts).time_stamp_freq;
        (*cnts).time_stamp_calibrated = 1;
        let per_jiffy = steps as i64 * (*cnts).HPET_freq / took / JIFFY_FREQ;
        if per_jiffy == 0 || per_jiffy > u32::MAX as i64 {
            return Err("the local APIC timer does not count");
        }
        apic::timer_periodic(I_TIMER as u8, per_jiffy as u32);
        log!("time stamp counter: {} Hz", { (*cnts).time_stamp_freq });
        log!("ref hpet.freq={}", { (*cnts).HPET_freq });
    }
    Ok(())
}

/// The clock registers of the CMOS chip as `NowDateTimeStruct` reads them (`KDate.HC:140-172`):
/// seconds, minutes, hours, day of week, day, month, year; and register 0x0B, whose bit 2
/// is clear for BCD and bit 1 set for 24-hour mode.
pub fn cmos_time() -> ([u8; 7], u8) {
    // Compatibility callers wait for a reading, as before.
    loop {
        if let Some(sample) = cmos_sample() {
            return sample;
        }
        core::hint::spin_loop();
    }
}

/// A completed update can fit between the two UIP checks. Modern callers
/// require agreement across complete samples and may reject a busy RTC.
pub fn modern_time() -> Option<u64> {
    // The HPET delay also bounds polls if the counter stops. Each sample
    // releases the date semaphore before the delay starts.
    klib::date::stable_time(cmos_sample, startup_delay)
}

/// The panel tick runs with interrupts masked. Never wait for an RTC update here.
pub fn panel_clock(offset: i16) -> Option<klib::date::Calendar> {
    klib::date::Calendar::sample(cmos_sample, offset)
}

fn cmos_sample() -> Option<([u8; 7], u8)> {
    use x86_64::instructions::port::Port;
    let (mut index, mut data) = (Port::<u8>::new(0x70), Port::<u8>::new(0x71));
    // SAFETY: ports 0x70 and 0x71 are the CMOS index and data registers; reads only.
    let mut read = |reg: u8| unsafe {
        index.write(reg);
        data.read()
    };
    x86_64::instructions::interrupts::without_interrupts(|| {
        // `SEMA_SYS_DATE` (KDate.HC): the index and data ports are one pair for all cores.
        // SAFETY: the address of an entry of the semaphore array; nothing is read here.
        let sema = unsafe { &raw mut crate::task::SYS_SEMAS[klib::hc::SEMA_SYS_DATE as usize] };
        // SAFETY: a lock bit of the semaphore array, which lives for good.
        if unsafe { klib::que::lbts(sema, 0) } {
            return None;
        }
        let r = if read(0x0A) & 0x80 != 0 {
            None
        } else {
            let mut b = [0; 7];
            for (v, reg) in b.iter_mut().zip([0, 2, 4, 6, 7, 8, 9]) {
                *v = read(reg);
            }
            let mode = read(0x0B);
            (read(0x0A) & 0x80 == 0).then_some((b, mode))
        };
        // SAFETY: as above.
        unsafe { klib::que::lbtr(sema, 0) };
        r
    })
}
