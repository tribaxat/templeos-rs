//! Protected processes of the modern profile (AD6 and AD7, issues #38 to #40,
//! docs/AD6-Process-Contract.md): the profile's boot, the application loader (I62), the system
//! calls, fault containment, cancellation, and a round-robin scheduler on the boot stack that
//! runs another process when one blocks, yields, ends or uses up its 10 ms slice of local APIC
//! timer ticks.
//!
//! Interrupts are on in ring 3 and during calls. Handlers during calls never touch process
//! state, and one core runs, so only one flow touches it at a time. The state lives in
//! `K`; a reference to it (`state`) is never used across `ring3::switch`. A process switches out
//! holding no owned value and no channel reservation, so an ended one's kernel stack is dropped
//! without unwinding.
use crate::cpu::ring3::{self, SysFrame};
use crate::paging::user::{self as vm, Space};
use crate::{boot, cpu, log, serial};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use desktop::settings;
use klib::chan::Chans;
use klib::handle::{self, Entry, Kind, Table};
use klib::policy::Confine;
use klib::sys::*;
use klib::{app, dsk, elf, procs, syslog, uaccess};
use x86_64::instructions::interrupts;

mod calls;
mod device;
mod files;
pub(crate) mod input;
mod mem;
mod net;
mod prefs;
mod sched;
mod service;
mod sound;
mod storage;
pub(crate) mod window;
mod workspace;

use calls::*;
use device::*;
use files::*;
use mem::*;
use net::*;
use prefs::*;
use sched::*;
pub use sched::{tick, user_fault};

/// Processes, ended ones included until their record is freed.
const MAX_PROCS: usize = 32;
const _: () = assert!(MAX_PROCS == procs::LIST_MAX);
const _: () = assert!(MAX_PROCS <= vm::KSTACK_SLOTS);
/// Where the loader places every image: each process has its own address space (I62).
const BASE: u64 = 0x0000_0080_0010_0000;
/// The window `map_anon` places regions in: PML4 entry 2, apart from the image and the stack.
const ANON: u64 = 0x0000_0100_0000_0000;
const ANON_END: u64 = ANON + (1 << 39);
const PAGE: u64 = 4096;
/// The start block: the last user page. The 64 KiB stack lies below it, one unmapped guard page
/// below that.
const BLOCK: u64 = uaccess::END - PAGE;
const STACK: u64 = 0x1_0000;
/// Lines of `/Modern/Run.TXT`.
const MAX_IMAGES: usize = 16;
/// The fixed session supervisor started when no `/Modern/Run.TXT` is read (GUI24, I106).
const SESSION: &str = "/Modern/Session.ELF";
/// Times a boot starts the session supervisor again; a supervisor that always ends at once
/// would otherwise take the CPU from every process for good.
const RESTARTS: u32 = 8;
/// Bytes of the stack images are loaded on.
const LOAD_STACK: usize = 0x1_0000;
/// Timer ticks of 1 ms a process runs before the next runnable one gets the CPU.
const SLICE: u32 = 10;
/// The file service's directory on drive C (AD7): every name lies directly in it.
const FILES_DIR: &[u8] = b"C:/Modern/Files/";
/// Files open at once, all processes together. A read handle holds no content (X1).
const FILES: usize = 16;
/// Bytes of an `ImageFile` window: an application of ordinary size is read in one piece.
const WIN: usize = 256 << 10;
/// Bytes the write buffers of all open files hold together at most: two whole files.
const WRITE_MAX: usize = 2 * FILE_MAX;
/// Diagnostics one process may report: the host's AD2 decoder keeps 4,096 events a run.
const DIAGS: u32 = 64;

/// An open file of the service: its path on drive C, what was written, or where the file
/// lies and the read position. A file opened to write reaches the disk only when its handle
/// is closed (`handle_close`); a read reads only the blocks it needs (X1).
struct File {
    path: Vec<u8>,
    data: Vec<u8>,
    /// A read handle: the file's run at the open, which every read checks.
    run: Option<dsk::Run>,
    pos: u64,
}

/// An image to load: a line of `/Modern/Run.TXT`, read whole from the RAM disk at boot, or an
/// installed application's file on drive C, read a window at a time (X1).
enum Elf {
    Mem(Vec<u8>),
    File(ImageFile),
}

impl elf::Src for Elf {
    fn size(&self) -> u64 {
        match self {
            Elf::Mem(v) => v.len() as u64,
            Elf::File(f) => elf::Src::size(f),
        }
    }

    fn read(&mut self, off: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        match self {
            Elf::Mem(v) => elf::Src::read(&mut &v[..], off, buf),
            Elf::File(f) => elf::Src::read(f, off, buf),
        }
    }
}

/// A file of drive C read by offset through a window of `WIN` bytes, never whole once larger.
/// It lives within the one system call that opened it, during which nothing else writes drive
/// C (interrupts are off and the call does not switch processes), so its run, found at the
/// open, stays the file's and each window is read straight from the run without a lookup.
/// Its reads use `disk_on`: a reader runs on the load stack.
struct ImageFile {
    run: dsk::Run,
    win: Vec<u8>,
    at: u64,
}

