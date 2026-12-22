//! The AD19 boot selector (docs/AD19-Update.md, decision I85): a small UEFI program that finds
//! the disk with the AD19 layout, decides by `klib::update::select` which slot to boot, and
//! starts that slot's kernel from memory with `LoadImage`. It logs `select: ` lines to the
//! firmware console, which OVMF copies to the serial port.
//!
//! Decision 16 (D16): it writes the boot-state record only when built with
//! `KERNEL_NVME=qemu`, and then only to a disk with exactly the layout whose device path ends
//! in a PCI node and an NVMe namespace node, where that PCI device reads 1b36:0010 (QEMU's NVMe
//! model). Every other build or disk is read only: `Disk::io` refuses writes and flushes. Even
//! then it writes only inside the boot-state partition.
#![no_std]
#![no_main]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::fmt::{self, Write};
use core::mem::MaybeUninit;
use core::ptr::{NonNull, null_mut};
use core::time::Duration;
use klib::install::STATE_START;
use klib::journal::Io;
use klib::update::{self, Act, Boot, Header, Mode, NONE, PROFILE_MAX, Record, SLOTS};
use uefi::boot::{
    self, AllocateType, LoadImageSource, MemoryType, OpenProtocolAttributes, OpenProtocolParams,
    ScopedProtocol, SearchType,
};
use uefi::prelude::*;
use uefi::proto::ProtocolPointer;
use uefi::proto::device_path::build::{DevicePathBuilder, media::FilePath};
use uefi::proto::device_path::{
    DevicePath, DevicePathNode, DeviceSubType, DeviceType, LoadedImageDevicePath,
};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::block::BlockIO;
use uefi::proto::media::file::{File, FileAttribute, FileMode, RegularFile};
use uefi::proto::unsafe_protocol;
use uefi::runtime::{self, ResetType};
use uefi::{Identify, cstr16};

const BLK: usize = 512;
const PAGE: usize = 4096;
/// The bounce buffer every transfer passes through, page aligned for any `IoAlign`.
const BOUNCE: usize = 64 << 10;
const LETTER: [char; 2] = ['A', 'B'];

fn qemu_build() -> bool {
    option_env!("KERNEL_NVME") == Some("qemu")
}

fn line(a: fmt::Arguments) {
    uefi::system::with_stdout(|o| {
        let _ = writeln!(o, "select: {a}");
    });
}

macro_rules! log {
    ($($a:tt)*) => {
        line(format_args!($($a)*))
    };
}

/// Boot-services pool memory: `klib`'s `Vec`s need at most 8-byte alignment.
struct Pool;

// SAFETY: `alloc` returns pool memory of at least `l.size()` bytes aligned to 8 or null, and
// `dealloc` frees only what `alloc` returned; boot services stay up while the selector runs.
unsafe impl GlobalAlloc for Pool {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.align() > 8 {
            return null_mut();
        }
        boot::allocate_pool(MemoryType::LOADER_DATA, l.size()).map_or(null_mut(), |p| p.as_ptr())
    }

    unsafe fn dealloc(&self, p: *mut u8, _: Layout) {
        if let Some(p) = NonNull::new(p) {
            // SAFETY: `p` came from `allocate_pool` in `alloc` and is freed once.
            let _ = unsafe { boot::free_pool(p) };
        }
    }
}

#[global_allocator]
static POOL: Pool = Pool;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    log!("panic: {info}");
    loop {
        boot::stall(Duration::from_secs(1));
    }
}

/// Gives back pages that `pages` returned, `b` being their first bytes; whether the firmware
/// took them.
fn free(b: &[u8]) -> bool {
    let Some(p) = NonNull::new(b.as_ptr().cast_mut()) else {
        return false;
    };
    // SAFETY: `b` starts the `b.len().div_ceil(PAGE)` pages `pages` allocated for it, and
    // nothing refers to them any more: no kernel runs and the hand-over table is removed.
    unsafe { boot::free_pages(p, b.len().div_ceil(PAGE)) }.is_ok()
}

