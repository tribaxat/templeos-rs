//! The heap: block pools of 512-byte pages and the heap controls that tasks allocate from.
//! Ported from Kernel/Mem/BlkPool.HC, MemPag.HC, MAllocFree.HC and HeapCtrl.HC.
//!
//! The original disables interrupts while a pool or heap is locked. This module does not
//! touch the interrupt flag, so it runs on the host; the kernel wraps each call.
//! Left out: the heap-debug lists (`_CFG_HEAP_DBG`, off in the original build) and the debug
//! fill of `sys_heap_init_flag`. The heap log hook that Adam installs is the kernel's: it
//! calls it for its own `MAlloc` and `Free`, and [`log`] queues klib's blocks for it.
use crate::hc::*;
use crate::que::{lbtr, lbts, que_init, que_ins, que_rem};
use core::mem::{offset_of, size_of};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};

pub mod log;

const PAG_BITS: i64 = MEM_PAG_BITS;
const BLK: i64 = size_of::<CMemBlk>() as i64;
/// `CMemUsed.start`: the bytes in front of every allocation.
const USED: i64 = size_of::<CMemUsed>() as i64;
/// The last entry of `CBlkPool.free_pag_hash2`.
const LAST_HASH2: usize = 64 - MEM_PAG_BITS as usize - 1;

/// Spins until the lock bit of a pool or heap control is ours (`while (LBts(...)) PAUSE`).
unsafe fn lock(flags: *mut i64) {
    // SAFETY: the caller passes the `locked_flags` member of a live pool or heap control.
    while unsafe { lbts(flags, 0) } {
        core::hint::spin_loop();
    }
}

/// `BlkPoolAdd` (BlkPool.HC:1): gives `pags` pages at `m` to the pool.
///
/// # Safety
/// `bp` is an initialised pool; the pages at `m` are writable and owned by nobody else.
pub unsafe fn blk_pool_add(bp: *mut CBlkPool, m: *mut CMemBlk, pags: i64) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        lock(&raw mut (*bp).locked_flags);
        (*m).next = (*bp).mem_free_lst;
        (*m).pags = pags as u32;
        (*m).mb_signature = MBS_UNUSED_SIGNATURE_VAL as u32;
        (*bp).alloced_u8s += pags << PAG_BITS;
        (*bp).mem_free_lst = m;
        lbtr(&raw mut (*bp).locked_flags, 0);
    }
}

/// `BlkPoolInit` (BlkPool.HC:18): makes the `pags` pages at `bp` into a pool whose control
/// structure sits at their start.
///
/// # Safety
/// The pages at `bp` are writable and owned by nobody else, and hold more than a `CBlkPool`.
pub unsafe fn blk_pool_init(bp: *mut CBlkPool, pags: i64) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        bp.write_bytes(0, 1);
        let m = (bp as usize + size_of::<CBlkPool>()).next_multiple_of(MEM_PAG_SIZE as usize);
        let num = (bp as i64 + (pags << PAG_BITS) - m as i64) >> PAG_BITS;
        (*bp).alloced_u8s = (pags - num) << PAG_BITS; // compensate before `num` is added
        blk_pool_add(bp, m as *mut CMemBlk, num);
    }
}

/// `sys_code_bp` as the pool of a heap control whose `bp` is null (`MemPag.HC:20,87`).
/// Null until the kernel sets it, then fixed for the life of the system.
static SYS_CODE_BP: AtomicPtr<CBlkPool> = AtomicPtr::new(null_mut());

/// Sets the pool that a null `bp` stands for. The kernel calls it once, before any heap use,
/// with a pool that lives as long as the system; it is never changed afterwards, so a block
/// is always freed to the pool it came from.
pub fn set_sys_code_bp(bp: *mut CBlkPool) {
    SYS_CODE_BP.store(bp, Ordering::Relaxed);
}

/// `if (!bp) bp=sys_code_bp;` (`MemPag.HC:20,87`). The heap control's own `bp` stays null.
fn pool(bp: *mut CBlkPool) -> *mut CBlkPool {
    if bp.is_null() {
        SYS_CODE_BP.load(Ordering::Relaxed)
    } else {
        bp
    }
}

