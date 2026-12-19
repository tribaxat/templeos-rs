//! AD24 (#644, docs/AD24-First-Driver.md): the first driver for a device the kernel lacks,
//! QEMU's RTL8139C+ (10ec:8139 revision 20) in C+ mode, run as an AD22 driver process behind
//! its VT-d domain. Written from the RTL8139C(L)+ datasheet and a behaviour summary of QEMU's
//! model (`hw/net/rtl8139.c`, read as documentation, never copied). C+ descriptors have the
//! 16-byte format of the RTL8169 family, the RTL8125B's (#634) included.
//!
//! Self-contained on purpose: the driver process includes this file with `#[path]`, so outside
//! the tests it uses only `core`, allocates nothing and names no other crate item. Everything
//! the device writes (registers, descriptor status, frame bytes) is data: it is validated and
//! copied, never used as an address, and a length only after its bounds are checked. The kernel
//! uses [`reset`] and [`stop`] to stop the controller when a grant ends.

/// QEMU's model: Realtek's IDs, revision 20h (RTL8139C+), an Ethernet controller.
pub const VENDOR: u16 = 0x10ec;
pub const DEVICE: u16 = 0x8139;
pub const REVISION: u8 = 0x20;
pub const CLASS: u32 = 0x02_0000;
/// Configuration dword 0x2c of QEMU's model: subsystem vendor 1af4, subsystem 1100.
pub const SUBSYSTEM: u32 = 0x1100_1af4;
/// Bytes of the register window (BAR0 I/O, BAR1 memory; both alias the same registers).
pub const BAR_BYTES: u64 = 256;

/// Registers (datasheet, register descriptions).
pub const IDR0: u16 = 0x00;
pub const IDR4: u16 = 0x04;
/// C+ transmit normal-priority descriptor start address, low and high dword.
pub const TNPDS: u16 = 0x20;
pub const CR: u16 = 0x37;
pub const IMR: u16 = 0x3c;
pub const ISR: u16 = 0x3e;
pub const TCR: u16 = 0x40;
pub const RCR: u16 = 0x44;
/// Configuration register write enable; 0 locks IDR0 to IDR5 and the configuration registers.
pub const CR9346: u16 = 0x50;
/// Clock run (`R`) or halt (`H`).
pub const HLTCLK: u16 = 0x5b;
pub const TPPOLL: u16 = 0xd9;
/// C+ command register (16 bits).
pub const CPCR: u16 = 0xe0;
/// C+ receive descriptor start address, low and high dword.
pub const RDSAR: u16 = 0xe4;

pub const CR_RST: u32 = 0x10;
pub const CR_RE: u32 = 0x08;
pub const CR_TE: u32 = 0x04;
/// Read-only: the legacy (non-C+) receive buffer is empty, which it always is in C+ mode.
pub const CR_BUFE: u32 = 0x01;
/// TCR's hardware version bits and the RTL8139C+ value under them.
pub const TCR_HWVER: u32 = 0x7cc0_0000;
pub const TCR_8139CPLUS: u32 = 0x7480_0000;
/// Standard inter-frame gap, unlimited DMA burst.
pub const TCR_VALUE: u32 = 0x0300_0700;
/// Accept frames to our own address and broadcasts.
pub const RCR_APM: u32 = 0x02;
pub const RCR_AB: u32 = 0x08;
/// TPPOLL: poll the normal-priority queue.
pub const TPPOLL_NPQ: u32 = 0x40;
pub const CPCR_RXENB: u32 = 0x02;
pub const CPCR_TXENB: u32 = 0x01;

/// Descriptor word 0: owned by the device, end of ring, first and last segment.
pub const OWN: u32 = 1 << 31;
pub const EOR: u32 = 1 << 30;
pub const FS: u32 = 1 << 29;
pub const LS: u32 = 1 << 28;
/// Receive status: error summary.
pub const RES: u32 = 1 << 21;
/// Receive buffer size, or received length with the CRC.
pub const RX_LEN: u32 = 0x1fff;
pub const TX_LEN: u32 = 0xffff;

