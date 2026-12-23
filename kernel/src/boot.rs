//! Everything taken from the firmware before `ExitBootServices`.
//! It replaces the BIOS calls of `Kernel/KStart16.HC:80-151`.
use crate::log;
use desktop::display::{self, Mode, Pick};
use klib::update::{self, HANDOVER_LEN, Handover};
use uefi::boot::{self, AllocateType, MemoryType};
use uefi::mem::memory_map::{MemoryMap, MemoryMapOwned};
use uefi::proto::console::gop::{GraphicsOutput, ModeInfo, PixelFormat};
use uefi::proto::device_path::{DevicePath, messaging::NvmeNamespace};
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::file::{File, FileAttribute, FileMode, RegularFile};
use uefi::proto::{ProtocolPointer, unsafe_protocol};
use uefi::runtime::{self, Time};
use uefi::table::cfg::ConfigTableEntry;

const PAGE: u64 = 4096;
const MB: u64 = 1 << 20;

#[derive(Clone, Copy)]
pub struct FrameBuffer {
    pub base: u64,
    pub size: u64,
    pub width: usize,
    pub height: usize,
    /// Pixels per scan line; at least `width`.
    pub stride: usize,
    /// Byte order of a pixel: blue first when set, red first otherwise.
    pub bgr: bool,
}

/// The modern profile's screen (AD11): the GOP mode chosen and set before `ExitBootServices`
/// by `desktop::display::choose`, and a back buffer of the frame buffer's geometry.
pub struct Display {
    pub fb: FrameBuffer,
    /// `stride * height` pixels in pages of their own that stay allocated.
    pub back: &'static mut [u32],
    /// The mode set, why, the modes the firmware offered and how many of them were usable.
    pub mode: usize,
    pub pick: Pick,
    pub offered: usize,
    pub usable: usize,
    pub request: Result<Option<display::Request>, &'static str>,
    pub scale: usize,
    pub resolutions: [(u16, u16); MAX_MODES],
    /// `\Fonts\Sans.TTF` and `\Fonts\Mono.TTF`, at most `desktop::look::FONT_MAX` bytes each:
    /// the desktop's faces (docs/AD12-Look.md), `Ok(None)` without the file.
    pub fonts: [Result<Option<&'static [u8]>, &'static str>; 2],
}

pub struct BootInfo {
    pub fb: FrameBuffer,
    /// Set in the modern profile only; the compatibility profile keeps the firmware's mode.
    pub display: Option<Display>,
    /// Display-specific admission. An AD19 handover alone cannot grant it.
    pub display_disk: Option<display::DisplayDisk>,
    /// The final firmware memory map. Every descriptor is page aligned and does not wrap.
    pub map: MemoryMapOwned,
    /// End of the highest RAM descriptor.
    pub ram_top: u64,
    /// Address of the ACPI root pointer structure.
    pub acpi_rsdp: u64,
    /// `None` when the firmware clock is missing or holds an invalid date.
    pub time: Option<Time>,
    /// Reserved page below 1 MB for AP startup; zero means single-core fallback.
    /// The original uses 0x97000 (`Kernel/MultiProc.HC:283`).
    pub low_page: u64,
    /// `\Test.HC` of the boot volume, if it is there: HolyC text the kernel runs once the
    /// compiler is up, which is how the tests feed it programs.
    pub test: Option<&'static [u8]>,
    /// `\Profile.TXT` of the boot volume, at most 64 bytes: the boot profile (`klib::profile`).
    /// `Ok(None)` when the volume says it is missing; `Err` when it is there but unusable.
    /// Under the AD19 selector, the profile text of the hand-over instead.
    pub profile: Result<Option<&'static [u8]>, &'static str>,
    /// `TempleOS.IMG` of the boot volume: the RedSea image that becomes the RAM disk. Under
    /// the AD19 selector, the image it verified and handed over.
    pub image: Option<&'static mut [u8]>,
    /// The AD19 selector's hand-over (docs/AD19-Update.md), when it started this kernel.
    pub handover: Option<Handover>,
    /// Live media never mount a persistent drive or participate in slot updates.
    pub live: bool,
    /// The boot volume's files the installer copies; read only in a `KERNEL_NVME=qemu`
    /// build.
    pub install: crate::install::Source,
}