/// `MemPagAlloc` (MemPag.HC:11): takes at least `pags` pages from the pool, or from
/// `sys_code_bp` when `bp` is null. Null when the pool has none, or when `bp` is null and no
/// `sys_code_bp` was set.
///
/// # Safety
/// `bp` is null or an initialised pool.
pub unsafe fn mem_pag_alloc(mut pags: i64, bp: *mut CBlkPool) -> *mut CMemBlk {
    let bp = pool(bp);
    if bp.is_null() {
        return null_mut();
    }
    // SAFETY: the pool's lists hold only blocks that were given to it.
    unsafe {
        lock(&raw mut (*bp).locked_flags);
        let mut i;
        let res = 'found: {
            if pags < MEM_FREE_PAG_HASH_SIZE {
                let res = (*bp).free_pag_hash[pags as usize];
                if !res.is_null() {
                    (*bp).free_pag_hash[pags as usize] = (*res).next;
                    break 'found res;
                }
                i = MEM_FREE_PAG_HASH_SIZE.ilog2() as usize + 1;
            } else {
                // A little more than a power of two, so a power-of-two request with its
                // overhead does not round up to the next one.
                pags -= MEM_EXTRA_HASH2_PAGS;
                i = (pags as u64).ilog2() as usize + 1;
                if i > LAST_HASH2 {
                    break 'found null_mut(); // the original reads past the table here
                }
                pags = (1 << i) + MEM_EXTRA_HASH2_PAGS;
                let res = (*bp).free_pag_hash2[i];
                if !res.is_null() {
                    (*bp).free_pag_hash2[i] = (*res).next;
                    break 'found res;
                }
            }
            // `mem_free_lst` stands in for the `next` of a block in front of the list.
            let mut m = &raw mut (*bp).mem_free_lst as *mut CMemBlk;
            loop {
                let mut res = (*m).next;
                if res.is_null() {
                    // No luck; look for a freed block of a larger size and return all of it.
                    while i < LAST_HASH2 {
                        i += 1;
                        let res = (*bp).free_pag_hash2[i];
                        if !res.is_null() {
                            (*bp).free_pag_hash2[i] = (*res).next;
                            break 'found res;
                        }
                    }
                    break 'found null_mut();
                }
                let have = (*res).pags as i64;
                if have < pags {
                    m = res;
                } else if have == pags {
                    (*m).next = (*res).next;
                    break 'found res;
                } else {
                    (*res).pags = (have - pags) as u32; // the top of the block is taken
                    res = res.byte_add(((have - pags) << PAG_BITS) as usize);
                    (*res).pags = pags as u32;
                    break 'found res;
                }
            }
        };
        if !res.is_null() {
            (*bp).used_u8s += ((*res).pags as i64) << PAG_BITS;
        }
        lbtr(&raw mut (*bp).locked_flags, 0);
        res
    }
}

/// `MemPagFree` (MemPag.HC:83): returns pages that are not linked to a heap control, to
/// `sys_code_bp` when `bp` is null.
///
/// # Safety
/// `m` is null or a block that `mem_pag_alloc` returned from `bp`; a non-null `m` with a
/// null `bp` therefore implies that `sys_code_bp` is set.
pub unsafe fn mem_pag_free(m: *mut CMemBlk, bp: *mut CBlkPool) {
    let bp = pool(bp);
    if m.is_null() || bp.is_null() {
        debug_assert!(
            m.is_null(),
            "block freed to a null pool with no sys_code_bp"
        );
        return; // a contract breach leaks the block rather than writing near address 0
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        lock(&raw mut (*bp).locked_flags);
        let pags = (*m).pags as i64;
        (*m).mb_signature = MBS_UNUSED_SIGNATURE_VAL as u32;
        (*bp).used_u8s -= pags << PAG_BITS;
        if pags < MEM_FREE_PAG_HASH_SIZE {
            (*m).next = (*bp).free_pag_hash[pags as usize];
            (*bp).free_pag_hash[pags as usize] = m;
        } else {
            let i = ((pags - MEM_EXTRA_HASH2_PAGS) as u64).ilog2() as usize;
            (*m).next = (*bp).free_pag_hash2[i];
            (*bp).free_pag_hash2[i] = m;
        }
        lbtr(&raw mut (*bp).locked_flags, 0);
    }
}

