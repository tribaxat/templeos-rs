//! A modern process's handle table (AD6, docs/AD6-Process-Contract.md "Handles"). A handle is a
//! `u64`. The low half holds the slot index in bits 0 to 5 and the owning table's tag, the
//! process id, in bits 6 to 31, so another process's value never names a slot of the caller.
//! The high half is the slot's generation, which starts at 1 and grows on every close, so a
//! closed or stale value names nothing; a slot whose generation would wrap is never filled
//! again. 0 is never a handle.
use crate::sys::{E_BADHANDLE, E_LIMIT, E_RIGHTS};

/// Handles a process may hold.
pub const MAX: usize = 64;
/// Tags a table may have: process ids below this.
pub const TAGS: u32 = 1 << 26;

/// The class of object a handle names. Which end of a channel it is, is a right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Process,
    Channel,
    /// An open file of the AD7 file service; read or write is a right.
    File,
    /// A window of the AD11 window service: drawing needs the write right, events the read.
    Window,
    /// An AD22 device grant (`device_grant`); closing it stops the device and revokes its DMA.
    Device,
}

pub const SEND: u8 = 1;
pub const RECV: u8 = 2;
pub const WAIT: u8 = 4;
pub const CANCEL: u8 = 8;
pub const READ: u8 = 16;
pub const WRITE: u8 = 32;

/// What a slot holds: the class, the rights and the kernel's index of the object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub rights: u8,
    pub obj: u32,
}

#[derive(Clone, Copy)]
struct Slot {
    /// The current or next generation; 0 when the slot is retired.
    generation: u32,
    entry: Option<Entry>,
}

pub struct Table {
    tag: u32,
    slots: [Slot; MAX],
}

impl Table {
    /// An empty table whose handles carry `tag`; `None` when `tag` is not below [`TAGS`],
    /// which would alias another table's tag.
    pub fn new(tag: u32) -> Option<Table> {
        (tag < TAGS).then_some(Table {
            tag,
            slots: [Slot {
                generation: 1,
                entry: None,
            }; MAX],
        })
    }

    fn open(s: &Slot) -> bool {
        s.entry.is_none() && s.generation != 0
    }

    /// Handles that `insert` can still create.
    pub fn free(&self) -> usize {
        self.slots.iter().filter(|s| Self::open(s)).count()
    }

    /// Puts `e` into the lowest free slot. Fails only when `free` is 0.
    pub fn insert(&mut self, e: Entry) -> Result<u64, i64> {
        let i = self.slots.iter().position(Self::open).ok_or(E_LIMIT)?;
        self.slots[i].entry = Some(e);
        Ok(u64::from(self.slots[i].generation) << 32 | u64::from(self.tag) << 6 | i as u64)
    }

    fn slot(&self, h: u64) -> Result<(usize, Entry), i64> {
        let (low, generation) = (h as u32, (h >> 32) as u32);
        let i = (low & 63) as usize;
        match self.slots[i] {
            Slot {
                generation: g,
                entry: Some(e),
            } if low >> 6 == self.tag && g == generation => Ok((i, e)),
            _ => Err(E_BADHANDLE),
        }
    }

    /// The entry `h` names, checked in the contract's order: index (with the tag), generation,
    /// class, right.
    pub fn get(&self, h: u64, kind: Kind, right: u8) -> Result<Entry, i64> {
        let (_, e) = self.slot(h)?;
        if e.kind != kind {
            Err(E_BADHANDLE)
        } else if e.rights & right == 0 {
            Err(E_RIGHTS)
        } else {
            Ok(e)
        }
    }

    /// Empties the slot `h` names and returns what it held.
    pub fn close(&mut self, h: u64) -> Result<Entry, i64> {
        let (i, e) = self.slot(h)?;
        let s = &mut self.slots[i];
        s.entry = None;
        s.generation = s.generation.checked_add(1).unwrap_or(0);
        Ok(e)
    }