/// `n` pages of `LOADER_DATA`, zeroed.
fn pages(n: usize) -> Option<&'static mut [u8]> {
    let p = boot::allocate_pages(AllocateType::AnyPages, MemoryType::LOADER_DATA, n).ok()?;
    // SAFETY: the firmware gave these `n` pages to the selector alone; only `free` gives them
    // back, after their last use.
    let b = unsafe { core::slice::from_raw_parts_mut(p.as_ptr(), n * PAGE) };
    b.fill(0);
    Some(b)
}

/// The prefix of the PCI I/O protocol (UEFI 2.10 section 14.4) up to `Pci.Read`.
#[repr(C)]
struct PciIoFns {
    poll_mem_io_mem_io: [usize; 6],
    pci_read: unsafe extern "efiapi" fn(*mut PciIoFns, u32, u32, usize, *mut u32) -> Status,
}

#[repr(transparent)]
#[unsafe_protocol("4cf5b200-68b8-4ca5-9eec-b23e3f50029a")]
struct PciIo(PciIoFns);

/// Opens `P` on `handle` without taking it from the drivers that use it: an exclusive open
/// would disconnect the partition and file system drivers above a disk.
fn get<P: ProtocolPointer + ?Sized>(handle: Handle) -> Option<ScopedProtocol<P>> {
    let params = OpenProtocolParams {
        handle,
        agent: boot::image_handle(),
        controller: None,
    };
    // SAFETY: the selector never disconnects or uninstalls a protocol, so the interface stays
    // valid while it is open.
    unsafe { boot::open_protocol::<P>(params, OpenProtocolAttributes::GetProtocol) }.ok()
}

/// The nodes of `p` before the first for which `stop` holds, as a device path in `buf`.
fn prefix<'a>(
    p: &DevicePath,
    stop: impl Fn(&DevicePathNode) -> bool,
    buf: &'a mut [MaybeUninit<u8>],
) -> Option<&'a DevicePath> {
    let mut b = DevicePathBuilder::with_buf(buf);
    for n in p.node_iter().take_while(|n| !stop(n)) {
        b = b.push(&n).ok()?;
    }
    b.finalize().ok()
}

/// D16's device check: the path ends in a PCI node and an NVMe namespace node, and that PCI
/// device's configuration space reads vendor 1b36, device 0010.
fn qemu_nvme(path: &DevicePath) -> bool {
    let mut it = path.node_iter();
    let (mut pci, mut ns) = (None, None);
    for n in it.by_ref() {
        (pci, ns) = (ns, Some(n));
    }
    let (Some(pci), Some(ns)) = (pci, ns) else {
        return false;
    };
    if pci.full_type() != (DeviceType::HARDWARE, DeviceSubType::HARDWARE_PCI)
        || ns.full_type()
            != (
                DeviceType::MESSAGING,
                DeviceSubType::MESSAGING_NVME_NAMESPACE,
            )
    {
        return false;
    }
    let mut buf = [MaybeUninit::uninit(); 512];
    let Some(mut p) = prefix(path, |n| core::ptr::eq(n, ns), &mut buf) else {
        return false;
    };
    let Ok(h) = boot::locate_device_path::<PciIo>(&mut p) else {
        return false;
    };
    // The PCI I/O handle must be the device of the PCI node itself.
    if p.node_iter().next().is_some() {
        return false;
    }
    let Some(mut pci) = get::<PciIo>(h) else {
        return false;
    };
    let f = &mut pci.0;
    let mut id = 0u32;
    // SAFETY: `pci_read` is the protocol's `Pci.Read`, called with the protocol itself, width
    // EfiPciIoWidthUint32 (2), offset 0 and one item into `id`.
    let s = unsafe { (f.pci_read)(f, 2, 0, 1, &mut id) };
    s.is_success() && id == 0x0010_1b36
}

/// A whole disk with 512-byte blocks, read through `BlockIO`.
struct Disk {
    blk: ScopedProtocol<BlockIO>,
    last: u64,
    /// The GPT's disk GUID, once `layout` read it.
    guid: [u8; 16],
    /// Set only after every check of D16 passed in a `KERNEL_NVME=qemu` build.
    write: bool,
    bounce: &'static mut [u8],
}

