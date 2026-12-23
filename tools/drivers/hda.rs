//! QEMU's HD Audio controller (AD22, #642) as the holder of its device grant drives it: the
//! mapped BAR, a control page with the command rings and the buffer list, and PCM pages. The
//! start-up sound (`sound.rs`) and the AD22 fixture include it with `#[path]` and bring
//! `yield_now`. Polls only; the kernel stops the controller before it frees the pages.
#![allow(dead_code, reason = "each user calls a part of it")]
use super::yield_now;

/// Output stream 0: GCAP=4401 puts four input streams first.
pub const SD: usize = 0x100;

/// The control page holds the CORB at 0, the RIRB at 0x400 and the BDL at 0xc00.
pub struct Dev {
    pub bar: *mut u8,
    pub ctl: *mut u8,
    pub ctl_iova: u64,
    pub pcm: *mut u8,
    pub pcm_iova: u64,
    pub pcm_bytes: usize,
    pub wp: u8,
    pub rp: u8,
}

impl Dev {
    pub fn r8(&self, off: usize) -> u8 {
        // SAFETY: inside the 16 KiB BAR the grant mapped uncached at `bar`.
        unsafe { self.bar.add(off).read_volatile() }
    }
    pub fn r16(&self, off: usize) -> u16 {
        // SAFETY: as in `r8`, aligned.
        unsafe { self.bar.add(off).cast::<u16>().read_volatile() }
    }
    pub fn r32(&self, off: usize) -> u32 {
        // SAFETY: as in `r8`, aligned.
        unsafe { self.bar.add(off).cast::<u32>().read_volatile() }
    }
    pub fn w8(&self, off: usize, v: u8) {
        // SAFETY: as in `r8`.
        unsafe { self.bar.add(off).write_volatile(v) }
    }
    pub fn w16(&self, off: usize, v: u16) {
        // SAFETY: as in `r8`, aligned.
        unsafe { self.bar.add(off).cast::<u16>().write_volatile(v) }
    }
    pub fn w32(&self, off: usize, v: u32) {
        // SAFETY: as in `r8`, aligned.
        unsafe { self.bar.add(off).cast::<u32>().write_volatile(v) }
    }
    /// Polls `f` with yields; false after 20,000 tries.
    pub fn until(&self, f: impl Fn(&Dev) -> bool) -> bool {
        for _ in 0..20_000 {
            if f(self) {
                return true;
            }
            yield_now();
        }
        false
    }

    pub fn reset(&mut self) -> bool {
        self.w32(8, 0);
        if !self.until(|d| d.r32(8) & 1 == 0) {
            return false;
        }
        self.w32(8, 1);
        // The codec announces itself in STATESTS once the link is up.
        self.until(|d| d.r32(8) & 1 == 1) && self.until(|d| d.r16(0x0e) & 1 == 1)
    }

    pub fn rings(&mut self, rirb: u64) -> bool {
        self.w32(0x20, 0);
        self.w32(0x40, self.ctl_iova as u32);
        self.w32(0x44, (self.ctl_iova >> 32) as u32);
        self.w32(0x50, rirb as u32);
        self.w32(0x54, (rirb >> 32) as u32);
        self.w16(0x48, 0);
        self.w16(0x4a, 0x8000);
        if !self.until(|d| d.r16(0x4a) & 0x8000 != 0) {
            return false;
        }
        self.w16(0x4a, 0);
        if !self.until(|d| d.r16(0x4a) & 0x80ff == 0) {
            return false;
        }
        self.w16(0x58, 0x8000);
        // QEMU resets its response count only when RINTFL is cleared, and sets RINTFL only with
        // RINTCTL on; the count survives a controller reset. INTCTL stays 0 and INTx is off, so
        // RINTCTL raises no interrupt. 255 keeps a count a previous holder left from matching.
        self.w16(0x5a, 0xff);
        self.w8(0x5d, 5);
        self.w8(0x5c, 3);
        self.w8(0x4c, 2);
        self.wp = 0;
        self.rp = 0;
        true
    }

    pub fn submit(&mut self, node: u32, body: u32) {
        self.wp = self.wp.wrapping_add(1);
        // SAFETY: CORB slot `wp` of the control page this process owns; the engine consumed it.
        unsafe {
            self.ctl
                .add(usize::from(self.wp) * 4)
                .cast::<u32>()
                .write_volatile(node << 20 | body)
        };
        self.w16(0x48, u16::from(self.wp));
    }

