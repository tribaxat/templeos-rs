//! xHCI 1.2b sections 4.9 and 6.4: little-endian TRBs and single-segment rings.
//! Cycle ownership is bookkeeping here; copying these values into DMA memory
//! requires the kernel's publication protocol, not a memcpy of a live ring.
use super::Error;

pub const MAX_TRBS: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trb {
    pub parameter: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    pub fn encode(self) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&self.parameter.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.status.to_le_bytes());
        bytes[12..].copy_from_slice(&self.control.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let b: &[u8; 16] = bytes.try_into().map_err(|_| Error::Invalid)?;
        Ok(Self {
            parameter: u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            status: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            control: u32::from_le_bytes([b[12], b[13], b[14], b[15]]),
        })
    }

    pub fn kind(self) -> u8 {
        ((self.control >> 10) & 63) as u8
    }
    pub fn cycle(self) -> bool {
        self.control & 1 != 0
    }
    pub fn with_cycle(mut self, cycle: bool) -> Self {
        self.control = (self.control & !1) | u32::from(cycle);
        self
    }

    /// A normal transfer, bounded to one 64 KiB buffer window. Higher-level TD
    /// construction supplies TD Size/chain fields when more than one TRB is used.
    pub fn normal(address: u64, length: u32) -> Result<Self, Error> {
        if length > 65536
            || address.checked_add(u64::from(length)).is_none()
            || (address & 65535) + u64::from(length) > 65536
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            parameter: address,
            status: length,
            control: (1 << 10) | (1 << 5),
        })
    }

    /// Raw event decoding preserves unknown completion codes for fail-closed handling.
    pub fn event(self) -> Result<Event, Error> {
        let code = (self.status >> 24) as u8;
        if matches!(self.kind(), 32 | 33) && self.parameter & 15 != 0 {
            return Err(Error::Invalid);
        }
        if self.kind() == 32 && (self.control >> 24 == 0 || (self.control >> 16) & 31 == 0) {
            return Err(Error::Invalid);
        }
        if self.kind() == 34 && (self.parameter >> 24) as u8 == 0 {
            return Err(Error::Invalid);
        }
        match self.kind() {
            32 if self.control & (1 << 2) == 0 => Ok(Event::Transfer {
                pointer: self.parameter,
                residual: self.status & 0x00ff_ffff,
                code,
                endpoint: ((self.control >> 16) & 31) as u8,
                slot: (self.control >> 24) as u8,
            }),
            33 => Ok(Event::Command {
                pointer: self.parameter,
                code,
                slot: (self.control >> 24) as u8,
            }),
            34 => Ok(Event::Port {
                port: (self.parameter >> 24) as u8,
                code,
            }),
            37 => Ok(Event::Host { code }),
            _ => Err(Error::Unsupported), // Event Data and other event types are not enabled.
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Transfer {
        pointer: u64,
        residual: u32,
        code: u8,
        endpoint: u8,
        slot: u8,
    },
    Command {
        pointer: u64,
        code: u8,
        slot: u8,
    },
    Port {
        port: u8,
        code: u8,
    },
    Host {
        code: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingKind {
    Command,
    Transfer,
}

/// An opaque FIFO retirement token. It is scoped to a caller-assigned unique ring
/// identity, which must change on reconstruction. Sequence exhaustion fails closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    ring: u64,
    sequence: u64,
    count: usize,
    last: usize,
}

/// A checked post-ticket position, never a Link TRB. This is not proof that DMA
/// has stopped. Use only while the endpoint is stopped and the ticket still live.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DequeueTarget {
    address: u64,
    cycle: bool,
}

impl DequeueTarget {
    pub fn address(self) -> u64 {
        self.address
    }
    pub fn cycle(self) -> bool {
        self.cycle
    }
}

pub struct ProducerRing {
    entries: [Trb; MAX_TRBS],
    base: u64,
    size: usize,
    id: u64,
    kind: RingKind,
    enqueue: usize,
    cycle: bool,
    used: usize,
    submitted: u64,
    retired: u64,
}

fn valid_size(size: usize) -> bool {
    (16..=MAX_TRBS).contains(&size)
}

impl ProducerRing {
    pub fn new(id: u64, base: u64, size: usize, kind: RingKind) -> Result<Self, Error> {
        if !valid_size(size)
            || base & 63 != 0
            || base.checked_add((size * 16) as u64).is_none()
            || (base & 65535) + (size * 16) as u64 > 65536
        {
            return Err(Error::Invalid);
        }
        let mut ring = Self {
            entries: [Trb::default(); MAX_TRBS],
            base,
            size,
            id,
            kind,
            enqueue: 0,
            cycle: true,
            used: 0,
            submitted: 0,
            retired: 0,
        };
        ring.entries[size - 1] = Trb {
            parameter: base,
            status: 0,
            control: (6 << 10) | 2,
        };
        Ok(ring)
    }

    pub fn entries(&self) -> &[Trb] {
        &self.entries[..self.size]
    }
    pub fn used(&self) -> usize {
        self.used
    }
    pub fn capacity(&self) -> usize {
        self.size - 2
    }

    /// Reserve and write a whole TD/command atomically with respect to errors.
    /// This does not validate all type-specific TRB fields or ring a doorbell.
    pub fn push(&mut self, td: &[Trb]) -> Result<Ticket, Error> {
        if td.is_empty()
            || td.iter().any(|t| match self.kind {
                RingKind::Command => !(9..=23).contains(&t.kind()),
                RingKind::Transfer => !matches!(t.kind(), 1..=4 | 8),
            })
        {
            return Err(Error::Invalid);
        }
        if td.len() > self.capacity() - self.used {
            return Err(Error::Full);
        }
        let next = self
            .submitted
            .checked_add(td.len() as u64)
            .ok_or(Error::Offline)?;
        let mut last = self.enqueue;
        for trb in td {
            last = self.enqueue;
            self.entries[last] = trb.with_cycle(self.cycle);
            self.enqueue += 1;
            if self.enqueue == self.size - 1 {
                // Preserve the preceding TRB's chain semantics, not batch length.
                let chain = trb.control & (1 << 4);
                self.entries[self.size - 1] = Trb {
                    parameter: self.base,
                    status: 0,
                    control: (6 << 10) | 2 | chain | u32::from(self.cycle),
                };
                self.enqueue = 0;
                self.cycle = !self.cycle;
            }
        }
        let ticket = Ticket {
            ring: self.id,
            sequence: self.submitted,
            count: td.len(),
            last,
        };
        self.used += td.len();
        self.submitted = next;
        Ok(ticket)
    }

    pub fn completion_pointer(&self, ticket: Ticket) -> Result<u64, Error> {
        if ticket.ring != self.id
            || ticket.sequence < self.retired
            || ticket.sequence >= self.submitted
        {
            return Err(Error::Stale);
        }
        Ok(self.base + (ticket.last * 16) as u64)
    }

    /// Compute the position after the oldest live transfer without retiring it.
    /// Capture before Set TR Dequeue Pointer, and retire only after successful
    /// command completion/event drainage. Do not cache across ring reconstruction.
    pub fn dequeue_after(&self, ticket: Ticket) -> Result<DequeueTarget, Error> {
        if self.kind != RingKind::Transfer {
            return Err(Error::Invalid);
        }
        self.completion_pointer(ticket)?;
        if ticket.sequence != self.retired {
            return Err(Error::Stale);
        }
        let sequence = ticket.sequence + ticket.count as u64;
        let usable = (self.size - 1) as u64;
        Ok(DequeueTarget {
            address: self.base + (sequence % usable) * 16,
            cycle: (sequence / usable) & 1 == 0,
        })
    }

    /// Caller must establish TD completion/quiescence, including short-packet/error
    /// handling, before retirement. A pointer alone cannot prove DMA has stopped.
    pub fn retire(&mut self, ticket: Ticket, pointer: u64) -> Result<(), Error> {
        if ticket.ring != self.id
            || ticket.sequence != self.retired
            || ticket.count > self.used
            || pointer != self.completion_pointer(ticket)?
        {
            return Err(Error::Stale);
        }
        self.retired += ticket.count as u64;
        self.used -= ticket.count;
        Ok(())
    }
}

/// Event consumer uses a copied, coherently acquired TRB supplied by the kernel.
/// There is no Link TRB: the final entry wraps through the ERST segment boundary.
pub struct EventConsumer {
    size: usize,
    index: usize,
    cycle: bool,
}

impl EventConsumer {
    pub fn new(size: usize) -> Result<Self, Error> {
        if !valid_size(size) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            size,
            index: 0,
            cycle: true,
        })
    }
    pub fn index(&self) -> usize {
        self.index
    }
    pub fn cycle(&self) -> bool {
        self.cycle
    }
    /// Err leaves the cursor unchanged for diagnosis. The caller must treat it as
    /// a controller fault and stop normal draining, not retry the same event forever.
    pub fn consume(&mut self, trb: Trb) -> Result<Option<Event>, Error> {
        if trb.cycle() != self.cycle {
            return Ok(None);
        }
        let event = trb.event()?;
        self.index += 1;
        if self.index == self.size {
            self.index = 0;
            self.cycle = !self.cycle;
        }
        Ok(Some(event))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trb_wire_and_event() {
        let t = Trb {
            parameter: 0x8877665544332210,
            status: 0x06000012,
            control: (32 << 10) | (3 << 16) | (8 << 24) | 1,
        };
        assert_eq!(&t.encode()[..4], &[0x10, 0x22, 0x33, 0x44]);
        assert_eq!(Trb::decode(&t.encode()), Ok(t));
        for n in 0..16 {
            assert_eq!(Trb::decode(&t.encode()[..n]), Err(Error::Invalid));
        }
        assert_eq!(
            t.event(),
            Ok(Event::Transfer {
                pointer: t.parameter,
                residual: 18,
                code: 6,
                endpoint: 3,
                slot: 8
            })
        );
        assert!(Trb::normal(65535, 2).is_err());
        assert!(Trb::normal(u64::MAX, 1).is_err());
    }
    #[test]
    fn rings_wrap_and_reject_stale_or_partial_submission() {
        for kind in [RingKind::Command, RingKind::Transfer] {
            let mut r = ProducerRing::new(42, 0x10000, 16, kind).unwrap();
            let trb = Trb {
                control: (if kind == RingKind::Command { 23 } else { 1 }) << 10,
                ..Trb::default()
            };
            let ticket = r.push(&[trb; 14]).unwrap();
            let before = r.entries().to_vec();
            assert_eq!(r.push(&[trb]), Err(Error::Full));
            assert_eq!(r.entries(), before);
            let p = r.completion_pointer(ticket).unwrap();
            assert_eq!(r.retire(ticket, p + 1), Err(Error::Stale));
            r.retire(ticket, p).unwrap();
            assert_eq!(r.retire(ticket, p), Err(Error::Stale));
            let wrap = r.push(&[trb; 2]).unwrap();
            assert!(r.entries()[15].cycle());
            assert_eq!(r.entries()[15].control & 16, trb.control & 16);
            assert!(!r.entries()[0].cycle());
            r.retire(wrap, r.completion_pointer(wrap).unwrap()).unwrap();
            for _ in 0..800 {
                let t = r.push(&[trb]).unwrap();
                r.retire(t, r.completion_pointer(t).unwrap()).unwrap();
            }
            assert_eq!(r.used(), 0);
        }
        assert!(ProducerRing::new(1, 0xffc0, 16, RingKind::Command).is_err());
        assert!(ProducerRing::new(1, 0, 257, RingKind::Command).is_err());
    }
    #[test]
    fn event_producer_consumer_cycles() {
        let mut consumer = EventConsumer::new(16).unwrap();
        // Hardware produces events; this test supplies its cycle-bit protocol.
        for sequence in 0..800 {
            let cycle = (sequence / 16) % 2 == 0;
            let event = Trb {
                parameter: 1 << 24,
                status: 1 << 24,
                control: 34 << 10,
            }
            .with_cycle(cycle);
            assert_eq!(consumer.index(), sequence % 16);
            assert_eq!(consumer.consume(event.with_cycle(!cycle)), Ok(None));
            assert_eq!(
                consumer.consume(event),
                Ok(Some(Event::Port { port: 1, code: 1 }))
            );
        }
    }

    #[test]
    fn link_chain_follows_preceding_trb_not_submission_length() {
        for chain in [0, 1 << 4] {
            for batch_size in [1, 2] {
                let mut r = ProducerRing::new(1, 0x10000, 16, RingKind::Transfer).unwrap();
                let mut trb = Trb::normal(0x20000, 8).unwrap();
                let first = r.push(&[trb; 14]).unwrap();
                r.retire(first, r.completion_pointer(first).unwrap())
                    .unwrap();
                trb.control |= chain;
                r.push(&[trb; 2][..batch_size]).unwrap();
                assert_eq!(r.entries()[15].control & (1 << 4), chain);
                assert!(r.entries()[15].cycle());
            }
        }
    }

    #[test]
    fn invalid_events_and_foreign_retirement_leave_state_unchanged() {
        let mut c = EventConsumer::new(16).unwrap();
        for trb in [
            Trb {
                parameter: 3,
                status: 1 << 24,
                control: (33 << 10) | 1,
            },
            Trb {
                parameter: 0x1000,
                status: 1 << 24,
                control: (32 << 10) | 1,
            },
            Trb {
                parameter: 0,
                status: 1 << 24,
                control: (34 << 10) | 1,
            },
            Trb {
                parameter: 0,
                status: 0,
                control: (6 << 10) | 1,
            },
        ] {
            assert!(c.consume(trb).is_err());
            assert_eq!(c.index(), 0);
            assert!(c.cycle());
        }
        let mut a = ProducerRing::new(1, 0x10000, 16, RingKind::Transfer).unwrap();
        let mut b = ProducerRing::new(2, 0x10000, 16, RingKind::Transfer).unwrap();
        let trb = Trb::normal(0x20000, 8).unwrap();
        let t = a.push(&[trb]).unwrap();
        b.push(&[trb]).unwrap();
        assert_eq!(b.retire(t, 0x10000), Err(Error::Stale));
        assert_eq!(b.used(), 1);
        let second = a.push(&[trb]).unwrap();
        assert_eq!(a.retire(second, 0x10010), Err(Error::Stale));
        assert_eq!(a.used(), 2);
    }

    #[test]
    fn reconnect_generation_rejects_stale_and_duplicate_completions() {
        // #190: a completion left from before a disconnect names the same EP0 page
        // as the reconnected device's ring, but its ticket is of the old generation.
        let trb = Trb::normal(0x20000, 8).unwrap();
        let mut old = ProducerRing::new(2, 0x10000, 16, RingKind::Transfer).unwrap();
        let stale = old.push(&[trb]).unwrap();
        let pointer = old.completion_pointer(stale).unwrap();
        let mut new = ProducerRing::new(3, 0x10000, 16, RingKind::Transfer).unwrap();
        let live = new.push(&[trb]).unwrap();
        assert_eq!(new.completion_pointer(live), Ok(pointer));
        assert_eq!(new.completion_pointer(stale), Err(Error::Stale));
        assert_eq!(new.retire(stale, pointer), Err(Error::Stale));
        assert_eq!(new.used(), 1);
        new.retire(live, pointer).unwrap();
        // A duplicate of the completion just consumed retires nothing.
        assert_eq!(new.retire(live, pointer), Err(Error::Stale));
        let next = new.push(&[trb]).unwrap();
        assert_eq!(new.retire(next, pointer), Err(Error::Stale));
        assert_eq!(new.used(), 1);
        // A full backlog of unsupported events never advances the consumer.
        let mut c = EventConsumer::new(16).unwrap();
        let notification = Trb {
            parameter: 0,
            status: 1 << 24,
            control: (38 << 10) | 1,
        };
        for _ in 0..32 {
            assert_eq!(c.consume(notification), Err(Error::Unsupported));
        }
        assert_eq!((c.index(), c.cycle()), (0, true));
    }
}