impl Disk {
    fn open(h: Handle) -> Result<Disk, &'static str> {
        let blk = get::<BlockIO>(h).ok_or("no block I/O")?;
        let m = blk.media();
        if m.is_logical_partition() || !m.is_media_present() || m.block_size() as usize != BLK {
            return Err("not a whole disk of 512-byte blocks");
        }
        let last = m.last_block();
        let bounce = pages(BOUNCE / PAGE).ok_or("no memory")?;
        Ok(Disk {
            blk,
            last,
            guid: [0; 16],
            write: false,
            bounce,
        })
    }

    fn io(&mut self, r: Io) -> Result<(), ()> {
        let id = self.blk.media().media_id();
        match r {
            Io::Read(lba, b) => {
                for (k, c) in b.chunks_mut(BOUNCE).enumerate() {
                    let at = lba + (k * BOUNCE / BLK) as u64;
                    let t = &mut self.bounce[..c.len()];
                    self.blk.read_blocks(id, at, t).map_err(|_| ())?;
                    c.copy_from_slice(t);
                }
                Ok(())
            }
            Io::Write(lba, b)
                if self.write && update::within(lba, b.len(), STATE_START, update::STATE_BLKS) =>
            {
                for (k, c) in b.chunks(BOUNCE).enumerate() {
                    let at = lba + (k * BOUNCE / BLK) as u64;
                    let t = &mut self.bounce[..c.len()];
                    t.copy_from_slice(c);
                    self.blk.write_blocks(id, at, t).map_err(|_| ())?;
                }
                Ok(())
            }
            Io::Flush if self.write => self.blk.flush_blocks().map_err(|_| ()),
            _ => Err(()),
        }
    }

    fn read(&mut self, lba: u64, b: &mut [u8]) -> bool {
        self.io(Io::Read(lba, b)).is_ok()
    }

    fn layout(&mut self) -> Result<(), &'static str> {
        let last = self.last;
        let g = klib::gpt::parse(BLK, last, |l, b| self.read(l, b))
            .map_err(|_| "the disk has no valid GPT")?;
        self.guid = g.disk_guid;
        update::layout_ok(&g, last)
    }
}

/// The disk to manage. Installed, it is the selector's own: its loaded image's device path up
/// to the first media node. A `KERNEL_NVME=qemu` build whose own disk lacks the layout (in a
/// test run, the runner's `fat:rw` ESP) takes the first other whole disk with the layout that
/// passes the QEMU check. Writes are enabled only in such a build and after both checks.
fn find(own: &DevicePath) -> Result<Disk, &'static str> {
    let mut buf = [MaybeUninit::uninit(); 1024];
    let path = prefix(own, |n| n.device_type() == DeviceType::MEDIA, &mut buf)
        .ok_or("the selector's device path is too long")?;
    let mut rest = path;
    let mine = boot::locate_device_path::<BlockIO>(&mut rest)
        .ok()
        .filter(|_| rest.node_iter().next().is_none());
    if let Some(h) = mine {
        let mut d = Disk::open(h)?;
        match d.layout() {
            Ok(()) => {
                d.write = qemu_build() && qemu_nvme(path);
                log!("the selector's own disk has the layout");
                return Ok(d);
            }
            Err(e) => log!("the selector's own disk: {e}"),
        }
    }
    // Never let the runner's fallback spend a trial on a different disk while
    // the user is booting the release medium.
    if let Some(kernel) = live_file(cstr16!("EFI\\TOS\\KERNEL.EFI"), update::KERNEL_MAX)? {
        let image =
            live_file(cstr16!("TEMPLEOS.IMG"), update::IMAGE_MAX)?.ok_or("live image missing")?;
        live_menu(own, kernel, image);
    }
    // A damaged release medium must not fall through to another disk.
    if !cfg!(debug_assertions) || !qemu_build() {
        return Err("the selector's own disk does not have the layout");
    }
    // OVMF connects only the devices of QEMU's boot order, and the test disk has no boot index.
    if let Ok(all) = boot::locate_handle_buffer(SearchType::AllHandles) {
        for &h in all.iter() {
            let _ = boot::connect_controller(h, &[], None, true);
        }
    }
    let handles = boot::locate_handle_buffer(SearchType::ByProtocol(&BlockIO::GUID))
        .map_err(|_| "no block devices")?;
    for &h in handles.iter().filter(|&&h| Some(h) != mine) {
        let Ok(mut d) = Disk::open(h) else { continue };
        let Some(p) = get::<DevicePath>(h) else {
            continue;
        };
        if d.layout().is_ok() && qemu_nvme(&p) {
            d.write = true;
            log!("test mode: a QEMU NVMe disk with the layout");
            return Ok(d);
        }
    }
    Err("no disk has the layout")
}

