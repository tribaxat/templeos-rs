//! A simulated NVMe controller for the host tests of `nvmedrv` and the block channel: the
//! registers, the admin queue and one I/O queue pair, Identify, Read, Write and Flush against
//! in-memory namespaces of 512-byte blocks. The controller's only memory is its DMA region:
//! a data access outside the region, or outside the pages mapped for the command when the
//! simulated IOMMU confines it, is a recorded fault that fails the command and writes nothing.
use super::*;
use alloc::string::String;
use alloc::vec::Vec;

pub const BASE: u64 = 0x40_0000;
const BLK: usize = 512;

#[derive(Default, Clone, Copy)]
struct Q {
    base: u64,
    n: u16,
    head: u16,
    tail: u16,
    phase: bool,
}

pub struct Sim {
    pub mem: Vec<u8>,
    /// Namespace `i + 1`'s blocks.
    pub disks: Vec<Vec<u8>>,
    pub cc: u32,
    pub csts: u32,
    aqa: u32,
    asq: u64,
    acq: u64,
    pub master: bool,
    pub now: u64,
    /// Advance of the clock per reading, in microseconds; 0 freezes it.
    pub step: u64,
    /// Device addresses the controller was refused.
    pub faults: Vec<u64>,
    pub log: Vec<String>,
    /// With `Some`, the simulated IOMMU: the pages a data access may reach besides the queues.
    pub mapped: Option<Vec<u64>>,
    faults_at_map: usize,
    sq: [Q; 2],
    cq: [Q; 2],
    pub vwc: bool,
    pub flushes: u32,
    /// Fetches commands but never completes them.
    pub hang: bool,
    pub commands: u32,
}

impl Sim {
    /// A controller with namespaces of `blocks` blocks each, and a region of `pages` pages.
    pub fn new(pages: usize, blocks: &[u64]) -> Self {
        Sim {
            mem: alloc::vec![0; pages * n::PAGE],
            disks: blocks
                .iter()
                .map(|&b| alloc::vec![0; b as usize * BLK])
                .collect(),
            cc: 0,
            csts: 0,
            aqa: 0,
            asq: 0,
            acq: 0,
            master: false,
            now: 0,
            step: 10,
            faults: Vec::new(),
            log: Vec::new(),
            mapped: None,
            faults_at_map: 0,
            sq: [Q::default(); 2],
            cq: [Q::default(); 2],
            vwc: true,
            flushes: 0,
            hang: false,
            commands: 0,
        }
    }

    pub fn logged(&self, s: &str) -> bool {
        self.log.iter().any(|l| l.contains(s))
    }

    fn queue_page(&self, page: u64) -> bool {
        [self.asq, self.acq, self.sq[1].base, self.cq[1].base].contains(&page)
    }

    /// The region offset of a data access of `len` bytes at `addr`, or a recorded fault.
    fn reach(&mut self, addr: u64, len: usize) -> Option<usize> {
        let page = addr & !(n::PAGE as u64 - 1);
        let inside = addr >= BASE && addr + len as u64 <= BASE + self.mem.len() as u64;
        let allowed = match &self.mapped {
            Some(m) => m.contains(&page) || self.queue_page(page),
            None => true,
        };
        if inside && allowed && (addr + len as u64 - 1) & !(n::PAGE as u64 - 1) == page {
            Some((addr - BASE) as usize)
        } else {
            self.faults.push(addr);
            None
        }
    }

    fn put(&mut self, addr: u64, data: &[u8]) -> bool {
        match self.reach(addr, data.len()) {
            Some(at) => {
                self.mem[at..at + data.len()].copy_from_slice(data);
                true
            }
            None => false,
        }
    }

    fn get(&mut self, addr: u64, out: &mut [u8]) -> bool {
        match self.reach(addr, out.len()) {
            Some(at) => {
                out.copy_from_slice(&self.mem[at..at + out.len()]);
                true
            }
            None => false,
        }
    }

