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
use klib::chan::Chans;
use klib::handle::{self, Entry, Kind, Table};
use klib::policy::Confine;
use klib::sys::*;
use klib::{app, dsk, elf, procs, settings, syslog, uaccess};
use x86_64::instructions::interrupts;

pub(crate) mod window;
mod workspace;

/// Processes, ended ones included until their record is freed.
const MAX_PROCS: usize = 32;
const _: () = assert!(MAX_PROCS == procs::LIST_MAX);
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
    notifications: klib::win::NoticeRate,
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
}

struct Kernel {
    settings: settings::Settings,
    display_disk: Option<klib::display::DisplayDisk>,
    next_display: Option<klib::display::Request>,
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
    if (crate::nvme::INSTALL || crate::net::ENABLED || crate::usb::admitted_build())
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
    if boot.live {
        // SAFETY: B is mounted, no process runs and no disk controller has been attached.
        if unsafe { dsk::live_drive(&crate::ramdisk::cx()) }.is_err() {
            refuse("profile.modern", "cannot create live RAM drive C");
        }
        log!("modern: live RAM drive C");
        crate::install::set_source(boot.install, true);
        // BARs must be mapped before processes exist. Leave DMA disabled and
        // defer controller initialization until the installer asks for a list.
        crate::nvme::attach(&boot);
    } else if crate::nvme::INSTALL {
        // Polled with HPET deadlines, so interrupts may stay off; the journal of drive C is
        // replayed before it is mounted (I59). Without a disk the file service answers `E_IO`.
        crate::nvme::attach(&boot);
        crate::nvme::start();
    }
    // A `KERNEL_NET=qemu` build: the scheduler runs the NIC's steps between slices (AD13).
    crate::net::attach(&boot);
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
        }))
    };
    log_counts("start");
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
    let mut panel = klib::pins::Panel::default();
    panel.load_pins(&read_file(klib::pins::PINS, settings::FILE_MAX).unwrap_or_default());
    panel.load_recent(&read_file(klib::pins::RECENT, settings::FILE_MAX).unwrap_or_default());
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

/// A new process `pid` from `img` (named `label` in the log) in slot `slot`, runnable, with
/// `handles` in its start block and at most `bound` frames.
fn new_proc(
    pid: u32,
    slot: usize,
    img: &mut Img,
    label: &str,
    handles: [u64; 4],
    bound: u64,
) -> Result<Box<Proc>, i64> {
    let table = Table::new(pid).ok_or(E_LIMIT)?;
    let Img {
        elf: img,
        args,
        argc,
        name,
    } = img;
    // Every rule is checked before anything is made for the process (S11).
    let info = elf::check_app(&mut *img).map_err(|e| {
        log!("proc load refused: {label}: {e}");
        E_INVAL
    })?;
    let block = StartBlock::new(pid, handles)
        .with_args(args, *argc)
        .ok_or(E_INVAL)?;
    let segs: Vec<_> = elf::segments(&mut *img).map_err(|_| E_INVAL)?.collect();
    // The image is laid out straight into the process's frames, never whole in the kernel heap
    // (X1): only the frame of each page, 0 for a gap, up to 32 KiB for 16 MiB.
    let mut pages: Vec<u64> = Vec::new();
    pages
        .try_reserve_exact(info.size.div_ceil(PAGE as usize))
        .map_err(|_| E_LIMIT)?;
    let mut space = Space::new(bound)?;
    let mut fill = |space: &mut Space| -> Result<(), i64> {
        for i in 0..info.size.div_ceil(PAGE as usize) as u64 {
            let (lo, hi) = (i * PAGE, (i + 1) * PAGE);
            let on = segs.iter().filter(|s| s.0 < hi && lo < s.0 + s.1);
            let (x, w) = on.fold((None, false), |(x, w), s| {
                (Some(x.unwrap_or(false) | s.2), w | s.3)
            });
            let Some(x) = x else {
                pages.push(0); // a gap between segments stays unmapped
                continue;
            };
            if x && w {
                return Err(E_INVAL); // W^X: no page is both
            }
            pages.push(space.map(BASE + lo, w, x)?);
        }
        // Every byte `load` puts lies in a segment, so in a mapped page; checked anyway.
        let put = |at: usize, b: &[u8]| -> Result<(), &'static str> {
            let mut done = 0;
            while done < b.len() {
                let a = at + done;
                let f = pages.get(a / PAGE as usize).copied().filter(|&f| f != 0);
                let (o, f) = (a % PAGE as usize, f.ok_or("write outside the segments")?);
                let n = (PAGE as usize - o).min(b.len() - done);
                // SAFETY: `f` is a fresh, identity-mapped, zeroed frame of this space and
                // `o + n` is at most 4 KiB.
                unsafe {
                    core::ptr::copy_nonoverlapping(b[done..].as_ptr(), (f as *mut u8).add(o), n)
                };
                done += n;
            }
            Ok(())
        };
        elf::load(&mut *img, BASE, put).map_err(|e| {
            log!("proc load refused: {label}: {e}");
            E_INVAL
        })?;
        for va in (BLOCK - STACK..BLOCK).step_by(PAGE as usize) {
            space.map(va, true, false)?;
        }
        let f = space.map(BLOCK, false, false)?;
        // SAFETY: as above; `with_args` keeps the block within its 4 KiB page.
        unsafe { core::ptr::copy_nonoverlapping(block.as_ptr(), f as *mut u8, block.len()) };
        Ok(())
    };
    let ktop = fill(&mut space).and_then(|()| vm::kstack(slot));
    let ktop = match ktop {
        Ok(t) => t,
        Err(e) => {
            log!("proc load refused: {label}: mapping failed with {e}");
            space.free();
            return Err(e);
        }
    };
    let ksp = ring3::first_stack(ktop, BASE + info.entry as u64, BLOCK - 8, BLOCK);
    Ok(Box::new(Proc {
        pid,
        state: State::Runnable,
        space: Some(space),
        ktop,
        ksp,
        handles: table,
        code: 0,
        refs: 0,
        anon: Vec::new(),
        diags: 0,
        waits: [Wait::Proc(0); WAIT_MAX],
        until: u64::MAX,
        launcher: None,
        image_agent: false,
        confine: None,
        name: name.clone(),
        notifications: Default::default(),
        parent: 0,
        ms: 0,
        may_end: slot == 0, // the supervisor's slot, also after a restart (GUI24)
        may_write_settings: false,
        installed: false,
    }))
}

fn started(p: &Proc, label: &str, bound: u64) {
    let pid = p.pid;
    let frames = p.space.as_ref().map_or(0, Space::frames);
    note(
        pid,
        syslog::START,
        &p.name,
        &format!("proc {pid} start: {label}, {frames} frames of {bound}"),
    );
    serial::event("diagnostic", &["info", "proc.start", &format!("{pid}")]);
}

/// `new_proc` on a stack of its own: checking an ELF image takes more than the 16 KiB process
/// stack in a debug build. The image is `app`, an installed application (AD8), or else image
/// `index` of `/Modern/Run.TXT`.
fn load(
    k: &mut Kernel,
    slot: usize,
    app: Option<&mut Img>,
    index: usize,
    handles: [u64; 4],
    bound: u64,
) -> Result<Box<Proc>, i64> {
    let mut made = Err(E_LIMIT);
    let (top, pid) = (k.load_top, k.next_pid);
    // Only app_spawn and the disk branch of app_launch pass a manifest-checked file.
    // The authenticated Agent also supplies an Img, but runs from boot memory.
    let installed = app
        .as_ref()
        .is_some_and(|img| matches!(img.elf, Elf::File(_)));
    let (img, label) = match app {
        Some(img) => (img, String::from("an installed app")),
        None => (&mut k.images[index], format!("image {index}")),
    };
    // SAFETY: the load stack is heap memory used by nothing else, and one load runs at a time:
    // interrupts are off and a load never switches processes.
    unsafe {
        ring3::call_on(top, || {
            made = new_proc(pid, slot, img, &label, handles, bound)
        })
    };
    if let Ok(p) = &mut made {
        p.installed = installed;
    }
    if slot == 0
        && let Ok(p) = &made
    {
        started(p, &label, bound);
        k.next_pid += 1;
    }
    made
}

fn runnable(k: &Kernel, s: usize) -> bool {
    let Some(p) = &k.procs[s] else { return false };
    match p.state {
        State::Runnable => true,
        State::Ended => false,
        State::Blocked(Wait::Any(n)) => {
            p.waits[..n].iter().any(|&w| ready(k, w)) || now_ms(k) >= p.until
        }
        State::Blocked(w) => ready(k, w),
    }
}

/// Milliseconds since the modern profile started, as `system_totals` reports its uptime.
fn now_ms(k: &Kernel) -> u64 {
    (crate::timer::us_since(k.t0) / 1000) as u64
}

