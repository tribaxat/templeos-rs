//! The window service of the modern profile (AD11, #49, docs/AD11-Windows.md): windows reached
//! through process-owned handles, the PS/2 keyboard and mouse polled at the timer tick, and
//! composition onto the screen by damage at most every `PERIOD` ticks. The rules are
//! `klib::win`'s; this module owns the desk, the devices' bytes and the handles. The kernel
//! runs with interrupts off on one core, so the desk is touched by one flow at a time.
use super::{copy_in, copy_out, cur, state, writable};
use crate::{display, kbd, log};
use alloc::vec::Vec;
use klib::display::ui_scale;
use klib::handle::{self, Entry, Kind};
use klib::sys::*;
use klib::win::{Desk, EVENT_SIZE, MAX_PIXELS};

/// Ticks of 1 ms between two compositions at most.
const PERIOD: u64 = 16;
/// Controller bytes taken in one tick, so a stuck controller cannot hold the CPU.
const BYTES_PER_TICK: usize = 64;

/// A window's id and geometry as last logged.
type Seen = (u32, i64, i64, usize, usize);

struct Service {
    desk: Desk,
    /// Whether a window was ever opened: until then the status screen stays.
    live: bool,
    ticks: u64,
    packet: [u8; 3],
    got: usize,
    focus: Option<u32>,
    seen: Vec<Seen>,
}

static mut SVC: Option<Service> = None;

fn svc() -> Option<&'static mut Service> {
    // SAFETY: `init` writes it before any process runs; one core with interrupts off uses it,
    // and no caller keeps the reference across a switch.
    unsafe { (&raw mut SVC).as_mut().and_then(Option::as_mut) }
}

/// Sets up the input devices and the desk on the screen the status screen used; without a
/// screen the calls return `E_IO`.
pub fn init(i8042: bool) {
    let input = kbd::modern_init(i8042);
    log!(
        "modern input: PS/2 keyboard and mouse {}",
        if input { "polled" } else { "absent" }
    );
    let Some((w, h)) = display::size() else {
        return log!("modern windows: no screen");
    };
    // SAFETY: no process runs yet; this is the only write.
    unsafe {
        (&raw mut SVC).write(Some(Service {
            desk: Desk::new(w, h, ui_scale(w, h)),
            live: false,
            ticks: 0,
            packet: [0; 3],
            got: 0,
            focus: None,
            seen: Vec::new(),
        }))
    };
}

impl Service {
    /// A mouse byte: a 3-byte packet of buttons and 9-bit signed motion, y upwards.
    fn mouse(&mut self, b: u8) {
        if self.got == 0 && b & 8 == 0 {
            return; // out of step: the first byte always has bit 3 set
        }
        self.packet[self.got] = b;
        self.got += 1;
        if self.got == 3 {
            self.got = 0;
            let [f, x, y] = self.packet;
            if f & 0xC0 != 0 {
                return; // an overflowed motion is meaningless
            }
            let dx = i64::from(x) - (i64::from(f & 0x10) << 4);
            let dy = i64::from(y) - (i64::from(f & 0x20) << 3);
            self.desk.pointer(dx, -dy, u32::from(f & 7));
        }
    }

    /// Logs a change of the focus and of each window's geometry, the evidence of the tests.
    fn note(&mut self) {
        let focus = self
            .desk
            .focus()
            .and_then(|s| self.desk.window(s))
            .map(|w| w.id);
        if focus != self.focus {
            self.focus = focus;
            log!("win focus {}", focus.unwrap_or(0));
        }
        let now = self.desk.stack().map(|(_, w)| (w.id, w.x, w.y, w.w, w.h));
        if now.clone().eq(self.seen.iter().copied()) {
            return;
        }
        for g in now.clone().filter(|g| !self.seen.contains(g)) {
            log!("win {} at {},{} size {}x{}", g.0, g.1, g.2, g.3, g.4);
        }
        self.seen = now.collect();
    }

    fn present(&mut self, hash: bool) -> Option<u64> {
        display::compose(|s| self.desk.compose(s), hash)
    }
}

/// The timer tick in ring 3: takes the controller's bytes and composes when the period has
/// passed.
pub fn tick() {
    let Some(s) = svc() else { return };
    s.ticks += 1;
    for _ in 0..BYTES_PER_TICK {
        match kbd::modern_poll() {
            Some((true, b)) => s.mouse(b),
            Some((false, b)) => s.desk.scan(b),
            None => break,
        }
    }
    s.note();
    if s.live && s.ticks.is_multiple_of(PERIOD) {
        s.present(false);
    }
}