/// Waits up to `ms` milliseconds for a key, which may have been typed before the selector
/// started; returns it and the TSC ticks per millisecond measured meanwhile.
fn key(ms: u64) -> (Option<char>, u64) {
    let t0 = tsc();
    let mut k = None;
    let mut waited = 0;
    while waited < ms {
        if let Ok(Some(key)) = uefi::system::with_stdin(|i| i.read_key()) {
            k = Some(match key {
                uefi::proto::console::text::Key::Printable(c) => char::from(c),
                _ => '\0',
            });
            break;
        }
        boot::stall(Duration::from_millis(10));
        waited += 10;
    }
    (k, tsc().wrapping_sub(t0) / waited.max(1))
}

fn live_file(name: &uefi::CStr16, max: u64) -> Result<Option<&'static [u8]>, &'static str> {
    const ERR: &str = "cannot read live boot files";
    let mut fs = boot::get_image_file_system(boot::image_handle()).map_err(|_| ERR)?;
    let mut root = fs.open_volume().map_err(|_| ERR)?;
    let mut f = match root.open(name, FileMode::Read, FileAttribute::empty()) {
        Err(e) if e.status() == Status::NOT_FOUND => return Ok(None),
        file => file.map_err(|_| ERR)?.into_regular_file().ok_or(ERR)?,
    };
    f.set_position(RegularFile::END_OF_FILE).map_err(|_| ERR)?;
    let len = f.get_position().map_err(|_| ERR)?;
    if !(1..=max).contains(&len) {
        return Err("live file size out of range");
    }
    f.set_position(0).map_err(|_| ERR)?;
    let len = len as usize;
    let buf = pages(len.div_ceil(PAGE)).ok_or("no memory for live files")?;
    let mut at = 0;
    while at < len {
        match f.read(&mut buf[at..len]) {
            Ok(n) if n > 0 && n <= len - at => at += n,
            _ => return Err(ERR),
        }
    }
    Ok(Some(&buf[..len]))
}

/// `KERNEL_ADAM=dev`: the developer test build, whose menus still offer Adam (#775).
const ADAM: bool = match option_env!("KERNEL_ADAM") {
    Some(v) => {
        assert!(matches!(v.as_bytes(), b"dev"), "KERNEL_ADAM takes dev");
        true
    }
    None => false,
};

fn choice() -> char {
    loop {
        if let (Some(c), _) = key(1000) {
            return c.to_ascii_lowercase();
        }
    }
}

fn live_menu(own: &DevicePath, kernel: &'static [u8], image: &'static [u8]) -> ! {
    loop {
        uefi::system::with_stdout(|o| {
            let _ = o.clear();
            let adam = if ADAM { "  [A]  Try Adam\n" } else { "" };
            let install = if qemu_build() {
                "  [I]  Install\n"
            } else {
                "\n  Look-only preview: it has no disk or USB driver and changes no disk.\n"
            };
            let _ = writeln!(
                o,
                "\n  TempleOS   /   Live system\n\n{adam}  [E]  Try Eve\n{install}"
            );
        });
        log!(
            "waiting for {}E{}",
            if ADAM { "A, " } else { "" },
            if qemu_build() { " or I" } else { "" }
        );
        let (text, install): (&[u8], _) = match choice() {
            'a' if ADAM => (b"compatibility", false),
            'e' => (b"modern", false),
            'i' if qemu_build() => {
                log!("Install Eve on a blank QEMU NVMe disk.");
                log!("In Eve, open Install from the launcher to write the disk.");
                log!("Confirm with Y. Any other key cancels.");
                if choice() != 'y' {
                    continue;
                }
                (b"modern", true)
            }
            _ => continue,
        };
        let mut profile = [0; PROFILE_MAX];
        profile[..text.len()].copy_from_slice(text);
        let rec = update::Handover {
            install,
            trial: false,
            forced: false,
            slot: NONE,
            stamp: 0,
            seq: 0,
            disk: [0; 16],
            image: image.as_ptr() as u64,
            image_len: image.len() as u64,
            profile,
            profile_len: text.len(),
        };
        let mut held = [&[][..]; 3];
        let why = boot_kernel(own, kernel, rec, &mut held);
        cleanup(&held);
        log!("live boot failed: {why}");
        log!("press any key to return");
        choice();
    }
}