/// `MemPagTaskAlloc` (MemPag.HC:114): pages linked to a heap control, which must be locked.
unsafe fn mem_pag_task_alloc(pags: i64, hc: *mut CHeapCtrl) -> *mut CMemBlk {
    // SAFETY: `malloc` passes a locked, initialised heap control.
    unsafe {
        let res = mem_pag_alloc(pags, (*hc).bp);
        if res.is_null() {
            return res;
        }
        que_ins(res, (*hc).last_mem_blk);
        (*res).mb_signature = MBS_USED_SIGNATURE_VAL as u32;
        (*hc).alloced_u8s += ((*res).pags as i64) << PAG_BITS;
        // Tidy the free list into the heap hash, because a long free list is slow.
        let mut threshold = MEM_HEAP_HASH_SIZE >> 4;
        loop {
            let mut cnt = 0;
            let mut link = &raw mut (*hc).malloc_free_lst;
            while !(*link).is_null() {
                let uum = *link;
                let size = (*uum).size;
                if size < threshold {
                    *link = (*uum).next;
                    let bucket =
                        (&raw mut (*hc).heap_hash as *mut *mut CMemUnused).byte_add(size as usize);
                    (*uum).next = *bucket;
                    *bucket = uum;
                } else {
                    cnt += 1;
                    link = uum as *mut *mut CMemUnused; // `next` is the first member
                }
            }
            threshold <<= 1;
            if cnt <= 8 || threshold > MEM_HEAP_HASH_SIZE {
                return res;
            }
        }
    }
}

/// `MemPagTaskFree` (MemPag.HC:153). False for a block without the used signature, where
/// the original panics with "Bad Free".
unsafe fn mem_pag_task_free(m: *mut CMemBlk, hc: *mut CHeapCtrl) -> bool {
    // SAFETY: the callers pass a block from the heap control's queue.
    unsafe {
        if (*m).mb_signature != MBS_USED_SIGNATURE_VAL as u32 {
            return false;
        }
        que_rem(m);
        (*hc).alloced_u8s -= ((*m).pags as i64) << PAG_BITS;
        mem_pag_free(m, (*hc).bp);
        true
    }
}

/// `HeapCtrlInit` (HeapCtrl.HC:1) for a heap control the caller has allocated and zeroed.
///
/// # Safety
/// `hc` points to a zeroed, writable `CHeapCtrl`; `bp` is an initialised pool, or null for
/// `sys_code_bp` (see `set_sys_code_bp`).
pub unsafe fn heap_ctrl_init(hc: *mut CHeapCtrl, task: *mut CTask, bp: *mut CBlkPool) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        (*hc).hc_signature = HEAP_CTRL_SIGNATURE_VAL as u32;
        (*hc).mem_task = task;
        (*hc).bp = bp;
        que_init(&raw mut (*hc).next_mem_blk);
        (*hc).last_mergable = null_mut();
        let um = (&raw mut (*hc).next_um).byte_sub(offset_of!(CMemUsed, next)) as *mut CMemUsed;
        (*hc).next_um = um;
        (*hc).last_um = um;
    }
}

/// `HeapCtrlDel` (HeapCtrl.HC:15): returns every block of the heap to its pool and frees
/// the control itself, which came from another heap.
///
/// # Safety
/// `hc` is null or an initialised heap control that `malloc` allocated; nothing uses its
/// memory afterwards.
pub unsafe fn heap_ctrl_del(hc: *mut CHeapCtrl) {
    if hc.is_null() {
        return;
    }
    if log::pending() {
        log::purge(hc);
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        lock(&raw mut (*hc).locked_flags);
        let head = &raw mut (*hc).next_mem_blk as *mut CMemBlk;
        let mut m = (*hc).next_mem_blk;
        while m != head {
            let next = (*m).next;
            mem_pag_task_free(m, hc);
            m = next;
        }
        lbtr(&raw mut (*hc).locked_flags, 0);
        free(hc as *mut u8);
    }
}