    /// The pages of a transfer of `len` bytes from its PRPs, or `None` after a fault.
    fn pages(&mut self, prp1: u64, prp2: u64, len: usize) -> Option<Vec<(u64, usize)>> {
        let page = n::PAGE as u64;
        let first = (page - prp1 % page).min(len as u64) as usize;
        let mut out = alloc::vec![(prp1, first)];
        let mut left = len - first;
        let more = left.div_ceil(n::PAGE);
        if more == 1 {
            out.push((prp2, left));
        } else if more > 1 {
            for i in 0..more {
                let mut e = [0u8; 8];
                if !self.get(prp2 + i as u64 * 8, &mut e) {
                    return None;
                }
                let take = left.min(n::PAGE);
                out.push((u64::from_le_bytes(e), take));
                left -= take;
            }
        }
        Some(out)
    }

    fn identify(&mut self, d: &[u32; 16]) -> u16 {
        let mut b = alloc::vec![0u8; n::PAGE];
        match d[10] as u8 {
            n::CNS_CONTROLLER => {
                b[4..24].copy_from_slice(b"SIM0                ");
                b[24..38].copy_from_slice(b"QEMU NVMe Ctrl");
                b[38..64].fill(b' ');
                b[77] = 5;
                b[512] = 0x66;
                b[513] = 0x44;
                b[516..520].copy_from_slice(&(self.disks.len() as u32).to_le_bytes());
                b[525] = u8::from(self.vwc);
            }
            n::CNS_NAMESPACE => {
                let Some(disk) = d[1].checked_sub(1).and_then(|i| self.disks.get(i as usize))
                else {
                    return 0x0B; // invalid namespace
                };
                b[0..8].copy_from_slice(&((disk.len() / BLK) as u64).to_le_bytes());
                b[130] = 9;
            }
            _ => return 0x02,
        }
        let prp1 = u64::from(d[6]) | u64::from(d[7]) << 32;
        if self.put(prp1, &b) { 0 } else { 0x04 }
    }

    fn io(&mut self, d: &[u32; 16]) -> u16 {
        let op = d[0] as u8;
        let Some(i) = d[1]
            .checked_sub(1)
            .map(|i| i as usize)
            .filter(|&i| i < self.disks.len())
        else {
            return 0x0B;
        };
        if op == n::OP_FLUSH {
            self.flushes += 1;
            return 0;
        }
        let lba = u64::from(d[10]) | u64::from(d[11]) << 32;
        let blocks = (d[12] & 0xFFFF) as usize + 1;
        let len = blocks * BLK;
        let start = lba as usize * BLK;
        if start + len > self.disks[i].len() {
            return 0x80; // LBA out of range
        }
        let (prp1, prp2) = (
            u64::from(d[6]) | u64::from(d[7]) << 32,
            u64::from(d[8]) | u64::from(d[9]) << 32,
        );
        let Some(pages) = self.pages(prp1, prp2, len) else {
            return 0x04;
        };
        let mut at = start;
        for (addr, take) in pages {
            let ok = if op == n::OP_WRITE {
                let mut buf = alloc::vec![0; take];
                let ok = self.get(addr, &mut buf);
                if ok {
                    self.disks[i][at..at + take].copy_from_slice(&buf);
                }
                ok
            } else {
                let data = self.disks[i][at..at + take].to_vec();
                self.put(addr, &data)
            };
            if !ok {
                return 0x04; // data transfer error
            }
            at += take;
        }
        0
    }

    fn admin(&mut self, d: &[u32; 16]) -> u16 {
        let base = u64::from(d[6]) | u64::from(d[7]) << 32;
        let (qid, size) = (d[10] as u16, (d[10] >> 16) as u16 + 1);
        match d[0] as u8 {
            n::OP_IDENTIFY => self.identify(d),
            n::OP_CREATE_CQ if qid == 1 => {
                self.cq[1] = Q {
                    base,
                    n: size,
                    phase: true,
                    ..Q::default()
                };
                0
            }
            n::OP_CREATE_SQ if qid == 1 => {
                self.sq[1] = Q {
                    base,
                    n: size,
                    ..Q::default()
                };
                0
            }
            _ => 0x01,
        }
    }