impl BootInfo {
    /// Size and highest end of conventional memory, the only memory phase 3 treats as usable.
    pub fn usable(&self) -> (u64, u64) {
        let (mut bytes, mut end) = (0, 0);
        for d in self
            .map
            .entries()
            .filter(|d| d.ty == MemoryType::CONVENTIONAL)
        {
            bytes += d.page_count * PAGE;
            end = end.max(d.phys_start + d.page_count * PAGE);
        }
        (bytes, end)
    }

    pub fn log(&self) {
        let fb = &self.fb;
        let order = if fb.bgr { "BGR" } else { "RGB" };
        log!(
            "frame buffer: {}x{} stride {} {} at {:#x}, {} bytes",
            fb.width,
            fb.height,
            fb.stride,
            order,
            fb.base,
            fb.size
        );
        log!(
            "memory map: {} entries, {} MB usable, RAM ends at {:#x}",
            self.map.len(),
            self.usable().0 / MB,
            self.ram_top
        );
        // Every descriptor, for comparing machine sizes (docs/G8-Lowmem.md).
        if option_env!("KERNEL_TRACE").is_some() {
            for d in self.map.entries() {
                log!("mmap {:?} {:#x} {} pages", d.ty, d.phys_start, d.page_count);
            }
        }
        log!("ACPI root pointer: {:#x}", self.acpi_rsdp);
        match &self.time {
            Some(t) => log!("time: {t}"),
            None => log!("time: not available"),
        }
        log!("low memory page: {:#x}", self.low_page);
        if self.live {
            log!("hand-over: live, installer={}", self.install.efi.is_some());
        }
        if let Some(h) = &self.handover {
            log!(
                "hand-over: slot {}{}, stamp {:#018x}, record sequence {}, image {} bytes at {:#x}, profile {} bytes",
                if h.slot == 0 { 'A' } else { 'B' },
                if h.trial { " as a trial" } else { "" },
                h.stamp,
                h.seq,
                h.image_len,
                h.image,
                h.profile_len
            );
        }
    }
}

fn frame_buffer() -> Result<FrameBuffer, &'static str> {
    let handle = boot::get_handle_for_protocol::<GraphicsOutput>()
        .map_err(|_| "no graphics output protocol")?;
    let mut gop = boot::open_protocol_exclusive::<GraphicsOutput>(handle)
        .map_err(|_| "cannot open graphics output")?;
    let info = gop.current_mode_info();
    let bgr = match info.pixel_format() {
        PixelFormat::Rgb => false,
        PixelFormat::Bgr => true,
        _ => return Err("frame buffer is not 32-bit RGB or BGR"),
    };
    let (width, height) = info.resolution();
    let stride = info.stride();
    let mut buffer = gop.frame_buffer();
    let fb = FrameBuffer {
        base: buffer.as_mut_ptr() as u64,
        size: buffer.size() as u64,
        width,
        height,
        stride,
        bgr,
    };
    let needed = (stride as u64)
        .checked_mul(height as u64)
        .and_then(|n| n.checked_mul(4));
    if fb.base == 0
        || fb.base.checked_add(fb.size).is_none()
        || width == 0
        || height == 0
        || stride < width
        || needed.is_none_or(|n| n > fb.size)
    {
        return Err("frame buffer geometry is inconsistent");
    }
    Ok(fb)
}

/// GOP modes past this many are not considered.
pub const MAX_MODES: usize = 64;

fn mode_of(info: &ModeInfo) -> Mode {
    let (width, height) = info.resolution();
    let bgr = match info.pixel_format() {
        PixelFormat::Rgb => Some(false),
        PixelFormat::Bgr => Some(true),
        _ => None,
    };
    Mode {
        width,
        height,
        stride: info.stride(),
        bgr,
    }
}

