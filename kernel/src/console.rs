//! The raw text console: 80 by 60 characters of the 8x8 font on a 640x480 image, which is
//! scaled by a whole number onto the GOP frame buffer and centred, and the desktop's
//! 16-colour image on the same screen (`gr_update`). Only this module writes to the frame
//! buffer.
//! Original: `RawPutChar` (`Kernel/Display.HC:1-86`), which draws on VGA mode 12h.
use crate::boot::FrameBuffer;
use crate::font::FONT;
use crate::serial;
use core::fmt;
use klib::hc::{
    CTextGlbls, FONT_HEIGHT, GR_HEIGHT, GR_WIDTH, RWF_IN_DOLLAR, RWF_LAST_DOLLAR, RWF_SCROLL,
    RWF_SHOW_DOLLAR, VGAM_GRAPHICS, VGAM_TEXT,
};

const WIDTH: usize = GR_WIDTH as usize;
const HEIGHT: usize = GR_HEIGHT as usize;
/// Bytes in one line of the image: one bit per pixel, the leftmost in bit 7.
const LINE: usize = WIDTH / 8;
/// Bytes in one row of characters.
const ROW: usize = LINE * FONT_HEIGHT as usize;

/// `text`: HolyC code reads and writes the column counter and the flags.
// SAFETY: all-zero bytes are a valid `CTextGlbls`: integers and null pointers.
pub static mut TEXT: CTextGlbls = unsafe { core::mem::zeroed() };
/// `text.raw_scrn_image`: what the console shows, kept so that scrolling can redraw it.
static mut IMAGE: [u8; LINE * HEIGHT] = [0; LINE * HEIGHT];

struct Screen {
    fb: FrameBuffer,
    scale: usize,
    /// The frame-buffer pixel of the image's top left corner.
    left: usize,
    top: usize,
}
static mut SCREEN: Option<Screen> = None;

/// Takes over the frame buffer and clears it. The flags are the debugger's
/// (`Kernel/KDbg.HC:612`): scroll at the bottom, show dollar signs.
pub fn init(fb: FrameBuffer) -> Result<(), &'static str> {
    let scale = (fb.width / WIDTH).min(fb.height / HEIGHT);
    if scale == 0 {
        return Err("the screen is smaller than 640x480");
    }
    for y in 0..fb.height {
        for x in 0..fb.width {
            // SAFETY: `boot` checked that stride * height * 4 bytes fit in the frame buffer.
            unsafe {
                (fb.base as *mut u32)
                    .add(y * fb.stride + x)
                    .write_volatile(0)
            }
        }
    }
    let (left, top) = (
        (fb.width - WIDTH * scale) / 2,
        (fb.height - HEIGHT * scale) / 2,
    );
    // SAFETY: runs once on the boot core before anything prints.
    unsafe {
        (&raw mut SCREEN).write(Some(Screen {
            fb,
            scale,
            left,
            top,
        }));
        let text = &raw mut TEXT;
        (*text).cols = (WIDTH / 8) as i64;
        (*text).rows = (HEIGHT / FONT_HEIGHT as usize) as i64;
        (*text).font = (&raw const FONT).cast_mut().cast();
        (*text).raw_scrn_image = (&raw mut IMAGE).cast();
        // What was printed before the screen existed went to the serial log only.
        (&raw mut IMAGE).write_bytes(0, 1);
        (*text).raw_col = 0;
        (*text).raw_flags = RWF_SHOW_DOLLAR | RWF_SCROLL;
        // The legacy VGA windows, identity-mapped as on the original (KMain.HC:69). Demos
        // still write there (Demo/Lectures/MiniGrLib.HC); nothing shows it under UEFI.
        (*text).vga_alias = VGAM_GRAPHICS as *mut u8;
        (*text).vga_text_alias = VGAM_TEXT as *mut u8;
    }
    Ok(())
}

/// Blanks the raw text image and the screen and puts the column counter at the top left.
pub fn clear() {
    serial::locked(|| {
        // SAFETY: plain data, written under the serial lock as in `put_char`.
        unsafe {
            (&raw mut IMAGE).write_bytes(0, 1);
            let text = &raw mut TEXT;
            (*text).raw_col = 0;
        }
        show(0, HEIGHT, 0, WIDTH);
    })
}

