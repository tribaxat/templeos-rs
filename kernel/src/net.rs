//! Opt-in QEMU virtio-net-pci transport (AD13, decision I74, docs/AD13-Net-Device.md).
//! Modern 1af4:1041 only, split queues, polling, one buffer per packet. One run: DHCP and
//! an ICMP echo to the gateway through `klib::net`, a transport reset, the echo again,
//! then stop. It is a sequence of bounded steps: the compatibility profile runs them all
//! on Adam; the modern profile's scheduler runs one between process slices. No HolyC export.
//! The `https` case (#55, docs/AD13-TLS.md) instead takes a lease and then serves the
//! applications' `tcp_connect` (`with_stack`) until the scheduler ends it (`end_service`).
use crate::{dma, log, pci, timer};
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, compiler_fence};
use klib::{
    dma::Owner,
    net,
    pci::{Bar, BarKind},
    virtio_net::{
        self as vn, Descriptor, Direction, MAX_PACKET, Queue, admission, layout, layout::Layout,
    },
};

type Result<T> = core::result::Result<T, &'static str>;
/// The run: in a debug build `KERNEL_NET_CASE`, the `ping` self-test by default; a release build
/// has no self-test or fault case, and its run is the applications' service, `https` (I119).
const CASE: &str = match option_env!("KERNEL_NET_CASE") {
    Some(s) if cfg!(debug_assertions) => s,
    _ if cfg!(debug_assertions) => "ping",
    _ => "https",
};
const _: () = assert!(
    cfg!(debug_assertions) || option_env!("KERNEL_NET_CASE").is_none(),
    "KERNEL_NET_CASE selects a debug build's run; a release build only serves (I119)"
);
const BAR: u8 = 4; // QEMU's modern_mem_bar_idx; admission must place all four regions here.
const BAR_SIZE: usize = 0x4000;
const PAGES: usize = layout::RUNTIME_PAGE_LIMIT;
const GATEWAY: net::Ip = [10, 0, 2, 2];
// Common configuration (Virtio 1.2 4.1.4.3), offsets inside BAR 4 at the fixture's 0.
const FEATURE_SELECT: usize = 0;
const FEATURE: usize = 4;
const DRIVER_SELECT: usize = 8;
const DRIVER_FEATURE: usize = 12;
const CONFIG_VECTOR: usize = 16;
const STATUS: usize = 20;
const GENERATION: usize = 21;
const QUEUE_SELECT: usize = 22;
const QUEUE_SIZE: usize = 24;
const QUEUE_VECTOR: usize = 26;
const QUEUE_ENABLE: usize = 28;
const QUEUE_DESC: usize = 32;
/// Every field of the 56 copied bytes, at its natural width (Virtio 1.2 4.1.3.1).
const FIELDS: [(usize, usize); 19] = [
    (0, 4),
    (4, 4),
    (8, 4),
    (12, 4),
    (16, 2),
    (18, 2),
    (20, 1),
    (21, 1),
    (22, 2),
    (24, 2),
    (26, 2),
    (28, 2),
    (30, 2),
    (32, 4),
    (36, 4),
    (40, 4),
    (44, 4),
    (48, 4),
    (52, 4),
];
const ACKNOWLEDGE: u32 = 1;
const DRIVER: u32 = 2;
const DRIVER_OK: u32 = 4;
const FEATURES_OK: u32 = 8;
const NEEDS_RESET: u32 = 64;
const FAILED: u32 = 128;
/// Whether this build attaches the NIC, debug or release (I119); the modern profile reserves DMA
/// pages for it.
pub const ENABLED: bool = match option_env!("KERNEL_NET") {
    Some(v) => matches!(v.as_bytes(), b"qemu"),
    None => false,
};
static mut ATTACHED: Option<Net> = None;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Init,
    Lease,
    Echo(u16),
    Reset,
    Reinit,
    /// The `https` case: pump the stack for the applications' connections.
    Serve,
    Done,
}