/// The DMA region the driver asks for: page 0 holds both rings, page 1 the transmit buffers,
/// pages 2 to 5 the receive buffers.
pub const PAGES: u64 = 6;
pub const REGION: usize = 0x6000;
pub const TX_RING: usize = 0;
/// Rings are 256-byte aligned.
pub const RX_RING: usize = 0x800;
pub const TX_DESCS: usize = 2;
pub const RX_DESCS: usize = 8;
pub const TX_BUF: usize = 0x1000;
pub const RX_BUF: usize = 0x2000;
pub const BUF: usize = 2048;
const BUF_SIZE: u32 = 2048;
const DESC: usize = 16;
/// An Ethernet frame without its CRC, VLAN-tagged at most.
pub const FRAME_MAX: usize = 1518;
const FRAME_MIN: usize = 60;
const HEADER: usize = 14;
const CRC: usize = 4;
/// Reads of CR before a reset counts as failed.
pub const RESET_POLLS: u32 = 1000;

type Result<T> = core::result::Result<T, &'static str>;

/// The register window.
pub trait Regs {
    fn reg(&mut self, off: u16, width: u8) -> u32;
    fn set(&mut self, off: u16, width: u8, value: u32);
}

/// The register window and the driver's DMA region, addressed from its start.
pub trait Hw: Regs {
    /// The little-endian dword at byte `at` of the region.
    fn load(&mut self, at: usize) -> u32;
    fn store(&mut self, at: usize, value: u32);
}

/// Resets the controller and waits, bounded, for the reset bit to clear. A reset clears the
/// C+ enables and both descriptor indices; RCR keeps its value.
pub fn reset(r: &mut impl Regs) -> Result<()> {
    r.set(CR, 1, CR_RST);
    for _ in 0..RESET_POLLS {
        if r.reg(CR, 1) & CR_RST == 0 {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("reset timeout")
}

/// Turns both engines and the C+ enables off, masks interrupts, locks the configuration
/// registers, clears both ring addresses and resets; `Ok` only when the reset finished and CR
/// and CPCR read back zero. A holder that unlocked CR9346 may have changed the MAC, which the
/// next holder's identity probe then reports.
pub fn stop(r: &mut impl Regs) -> Result<()> {
    r.set(CR, 1, 0);
    r.set(CPCR, 2, 0);
    r.set(IMR, 2, 0);
    r.set(CR9346, 1, 0);
    for reg in [RDSAR, RDSAR + 4, TNPDS, TNPDS + 4] {
        r.set(reg, 4, 0);
    }
    reset(r)?;
    if r.reg(CR, 1) & (CR_RE | CR_TE | CR_RST) != 0 || r.reg(CPCR, 2) & 3 != 0 {
        return Err("engines still enabled after reset");
    }
    Ok(())
}

/// The running controller: where the device sees the region, the next descriptor of each
/// ring and the station address.
pub struct Nic {
    iova: u64,
    tx: usize,
    rx: usize,
    pub mac: [u8; 6],
}

fn rx_desc(i: usize) -> usize {
    RX_RING + i * DESC
}

fn tx_desc(i: usize) -> usize {
    TX_RING + i * DESC
}

fn bytes(w: u32) -> [u8; 4] {
    w.to_le_bytes()
}

/// The low and high dword of a device address.
#[allow(
    clippy::cast_possible_truncation,
    reason = "the two halves of a 64-bit address"
)]
fn halves(a: u64) -> (u32, u32) {
    (a as u32, (a >> 32) as u32)
}

