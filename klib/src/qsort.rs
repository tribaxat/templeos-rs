//! `QSortI64` and `QSort` of `Kernel/QSort.HC`, with the original's partition step for
//! step, so that elements which compare equal end up in the same order as there.
//!
//! The original walks pointers and trusts the comparison. Here the same walk uses
//! indexes into a slice, so a comparison that contradicts itself panics on a bounds
//! check where the original reads outside the array.

use alloc::vec;

/// `QSortI64` (Kernel/QSort.HC:1): sorts 8-byte values, which `cmp` gets by value.
pub fn qsort_i64(base: &mut [i64], cmp: &mut dyn FnMut(i64, i64) -> i64) {
    let num = base.len() as i64;
    if num > 1 {
        let (mut left, mut right) = (0, num - 1);
        let pivot = base[(num / 2) as usize];
        while left <= right {
            while cmp(base[left as usize], pivot) < 0 {
                left += 1;
            }
            while cmp(base[right as usize], pivot) > 0 {
                right -= 1;
            }
            if left <= right {
                base.swap(left as usize, right as usize);
                left += 1;
                right -= 1;
            }
        }
        let i = right + 1;
        if 1 < i && i < num {
            qsort_i64(&mut base[..i as usize], cmp);
        }
        let i = num - left;
        if 1 < i && i < num {
            qsort_i64(&mut base[left as usize..], cmp);
        }
    }
}

/// `QSort2b` (Kernel/QSort.HC:55). `left` and `right` are byte offsets into `base`;
/// `pivot` is the second half of the original's `tmp`.
fn qsort2b(
    base: &mut [u8],
    width: usize,
    cmp: &mut dyn FnMut(*const u8, *const u8) -> i64,
    pivot: &mut [u8],
) {
    let w = width as i64;
    let num = base.len() as i64 / w;
    let (mut left, mut right) = (0, (num - 1) * w);
    pivot.copy_from_slice(&base[(num / 2 * w) as usize..][..width]);
    while left <= right {
        while cmp(base[left as usize..][..width].as_ptr(), pivot.as_ptr()) < 0 {
            left += w;
        }
        while cmp(base[right as usize..][..width].as_ptr(), pivot.as_ptr()) > 0 {
            right -= w;
        }
        if left <= right {
            for k in 0..width {
                base.swap(left as usize + k, right as usize + k);
            }
            left += w;
            right -= w;
        }
    }
    let i = 1 + right / w;
    if 1 < i && i < num {
        qsort2b(&mut base[..(i * w) as usize], width, cmp, pivot);
    }
    let i = num - left / w;
    if 1 < i && i < num {
        qsort2b(&mut base[left as usize..], width, cmp, pivot);
    }
}

/// `QSort` (Kernel/QSort.HC:85): sorts the `base.len() / width` elements of `width`
/// bytes in `base`. `cmp` gets two pointers to `width` readable bytes; the second one
/// points to a copy of the pivot element.
///
/// The original has a second routine for `width == 8`, `QSort2a` (Kernel/QSort.HC:32),
/// which moves elements by assignment. It makes the same comparisons and the same
/// swaps as `QSort2b`, so this port has only the latter.
pub fn qsort(base: &mut [u8], width: usize, cmp: &mut dyn FnMut(*const u8, *const u8) -> i64) {
    if width != 0 && base.len() / width > 1 {
        let len = base.len() / width * width;
        qsort2b(&mut base[..len], width, cmp, &mut vec![0; width]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// Every line of `tests/ref/QSort.txt`, printed on the reference machine by
    /// `tools/scripts/probes/QSortRef.HC`, is `name(input)=sorted`. The comparisons
    /// are the probe's: both ignore the low bits of an element.
    #[test]
    fn reference() {
        let hex = |s: &str| u64::from_str_radix(s, 16).unwrap();
        let mut lines = 0;
        for line in include_str!("../tests/ref/QSort.txt").lines() {
            let (call, want) = line.split_once(")=").unwrap();
            let (name, args) = call.split_once('(').unwrap();
            if name == "QSortI64" {
                let nums = |s: &str| -> Vec<i64> {
                    s.split(',')
                        .filter(|t| !t.is_empty())
                        .map(|t| hex(t) as i64)
                        .collect()
                };
                let mut a = nums(args);
                qsort_i64(&mut a, &mut |e1, e2| (e1 >> 8) - (e2 >> 8));
                assert_eq!(a, nums(want), "{line}");
            } else {
                let bytes = |s: &str| -> Vec<u8> {
                    (0..s.len() / 2)
                        .map(|i| hex(&s[i * 2..i * 2 + 2]) as u8)
                        .collect()
                };
                let (width, data) = args.split_once(',').unwrap();
                let mut b = bytes(data);
                // SAFETY: `qsort` passes pointers to at least one readable byte.
                let mut cmp =
                    |e1: *const u8, e2: *const u8| unsafe { (*e1 >> 4) as i64 - (*e2 >> 4) as i64 };
                qsort(&mut b, hex(width) as usize, &mut cmp);
                assert_eq!(b, bytes(want), "{line}");
            }
            lines += 1;
        }
        assert_eq!(lines, 552);
    }

    #[test]
    fn partial_last_element_is_left_alone() {
        let mut b = [3, 2, 1, 0];
        // SAFETY: `qsort` passes pointers to three readable bytes.
        qsort(&mut b[..], 3, &mut |e1, e2| unsafe {
            *e1 as i64 - *e2 as i64
        });
        assert_eq!(b, [3, 2, 1, 0]);
        let mut b = [3, 2, 1, 0, 9];
        // SAFETY: `qsort` passes pointers to two readable bytes.
        qsort(&mut b[..], 2, &mut |e1, e2| unsafe {
            *e1 as i64 - *e2 as i64
        });
        assert_eq!(b, [1, 0, 3, 2, 9]);
    }
}
