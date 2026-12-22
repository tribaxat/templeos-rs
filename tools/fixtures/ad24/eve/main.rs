#![no_std]
#![no_main]

mod tos;

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

type Mac = [u8; 6];
const LOCAL: Mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
const IP: [u8; 4] = [10, 0, 2, 15];
const GATEWAY: [u8; 4] = [10, 0, 2, 2];
// Ethernet type, ARP hardware and protocol types, address lengths.
const ARP: [u8; 8] = [8, 6, 0, 1, 8, 0, 6, 4];

fn request() -> [u8; 60] {
    let mut p = [0; 60]; // zero target MAC and Ethernet padding; NIC adds FCS
    p[..6].fill(0xff);
    p[6..12].copy_from_slice(&LOCAL);
    p[12..20].copy_from_slice(&ARP);
    p[20..22].copy_from_slice(&1u16.to_be_bytes());
    p[22..28].copy_from_slice(&LOCAL);
    p[28..32].copy_from_slice(&IP);
    p[38..42].copy_from_slice(&GATEWAY);
    p
}

fn reply(p: &[u8; 42]) -> Option<Mac> {
    let mut sender = [0; 6];
    sender.copy_from_slice(&p[22..28]);
    if p[..6] != LOCAL || p[6..12] != sender || p[12..20] != ARP
        || p[20..22] != [0, 2] || p[28..32] != GATEWAY
        || p[32..38] != LOCAL || p[38..42] != IP
        || sender[0] & 1 != 0 || sender == [0; 6] || sender == LOCAL
    {
        return None;
    }
    Some(sender)
}

const CR: usize = 0x37;
const IMR: usize = 0x3c;
const ISR: usize = 0x3e;
const TCR: usize = 0x40;
const RCR: usize = 0x44;
const HLTCLK: usize = 0x5b;
const TPPOLL: usize = 0xd9;
const CPCR: usize = 0xe0;
const RDSAR: usize = 0xe4;
const TNPDS: usize = 0x20;

// One coherent DMA page. Both ring bases are 256-byte aligned.
const TX: usize = 0;
const RX: usize = 256;
const TX_DATA: usize = 512;
const RX_DATA: usize = 1024;
const CAP: usize = 1536;
const COUNT: usize = 2;
const _: () = assert!(RX_DATA + COUNT * CAP <= 4096);
const OWN: u32 = 1 << 31;
const EOR: u32 = 1 << 30;
const SINGLE: u32 = (1 << 29) | (1 << 28); // FS | LS
const RX_ERR: u32 = (1 << 20) | (1 << 18); // error summary, CRC error
const TX_ERR: u32 = 1 << 23;

// Private accessors for the live grant only. The target is little-endian
// x86_64; all register/descriptor offsets use their native aligned widths.
struct Nic {
    bar: usize,
    cpu: usize,
    bus: u64,
}