struct Net {
    dev: pci::Device,
    regs: *mut u8,
    config: [u8; 256],
    bars: Vec<Bar>,
    mem: Option<dma::Region>,
    /// RX then TX; rebuilt with fresh identities after every reset.
    queues: Option<[Queue; 2]>,
    layout: Option<Layout>,
    notify: [usize; 2],
    /// RX buffer slot of each posted head.
    rx_slot: [usize; layout::RUNTIME_QUEUE_LIMIT],
    /// Device used index last consumed, per queue.
    seen: [u16; 2],
    ids: u64,
    mac: net::Mac,
    /// One-shot device-data fault of the `badhead`/`oversize` cases.
    inject: bool,
    frames: [u32; 2],
    phase: Phase,
    stack: Option<net::Stack>,
    /// HPET at stack creation (the stack's clock) and the current phase's deadline.
    t0: i64,
    deadline: i64,
}

/// Development fixture only: fresh QEMU/OVMF with the exact device line of
/// docs/AD13-Net-Device.md (`vectors=0`: no MSI-X; romfile empty). OVMF's own
/// VirtioNetDxe resets the device at ExitBootServices; `init` resets it again.
pub fn attach(boot: &crate::boot::BootInfo) {
    if !ENABLED {
        return;
    }
    let result = (|| {
        let functions = pci::scan().map_err(|_| "PCI scan")?;
        let nics = || functions.iter().filter(|f| f.header.class == [2, 0, 0]);
        let f = nics()
            .find(|f| (f.header.vendor, f.header.device) == (0x1af4, 0x1041))
            .or_else(|| nics().next())
            .ok_or("absent controller")?;
        let subsystem = pci::config_dword(f.bdf, 0x2c).map_err(|_| "PCI read")?;
        log!(
            "net: found {:04x}:{:04x} sub={subsystem:08x}",
            f.header.vendor,
            f.header.device
        );
        // 1af4:1000 is the transitional (legacy-capable) model: refused, as is any NIC
        // but QEMU's modern virtio-net with QEMU's default subsystem 1af4:1100.
        if (f.header.vendor, f.header.device) != (0x1af4, 0x1041) {
            return Err("unsupported controller");
        }
        if subsystem != 0x1100_1af4 {
            return Err("not QEMU's subsystem 1af4:1100");
        }
        // Virtio 1.2 4.1.2.1: a non-transitional device has revision 1 or more; QEMU's is 1.
        if pci::config_dword(f.bdf, 8).map_err(|_| "PCI read")? & 0xff != 1 {
            return Err("not revision 1");
        }
        // SAFETY: explicitly selected fresh QEMU fixture; OVMF's driver reset the
        // device at ExitBootServices and BME is cleared below before any page of
        // ours is published. CPU0 alone owns the page tables here. Release builds
        // reach this point only in the modern profile with KERNEL_NET=qemu.
        let mut dev = unsafe { pci::Device::claim(f.bdf) }.map_err(|_| "PCI claim")?;
        dev.disable_master().map_err(|_| "PCI master off")?;
        // SAFETY: same exclusive, quiescent development admission as claim.
        let bars = unsafe { dev.probe_bars() }
            .map_err(|_| "BAR probe")?
            .to_vec();
        let bar = bars.iter().find(|b| b.index == BAR).ok_or("BAR4 missing")?;
        if bar.kind != BarKind::Memory64 || bar.size != BAR_SIZE as u64 {
            return Err("BAR4 shape");
        }
        let config = dev.config().map_err(|_| "PCI config")?;
        // SAFETY: QEMU PCI bus addresses are physical; the validated BAR belongs
        // to this function, bus master off. Called before APs share these mappings.
        let regs = unsafe { dev.map_bar(BAR, boot) }.map_err(|_| "BAR map")?;
        // SAFETY: mapped exclusive function with BME clear; the fixture has no
        // MSI-X (vectors=0) and enable_decode disables INTx. Polling only.
        unsafe { dev.enable_decode() }.map_err(|_| "PCI decode")?;
        Ok(Net {
            dev,
            regs,
            config,
            bars,
            mem: None,
            queues: None,
            layout: None,
            notify: [0; 2],
            rx_slot: [0; layout::RUNTIME_QUEUE_LIMIT],
            seen: [0; 2],
            ids: 0,
            mac: [0; 6],
            inject: false,
            frames: [0; 2],
            phase: Phase::Init,
            stack: None,
            t0: 0,
            deadline: 0,
        })
    })();
    match result {
        Ok(d) => {
            log!("net: admitted QEMU 1af4:1041");
            // SAFETY: sole boot-core writer, consumed once on Adam.
            unsafe { (&raw mut ATTACHED).write(Some(d)) };
        }
        Err(e) => log!("net: refused {e}"),
    }
}