/// Whether a process blocked on `w` would stop waiting now.
fn ready(k: &Kernel, w: Wait) -> bool {
    match w {
        Wait::Send(c) => k.chans.ready(c, true),
        Wait::Recv(c) => k.chans.ready(c, false),
        Wait::Proc(t) => k.procs[t].as_ref().is_none_or(|t| t.state == State::Ended),
        Wait::Window(s) => window::pending(s),
        Wait::Launch => window::launch_pending(),
        Wait::Any(_) => false, // never nested
    }
}

/// Round robin over the slots, on the boot stack. A process runs until it blocks, yields, ends
/// or its slice runs out; back here, an ended process's address space and kernel stack are
/// freed, and its record too when no handle names it.
fn schedule() -> ! {
    loop {
        crate::net::step(); // one bounded NIC step between slices; a no-op once it ended
        crate::usb::step(); // USB reports to the desk (GUI41)
        let k = state();
        while let Some(pid) = window::take_end() {
            force_end(k, pid);
        }
        if let Some(r) = &mut k.relay {
            let done = crate::net::with_stack(|s, now| {
                let Some(t) = s.tcp() else {
                    r.end(&mut k.chans);
                    return true;
                };
                let done = r.pump(&mut k.chans, t);
                // An orphan must not hold the one TCP slot. A connection both sides closed
                // keeps running to send its queued bytes and FIN (LAST-ACK, TIME-WAIT).
                if done && r.orphaned() {
                    s.abort(now);
                }
                done
            });
            if done.is_none() {
                r.end(&mut k.chans); // the network went away: both directions end
            }
            if done != Some(false) {
                k.relay = None;
            }
        }
        let next = (1..=MAX_PROCS)
            .map(|i| (k.current + i) % MAX_PROCS)
            .find(|&s| runnable(k, s));
        let Some(s) = next else {
            if k.procs.iter().flatten().all(|p| p.state == State::Ended) {
                if let Some(mut r) = k.relay.take() {
                    r.end(&mut k.chans);
                }
                crate::net::end_service();
            }
            if crate::net::step() {
                // A release NIC stays attached for the whole session. When every
                // process sleeps, PS/2 still needs interrupts and the desk's tick.
                if k.restarts.is_some() && k.procs.iter().flatten().any(|p| p.waits_input()) {
                    window::idle();
                }
                continue; // the NIC run ends (and stops the device) before the machine does
            }
            // No NIC to step, and input can still wake a process that waits on a window or a
            // launch: halt until the next tick (GUI11).
            if k.procs.iter().flatten().any(|p| p.waits_input()) {
                window::idle();
                continue;
            }
            finish()
        };
        k.current = s;
        k.slice = SLICE;
        let p = cur(k);
        p.state = State::Runnable;
        let (Some(space), ktop, ksp) = (&p.space, p.ktop, p.ksp) else {
            cpu::halt() // a runnable process has its space
        };
        ring3::set_kstack(ktop);
        vm::activate(space.root);
        let save = &raw mut k.sched_sp;
        // SAFETY: `ksp` is the process's saved or first stack, on which nothing runs.
        unsafe { ring3::switch(save, ksp) };
        vm::activate(vm::kernel_root());
        let k = state();
        let Some(p) = k.procs[s].as_deref_mut() else {
            continue;
        };
        if p.state == State::Ended {
            if let Some(space) = p.space.take() {
                space.free();
                vm::kstack_free(s);
            }
            if p.refs == 0 {
                k.procs[s] = None;
            }
            if s == 0 && k.procs[0].is_none() {
                restart(k);
            }
        }
    }
}

/// Ends `pid` as `process_cancel` does: the user asked again to close its window while it was
/// marked not responding (GUI4). The scheduler calls it, so no process is on the CPU. The
/// session supervisor is not ended, as `process_end` refuses it.
fn force_end(k: &mut Kernel, pid: u32) {
    let live = |p: &Proc| p.pid == pid && p.state != State::Ended;
    let Some(t) = k.procs.iter().position(|p| p.as_deref().is_some_and(live)) else {
        return; // it ended meanwhile
    };
    if pid == k.sup_pid {
        return log!("proc {pid} force close refused: the session supervisor");
    }
    log!("proc {pid} force close: its window does not respond");
    // `terminate` spares `k.current` as its caller; here that is only the slot that ran last,
    // which may be anything `t` launched, at any depth. `terminate`, `release`, `note` and
    // `window::close` never read the current process.
    let ran = core::mem::replace(&mut k.current, usize::MAX);
    terminate(k, t, Cause::Cancel);
    k.current = ran;
    free_space(k, t);
    if k.procs[t].as_deref().is_some_and(|p| p.refs == 0) {
        k.procs[t] = None;
    }
}

/// Starts the fixed session supervisor again in slot 0 after it ended, with the argument
/// `restart`, so it does not start the start-up applications twice (I106). What it started
/// runs on: `app_spawn`'s children do not end with it.
fn restart(k: &mut Kernel) {
    let Some(left) = k.restarts else { return };
    if left == 0 {
        log!(
            "modern: the session supervisor ended {} times; not restarted",
            RESTARTS + 1
        );
        serial::event(
            "diagnostic",
            &["error", "proc.session", "supervisor not restarted"],
        );
        k.restarts = None;
        return;
    }
    k.restarts = Some(left - 1);
    k.images[0].args = b"restart\0".to_vec();
    k.images[0].argc = 1;
    match load(k, 0, None, 0, [0; 4], vm::PROC_FRAMES) {
        Ok(p) => {
            log!("modern: session supervisor restarted as proc {}", p.pid);
            k.sup_pid = p.pid;
            k.procs[0] = Some(p);
        }
        Err(e) => {
            log!("modern: the session supervisor cannot restart: {e}");
            serial::event(
                "diagnostic",
                &["error", "proc.session", "supervisor not restarted"],
            );
        }
    }
}

/// No process can run: every one has ended, or the rest wait on each other.
fn finish() -> ! {
    let blocked = state()
        .procs
        .iter()
        .flatten()
        .any(|p| p.state != State::Ended);
    log_counts("end");
    log!(
        "modern: syscall entry traps dropped {}",
        ring3::ENTRY_TRAPS.load(core::sync::atomic::Ordering::Relaxed)
    );
    log!(
        "modern: stray interrupts {}",
        ring3::STRAYS.load(core::sync::atomic::Ordering::Relaxed)
    );
    log!(
        "modern: calls that used up the slice {}",
        state().call_preempts
    );
    if blocked {
        log!("modern: every process left is blocked");
        serial::event(
            "diagnostic",
            &["error", "proc.deadlock", "every process is blocked"],
        );
    } else {
        log!("modern: every process has ended");
    }
    serial::qemu_exit();
    loop {
        x86_64::instructions::hlt();
    }
}

fn start_call() {
    state().call = Some(ring3::TICKS.load(core::sync::atomic::Ordering::Relaxed));
    interrupts::enable();
}

fn charge_cpu(k: &mut Kernel, n: u64) {
    k.busy = k.busy.saturating_add(n);
    let p = cur(k);
    p.ms = p.ms.saturating_add(n);
    k.slice = k.slice.saturating_sub(u32::try_from(n).unwrap_or(u32::MAX));
}

/// With interrupts off, consume this interval once. A ring-3 tick, fault or switch after
/// charging a call's return has no open interval.
fn finish_call(k: &mut Kernel) -> bool {
    let Some(start) = k.call.take() else {
        return false;
    };
    let now = ring3::TICKS.load(core::sync::atomic::Ordering::Relaxed);
    charge_cpu(k, now.wrapping_sub(start));
    true
}

/// Gives the CPU to the scheduler in state `s`: blocked until its wait may have changed, or
/// runnable at the end of the round.
fn leave(s: State) {
    interrupts::disable();
    let k = state();
    let resume_call = finish_call(k);
    let load = k.sched_sp;
    let p = cur(k);
    p.state = s;
    let save = &raw mut p.ksp;
    // SAFETY: the scheduler's stack waits in its own `switch`.
    unsafe { ring3::switch(save, load) }
    if resume_call {
        // The scheduler supplied a fresh slice. Exclude all ticks while off the CPU.
        start_call();
    }
}

fn block(w: Wait) {
    leave(State::Blocked(w))
}

/// A timer tick taken in ring 3 (`ring3::fault`), on the process's kernel stack: a process
/// whose slice is used up goes to the end of the round, and the tick returns when it runs again.
pub fn tick() {
    window::tick();
    let k = state();
    charge_cpu(k, 1);
    if k.slice == 0 {
        leave(State::Runnable);
    }
}