/// GetProtocol leaves the partition and file system drivers attached.
fn protocol<P: ProtocolPointer + ?Sized>(handle: uefi::Handle) -> Option<boot::ScopedProtocol<P>> {
    let params = boot::OpenProtocolParams {
        handle,
        agent: boot::image_handle(),
        controller: None,
    };
    // SAFETY: collection never disconnects or uninstalls these interfaces.
    // The caller drops each borrow before leaving firmware.
    unsafe { boot::open_protocol::<P>(params, boot::OpenProtocolAttributes::GetProtocol) }.ok()
}

// UEFI 2.10 section 14.4, EFI_PCI_IO_PROTOCOL through GetLocation.
#[repr(C)]
#[unsafe_protocol("4cf5b200-68b8-4ca5-9eec-b23e3f50029a")]
struct PciIo {
    prefix: [usize; 6],
    read: unsafe extern "efiapi" fn(*mut PciIo, u32, u32, usize, *mut u32) -> uefi::Status,
    // Pci.Write, CopyMem, Map, Unmap, AllocateBuffer, FreeBuffer, Flush.
    before_location: [usize; 7],
    get_location: unsafe extern "efiapi" fn(
        *mut PciIo,
        *mut usize,
        *mut usize,
        *mut usize,
        *mut usize,
    ) -> uefi::Status,
}

fn qemu_namespace(mut path: &DevicePath) -> Option<display::Namespace> {
    let handle = boot::locate_device_path::<PciIo>(&mut path).ok()?;
    let mut nodes = path.node_iter();
    let ns: &NvmeNamespace = nodes.next()?.try_into().ok()?;
    if nodes.next().is_some() {
        return None;
    }
    let mut pci = protocol::<PciIo>(handle)?;
    let mut id = 0;
    // SAFETY: the protocol's Pci.Read reads one Uint32 at PCI offset zero
    // into the aligned local, with the protocol itself as This.
    let status = unsafe { (pci.read)(&mut *pci, 2, 0, 1, &mut id) };
    if !status.is_success() || id != 0x0010_1b36 {
        return None;
    }
    let (mut segment, mut bus, mut device, mut function) =
        (usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    // SAFETY: this is the same open PCI I/O protocol as Pci.Read. GetLocation
    // takes This and four distinct, writable UINTN outputs, valid for this call.
    let status = unsafe {
        (pci.get_location)(
            &mut *pci,
            &mut segment,
            &mut bus,
            &mut device,
            &mut function,
        )
    };
    if !status.is_success() {
        return None;
    }
    display::Namespace::firmware(segment, bus, device, function, ns.namespace_identifier())
}

/// `KERNEL_ADAM=dev`: the developer test build, the only kernel that boots the compatibility
/// profile (Adam) and whose missing `Profile.TXT` still means compatibility (#775).
pub const ADAM: bool = match option_env!("KERNEL_ADAM") {
    Some(v) => {
        assert!(crate::nvme::same(v, "dev"), "KERNEL_ADAM takes dev");
        true
    }
    None => false,
};

/// The profile a `Profile.TXT` (`None`: missing) selects in this kernel: Eve without one,
/// and compatibility refused, unless this is the `ADAM` build (I54, #775).
pub fn profile(file: Option<&[u8]>) -> Result<klib::profile::Profile, &'static str> {
    use klib::profile::{Profile, admit, select};
    let default = if ADAM {
        Profile::Compatibility
    } else {
        Profile::Modern
    };
    select(file, default).and_then(|p| admit(p, ADAM))
}

