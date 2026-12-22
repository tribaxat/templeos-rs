//! The modern profile's display and text service (AD11, docs/AD11-Display.md): the GOP mode
//! rule, bounded 32-bit software surfaces over a caller's buffer, clipped fills, text from the
//! 8x8 font with a fixed fallback, and damage-based redraw scheduling. Nothing here touches
//! hardware or allocates; the kernel's `display` module owns the frame buffer.
use crate::font::FONT;

/// Largest width, height or stride of a surface or an accepted GOP mode.
pub const MAX_DIM: usize = 8192;
/// Largest pixel buffer, stride padding included: 64 MiB.
pub const MAX_BYTES: usize = 64 << 20;
/// Largest text scale.
pub const MAX_SCALE: usize = 8;

/// One GOP mode as the firmware describes it. `bgr` is `None` for a format the service does
/// not draw: `PixelBitMask` and `PixelBltOnly`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mode {
    pub width: usize,
    pub height: usize,
    /// Pixels per scan line.
    pub stride: usize,
    pub bgr: Option<bool>,
}

/// Why `choose` took a mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The resolution `Display.TXT` asked for.
    Requested,
    /// The mode the firmware had set.
    Current,
    /// The usable mode with the most pixels.
    Largest,
}

/// Bytes of a `width` x `height` surface with `stride` pixels per line, or why it is refused.
/// Every limit is checked before any caller allocates.
pub fn bytes(width: usize, height: usize, stride: usize) -> Result<usize, &'static str> {
    if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM || stride > MAX_DIM {
        return Err("dimension out of range");
    }
    if stride < width {
        return Err("stride below width");
    }
    let n = stride
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .ok_or("size overflows")?;
    if n > MAX_BYTES {
        return Err("larger than the allocation limit");
    }
    Ok(n)
}

/// Whether the service can draw on `m`: 32-bit RGB or BGR within the surface limits.
pub fn usable(m: &Mode) -> bool {
    m.bgr.is_some() && bytes(m.width, m.height, m.stride).is_ok()
}

/// The mode to set: the first usable mode of the requested resolution, else the current mode
/// if usable, else the usable mode with the most pixels (the lowest index among equals).
/// `None` when no mode is usable.
pub fn choose(
    modes: &[Mode],
    current: Option<usize>,
    want: Option<(usize, usize)>,
) -> Option<(usize, Pick)> {
    if let Some((w, h)) = want
        && let Some(i) = modes
            .iter()
            .position(|m| usable(m) && (m.width, m.height) == (w, h))
    {
        return Some((i, Pick::Requested));
    }
    if let Some(c) = current.filter(|&c| modes.get(c).is_some_and(usable)) {
        return Some((c, Pick::Current));
    }
    let mut best: Option<(usize, usize)> = None;
    for (i, m) in modes.iter().enumerate().filter(|(_, m)| usable(m)) {
        if best.is_none_or(|(_, area)| m.width * m.height > area) {
            best = Some((i, m.width * m.height));
        }
    }
    best.map(|(i, _)| (i, Pick::Largest))
}

/// The resolution `\Display.TXT` asks for: `WIDTHxHEIGHT` in decimal, each 1 to `MAX_DIM`.
/// Trailing spaces, tabs, CR and LF are ignored, as in `Profile.TXT`.
pub fn parse_request(text: &[u8]) -> Result<(usize, usize), &'static str> {
    const BAD: &str = "is not WIDTHxHEIGHT";
    let end = text
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .map_or(0, |i| i + 1);
    let mut parts = text[..end].split(|&b| b == b'x');
    let mut num = || -> Result<usize, &'static str> {
        let p = parts
            .next()
            .filter(|p| (1..=4).contains(&p.len()))
            .ok_or(BAD)?;
        let n = p.iter().try_fold(0, |n, &b| {
            b.is_ascii_digit().then(|| n * 10 + usize::from(b - b'0'))
        });
        n.filter(|n| (1..=MAX_DIM).contains(n)).ok_or(BAD)
    };
    let (w, h) = (num()?, num()?);
    if parts.next().is_some() {
        return Err(BAD);
    }
    Ok((w, h))
}

/// The text scale for a screen: whole 640x480 steps that fit, 1 to `MAX_SCALE`.
pub fn ui_scale(width: usize, height: usize) -> usize {
    (width / 640).min(height / 480).clamp(1, MAX_SCALE)
}

/// GUI29. Legacy files keep the automatic scale. An explicit scale must
/// leave at least a 640x480 logical desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub width: usize,
    pub height: usize,
    pub scale: usize,
}

pub fn parse_display(text: &[u8]) -> Result<Request, &'static str> {
    let Some(at) = text.iter().position(|&b| b == b'@') else {
        let (width, height) = parse_request(text)?;
        return Ok(Request {
            width,
            height,
            scale: ui_scale(width, height),
        });
    };
    let (width, height) = parse_request(&text[..at])?;
    let scale = match &text[at + 1..] {
        [n @ b'1'..=b'8', rest @ ..] if matches!(rest, b"" | b"\n" | b"\r\n") => {
            usize::from(n - b'0')
        }
        _ => return Err("invalid scale"),
    };
    if !text[at - 1].is_ascii_digit() || width / scale < 640 || height / scale < 480 {
        return Err("scale does not fit");
    }
    Ok(Request {
        width,
        height,
        scale,
    })
}

/// No kernel heap is available before ExitBootServices. Reconstruct the
/// installer's fixed layout from the media length and the seven identities.
/// Compare both headers (including CRCs), both complete arrays and the MBR.
/// No address or length taken from firmware disk contents controls a read.
#[cfg(any(test, target_os = "uefi"))]
pub fn display_disk(
    disk: &[u8; 16],
    last: u64,
    mut read: impl FnMut(u64, &mut [u8; 512]) -> bool,
) -> Option<crate::install::Layout> {
    use crate::install::{Gpt, Layout};
    let layout = Layout::new(last.checked_add(1)?).ok()?;
    let mut b = [0; 512];
    if *disk == [0; 16] || !read(1, &mut b) || b[56..72] != *disk {
        return None;
    }
    let mut ids = [[0; 16]; 7];
    ids[0] = *disk;
    for i in 0..6 {
        if i % 4 == 0 && !read(2 + (i / 4) as u64, &mut b) {
            return None;
        }
        let at = (i % 4) * 128 + 16;
        let id = b[at..at + 16].try_into().ok()?;
        if id == [0; 16] || ids[..=i].contains(&id) {
            return None;
        }
        ids[i + 1] = id;
    }
    let expected = Gpt::new(&layout, ids);
    for (at, sector) in [
        (0, &expected.mbr),
        (1, &expected.primary),
        (last, &expected.backup),
    ] {
        if !read(at, &mut b) || &b != sector {
            return None;
        }
    }
    for base in [2, Gpt::backup_array_lba(&layout)] {
        for (i, sector) in expected.array.chunks_exact(512).enumerate() {
            if !read(base + i as u64, &mut b) || b != sector {
                return None;
            }
        }
    }
    Some(layout)
}

