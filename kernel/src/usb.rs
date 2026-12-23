//! xHCI enumeration, for QEMU's controller or the ones a build approves by their exact PCI
//! identity (#809). CPU0 owns this controller; one service task polls
//! ports and performs one command/control transfer at a time. Boot-protocol keyboards
//! and mice keep one interrupt-IN transfer pending per interface; their reports go to
//! `kbd` and `ms` (docs/P7-HID-Integration.md). In the modern profile no task runs it: the
//! scheduler calls `step` between slices, and the reports go to the USB input process, whose
//! answers reach the desk (`proc::input`, GUI41, #761).
//! In a `KERNEL_IOMMU=qemu` build the controller has its own domain (#761), whose leaves are
//! only the pages in use. It is then restarted a bounded number of times after a fault, once
//! those leaves are revoked. Without a domain, DMA is never freed or reused after a fault.
//! A release build drives USB only behind an AMD IOMMU (#808).
//! See docs/P7-USB-Runtime.md.
use crate::{
    dma, iommu_probe, kbd, log, ms, pci,
    proc::{input, window},
    task, timer,
};
use alloc::{boxed::Box, format, string::String, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU16, Ordering, compiler_fence};
use klib::{
    dma::Owner,
    hid,
    pci::{Bar, Controller as Class},
    usb::{
        admission,
        capability::Capabilities,
        descriptor::{self, Speed},
        extended,
        isolation::Pages,
        layout::Layout,
        mouse::Mouse,
        port::{self, Fail},
        ring::{Event, EventConsumer, ProducerRing, RingKind, Ticket, Trb},
        takeover,
        transfer::{
            Command, ContextSize, ControlTransfer, DataBuffer, Direction, InputContext, Setup,
            interrupt_in,
        },
    },
};

const PAGE: usize = 4096;
const SLOTS: usize = 4;
/// An interrupt-IN ring holds 128 TRBs; the second half of its page is the report buffer.
const RING_TRBS: usize = 128;
const REPORT: u64 = (RING_TRBS * 16) as u64;
type Result<T> = core::result::Result<T, &'static str>;
// CPU0 before AP startup, consumed once on Adam. No interrupt accesses this state.
static mut ATTACHED: Result<(pci::Device, *mut u8, Bar)> = Err(NONE);
/// Why there is no controller, unless `attach` found another reason.
const NONE: &str = "no approved controller";

/// Whether the modern profile drives the controller (GUI41): no task sleeps, and reports go
/// to the desk instead of `kbd` and `ms`.
static MODERN: AtomicBool = AtomicBool::new(false);
/// The modern profile's controller, which only the scheduler's `step` uses.
static mut STEPPED: Option<(Box<Usb>, i64)> = None;
/// Starts of a confined controller per boot: the first and three restarts.
const STARTS: u8 = 4;
/// The part of a slot that is the shared control buffer (`klib::usb::isolation`).
const CONTROL: u8 = 8;
/// The scheduler's fault poll drained a DMA fault of the controller.
static DMA_FAULT: AtomicBool = AtomicBool::new(false);
/// The confined controller's requester ID; 0, the host bridge's, before it has a domain.
static REQUESTER: AtomicU16 = AtomicU16::new(0);
/// The PCI identities a build approves (`admission::approved`) in place of QEMU's qemu-xhci.
const APPROVED: Option<&str> = option_env!("KERNEL_USB_ALLOW");
/// The development fixture to inject; release builds have none.
pub const FAULT: Option<&str> = if cfg!(debug_assertions) {
    option_env!("KERNEL_USB_FAULT")
} else {
    None
};
/// Controller failures while a port was enumerated after which that port is skipped.
const STRIKES: u8 = 2;
/// The failures of each port, kept over the controller's restarts.
type Strikes = [u8; 16];

/// Shows what became of USB input on the desk of a build for real controllers: such a machine
/// may have no serial port, and without input nobody can open the log.
pub fn tell(text: &str) {
    if modern() && APPROVED.is_some() {
        log!("usb: on screen: {text}");
        window::usb_notice(text);
    }
}

/// Takes `f` when the confined controller caused it; [`Usb::health`] then stops the controller.
pub fn dma_fault(f: &klib::vtd::Fault) -> bool {
    let sid = REQUESTER.load(Ordering::Relaxed);
    let ours = sid != 0 && f.sid() == sid;
    if ours {
        DMA_FAULT.store(true, Ordering::Relaxed);
    }
    ours
}

/// HID resets in a row after which a port is left alone until its status changes; also the
/// attempts a device gets that is refused for a transaction error.
const HID_RESETS: u8 = 3;

fn modern() -> bool {
    MODERN.load(Ordering::Relaxed)
}

/// `ms` milliseconds: a task sleeps; the modern profile's scheduler, which has no task to
/// switch to, waits on the HPET.
fn pause(ms: i64) {
    if modern() {
        timer::busy(ms * 1000);
    } else {
        task::sleep(ms);
    }
}

/// Whether this development build injects the named `KERNEL_USB_FAULT` fixture.
fn fault(name: &str) -> bool {
    FAULT == Some(name)
}

/// Whether this build may drive a USB controller: a debug build, or a release build whose
/// controller runs behind an AMD IOMMU (`build.rs`).
pub fn admitted_build() -> bool {
    cfg!(iommu) && option_env!("KERNEL_USB") == Some("qemu")
}

pub fn attach(boot: &crate::boot::BootInfo) {
    let functions = match pci::scan() {
        Ok(f) => f,
        Err(e) => {
            log!("usb: scan failed {e:?}");
            // SAFETY: single boot-core writer before tasks/APs.
            unsafe { (&raw mut ATTACHED).write(Err("PCI scan failed")) };
            return;
        }
    };
    let controllers = functions
        .iter()
        .filter(|f| f.header.controller() == Some(Class::Xhci));
    if !admitted_build() {
        if controllers.count() > 0 {
            log!("usb: refused, this build has no USB driver");
        }
        return;
    }
    let list = APPROVED.unwrap_or("1b36:000d:01");
    log!("usb: approved controllers {list}");
    // One controller is driven, the first approved one. Nothing is written to the others,
    // to their registers or their configuration space.
    let mut chosen = None;
    for f in controllers {
        let (h, at) = (&f.header, f.bdf.requester());
        let approved = admission::approved(list, h.vendor, h.device, h.revision);
        let what = if approved && chosen.is_none() {
            chosen = Some(f);
            "admitted"
        } else if approved {
            "refused as a second controller,"
        } else {
            "refused, not approved:"
        };
        log!(
            "usb: {what} {:04x}:{:04x}:{:02x} sid={at:04x}",
            h.vendor,
            h.device,
            h.revision
        );
    }
    let Some(f) = chosen else {
        return;
    };
    // SAFETY: an approved controller no kernel driver has used. Bus mastering goes off first,
    // so whatever schedule the firmware abandoned at ExitBootServices reaches no memory from
    // here on; `reset` takes the controller over and cancels that schedule before our DMA is
    // installed. QEMU's firmware halts it; for hardware that is not proven.
    let mapped = unsafe {
        pci::Device::claim(f.bdf).and_then(|mut dev| {
            dev.disable_master()?;
            let bar = *dev
                .probe_bars()?
                .iter()
                .find(|b| b.index == 0 && b.kind != klib::pci::BarKind::Io)
                .ok_or(pci::Error::Config(klib::pci::Error::InvalidBar))?;
            let regs = dev.map_bar(0, boot)?;
            dev.enable_decode()?;
            Ok((dev, regs, bar))
        })
    };
    match mapped {
        // SAFETY: single boot-core writer before tasks/APs.
        Ok(value) => unsafe { (&raw mut ATTACHED).write(Ok(value)) },
        Err(e) => {
            log!("usb: attach failed {e:?}");
            // SAFETY: as above.
            unsafe { (&raw mut ATTACHED).write(Err("controller not mapped")) };
        }
    }
}

struct Device {
    slot: u8,
    port: u8,
    generation: u64,
    ring: ProducerRing,
    pipes: Vec<Pipe>,
    // Disable Slot is pending: a late HID completion is retired, not resubmitted.
    removing: bool,
    // A HID pipe failed: the next scan disables the slot and enumerates the port again.
    failed: bool,
}

/// A boot keyboard or mouse interface's interrupt-IN endpoint.
struct Pipe {
    kind: hid::Kind,
    mouse: Mouse,
    address: u8,
    dci: u8,
    packet: u16,
    base: u64,
    ring: ProducerRing,
    pending: Option<(Ticket, u64)>,
    // The keyboard queue in `kbd`.
    user: usize,
    // The modern profile's number of the device in `proc::input`.
    source: u32,
    live: bool,
    buttons: bool,
    // A report has arrived.
    heard: bool,
}

