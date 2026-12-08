//! Bounded discovery over a copied extended-capability window. No MMIO reader,
//! register writes, polling or firmware-ownership authority. xHCI 1.2 chapter 7.
use super::{Error, capability::Capabilities, descriptor::Speed};

pub const MAX_CAPABILITIES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacySupport {
    pub offset: u64,
    pub bios_owned: bool,
    pub os_owned: bool,
    /// Snapshot only, never a value to echo into this mixed RW/W1C register.
    pub control_status: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Protocol<'a> {
    pub offset: u64,
    pub name: [u8; 4],
    pub major: u8,
    pub minor: u8,
    pub first_port: u8,
    pub port_count: u8,
    pub slot_type: u8,
    /// Complete PSIC-sized raw tail, not validated speed semantics. Explicit PSI
    /// maps and non-USB2 protocols are retained for diagnosis, never guessed.
    pub speed_ids: &'a [u8],
}

impl Protocol<'_> {
    fn contains(&self, port: u8) -> bool {
        port >= self.first_port
            && u16::from(port) < u16::from(self.first_port) + u16::from(self.port_count)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovery<'a> {
    pub legacy: Option<LegacySupport>,
    protocols: [Option<Protocol<'a>>; 16],
    pub capability_count: usize,
    pub ignored_count: usize,
}

impl Discovery<'_> {
    pub fn protocols(&self) -> impl Iterator<Item = &Protocol<'_>> {
        self.protocols.iter().flatten()
    }

    /// Resolve only the specified USB 2.0 implied mapping. An explicit PSIC tail
    /// overrides implied IDs, even if it happens to use the same numeric IDs.
    pub fn usb2_speed(&self, port: u8, speed_id: u8) -> Result<Speed, Error> {
        let p = self
            .protocols()
            .find(|p| p.contains(port))
            .ok_or(Error::Invalid)?;
        if p.name != *b"USB " || p.major != 2 || p.minor != 0 || !p.speed_ids.is_empty() {
            return Err(Error::Unsupported);
        }
        match speed_id {
            1 => Ok(Speed::Full),
            2 => Ok(Speed::Low),
            3 => Ok(Speed::High),
            _ => Err(Error::Unsupported),
        }
    }
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    // Private: callers have already validated the complete containing record.
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn record<'a>(
    caps: &Capabilities,
    snapshot_offset: u64,
    snapshot: &'a [u8],
    offset: u64,
    length: u64,
) -> Result<&'a [u8], Error> {
    let range = caps.extended_range(offset, length)?;
    let start = usize::try_from(
        range
            .start
            .checked_sub(snapshot_offset)
            .ok_or(Error::Invalid)?,
    )
    .map_err(|_| Error::Invalid)?;
    let end = usize::try_from(
        range
            .end
            .checked_sub(snapshot_offset)
            .ok_or(Error::Invalid)?,
    )
    .map_err(|_| Error::Invalid)?;
    snapshot.get(start..end).ok_or(Error::Invalid)
}

fn bcd(value: u8) -> bool {
    value & 15 <= 9 && value >> 4 <= 9
}

