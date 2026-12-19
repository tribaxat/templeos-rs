//! Who holds the AD22 device grant (#642, docs/AD22-Driver-Agent.md): one holder at a time,
//! the generation its handle carries, and the DMA buffers it holds with their user and device
//! addresses. `R` is the kernel's page reservation of a buffer. No memory or device is touched
//! here; the kernel stops the device and revokes the mappings between `revoke` and `finish`.
use crate::sys::{E_BADHANDLE, E_EXIST, E_INVAL, E_LIMIT, E_NOENT};

/// The user window of a grant: the BAR at its start, buffers from `WINDOW + BAR_MAX` up. PML4
/// entry 3, apart from the image, the stack and the `map_anon` window.
pub const WINDOW: u64 = 0x0000_0180_0000_0000;
/// Bytes of BAR the window holds at most.
pub const BAR_MAX: u64 = 1 << 20;
/// Buffers and pages one grant holds at most.
pub const BUFS: usize = 8;
pub const PAGES: u64 = 32;
const PAGE: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holder {
    pub slot: usize,
    pub pid: u32,
}

/// A buffer: where the holder sees it, where the device sees it, its size and reservation.
pub struct Buf<R> {
    pub va: u64,
    pub iova: u64,
    pub pages: u64,
    pub region: R,
}

/// Why a grant was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No IOMMU enforces the device's domain, or the device is not admitted.
    Isolation(&'static str),
    /// Another process holds it.
    Held(Holder),
    /// A teardown is in progress, or failed and quarantined the device for the boot.
    Unavailable,
}

impl Refusal {
    pub fn code(self) -> i64 {
        match self {
            Refusal::Isolation(_) | Refusal::Unavailable => E_NOENT,
            Refusal::Held(_) => E_EXIST,
        }
    }
}

