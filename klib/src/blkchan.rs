//! The block channel between the kernel's block layer and a storage driver process (#767):
//! 32-byte messages of four little-endian words, one request in flight, a deadline per
//! request and stale answers discarded.
//!
//! - The driver's first message is a [`Hello`]: `[HELLO, blocks, sdk_blocks, blk_size |
//!   max_blocks << 32]`, what its controller offers.
//! - A request is `[seq, op | nsid << 8, lba, blocks]`; `op` is [`OP_READ`], [`OP_WRITE`]
//!   or [`OP_FLUSH`]. Data moves through the driver's bounce buffer, never through the
//!   channel, so `blocks` is at most the hello's `max_blocks`.
//! - An answer is `[seq, status, 0, 0]`, status 0 for success.
//!
//! Everything the driver sends is untrusted. A message of another length, with reserved
//! bits set, a hello out of turn or with impossible sizes, or an answer to a sequence number
//! the kernel never issued is a protocol error, after which the kernel ends the driver.
//! Sequence numbers carry the driver instance's generation in their high 32 bits, so an
//! answer from an earlier instance never completes a request of a later one: it is stale and
//! discarded. Self-contained so a driver ELF includes it with `#[path]`.

pub const MSG: usize = 32;
pub const OP_READ: u8 = 1;
pub const OP_WRITE: u8 = 2;
pub const OP_FLUSH: u8 = 3;
/// The first word of a [`Hello`].
pub const HELLO: u64 = 0x4f4c_4c45_484e_564e;
/// Answer statuses: the command failed, or the controller went offline.
pub const E_IO: u64 = 1;
pub const E_OFFLINE: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A request is already in flight.
    Busy,
    /// No blocks, or more than the driver's bounce buffer holds.
    TooLarge,
    /// The link has no serving driver: closed, or no hello yet.
    Closed,
    /// A malformed message: the driver must be ended.
    Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Req {
    Read { nsid: u8, lba: u64, blocks: u32 },
    Write { nsid: u8, lba: u64, blocks: u32 },
    Flush { nsid: u8 },
}

fn words(m: &[u8]) -> Result<[u64; 4], Error> {
    let m: &[u8; MSG] = m.try_into().map_err(|_| Error::Protocol)?;
    let mut w = [0u64; 4];
    for (w, c) in w.iter_mut().zip(m.as_chunks::<8>().0) {
        *w = u64::from_le_bytes(*c);
    }
    Ok(w)
}

fn bytes(w: [u64; 4]) -> [u8; MSG] {
    let mut m = [0u8; MSG];
    for (c, w) in m.as_chunks_mut::<8>().0.iter_mut().zip(w) {
        *c = w.to_le_bytes();
    }
    m
}

impl Req {
    pub fn blocks(&self) -> u32 {
        match *self {
            Req::Read { blocks, .. } | Req::Write { blocks, .. } => blocks,
            Req::Flush { .. } => 0,
        }
    }

    pub fn encode(&self, seq: u64) -> [u8; MSG] {
        let (op, nsid, lba, blocks) = match *self {
            Req::Read { nsid, lba, blocks } => (OP_READ, nsid, lba, blocks),
            Req::Write { nsid, lba, blocks } => (OP_WRITE, nsid, lba, blocks),
            Req::Flush { nsid } => (OP_FLUSH, nsid, 0, 0),
        };
        bytes([
            seq,
            u64::from(op) | u64::from(nsid) << 8,
            lba,
            u64::from(blocks),
        ])
    }

    /// The driver's side: a request and its sequence number.
    pub fn decode(m: &[u8]) -> Result<(u64, Req), Error> {
        let [seq, opw, lba, blocks] = words(m)?;
        let [op, nsid, rest @ ..] = opw.to_le_bytes();
        let blocks = u32::try_from(blocks).map_err(|_| Error::Protocol)?;
        if rest != [0; 6] || seq == 0 {
            return Err(Error::Protocol);
        }
        match op {
            OP_READ if blocks > 0 => Ok((seq, Req::Read { nsid, lba, blocks })),
            OP_WRITE if blocks > 0 => Ok((seq, Req::Write { nsid, lba, blocks })),
            OP_FLUSH if lba == 0 && blocks == 0 => Ok((seq, Req::Flush { nsid })),
            _ => Err(Error::Protocol),
        }
    }
}

/// The driver's side: the answer to request `seq`.
pub fn answer(seq: u64, status: u64) -> [u8; MSG] {
    bytes([seq, status, 0, 0])
}

/// What the driver's controller offers: its first message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hello {
    /// Namespace 1's blocks.
    pub blocks: u64,
    /// The SDK namespace's blocks, 0 when it is absent.
    pub sdk_blocks: u64,
    /// The block size of both namespaces: 512 or 4096.
    pub blk_size: u32,
    /// Blocks one request may move: what the bounce buffer holds.
    pub max_blocks: u32,
}

