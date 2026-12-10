//! Copied-data admission for the selected modern memory-BAR transport only.
//! No hardware access, mapping, DMA ownership, or device initialization occurs here.
use super::{Error, MAX_QUEUE_SIZE, features};
use crate::pci::{self, Bar, BarKind, Header, Layout};

const COMMON_SIZE: usize = 56; // Through queue_device; optional extensions are unused.
const NOTIFICATION_DATA: u64 = 1 << 38;

/// A BAR-relative advertised extent, not permission to map or access it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub bar: u8,
    pub offset: u64,
    pub length: u64,
    pub address: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admission {
    pub features: u64,
    pub common: Region,
    pub notify: Region,
    pub isr: Region,
    pub device: Region,
    pub notify_multiplier: u32,
    /// Queue 0 (RX), queue 1 (TX), each downsized to the existing host bound.
    pub queue_sizes: [u16; 2],
    /// Bus addresses for 16-bit queue notifications, not pointers.
    pub notifications: [u64; 2],
}

fn word(b: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([b[offset], b[offset + 1]])
}

fn dword(b: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([b[offset], b[offset + 1], b[offset + 2], b[offset + 3]])
}

fn region(cap: &[u8], bars: &[Bar], kind: usize) -> Result<Option<Region>, Error> {
    // Reserved BAR values and unsupported I/O interfaces must not shadow a later
    // supported instance. decode_bars omits absent BARs and 64-bit upper halves.
    let Some(bar) = bars.iter().find(|b| b.index == cap[4]) else {
        return Ok(None);
    };
    if bar.kind == BarKind::Io {
        return Ok(None);
    }
    let offset = u64::from(dword(cap, 8));
    let length = u64::from(dword(cap, 12));
    let (minimum, alignment) = match kind {
        0 => (COMMON_SIZE as u64, 4),
        1 => (2, 2),
        2 => (1, 1),
        _ => (6, 4), // virtio_net_config.mac always exists, even without F_MAC.
    };
    // Widen BEFORE addition: offsets/lengths are u32 but a memory64 BAR may be larger.
    let end = offset.checked_add(length).ok_or(Error::Invalid)?;
    if length < minimum || offset % alignment != 0 || end > bar.size {
        return Err(Error::Invalid);
    }
    let address = bar.base.checked_add(offset).ok_or(Error::Invalid)?;
    if address.checked_add(length).ok_or(Error::Invalid)? > bar.end {
        return Err(Error::Invalid);
    }
    Ok(Some(Region {
        bar: bar.index,
        offset,
        length,
        address,
    }))
}

/// Validate a stable conventional 256-byte PCI snapshot, its six BAR probe words,
/// assembled offered feature pages 0/1, and two copied common-register snapshots
/// (at least 56 bytes each), selected for RX queue 0 and TX queue 1 respectively.
///
/// The caller establishes snapshot identity/coherence, safe probing, and MMIO read
/// ordering separately. Disabled queues/status here do NOT prove quiescence or
/// firmware takeover. The result is neither a kernel interface nor activation authority.
pub fn admit(
    config: &[u8],
    probe: &[u32],
    offered: u64,
    queues: [&[u8]; 2],
) -> Result<Admission, Error> {
    let config: &[u8; 256] = config.try_into().map_err(|_| Error::Invalid)?;
    let header = endpoint(config)?;
    let original: [u32; 6] = core::array::from_fn(|i| dword(config, 0x10 + i * 4));
    let bars = pci::decode_bars(header.layout, &original, probe).map_err(Error::Pci)?;
    admit_decoded(config, &bars, offered, queues)
}

fn endpoint(config: &[u8; 256]) -> Result<Header, Error> {
    let header = Header::decode(config)
        .map_err(Error::Pci)?
        .ok_or(Error::Unsupported)?;
    if header.vendor != 0x1af4 || header.device != 0x1041 || header.layout != Layout::Endpoint {
        return Err(Error::Unsupported);
    }
    Ok(header)
}