#[cfg(any(test, target_os = "uefi"))]
fn unique_disk<T>(mut candidates: impl Iterator<Item = T>) -> Result<T, &'static str> {
    let disk = candidates.next().ok_or("installed disk unavailable")?;
    if candidates.next().is_some() {
        return Err("ambiguous installed disk");
    }
    Ok(disk)
}

/// A matching volume with an unreadable device path still counts. Resolve
/// the controller only after proving uniqueness, and admit only the data
/// namespace that the runtime driver can mount as writable C.
#[cfg(any(test, target_os = "uefi"))]
pub fn unique_namespace<H, T>(
    matches: impl Iterator<Item = (H, T)>,
    resolve: impl FnOnce(H) -> Option<Namespace>,
) -> Result<(Namespace, T), &'static str> {
    let (handle, target) = unique_disk(matches)?;
    let namespace = resolve(handle)
        .filter(|ns| ns.nsid == 1)
        .ok_or("installed namespace unavailable")?;
    Ok((namespace, target))
}

/// The runtime PCI driver addresses segment zero only.
#[cfg(any(test, target_os = "uefi"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Namespace {
    pub controller: crate::pci::Bdf,
    pub nsid: u32,
}

#[cfg(any(test, target_os = "uefi"))]
impl Namespace {
    pub fn firmware(
        segment: usize,
        bus: usize,
        device: usize,
        function: usize,
        nsid: u32,
    ) -> Option<Self> {
        if segment != 0 || matches!(nsid, 0 | u32::MAX) {
            return None;
        }
        let controller = crate::pci::Bdf::new(
            bus.try_into().ok()?,
            device.try_into().ok()?,
            function.try_into().ok()?,
        )
        .ok()?;
        Some(Self { controller, nsid })
    }
}

#[cfg(any(test, target_os = "uefi"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayDisk {
    pub guid: [u8; 16],
    pub namespace: Namespace,
}

/// Return the GUID for the AD19 recheck only if C is the driver's mounted
/// namespace on the controller selected by firmware. Check before deciding
/// whether the requested setting changes any bytes.
#[cfg(any(test, target_os = "uefi"))]
pub fn save_guid<T: Eq>(
    admitted: Option<DisplayDisk>,
    mounted: Option<(Namespace, T)>,
    drive_c: T,
) -> Option<[u8; 16]> {
    let disk = admitted?;
    let (namespace, device) = mounted?;
    (disk.namespace == namespace && device == drive_c).then_some(disk.guid)
}

/// Only a unique firmware match can supply the identity used by call 57.
/// The ESP override and the availability of the file affect this boot's
/// mode, independently of whether a subsequent save can target the disk.
#[cfg(any(test, target_os = "uefi"))]
pub struct BootChoice {
    pub request: Result<Option<Request>, &'static str>,
    pub save_disk: Option<DisplayDisk>,
}

#[cfg(any(test, target_os = "uefi"))]
pub fn boot_choice<T>(
    disk: [u8; 16],
    selected: Result<(Namespace, T), &'static str>,
    esp: Result<Option<Request>, &'static str>,
    read: impl FnOnce(T) -> Result<Option<Request>, &'static str>,
) -> BootChoice {
    BootChoice {
        save_disk: selected.as_ref().ok().map(|&(namespace, _)| DisplayDisk {
            guid: disk,
            namespace,
        }),
        request: match esp {
            Ok(None) => selected.and_then(|(_, target)| read(target)),
            other => other,
        },
    }
}

/// Read only the two named entries of a clean installed RedSea volume before
/// the heap and journal exist. CRedSeaBoot and CDirEntry use absolute LBAs
/// (Kernel/KernelA.HH:2335). A dirty journal belongs to normal mount/replay.
pub fn installed_request(
    start: u64,
    end: u64,
    read: impl FnMut(u64, &mut [u8; 512]) -> bool,
) -> Result<Option<Request>, &'static str> {
    let file = installed_file(DISPLAY_FILE, start, end, read)?;
    file.map(|(b, n)| parse_display(&b[..n])).transpose()
}

/// `C:/Modern/<file>` of 1 to 64 bytes as `installed_request` reads it: its sector and length.
pub fn installed_file(
    file: &[u8],
    start: u64,
    end: u64,
    mut read: impl FnMut(u64, &mut [u8; 512]) -> bool,
) -> Result<Option<([u8; 512], usize)>, &'static str> {
    let mut header = [0; 512];
    if !read(end, &mut header) || header != [0; 512] {
        return Err("journal unavailable or needs replay");
    }
    stored_file(file, start, end, read)
}

/// The display file's name in `C:/Modern`, and the boot profile's (GUI20).
pub const DISPLAY_FILE: &[u8] = b"Display.TXT";
pub const PROFILE_FILE: &[u8] = b"Profile.TXT";

pub fn stored_request(
    start: u64,
    end: u64,
    read: impl FnMut(u64, &mut [u8; 512]) -> bool,
) -> Result<Option<Request>, &'static str> {
    let file = stored_file(DISPLAY_FILE, start, end, read)?;
    file.map(|(b, n)| parse_display(&b[..n])).transpose()
}

pub fn stored_file(
    file: &[u8],
    start: u64,
    end: u64,
    mut read: impl FnMut(u64, &mut [u8; 512]) -> bool,
) -> Result<Option<([u8; 512], usize)>, &'static str> {
    let Some((at, len)) = modern_path(file, start, end, false, &mut read)? else {
        return Ok(None);
    };
    let mut b = [0; 512];
    if !(1..=64).contains(&len) || !read(at, &mut b) {
        return Err("unavailable on installed drive");
    }
    Ok(Some((b, len as usize)))
}

const DIRECTORY_BLOCKS: u64 = 512;

fn directory_fits(bytes: u64, grow: bool) -> bool {
    bytes != 0 && bytes.is_multiple_of(512) && bytes / 512 + u64::from(grow) <= DIRECTORY_BLOCKS
}

fn insertion_fits(bytes: u64, last_slot: bool, root: bool, present: bool) -> bool {
    // FileWrite deletes the old file first. Even a reused deleted slot
    // reaches the terminator. Root only inserts when Modern is absent.
    directory_fits(bytes, last_slot && (!root || !present))
}

fn disjoint(a: &core::ops::Range<u64>, b: &core::ops::Range<u64>) -> bool {
    a.end <= b.start || b.end <= a.start
}