impl Hello {
    pub fn encode(&self) -> [u8; MSG] {
        let sizes = u64::from(self.blk_size) | u64::from(self.max_blocks) << 32;
        bytes([HELLO, self.blocks, self.sdk_blocks, sizes])
    }

    /// Refuses a size the block layer cannot use, or a device larger than `CBlkDev.max_blk`
    /// (an I64) can name.
    pub fn decode(m: &[u8]) -> Result<Hello, Error> {
        let [magic, blocks, sdk_blocks, sizes] = words(m)?;
        let [a, b, c, d, e, f, g, h] = sizes.to_le_bytes();
        let (blk_size, max_blocks) = (
            u32::from_le_bytes([a, b, c, d]),
            u32::from_le_bytes([e, f, g, h]),
        );
        let fits = |b: u64| i64::try_from(b).is_ok();
        if magic != HELLO
            || !matches!(blk_size, 512 | 4096)
            || blocks == 0
            || !fits(blocks)
            || !fits(sdk_blocks)
            || max_blocks == 0
        {
            return Err(Error::Protocol);
        }
        Ok(Hello {
            blocks,
            sdk_blocks,
            blk_size,
            max_blocks,
        })
    }
}

/// The end of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    /// The driver answered with this status.
    Answered(u64),
    /// The deadline passed: the driver must be ended and the request fails.
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    seq: u64,
    deadline: u64,
}

/// The kernel's side of one link to one driver instance at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Link {
    /// The driver instance; starts at 1 with the first [`Link::open`].
    instance: u32,
    next: u32,
    hello: Option<Hello>,
    pending: Option<Pending>,
}

impl Link {
    /// A new driver instance: a new generation, no hello yet. An earlier instance's request
    /// in flight is returned so the caller fails it.
    pub fn open(&mut self) -> Option<u64> {
        let lost = self.close();
        self.instance = self.instance.wrapping_add(1).max(1);
        self.next = 0;
        lost
    }

    /// The driver is gone: no request is served until the next [`Link::open`] and hello.
    /// Returns the sequence number of the request it took with it.
    pub fn close(&mut self) -> Option<u64> {
        self.hello = None;
        self.pending.take().map(|p| p.seq)
    }

    pub fn generation(&self) -> u32 {
        self.instance
    }

