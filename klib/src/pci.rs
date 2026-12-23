//! Pure conventional PCI configuration decoding. Supplied BAR probes must have
//! been collected under exclusive ownership with decoding disabled and restored;
//! this module performs no accesses and cannot establish those preconditions.
use alloc::vec::Vec;
use core::ops::Range;

#[cfg(test)]
#[path = "pci/command_tests.rs"]
mod command_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidBdf,
    InvalidRegister,
    Truncated,
    Unsupported,
    /// PCIe Configuration Request Retry Status; caller needs a bounded retry policy.
    Retry,
    InvalidBar,
    Unassigned,
    AddressOverflow,
    NoMemory,
    Access,
    RestoreFailed,
    TooManyFunctions,
    Offline,
    CommandMismatch {
        expected: u16,
        observed: u16,
    },
}

/// Segment zero, conventional 8-bit bus / 5-bit device / 3-bit function address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bdf {
    bus: u8,
    device: u8,
    function: u8,
}

impl Bdf {
    pub fn new(bus: u16, device: u16, function: u16) -> Result<Self, Error> {
        if bus > 255 || device > 31 || function > 7 {
            return Err(Error::InvalidBdf);
        }
        Ok(Self {
            bus: bus as u8,
            device: device as u8,
            function: function as u8,
        })
    }

    pub fn bus(self) -> u8 {
        self.bus
    }

    /// The ID the function's requests carry, which an IOMMU knows it by.
    pub fn requester(self) -> u16 {
        u16::from_be_bytes([self.bus, self.devfn()])
    }

    /// Device and function as one byte.
    pub fn devfn(self) -> u8 {
        self.device << 3 | self.function
    }

