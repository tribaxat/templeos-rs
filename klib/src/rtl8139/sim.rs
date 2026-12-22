//! The RTL8139C+ simulator of the host tests: `klib::rtl8139`'s own and the guest-written
//! driver's (`klib/tests/ad24_eve.rs`). The parent module supplies the register names.
extern crate std;
use super::*;
use std::vec::Vec;

/// Bytes of a descriptor and of the frame check sequence.
const DESC: usize = 16;
const CRC: usize = 4;
pub const MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
pub const IOVA: u64 = 0x10_0000;

/// The controller as the behaviour summary describes QEMU's model in C+ mode, with the
/// driver's region as the only memory: a DMA outside it is a recorded fault, as the
/// domain's is.
pub struct Sim {
    pub regs: [u8; 256],
    pub mem: Vec<u8>,
    /// CR reads that still show the reset bit; `u32::MAX` never finishes.
    pub reset_reads: u32,
    pub resetting: u32,
    pub tx: usize,
    pub rx: usize,
    pub tx_stalled: bool,
    pub partial: Vec<u8>,
    pub sent: Vec<Vec<u8>>,
    pub faults: Vec<u64>,
    pub dropped: u32,
}

impl Sim {
    pub fn new() -> Self {
        let mut regs = [0u8; 256];
        regs[..6].copy_from_slice(&MAC);
        Self {
            regs,
            mem: std::vec![0; REGION],
            reset_reads: 2,
            resetting: 0,
            tx: 0,
            rx: 0,
            tx_stalled: false,
            partial: Vec::new(),
            sent: Vec::new(),
            faults: Vec::new(),
            dropped: 0,
        }
    }

    pub fn r(&self, off: u16, width: u8) -> u32 {
        let mut v = [0u8; 4];
        let o = usize::from(off);
        v[..usize::from(width)].copy_from_slice(&self.regs[o..o + usize::from(width)]);
        u32::from_le_bytes(v)
    }

    fn w(&mut self, off: u16, width: u8, value: u32) {
        let o = usize::from(off);
        self.regs[o..o + usize::from(width)]
            .copy_from_slice(&value.to_le_bytes()[..usize::from(width)]);
    }

    pub fn addr(&self, off: u16) -> u64 {
        u64::from(self.r(off, 4)) | u64::from(self.r(off + 4, 4)) << 32
    }

    /// The region's offset of the device address `a..a + n`, or a recorded fault.
    fn dma(&mut self, a: u64, n: usize) -> Option<usize> {
        match a.checked_sub(IOVA) {
            Some(o) if o as usize + n <= self.mem.len() => Some(o as usize),
            _ => {
                self.faults.push(a & !0xfff);
                None
            }
        }
    }

    fn word(&mut self, a: u64) -> Option<u32> {
        let o = self.dma(a, 4)?;
        Some(u32::from_le_bytes(self.mem[o..o + 4].try_into().unwrap()))
    }