fn tsc() -> u64 {
    // SAFETY: RDTSC only reads the time-stamp counter.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// The selector's device path with its file node replaced by the live kernel or
/// `\EFI\TOS\SLOTA.EFI` or `SLOTB.EFI`, which does not exist: the firmware resolves the
/// device part to the ESP the selector was started from, which becomes the kernel's device.
fn slot_path<'a>(
    own: &DevicePath,
    slot: u8,
    buf: &'a mut [MaybeUninit<u8>],
) -> Option<&'a DevicePath> {
    let file =
        |n: &DevicePathNode| n.full_type() == (DeviceType::MEDIA, DeviceSubType::MEDIA_FILE_PATH);
    let name = if slot == NONE {
        cstr16!("\\EFI\\TOS\\KERNEL.EFI")
    } else if slot == 0 {
        cstr16!("\\EFI\\TOS\\SLOTA.EFI")
    } else {
        cstr16!("\\EFI\\TOS\\SLOTB.EFI")
    };
    let mut b = DevicePathBuilder::with_buf(buf);
    for n in own.node_iter().take_while(|n| !file(n)) {
        b = b.push(&n).ok()?;
    }
    b.push(&FilePath { path_name: name }).ok()?.finalize().ok()
}

/// `len` bytes of slot `s` from block `at`, read into `LOADER_DATA` pages of their own and
/// checked against `sha`, so the bytes handed on are the bytes hashed.
fn part(
    d: &mut Disk,
    s: usize,
    at: u64,
    len: u64,
    sha: &[u8; 32],
) -> Result<&'static mut [u8], &'static str> {
    let len = len as usize; // at most 112 MiB: `Header::decode` checked it
    let buf = pages(len.div_ceil(PAGE)).ok_or("no memory for the slot")?;
    let why = if !d.read(SLOTS[s] + at, &mut buf[..len.div_ceil(BLK) * BLK]) {
        "the slot cannot be read"
    } else if update::sha256(&buf[..len]) != *sha {
        "the slot differs from its digests"
    } else {
        return Ok(&mut buf[..len]);
    };
    free(&buf[..len]);
    Err(why)
}

/// `\PROFILE.TXT` of the selector's own volume, at most 64 bytes; empty when the volume says
/// it does not exist.
fn profile() -> Result<([u8; PROFILE_MAX], usize), &'static str> {
    const UNREADABLE: &str = "\\PROFILE.TXT cannot be read";
    let mut out = [0; PROFILE_MAX + 1];
    let mut fs = boot::get_image_file_system(boot::image_handle()).map_err(|_| UNREADABLE)?;
    let mut root = fs.open_volume().map_err(|_| UNREADABLE)?;
    let file = match root.open(
        cstr16!("PROFILE.TXT"),
        FileMode::Read,
        FileAttribute::empty(),
    ) {
        Err(e) if e.status() == Status::NOT_FOUND => return Ok(([0; PROFILE_MAX], 0)),
        f => f.map_err(|_| UNREADABLE)?,
    };
    let mut file = file.into_regular_file().ok_or(UNREADABLE)?;
    let mut n = 0;
    while n <= PROFILE_MAX {
        match file.read(&mut out[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return Err(UNREADABLE),
        }
    }
    if n > PROFILE_MAX {
        return Err("\\PROFILE.TXT is over 64 bytes");
    }
    let mut p = [0; PROFILE_MAX];
    p.copy_from_slice(&out[..PROFILE_MAX]);
    Ok((p, n))
}

