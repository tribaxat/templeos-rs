//! The PS/2 mouse on the second port of the i8042 (`Kernel/SerialDev/Mouse.HC`). The
//! controller belongs to `kbd`; this module talks to the mouse through its functions.
//! The state is in the globals HolyC code reads: `ms_hard`, `ms_hard_last`, `ms`,
//! `ms_last` and `ms_grid`.
use crate::api::{ms, ms_grid, ms_hard, ms_hard_last, ms_last};
use crate::{kbd, log, mem, timer};
use core::arch::x86_64::_rdtsc;
use core::mem::zeroed;
use klib::hc::*;
use klib::hid::MsPkt;
use klib::que::{fifo_u8, lbtr, lbts};
use x86_64::instructions::interrupts::without_interrupts;

fn hard() -> *mut CMsHardStateGlbls {
    &raw mut ms_hard
}

/// `KbdMsInit` for the mouse and `MsInit` (`Mouse.HC:68,351`).
pub fn init() {
    let heap = mem::adam_heaps().1;
    // SAFETY: runs once, before the interrupt handler is installed.
    unsafe {
        let h = hard();
        h.write(zeroed());
        (*h).fifo = mem::must(fifo_u8::new(8, heap));
        (*h).fifo2 = mem::must(fifo_u8::new(0x1000, heap));
        (*h).scale.x = 0.5;
        (*h).scale.y = 0.5;
        (*h).scale.z = 1.0;
        (*h).prescale.x = (GR_WIDTH as f64 / 0.5 / 2.0) as i64;
        (*h).prescale.y = (GR_HEIGHT as f64 / 0.5 / 2.0) as i64;
        (*h).pos.x = GR_WIDTH >> 1;
        (*h).pos.y = GR_HEIGHT >> 1;
        (&raw mut ms_hard_last).write(h.read());
        let m = &raw mut ms;
        m.write(zeroed());
        (&raw mut ms_last).write(zeroed());
        (*m).scale.x = 1.0;
        (*m).scale.y = 1.0;
        (*m).scale.z = 1.0;
        (*m).show = 1;
        (*m).timestamp = _rdtsc() as i64;
        (*m).dbl_time = 0.350;
    }
    grid_init();
}

/// `GridInit` (`Mouse.HC:1`).
pub fn grid_init() {
    // SAFETY: plain stores into `ms_grid`.
    unsafe {
        let g = &raw mut ms_grid;
        (*g).x = 8.0;
        (*g).y = 8.0;
        (*g).z = 8.0;
        (*g).x_offset = 0.0;
        (*g).y_offset = 0.0;
        (*g).z_offset = 0.0;
        (*g).x_speed = 1.0;
        (*g).y_speed = 1.0;
        (*g).z_speed = 1.0;
        (*g).show = 0;
        (*g).snap = 0;
        (*g).coord = 0;
    }
}

/// `MsHardPktRead` (`Mouse.HC:84`): one byte from the mouse. Interrupts are off.
pub fn pkt_read(b: u8) {
    // SAFETY: interrupts are off, so nothing else uses the FIFOs.
    unsafe {
        let h = hard();
        let tsc = _rdtsc() as i64;
        if tsc > (*h).timestamp + ((&raw const timer::CNTS.0.time_stamp_freq).read() >> 3) {
            fifo_u8::flush((*h).fifo); // a packet that is an eighth of a second old
        }
        (*h).timestamp = tsc;
        fifo_u8::ins((*h).fifo, b);
        if fifo_u8::cnt((*h).fifo) == (*h).pkt_size {
            while let Some(b) = fifo_u8::rem((*h).fifo) {
                fifo_u8::ins((*h).fifo2, b);
            }
        }
    }
}

/// Whether whole packets wait for `hndlr`.
pub fn pending() -> bool {
    // SAFETY: the FIFO is read with interrupts off.
    without_interrupts(|| unsafe { fifo_u8::cnt((*hard()).fifo2) != 0 })
}

/// Empties the packet FIFO (part of `KbdMsRst`, `Mouse.HC:303`).
pub fn flush() {
    // SAFETY: as in `pending`.
    without_interrupts(|| unsafe { fifo_u8::flush((*hard()).fifo2) })
}

pub fn installed() -> bool {
    // SAFETY: a byte read.
    unsafe { (*hard()).installed != 0 }
}

pub fn install_in_progress() -> bool {
    // SAFETY: a byte read.
    unsafe { (*hard()).install_in_progress != 0 }
}