/// Match whole volumes by GUID and layout before resolving the sole match's
/// QEMU namespace. No kernel heap, journal replay or firmware writes here.
/// Unless the selector's menu forced the profile, a usable `C:/Modern/Profile.TXT` replaces
/// `profile` (GUI20); one that cannot be used is logged and ignored. With the modern profile
/// the display choice follows, with `esp`'s request.
fn installed_boot(
    disk: &[u8; 16],
    forced: bool,
    profile: Result<Option<&'static [u8]>, &'static str>,
    esp: impl FnOnce() -> Result<Option<display::Request>, &'static str>,
) -> (
    Result<Option<&'static [u8]>, &'static str>,
    Option<display::BootChoice>,
) {
    use uefi::Identify;
    use uefi::boot::SearchType;
    use uefi::proto::media::block::BlockIO;
    #[repr(align(4096))]
    struct Sector([u8; 512]);
    let mut buf = Sector([0; 512]);
    let mut read = |blk: &mut BlockIO, id, at, out: &mut [u8; 512]| {
        if blk.read_blocks(id, at, &mut buf.0).is_err() {
            return false;
        }
        *out = buf.0;
        true
    };
    let mut handles = [core::mem::MaybeUninit::uninit(); 128];
    // Failure (including more handles than the bound) admits no disk.
    let all = boot::locate_handle(SearchType::ByProtocol(&BlockIO::GUID), &mut handles)
        .unwrap_or_default();
    let candidates = all.iter().filter_map(|&handle| {
        let mut blk = protocol::<BlockIO>(handle)?;
        let media = blk.media();
        if media.is_logical_partition()
            || !media.is_media_present()
            || media.block_size() != 512
            || media.io_align() > 4096
        {
            return None;
        }
        let last = media.last_block();
        let id = media.media_id();
        let layout = display::display_disk(disk, last, |at, out| read(&mut blk, id, at, out))?;
        Some((handle, (layout, blk, id)))
    });
    let mut selected = display::unique_namespace(candidates, |handle| {
        let path = protocol::<DevicePath>(handle)?;
        qemu_namespace(&path)
    });
    let mut profile = profile;
    if let Ok((_, (layout, blk, id))) = &mut selected
        && !forced
    {
        let file = display::installed_file(
            display::PROFILE_FILE,
            klib::install::DATA_START,
            layout.journal_start(),
            |at, out| read(blk, *id, at, out),
        );
        let chosen = file.and_then(|f| f.map(|(b, n)| self::profile(Some(&b[..n]))).transpose());
        match chosen {
            Ok(None) => {}
            Ok(Some(p)) => {
                log!("boot profile: C:/Modern/Profile.TXT chooses {p:?}");
                profile = Ok(Some(match p {
                    klib::profile::Profile::Compatibility => b"compatibility",
                    klib::profile::Profile::Modern => b"modern",
                }));
            }
            Err(e) => log!("boot profile: C:/Modern/Profile.TXT {e}; ignored"),
        }
    }
    if profile.and_then(self::profile) != Ok(klib::profile::Profile::Modern) {
        return (profile, None);
    }
    let choice = display::boot_choice(*disk, selected, esp(), |(layout, mut blk, id)| {
        display::installed_request(
            klib::install::DATA_START,
            layout.journal_start(),
            |at, out| read(&mut blk, id, at, out),
        )
    });
    (profile, Some(choice))
}

/// Shows why the boot stops while the firmware still runs and no screen is armed.
fn firmware_notice(why: &str) {
    uefi::system::with_stdout(|out| {
        let _ = core::fmt::Write::write_fmt(out, format_args!("\nTempleOS stopped: {why}\n"));
    });
}

