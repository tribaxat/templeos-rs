//! Queue and bit primitives that the original compiler emits inline (`QueInit`, `QueIns`,
//! `QueRem`, `LBts`, `LBtr`; Kernel/KernelB.HH:65-72, Compiler/BackLib.HC).
use core::arch::asm;

/// The start of every queue node and queue head: `next`, then `last`.
#[repr(C, packed)]
pub struct Que {
    pub next: *mut Que,
    pub last: *mut Que,
}

/// `QueInit`: an empty queue points at itself.
///
/// # Safety
/// `head` points to 16 writable bytes.
pub unsafe fn que_init<T>(head: *mut T) {
    let head = head as *mut Que;
    // SAFETY: the caller guarantees the two pointers are writable.
    unsafe {
        (*head).next = head;
        (*head).last = head;
    }
}

/// `QueIns`: links `entry` in after `pred`.
///
/// # Safety
/// `entry` is a node not in a queue; `pred` is a node or head of a well-formed queue.
pub unsafe fn que_ins<T, U>(entry: *mut T, pred: *mut U) {
    let (entry, pred) = (entry as *mut Que, pred as *mut Que);
    // SAFETY: the caller guarantees both nodes and `pred`'s successor are valid.
    unsafe {
        let succ = (*pred).next;
        (*entry).next = succ;
        (*entry).last = pred;
        (*pred).next = entry;
        (*succ).last = entry;
    }
}

/// `QueRem`: unlinks `entry`. Its own pointers are left as they were.
///
/// # Safety
/// `entry` is linked in a well-formed queue.
pub unsafe fn que_rem<T>(entry: *mut T) {
    let entry = entry as *mut Que;
    // SAFETY: the caller guarantees the node and its neighbours are valid.
    unsafe {
        let (next, last) = ((*entry).next, (*entry).last);
        (*last).next = next;
        (*next).last = last;
    }
}

/// `LBts`: sets bit `bit` of the bit field at `field` atomically; true if it was set before.
///
/// # Safety
/// The 8 bytes that hold the bit are readable and writable.
pub unsafe fn lbts<T>(field: *mut T, bit: i64) -> bool {
    let old: u8;
    // SAFETY: the caller guarantees the memory; LOCK BTS has no alignment requirement.
    unsafe {
        asm!("lock bts qword ptr [{p}], {b}", "setc {o}", p = in(reg) field, b = in(reg) bit,
            o = out(reg_byte) old, options(nostack));
    }
    old != 0
}

/// `LBtr`: clears bit `bit` atomically; true if it was set before.
///
/// # Safety
/// As for [`lbts`].
pub unsafe fn lbtr<T>(field: *mut T, bit: i64) -> bool {
    let old: u8;
    // SAFETY: as in `lbts`.
    unsafe {
        asm!("lock btr qword ptr [{p}], {b}", "setc {o}", p = in(reg) field, b = in(reg) bit,
            o = out(reg_byte) old, options(nostack));
    }
    old != 0
}

/// `Bt`: true if bit `bit` of the bit field at `field` is set.
///
/// # Safety
/// The 8 bytes that hold the bit are readable.
pub unsafe fn bt<T>(field: *const T, bit: i64) -> bool {
    // SAFETY: the caller guarantees the memory.
    unsafe { ((field as *const u8).offset((bit >> 3) as isize).read() >> (bit & 7)) & 1 != 0 }
}