static HANDOVER: uefi::Guid = uefi::Guid::from_bytes(update::HANDOVER_GUID);

/// Reads the slot's kernel and image into `LOADER_DATA` pages and checks them against the
/// header's digests, hands the image, the profile and the slot over in a configuration table
/// (docs/AD19-Update.md "Hand-over to the kernel"), and starts the kernel. `forced` replaces
/// `\PROFILE.TXT` for one boot (the menu's `c` or `e`). Returns only on failure, having given
/// back the table and the pages, so the menu can try again (#340). The firmware unloads a
/// kernel that ran and returned, as it does every application; a kernel the firmware refused
/// to start (a security violation, an unsupported image) is unloaded here.
fn start(
    d: &mut Disk,
    own: &DevicePath,
    b: Boot,
    h: &Header,
    forced: Option<&str>,
) -> &'static str {
    let mut held: [&[u8]; 3] = [&[]; 3];
    let why = launch(d, own, b, h, forced, &mut held);
    cleanup(&held);
    why
}

fn cleanup(held: &[&[u8]; 3]) {
    // SAFETY: a null table removes the selector's entry, if there is one.
    let _ = unsafe { boot::install_configuration_table(&HANDOVER, null_mut()) };
    // An empty slot was never filled; its dangling pointer is not a page to give back.
    let taken = held.iter().filter(|b| !b.is_empty());
    let freed = taken.clone().filter(|b| free(b)).count();
    log!("gave back {freed} of {} page allocations", taken.count());
}

/// `start` without the clean-up: records in `held` the pages it takes.
fn launch(
    d: &mut Disk,
    own: &DevicePath,
    b: Boot,
    h: &Header,
    forced: Option<&str>,
    held: &mut [&'static [u8]; 3],
) -> &'static str {
    let s = usize::from(b.slot);
    let kernel = match part(d, s, update::KERNEL_AT, h.kernel_len, &h.kernel_sha) {
        Ok(k) => &*k,
        Err(e) => return e,
    };
    held[0] = kernel;
    let image = match part(d, s, update::IMAGE_AT, h.image_len, &h.image_sha) {
        Ok(i) => &*i,
        Err(e) => return e,
    };
    held[1] = image;
    let (profile, profile_len) = if let Some(text) = forced {
        let mut p = [0; PROFILE_MAX];
        p[..text.len()].copy_from_slice(text.as_bytes());
        (p, text.len())
    } else {
        match profile() {
            Ok(p) => p,
            Err(e) => return e,
        }
    };
    let seq = update::read_state(&mut |r| d.io(r))
        .and_then(|st| st.winner)
        .map_or(0, |(_, r)| r.seq);
    let rec = update::Handover {
        install: false,
        trial: b.trial,
        forced: forced.is_some(),
        image: image.as_ptr() as u64,
        image_len: image.len() as u64,
        slot: b.slot,
        stamp: h.stamp,
        seq,
        profile,
        profile_len,
        disk: d.guid,
    };
    boot_kernel(own, kernel, rec, held)
}