/// Compatibility profile: the whole run, on Adam before any HolyC code.
pub fn start() {
    while step() {
        crate::task::yield_now();
    }
}

/// One bounded step of the run; false once it has ended (or nothing is attached). The
/// modern profile's scheduler calls it between process slices, on the boot stack.
pub fn step() -> bool {
    // SAFETY: single consumer: Adam in the compatibility profile, the scheduler loop in
    // the modern one; no interrupt handler touches ATTACHED.
    let Some(d) = unsafe { (&raw mut ATTACHED).as_mut() }.and_then(Option::as_mut) else {
        return false;
    };
    let result = match d.step() {
        Ok(false) => return true,
        Ok(true) => Ok(()),
        Err(e) => Err(e),
    };
    let stop = d.stop();
    if stop.is_ok()
        && let Some(mem) = d.mem.take()
    {
        // SAFETY: stop read back device status 0 (reset complete: the device no
        // longer touches any ring or buffer) and then cleared BME.
        unsafe { mem.free() };
    }
    if result.is_ok() && stop.is_ok() {
        log!(
            "net: pass case={CASE} rx={} tx={} freed={PAGES}",
            d.frames[0],
            d.frames[1]
        );
    } else {
        let _ = d.dev.disable_master();
        // Region drop quarantines whatever an unproven stop leaves.
        log!(
            "net: failed case={CASE} result={result:?} stop={stop:?}; quarantined={}",
            d.mem.is_some()
        );
    }
    // SAFETY: as above; `d` is not used after this. Dropping it frees the stack; a region
    // still held is quarantined by its own drop.
    drop(unsafe { (&raw mut ATTACHED).replace(None) });
    false
}

/// The stack and its clock while the `https` case serves; `None` before the lease, after
/// the run, or in any other build. The scheduler's syscalls and relay use it between steps.
pub fn with_stack<R>(f: impl FnOnce(&mut net::Stack, u64) -> R) -> Option<R> {
    // SAFETY: as in `step`: the scheduler loop and the syscalls it runs are one consumer.
    let d = unsafe { (&raw mut ATTACHED).as_mut() }.and_then(Option::as_mut)?;
    if d.phase != Phase::Serve {
        return None;
    }
    let now = (timer::us_since(d.t0) / 1000) as u64;
    Some(f(d.stack.as_mut()?, now))
}

/// The frames the device received and sent so far (GUI26's totals); `None` without one.
pub fn frames() -> Option<[u32; 2]> {
    // SAFETY: as in `step`.
    unsafe { (&raw const ATTACHED).as_ref() }
        .and_then(Option::as_ref)
        .map(|d| d.frames)
}

/// The device's state for the panel (GUI18): `None` without one or once its run ended,
/// `Some(true)` while it serves the applications' connections, `Some(false)` before that.
pub fn state() -> Option<bool> {
    // SAFETY: as in `step`.
    unsafe { (&raw const ATTACHED).as_ref() }
        .and_then(Option::as_ref)
        .filter(|d| d.phase != Phase::Done)
        .map(|d| d.phase == Phase::Serve)
}