/// `MAlloc` (MAllocFree.HC:4): `size` bytes from a heap control. Null when memory is out,
/// where the original throws `'OutMem'`.
///
/// # Safety
/// `hc` is an initialised heap control.
pub unsafe fn malloc(size: i64, hc: *mut CHeapCtrl) -> *mut u8 {
    // SAFETY: the heap's lists hold only chunks inside blocks that belong to it.
    unsafe {
        // The size with its header, rounded up to 8 bytes; compared unsigned as the original does.
        let mut size = (size.wrapping_add(USED + 7) & !7) as u64;
        if size < USED as u64 {
            size = USED as u64;
        }
        lock(&raw mut (*hc).locked_flags);
        let (chunk, size) = 'found: {
            if size >= MEM_HEAP_HASH_SIZE as u64 {
                // A big allocation gets blocks of its own.
                let pags = (size.wrapping_add((BLK + MEM_PAG_SIZE - 1) as u64) >> PAG_BITS) as i64;
                let m = mem_pag_task_alloc(pags, hc);
                if m.is_null() {
                    break 'found (null_mut(), 0);
                }
                let bytes = (((*m).pags as i64) << PAG_BITS) - BLK;
                break 'found (m.byte_add(BLK as usize) as *mut CMemUnused, bytes);
            }
            let size = size as i64;
            let bucket = (&raw mut (*hc).heap_hash as *mut *mut CMemUnused).byte_add(size as usize);
            if !(*bucket).is_null() {
                let chunk = *bucket;
                *bucket = (*chunk).next;
                break 'found (chunk, size);
            }
            // A little allocation is cut off a chunk of the free list.
            let mut link = &raw mut (*hc).malloc_free_lst;
            loop {
                let mut chunk = *link;
                if chunk.is_null() {
                    let m = mem_pag_task_alloc((size + 16 * MEM_PAG_SIZE - 1) >> PAG_BITS, hc);
                    if m.is_null() {
                        break 'found (null_mut(), 0);
                    }
                    let bytes = ((*m).pags as i64) << PAG_BITS;
                    // A block right below the last one joins it. These are never freed singly.
                    let last = (*hc).last_mergable;
                    if last == m.byte_add(bytes as usize) {
                        (*m).pags += (*last).pags;
                        que_rem(last);
                    }
                    (*hc).last_mergable = m;
                    chunk = m.byte_add(BLK as usize) as *mut CMemUnused;
                    (*chunk).next = (*hc).malloc_free_lst;
                    (*chunk).size = bytes - BLK;
                    (*hc).malloc_free_lst = chunk;
                } else if (*chunk).size < size {
                    link = chunk as *mut *mut CMemUnused; // `next` is the first member
                    continue;
                } else if (*chunk).size == size {
                    *link = (*chunk).next;
                    break 'found (chunk, size);
                }
                // Take from the top of the chunk, if what stays can hold its header.
                let rest = (*chunk).size - size;
                if rest >= size_of::<CMemUnused>() as i64 {
                    (*chunk).size = rest;
                    break 'found (chunk.byte_add(rest as usize), size);
                }
                link = chunk as *mut *mut CMemUnused;
            }
        };
        if !chunk.is_null() {
            (*hc).used_u8s += size;
        }
        lbtr(&raw mut (*hc).locked_flags, 0);
        if chunk.is_null() {
            return null_mut();
        }
        let used = chunk as *mut CMemUsed;
        (*used).size = size;
        (*used).hc = hc;
        used.byte_add(USED as usize) as *mut u8
    }
}

