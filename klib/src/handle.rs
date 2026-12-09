//! A modern process's handle table (AD6, docs/AD6-Process-Contract.md "Handles"). A handle is
//! a `u64`: the slot index in the low half and the slot's generation in the high half. Every
//! table draws generations from one counter the kernel owns, so a generation is never given
//! out twice: a closed, stale or forged value, and another process's value, name no live
//! handle of the caller. When the counter would wrap, no slot is filled again.
use crate::sys::{E_BADHANDLE, E_LIMIT, E_RIGHTS};

/// Handles a process may hold.
pub const MAX: usize = 64;

/// The class of object a handle names. Which end of a channel it is, is a right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Process,
    Channel,
}

pub const SEND: u8 = 1;
pub const RECV: u8 = 2;
pub const WAIT: u8 = 4;
pub const CANCEL: u8 = 8;

/// What a slot holds: the class, the rights and the kernel's index of the object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub rights: u8,
    pub obj: u32,
}

#[derive(Clone, Copy)]
struct Slot {
    generation: u32,
    entry: Option<Entry>,
}

pub struct Table {
    slots: [Slot; MAX],
}

impl Default for Table {
    fn default() -> Self {
        Table {
            slots: [Slot {
                generation: 0,
                entry: None,
            }; MAX],
        }
    }
}

impl Table {
    /// Handles still free.
    pub fn free(&self) -> usize {
        self.slots.iter().filter(|s| s.entry.is_none()).count()
    }

    /// Puts `e` into the lowest free slot under generation `*gens`, which then advances.
    /// `*gens` is the kernel's counter: it starts at 1 and 0 means it is used up.
    pub fn insert(&mut self, gens: &mut u32, e: Entry) -> Result<u64, i64> {
        let slot = self.slots.iter().position(|s| s.entry.is_none());
        let (Some(i), generation @ 1..) = (slot, *gens) else {
            return Err(E_LIMIT);
        };
        *gens = generation.wrapping_add(1);
        self.slots[i] = Slot {
            generation,
            entry: Some(e),
        };
        Ok(u64::from(generation) << 32 | i as u64)
    }

    fn slot(&self, h: u64) -> Result<(usize, Entry), i64> {
        let (i, generation) = (h as u32 as usize, (h >> 32) as u32);
        match self.slots.get(i) {
            Some(&Slot {
                generation: g,
                entry: Some(e),
            }) if g == generation => Ok((i, e)),
            _ => Err(E_BADHANDLE),
        }
    }

    /// The entry `h` names, checked in the contract's order: index, generation, class, right.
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
        self.slots[i].entry = None;
        Ok(e)
    }

    /// Empties every slot in slot order, for the end of a process.
    pub fn drain(&mut self) -> impl Iterator<Item = Entry> + '_ {
        self.slots.iter_mut().filter_map(|s| s.entry.take())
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
        let (mut t, mut gens) = (Table::default(), 1);
        let h = t.insert(&mut gens, CH).unwrap();
        assert_eq!(h, 1 << 32);
        assert_eq!(t.get(h, Kind::Channel, RECV), Ok(CH));
        assert_eq!(t.get(h, Kind::Channel, SEND), Err(E_RIGHTS));
        assert_eq!(t.get(h, Kind::Process, WAIT), Err(E_BADHANDLE));
        for forged in [0, 1, h + 1, h | 63, h ^ 1 << 40, u64::MAX, 64 | 1 << 32] {
            assert_eq!(t.get(forged, Kind::Channel, RECV), Err(E_BADHANDLE));
            assert_eq!(t.close(forged), Err(E_BADHANDLE));
        }
        // Another table's value names nothing here, even in the same slot.
        let mut other = Table::default();
        let theirs = other.insert(&mut gens, CH).unwrap();
        assert_eq!(theirs as u32, h as u32);
        assert_eq!(t.get(theirs, Kind::Channel, RECV), Err(E_BADHANDLE));
        // Closed twice; stale after the slot is reused.
        assert_eq!(t.close(h), Ok(CH));
        assert_eq!(t.close(h), Err(E_BADHANDLE));
        let p = t.insert(&mut gens, PR).unwrap();
        assert_eq!(p as u32, h as u32);
        assert_ne!(p, h);
        assert_eq!(t.get(h, Kind::Channel, RECV), Err(E_BADHANDLE));
        assert_eq!(t.get(p, Kind::Process, CANCEL), Ok(PR));
    }

    #[test]
    fn handle_bounds() {
        let (mut t, mut gens) = (Table::default(), 1);
        let hs: [u64; MAX] = core::array::from_fn(|_| t.insert(&mut gens, CH).unwrap());
        assert_eq!(t.free(), 0);
        let before = gens;
        assert_eq!(t.insert(&mut gens, CH), Err(E_LIMIT));
        assert_eq!(gens, before, "a refused insert uses no generation");
        assert_eq!(t.close(hs[9]), Ok(CH));
        assert_eq!(t.insert(&mut gens, PR).map(|h| h as u32), Ok(9));
        // Slot order on drain.
        let objs: [u32; 3] = [1, 2, 3];
        let mut t = Table::default();
        for obj in objs.into_iter().rev() {
            t.insert(&mut gens, Entry { obj, ..CH }).unwrap();
        }
        let mut got = t.drain().map(|e| e.obj);
        assert_eq!(
            [got.next(), got.next(), got.next()],
            [Some(3), Some(2), Some(1)]
        );
        assert_eq!(got.next(), None);
        drop(got);
        assert_eq!(t.free(), MAX);
        // The generation counter's last value is used once; then nothing is filled.
        let mut gens = u32::MAX;
        let last = t.insert(&mut gens, CH).unwrap();
        assert_eq!(last >> 32, u32::MAX as u64);
        assert_eq!(gens, 0);
        assert_eq!(t.insert(&mut gens, CH), Err(E_LIMIT));
        assert_eq!(t.get(last, Kind::Channel, RECV), Ok(CH));
    }
}