/// Ends the `https` case's service: the next `step` stops the device and logs the result.
pub fn end_service() {
    // SAFETY: as in `step`.
    if let Some(d) = unsafe { (&raw mut ATTACHED).as_mut() }.and_then(Option::as_mut)
        && d.phase == Phase::Serve
    {
        d.phase = Phase::Done;
    }
}

/// Polls `ready` until it holds, bounded by the HPET. Only short device waits (a reset,
/// one TX completion) use it; nothing yields, so it is safe in both profiles.
fn wait(us: i64, mut ready: impl FnMut() -> Result<bool>) -> Result<()> {
    let end = timer::hpet_after(us);
    loop {
        if ready()? {
            return Ok(());
        }
        if timer::hpet() >= end {
            return Err("timeout");
        }
        core::hint::spin_loop();
    }
}

impl Net {
    fn check(off: usize, bytes: usize) -> Result<()> {
        if !matches!(bytes, 1 | 2 | 4)
            || !off.is_multiple_of(bytes)
            || off.checked_add(bytes).is_none_or(|e| e > BAR_SIZE)
        {
            return Err("MMIO range");
        }
        Ok(())
    }
    fn read(&self, off: usize, bytes: usize) -> Result<u32> {
        Self::check(off, bytes)?;
        // SAFETY: exclusive UC BAR4 mapping of BAR_SIZE bytes; aligned checked span.
        // Register meaning relies on QEMU's fixed modern layout (common config at BAR4
        // offset 0); `init` touches only status and selectors before admission confirms it.
        Ok(unsafe {
            match bytes {
                1 => u32::from(self.regs.add(off).read_volatile()),
                2 => u32::from(self.regs.add(off).cast::<u16>().read_volatile()),
                _ => self.regs.add(off).cast::<u32>().read_volatile(),
            }
        })
    }
    fn write(&self, off: usize, bytes: usize, value: u32) -> Result<()> {
        Self::check(off, bytes)?;
        // SAFETY: same checked UC aperture as read.
        unsafe {
            match bytes {
                1 => self.regs.add(off).write_volatile(value as u8),
                2 => self
                    .regs
                    .add(off)
                    .cast::<u16>()
                    .write_volatile(value as u16),
                _ => self.regs.add(off).cast::<u32>().write_volatile(value),
            }
        };
        Ok(())
    }
    fn status(&self) -> Result<u32> {
        self.read(STATUS, 1)
    }
    fn set_status(&self, bits: u32) -> Result<()> {
        self.write(STATUS, 1, self.status()? | bits)
    }
    /// Device reset (Virtio 1.2 4.1.4.3.1): status 0, then wait to read back 0.
    fn reset_device(&self) -> Result<u8> {
        self.write(STATUS, 1, 0)?;
        wait(100_000, || Ok(self.status()? == 0))?;
        Ok(self.status()? as u8)
    }

    /// Checked pointer to `bytes` bytes at physical `address` inside our DMA region.
    fn dma(&self, address: u64, bytes: usize) -> Result<*mut u8> {
        let mem = self.mem.as_ref().ok_or("no DMA")?;
        let end = address.checked_add(bytes as u64).ok_or("DMA range")?;
        if address < mem.phys() || end > mem.phys() + mem.bytes() as u64 {
            return Err("DMA range");
        }
        Ok(address as *mut u8)
    }
    fn dma_write(&self, address: u64, bytes: &[u8]) -> Result<()> {
        let p = self.dma(address, bytes.len())?;
        for (i, b) in bytes.iter().enumerate() {
            // SAFETY: checked span of our exclusively owned, identity-mapped region.
            unsafe { p.add(i).write_volatile(*b) };
        }
        Ok(())
    }
    fn dma_read(&self, address: u64, out: &mut [u8]) -> Result<()> {
        let p = self.dma(address, out.len())?;
        for (i, b) in out.iter_mut().enumerate() {
            // SAFETY: as dma_write; device-written bytes are copied, never referenced.
            *b = unsafe { p.add(i).read_volatile() };
        }
        Ok(())
    }
    /// Ring indices are single aligned 16-bit accesses, so the device never sees a torn value.
    fn dma_u16(&self, address: u64, value: Option<u16>) -> Result<u16> {
        if !address.is_multiple_of(2) {
            return Err("DMA alignment");
        }
        let p = self.dma(address, 2)?.cast::<u16>();
        // SAFETY: checked, 2-aligned span of our exclusively owned, identity-mapped region.
        unsafe {
            match value {
                Some(v) => p.write_volatile(v.to_le()),
                None => return Ok(u16::from_le(p.read_volatile())),
            }
        }
        Ok(0)
    }
    fn plan(&self) -> Result<Layout> {
        self.layout.ok_or("no layout")
    }