    fn put(&mut self, a: u64, v: u32) {
        if let Some(o) = self.dma(a, 4) {
            self.mem[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
    }

    fn cplus(&self, bit: u32) -> bool {
        self.r(CPCR, 2) & bit != 0
    }

    fn reset(&mut self) {
        self.resetting = self.reset_reads;
        self.w(CR, 1, if self.reset_reads == 0 { 0 } else { CR_RST });
        self.w(CPCR, 2, 0);
        self.w(IMR, 2, 0);
        self.w(ISR, 2, 0);
        self.tx = 0;
        self.rx = 0;
    }

    fn transmit(&mut self) {
        if self.tx_stalled || self.r(CR, 1) & CR_TE == 0 || !self.cplus(CPCR_TXENB) {
            return;
        }
        for _ in 0..64 {
            let d = self.addr(TNPDS) + (self.tx * DESC) as u64;
            let Some(dw0) = self.word(d) else { return };
            if dw0 & OWN == 0 {
                return;
            }
            let buf = u64::from(self.word(d + 8).unwrap_or(0))
                | u64::from(self.word(d + 12).unwrap_or(0)) << 32;
            let n = (dw0 & TX_LEN) as usize;
            if let Some(o) = self.dma(buf, n) {
                let bytes = self.mem[o..o + n].to_vec();
                self.partial.extend(bytes);
            }
            self.put(d, dw0 & !OWN);
            self.tx = if dw0 & EOR != 0 {
                0
            } else {
                (self.tx + 1) % 64
            };
            if dw0 & LS != 0 {
                let f = std::mem::take(&mut self.partial);
                self.sent.push(f);
            }
        }
    }

    /// A frame from the wire, delivered as the model does.
    pub fn deliver(&mut self, frame: &[u8]) {
        let ring = self.addr(RDSAR);
        if self.r(CR, 1) & CR_RE == 0 || !self.cplus(CPCR_RXENB) || ring == 0 {
            return;
        }
        let rcr = self.r(RCR, 4);
        let bcast = frame[..6] == [0xff; 6];
        let mine = frame[..6] == self.regs[..6];
        if !(bcast && rcr & RCR_AB != 0 || mine && rcr & RCR_APM != 0) {
            return;
        }
        let d = ring + (self.rx * DESC) as u64;
        let Some(dw0) = self.word(d) else { return };
        if dw0 & OWN == 0 || ((dw0 & RX_LEN) as usize) < frame.len() + CRC {
            self.dropped += 1;
            return;
        }
        let buf = u64::from(self.word(d + 8).unwrap_or(0))
            | u64::from(self.word(d + 12).unwrap_or(0)) << 32;
        let mut data = frame.to_vec();
        data.extend([0xde, 0xad, 0xbe, 0xef]);
        let Some(o) = self.dma(buf, data.len()) else {
            return;
        };
        self.mem[o..o + data.len()].copy_from_slice(&data);
        let flag = if bcast { 1 << 25 } else { 1 << 26 };
        self.put(d, dw0 & EOR | FS | LS | flag | data.len() as u32);
        self.put(d + 4, 0);
        self.rx = if dw0 & EOR != 0 {
            0
        } else {
            (self.rx + 1) % 64
        };
    }
}

impl Regs for Sim {
    fn reg(&mut self, off: u16, width: u8) -> u32 {
        if off == CR && self.resetting > 0 {
            self.resetting = self.resetting.saturating_sub(1);
            if self.resetting == 0 {
                self.w(CR, 1, 0);
            }
            return CR_RST | CR_BUFE | self.r(CR, 1);
        }
        let v = self.r(off, width);
        if off == CR && width == 1 {
            return v | CR_BUFE;
        }
        if off == TCR && width == 4 {
            return TCR_8139CPLUS | v & !TCR_HWVER;
        }
        v
    }

    fn set(&mut self, off: u16, width: u8, value: u32) {
        match (off, width) {
            (CR, 1) => {
                if value & CR_RST != 0 {
                    self.reset();
                    return;
                }
                if value & CR_RE != 0 {
                    self.rx = 0;
                }
                if value & CR_TE != 0 {
                    self.tx = 0;
                }
                self.w(CR, 1, value & (CR_RE | CR_TE));
            }
            (TCR, 4) if self.r(CR, 1) & CR_TE == 0 => {}
            (ISR, 2) => {
                let v = self.r(ISR, 2) & !value;
                self.w(ISR, 2, v);
            }
            (TPPOLL, 1) => {
                if value & TPPOLL_NPQ != 0 {
                    self.transmit();
                }
            }
            _ => self.w(off, width, value),
        }
    }
}

impl Hw for Sim {
    fn load(&mut self, at: usize) -> u32 {
        u32::from_le_bytes(self.mem[at..at + 4].try_into().unwrap())
    }
    fn store(&mut self, at: usize, value: u32) {
        self.mem[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
}

pub fn reply_to(mac: [u8; 6]) -> [u8; ARP_LEN] {
    let mut f = [0u8; ARP_LEN];
    f[..6].copy_from_slice(&mac);
    f[6..12].copy_from_slice(&GATEWAY_MAC);
    f[12..14].copy_from_slice(&[0x08, 0x06]);
    f[14..22].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 2]);
    f[22..28].copy_from_slice(&GATEWAY_MAC);
    f[28..32].copy_from_slice(&GATEWAY_IP);
    f[32..38].copy_from_slice(&mac);
    f[38..42].copy_from_slice(&GUEST_IP);
    f
}
