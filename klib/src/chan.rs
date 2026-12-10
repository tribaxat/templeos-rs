//! The kernel's channels (AD6, docs/AD6-Process-Contract.md "IPC"): one send end, one receive
//! end and a queue of copied messages. Space is reserved before the sender's bytes are copied
//! in, so a message is queued whole or not at all. Blocking and waking belong to the kernel's
//! scheduler, which asks `ready`.
use crate::sys::{E_CLOSED, E_LIMIT};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// Messages a channel queues, reservations included.
pub const MSGS: usize = 16;
/// Bytes of one message.
pub const MSG_MAX: usize = 4096;
/// Channels in the kernel.
pub const CHANNELS: usize = 256;
/// Channels one process may own.
pub const PER_OWNER: usize = 16;
/// Bytes queued or reserved in all channels together.
pub const QUEUED_MAX: usize = 4 << 20;

struct Channel {
    owner: u32,
    q: VecDeque<Vec<u8>>,
    reserved: usize,
    send_open: bool,
    recv_open: bool,
}

#[derive(Default)]
pub struct Chans {
    slots: Vec<Option<Channel>>,
    bytes: usize,
}

impl Chans {
    /// The live channel `c`. Indexes come from `create` and live until both ends are closed;
    /// a missing one behaves as closed at both ends.
    fn get(&mut self, c: u32) -> Option<&mut Channel> {
        self.slots.get_mut(c as usize)?.as_mut()
    }

    /// A new channel owned by process `owner`, both ends open.
    pub fn create(&mut self, owner: u32) -> Result<u32, i64> {
        let live = self.slots.iter().flatten();
        if live.clone().count() >= CHANNELS
            || live.filter(|c| c.owner == owner).count() >= PER_OWNER
        {
            return Err(E_LIMIT);
        }
        let ch = Some(Channel {
            owner,
            q: VecDeque::new(),
            reserved: 0,
            send_open: true,
            recv_open: true,
        });
        Ok(match self.slots.iter().position(Option::is_none) {
            Some(i) => {
                self.slots[i] = ch;
                i as u32
            }
            None => {
                self.slots.push(ch);
                self.slots.len() as u32 - 1
            }
        })
    }

    /// Whether a sender (`send`) or a receiver would stop blocking now. A receiver keeps
    /// waiting while a copy holds a reservation, since that message may still arrive.
    pub fn ready(&self, c: u32, send: bool) -> bool {
        let Some(Some(ch)) = self.slots.get(c as usize) else {
            return true;
        };
        if send {
            !ch.recv_open || ch.q.len() + ch.reserved < MSGS
        } else {
            !ch.q.is_empty() || !ch.send_open && ch.reserved == 0
        }
    }

    /// Reserves room for a `len`-byte message. `Ok(false)` when the queue is full: the
    /// sender blocks and tries again.
    pub fn reserve(&mut self, c: u32, len: usize) -> Result<bool, i64> {
        if len > MSG_MAX {
            return Err(E_LIMIT);
        }
        let bytes = self.bytes;
        let ch = self.get(c).ok_or(E_CLOSED)?;
        if !ch.recv_open {
            return Err(E_CLOSED);
        }
        if ch.q.len() + ch.reserved >= MSGS {
            return Ok(false);
        }
        if bytes + len > QUEUED_MAX {
            return Err(E_LIMIT);
        }
        ch.reserved += 1;
        self.bytes += len;
        Ok(true)
    }

    /// Gives a reservation back: the copy failed. `len` is the reserved length.
    pub fn release(&mut self, c: u32, len: usize) {
        if let Some(ch) = self.get(c) {
            ch.reserved = ch.reserved.saturating_sub(1);
            self.bytes = self.bytes.saturating_sub(len);
            self.reap(c);
        }
    }

    /// Queues `msg` on the reservation of `len` bytes. Discarded when the receive end closed
    /// meanwhile, and refused (the reservation released) when `msg` is not `len` bytes long.
    pub fn commit(&mut self, c: u32, len: usize, msg: Vec<u8>) {
        if msg.len() != len {
            return self.release(c, len);
        }
        let Some(ch) = self.get(c) else { return };
        ch.reserved = ch.reserved.saturating_sub(1);
        if ch.recv_open {
            ch.q.push_back(msg);
        } else {
            self.bytes = self.bytes.saturating_sub(msg.len());
        }
        self.reap(c);
    }