impl Nic {
    fn r8(&self, reg: usize) -> u8 {
        unsafe { read_volatile((self.bar + reg) as *const u8) }
    }
    fn r32(&self, reg: usize) -> u32 {
        unsafe { read_volatile((self.bar + reg) as *const u32) }
    }
    fn w8(&self, reg: usize, val: u8) {
        unsafe { write_volatile((self.bar + reg) as *mut u8, val) }
    }
    fn w16(&self, reg: usize, val: u16) {
        unsafe { write_volatile((self.bar + reg) as *mut u16, val) }
    }
    fn w32(&self, reg: usize, val: u32) {
        unsafe { write_volatile((self.bar + reg) as *mut u32, val) }
    }
    fn ring(&self, reg: usize, offset: usize) {
        let addr = self.bus + offset as u64;
        self.w32(reg, addr as u32);
        self.w32(reg + 4, (addr >> 32) as u32);
    }
    fn status(&self, desc: usize) -> u32 {
        unsafe { read_volatile((self.cpu + desc) as *const u32) }
    }
    fn submit(&self, desc: usize, data: usize, flags: u32) {
        let addr = self.bus + data as u64;
        let d = (self.cpu + desc) as *mut u32;
        unsafe {
            write_volatile(d.add(1), 0);
            write_volatile(d.add(2), addr as u32);
            write_volatile(d.add(3), (addr >> 32) as u32);
            fence(Ordering::Release);
            write_volatile(d, OWN | flags);
        }
    }
    fn arm_rx(&self, i: usize) {
        let end = if i + 1 == COUNT { EOR } else { 0 };
        self.submit(RX + 16 * i, RX_DATA + CAP * i, end | CAP as u32);
    }
    fn reset(&self) -> bool {
        self.w8(CR, 0x10);
        for _ in 0..1024 {
            if self.r8(CR) & 0x10 == 0 {
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }

    fn exchange(&self) -> Option<Mac> {
        if self.r32(TCR) & 0x7cc0_0000 != 0x7480_0000 {
            return None;
        }
        self.w8(HLTCLK, b'R');
        if !self.reset() || (0..6).any(|i| self.r8(i) != LOCAL[i]) {
            return None;
        }
        self.w16(IMR, 0);
        self.w16(ISR, 0xffff);
        for i in 0..COUNT {
            self.arm_rx(i);
        }
        let packet = request();
        for (i, &byte) in packet.iter().enumerate() {
            unsafe { write_volatile((self.cpu + TX_DATA + i) as *mut u8, byte) };
        }
        self.submit(TX, TX_DATA, EOR | SINGLE | packet.len() as u32);
        fence(Ordering::SeqCst);
        self.w16(CPCR, 3); // C+ Tx and Rx; no VLAN stripping or offloads
        self.ring(TNPDS, TX);
        self.ring(RDSAR, RX);
        self.w8(CR, 0x0c); // enable receiver and transmitter
        self.w32(RCR, 0x0000_e702); // unlimited DMA, no FIFO threshold, physical match
        self.w8(TPPOLL, 0x40); // normal priority queue, exactly once

        let result = self.poll_reply();
        // Stop DMA before releasing even on a timeout or bad completion.
        self.w8(CR, 0);
        self.w16(CPCR, 0);
        self.w16(ISR, 0xffff);
        if self.reset() { result } else { None }
    }

    fn poll_reply(&self) -> Option<Mac> {
        let mut i = 0;
        for n in 0..1_000_000 {
            let tx = self.status(TX);
            if tx & OWN == 0 {
                if tx & TX_ERR != 0 {
                    return None;
                }
                let rx = self.status(RX + 16 * i);
                if rx & OWN == 0 {
                    fence(Ordering::Acquire);
                    let len = (rx & 0x1fff) as usize;
                    // Require the whole Ethernet/ARP header plus four FCS bytes.
                    if rx & (SINGLE | RX_ERR) == SINGLE && (46..=CAP).contains(&len) {
                        let mut header = [0; 42];
                        let base = self.cpu + RX_DATA + CAP * i;
                        for (j, byte) in header.iter_mut().enumerate() {
                            *byte = unsafe { read_volatile((base + j) as *const u8) };
                        }
                        if let Some(mac) = reply(&header) {
                            return Some(mac);
                        }
                    }
                    self.arm_rx(i);
                    i = (i + 1) % COUNT;
                }
            }
            if n % 4096 == 4095 {
                tos::yield_now();
            } else {
                core::hint::spin_loop();
            }
        }
        None
    }
}

fn resolve() -> Option<Mac> {
    let mut region = [0u64; 3];
    let handle = tos::sc(61, 0x38, region.as_mut_ptr() as u64, 0, 0);
    if handle < 0 {
        return None;
    }
    let grant = handle as u64;
    let [bar, len, _] = region;
    let mut dma = [0u64; 2];
    let result = if bar != 0 && bar & 3 == 0 && len >= 256
        && tos::sc(62, grant, 1, dma.as_mut_ptr() as u64, 0) == 0
        && dma[0] != 0 && dma[0] & 3 == 0 && dma[1] & 255 == 0
    {
        Nic { bar: bar as usize, cpu: dma[0] as usize, bus: dma[1] }.exchange()
    } else {
        None
    };
    tos::close(grant);
    result
}

fn mac_number(mac: Mac) -> u64 {
    mac.iter().fold(0, |n, &b| (n << 8) | u64::from(b))
}

fn main() -> u32 {
    let input = tos::block().handles[1];
    let mut command = [0u8; 32];
    let mut message = [0u8; 32];
    message[0] = 1; // [1,0,0,0] is also the failure response
    if tos::recv(input, &mut command) == 32 && command == message {
        if let Some(peer) = resolve() {
            message[8] = 1;
            message[16..24].copy_from_slice(&mac_number(LOCAL).to_le_bytes());
            message[24..32].copy_from_slice(&mac_number(peer).to_le_bytes());
        }
    }
    if tos::stdout(&message) < 0 { 1 } else { 0 }
}