    /// Reset, admit, negotiate, install both queues and fill RX. Used again after
    /// every transport reset; the DMA region is kept and its rings zeroed. Before
    /// admission it writes only status and the two select registers at QEMU's
    /// fixed offsets, then refuses unless admission places common config there.
    fn init(&mut self) -> Result<()> {
        self.reset_device()?;
        self.set_status(ACKNOWLEDGE)?;
        self.set_status(DRIVER)?;
        let mut offered = 0u64;
        for page in 0..2 {
            self.write(FEATURE_SELECT, 4, page)?;
            offered |= u64::from(self.read(FEATURE, 4)?) << (32 * page);
        }
        let mut copies = [[0u8; 56]; 2];
        for (i, copy) in copies.iter_mut().enumerate() {
            self.write(QUEUE_SELECT, 2, i as u32)?;
            for (off, bytes) in FIELDS {
                let v = self.read(off, bytes)?.to_le_bytes();
                copy[off..off + bytes].copy_from_slice(&v[..bytes]);
            }
        }
        let a =
            admission::admit_decoded(&self.config, &self.bars, offered, [&copies[0], &copies[1]])
                .map_err(|_| "admission")?;
        // The copies were read at offset 0; only that placement makes them valid.
        if [a.common, a.notify, a.isr, a.device]
            .iter()
            .any(|r| r.bar != BAR)
            || a.common.offset != 0
        {
            return Err("regions outside BAR4 offset 0");
        }
        if a.features & vn::MAC == 0 {
            return Err("no MAC feature");
        }
        let bar = self.bars.iter().find(|b| b.index == BAR).ok_or("BAR4")?;
        for (i, n) in self.notify.iter_mut().enumerate() {
            *n = (a.notifications[i] - bar.base) as usize; // admission bounded it in BAR4
        }
        for page in 0..2 {
            self.write(DRIVER_SELECT, 4, page)?;
            self.write(DRIVER_FEATURE, 4, (a.features >> (32 * page)) as u32)?;
        }
        self.set_status(FEATURES_OK)?;
        if self.status()? & FEATURES_OK == 0 {
            return Err("features refused");
        }
        if self.mem.is_none() {
            self.mem = Some(dma::alloc(Owner::Net, PAGES).map_err(|_| "DMA allocation")?);
        }
        let mem = self.mem.as_ref().ok_or("no DMA")?;
        let (base, _) = dma::range();
        let first = ((mem.phys() - base) / layout::PAGE_BYTES as u64) as usize;
        let l = layout::runtime_candidate(base, first, PAGES, 1 << 32, &a).map_err(|_| "layout")?;
        // SAFETY: device status read back 0 above, so it no longer touches the
        // region; the whole region is ours and identity mapped.
        unsafe { (mem.phys() as *mut u8).write_bytes(0, mem.bytes()) };
        self.layout = Some(l);
        let n = usize::from(l.queue_size);
        for (i, q) in l.queues.iter().enumerate() {
            self.write(QUEUE_SELECT, 2, i as u32)?;
            self.write(QUEUE_SIZE, 2, n as u32)?;
            self.write(QUEUE_VECTOR, 2, 0xffff)?;
            for (j, area) in [q.descriptors, q.available, q.used].iter().enumerate() {
                self.write(QUEUE_DESC + 8 * j, 4, area.address as u32)?;
                self.write(QUEUE_DESC + 8 * j + 4, 4, (area.address >> 32) as u32)?;
            }
            self.dma_u16(q.available.address, Some(1))?; // NO_INTERRUPT
            self.write(QUEUE_ENABLE, 2, 1)?;
            if self.read(QUEUE_SIZE, 2)? != n as u32 || self.read(QUEUE_ENABLE, 2)? != 1 {
                return Err("queue setup not taken");
            }
        }
        self.write(CONFIG_VECTOR, 2, 0xffff)?;
        let generation = self.read(GENERATION, 1)?;
        for i in 0..6 {
            // device-config region: admission bounded it to >= 6 bytes inside BAR4
            self.mac[i] = self.read(a.device.offset as usize + i, 1)? as u8;
        }
        if self.read(GENERATION, 1)? != generation {
            return Err("config changed while read");
        }
        self.ids += 2;
        let mut queues = [
            Queue::new(self.ids - 2, n, Direction::Receive).map_err(|_| "queue")?,
            Queue::new(self.ids - 1, n, Direction::Transmit).map_err(|_| "queue")?,
        ];
        for q in &mut queues {
            q.activate(a.features).map_err(|_| "activate")?;
        }
        self.queues = Some(queues);
        self.seen = [0; 2];
        // SAFETY: rings and their buffers are zeroed, pinned and owned by this
        // driver until a read-back reset; INTx is off and MSI-X absent.
        unsafe { self.dev.enable_master() }.map_err(|_| "PCI master")?;
        for slot in 0..n {
            self.post_rx(slot)?;
        }
        self.set_status(DRIVER_OK)?;
        if self.status()? & (FAILED | NEEDS_RESET) != 0 {
            return Err("device failed");
        }
        self.notify(0) // Virtio 1.2 3.1.1: no notification before DRIVER_OK.
    }