/// `admit` for a kernel that already holds the BARs `pci::probe_bars` decoded from
/// this function; every other check is the same.
pub fn admit_decoded(
    config: &[u8],
    bars: &[Bar],
    offered: u64,
    queues: [&[u8]; 2],
) -> Result<Admission, Error> {
    let config: &[u8; 256] = config.try_into().map_err(|_| Error::Invalid)?;
    endpoint(config)?;
    let negotiated = features(offered)?;
    // This is an advertised capability constraint, not our notification write width.
    let notify_width = if offered & NOTIFICATION_DATA != 0 {
        4
    } else {
        2
    };
    if word(config, 6) & 0x10 == 0 {
        return Err(Error::Unsupported);
    }

    let mut regions = [None; 4];
    let mut multiplier = 0;
    let mut next = (config[0x34] & 0xfc) as usize;
    let mut occupied = [false; 256];
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) {
            return Err(Error::Invalid);
        }
        let vendor = config[next] == 9;
        let length = if vendor { config[next + 2] as usize } else { 2 };
        let end = next.checked_add(length).ok_or(Error::Invalid)?;
        if (vendor && length < 4) || end > 256 || occupied[next..end].iter().any(|&v| v) {
            return Err(Error::Invalid);
        }
        occupied[next..end].fill(true); // Also detects cycles: at most 48 aligned headers.
        let cap = &config[next..end];
        next = (config[next + 1] & 0xfc) as usize;
        if !vendor || !(1..=4).contains(&cap[3]) {
            continue;
        }
        if length < 5 {
            return Err(Error::Invalid);
        }
        if cap[4] > 5 {
            continue;
        } // Spec requires ignoring reserved BAR selectors.
        let kind = (cap[3] - 1) as usize;
        let required = if kind == 1 { 20 } else { 16 };
        if length < required {
            return Err(Error::Invalid);
        }
        if regions[kind].is_some() {
            continue;
        } // First supported instance wins.
        if let Some(r) = region(cap, bars, kind)? {
            if kind == 1 {
                multiplier = dword(cap, 16);
                // Offering NOTIFICATION_DATA imposes stronger capability bounds,
                // even though the accepted host subset never negotiates it.
                if r.offset % notify_width != 0
                    || (multiplier != 0
                        && (!multiplier.is_power_of_two()
                            || u64::from(multiplier) % notify_width != 0))
                {
                    return Err(Error::Invalid);
                }
            }
            regions[kind] = Some(r);
        }
    }
    let [Some(common), Some(notify), Some(isr), Some(device)] = regions else {
        return Err(Error::Unsupported);
    };
    let mut queue_sizes = [0; 2];
    let mut notifications = [0; 2];
    for (i, q) in queues.iter().enumerate() {
        if q.len() < COMMON_SIZE || word(q, 22) != i as u16 || word(q, 18) < 2 {
            return Err(Error::Invalid);
        }
        if word(q, 28) != 0 || q[20] & 0xc4 != 0 {
            return Err(Error::Busy);
        }
        if i == 1 && q[18..22] != queues[0][18..22] {
            return Err(Error::Stale);
        }
        let size = word(q, 24);
        if !size.is_power_of_two() {
            return Err(Error::Invalid);
        }
        queue_sizes[i] = size.min(MAX_QUEUE_SIZE as u16);
        let offset = u64::from(word(q, 30))
            .checked_mul(u64::from(multiplier))
            .ok_or(Error::Invalid)?;
        if offset.checked_add(notify_width).ok_or(Error::Invalid)? > notify.length {
            return Err(Error::Invalid);
        }
        notifications[i] = notify.address.checked_add(offset).ok_or(Error::Invalid)?;
    }
    Ok(Admission {
        features: negotiated,
        common,
        notify,
        isr,
        device,
        notify_multiplier: multiplier,
        queue_sizes,
        notifications,
    })
}

#[cfg(test)]
mod tests;