/// `CAlloc` (MAllocFree.HC:395): `malloc` and zero.
///
/// # Safety
/// As for [`malloc`].
pub unsafe fn calloc(size: i64, hc: *mut CHeapCtrl) -> *mut u8 {
    // SAFETY: a non-null result has `size` writable bytes.
    unsafe {
        let res = malloc(size, hc);
        if !res.is_null() {
            res.write_bytes(0, size as usize);
        }
        res
    }
}

/// `StrNew` (MAllocFree.HC:446): a copy of `st` with a zero behind it. Null when memory
/// is out.
///
/// # Safety
/// As for [`malloc`].
pub unsafe fn str_new(st: &[u8], hc: *mut CHeapCtrl) -> *mut u8 {
    // SAFETY: a non-null result has `st.len() + 1` writable bytes.
    unsafe {
        let res = malloc(st.len() as i64 + 1, hc);
        if !res.is_null() {
            res.copy_from_nonoverlapping(st.as_ptr(), st.len());
            res.add(st.len()).write(0);
        }
        res
    }
}

/// The `CMemUsed` in front of an allocation. An aligned allocation has a negative size in
/// front of it: the offset back to the real one (MAllocFree.HC:257-261).
unsafe fn used(addr: *mut u8) -> *mut CMemUsed {
    // SAFETY: the callers pass a live allocation, which has 16 bytes of header.
    unsafe {
        let size = (addr as *mut i64).sub(1).read_unaligned();
        let addr = if size < 0 {
            addr.offset(size as isize)
        } else {
            addr
        };
        addr.byte_sub(USED as usize) as *mut CMemUsed
    }
}

/// `Free` (MAllocFree.HC:223). False when `addr` has no heap control behind it, where the
/// original panics with "Bad Free".
///
/// # Safety
/// `addr` is null or a live allocation of `malloc` or `malloc_aligned`.
pub unsafe fn free(addr: *mut u8) -> bool {
    if addr.is_null() {
        return true;
    }
    if log::pending() {
        log::forget(addr);
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        let chunk = used(addr);
        let hc = (*chunk).hc;
        if (*hc).hc_signature != HEAP_CTRL_SIGNATURE_VAL as u32 {
            return false;
        }
        let size = (*chunk).size;
        (*hc).used_u8s -= size;
        lock(&raw mut (*hc).locked_flags);
        let ok = if size < MEM_HEAP_HASH_SIZE {
            let chunk = chunk as *mut CMemUnused; // the size stays where it is
            let bucket = (&raw mut (*hc).heap_hash as *mut *mut CMemUnused).byte_add(size as usize);
            (*chunk).next = *bucket;
            *bucket = chunk;
            true
        } else {
            mem_pag_task_free(chunk.byte_sub(BLK as usize) as *mut CMemBlk, hc)
        };
        lbtr(&raw mut (*hc).locked_flags, 0);
        ok
    }
}

/// `MSize2` (MAllocFree.HC:352): the size of an allocation with its header.
///
/// # Safety
/// `addr` is null or a live allocation.
pub unsafe fn msize2(addr: *mut u8) -> i64 {
    if addr.is_null() {
        return 0;
    }
    // SAFETY: guaranteed by the caller.
    unsafe { (*used(addr)).size }
}

/// `MSize` (MAllocFree.HC:336): the usable size of an allocation. For an aligned one this
/// counts from the start of the real allocation, as in the original.
///
/// # Safety
/// `addr` is null or a live allocation.
pub unsafe fn msize(addr: *mut u8) -> i64 {
    if addr.is_null() {
        return 0;
    }
    // SAFETY: guaranteed by the caller.
    unsafe { msize2(addr) - USED }
}

