//! Modern Virtio 1.2 network packets and split-queue bookkeeping, without hardware.
//!
//! Ordinary Rust values, NOT DMA storage. The kernel must validate DMA mappings,
//! negotiate exactly this feature subset, publish with barriers, and serialize
//! access. No PCI access, MMIO, interrupt, scheduler, or memory-ownership contract here.
use alloc::{vec, vec::Vec};

pub mod admission;
pub mod layout;

pub const MAX_QUEUE_SIZE: usize = 256;
/// Logical Ethernet frame bounds, excluding FCS. Short TX frames are padded to 60.
pub const MIN_FRAME: usize = 14;
pub const MAX_FRAME: usize = 1514;
pub const HEADER_SIZE: usize = 12;
pub const MAX_PACKET: usize = HEADER_SIZE + MAX_FRAME;
pub const VERSION_1: u64 = 1 << 32;
pub const MAC: u64 = 1 << 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Pci(crate::pci::Error),
    Invalid,
    Unsupported,
    Full,
    Offline,
    Busy,
    Stale,
    Exhausted,
}

/// Return the only supported negotiated subset; never acknowledge offload bits.
pub fn features(offered: u64) -> Result<u64, Error> {
    if offered & VERSION_1 == 0 {
        return Err(Error::Unsupported);
    }
    Ok(offered & (VERSION_1 | MAC))
}

/// Build a contiguous device-readable packet. All checksums are the caller's job.
pub fn transmit(frame: &[u8]) -> Result<Vec<u8>, Error> {
    frame_length(frame.len())?;
    let length = frame.len().max(60);
    let mut packet = vec![0; HEADER_SIZE + length];
    // Without GSO this is only a hint; the full frame bounds every protocol header.
    packet[2..4].copy_from_slice(&(length as u16).to_le_bytes());
    packet[HEADER_SIZE..HEADER_SIZE + frame.len()].copy_from_slice(frame);
    Ok(packet)
}

/// Decode an exact used-length slice, not the unused tail of a receive buffer.
pub fn receive(packet: &[u8]) -> Result<&[u8], Error> {
    if !(HEADER_SIZE + MIN_FRAME..=MAX_PACKET).contains(&packet.len()) {
        return Err(Error::Invalid);
    }
    // Virtio requires ignoring unknown flag bits; known offload flags need features.
    // num_buffers is 1 by the spec without MRG_RXBUF, but QEMU 11.1 leaves it 0
    // (observed, docs/AD13-Net-Device.md); more than one buffer is refused.
    if packet[0] & 7 != 0 || packet[1] != 0 || packet[11] != 0 || packet[10] > 1 {
        return Err(Error::Unsupported);
    }
    // hdr_len/gso_size and checksum offsets are unused without the offload flags.
    Ok(&packet[HEADER_SIZE..])
}