/// `MsHardSetPre` (`Mouse.HC:207`).
fn set_pre() {
    // SAFETY: plain copies of the two records.
    unsafe {
        let old = ms_hard_last.timestamp;
        (&raw mut ms_hard_last).write(hard().read());
        ms_hard_last.timestamp = old;
    }
}

/// `MsHardSetPost` and `MsHardSpeedSet` (`Mouse.HC:196,214`).
fn set_post() {
    // SAFETY: plain reads and writes of the mouse records.
    unsafe {
        let (h, last, g, m) = (
            hard(),
            &raw mut ms_hard_last,
            &raw const ms_grid,
            &raw mut ms,
        );
        (*h).pos.x = ((*h).prescale.x as f64 * (*h).scale.x * (*g).x_speed) as i64;
        (*h).pos.y = ((*h).prescale.y as f64 * (*h).scale.y * (*g).y_speed) as i64;
        (*h).pos.z = ((*h).prescale.z as f64 * (*h).scale.z * (*g).z_speed) as i64;
        let i = (klib::math::trunc((*m).scale.x * (*h).pos.x as f64 / (*g).x) * (*g).x) as i64
            + (*m).offset.x;
        if i < 0 {
            (*m).offset.x -= i;
        } else if i >= GR_WIDTH {
            (*m).offset.x += GR_WIDTH - 1 - i;
        }
        let i = (klib::math::trunc((*m).scale.y * (*h).pos.y as f64 / (*g).y) * (*g).y) as i64
            + (*m).offset.y;
        if i < 0 {
            (*m).offset.y -= i;
        } else if i >= GR_HEIGHT {
            (*m).offset.y += GR_HEIGHT - 1 - i;
        }
        let (p, q) = ((*h).pos, (*last).pos);
        if p.x != q.x || p.y != q.y || p.z != q.z {
            (*h).evt = 1;
            let (dx, dy) = (q.x - p.x, q.y - p.y);
            let dd = dx * dx + dy * dy;
            let dt = (*h).timestamp - (*last).timestamp;
            if dd != 0 && dt != 0 {
                let freq = (&raw const timer::CNTS.0.time_stamp_freq).read();
                (*h).speed = klib::math::sqrt(dd as f64) * freq as f64 / dt as f64;
            }
            (*last).timestamp = (*h).timestamp;
        } else if (*h).bttns != (*last).bttns {
            (*h).evt = 1;
        }
    }
}

/// `MsHardHndlr` (`Mouse.HC:242`): one PS/2 packet.
pub fn hndlr() {
    let mut b = [0u8; 4];
    // SAFETY: the FIFO is read with interrupts off.
    unsafe {
        let h = hard();
        for x in b.iter_mut().take((*h).pkt_size as usize) {
            *x = without_interrupts(|| fifo_u8::rem((*h).fifo2)).unwrap_or(0);
        }
    }
    let bttns = [
        b[0] & 1,
        b[0] >> 1 & 1,
        b[0] >> 2 & 1,
        b[3] >> 4 & 1,
        b[3] >> 5 & 1,
    ]
    .map(|v| v as i8);
    let dx = if b[0] & 0x10 != 0 {
        b[1] as i64 - 256
    } else {
        b[1] as i64
    };
    let dy = if b[0] & 0x20 != 0 {
        256 - b[2] as i64
    } else {
        -(b[2] as i64)
    };
    let dz = if b[3] & 8 != 0 {
        (b[3] & 7) as i64 - 8
    } else {
        (b[3] & 7) as i64
    };
    apply(MsPkt { bttns, dx, dy, dz });
}

/// The second half of `MsHardHndlr`: one decoded packet, from PS/2 or USB.
fn apply(p: MsPkt) {
    set_pre();
    // SAFETY: the record is plain data.
    unsafe {
        let h = hard();
        (*h).bttns = p.bttns;
        (*h).prescale.x += p.dx;
        (*h).prescale.y += p.dy;
        (*h).prescale.z += p.dz;
    }
    set_post();
}

/// USB mouse packets waiting for `usb_drain`. Only CPU0 tasks use it, which do not
/// preempt each other, and no interrupt does.
static mut USB_PKTS: ([MsPkt; 64], usize, usize) = (
    [MsPkt {
        bttns: [0; 5],
        dx: 0,
        dy: 0,
        dz: 0,
    }; 64],
    0,
    0,
);

