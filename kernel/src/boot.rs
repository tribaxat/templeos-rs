//! Everything taken from the firmware before `ExitBootServices`.
//! It replaces the BIOS calls of `Kernel/KStart16.HC:80-151`.
use crate::log;
use uefi::boot::{self, AllocateType, MemoryType};
use uefi::mem::memory_map::{MemoryMap, MemoryMapOwned};
use uefi::proto::console::gop::{GraphicsOutput, PixelFormat};
use uefi::proto::media::file::{File, FileAttribute, FileMode, RegularFile};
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

pub struct BootInfo {
    pub fb: FrameBuffer,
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
    pub profile: Result<Option<&'static [u8]>, &'static str>,
    /// `TempleOS.IMG` of the boot volume: the RedSea image that becomes the RAM disk.
    pub image: Option<&'static mut [u8]>,
    /// `\EFI\BOOT\BOOTX64.EFI` of the boot volume, which the installer copies; loaded
    /// only in a `KERNEL_NVME=qemu` build.
    pub efi: Option<&'static [u8]>,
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

fn acpi_rsdp() -> Result<u64, &'static str> {
    // SAFETY: a non-null configuration table address points at firmware memory that is mapped; 8 bytes are read.
    let signed =
        |addr| addr != 0 && unsafe { (addr as *const [u8; 8]).read_unaligned() } == *b"RSD PTR ";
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

/// Collects the boot information and leaves boot services.
/// After an `Ok` nothing may call boot services or the firmware console.
pub fn collect_and_exit() -> Result<BootInfo, &'static str> {
    let fb = frame_buffer()?;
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
    let profile = load(uefi::cstr16!("Profile.TXT"), 64).map(|f| f.map(|b| &*b));
    let image = load(uefi::cstr16!("TempleOS.IMG"), usize::MAX)
        .ok()
        .flatten();
    let efi = if crate::nvme::INSTALL {
        load(uefi::cstr16!("EFI\\BOOT\\BOOTX64.EFI"), usize::MAX)
            .ok()
            .flatten()
            .map(|b| &*b)
    } else {
        None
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
    Ok(BootInfo {
        fb,
        map,
        ram_top,
        acpi_rsdp,
        time,
        low_page,
        test,
        profile,
        image,
        efi,
    })
}
