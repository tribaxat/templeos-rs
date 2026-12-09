//! HeapLog events of klib's own allocations (#163). The original's `MAlloc` and `Free` call
//! Adam's `ext[EXT_HEAPLOG_MALLOC]` and `ext[EXT_HEAPLOG_FREE]` for every block
//! (`MAllocFree.HC:193-204,230-246`). Those hooks are HolyC and can throw, and klib allocates
//! with interrupts off and drive or heap locks held, so it cannot call them. While bit 0 of
//! the flag the kernel sets (`sys_semas[SEMA_HEAPLOG_ACTIVE]`) is on, the allocators of this
//! module queue what happened instead, and the kernel delivers the queue after it has left
//! those sections.
//!
//! A free is deferred too: the block stays allocated until it is delivered, so the free hook
//! still finds its header (`MHeapCtrl`), as the original's hook runs before the free. A free
//! of a block whose allocation is still queued removes both, which is what HeapLog would end
//! with. When the queue is full, an allocation goes unlogged and a free happens at once.
//! The kernel's own `MAlloc` and `Free` and Rust's allocator use the plain functions of
//! [`super`], which queue nothing.
use super::*;
use core::sync::atomic::{AtomicBool, AtomicUsize};

/// What the hooks are told, in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// A block that klib allocated.
    Malloc(*mut u8),
    /// A block that klib freed, still allocated until it is delivered.
    Free(*mut u8),
}

/// Enough for a directory listing of a few hundred entries between two deliveries.
const CAP: usize = 1024;

/// A FIFO of events. A slot set to `None` was cancelled and is skipped.
pub(crate) struct Ring {
    ev: [Option<Event>; CAP],
    head: usize,
    len: usize,
}

impl Ring {
    pub(crate) const fn new() -> Self {
        Ring {
            ev: [None; CAP],
            head: 0,
            len: 0,
        }
    }

    /// False when full.
    pub(crate) fn push(&mut self, e: Event) -> bool {
        if self.len == CAP {
            return false;
        }
        self.ev[(self.head + self.len) % CAP] = Some(e);
        self.len += 1;
        true
    }

    pub(crate) fn pop(&mut self) -> Option<Event> {
        while self.len > 0 {
            let e = self.ev[self.head].take();
            (self.head, self.len) = ((self.head + 1) % CAP, self.len - 1);
            if e.is_some() {
                return e;
            }
        }
        None
    }

    /// Cancels the queued allocation of `addr`. True if there was one.
    pub(crate) fn cancel(&mut self, addr: *mut u8) -> bool {
        (0..self.len)
            .map(|i| (self.head + i) % CAP)
            .find(|&i| self.ev[i] == Some(Event::Malloc(addr)))
            .map(|i| self.ev[i] = None)
            .is_some()
    }

    /// Queues the free of `addr`, true when deferred: false when its allocation was still
    /// queued (both are dropped) or the ring is full, and the caller frees it now.
    pub(crate) fn free(&mut self, addr: *mut u8) -> bool {
        !self.cancel(addr) && self.push(Event::Free(addr))
    }

    /// Cancels every event whose block `gone` says is gone.
    pub(crate) fn purge(&mut self, gone: impl Fn(*mut u8) -> bool) {
        for i in 0..self.len {
            let slot = &mut self.ev[(self.head + i) % CAP];
            if let Some(Event::Malloc(p) | Event::Free(p)) = *slot
                && gone(p)
            {
                *slot = None;
            }
        }
    }
}

/// The byte whose bit 0 says HeapLog is on. Null: never queue (the host, before the kernel
/// sets it).
static FLAG: AtomicPtr<u8> = AtomicPtr::new(null_mut());
static LOCK: AtomicBool = AtomicBool::new(false);
/// `RING.len`, read without the lock.
static PENDING: AtomicUsize = AtomicUsize::new(0);
static mut RING: Ring = Ring::new();

/// Points the queue at HeapLog's active flag. The kernel calls it once at start-up.
pub fn set_flag(flag: *const u8) {
    FLAG.store(flag.cast_mut(), Ordering::Release);
}

fn active() -> bool {
    let p = FLAG.load(Ordering::Acquire);
    // SAFETY: a non-null flag is the kernel's static semaphore byte; HolyC writes it at any
    // time, so it is read volatile.
    !p.is_null() && unsafe { p.read_volatile() } & 1 != 0
}

/// Runs `f` on the queue under its lock. The callers have interrupts off.
fn with<T>(f: impl FnOnce(&mut Ring) -> T) -> T {
    while LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    let ring: *mut Ring = &raw mut RING;
    // SAFETY: the lock makes this the only reference to `RING`.
    let ring = unsafe { &mut *ring };
    let r = f(ring);
    PENDING.store(ring.len, Ordering::Relaxed);
    LOCK.store(false, Ordering::Release);
    r
}

/// True when events wait for delivery.
pub fn pending() -> bool {
    PENDING.load(Ordering::Relaxed) != 0
}

/// The oldest event. The kernel calls it with interrupts off and delivers the event after.
pub fn pop() -> Option<Event> {
    if pending() { with(Ring::pop) } else { None }
}