/// The `MSize` of a fresh `malloc(size)` that gets the block its size asks for: the
/// rounding of `malloc` and `mem_pag_alloc` without an allocation. A larger freed block
/// found instead only gives more. `None` for a negative size or one no block can hold.
pub fn msize_for(size: i64) -> Option<i64> {
    if size < 0 {
        return None;
    }
    let size = (size.checked_add(USED + 7)? & !7).max(USED);
    if size < MEM_HEAP_HASH_SIZE {
        return Some(size - USED);
    }
    let mut pags = size.checked_add(BLK + MEM_PAG_SIZE - 1)? >> PAG_BITS;
    if pags >= MEM_FREE_PAG_HASH_SIZE {
        let i = ((pags - MEM_EXTRA_HASH2_PAGS) as u64).ilog2() as usize + 1;
        if i > LAST_HASH2 {
            return None;
        }
        pags = (1 << i) + MEM_EXTRA_HASH2_PAGS;
    }
    pags.checked_mul(MEM_PAG_SIZE)?.checked_sub(BLK + USED)
}

/// `MHeapCtrl` (MAllocFree.HC:367): the heap control an allocation came from.
///
/// # Safety
/// `addr` is null or a live allocation.
pub unsafe fn mheap_ctrl(addr: *mut u8) -> *mut CHeapCtrl {
    if addr.is_null() {
        return null_mut();
    }
    // SAFETY: guaranteed by the caller.
    unsafe { (*used(addr)).hc }
}

