//! A heap control with a null pool takes its pages from `sys_code_bp` (`MemPag.HC:20,87`),
//! as HeapLog's `HeapCtrlInit(,,sys_data_bp)` does when there is no data pool
//! (`Adam/Opt/Utils/HeapLog.HC:90`). Its own binary: `set_sys_code_bp` is process-wide.
use core::mem::size_of;
use core::ptr::null_mut;
use klib::hc::{CBlkPool, CHeapCtrl, MEM_HEAP_HASH_SIZE};
use klib::mem::*;

/// A pool over `pags` pages of leaked host memory.
fn pool(pags: usize) -> *mut CBlkPool {
    let bp = Vec::leak(vec![0u64; pags * 64]).as_mut_ptr() as *mut CBlkPool;
    // SAFETY: the leaked pages are writable, owned by nobody else and outlive the test.
    unsafe { blk_pool_init(bp, pags as i64) };
    bp
}

fn used(bp: *mut CBlkPool) -> i64 {
    // SAFETY: an initialised pool.
    unsafe { (*bp).used_u8s }
}

#[test]
fn null_pool_heap_uses_sys_code_bp() {
    let (code, other) = (pool(512), pool(512));
    // SAFETY: each pointer is null, a pool made above, or memory those pools handed out.
    unsafe {
        // Unset: a null pool fails closed and touches nothing.
        assert!(mem_pag_alloc(1, null_mut()).is_null());
        mem_pag_free(null_mut(), null_mut());

        set_sys_code_bp(code);
        // The control itself comes from the other pool's heap, as `heap_ctrl_del` frees it.
        let outer =
            Vec::leak(vec![0u64; size_of::<CHeapCtrl>() / 8]).as_mut_ptr() as *mut CHeapCtrl;
        heap_ctrl_init(outer, null_mut(), other);
        let hc = calloc(size_of::<CHeapCtrl>() as i64, outer) as *mut CHeapCtrl;
        assert!(!hc.is_null());
        heap_ctrl_init(hc, null_mut(), null_mut());
        let (code0, other0) = (used(code), used(other));

        let small = malloc(100, hc);
        let big = malloc(4 * MEM_HEAP_HASH_SIZE, hc); // past the heap hash: blocks of its own
        assert!(!small.is_null() && !big.is_null());
        assert!((*hc).bp.is_null(), "the heap control keeps its null pool");
        assert_eq!(mheap_ctrl(small), hc);
        assert!(used(code) > code0);
        assert_eq!(used(code), code0 + (*hc).alloced_u8s);
        assert_eq!(used(other), other0, "pages came from the other pool");

        assert!(free(big));
        assert!(free(small));
        heap_ctrl_del(hc);
        assert_eq!(used(code), code0, "every page went back to sys_code_bp");
        // The control, larger than the heap hash, had a block of its own in the other pool.
        assert_eq!(
            used(other),
            0,
            "the control's block went back to its own pool"
        );

        // An explicit pool is still used as given.
        let page = mem_pag_alloc(1, other);
        assert!(!page.is_null());
        assert_eq!(used(code), code0);
        mem_pag_free(page, other);
        mem_pag_free(null_mut(), null_mut());
    }
}