    fn notify(&self, i: usize) -> Result<()> {
        compiler_fence(Ordering::SeqCst);
        self.write(self.notify[i], 2, i as u32)
    }

    fn queue(&mut self, i: usize) -> Result<&mut Queue> {
        self.queues.as_mut().map(|q| &mut q[i]).ok_or("no queues")
    }

    /// Post `d` and publish it: descriptor, ring slot, then index. Callers notify.
    fn post(&mut self, i: usize, d: Descriptor) -> Result<u16> {
        let p = self.queue(i)?.post(d).map_err(|_| "post")?;
        let q = self.plan()?.queues[i];
        let head = u64::from(p.head);
        self.dma_write(q.descriptors.address + 16 * head, &d.encode())?;
        let slot = q.available.address + 4 + 2 * u64::from(p.avail_slot);
        self.dma_u16(slot, Some(p.head))?;
        compiler_fence(Ordering::Release);
        self.dma_u16(q.available.address + 2, Some(p.avail_index))?;
        Ok(p.head)
    }

    fn post_rx(&mut self, slot: usize) -> Result<()> {
        let address = self.plan()?.buffers[0].address + (slot * MAX_PACKET) as u64;
        let d = Descriptor {
            address,
            length: MAX_PACKET as u32,
            flags: 2, // device-writable
            next: 0,
        };
        let head = self.post(0, d)?;
        *self.rx_slot.get_mut(usize::from(head)).ok_or("RX head")? = slot;
        Ok(())
    }

    /// The device's used index and the element at our next used slot, or None.
    fn used(&mut self, i: usize) -> Result<Option<(u16, [u8; 8])>> {
        let q = self.plan()?.queues[i];
        let idx = self.dma_u16(q.used.address + 2, None)?;
        if idx == self.seen[i] {
            return Ok(None);
        }
        compiler_fence(Ordering::Acquire);
        let slot = self.queue(i)?.used_slot() as u64;
        let mut element = [0; 8];
        self.dma_read(q.used.address + 4 + 8 * slot, &mut element)?;
        Ok(Some((idx, element)))
    }