/// Called before mounting and under the mounted drive lock. In the latter
/// case a write must also leave room for RedSeaDirNew's trailing empty slot.
/// `file` is a name in `C:/Modern` of at most 37 bytes.
pub fn modern_path(
    file: &[u8],
    start: u64,
    end: u64,
    writing: bool,
    mut read: impl FnMut(u64, &mut [u8; 512]) -> bool,
) -> Result<Option<(u64, u64)>, &'static str> {
    const BAD: &str = "unavailable on installed drive";
    fn word(b: &[u8], at: usize) -> u64 {
        let mut a = [0; 8];
        a.copy_from_slice(&b[at..at + 8]);
        u64::from_le_bytes(a)
    }
    let blocks = end.checked_sub(start).filter(|&n| n > 2).ok_or(BAD)?;
    let mut b = [0; 512];
    if !read(start, &mut b)
        || b[3] != 0x88
        || b[510..] != [0x55, 0xaa]
        || word(&b, 8) != start
        || word(&b, 16) != blocks
        || word(&b, 32) != blocks.div_ceil(4096)
    {
        return Err(BAD);
    }
    let first = start + 1 + word(&b, 32);
    let mut at = word(&b, 24);
    let mut size = None;
    let mut root = 0..0;
    for (name, dir) in [(b"Modern".as_slice(), true), (file, false)] {
        if !(first..end).contains(&at)
            || !read(at, &mut b)
            || b[..2] != [0x10, 8]
            // A newly created directory can name itself until its first growth.
            || !(b[2..4] == *b".\0" || (!dir && b[2..9] == *b"Modern\0"))
            || word(&b, 40) != at
        {
            return Err(BAD);
        }
        let len = word(&b, 48);
        if size.is_some_and(|n| n != len) || !directory_fits(len, false) || len / 512 > end - at {
            return Err(BAD);
        }
        let current = at..at + len / 512;
        let mut found = None;
        let mut last_slot = None;
        'scan: for i in 0..len / 512 {
            if i != 0 && !read(at + i, &mut b) {
                return Err(BAD);
            }
            for (slot, e) in b.chunks_exact(64).enumerate() {
                if e[2] == 0 {
                    last_slot = Some(i + 1 == len / 512 && slot == 7);
                    break 'scan;
                }
                let attr = u16::from_le_bytes([e[0], e[1]]);
                if attr & 0x100 != 0 || !e[2..40].starts_with(name) || e[2 + name.len()] != 0 {
                    continue;
                }
                // Only contiguous, ordinary entries. Never follow links or compressed data.
                let expected = if dir { 0x810 } else { 0x800 };
                if attr != expected || found.is_some() {
                    return Err(BAD);
                }
                found = Some((word(e, 40), word(e, 48)));
            }
        }
        let last_slot = last_slot.ok_or(BAD)?;
        if writing && !insertion_fits(len, last_slot, dir, found.is_some()) {
            return Err("directory would exceed boot limit");
        }
        let Some((next, n)) = found else {
            return Ok(None);
        };
        let count = n.div_ceil(512);
        if !(first..end).contains(&next) || count == 0 || count > end - next {
            return Err(BAD);
        }
        let child = next..next + count;
        if !disjoint(&current, &child) || !disjoint(&root, &child) {
            return Err(BAD);
        }
        if !dir {
            return Ok(Some((next, n)));
        }
        root = current;
        at = next;
        size = Some(n);
    }
    Err(BAD)
}

/// A clipped, non-empty pixel area `[x0, x1)` by `[y0, y1)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl Area {
    pub fn pixels(&self) -> usize {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }

    fn union(self, o: Area) -> Area {
        Area {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
}

/// The span `[lo, hi)` of `[pos, pos + len)` inside `[min, limit)`, or `None` when empty.
fn clip(pos: i64, len: i64, min: usize, limit: usize) -> Option<(usize, usize)> {
    let lo = pos.max(min as i64);
    let hi = pos.saturating_add(len.max(0)).min(limit as i64);
    (lo < hi).then_some((lo as usize, hi as usize))
}

fn join(a: Option<Area>, b: Option<Area>) -> Option<Area> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.union(b)),
        _ => a.or(b),
    }
}

/// What `draw_text` did: character cells laid out, how many of them fell back to `?`, and
/// the area it changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextStats {
    pub cells: usize,
    pub fallback: usize,
    pub area: Option<Area>,
}

/// The glyph for one character and whether it is the fallback: printable ASCII has its own,
/// everything else is `?` (docs/AD11-Display.md, "Text").
pub fn glyph(ch: char) -> (u64, bool) {
    match ch {
        ' '..='~' => (FONT[ch as usize], false),
        _ => (FONT[b'?' as usize], true),
    }
}

/// A 32-bit software surface over the caller's buffer. Colours are `0xRRGGBB`; pixels are
/// stored in the frame buffer's byte order so that presenting is a plain copy.
pub struct Surface<'a> {
    width: usize,
    height: usize,
    stride: usize,
    bgr: bool,
    px: &'a mut [u32],
    /// Drawing writes only inside this area (`set_clip`); the whole surface by default.
    clip: Area,
}