    /// Runs every command between the queue's head and its new tail.
    fn ring(&mut self, qid: usize) {
        if !self.master || self.csts & 1 == 0 {
            return;
        }
        while self.sq[qid].head != self.sq[qid].tail && !self.hang {
            let q = self.sq[qid];
            let at = (q.base - BASE) as usize + usize::from(q.head) * 64;
            let mut d = [0u32; 16];
            for (k, w) in d.iter_mut().enumerate() {
                let o = at + k * 4;
                *w = u32::from_le_bytes(self.mem[o..o + 4].try_into().unwrap());
            }
            self.sq[qid].head = (q.head + 1) % q.n;
            self.commands += 1;
            let sc = if qid == 0 {
                self.admin(&d)
            } else {
                self.io(&d)
            };
            let c = self.cq[qid];
            let at = (c.base - BASE) as usize + usize::from(c.tail) * 16;
            let dw2 = u32::from(self.sq[qid].head) | (qid as u32) << 16;
            let dw3 = (d[0] >> 16) | u32::from(c.phase) << 16 | u32::from(sc) << 17;
            for (k, w) in [0, 0, dw2, dw3].into_iter().enumerate() {
                self.mem[at + k * 4..at + k * 4 + 4].copy_from_slice(&u32::to_le_bytes(w));
            }
            self.cq[qid].tail = (c.tail + 1) % c.n;
            if self.cq[qid].tail == 0 {
                self.cq[qid].phase = !c.phase;
            }
        }
    }
}

impl Regs for Sim {
    fn r32(&mut self, off: usize) -> u32 {
        // MQES 63, TO 1, CSS NVM, MPSMIN 0, DSTRD 0.
        let cap: u64 = 63 | 1 << 24 | 1 << 37;
        match off {
            0x00 => cap as u32,
            0x04 => (cap >> 32) as u32,
            0x08 => 0x0001_0400,
            0x14 => self.cc,
            0x1C => self.csts,
            _ => 0,
        }
    }

    fn w32(&mut self, off: usize, v: u32) {
        match off {
            0x14 => {
                if v & 1 != 0 && self.cc & 1 == 0 {
                    self.sq[0] = Q {
                        base: self.asq,
                        n: (self.aqa & 0xFFF) as u16 + 1,
                        ..Q::default()
                    };
                    self.cq[0] = Q {
                        base: self.acq,
                        n: (self.aqa >> 16 & 0xFFF) as u16 + 1,
                        phase: true,
                        ..Q::default()
                    };
                    self.csts |= 1;
                } else if v & 1 == 0 {
                    self.csts &= !1;
                    self.sq = [Q::default(); 2];
                    self.cq = [Q::default(); 2];
                }
                self.cc = v;
            }
            0x24 => self.aqa = v,
            0x28 => self.asq = self.asq & !0xFFFF_FFFF | u64::from(v),
            0x2C => self.asq = self.asq & 0xFFFF_FFFF | u64::from(v) << 32,
            0x30 => self.acq = self.acq & !0xFFFF_FFFF | u64::from(v),
            0x34 => self.acq = self.acq & 0xFFFF_FFFF | u64::from(v) << 32,
            0x1000 | 0x1008 => {
                let qid = (off - 0x1000) / 8;
                self.sq[qid].tail = v as u16;
                self.ring(qid);
            }
            _ => {}
        }
    }

    fn now_us(&mut self) -> u64 {
        self.now += self.step;
        self.now
    }

    fn log(&mut self, line: core::fmt::Arguments) {
        self.log.push(alloc::format!("{line}"));
    }
}

impl Hw for Sim {
    fn base(&self) -> u64 {
        BASE
    }

    fn pages(&self) -> usize {
        self.mem.len() / n::PAGE
    }

    fn mem32(&mut self, at: usize) -> u32 {
        u32::from_le_bytes(self.mem[at..at + 4].try_into().unwrap())
    }

    fn set_mem32(&mut self, at: usize, v: u32) {
        self.mem[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn mem(&mut self, at: usize, out: &mut [u8]) {
        out.copy_from_slice(&self.mem[at..at + out.len()]);
    }

    fn enable_master(&mut self) -> Result<(), &'static str> {
        self.master = true;
        Ok(())
    }

    fn disable_master(&mut self) {
        self.master = false;
    }

    fn map(&mut self, pages: &[u64]) -> Result<(), &'static str> {
        if let Some(m) = &mut self.mapped {
            m.extend_from_slice(pages);
        }
        self.faults_at_map = self.faults.len();
        Ok(())
    }

    fn release(&mut self, pages: &[u64]) -> Result<(), &'static str> {
        if let Some(m) = &mut self.mapped {
            m.retain(|p| !pages.contains(p));
        }
        if self.mapped.is_some() && self.faults.len() > self.faults_at_map {
            return Err(FAULTED);
        }
        Ok(())
    }
}