/// The FIFO functions of Kernel/KDataTypes.HC:155-323, once for `CFifoU8` and once for
/// `CFifoI64`. The original disables interrupts inside each; the kernel does that around
/// the calls. An interrupt handler changes the two indexes behind a task's back, so they
/// are read and written as volatile; the heap aligns the structure.
macro_rules! fifo {
    ($name:ident, $class:ty, $item:ty) => {
        pub mod $name {
            use crate::hc::CHeapCtrl;
            use crate::mem::log::{free, malloc};
            use core::mem::size_of;

            /// `FifoU8New`, `FifoI64New`: room for `size - 1` items; `size` is a power
            /// of two. Null when memory is out.
            ///
            /// # Safety
            /// `hc` is a live heap control.
            pub unsafe fn new(size: i64, hc: *mut CHeapCtrl) -> *mut $class {
                // SAFETY: both allocations are checked before use.
                unsafe {
                    let f = malloc(size_of::<$class>() as i64, hc) as *mut $class;
                    if f.is_null() {
                        return f;
                    }
                    (*f).buf = malloc(size * size_of::<$item>() as i64, hc).cast();
                    if (*f).buf.is_null() {
                        free(f.cast());
                        return core::ptr::null_mut();
                    }
                    ((*f).mask, (*f).in_ptr, (*f).out_ptr) = (size - 1, 0, 0);
                    f
                }
            }

            /// `FifoU8Del`, `FifoI64Del`.
            ///
            /// # Safety
            /// `f` came from [`new`].
            pub unsafe fn del(f: *mut $class) {
                // SAFETY: guaranteed by the caller.
                unsafe {
                    free((*f).buf.cast());
                    free(f.cast());
                }
            }

            /// `FifoU8Ins`, `FifoI64Ins`: false when the FIFO is full.
            ///
            /// # Safety
            /// `f` is a live FIFO.
            pub unsafe fn ins(f: *mut $class, item: $item) -> bool {
                // SAFETY: the mask keeps both indexes inside the buffer.
                unsafe {
                    let (i, o) = (&raw mut (*f).in_ptr, &raw const (*f).out_ptr);
                    let new_in = (i.read_volatile() + 1) & (*f).mask;
                    if new_in == o.read_volatile() {
                        return false;
                    }
                    (*f).buf
                        .add((i.read_volatile() & (*f).mask) as usize)
                        .write_unaligned(item);
                    i.write_volatile(new_in);
                    true
                }
            }

            /// `FifoU8Peek`, `FifoI64Peek`: the oldest item, which stays.
            ///
            /// # Safety
            /// `f` is a live FIFO.
            pub unsafe fn peek(f: *mut $class) -> Option<$item> {
                // SAFETY: as in `ins`.
                unsafe {
                    let (i, o) = (&raw const (*f).in_ptr, &raw const (*f).out_ptr);
                    (i.read_volatile() != o.read_volatile()).then(|| {
                        (*f).buf
                            .add((o.read_volatile() & (*f).mask) as usize)
                            .read_unaligned()
                    })
                }
            }

            /// `FifoU8Rem`, `FifoI64Rem`: takes the oldest item.
            ///
            /// # Safety
            /// `f` is a live FIFO.
            pub unsafe fn rem(f: *mut $class) -> Option<$item> {
                // SAFETY: as in `ins`.
                unsafe {
                    let item = peek(f)?;
                    let o = &raw mut (*f).out_ptr;
                    o.write_volatile((o.read_volatile() + 1) & (*f).mask);
                    Some(item)
                }
            }

            /// `FifoU8Flush`, `FifoI64Flush`.
            ///
            /// # Safety
            /// `f` is a live FIFO.
            pub unsafe fn flush(f: *mut $class) {
                // SAFETY: guaranteed by the caller.
                unsafe {
                    (&raw mut (*f).out_ptr).write_volatile((&raw const (*f).in_ptr).read_volatile())
                }
            }

            /// `FifoU8Cnt`, `FifoI64Cnt`.
            ///
            /// # Safety
            /// `f` is a live FIFO.
            pub unsafe fn cnt(f: *mut $class) -> i64 {
                // SAFETY: guaranteed by the caller.
                unsafe {
                    let i = (&raw const (*f).in_ptr).read_volatile();
                    let o = (&raw const (*f).out_ptr).read_volatile();
                    if o > i {
                        (*f).mask + 1 - (o - i)
                    } else {
                        i - o
                    }
                }
            }
        }
    };
}
fifo!(fifo_u8, crate::hc::CFifoU8, u8);
fifo!(fifo_i64, crate::hc::CFifoI64, i64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_and_bits() {
        let mut n = [const {
            Que {
                next: core::ptr::null_mut(),
                last: core::ptr::null_mut(),
            }
        }; 3];
        let p = n.as_mut_ptr();
        // SAFETY: the three nodes live on this stack frame for the whole test.
        unsafe {
            let (head, a, b) = (p, p.add(1), p.add(2));
            que_init(head);
            que_ins(a, head);
            que_ins(b, (*head).last); // at the end
            assert!((*head).next == a && (*a).next == b && (*b).next == head);
            assert!((*head).last == b && (*b).last == a && (*a).last == head);
            que_rem(a);
            assert!((*head).next == b && (*b).last == head);

            let mut f = [0i64; 2];
            assert!(!lbts(f.as_mut_ptr(), 3));
            assert!(lbts(f.as_mut_ptr(), 3));
            assert!(!lbts(f.as_mut_ptr(), 70)); // beyond the first word, as bit maps use it
            assert_eq!(f, [8, 64]);
            assert!(bt(f.as_ptr(), 70) && !bt(f.as_ptr(), 71));
            assert!(lbtr(f.as_mut_ptr(), 70) && !lbtr(f.as_mut_ptr(), 70));
        }
    }

    #[test]
    fn fifo() {
        let (_ram, _bp, hc) = crate::mem::tests::heap(100);
        // SAFETY: the heap outlives the FIFO.
        unsafe {
            let f = fifo_i64::new(4, hc);
            assert!(fifo_i64::rem(f).is_none());
            assert!(fifo_i64::ins(f, 1) && fifo_i64::ins(f, -2) && fifo_i64::ins(f, 3));
            assert!(!fifo_i64::ins(f, 4)); // one slot stays empty
            assert_eq!(fifo_i64::cnt(f), 3);
            assert_eq!(
                (fifo_i64::peek(f), fifo_i64::rem(f), fifo_i64::rem(f)),
                (Some(1), Some(1), Some(-2))
            );
            assert!(fifo_i64::ins(f, 5) && fifo_i64::ins(f, 6)); // wraps
            assert_eq!(fifo_i64::cnt(f), 3);
            fifo_i64::flush(f);
            assert_eq!(fifo_i64::cnt(f), 0);
            fifo_i64::del(f);
            let b = fifo_u8::new(2, hc);
            assert!(fifo_u8::ins(b, 9) && !fifo_u8::ins(b, 8));
            assert_eq!(fifo_u8::rem(b), Some(9));
            fifo_u8::del(b);
        }
    }
}