impl<'a> Surface<'a> {
    /// Checks the geometry against the limits and the buffer's length.
    pub fn new(
        width: usize,
        height: usize,
        stride: usize,
        bgr: bool,
        px: &'a mut [u32],
    ) -> Result<Self, &'static str> {
        if px.len() * 4 < bytes(width, height, stride)? {
            return Err("buffer smaller than the surface");
        }
        Ok(Surface {
            width,
            height,
            stride,
            bgr,
            px,
            clip: Area {
                x0: 0,
                y0: 0,
                x1: width,
                y1: height,
            },
        })
    }

    /// Restricts every later drawing call to `a` within the surface, or with `None` to the
    /// whole surface again. A compositor redraws a damaged area this way.
    pub fn set_clip(&mut self, a: Option<Area>) {
        let a = a.unwrap_or(Area {
            x0: 0,
            y0: 0,
            x1: self.width,
            y1: self.height,
        });
        self.clip = Area {
            x0: a.x0.min(self.width),
            y0: a.y0.min(self.height),
            x1: a.x1.min(self.width),
            y1: a.y1.min(self.height),
        };
    }

    /// The area drawing is restricted to (`set_clip`).
    pub fn clip_area(&self) -> Area {
        self.clip
    }

    /// The part of the rectangle inside the clip area.
    fn span(&self, x: i64, y: i64, w: i64, h: i64) -> Option<Area> {
        let c = self.clip;
        let (x0, x1) = clip(x, w, c.x0, c.x1)?;
        let (y0, y1) = clip(y, h, c.y0, c.y1)?;
        Some(Area { x0, y0, x1, y1 })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// `0xRRGGBB` as a stored pixel: bytes B, G, R, 0 for BGR, R, G, B, 0 for RGB.
    pub fn pack(&self, rgb: u32) -> u32 {
        let rgb = rgb & 0xFF_FFFF;
        if self.bgr {
            rgb
        } else {
            (rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16
        }
    }

    /// Pixel `(x, y)` as `0xRRGGBB`. Panics outside the surface.
    pub fn get(&self, x: usize, y: usize) -> u32 {
        assert!(x < self.width && y < self.height);
        self.pack(self.px[y * self.stride + x]) // the swap is its own inverse
    }

    /// The stored pixels of line `y` from `x0` to `x1`, as `present` copies them.
    pub fn row(&self, y: usize, x0: usize, x1: usize) -> &[u32] {
        &self.px[y * self.stride..][x0..x1]
    }

    /// Fills the part of the rectangle inside the surface; any position or size is accepted.
    pub fn fill(&mut self, x: i64, y: i64, w: i64, h: i64, rgb: u32) -> Option<Area> {
        let a = self.span(x, y, w, h)?;
        let p = self.pack(rgb);
        for row in a.y0..a.y1 {
            self.px[row * self.stride + a.x0..row * self.stride + a.x1].fill(p);
        }
        Some(a)
    }

    /// Draws `src`, `w` pixels a line of `0xRRGGBB`, at `(x, y)` with each pixel `scale` by
    /// `scale`; the part outside the clip area is skipped. `src` holds whole lines; any
    /// position is accepted, and a `w` or `scale` of 0 draws nothing.
    pub fn blit(&mut self, x: i64, y: i64, w: usize, src: &[u32], scale: usize) -> Option<Area> {
        if w == 0 || scale == 0 {
            return None;
        }
        let h = src.len() / w;
        let (sw, sh) = (w.saturating_mul(scale), h.saturating_mul(scale));
        let a = self.span(x, y, sw as i64, sh as i64)?;
        for row in a.y0..a.y1 {
            let line = &src[(row as i64 - y) as usize / scale * w..][..w];
            for col in a.x0..a.x1 {
                let p = self.pack(line[(col as i64 - x) as usize / scale]);
                self.px[row * self.stride + col] = p;
            }
        }
        Some(a)
    }

    /// Draws UTF-8 `text` at `(x, y)` with the 8x8 font scaled by `scale`. A line feed or
    /// `cols` cells start a new line at `x`. Each invalid UTF-8 sequence takes one fallback
    /// cell. Pixels outside the surface are clipped.
    pub fn draw_text(
        &mut self,
        x: i64,
        y: i64,
        cols: usize,
        scale: usize,
        text: &[u8],
        rgb: u32,
    ) -> Result<TextStats, &'static str> {
        if !(1..=MAX_SCALE).contains(&scale) || cols == 0 {
            return Err("text scale or width out of range");
        }
        let (s, step) = (scale as i64, 8 * scale as i64);
        let mut st = TextStats::default();
        let (mut cx, mut cy, mut col) = (x, y, 0);
        let mut cell = |this: &mut Self, ch: Option<char>, st: &mut TextStats| {
            if ch == Some('\n') {
                (cx, cy, col) = (x, cy.saturating_add(step), 0);
                return;
            }
            if col == cols {
                (cx, cy, col) = (x, cy.saturating_add(step), 0);
            }
            let (bits, fallback) = ch.map_or((FONT[b'?' as usize], true), glyph);
            st.cells += 1;
            st.fallback += usize::from(fallback);
            for (row, line) in bits.to_le_bytes().into_iter().enumerate() {
                for c in (0..8).filter(|c| line >> c & 1 != 0) {
                    let (px, py) = (cx.saturating_add(c * s), cy.saturating_add(row as i64 * s));
                    st.area = join(st.area, this.fill(px, py, s, s, rgb));
                }
            }
            cx = cx.saturating_add(step);
            col += 1;
        };
        for chunk in text.utf8_chunks() {
            for ch in chunk.valid().chars() {
                cell(self, Some(ch), &mut st);
            }
            if !chunk.invalid().is_empty() {
                cell(self, None, &mut st);
            }
        }
        Ok(st)
    }

    /// 64-bit FNV-1a of the visible pixels as R, G, B bytes, row by row: the hash of a binary
    /// PPM's pixel data, so a screen dump of the presented frame buffer gives the same value.
    pub fn hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for y in 0..self.height {
            for &p in self.row(y, 0, self.width) {
                for b in &self.pack(p).to_be_bytes()[1..] {
                    h = (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
                }
            }
        }
        h
    }
}

/// The window service draws its frames, titles and shadows with `klib::look` (AD12-Look).
impl crate::look::Target for Surface<'_> {
    fn blend(&mut self, x: i64, y: i64, rgb: u32, a: u8) {
        let c = self.clip;
        let inside = |v: i64, lo: usize, hi: usize| v >= lo as i64 && v < hi as i64;
        if inside(x, c.x0, c.x1) && inside(y, c.y0, c.y1) {
            let i = y as usize * self.stride + x as usize;
            let p = crate::look::mix(self.pack(self.px[i]), rgb, a);
            self.px[i] = self.pack(p);
        }
    }

    fn fill(&mut self, x: i64, y: i64, w: i64, h: i64, rgb: u32) {
        Surface::fill(self, x, y, w, h, rgb);
    }
}

/// Redraw scheduling: damage accumulates as one bounding area and is handed out at most once
/// per `period` ticks, so a burst of drawing costs one present.
pub struct Redraw {
    dirty: Option<Area>,
    next: u64,
    period: u64,
}

impl Redraw {
    pub fn new(period: u64) -> Self {
        Redraw {
            dirty: None,
            next: 0,
            period,
        }
    }

    pub fn damage(&mut self, area: Option<Area>) {
        self.dirty = join(self.dirty, area);
    }

    /// The area to present at tick `now`, if anything is dirty and the period has passed.
    pub fn take(&mut self, now: u64) -> Option<Area> {
        if now < self.next {
            return None;
        }
        let a = self.dirty.take()?;
        self.next = now.saturating_add(self.period);
        Some(a)
    }
}

/// Colours of the status screen.
pub const BACKGROUND: u32 = 0x10_1828;
pub const TITLE_BAR: u32 = 0x30_60A0;
pub const TEXT: u32 = 0xF0_F0F0;

/// The modern profile's status screen: a title bar and `lines` below it, wrapped to the
/// screen. Returns the text statistics with the whole surface as the changed area.
pub fn status_screen(s: &mut Surface, scale: usize, title: &[u8], lines: &[&[u8]]) -> TextStats {
    let scale = scale.clamp(1, MAX_SCALE);
    let (w, h) = (s.width as i64, s.height as i64);
    let cell = 8 * scale as i64;
    let cols = (s.width / (8 * scale)).saturating_sub(2).max(1);
    let mut area = s.fill(0, 0, w, h, BACKGROUND);
    area = join(area, s.fill(0, 0, w, 2 * cell, TITLE_BAR));
    let mut st = TextStats {
        area,
        ..TextStats::default()
    };
    let mut y = 3 * cell;
    for (i, line) in core::iter::once(&title).chain(lines).enumerate() {
        let at = if i == 0 { cell / 2 } else { y };
        let t = s
            .draw_text(cell, at, cols, scale, line, TEXT)
            .unwrap_or_default();
        st.cells += t.cells;
        st.fallback += t.fallback;
        if i > 0 {
            let used = t.cells.div_ceil(cols).max(1) as i64;
            y = y.saturating_add(used * cell * 3 / 2);
        }
    }
    st
}

/// The text above the log lines of `halt_screen`.
pub const HALT_HELP: &[u8] =
    b"The system stopped. Its newest messages are below. Hold the power button to turn the PC off.";