fn boot_kernel(
    own: &DevicePath,
    kernel: &[u8],
    rec: update::Handover,
    held: &mut [&'static [u8]; 3],
) -> &'static str {
    let Some(page) = pages(1) else {
        return "no memory for the hand-over";
    };
    page[..update::HANDOVER_LEN].copy_from_slice(&rec.encode());
    held[2] = page;
    // SAFETY: the page is LOADER_DATA that `start` frees only after removing the table, when
    // the kernel has returned, so the table stays valid for the kernel; the GUID is a static.
    if unsafe { boot::install_configuration_table(&HANDOVER, page.as_ptr().cast()) }.is_err() {
        return "the hand-over table cannot be installed";
    }
    log!(
        "hand-over: image {} bytes, profile {} bytes, record sequence {}",
        rec.image_len,
        rec.profile_len,
        rec.seq
    );
    let mut pbuf = [MaybeUninit::uninit(); 1024];
    let Some(path) = slot_path(own, rec.slot, &mut pbuf) else {
        return "the selector's device path is too long";
    };
    let len = kernel.len();
    let src = LoadImageSource::FromBuffer {
        buffer: kernel,
        file_path: Some(path),
    };
    let child = match boot::load_image(boot::image_handle(), src) {
        Ok(c) => c,
        Err(_) => return "the firmware does not load the kernel",
    };
    let device = |h| {
        boot::open_protocol_exclusive::<LoadedImage>(h)
            .ok()?
            .device()
    };
    let (mine, its) = (device(boot::image_handle()), device(child));
    if rec.slot == NONE {
        if mine.is_none() || its != mine {
            let _ = boot::unload_image(child);
            return "live kernel device mismatch";
        }
        log!("starting live kernel, install={}", rec.install);
    } else {
        let s = usize::from(rec.slot);
        log!(
            "slot {}'s kernel loaded, {len} bytes; its device is {} ESP",
            LETTER[s],
            if mine.is_some() && its == mine {
                "the selector's"
            } else {
                "not the selector's"
            }
        );
        log!(
            "starting slot {}{}",
            LETTER[s],
            if rec.trial { " as a trial" } else { "" }
        );
    }
    match boot::start_image(child) {
        Ok(()) => "the kernel returned",
        Err(_) => {
            // A kernel that never ran is still loaded. One that ran and returned an error is
            // gone already: its handle is then invalid and the firmware refuses the unload.
            let _ = boot::unload_image(child);
            "the kernel did not start"
        }
    }
}

/// The version line of a slot's manifest.
fn version(d: &mut Disk, s: usize, h: &Header) -> Option<([u8; 64], usize)> {
    let mut m = [0; update::MANIFEST_MAX];
    if !d.read(SLOTS[s] + update::MANIFEST_AT, &mut m) {
        return None;
    }
    let v = update::parse(&m[..h.manifest_len as usize]).ok()?.version;
    let mut out = [0; 64];
    out[..v.len()].copy_from_slice(v);
    Some((out, v.len()))
}