/// Lets go of what a handle named.
fn release(k: &mut Kernel, e: Entry) {
    match e.kind {
        Kind::Channel => k.chans.close(e.obj, e.rights & handle::SEND != 0),
        Kind::Process => {
            let t = e.obj as usize;
            if let Some(p) = k.procs[t].as_deref_mut() {
                p.refs -= 1;
                if p.refs == 0 && p.state == State::Ended && p.space.is_none() {
                    k.procs[t] = None;
                }
            }
        }
        // A file not closed by its owner: what was written is discarded, the disk unchanged.
        Kind::File => k.files[e.obj as usize] = None,
        Kind::Window => window::close(e.obj),
    }
}

enum Cause {
    Exit(u32),
    Fault {
        vector: u64,
        err: u64,
        rip: u64,
        cr2: u64,
    },
    Cancel,
}

/// Commits the terminal record of the process in `slot` for `cause` and closes its handles in
/// slot order. The caller has checked that it has not ended: the first cause committed stands.
fn terminate(k: &mut Kernel, slot: usize, cause: Cause) {
    let Some(pid) = k.procs[slot].as_deref().map(|p| p.pid) else {
        return;
    };
    // What it launched ends first: its handles are the only ones that can cancel them (I66).
    for c in 0..MAX_PROCS {
        let launched = k.procs[c].as_deref().is_some_and(|p| {
            p.launcher == Some((slot, pid)) && p.state != State::Ended && c != k.current
        });
        if launched {
            log!("proc {pid} ends: cancelling what it launched");
            terminate(k, c, Cause::Cancel);
            free_space(k, c);
        }
    }
    let Some(p) = k.procs[slot].as_deref_mut() else {
        return;
    };
    let (pid, name) = (p.pid, p.name.clone());
    p.code = match cause {
        Cause::Exit(status) => {
            note(
                pid,
                syslog::EXIT,
                &name,
                &format!("proc {pid} exit {status}"),
            );
            status as i64
        }
        Cause::Fault {
            vector,
            err,
            rip,
            cr2,
        } => {
            let line = format!("proc {pid} fault {vector} err {err:#x} rip {rip:#x} cr2 {cr2:#x}");
            note(pid, syslog::FAULT, &name, &line);
            window::fault_notice(&name, vector);
            FAULT_BASE - vector as i64
        }
        Cause::Cancel => {
            note(pid, syslog::CANCEL, &name, &format!("proc {pid} cancelled"));
            CANCELLED
        }
    };
    p.state = State::Ended;
    if slot == 0 {
        crate::update::abort(); // a staging the supervisor left open (AD19)
    }
    let held: Vec<Entry> = p.handles.drain().collect();
    for e in held {
        release(k, e);
    }
    serial::event("diagnostic", &["info", "proc.end", &format!("{pid}")]);
}

/// Frees the address space and kernel stack of the ended process in `slot`, not running.
fn free_space(k: &mut Kernel, slot: usize) {
    if let Some(space) = k.procs[slot].as_deref_mut().and_then(|p| p.space.take()) {
        space.free();
        vm::kstack_free(slot);
    }
}

/// Ends the running process with its terminal record and leaves its kernel stack for good;
/// the scheduler frees the rest.
fn end(cause: Cause) -> ! {
    let k = state();
    terminate(k, k.current, cause);
    // Include cleanup in the exiting call. A ring-3 fault has no call to charge.
    interrupts::disable();
    finish_call(k);
    let load = k.sched_sp;
    let save = &raw mut cur(k).ksp;
    // SAFETY: the scheduler's stack waits in its own `switch`; an ended process is never
    // switched to again, so this stack is abandoned and freed by the scheduler.
    unsafe { ring3::switch(save, load) };
    cpu::halt()
}

/// An exception in ring 3 (`ring3::fault`), on the process's kernel stack, or for #DB on the
/// shared exception stack, which nothing resumes once this switches away.
pub fn user_fault(vector: u64, err: u64, rip: u64, cr2: u64) -> ! {
    end(Cause::Fault {
        vector,
        err,
        rip,
        cr2,
    })
}