/// The supervisor's `screen`: composes now and logs the hash of the whole screen, which a
/// screen dump of the frame buffer reproduces.
pub fn screen() {
    let Some(s) = svc() else { return };
    s.note();
    if let Some(h) = s.present(true) {
        log!("win screen hash {h:016x}");
    }
}

/// The supervisor's `counts <name>`: windows and their pixels.
pub fn log_counts(name: &str) {
    if let Some(s) = svc() {
        let n = s.desk.stack().count();
        let px: usize = s.desk.stack().map(|(_, w)| w.w * w.h).sum();
        log!("win counts {name}: windows {n} pixels {px}");
    }
}

/// `window_create(w, h, out)`: a window of `w` by `h` logical pixels for the caller, on top
/// and focused; its handle (read and write) goes to `out`.
pub fn create(w: u64, h: u64, out: u64) -> Result<i64, i64> {
    let k = state();
    writable(k, out, 8)?;
    let p = cur(k);
    if p.handles.free() == 0 {
        return Err(E_LIMIT);
    }
    let s = svc().ok_or(E_IO)?;
    let side = |v: u64| usize::try_from(v).map_err(|_| E_INVAL);
    let slot = s.desk.create(p.pid, side(w)?, side(h)?)?;
    let e = Entry {
        kind: Kind::Window,
        rights: handle::READ | handle::WRITE,
        obj: slot as u32,
    };
    let hd = p.handles.insert(e)?; // a slot is free
    s.live = true;
    if let Some(win) = s.desk.window(slot) {
        log!("win {} open: proc {} {w}x{h}", win.id, p.pid);
    }
    copy_out(out, &hd.to_le_bytes())?;
    Ok(0)
}

/// `window_draw(h, rect, ptr, len)`: copies `len` bytes of `0xRRGGBB` pixels at `ptr` into the
/// rectangle `rect` names (four `u32`: x, y, width, height) of the window `h`. The rectangle
/// must lie inside the content and `len` be four bytes a pixel of it, checked before
/// anything is allocated; the pixels are copied once, and nothing changes on any error.
pub fn draw(h: u64, rect: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    let k = state();
    let slot = cur(k).handles.get(h, Kind::Window, handle::WRITE)?.obj as usize;
    let mut r = [0u8; 16];
    copy_in(rect, &mut r)?;
    let c = r.as_chunks::<4>().0;
    let [x, y, w, rows] = [0, 1, 2, 3].map(|i| u32::from_le_bytes(c[i]) as usize);
    let s = svc().ok_or(E_BADHANDLE)?;
    let win = s.desk.window(slot).ok_or(E_BADHANDLE)?;
    let fits = |p: usize, n: usize, max: usize| p.checked_add(n).is_some_and(|e| e <= max);
    let n = w * rows; // two 32-bit values: the product cannot overflow
    if !fits(x, w, win.w) || !fits(y, rows, win.h) || n > MAX_PIXELS || len != n as u64 * 4 {
        return Err(E_INVAL);
    }
    let mut px: Vec<u32> = Vec::new();
    px.try_reserve_exact(n).map_err(|_| E_LIMIT)?;
    px.resize(n, 0);
    // SAFETY: the bytes of `n` initialised `u32` of `px`, which nothing else uses meanwhile.
    let bytes = unsafe { core::slice::from_raw_parts_mut(px.as_mut_ptr().cast::<u8>(), n * 4) };
    copy_in(ptr, bytes)?;
    s.desk.draw(slot, (x, y, w, rows), &px)?;
    Ok(0)
}

/// `window_event(h, out)`: the next event of the window `h` as a 16-byte record at `out`;
/// returns 1, or 0 when none is queued. It never blocks.
pub fn event(h: u64, out: u64) -> Result<i64, i64> {
    let k = state();
    let slot = cur(k).handles.get(h, Kind::Window, handle::READ)?.obj as usize;
    writable(k, out, EVENT_SIZE as u64)?;
    let s = svc().ok_or(E_BADHANDLE)?;
    let Some(e) = s.desk.event(slot) else {
        return Ok(0);
    };
    copy_out(out, &e.record())?;
    Ok(1)
}

/// The last handle of the window in `slot` was closed, also by the end of its process.
pub fn close(slot: u32) {
    if let Some(s) = svc() {
        if let Some(win) = s.desk.window(slot as usize) {
            log!("win {} closed", win.id);
        }
        s.desk.close(slot as usize);
    }
}