impl Pipe {
    fn deliver(&mut self, report: &[u8]) {
        if modern() {
            return input::report(self.source, report);
        }
        match self.kind {
            hid::Kind::Keyboard => {
                // A short report is dropped; Keyboard::report would reject it too.
                if let Some(r) = report.first_chunk::<8>() {
                    kbd::usb_report(self.user, r);
                }
            }
            hid::Kind::Mouse => {
                if let Some(p) = self.mouse.packet(report) {
                    self.buttons = p.bttns != [0; 5];
                    ms::usb_packet(p);
                }
            }
        }
    }
    /// Releases what the device held: keys through `kbd`, buttons with an empty packet.
    fn detach(&mut self) {
        if !self.live {
            return;
        }
        self.live = false;
        if modern() {
            return input::detach(self.source);
        }
        match self.kind {
            hid::Kind::Keyboard => kbd::usb_detach(self.user),
            hid::Kind::Mouse if self.buttons => ms::usb_packet(hid::MsPkt::default()),
            hid::Kind::Mouse => {}
        }
    }
}
struct Usb {
    pci: pci::Device,
    regs: *mut u8,
    bar: Bar,
    caps: Capabilities,
    /// The copied extended capabilities, from `first_extended` on.
    extended: Vec<u8>,
    mem: dma::Region,
    /// The controller's domain; `None` in a build or a profile that runs it unconfined.
    dma: Option<iommu_probe::Storage>,
    /// The pages the domain maps, tracked without a domain too.
    pages: Pages,
    starts: u8,
    /// The page the `dma` fixtures aim a transfer at.
    sentinel: Option<u64>,
    layout: Layout,
    command: ProducerRing,
    event: EventConsumer,
    devices: [Option<Device>; SLOTS],
    attempted: [bool; 16],
    // HID resets of each port since its last delivered report or port change.
    resets: [u8; 16],
    // Attempts at each port in a row that ended with a transaction error.
    tries: [u8; 16],
    // The port's mouse refused to describe its own format or to use it.
    boot_only: [bool; 16],
    // What the desk says about each port, and the card it last showed.
    states: [String; 16],
    shown: String,
    // Controller failures while this port was enumerated, until its device is replaced.
    strikes: Strikes,
    // Refused at the slot budget: the next removal clears `attempted` once (PR187-F12).
    waiting: [bool; 16],
    // The event-duplicate fixture's copy, returned again by the next `event` call.
    replay: Option<Event>,
    generation: u64,
    offline: bool,
    fault_fired: bool,
    enumeration_end: Option<i64>,
    // Only explicitly recognized device errors set this during enumeration.
    rejected: bool,
    // What the desk shows after the last error: a register value or a completion code.
    detail: Option<String>,
    // That error was a USB transaction error, which another attempt may not have.
    again: bool,
    enumerating_slot: Option<u8>,
}

/// The attached controller, initialised, or why there is none.
fn take() -> Result<Box<Usb>> {
    // SAFETY: consumed once on the boot core: by Adam before USB task creation, or by the
    // modern profile before any process runs.
    let (dev, regs, bar) = unsafe { (&raw mut ATTACHED).replace(Err(NONE)) }?;
    match iommu_probe::Storage::attach("usb", dev.bdf()) {
        // Only QEMU's own controller may run without a domain, and only in a debug build.
        Ok(None) if APPROVED.is_some() || !cfg!(debug_assertions) => {
            log!("usb: refused, an approved controller needs an IOMMU domain");
            Err("no IOMMU domain")
        }
        Ok(dma) => {
            if dma.is_some() {
                REQUESTER.store(dev.bdf().requester(), Ordering::Relaxed);
            }
            begin(dev, regs, bar, dma, 1, [0; 16])
        }
        Err(e) => {
            log!("usb: refused without its IOMMU domain: {e}");
            Err(e)
        }
    }
}

/// Initialises the controller for the `starts`th time.
fn begin(
    dev: pci::Device,
    regs: *mut u8,
    bar: Bar,
    dma: Option<iommu_probe::Storage>,
    starts: u8,
    strikes: Strikes,
) -> Result<Box<Usb>> {
    match initialize(dev, regs, bar, dma, starts) {
        Ok(d) => Ok(Box::new(Usb { strikes, ..d })),
        Err((mut dev, error)) => {
            let _ = dev.disable_master();
            log!("usb: init failed {error}; DMA quarantined");
            Err(error)
        }
    }
}

/// The modern profile's start (GUI41): the controller is kept for `step`, not given a task.
pub fn modern_start() {
    MODERN.store(true, Ordering::Relaxed);
    match take() {
        // SAFETY: no process runs yet; the scheduler's `step` is the only later user.
        Ok(d) => unsafe { (&raw mut STEPPED).write(Some((d, 0))) },
        Err(e) => tell(&format!("Off: {e}")),
    }
}

/// One service point of the modern profile, from the scheduler between slices: the port scan
/// that collects HID reports and enumerates new devices (pausing the scheduler while it does),
/// at most every millisecond while a HID pipe is live and every 10 ms otherwise, as the
/// compatibility task polls; then the keyboards' repeats. Nothing once the controller went
/// offline for good.
pub fn step() {
    // SAFETY: only the scheduler loop calls this, on the boot stack; no interrupt handler
    // touches the controller.
    let Some((d, next)) = (unsafe { (&raw mut STEPPED).as_mut() }).and_then(Option::as_mut) else {
        return;
    };
    let now = timer::hpet();
    if now < *next {
        return;
    }
    if let Err(e) = d.ports() {
        let detail = d.detail();
        d.fail(e);
        // SAFETY: as above; `d` is not used again.
        let slot = unsafe { (&raw mut STEPPED).as_mut_unchecked() };
        *slot = slot.take().and_then(|(d, _)| match d.restart() {
            Ok(d) => {
                tell(&format!("Restarted: {e}{detail}"));
                Some((d, 0))
            }
            Err(why) => {
                tell(&format!("Off: {e}{detail}; {why}"));
                None
            }
        });
        return;
    }
    let hid = d
        .devices
        .iter()
        .flatten()
        .any(|d| d.pipes.iter().any(|p| p.live));
    *next = timer::hpet_after(if hid { 1000 } else { 10_000 });
    input::poll();
}

pub fn start() {
    if let Ok(d) = take() {
        let ptr = Box::into_raw(d);
        task::spawn(
            service as *const () as u64,
            ptr.cast(),
            b"USB",
            task::adam(),
            0x40000,
            true,
        );
    }
}

extern "sysv64" fn service(data: *mut u8) {
    // SAFETY: start transfers one Box to this sole CPU0 service task; it never
    // crosses a HolyC callback or throws. There are no competing controller users.
    let mut d = unsafe { Box::from_raw(data.cast::<Usb>()) };
    loop {
        if let Err(e) = d.ports() {
            d.fail(e);
            match d.restart() {
                Ok(again) => d = again,
                Err(_) => return,
            }
        }
        // A HID device sends one report per transfer and QEMU queues only 16 key events,
        // so reports are collected every millisecond while one is attached.
        let hid = d
            .devices
            .iter()
            .flatten()
            .any(|d| d.pipes.iter().any(|p| p.live));
        task::sleep(if hid { 1 } else { 10 });
    }
}

/// The setup packet of a HID class request built by `klib::hid`.
fn class(b: [u8; 8]) -> Setup {
    Setup {
        request_type: b[0],
        request: b[1],
        value: u16::from_le_bytes([b[2], b[3]]),
        index: u16::from_le_bytes([b[4], b[5]]),
        length: u16::from_le_bytes([b[6], b[7]]),
    }
}

