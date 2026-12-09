//! Pure AHCI 1.3.1 wire formats and bounded polling policy. No MMIO or DMA ownership.
use crate::blk;

pub const MAX_PRD_BYTES: usize = 4 * 1024 * 1024;
// ATA reserves the all-ones LBA; this is the exclusive sector-count ceiling.
const LBA_LIMIT: u64 = (1 << 48) - 1;
const ST: u32 = 1;
const FRE: u32 = 1 << 4;
const FR: u32 = 1 << 14;
const CR: u32 = 1 << 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Block(blk::Error),
    Unsupported,
    Invalid,
    Address,
    Offline,
    Busy,
    TaskFile { status: u8, error: u8 },
    Timeout,
}

/// Decoded generic registers; reserved capability bits are deliberately ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hba {
    pub ports: u32,
    pub slots: u8,
    pub address64: bool,
    pub enabled: bool,
    pub resetting: bool,
    pub interrupts: bool,
    pub version: u32,
}

impl Hba {
    pub fn decode(cap: u32, ghc: u32, pi: u32, vs: u32) -> Result<Self, Error> {
        if !matches!(vs, 0x10000 | 0x10100 | 0x10200 | 0x10300 | 0x10301) {
            return Err(Error::Unsupported);
        }
        // PI can be sparse; NP describes the number, not the highest port index.
        if pi == 0 || pi.count_ones() > (cap & 31) + 1 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            ports: pi,
            slots: ((cap >> 8) & 31) as u8 + 1,
            address64: cap & (1 << 31) != 0,
            enabled: ghc & (1 << 31) != 0,
            resetting: ghc & 1 != 0,
            interrupts: ghc & 2 != 0,
            version: vs,
        })
    }

    /// Additional AHCI checks on a BAR already decoded by pci::decode_bars.
    /// Returns ABAR-relative offsets for one complete port bank, never a pointer
    /// or permission to access MMIO. Call Hba::decode on copied registers first.
    /// All PI-advertised banks must fit, even when selecting an earlier port.
    pub fn port_registers(
        &self,
        abar: &crate::pci::Bar,
        port: u8,
    ) -> Result<core::ops::Range<u64>, Error> {
        // AHCI 2.1.11: ABAR is BAR5, non-prefetchable, 32-bit memory. S64A
        // describes DMA structures; it does not turn ABAR into a 64-bit BAR.
        if abar.index != 5 || abar.kind != crate::pci::BarKind::Memory32 || abar.prefetchable {
            return Err(Error::Unsupported);
        }
        if abar.base == 0
            || abar.size == 0
            || abar.base.checked_add(abar.size) != Some(abar.end)
            || !abar.within(0..(1u64 << 32))
        {
            return Err(Error::Address);
        }
        // Bounds also protect against malformed, manually copied public fields.
        if port >= 32 || self.ports & (1u32 << port) == 0 {
            return Err(Error::Invalid);
        }
        // AHCI 3/3.3: generic region 0..100h; port n at 100h+n*80h.
        // PI may be sparse: popcount is NOT a register-span length.
        let banks = 32 - self.ports.leading_zeros();
        let required = 0x100 + u64::from(banks) * 0x80;
        if required > abar.size {
            return Err(Error::Address);
        }
        let start = 0x100 + u64::from(port) * 0x80;
        Ok(start..start + 0x80)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskFile {
    Ready,
    Busy,
    Failed { status: u8, error: u8 },
}

impl TaskFile {
    pub fn decode(tfd: u32) -> Self {
        let status = tfd as u8;
        // Other status bits are not valid while BSY is set.
        if status & 0x80 != 0 {
            Self::Busy
        } else if status & 0x21 != 0 {
            Self::Failed {
                status,
                error: (tfd >> 8) as u8,
            }
        } else if status & 8 != 0 {
            Self::Busy
        } else {
            Self::Ready
        }
    }

    /// Register D2H FIS, port multiplier zero only. Accept a larger receive area.
    pub fn d2h(fis: &[u8]) -> Result<Self, Error> {
        if fis.len() < 20 || fis[0] != 0x34 || fis[1] & 0x0f != 0 {
            return Err(Error::Invalid);
        }
        Ok(Self::decode(u32::from(fis[2]) | (u32::from(fis[3]) << 8)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Port {
    pub cmd: u32,
    pub task: TaskFile,
    pub detection: u8,
    pub speed: u8,
    pub power: u8,
    pub signature: u32,
}

impl Port {
    pub fn decode(cmd: u32, tfd: u32, ssts: u32, sig: u32) -> Result<Self, Error> {
        let detection = (ssts & 15) as u8;
        let speed = ((ssts >> 4) & 15) as u8;
        let power = ((ssts >> 8) & 15) as u8;
        if !matches!(detection, 0 | 1 | 3 | 4) || speed > 3 || !matches!(power, 0 | 1 | 2 | 6 | 8) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            cmd,
            task: TaskFile::decode(tfd),
            detection,
            speed,
            power,
            signature: sig,
        })
    }

    pub fn sata_ready(&self) -> Result<(), Error> {
        if self.detection != 3 || self.power != 1 || self.speed == 0 {
            return Err(Error::Offline);
        }
        if self.signature != 0x0000_0101 || self.cmd & (1 << 24) != 0 {
            return Err(Error::Unsupported);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Read,
    Write,
    Flush,
}

/// One contiguous, driver-owned DMA region. This is an address description, not a lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub address: u64,
    pub bytes: usize,
}

/// Copied addresses for one non-NCQ slot-zero port, NOT an allocation or lease.
/// The other 31 command headers must remain unused/zero. No FIS-based switching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortDma {
    pub command_list: Region,
    pub received_fis: Region,
    pub command_table: Region,
    pub bounce: Region,
}

impl PortDma {
    // The merged DMA reservation uses 4 KiB pages, not blk's 512-byte sectors.
    const PAGE: usize = 4096;

    /// Contiguous pages to request from dma::Pool for this port's transfer budget.
    /// One metadata page and a contiguous bounce run; one PRD suffices under the cap.
    pub fn pages(transfer_bytes: usize) -> Result<usize, Error> {
        if transfer_bytes == 0
            || !transfer_bytes.is_multiple_of(512)
            || transfer_bytes > MAX_PRD_BYTES
        {
            return Err(Error::Invalid);
        }
        let pages = 1 + transfer_bytes.div_ceil(Self::PAGE);
        if pages > crate::dma::Owner::Ahci.cap() {
            return Err(Error::Block(blk::Error::NoMemory));
        }
        Ok(pages)
    }

    /// Compute addresses from a copied reservation base and Pool::alloc page index.
    /// Caller must own pages(transfer_bytes) contiguous AHCI pages at first; this
    /// validates geometry only, never pool ownership, quiescence or DMA safety.
    pub fn new(
        reservation_base: u64,
        first: usize,
        transfer_bytes: usize,
        address64: bool,
    ) -> Result<Self, Error> {
        let pages = Self::pages(transfer_bytes)?;
        if reservation_base == 0 || !reservation_base.is_multiple_of(Self::PAGE as u64) {
            return Err(Error::Address);
        }
        if first
            .checked_add(pages)
            .is_none_or(|end| end > crate::dma::PAGES)
        {
            return Err(Error::Address);
        }
        // Check the entire copied reservation, including an unused tail. The
        // kernel's merged reservation is below 4 GiB even for an S64A controller.
        address_range(reservation_base, crate::dma::PAGES * Self::PAGE, address64)?;
        let base = reservation_base + (first * Self::PAGE) as u64;
        // AHCI 3.3.1/3.3.3/4.2.2/4.2.3: 1024/256/128-byte alignment.
        // 32 headers + FIS + 128-byte table prefix + one 16-byte PRD = 1424 B.
        let layout = Self {
            command_list: Region {
                address: base,
                bytes: 32 * 32,
            },
            received_fis: Region {
                address: base + 1024,
                bytes: 256,
            },
            command_table: Region {
                address: base + 1280,
                bytes: 128 + 16,
            },
            bounce: Region {
                address: base + Self::PAGE as u64,
                bytes: transfer_bytes,
            },
        };
        // Reuse the wire builder's exact PRD/address constraints.
        prd(layout.bounce, address64)?;
        Ok(layout)
    }
}

fn address_range(address: u64, bytes: usize, address64: bool) -> Result<(), Error> {
    let last = address
        .checked_add(bytes.checked_sub(1).ok_or(Error::Address)? as u64)
        .ok_or(Error::Address)?;
    if !address64 && last > u32::MAX as u64 {
        return Err(Error::Address);
    }
    Ok(())
}

/// Serialized little-endian PRD, with interrupt-on-completion unset.
pub fn prd(region: Region, address64: bool) -> Result<[u8; 16], Error> {
    if region.bytes == 0
        || region.bytes > MAX_PRD_BYTES
        || !region.bytes.is_multiple_of(2)
        || !region.address.is_multiple_of(2)
    {
        return Err(Error::Invalid);
    }
    address_range(region.address, region.bytes, address64)?;
    let mut out = [0; 16];
    out[..8].copy_from_slice(&region.address.to_le_bytes());
    out[12..].copy_from_slice(&((region.bytes - 1) as u32).to_le_bytes());
    Ok(out)
}

/// Ordinary bytes, NOT aligned or pinned DMA storage. Copy into driver-owned memory.
#[derive(Debug, PartialEq, Eq)]
pub struct Command {
    pub header: [u8; 32],
    pub table: alloc::vec::Vec<u8>,
    pub bytes: usize,
}

/// IDENTIFY DEVICE for a SATA disk, using the same bounded table/PRD builder.
pub fn identify_command(table: u64, buffer: Region, address64: bool) -> Result<Command, Error> {
    if buffer.bytes != 512 {
        return Err(Error::Invalid);
    }
    let dev = blk::Dev {
        blk_size: 512,
        blocks: 1,
        read_only: true,
    };
    let mut c = command(
        &dev,
        Operation::Read,
        0,
        1,
        512,
        table,
        &[buffer],
        address64,
    )?
    .ok_or(Error::Invalid)?;
    c.table[2] = 0xec;
    c.table[7] = 0;
    c.table[12] = 0;
    Ok(c)
}

/// ATA IDENTIFY words (ATA8 / EDK2 IndustryStandard/Atapi.h). This first
/// compatibility driver requires DMA, LBA48, FLUSH CACHE EXT and 512-byte sectors,
/// both supported (word 83) and enabled (word 86). Word 255 carries a checksum only
/// when its low byte is the A5h signature; then all 512 bytes must sum to zero.
pub fn identify(bytes: &[u8]) -> Result<blk::Dev, Error> {
    let b = bytes.get(..512).ok_or(Error::Invalid)?;
    let word = |i: usize| u16::from_le_bytes([b[i * 2], b[i * 2 + 1]]);
    if b[510] == 0xa5 && b.iter().fold(0u8, |s, x| s.wrapping_add(*x)) != 0 {
        return Err(Error::Invalid);
    }
    if word(0) & 0x8000 != 0
        || word(49) & 0x300 != 0x300
        || word(83) & 0xc000 != 0x4000
        || word(83) & 0x2400 != 0x2400
        || word(86) & 0x2400 != 0x2400
    {
        return Err(Error::Unsupported);
    }
    if word(106) & 0xc000 == 0x4000
        && word(106) & 0x1000 != 0
        && (u32::from(word(117)) | u32::from(word(118)) << 16) != 256
    {
        return Err(Error::Unsupported);
    }
    let blocks = (100..104).fold(0, |n, i| n | u64::from(word(i)) << ((i - 100) * 16));
    if blocks == 0 || blocks > LBA_LIMIT {
        return Err(Error::Invalid);
    }
    Ok(blk::Dev {
        blk_size: 512,
        blocks,
        read_only: false,
    })
}

/// IDENTIFY model number, words 27-46: ATA strings hold the first character of
/// each pair in the high byte of its word.
pub fn identify_model(bytes: &[u8]) -> Option<[u8; 40]> {
    let b = bytes.get(54..94)?;
    let mut m = [0; 40];
    for (i, pair) in b.as_chunks::<2>().0.iter().enumerate() {
        m[i * 2] = pair[1];
        m[i * 2 + 1] = pair[0];
    }
    Some(m)
}

/// Build one command (at most 65536 sectors), or None for a checked zero-count request.
/// Flush requires lba=count=len=0 and no regions. Data regions must cover exactly the
/// requested bytes, even when the caller's buffer is larger. Region count is bounded
/// before iteration/allocation. The kernel must enforce its smaller pinned-DMA budget.
#[allow(clippy::too_many_arguments)]
pub fn command(
    dev: &blk::Dev,
    op: Operation,
    lba: u64,
    count: u64,
    len: usize,
    table_address: u64,
    regions: &[Region],
    address64: bool,
) -> Result<Option<Command>, Error> {
    if dev.blk_size != 512 {
        return Err(Error::Unsupported);
    }
    let bytes = dev
        .check(lba, count, len, op == Operation::Write)
        .map_err(Error::Block)?;
    if op == Operation::Flush {
        if lba != 0 || count != 0 || len != 0 || !regions.is_empty() {
            return Err(Error::Invalid);
        }
    } else {
        if count == 0 {
            return Ok(None);
        }
        if count > 65536 || lba >= LBA_LIMIT || count > LBA_LIMIT - lba {
            return Err(Error::Invalid);
        }
    }
    if regions.len() > u16::MAX as usize || !table_address.is_multiple_of(128) {
        return Err(Error::Invalid);
    }
    let table_len = 128 + regions.len() * 16;
    address_range(table_address, table_len, address64)?;
    let mut total = 0usize;
    for &region in regions {
        prd(region, address64)?;
        total = total.checked_add(region.bytes).ok_or(Error::Invalid)?;
    }
    if total != bytes {
        return Err(Error::Invalid);
    }
    let mut table = alloc::vec::Vec::new();
    table
        .try_reserve_exact(table_len)
        .map_err(|_| Error::Block(blk::Error::NoMemory))?;
    table.resize(table_len, 0);
    table[0] = 0x27;
    table[1] = 0x80;
    table[2] = match op {
        Operation::Read => 0x25,
        Operation::Write => 0x35,
        Operation::Flush => 0xea,
    };
    if op != Operation::Flush {
        let lba = lba.to_le_bytes();
        table[4..7].copy_from_slice(&lba[..3]);
        table[7] = 0x40;
        table[8..11].copy_from_slice(&lba[3..6]);
        // ATA encodes 65536 sectors as zero, never a zero-length DMA command.
        table[12..14].copy_from_slice(&(count as u16).to_le_bytes());
    }
    for (dst, &region) in table[128..].as_chunks_mut::<16>().0.iter_mut().zip(regions) {
        dst.copy_from_slice(&prd(region, address64)?);
    }
    let mut header = [0; 32];
    header[0] = 5 | if op == Operation::Write { 1 << 6 } else { 0 };
    header[2..4].copy_from_slice(&(regions.len() as u16).to_le_bytes());
    header[8..16].copy_from_slice(&table_address.to_le_bytes());
    Ok(Some(Command {
        header,
        table,
        bytes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dev() -> blk::Dev {
        blk::Dev {
            blk_size: 512,
            blocks: LBA_LIMIT,
            read_only: false,
        }
    }
    fn port(cmd: u32, tfd: u32) -> Port {
        Port::decode(cmd, tfd, 0x133, 0x101).unwrap()
    }
    fn build(
        op: Operation,
        lba: u64,
        count: u64,
        regions: &[Region],
    ) -> Result<Option<Command>, Error> {
        command(
            &dev(),
            op,
            lba,
            count,
            count.saturating_mul(512) as usize,
            0x1000,
            regions,
            true,
        )
    }
    #[test]
    fn register_validation() {
        let h = Hba::decode(0x8000_1f00, 0x8000_0002, 1 << 31, 0x10301).unwrap();
        assert_eq!(
            (h.slots, h.address64, h.enabled, h.interrupts, h.resetting),
            (32, true, true, true, false)
        );
        assert_eq!(Hba::decode(0, 0, 3, 0x10000), Err(Error::Invalid));
        assert_eq!(Hba::decode(0, 0, 0, 0x10000), Err(Error::Invalid));
        assert_eq!(Hba::decode(0, 0, 1, u32::MAX), Err(Error::Unsupported));
        assert_eq!(port(0, 0).sata_ready(), Ok(()));
        assert_eq!(Port::decode(0, 0, 0x135, 0x101), Err(Error::Invalid));
        assert_eq!(
            Port::decode(0, 0, 0, 0).unwrap().sata_ready(),
            Err(Error::Offline)
        );
        assert_eq!(
            Port::decode(0, 0, 0x133, 0xeb14_0101).unwrap().sata_ready(),
            Err(Error::Unsupported)
        );
    }
    fn abar(base: u32, probe: u32) -> crate::pci::Bar {
        let mut original = [0; 6];
        let mut masks = [0; 6];
        original[5] = base;
        masks[5] = probe;
        crate::pci::decode_bars(crate::pci::Layout::Endpoint, &original, &masks)
            .unwrap()
            .remove(0)
    }

    #[test]
    fn sparse_ports_and_command_slot_zero_fit_the_actual_bar() {
        let bar = abar(0x4000, 0xffff_e000); // 8 KiB ABAR
        for ncs in [0, 31] {
            for address64 in [0, 1 << 31] {
                let h = Hba::decode(address64 | (ncs << 8), 0, 1 << 31, 0x10301).unwrap();
                assert_eq!(h.port_registers(&bar, 31), Ok(0x1080..0x1100));
                assert_eq!(h.slots, ncs as u8 + 1); // slot 0 works with either limit
                assert_eq!(h.port_registers(&bar, 0), Err(Error::Invalid));
                let wide = crate::pci::Bar {
                    kind: crate::pci::BarKind::Memory64,
                    ..bar
                };
                assert_eq!(h.port_registers(&wide, 31), Err(Error::Unsupported));
            }
        }
        let h = Hba::decode(1, 0, 1 | (1 << 31), 0x10301).unwrap();
        let short = abar(0x4000, 0xffff_f000); // 4 KiB misses the high bank
        assert_eq!(h.port_registers(&short, 0), Err(Error::Address));
        assert_eq!(h.port_registers(&bar, 0), Ok(0x100..0x180));
        assert_eq!(h.port_registers(&bar, 31), Ok(0x1080..0x1100));
    }

    #[test]
    fn port_bank_extent_boundaries_and_unsupported_abar_forms() {
        let small = abar(0x4000, 0xffff_fe00); // minimum power-of-two port-0 extent
        let h = Hba::decode(0, 0, 1, 0x10000).unwrap();
        assert_eq!(h.port_registers(&small, 0), Ok(0x100..0x180));
        let four_k = abar(0x4000, 0xffff_f000);
        let h29 = Hba::decode(0, 0, 1 << 29, 0x10301).unwrap();
        assert_eq!(h29.port_registers(&four_k, 29), Ok(0xf80..0x1000));
        let h30 = Hba::decode(0, 0, 1 << 30, 0x10301).unwrap();
        assert_eq!(h30.port_registers(&four_k, 30), Err(Error::Address));
        assert_eq!(
            h.port_registers(&abar(0xffff_fe00, 0xffff_fe00), 0),
            Ok(0x100..0x180)
        );
        for bad in [
            crate::pci::Bar { index: 4, ..small },
            crate::pci::Bar {
                kind: crate::pci::BarKind::Io,
                ..small
            },
            crate::pci::Bar {
                kind: crate::pci::BarKind::Memory64,
                ..small
            },
            crate::pci::Bar {
                prefetchable: true,
                ..small
            },
        ] {
            assert_eq!(h.port_registers(&bad, 0), Err(Error::Unsupported));
        }
    }

    #[test]
    fn malformed_register_resources_are_refused_without_shift_or_address_overflow() {
        let bar = abar(0x4000, 0xffff_fe00);
        let h = Hba::decode(0, 0, 1, 0x10301).unwrap();
        for bad in [
            crate::pci::Bar {
                base: 0,
                size: 512,
                end: 512,
                ..bar
            },
            crate::pci::Bar {
                size: 0,
                end: bar.base,
                ..bar
            },
            crate::pci::Bar {
                end: bar.end - 1,
                ..bar
            },
            crate::pci::Bar {
                base: u64::MAX - 255,
                size: 512,
                end: 256,
                ..bar
            },
            crate::pci::Bar {
                base: 1u64 << 32,
                end: (1u64 << 32) + 512,
                ..bar
            },
            crate::pci::Bar {
                size: 256,
                end: bar.base + 256,
                ..bar
            },
        ] {
            assert_eq!(h.port_registers(&bad, 0), Err(Error::Address));
        }
        for port in [1, 31, 32, 255] {
            assert_eq!(h.port_registers(&bar, port), Err(Error::Invalid));
        }
        assert_eq!(Hba::decode(0, 0, 3, 0x10301), Err(Error::Invalid));
        assert_eq!(Hba::decode(0, 0, 1, u32::MAX), Err(Error::Unsupported));
    }

    #[test]
    fn port_dma_layout_uses_pool_indices_and_existing_wire_builder() {
        let transfer = 128 * 1024; // proposed profile, not a logical request limit
        let pages = PortDma::pages(transfer).unwrap();
        assert_eq!(pages, 33);
        let mut pool = crate::dma::Pool::new();
        pool.alloc(crate::dma::Owner::Nvme, 3).unwrap();
        let first = pool.alloc(crate::dma::Owner::Ahci, pages).unwrap();
        assert_eq!(first, 3);
        assert_eq!(pool.used(crate::dma::Owner::Ahci), pages);
        // The profile is not a hard limit on the general layout/wire APIs.
        assert_eq!(
            PortDma::pages(transfer + 512),
            if pages < crate::dma::Owner::Ahci.cap() {
                Ok(pages + 1)
            } else {
                Err(Error::Block(blk::Error::NoMemory))
            }
        );
        for address64 in [false, true] {
            let layout = PortDma::new(0x100000, first, transfer, address64).unwrap();
            let base = 0x103000;
            for (region, offset, bytes, alignment) in [
                (layout.command_list, 0, 1024, 1024),
                (layout.received_fis, 1024, 256, 256),
                (layout.command_table, 1280, 144, 128),
                (layout.bounce, 4096, transfer, 4096),
            ] {
                assert_eq!(
                    region,
                    Region {
                        address: base + offset,
                        bytes
                    }
                );
                assert!(region.address.is_multiple_of(alignment));
                assert!(region.address + region.bytes as u64 <= base + (pages * 4096) as u64);
            }
            let regions = [
                layout.command_list,
                layout.received_fis,
                layout.command_table,
                layout.bounce,
            ];
            for pair in regions.windows(2) {
                assert!(pair[0].address + pair[0].bytes as u64 <= pair[1].address);
            }
            for op in [Operation::Read, Operation::Write] {
                let command = command(
                    &dev(),
                    op,
                    0,
                    (transfer / 512) as u64,
                    transfer,
                    layout.command_table.address,
                    &[layout.bounce],
                    address64,
                )
                .unwrap()
                .unwrap();
                assert_eq!(command.table.len(), layout.command_table.bytes);
                assert_eq!(&command.header[2..4], &1u16.to_le_bytes());
                assert_eq!(
                    &command.table[128..],
                    &prd(layout.bounce, address64).unwrap()
                );
            }
        }
    }

    #[test]
    fn port_dma_transfer_and_cap_boundaries() {
        let cap = crate::dma::Owner::Ahci.cap();
        let max_transfer = (cap - 1) * PortDma::PAGE;
        for bytes in [0, 1, 511, 513, MAX_PRD_BYTES + 512, usize::MAX] {
            assert_eq!(PortDma::pages(bytes), Err(Error::Invalid));
        }
        for (bytes, pages) in [(512, 2), (4096, 2), (4608, 3), (max_transfer, cap)] {
            assert_eq!(PortDma::pages(bytes), Ok(pages));
            assert!(PortDma::new(0x100000, 0, bytes, false).is_ok());
        }
        for bytes in [max_transfer + 512, cap * PortDma::PAGE, MAX_PRD_BYTES] {
            assert_eq!(
                PortDma::pages(bytes),
                Err(Error::Block(blk::Error::NoMemory))
            );
        }
        let mut pool = crate::dma::Pool::new();
        let first = pool
            .alloc(
                crate::dma::Owner::Ahci,
                PortDma::pages(max_transfer).unwrap(),
            )
            .unwrap();
        assert!(PortDma::new(0x100000, first, max_transfer, false).is_ok());
        assert_eq!(
            pool.alloc(crate::dma::Owner::Ahci, 1),
            Err(crate::dma::Error::NoMemory)
        );
    }

    #[test]
    fn port_dma_layout_does_not_bypass_quarantine_or_fragmentation() {
        use crate::dma::{Error as DmaError, Owner, PAGES, Pool};
        let cap = Owner::Ahci.cap();
        let transfer = (cap - 1) * PortDma::PAGE;
        let pages = PortDma::pages(transfer).unwrap();
        let mut pool = Pool::new();
        let first = pool.alloc(Owner::Ahci, pages).unwrap();
        assert!(PortDma::new(0x100000, first, transfer, false).is_ok());
        pool.quarantine(Owner::Ahci, first, pages).unwrap();
        assert_eq!(pool.used(Owner::Ahci), cap);
        assert_eq!(pool.alloc(Owner::Ahci, 1), Err(DmaError::NoMemory));
        assert_eq!(pool.free(Owner::Ahci, first, pages), Err(DmaError::Invalid));

        let mut pool = Pool::new();
        // Leave one owned barrier at the end of each cap-sized run. Every
        // free run is too short, although free space greatly exceeds the cap.
        for _ in 0..PAGES / cap {
            let first = pool.alloc(Owner::Xhci, cap).unwrap();
            pool.free(Owner::Xhci, first, cap - 1).unwrap();
        }
        assert!(PAGES - pool.used(Owner::Xhci) > pages);
        assert_eq!(pool.used(Owner::Ahci), 0);
        assert_eq!(pool.alloc(Owner::Ahci, pages), Err(DmaError::NoMemory));
        // A smaller valid layout still fits a hole in the same pool.
        let first = pool
            .alloc(Owner::Ahci, PortDma::pages(512).unwrap())
            .unwrap();
        assert!(PortDma::new(0x100000, first, 512, false).is_ok());
    }

    #[test]
    fn port_dma_reservation_and_address_boundaries() {
        let cap = crate::dma::Owner::Ahci.cap();
        let transfer = (cap - 1) * PortDma::PAGE;
        let first = crate::dma::PAGES - cap;
        assert!(PortDma::new(0x100000, first, transfer, false).is_ok());
        for bad in [first + 1, crate::dma::PAGES, usize::MAX] {
            assert_eq!(
                PortDma::new(0x100000, bad, transfer, true),
                Err(Error::Address)
            );
        }
        for base in [0, 1, 0x100001, u64::MAX - 4095] {
            assert_eq!(PortDma::new(base, 0, 512, true), Err(Error::Address));
        }
        // Full 1 MiB reservation ends exactly at the 32-bit limit.
        let top32 = (1u64 << 32) - 256 * 4096;
        assert!(PortDma::new(top32, first, transfer, false).is_ok());
        assert_eq!(
            PortDma::new(top32 + 4096, 0, 512, false),
            Err(Error::Address)
        );
        assert!(PortDma::new(top32 + 4096, 0, 512, true).is_ok());
        assert_eq!(PortDma::new(1u64 << 32, 0, 512, false), Err(Error::Address));
        assert!(PortDma::new(1u64 << 32, 0, 512, true).is_ok());
        let top64 = u64::MAX - (256 * 4096 - 1);
        assert!(PortDma::new(top64, first, transfer, true).is_ok());
        assert_eq!(
            PortDma::new(top64 + 4096, 0, 512, true),
            Err(Error::Address)
        );
    }

    #[test]
    fn identify_wire_geometry_and_feature_bounds() {
        let region = Region {
            address: 0x2000,
            bytes: 512,
        };
        let c = identify_command(0x1000, region, false).unwrap();
        assert_eq!(
            &c.table[..20],
            &[
                0x27, 0x80, 0xec, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
            ]
        );
        assert_eq!(c.bytes, 512);
        assert!(
            identify_command(
                0x1000,
                Region {
                    bytes: 1024,
                    ..region
                },
                false
            )
            .is_err()
        );
        let mut b = [0; 512];
        let set = |b: &mut [u8; 512], word: usize, value: u16| {
            b[word * 2..word * 2 + 2].copy_from_slice(&value.to_le_bytes())
        };
        set(&mut b, 49, 0x300);
        set(&mut b, 83, 0x6400);
        set(&mut b, 86, 0x2400);
        set(&mut b, 100, 4096);
        assert_eq!(identify(&b).unwrap().blocks, 4096);
        for len in [0, 1, 511] {
            assert_eq!(identify(&b[..len]), Err(Error::Invalid));
        }
        // Supported but not enabled: 48-bit (word 86 bit 10), FLUSH CACHE EXT (bit 13).
        for (word, value) in [
            (0, 0x8000),
            (49, 0),
            (83, 0x2400),
            (83, 0x4400),
            (83, 0x6000),
            (86, 0x2000),
            (86, 0x0400),
            (100, 0),
            (103, 1),
        ] {
            let mut bad = b;
            set(&mut bad, word, value);
            assert!(identify(&bad).is_err(), "word {word}");
        }
        set(&mut b, 106, 0x5000);
        set(&mut b, 117, 2048);
        assert_eq!(identify(&b), Err(Error::Unsupported));
        set(&mut b, 117, 256);
        assert!(identify(&b).is_ok());
        // Word 255: A5h signature with a checksum making the 512 bytes sum to zero.
        let sum = b[..510].iter().fold(0u8, |s, x| s.wrapping_add(*x));
        set(
            &mut b,
            255,
            u16::from_le_bytes([0xa5, 0u8.wrapping_sub(sum.wrapping_add(0xa5))]),
        );
        assert!(identify(&b).is_ok());
        b[511] = b[511].wrapping_add(1);
        assert_eq!(identify(&b), Err(Error::Invalid));
        b[510] = 0; // no signature: no checksum to verify
        assert!(identify(&b).is_ok());
        // Model words 27-46, high byte first: "QEMU HARDDISK" padded with spaces.
        let mut text = *b"QEMU HARDDISK                           ";
        for pair in text.as_chunks_mut::<2>().0 {
            pair.swap(0, 1);
        }
        b[54..94].copy_from_slice(&text);
        assert!(identify_model(&b).unwrap().starts_with(b"QEMU HARDDISK "));
        assert_eq!(identify_model(&b[..93]), None);
        // The all-ones address itself cannot be issued, even with oversized geometry.
        assert!(build(Operation::Read, LBA_LIMIT, 1, &[region]).is_err());
    }

    #[test]
    fn golden_wire_command() {
        let c = build(
            Operation::Write,
            0x0605_0403_0201,
            2,
            &[Region {
                address: 0x1234_5678_9000,
                bytes: 1024,
            }],
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            &c.header[..16],
            &[0x45, 0, 1, 0, 0, 0, 0, 0, 0, 0x10, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            &c.table[..20],
            &[
                0x27, 0x80, 0x35, 0, 1, 2, 3, 0x40, 4, 5, 6, 0, 2, 0, 0, 0, 0, 0, 0, 0
            ]
        );
        assert_eq!(
            &c.table[128..],
            &[
                0, 0x90, 0x78, 0x56, 0x34, 0x12, 0, 0, 0, 0, 0, 0, 0xff, 3, 0, 0
            ]
        );
        assert!(c.table[20..128].iter().all(|&v| v == 0));
        let c = build(
            Operation::Read,
            0,
            1,
            &[Region {
                address: 0x2000,
                bytes: 512,
            }],
        )
        .unwrap()
        .unwrap();
        assert_eq!((c.header[0], c.table[2]), (5, 0x25));
        let c = build(Operation::Flush, 0, 0, &[]).unwrap().unwrap();
        assert_eq!((c.table.len(), c.table[2], c.bytes), (128, 0xea, 0));
        assert!(c.table[3..].iter().all(|&v| v == 0));
    }
    #[test]
    fn transfer_bounds() {
        let regions = [Region {
            address: 0x2000,
            bytes: MAX_PRD_BYTES,
        }; 8];
        let c = build(Operation::Read, LBA_LIMIT - 65536, 65536, &regions)
            .unwrap()
            .unwrap();
        assert_eq!(&c.table[12..14], &[0, 0]);
        assert_eq!(c.bytes, 32 * 1024 * 1024);
        assert_eq!(build(Operation::Read, 0, 0, &[]), Ok(None));
        for (lba, count) in [
            (LBA_LIMIT, 1),
            (LBA_LIMIT - 1, 2),
            (u64::MAX, 2),
            (0, 65537),
        ] {
            assert!(build(Operation::Read, lba, count, &regions).is_err());
        }
        assert!(build(Operation::Read, 0, 1, &[]).is_err());
        assert!(build(Operation::Flush, 0, 1, &[]).is_err());
        let r = [Region {
            address: 0x2000,
            bytes: 512,
        }];
        let ro = blk::Dev {
            read_only: true,
            ..dev()
        };
        assert_eq!(
            command(&ro, Operation::Write, 0, 1, 512, 0x1000, &r, true),
            Err(Error::Block(blk::Error::ReadOnly))
        );
        assert!(command(&dev(), Operation::Read, 0, 1, 511, 0x1000, &r, true).is_err());
        assert!(command(&dev(), Operation::Read, 0, 1, 512, 0x1001, &r, true).is_err());
        assert!(command(&dev(), Operation::Read, 0, 1, 512, 0xffff_ff80, &r, false).is_err());
        assert!(
            command(
                &blk::Dev {
                    blk_size: 4096,
                    ..dev()
                },
                Operation::Read,
                0,
                1,
                4096,
                0x1000,
                &r,
                true
            )
            .is_err()
        );
        let too_many = alloc::vec![r[0]; 65536];
        assert!(build(Operation::Read, 0, 1, &too_many).is_err());
    }
    #[test]
    fn prd_bounds() {
        for bytes in [0, 1, 3, MAX_PRD_BYTES + 2, usize::MAX] {
            assert!(prd(Region { address: 0, bytes }, true).is_err());
        }
        let p = prd(
            Region {
                address: 0,
                bytes: MAX_PRD_BYTES,
            },
            true,
        )
        .unwrap();
        assert_eq!(&p[12..], &[0xff, 0xff, 0x3f, 0]);
        assert!(
            prd(
                Region {
                    address: 1,
                    bytes: 2
                },
                true
            )
            .is_err()
        );
        assert!(
            prd(
                Region {
                    address: u64::MAX - 1,
                    bytes: 4
                },
                true
            )
            .is_err()
        );
        assert!(
            prd(
                Region {
                    address: u32::MAX as u64 - 1,
                    bytes: 4
                },
                false
            )
            .is_err()
        );
        assert!(
            prd(
                Region {
                    address: u32::MAX as u64 - 1,
                    bytes: 2
                },
                false
            )
            .is_ok()
        );
    }
    #[test]
    fn task_file_and_truncated_fis() {
        assert_eq!(TaskFile::decode(0x4181), TaskFile::Busy);
        assert_eq!(TaskFile::decode(8), TaskFile::Busy);
        assert_eq!(
            TaskFile::decode(0x4121),
            TaskFile::Failed {
                status: 0x21,
                error: 0x41
            }
        );
        let mut fis = [0; 20];
        fis[0] = 0x34;
        fis[1] = 0x40;
        fis[2] = 0x50;
        for n in 0..20 {
            assert!(TaskFile::d2h(&fis[..n]).is_err());
        }
        assert_eq!(TaskFile::d2h(&fis), Ok(TaskFile::Ready));
        fis[2] = 0x51;
        fis[3] = 0x40;
        assert_eq!(
            TaskFile::d2h(&fis),
            Ok(TaskFile::Failed {
                status: 0x51,
                error: 0x40
            })
        );
        fis[1] = 1;
        assert!(TaskFile::d2h(&fis).is_err());
    }
    #[test]
    fn ordered_start_stop() {
        let mut s = Machine::start(5);
        assert_eq!(
            s.step(port(0, 0), 0, 0),
            Ok(Action::Cmd { set: FRE, clear: 0 })
        );
        assert_eq!(s.step(port(FRE, 0), 0, 0), Ok(Action::Wait));
        assert_eq!(
            s.step(port(FRE | FR, 0), 0, 0),
            Ok(Action::Cmd { set: ST, clear: 0 })
        );
        assert_eq!(s.step(port(FRE | FR | ST | CR, 0), 0, 0), Ok(Action::Done));
        let mut s = Machine::stop(5);
        assert_eq!(
            s.step(port(ST | CR | FRE | FR, 0), 1, 0),
            Ok(Action::Cmd { set: 0, clear: ST })
        );
        assert_eq!(s.step(port(CR | FRE | FR, 0), 1, 0), Ok(Action::Wait));
        assert_eq!(
            s.step(port(FRE | FR, 0), 0, 0),
            Ok(Action::Cmd { set: 0, clear: FRE })
        );
        assert_eq!(s.step(port(FR, 0), 0, 0), Ok(Action::Wait));
        assert_eq!(s.step(port(0, 0), 0, 0), Ok(Action::Done));
        assert_eq!(s.step(port(0, 0), 0, 0), Ok(Action::Done));
    }
    #[test]
    fn issue_error_timeout_and_no_reissue() {
        let running = ST | CR | FRE | FR;
        let mut s = Machine::issue(4);
        assert_eq!(s.step(port(running, 0x80), 0, 0), Ok(Action::Wait));
        assert_eq!(s.step(port(running, 0x50), 0, 0), Ok(Action::Issue(1)));
        assert_eq!(s.step(port(running, 0x50), 1, 0), Ok(Action::Wait));
        assert_eq!(s.step(port(running, 0x50), 0, 0), Ok(Action::Done));
        assert_eq!(s.step(port(running, 0x50), 0, 0), Ok(Action::Done));
        let mut s = Machine::issue(2);
        s.step(port(running, 0), 0, 0).unwrap();
        assert_eq!(
            s.step(port(running, 0x401), 1, 0),
            Err(Error::TaskFile {
                status: 1,
                error: 4
            })
        );
        assert!(s.step(port(running, 0), 0, 0).is_err());
        for mut s in [Machine::start(0), Machine::stop(0), Machine::issue(0)] {
            assert_eq!(s.step(port(0, 0), 0, 0), Err(Error::Timeout));
        }
        let mut s = Machine::stop(2);
        s.step(port(running, 0), 0, 0).unwrap();
        assert_eq!(s.step(port(running, 0), 0, 0), Ok(Action::Wait));
        assert_eq!(s.step(port(0, 0), 0, 0), Err(Error::Timeout));
        assert_eq!(
            Machine::issue(1).step(port(running, 0), 2, 0),
            Err(Error::Busy)
        );
        assert_eq!(
            Machine::issue(1).step(port(running, 0), 0, 1),
            Err(Error::Busy)
        );
    }

    #[test]
    fn start_requires_ready_task_file() {
        for tfd in [0x80, 0x88, 0x08, 0x81] {
            let mut s = Machine::start(5);
            assert_eq!(
                s.step(port(0, 0), 0, 0),
                Ok(Action::Cmd { set: FRE, clear: 0 })
            );
            assert_eq!(s.step(port(FRE | FR, tfd), 0, 0), Ok(Action::Wait));
            assert_eq!(
                s.step(port(FRE | FR, 0x50), 0, 0),
                Ok(Action::Cmd { set: ST, clear: 0 })
            );
            assert_eq!(
                s.step(port(FRE | FR | ST | CR, 0x50), 0, 0),
                Ok(Action::Done)
            );
        }
        for tfd in [0x01, 0x20, 0x4121, 0x4109] {
            let mut s = Machine::start(5);
            s.step(port(0, 0), 0, 0).unwrap();
            let error = Error::TaskFile {
                status: tfd as u8,
                error: (tfd >> 8) as u8,
            };
            assert_eq!(s.step(port(FRE | FR, tfd), 0, 0), Err(error));
            assert_eq!(s.step(port(FRE | FR, 0x50), 0, 0), Err(error));
        }
        let mut s = Machine::start(2);
        s.step(port(0, 0), 0, 0).unwrap();
        assert_eq!(s.step(port(FRE | FR, 0x08), 0, 0), Ok(Action::Wait));
        assert_eq!(s.step(port(FRE | FR, 0x50), 0, 0), Err(Error::Timeout));
    }

    #[test]
    fn every_wait_is_bounded() {
        let running = ST | CR | FRE | FR;
        for (phase, cmd, tfd, ci) in [
            (Phase::StopCr, CR, 0, 0),
            (Phase::StopFr, FR, 0, 0),
            (Phase::StartFr, FRE, 0, 0),
            (Phase::StartCr, FRE | FR | ST, 0, 0),
            (Phase::Issue, running, 0x80, 0),
            (Phase::Complete, running, 0, 1),
        ] {
            let mut s = Machine {
                phase,
                remaining: 1,
            };
            assert_eq!(s.step(port(cmd, tfd), ci, 0), Ok(Action::Wait));
            assert_eq!(s.step(port(running, 0), 0, 0), Err(Error::Timeout));
            assert_eq!(s.step(port(running, 0), 0, 0), Err(Error::Timeout));
        }
    }

    #[test]
    fn arbitrary_registers_and_lengths_do_not_panic() {
        let mut x = 0x1234_5678u32;
        for _ in 0..4096 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let _ = Hba::decode(x, x.rotate_left(7), x.rotate_left(11), x);
            let _ = Port::decode(x, x.rotate_left(3), x.rotate_left(17), x);
            let _ = prd(
                Region {
                    address: u64::from(x) << 32,
                    bytes: x as usize,
                },
                x & 1 != 0,
            );
            let _ = build(Operation::Read, u64::from(x) << 32, u64::from(x), &[]);
            let fis = [x as u8; 32];
            let _ = TaskFile::d2h(&fis[..(x as usize % 33)]);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Modify only these writable PxCMD bits; never replay a whole register snapshot.
    Cmd {
        set: u32,
        clear: u32,
    },
    /// Write this mask to PxCI after publishing descriptors and clearing stale status.
    Issue(u32),
    Wait,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    StopSt,
    StopCr,
    StopFr,
    StartFre,
    StartFr,
    StartCr,
    Issue,
    Complete,
    Done,
    Failed(Error),
}

/// Each step consumes one poll from a total budget (including actions). The caller
/// applies actions before providing a fresh snapshot. No retries or clocks here.
/// Timeout/error is sticky and NEVER means DMA memory can be released.
pub struct Machine {
    phase: Phase,
    remaining: u32,
}

impl Machine {
    pub fn stop(polls: u32) -> Self {
        Self {
            phase: Phase::StopSt,
            remaining: polls,
        }
    }
    /// Start requires a stopped engine with command/FIS buffers already installed.
    pub fn start(polls: u32) -> Self {
        Self {
            phase: Phase::StartFre,
            remaining: polls,
        }
    }
    /// One non-NCQ command in slot zero; caller owns the port exclusively.
    pub fn issue(polls: u32) -> Self {
        Self {
            phase: Phase::Issue,
            remaining: polls,
        }
    }

    pub fn step(&mut self, port: Port, ci: u32, sact: u32) -> Result<Action, Error> {
        if let Phase::Failed(e) = self.phase {
            return Err(e);
        }
        if self.phase == Phase::Done {
            return Ok(Action::Done);
        }
        let result = if self.remaining == 0 {
            Err(Error::Timeout)
        } else {
            self.remaining -= 1;
            self.advance(port, ci, sact)
        };
        if let Err(e) = result {
            self.phase = Phase::Failed(e);
        }
        result
    }

    fn advance(&mut self, p: Port, ci: u32, sact: u32) -> Result<Action, Error> {
        match self.phase {
            Phase::StopSt => {
                self.phase = Phase::StopCr;
                Ok(Action::Cmd { set: 0, clear: ST })
            }
            Phase::StopCr => {
                if p.cmd & (ST | CR) != 0 {
                    return Ok(Action::Wait);
                }
                self.phase = Phase::StopFr;
                Ok(Action::Cmd { set: 0, clear: FRE })
            }
            Phase::StopFr => {
                if p.cmd & (ST | CR | FRE | FR) != 0 {
                    return Ok(Action::Wait);
                }
                self.phase = Phase::Done;
                Ok(Action::Done)
            }
            Phase::StartFre => {
                p.sata_ready()?;
                if p.cmd & (ST | CR | FRE | FR) != 0 || ci != 0 || sact != 0 {
                    return Err(Error::Busy);
                }
                self.phase = Phase::StartFr;
                Ok(Action::Cmd { set: FRE, clear: 0 })
            }
            Phase::StartFr => {
                p.sata_ready()?;
                if p.cmd & (FRE | FR) != FRE | FR {
                    return Ok(Action::Wait);
                }
                // AHCI 10.3.1: do not start the command engine with BSY/DRQ set.
                match p.task {
                    TaskFile::Busy => return Ok(Action::Wait),
                    TaskFile::Failed { status, error } => {
                        return Err(Error::TaskFile { status, error });
                    }
                    TaskFile::Ready => {}
                }
                self.phase = Phase::StartCr;
                Ok(Action::Cmd { set: ST, clear: 0 })
            }
            Phase::StartCr => {
                p.sata_ready()?;
                if p.cmd & (ST | CR | FRE | FR) != ST | CR | FRE | FR {
                    return Ok(Action::Wait);
                }
                self.phase = Phase::Done;
                Ok(Action::Done)
            }
            Phase::Issue | Phase::Complete => {
                p.sata_ready()?;
                if p.cmd & (ST | CR | FRE | FR) != ST | CR | FRE | FR {
                    return Err(Error::Offline);
                }
                match p.task {
                    TaskFile::Failed { status, error } => {
                        return Err(Error::TaskFile { status, error });
                    }
                    TaskFile::Busy => return Ok(Action::Wait),
                    TaskFile::Ready => {}
                }
                if sact != 0 || ci & !1 != 0 {
                    return Err(Error::Busy);
                }
                if ci != 0 {
                    return Ok(Action::Wait);
                }
                if self.phase == Phase::Issue {
                    self.phase = Phase::Complete;
                    Ok(Action::Issue(1))
                } else {
                    self.phase = Phase::Done;
                    Ok(Action::Done)
                }
            }
            Phase::Done => Ok(Action::Done),
            Phase::Failed(e) => Err(e),
        }
    }
}