/// Chooses and sets the modern profile's GOP mode, then allocates its back buffer.
fn modern_display(
    request: Result<Option<display::Request>, &'static str>,
) -> Result<Display, &'static str> {
    let handle = boot::get_handle_for_protocol::<GraphicsOutput>()
        .map_err(|_| "no graphics output protocol")?;
    let mut gop = boot::open_protocol_exclusive::<GraphicsOutput>(handle)
        .map_err(|_| "cannot open graphics output")?;
    let current = mode_of(&gop.current_mode_info());
    let mut found = [None; MAX_MODES];
    let mut modes = [Mode::default(); MAX_MODES];
    let mut offered = 0;
    for (i, m) in gop.modes().take(MAX_MODES).enumerate() {
        modes[i] = mode_of(m.info());
        found[i] = Some(m);
        offered = i + 1;
    }
    let modes = &modes[..offered];
    let usable = modes.iter().filter(|m| display::usable(m)).count();
    let cur = modes.iter().position(|m| *m == current);
    let want = request.ok().flatten();
    let (mode, pick) = display::choose(modes, cur, want.map(|r| (r.width, r.height)))
        .ok_or("no GOP mode is 32-bit RGB or BGR within the display limits")?;
    if Some(mode) != cur {
        let m = found[mode].as_ref().ok_or("GOP mode vanished")?;
        gop.set_mode(m).map_err(|_| "cannot set the GOP mode")?;
    }
    drop(gop);
    let fb = frame_buffer()?;
    let m = modes[mode];
    if (fb.width, fb.height, fb.stride, Some(fb.bgr)) != (m.width, m.height, m.stride, m.bgr) {
        return Err("the GOP mode set differs from the one chosen");
    }
    let bytes = display::bytes(fb.width, fb.height, fb.stride)?;
    let mem = boot::allocate_pages(
        AllocateType::AnyPages,
        MemoryType::LOADER_DATA,
        bytes.div_ceil(PAGE as usize),
    )
    .map_err(|_| "no memory for the display's back buffer")?;
    // SAFETY: the pages were just allocated for this, are page aligned, writable and never freed;
    // they are zeroed before the slice is made, so every `u32` is initialised. Nothing reuses
    // them: the modern profile's heap and frame pool take only CONVENTIONAL memory.
    let back = unsafe {
        mem.as_ptr().write_bytes(0, bytes);
        core::slice::from_raw_parts_mut(mem.as_ptr().cast::<u32>(), bytes / 4)
    };
    let font = |name| load(name, desktop::look::FONT_MAX).map(|f| f.map(|b| &*b));
    let mut resolutions = [(0, 0); MAX_MODES];
    for (dst, m) in resolutions
        .iter_mut()
        .zip(modes.iter().filter(|m| display::usable(m)))
    {
        *dst = (m.width as u16, m.height as u16);
    }
    let scale = want
        .filter(|_| pick == Pick::Requested)
        .map_or_else(|| display::ui_scale(fb.width, fb.height), |r| r.scale);
    Ok(Display {
        resolutions,
        scale,
        fb,
        back,
        mode,
        pick,
        offered,
        usable,
        request,
        fonts: [
            font(uefi::cstr16!("Fonts\\Sans.TTF")),
            font(uefi::cstr16!("Fonts\\Mono.TTF")),
        ],
    })
}

fn acpi_rsdp() -> Result<u64, &'static str> {
    let map = boot::memory_map(MemoryType::LOADER_DATA).map_err(|_| "no RSDP memory map")?;
    let signed = |addr| {
        if !crate::acpi_span::contains(&map, addr, 8, 1 << 47) {
            return false;
        }
        // SAFETY: the signature is wholly inside identity-mapped ACPI RAM
        // under UEFI. The final memory map is checked again after exit.
        unsafe { (addr as *const [u8; 8]).read_unaligned() == *b"RSD PTR " }
    };
    // An entry without the signature is skipped, so a bad ACPI 2.0 entry falls back to the ACPI 1.0 one.
    let find = |guid| {
        uefi::system::with_config_table(|t| {
            t.iter()
                .filter(|e| e.guid == guid)
                .map(|e| e.address as u64)
                .find(|&addr| signed(addr))
        })
    };
    find(ConfigTableEntry::ACPI2_GUID)
        .or_else(|| find(ConfigTableEntry::ACPI_GUID))
        .ok_or("no ACPI root pointer with a signature")
}