fn frame_length(length: usize) -> Result<(), Error> {
    if !(MIN_FRAME..=MAX_FRAME).contains(&length) {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Receive,
    Transmit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub address: u64,
    pub length: u32,
    pub flags: u16,
    pub next: u16,
}

impl Descriptor {
    pub fn encode(self) -> [u8; 16] {
        let mut b = [0; 16];
        b[..8].copy_from_slice(&self.address.to_le_bytes());
        b[8..12].copy_from_slice(&self.length.to_le_bytes());
        b[12..14].copy_from_slice(&self.flags.to_le_bytes());
        b[14..].copy_from_slice(&self.next.to_le_bytes());
        b
    }

    /// Decode and validate the single contiguous descriptor profile, not chains.
    pub fn decode(bytes: &[u8], direction: Direction) -> Result<Self, Error> {
        let b: &[u8; 16] = bytes.try_into().map_err(|_| Error::Invalid)?;
        let d = Self {
            address: u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            length: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            flags: u16::from_le_bytes([b[12], b[13]]),
            next: u16::from_le_bytes([b[14], b[15]]),
        };
        d.validate(direction)?;
        Ok(d)
    }

    fn validate(self, direction: Direction) -> Result<(), Error> {
        let (flags, minimum) = match direction {
            Direction::Receive => (2, MAX_PACKET),
            Direction::Transmit => (0, HEADER_SIZE + 60),
        };
        if self.flags != flags || self.next != 0 {
            return Err(Error::Unsupported);
        }
        if !(minimum..=MAX_PACKET).contains(&(self.length as usize))
            || self.address.checked_add(u64::from(self.length)).is_none()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Used {
    pub id: u32,
    pub length: u32,
}

impl Used {
    pub fn encode(self) -> [u8; 8] {
        let mut b = [0; 8];
        b[..4].copy_from_slice(&self.id.to_le_bytes());
        b[4..].copy_from_slice(&self.length.to_le_bytes());
        b
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let b: &[u8; 8] = bytes.try_into().map_err(|_| Error::Invalid)?;
        Ok(Self {
            id: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            length: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        })
    }
}

/// Caller assigns a unique queue identity on construction, including reconstruction.
/// This tags host work, not wire data; hardware does not echo a generation number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Epoch {
    queue: u64,
    generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Offline,
    Ready,
    Resetting,
    Failed,
}

/// Publish descriptor bytes, then head at avail_slot, then avail_index, with the
/// required DMA barriers between them. Notify the device separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Publication {
    pub head: u16,
    pub avail_slot: u16,
    pub avail_index: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Completion<'a> {
    pub head: u16,
    /// RX bytes borrowed from the caller's snapshot; TX has no writable bytes.
    pub frame: Option<&'a [u8]>,
}

pub struct Queue {
    pending: Vec<Option<Descriptor>>,
    direction: Direction,
    epoch: Epoch,
    state: State,
    avail: u16,
    used: u16,
    outstanding: usize,
}

impl Queue {
    pub fn new(id: u64, size: usize, direction: Direction) -> Result<Self, Error> {
        if size == 0 || size > MAX_QUEUE_SIZE || !size.is_power_of_two() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            pending: vec![None; size],
            direction,
            epoch: Epoch {
                queue: id,
                generation: 0,
            },
            state: State::Offline,
            avail: 0,
            used: 0,
            outstanding: 0,
        })
    }

    pub fn state(&self) -> State {
        self.state
    }
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }
    pub fn outstanding(&self) -> usize {
        self.outstanding
    }
    /// Slot of the next used element the caller must read after acquiring used.idx.
    pub fn used_slot(&self) -> usize {
        self.used as usize % self.pending.len()
    }

    /// Caller has completed device initialization and checked FEATURES_OK/DRIVER_OK.
    /// MAC is optional; without it the caller must supply a local MAC address.
    pub fn activate(&mut self, negotiated: u64) -> Result<(), Error> {
        if self.state != State::Offline {
            return Err(Error::Busy);
        }
        if features(negotiated)? != negotiated {
            return Err(Error::Unsupported);
        }
        self.state = State::Ready;
        Ok(())
    }

    /// Caller owns a distinct live DMA buffer of this length. For TX it contains
    /// transmit() output; for RX it has MAX_PACKET writable bytes. Address-range
    /// validation here cannot establish mapping, exclusivity, or DMA ownership.
    pub fn post(&mut self, descriptor: Descriptor) -> Result<Publication, Error> {
        if self.state != State::Ready {
            return Err(Error::Offline);
        }
        descriptor.validate(self.direction)?;
        let head = self
            .pending
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Full)?;
        let publication = Publication {
            head: head as u16,
            avail_slot: (self.avail as usize % self.pending.len()) as u16,
            avail_index: self.avail.wrapping_add(1),
        };
        self.pending[head] = Some(descriptor);
        self.avail = publication.avail_index;
        self.outstanding += 1;
        Ok(publication)
    }

    /// Consume ONE used element at used_slot(), allowing out-of-order heads.
    /// Tag the snapshot with the epoch captured before reading DMA. Invalid device
    /// data poisons the queue and retains its ledger until an acknowledged reset.
    pub fn complete<'a>(
        &mut self,
        epoch: Epoch,
        used_index: u16,
        element: &[u8],
        buffer: &'a [u8],
    ) -> Result<Option<Completion<'a>>, Error> {
        if epoch != self.epoch {
            return Err(Error::Stale);
        }
        if self.state != State::Ready {
            return Err(Error::Offline);
        }
        let result = self.complete_inner(used_index, element, buffer);
        if result.is_err() {
            self.state = State::Failed;
        }
        result
    }

    fn complete_inner<'a>(
        &mut self,
        used_index: u16,
        element: &[u8],
        buffer: &'a [u8],
    ) -> Result<Option<Completion<'a>>, Error> {
        let count = used_index.wrapping_sub(self.used) as usize;
        if count > self.outstanding {
            return Err(Error::Invalid);
        }
        if count == 0 {
            return Ok(None);
        }
        let used = Used::decode(element)?;
        let descriptor = self
            .pending
            .get(used.id as usize)
            .and_then(|d| *d)
            .ok_or(Error::Invalid)?;
        let frame = match self.direction {
            Direction::Receive => {
                if used.length > descriptor.length {
                    return Err(Error::Invalid);
                }
                Some(receive(
                    buffer.get(..used.length as usize).ok_or(Error::Invalid)?,
                )?)
            }
            Direction::Transmit => {
                if used.length != 0 {
                    return Err(Error::Invalid);
                }
                None
            }
        };
        self.pending[used.id as usize] = None;
        self.outstanding -= 1;
        self.used = self.used.wrapping_add(1);
        Ok(Some(Completion {
            head: used.id as u16,
            frame,
        }))
    }

    /// Stop posting/completing immediately. This does NOT stop DMA or free buffers.
    /// Caller must request whole-device reset, quiesce BOTH queues and in-flight
    /// readers, and preserve every DMA buffer until status reads back zero.
    pub fn begin_reset(&mut self) {
        self.state = State::Resetting;
    }

    /// Feed a fresh device-status read AFTER requesting reset. A timeout/nonzero
    /// status leaves the ledger intact. Success resets only this host bookkeeping;
    /// the kernel must rebuild both DMA rings and renegotiate before activate().
    pub fn finish_reset(&mut self, status: u8) -> Result<(), Error> {
        if self.state != State::Resetting {
            return Err(Error::Busy);
        }
        if status != 0 {
            return Err(Error::Busy);
        }
        let generation = self
            .epoch
            .generation
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        self.pending.fill(None);
        self.outstanding = 0;
        self.avail = 0;
        self.used = 0;
        self.epoch.generation = generation;
        self.state = State::Offline;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