/// The text-only menu: each slot's state, version and whether it verifies; `a` or `b` boots a
/// slot that is confirmed and vouched, making it the active one; `e` boots the active slot as
/// Eve without writing the record, and `c` as Adam only in a `KERNEL_ADAM=dev` build; `r`
/// restarts.
fn menu(mut disk: Option<&mut Disk>, own: &DevicePath, why: &str) -> ! {
    log!("menu: {why}");
    loop {
        let mut st = None;
        let mut hs = [None, None];
        if let Some(d) = disk.as_deref_mut() {
            st = update::read_state(&mut |r| d.io(r));
            let w = st.and_then(|s| s.winner).map(|(_, r)| r);
            for (s, h) in hs.iter_mut().enumerate() {
                let v = update::verify(|l, b| d.read(SLOTS[s] + l, b));
                let trial = [
                    "trial, 0 tries left",
                    "trial, 1 try left",
                    "trial, 2 tries left",
                ];
                let what = match &w {
                    None => "no record",
                    Some(w) if w.active as usize == s => "active",
                    Some(w) if w.trial as usize == s => trial[usize::from(w.tries.min(2))],
                    Some(w) if w.failed as usize == s => "failed",
                    Some(w) if w.confirmed & 1 << s != 0 => "confirmed",
                    Some(_) => "not confirmed",
                };
                match &v {
                    Ok(x) => {
                        let (vb, vn) = version(d, s, x).unwrap_or(([b'?'; 64], 1));
                        let ver = core::str::from_utf8(&vb[..vn]).unwrap_or("?");
                        log!("menu: slot {} {what}, version {ver}, verifies", LETTER[s]);
                    }
                    Err(e) => log!("menu: slot {} {what}, {e}", LETTER[s]),
                }
                *h = v.ok();
            }
        }
        log!("menu: a or b boots that slot if confirmed and vouched");
        if ADAM {
            log!("menu: active slot for one boot: [c] Adam  [e] Eve");
        } else {
            log!("menu: active slot for one boot: [e] Eve");
        }
        log!("menu: [r] Restart");
        let c = choice();
        let w = st.and_then(|s| s.winner).map(|(_, r)| r);
        let (s, forced) = match (c, &w) {
            ('r', _) => runtime::reset(ResetType::COLD, Status::SUCCESS, None),
            ('a', _) => (0, None),
            ('b', _) => (1, None),
            ('c', Some(w)) if ADAM => (w.active as usize, Some(("Adam", "compatibility"))),
            ('e', Some(w)) => (w.active as usize, Some(("Eve", "modern"))),
            ('c', None) if ADAM => {
                log!("menu: there is no active slot");
                continue;
            }
            ('e', None) => {
                log!("menu: there is no active slot");
                continue;
            }
            _ => continue,
        };
        let (Some(d), Some(w), Some(h)) = (disk.as_deref_mut(), w, hs[s]) else {
            let why = if disk.is_some() && w.is_none() {
                ": there is no valid boot-state record"
            } else {
                ""
            };
            log!("menu: slot {} cannot be booted{why}", LETTER[s]);
            continue;
        };
        if w.confirmed & 1 << s == 0 || w.stamps[s] != h.stamp {
            log!("menu: slot {} is not confirmed and vouched", LETTER[s]);
            continue;
        }
        // Profile overrides leave a pending trial and its tries untouched.
        let mut tried = false;
        if let Some(st) =
            st.filter(|_| forced.is_none() && (w.active as usize != s || w.trial != NONE))
        {
            let r: Record = w.make_active(s as u8);
            tried = true;
            if !update::write_record(&st, &r, &mut |q| d.io(q)) {
                log!("menu: the record was not written");
            }
        }
        let b = Boot {
            slot: s as u8,
            trial: false,
        };
        if let Some((name, _)) = forced {
            log!("menu: slot {} with {name}, this boot only", LETTER[s]);
        }
        log!(
            "menu: {}",
            start(d, own, b, &h, forced.map(|(_, text)| text))
        );
        // The choice holds only for a slot that started: otherwise the record as it was is
        // written again, so an unattended boot does not pick the failed slot (#416). A write
        // that failed at its flush may have landed, so `restore` reads before it writes (#421).
        if tried {
            log!(
                "menu: the record {}",
                match update::restore(&w, &mut |q| d.io(q)) {
                    Some(true) => "was written back",
                    Some(false) => "is unchanged",
                    None => "was not written back",
                }
            );
        }
    }
}

#[entry]
fn main() -> Status {
    log!(
        "started, {}",
        if qemu_build() {
            "a KERNEL_NVME=qemu build"
        } else {
            "a build that never writes"
        }
    );
    let Ok(own) = boot::open_protocol_exclusive::<LoadedImageDevicePath>(boot::image_handle())
    else {
        log!("no loaded image device path");
        return Status::LOAD_ERROR;
    };
    let mut disk = match find(&own) {
        Ok(d) => Some(d),
        Err(e) => {
            log!("{e}");
            None
        }
    };
    log!("any key opens the menu");
    let (k, per_ms) = key(2000);
    let Some(d) = disk.as_mut() else {
        menu(None, &own, "no disk to boot from")
    };
    if k.is_some() {
        menu(Some(d), &own, "a key was pressed")
    }
    let mode = if d.write { Mode::Write } else { Mode::ReadOnly };
    let t0 = tsc();
    let sel = update::select(mode, |r| d.io(r));
    let ms = tsc().wrapping_sub(t0) / per_ms.max(1);
    for (s, v) in sel.slots.iter().enumerate() {
        match v {
            Some(Ok(h)) => {
                let bytes = u64::from(h.manifest_len) + h.kernel_len + h.image_len;
                log!("slot {} verifies, {bytes} bytes", LETTER[s]);
            }
            Some(Err(e)) => log!("slot {}: {e}", LETTER[s]),
            None => {}
        }
    }
    log!("decided in {ms} ms ({mode:?})");
    let why = match sel.act {
        Act::Boot(b) => match sel.slots[usize::from(b.slot)] {
            Some(Ok(h)) => start(d, &own, b, &h, None),
            _ => "the slot to boot was not verified",
        },
        Act::Menu(why) => why,
        Act::Write(..) => "the decision did not finish",
    };
    menu(Some(d), &own, why)
}