    /// The length of the next message; `None` when the queue is empty and a message may still
    /// come (the receiver blocks), `E_CLOSED` when it is empty for good.
    pub fn peek(&mut self, c: u32) -> Result<Option<usize>, i64> {
        let ch = self.get(c).ok_or(E_CLOSED)?;
        match ch.q.front() {
            Some(m) => Ok(Some(m.len())),
            None if ch.send_open || ch.reserved > 0 => Ok(None),
            None => Err(E_CLOSED),
        }
    }

    /// The next message, or an empty one when `peek` said there is none.
    pub fn pop(&mut self, c: u32) -> Vec<u8> {
        let m = self
            .get(c)
            .and_then(|ch| ch.q.pop_front())
            .unwrap_or_default();
        self.bytes = self.bytes.saturating_sub(m.len());
        m
    }

    /// Closes one end. Closing the receive end discards what is queued; the channel is freed
    /// once both ends are closed.
    pub fn close(&mut self, c: u32, send: bool) {
        let Some(ch) = self.get(c) else { return };
        if send {
            ch.send_open = false;
        } else {
            ch.recv_open = false;
            let dropped: usize = ch.q.drain(..).map(|m| m.len()).sum();
            self.bytes = self.bytes.saturating_sub(dropped);
        }
        self.reap(c);
    }

    /// Frees the channel once both ends are closed and no copy holds a reservation.
    fn reap(&mut self, c: u32) {
        if let Some(ch) = self.get(c)
            && !ch.send_open
            && !ch.recv_open
            && ch.reserved == 0
        {
            self.slots[c as usize] = None;
        }
    }