impl Nic {
    /// Resets the controller, checks its revision, reads its address, builds both rings in
    /// the zeroed region the device reaches at `iova` and starts both engines.
    pub fn start(hw: &mut impl Hw, iova: u64) -> Result<Self> {
        if iova & 0xfff != 0 || iova.checked_add(REGION as u64).is_none() {
            return Err("region address");
        }
        reset(hw)?;
        if hw.reg(TCR, 4) & TCR_HWVER != TCR_8139CPLUS {
            return Err("not an RTL8139C+");
        }
        let lo = bytes(hw.reg(IDR0, 4));
        let hi = bytes(hw.reg(IDR4, 2));
        let mac = [lo[0], lo[1], lo[2], lo[3], hi[0], hi[1]];
        let nic = Self {
            iova,
            tx: 0,
            rx: 0,
            mac,
        };
        for i in 0..TX_DESCS {
            let eor = if i == TX_DESCS - 1 { EOR } else { 0 };
            for (w, v) in [eor, 0, 0, 0].into_iter().enumerate() {
                hw.store(tx_desc(i) + 4 * w, v);
            }
        }
        for i in 0..RX_DESCS {
            nic.arm(hw, i);
        }
        hw.set(HLTCLK, 1, u32::from(b'R'));
        hw.set(CPCR, 2, CPCR_RXENB | CPCR_TXENB);
        let (rx, tx) = (iova + RX_RING as u64, iova + TX_RING as u64);
        for (reg, a) in [(RDSAR, rx), (TNPDS, tx)] {
            let (lo, hi) = halves(a);
            hw.set(reg, 4, lo);
            hw.set(reg + 4, 4, hi);
        }
        // Enabling the engines resets both descriptor indices.
        hw.set(CR, 1, CR_RE | CR_TE);
        // TCR is writable only while the transmitter is on.
        hw.set(TCR, 4, TCR_VALUE);
        hw.set(RCR, 4, RCR_AB | RCR_APM);
        hw.set(IMR, 2, 0);
        hw.set(ISR, 2, 0xffff);
        Ok(nic)
    }

    /// Gives receive descriptor `i` back to the device with its own buffer. Every word is
    /// rewritten: the device's last write to it is not trusted.
    fn arm(&self, hw: &mut impl Hw, i: usize) {
        let buf = self.iova + (RX_BUF + i * BUF) as u64;
        let at = rx_desc(i);
        let (lo, hi) = halves(buf);
        hw.store(at + 4, 0);
        hw.store(at + 8, lo);
        hw.store(at + 12, hi);
        let eor = if i == RX_DESCS - 1 { EOR } else { 0 };
        // Ownership last: the device may take the descriptor at once.
        hw.store(at, OWN | eor | BUF_SIZE);
    }

    /// Queues `frame` (14 to 1518 bytes, padded to 60) on the next transmit descriptor and
    /// tells the device to poll. Refused while the device still owns that descriptor.
    pub fn send(&mut self, hw: &mut impl Hw, frame: &[u8]) -> Result<()> {
        if !(HEADER..=FRAME_MAX).contains(&frame.len()) {
            return Err("frame length");
        }
        let at = tx_desc(self.tx);
        if hw.load(at) & OWN != 0 {
            return Err("transmit ring full");
        }
        let len = frame.len().max(FRAME_MIN);
        let buf = TX_BUF + self.tx * BUF;
        for w in 0..len.div_ceil(4) {
            let mut b = [0u8; 4];
            for (j, v) in b.iter_mut().enumerate() {
                *v = frame.get(4 * w + j).copied().unwrap_or(0);
            }
            hw.store(buf + 4 * w, u32::from_le_bytes(b));
        }
        let iova = self.iova + buf as u64;
        let eor = if self.tx == TX_DESCS - 1 { EOR } else { 0 };
        let (lo, hi) = halves(iova);
        hw.store(at + 4, 0);
        hw.store(at + 8, lo);
        hw.store(at + 12, hi);
        // At most FRAME_MAX: fits the length field.
        let len = u32::try_from(len).map_err(|_| "frame length")?;
        hw.store(at, OWN | eor | FS | LS | len);
        hw.set(TPPOLL, 1, TPPOLL_NPQ);
        self.tx = (self.tx + 1) % TX_DESCS;
        Ok(())
    }

    /// Whether the device has finished with every transmit descriptor.
    pub fn sent(&self, hw: &mut impl Hw) -> bool {
        (0..TX_DESCS).all(|i| hw.load(tx_desc(i)) & OWN == 0)
    }