/// The content of a file of at most `max` bytes in the root directory of the volume the
/// kernel was started from, in pages of its own that stay allocated. `Ok(None)` only when
/// the volume says the file does not exist; every other failure is an error.
fn load(name: &uefi::CStr16, max: usize) -> Result<Option<&'static mut [u8]>, &'static str> {
    const UNREADABLE: &str = "cannot be read";
    let mut fs = boot::get_image_file_system(boot::image_handle()).map_err(|_| UNREADABLE)?;
    let mut root = fs.open_volume().map_err(|_| UNREADABLE)?;
    let file = match root.open(name, FileMode::Read, FileAttribute::empty()) {
        Err(e) if e.status() == uefi::Status::NOT_FOUND => return Ok(None),
        file => file.map_err(|_| UNREADABLE)?,
    };
    let mut file = file.into_regular_file().ok_or("is a directory")?;
    file.set_position(RegularFile::END_OF_FILE)
        .map_err(|_| UNREADABLE)?;
    let size = file.get_position().map_err(|_| UNREADABLE)?;
    let size = usize::try_from(size)
        .ok()
        .filter(|&s| s <= max)
        .ok_or("is too large")?;
    file.set_position(0).map_err(|_| UNREADABLE)?;
    let pages = size.div_ceil(PAGE as usize).max(1);
    let mem = boot::allocate_pages(AllocateType::AnyPages, MemoryType::LOADER_DATA, pages)
        .map_err(|_| "does not fit in memory")?;
    // SAFETY: the pages were just allocated for this, are writable and are never freed.
    let buf = unsafe { core::slice::from_raw_parts_mut(mem.as_ptr(), size) };
    let mut done = 0;
    while done < size {
        match file.read(&mut buf[done..]) {
            Ok(n) if n > 0 => done += n,
            _ => return Err(UNREADABLE),
        }
    }
    Ok(Some(buf))
}

/// The decoded hand-over and its profile text.
type HandoverFound = (Handover, &'static [u8]);

/// The AD19 hand-over table, when the selector installed one: decoded from a copy in a page of
/// the kernel's own, so the profile text it lends stays put. A table
/// that is not inside one `LOADER_DATA` descriptor or does not decode halts the boot.
fn handover() -> Result<Option<HandoverFound>, &'static str> {
    let guid = uefi::Guid::from_bytes(update::HANDOVER_GUID);
    let found = uefi::system::with_config_table(|t| {
        t.iter().find(|e| e.guid == guid).map(|e| e.address as u64)
    });
    let Some(at) = found else {
        return Ok(None);
    };
    let map = boot::memory_map(MemoryType::LOADER_DATA).map_err(|_| "no memory map")?;
    if !in_loader_data(&map, at, HANDOVER_LEN as u64) {
        return Err("the hand-over table lies outside one LOADER_DATA descriptor");
    }
    drop(map);
    let page = boot::allocate_pages(AllocateType::AnyPages, MemoryType::LOADER_DATA, 1)
        .map_err(|_| "no memory for the hand-over")?;
    // SAFETY: the page was just allocated for this and is never freed. The source is
    // HANDOVER_LEN bytes inside one LOADER_DATA descriptor of the current memory map (checked
    // above), memory the selector allocated and never frees, so the read cannot fault; the
    // bytes are decoded from the copy only.
    let copy = unsafe {
        core::ptr::copy_nonoverlapping(at as *const u8, page.as_ptr(), HANDOVER_LEN);
        core::slice::from_raw_parts(page.as_ptr(), HANDOVER_LEN)
    };
    let raw: &[u8; HANDOVER_LEN] = copy.try_into().map_err(|_| "hand-over copy")?;
    match Handover::decode(raw) {
        Ok(h) => {
            let text = copy
                .get(64..64 + h.profile_len)
                .ok_or("hand-over profile")?;
            Ok(Some((h, text)))
        }
        Err(e) => {
            log!("hand-over refused: {e}");
            Err("the selector's hand-over record is invalid")
        }
    }
}

