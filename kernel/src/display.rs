//! The modern profile's screen (AD11, docs/AD11-Display.md): draws the status screen into the
//! back buffer `boot` allocated with `desktop::display`, presents the damaged area onto the
//! frame buffer, and keeps both for the window service (`compose`, docs/AD11-Windows.md). In
//! the modern profile only this module writes to the frame buffer; `console` owns it in the
//! compatibility profile, and the two never run in one boot.
use crate::boot::{Display, FrameBuffer};
use crate::log;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};
use desktop::display::{self as kd, Area, Pick, Redraw, Surface};

/// One formatted line on the stack: there is no heap in the modern profile yet.
struct Line {
    buf: [u8; 96],
    len: usize,
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let room = self.buf.len() - self.len;
        let n = s.len().min(room);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

fn line(args: fmt::Arguments) -> Line {
    let mut l = Line {
        buf: [0; 96],
        len: 0,
    };
    let _ = l.write_fmt(args);
    l
}

impl Line {
    fn text(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// The frame buffer and the back buffer once the status screen is shown.
static mut SCREEN: Option<(FrameBuffer, &'static mut [u32])> = None;
static mut ACTIVE: Option<kd::Request> = None;
static mut RESOLUTIONS: [(u16, u16); crate::boot::MAX_MODES] = [(0, 0); crate::boot::MAX_MODES];

/// The screen the halt screen takes over, and its text scale.
static mut HALT: Option<(FrameBuffer, usize)> = None;

/// Makes `cpu::halt` show the newest log lines on `fb`. `boot` calls it once, on one core with
/// no interrupt handler of ours, for every profile but the compatibility one, whose console
/// already shows them.
pub fn arm(fb: FrameBuffer, scale: usize) {
    if fb.base.is_multiple_of(4) {
        // SAFETY: written once, before anything can halt with it (see above).
        unsafe { (&raw mut HALT).write(Some((fb, scale))) };
        crate::cpu::on_halt(halted);
    }
}

/// Draws the halt screen straight onto the frame buffer. The back buffer may be half drawn, or
/// borrowed by the code that failed.
fn halted() {
    static SHOWN: AtomicBool = AtomicBool::new(false);
    // A fault in here halts again and must not draw again.
    if SHOWN.swap(true, Ordering::Relaxed) {
        return;
    }
    // SAFETY: `arm` wrote it once, long before.
    let Some((fb, scale)) = (unsafe { (&raw const HALT).read() }) else {
        return;
    };
    // SAFETY: `boot` checked that stride * height pixels fit in the frame buffer and `arm` that
    // it is aligned; the identity map holds it. This core never runs other code again, so no
    // other reference is used from here on.
    let px = unsafe {
        core::slice::from_raw_parts_mut(fb.base as *mut u32, fb.stride.saturating_mul(fb.height))
    };
    let Ok(mut s) = Surface::new(fb.width, fb.height, fb.stride, fb.bgr, px) else {
        return;
    };
    kd::halt_screen(&mut s, scale, &crate::serial::tail());
    // Reading a real frame buffer back is slow, and only a QEMU test compares the hash.
    #[cfg(debug_assertions)]
    log!(
        "halt screen: {}x{} hash {:016x}",
        fb.width,
        fb.height,
        s.hash()
    );
}

/// The font files `boot` read, for the window service.
type Fonts = [Result<Option<&'static [u8]>, &'static str>; 2];
static mut FONTS: Fonts = [Ok(None), Ok(None)];

/// Copies `a` of the surface to the frame buffer.
fn present(s: &Surface, fb: &FrameBuffer, a: Area) {
    for y in a.y0..a.y1 {
        for (x, &p) in (a.x0..a.x1).zip(s.row(y, a.x0, a.x1)) {
            // SAFETY: `boot` checked that stride * height pixels fit in the frame buffer, and
            // the surface has the frame buffer's geometry, so `a` lies inside it. GOP frame
            // buffers are page aligned, so every pixel is a 4-byte aligned `u32`.
            unsafe {
                (fb.base as *mut u32)
                    .add(y * fb.stride + x)
                    .write_volatile(p)
            }
        }
    }
}

/// Draws and presents the status screen, then logs its geometry and the hash of what it
/// presented, which a screen dump of the frame buffer reproduces.
pub fn show(d: Display) {
    let fb = d.fb;
    let order = if fb.bgr { "BGR" } else { "RGB" };
    let pick = match d.pick {
        Pick::Requested => "requested",
        Pick::Current => "current",
        Pick::Largest => "largest",
    };
    log!(
        "modern display: mode {} of {} offered ({} usable), {}",
        d.mode,
        d.offered,
        d.usable,
        pick
    );
    match d.request {
        Ok(Some(kd::Request {
            width: w,
            height: h,
            ..
        })) if (w, h) != (fb.width, fb.height) => {
            log!("modern display: Display.TXT {w}x{h} is not offered")
        }
        Err(e) => log!("modern display: Display.TXT {e}; ignored"),
        _ => {}
    }
    let mut s = match Surface::new(fb.width, fb.height, fb.stride, fb.bgr, &mut *d.back) {
        Ok(s) => s,
        Err(e) => return log!("modern display: {e}"),
    };
    let scale = d.scale;
    let geometry = line(format_args!(
        "display {}x{} stride {} {order}, text scale {scale}",
        fb.width, fb.height, fb.stride
    ));
    let lines: [&[u8]; 3] = [
        geometry.text(),
        b"text: 8x8 font, printable ASCII; other characters show as ?",
        b"protected processes: see the serial log",
    ];
    let st = kd::status_screen(&mut s, scale, b"TempleOS modern profile", &lines);
    let mut redraw = Redraw::new(0);
    redraw.damage(st.area);
    let mut presented = 0;
    if let Some(a) = redraw.take(0) {
        present(&s, &fb, a);
        presented = a.pixels();
    }
    log!(
        "modern display: {}x{} stride {} {order} scale {scale}, {} cells, {} pixels presented, hash {:016x}",
        fb.width,
        fb.height,
        fb.stride,
        st.cells,
        presented,
        s.hash()
    );
    // SAFETY: written once, before any process runs; one core with interrupts off reads them.
    unsafe {
        (&raw mut SCREEN).write(Some((fb, d.back)));
        (&raw mut ACTIVE).write(Some(kd::Request {
            width: fb.width,
            height: fb.height,
            scale,
        }));
        (&raw mut RESOLUTIONS).write(d.resolutions);
        (&raw mut FONTS).write(d.fonts);
    }
}

/// `\Fonts\Sans.TTF` and `\Fonts\Mono.TTF` of the boot volume, as `boot` read them.
pub fn fonts() -> Fonts {
    // SAFETY: as in `show`; the array is copied out.
    unsafe { (&raw const FONTS).read() }
}

pub fn active() -> Option<kd::Request> {
    // SAFETY: initialized once by show before starting the desk or processes.
    unsafe { (&raw const ACTIVE).read() }
}

pub fn supported(r: kd::Request) -> bool {
    // SAFETY: immutable after show, which precedes the settings service.
    let modes = unsafe { &*(&raw const RESOLUTIONS) };
    modes.contains(&(r.width as u16, r.height as u16))
}

/// Runs `f` on the back buffer and presents the area it returns. With `hash` it returns the
/// hash of the whole screen, as the status screen's log line gives it; `None` without `hash`
/// or without a screen.
pub fn compose(f: impl FnOnce(&mut Surface) -> Option<Area>, hash: bool) -> Option<u64> {
    // SAFETY: the kernel runs with interrupts off on one core, and no caller of this module
    // keeps a reference to the buffers, so this is the only one.
    let (fb, back) = unsafe { (&raw mut SCREEN).as_mut().and_then(Option::as_mut)? };
    let mut s = Surface::new(fb.width, fb.height, fb.stride, fb.bgr, back).ok()?;
    if let Some(a) = f(&mut s) {
        present(&s, fb, a);
    }
    hash.then(|| s.hash())
}