/// The screen of a stopped machine: `HALT_HELP` and the newest lines of `log` that fit below
/// it, oldest first. Empty lines and test event frames are left out, and so are the zeros
/// before the first byte of `log`. A single line too long for the screen keeps its start.
pub fn halt_screen(s: &mut Surface, scale: usize, log: &[u8]) -> TextStats {
    let scale = scale.clamp(1, MAX_SCALE);
    // As `status_screen` lays lines out: each takes one and a half cells a row, below three.
    let cols = (s.width / (8 * scale)).saturating_sub(2).max(1);
    let rows = |l: &[u8]| l.len().div_ceil(cols);
    let mut room =
        (s.height.saturating_sub(24 * scale) / (12 * scale)).saturating_sub(rows(HALT_HELP));
    let log = &log[log.iter().take_while(|&&b| b == 0).count()..];
    let mut lines: [&[u8]; 64] = [b""; 64];
    let mut first = lines.len();
    for l in log.rsplit(|&b| b == 10) {
        if l.is_empty() || l.starts_with(b"@TOS-EVENT") {
            continue;
        }
        // Only the newest line may be cut.
        let l = if first == lines.len() {
            &l[..l.len().min(room * cols)]
        } else {
            l
        };
        if first == 1 || rows(l) > room {
            break;
        }
        room -= rows(l);
        first -= 1;
        lines[first] = l;
    }
    first -= 1;
    lines[first] = HALT_HELP;
    status_screen(s, scale, b"TempleOS stopped", &lines[first..])
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec;

    /// `halt_screen` of `log` equals a status screen of `HALT_HELP` and `want`.
    fn halt_shows(w: usize, h: usize, log: &[u8], want: &[&[u8]]) {
        let (mut a, mut b) = (buf(w, h), buf(w, h));
        let mut s = Surface::new(w, h, w, true, &mut a).unwrap();
        halt_screen(&mut s, 1, log);
        let got = s.hash();
        let mut lines = vec![HALT_HELP];
        lines.extend_from_slice(want);
        let mut s = Surface::new(w, h, w, true, &mut b).unwrap();
        status_screen(&mut s, 1, b"TempleOS stopped", &lines);
        assert_eq!(got, s.hash());
    }

    #[test]
    fn halt_screen_shows_the_newest_lines_that_fit() {
        // 800 wide: 98 cells a row, so the help takes one row.
        halt_shows(800, 600, b"", &[]);
        halt_shows(800, 600, &[0; 2048], &[]);
        halt_shows(
            800,
            600,
            b"\0\0\0one\n\n@TOS-EVENT\t1\tready\tmodern\ntwo\nhalted\n",
            &[b"one", b"two", b"halted"],
        );
        // 24 + 12 * 4 pixels: the help and three rows of log.
        halt_shows(800, 72, b"a\nb\nc\nd\n", &[b"b", b"c", b"d"]);
        let long = [b'x'; 120]; // two rows
        let log = [b"a\nb\n", &long[..], b"\nd\n"].concat();
        halt_shows(800, 72, &log, &[&long, b"d"]);
        // One line over the whole room keeps its start.
        halt_shows(800, 72, &[b'y'; 2048], &[&[b'y'; 3 * 98]]);
        // More short lines than there are slots, and screens without any room.
        let many = b"z\n".repeat(200);
        halt_shows(800, 4000, &many, &[&b"z"[..]; 63]);
        halt_shows(800, 20, b"a\n", &[]);
        halt_shows(8, 8, b"a\n", &[]);
    }

    fn buf(stride: usize, h: usize) -> std::vec::Vec<u32> {
        vec![0xA5A5_A5A5; stride * h]
    }

    fn padding_intact(px: &[u32], w: usize, stride: usize) -> bool {
        px.chunks(stride)
            .all(|line| line[w..].iter().all(|&p| p == 0xA5A5_A5A5))
    }

    #[test]
    fn limits_before_allocation() {
        assert!(bytes(0, 1, 1).is_err());
        assert!(bytes(1, 0, 1).is_err());
        assert!(bytes(MAX_DIM + 1, 1, MAX_DIM + 1).is_err());
        assert!(bytes(1, usize::MAX, 1).is_err());
        assert!(bytes(1, 1, usize::MAX).is_err());
        assert_eq!(bytes(10, 10, 9), Err("stride below width"));
        assert_eq!(
            bytes(MAX_DIM, MAX_DIM, MAX_DIM),
            Err("larger than the allocation limit")
        );
        assert_eq!(bytes(4096, 4096, 4096), Ok(MAX_BYTES));
        assert!(bytes(4096, 4097, 4096).is_err());
        let mut small = buf(4, 4);
        assert_eq!(
            Surface::new(4, 5, 4, true, &mut small).err(),
            Some("buffer smaller than the surface")
        );
    }

    #[test]
    fn mode_rule() {
        let m = |width, height, bgr| Mode {
            width,
            height,
            stride: width,
            bgr,
        };
        let modes = [
            m(640, 480, Some(true)),
            m(1280, 800, Some(true)),
            m(2560, 1600, None),
            m(1920, 1080, Some(false)),
            m(1080, 1920, Some(true)),
            m(4096, 4097, Some(true)),
        ];
        assert_eq!(
            choose(&modes, Some(1), Some((1920, 1080))),
            Some((3, Pick::Requested))
        );
        // A requested mode that is unusable or missing leaves the current one.
        assert_eq!(
            choose(&modes, Some(1), Some((2560, 1600))),
            Some((1, Pick::Current))
        );
        assert_eq!(choose(&modes, Some(1), None), Some((1, Pick::Current)));
        // No usable current mode: the most pixels, lowest index among equals.
        assert_eq!(choose(&modes, Some(2), None), Some((3, Pick::Largest)));
        assert_eq!(choose(&modes, None, None), Some((3, Pick::Largest)));
        assert_eq!(choose(&modes[2..3], Some(0), None), None);
        assert_eq!(choose(&[], None, Some((640, 480))), None);
    }

    #[test]
    fn display_setting() {
        assert_eq!(parse_display(b"1920x1080\r\n").map(|r| r.scale), Ok(2));
        assert_eq!(parse_display(b"1920x1080@1\n").map(|r| r.scale), Ok(1));
        assert_eq!(parse_display(b"1920x1080@1\r\n").map(|r| r.scale), Ok(1));
        for bad in [
            b"@1".as_slice(),
            b"0x0@1",
            b"640x480@2",
            b"1280x800@0",
            b"1920x1080@3",
            b"1920x1080@1@2",
            b"1920x1080@1\n\r\n",
            b"640x480 @1",
            b"640x480@9",
        ] {
            assert!(parse_display(bad).is_err());
        }
    }

    #[test]
    fn display_directory_budget_includes_growth() {
        let max = 512 * DIRECTORY_BLOCKS;
        for root in [true, false] {
            for present in [true, false] {
                assert!(insertion_fits(max - 512, true, root, present));
                assert!(insertion_fits(max, false, root, present));
                assert_eq!(insertion_fits(max, true, root, present), root && present);
                assert!(!insertion_fits(max + 512, false, root, present));
            }
        }
        assert!(directory_fits(max, false));
        for n in [0, 511, 513, max + 512, u64::MAX] {
            assert!(!directory_fits(n, false));
        }
    }

    #[test]
    fn display_extents_are_pairwise_disjoint() {
        let root = 10..14;
        let modern = 14..16;
        assert!(disjoint(&root, &modern));
        assert!(disjoint(&modern, &(16..17)));
        for run in [root, modern] {
            for at in run.clone() {
                assert!(!disjoint(&run, &(at..at + 1)));
                assert!(!disjoint(&(at..at + 2), &run));
            }
            assert!(!disjoint(&(run.start - 1..run.end + 1), &run));
            assert!(disjoint(&(run.start - 1..run.start), &run));
        }
    }

    #[test]
    fn display_counts_volume_matches_before_resolving_identity() {
        let ns = Namespace::firmware(0, 0, 2, 0, 1).unwrap();
        let sdk = Namespace::firmware(0, 0, 2, 0, 2).unwrap();
        // None entries are unrelated volumes. Matching handles carry an
        // optional identity, just as GetLocation can fail on a valid GPT.
        let resolved = Some((Some(ns), 7));
        let unresolved = Some((None, 8));
        type Volume = Option<(Option<Namespace>, u8)>;
        let select =
            |volumes: [Volume; 3]| unique_namespace(volumes.into_iter().flatten(), |id| id);
        assert_eq!(select([None, resolved, None]), Ok((ns, 7)));
        let missing = select([None, unresolved, None]);
        assert_eq!(missing, Err("installed namespace unavailable"));
        let choice = boot_choice([7; 16], missing, Ok(None), |_| panic!("must not read C"));
        assert!(choice.request.is_err());
        assert_eq!(choice.save_disk, None);
        assert!(select([None, Some((Some(sdk), 9)), None]).is_err());
        for volumes in [[resolved, unresolved], [unresolved, resolved]] {
            let selected = unique_namespace(volumes.into_iter().flatten(), |_| {
                panic!("ambiguous volumes must not reach identity resolution")
            });
            assert_eq!(selected, Err("ambiguous installed disk"));
            let esp = parse_display(b"1024x768").map(Some);
            let choice = boot_choice([7; 16], selected, esp, |_| panic!("must not read C"));
            assert_eq!(choice.request, esp);
            assert_eq!(choice.save_disk, None);
        }
    }

    #[test]
    fn display_save_requires_admission_even_with_an_override() {
        let namespace = Namespace::firmware(0, 0, 2, 0, 1).unwrap();
        let disk = DisplayDisk {
            guid: [7; 16],
            namespace,
        };
        let esp = parse_display(b"1024x768").map(Some);
        let saved = parse_display(b"1920x1080@2").map(Some);
        for count in 0..=2 {
            let expected = (count == 1).then_some(disk);
            let selected = unique_disk((0..count).map(|n| (namespace, n)));
            let choice = boot_choice(disk.guid, selected, esp, |_| panic!("override must skip C"));
            assert_eq!(choice.request, esp);
            assert_eq!(choice.save_disk, expected);

            let choice = boot_choice(disk.guid, selected, Ok(None), |_| saved);
            assert_eq!(choice.save_disk, expected);
            assert_eq!(choice.request, selected.and(saved));
        }
        let selected = Ok((namespace, ()));
        let deferred = boot_choice(disk.guid, selected, Ok(None), |_| Err("needs replay"));
        assert_eq!(deferred.request, Err("needs replay"));
        assert_eq!(deferred.save_disk, Some(disk));
        let missing = boot_choice(disk.guid, selected, Ok(None), |_| Ok(None));
        assert_eq!(missing.request, Ok(None));
        assert_eq!(missing.save_disk, Some(disk));
    }

    #[test]
    fn display_save_binds_controller_namespace_and_drive() {
        let ns = Namespace::firmware(0, 1, 2, 3, 1).unwrap();
        let disk = DisplayDisk {
            guid: [7; 16],
            namespace: ns,
        };
        let mounted = Some((ns, 42));
        assert_eq!(save_guid(Some(disk), mounted, 42), Some(disk.guid));
        assert_eq!(save_guid(None, mounted, 42), None);
        assert_eq!(save_guid(Some(disk), None, 42), None);
        assert_eq!(save_guid(Some(disk), mounted, 43), None);
        for (bus, dev, fun, id) in [(0, 2, 3, 1), (1, 3, 3, 1), (1, 2, 4, 1), (1, 2, 3, 2)] {
            let other = Namespace::firmware(0, bus, dev, fun, id).unwrap();
            assert_eq!(save_guid(Some(disk), Some((other, 42)), 42), None);
        }
        for (seg, bus, dev, fun, id) in [
            (1, 1, 2, 3, 1),
            (0, 65537, 2, 3, 1),
            (0, 1, 32, 3, 1),
            (0, 1, 2, 8, 1),
            (0, 1, 2, 3, 0),
            (0, 1, 2, 3, u32::MAX),
        ] {
            assert_eq!(Namespace::firmware(seg, bus, dev, fun, id), None);
        }
    }

    #[test]
    fn display_disk_requires_one_complete_installer_layout() {
        use crate::install::{Gpt, Layout};
        let blocks = 512 << 11;
        let layout = Layout::new(blocks).unwrap();
        let ids = core::array::from_fn(|i| [i as u8 + 1; 16]);
        let gpt = Gpt::new(&layout, ids);
        let backup = Gpt::backup_array_lba(&layout);
        // Only standard installer output is supplied. Simulate unavailable
        // firmware reads and a media size that no longer matches the layout.
        let candidate = |id, last, unavailable| {
            display_disk(id, last, |lba, b| {
                if unavailable == Some(lba) {
                    return false;
                }
                match lba {
                    0 => *b = gpt.mbr,
                    1 => *b = gpt.primary,
                    n if n == blocks - 1 => *b = gpt.backup,
                    n => {
                        let base = if n >= backup { backup } else { 2 };
                        let at = (n - base) as usize * 512;
                        b.copy_from_slice(&gpt.array[at..at + 512]);
                    }
                }
                true
            })
        };
        let good = candidate(&ids[0], blocks - 1, None);
        assert_eq!(good, Some(layout));
        assert_eq!(candidate(&ids[1], blocks - 1, None), None);
        assert_eq!(candidate(&ids[0], blocks, None), None);
        for at in [0, 1, 2, 3, 33, backup, backup + 1, blocks - 1] {
            assert_eq!(candidate(&ids[0], blocks - 1, Some(at)), None);
        }
        let select = |choices: [Option<Layout>; 2]| unique_disk(choices.into_iter().flatten());
        assert_eq!(select([None, good]), Ok(layout));
        assert!(select([None, None]).is_err());
        assert!(select([good, good]).is_err());
    }

    #[test]
    fn installed_display_is_bounded_and_waits_for_replay() {
        let mut disk = [[0u8; 512]; 10];
        let boot = &mut disk[1];
        boot[3] = 0x88;
        boot[510..].copy_from_slice(&[0x55, 0xaa]);
        boot[8] = 1;
        boot[16] = 8;
        boot[24] = 3;
        boot[32] = 1;
        let entry = |e: &mut [u8], name: &[u8], at: u8, len: u64, dir: bool| {
            e[0] = if dir { 16 } else { 0 };
            e[1] = 8;
            e[2..2 + name.len()].copy_from_slice(name);
            e[40] = at;
            e[48..56].copy_from_slice(&len.to_le_bytes());
        };
        let read = |d: &[[u8; 512]; 10]| {
            installed_request(1, 9, |lba, out| {
                assert!((1..=9).contains(&lba));
                *out = d[lba as usize];
                true
            })
        };
        entry(&mut disk[3], b".", 3, 512, true);
        assert_eq!(read(&disk), Ok(None));
        entry(&mut disk[3][64..], b"Modern", 4, 512, true);
        entry(&mut disk[4], b".", 4, 512, true);
        assert_eq!(read(&disk), Ok(None));
        let line = b"1920x1080@1\n";
        entry(
            &mut disk[4][64..],
            b"Display.TXT",
            5,
            line.len() as u64,
            false,
        );
        assert!(read(&disk).is_err());
        disk[5][..line.len()].copy_from_slice(line);
        assert_eq!(read(&disk), parse_display(line).map(Some));
        disk[4][2..9].copy_from_slice(b"Modern\0");
        assert_eq!(read(&disk), parse_display(line).map(Some));
        disk[9][0] = 1;
        assert!(read(&disk).is_err());
        disk[9][0] = 0;
        assert_eq!(read(&disk), parse_display(line).map(Some));
        // GUI20: the boot profile beside it, by name; Display.TXT is unchanged by it.
        let profile = |d: &[[u8; 512]; 10]| {
            installed_file(PROFILE_FILE, 1, 9, |lba, out| {
                *out = d[usize::try_from(lba).unwrap()];
                true
            })
            .map(|f| f.map(|(b, n)| b[..n].to_vec()))
        };
        assert_eq!(profile(&disk), Ok(None));
        let text = b"compatibility\n";
        entry(
            &mut disk[4][128..],
            PROFILE_FILE,
            6,
            text.len() as u64,
            false,
        );
        disk[6][..text.len()].copy_from_slice(text);
        assert_eq!(profile(&disk), Ok(Some(text.to_vec())));
        assert_eq!(read(&disk), parse_display(line).map(Some));
        disk[9][0] = 1;
        assert!(profile(&disk).is_err());
        disk[9][0] = 0;
        for (sector, byte, val) in [
            (1, 24, 9),
            (3, 104, 255),
            (4, 104, 9),
            (4, 112, 65),
            (4, 65, 12),
        ] {
            let mut bad = disk;
            bad[sector][byte] = val;
            assert!(read(&bad).is_err());
        }
        assert!(installed_request(1, 9, |_, _| false).is_err());
    }

    #[test]
    fn requests() {
        assert_eq!(parse_request(b"1024x768"), Ok((1024, 768)));
        assert_eq!(parse_request(b"1920x1080\r\n "), Ok((1920, 1080)));
        for bad in [
            &b""[..],
            b"1024",
            b"1024x",
            b"x768",
            b"1024X768",
            b" 1024x768",
            b"1024x768x1",
            b"0x480",
            b"8193x480",
            b"99999x1",
            b"-1x5",
            b"10 x5",
        ] {
            assert!(parse_request(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn scales() {
        assert_eq!(ui_scale(640, 480), 1);
        assert_eq!(ui_scale(1280, 800), 1);
        assert_eq!(ui_scale(1920, 1080), 2);
        assert_eq!(ui_scale(2560, 1600), 3);
        assert_eq!(ui_scale(320, 200), 1);
        assert_eq!(ui_scale(8192, 8192), MAX_SCALE);
    }

    #[test]
    fn byte_order() {
        for (bgr, stored) in [(true, 0x00C8_1402), (false, 0x0002_14C8)] {
            let mut px = buf(2, 1);
            let mut s = Surface::new(2, 1, 2, bgr, &mut px).unwrap();
            s.fill(0, 0, 1, 1, 0xC8_1402);
            assert_eq!(s.get(0, 0), 0xC8_1402);
            assert_eq!(px[0], stored);
            // Stored little-endian, BGR is bytes B, G, R, 0.
            if bgr {
                assert_eq!(px[0].to_le_bytes(), [0x02, 0x14, 0xC8, 0]);
            }
        }
    }

    #[test]
    fn clipping_and_padding() {
        let mut px = buf(20, 8);
        let mut s = Surface::new(16, 8, 20, true, &mut px).unwrap();
        let a = s.fill(-10, -10, 15, 13, 0x010203).unwrap();
        assert_eq!(
            (a, a.pixels()),
            (
                Area {
                    x0: 0,
                    y0: 0,
                    x1: 5,
                    y1: 3
                },
                15
            )
        );
        assert_eq!(s.fill(16, 0, 5, 5, 9), None);
        assert_eq!(s.fill(0, -100, 16, 50, 9), None);
        assert_eq!(s.fill(3, 3, -4, 2, 9), None);
        assert_eq!(s.fill(i64::MAX - 1, 0, i64::MAX, 1, 9), None);
        assert_eq!(s.fill(i64::MIN, i64::MIN, i64::MAX, i64::MAX, 9), None);
        assert_eq!(s.fill(10, 6, i64::MAX, i64::MAX, 7).unwrap().pixels(), 12);
        assert_eq!(s.get(4, 2), 0x010203);
        assert_eq!(s.get(15, 7), 7);
        assert!(padding_intact(&px, 16, 20));
    }

    fn lit(s: &Surface) -> usize {
        (0..s.height())
            .flat_map(|y| (0..s.width()).map(move |x| (x, y)))
            .filter(|&(x, y)| s.get(x, y) != 0)
            .count()
    }

    #[test]
    fn text_glyphs_scale_and_clip() {
        let bits = FONT[b'A' as usize].count_ones() as usize;
        let mut px = vec![0; 64];
        let mut s = Surface::new(8, 8, 8, false, &mut px).unwrap();
        let st = s.draw_text(0, 0, 80, 1, b"A", 0xFFFFFF).unwrap();
        assert_eq!((st.cells, st.fallback, lit(&s)), (1, 0, bits));
        // Row 1 of 'A' is 0x66: columns 1, 2, 5 and 6, bit 0 leftmost.
        let row1: std::vec::Vec<bool> = (0..8).map(|x| s.get(x, 1) != 0).collect();
        assert_eq!(row1, [false, true, true, false, false, true, true, false]);

        for scale in [2, 3] {
            let n = 8 * scale;
            let mut px = buf(n + 4, n);
            let mut s = Surface::new(n, n, n + 4, true, &mut px).unwrap();
            s.fill(0, 0, n as i64, n as i64, 0);
            s.draw_text(0, 0, 80, scale, b"A", 0xFFFFFF).unwrap();
            assert_eq!(lit(&s), bits * scale * scale);
            assert!(padding_intact(&px, n, n + 4));
        }

        // Half the glyph lies left of the surface: only columns 4 to 7 survive.
        let mut px = vec![0; 64];
        let mut s = Surface::new(8, 8, 8, false, &mut px).unwrap();
        s.draw_text(-4, 0, 80, 1, b"A", 0xFFFFFF).unwrap();
        let right: usize = FONT[b'A' as usize]
            .to_le_bytes()
            .iter()
            .map(|b| (b >> 4).count_ones() as usize)
            .sum();
        assert_eq!(lit(&s), right);
        let far = s
            .draw_text(i64::MAX - 3, i64::MIN, 80, 8, b"far\naway", 1)
            .unwrap();
        assert_eq!((far.cells, far.area), (7, None));
        assert!(s.draw_text(0, 0, 80, 0, b"A", 1).is_err());
        assert!(s.draw_text(0, 0, 80, MAX_SCALE + 1, b"A", 1).is_err());
        assert!(s.draw_text(0, 0, 0, 1, b"A", 1).is_err());
    }

    /// A clip area bounds fills and blits; a blit scales each source pixel and clips at
    /// `i64` extremes; `set_clip(None)` restores the whole surface.
    #[test]
    fn clip_and_blit() {
        let mut px = buf(12, 8);
        let mut s = Surface::new(10, 8, 12, true, &mut px).unwrap();
        s.fill(0, 0, 10, 8, 0);
        s.set_clip(Some(Area {
            x0: 2,
            y0: 1,
            x1: 50,
            y1: 3,
        }));
        let a = s.fill(-1000, -1000, i64::MAX, i64::MAX, 5);
        assert_eq!(
            a,
            Some(Area {
                x0: 2,
                y0: 1,
                x1: 10,
                y1: 3
            })
        );
        assert_eq!((s.get(1, 1), s.get(2, 1), s.get(2, 3)), (0, 5, 0));
        s.set_clip(None);
        // Two by two pixels at scale 3, at 1,1: a 6 by 6 square.
        let a = s.blit(1, 1, 2, &[1, 2, 3, 4], 3);
        assert_eq!(
            a,
            Some(Area {
                x0: 1,
                y0: 1,
                x1: 7,
                y1: 7
            })
        );
        assert_eq!(
            (s.get(3, 3), s.get(4, 3), s.get(3, 4), s.get(6, 6)),
            (1, 2, 3, 4)
        );
        assert_eq!(s.blit(i64::MAX, 0, 2, &[1, 2], 8), None);
        assert_eq!(s.blit(0, 0, 0, &[1], 1), None);
        let a = s.blit(-1, -1, 2, &[7, 8, 9, 6], 1);
        assert_eq!(
            (a, s.get(0, 0)),
            (
                Some(Area {
                    x0: 0,
                    y0: 0,
                    x1: 1,
                    y1: 1
                }),
                6
            )
        );
        assert!(padding_intact(&px, 10, 12));
    }

    #[test]
    fn fallback_policy() {
        let mut px = vec![0; 8 * 64];
        let mut s = Surface::new(64, 8, 64, true, &mut px).unwrap();
        // e-acute, a control byte, a CJK character, a tab, two invalid sequences.
        let text = "\u{e9}\u{1}\u{4e2d}\t".as_bytes();
        let st = s.draw_text(0, 0, 80, 1, text, 1).unwrap();
        assert_eq!((st.cells, st.fallback), (4, 4));
        let st = s.draw_text(0, 0, 80, 1, b"a\xFFb\xE4\xB8", 1).unwrap();
        assert_eq!((st.cells, st.fallback), (4, 2));
        // A fallback cell is drawn exactly as '?'.
        let mut q = vec![0; 64];
        let mut a = Surface::new(8, 8, 8, true, &mut q).unwrap();
        a.draw_text(0, 0, 80, 1, "\u{4e2d}".as_bytes(), 1).unwrap();
        let mut r = vec![0; 64];
        let mut b = Surface::new(8, 8, 8, true, &mut r).unwrap();
        b.draw_text(0, 0, 80, 1, b"?", 1).unwrap();
        assert_eq!(q, r);
    }

    #[test]
    fn wrapping() {
        let mut px = vec![0; 32 * 24];
        let mut s = Surface::new(32, 24, 32, true, &mut px).unwrap();
        // Two cells per line: "abcde" takes three lines, the line feed a fourth that is clipped.
        let st = s.draw_text(0, 0, 2, 1, b"abcde\nf", 1).unwrap();
        assert_eq!(st.cells, 6);
        let a = st.area.unwrap();
        assert!(a.x1 <= 16 && a.y1 > 16 && a.y1 <= 24, "{a:?}");
    }

    #[test]
    fn redraw_schedule() {
        let mut r = Redraw::new(16);
        assert_eq!(r.take(0), None);
        let a = |x0, y0, x1, y1| Some(Area { x0, y0, x1, y1 });
        r.damage(a(10, 10, 20, 20));
        r.damage(None);
        r.damage(a(0, 15, 12, 30));
        assert_eq!(r.take(5), a(0, 10, 20, 30));
        r.damage(a(1, 1, 2, 2));
        // Within the period nothing is handed out; the damage waits, then comes once.
        assert_eq!(r.take(20), None);
        assert_eq!(r.take(21), a(1, 1, 2, 2));
        assert_eq!(r.take(40), None);
        let mut r = Redraw::new(u64::MAX);
        r.damage(a(0, 0, 1, 1));
        assert!(r.take(u64::MAX).is_some());
    }

    /// The status screen at several resolutions, strides, byte orders and scales: the hashes
    /// pin every visible pixel, and stride padding is never written.
    #[test]
    fn status_screens() {
        let lines: [&[u8]; 3] = [
            b"display 0x0 stride 0, scale 0",
            "text: ASCII; fallback ? for \u{e9} \u{4e2d}".as_bytes(),
            b"protected processes are not implemented; nothing runs",
        ];
        let cases = [
            (640, 480, 640, false, 0x8bf4_5dcb_0b8d_6c55),
            (1280, 800, 1280, true, 0x4a03_3fbe_87c7_8c55),
            (1920, 1080, 1984, false, 0x04b1_b15b_38b4_2685),
            (2560, 1600, 2560, true, 0x889c_5d3d_12c6_55a5),
        ];
        for (w, h, stride, bgr, want) in cases {
            let mut px = buf(stride, h);
            let mut s = Surface::new(w, h, stride, bgr, &mut px).unwrap();
            let scale = ui_scale(w, h);
            let st = status_screen(&mut s, scale, b"TempleOS modern profile", &lines);
            assert_eq!(st.fallback, 2, "{w}x{h}");
            assert_eq!(
                st.area,
                Some(Area {
                    x0: 0,
                    y0: 0,
                    x1: w,
                    y1: h
                })
            );
            assert_eq!(s.get(0, 0), TITLE_BAR);
            assert_eq!(s.get(w - 1, h - 1), BACKGROUND);
            assert_eq!(s.hash(), want, "{w}x{h} stride {stride} bgr {bgr}");
            assert!(padding_intact(&px, w, stride));
        }
    }
}