/// Whether `len` bytes at `at` lie inside one `LOADER_DATA` descriptor of `map`.
fn in_loader_data(map: &MemoryMapOwned, at: u64, len: u64) -> bool {
    let Some(end) = at.checked_add(len) else {
        return false;
    };
    map.entries().any(|d| {
        let top = d
            .page_count
            .checked_mul(PAGE)
            .and_then(|n| n.checked_add(d.phys_start));
        d.ty == MemoryType::LOADER_DATA && d.phys_start <= at && top.is_some_and(|t| end <= t)
    })
}

/// Collects the boot information and leaves boot services.
/// After an `Ok` nothing may call boot services or the firmware console.
///
/// `arm` gets the screen and its text scale for the halt screen, unless the profile is the
/// compatibility one. A failure before that shows on the firmware's console.
pub fn collect_and_exit(arm: fn(FrameBuffer, usize)) -> Result<BootInfo, &'static str> {
    let handover = handover().inspect_err(|e| firmware_notice(e))?;
    let profile = match handover {
        Some((h, text)) => Ok((h.profile_len > 0).then_some(text)),
        None => load(uefi::cstr16!("Profile.TXT"), 64).map(|f| f.map(|b| &*b)),
    };
    // Only the modern profile changes the firmware's mode; `main` reports the profile.
    let mut display_disk = None;
    let esp = || {
        load(uefi::cstr16!("Display.TXT"), 64)
            .and_then(|file| file.map(|t| display::parse_display(t)).transpose())
    };
    let mut installed = None;
    let profile = match handover {
        Some((h, _)) if crate::nvme::INSTALL && h.slot != update::NONE => {
            let (profile, choice) = installed_boot(&h.disk, h.forced, profile, esp);
            installed = choice;
            profile
        }
        _ => profile,
    };
    let display = if profile.and_then(self::profile) == Ok(klib::profile::Profile::Modern) {
        let request = match installed {
            Some(choice) => {
                display_disk = choice.save_disk;
                choice.request
            }
            None => esp(),
        };
        // A display failure costs the status screen, never the profile's own diagnostic.
        modern_display(request)
            .inspect_err(|e| log!("modern display: {e}; no status screen"))
            .ok()
    } else {
        None
    };
    let fb = frame_buffer().inspect_err(|e| firmware_notice(e))?;
    if profile.and_then(self::profile) != Ok(klib::profile::Profile::Compatibility) {
        let auto = || display::ui_scale(fb.width, fb.height);
        arm(fb, display.as_ref().map_or_else(auto, |d| d.scale));
    }
    let acpi_rsdp = acpi_rsdp()?;
    let time = runtime::get_time().ok().filter(|t| t.is_valid().is_ok());
    let low_page =
        boot::allocate_pages(AllocateType::MaxAddress(MB - 1), MemoryType::LOADER_DATA, 1)
            .ok()
            .map_or(0, |p| p.as_ptr() as u64);
    let low_page = if crate::ap_startup::low_page_valid(low_page) {
        low_page
    } else {
        0
    };
    let test = load(uefi::cstr16!("Test.HC"), usize::MAX)
        .ok()
        .flatten()
        .map(|b| &*b);
    let mut image = None;
    if handover.is_none() {
        image = load(uefi::cstr16!("TempleOS.IMG"), usize::MAX)
            .ok()
            .flatten();
    }
    let live = handover.is_some_and(|(h, _)| h.slot == update::NONE);
    let live_eve = live && profile.and_then(self::profile) == Ok(klib::profile::Profile::Modern);
    let install = if crate::nvme::INSTALL && (live_eve || handover.is_none_or(|(h, _)| h.install)) {
        let file = |name, max| load(name, max).ok().flatten().map(|b| &*b);
        let boot = uefi::cstr16!("EFI\\BOOT\\BOOTX64.EFI");
        let (kernel, selector) = if live {
            (uefi::cstr16!("EFI\\TOS\\KERNEL.EFI"), boot)
        } else {
            (boot, uefi::cstr16!("EFI\\TOS\\SELECT.EFI"))
        };
        crate::install::Source {
            efi: file(kernel, update::KERNEL_MAX as usize),
            select: file(selector, update::KERNEL_MAX as usize),
            profile: load(uefi::cstr16!("EFI\\TOS\\PROFILE.TXT"), 64).map(|f| f.map(|b| &*b)),
            fonts: [
                file(uefi::cstr16!("Fonts\\Sans.TTF"), desktop::look::FONT_MAX),
                file(uefi::cstr16!("Fonts\\Mono.TTF"), desktop::look::FONT_MAX),
            ],
        }
    } else {
        crate::install::Source::NONE
    };

    // The kernel's own loaded image, which a handed-over image must not overlap.
    let own_image = if handover.is_some() {
        let li = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle())
            .map_err(|_| "cannot open the kernel's loaded image")?;
        let (base, size) = li.info();
        (base as u64, size)
    } else {
        (0, 0)
    };

    // SAFETY: no protocol, pool allocation or other boot-services reference is alive here.
    // The map lives in a LOADER_DATA pool block, which the firmware never reclaims.
    let map = unsafe { boot::exit_boot_services(None) };

    let mut ram_top = 0;
    for d in map.entries() {
        let end = d
            .page_count
            .checked_mul(PAGE)
            .and_then(|n| n.checked_add(d.phys_start));
        let Some(end) = end.filter(|_| d.phys_start % PAGE == 0) else {
            return Err("memory map descriptor is misaligned or wraps");
        };
        let ram = !matches!(
            d.ty,
            MemoryType::RESERVED
                | MemoryType::UNUSABLE
                | MemoryType::MMIO
                | MemoryType::MMIO_PORT_SPACE
        );
        if ram {
            ram_top = ram_top.max(end);
        }
    }
    if let Some((h, text)) = handover {
        if !in_loader_data(&map, h.image, h.image_len) {
            return Err("the handed-over image lies outside one LOADER_DATA descriptor");
        }
        // The kernel's own LOADER_DATA can share a descriptor with the selector's image pages,
        // so a forged address could still name it (#340). The spans are the bytes in use, not
        // whole pages: an image over a page's unused tail, or over an empty `Test.HC`'s page,
        // takes nothing the kernel reads.
        let span = |s: &[u8]| (s.as_ptr() as u64, s.len() as u64);
        let back = display.as_ref().map_or(&[][..], |d| {
            // SAFETY: plain reinterpretation of the back buffer's `u32`s as its bytes.
            unsafe { core::slice::from_raw_parts(d.back.as_ptr().cast::<u8>(), d.back.len() * 4) }
        });
        let font = |i: usize| {
            display
                .as_ref()
                .and_then(|d| d.fonts[i].ok().flatten())
                .unwrap_or_default()
        };
        let own = [
            (text.as_ptr() as u64 & !(PAGE - 1), PAGE), // the hand-over's copy
            own_image,
            (low_page, if low_page == 0 { 0 } else { PAGE }),
            span(test.unwrap_or_default()),
            span(back),
            span(font(0)),
            span(font(1)),
            span(install.efi.unwrap_or_default()),
            span(install.select.unwrap_or_default()),
            span(install.profile.ok().flatten().unwrap_or_default()),
            span(install.fonts[0].unwrap_or_default()),
            span(install.fonts[1].unwrap_or_default()),
            span(map.buffer()),
        ];
        if !klib::update::clear_of(&own, h.image, h.image_len) {
            return Err("the handed-over image overlaps the kernel's own memory");
        }
        // SAFETY: the range lies inside one LOADER_DATA descriptor, pages the selector
        // allocated for the image alone and never frees; the kernel takes only CONVENTIONAL
        // memory for itself. `decode` bounded the length to 112 MiB.
        image = Some(unsafe {
            core::slice::from_raw_parts_mut(h.image as *mut u8, h.image_len as usize)
        });
    }
    Ok(BootInfo {
        fb,
        display,
        display_disk,
        map,
        ram_top,
        acpi_rsdp,
        time,
        low_page,
        test,
        profile,
        image,
        install,
        live,
        handover: handover.filter(|_| !live).map(|(h, _)| h),
    })
}