/// Copies `lines` lines of the image, from line `y` on, to the frame buffer.
fn show(y: usize, lines: usize, x: usize, width: usize) {
    // SAFETY: the statics are written only by `init` and by `raw_put_char` on this core.
    // The loops stay inside the image, and `init` fitted the scaled image into the frame buffer.
    unsafe {
        let Some(s) = (&raw const SCREEN).as_ref().and_then(|s| s.as_ref()) else {
            return;
        };
        let image = (&raw const IMAGE).cast::<u8>();
        for y in y..(y + lines).min(HEIGHT) {
            for x in x..(x + width).min(WIDTH) {
                let on = image.add(y * LINE + x / 8).read() & 0x80 >> (x % 8) != 0;
                let pixel = if on { 0x00FF_FFFF } else { 0 }; // white is the same in RGB and BGR
                for dy in 0..s.scale {
                    let line = (s.top + y * s.scale + dy) * s.fb.stride + s.left + x * s.scale;
                    for dx in 0..s.scale {
                        (s.fb.base as *mut u32).add(line + dx).write_volatile(pixel);
                    }
                }
            }
        }
    }
}

/// The 16 colours of the desktop as the VGA DAC holds them: 6 bits each of red, green
/// and blue. They start as `gr_palette_std` (`Adam/Gr/GrPalette.HC:63`).
static mut DAC: [[u8; 3]; 16] = [
    [0, 0, 0],
    [0, 0, 42],
    [0, 42, 0],
    [0, 42, 42],
    [42, 0, 0],
    [42, 0, 42],
    [42, 21, 0],
    [42, 42, 42],
    [21, 21, 21],
    [21, 21, 63],
    [21, 63, 21],
    [21, 63, 63],
    [63, 21, 21],
    [63, 21, 63],
    [63, 63, 21],
    [63, 63, 63],
];
/// Bytes in one plane of the desktop's image: one bit per pixel, the leftmost in bit 0.
const PLANE: usize = LINE * HEIGHT;
/// The four planes last shown, so that only what changed is drawn again.
static mut SHOWN: [u8; 4 * PLANE] = [0; 4 * PLANE];
/// The planes no longer match the screen because the palette changed. Raw text drawn over
/// the desktop stays until its groups change or `VGAFlush` asks for a full redraw, as on
/// the original's VGA.
static mut STALE: bool = true;

/// Sets colour `i` of the palette to 6-bit red, green and blue (the VGA DAC write of
/// `GrPaletteColorSet`, `GrPalette.HC:31`).
pub fn palette_set(i: usize, rgb: [u8; 3]) {
    // SAFETY: plain data, written by the task that draws.
    unsafe {
        let dac = &raw mut DAC;
        let rgb = rgb.map(|v| v & 63);
        if i < 16 && (*dac)[i] != rgb {
            (*dac)[i] = rgb;
            STALE = true;
        }
    }
}

/// Colour `i` as 6-bit red, green and blue.
pub fn palette_get(i: usize) -> [u8; 3] {
    // SAFETY: plain data.
    unsafe {
        let dac = &raw const DAC;
        if i < 16 { (*dac)[i] } else { [0; 3] }
    }
}

/// Shows the desktop's 640x480 image in 16 colours: four planes of `PLANE` bytes, bit
/// `k` of byte `n` being pixel `8n+k` of colour bit 0, 1, 2 or 3 (`DCBlotColor4`,
/// `Adam/Gr/GrAsm.HC:108`). Groups of 8 pixels that did not change are skipped unless
/// `flush` is set. This is what `GrUpdateVGAGraphics` writes to the VGA planes.
pub fn gr_update(planes: &[u8], flush: bool) {
    if planes.len() < 4 * PLANE {
        return;
    }
    // The raw console of another core draws into the same frame buffer.
    serial::locked(|| gr_update_locked(planes, flush))
}