/// Queues a packet from the USB task. When the queue is full the packet merges into the
/// newest one: the movement adds up and the buttons become this packet's, so the last
/// button state, a release included, is never lost.
pub fn usb_packet(p: MsPkt) {
    // SAFETY: see `USB_PKTS`; the timestamp is plain data that `set_post` reads.
    unsafe {
        (*hard()).timestamp = _rdtsc() as i64;
        let pkts = &raw mut USB_PKTS;
        let (q, head, len) = &mut *pkts;
        if *len == q.len() {
            let t = &mut q[(*head + *len - 1) % q.len()];
            t.bttns = p.bttns;
            t.dx = t.dx.saturating_add(p.dx);
            t.dy = t.dy.saturating_add(p.dy);
            t.dz = t.dz.saturating_add(p.dz);
        } else {
            q[(*head + *len) % q.len()] = p;
            *len += 1;
        }
    }
}

/// Applies the queued USB packets; `KbdMsHndlr` calls it.
pub fn usb_drain() {
    loop {
        // SAFETY: see `USB_PKTS`.
        let p = unsafe {
            let pkts = &raw mut USB_PKTS;
            let (q, head, len) = &mut *pkts;
            if *len == 0 {
                return;
            }
            let p = q[*head];
            (*head, *len) = ((*head + 1) % q.len(), *len - 1);
            p
        };
        apply(p);
    }
}

/// `MsHardSet` (`Mouse.HC:282`).
fn hard_set(x: i64, y: i64, z: i64, l: i64, r: i64) {
    // SAFETY: plain data.
    unsafe {
        let (h, g) = (hard(), &raw const ms_grid);
        (*h).timestamp = _rdtsc() as i64;
        set_pre();
        (*h).prescale.x = (x as f64 / (*h).scale.x / (*g).x_speed) as i64;
        (*h).prescale.y = (y as f64 / (*h).scale.y / (*g).y_speed) as i64;
        (*h).prescale.z = (z as f64 / (*h).scale.z / (*g).z_speed) as i64;
        (*h).bttns[0] = l as i8;
        (*h).bttns[1] = r as i8;
    }
    set_post();
}

/// `MsUpdate` (`Mouse.HC:9`).
pub fn update(x: i64, y: i64, z: i64, l: bool, r: bool) {
    // SAFETY: plain data; the text grid comes from the console.
    unsafe {
        let (m, g, t) = (
            &raw mut ms,
            &raw const ms_grid,
            &raw const crate::console::TEXT,
        );
        (*m).presnap.x = ((*m).scale.x * x as f64) as i64 + (*m).offset.x;
        (*m).presnap.y = ((*m).scale.y * y as f64) as i64 + (*m).offset.y;
        (*m).presnap.z = ((*m).scale.z * z as f64) as i64 + (*m).offset.z;
        let snap =
            |v: i64, step: f64, off: f64| (klib::math::trunc(v as f64 / step) * step + off) as i64;
        (*m).pos = if (*g).snap != 0 {
            CD3I64 {
                x: snap((*m).presnap.x, (*g).x, (*g).x_offset),
                y: snap((*m).presnap.y, (*g).y, (*g).y_offset),
                z: snap((*m).presnap.z, (*g).z, (*g).z_offset),
            }
        } else {
            (*m).presnap
        };
        (*m).pos.x = (*m).pos.x.clamp(0, GR_WIDTH - 1);
        (*m).pos.y = (*m).pos.y.clamp(0, GR_HEIGHT - 1);
        let (cols, rows) = ((*t).cols, (*t).rows);
        (*m).pos_text.x = (*m).pos.x / FONT_WIDTH;
        if (*m).pos_text.x >= cols {
            (*m).pos_text.x = cols - 1;
            (*m).pos.x = cols * FONT_WIDTH - 1;
        }
        (*m).pos_text.y = (*m).pos.y / FONT_HEIGHT;
        if (*m).pos_text.y >= rows {
            (*m).pos_text.y = rows - 1;
            (*m).pos.y = rows * FONT_HEIGHT - 1;
        }
        (*m).lb = l as i8;
        (*m).rb = r as i8;
        let sc = &raw mut kbd::KBD.0.scan_code;
        let set = |bit, on| if on { lbts(sc, bit) } else { lbtr(sc, bit) };
        set(SCf_MS_L_DOWN, l);
        set(SCf_MS_R_DOWN, r);
    }
}

