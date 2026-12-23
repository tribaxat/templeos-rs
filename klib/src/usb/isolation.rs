//! Which pages of the xHCI reservation the controller may reach (#761). Changes name a slot
//! and a part of it, never an address; `layout::Layout` gives the pages the same order.
use super::Error;

pub const SLOTS: usize = 4;
pub const RINGS: usize = 7;
pub const PAGE: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pages {
    core: usize,
    slots: usize,
    live: u128,
    control: u8,
}

impl Pages {
    pub fn new(slots: usize, scratch: usize) -> Result<Self, Error> {
        if !(1..=SLOTS).contains(&slots) || scratch > 31 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            core: 4 + scratch + usize::from(scratch != 0),
            slots,
            live: 0,
            control: 0,
        })
    }

    pub fn count(self) -> usize {
        self.core + self.slots * (3 + RINGS) + 1
    }

    pub fn live(self) -> u128 {
        self.live
    }

    /// Return a proposed state. Publish it only after the IOMMU operation succeeds.
    /// Slot zero starts the controller. For a device, part 0 owns both contexts
    /// and EP0, 1..=7 own interrupt rings and 8 owns the serialized control buffer.
    /// Removing part 0 after Disable Slot cancels every part of that slot.
    pub fn change(mut self, slot: u8, part: u8, add: bool) -> Result<Self, Error> {
        if slot == 0 {
            if part != 0 || !add || self.live != 0 {
                return Err(Error::Invalid);
            }
            self.live = (1 << self.core) - 1;
            return Ok(self);
        }
        if usize::from(slot) > self.slots || self.live == 0 {
            return Err(Error::Invalid);
        }
        let i = usize::from(slot - 1);
        let contexts = 7u128 << (self.core + i * 3);
        let first = self.core + self.slots * 3 + i * RINGS;
        let bounce = 1u128 << (self.count() - 1);
        if (self.live & contexts != 0) == (part == 0 && add) {
            return Err(Error::Stale);
        }
        match part {
            0 if add => self.live |= contexts,
            0 => {
                self.live &= !(contexts | (127 << first));
                if self.control == slot {
                    self.live &= !bounce;
                    self.control = 0;
                }
            }
            1..=7 if add => {
                let ring = 1u128 << (first + usize::from(part - 1));
                if self.live & ring != 0 {
                    return Err(Error::Busy);
                }
                self.live |= ring;
            }
            8 if add && self.control == 0 => {
                self.control = slot;
                self.live |= bounce;
            }
            8 if !add && self.control == slot => {
                self.control = 0;
                self.live &= !bounce;
            }
            _ => return Err(Error::Invalid),
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_live_pages_translate() {
        let empty = Pages::new(4, 31).unwrap();
        assert_eq!(empty.count(), 77);
        assert!(empty.change(1, 0, true).is_err());
        let core = empty.change(0, 0, true).unwrap();
        assert_eq!(core.live(), (1 << 36) - 1);
        assert!(core.change(5, 0, true).is_err());
        assert!(core.change(1, 1, true).is_err());
        let a = core.change(4, 0, true).unwrap().change(4, 7, true).unwrap();
        assert_eq!(a.live() ^ core.live(), (7 << 45) | (1 << 75));
        let b = a.change(1, 0, true).unwrap().change(1, 8, true).unwrap();
        assert!(b.change(4, 8, true).is_err());
        assert!(b.change(4, 8, false).is_err());
        assert_eq!(b.live() >> 76, 1);
        assert_eq!(b.change(1, 8, false).unwrap().live() >> 76, 0);
        assert_eq!(b.change(1, 0, false).unwrap(), a);
        assert_eq!(a.change(4, 0, false).unwrap(), core);
        assert!(core.change(4, 0, false).is_err());
        assert!(Pages::new(1, 32).is_err());
    }
}