    /// Live channels and the bytes queued or reserved in them.
    pub fn counts(&self) -> (usize, usize) {
        (self.slots.iter().flatten().count(), self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn send(k: &mut Chans, c: u32, msg: &[u8]) -> Result<bool, i64> {
        let ok = k.reserve(c, msg.len())?;
        if ok {
            k.commit(c, msg.len(), msg.to_vec());
        }
        Ok(ok)
    }

    #[test]
    fn chan_order_and_bounds() {
        let mut k = Chans::default();
        let c = k.create(1).unwrap();
        assert!(!k.ready(c, false));
        assert_eq!(k.peek(c), Ok(None));
        for i in 0..MSGS as u8 {
            assert_eq!(send(&mut k, c, &[i; 3]), Ok(true));
        }
        assert!(!k.ready(c, true));
        assert_eq!(send(&mut k, c, b"x"), Ok(false));
        assert_eq!(k.counts(), (1, 3 * MSGS));
        for i in 0..MSGS as u8 {
            assert_eq!(k.peek(c), Ok(Some(3)));
            assert_eq!(k.pop(c), vec![i; 3]);
        }
        assert_eq!(k.counts(), (1, 0));
        assert_eq!(k.reserve(c, MSG_MAX + 1), Err(E_LIMIT));
        assert_eq!(send(&mut k, c, &[0; MSG_MAX]), Ok(true));
        assert_eq!(send(&mut k, c, &[]), Ok(true));
        assert_eq!(k.pop(c).len(), MSG_MAX);
        assert_eq!(k.pop(c).len(), 0);
    }

    #[test]
    fn chan_reservation() {
        let mut k = Chans::default();
        let c = k.create(1).unwrap();
        assert_eq!(k.reserve(c, 100), Ok(true));
        assert_eq!(k.counts(), (1, 100));
        k.release(c, 100); // the copy failed: nothing is queued
        assert_eq!(k.counts(), (1, 0));
        assert_eq!(k.peek(c), Ok(None));
        // The receive end closes while a copy is under way: the message is dropped.
        assert_eq!(k.reserve(c, 10), Ok(true));
        k.close(c, false);
        k.commit(c, 10, vec![1; 10]);
        assert_eq!(k.counts(), (1, 0));
        assert_eq!(k.reserve(c, 1), Err(E_CLOSED));
        assert!(k.ready(c, true));
        k.close(c, true);
        assert_eq!(k.counts(), (0, 0));
        // A closed channel's index is refused, never a panic.
        assert_eq!(k.reserve(c, 1), Err(E_CLOSED));
        assert_eq!(k.peek(c), Err(E_CLOSED));
        assert!(k.ready(c, false));
        k.close(c, true);
        k.release(c, 1);
        assert_eq!(k.pop(c), b"");
        // The sender closes during its copy: the receiver waits for the message.
        let c = k.create(1).unwrap();
        assert_eq!(k.reserve(c, 2), Ok(true));
        k.close(c, true);
        assert!(!k.ready(c, false));
        assert_eq!(k.peek(c), Ok(None));
        k.commit(c, 2, vec![7; 2]);
        assert!(k.ready(c, false));
        assert_eq!(k.pop(c), [7, 7]);
        assert_eq!(k.peek(c), Err(E_CLOSED));
        k.close(c, false);
        assert_eq!(k.counts(), (0, 0));
        // Both ends close during a copy: the commit frees the channel.
        let c = k.create(1).unwrap();
        assert_eq!(k.reserve(c, 5), Ok(true));
        k.close(c, false);
        k.close(c, true);
        assert_eq!(k.counts(), (1, 5));
        k.commit(c, 5, vec![0; 5]);
        assert_eq!(k.counts(), (0, 0));
        // A message of another length than reserved is refused.
        let c = k.create(1).unwrap();
        assert_eq!(k.reserve(c, 4), Ok(true));
        k.commit(c, 4, vec![0; 3]);
        assert_eq!(k.counts(), (1, 0));
        assert_eq!(k.peek(c), Ok(None));
        k.close(c, true);
        k.close(c, false);
        assert_eq!(k.counts(), (0, 0));
    }

    #[test]
    fn chan_close() {
        let mut k = Chans::default();
        let c = k.create(1).unwrap();
        send(&mut k, c, b"ab").unwrap();
        send(&mut k, c, b"c").unwrap();
        // The sender goes: the receiver drains, then sees E_CLOSED.
        k.close(c, true);
        assert!(k.ready(c, false));
        assert_eq!(k.pop(c), b"ab");
        assert_eq!(k.pop(c), b"c");
        assert_eq!(k.peek(c), Err(E_CLOSED));
        k.close(c, false);
        assert_eq!(k.counts(), (0, 0));
        // The receiver goes: queued messages are discarded, later sends fail.
        let c = k.create(1).unwrap();
        assert_eq!(c, 0, "the freed slot is used again");
        send(&mut k, c, b"abc").unwrap();
        k.close(c, false);
        assert_eq!(k.counts(), (1, 0));
        assert_eq!(send(&mut k, c, b"d"), Err(E_CLOSED));
    }

    #[test]
    fn chan_limits() {
        let mut k = Chans::default();
        let mine: Vec<u32> = (0..PER_OWNER).map(|_| k.create(7).unwrap()).collect();
        assert_eq!(k.create(7), Err(E_LIMIT));
        k.close(mine[3], true);
        k.close(mine[3], false);
        assert!(k.create(7).is_ok());
        let mut owner = 100;
        while k.counts().0 < CHANNELS {
            if k.create(owner).is_err() {
                owner += 1;
            }
        }
        assert_eq!(k.create(owner + 1), Err(E_LIMIT));
        // 4 MiB queued in all: 64 channels of 16 full messages.
        let mut k = Chans::default();
        let cs: Vec<u32> = (0..65).map(|i| k.create(i).unwrap()).collect();
        for &c in &cs[..64] {
            for _ in 0..MSGS {
                assert_eq!(k.reserve(c, MSG_MAX), Ok(true));
            }
        }
        assert_eq!(k.counts().1, QUEUED_MAX);
        assert_eq!(k.reserve(cs[64], 1), Err(E_LIMIT));
        assert_eq!(k.reserve(cs[64], 0), Ok(true));
    }
}