/// `MsSet` (`Mouse.HC:46`).
pub fn set(mut x: i64, mut y: i64, mut z: i64, mut l: i64, mut r: i64) {
    // SAFETY: plain data.
    unsafe {
        let m = &raw const ms;
        if !(0..GR_WIDTH).contains(&x) {
            x = (*m).pos.x;
        }
        if !(0..GR_HEIGHT).contains(&y) {
            y = (*m).pos.y;
        }
        if z == i64::MAX {
            z = (*m).pos.z;
        }
        if !(0..=1).contains(&l) {
            l = (*m).lb as i64;
        }
        if !(0..=1).contains(&r) {
            r = (*m).rb as i64;
        }
        x = ((x - (*m).offset.x) as f64 / (*m).scale.x) as i64;
        y = ((y - (*m).offset.y) as f64 / (*m).scale.y) as i64;
        z = ((z - (*m).offset.z) as f64 / (*m).scale.z) as i64;
    }
    update(x, y, z, l != 0, r != 0);
    hard_set(x, y, z, l, r);
}

/// `KbdMsCmdAck` (`Keyboard.HC:69`): bytes for the mouse, each acknowledged.
fn cmd_ack(bytes: &[u8]) -> Result<(), ()> {
    for &b in bytes {
        let mut tries = 5;
        loop {
            let ack = kbd::cmd_send(KBD_CTRL, 0xD4)
                .and_then(|()| kbd::cmd_send(KBD_PORT, b))
                .and_then(|()| kbd::cmd_read());
            if ack == Ok(0xFA) {
                break;
            }
            if ack.is_err() {
                kbd::cmd_flush();
            }
            tries -= 1;
            if tries == 0 {
                return Err(());
            }
        }
    }
    Ok(())
}

/// `MsHardGetType` (`Mouse.HC:107`).
fn get_type() -> Result<(), ()> {
    cmd_ack(&[0xF2])?;
    let b = kbd::cmd_read()?;
    // SAFETY: plain data.
    unsafe {
        match b {
            3 => (*hard()).has_wheel = 1,
            4 => (*hard()).has_ext_bttns = 1,
            _ => {}
        }
    }
    Ok(())
}

/// `MsHardRst` (`Mouse.HC:118`) without the BIOS data area poke: resets the mouse,
/// asks for the wheel, and turns on IRQ 12 in the controller.
fn rst() {
    let set_up = || -> Result<(), ()> {
        kbd::cmd_flush();
        kbd::cmd_send(KBD_CTRL, 0xAD)?; // disable the keyboard
        kbd::cmd_send(KBD_CTRL, 0xA8)?; // enable the mouse
        cmd_ack(&[0xFF])?;
        let end = timer::hpet_after(10_000_000);
        while kbd::cmd_read().is_err() && timer::hpet() < end {}
        let _ = kbd::cmd_read();
        cmd_ack(&[0xF3, 200, 0xF3, 100, 0xF3, 80])?;
        get_type()?;
        cmd_ack(&[0xF3, 10])?;
        get_type()?;
        cmd_ack(&[0xE8, 0x03, 0xE6, 0xF3, 100, 0xF4])?;
        kbd::cmd_send(KBD_CTRL, 0x20)?;
        let b = kbd::cmd_read()?;
        kbd::cmd_send(KBD_CTRL, 0x60)?;
        kbd::cmd_send(KBD_PORT, (b | 2) & !0x20)
    };
    // The original counts a failure as success, "because the mouse sometimes still works".
    if set_up().is_err() {
        log!("mouse: set-up incomplete");
    }
    let _ = kbd::cmd_send(KBD_CTRL, 0xAE); // enable the keyboard
    // SAFETY: plain data.
    unsafe {
        let h = hard();
        (*h).pkt_size = if (*h).has_wheel != 0 || (*h).has_ext_bttns != 0 {
            4
        } else {
            3
        };
    }
}

/// `MsHardDrvrInstall` (`Mouse.HC:313`), which KMain spawns as a task of its own.
pub extern "sysv64" fn install(_: *mut u8) {
    // SAFETY: plain data; the interrupt handler drops bytes while the flag is set.
    unsafe {
        let h = hard();
        (*h).install_in_progress = 1;
        (*h).installed = 0;
        (*h).irqs_working = 0;
        (*h).bttns = [0; 5];
        (*h).has_wheel = 0;
        (*h).has_ext_bttns = 0;
    }
    // The controller's answers must not reach the interrupt handlers, as the original
    // masks IRQ 12 while it installs. With a mouse this takes milliseconds.
    // shortcut: without one the time-outs can keep interrupts off for seconds; poll with
    // interrupts on if a machine without a PS/2 mouse must boot quickly.
    without_interrupts(rst);
    kbd::ms_rst();
    // SAFETY: as above.
    unsafe {
        let h = hard();
        (*h).install_attempts += 1;
        (*h).installed = 1;
        (*h).evt = 1;
        (*h).install_in_progress = 0;
        log!("mouse ready, {}-byte packets", { (*h).pkt_size });
    }
}