    /// Send one frame and wait for its completion (one TX buffer in flight).
    fn send(&mut self, frame: &[u8]) -> Result<()> {
        let packet = vn::transmit(frame).map_err(|_| "TX frame")?;
        let address = self.plan()?.buffers[1].address;
        self.dma_write(address, &packet)?;
        let d = Descriptor {
            address,
            length: packet.len() as u32,
            flags: 0,
            next: 0,
        };
        self.post(1, d)?;
        self.notify(1)?;
        wait(1_000_000, || {
            let Some((idx, element)) = self.used(1)? else {
                return Ok(false);
            };
            let q = self.queue(1)?;
            let epoch = q.epoch();
            match q.complete(epoch, idx, &element, &[]) {
                Ok(Some(_)) => {
                    self.seen[1] = self.seen[1].wrapping_add(1);
                    self.frames[1] += 1;
                    Ok(true)
                }
                Ok(None) => Ok(false),
                Err(_) => Err("TX used element"),
            }
        })
    }

    /// Hand every completed RX frame to the stack and repost its buffer.
    fn receive(&mut self, stack: &mut net::Stack, now: u64) -> Result<()> {
        while let Some((idx, mut element)) = self.used(0)? {
            if self.inject {
                self.inject = false;
                match CASE {
                    "badhead" => element[..4].copy_from_slice(&999u32.to_le_bytes()),
                    _ => element[4..].copy_from_slice(&(MAX_PACKET as u32 + 1).to_le_bytes()),
                }
                log!("net: injected case={CASE} element={element:02x?}");
            }
            let id = u32::from_le_bytes([element[0], element[1], element[2], element[3]]);
            let length = u32::from_le_bytes([element[4], element[5], element[6], element[7]]);
            let mut buf = [0u8; MAX_PACKET];
            let slot = self.rx_slot.get(id as usize).copied();
            let n = (length as usize).min(MAX_PACKET);
            if let Some(slot) = slot {
                let address = self.plan()?.buffers[0].address + (slot * MAX_PACKET) as u64;
                self.dma_read(address, &mut buf[..n])?;
            }
            let q = self.queue(0)?;
            let epoch = q.epoch();
            // Unknown heads, lengths over the posted buffer and bad headers are refused
            // here; the queue is then Failed and only a reset brings it back.
            let c = match q.complete(epoch, idx, &element, &buf[..n]) {
                Ok(Some(c)) => c,
                Ok(None) => return Ok(()),
                Err(e) => {
                    log!(
                        "net: rejected RX element id={id} len={length} err={e:?} hdr={:02x?}",
                        &buf[..12]
                    );
                    return Err("RX used element");
                }
            };
            if let Some(frame) = c.frame {
                let _ = stack.receive(frame, now); // a malformed frame is dropped
            }
            self.seen[0] = self.seen[0].wrapping_add(1);
            self.frames[0] += 1;
            self.post_rx(slot.ok_or("RX head")?)?;
            self.notify(0)?;
        }
        Ok(())
    }

    /// One pass: send what the stack queues and feed it what has arrived.
    fn pump(&mut self, stack: &mut net::Stack) -> Result<()> {
        let now = (timer::us_since(self.t0) / 1000) as u64;
        while let Some(f) = stack.poll(now) {
            self.send(&f)?;
        }
        self.receive(stack, now)
    }

    fn ping(&mut self, stack: &mut net::Stack, seq: u16) -> Result<()> {
        let now = (timer::us_since(self.t0) / 1000) as u64;
        stack.ping(GATEWAY, 0xad13, seq, now).map_err(|_| "ping")?;
        self.enter(Phase::Echo(seq), 2_000_000);
        Ok(())
    }

    fn enter(&mut self, phase: Phase, us: i64) {
        self.phase = phase;
        self.deadline = timer::hpet_after(us);
    }