fn gr_update_locked(planes: &[u8], flush: bool) {
    // SAFETY: the statics are used only by the task that draws, the window manager;
    // `init` fitted the scaled image into the frame buffer.
    unsafe {
        let Some(s) = (&raw const SCREEN).as_ref().and_then(|s| s.as_ref()) else {
            return;
        };
        let flush = flush | (&raw mut STALE).replace(false);
        let shown = &raw mut SHOWN;
        let shown = &mut *shown;
        let dac = &raw const DAC;
        let colors = (*dac).map(|[r, g, b]| {
            let w = |v: u8| u32::from(v << 2 | v >> 4);
            if s.fb.bgr {
                w(r) << 16 | w(g) << 8 | w(b)
            } else {
                w(b) << 16 | w(g) << 8 | w(r)
            }
        });
        for n in 0..PLANE {
            let bytes = [
                planes[n],
                planes[PLANE + n],
                planes[2 * PLANE + n],
                planes[3 * PLANE + n],
            ];
            let old = [
                shown[n],
                shown[PLANE + n],
                shown[2 * PLANE + n],
                shown[3 * PLANE + n],
            ];
            if !flush && bytes == old {
                continue;
            }
            for (p, &b) in bytes.iter().enumerate() {
                shown[p * PLANE + n] = b;
            }
            let (y, x0) = (n / LINE, n % LINE * 8);
            for k in 0..8 {
                let c = (0..4).fold(0, |c, p| c | (bytes[p] >> k & 1) << p);
                let pixel = colors[c as usize];
                for dy in 0..s.scale {
                    let line =
                        (s.top + y * s.scale + dy) * s.fb.stride + s.left + (x0 + k) * s.scale;
                    for dx in 0..s.scale {
                        (s.fb.base as *mut u32).add(line + dx).write_volatile(pixel);
                    }
                }
            }
        }
    }
}

/// `RawPutChar` (`Display.HC:1`).
pub fn raw_put_char(ch: u8) {
    // SAFETY: `TEXT` and `IMAGE` are plain data; HolyC code may change the counters at any
    // time, so every index derived from them is reduced into the image before use.
    unsafe {
        let text = &raw mut TEXT;
        if (*text).raw_flags & RWF_SHOW_DOLLAR == 0 {
            if ch == b'$' {
                if (*text).raw_flags & RWF_IN_DOLLAR != 0 {
                    (*text).raw_flags &= !RWF_IN_DOLLAR;
                    if (*text).raw_flags & RWF_LAST_DOLLAR == 0 {
                        (*text).raw_flags &= !RWF_LAST_DOLLAR;
                        return;
                    }
                } else {
                    (*text).raw_flags |= RWF_IN_DOLLAR | RWF_LAST_DOLLAR;
                    return;
                }
            }
            (*text).raw_flags &= !RWF_LAST_DOLLAR;
            if (*text).raw_flags & RWF_IN_DOLLAR != 0 {
                return;
            }
        }
        let (cols, rows) = ((WIDTH / 8) as i64, (HEIGHT / FONT_HEIGHT as usize) as i64);
        match ch {
            b'\t' => loop {
                raw_put_char(b' ');
                if (*text).raw_col & 7 == 0 {
                    break;
                }
            },
            8 => {
                (*text).raw_col -= 1;
                raw_put_char(b' ');
                (*text).raw_col -= 1;
            }
            b'\n' => loop {
                raw_put_char(b' ');
                if (*text).raw_col % cols == 0 {
                    break;
                }
            },
            // `char_bmp_displayable` (`Kernel/StrA.HC:381`)
            31..=126 | 128..=255 => {
                let image = (&raw mut IMAGE).cast::<u8>();
                let mut row = ((*text).raw_col / cols).rem_euclid(rows) as usize;
                let col = (*text).raw_col.rem_euclid(cols) as usize;
                if (*text).raw_flags & RWF_SCROLL != 0
                    && (*text).raw_col != 0
                    && row == 0
                    && col == 0
                {
                    image.copy_from(image.add(ROW), LINE * HEIGHT - ROW);
                    image.add(LINE * HEIGHT - ROW).write_bytes(0, ROW);
                    show(0, HEIGHT, 0, WIDTH);
                    (*text).raw_col -= cols;
                    row = rows as usize - 1;
                }
                for (i, bits) in FONT[ch as usize].to_le_bytes().into_iter().enumerate() {
                    image
                        .add(row * ROW + i * LINE + col)
                        .write(bits.reverse_bits());
                }
                show(row * FONT_HEIGHT as usize, FONT_HEIGHT as usize, col * 8, 8);
                (*text).raw_col += 1;
            }
            _ => {}
        }
    }
}

/// Writes one character to the screen and to the serial log, which is what the tests read.
pub fn put_char(ch: u8) {
    serial::locked(|| {
        serial::put_char(ch);
        raw_put_char(ch);
    })
}

/// The writer behind `print!`.
pub struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        serial::locked(|| s.bytes().for_each(put_char));
        Ok(())
    }
}

/// Prints on the console, without a line end.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let _ = write!($crate::console::Console, $($arg)*);
    }};
}