    /// CF8 selector for an aligned DWORD below 0x100. Does not access CF8/CFC.
    pub fn config_address(self, offset: u16) -> Result<u32, Error> {
        if offset > 0xfc || !offset.is_multiple_of(4) {
            return Err(Error::InvalidRegister);
        }
        Ok(0x8000_0000
            | (u32::from(self.bus) << 16)
            | (u32::from(self.device) << 11)
            | (u32::from(self.function) << 8)
            | u32::from(offset))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Endpoint,
    Bridge,
    Other(u8),
}

impl Layout {
    pub fn bar_count(self) -> usize {
        match self {
            Self::Endpoint => 6,
            Self::Bridge => 2,
            Self::Other(_) => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Controller {
    Ahci,
    Nvme,
    Xhci,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub vendor: u16,
    pub device: u16,
    pub command: u16,
    pub revision: u8,
    /// Base class, subclass, programming interface (not wire byte order).
    pub class: [u8; 3],
    pub layout: Layout,
    pub multifunction: bool,
}

impl Header {
    /// First 64 bytes of an unshifted little-endian configuration snapshot. None
    /// means vendor FFFF (absent); no assumptions are made about the other bytes.
    pub fn decode(bytes: &[u8]) -> Result<Option<Self>, Error> {
        if bytes.len() < 64 {
            return Err(Error::Truncated);
        }
        let vendor = u16::from_le_bytes([bytes[0], bytes[1]]);
        if vendor == 0xffff {
            return Ok(None);
        }
        if vendor == 1 {
            return Err(Error::Retry);
        }
        let layout = match bytes[14] & 0x7f {
            0 => Layout::Endpoint,
            1 => Layout::Bridge,
            other => Layout::Other(other),
        };
        Ok(Some(Self {
            vendor,
            device: u16::from_le_bytes([bytes[2], bytes[3]]),
            command: u16::from_le_bytes([bytes[4], bytes[5]]),
            revision: bytes[8],
            class: [bytes[11], bytes[10], bytes[9]],
            layout,
            multifunction: bytes[14] & 0x80 != 0,
        }))
    }

    /// Only type-0 functions are candidates for these controller drivers.
    pub fn controller(&self) -> Option<Controller> {
        if self.layout != Layout::Endpoint {
            return None;
        }
        match self.class {
            [1, 6, 1] => Some(Controller::Ahci),
            [1, 8, 2] => Some(Controller::Nvme),
            [0x0c, 3, 0x30] => Some(Controller::Xhci),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarKind {
    Io,
    Memory32,
    Memory64,
}

/// Validated address description, not a mapping or a DMA allocation. The exclusive
/// end must fit u64; a region ending at 2^64 is deliberately unsupported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    /// Lower DWORD index; the upper half of Memory64 is never a separate Bar.
    pub index: u8,
    pub kind: BarKind,
    pub prefetchable: bool,
    pub base: u64,
    pub size: u64,
    pub end: u64,
}

impl Bar {
    /// Whole extent within a caller-supplied bus-address aperture. This says
    /// nothing about CPU translation, cache attributes or resource ownership.
    pub fn within(&self, aperture: Range<u64>) -> bool {
        aperture.start <= self.base && self.end <= aperture.end
    }
}

/// Decode all ordinary BAR DWORDs from 0x10 onward. Each slice must have exactly
/// layout.bar_count() entries (6 for type 0, 2 for type 1). `probe` is the readback
/// after writing all ones to each complete BAR, including BOTH halves of Memory64.
/// Unimplemented (original=probe=0) slots are omitted. Base zero is rejected as
/// unassigned by project policy; no resources are assigned or reprogrammed here.
pub fn decode_bars(layout: Layout, original: &[u32], probe: &[u32]) -> Result<Vec<Bar>, Error> {
    let count = layout.bar_count();
    if count == 0 {
        return Err(Error::Unsupported);
    }
    if original.len() < count || probe.len() < count {
        return Err(Error::Truncated);
    }
    if original.len() != count || probe.len() != count {
        return Err(Error::InvalidBar);
    }
    let mut bars = Vec::new();
    bars.try_reserve_exact(count).map_err(|_| Error::NoMemory)?;
    let mut i = 0;
    while i < count {
        let (raw, mask) = (original[i], probe[i]);
        if raw == 0 && mask == 0 {
            i += 1;
            continue;
        }
        let (kind, base, mask, width, prefetchable) = if raw & 1 != 0 {
            // I/O bit 1 is reserved; bits 31:16 may be hardwired zero.
            if raw & 2 != 0 || mask & 3 != 1 {
                return Err(Error::InvalidBar);
            }
            let width = if mask >> 16 == 0 {
                0xffff
            } else {
                u32::MAX as u64
            };
            (
                BarKind::Io,
                u64::from(raw & !3),
                u64::from(mask & !3),
                width,
                false,
            )
        } else {
            if raw & 15 != mask & 15 {
                return Err(Error::InvalidBar);
            }
            let prefetchable = raw & 8 != 0;
            match (raw >> 1) & 3 {
                0 => (
                    BarKind::Memory32,
                    u64::from(raw & !15),
                    u64::from(mask & !15),
                    u32::MAX as u64,
                    prefetchable,
                ),
                2 => {
                    if i + 1 >= count {
                        return Err(Error::Truncated);
                    }
                    (
                        BarKind::Memory64,
                        (u64::from(original[i + 1]) << 32) | u64::from(raw & !15),
                        (u64::from(probe[i + 1]) << 32) | u64::from(mask & !15),
                        u64::MAX,
                        prefetchable,
                    )
                }
                // Encoding 01 (legacy below-1-MiB) and 11 are unsupported.
                _ => return Err(Error::Unsupported),
            }
        };
        // Inversion in the BAR's address width must yield a contiguous low mask.
        let size = ((!mask) & width)
            .checked_add(1)
            .ok_or(Error::AddressOverflow)?;
        if !size.is_power_of_two() || mask == 0 || base & !mask != 0 {
            return Err(Error::InvalidBar);
        }
        if (kind == BarKind::Io && size > 256) || (kind == BarKind::Memory32 && size > (1 << 31)) {
            return Err(Error::Unsupported);
        }
        if base == 0 {
            return Err(Error::Unassigned);
        }
        let end = base.checked_add(size).ok_or(Error::AddressOverflow)?;
        bars.push(Bar {
            index: i as u8,
            kind,
            prefetchable,
            base,
            size,
            end,
        });
        i += if kind == BarKind::Memory64 { 2 } else { 1 };
    }
    Ok(bars)
}

#[derive(Debug, Clone, Copy)]
pub struct Function {
    pub bdf: Bdf,
    pub header: Header,
}

impl Function {
    /// The two words `pci_list` (call 63, AD23) reports: bus << 8 | device << 3 | function,
    /// and vendor | device << 16 | revision << 32 | class << 40.
    pub fn words(&self) -> [u64; 2] {
        let (b, h) = (self.bdf, &self.header);
        let class =
            u64::from(h.class[0]) << 16 | u64::from(h.class[1]) << 8 | u64::from(h.class[2]);
        [
            u64::from(b.bus) << 8 | u64::from(b.device) << 3 | u64::from(b.function),
            u64::from(h.vendor)
                | u64::from(h.device) << 16
                | u64::from(h.revision) << 32
                | class << 40,
        ]
    }
}

/// Read-only conventional scan, with no CRS retries or live BAR probes. Keep at
/// most 256 functions; reject excess metadata rather than silently dropping it.
pub fn scan(mut read: impl FnMut(Bdf) -> Result<[u8; 64], Error>) -> Result<Vec<Function>, Error> {
    let mut found = Vec::new();
    for bus in 0..256 {
        for device in 0..32 {
            let mut functions = 1;
            for function in 0..8 {
                if function >= functions {
                    break;
                }
                let bdf = Bdf::new(bus, device, function)?;
                let Some(header) = Header::decode(&read(bdf)?)? else {
                    continue;
                };
                if function == 0 && header.multifunction {
                    functions = 8;
                }
                if found.len() == 256 {
                    return Err(Error::TooManyFunctions);
                }
                found.try_reserve(1).map_err(|_| Error::NoMemory)?;
                found.push(Function { bdf, header });
            }
        }
    }
    Ok(found)
}

/// Access requests for one exclusively owned probe transaction. The adapter
/// must report inaccessible functions as Access, including after writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigOp {
    Read(u16),
    Write(u16, u32),
    Command(u16),
}

impl ConfigOp {
    /// DWORD requests must be aligned and within conventional configuration
    /// space. Common-header writes are allowed only through Command(u16).
    pub fn validate(self) -> Result<(), Error> {
        match self {
            Self::Read(offset) | Self::Write(offset, _) => {
                if offset > 0xfc
                    || !offset.is_multiple_of(4)
                    || matches!(self, Self::Write(..)) && offset < 0x10
                {
                    return Err(Error::InvalidRegister);
                }
            }
            Self::Command(_) => {}
        }
        Ok(())
    }
}

/// One request to an already claimed function, with exact identity checks on
/// both sides. `access` is the raw adapter, not another checked_access wrapper.
pub fn checked_access(
    identity: u32,
    op: ConfigOp,
    mut access: impl FnMut(ConfigOp) -> Result<u32, Error>,
) -> Result<u32, Error> {
    op.validate()?;
    if matches!(identity as u16, 0 | 1 | 0xffff) || access(ConfigOp::Read(0))? != identity {
        return Err(Error::Access);
    }
    let value = access(op)?;
    if access(ConfigOp::Read(0))? != identity || (op == ConfigOp::Read(4) && value == u32::MAX) {
        return Err(Error::Access);
    }
    Ok(value)
}

/// Staged memory-controller policy: enable decode before mastering, and retain
/// MSE when disabling mastering. MSI/MSI-X masking stays controller-owned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMode {
    EnableDecode,
    EnableMaster,
    DisableMaster,
    Disabled,
}

/// The primary failure and the result of ONE containment attempt. None means
/// offline activation was rejected without accessing configuration space.
/// Even Some(Ok(command)) only verifies register bits, NEVER drained/stopped DMA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandFailure {
    pub cause: Error,
    pub containment: Option<Result<u16, Error>>,
}

fn command_once(
    mode: CommandMode,
    access: &mut impl FnMut(ConfigOp) -> Result<u32, Error>,
) -> Result<u16, Error> {
    let previous = access(ConfigOp::Read(4))? as u16;
    let desired = match mode {
        CommandMode::EnableDecode => (previous & !0x407) | 0x402,
        CommandMode::EnableMaster => {
            // Stage 1 must already have established decode/interrupt policy.
            // Do not turn MSE on implicitly while enabling bus mastering.
            if previous & 0x403 != 0x402 {
                return Err(Error::CommandMismatch {
                    expected: (previous & !0x403) | 0x402,
                    observed: previous,
                });
            }
            previous | 4
        }
        CommandMode::DisableMaster => previous & !4,
        CommandMode::Disabled => (previous & !0x407) | 0x400,
    };
    access(ConfigOp::Command(desired))?;
    let observed = access(ConfigOp::Read(4))? as u16;
    // Full disable requires all decode/master bits off, but older functions
    // may not implement INTx-disable. Return the actual word to report that bit.
    let required = if mode == CommandMode::Disabled {
        !0x400
    } else {
        u16::MAX
    };
    if observed & required != desired & required {
        return Err(Error::CommandMismatch {
            expected: desired,
            observed,
        });
    }
    Ok(observed)
}

/// Production Command transaction, run only under the kernel's configuration
/// lock/claim authority. Caller establishes all activation safety preconditions.
/// At most 18 raw requests: 9 normal + 9 containment, no retries/allocations.
/// Any access/readback failure makes offline sticky; never roll back by restoring
/// enabled bits. Offline disable may attempt containment but cannot clear offline.
pub fn set_command(
    mode: CommandMode,
    offline: &mut bool,
    identity: u32,
    mut access: impl FnMut(ConfigOp) -> Result<u32, Error>,
) -> Result<u16, CommandFailure> {
    if *offline && matches!(mode, CommandMode::EnableDecode | CommandMode::EnableMaster) {
        return Err(CommandFailure {
            cause: Error::Offline,
            containment: None,
        });
    }
    let mut checked = |op| checked_access(identity, op, &mut access);
    match command_once(mode, &mut checked) {
        Ok(command) => Ok(command),
        Err(cause) => {
            *offline = true;
            let containment = command_once(CommandMode::Disabled, &mut checked);
            Err(CommandFailure {
                cause,
                containment: Some(containment),
            })
        }
    }
}

/// Bounded production probe sequence, also run against a scripted host adapter.
/// The caller must establish exclusive ownership/quiescence BEFORE invoking it.
/// Decode and bus mastering are disabled while sizing. Only Command gets a
/// 16-bit write; Status is never replayed. No allocation occurs before restore.
pub fn probe_bars(
    layout: Layout,
    mut access: impl FnMut(ConfigOp) -> Result<u32, Error>,
) -> Result<Vec<Bar>, Error> {
    let count = layout.bar_count();
    if count == 0 {
        return Err(Error::Unsupported);
    }
    let command = access(ConfigOp::Read(4))? as u16;
    let disabled = command & !7;
    let mut original = [0; 6];
    let mut masks = [0; 6];
    for (i, value) in original[..count].iter_mut().enumerate() {
        *value = access(ConfigOp::Read(0x10 + i as u16 * 4))?;
    }
    // Validate pair boundaries before any writes.
    let mut i = 0;
    while i < count {
        let raw = original[i];
        if raw & 1 == 0 {
            match raw & 6 {
                0 => {}
                4 if i + 1 < count => {
                    i += 1;
                }
                4 => return Err(Error::Truncated),
                _ => return Err(Error::Unsupported),
            }
        } else if raw & 2 != 0 {
            return Err(Error::InvalidBar);
        }
        i += 1;
    }
    let result = (|| {
        access(ConfigOp::Command(disabled))?;
        if access(ConfigOp::Read(4))? as u16 != disabled {
            return Err(Error::Access);
        }
        let mut i = 0;
        while i < count {
            let pair = original[i] & 7 == 4;
            let next = i + if pair { 2 } else { 1 };
            for slot in i..next {
                access(ConfigOp::Write(0x10 + slot as u16 * 4, u32::MAX))?;
            }
            for (slot, mask) in masks.iter_mut().enumerate().take(next).skip(i) {
                *mask = access(ConfigOp::Read(0x10 + slot as u16 * 4))?;
            }
            for (slot, &value) in original.iter().enumerate().take(next).skip(i) {
                access(ConfigOp::Write(0x10 + slot as u16 * 4, value))?;
            }
            for (slot, &value) in original.iter().enumerate().take(next).skip(i) {
                if access(ConfigOp::Read(0x10 + slot as u16 * 4))? != value {
                    return Err(Error::Access);
                }
            }
            i = next;
        }
        Ok(())
    })();
    if result.is_err() {
        // A failed write may still have taken effect. First prove decode off;
        // otherwise never risk changing addresses on a decoding function.
        let off = access(ConfigOp::Command(disabled)).is_ok()
            && access(ConfigOp::Read(4)).is_ok_and(|v| v as u16 == disabled);
        let mut restored = off;
        if off {
            for (i, &value) in original[..count].iter().enumerate() {
                if access(ConfigOp::Write(0x10 + i as u16 * 4, value)).is_err() {
                    restored = false;
                }
            }
            for (i, &value) in original[..count].iter().enumerate() {
                if !access(ConfigOp::Read(0x10 + i as u16 * 4)).is_ok_and(|v| v == value) {
                    restored = false;
                }
            }
        }
        if !restored {
            return Err(Error::RestoreFailed);
        }
    }
    if access(ConfigOp::Command(command)).is_err()
        || !access(ConfigOp::Read(4)).is_ok_and(|v| v as u16 == command)
    {
        // Never retry enabling decoding/mastering after a failed restoration.
        let _ = access(ConfigOp::Command(disabled));
        return Err(Error::RestoreFailed);
    }
    result?;
    decode_bars(layout, &original[..count], &masks[..count])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct ConfigFixture {
        original: [u32; 6],
        values: [u32; 6],
        masks: [u32; 6],
        command: u32,
        log: Vec<ConfigOp>,
        fail_at: Option<usize>,
        stuck_restore: bool,
        stuck_disable: bool,
    }

    impl ConfigFixture {
        fn new() -> Self {
            let original = [0x8000_0004, 1, 0xc001, 0, 0xfebf_0000, 0];
            Self {
                original,
                values: original,
                masks: [0xffff_c004, 0xffff_ffff, 0xff01, 0, 0xffff_f000, 0],
                command: 0xabcd_0007,
                log: Vec::new(),
                fail_at: None,
                stuck_restore: false,
                stuck_disable: false,
            }
        }

        fn access(&mut self, op: ConfigOp) -> Result<u32, Error> {
            self.log.push(op);
            let value = match op {
                ConfigOp::Read(4) => self.command,
                ConfigOp::Read(offset) => {
                    let slot = (offset as usize - 0x10) / 4;
                    if self.values[slot] == u32::MAX {
                        self.masks[slot]
                    } else {
                        self.values[slot]
                    }
                }
                ConfigOp::Command(value) => {
                    if !(self.stuck_disable && value & 7 == 0) {
                        self.command = self.command & 0xffff_0000 | u32::from(value);
                    }
                    0
                }
                ConfigOp::Write(offset, value) => {
                    assert_eq!(
                        self.command & 7,
                        0,
                        "BAR write with decode/mastering enabled"
                    );
                    let slot = (offset as usize - 0x10) / 4;
                    if !(self.stuck_restore && slot == 0 && value == self.original[0]) {
                        self.values[slot] = value;
                    }
                    0
                }
            };
            // The failing operation can have taken effect before access fails.
            if self.fail_at == Some(self.log.len() - 1) {
                Err(Error::Access)
            } else {
                Ok(value)
            }
        }
    }

    #[test]
    fn multifunction_scan_includes_unsupported_function_zero() {
        let b0 = Bdf::new(0, 5, 0).unwrap();
        let b7 = Bdf::new(0, 5, 7).unwrap();
        let mut visits = Vec::new();
        let functions = scan(|bdf| {
            visits.push(bdf);
            Ok(if bdf == b0 {
                header([0; 3], 0x82)
            } else if bdf == b7 {
                header([1, 6, 1], 0)
            } else {
                [0xff; 64]
            })
        })
        .unwrap();
        assert_eq!(visits.len(), 256 * 32 + 7);
        assert_eq!(functions.len(), 2);
        assert_eq!(functions[0].header.layout, Layout::Other(2));
        assert_eq!(functions[1].bdf, b7);
        assert_eq!(functions[1].header.controller(), Some(Controller::Ahci));
        assert!(!visits.contains(&Bdf::new(0, 6, 1).unwrap()));
        assert!(matches!(
            scan(|_| Ok(header([0; 3], 0))),
            Err(Error::TooManyFunctions)
        ));
        assert!(matches!(scan(|_| Err(Error::Access)), Err(Error::Access)));
        let mut retry = header([0; 3], 0);
        retry[..2].copy_from_slice(&1u16.to_le_bytes());
        assert!(matches!(scan(|_| Ok(retry)), Err(Error::Retry)));
    }

    #[test]
    fn probe_sequence_pairs_restores_and_preserves_status() {
        let mut f = ConfigFixture::new();
        let bars = probe_bars(Layout::Endpoint, |op| f.access(op)).unwrap();
        assert_eq!(bars.len(), 3);
        assert_eq!(
            (bars[0].index, bars[0].base, bars[0].size),
            (0, 0x1_8000_0000, 0x4000)
        );
        assert_eq!(f.command, 0xabcd_0007);
        assert_eq!(f.values, f.original);
        assert!(f.log.windows(4).any(|ops| ops
            == [
                ConfigOp::Write(0x10, u32::MAX),
                ConfigOp::Write(0x14, u32::MAX),
                ConfigOp::Read(0x10),
                ConfigOp::Read(0x14),
            ]));
        assert!(!f.log.iter().any(|op| matches!(op, ConfigOp::Write(4, _))));
        assert_eq!(f.log.last(), Some(&ConfigOp::Read(4)));
    }

    #[test]
    fn every_failed_probe_access_restores_or_fails_closed() {
        let mut success = ConfigFixture::new();
        probe_bars(Layout::Endpoint, |op| success.access(op)).unwrap();
        for i in 0..success.log.len() {
            let mut f = ConfigFixture::new();
            f.fail_at = Some(i);
            let result = probe_bars(Layout::Endpoint, |op| f.access(op));
            assert!(result.is_err(), "injected request {i}");
            assert_eq!(f.values, f.original, "request {i} left a probe address");
            assert_eq!(f.command >> 16, 0xabcd, "request {i} changed W1C Status");
            if result == Err(Error::RestoreFailed) {
                assert_eq!(f.command & 7, 0);
            } else {
                assert_eq!(f.command & 7, 7);
            }
        }
        let mut f = ConfigFixture::new();
        f.stuck_restore = true;
        assert_eq!(
            probe_bars(Layout::Endpoint, |op| f.access(op)),
            Err(Error::RestoreFailed)
        );
        assert_eq!(f.command & 7, 0);
        assert!(!f.log.contains(&ConfigOp::Command(7)));
        let mut f = ConfigFixture::new();
        f.stuck_disable = true;
        assert_eq!(
            probe_bars(Layout::Endpoint, |op| f.access(op)),
            Err(Error::RestoreFailed)
        );
        assert!(!f.log.iter().any(|op| matches!(op, ConfigOp::Write(_, _))));
        let mut f = ConfigFixture::new();
        f.original[5] = 4;
        f.values[5] = 4;
        assert_eq!(
            probe_bars(Layout::Endpoint, |op| f.access(op)),
            Err(Error::Truncated)
        );
        assert!(
            !f.log
                .iter()
                .any(|op| matches!(op, ConfigOp::Command(_) | ConfigOp::Write(_, _)))
        );
    }

    fn header(class: [u8; 3], layout: u8) -> [u8; 64] {
        let mut b = [0; 64];
        b[..12].copy_from_slice(&[
            0x86, 0x80, 0x22, 0x29, 7, 0, 0x10, 0, 2, class[2], class[1], class[0],
        ]);
        b[14] = layout;
        b
    }

    #[test]
    fn bdf_and_config_address() {
        assert_eq!(
            Bdf::new(0, 31, 2).unwrap().config_address(0x24),
            Ok(0x8000_fa24)
        );
        assert_eq!(
            Bdf::new(255, 31, 7).unwrap().config_address(0xfc),
            Ok(0x80ff_fffc)
        );
        for (bus, device, function) in [(256, 0, 0), (0, 32, 0), (0, 0, 8), (u16::MAX, 0, 0)] {
            assert_eq!(Bdf::new(bus, device, function), Err(Error::InvalidBdf));
        }
        for offset in [1, 2, 3, 0xff, 0x100, u16::MAX] {
            assert_eq!(
                Bdf::new(0, 0, 0).unwrap().config_address(offset),
                Err(Error::InvalidRegister)
            );
        }
    }

    #[test]
    fn header_layout_and_controller_classification() {
        for (class, controller) in [
            ([1, 6, 1], Controller::Ahci),
            ([1, 8, 2], Controller::Nvme),
            ([0x0c, 3, 0x30], Controller::Xhci),
        ] {
            let b = header(class, 0x80);
            let h = Header::decode(&b).unwrap().unwrap();
            assert_eq!(
                (h.vendor, h.device, h.command, h.revision),
                (0x8086, 0x2922, 7, 2)
            );
            assert!(h.multifunction);
            assert_eq!(h.controller(), Some(controller));
            for n in 0..64 {
                assert_eq!(Header::decode(&b[..n]), Err(Error::Truncated));
            }
            let bridge = Header::decode(&header(class, 1)).unwrap().unwrap();
            assert_eq!(bridge.controller(), None);
            assert_eq!(bridge.layout.bar_count(), 2);
        }
        assert_eq!(Header::decode(&[0xff; 64]), Ok(None));
        let mut b = header([1, 6, 0], 0);
        assert_eq!(Header::decode(&b).unwrap().unwrap().controller(), None);
        b[..2].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(Header::decode(&b), Err(Error::Retry));
        for layout in [2, 3, 0x7f, 0x82, 0xff] {
            let h = Header::decode(&header([0; 3], layout)).unwrap().unwrap();
            assert_eq!(h.layout, Layout::Other(layout & 0x7f));
            assert_eq!(h.multifunction, layout & 0x80 != 0);
            assert_eq!(h.controller(), None);
            assert_eq!(decode_bars(h.layout, &[], &[]), Err(Error::Unsupported));
        }
    }

    #[test]
    fn golden_memory_io_and_upper_bar_pair() {
        let bars = decode_bars(
            Layout::Endpoint,
            &[0x8000_000c, 0x12, 0xc001, 0xfebf_0000, 0, 0],
            &[0xffff_c00c, 0xffff_ffff, 0x0000_ff01, 0xffff_f000, 0, 0],
        )
        .unwrap();
        assert_eq!(
            bars,
            [
                Bar {
                    index: 0,
                    kind: BarKind::Memory64,
                    prefetchable: true,
                    base: 0x12_8000_0000,
                    size: 0x4000,
                    end: 0x12_8000_4000
                },
                Bar {
                    index: 2,
                    kind: BarKind::Io,
                    prefetchable: false,
                    base: 0xc000,
                    size: 0x100,
                    end: 0xc100
                },
                Bar {
                    index: 3,
                    kind: BarKind::Memory32,
                    prefetchable: false,
                    base: 0xfebf_0000,
                    size: 0x1000,
                    end: 0xfebf_1000
                },
            ]
        );
        assert!(bars[2].within(0..(1 << 32)));
        assert!(!bars[0].within(0..(1 << 32)));
        assert!(bars[0].within(bars[0].base..bars[0].end));
        assert!(!bars[0].within(bars[0].base + 1..bars[0].end));
        assert!(!bars[0].within(0..bars[0].end - 1));
        let io32 = decode_bars(Layout::Bridge, &[0x1234_0001, 0], &[0xffff_ff01, 0]).unwrap();
        assert_eq!((io32[0].base, io32[0].size), (0x1234_0000, 256));
        assert!(
            decode_bars(Layout::Endpoint, &[0; 6], &[0; 6])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn malformed_truncated_reserved_and_upper_bar() {
        for n in 0..6 {
            assert_eq!(
                decode_bars(Layout::Endpoint, &[0; 6][..n], &[0; 6]),
                Err(Error::Truncated)
            );
            assert_eq!(
                decode_bars(Layout::Endpoint, &[0; 6], &[0; 6][..n]),
                Err(Error::Truncated)
            );
        }
        assert_eq!(
            decode_bars(Layout::Bridge, &[0; 6], &[0; 6]),
            Err(Error::InvalidBar)
        );
        for (raw, probe, error) in [
            ([0, 4], [0, 0xffff_f004], Error::Truncated),
            ([0x1002, 0], [0xffff_f002, 0], Error::Unsupported),
            ([0x1006, 0], [0xffff_f006, 0], Error::Unsupported),
            ([0xc003, 0], [0xffff_ff01, 0], Error::InvalidBar),
            ([0xc001, 0], [0xffff_ff03, 0], Error::InvalidBar),
            ([0x1000, 0], [0xffff_f008, 0], Error::InvalidBar),
            ([0x1000, 0], [0xffff_d000, 0], Error::InvalidBar),
            ([0x1800, 0], [0xffff_f000, 0], Error::InvalidBar),
            ([0x1000, 0], [0, 0], Error::InvalidBar),
            ([0, 0], [0xffff_f000, 0], Error::Unassigned),
            ([0x10001, 0], [0xff01, 0], Error::InvalidBar),
            ([0xc001, 0], [0xffff_fc01, 0], Error::Unsupported),
            (
                [0xffff_f004, 0xffff_ffff],
                [0xffff_f004, 0xffff_ffff],
                Error::AddressOverflow,
            ),
            ([4, 0], [4, 0], Error::AddressOverflow),
        ] {
            assert_eq!(
                decode_bars(Layout::Bridge, &raw, &probe),
                Err(error),
                "{raw:x?} / {probe:x?}"
            );
        }
        let mut raw = [0; 6];
        let mut probe = [0; 6];
        raw[5] = 4;
        probe[5] = 0xffff_f004;
        assert_eq!(
            decode_bars(Layout::Endpoint, &raw, &probe),
            Err(Error::Truncated)
        );
    }

    #[test]
    fn extent_and_size_boundaries() {
        for (raw, probe, base, size, end) in [
            ([0xffff_fff0, 0], [0xffff_fff0, 0], 0xffff_fff0, 16, 1 << 32),
            (
                [0x8000_0000, 0],
                [0x8000_0000, 0],
                0x8000_0000,
                1 << 31,
                1 << 32,
            ),
            ([0xfffd, 0], [0xfffd, 0], 0xfffc, 4, 1 << 16),
            ([0xffff_fffd, 0], [0xffff_fffd, 0], 0xffff_fffc, 4, 1 << 32),
            ([4, 2], [4, 0xffff_ffff], 2 << 32, 1 << 32, 3 << 32),
            ([4, 4], [4, 0xffff_fffe], 4 << 32, 2 << 32, 6 << 32),
            ([0x14, 0], [0xffff_fff4, 0xffff_ffff], 16, 16, 32),
        ] {
            let b = decode_bars(Layout::Bridge, &raw, &probe).unwrap();
            assert_eq!((b[0].base, b[0].size, b[0].end), (base, size, end));
        }
        // A noncontiguous upper mask must not be mistaken for a small BAR.
        assert_eq!(
            decode_bars(Layout::Bridge, &[0x1004, 1], &[0xffff_f004, 0xffff_fffd]),
            Err(Error::InvalidBar)
        );
    }

    #[test]
    fn deterministic_mutation_never_panics() {
        let mut x = 0x1234_5678u32;
        for _ in 0..4096 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let mut raw = [0; 6];
            let mut probe = [0; 6];
            raw[x as usize % 6] = x;
            probe[x as usize % 6] = x.rotate_left(9);
            let _ = decode_bars(Layout::Endpoint, &raw, &probe);
            let _ = Header::decode(&[x as u8; 64]);
        }
    }
}