    /// Transport reset: stop both ledgers, reset the device, require status 0.
    fn reset(&mut self) -> Result<()> {
        self.inject = false; // an unconsumed fault must not corrupt the rebuilt queue
        let mut queues = self.queues.take().ok_or("no queues")?;
        for q in &mut queues {
            q.begin_reset();
        }
        let status = self.reset_device()?;
        for q in &mut queues {
            q.finish_reset(status).map_err(|_| "reset ledger")?;
        }
        log!("net: reset status={status} outstanding=0");
        Ok(())
    }

    /// One phase action or one pump; Ok(true) when the run has passed.
    fn step(&mut self) -> Result<bool> {
        let mut stack = self.stack.take();
        let r = self.advance(&mut stack);
        self.stack = stack;
        r?;
        if self.phase == Phase::Done {
            return Ok(true);
        }
        if matches!(self.phase, Phase::Lease | Phase::Echo(_)) && timer::hpet() >= self.deadline {
            return Err("timeout");
        }
        Ok(false)
    }

    fn advance(&mut self, stack: &mut Option<net::Stack>) -> Result<()> {
        match self.phase {
            Phase::Init => {
                if !matches!(CASE, "ping" | "badhead" | "oversize" | "https") {
                    return Err("unknown case");
                }
                self.init()?;
                let l = self.plan()?;
                log!(
                    "net: up mac={:02x?} queues={} pages={}",
                    self.mac,
                    l.queue_size,
                    l.pages
                );
                self.t0 = timer::hpet();
                // The seed of DHCP, DNS and TCP identifiers: RDRAND, which the https case
                // requires; the transport cases fall back to the guessable HPET.
                let seed = match crate::cpu::rdrand64() {
                    Some(s) => s,
                    None if CASE == "https" => return Err("no RDRAND"),
                    None => self.t0 as u64,
                };
                *stack = Some(net::Stack::new(self.mac, seed));
                self.enter(Phase::Lease, 5_000_000);
            }
            Phase::Lease => {
                let s = stack.as_mut().ok_or("no stack")?;
                self.pump(s)?;
                if let Some(lease) = s.lease() {
                    log!(
                        "net: lease addr={:?} router={:?} mask={:?}",
                        lease.addr,
                        lease.router,
                        lease.mask
                    );
                    if CASE == "https" {
                        self.phase = Phase::Serve;
                    } else {
                        self.ping(s, 1)?;
                    }
                }
            }
            Phase::Echo(seq) => {
                let s = stack.as_mut().ok_or("no stack")?;
                match self.pump(s) {
                    // Fault cases: the corrupted element must be refused, then reset.
                    Err("RX used element") if seq == 2 && CASE != "ping" => {
                        self.phase = Phase::Reset;
                        return Ok(());
                    }
                    r => r?,
                }
                if s.pong() != Some((GATEWAY, 0xad13, seq)) {
                    return Ok(());
                }
                log!("net: echo seq={seq} from 10.0.2.2");
                match seq {
                    1 => {
                        // ping: reset on purpose after echo 2. Fault cases: corrupt the
                        // next RX used element as a device would.
                        self.inject = CASE != "ping";
                        self.ping(s, 2)?;
                    }
                    2 if CASE != "ping" => return Err("fault not detected"),
                    2 => self.phase = Phase::Reset,
                    _ => {
                        log!("net: recovered after reset");
                        self.phase = Phase::Done;
                    }
                }
            }
            Phase::Reset => {
                self.reset()?;
                self.phase = Phase::Reinit;
            }
            Phase::Reinit => {
                self.init()?;
                let s = stack.as_mut().ok_or("no stack")?;
                self.ping(s, 3)?;
            }
            Phase::Serve => self.pump(stack.as_mut().ok_or("no stack")?)?,
            Phase::Done => {}
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        let mut queues = self.queues.take();
        queues.iter_mut().flatten().for_each(Queue::begin_reset);
        let status = self.reset_device()?;
        for q in queues.iter_mut().flatten() {
            q.finish_reset(status).map_err(|_| "reset ledger")?;
        }
        self.dev.disable_master().map_err(|_| "disable master")?;
        log!("net: stopped status={status} bme=0");
        Ok(())
    }
}