fn read(regs: *mut u8, bar: Bar, offset: usize) -> Result<u32> {
    if offset & 3 != 0
        || (offset as u64)
            .checked_add(4)
            .is_none_or(|end| end > bar.size)
    {
        return Err("MMIO range");
    }
    // SAFETY: caller owns the mapped BAR; aligned offset has been range checked.
    let v = unsafe { regs.add(offset).cast::<u32>().read_volatile() };
    if v == u32::MAX {
        Err("MMIO all ones")
    } else {
        Ok(v)
    }
}
fn write(regs: *mut u8, bar: Bar, offset: usize, value: u32) -> Result<()> {
    if offset & 3 != 0
        || (offset as u64)
            .checked_add(4)
            .is_none_or(|end| end > bar.size)
    {
        return Err("MMIO range");
    }
    // SAFETY: mapped exclusive controller BAR; checked aligned register extent.
    unsafe {
        regs.add(offset).cast::<u32>().write_volatile(value);
    }
    Ok(())
}
/// The byte offset of a register that `klib::usb` names.
fn place(offset: u64) -> Result<usize> {
    usize::try_from(offset).map_err(|_| "MMIO range")
}
fn write64(regs: *mut u8, bar: Bar, off: usize, value: u64) -> Result<()> {
    write(regs, bar, off, value as u32)?;
    write(regs, bar, off + 4, (value >> 32) as u32)
}

struct Deadline {
    end: i64,
    last: i64,
    same: u32,
}
impl Deadline {
    fn new() -> Self {
        Self {
            end: timer::hpet_after(1_000_000),
            last: timer::hpet(),
            same: 0,
        }
    }
    fn check(&mut self) -> Result<()> {
        // The hpet-frozen fixture repeats one reading: only the watchdog can end a wait.
        let now = if fault("hpet-frozen") {
            self.last
        } else {
            timer::hpet()
        };
        if now >= self.end {
            return Err("timeout");
        }
        if now == self.last {
            self.same += 1;
        } else {
            self.last = now;
            self.same = 0;
        }
        if self.same >= 1_000_000 {
            return Err("frozen clock");
        }
        core::hint::spin_loop();
        Ok(())
    }
}
fn wait_bit(regs: *mut u8, bar: Bar, off: usize, mask: u32, expected: u32) -> Result<()> {
    let mut deadline = Deadline::new();
    loop {
        if read(regs, bar, off)? & mask == expected {
            return Ok(());
        }
        deadline.check()?;
    }
}

/// The controller's registers for `takeover`, each of whose waits gets one deadline.
struct Registers {
    regs: *mut u8,
    bar: Bar,
    deadline: Deadline,
}

impl takeover::Io for Registers {
    fn read(&mut self, offset: u64) -> Result<u32> {
        read(self.regs, self.bar, place(offset)?)
    }
    fn write(&mut self, offset: u64, value: u32) -> Result<()> {
        write(self.regs, self.bar, place(offset)?, value)
    }
    fn write_byte(&mut self, offset: u64, value: u8) -> Result<()> {
        if offset >= self.bar.size {
            return Err("MMIO range");
        }
        let at = place(offset)?;
        // SAFETY: mapped exclusive controller BAR, offset checked above. Only the semaphore
        // bytes of the legacy support capability are written this way, which xHCI 1.2
        // section 7.1.1 lays out for byte access.
        unsafe { self.regs.add(at).write_volatile(value) };
        Ok(())
    }
    fn limit(&mut self) {
        self.deadline = Deadline::new();
    }
    fn wait(&mut self) -> Result<()> {
        self.deadline.check()
    }
}

/// Takes the controller over from the firmware, then halts and resets it, which cancels every
/// transfer it had. Bus mastering is off. Returns its capabilities, the copied extended
/// capabilities and the offset of its operational registers.
fn reset(regs: *mut u8, bar: Bar) -> Result<(Capabilities, Vec<u8>, usize)> {
    let mut header = [0u8; 32];
    for i in 0..8 {
        header[i * 4..i * 4 + 4].copy_from_slice(&read(regs, bar, i * 4)?.to_le_bytes());
    }
    let caps = Capabilities::parse(&header, &bar, 0..(1 << 47)).map_err(|_| "capabilities")?;
    let extended = extended::capture(&caps, |at| read(regs, bar, place(at)?))?;
    let mut io = Registers {
        regs,
        bar,
        deadline: Deadline::new(),
    };
    if let Some(legacy) = discover(&caps, &extended)?.legacy {
        takeover::take(&mut io, legacy)?;
        log!("usb: taken over, firmware owned it: {}", legacy.bios_owned);
    }
    let op = caps.registers().operational.start as usize;
    takeover::reset(&mut io, caps.registers().operational.start)?;
    Ok((caps, extended, op))
}

/// What the copied extended capabilities say.
fn discover<'a>(caps: &Capabilities, copy: &'a [u8]) -> Result<extended::Discovery<'a>> {
    let first = caps.registers().first_extended.ok_or("missing protocol")?;
    extended::discover(caps, first, copy).map_err(|_| "protocol discovery")
}

fn initialize(
    dev: pci::Device,
    regs: *mut u8,
    bar: Bar,
    dma: Option<iommu_probe::Storage>,
    starts: u8,
) -> core::result::Result<Usb, (pci::Device, &'static str)> {
    let preparation = (|| {
        let (caps, extended, op) = reset(regs, bar)?;
        let slots = usize::from(caps.max_slots()).min(SLOTS);
        let scratch = usize::from(caps.scratchpads());
        let core_pages = 4 + if scratch == 0 { 0 } else { scratch + 1 } + slots * 3;
        // Seven non-EP0 rings per slot plus one serialized bounce page.
        let pages = Pages::new(slots, scratch).map_err(|_| "DMA pages")?;
        let mem =
            dma::alloc(Owner::Xhci, core_pages + slots * 7 + 1).map_err(|_| "DMA allocation")?;
        if pages.count() != mem.bytes() / PAGE {
            return Err("DMA pages");
        }
        let layout = Layout::from_region(
            mem.phys(),
            mem.bytes(),
            &caps,
            read(regs, bar, op + 8)?,
            slots as u8,
        )
        .map_err(|_| "DMA layout")?;
        let command = ProducerRing::new(1, layout.command_ring().address, 256, RingKind::Command)
            .map_err(|_| "command ring")?;
        let event = EventConsumer::new(256).map_err(|_| "event ring")?;
        Ok((caps, extended, mem, pages, layout, command, event))
    })();
    let (caps, extended, mem, pages, layout, command, event) = match preparation {
        Ok(v) => v,
        Err(e) => return Err((dev, e)),
    };
    let mut d = Usb {
        pci: dev,
        regs,
        bar,
        caps,
        extended,
        mem,
        dma,
        pages,
        starts,
        sentinel: None,
        layout,
        command,
        event,
        devices: core::array::from_fn(|_| None),
        attempted: [false; 16],
        resets: [0; 16],
        tries: [0; 16],
        boot_only: [false; 16],
        states: Default::default(),
        shown: String::new(),
        strikes: [0; 16],
        waiting: [false; 16],
        replay: None,
        generation: 1, // Ring identity 1 belongs to the command ring; devices start at 2.
        offline: false,
        // A fixture fires once per boot, except the one that exhausts the restarts.
        fault_fired: starts > 1 && !fault("dma-loop"),
        enumeration_end: None,
        rejected: false,
        detail: None,
        again: false,
        enumerating_slot: None,
    };
    let activated = (|| {
        d.store64(
            d.layout.dcbaa().address,
            d.layout.dcbaa_entry(0).map_err(|_| "DCBAA")?,
        )?;
        if let Some(array) = d.layout.scratchpad_array() {
            for (i, page) in d.layout.scratchpads().enumerate() {
                d.store64(array.address + i as u64 * 8, page.address)?;
            }
        }
        let bytes = d.layout.erst_entry();
        d.copy_to_dma(d.layout.erst().address, &bytes)?;
        let op = d.op();
        let rt = d.rt();
        write(d.regs, d.bar, op + 0x38, d.layout.slots().count() as u32)?;
        write64(d.regs, d.bar, op + 0x30, d.layout.dcbaa().address)?;
        write64(
            d.regs,
            d.bar,
            op + 0x18,
            d.layout.command_ring().address | 1,
        )?;
        write(d.regs, d.bar, rt, 0)?;
        write(d.regs, d.bar, rt + 8, 1)?;
        write64(d.regs, d.bar, rt + 0x18, d.layout.event_ring().address)?;
        compiler_fence(Ordering::Release);
        d.change(0, 0, true)?;
        // SAFETY: reset acknowledged; initialized owned DMA, polling service and
        // validated pointers precede enabling QEMU bus mastering. A confined controller
        // reaches only the pages just mapped.
        unsafe { d.pci.enable_master() }.map_err(|_| "bus master")?;
        // QEMU fetches ERST synchronously on ERSTBA-high, even while halted.
        // Enable DMA only after the owned table is ready, before that fetch.
        write64(d.regs, d.bar, rt + 0x10, d.layout.erst().address)?;
        write(d.regs, d.bar, op, 1)?;
        wait_bit(d.regs, d.bar, op + 4, 1, 0)?;
        d.cmd(Command::NoOp)?;
        log!(
            "usb: controller running slots={} pages={}",
            d.layout.slots().count(),
            d.mem.bytes() / PAGE
        );
        Ok(())
    })();
    match activated {
        Ok(()) => Ok(d),
        Err(e) => {
            d.fail(e);
            Err((d.pci, e))
        }
    }
}