    /// The next received frame copied to `out` without its CRC: `Ok(None)` while the device
    /// still owns the next descriptor. A descriptor that is not one whole, error-free frame of
    /// a valid length is refused, and like every other given back to the device.
    pub fn recv(&mut self, hw: &mut impl Hw, out: &mut [u8; FRAME_MAX]) -> Result<Option<usize>> {
        let i = self.rx;
        let status = hw.load(rx_desc(i));
        if status & OWN != 0 {
            return Ok(None);
        }
        let len = (status & RX_LEN) as usize;
        let whole = status & (FS | LS) == FS | LS && status & RES == 0;
        let r = if !whole || !(HEADER + CRC..=FRAME_MAX + CRC).contains(&len) {
            Err("malformed receive descriptor")
        } else {
            let n = len - CRC;
            let buf = RX_BUF + i * BUF;
            for w in 0..n.div_ceil(4) {
                let b = bytes(hw.load(buf + 4 * w));
                for (j, v) in b.iter().enumerate() {
                    if let Some(o) = out.get_mut(4 * w + j).filter(|_| 4 * w + j < n) {
                        *o = *v;
                    }
                }
            }
            Ok(Some(n))
        };
        self.arm(hw, i);
        self.rx = (i + 1) % RX_DESCS;
        r
    }

    /// The receive descriptor the next frame lands in; the bad-DMA case points its buffer
    /// elsewhere.
    pub fn next_rx(&self) -> usize {
        rx_desc(self.rx)
    }
}

/// The guest's and the gateway's addresses on QEMU's user network (slirp).
pub const GUEST_IP: [u8; 4] = [10, 0, 2, 15];
pub const GATEWAY_IP: [u8; 4] = [10, 0, 2, 2];
/// The MAC slirp answers for its gateway.
pub const GATEWAY_MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
pub const ARP_LEN: usize = 42;

/// A broadcast ARP request from `mac` at [`GUEST_IP`] for [`GATEWAY_IP`].
pub fn arp_request(mac: [u8; 6]) -> [u8; ARP_LEN] {
    let mut f = [0u8; ARP_LEN];
    f[..6].copy_from_slice(&[0xff; 6]);
    f[6..12].copy_from_slice(&mac);
    f[12..14].copy_from_slice(&[0x08, 0x06]);
    // Ethernet, IPv4, address lengths 6 and 4, request.
    f[14..22].copy_from_slice(&[0, 1, 8, 0, 6, 4, 0, 1]);
    f[22..28].copy_from_slice(&mac);
    f[28..32].copy_from_slice(&GUEST_IP);
    f[38..42].copy_from_slice(&GATEWAY_IP);
    f
}

/// The sender's MAC when `frame` is an ARP reply to `mac` at [`GUEST_IP`] for [`GATEWAY_IP`].
pub fn arp_reply(frame: &[u8], mac: [u8; 6]) -> Option<[u8; 6]> {
    let f = frame.get(..ARP_LEN)?;
    let ok = f[..6] == mac
        && f[12..14] == [0x08, 0x06]
        && f[14..22] == [0, 1, 8, 0, 6, 4, 0, 2]
        && f[28..32] == GATEWAY_IP
        && f[32..38] == mac
        && f[38..42] == GUEST_IP;
    let mut sender = [0u8; 6];
    sender.copy_from_slice(&f[22..28]);
    ok.then_some(sender)
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "the simulator's addresses and lengths fit its 24 KiB region"
)]
mod tests {
    extern crate std;
    use super::*;
    use crate::workbench::{self, Bus, Desc, Id, Never, Session, Stop, Trace};
    use std::string::String;
    use std::vec::Vec;

    const MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
    const IOVA: u64 = 0x10_0000;
    const QEMU_NIC: Id = Id {
        vendor: VENDOR,
        device: DEVICE,
        rev: REVISION,
        class: CLASS,
    };
    const PROBE: &str = include_str!("../../tools/fixtures/ad24/probe.txt");
    const EVIDENCE: &str = include_str!("../../tools/fixtures/ad24/probe.evidence");

    /// The controller as the behaviour summary describes QEMU's model in C+ mode, with the
    /// driver's region as the only memory: a DMA outside it is a recorded fault, as the
    /// domain's is.
    struct Sim {
        regs: [u8; 256],
        mem: Vec<u8>,
        /// CR reads that still show the reset bit; `u32::MAX` never finishes.
        reset_reads: u32,
        resetting: u32,
        tx: usize,
        rx: usize,
        tx_stalled: bool,
        partial: Vec<u8>,
        sent: Vec<Vec<u8>>,
        faults: Vec<u64>,
        dropped: u32,
    }