/// `snapshot_offset` is the BAR-relative byte offset represented by snapshot[0].
/// Each actual record range is checked against the retained BAR and register
/// envelopes before indexing. Skipped gaps are never interpreted. The caller's
/// future capture path must independently validate every hardware read.
pub fn discover<'a>(
    caps: &Capabilities,
    snapshot_offset: u64,
    snapshot: &'a [u8],
) -> Result<Discovery<'a>, Error> {
    let mut offset = caps.registers().first_extended.ok_or(Error::Unsupported)?;
    if snapshot_offset & 3 != 0 || snapshot_offset.checked_add(snapshot.len() as u64).is_none() {
        return Err(Error::Invalid);
    }
    let mut result = Discovery {
        legacy: None,
        protocols: [None; 16],
        capability_count: 0,
        ignored_count: 0,
    };
    let mut protocol_count = 0;
    let mut ports = 0u32;
    loop {
        if result.capability_count == MAX_CAPABILITIES {
            return Err(Error::Unsupported);
        }
        let header = word(record(caps, snapshot_offset, snapshot, offset, 4)?, 0);
        let next_dwords = (header >> 8) & 255;
        let next = if next_dwords == 0 {
            None
        } else {
            let next = offset
                .checked_add(u64::from(next_dwords) * 4)
                .ok_or(Error::Invalid)?;
            // Nonzero unsigned relative offsets advance strictly: no cycle set.
            caps.extended_range(next, 4)?;
            Some(next)
        };
        let id = header as u8;
        let length = match id {
            1 => 8,
            2 => {
                let fixed = record(caps, snapshot_offset, snapshot, offset, 16)?;
                16 + 4 * u64::from(word(fixed, 8) >> 28)
            }
            _ => 4, // Optional/unknown/reserved IDs: inspect header/link only.
        };
        let data = record(caps, snapshot_offset, snapshot, offset, length)?;
        if next.is_some_and(|n| offset + length > n) {
            return Err(Error::Invalid);
        }
        match id {
            1 => {
                if result.legacy.is_some() {
                    return Err(Error::Unsupported);
                }
                result.legacy = Some(LegacySupport {
                    offset,
                    bios_owned: header & (1 << 16) != 0,
                    os_owned: header & (1 << 24) != 0,
                    control_status: word(data, 4),
                });
            }
            2 => {
                let name = [data[4], data[5], data[6], data[7]];
                let minor = data[2];
                let major = data[3];
                let first = data[8];
                let count = data[9];
                let end = u16::from(first) + u16::from(count);
                // Name alphabet: xHCI 1.2 Table 7-7 (printed p522).
                if !bcd(major)
                    || !bcd(minor)
                    || !name
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_'))
                    || first == 0
                    || count == 0
                    || end > u16::from(caps.max_ports()) + 1
                {
                    return Err(Error::Invalid);
                }
                let mask = ((1u32 << count) - 1) << (first - 1);
                if ports & mask != 0 {
                    return Err(Error::Invalid);
                }
                ports |= mask;
                let slot_type = (word(data, 12) & 31) as u8;
                if name == *b"USB " && matches!(major, 2 | 3) && slot_type != 0 {
                    return Err(Error::Invalid);
                }
                // Every protocol owns >=1 distinct port, MaxPorts <=16.
                result.protocols[protocol_count] = Some(Protocol {
                    offset,
                    name,
                    major,
                    minor,
                    first_port: first,
                    port_count: count,
                    slot_type,
                    speed_ids: &data[16..],
                });
                protocol_count += 1;
            }
            _ => result.ignored_count += 1,
        }
        result.capability_count += 1;
        match next {
            Some(n) => offset = n,
            None => break,
        }
    }
    if protocol_count == 0 {
        return Err(Error::Unsupported);
    }
    // xHCI 1.2 section 7.2.2 notes (printed p526) require a protocol starting
    // at port 1, while explicitly allowing uncovered gaps.
    if ports & 1 == 0 {
        return Err(Error::Invalid);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pci::{Bar, BarKind};
    use alloc::{vec, vec::Vec};

    const START: u64 = 0x3000;
    fn put(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn caps(first: u64) -> Capabilities {
        let mut bytes = [0; 32];
        put(&mut bytes, 0, 0x0100_0040);
        put(&mut bytes, 4, (16 << 24) | (1 << 8) | 8);
        put(&mut bytes, 0x10, ((first / 4) as u32) << 16);
        put(&mut bytes, 0x14, 0x2000);
        put(&mut bytes, 0x18, 0x1000);
        let bar = Bar {
            index: 0,
            kind: BarKind::Memory64,
            prefetchable: false,
            base: 0x80000000,
            size: 0x10000,
            end: 0x80010000,
        };
        Capabilities::parse(&bytes, &bar, 0..(1 << 32)).unwrap()
    }
    fn protocol(major: u8, first: u8, count: u8, next: u8, psi: &[u32]) -> Vec<u8> {
        let mut bytes = vec![0; 16 + psi.len() * 4];
        put(
            &mut bytes,
            0,
            (u32::from(major) << 24) | (u32::from(next) << 8) | 2,
        );
        put(&mut bytes, 4, u32::from_le_bytes(*b"USB "));
        put(
            &mut bytes,
            8,
            ((psi.len() as u32) << 28) | (u32::from(count) << 8) | u32::from(first),
        );
        for (i, value) in psi.iter().enumerate() {
            put(&mut bytes, 16 + i * 4, *value);
        }
        bytes
    }

    #[test]
    fn legacy_and_usb_protocols_preserve_metadata_without_handoff() {
        let mut bytes = vec![0; 8];
        put(&mut bytes, 0, (1 << 16) | (1 << 24) | (2 << 8) | 1);
        put(&mut bytes, 4, 0xa0000001);
        bytes.extend(protocol(3, 5, 4, 4, &[]));
        bytes.extend(protocol(2, 1, 4, 0, &[]));
        let d = discover(&caps(START), START, &bytes).unwrap();
        assert_eq!(d.capability_count, 3);
        assert_eq!(d.ignored_count, 0);
        assert_eq!(
            d.legacy,
            Some(LegacySupport {
                offset: START,
                bios_owned: true,
                os_owned: true,
                control_status: 0xa0000001
            })
        );
        assert_eq!(d.protocols().count(), 2);
        assert_eq!(d.usb2_speed(1, 1), Ok(Speed::Full));
        assert_eq!(d.usb2_speed(4, 2), Ok(Speed::Low));
        assert_eq!(d.usb2_speed(4, 3), Ok(Speed::High));
        assert_eq!(d.usb2_speed(1, 4), Err(Error::Unsupported));
        assert_eq!(d.usb2_speed(5, 1), Err(Error::Unsupported));
        assert_eq!(d.usb2_speed(0, 1), Err(Error::Invalid));
        assert_eq!(d.usb2_speed(9, 1), Err(Error::Invalid));
    }

    #[test]
    fn relative_links_unknown_ids_and_gaps() {
        for id in [0, 3, 10, 191, 192, 255] {
            let mut bytes = vec![0; 12];
            put(&mut bytes, 0, (3 << 8) | id);
            bytes.extend(protocol(2, 1, 1, 0, &[]));
            let d = discover(&caps(START), START, &bytes).unwrap();
            assert_eq!(d.ignored_count, 1);
            assert_eq!(d.protocols().next().unwrap().offset, START + 12);
        }
        let mut bytes = protocol(2, 1, 1, 4, &[]);
        bytes.extend(protocol(2, 16, 1, 0, &[])); // port-number gaps are valid.
        let d = discover(&caps(START), START, &bytes).unwrap();
        assert_eq!(d.usb2_speed(16, 3), Ok(Speed::High));
        assert_eq!(d.usb2_speed(2, 3), Err(Error::Invalid));

        let mut all_ports = Vec::new();
        for port in 1..=16 {
            all_ports.extend(protocol(2, port, 1, if port == 16 { 0 } else { 4 }, &[]));
        }
        let d = discover(&caps(START), START, &all_ports).unwrap();
        assert_eq!(d.protocols().count(), 16);
        assert_eq!(d.usb2_speed(16, 3), Ok(Speed::High));
    }

    #[test]
    fn every_known_prefix_and_bad_next_extent_fails() {
        let mut bytes = vec![0; 8];
        put(&mut bytes, 0, (2 << 8) | 1);
        bytes.extend(protocol(2, 1, 2, 0, &[]));
        for length in 0..bytes.len() {
            assert!(discover(&caps(START), START, &bytes[..length]).is_err());
        }
        let mut overlap = protocol(2, 1, 2, 3, &[]); // next header inside fixed record.
        overlap.extend([0; 16]);
        assert_eq!(discover(&caps(START), START, &overlap), Err(Error::Invalid));
        let mut legacy = vec![0; 8];
        put(&mut legacy, 0, (1 << 8) | 1);
        assert_eq!(discover(&caps(START), START, &legacy), Err(Error::Invalid));
        assert!(discover(&caps(START), START + 4, &bytes).is_err());
        assert!(discover(&caps(START), START + 1, &bytes).is_err());
        assert!(discover(&caps(START), u64::MAX - 3, &bytes).is_err());
    }

    #[test]
    fn full_records_and_later_headers_cannot_alias_registers_or_leave_bar() {
        // First header valid at CAPLENGTH-4, but its protocol body hits operational registers.
        assert_eq!(
            discover(&caps(0x3c), 0x3c, &protocol(2, 1, 1, 0, &[])),
            Err(Error::Invalid)
        );
        for (start, next) in [(0xfffc, 1), (0x1ffc, 1), (0xfff0, 255)] {
            let mut bytes = vec![0; 32];
            put(&mut bytes, 0, (next << 8) | 192);
            assert_eq!(discover(&caps(start), start, &bytes), Err(Error::Invalid));
        }
        let fixed = protocol(2, 1, 1, 0, &[]);
        assert!(discover(&caps(0xfff0), 0xfff0, &fixed).is_ok());
        let large = protocol(2, 1, 1, 0, &[1]);
        assert_eq!(discover(&caps(0xfff0), 0xfff0, &large), Err(Error::Invalid));
    }

    #[test]
    fn port_ranges_names_and_revisions_are_validated() {
        for (first, count) in [(0, 1), (1, 0), (16, 2), (255, 255), (2, 1)] {
            assert!(discover(&caps(START), START, &protocol(2, first, count, 0, &[])).is_err());
        }
        let mut bytes = protocol(2, 1, 3, 4, &[]);
        bytes.extend(protocol(3, 3, 2, 0, &[]));
        assert_eq!(discover(&caps(START), START, &bytes), Err(Error::Invalid));
        for (offset, value) in [(3, 0x0a), (2, 0xfa), (4, 0), (12, 1)] {
            let mut bytes = protocol(2, 1, 1, 0, &[]);
            bytes[offset] = value;
            assert_eq!(discover(&caps(START), START, &bytes), Err(Error::Invalid));
        }
        let mut unknown = protocol(4, 1, 1, 0, &[]);
        unknown[4..8].copy_from_slice(b"TEST");
        unknown[12] = 7;
        let d = discover(&caps(START), START, &unknown).unwrap();
        assert_eq!(d.protocols().next().unwrap().slot_type, 7);
        assert_eq!(d.usb2_speed(1, 1), Err(Error::Unsupported));
    }

    #[test]
    fn explicit_psi_is_bounded_and_never_uses_implied_speeds() {
        let bytes = protocol(2, 1, 1, 0, &[(480 << 16) | (2 << 4) | 3]);
        let d = discover(&caps(START), START, &bytes).unwrap();
        assert_eq!(d.protocols().next().unwrap().speed_ids, &bytes[16..]);
        assert_eq!(d.usb2_speed(1, 3), Err(Error::Unsupported));
        for length in 0..bytes.len() {
            assert!(discover(&caps(START), START, &bytes[..length]).is_err());
        }
        let max = protocol(2, 1, 1, 0, &[0; 15]);
        assert!(discover(&caps(START), START, &max).is_ok()); // opaque, not activated.
        let overlap = protocol(2, 1, 1, 4, &[1]);
        assert_eq!(discover(&caps(START), START, &overlap), Err(Error::Invalid));
    }

    #[test]
    fn finite_chain_limit_and_ambiguous_legacy_policy() {
        for nodes in [64, 65] {
            let mut bytes = vec![0; (nodes - 1) * 4];
            for offset in (0..bytes.len()).step_by(4) {
                put(&mut bytes, offset, (1 << 8) | 192);
            }
            bytes.extend(protocol(2, 1, 1, 0, &[]));
            let result = discover(&caps(START), START, &bytes);
            if nodes == 64 {
                assert_eq!(result.unwrap().capability_count, 64);
            } else {
                assert_eq!(result, Err(Error::Unsupported));
            }
        }
        assert_eq!(discover(&caps(0), 0, &[]), Err(Error::Unsupported));
        assert_eq!(
            discover(&caps(START), START, &[0; 4]),
            Err(Error::Unsupported)
        );
        let mut bytes = vec![0; 16];
        put(&mut bytes, 0, (2 << 8) | 1);
        put(&mut bytes, 8, (2 << 8) | 1);
        bytes.extend(protocol(2, 1, 1, 0, &[]));
        assert_eq!(
            discover(&caps(START), START, &bytes),
            Err(Error::Unsupported)
        );
    }

    #[test]
    fn mutation_sweep_never_exposes_overlapping_port_maps() {
        let mut fixture = protocol(2, 1, 4, 4, &[]);
        fixture.extend(protocol(3, 5, 4, 0, &[]));
        let caps = caps(START);
        for offset in 0..fixture.len() {
            for value in 0..=255 {
                let mut bytes = fixture.clone();
                bytes[offset] = value;
                if let Ok(d) = discover(&caps, START, &bytes) {
                    let mut ports = 0u32;
                    for p in d.protocols() {
                        let mask = ((1u32 << p.port_count) - 1) << (p.first_port - 1);
                        assert_eq!(ports & mask, 0);
                        ports |= mask;
                    }
                    assert!(d.capability_count <= MAX_CAPABILITIES);
                }
            }
        }
    }
}