impl Usb {
    /// The last error's detail in brackets, once.
    fn detail(&mut self) -> String {
        let detail = self.detail.take();
        detail.map_or(String::new(), |d| format!(" ({d})"))
    }
    /// Shows all ports in one card, when something changed: the desk has room for three cards,
    /// so a card for each event would push out the one that matters.
    fn show(&mut self) {
        let ports = self.states.iter().enumerate();
        let list: Vec<String> = ports
            .filter(|(_, state)| !state.is_empty())
            .map(|(i, state)| format!("{} {state}", i + 1))
            .collect();
        let text = list.join("; ");
        if text != self.shown {
            if !text.is_empty() {
                tell(&text);
            }
            self.shown = text;
        }
    }
    fn reject(&mut self, reason: &'static str) -> &'static str {
        self.rejected = true;
        reason
    }
    fn disable_slot(&mut self, slot: u8) -> Result<()> {
        self.cmd(Command::DisableSlot { slot })?;
        self.store64(self.layout.dcbaa().address + u64::from(slot) * 8, 0)?;
        self.change(slot, 0, false)
    }
    /// Maps or unmaps a part of `slot` (`Pages::change`) in the controller's domain. The caller
    /// maps before the controller learns of the pages, and unmaps after it completed or
    /// cancelled every use of them.
    fn change(&mut self, slot: u8, part: u8, add: bool) -> Result<()> {
        let next = self
            .pages
            .change(slot, part, add)
            .map_err(|_| "DMA page state")?;
        if let Some(dma) = &self.dma {
            let changed = next.live() ^ self.pages.live();
            let list: Vec<u64> = (0..next.count())
                .filter(|i| changed >> i & 1 != 0)
                .map(|i| self.mem.phys() + (i * PAGE) as u64)
                .collect();
            for part in list.chunks(iommu_probe::COMMAND_PAGES) {
                if add {
                    dma.map(part)?;
                } else {
                    dma.release(part)?;
                }
            }
        }
        self.pages = next;
        Ok(())
    }
    /// After [`Usb::fail`]: revokes every page of a confined controller and starts it again,
    /// at most `STARTS` times per boot. An error leaves USB off: without a domain nothing proves
    /// that the controller stopped using its pages, which stay in quarantine.
    fn restart(self: Box<Self>) -> Result<Box<Self>> {
        let Usb {
            pci,
            regs,
            bar,
            mem,
            dma,
            starts,
            strikes,
            ..
        } = *self;
        let dma = dma.ok_or("no IOMMU domain")?;
        let pages: Vec<u64> = (0..mem.bytes() / PAGE)
            .map(|i| mem.phys() + (i * PAGE) as u64)
            .collect();
        let mut stopped = reset(regs, bar).map(|_| ());
        for part in pages.chunks(iommu_probe::COMMAND_PAGES) {
            // The leaves are gone even when the controller had faulted before.
            let r = dma.release(part);
            stopped = stopped.and(r.or_else(|e| {
                if e == iommu_probe::FAULTED {
                    Ok(())
                } else {
                    Err(e)
                }
            }));
        }
        if let Err(e) = stopped {
            log!("usb: not restarted: {e}; DMA quarantined");
            return Err(e);
        }
        log!("usb: DMA revoked pages={}", pages.len());
        DMA_FAULT.store(false, Ordering::Relaxed);
        // SAFETY: the reset above cancelled every transfer, and the domain no longer maps the
        // pages, with the invalidation completed: both returned without an error.
        unsafe { mem.free() };
        if starts >= STARTS {
            log!("usb: not restarted: {starts} starts");
            return Err("too many starts");
        }
        log!("usb: restart {starts}");
        begin(pci, regs, bar, Some(dma), starts + 1, strikes)
    }
    /// Logs whether the page a `dma` fixture aimed at still holds its pattern.
    fn check_sentinel(&mut self) {
        if let Some(s) = self.sentinel.take() {
            let intact = iommu_probe::page_intact(s);
            log!("usb: sentinel intact={intact:?}");
        }
    }
    fn acknowledge_port(&self, port: u8, status: u32) -> Result<()> {
        // PORTSC: preserve PP; acknowledge only observed CSC/PEC/PRC. Never echo
        // PED (RW1C), reset or unrelated change bits from a register snapshot.
        let changes = status & ((1 << 17) | (1 << 18) | (1 << 21));
        if changes != 0 {
            write(
                self.regs,
                self.bar,
                self.port_offset(port),
                (status & (1 << 9)) | changes,
            )?;
        }
        Ok(())
    }
    fn op(&self) -> usize {
        self.caps.registers().operational.start as usize
    }
    fn rt(&self) -> usize {
        self.caps.registers().runtime.start as usize + 0x20
    }
    fn bounce(&self) -> u64 {
        self.mem.phys() + (self.mem.bytes() - PAGE) as u64
    }
    fn dma_ptr(&self, address: u64, size: usize) -> Result<*mut u8> {
        if address < self.mem.phys()
            || address
                .checked_add(size as u64)
                .is_none_or(|e| e > self.mem.phys() + self.mem.bytes() as u64)
        {
            return Err("DMA range");
        }
        Ok(address as *mut u8)
    }
    fn copy_to_dma(&self, address: u64, bytes: &[u8]) -> Result<()> {
        let p = self.dma_ptr(address, bytes.len())?;
        // SAFETY: owned DMA extent, not concurrently writable by the controller
        // for these CPU-owned inputs. Byte stores do not expose a published TRB.
        for (i, byte) in bytes.iter().enumerate() {
            unsafe {
                p.add(i).write_volatile(*byte);
            }
        }
        Ok(())
    }
    fn store64(&self, address: u64, value: u64) -> Result<()> {
        self.copy_to_dma(address, &value.to_le_bytes())
    }
    fn store32(&self, address: u64, value: u32) -> Result<()> {
        self.copy_to_dma(address, &value.to_le_bytes())
    }
    fn clear_page(&self, address: u64) -> Result<()> {
        self.copy_to_dma(address, &[0; PAGE])
    }
    fn snapshot(&self, address: u64, size: usize) -> Result<Vec<u8>> {
        let p = self.dma_ptr(address, size)?;
        let mut data = Vec::new();
        data.try_reserve_exact(size)
            .map_err(|_| "snapshot allocation")?;
        // SAFETY: caller consumed the matching completion/acquire barrier; this
        // bounded copy never aliases the controller memory as a Rust reference.
        for i in 0..size {
            data.push(unsafe { p.add(i).read_volatile() });
        }
        Ok(data)
    }
    fn fail(&mut self, error: &str) {
        self.offline = true;
        for pipe in self.devices.iter_mut().flatten().flat_map(|d| &mut d.pipes) {
            pipe.detach();
        }
        let _ = self.pci.disable_master();
        self.check_sentinel();
        log!(
            "usb: offline reason={error}; quarantine={} pages",
            self.mem.bytes() / PAGE
        );
    }
    fn event(&mut self) -> Result<Option<Event>> {
        if let Some(event) = self.replay.take() {
            return Ok(Some(event));
        }
        let address = self.layout.event_ring().address + self.event.index() as u64 * 16;
        let p = self.dma_ptr(address, 16)?;
        // SAFETY: aligned event entry inside owned DMA, only device writes it.
        let control = unsafe { p.add(12).cast::<u32>().read_volatile() };
        if (control & 1 != 0) != self.event.cycle() {
            return Ok(None);
        }
        compiler_fence(Ordering::Acquire);
        let bytes = self.snapshot(address, 16)?;
        let mut trb = Trb::decode(&bytes).map_err(|_| "event decode")?;
        // Malformed-event fixtures rewrite the first transfer event of an enumeration:
        // an unowned pointer, slot 9, DCI 3, a Device Notification type, or a success
        // code with a nonzero residual.
        let injecting = self.enumeration_end.is_some() && !self.fault_fired;
        if injecting && trb.kind() == 32 {
            let fields = match FAULT {
                Some("event-pointer") => Some((0xdead_0000, trb.status, trb.control)),
                Some("event-slot") => Some((
                    trb.parameter,
                    trb.status,
                    trb.control & !(255 << 24) | 9 << 24,
                )),
                Some("event-dci") => Some((
                    trb.parameter,
                    trb.status,
                    trb.control & !(31 << 16) | 3 << 16,
                )),
                Some("event-type") => Some((
                    trb.parameter,
                    trb.status,
                    trb.control & !(63 << 10) | 38 << 10,
                )),
                Some("event-residual") => Some((trb.parameter, trb.status | 5, trb.control)),
                _ => None,
            };
            if let Some((parameter, status, control)) = fields {
                self.fault_fired = true;
                trb = Trb {
                    parameter,
                    status,
                    control,
                };
                log!("usb: injected {}", FAULT.unwrap_or(""));
            }
        }
        let event = self.event.consume(trb).map_err(|_| "event type")?;
        if injecting && fault("event-duplicate") && matches!(event, Some(Event::Command { .. })) {
            self.fault_fired = true;
            self.replay = event;
            log!("usb: injected event-duplicate");
        }
        write64(
            self.regs,
            self.bar,
            self.rt() + 0x18,
            (self.layout.event_ring().address + self.event.index() as u64 * 16) | 8,
        )?;
        Ok(event)
    }
    fn health(&self) -> Result<()> {
        if self.offline {
            return Err("offline");
        }
        if self.enumeration_end.is_some_and(|end| timer::hpet() >= end) {
            return Err("enumeration timeout");
        }
        if let Some(dma) = &self.dma
            && (DMA_FAULT.load(Ordering::Relaxed) || dma.faulted())
        {
            return Err("DMA fault");
        }
        if read(self.regs, self.bar, self.op() + 4)? & (1 | (1 << 2) | (1 << 12)) != 0 {
            return Err("controller fault");
        }
        Ok(())
    }
    fn cmd(&mut self, command: Command) -> Result<u8> {
        self.health()?;
        let before = self.command.entries().to_vec();
        let trb = command.trb().map_err(|_| "command fields")?;
        let ticket = self.command.push(&[trb]).map_err(|_| "command full")?;
        let pointer = self
            .command
            .completion_pointer(ticket)
            .map_err(|_| "command ticket")?;
        self.publish(
            self.layout.command_ring().address,
            &before,
            self.command.entries(),
            pointer,
        )?;
        write(
            self.regs,
            self.bar,
            self.caps.registers().doorbells.start as usize,
            0,
        )?;
        let mut deadline = Deadline::new();
        loop {
            if let Some(event) = self.event()? {
                match event {
                    Event::Command {
                        pointer: p,
                        code,
                        slot,
                    } if p == pointer => {
                        if (fault("command-timeout") || fault("hpet-frozen")) && !self.fault_fired {
                            self.fault_fired = true;
                            log!("usb: injected {}", FAULT.unwrap_or(""));
                        } else {
                            self.command
                                .retire(ticket, p)
                                .map_err(|_| "command retirement")?;
                            if code != 1 {
                                log!("usb: command failed code={code}");
                                self.detail = Some(format!("command {} code {code}", trb.kind()));
                                self.again = code == 4;
                                // Matched, retired command: these are device/resource
                                // refusals, not a lost command or controller failure.
                                if slot == (trb.control >> 24) as u8
                                    && matches!((trb.kind(), code), (9, 9) | (11, 4) | (12, 8))
                                {
                                    return Err(self.reject("command refused"));
                                }
                                return Err("command completion");
                            }
                            if trb.kind() == 9 {
                                if slot == 0
                                    || usize::from(slot) > self.layout.slots().count()
                                    || self.devices[usize::from(slot) - 1].is_some()
                                {
                                    return Err("enabled slot identity");
                                }
                            } else if slot != (trb.control >> 24) as u8 {
                                return Err("command slot identity");
                            }
                            return Ok(slot);
                        }
                    }
                    Event::Port { port, .. } if port > 0 && port <= self.caps.max_ports() => {}
                    Event::Transfer {
                        pointer,
                        residual,
                        code,
                        endpoint,
                        slot,
                    } if self.hid_event(slot, endpoint, pointer, code, residual)? => {}
                    _ => return Err("unexpected command event"),
                }
            }
            self.health()?;
            deadline.check()?;
        }
    }
    // Publish only changed, CPU-owned entries; keep the first entry's cycle
    // hidden until every other entry/Link is ready, then doorbell outside.
    fn publish(&self, base: u64, before: &[Trb], after: &[Trb], first: u64) -> Result<()> {
        for (i, (old, new)) in before.iter().zip(after).enumerate() {
            if old != new {
                let address = base + i as u64 * 16;
                let value = if address == first {
                    new.with_cycle(!new.cycle())
                } else {
                    *new
                };
                self.copy_to_dma(address, &value.encode())?;
            }
        }
        compiler_fence(Ordering::Release);
        let index = ((first - base) / 16) as usize;
        let p = self.dma_ptr(first + 12, 4)?;
        // SAFETY: aligned control DWORD inside the first unpublished owned TRB.
        unsafe {
            p.cast::<u32>().write_volatile(after[index].control);
        }
        compiler_fence(Ordering::Release);
        Ok(())
    }
    fn control(&mut self, device: &mut Device, setup: Setup) -> Result<Vec<u8>> {
        self.health()?;
        // The one place that sends a device a request (#809).
        if !admission::allowed(&setup) {
            return Err(self.reject("request not allowed"));
        }
        let length = usize::from(setup.length);
        self.clear_page(self.bounce())?;
        self.change(device.slot, CONTROL, true)?;
        let mut address = self.bounce();
        // The controller already used the buffer, for the 8-byte read that comes first.
        if fault("dma-stale") && !self.fault_fired && length > 8 {
            self.fault_fired = true;
            iommu_probe::poison(address, PAGE)?;
            if let Some(dma) = &self.dma {
                dma.release(&[address])?;
            }
            log!("usb: injected transfer to stale page={address:#x}");
            self.sentinel = Some(address);
        }
        if (fault("dma") || fault("dma-loop")) && !self.fault_fired && length != 0 {
            self.fault_fired = true;
            let page = dma::alloc(Owner::Xhci, 1).map_err(|_| "sentinel page")?;
            iommu_probe::poison(page.phys(), PAGE)?;
            address = page.phys();
            log!("usb: injected transfer to unmapped page={address:#x}");
            // Dropping the region keeps the page out of use for the boot.
            self.sentinel = Some(address);
        }
        let data = if length == 0 {
            None
        } else {
            Some(DataBuffer {
                address,
                length: setup.length,
                direction: if setup.request_type & 0x80 != 0 {
                    Direction::In
                } else {
                    Direction::Out
                },
            })
        };
        let td = ControlTransfer::new(setup, data).map_err(|_| "control fields")?;
        let before = device.ring.entries().to_vec();
        let ticket = device.ring.push(td.trbs()).map_err(|_| "transfer full")?;
        let last = device
            .ring
            .completion_pointer(ticket)
            .map_err(|_| "transfer ticket")?;
        // Determine stage pointers in ring order, skipping Link. Only one TD is pending.
        let mut stages = [0u64; 3];
        let mut n = 0;
        for (i, (old, new)) in before.iter().zip(device.ring.entries()).enumerate() {
            if old != new && new.kind() != 6 {
                stages[n] = self
                    .layout
                    .slots()
                    .find(|s| s.number == device.slot)
                    .ok_or("slot layout")?
                    .ep0_ring
                    .address
                    + i as u64 * 16;
                n += 1;
            }
        }
        let base = self
            .layout
            .slots()
            .find(|s| s.number == device.slot)
            .ok_or("slot layout")?
            .ep0_ring
            .address;
        let first = stages[..n]
            .iter()
            .copied()
            .find(|p| device.ring.entries()[((*p - base) / 16) as usize].kind() == 2)
            .ok_or("setup stage")?;
        self.publish(base, &before, device.ring.entries(), first)?;
        if fault("mute") && device.port == 7 {
            // Without its doorbell the transfer never completes, as with a device that
            // answers nothing for ever.
            log!("usb: injected mute device port={}", device.port);
        } else {
            write(
                self.regs,
                self.bar,
                self.caps.registers().doorbells.start as usize + usize::from(device.slot) * 4,
                1,
            )?;
        }
        if fault("disconnect") && !self.fault_fired {
            // QEMU has already queued this completion; the runner unplugs the device
            // while it is unconsumed. Bounded at ten seconds, like enumeration.
            self.fault_fired = true;
            log!("usb: holding control transfer port={}", device.port);
            for _ in 0..1000 {
                if read(self.regs, self.bar, self.port_offset(device.port))? & 1 == 0 {
                    break;
                }
                pause(10);
            }
        }
        let mut deadline = Deadline::new();
        let mut actual = length;
        let mut shortened = false;
        loop {
            if read(self.regs, self.bar, self.port_offset(device.port))? & 1 == 0 {
                return Err("disconnect during transfer");
            }
            if let Some(event) = self.event()? {
                match event {
                    Event::Transfer {
                        pointer,
                        residual,
                        code,
                        endpoint,
                        slot,
                    } if slot == device.slot && endpoint == 1 && stages[..n].contains(&pointer) => {
                        let code = if (fault("transfer-once") && !self.fault_fired)
                            || (fault("transfer-always") && device.port == 5)
                        {
                            self.fault_fired = true;
                            log!("usb: injected {}", FAULT.unwrap_or(""));
                            4 // a USB transaction error
                        } else {
                            code
                        };
                        if code == 13
                            && !shortened
                            && pointer != last
                            && residual as usize <= length
                            && device.ring.entries()[((pointer - base) / 16) as usize].kind() == 3
                        {
                            actual = length - residual as usize;
                            shortened = true;
                        } else if code == 1 && pointer == last && residual == 0 {
                            device
                                .ring
                                .retire(ticket, last)
                                .map_err(|_| "transfer retirement")?;
                            let data = self.snapshot(self.bounce(), actual)?;
                            self.change(device.slot, CONTROL, false)?;
                            return Ok(data);
                        } else {
                            log!("usb: transfer failed code={code} residual={residual}");
                            self.detail = Some(format!("code {code}"));
                            self.again = code == 4;
                            // Babble, USB transaction error and STALL halt this pipe.
                            // Disable Slot will cancel it; its ring is never reused
                            // before that command acknowledges cancellation.
                            let stage_length =
                                device.ring.entries()[((pointer - base) / 16) as usize].status
                                    & 0x1ffff;
                            if matches!(code, 3 | 4 | 6) && residual <= stage_length {
                                return Err(self.reject("transfer completion"));
                            }
                            return Err("transfer completion");
                        }
                    }
                    Event::Port { port, .. } if port > 0 && port <= self.caps.max_ports() => {}
                    Event::Transfer {
                        pointer,
                        residual,
                        code,
                        endpoint,
                        slot,
                    } if self.hid_event(slot, endpoint, pointer, code, residual)? => {}
                    _ => return Err("unexpected transfer event"),
                }
            }
            self.health()?;
            deadline.check()?;
        }
    }
    fn port_offset(&self, port: u8) -> usize {
        self.caps.registers().ports.start as usize + (usize::from(port) - 1) * 16
    }
    fn ports(&mut self) -> Result<()> {
        // Only an error of this scan may show its detail.
        self.detail = None;
        self.health()?;
        // Drain idle port changes before scanning; no outstanding transfer here.
        for _ in 0..256 {
            match self.event()? {
                None => break,
                Some(Event::Port { port, .. }) if port > 0 && port <= self.caps.max_ports() => {}
                Some(Event::Transfer {
                    pointer,
                    residual,
                    code,
                    endpoint,
                    slot,
                }) if self.hid_event(slot, endpoint, pointer, code, residual)? => {}
                _ => return Err("unexpected idle event"),
            }
        }
        // A device whose HID pipe failed is removed and its port enumerated afresh, up to
        // `HID_RESETS` times in a row; then the port waits for a status change, so a device
        // that keeps failing does not stall the modern scheduler at each scan.
        while let Some(index) = self
            .devices
            .iter()
            .position(|d| d.as_ref().is_some_and(|d| d.failed))
        {
            let device = self.remove(index)?;
            log!(
                "usb: hid reset port={} generation={}",
                device.port,
                device.generation
            );
            let i = usize::from(device.port) - 1;
            self.resets[i] = self.resets[i].saturating_add(1);
            if self.resets[i] < HID_RESETS {
                self.attempted[i] = false;
            } else {
                log!("usb: hid given up port={} until it changes", device.port);
                self.states[i].push_str(", given up");
            }
        }
        for port in 1..=self.caps.max_ports() {
            let status = read(self.regs, self.bar, self.port_offset(port))?;
            let connected = status & 1 != 0;
            let changed = status & (1 << 17) != 0;
            self.acknowledge_port(port, status)?;
            // CSC can record a disconnect/reconnect even when CCS is already 1.
            if !connected || changed {
                if let Some(index) = self
                    .devices
                    .iter()
                    .position(|d| d.as_ref().is_some_and(|d| d.port == port))
                {
                    let device = self.remove(index)?;
                    log!("usb: removed port={port} generation={}", device.generation);
                    // No transfer is pending in this service point. Disable Slot
                    // completion cancels QEMU endpoint schedules; idle events are
                    // drained before another connection is admitted.
                }
                // Another device, unless this is the first look since a start: the reset makes
                // every port report a change, and a port may read disconnected for a moment. So a
                // device replaced during a restart keeps the strikes until it is plugged in again.
                if self.attempted[usize::from(port) - 1] {
                    self.strikes[usize::from(port) - 1] = 0;
                }
                self.attempted[usize::from(port) - 1] = false;
                self.resets[usize::from(port) - 1] = 0;
                self.tries[usize::from(port) - 1] = 0;
                self.boot_only[usize::from(port) - 1] = false;
                self.states[usize::from(port) - 1].clear();
                // A new connection is a fresh attempt; an old slot-limit wait must not
                // re-enumerate it after a later removal.
                self.waiting[usize::from(port) - 1] = false;
            }
            if connected && !self.attempted[usize::from(port) - 1] {
                if self.strikes[usize::from(port) - 1] >= STRIKES {
                    self.attempted[usize::from(port) - 1] = true;
                    log!("usb: skipped port={port}, it stopped the controller {STRIKES} times");
                    self.states[usize::from(port) - 1] = "skipped, stopped USB twice".into();
                    continue;
                }
                if fault("reconnect-window") && !self.fault_fired {
                    // PR187-F13: the runner replaces the device after CSC was acknowledged
                    // and before this sampled state is used. Bounded at ten seconds.
                    self.fault_fired = true;
                    log!("usb: holding after CSC port={port}");
                    let mut gone = false;
                    for _ in 0..1000 {
                        let now = read(self.regs, self.bar, self.port_offset(port))? & 1 != 0;
                        if gone && now {
                            break;
                        }
                        gone |= !now;
                        pause(10);
                    }
                }
                self.attempted[usize::from(port) - 1] = true;
                self.rejected = false;
                self.detail = None;
                self.again = false;
                self.enumerating_slot = None;
                self.enumeration_end = Some(timer::hpet_after(10_000_000));
                let result = self.enumerate(port);
                self.enumeration_end = None;
                let slot = self.enumerating_slot.take();
                if let Err(reason) = result {
                    let settled = if !self.rejected || self.command.used() != 0 {
                        Err(reason)
                    } else {
                        self.health()
                            .and_then(|()| slot.map_or(Ok(()), |s| self.disable_slot(s)))
                    };
                    if let Err(e) = settled {
                        // No device can cause a DMA fault, so its port is not to blame.
                        if e != iommu_probe::FAULTED {
                            self.strikes[usize::from(port) - 1] += 1;
                        }
                        let detail = self.detail();
                        self.detail = Some(format!("port {port}{detail}"));
                        return Err(e);
                    }
                    // Keep attempted set until a disconnect/CSC or, after a slot-limit
                    // refusal, the next removal; no retry loop.
                    self.waiting[usize::from(port) - 1] = reason == "slot limit";
                    self.check_sentinel();
                    log!("usb: rejected port={port} reason={reason}");
                    let detail = self.detail();
                    let tries = &mut self.tries[usize::from(port) - 1];
                    if self.again && *tries + 1 < HID_RESETS {
                        *tries += 1;
                        self.attempted[usize::from(port) - 1] = false;
                        log!("usb: trying again port={port}");
                    } else {
                        self.states[usize::from(port) - 1] = match reason {
                            // Every PC has USB 3 ports; their devices are not for input.
                            "unsupported port protocol" => String::new(),
                            "no boot keyboard or mouse" => "other".into(),
                            _ => format!("{reason}{detail}"),
                        };
                    }
                    if matches!(FAULT, Some("isolation" | "capacity")) {
                        self.probe_retained()?;
                    }
                }
            }
        }
        self.show();
        Ok(())
    }
    fn enumerate(&mut self, port: u8) -> Result<()> {
        let copy = self.extended.clone();
        let discovery = discover(&self.caps, &copy)?;
        let off = self.port_offset(port);
        // Check the protocol before issuing a USB2 reset; speed is resolved only
        // from the post-reset PORTSC snapshot below.
        if discovery.usb2(port).is_err() {
            return Err(self.reject("unsupported port protocol"));
        }
        // QEMU's Enable Slot allocator uses its hardware slot count rather than
        // CONFIG.MaxSlotsEn. Enforce our own enabled-slot budget before submitting.
        if self.devices[..self.layout.slots().count()]
            .iter()
            .all(Option::is_some)
        {
            return Err(self.reject("slot limit"));
        }
        // No firmware left after admission; preserve PP only, reset the USB2 port.
        pause(100);
        let mut io = Registers {
            regs: self.regs,
            bar: self.bar,
            deadline: Deadline::new(),
        };
        let (reason, status) = match port::reset(&mut io, off as u64) {
            Ok(status) => ("", status),
            Err(Fail::Io(e)) => return Err(e),
            // CSC stays set, so the next scan tries a replacement device.
            Err(Fail::Gone(status)) => ("device left during reset", status),
            Err(Fail::Slow(status)) => ("port reset has no end", status),
            Err(Fail::Disabled(status)) => ("port stays disabled", status),
        };
        if !reason.is_empty() {
            self.detail = Some(format!("{status:#x}"));
            return Err(self.reject(reason));
        }
        self.acknowledge_port(port, status)?;
        // The device's recovery from the reset (USB 2.0 section 7.1.7.5).
        pause(10);
        let speed_id = ((status >> 10) & 15) as u8;
        let speed = discovery
            .usb2_speed(port, speed_id)
            .map_err(|_| self.reject("unsupported port speed"))?;
        let slot = self.cmd(Command::EnableSlot { slot_type: 0 })?;
        self.enumerating_slot = Some(slot);
        let slot_layout = *self
            .layout
            .slots()
            .find(|s| s.number == slot)
            .ok_or("slot limit")?;
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or("generation exhausted")?;
        self.clear_page(slot_layout.input_context.address)?;
        self.clear_page(slot_layout.device_context.address)?;
        self.clear_page(slot_layout.ep0_ring.address)?;
        self.change(slot, 0, true)?;
        self.store64(
            self.layout.dcbaa().address + u64::from(slot) * 8,
            slot_layout.device_context.address,
        )?;
        let ctx = match self.caps.context_size() {
            ContextSize::Bytes32 => 32,
            ContextSize::Bytes64 => 64,
        };
        let input = slot_layout.input_context.address;
        self.store32(input + 4, 3)?;
        self.store32(input + ctx, (u32::from(speed_id) << 20) | (1 << 27))?;
        self.store32(input + ctx + 4, u32::from(port) << 16)?;
        let packet = if speed == Speed::High { 64 } else { 8 };
        self.store32(input + ctx * 2 + 4, (packet << 16) | (4 << 3) | (3 << 1))?;
        self.store64(input + ctx * 2 + 8, slot_layout.ep0_ring.address | 1)?;
        self.store32(input + ctx * 2 + 16, 8)?;
        let context =
            InputContext::new(input, self.caps.context_size()).map_err(|_| "input context")?;
        self.cmd(Command::AddressDevice {
            slot,
            context,
            block_set_address: false,
        })?;
        // The device's time to take its address (USB 2.0 section 9.2.6.3).
        pause(2);
        let mut device = Device {
            slot,
            port,
            generation: self.generation,
            ring: ProducerRing::new(
                self.generation,
                slot_layout.ep0_ring.address,
                256,
                RingKind::Transfer,
            )
            .map_err(|_| "EP0 ring")?,
            pipes: Vec::new(),
            removing: false,
            failed: false,
        };
        let request = |value, length| Setup {
            request_type: 0x80,
            request: 6,
            value,
            index: 0,
            length,
        };
        let initial = self.control(&mut device, request(0x100, 8))?;
        let packet = descriptor::ep0_packet(&initial, speed)
            .map_err(|_| self.reject("initial device descriptor"))?;
        if speed == Speed::Full && packet != 8 {
            self.store32(input + 4, 2)?;
            self.store32(
                input + ctx * 2 + 4,
                (u32::from(packet) << 16) | (4 << 3) | (3 << 1),
            )?;
            self.cmd(Command::EvaluateContext { slot, context })?;
        }
        let mut data = self.control(&mut device, request(0x100, 18))?;
        if FAULT == Some("descriptor-zero") && !self.fault_fired {
            self.fault_fired = true;
            *data.first_mut().ok_or("empty device descriptor")? = 0;
            log!("usb: injected descriptor-zero");
        }
        let desc = descriptor::device(&data, speed)
            .map_err(|_| self.reject("device descriptor rejected"))?;
        if (FAULT == Some("stall") || (FAULT == Some("isolation") && port == 7))
            && !self.fault_fired
        {
            self.fault_fired = true;
            log!("usb: requesting unsupported descriptor to exercise STALL");
            self.control(&mut device, request(0xff00, 8))?;
            return Err("STALL fixture unexpectedly succeeded");
        }
        if fault("vendor") && port == 7 {
            log!("usb: sending a vendor request");
            self.control(&mut device, class([0x40, 1, 0, 0, 0, 0, 0, 0]))?;
            return Err("vendor fixture unexpectedly succeeded");
        }
        let header = self.control(&mut device, request(0x200, 9))?;
        if header.len() != 9 {
            return Err(self.reject("configuration header"));
        }
        let total = u16::from_le_bytes([header[2], header[3]]);
        if !(9..=4096).contains(&total) {
            return Err(self.reject("configuration length"));
        }
        let data = self.control(&mut device, request(0x200, total))?;
        let config = descriptor::configuration(&data, speed)
            .map_err(|_| self.reject("configuration rejected"))?;
        // A device without a boot keyboard or mouse is never configured, so it stays as the
        // port reset left it (#809).
        let boots: Vec<hid::Boot> = hid::boot_interfaces(&config).collect();
        if boots.is_empty() {
            return Err(self.reject("no boot keyboard or mouse"));
        }
        // Configure the endpoints of those interfaces without consuming HID reports.
        self.clear_page(input)?;
        let mut mask = 1u32;
        let mut highest = 1;
        let mut count = 0;
        let mut rings = [(0u8, 0u64, 0u8); 7];
        for ep in boots.iter().map(|b| b.endpoint) {
            let dci = klib::usb::transfer::interrupt_dci(ep.address)
                .map_err(|_| self.reject("endpoint direction"))?;
            if count >= 7 {
                return Err(self.reject("endpoint count"));
            }
            let ring = self.mem.phys()
                + ((self.layout.pages() + (usize::from(slot) - 1) * 7 + count) * PAGE) as u64;
            self.clear_page(ring)?;
            let link = Trb {
                parameter: ring,
                status: 0,
                control: 6 << 10 | 2,
            };
            self.copy_to_dma(ring + (RING_TRBS as u64 - 1) * 16, &link.encode())?;
            let part = u8::try_from(count + 1).map_err(|_| "endpoint count")?;
            self.change(slot, part, true)?;
            rings[count] = (ep.address, ring, dci);
            mask |= 1 << dci;
            highest = highest.max(dci);
            let interval = if speed == Speed::High {
                ep.interval - 1
            } else {
                (7 - ep.interval.leading_zeros() as u8) + 3
            };
            let ec = input + (u64::from(dci) + 1) * ctx;
            self.store32(ec, u32::from(interval) << 16)?;
            self.store32(
                ec + 4,
                (u32::from(ep.packet_size) << 16) | (7 << 3) | (3 << 1),
            )?;
            self.store64(ec + 8, ring | 1)?;
            self.store32(
                ec + 16,
                (u32::from(ep.packet_size) << 16) | u32::from(ep.packet_size),
            )?;
            count += 1;
        }
        self.store32(input + 4, mask)?;
        self.store32(
            input + ctx,
            (u32::from(speed_id) << 20) | (u32::from(highest) << 27),
        )?;
        self.store32(input + ctx + 4, u32::from(port) << 16)?;
        self.cmd(Command::ConfigureEndpoint { slot, context })?;
        self.control(
            &mut device,
            Setup {
                request_type: 0,
                request: 9,
                value: u16::from(config.value),
                index: 0,
                length: 0,
            },
        )?;
        // HID 1.11 7.2.6 and 7.2.4: a keyboard reports in boot format and only on change. A
        // mouse does so by itself and may refuse SET_IDLE, which only keyboards must accept. It
        // reports in its own format, because some do so after SET_PROTOCOL(boot) too.
        device
            .pipes
            .try_reserve_exact(boots.len())
            .map_err(|_| "pipe allocation")?;
        for boot in boots {
            let mut mouse = None;
            if boot.kind == hid::Kind::Mouse {
                if !self.boot_only[usize::from(port) - 1] {
                    let own = self.own_format(&mut device, &boot);
                    // A refusal halts EP0, so the next attempt uses the boot format. After a
                    // transaction error it asks again.
                    if own.is_err() && self.rejected && !self.again {
                        self.boot_only[usize::from(port) - 1] = true;
                        self.again = true;
                    }
                    mouse = own?;
                }
                log!("usb: mouse port={port} own format={}", mouse.is_some());
            }
            if mouse.is_none() {
                let set = hid::set_protocol(boot.interface, true);
                self.control(&mut device, class(set))?;
            }
            if boot.kind == hid::Kind::Keyboard {
                self.control(&mut device, class(hid::set_idle(boot.interface, 0)))?;
            }
            let &(_, base, dci) = rings[..count]
                .iter()
                .find(|r| r.0 == boot.endpoint.address)
                .ok_or("HID endpoint ring")?;
            let ring = ProducerRing::new(
                self.generation | u64::from(dci) << 56,
                base,
                RING_TRBS,
                RingKind::Transfer,
            )
            .map_err(|_| "interrupt ring")?;
            device.pipes.push(Pipe {
                kind: boot.kind,
                mouse: mouse.unwrap_or(Mouse::BOOT),
                address: boot.endpoint.address,
                dci,
                packet: boot.endpoint.packet_size,
                base,
                ring,
                pending: None,
                user: 0,
                source: 0,
                live: false,
                buttons: false,
                heard: false,
            });
        }
        log!(
            "usb: ready port={port} slot={slot} generation={} vid={:04x} pid={:04x} endpoints={count}",
            device.generation,
            desc.vendor,
            desc.product
        );
        for i in 0..device.pipes.len() {
            let pipe = &mut device.pipes[i];
            if pipe.kind == hid::Kind::Keyboard && !modern() {
                let Some(user) = kbd::usb_attach() else {
                    log!("usb: hid keyboard port={port} refused, no keyboard queue");
                    continue;
                };
                pipe.user = user;
            }
            if modern() {
                pipe.source = input::attach(pipe.kind, pipe.mouse);
            }
            pipe.live = true;
            if let Err(e) = self.submit(slot, pipe) {
                // The controller goes offline; release the queues attached so far.
                device.pipes.iter_mut().for_each(Pipe::detach);
                return Err(e);
            }
            log!("usb: hid {:?} port={port} dci={}", pipe.kind, pipe.dci);
            self.states[usize::from(port) - 1] = format!("{:?} ready", pipe.kind);
            self.tries[usize::from(port) - 1] = 0;
        }
        self.devices[usize::from(slot) - 1] = Some(device);
        Ok(())
    }
    /// Has a mouse report in its own format; `None` when its descriptor names no usable one.
    fn own_format(&mut self, device: &mut Device, boot: &hid::Boot) -> Result<Option<Mouse>> {
        let mut get = hid::get_report_descriptor(boot.interface, boot.descriptor);
        if fault("mouse-stall") {
            log!("usb: injected mouse-stall");
            get = [0x80, 6, 0, 0xff, 0, 0, 8, 0];
        }
        let data = self.control(device, class(get))?;
        let mouse = Mouse::parse(&data, boot.endpoint.packet_size);
        if mouse.is_some() {
            let set = hid::set_protocol(boot.interface, false);
            self.control(device, class(set))?;
        }
        Ok(mouse)
    }
    /// Queues one interrupt-IN transfer for a report and rings the endpoint's doorbell.
    fn submit(&self, slot: u8, pipe: &mut Pipe) -> Result<()> {
        let buffer = DataBuffer {
            address: pipe.base + REPORT,
            length: pipe.packet,
            direction: Direction::In,
        };
        let trb =
            interrupt_in(pipe.address, pipe.packet, buffer).map_err(|_| "interrupt fields")?;
        let before = pipe.ring.entries().to_vec();
        let ticket = pipe.ring.push(&[trb]).map_err(|_| "interrupt ring full")?;
        let pointer = pipe
            .ring
            .completion_pointer(ticket)
            .map_err(|_| "interrupt ticket")?;
        pipe.pending = Some((ticket, pointer));
        self.publish(pipe.base, &before, pipe.ring.entries(), pointer)?;
        write(
            self.regs,
            self.bar,
            self.caps.registers().doorbells.start as usize + usize::from(slot) * 4,
            u32::from(pipe.dci),
        )
    }
    /// A transfer event for a HID pipe: its report goes to `kbd` or `ms` and the next
    /// transfer is queued. False when no pending HID transfer owns the event.
    fn hid_event(
        &mut self,
        slot: u8,
        dci: u8,
        pointer: u64,
        code: u8,
        residual: u32,
    ) -> Result<bool> {
        let Some(index) = self.devices.iter().position(|d| {
            d.as_ref().is_some_and(|d| {
                d.slot == slot && d.pipes.iter().any(|p| p.dci == dci && p.pending.is_some())
            })
        }) else {
            return Ok(false);
        };
        let mut device = self.devices[index].take().ok_or("missing slot")?;
        let result = self.hid_complete(&mut device, dci, pointer, code, residual);
        self.devices[index] = Some(device);
        result.map(|()| true)
    }
    /// Releases what a device holds, disables its slot and returns it.
    fn remove(&mut self, index: usize) -> Result<Device> {
        let device = self.devices[index].as_mut().ok_or("missing slot")?;
        device.removing = true;
        device.pipes.iter_mut().for_each(Pipe::detach);
        let slot = device.slot;
        self.disable_slot(slot)?;
        // A freed slot lets each port refused at the slot budget try once more.
        for (attempted, waiting) in self.attempted.iter_mut().zip(&mut self.waiting) {
            *attempted &= !core::mem::take(waiting);
        }
        self.devices[index].take().ok_or("missing slot")
    }
    fn hid_complete(
        &mut self,
        device: &mut Device,
        dci: u8,
        pointer: u64,
        code: u8,
        residual: u32,
    ) -> Result<()> {
        let pipe = device
            .pipes
            .iter_mut()
            .find(|p| p.dci == dci)
            .ok_or("HID pipe")?;
        let (ticket, expected) = pipe.pending.take().ok_or("idle HID pipe")?;
        if pointer != expected {
            return Err("interrupt event pointer");
        }
        pipe.ring
            .retire(ticket, pointer)
            .map_err(|_| "interrupt retirement")?;
        let code = if FAULT == Some("hid-error")
            && pipe.kind == hid::Kind::Keyboard
            && !self.fault_fired
        {
            self.fault_fired = true;
            log!("usb: injected hid-error");
            4 // a USB transaction error
        } else {
            code
        };
        if !matches!(code, 1 | 13) || residual > u32::from(pipe.packet) {
            // The endpoint halted. Its held keys and buttons are released now; the
            // next scan disables the slot and enumerates the port again.
            log!(
                "usb: hid failed port={} code={code} residual={residual}",
                device.port
            );
            pipe.detach();
            device.failed = true;
            self.states[usize::from(device.port) - 1] = format!("report code {code}");
            return Ok(());
        }
        let report = self.snapshot(
            pipe.base + REPORT,
            usize::from(pipe.packet) - residual as usize,
        )?;
        if !device.removing && pipe.live {
            self.resets[usize::from(device.port) - 1] = 0;
            if !core::mem::replace(&mut pipe.heard, true) {
                self.states[usize::from(device.port) - 1] = format!("{:?} in use", pipe.kind);
            }
            pipe.deliver(&report);
            self.submit(device.slot, pipe)?;
        }
        Ok(())
    }
    fn probe_retained(&mut self) -> Result<()> {
        // Development fixture only: prove both accepted devices still complete
        // control requests after rejecting a device, without consuming HID.
        for i in 0..SLOTS {
            if let Some(mut device) = self.devices[i].take() {
                let status = self.control(
                    &mut device,
                    Setup {
                        request_type: 0x80,
                        request: 0,
                        value: 0,
                        index: 0,
                        length: 2,
                    },
                )?;
                if status.len() != 2 {
                    return Err("retained device status");
                }
                log!("usb: retained port={} responsive", device.port);
                self.devices[i] = Some(device);
            }
        }
        Ok(())
    }
}