/// Whether a process may ask for a grant: it holds `GRANT_DEVICE` and is not confined.
/// `process_grant` already refuses a confined target; this repeats it at the grant, since a
/// confined holder of the right would reach outside its workspace.
pub fn may_ask(right: bool, confined: bool) -> Result<(), i64> {
    if right && !confined {
        Ok(())
    } else {
        Err(crate::sys::E_RIGHTS)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    Held(Holder),
    Revoking,
    Poisoned,
}

/// What `revoke` returns: the holder and every buffer it held.
pub type Revoked<R> = (Holder, [Option<Buf<R>>; BUFS]);

pub struct Grant<R> {
    /// The token of the current or next grant; never reused once it would wrap.
    generation: u32,
    state: State,
    bufs: [Option<Buf<R>>; BUFS],
}

impl<R> Default for Grant<R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R> Grant<R> {
    /// The grant of the function whose requester ID is 0. HD Audio's grant uses it today.
    pub const fn new() -> Self {
        Self::for_function(0)
    }

    /// The grant of the bus-0 function with requester ID `sid`: its tokens carry `sid` in
    /// the high 16 bits, so no two functions' tokens are equal (#759).
    pub const fn for_function(sid: u16) -> Self {
        Grant {
            generation: (sid as u32) << 16 | 1,
            state: State::Idle,
            bufs: [const { None }; BUFS],
        }
    }

    /// Grants the device to `h` when `isolation` holds, and returns the token its handle names.
    pub fn grant(
        &mut self,
        h: Holder,
        isolation: Result<(), &'static str>,
    ) -> Result<u32, Refusal> {
        match self.state {
            State::Held(o) => return Err(Refusal::Held(o)),
            State::Revoking | State::Poisoned => return Err(Refusal::Unavailable),
            State::Idle => {}
        }
        isolation.map_err(Refusal::Isolation)?;
        self.state = State::Held(h);
        Ok(self.generation)
    }

    /// The holder `token` names; `E_BADHANDLE` for a stale or revoked token.
    pub fn holder(&self, token: u32) -> Result<Holder, i64> {
        match self.state {
            State::Held(h) if token == self.generation => Ok(h),
            _ => Err(E_BADHANDLE),
        }
    }

    /// The current token and holder, if held.
    pub fn current(&self) -> Option<(u32, Holder)> {
        match self.state {
            State::Held(h) => Some((self.generation, h)),
            _ => None,
        }
    }

    /// The user address a new buffer of `pages` pages gets; checked before anything is
    /// allocated or mapped.
    pub fn next_va(&self, token: u32, pages: u64) -> Result<u64, i64> {
        self.holder(token)?;
        let used: u64 = self.bufs.iter().flatten().map(|b| b.pages).sum();
        if pages == 0 {
            return Err(E_INVAL);
        }
        if pages > PAGES - used || self.bufs.iter().all(Option::is_some) {
            return Err(E_LIMIT);
        }
        Ok(WINDOW + BAR_MAX + used * PAGE)
    }

    /// The first buffer of the grant `token` names, while it is held.
    pub fn first(&self, token: u32) -> Option<&Buf<R>> {
        self.holder(token).ok()?;
        self.bufs.iter().flatten().next()
    }

    /// Records a buffer `next_va` admitted; gives it back on a stale token or a full table.
    pub fn add(&mut self, token: u32, buf: Buf<R>) -> Result<(), (i64, Buf<R>)> {
        match self.next_va(token, buf.pages) {
            Ok(va) if va == buf.va => {}
            Ok(_) => return Err((E_INVAL, buf)),
            Err(e) => return Err((e, buf)),
        }
        match self.bufs.iter_mut().find(|b| b.is_none()) {
            Some(slot) => {
                *slot = Some(buf);
                Ok(())
            }
            None => Err((E_LIMIT, buf)),
        }
    }

    /// Starts the teardown of the grant `token` names: no call can use it any more. Returns
    /// the holder and every buffer; the caller stops the device, revokes their mappings, then
    /// calls `finish` before it frees or quarantines them.
    pub fn revoke(&mut self, token: u32) -> Result<Revoked<R>, i64> {
        let h = self.holder(token)?;
        self.state = State::Revoking;
        Ok((
            h,
            core::mem::replace(&mut self.bufs, [const { None }; BUFS]),
        ))
    }

    /// Ends a teardown: the device can be granted again with a new token after a proven stop,
    /// and never again after a failed one.
    pub fn finish(&mut self, stopped: bool) {
        if self.state != State::Revoking {
            return;
        }
        // The low 16 bits count grants; at their wrap the token would leave the function's range.
        let next = self.generation.checked_add(1).filter(|g| g & 0xffff != 0);
        self.state = match (stopped, next) {
            (true, Some(g)) => {
                self.generation = g;
                State::Idle
            }
            _ => State::Poisoned,
        };
    }

    pub fn poisoned(&self) -> bool {
        self.state == State::Poisoned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Holder = Holder { slot: 1, pid: 7 };
    const B: Holder = Holder { slot: 2, pid: 8 };

    fn buf(g: &Grant<u32>, t: u32, pages: u64, region: u32) -> Buf<u32> {
        let va = g.next_va(t, pages).unwrap();
        Buf {
            va,
            iova: 0x10_0000 + u64::from(region) * 4096,
            pages,
            region,
        }
    }

    #[test]
    fn who_may_ask() {
        use crate::sys::E_RIGHTS;
        assert_eq!(may_ask(true, false), Ok(()));
        assert_eq!(may_ask(false, false), Err(E_RIGHTS));
        assert_eq!(may_ask(true, true), Err(E_RIGHTS));
        assert_eq!(may_ask(false, true), Err(E_RIGHTS));
    }

    #[test]
    fn refusals() {
        let mut g = Grant::<u32>::new();
        let no = Refusal::Isolation("absent DMAR");
        assert_eq!(g.grant(A, Err("absent DMAR")), Err(no));
        assert_eq!(no.code(), E_NOENT);
        let t = g.grant(A, Ok(())).unwrap();
        // Conflicting ownership, whether isolation holds or not.
        assert_eq!(g.grant(B, Ok(())), Err(Refusal::Held(A)));
        assert_eq!(g.grant(A, Ok(())), Err(Refusal::Held(A)));
        assert_eq!(Refusal::Held(A).code(), E_EXIST);
        assert_eq!(g.holder(t), Ok(A));
        assert_eq!(g.current(), Some((t, A)));
    }

    #[test]
    fn buffer_bounds() {
        let mut g = Grant::<u32>::new();
        let t = g.grant(A, Ok(())).unwrap();
        assert_eq!(g.next_va(t, 0), Err(E_INVAL));
        assert_eq!(g.next_va(t, PAGES + 1), Err(E_LIMIT));
        assert_eq!(g.next_va(t, u64::MAX), Err(E_LIMIT));
        let first = buf(&g, t, 4, 0);
        assert_eq!(first.va, WINDOW + BAR_MAX);
        g.add(t, first).map_err(|e| e.0).unwrap();
        let second = buf(&g, t, 2, 4);
        assert_eq!(second.va, WINDOW + BAR_MAX + 4 * 4096);
        g.add(t, second).map_err(|e| e.0).unwrap();
        // A buffer whose address was not the admitted one is handed back.
        let wrong = Buf {
            va: WINDOW,
            iova: 0,
            pages: 1,
            region: 9,
        };
        assert_eq!(
            g.add(t, wrong).map_err(|e| (e.0, e.1.region)),
            Err((E_INVAL, 9))
        );
        assert_eq!(g.next_va(t, PAGES - 5), Err(E_LIMIT));
        for region in 10..16 {
            let b = buf(&g, t, 1, region);
            g.add(t, b).map_err(|e| e.0).unwrap();
        }
        assert_eq!(g.next_va(t, 1), Err(E_LIMIT)); // every slot used
    }

    #[test]
    fn stale_tokens_and_reuse() {
        let mut g = Grant::<u32>::new();
        let t = g.grant(A, Ok(())).unwrap();
        let b = buf(&g, t, 3, 5);
        g.add(t, b).map_err(|e| e.0).unwrap();
        assert_eq!(g.first(t).map(|b| b.region), Some(5));
        let (h, bufs) = g.revoke(t).unwrap();
        assert_eq!(h, A);
        assert!(g.first(t).is_none(), "a revoked grant names no buffer");
        let regions: alloc::vec::Vec<u32> = bufs.iter().flatten().map(|b| b.region).collect();
        assert_eq!(regions, [5]);
        // During the teardown nothing names or takes the device.
        assert_eq!(g.holder(t), Err(E_BADHANDLE));
        assert_eq!(g.next_va(t, 1), Err(E_BADHANDLE));
        assert_eq!(g.revoke(t).err(), Some(E_BADHANDLE));
        assert_eq!(g.grant(B, Ok(())), Err(Refusal::Unavailable));
        g.finish(true);
        // A new holder gets a new token and an empty window; the old token stays dead.
        let t2 = g.grant(B, Ok(())).unwrap();
        assert_ne!(t2, t);
        assert_eq!(g.holder(t), Err(E_BADHANDLE));
        assert_eq!(g.next_va(t2, 1), Ok(WINDOW + BAR_MAX));
        let stale = Buf {
            va: WINDOW + BAR_MAX,
            iova: 0,
            pages: 1,
            region: 1,
        };
        assert_eq!(g.add(t, stale).map_err(|e| e.0), Err(E_BADHANDLE));
        assert!(g.first(t).is_none(), "a stale token names no buffer");
        // finish outside a teardown changes nothing.
        g.finish(false);
        assert_eq!(g.holder(t2), Ok(B));
    }

    #[test]
    fn functions_are_granted_apart() {
        // One grant per function, each in its own domain (#759): ending or poisoning one
        // leaves the other's holder, token and buffers as they were.
        let (mut hda, mut other) = (
            Grant::<u32>::for_function(0x30),
            Grant::<u32>::for_function(0x40),
        );
        let a = hda.grant(A, Ok(())).unwrap();
        let b = other.grant(B, Ok(())).unwrap();
        // A token names one function's grant only.
        assert_ne!(a, b);
        assert_eq!(hda.holder(b), Err(E_BADHANDLE));
        assert_eq!(other.holder(a), Err(E_BADHANDLE));
        let ba = buf(&hda, a, 2, 1);
        hda.add(a, ba).map_err(|e| e.0).unwrap();
        let bb = buf(&other, b, 1, 7);
        other.add(b, bb).map_err(|e| e.0).unwrap();
        hda.revoke(a).unwrap();
        hda.finish(false);
        assert!(hda.poisoned() && !other.poisoned());
        assert_eq!(other.current(), Some((b, B)));
        assert_eq!(other.next_va(b, 1), Ok(WINDOW + BAR_MAX + 4096));
        // Edge case 9: grant, teardown, grant again gives a fresh token; the old one is stale.
        let (_, bufs) = other.revoke(b).unwrap();
        assert_eq!(bufs.iter().flatten().map(|b| b.region).sum::<u32>(), 7);
        other.finish(true);
        let b2 = other.grant(B, Ok(())).unwrap();
        assert_ne!(b2, b);
        assert_eq!(other.holder(b), Err(E_BADHANDLE));
    }

    #[test]
    fn failed_stop_poisons() {
        let mut g = Grant::<u32>::new();
        let t = g.grant(A, Ok(())).unwrap();
        g.revoke(t).unwrap();
        g.finish(false);
        assert!(g.poisoned());
        assert_eq!(g.grant(A, Ok(())), Err(Refusal::Unavailable));
        // A generation that would wrap is never reused either.
        let mut g = Grant::<u32> {
            generation: u32::MAX,
            ..Grant::new()
        };
        let t = g.grant(A, Ok(())).unwrap();
        g.revoke(t).unwrap();
        g.finish(true);
        assert!(g.poisoned());
        // Nor one that would carry into the next function's range.
        let mut g = Grant::<u32> {
            generation: 0x30_ffff,
            ..Grant::for_function(0x30)
        };
        let t = g.grant(A, Ok(())).unwrap();
        g.revoke(t).unwrap();
        g.finish(true);
        assert!(g.poisoned());
    }
}