    /// Empties every slot in slot order, as `close` does, for the end of a process. Lazy: a
    /// slot is emptied when the iterator reaches it, so the caller consumes the whole iterator.
    pub fn drain(&mut self) -> impl Iterator<Item = Entry> + '_ {
        self.slots.iter_mut().filter_map(|s| {
            let e = s.entry.take()?;
            s.generation = s.generation.checked_add(1).unwrap_or(0);
            Some(e)
        })
    }

    /// Handles held.
    pub fn held(&self) -> usize {
        self.slots.iter().filter(|s| s.entry.is_some()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CH: Entry = Entry {
        kind: Kind::Channel,
        rights: RECV,
        obj: 5,
    };
    const PR: Entry = Entry {
        kind: Kind::Process,
        rights: WAIT | CANCEL,
        obj: 2,
    };

    #[test]
    fn handle_checks() {
        let mut t = Table::new(3).unwrap();
        let h = t.insert(CH).unwrap();
        assert_eq!(h, 1 << 32 | 3 << 6);
        assert_eq!(t.get(h, Kind::Channel, RECV), Ok(CH));
        assert_eq!(t.get(h, Kind::Channel, SEND), Err(E_RIGHTS));
        assert_eq!(t.get(h, Kind::Process, WAIT), Err(E_BADHANDLE));
        for forged in [
            0,
            1,
            h + 1,
            h | 63,
            h ^ 1 << 40,
            u64::MAX,
            3 << 6,
            h ^ 1 << 6,
        ] {
            assert_eq!(t.get(forged, Kind::Channel, RECV), Err(E_BADHANDLE));
            assert_eq!(t.close(forged), Err(E_BADHANDLE));
        }
        // Another table's value names nothing here, even in the same slot and generation.
        let mut other = Table::new(4).unwrap();
        let theirs = other.insert(CH).unwrap();
        assert_eq!((theirs & 63, theirs >> 32), (h & 63, h >> 32));
        assert_eq!(t.get(theirs, Kind::Channel, RECV), Err(E_BADHANDLE));
        // Closed twice; stale after the slot is reused.
        assert_eq!(t.close(h), Ok(CH));
        assert_eq!(t.close(h), Err(E_BADHANDLE));
        let p = t.insert(PR).unwrap();
        assert_eq!(p & 63, h & 63);
        assert_eq!(p >> 32, 2);
        assert_eq!(t.get(h, Kind::Channel, RECV), Err(E_BADHANDLE));
        assert_eq!(t.get(p, Kind::Process, CANCEL), Ok(PR));
    }

    #[test]
    fn handle_bounds() {
        let mut t = Table::new(1).unwrap();
        let hs: [u64; MAX] = core::array::from_fn(|_| t.insert(CH).unwrap());
        assert_eq!((t.free(), t.held()), (0, MAX));
        assert_eq!(t.insert(CH), Err(E_LIMIT));
        assert_eq!(t.close(hs[9]), Ok(CH));
        assert_eq!(t.insert(PR).map(|h| h & 63), Ok(9));
        // Slot order on drain.
        let mut t = Table::new(1).unwrap();
        for obj in [3, 2, 1] {
            t.insert(Entry { obj, ..CH }).unwrap();
        }
        let got: [Option<u32>; 4] = {
            let mut d = t.drain().map(|e| e.obj);
            [d.next(), d.next(), d.next(), d.next()]
        };
        assert_eq!(got, [Some(3), Some(2), Some(1), None]);
        assert_eq!((t.free(), t.held()), (MAX, 0));
        assert!(Table::new(TAGS).is_none() && Table::new(TAGS - 1).is_some());
        // A slot whose generation would wrap is retired; the others stay usable.
        t.slots[0].generation = u32::MAX;
        let last = t.insert(CH).unwrap();
        assert_eq!(last >> 32, u64::from(u32::MAX));
        assert_eq!(t.close(last), Ok(CH));
        assert_eq!(t.free(), MAX - 1);
        assert_eq!(t.insert(CH).map(|h| h & 63), Ok(1));
    }
}