    impl Sim {
        fn new() -> Self {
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

        fn r(&self, off: u16, width: u8) -> u32 {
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

        fn addr(&self, off: u16) -> u64 {
            u64::from(self.r(off, 4)) | u64::from(self.r(off + 4, 4)) << 32
        }

        /// The region's offset of the device address `a..a + n`, or a recorded fault.
        fn dma(&mut self, a: u64, n: usize) -> Option<usize> {
            match a.checked_sub(IOVA) {
                Some(o) if o as usize + n <= REGION => Some(o as usize),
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
                    let f = core::mem::take(&mut self.partial);
                    self.sent.push(f);
                }
            }
        }

        /// A frame from the wire, delivered as the model does.
        fn deliver(&mut self, frame: &[u8]) {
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

    impl Bus for &mut Sim {
        fn read(&mut self, off: u16, width: u8) -> u32 {
            self.reg(off, width)
        }
        fn write(&mut self, off: u16, width: u8, value: u32) {
            self.set(off, width, value);
        }
    }

    fn reply_to(mac: [u8; 6]) -> [u8; ARP_LEN] {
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

    fn started() -> (Sim, Nic) {
        let mut sim = Sim::new();
        let nic = Nic::start(&mut sim, IOVA).unwrap();
        (sim, nic)
    }

    /// The device-specific operation: an ARP request leaves with our address, padded to 60
    /// bytes, and the gateway's reply is received and recognised.
    #[test]
    fn arp_exchange() {
        let (mut sim, mut nic) = started();
        assert_eq!(nic.mac, MAC);
        assert_eq!(sim.reg(CR, 1), CR_RE | CR_TE | CR_BUFE);
        assert_eq!(sim.r(TCR, 4), TCR_VALUE);
        assert_eq!(sim.r(RCR, 4), RCR_AB | RCR_APM);
        nic.send(&mut sim, &arp_request(MAC)).unwrap();
        assert!(nic.sent(&mut sim));
        assert_eq!(sim.sent.len(), 1);
        let f = &sim.sent[0];
        assert_eq!(f.len(), 60);
        assert_eq!(&f[..ARP_LEN], &arp_request(MAC));
        assert!(f[ARP_LEN..].iter().all(|&b| b == 0));
        sim.deliver(&reply_to(MAC));
        let mut out = [0u8; FRAME_MAX];
        let n = nic.recv(&mut sim, &mut out).unwrap().unwrap();
        assert_eq!(n, ARP_LEN);
        assert_eq!(arp_reply(&out[..n], MAC), Some(GATEWAY_MAC));
        assert_eq!(nic.recv(&mut sim, &mut out), Ok(None));
        assert!(sim.faults.is_empty());
    }

    /// Other traffic is not mistaken for the reply.
    #[test]
    fn arp_reply_checks_every_field() {
        let good = reply_to(MAC);
        assert_eq!(arp_reply(&good, MAC), Some(GATEWAY_MAC));
        assert_eq!(arp_reply(&good[..41], MAC), None);
        for i in [0, 12, 21, 28, 32, 38] {
            let mut f = good;
            f[i] ^= 1;
            assert_eq!(arp_reply(&f, MAC), None, "byte {i}");
        }
        // Our own request is not a reply.
        assert_eq!(arp_reply(&arp_request(MAC), MAC), None);
    }

    /// Twenty frames pass through the eight receive descriptors: each is re-armed and the
    /// ring wraps at its end-of-ring descriptor.
    #[test]
    fn receive_ring_wraps() {
        let (mut sim, mut nic) = started();
        let mut out = [0u8; FRAME_MAX];
        for k in 0..20u8 {
            let mut f = reply_to(MAC);
            f[41] = k;
            sim.deliver(&f);
            let n = nic.recv(&mut sim, &mut out).unwrap().unwrap();
            assert_eq!(out[41], k);
            assert_eq!(n, ARP_LEN);
        }
        assert_eq!(sim.rx, 20 % RX_DESCS);
        assert_eq!(sim.dropped, 0);
        // Eight frames fill the ring; a ninth is dropped until the driver takes one.
        for _ in 0..9 {
            sim.deliver(&reply_to(MAC));
        }
        assert_eq!(sim.dropped, 1);
        for _ in 0..8 {
            assert!(nic.recv(&mut sim, &mut out).unwrap().is_some());
        }
        assert_eq!(nic.recv(&mut sim, &mut out), Ok(None));
    }

    /// While the device owns the next transmit descriptor the frame is refused; the ring
    /// wraps once the device catches up.
    #[test]
    fn transmit_busy_and_wrap() {
        let (mut sim, mut nic) = started();
        sim.tx_stalled = true;
        let f = arp_request(MAC);
        nic.send(&mut sim, &f).unwrap();
        nic.send(&mut sim, &f).unwrap();
        assert!(!nic.sent(&mut sim));
        assert_eq!(nic.send(&mut sim, &f), Err("transmit ring full"));
        sim.tx_stalled = false;
        sim.set(TPPOLL, 1, TPPOLL_NPQ);
        assert!(nic.sent(&mut sim));
        assert_eq!(sim.sent.len(), 2);
        for _ in 0..5 {
            nic.send(&mut sim, &f).unwrap();
        }
        assert_eq!(sim.sent.len(), 7);
        assert_eq!(nic.send(&mut sim, &[0; 13]), Err("frame length"));
        assert_eq!(nic.send(&mut sim, &[0; FRAME_MAX + 1]), Err("frame length"));
        nic.send(&mut sim, &[7; FRAME_MAX]).unwrap();
        assert_eq!(sim.sent.last().unwrap().len(), FRAME_MAX);
    }

    /// Device-written status is refused unless it is one whole error-free frame of a valid
    /// length; each refused descriptor is re-armed with the driver's own buffer, so nothing
    /// the device wrote into it survives.
    #[test]
    fn malformed_receive_refused() {
        let cases = [
            FS | 60,            // no last segment
            LS | 60,            // no first segment
            FS | LS | RES | 60, // error summary
            FS | LS | 17,       // shorter than a header and CRC
            FS | LS | RX_LEN,   // longer than any frame
            FS | LS | (FRAME_MAX + 5) as u32,
        ];
        for (k, status) in cases.into_iter().enumerate() {
            let (mut sim, mut nic) = started();
            let at = nic.next_rx();
            sim.store(at, status);
            sim.store(at + 8, 0xdead_0000); // a device-written address is never used
            sim.rx = 1; // the device wrote descriptor 0 and moved on
            let mut out = [0u8; FRAME_MAX];
            assert_eq!(
                nic.recv(&mut sim, &mut out),
                Err("malformed receive descriptor"),
                "case {k}"
            );
            assert!(out.iter().all(|&b| b == 0));
            assert_eq!(sim.load(at), OWN | BUF_SIZE);
            assert_eq!(sim.load(at + 8), (IOVA as u32) + RX_BUF as u32);
            // The ring moves on: the next frame lands in the next descriptor.
            sim.deliver(&reply_to(MAC));
            assert_eq!(nic.recv(&mut sim, &mut out), Ok(Some(ARP_LEN)));
        }
        let (mut sim, mut nic) = started();
        sim.store(nic.next_rx(), FS | LS | (FRAME_MAX + CRC) as u32);
        let mut out = [0u8; FRAME_MAX];
        assert_eq!(nic.recv(&mut sim, &mut out), Ok(Some(FRAME_MAX)));
    }

    /// A reset that never finishes is reported after a bounded number of reads; a different
    /// hardware revision is refused before any ring is built.
    #[test]
    fn reset_timeout_and_revision() {
        let mut sim = Sim::new();
        sim.reset_reads = u32::MAX;
        assert_eq!(
            Nic::start(&mut sim, IOVA).map(|n| n.mac),
            Err("reset timeout")
        );
        assert_eq!(stop(&mut sim), Err("reset timeout"));
        struct Old(Sim);
        impl Regs for Old {
            fn reg(&mut self, off: u16, width: u8) -> u32 {
                let v = self.0.reg(off, width);
                if off == TCR { v & !TCR_HWVER } else { v }
            }
            fn set(&mut self, off: u16, width: u8, value: u32) {
                self.0.set(off, width, value);
            }
        }
        impl Hw for Old {
            fn load(&mut self, at: usize) -> u32 {
                self.0.load(at)
            }
            fn store(&mut self, at: usize, value: u32) {
                self.0.store(at, value);
            }
        }
        let mut old = Old(Sim::new());
        assert_eq!(
            Nic::start(&mut old, IOVA).map(|n| n.mac),
            Err("not an RTL8139C+")
        );
        assert!(old.0.mem.iter().all(|&b| b == 0));
        assert_eq!(
            Nic::start(&mut Sim::new(), 0x1234).map(|n| n.mac),
            Err("region address")
        );
    }

    /// The kernel's stop leaves both engines and the C+ enables off, so neither ring is
    /// processed until a new start.
    #[test]
    fn stop_disables_both_engines() {
        let (mut sim, mut nic) = started();
        stop(&mut sim).unwrap();
        assert_eq!(sim.r(CR, 1), 0);
        assert_eq!(sim.r(CPCR, 2), 0);
        assert_eq!(sim.addr(RDSAR), 0);
        assert_eq!(sim.addr(TNPDS), 0);
        assert_eq!(sim.r(CR9346, 1), 0);
        sim.deliver(&reply_to(MAC));
        let mut out = [0u8; FRAME_MAX];
        assert_eq!(nic.recv(&mut sim, &mut out), Ok(None));
        nic.send(&mut sim, &arp_request(MAC)).unwrap();
        assert!(sim.sent.is_empty());
    }

    /// A receive buffer the driver points outside its region (the QEMU case points it at the
    /// kernel's sentinel page) is a DMA fault, not a write.
    #[test]
    fn foreign_buffer_faults() {
        let (mut sim, nic) = started();
        let at = nic.next_rx();
        sim.store(at + 8, 0x20_0000);
        let before = sim.mem.clone();
        sim.deliver(&reply_to(MAC));
        assert_eq!(sim.faults, [0x20_0000]);
        assert_eq!(sim.mem, before);
    }

    fn probe() -> Desc<'static> {
        Desc::parse(PROBE).unwrap()
    }

    fn run_probe(sim: &mut Sim) -> (core::result::Result<(), Stop>, Trace) {
        let d = probe();
        let mut s = Session::new(&d, QEMU_NIC, BAR_BYTES).unwrap();
        let mut a = s.attempt(sim, Never).unwrap();
        let r = a.run();
        (r, a.trace)
    }

    /// The workbench description of the identity probe runs on the simulator, and its
    /// evidence is the checked-in known-good record (`AD24_REGEN=1` rewrites it).
    #[test]
    fn workbench_probe_matches_evidence() {
        let d = probe();
        let (r, t) = run_probe(&mut Sim::new());
        assert_eq!(r, Ok(()));
        let mut ev = String::new();
        workbench::evidence(&mut ev, &d, QEMU_NIC, r, t.entries()).unwrap();
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tools/fixtures/ad24/probe.evidence"
        );
        if std::env::var_os("AD24_REGEN").is_some() {
            std::fs::write(path, &ev).unwrap();
        }
        assert_eq!(
            EVIDENCE.replace("\r\n", "\n"),
            ev,
            "regenerate with AD24_REGEN=1 cargo test -p klib rtl8139"
        );
        let mut known = Trace::default();
        workbench::known_good(EVIDENCE, &d, QEMU_NIC, &mut known).unwrap();
        assert_eq!(workbench::diverge(known.entries(), t.entries()), None);
        // A reset that never ends stops the attempt at its poll's bound.
        let mut stuck = Sim::new();
        stuck.reset_reads = u32::MAX;
        let (r, _) = run_probe(&mut stuck);
        assert!(matches!(r, Err(Stop::Timeout { step: 2, .. })), "{r:?}");
        // Another revision is a stale match: refused before any access.
        let old = Id {
            rev: 0x10,
            ..QEMU_NIC
        };
        assert!(Session::new(&d, old, BAR_BYTES).is_err());
    }
}