/// The `syscall` handler: the number decides before any argument is read.
pub extern "sysv64" fn syscall(f: &mut SysFrame) {
    // The call takes interrupts, so PS/2 bytes arrive during a long one (GUI12, I107): a tick
    // here is only acknowledged and the PS/2 interrupt touches only the input ring, never the
    // kernel's state. `ring3::switch` turns them off; the return path needs them off.
    start_call();
    let a = [f.rdi, f.rsi, f.rdx, f.r10];
    let r = match f.rax {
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
            ["screen"] => window::screen(),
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

/// Closes a handle. Closing a file opened to write replaces the file on drive C with what was
/// written, as one journal transaction; `E_IO` when that fails, `E_EXIST` when the path became
/// a directory since the open (the handle is closed anyway).
fn handle_close(h: u64) -> Result<i64, i64> {
    let k = state();
    let e = cur(k).handles.close(h)?;
    if e.kind == Kind::File && e.rights & handle::WRITE != 0 {
        let Some(f) = k.files[e.obj as usize].take() else {
            return Ok(0); // a held handle keeps its file; never here
        };
        let confined = cur(k).confine.is_some();
        // SAFETY: `disk`'s context; the slice is kernel memory.
        disk(|cx| unsafe {
            if let Err(e) = workspace::writable_in(cx, &f.path)? {
                return Ok(Err(e));
            }
            // A drive too full fails before the journal holds anything (`workspace::room`).
            let mut need = workspace::blocks(f.data.len());
            if confined {
                // The reserve stays one free run for everyone else (AD16, I77), also after
                // the project's directory moves to a run one block longer (`dir_grow`).
                let dir = &f.path[..f.path.iter().rposition(|&c| c == b'/').unwrap_or(0)];
                need += workspace::RESERVE + workspace::dir_blocks(cx, dir)? + 1;
            }
            workspace::room(cx, need)?;
            match dsk::file_write(cx, &f.path, &f.data, 0, 0)? {
                0 => Err(dsk::Throw::File), // the write failed; -1 is an empty file
                _ => Ok(Ok(())),
            }
        })??;
        return Ok(0);
    }
    release(k, e);
    Ok(0)
}

/// Runs a `klib::dsk` operation for the file service under the disk lock, in Adam's context
/// (no task is current in the modern profile), and commits what it wrote to a journaled drive
/// as one transaction (I59). A failed operation commits nothing: what it wrote is discarded
/// and the drive becomes read-only for the boot (`journal::abandon`), so the file stays as it
/// was. `E_IO` on any failure. It runs on the load stack: making a directory, as AD8's calls
/// do, nests `klib::dsk` deeper than a process's 16 KiB kernel stack holds in a debug build.
fn disk<T>(f: impl FnOnce(&dsk::Ctx) -> Result<T, dsk::Throw>) -> Result<T, i64> {
    let mut r = Err(E_IO);
    let top = state().load_top;
    // SAFETY: the load stack is heap memory used by nothing else, and one load or disk call
    // runs at a time: neither switches processes, neither runs the other, and the interrupts
    // a call takes (I107) only push a frame below it.
    unsafe { ring3::call_on(top, || r = disk_on(f)) };
    r
}

/// `disk` on the stack it is called on, for a caller already on the load stack (the loader
/// reading an image file, `ImageFile`).
fn disk_on<T>(f: impl FnOnce(&dsk::Ctx) -> Result<T, dsk::Throw>) -> Result<T, i64> {
    let cx = crate::ramdisk::cx_for(crate::task::adam());
    let on = x86_64::instructions::interrupts::are_enabled();
    crate::api::dsk::locked(|| {
        // The lock masks interrupts for the compatibility profile's task switches. A call keeps
        // taking PS/2 input (GUI12, I107), which touches neither the disk nor the lock; at boot,
        // before the first process, they stay off.
        if on {
            x86_64::instructions::interrupts::enable();
        }
        let r = match f(&cx) {
            Ok(v) => crate::journal::commit().map(|()| v).map_err(|_| E_IO),
            Err(_) => {
                crate::journal::abandon();
                Err(E_IO)
            }
        };
        x86_64::instructions::interrupts::disable();
        r
    })
}

/// Where the file at `path` lies on drive C (`dsk::file_read_at`, nothing read): exactly that
/// name, a file; `E_NOENT` when there is none.
fn file_run(path: &[u8]) -> Result<dsk::Run, i64> {
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe { dsk::file_read_at(cx, path, 0, &mut []) })?.ok_or(E_NOENT)
}

/// Opens the file `name` (`len` bytes) of the service's directory to read (`OPEN_READ`, a
/// file of any size, of which nothing is read yet) or to write (`OPEN_WRITE`, an empty
/// content), or the file of the read-only SDK volume at that path (`OPEN_SDK`, T6), and writes
/// the handle to `out`. Every check comes before anything is made.
fn file_open(ptr: u64, len: u64, mode: u64, out: u64) -> Result<i64, i64> {
    let (write, sdk) = match mode {
        OPEN_READ => (false, false),
        OPEN_WRITE => (true, false),
        OPEN_SDK => (false, true),
        _ => return Err(E_INVAL),
    };
    if len
        > if sdk {
            klib::sdk::PATH_MAX
        } else {
            app::PATH_MAX
        } as u64
    {
        return Err(E_INVAL);
    }
    const _: () = assert!(app::PATH_MAX <= klib::sdk::PATH_MAX);
    let mut buf = [0u8; klib::sdk::PATH_MAX];
    let name = &mut buf[..len as usize];
    copy_in(ptr, name)?;
    if sdk {
        // The volume is read-only and holds no project, so confinement does not reach it.
        if !klib::sdk::path_ok(name) {
            return Err(E_INVAL);
        }
    } else {
        app::path(name)?;
        allowed(name, write)?;
    }
    let k = state();
    writable(k, out, 8)?;
    let slot = k.files.iter().position(Option::is_none).ok_or(E_LIMIT)?;
    if cur(k).handles.free() == 0 {
        return Err(E_LIMIT);
    }
    let path = if !sdk {
        [FILES_DIR, name].concat()
    } else if crate::nvme::sdk_mounted() {
        [&[crate::nvme::SDK_LET, b':', b'/'], &name[..]].concat()
    } else {
        return Err(E_IO); // no drive `L`, which `klib::dsk` would fail on
    };
    if write {
        workspace::writable_path(&path)?;
    }
    let run = if write { None } else { Some(file_run(&path)?) };
    let rights = if write { handle::WRITE } else { handle::READ };
    let e = Entry {
        kind: Kind::File,
        rights,
        obj: slot as u32,
    };
    let h = cur(k).handles.insert(e)?; // a slot is free
    k.files[slot] = Some(File {
        path,
        data: Vec::new(),
        run,
        pos: 0,
    });
    copy_out(out, &h.to_le_bytes())?;
    Ok(0)
}

/// The whole file at `path` on drive C: exactly that name, no `.Z` twin and no directory
/// above (`file_read_exact`), at most `max` bytes, refused by its directory entry before
/// anything is allocated. Its bytes are as stored: `klib::dsk` takes compression from the name
/// alone (`file_attr`), and `app::name` refuses every `.Z` name.
fn read_file(path: &[u8], max: usize) -> Result<Vec<u8>, i64> {
    // SAFETY: `disk`'s context, with drive C mounted at boot or absent, which `klib::dsk`
    // refuses.
    disk(|cx| unsafe { read_exact(cx, path, max) })?
}

/// `read_file` inside `disk`: at most `max` bytes.
///
/// # Safety
/// `cx` is `disk`'s context.
unsafe fn read_exact(
    cx: &dsk::Ctx,
    path: &[u8],
    max: usize,
) -> Result<Result<Vec<u8>, i64>, dsk::Throw> {
    // SAFETY: the caller's.
    let (p, size, _) = unsafe { dsk::file_read_exact(cx, path, max as i64) }?;
    if p.is_null() {
        return Ok(Err(if size > max as i64 { E_LIMIT } else { E_NOENT }));
    }
    let mut data = Vec::new();
    let fits = (0..=max as i64).contains(&size);
    let r = if !fits || data.try_reserve_exact(size as usize).is_err() {
        Err(E_LIMIT)
    } else {
        // SAFETY: the allocation holds `size` bytes.
        data.extend_from_slice(unsafe { core::slice::from_raw_parts(p, size as usize) });
        Ok(data)
    };
    crate::mem::free(p);
    Ok(r)
}

/// Copies up to `cap` bytes from the read position of the file `h` names to `ptr` and
/// advances it; 0 at the end. As `read_at`.
fn file_read(h: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    let k = state();
    let f = cur(k).handles.get(h, Kind::File, handle::READ)?.obj as usize;
    let pos = k.files[f].as_ref().ok_or(E_BADHANDLE)?.pos;
    let n = read_at(f, pos, ptr, cap)?;
    if let Some(file) = state().files[f].as_mut() {
        file.pos += n as u64;
    }
    Ok(n)
}

/// `file_read_at(h, off, ptr, cap)` (X1): as `file_read` at `off`, the position unchanged.
fn file_read_at(h: u64, off: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    let f = cur(state()).handles.get(h, Kind::File, handle::READ)?.obj as usize;
    read_at(f, off, ptr, cap)
}

/// Copies up to `cap` bytes, at most `READ_MAX`, at `off` of the open file `f` to `ptr`; 0 at
/// or past the end. Only the blocks of those bytes are read, through a buffer of their size.
/// `E_IO` when the file was replaced, removed or renamed since the open: its old blocks may
/// belong to another file by now.
fn read_at(f: usize, off: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    let k = state();
    // A read handle keeps its file, which has a run.
    let file = k.files[f].as_ref().ok_or(E_BADHANDLE)?;
    let (run, path) = (file.run.ok_or(E_BADHANDLE)?, file.path.clone());
    let n = (run.size as u64)
        .saturating_sub(off)
        .min(cap)
        .min(READ_MAX as u64) as usize;
    writable(k, ptr, n as u64)?;
    if n == 0 {
        return Ok(0);
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(n).map_err(|_| E_LIMIT)?;
    buf.resize(n, 0);
    // SAFETY: `disk`'s context; the buffer is kernel memory.
    let now = disk(|cx| unsafe { dsk::file_read_at(cx, &path, off, &mut buf) })?;
    if now != Some(run) {
        log!("file service: a file changed while open to read");
        return Err(E_IO);
    }
    copy_out(ptr, &buf)?;
    Ok(n as i64)
}

/// Appends `len` bytes at `ptr` to the file `h` names; `E_LIMIT`, appending nothing, past
/// `FILE_MAX` bytes.
fn file_write(h: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    let k = state();
    let f = cur(k).handles.get(h, Kind::File, handle::WRITE)?.obj as usize;
    uaccess::check(ptr, len)?;
    let held: usize = k.files.iter().flatten().map(|f| f.data.capacity()).sum();
    let Some(file) = k.files[f].as_mut() else {
        return Err(E_BADHANDLE);
    };
    let old = file.data.len();
    if len > (FILE_MAX - old) as u64 {
        return Err(E_LIMIT);
    }
    // Doubling, as `try_reserve` would, but never past `FILE_MAX`, so appends are not each a
    // reallocation, and never past `WRITE_MAX` for all buffers.
    let want = (2 * old).clamp(old + len as usize, FILE_MAX);
    if held - file.data.capacity() + want > WRITE_MAX {
        return Err(E_LIMIT);
    }
    file.data
        .try_reserve_exact(want - old)
        .map_err(|_| E_LIMIT)?;
    file.data.resize(old + len as usize, 0);
    if let Err(e) = copy_in(ptr, &mut file.data[old..]) {
        file.data.truncate(old);
        return Err(e);
    }
    Ok(len as i64)
}

/// Reports a diagnostic record (`klib::app::diag`) as the AD2 event `diagnostic <level>
/// app.source "proc <pid> <file>:<line>:<column>: <text>"` and the same log line.
fn diagnose(ptr: u64, len: u64) -> Result<i64, i64> {
    const MAX: usize = app::DIAG_HEADER + app::DIAG_FILE_MAX + app::DIAG_TEXT_MAX;
    if len > MAX as u64 {
        return Err(E_INVAL);
    }
    let mut buf = [0u8; MAX];
    let rec = &mut buf[..len as usize];
    copy_in(ptr, rec)?;
    let d = app::diag(rec)?;
    let p = cur(state());
    // One slot past the bound is kept for an error, so a panic's report still arrives.
    if p.diags >= DIAGS + u32::from(d.level == "error") {
        return Err(E_LIMIT);
    }
    p.diags += 1;
    let msg = d.message(p.pid);
    note(p.pid, syslog::DIAG, &p.name, &msg);
    serial::event("diagnostic", &[d.level, "app.source", &msg]);
    Ok(0)
}

fn channel_create(out: u64) -> Result<i64, i64> {
    let k = state();
    writable(k, out, 16)?;
    let p = cur(k);
    if p.handles.free() < 2 {
        return Err(E_LIMIT);
    }
    let pid = p.pid;
    let c = k.chans.create(pid)?;
    // Two slots are free, so both inserts succeed.
    let p = cur(k);
    let s = p.handles.insert(chan_end(c, handle::SEND)).unwrap_or(0);
    let r = p.handles.insert(chan_end(c, handle::RECV)).unwrap_or(0);
    copy_out(out, &words(&[s, r]))?;
    Ok(0)
}

/// `tcp_connect(ip, port, out)` (AD13): opens the TCP connection to the IPv4 address in the
/// low 32 bits of `ip` (big-endian) and writes a send handle and a receive handle (two `u64`)
/// that the kernel relays to it. Unconfined processes may connect, as they may make every
/// other call (AD16). `E_RIGHTS` for a confined process without `LAUNCH_NET`,
/// `E_IO` without a network, `E_LIMIT` while there is no lease yet, the one connection is in
/// use or in TIME-WAIT, or the caller lacks two handles or channels; `E_INVAL` for port 0 or
/// an address the stack refuses.
fn tcp_connect(ip: u64, port: u64, out: u64) -> Result<i64, i64> {
    let k = state();
    if cur(k).confine.as_ref().is_some_and(|c| !c.net) {
        return Err(E_RIGHTS);
    }
    let (Ok(ip), Ok(port)) = (u32::try_from(ip), u16::try_from(port)) else {
        return Err(E_INVAL);
    };
    writable(k, out, 16)?;
    if !crate::net::ENABLED {
        return Err(E_IO);
    }
    if k.relay.is_some() || cur(k).handles.free() < 2 {
        return Err(E_LIMIT);
    }
    let r = crate::net::with_stack(|s, _| s.connect((ip.to_be_bytes(), port)));
    match r {
        None | Some(Err(klib::net::Error::State | klib::net::Error::NoAddress)) => {
            return Err(E_LIMIT);
        }
        Some(Err(_)) => return Err(E_INVAL),
        Some(Ok(())) => {}
    }
    let pid = cur(k).pid;
    let made = k
        .chans
        .create(pid)
        .and_then(|up| match k.chans.create(pid) {
            Ok(down) => Ok((up, down)),
            Err(e) => {
                k.chans.close(up, true);
                k.chans.close(up, false);
                Err(e)
            }
        });
    let Ok((up, down)) = made else {
        crate::net::with_stack(|s, now| s.abort(now));
        return made.map(|_| 0);
    };
    // Two slots are free, so both inserts succeed.
    let p = cur(k);
    let s = p.handles.insert(chan_end(up, handle::SEND)).unwrap_or(0);
    let r = p.handles.insert(chan_end(down, handle::RECV)).unwrap_or(0);
    k.relay = Some(klib::net::Relay::new(up, down));
    copy_out(out, &words(&[s, r]))?;
    Ok(0)
}

/// `dns_resolve(name, len, out)` (AD13, #54): asks the lease's DNS server for the IPv4
/// addresses of the `len`-byte name, waits for the answer (at most 7 s, docs/AD13-IP-Stack.md)
/// and writes up to `DNS_MAX` big-endian addresses, four bytes each, to `out`; returns their
/// count. The same rights as `tcp_connect`. `E_INVAL` for a name the stack cannot ask,
/// `E_LIMIT` before the lease or while another process's query runs, `E_NOENT` when the name
/// has no A record, `E_IO` without a network, on a timeout, a truncated answer or a lost lease.
fn dns_resolve(ptr: u64, len: u64, out: u64) -> Result<i64, i64> {
    let k = state();
    if cur(k).confine.as_ref().is_some_and(|c| !c.net) {
        return Err(E_RIGHTS);
    }
    // A name of at most 255 bytes on the wire has at most 253 bytes of text, or 254 with a
    // final dot. A kernel array: nothing owned may live across the waits below (I61).
    let mut buf = [0u8; 254];
    let n = usize::try_from(len).map_err(|_| E_INVAL)?;
    let name = buf.get_mut(..n).filter(|b| !b.is_empty()).ok_or(E_INVAL)?;
    copy_in(ptr, name)?;
    writable(k, out, (DNS_MAX * 4) as u64)?;
    if !crate::net::ENABLED {
        return Err(E_IO);
    }
    let pid = cur(k).pid;
    // An owner cancelled while it waited left its query behind: drop it.
    let busy = |k: &Kernel, o: u32| {
        k.procs
            .iter()
            .flatten()
            .any(|p| p.pid == o && p.state != State::Ended)
    };
    match k.dns {
        Some(o) if busy(k, o) => return Err(E_LIMIT),
        Some(_) => {
            crate::net::with_stack(|s, _| s.cancel_resolve());
            k.dns = None;
        }
        None => {}
    }
    match crate::net::with_stack(|s, now| s.resolve(name, now)) {
        None | Some(Err(klib::net::Error::State | klib::net::Error::NoAddress)) => {
            return Err(E_LIMIT);
        }
        Some(Err(_)) => return Err(E_INVAL),
        Some(Ok(())) => {}
    }
    k.dns = Some(pid);
    let r = loop {
        match crate::net::with_stack(|s, _| s.resolved()) {
            Some(None) => leave(State::Runnable), // the scheduler pumps the NIC meanwhile
            r => break r,
        }
    };
    state().dns = None;
    match r {
        Some(Some(Ok(ips))) => {
            let n = ips.len().min(DNS_MAX);
            copy_out(out, &ips[..n].concat())?;
            Ok(n as i64)
        }
        Some(Some(Err(klib::net::Error::NotFound))) => Err(E_NOENT),
        _ => Err(E_IO),
    }
}

fn chan_end(c: u32, right: u8) -> Entry {
    Entry {
        kind: Kind::Channel,
        rights: right,
        obj: c,
    }
}

fn channel_send(h: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    let c = cur(state())
        .handles
        .get(h, Kind::Channel, handle::SEND)?
        .obj;
    uaccess::check(ptr, len)?;
    let len = usize::try_from(len).map_err(|_| E_LIMIT)?;
    while !state().chans.reserve(c, len)? {
        block(Wait::Send(c));
    }
    let mut buf = alloc::vec![0u8; len];
    if let Err(e) = copy_in(ptr, &mut buf) {
        state().chans.release(c, len);
        return Err(e);
    }
    state().chans.commit(c, len, buf);
    Ok(0)
}

fn channel_recv(h: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    let c = cur(state())
        .handles
        .get(h, Kind::Channel, handle::RECV)?
        .obj;
    uaccess::check(ptr, cap)?;
    let len = loop {
        match state().chans.peek(c)? {
            Some(n) => break n,
            None => block(Wait::Recv(c)),
        }
    };
    if len as u64 > cap {
        return Err(E_LIMIT); // the message stays queued
    }
    let k = state();
    writable(k, ptr, len as u64)?;
    let m = k.chans.pop(c);
    copy_out(ptr, &m)?;
    Ok(len as i64)
}

fn process_wait(h: u64) -> Result<i64, i64> {
    let t = cur(state())
        .handles
        .get(h, Kind::Process, handle::WAIT)?
        .obj as usize;
    loop {
        match state().procs[t].as_deref() {
            Some(p) if p.state == State::Ended => return Ok(p.code),
            Some(_) => block(Wait::Proc(t)),
            None => return Err(E_BADHANDLE), // a held handle keeps its record; never here
        }
    }
}

/// `handle_wait(ptr, n, flags)`: blocks until one of the `n` handles at `ptr` (1 to `WAIT_MAX`
/// `u64`) is ready and returns the index of the first ready one. A channel's receive end is
/// ready when a message is queued or its sender is gone, a send end when the queue has room
/// or its receiver is gone, a process (wait right) when it has ended, a window (read right)
/// when an event is queued or the window is gone (GUI11). Every handle is checked
/// before anything blocks, and again after each wake. With `flags` exactly `WAIT_POLL` it
/// never blocks and returns `n` when no handle is ready (I73). With `WAIT_TIMEOUT` it returns
/// `n` once `ms` milliseconds have passed with none ready (GUI27, `sys::wait_deadline`).
fn handle_wait(ptr: u64, n: u64, flags: u64, ms: u64) -> Result<i64, i64> {
    let n = usize::try_from(n)
        .ok()
        .filter(|n| (1..=WAIT_MAX).contains(n))
        .ok_or(E_INVAL)?;
    let until = wait_deadline(flags, ms, now_ms(state()))?.unwrap_or(u64::MAX);
    let mut raw = [0u8; 8 * WAIT_MAX];
    copy_in(ptr, &mut raw[..8 * n])?;
    loop {
        let k = state();
        let mut waits = [Wait::Proc(0); WAIT_MAX];
        for (w, h) in waits.iter_mut().zip(raw[..8 * n].chunks(8)) {
            let h = u64::from_le_bytes(h.try_into().map_err(|_| E_INVAL)?);
            // The fixed session can wait on the launcher together with its panel.
            // No user handle has this tag. Other processes retain normal validation.
            if h == u64::MAX && k.current == 0 && k.restarts.is_some() {
                *w = Wait::Launch;
                continue;
            }
            let t = &cur(k).handles;
            *w = match t.get(h, Kind::Channel, handle::SEND | handle::RECV) {
                Ok(e) if e.rights & handle::SEND != 0 => Wait::Send(e.obj),
                Ok(e) => Wait::Recv(e.obj),
                Err(_) => match t.get(h, Kind::Window, handle::READ) {
                    Ok(e) => Wait::Window(e.obj),
                    Err(_) => Wait::Proc(t.get(h, Kind::Process, handle::WAIT)?.obj as usize),
                },
            };
        }
        if let Some(i) = waits[..n].iter().position(|&w| ready(k, w)) {
            return Ok(i as i64);
        }
        if flags == WAIT_POLL || now_ms(k) >= until {
            return Ok(n as i64);
        }
        cur(k).waits = waits;
        cur(k).until = until;
        block(Wait::Any(n));
    }
}

/// Ends the process `h` names, unless it has ended already, and returns at once. One core runs
/// processes, so the target is off the CPU while its canceller runs: runnable or blocked, it is
/// ended here without running any more of its code, and its address space and kernel stack are
/// freed before the call returns.
fn process_cancel(h: u64) -> Result<i64, i64> {
    let k = state();
    let t = cur(k).handles.get(h, Kind::Process, handle::CANCEL)?.obj as usize;
    let start = crate::timer::hpet();
    match k.procs[t].as_deref() {
        Some(p) if p.state == State::Ended => return Ok(0), // the first cause stands
        Some(_) => {}
        None => return Err(E_BADHANDLE), // a held handle keeps its record; never here
    }
    if t == k.current {
        end(Cause::Cancel); // a process never holds its own handle; kept for safety
    }
    terminate(k, t, Cause::Cancel);
    free_space(k, t);
    let pid = k.procs[t].as_deref().map_or(0, |p| p.pid);
    let us = crate::timer::us_since(start);
    log!("proc {pid} cancel: not running at the request, released in {us} us");
    Ok(0)
}

/// `process_list(buf, cap)` (GUI26, call 43): the header and the records of `klib::procs` for
/// every process the caller sees, as many as `cap` bytes hold; a confined process sees only
/// itself (AD16). Returns the records written; `E_LIMIT` below the header.
fn process_list(buf: u64, cap: u64) -> Result<i64, i64> {
    let k = state();
    let (me, confined) = (cur(k).pid, cur(k).confine.is_some());
    let entries: Vec<procs::Entry> = k
        .procs
        .iter()
        .flatten()
        .filter(|p| procs::visible(me, confined, p.pid))
        .map(|p| {
            procs::Entry {
                pid: p.pid,
                parent: p.parent,
                state: match p.state {
                    State::Runnable => procs::RUNNABLE,
                    State::Blocked(_) => procs::BLOCKED,
                    State::Ended => procs::ENDED,
                },
                flags: procs::flags(p.confine.is_some(), p.may_end, window::hung(p.pid)),
                cpu_ms: p.ms,
                frames: p.space.as_ref().map_or(0, Space::frames),
                handles: p.handles.held() as u32,
                windows: window::owned(p.pid),
                ..procs::Entry::default()
            }
            .named(&p.name)
        })
        .collect();
    let out = procs::list(&entries, cap.min(procs::LIST_BYTES as u64))?;
    writable(k, buf, out.len() as u64)?;
    copy_out(buf, &out)?;
    Ok(((out.len() - procs::HEAD) / procs::RECORD) as i64)
}

/// `log_read(buf, cap, from)` (AD25, call 48): the header and, from sequence `from` on, the
/// records of `klib::syslog` the caller sees, as many as `cap` bytes hold; a confined process
/// sees only its own (I113). Returns the records written; `E_LIMIT` below the header.
fn log_read(buf: u64, cap: u64, from: u64) -> Result<i64, i64> {
    let k = state();
    let (me, confined) = (cur(k).pid, cur(k).confine.is_some());
    // SAFETY: as in `note`.
    let out = unsafe {
        (&raw const SYSLOG)
            .as_ref_unchecked()
            .read(me, confined, from, cap)?
    };
    writable(k, buf, out.len() as u64)?;
    copy_out(buf, &out)?;
    Ok(i64::from(u32::from_le_bytes([
        out[4], out[5], out[6], out[7],
    ])))
}

/// `system_totals(out, cap)` (GUI26, call 45): `klib::procs::Totals` to `out`; `E_LIMIT` when
/// `cap` is smaller, `E_RIGHTS` for a confined process, which sees nothing beyond itself (AD16).
/// Returns its length.
fn system_totals(out: u64, cap: u64) -> Result<i64, i64> {
    unconfined()?;
    if cap < procs::TOTALS as u64 {
        return Err(E_LIMIT);
    }
    writable(state(), out, procs::TOTALS as u64)?;
    // Drive C's free and total blocks; a boot without it reports none.
    // SAFETY: `disk`'s context, under the disk lock; the call reads the drive's free list, and
    // builds it from the bitmap first when no call has yet.
    let drive = disk(|cx| unsafe { dsk::red_sea_free(cx, b'C') }).ok();
    let net = crate::net::frames();
    let k = state();
    // A corrupt drive header may count any number of blocks: the bytes saturate.
    let bytes =
        |blks: i64| u64::try_from(blks).map_or(0, |b| b.saturating_mul(klib::hc::BLK_SIZE as u64));
    let t = procs::Totals {
        uptime_ms: (crate::timer::us_since(k.t0) / 1000) as u64,
        busy_ms: k.busy,
        free_frames: vm::free_frames(),
        drive_free: drive.map_or(0, |d| bytes(d.1)),
        drive_size: drive.map_or(0, |d| bytes(d.2)),
        net_rx: net.map_or(0, |n| n[0] as u64),
        net_tx: net.map_or(0, |n| n[1] as u64),
        procs: k.procs.iter().flatten().count() as u32,
        flags: ((drive.is_some() as u32) * procs::DRIVE_C) | ((net.is_some() as u32) * procs::NET),
    };
    copy_out(out, &t.bytes())?;
    Ok(procs::TOTALS as i64)
}

/// `process_end(pid)` (GUI26, call 46): ends another process as `process_cancel` does, by pid,
/// for the supervisor or a process it granted `GRANT_END` (`procs::may_end`). `E_NOENT` for a
/// pid with no process; 0 for one that has ended already.
///
/// Ending a process that launched the caller would end the caller too (I66), but no caller
/// that passes `may_end` has such a launcher other than the supervisor, which `may_end`
/// refuses: the supervisor has none, and a granted process was started by the supervisor,
/// which alone held the handle `process_grant` takes, as handles never move between processes.
fn process_end(pid: u64) -> Result<i64, i64> {
    let k = state();
    let me = cur(k);
    // No process has pid 0, so a pid past 32 bits is refused as one that does not exist.
    let pid = u32::try_from(pid).unwrap_or(0);
    procs::may_end(me.pid, me.may_end, me.confine.is_some(), pid, k.sup_pid)?;
    let t = k
        .procs
        .iter()
        .position(|p| p.as_deref().is_some_and(|p| p.pid == pid))
        .ok_or(E_NOENT)?;
    if k.procs[t]
        .as_deref()
        .is_some_and(|p| p.state == State::Ended)
    {
        return Ok(0);
    }
    log!("proc {pid} ended by proc {}", cur(k).pid);
    terminate(k, t, Cause::Cancel);
    free_space(k, t);
    // A record no handle names is freed here; the scheduler frees only the running one's.
    if k.procs[t].as_deref().is_some_and(|p| p.refs == 0) {
        k.procs[t] = None;
    }
    Ok(0)
}

const DISPLAY_PATH: &[u8] = b"C:/Modern/Display.TXT";

/// # Safety
/// The caller holds the drive lock through disk, before any journal writes.
unsafe fn mounted_display(
    cx: &dsk::Ctx,
    writing: bool,
) -> Result<Option<klib::display::Request>, dsk::Throw> {
    // SAFETY: let2drv checks the drive and the lock keeps it mounted. Every
    // transfer is one checked block into a private 512-byte buffer.
    unsafe {
        let dv = dsk::let2drv(cx, b'C')?;
        let start = u64::try_from((*dv).drv_offset).map_err(|_| dsk::Throw::Drv)?;
        let end = (*dv)
            .drv_offset
            .checked_add((*dv).size)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(dsk::Throw::Drv)?;
        let read = |at: u64, b: &mut [u8; 512]| {
            at >= start
                && at < end
                && matches!(
                    dsk::blk_read(cx, dv, b.as_mut_ptr(), at as i64, 1),
                    Ok(true)
                )
        };
        if writing {
            klib::display::display_path(start, end, true, read).map_err(|_| dsk::Throw::Drv)?;
            Ok(None)
        } else {
            klib::display::stored_request(start, end, read).map_err(|_| dsk::Throw::Drv)
        }
    }
}

fn display_text(r: klib::display::Request) -> String {
    format!("{}x{}@{}\n", r.width, r.height, r.scale)
}

/// Call 56: the line of the setting `key` names (`Settings::read`), the offset line for an
/// empty key (GUI32).
fn settings_read(ptr: u64, cap: u64, at: u64, len: u64) -> Result<i64, i64> {
    if len > SETTINGS_MAX as u64 {
        return Err(E_LIMIT);
    }
    let mut buf = [0; SETTINGS_MAX];
    let key = &mut buf[..len as usize];
    copy_in(at, key)?;
    let text = match &*key {
        b"display" => format!(
            "display={}",
            display_text(state().next_display.ok_or(E_NOENT)?)
        )
        .into_bytes(),
        b"display_active" => format!(
            "display_active={}",
            display_text(crate::display::active().ok_or(E_NOENT)?)
        )
        .into_bytes(),
        _ => state().settings.read(key)?,
    };
    if cap < text.len() as u64 {
        return Err(E_LIMIT);
    }
    writable(state(), ptr, text.len() as u64)?;
    copy_out(ptr, &text)?;
    Ok(text.len() as i64)
}

fn settings_write(ptr: u64, len: u64) -> Result<i64, i64> {
    let me = cur(state());
    if !me.may_write_settings || me.confine.is_some() {
        return Err(E_RIGHTS);
    }
    if len > SETTINGS_MAX as u64 {
        return Err(E_LIMIT);
    }
    let mut buf = [0; SETTINGS_MAX];
    let line = &mut buf[..len as usize];
    copy_in(ptr, line)?;
    let mut new = state().settings.clone();
    let (path, changed, request) = if let Some(value) = line.strip_prefix(b"display=") {
        let r = klib::display::parse_display(value).map_err(|_| E_INVAL)?;
        if !value.contains(&b'@') || !crate::display::supported(r) {
            return Err(E_INVAL);
        }
        (DISPLAY_PATH, state().next_display != Some(r), Some(r))
    } else {
        let change = settings::change(line)?;
        let path = match change {
            settings::Change::Theme(_) | settings::Change::Accent(_) => settings::APPEARANCE,
            settings::Change::Offset(_) | settings::Change::Open(..) => settings::PATH,
            settings::Change::Key(..) | settings::Change::KeysDefault => settings::KEYS,
            _ => settings::INPUT,
        };
        (path, new.apply(change)?, None)
    };
    let admitted = state().display_disk;
    // SAFETY: disk supplies Adam's locked context. The device stays mounted
    // throughout this call and both path and data are kernel-owned.
    disk(|cx| unsafe {
        use crate::journal::{self, Install};
        let bd = dsk::drv_is_writable(cx, b'C')?;
        if request.is_some() {
            // No controller borrow is live. Check C, BDF, namespace and GPT
            // under this same lock before accepting either a no-op or a write.
            crate::nvme::display_target(admitted, bd)?;
            let saved = mounted_display(cx, changed)?;
            if !changed && saved != request {
                return Ok(Err(E_IO));
            }
        }
        // Even a no-op requires a persistent drive. The normal disk epilogue
        // releases its empty reservation. RAM C has no journal.
        let required = if changed {
            // FileWrite implicitly creates Modern when missing. Allow for
            // the growing directory, the new file and any new directory.
            let missing = !dsk::is_dir(cx, b"C:/Modern")?;
            let parent: &[u8] = if missing { b"C:/" } else { b"C:/Modern" };
            let blocks = workspace::dir_blocks(cx, parent)?;
            workspace::room(cx, blocks + 2 + i64::from(missing))?;
            // Check the actual target under the disk lock, even if it has
            // changed since boot. An experimental combined file is read-only.
            let mut prefix = [0; b"settings=1\naccent=".len()];
            let old =
                dsk::file_read_at(cx, path, 0, &mut prefix)?.map_or(0, |run| run.size as usize);
            if path == settings::PATH && settings::combined(&prefix) {
                return Ok(Err(E_IO));
            }
            settings::journal_blocks(blocks as usize, old)
        } else {
            0
        };
        if !journal::begin_install(bd, required) {
            return Err(dsk::Throw::Drv);
        }
        if !changed {
            return Ok(Ok(()));
        }
        if dsk::is_dir(cx, path)? {
            return Err(dsk::Throw::File);
        }
        let bytes = if let Some(r) = request {
            display_text(r).into_bytes()
        } else if path == settings::APPEARANCE {
            new.appearance()
        } else if path == settings::KEYS {
            new.encode_keys()
        } else if path == settings::INPUT {
            match new.encode_input() {
                Ok(bytes) => bytes,
                Err(e) => return Ok(Err(e)),
            }
        } else {
            new.encode()
        };
        if dsk::file_write(cx, path, &bytes, 0, 0)? <= 0 {
            return Err(dsk::Throw::File);
        }
        match journal::commit_install(bd, || true)? {
            Install::Published => Ok(Ok(())),
            Install::RecoveryPending => Ok(Err(E_RECOVERY)),
            Install::Expired => Err(dsk::Throw::Drv),
        }
    })??;
    if changed {
        // `change` admitted only printable ASCII and a line end.
        let line = core::str::from_utf8(line.trim_ascii_end()).unwrap_or("?");
        log!("settings set {line}");
        if request.is_some() {
            state().next_display = request;
        }
        window::apply_settings(&new, true);
        state().settings = new;
    }
    Ok(0)
}

/// Call 47. Only the supervisor can grant a right to a live child.
fn process_grant(h: u64, right: u64) -> Result<i64, i64> {
    supervisor()?;
    if !matches!(right, procs::GRANT_END | GRANT_SETTINGS) {
        return Err(E_INVAL);
    }
    let k = state();
    let t = cur(k).handles.get(h, Kind::Process, handle::WAIT)?.obj as usize;
    match k.procs[t].as_deref_mut() {
        Some(p) if p.state != State::Ended => {
            if right == GRANT_SETTINGS {
                if p.confine.is_some() {
                    return Err(E_RIGHTS);
                }
                p.may_write_settings = true;
            } else {
                p.may_end = true;
                log!("proc {} granted process_end", p.pid);
            }
            Ok(0)
        }
        _ => Err(E_INVAL),
    }
}

/// Maps `len` bytes, rounded up to pages, read and write, zero-filled, at the lowest free
/// address of the `ANON` window; all or nothing within the process's bound of frames.
fn map_anon(len: u64) -> Result<i64, i64> {
    if len == 0 {
        return Err(E_INVAL);
    }
    let p = cur(state());
    let Some(space) = p.space.as_mut() else {
        return Err(E_INVAL); // a running process has its space
    };
    let pages = len.div_ceil(PAGE);
    let refused = |held: u64| {
        log!(
            "proc {} map_anon {len:#x} refused: {held} frames held",
            p.pid
        );
        Err(E_LIMIT)
    };
    if pages > space.room() {
        return refused(space.frames());
    }
    // First fit between the regions, which are in address order.
    let mut at = ANON;
    let idx = p.anon.iter().position(|&(s, n)| {
        let fits = s - at >= pages * PAGE;
        if !fits {
            at = s + n * PAGE;
        }
        fits
    });
    if ANON_END - at < pages * PAGE {
        return refused(space.frames());
    }
    for i in 0..pages {
        if space.map(at + i * PAGE, true, false).is_err() {
            // The page tables it took count; the bound was reached on the way.
            for j in 0..i {
                space.unmap(at + j * PAGE);
            }
            return refused(space.frames());
        }
    }
    p.anon.insert(idx.unwrap_or(p.anon.len()), (at, pages));
    Ok(at as i64)
}

/// Unmaps `len` bytes, rounded up to pages, from `addr`, which must lie in one `map_anon`
/// region; anything else returns `E_INVAL` and changes nothing.
fn unmap(addr: u64, len: u64) -> Result<i64, i64> {
    let end = len
        .div_ceil(PAGE)
        .checked_mul(PAGE)
        .and_then(|n| addr.checked_add(n))
        .filter(|_| len > 0 && addr.is_multiple_of(PAGE))
        .ok_or(E_INVAL)?;
    let p = cur(state());
    let i = p
        .anon
        .iter()
        .position(|&(s, n)| s <= addr && end <= s + n * PAGE)
        .ok_or(E_INVAL)?;
    let Some(space) = p.space.as_mut() else {
        return Err(E_INVAL);
    };
    for va in (addr..end).step_by(PAGE as usize) {
        space.unmap(va);
    }
    let (s, n) = p.anon.remove(i);
    let after = (s + n * PAGE - end) / PAGE;
    if after > 0 {
        p.anon.insert(i, (end, after));
    }
    if addr > s {
        p.anon.insert(i, (s, (addr - s) / PAGE));
    }
    Ok(0)
}

/// Closes both ends of channels `process_spawn` made.
fn close_chans(k: &mut Kernel, chans: &[u32]) {
    for &c in chans {
        k.chans.close(c, true);
        k.chans.close(c, false);
    }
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

/// Image `index` of `/Modern/Run.TXT` other than the supervisor's; `E_INVAL` otherwise.
fn image(index: u64) -> Result<usize, i64> {
    let n = state().images.len();
    let index = usize::try_from(index).ok().filter(|&i| i > 0 && i < n);
    index.ok_or(E_INVAL)
}

fn process_spawn(index: u64, out: u64, flags: u64) -> Result<i64, i64> {
    supervisor()?;
    spawn(None, image(index)?, out, flags, None, None, vm::PROC_FRAMES)
}

/// Runs an AD19 call's disk work on the load stack, as `disk` does, under the disk lock.
fn on_load_stack<T>(f: impl FnOnce() -> Result<T, i64>) -> Result<T, i64> {
    let mut r = Err(E_IO);
    let top = state().load_top;
    // SAFETY: as in `disk`: the load stack is used by nothing else while this runs.
    unsafe { ring3::call_on(top, || r = crate::api::dsk::locked(f)) };
    r
}

/// `update_stage(op, ptr, len)` (AD19, call 37), the supervisor only: `BEGIN` takes at most
/// 8 + 4,096 + 72 bytes at `ptr`, `DATA` at most 64 KiB (`E_LIMIT` beyond, nothing read);
/// `END` and `ABORT` read nothing. docs/AD19-Update.md.
fn update_stage(op: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    use klib::update::{BEGIN, DATA, DATA_MAX, MANIFEST_MAX, SIG_MAX};
    supervisor()?;
    let max = match op {
        BEGIN => 8 + MANIFEST_MAX + SIG_MAX,
        DATA => DATA_MAX,
        _ => 0,
    };
    if len > max as u64 && max > 0 {
        return Err(E_LIMIT);
    }
    let mut buf = Vec::new();
    let n = if max > 0 { len as usize } else { 0 };
    buf.try_reserve_exact(n).map_err(|_| E_LIMIT)?;
    buf.resize(n, 0);
    if n > 0 {
        copy_in(ptr, &mut buf)?;
    }
    on_load_stack(|| crate::update::stage(op, &buf))
}

fn system_install(op: u64, disk: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    supervisor()?;
    if !crate::install::live() {
        return Err(E_RIGHTS);
    }
    let index = usize::try_from(disk)
        .ok()
        .filter(|&i| i < 9)
        .ok_or(E_INVAL)?;
    let profile = match op {
        0 => {
            let row = on_load_stack(|| {
                crate::nvme::start();
                crate::nvme::describe(index).ok_or(E_NOENT)
            })?;
            if cap < row.len() as u64 {
                return Err(E_LIMIT);
            }
            writable(state(), ptr, row.len() as u64)?;
            copy_out(ptr, row.as_bytes())?;
            return Ok(row.len() as i64);
        }
        1 => crate::install::ADAM,
        2 => crate::install::EVE,
        _ => return Err(E_INVAL),
    };
    on_load_stack(|| {
        let outcome = crate::install::run(index, Some(profile)).map_err(|why| {
            log!("install: refused or failed: {why}");
            E_IO
        })?;
        if matches!(outcome, crate::install::Outcome::Uncertain) {
            return Err(E_RECOVERY);
        }
        log!("install: done");
        Ok(0)
    })
}

/// `boot_slot(op, slot, ptr, cap)` (AD19, call 38), the supervisor only: `STATUS` copies the
/// status block to `ptr` (`E_LIMIT` when `cap` is smaller) and returns its length.
fn boot_slot(op: u64, slot: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    use klib::update::{STATUS, STATUS_LEN};
    supervisor()?;
    if op != STATUS {
        return on_load_stack(|| crate::update::boot_slot(op, slot));
    }
    if cap < STATUS_LEN as u64 {
        return Err(E_LIMIT);
    }
    writable(state(), ptr, STATUS_LEN as u64)?;
    let b = on_load_stack(crate::update::status)?;
    copy_out(ptr, &b)?;
    Ok(STATUS_LEN as i64)
}

/// `process_spawn_grant(index, out, flags, mib)` (X2): `process_spawn` with a bound of `mib` MiB
/// instead of 16; the supervisor only, so no other process, confined or not, raises a bound.
/// `E_INVAL` below 16 MiB.
fn process_spawn_grant(index: u64, out: u64, flags: u64, mib: u64) -> Result<i64, i64> {
    supervisor()?;
    let index = image(index)?;
    let bound = mib
        .checked_mul(1 << 20)
        .map(|b| b / PAGE)
        .filter(|&b| b >= vm::PROC_FRAMES)
        .ok_or(E_INVAL)?;
    spawn(None, index, out, flags, None, None, bound)
}

/// Starts a child of the caller (the supervisor, or any process for `app_launch`) from `app`
/// or else image `index`, with its channels and at most `bound` frames, and writes the
/// parent's handles to `out` (AD6 `process_spawn`); all or nothing. A bound above the default
/// that the pool's free frames cannot cover is refused with `E_LIMIT` before anything is made
/// (X2); it is a bound, not a reservation.
fn spawn(
    app: Option<&mut Img>,
    index: usize,
    out: u64,
    flags: u64,
    launch_deadline: Option<u64>,
    confine: Option<Confine>,
    bound: u64,
) -> Result<i64, i64> {
    let k = state();
    if bound > vm::PROC_FRAMES && bound > vm::free_frames() {
        log!(
            "proc grant refused: {} MiB, the pool has {} MiB free",
            (bound * PAGE) >> 20,
            (vm::free_frames() * PAGE) >> 20
        );
        return Err(E_LIMIT);
    }
    // Exactly `SPAWN_STDERR` adds a third channel for the child's standard error (AD7); any
    // other value is AD6's spawn, since callers before #41 left `rdx` unset.
    let n = if flags == SPAWN_STDERR { 3 } else { 2 };
    writable(k, out, 8 * (n as u64 + 1))?;
    if cur(k).handles.free() < n + 1 {
        return Err(E_LIMIT);
    }
    let slot = k.procs.iter().position(Option::is_none).ok_or(E_LIMIT)?;
    // A handle carries its owner's pid in 26 bits (I55).
    if k.next_pid >= handle::TAGS {
        return Err(E_LIMIT);
    }
    // Parent to child, child to parent, then standard error; all count against the child.
    let child_pid = k.next_pid;
    let mut chans = [0u32; 3];
    for i in 0..n {
        match k.chans.create(child_pid) {
            Ok(c) => chans[i] = c,
            Err(e) => {
                close_chans(k, &chans[..i]);
                return Err(e);
            }
        }
    }
    let [down, up, err] = chans;
    // A fresh table has 64 free slots.
    let Some(mut child_handles) = Table::new(child_pid) else {
        close_chans(k, &chans[..n]);
        return Err(E_LIMIT);
    };
    let mut start = [0u64; 4];
    start[STDOUT] = child_handles
        .insert(chan_end(up, handle::SEND))
        .unwrap_or(0);
    start[STDIN] = child_handles
        .insert(chan_end(down, handle::RECV))
        .unwrap_or(0);
    if n == 3 {
        start[STDERR] = child_handles
            .insert(chan_end(err, handle::SEND))
            .unwrap_or(0);
    }
    let installed = app.is_some();
    let mut child = match load(k, slot, app, index, start, bound) {
        Ok(c) => c,
        Err(e) => {
            close_chans(k, &chans[..n]);
            return Err(e);
        }
    };
    child.handles = child_handles;
    child.image_agent = k.restarts.is_some() && matches!(index, 1 | 2);
    child.refs = 1;
    child.launcher = launch_deadline.map(|_| (k.current, cur(k).pid));
    child.confine = confine;
    child.parent = cur(k).pid;
    // No switch during staging. Until this check there is no published child,
    // start record, consumed pid or parent handle. Zero is an ordinary launch.
    if let Some(deadline) = launch_deadline.filter(|d| *d != 0) {
        let (reg, reg_b) = crate::timer::cmos_time();
        let now = klib::date::unix_time(reg, reg_b);
        // Test kernel only. Advance the final clock sample after successful mapping.
        #[cfg(x4_publication_test)]
        let now = now.map(|t| {
            if t < deadline {
                log!("test: launch valid through mapping");
            }
            t.max(deadline)
        });
        if !app::approval_valid(now, deadline) {
            if let Some(space) = child.space.take() {
                space.free();
            }
            vm::kstack_free(slot);
            close_chans(k, &chans[..n]);
            log!("proc launch expired after mapping; child discarded");
            return Err(E_RIGHTS);
        }
    }
    k.next_pid += 1;
    let p = cur(k);
    let wait = Entry {
        kind: Kind::Process,
        rights: handle::WAIT | handle::CANCEL,
        obj: slot as u32,
    };
    // `n + 1` slots were free, so these succeed.
    let hp = p.handles.insert(wait).unwrap_or(0);
    let hs = p.handles.insert(chan_end(down, handle::SEND)).unwrap_or(0);
    let hr = p.handles.insert(chan_end(up, handle::RECV)).unwrap_or(0);
    let he = if n == 3 {
        p.handles.insert(chan_end(err, handle::RECV)).unwrap_or(0)
    } else {
        0
    };
    k.procs[slot] = Some(child);
    copy_out(out, &words(&[hp, hs, hr, he][..n + 1]))?;
    if let Some(p) = &k.procs[slot] {
        if installed {
            started(p, "an installed app", bound);
        } else {
            started(p, &format!("image {index}"), bound);
        }
    }
    Ok(0)
}