    /// CORB read and write pointers, RIRB write pointer, both ring controls and GCTL, for a
    /// failure's log line.
    pub fn state(&self) -> u64 {
        u64::from(self.r16(0x4a)) << 48
            | u64::from(self.r16(0x48)) << 32
            | u64::from(self.r16(0x58)) << 16
            | u64::from(self.r8(0x4c)) << 8
            | u64::from(self.r8(0x5c))
            | u64::from(self.r8(8) & 1) << 7
    }

    pub fn verb(&mut self, node: u32, body: u32) -> Option<u32> {
        self.submit(node, body);
        let next = self.rp.wrapping_add(1);
        if !self.until(|d| d.r16(0x58) as u8 == next) {
            return None;
        }
        self.rp = next;
        // SAFETY: RIRB entry `rp` in the control page, published by the write pointer.
        let v = unsafe {
            self.ctl
                .add(0x400 + usize::from(next) * 8)
                .cast::<u32>()
                .read_volatile()
        };
        self.w8(0x5d, 1); // clears the response count, so QEMU sends the next one
        Some(v)
    }

    /// The codec route of the compatibility diagnostic (kernel/src/hda.rs): output at 48 kHz.
    pub fn route(&mut self) -> bool {
        if self.verb(0, 0xf0000) != Some(0x1af4_0022) {
            return false;
        }
        for (node, body) in [(2, 0x20011), (2, 0x70610), (2, 0x3b04a), (3, 0x70740)] {
            if self.verb(node, body).is_none() {
                return false;
            }
        }
        true
    }

    /// Writes `v` to both channels of frame `i` of the PCM pages, which wrap.
    pub fn frame(&self, i: usize, v: i16) {
        let at = i % (self.pcm_bytes / 4) * 4;
        // SAFETY: inside the `pcm_bytes` of PCM pages the grant's holder owns, aligned.
        unsafe {
            let p = self.pcm.add(at).cast::<i16>();
            p.write_volatile(v);
            p.add(1).write_volatile(v);
        }
    }

    /// Resets output stream 0 and runs it over the PCM pages, a looping two-entry BDL.
    pub fn start(&mut self) -> bool {
        let half = self.pcm_bytes / 2;
        for (i, (off, len)) in [(0, half), (half, half)].into_iter().enumerate() {
            let e = [
                (self.pcm_iova + off as u64) as u32,
                ((self.pcm_iova + off as u64) >> 32) as u32,
                len as u32,
                1,
            ];
            for (j, w) in e.into_iter().enumerate() {
                // SAFETY: BDL entry `i` at 0xc00 of the control page.
                unsafe {
                    self.ctl
                        .add(0xc00 + i * 16 + j * 4)
                        .cast::<u32>()
                        .write_volatile(w)
                };
            }
        }
        self.w16(SD, 1);
        if !self.until(|d| d.r16(SD) & 1 == 1) {
            return false;
        }
        self.w16(SD, 0);
        if !self.until(|d| d.r16(SD) & 1 == 0) {
            return false;
        }
        self.w8(SD + 2, 0x10);
        self.w8(SD + 3, 0x1c);
        self.w32(SD + 8, self.pcm_bytes as u32);
        self.w16(SD + 12, 1);
        self.w16(SD + 18, 0x11);
        self.w32(SD + 24, (self.ctl_iova + 0xc00) as u32);
        self.w32(SD + 28, ((self.ctl_iova + 0xc00) >> 32) as u32);
        self.w16(SD, 2);
        self.until(|d| d.r16(SD) & 2 == 2)
    }

    /// The stream's position in the PCM pages, in bytes.
    pub fn position(&self) -> u32 {
        self.r32(SD + 4)
    }

    /// Bytes the stream consumed since `last`, which must be less than the PCM pages ago.
    pub fn moved(&self, last: &mut u32) -> u64 {
        let (now, len) = (self.position(), self.pcm_bytes as u32);
        let by = now.wrapping_sub(*last).wrapping_add(len) % len;
        *last = now;
        u64::from(by)
    }

    /// Stops the stream.
    pub fn stop(&self) -> bool {
        self.w16(SD, 0);
        self.until(|d| d.r16(SD) & 2 == 0)
    }
}