/// [`super::free`] of `addr`: its queued allocation no longer needs delivering.
#[cold]
#[inline(never)]
pub(super) fn forget(addr: *mut u8) {
    with(|r| r.cancel(addr));
}

/// [`super::heap_ctrl_del`] of `hc`: its blocks go with it, unlogged, as the original's
/// `HeapCtrlDel` frees its pages without `Free` (`HeapCtrl.HC:15`).
#[cold]
#[inline(never)]
pub(super) fn purge(hc: *mut CHeapCtrl) {
    // SAFETY: every queued block is still allocated, so its header holds its heap control.
    with(|r| r.purge(|p| unsafe { mheap_ctrl(p) } == hc));
}

fn logged(p: *mut u8) -> *mut u8 {
    if !p.is_null() && active() {
        with(|r| r.push(Event::Malloc(p)));
    }
    p
}

/// [`super::malloc`], queued for HeapLog.
///
/// # Safety
/// As for [`super::malloc`].
pub unsafe fn malloc(size: i64, hc: *mut CHeapCtrl) -> *mut u8 {
    // SAFETY: guaranteed by the caller.
    logged(unsafe { super::malloc(size, hc) })
}

/// [`super::calloc`], queued for HeapLog.
///
/// # Safety
/// As for [`super::malloc`].
pub unsafe fn calloc(size: i64, hc: *mut CHeapCtrl) -> *mut u8 {
    // SAFETY: guaranteed by the caller.
    logged(unsafe { super::calloc(size, hc) })
}

/// [`super::str_new`], queued for HeapLog.
///
/// # Safety
/// As for [`super::malloc`].
pub unsafe fn str_new(st: &[u8], hc: *mut CHeapCtrl) -> *mut u8 {
    // SAFETY: guaranteed by the caller.
    logged(unsafe { super::str_new(st, hc) })
}

/// [`super::free`], queued for HeapLog: true when deferred, as the block's header was
/// checked only at delivery.
///
/// # Safety
/// As for [`super::free`].
pub unsafe fn free(addr: *mut u8) -> bool {
    if !addr.is_null() && active() && with(|r| r.free(addr)) {
        return true;
    }
    // SAFETY: guaranteed by the caller.
    unsafe { super::free(addr) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: usize) -> *mut u8 {
        (n * 16) as *mut u8
    }

    #[test]
    fn delivers_in_order_and_skips_cancelled() {
        let mut r = Ring::new();
        assert!(r.push(Event::Malloc(p(1))));
        assert!(r.push(Event::Malloc(p(2))));
        assert!(r.push(Event::Free(p(3))));
        assert!(r.cancel(p(2)));
        assert!(!r.cancel(p(2)), "only once");
        assert!(!r.cancel(p(3)), "a free is not cancelled");
        assert_eq!(r.pop(), Some(Event::Malloc(p(1))));
        assert_eq!(r.pop(), Some(Event::Free(p(3))));
        assert_eq!((r.pop(), r.len), (None, 0));
    }

    #[test]
    fn full_ring_refuses_and_wraps() {
        let mut r = Ring::new();
        for i in 0..CAP {
            assert!(r.push(Event::Malloc(p(i))));
        }
        assert!(!r.push(Event::Free(p(0))));
        assert_eq!(r.pop(), Some(Event::Malloc(p(0))));
        assert!(r.push(Event::Free(p(CAP))), "the freed slot is reused");
        for i in 1..CAP {
            assert_eq!(r.pop(), Some(Event::Malloc(p(i))));
        }
        assert_eq!(r.pop(), Some(Event::Free(p(CAP))));
        assert_eq!(r.pop(), None);
    }

    #[test]
    fn purge_drops_both_kinds() {
        let mut r = Ring::new();
        for i in 0..4 {
            r.push(if i % 2 == 0 {
                Event::Malloc(p(i))
            } else {
                Event::Free(p(i))
            });
        }
        r.purge(|a| a == p(1) || a == p(2));
        assert_eq!(r.pop(), Some(Event::Malloc(p(0))));
        assert_eq!(r.pop(), Some(Event::Free(p(3))));
        assert_eq!(r.pop(), None);
    }

    /// On real heaps: a free cancels a queued allocation, defers otherwise, and a deleted
    /// heap's blocks leave the queue.
    #[test]
    fn frees_and_purge_on_a_heap() {
        let (_ram, _bp, hc) = super::super::tests::heap(64);
        let (_ram2, _bp2, hc2) = super::super::tests::heap(64);
        let mut r = Ring::new();
        // SAFETY: both heaps are live; every block is freed once.
        unsafe {
            let (a, b, c) = (
                super::malloc(40, hc),
                super::malloc(8, hc),
                super::malloc(8, hc2),
            );
            for x in [a, b, c] {
                r.push(Event::Malloc(x));
            }
            assert!(!r.free(b), "cancelled with its allocation");
            assert!(super::super::free(b));
            r.purge(|x| mheap_ctrl(x) == hc2);
            assert_eq!(r.pop(), Some(Event::Malloc(a)), "{c:?} went with its heap");
            assert!(r.free(a), "delivered, so deferred");
            assert_eq!(r.pop(), Some(Event::Free(a)));
            assert_eq!(r.pop(), None);
            assert!(super::super::free(a) && super::super::free(c));
        }
    }
}
