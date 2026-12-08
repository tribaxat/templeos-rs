//! USB 2 chapter 9 descriptor validation for directly attached low/full/high-speed
//! devices. HID metadata is parsed, not HID reports. All output borrows the input;
//! fixed-size arrays avoid allocation or unchecked indexing from device counts.
use super::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Low,
    Full,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Device {
    pub usb_version: u16,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub ep0_packet: u8,
    pub vendor: u16,
    pub product: u16,
    pub configurations: u8,
}

fn word(bytes: &[u8], at: usize) -> u16 {
    // Private helper: every caller first validates the containing descriptor size.
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

/// Initial 8-byte device read: validate EP0 before fetching the full descriptor.
pub fn ep0_packet(bytes: &[u8], speed: Speed) -> Result<u8, Error> {
    if bytes.len() < 8 || bytes[0] != 18 || bytes[1] != 1 {
        return Err(Error::Invalid);
    }
    let valid = match speed {
        Speed::Low => bytes[7] == 8,
        Speed::Full => matches!(bytes[7], 8 | 16 | 32 | 64),
        Speed::High => bytes[7] == 64,
    };
    if !valid {
        return Err(Error::Invalid);
    }
    Ok(bytes[7])
}

pub fn device(bytes: &[u8], speed: Speed) -> Result<Device, Error> {
    if bytes.len() != 18 {
        return Err(Error::Invalid);
    }
    let packet = ep0_packet(bytes, speed)?;
    let version = word(bytes, 2);
    if !(0x0100..=0x02ff).contains(&version) {
        return Err(Error::Unsupported);
    }
    if bytes[17] == 0 {
        return Err(Error::Invalid);
    }
    if bytes[17] > 4 {
        return Err(Error::Unsupported);
    }
    Ok(Device {
        usb_version: version,
        class: bytes[4],
        subclass: bytes[5],
        protocol: bytes[6],
        ep0_packet: packet,
        vendor: word(bytes, 8),
        product: word(bytes, 10),
        configurations: bytes[17],
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hid<'a> {
    pub version: u16,
    pub country: u8,
    pub report_length: u16,
    pub raw: &'a [u8],
}

pub fn hid(bytes: &[u8]) -> Result<Hid<'_>, Error> {
    if bytes.len() < 9
        || usize::from(bytes[0]) != bytes.len()
        || bytes[1] != 0x21
        || bytes[5] == 0
        || bytes.len() != 6 + usize::from(bytes[5]) * 3
        || bytes[6] != 0x22
    {
        return Err(Error::Invalid);
    }
    let report_length = word(bytes, 7);
    if report_length == 0 {
        return Err(Error::Invalid);
    }
    if report_length > 4096 {
        return Err(Error::Unsupported);
    }
    for entry in bytes[9..].as_chunks::<3>().0 {
        if entry[0] != 0x23 || word(entry, 1) == 0 {
            return Err(Error::Invalid);
        }
    }
    Ok(Hid {
        version: word(bytes, 2),
        country: bytes[4],
        report_length,
        raw: bytes,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub address: u8,
    pub packet_size: u16,
    /// Raw interval, interpreted according to the separately validated speed.
    pub interval: u8,
}

pub fn endpoint(bytes: &[u8], speed: Speed) -> Result<Endpoint, Error> {
    if bytes.len() < 7
        || usize::from(bytes[0]) != bytes.len()
        || bytes[1] != 5
        || bytes[2] & 0x70 != 0
        || bytes[2] & 15 == 0
    {
        return Err(Error::Invalid);
    }
    if bytes[3] & 3 != 3 {
        return Err(Error::Unsupported);
    } // interrupt only
    if bytes[3] & !3 != 0 {
        return Err(Error::Invalid);
    }
    let packet = word(bytes, 4);
    if packet & 0xe000 != 0 {
        return Err(Error::Invalid);
    }
    if packet & 0x1800 != 0 {
        return Err(Error::Unsupported);
    } // high bandwidth
    let max = match speed {
        Speed::Low => 8,
        Speed::Full => 64,
        Speed::High => 1024,
    };
    if packet == 0 || packet > max || bytes[6] == 0 || (speed == Speed::High && bytes[6] > 16) {
        return Err(Error::Invalid);
    }
    Ok(Endpoint {
        address: bytes[2],
        packet_size: packet,
        interval: bytes[6],
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interface<'a> {
    pub number: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub hid: Option<Hid<'a>>,
    endpoints: [Option<Endpoint>; 7],
    endpoint_count: usize,
    declared: usize,
}

impl Interface<'_> {
    pub fn endpoints(&self) -> impl Iterator<Item = &Endpoint> {
        self.endpoints.iter().flatten()
    }
    fn complete(&self) -> bool {
        self.endpoint_count == self.declared && (self.class != 3 || self.hid.is_some())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Configuration<'a> {
    pub value: u8,
    pub attributes: u8,
    pub max_power: u8,
    interfaces: [Option<Interface<'a>>; 8],
    count: usize,
}

impl Configuration<'_> {
    pub fn interfaces(&self) -> impl Iterator<Item = &Interface<'_>> {
        self.interfaces.iter().flatten()
    }
}

pub fn configuration(bytes: &[u8], speed: Speed) -> Result<Configuration<'_>, Error> {
    if bytes.len() < 9 || bytes[0] < 9 || bytes[1] != 2 {
        return Err(Error::Invalid);
    }
    let total = usize::from(word(bytes, 2));
    if total > 4096 {
        return Err(Error::Unsupported);
    }
    if total != bytes.len()
        || usize::from(bytes[0]) > total
        || bytes[5] == 0
        || bytes[7] & 0x80 == 0
        || bytes[7] & 0x1f != 0
        || bytes[4] == 0
    {
        return Err(Error::Invalid);
    }
    if bytes[4] > 8 {
        return Err(Error::Unsupported);
    }
    let mut result = Configuration {
        value: bytes[5],
        attributes: bytes[7],
        max_power: bytes[8],
        interfaces: [None; 8],
        count: 0,
    };
    let mut cursor = usize::from(bytes[0]);
    let mut addresses = 0u32;
    let mut endpoint_total = 0;
    while cursor < total {
        let remaining = &bytes[cursor..];
        if remaining.len() < 2 || remaining[0] < 2 {
            return Err(Error::Invalid);
        }
        let len = usize::from(remaining[0]);
        let d = remaining.get(..len).ok_or(Error::Invalid)?;
        match d[1] {
            4 => {
                if d.len() < 9 {
                    return Err(Error::Invalid);
                }
                if d[3] != 0 {
                    return Err(Error::Unsupported);
                }
                if result
                    .interfaces()
                    .any(|i| !i.complete() || i.number == d[2])
                    || d[2] >= bytes[4]
                {
                    return Err(Error::Invalid);
                }
                if result.count >= 8 || d[4] > 7 {
                    return Err(Error::Unsupported);
                }
                result.interfaces[result.count] = Some(Interface {
                    number: d[2],
                    class: d[5],
                    subclass: d[6],
                    protocol: d[7],
                    hid: None,
                    endpoints: [None; 7],
                    endpoint_count: 0,
                    declared: usize::from(d[4]),
                });
                result.count += 1;
            }
            5 | 0x21 => {
                let i = result
                    .count
                    .checked_sub(1)
                    .and_then(|n| result.interfaces[n].as_mut())
                    .ok_or(Error::Invalid)?;
                if d[1] == 0x21 {
                    if i.class != 3 || i.hid.is_some() || i.endpoint_count != 0 {
                        return Err(Error::Invalid);
                    }
                    i.hid = Some(hid(d)?);
                } else {
                    if i.endpoint_count >= i.declared || endpoint_total >= 7 {
                        return Err(Error::Unsupported);
                    }
                    let ep = endpoint(d, speed)?;
                    let bit = 1u32 << ((ep.address & 15) * 2 + (ep.address >> 7));
                    if addresses & bit != 0 {
                        return Err(Error::Invalid);
                    }
                    addresses |= bit;
                    i.endpoints[i.endpoint_count] = Some(ep);
                    i.endpoint_count += 1;
                    endpoint_total += 1;
                }
            }
            1 | 2 => return Err(Error::Invalid),
            _ => {} // Unknown class descriptors remain bounded and may be skipped.
        }
        cursor += len; // len <= remaining.len(), so this cannot wrap or exceed total.
    }
    if result.count != usize::from(bytes[4]) || result.interfaces().any(|i| !i.complete()) {
        return Err(Error::Invalid);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    const DEVICE: [u8; 18] = [
        18, 1, 0, 2, 0, 0, 0, 64, 0x34, 0x12, 0x78, 0x56, 0, 1, 1, 2, 0, 1,
    ];
    const CONFIG: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0, 9, 0x21, 0x11, 1, 0, 1, 0x22,
        63, 0, 7, 5, 0x81, 3, 8, 0, 10,
    ];
    #[test]
    fn usb_2_revisions_use_port_speed_for_packet_validation() {
        for version in [0x0201u16, 0x0210] {
            let mut bytes = DEVICE;
            bytes[2..4].copy_from_slice(&version.to_le_bytes());
            assert_eq!(device(&bytes, Speed::High).unwrap().usb_version, version);
            bytes[7] = 8;
            assert_eq!(device(&bytes, Speed::High), Err(Error::Invalid));
            assert!(device(&bytes, Speed::Full).is_ok());
        }
    }
    #[test]
    fn valid_metadata_and_every_truncated_prefix() {
        assert_eq!(device(&DEVICE, Speed::Full).unwrap().vendor, 0x1234);
        let config = configuration(&CONFIG, Speed::Full).unwrap();
        let interface = config.interfaces().next().unwrap();
        assert_eq!(interface.hid.unwrap().report_length, 63);
        assert_eq!(interface.endpoints().next().unwrap().address, 0x81);
        for n in 0..DEVICE.len() {
            assert!(device(&DEVICE[..n], Speed::Full).is_err());
        }
        for n in 0..CONFIG.len() {
            assert!(configuration(&CONFIG[..n], Speed::Full).is_err());
        }
        for n in 0..9 {
            assert!(hid(&CONFIG[18..18 + n]).is_err());
        }
    }
    #[test]
    fn rejects_bad_lengths_hierarchy_and_counts() {
        for (index, value) in [
            (0, 8),
            (2, 0),
            (2, 8),
            (2, 35),
            (4, 2),
            (5, 0),
            (9, 0),
            (9, 1),
            (9, 255),
            (11, 1),
            (12, 1),
            (13, 2),
            (18, 8),
            (23, 0),
            (24, 0x21),
            (25, 0),
            (27, 6),
            (29, 0x80),
            (30, 2),
            (31, 0),
            (33, 0),
        ] {
            let mut bytes = CONFIG;
            bytes[index] = value;
            assert!(
                configuration(&bytes, Speed::Full).is_err(),
                "index={index} value={value}"
            );
        }
        let mut duplicate = CONFIG.to_vec();
        duplicate.extend_from_slice(&CONFIG[27..]);
        duplicate[2] = duplicate.len() as u8;
        duplicate[13] = 2;
        assert!(configuration(&duplicate, Speed::Full).is_err());
        let mut orphan = CONFIG.to_vec();
        orphan.drain(9..27);
        orphan[2] = orphan.len() as u8;
        assert!(configuration(&orphan, Speed::Full).is_err());
    }
    #[test]
    fn speed_rules_and_unknown_descriptors() {
        assert!(device(&DEVICE, Speed::Low).is_err());
        let mut ep = [7, 5, 0x81, 3, 64, 0, 17];
        assert!(endpoint(&ep, Speed::Full).is_ok());
        assert!(endpoint(&ep, Speed::Low).is_err());
        assert!(endpoint(&ep, Speed::High).is_err());
        ep[6] = 16;
        assert!(endpoint(&ep, Speed::High).is_ok());
        ep[5] = 8;
        assert!(endpoint(&ep, Speed::High).is_err());
        let mut extra = CONFIG.to_vec();
        extra.extend_from_slice(&[3, 0x99, 0]);
        extra[2] = extra.len() as u8;
        assert!(configuration(&extra, Speed::Full).is_ok());
    }
    #[test]
    fn deterministic_mutation_sweep_never_panics() {
        for speed in [Speed::Low, Speed::Full, Speed::High] {
            for index in 0..CONFIG.len() {
                for value in 0..=255 {
                    let mut bytes = CONFIG;
                    bytes[index] = value;
                    let _ = configuration(&bytes, speed);
                    let _ = hid(&bytes);
                    let _ = endpoint(&bytes, speed);
                }
            }
            for index in 0..DEVICE.len() {
                for value in 0..=255 {
                    let mut bytes = DEVICE;
                    bytes[index] = value;
                    let _ = device(&bytes, speed);
                }
            }
        }
    }
}
