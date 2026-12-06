//! Everything taken from the firmware before `ExitBootServices`.
//! It replaces the BIOS calls of `Kernel/KStart16.HC:80-151`.
use crate::log;
use uefi::boot::{self, AllocateType, MemoryType};
use uefi::mem::memory_map::{MemoryMap, MemoryMapOwned};
use uefi::proto::console::gop::{GraphicsOutput, PixelFormat};
use uefi::runtime::{self, Time};
use uefi::table::cfg::ConfigTableEntry;

const PAGE: u64 = 4096;
const MB: u64 = 1 << 20;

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

impl FrameBuffer {
    /// Fills the screen with one colour.
    pub fn fill(&self, red: u8, green: u8, blue: u8) {
        let (first, last) = if self.bgr { (blue, red) } else { (red, blue) };
        let pixel = u32::from_le_bytes([first, green, last, 0]);
        for y in 0..self.height {
            for x in 0..self.width {
                // SAFETY: `collect_and_exit` checked that stride * height * 4 bytes fit in the frame buffer.
                unsafe {
                    (self.base as *mut u32)
                        .add(y * self.stride + x)
                        .write_volatile(pixel)
                }
            }
        }
    }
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
    /// One page below 1 MB for starting other cores (the original uses 0x97000, `Kernel/MultiProc.HC:283`).
    pub low_page: u64,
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

/// Collects the boot information and leaves boot services.
/// After an `Ok` nothing may call boot services or the firmware console.
pub fn collect_and_exit() -> Result<BootInfo, &'static str> {
    let fb = frame_buffer()?;
    let acpi_rsdp = acpi_rsdp()?;
    let time = runtime::get_time().ok().filter(|t| t.is_valid().is_ok());
    let low_page =
        boot::allocate_pages(AllocateType::MaxAddress(MB - 1), MemoryType::LOADER_DATA, 1)
            .map_err(|_| "no free page below 1 MB")?
            .as_ptr() as u64;
    if low_page + PAGE > MB {
        return Err("firmware ignored the 1 MB limit");
    }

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
    })
}