impl ImageFile {
    /// The file at `path`, at most `max` bytes (`E_LIMIT`); `E_NOENT` when there is none.
    fn open(path: &[u8], max: usize) -> Result<ImageFile, i64> {
        let run = file_run(path)?;
        if run.size as u64 > max as u64 {
            return Err(E_LIMIT);
        }
        Ok(ImageFile {
            run,
            win: Vec::new(),
            at: 0,
        })
    }
}

impl elf::Src for ImageFile {
    fn size(&self) -> u64 {
        self.run.size as u64
    }

    fn read(&mut self, off: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        let mut done = 0;
        while done < buf.len() {
            let at = off + done as u64;
            if !(self.at..self.at + self.win.len() as u64).contains(&at) {
                let start = at - at % WIN as u64;
                let n = (self.run.size as u64).saturating_sub(start).min(WIN as u64);
                self.win.clear();
                if n == 0 || self.win.try_reserve_exact(n as usize).is_err() {
                    return Err("image unreadable");
                }
                self.win.resize(n as usize, 0);
                let (run, win) = (self.run, &mut self.win);
                // SAFETY: `disk_on`'s context; the run is the file's (see the type).
                let now = disk_on(|cx| unsafe { dsk::run_read(cx, b'C', run, start, win) });
                if now.is_err() {
                    self.win.clear();
                    return Err("image changed or unreadable");
                }
                self.at = start;
            }
            let i = (at - self.at) as usize;
            let n = (self.win.len() - i).min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&self.win[i..i + n]);
            done += n;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Wait {
    Send(u32),
    Recv(u32),
    Proc(usize),
    /// A window's event queue (GUI11), by its desk slot.
    Window(u32),
    /// The launcher's queue, for the supervisor's `shell_take` (#508).
    Launch,
    /// `handle_wait`: the first `n` of the process's `waits`.
    Any(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Runnable,
    Blocked(Wait),
    Ended,
}

struct Proc {
    pid: u32,
    state: State,
    /// `None` once the scheduler has freed it after the end.
    space: Option<Space>,
    ktop: u64,
    /// The kernel stack pointer while switched out.
    ksp: u64,
    handles: Table,
    /// The terminal record code once ended.
    code: i64,
    /// Process handles that name it.
    refs: u32,
    /// Its `map_anon` regions as (address, pages), in address order.
    anon: Vec<(u64, u64)>,
    /// Diagnostics it reported.
    diags: u32,
    /// What a `handle_wait` in progress watches (`Wait::Any`).
    waits: [Wait; WAIT_MAX],
    /// When that `handle_wait` gives up, in milliseconds since the profile started
    /// (`WAIT_TIMEOUT`, GUI27); `u64::MAX` for never.
    until: u64,
    /// The slot and pid of the process that started it with `app_launch`: it ends with that one.
    launcher: Option<(usize, u32)>,
    /// Only the fixed image panel and its image Agent resolve Agent from the slot.
    image_agent: bool,
    /// The workspace it is confined to (AD16, I75); None when unconfined. Set at its start.
    confine: Option<Confine>,
    /// Its application's name (`Img::name`).
    name: Vec<u8>,
    notifications: desktop::win::NoticeRate,
    /// The pid of the process that started it; 0 for the supervisor (GUI26).
    parent: u32,
    /// Timer ticks of 1 ms in ring 3 and system calls.
    ms: u64,
    /// It may end others with `process_end`: the supervisor, or a process it granted
    /// `procs::GRANT_END`.
    may_end: bool,
    may_write_settings: bool,
    /// Started from an installed application (AD8), so its windows carry its pin's name (GUI56).
    installed: bool,
    /// It may ask for a device grant: the supervisor granted it `GRANT_DEVICE` (AD22).
    may_drive: bool,
}

impl Proc {
    /// Whether input or the timer can wake it: it is blocked in a `handle_wait` that names a
    /// window or has a time limit (GUI27), or in `shell_take` (#508).
    fn waits_input(&self) -> bool {
        match self.state {
            State::Blocked(Wait::Launch) => true,
            State::Blocked(Wait::Any(n)) => {
                self.until != u64::MAX
                    || self.waits[..n]
                        .iter()
                        .any(|w| matches!(w, Wait::Window(_) | Wait::Launch))
            }
            _ => false,
        }
    }
}

/// A line of `/Modern/Run.TXT`: the image and its arguments, each ending in NUL.
struct Img {
    elf: Elf,
    args: Vec<u8>,
    argc: u32,
    /// The application's name, its windows' first title (GUI1): the installed name, else the
    /// image file's name without directory and extension.
    name: Vec<u8>,
    /// The module `elf`, the runtime, is started for (AD26.3), as an open file to read.
    module: Option<File>,
}

struct Kernel {
    settings: settings::Settings,
    display_disk: Option<desktop::display::DisplayDisk>,
    next_display: Option<desktop::display::Request>,
    procs: [Option<Box<Proc>>; MAX_PROCS],
    chans: Chans,
    files: [Option<File>; FILES],
    next_pid: u32,
    images: Vec<Img>,
    current: usize,
    /// The scheduler's stack pointer while a process runs.
    sched_sp: u64,
    /// The top of the stack images are loaded on (`load`).
    load_top: u64,
    /// Ticks left in the running process's slice.
    slice: u32,
    /// Start of the current on-CPU part of a call, consumed before any switch or return.
    call: Option<u64>,
    /// Calls whose ticks used up the slice, so the process went to the end of the round.
    call_preempts: u64,
    /// The one `tcp_connect` connection's relay (AD13, docs/AD13-TLS.md); klib::net holds
    /// one TCP connection.
    relay: Option<klib::net::Relay>,
    /// The pid whose `dns_resolve` owns the stack's one query (AD13, #54).
    dns: Option<u32>,
    /// The supervisor's pid: 1, or the last restart's.
    sup_pid: u32,
    /// Restarts left when the supervisor is the fixed session (I106); `None` for `Run.TXT`'s,
    /// which ends a test run and is never restarted.
    restarts: Option<u32>,
    /// The HPET when the profile started, and all processes' CPU ticks (GUI26).
    t0: i64,
    busy: u64,
    /// The AD22 device grant: its holder and DMA buffers.
    grant: DeviceGrant,
    /// The NVMe driver process and its block channel (#767).
    blk: storage::Driver,
    /// The USB input process and the devices it serves (#761).
    input: input::Driver,
}

static mut K: Option<Kernel> = None;

/// The system log's ring (AD25, I113): the process records `log_read` copies. Apart from `K`,
/// since the first supervisor starts before `K` is set.
static mut SYSLOG: syslog::Log = syslog::Log::new();

/// Logs `text` and keeps it in the system log as a record of process `pid`, named `name`.
fn note(pid: u32, kind: u8, name: &[u8], text: &str) {
    log!("{text}");
    // SAFETY: as in `state`: one core, no interrupt handler, no reference kept.
    unsafe {
        (&raw mut SYSLOG)
            .as_mut_unchecked()
            .push(pid, kind, name, text.as_bytes())
    };
}

/// The kernel state.
fn state() -> &'static mut Kernel {
    // SAFETY: `run` sets it before any process exists; one core runs this code, no interrupt
    // handler reaches it (I107), and no caller keeps the reference across a switch, so no two
    // references are used at once.
    match unsafe { (&raw mut K).as_mut().and_then(Option::as_mut) } {
        Some(k) => k,
        None => cpu::halt(),
    }
}

fn cur(k: &mut Kernel) -> &mut Proc {
    match k.procs[k.current].as_deref_mut() {
        Some(p) => p,
        None => cpu::halt(), // a process runs only from a filled slot
    }
}

/// A refusal before any process ran: logged, reported as `code` and halted.
fn refuse(code: &str, why: &str) -> ! {
    log!("modern profile refused: {why}");
    serial::event("diagnostic", &["error", code, "modern profile refused"]);
    cpu::halt()
}

/// The CPUID check of the contract: SMEP, SMAP, NX and `syscall`, after the leaves exist.
fn check_cpu() {
    use core::arch::x86_64::{__cpuid, __cpuid_count};
    let (basic, ext) = (__cpuid(0).eax, __cpuid(0x8000_0000).eax);
    let b7 = if basic >= 7 {
        __cpuid_count(7, 0).ebx
    } else {
        0
    };
    let e1 = if ext >= 0x8000_0001 {
        __cpuid(0x8000_0001).edx
    } else {
        0
    };
    // Static reasons: this runs before `mem::init`, so the refusal must not allocate (#332).
    let bits = [
        ("CPU lacks SMEP", b7 >> 7 & 1),
        ("CPU lacks SMAP", b7 >> 20 & 1),
        ("CPU lacks NX", e1 >> 20 & 1),
        ("CPU lacks syscall", e1 >> 11 & 1),
    ];
    log!(
        "modern CPU: SMEP {} SMAP {} NX {} syscall {}",
        bits[0].1,
        bits[1].1,
        bits[2].1,
        bits[3].1
    );
    if let Some((why, _)) = bits.iter().find(|b| b.1 == 0) {
        refuse("profile.cpu", why);
    }
}

/// The images to start: in a development build (`dev-guest-events`) with `/Modern/Run.TXT`,
/// its images, one per line, a path and then its arguments separated by spaces; the first is
/// the supervisor, which must pass the loader's check here. The others are checked when
/// spawned, so a malformed one costs only its spawn (S11). Otherwise use the selected
/// session supervisor the kernel restarts when it ends (GUI24, I106); the bool says
/// which.
fn images(supervisor: &str) -> (Vec<Img>, bool) {
    let list = if cfg!(dev_guest_events) {
        crate::ramdisk::read(b"/Modern/Run.TXT")
    } else {
        None
    };
    let Some(list) = list else {
        let Some(elf) = crate::ramdisk::read(supervisor.as_bytes()) else {
            refuse(
                "profile.modern",
                &format!("{supervisor} is missing; nothing runs"),
            );
        };
        if let Err(e) = elf::check_app(&elf[..]) {
            refuse("profile.modern", &format!("{supervisor}: {e}"));
        }
        let img = Img {
            elf: Elf::Mem(elf),
            args: Vec::new(),
            argc: 0,
            name: b"Session".to_vec(),
            module: None,
        };
        let mut images = alloc::vec![img];
        // Fixed indices for I120. Never shift a later image into a missing one's slot.
        // Live.ELF shares the volume but only serves its desktop packages. Leave
        // the first-use slots empty, just as on a volume without those images.
        // Settings (5, GUI29) is the only image the supervisor grants the settings right.
        for name in ["Agent", "AgentPanel", "wasi", "build", "Settings"] {
            let bytes = if supervisor == SESSION {
                crate::ramdisk::read(format!("/Modern/{name}.ELF").as_bytes()).unwrap_or_default()
            } else {
                Vec::new()
            };
            let panel = name == "AgentPanel";
            images.push(Img {
                elf: Elf::Mem(bytes),
                name: name.as_bytes().to_vec(),
                args: if panel {
                    // Fixed panel only. Run.TXT splits whitespace, app_spawn
                    // rejects ':' in paths, app_launch appends at least a cwd.
                    b"session\0capture: modal-v1\0".to_vec()
                } else {
                    Vec::new()
                },
                argc: if panel { 2 } else { 0 },
                module: None,
            });
        }
        return (images, true);
    };
    let mut out = Vec::new();
    for line in list.split(|&c| c == b'\n') {
        let mut words = line
            .split(u8::is_ascii_whitespace)
            .filter(|w| !w.is_empty());
        let Some(path) = words.next() else { continue };
        let name = core::str::from_utf8(path).unwrap_or("?");
        if out.len() == MAX_IMAGES {
            refuse("profile.modern", "/Modern/Run.TXT lists over 16 images");
        }
        let Some(elf) = crate::ramdisk::read(path) else {
            refuse("profile.modern", &format!("{name} cannot be read"));
        };
        if out.is_empty()
            && let Err(e) = elf::check_app(&elf[..])
        {
            refuse("profile.modern", &format!("{name}: {e}"));
        }
        let (mut args, mut argc) = (Vec::new(), 0);
        for w in words {
            args.extend_from_slice(w);
            args.push(0);
            argc += 1;
        }
        if args.len() > ARGS_MAX {
            refuse(
                "profile.modern",
                &format!("{name}: arguments over {ARGS_MAX} bytes"),
            );
        }
        let file = path.rsplit(|&c| c == b'/').next().unwrap_or(path);
        out.push(Img {
            elf: Elf::Mem(elf),
            args,
            argc,
            name: file.split(|&c| c == b'.').next().unwrap_or(file).to_vec(),
            module: None,
        });
    }
    if out.is_empty() {
        refuse("profile.modern", "/Modern/Run.TXT lists no image");
    }
    (out, false)
}

/// UTC seconds for syscall 34, with paced retries while the RTC is busy.
fn clock_time() -> Option<u64> {
    crate::timer::modern_time()
}

/// The local APIC and its 1,000 Hz timer at vector 0x20 (I13), the 8259s masked, the PS/2
/// keyboard and mouse routed at `kbd::PS2_ROUTES` when the FADT reports an i8042 (GUI12, I107),
/// and the other local interrupt sources masked. Interrupts are taken in ring 3 and during calls;
/// this runs before `ring3::init` loads the IDT that handles them, which is safe only because IF
/// stays clear until the first entry to ring 3.
fn start_timer(boot: &boot::BootInfo, top: u64) -> Result<(), &'static str> {
    let tables = crate::acpi::read(boot, top)?;
    let i8042 = !tables.fadt.is_some_and(|f| !f.i8042);
    let ps2: &[(u8, u8)] = if i8042 { &crate::kbd::PS2_ROUTES } else { &[] };
    crate::apic::init(&tables.madt, top, ps2)?;
    crate::apic::mask_lvts();
    crate::timer::init(tables.hpet?, top)?;
    // The window service's i8042 set-up times out with the HPET.
    window::init(i8042, boot.live);
    Ok(())
}

/// The modern profile from the boot (I54): checks the CPU, switches to its own page tables,
/// starts the timer, mounts the RAM disk to read the fixtures, loads its GDT, IDT and `syscall`
/// entry, starts the supervisor and schedules. No HolyC runs.
pub fn run(mut boot: boot::BootInfo) -> ! {
    check_cpu();
    // A `KERNEL_NVME=qemu` build mounts QEMU's NVMe disk as drive C, the file service's store
    // (AD7); its DMA pages leave the memory map before the frame pool and the heap take theirs.
    if (crate::nvme::INSTALL
        || crate::net::ENABLED
        || crate::usb::admitted_build()
        || crate::hda::grant::enabled()
        || crate::rtl8139::enabled())
        && let Err(e) = crate::dma::init(&mut boot)
    {
        refuse("profile.modern", e);
    }
    let top = vm::init(&mut boot).unwrap_or_else(|e| refuse("profile.modern", e));
    let (lo, hi) = crate::mem::image();
    log!("modern: page tables active, SMEP and SMAP on; kernel image {lo:#x}..{hi:#x}");
    if let Err(e) = crate::mem::init(&boot) {
        refuse("profile.modern", e);
    }
    if let Err(e) = start_timer(&boot, top) {
        refuse("profile.modern", e);
    }
    crate::task::init(); // the RAM disk's file functions name the running task
    match boot.image.take().map(crate::ramdisk::init) {
        Some(Ok(())) => {}
        _ => refuse("profile.modern", "no RAM disk"),
    }
    if crate::iommu_probe::CONFINED {
        // #760, #761: storage and USB need their own domain here; without the unit they are
        // refused.
        let _ = crate::iommu_probe::share(&boot, top, true, crate::pci::last_requester());
    }
    if boot.live {
        // SAFETY: B is mounted, no process runs and no disk controller has been attached.
        if unsafe { dsk::live_drive(&crate::ramdisk::cx()) }.is_err() {
            refuse("profile.modern", "cannot create live RAM drive C");
        }
        log!("modern: live RAM drive C");
        workspace::LIVE_C.store(true, core::sync::atomic::Ordering::Relaxed);
        crate::install::set_source(boot.install, true);
        // BARs must be mapped before processes exist. Leave DMA disabled and
        // defer controller initialization until the installer asks for a list.
        crate::nvme::attach(&boot);
    } else if crate::nvme::INSTALL {
        // Polled with HPET deadlines, so interrupts may stay off; the journal of drive C is
        // replayed before it is mounted (I59). Without a disk the file service answers `E_IO`.
        crate::nvme::attach(&boot);
        // A driver process build (#767) mounts drive C once its driver serves, below.
        if !storage::enabled(boot.live) {
            crate::nvme::start();
        }
    }
    // A `KERNEL_NET=qemu` build: the scheduler runs the NIC's steps between slices (AD13).
    crate::net::attach(&boot);
    // A `KERNEL_HDA=qemu KERNEL_IOMMU=qemu` debug build: HD Audio behind VT-d for a driver
    // process (AD22); the controller stays reset until a grant.
    crate::hda::grant::attach(&boot, top);
    // A `KERNEL_NIC=qemu KERNEL_IOMMU=qemu` debug build: QEMU's RTL8139C+ behind VT-d for a
    // driver process (AD24); the kernel has no driver for it.
    crate::rtl8139::attach(&boot, top);
    if crate::usb::admitted_build() {
        crate::usb::attach(&boot); // QEMU's xHCI keyboards and mice reach the desk (GUI41)
        crate::usb::modern_start();
    }
    let supervisor = if boot.live {
        "/Modern/Live.ELF"
    } else {
        SESSION
    };
    let (images, session) = images(supervisor);
    ring3::init();
    // SAFETY: no process exists yet; this is the only write.
    unsafe {
        (&raw mut K).write(Some(Kernel {
            settings: settings::Settings::default(),
            display_disk: boot.display_disk,
            next_display: None,
            procs: Default::default(),
            chans: Chans::default(),
            files: Default::default(),
            next_pid: 1,
            images,
            current: 0,
            sched_sp: 0,
            load_top: alloc::vec![0u8; LOAD_STACK].leak().as_ptr_range().end as u64,
            slice: SLICE,
            call: None,
            call_preempts: 0,
            relay: None,
            dns: None,
            sup_pid: 1,
            restarts: session.then_some(RESTARTS),
            t0: crate::timer::hpet(),
            busy: 0,
            grant: DeviceGrant::new(),
            blk: storage::Driver::default(),
            input: input::Driver::default(),
        }))
    };
    if session {
        window::set_wallpaper();
    }
    log_counts("start");
    // #767: the driver process is not counted; it ends before the end's counts. Drive C and
    // the SDK volume mount only once it said hello, before anything reads them.
    if let Some(h) = storage::start(state(), boot.live) {
        crate::nvme::mount_served(h, storage::io);
        if !storage::reap(state()) {
            refuse(
                "profile.modern",
                "the NVMe driver process ended during the mount",
            );
        }
        match crate::nvme::fault() {
            Some(f @ ("crash" | "hang" | "forge")) => storage::fixture(f),
            Some(f @ ("crash-data" | "crash-home")) => storage::arm(f),
            _ => {}
        }
    }
    workspace::refresh_apps();
    // SAFETY: disk holds the mounted drive lock through the bounded read.
    let saved_display = disk(|cx| unsafe { mounted_display(cx, false) })
        .ok()
        .flatten()
        .filter(|&r| crate::display::supported(r));
    state().next_display = saved_display;
    let mut s = settings::load(&read_file(settings::PATH, settings::FILE_MAX).unwrap_or_default());
    if let Ok(file) = read_file(settings::APPEARANCE, settings::FILE_MAX) {
        s.load_appearance(&file);
    }
    if let Ok(file) = read_file(settings::INPUT, settings::FILE_MAX) {
        s.load_input(&file);
    }
    if let Ok(file) = read_file(settings::KEYS, settings::FILE_MAX) {
        s.load_keys(&file);
    }
    window::apply_settings(&s, false);
    state().settings = s;
    // GUI56: pins and recent projects; a missing or invalid file gives none.
    let mut panel = desktop::pins::Panel::default();
    panel.load_pins(&read_file(desktop::pins::PINS, settings::FILE_MAX).unwrap_or_default());
    panel.load_recent(&read_file(desktop::pins::RECENT, settings::FILE_MAX).unwrap_or_default());
    window::set_panel(panel);
    let k = state();
    match load(k, 0, None, 0, [0; 4], vm::PROC_FRAMES) {
        Ok(p) => {
            if session {
                log!("modern: session supervisor {supervisor}");
            }
            k.procs[0] = Some(p)
        }
        Err(e) => refuse(
            "profile.modern",
            &format!("the supervisor cannot start: {e}"),
        ),
    }
    if session {
        sound::start(k);
    }
    serial::event("ready", &["modern"]);
    schedule()
}

/// What the oracle compares at the start and the end of a run.
fn log_counts(when: &str) {
    let k = state();
    let handles: usize = k.procs.iter().flatten().map(|p| p.handles.held()).sum();
    let (chans, queued) = k.chans.counts();
    let files = k.files.iter().flatten().count();
    log!(
        "modern counts {when}: free frames {} heap {} files {files} handles {handles} channels {chans} queued {queued}",
        vm::free_frames(),
        crate::mem::heap_used()
    );
}

/// The `syscall` handler: the number decides before any argument is read.
pub extern "sysv64" fn syscall(f: &mut SysFrame) {
    // The call takes interrupts, so PS/2 bytes arrive during a long one (GUI12, I107): a tick
    // here is only acknowledged and the PS/2 interrupt touches only the input ring, never the
    // kernel's state. `ring3::switch` turns them off; the return path needs them off.
    start_call();
    let a = [f.rdi, f.rsi, f.rdx, f.r10];
    let refused = storage::refuses(state(), f.rax) || input::refuses(state(), f.rax);
    let r = match f.rax {
        _ if refused => Err(E_RIGHTS), // a driver process's calls are few (#767, #761)
        EXIT => end(Cause::Exit(a[0] as u32)),
        DEBUG_WRITE => debug_write(a[0], a[1]),
        HANDLE_CLOSE => handle_close(a[0]),
        YIELD => {
            leave(State::Runnable);
            Ok(0)
        }
        CHANNEL_CREATE => channel_create(a[0]),
        CHANNEL_SEND => channel_send(a[0], a[1], a[2]),
        CHANNEL_RECV => channel_recv(a[0], a[1], a[2]),
        PROCESS_WAIT => process_wait(a[0]),
        PROCESS_CANCEL => process_cancel(a[0]),
        PROCESS_SPAWN => process_spawn(a[0], a[1], a[2]),
        PROCESS_SPAWN_GRANT => process_spawn_grant(a[0], a[1], a[2], a[3]),
        MAP_ANON => map_anon(a[0]),
        UNMAP => unmap(a[0], a[1]),
        FILE_OPEN => file_open(a[0], a[1], a[2], a[3]),
        FILE_READ => file_read(a[0], a[1], a[2]),
        FILE_WRITE => file_write(a[0], a[1], a[2]),
        FILE_READ_AT => file_read_at(a[0], a[1], a[2], a[3]),
        DIAGNOSE => diagnose(a[0], a[1]),
        PROJECT_CREATE => workspace::project_create(a[0], a[1]),
        CHECKPOINT => workspace::checkpoint(a[0], a[1]),
        RESTORE => workspace::restore(a[0], a[1], a[2]),
        APP_INSTALL => workspace::app_install(a[0], a[1], a[2], a[3]),
        APP_SPAWN => workspace::app_spawn(a[0], a[1], a[2], a[3]),
        APP_REMOVE => workspace::app_remove(a[0], a[1]),
        APP_LAUNCH => workspace::app_launch(a[0], a[1], a[2], a[3]),
        DIR_LIST => workspace::dir_list(a[0], a[1], a[2], a[3]),
        HANDLE_WAIT => handle_wait(a[0], a[1], a[2], a[3]),
        WINDOW_CREATE => window::create(a[0], a[1], a[2]),
        WINDOW_DRAW => window::draw(a[0], a[1], a[2], a[3]),
        WINDOW_EVENT => window::event(a[0], a[1]),
        CLIP_SET => window::clip_set(a[0], a[1]),
        CLIP_GET => window::clip_get(a[0], a[1]),
        SHELL_TAKE => window::shell_take(a[0], a[1], a[2]),
        SHELL_NOTICE => window::shell_notice(a[0], a[1]),
        NOTIFY => window::notify(a[0], a[1], a[2], a[3]),
        WINDOW_TITLE => window::title(a[0], a[1], a[2]),
        WINDOW_SET => window::set(a[0], a[1], a[2], a[3]),
        FILE_REMOVE => workspace::file_remove(a[0], a[1]),
        FILE_RENAME => workspace::file_rename(a[0], a[1], a[2], a[3]),
        FILES_WRITE => workspace::files_write(a[0], a[1]),
        FILE_CHANGE => workspace::file_change(a[0], a[1], a[2], a[3]),
        TCP_CONNECT => tcp_connect(a[0], a[1], a[2]),
        DNS_RESOLVE => dns_resolve(a[0], a[1], a[2]),
        PROCESS_LIST => process_list(a[0], a[1]),
        SYSTEM_TOTALS => system_totals(a[0], a[1]),
        PROCESS_END => process_end(a[0]),
        PROCESS_GRANT => process_grant(a[0], a[1]),
        LOG_READ => log_read(a[0], a[1], a[2]),
        APP_SOURCE => workspace::app_source(a[0], a[1], a[2], a[3]),
        APP_LIST => workspace::app_list(a[0], a[1]),
        SETTINGS_READ => settings_read(a[0], a[1], a[2], a[3]),
        APP_OPEN => workspace::app_open(a[0], a[1]),
        WORKSPACE => workspace::workspace(a[0], a[1], a[2], a[3]),
        SETTINGS_WRITE => settings_write(a[0], a[1]),
        APP_PREVIOUS => workspace::app_previous(a[0], a[1]),
        APP_EXPORT => workspace::app_export(a[0], a[1], a[2], a[3]),
        UPDATE_STAGE => update_stage(a[0], a[1], a[2]),
        BOOT_SLOT => boot_slot(a[0], a[1], a[2], a[3]),
        SYSTEM_INSTALL => system_install(a[0], a[1], a[2], a[3]),
        CLOCK_TIME => clock_time().map(|s| s as i64).ok_or(E_IO),
        DEVICE_GRANT => device_grant(a[0], a[1]),
        DMA_ALLOC => dma_alloc(a[0], a[1], a[2]),
        PCI_LIST => pci_list(a[0], a[1]),
        POWER => power(a[0]),
        _ => Err(E_NOSYS),
    };
    interrupts::disable();
    f.rax = r.unwrap_or_else(|e| e) as u64;
    let k = state();
    finish_call(k);
    if k.slice == 0 {
        k.call_preempts = k.call_preempts.saturating_add(1);
        leave(State::Runnable);
    }
}

/// Copies the user bytes at `user` into `buf`, once.
fn copy_in(user: u64, buf: &mut [u8]) -> Result<(), i64> {
    uaccess::check(user, buf.len() as u64)?;
    // SAFETY: `buf` is kernel memory of that length; the user side is in the user range, and a
    // fault there returns false.
    if buf.is_empty() || unsafe { ring3::copy(buf.as_mut_ptr(), user as *const u8, buf.len()) } {
        Ok(())
    } else {
        Err(E_FAULT)
    }
}

/// `E_FAULT` unless `user..user + len` is user memory the running process may write. Checked
/// before a call changes anything, so a refused output leaves no trace.
fn writable(k: &mut Kernel, user: u64, len: u64) -> Result<(), i64> {
    uaccess::check(user, len)?;
    match &cur(k).space {
        Some(s) if s.allows(user, len, true) => Ok(()),
        _ => Err(E_FAULT),
    }
}

/// Copies `data` to `user`, which `writable` accepted.
fn copy_out(user: u64, data: &[u8]) -> Result<(), i64> {
    // SAFETY: as in `copy_in`, the other way.
    if data.is_empty() || unsafe { ring3::copy(user as *mut u8, data.as_ptr(), data.len()) } {
        Ok(())
    } else {
        Err(E_FAULT)
    }
}

fn words(w: &[u64]) -> Vec<u8> {
    w.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// With only the AD6 supervisor left, the scheduler takes no ticks and no peer adds busy
/// time. Keep the test's locals off the stack of screen composition in `debug_write`.
#[cfg(dev_guest_events)]
fn cpu_yield_test() -> Result<(), i64> {
    for _ in 0..2 {
        let k = state();
        let start = k.call.ok_or(E_FAULT)?;
        let (busy, ms) = (k.busy, cur(k).ms);
        let until = crate::timer::hpet_after(20_000);
        while crate::timer::hpet() < until {}
        leave(State::Runnable);
        let k = state();
        let ticks = k.call.ok_or(E_FAULT)?.wrapping_sub(start);
        let (global, process) = (k.busy - busy, cur(k).ms - ms);
        log!(
            "cpu yield: ticks {ticks} busy {global} process {process} slice {}",
            k.slice
        );
    }
    Ok(())
}

/// GUI12 types during this call. AD6 compares the count before and after it (#513).
fn busy_test(ms: &str, preempts: u64) {
    let ms = ms.parse::<i64>().unwrap_or(0).clamp(0, 10_000);
    log!("busy: calls that used up the slice {preempts}");
    let end = crate::timer::hpet_after(ms * 1000);
    while crate::timer::hpet() < end {}
    let (n, dropped) = interrupts::without_interrupts(crate::kbd::modern_input);
    log!("busy: {n} input bytes waiting, {dropped} dropped");
}

fn debug_write(ptr: u64, len: u64) -> Result<i64, i64> {
    uaccess::check(ptr, len)?;
    let n = (len as usize).min(DEBUG_MAX);
    let mut buf = [0u8; DEBUG_MAX];
    copy_in(ptr, &mut buf[..n])?;
    for c in &mut buf[..n] {
        if !(0x20..=0x7E).contains(c) {
            *c = b'?';
        }
    }
    let text = core::str::from_utf8(&buf[..n]).unwrap_or("");
    let k = state();
    let supervisor = k.current == 0 && cur(k).pid == k.sup_pid;
    log!("proc {}: {text}", cur(k).pid);
    // Yield before allocating the command parser's Vec. A switch can abandon this stack.
    #[cfg(dev_guest_events)]
    if supervisor && text == "cpu yield" {
        cpu_yield_test()?;
        return Ok(n as i64);
    }
    // The supervisor's verdicts become AD2 test events, and its `counts <name>` logs the
    // kernel's counts for the oracle (S10); nobody else's do.
    if supervisor {
        match text.split(' ').collect::<Vec<_>>().as_slice() {
            ["test", name, verdict @ ("pass" | "fail")] => serial::event("test", &[name, verdict]),
            ["counts", name] => {
                log_counts(name);
                window::log_counts(name);
            }
            // AD11: a readiness the host waits for before it types, and the screen's hash.
            ["ready", stage] => serial::event("ready", &[stage]),
            // The deepest path a call composes on; the check covers every call and tick this
            // process took before it too (#752).
            ["screen"] => {
                window::screen();
                if cfg!(debug_assertions) {
                    use core::sync::atomic::{AtomicU64, Ordering};
                    static LOW: AtomicU64 = AtomicU64::new(u64::MAX);
                    // SAFETY: this call runs on the current process's stack, so its slot is mapped.
                    let left = unsafe { vm::kstack_unused(k.current) };
                    assert!(left >= vm::KSTACK_SPARE, "kernel stack: {left} bytes left");
                    // Only a new low is logged, so the last line is the run's margin.
                    if LOW.fetch_min(left, Ordering::Relaxed) > left {
                        log!("kernel stack: {left} bytes never used");
                    }
                }
            }
            // A self-IPI at vector 0x40, which arrives during this call (I107): the
            // test that a stray vector ends no process. `ipi` runs with interrupts off; the
            // vector arrives when they are back on.
            ["stray"] => x86_64::instructions::interrupts::without_interrupts(|| {
                crate::apic::ipi(0, 0x4_4040)
            }),
            ["busy", ms] => busy_test(ms, k.call_preempts),
            _ => {}
        }
    }
    Ok(n as i64)
}

/// `E_RIGHTS` unless the supervisor runs: only it spawns, installs and removes.
fn supervisor() -> Result<(), i64> {
    let k = state();
    if k.current != 0 || cur(k).pid != k.sup_pid {
        return Err(E_RIGHTS);
    }
    Ok(())
}

/// `E_RIGHTS` unless the running process may name the file service path `path` (which
/// `app::path` admitted), and change it with `change`: anything for an unconfined process, only
/// its workspace's files for a confined one (AD16, I75). Decided before any disk access.
fn allowed(path: &[u8], change: bool) -> Result<(), i64> {
    match &cur(state()).confine {
        Some(c) => c.path(path, change),
        None => Ok(()),
    }
}

/// `E_RIGHTS` for a confined process unless `dir_list` names its workspace; `None` is the
/// service's top level (AD16, I75).
fn listable(project: Option<&[u8]>) -> Result<(), i64> {
    match &cur(state()).confine {
        Some(c) => c.dir(project),
        None => Ok(()),
    }
}

/// `E_RIGHTS` for a confined process: the call reaches outside every workspace (AD16, I75).
fn unconfined() -> Result<(), i64> {
    match cur(state()).confine {
        Some(_) => Err(E_RIGHTS),
        None => Ok(()),
    }
}

/// Runs an AD19 call's disk work on the load stack, as `disk` does, under the disk lock.
fn on_load_stack<T>(f: impl FnOnce() -> Result<T, i64>) -> Result<T, i64> {
    let mut r = Err(E_IO);
    let top = state().load_top;
    // SAFETY: as in `disk`: the load stack is used by nothing else while this runs.
    unsafe { ring3::call_on(top, || r = crate::api::dsk::locked(f)) };
    r
}