    pub fn hello(&self) -> Option<Hello> {
        self.hello
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Takes the driver's first message.
    pub fn greet(&mut self, m: &[u8]) -> Result<Hello, Error> {
        if self.instance == 0 || self.hello.is_some() {
            return Err(Error::Protocol);
        }
        let h = Hello::decode(m)?;
        self.hello = Some(h);
        Ok(h)
    }

    /// The message for `req`, due by `deadline` on the caller's clock.
    pub fn submit(&mut self, req: Req, now: u64, timeout: u64) -> Result<[u8; MSG], Error> {
        let h = self.hello.ok_or(Error::Closed)?;
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        let n = req.blocks();
        if n > h.max_blocks || (n == 0 && !matches!(req, Req::Flush { .. })) {
            return Err(Error::TooLarge);
        }
        self.next = self.next.checked_add(1).ok_or(Error::Closed)?;
        let seq = u64::from(self.instance) << 32 | u64::from(self.next);
        self.pending = Some(Pending {
            seq,
            deadline: now.saturating_add(timeout),
        });
        Ok(req.encode(seq))
    }

    /// Takes an answer. `Ok(Some(status))` ends the request in flight; `Ok(None)` is a stale
    /// answer from an earlier generation, discarded. An answer to a sequence number of this
    /// generation that is not in flight, or a malformed one, is a protocol error.
    pub fn take(&mut self, m: &[u8]) -> Result<Option<u64>, Error> {
        let [seq, status, a, b] = words(m)?;
        if a != 0 || b != 0 {
            return Err(Error::Protocol);
        }
        if seq >> 32 != u64::from(self.instance) {
            return if seq >> 32 < u64::from(self.instance) && seq != 0 {
                Ok(None)
            } else {
                Err(Error::Protocol)
            };
        }
        match self.pending {
            Some(p) if p.seq == seq => {
                self.pending = None;
                Ok(Some(status))
            }
            _ => Err(Error::Protocol),
        }
    }

    /// Whether the request in flight is past its deadline at `now`. It is then dropped; the
    /// caller ends the driver, and once a new instance is opened a late answer is stale.
    pub fn expired(&mut self, now: u64) -> bool {
        if self.pending.is_some_and(|p| now >= p.deadline) {
            self.pending = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: Hello = Hello {
        blocks: 2048,
        sdk_blocks: 0,
        blk_size: 512,
        max_blocks: 256,
    };

    fn served() -> Link {
        let mut l = Link::default();
        assert_eq!(l.open(), None);
        assert_eq!(l.greet(&H.encode()), Ok(H));
        l
    }

    fn read(blocks: u32) -> Req {
        Req::Read {
            nsid: 1,
            lba: 7,
            blocks,
        }
    }

    #[test]
    fn round_trip() {
        let mut l = served();
        let m = l.submit(read(8), 100, 50).unwrap();
        let (seq, r) = Req::decode(&m).unwrap();
        assert_eq!(r, read(8));
        assert_eq!(seq, 1 << 32 | 1);
        assert_eq!(l.take(&answer(seq, 0)), Ok(Some(0)));
        assert!(!l.busy());
        let w = Req::Write {
            nsid: 2,
            lba: u64::MAX,
            blocks: 1,
        };
        let m = l.submit(w, 0, 1).unwrap();
        assert_eq!(Req::decode(&m), Ok((1 << 32 | 2, w)));
        assert_eq!(l.take(&answer(1 << 32 | 2, E_IO)), Ok(Some(E_IO)));
        let f = Req::Flush { nsid: 1 };
        assert_eq!(Req::decode(&l.submit(f, 0, 1).unwrap()).unwrap().1, f);
    }

    #[test]
    fn bounds() {
        let mut l = Link::default();
        assert_eq!(l.submit(read(1), 0, 1), Err(Error::Closed));
        l.open();
        assert_eq!(l.submit(read(1), 0, 1), Err(Error::Closed));
        l.greet(&H.encode()).unwrap();
        assert_eq!(l.submit(read(257), 0, 1), Err(Error::TooLarge));
        assert_eq!(l.submit(read(0), 0, 1), Err(Error::TooLarge));
        l.submit(read(256), 0, 1).unwrap();
        // Two requests racing for the channel: the second waits for the first.
        assert_eq!(l.submit(read(1), 0, 1), Err(Error::Busy));
    }

    #[test]
    fn timeout_and_stale_answers() {
        let mut l = served();
        let m = l.submit(read(1), 10, 5).unwrap();
        let (seq, _) = Req::decode(&m).unwrap();
        assert!(!l.expired(14));
        assert!(l.expired(15));
        assert!(!l.busy());
        // The hung driver is replaced: its late answer is stale, and the new instance must
        // say hello before it serves.
        assert_eq!(l.open(), None);
        assert_eq!(l.take(&answer(seq, 0)), Ok(None));
        assert_eq!(l.submit(read(1), 20, 5), Err(Error::Closed));
        l.greet(&H.encode()).unwrap();
        let m = l.submit(read(1), 20, 5).unwrap();
        let (new, _) = Req::decode(&m).unwrap();
        assert_eq!(new, 2 << 32 | 1);
        assert_eq!(l.take(&answer(seq, 0)), Ok(None));
        assert_eq!(l.take(&answer(new, 0)), Ok(Some(0)));
    }

    #[test]
    fn crash_returns_the_request_in_flight() {
        let mut l = served();
        let (seq, _) = Req::decode(&l.submit(read(1), 0, 9).unwrap()).unwrap();
        assert_eq!(l.close(), Some(seq));
        assert_eq!(l.submit(read(1), 0, 9), Err(Error::Closed));
        assert_eq!(l.open(), None);
        let mut l = served();
        let (seq, _) = Req::decode(&l.submit(read(1), 0, 9).unwrap()).unwrap();
        assert_eq!(l.open(), Some(seq));
    }

    #[test]
    fn untrusted_messages() {
        let mut l = served();
        let (seq, _) = Req::decode(&l.submit(read(1), 0, 9).unwrap()).unwrap();
        // Wrong length, reserved words, an unissued number, a future generation.
        assert_eq!(l.take(&[0; 31]), Err(Error::Protocol));
        let mut m = answer(seq, 0);
        m[16] = 1;
        assert_eq!(l.take(&m), Err(Error::Protocol));
        assert_eq!(l.take(&answer(seq + 1, 0)), Err(Error::Protocol));
        assert_eq!(l.take(&answer(seq + (1 << 32), 0)), Err(Error::Protocol));
        assert_eq!(l.take(&answer(0, 0)), Err(Error::Protocol));
        assert!(l.busy());
        // A second hello, and a hello with impossible sizes.
        assert_eq!(l.greet(&H.encode()), Err(Error::Protocol));
        let mut l = Link::default();
        l.open();
        for bad in [
            Hello {
                blk_size: 1024,
                ..H
            },
            Hello { blocks: 0, ..H },
            Hello { max_blocks: 0, ..H },
            Hello {
                blocks: u64::MAX,
                ..H
            },
        ] {
            assert_eq!(l.greet(&bad.encode()), Err(Error::Protocol));
        }
        assert_eq!(l.greet(&answer(1, 0)), Err(Error::Protocol));
        // The driver's side refuses malformed requests too.
        let mut m = read(1).encode(1);
        m[10] = 1;
        assert_eq!(Req::decode(&m), Err(Error::Protocol));
        assert_eq!(Req::decode(&read(1).encode(0)), Err(Error::Protocol));
        assert_eq!(Req::decode(&read(0).encode(1)), Err(Error::Protocol));
        let mut m = Req::Flush { nsid: 1 }.encode(1);
        m[16] = 1;
        assert_eq!(Req::decode(&m), Err(Error::Protocol));
    }
}