/// `MAllocAligned` (MAllocFree.HC:423): `alignment` is a power of two.
///
/// # Safety
/// As for [`malloc`].
pub unsafe fn malloc_aligned(
    size: i64,
    alignment: i64,
    hc: *mut CHeapCtrl,
    misalignment: i64,
) -> *mut u8 {
    let mask = alignment - 1;
    // SAFETY: the result lies inside the allocation, at least 8 bytes after its start.
    unsafe {
        let ptr = malloc(size + mask + 8 + misalignment, hc);
        if ptr.is_null() {
            return ptr;
        }
        let res = (((ptr as i64 + 8 + mask) & !mask) + misalignment) as *mut u8;
        (res as *mut i64)
            .sub(1)
            .write_unaligned(ptr as i64 - res as i64);
        res
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    /// A pool over `pags` pages of host memory and a heap control on it.
    pub(crate) fn heap(pags: usize) -> (Vec<u64>, *mut CBlkPool, *mut CHeapCtrl) {
        let mut ram = vec![0u64; pags * 64];
        let mut hc = vec![0u64; size_of::<CHeapCtrl>() / 8];
        let (bp, hcp) = (
            ram.as_mut_ptr() as *mut CBlkPool,
            hc.as_mut_ptr() as *mut CHeapCtrl,
        );
        core::mem::forget(hc);
        // SAFETY: `ram` is owned by the caller for the life of the pool; the control is leaked.
        unsafe {
            blk_pool_init(bp, pags as i64);
            heap_ctrl_init(hcp, null_mut(), bp);
        }
        (ram, bp, hcp)
    }

    fn blocks(hc: *mut CHeapCtrl) -> usize {
        let mut n = 0;
        // SAFETY: the heap control's block queue is well formed.
        unsafe {
            let head = &raw mut (*hc).next_mem_blk as *mut CMemBlk;
            let mut m = (*hc).next_mem_blk;
            while m != head {
                n += 1;
                m = (*m).next;
            }
        }
        n
    }

    /// `tests/ref/Heap.txt` is what `tools/scripts/probes/HeapRef.HC` printed on the
    /// reference machine: for each size the `MSize`, the `MSize2` and, for an allocation
    /// with blocks of its own, their page count.
    #[test]
    fn sizes_match_reference_machine() {
        let (_ram, _bp, hc) = heap(40000);
        let mut lines = 0;
        for line in include_str!("../tests/ref/Heap.txt").lines() {
            let f: Vec<i64> = line
                .split_whitespace()
                .skip(1)
                .map(|x| x.parse().unwrap())
                .collect();
            // SAFETY: the heap is live and every result is checked before use.
            unsafe {
                if line.starts_with("size ") {
                    let p = malloc(f[0], hc);
                    assert!(!p.is_null());
                    let pags = if msize2(p) >= MEM_HEAP_HASH_SIZE {
                        (*(p.byte_sub((USED + BLK) as usize) as *mut CMemBlk)).pags as i64
                    } else {
                        0
                    };
                    assert_eq!([msize(p), msize2(p), pags], f[1..], "{line}");
                    assert_eq!(msize_for(f[0]), Some(msize(p)), "{line}");
                    assert!(mheap_ctrl(p) == hc);
                    assert!(free(p));
                    assert!(malloc(f[0], hc) == p, "a freed chunk is reused: {line}");
                    assert!(free(p));
                } else if line.starts_with("aligned ") {
                    let p = malloc_aligned(f[0], f[1], hc, f[2]);
                    assert_eq!(
                        [p as i64 & (f[1] - 1), msize(p), msize2(p)],
                        f[3..],
                        "{line}"
                    );
                    assert!(free(p));
                }
            }
            lines += 1;
        }
        assert_eq!(lines, 31);
    }

    /// `Demo/StkGrow.HC`'s two exact grows: the `stk_size` that `TaskStkNew` gave them on
    /// the reference machine (`target/issue13-stkgrow-unmodified-code-span`).
    #[test]
    fn msize_for_matches_stkgrow_spans() {
        let base = offset_of!(CTaskStk, stk_base) as i64;
        for (req, span) in [(33_556_480, 67_109_824), (67_110_912, 134_218_688)] {
            assert_eq!(msize_for(req + base).map(|m| m - base), Some(span));
        }
        assert_eq!(msize_for(-1), None);
        assert_eq!(msize_for(i64::MAX), None);
        // The last bucket's bytes do not fit in an i64.
        assert_eq!(msize_for((1 << 62) + 1024), None);
    }

    #[test]
    fn pages_come_back_and_blocks_merge() {
        let (_ram, bp, hc) = heap(4096);
        // SAFETY: the heap is live; pointers are used only while allocated.
        unsafe {
            let before = (*bp).used_u8s;
            let big = malloc(100_000, hc);
            assert!((*bp).used_u8s > before + 100_000);
            assert!(free(big));
            assert_eq!(((*bp).used_u8s, (*hc).used_u8s), (before, 0));
            assert_eq!(blocks(hc), 0);

            // Little allocations fill several 16-page blocks, which lie one below the other
            // and so count as one.
            let small: Vec<*mut u8> = (0..300).map(|i| malloc(100 + i % 7, hc)).collect();
            assert!(small.iter().all(|p| !p.is_null()));
            assert!((*hc).alloced_u8s > 2 * 16 * MEM_PAG_SIZE);
            assert_eq!(blocks(hc), 1);
            for (i, &p) in small.iter().enumerate() {
                p.write_bytes(i as u8, 100);
            }
            for (i, &p) in small.iter().enumerate() {
                assert_eq!((*p, *p.add(99)), (i as u8, i as u8));
                assert!(free(p));
            }
            assert_eq!({ (*hc).used_u8s }, 0);
        }
    }

    #[test]
    fn out_of_memory_and_heap_ctrl_del() {
        let (_ram, bp, hc) = heap(600);
        // SAFETY: as above.
        unsafe {
            assert!(malloc(10_000_000, hc).is_null());
            assert!(malloc(i64::MAX, hc).is_null());
            assert_eq!({ (*hc).locked_flags }, 0);
            let before = (*bp).used_u8s;
            let hc2 = calloc(size_of::<CHeapCtrl>() as i64, hc) as *mut CHeapCtrl;
            let used = (*bp).used_u8s;
            heap_ctrl_init(hc2, null_mut(), bp);
            assert!(!malloc(50, hc2).is_null() && !malloc(5000, hc2).is_null());
            assert_eq!(blocks(hc2), 2);
            heap_ctrl_del(hc2);
            assert_eq!({ (*bp).used_u8s }, before); // the control went back too
            assert_eq!(used - before, 3 * MEM_PAG_SIZE); // the control was a big allocation
            // An address whose header names no heap control is refused.
            let not_hc = vec![0u64; size_of::<CHeapCtrl>() / 8];
            let mut fake = [not_hc.as_ptr() as u64, 64, 0];
            assert!(!free(fake.as_mut_ptr().add(2) as *mut u8));
        }
    }
}
