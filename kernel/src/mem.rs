//! The block pools, Adam's heap and the Rust allocator on it.
//! Original: `BlkPoolsInit` (`Kernel/Mem/BlkPool.HC:29`), which reads the BIOS memory map;
//! this reads the firmware's. The heap code itself is `klib::mem`.
use crate::boot::BootInfo;
use crate::{log, task};
use core::alloc::{GlobalAlloc, Layout};
use core::mem::{size_of, zeroed};
use core::ptr::null_mut;
use klib::hc::{
    CBlkPool, CHeapCtrl, CMemBlk, CMemRange, EXT_HEAPLOG_FREE, EXT_HEAPLOG_MALLOC, MEM_PAG_BITS,
    MRT_UNUSED, SEMA_HEAPLOG_ACTIVE,
};
use klib::mem as heap;
use klib::que::{que_init, que_ins};
use uefi::boot::MemoryType;
use uefi::mem::memory_map::MemoryMap;
use x86_64::instructions::interrupts::without_interrupts;

/// The exception of an allocation that fails.
const OUT_MEM: u64 = u64::from_le_bytes(*b"OutMem\0\0");
const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;
const NO_CODE_POOL: &str = "no memory for the code pool below 2 GB and near the kernel";

/// `sys_code_bp`: memory that 32-bit displacements reach, so compiled code lives here.
// SAFETY: all-zero bytes are a valid, empty `CBlkPool`.
pub static mut CODE_BP: CBlkPool = unsafe { zeroed() };
/// `sys_data_bp`: the memory above the code pool. Null when there is none; then data
/// comes from the code pool, as in the original.
pub static mut DATA_BP: *mut CBlkPool = null_mut();
/// Adam's code heap (`CSysFixedArea.adam_hc`).
// SAFETY: all-zero bytes are a valid `CHeapCtrl`; `init` sets it up before use.
static mut ADAM_HC: CHeapCtrl = unsafe { zeroed() };
/// Adam's data heap: `ADAM_HC` again, or a heap on the data pool.
static mut ADAM_DATA_HC: *mut CHeapCtrl = null_mut();

/// Adam's code heap and data heap.
pub fn adam_heaps() -> (*mut CHeapCtrl, *mut CHeapCtrl) {
    // SAFETY: the pointer is written once by `init`, before anything reads it.
    (&raw mut ADAM_HC, unsafe {
        (&raw const ADAM_DATA_HC).read()
    })
}

unsafe extern "C" {
    /// The start of the kernel's PE image, defined by the linker.
    static __ImageBase: u8;
}

/// The kernel's loaded image: its start and end (`SizeOfImage` of the PE header, 80 bytes
/// into the NT headers that `e_lfanew` at 0x3C points to).
pub fn image() -> (u64, u64) {
    // SAFETY: the firmware loaded the whole image, headers included.
    unsafe {
        let base = &raw const __ImageBase;
        let nt = base.add(base.add(0x3C).cast::<u32>().read_unaligned() as usize);
        let size = nt.add(80).cast::<u32>().read_unaligned();
        (base as u64, base as u64 + u64::from(size))
    }
}

/// Gives all conventional memory above 1 MB to the pools and makes Adam's heaps.
pub fn init(boot: &BootInfo) -> Result<(), &'static str> {
    // The code heap limit of `BlkPool.HC:37-42`.
    let total = boot.ram_top;
    let limit = if total <= 2 * GB {
        total
    } else if total <= 4 * GB {
        total / 4
    } else {
        2 * GB
    };
    // Code also reaches the kernel's statics with RIP-relative operands, from HolyC
    // `asm {}` blocks too (`Adam/Gr/GrAsm.HC:12`), so it stays within 2 GB of the image's
    // end. Memory below that floor goes to the data pool.
    let floor = image().1.saturating_sub(2 * GB - 16 * MB).max(MB);
    // Above the limit the code pool would stay empty and the two data ranges below would
    // overlap in `[limit, floor)`, adding that memory to the data pool twice.
    if floor >= limit {
        return Err(NO_CODE_POOL);
    }
    let pags = |lo: u64, hi: u64| ((hi - lo) >> MEM_PAG_BITS) as i64;
    let (code, hc) = (&raw mut CODE_BP, &raw mut ADAM_HC);
    // A heap control with a null pool (HeapLog's `HeapCtrlInit(,,sys_data_bp)` when there is
    // no data pool) takes pages from the code pool, the initial `sys_code_bp`. `CODE_BP` is a
    // static that is never moved, and this runs before any heap exists.
    heap::set_sys_code_bp(code);
    // SAFETY: only the address of the static is taken.
    heap::log::set_flag(unsafe {
        (&raw const task::SYS_SEMAS[SEMA_HEAPLOG_ACTIVE as usize][0]).cast()
    });
    let mut data: *mut CBlkPool = null_mut();
    for d in boot
        .map
        .entries()
        .filter(|d| d.ty == MemoryType::CONVENTIONAL)
    {
        // `boot` checked that the descriptor is page aligned and does not wrap.
        let (lo, hi) = (d.phys_start.max(MB), d.phys_start + d.page_count * 4096);
        // A map that offers the same memory twice would make the heap give it out twice.
        let end = |e: &uefi::mem::memory_map::MemoryDescriptor| e.phys_start + e.page_count * 4096;
        let conventional = boot
            .map
            .entries()
            .filter(|e| e.ty == MemoryType::CONVENTIONAL);
        if conventional
            .filter(|e| e.phys_start < hi && d.phys_start < end(e))
            .count()
            != 1
        {
            return Err("memory map descriptors overlap");
        }
        // SAFETY: conventional memory above 1 MB belongs to nobody: the image, the stack and
        // the memory map have other types, and `paging` took its tables out of the map.
        // The identity map covers all of it.
        unsafe {
            let (clo, chi) = (lo.max(floor), hi.min(limit));
            if clo < chi {
                heap::blk_pool_add(code, clo as *mut CMemBlk, pags(clo, chi));
            }
            for (lo, hi) in [(lo, hi.min(floor)), (lo.max(limit), hi)] {
                if lo < hi && data.is_null() && hi - lo >= MB {
                    data = lo as *mut CBlkPool;
                    heap::blk_pool_init(data, pags(lo, hi));
                } else if lo < hi && !data.is_null() {
                    heap::blk_pool_add(data, lo as *mut CMemBlk, pags(lo, hi));
                }
            }
        }
    }
    // SAFETY: runs once on the boot core with interrupts off; the pools were set up above.
    unsafe {
        if (*code).alloced_u8s == 0 {
            return Err(NO_CODE_POOL);
        }
        heap::heap_ctrl_init(hc, null_mut(), code); // `task::init` names the task
        let mut data_hc = hc;
        if !data.is_null() {
            data_hc = heap::calloc(size_of::<CHeapCtrl>() as i64, hc).cast();
            if data_hc.is_null() {
                return Err("no memory for the data heap");
            }
            heap::heap_ctrl_init(data_hc, null_mut(), data);
        }
        (&raw mut DATA_BP).write(data);
        (&raw mut ADAM_DATA_HC).write(data_hc);
        let data_mb = if data.is_null() {
            0
        } else {
            (*data).alloced_u8s >> 20
        };
        log!(
            "heap: code pool {} MB, data pool {} MB",
            { (*code).alloced_u8s } >> 20,
            data_mb
        );
    }
    mem32_dev_init(adam_heaps().1); // AMAlloc: Adam's data heap
    Ok(())
}

/// Built with KERNEL_TRACE set, logs where the kernel was loaded and how much of the code
/// pool is in use, so that low-memory runs show their headroom (docs/G8-Lowmem.md).
pub fn log_use() {
    if option_env!("KERNEL_TRACE").is_some() {
        let (lo, hi) = image();
        // SAFETY: only reads two counters of the pool `init` set up; a torn value only skews the log.
        let code = &raw const CODE_BP;
        let (used, all) = unsafe { ((*code).used_u8s, (*code).alloced_u8s) };
        log!(
            "heap use: image {lo:#x}..{hi:#x}, code pool {} of {} KB",
            used >> 10,
            all >> 10
        );
    }
}

/// Bytes in use in Adam's data heap, which Rust's allocator uses.
pub fn heap_used() -> i64 {
    // SAFETY: `init` set the heap up; one flow reads the counter in the modern profile.
    unsafe { (*adam_heaps().1).used_u8s }
}

/// `Mem32DevInit` (`Kernel/Mem/MemPhysical.HC:30`): the list of 32-bit device memory that
/// `MemBIOSRep` walks (`Adam/DevInfo.HC:183`), with the one unused range the original
/// starts with. The original then adds the BIOS E820 ranges; this kernel has no E820 table
/// (`MEM_E820` reads as empty), so the loop over them adds nothing.
fn mem32_dev_init(hc: *mut CHeapCtrl) {
    let r: *mut CMemRange = calloc(size_of::<CMemRange>() as i64, hc).cast();
    // SAFETY: runs once on the boot core before any task; `r` is a fresh zeroed range and
    // `head` is the list head inside the `dev` global.
    unsafe {
        let head = &raw mut crate::cpu::DEV.mem32_head;
        que_init(head);
        (*r).r#type = MRT_UNUSED as u32;
        (*r).base = 0xE000_0000 as *mut u8;
        (*r).size = 0x1000_0000;
        que_ins(r, head); // the list is empty: after the head is at its end
    }
}

/// Throws `'OutMem'` for a null pointer, as the original's allocator does
/// (`MAllocFree.HC:19`).
pub fn must<T>(p: *mut T) -> *mut T {
    if p.is_null() {
        task::throw(OUT_MEM);
    }
    p
}

/// While `SEMA_HEAPLOG_ACTIVE` is set, calls the HeapLog hook in `ext[slot]`, if any, with
/// the `MAlloc` block under `addr` (`MAllocFree.HC:193-204,230-246`). The hook can throw;
/// a Rust caller that holds a `Vec` or `String` then leaks it (I13-BND1, #13).
// Out of line and cold: `CallStkGrow` allocates with under 0x800 bytes of stack left, so the
// frames of `malloc` and `free` must not grow (test_jobs.HC `grow:`).
#[cold]
#[inline(never)]
fn heaplog(slot: i64, addr: *mut u8) {
    // SAFETY: `SYS_SEMAS` and `ext` are kernel statics; HolyC may rewrite them at any time,
    // so both are read once, volatile. `ext` points at `EXT_EXTS_NUM` slots unless HolyC
    // repoints it, as the original reads `[SYS_EXTERN_TABLE]`. Adam installs `HeapLogMAlloc`
    // and `HeapLogFree`, each `U0 f(U8 *addr)`.
    unsafe {
        let semas = &raw const task::SYS_SEMAS[SEMA_HEAPLOG_ACTIVE as usize][0];
        if semas.read_volatile() & 1 == 0 {
            return;
        }
        let fp = crate::api::ext.add(slot as usize).read_volatile() as u64;
        if fp != 0 {
            task::call(fp, &[aligned_base(addr) as i64]);
        }
    }
}

/// `res` after the HeapLog allocation hook has seen it.
#[cold]
#[inline(never)]
fn heaplog_after_malloc(res: *mut u8) -> *mut u8 {
    heaplog(EXT_HEAPLOG_MALLOC, res);
    res
}

/// Lets the HeapLog free hook see `addr` before it is freed.
#[cold]
#[inline(never)]
fn heaplog_before_free(addr: *mut u8) {
    heaplog(EXT_HEAPLOG_FREE, addr);
}

/// Delivers the HeapLog events `klib::mem::log` queued for klib's blocks, oldest first: the
/// allocation hook for an allocated block, the free hook and then the free for a freed one.
/// No lock is held and interrupts are on while a hook runs. A throwing hook loses its event,
/// and a freed block then leaks, as when the original's hook throws in `Free`; the events
/// after it wait for the next delivery.
#[cold]
#[inline(never)]
fn heaplog_drain() {
    use heap::log::Event;
    while let Some(e) = without_interrupts(heap::log::pop) {
        match e {
            Event::Malloc(p) => heaplog(EXT_HEAPLOG_MALLOC, p),
            Event::Free(p) => {
                heaplog(EXT_HEAPLOG_FREE, p);
                // SAFETY: klib deferred the free of this live block to here.
                without_interrupts(|| unsafe { heap::free(p) });
            }
        }
    }
}

/// Runs a klib function that allocates, with interrupts off, then delivers its HeapLog
/// events (#163). `T` must own nothing: a hook can throw.
pub fn logged<T: Copy>(f: impl FnOnce() -> T) -> T {
    let r = without_interrupts(f);
    heaplog_deliver();
    r
}

/// Delivers the queued HeapLog events, if any; see [`logged`]. The caller holds no lock and
/// nothing owned.
pub fn heaplog_deliver() {
    if heap::log::pending() {
        heaplog_drain();
    }
}

/// `MAlloc`: never null. Out of memory throws `'OutMem'` (`MAllocFree.HC:19`).
pub fn malloc(size: i64, hc: *mut CHeapCtrl) -> *mut u8 {
    // SAFETY: the callers pass a heap control of a live task. Interrupts are off while the
    // heap is locked, as in the original.
    heaplog_after_malloc(must(without_interrupts(|| unsafe {
        heap::malloc(size, hc)
    })))
}

/// `StrNew` (`MAllocFree.HC:446`): a copy of `st` and a NUL, from the hooked [`malloc`].
pub fn str_new(st: &[u8], hc: *mut CHeapCtrl) -> *mut u8 {
    let res = malloc(st.len() as i64 + 1, hc);
    // SAFETY: `malloc` returned `st.len() + 1` writable bytes in a new block, apart from `st`.
    unsafe {
        res.copy_from_nonoverlapping(st.as_ptr(), st.len());
        res.add(st.len()).write(0);
    }
    res
}

/// `CAlloc`: as [`malloc`], zeroed.
pub fn calloc(size: i64, hc: *mut CHeapCtrl) -> *mut u8 {
    let res = malloc(size, hc);
    // SAFETY: `malloc` returned `size` writable bytes.
    unsafe { res.write_bytes(0, size as usize) };
    res
}

/// Fallible permanent startup allocation. Page alignment plus a whole-page size
/// isolates AP stacks from JIT code (I37); no task exception on allocation failure.
pub fn try_calloc(size: usize, alignment: usize) -> *mut u8 {
    let hc = adam_heaps().1;
    // SAFETY: Adam's data heap is live; startup runs on the BSP before task execution.
    without_interrupts(|| unsafe {
        let p = heap::malloc_aligned(size as i64, alignment as i64, hc, 0);
        if !p.is_null() {
            p.write_bytes(0, size);
        }
        p
    })
}

/// `MAllocAligned` (`MAllocFree.HC:466`).
pub fn malloc_aligned(size: i64, alignment: i64, hc: *mut CHeapCtrl) -> *mut u8 {
    // SAFETY: as in `malloc`.
    // The original's `MAllocAligned` logs the block `MAlloc` returned (`MAllocFree.HC:427`),
    // which `heaplog` finds through the negative offset.
    heaplog_after_malloc(must(without_interrupts(|| unsafe {
        heap::malloc_aligned(size, alignment, hc, 0)
    })))
}

/// The start of the `MAlloc` block under `addr`: an aligned block holds the negative offset
/// to it just below (`MAllocFree.HC:235-238`); a plain block holds its positive size there.
fn aligned_base(addr: *mut u8) -> *mut u8 {
    if addr.is_null() {
        return addr;
    }
    // SAFETY: a non-null pointer given to `Free` starts an allocation, so the 8 bytes below
    // are its size word or the aligned offset; the original reads them the same way.
    let off = unsafe { addr.cast::<i64>().sub(1).read_unaligned() };
    if off < 0 {
        addr.wrapping_offset(off as isize)
    } else {
        addr
    }
}

/// `Free`. A pointer that no heap gave out is a kernel bug (`MAllocFree.HC:245`).
pub fn free(addr: *mut u8) {
    heaplog_before_free(addr);
    // SAFETY: the callers pass null or a live allocation.
    if !without_interrupts(|| unsafe { heap::free(addr) }) {
        task::panic("Bad Free", addr as u64);
    }
}

/// `MSize`: the usable size of an allocation.
pub fn msize(addr: *mut u8) -> i64 {
    // SAFETY: the callers pass null or a live allocation.
    unsafe { heap::msize(addr) }
}

/// `HeapCtrlDel`.
pub fn heap_ctrl_del(hc: *mut CHeapCtrl) {
    // The original ends with a hooked `Free(hc)` (`HeapCtrl.HC:32`). The hook runs first
    // here, outside the heap lock; it reads only `hc`'s own header, which is unchanged.
    if !hc.is_null() {
        heaplog_before_free(hc.cast());
    }
    // SAFETY: the callers pass a heap control of a task that is gone.
    without_interrupts(|| unsafe { heap::heap_ctrl_del(hc) })
}

/// Rust's allocator: Adam's data heap. Rust code allocates only short-lived buffers.
struct AdamHeap;

// SAFETY: `klib::mem` returns blocks that do not overlap and stay valid until freed;
// interrupts are off around each call, so a handler cannot meet a locked heap.
// shortcut: Rust's own allocations skip the HeapLog hooks, so `HeapLog` never lists them;
// add the hooks here only if a report needs them, and never across a held `Vec`.
unsafe impl GlobalAlloc for AdamHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let (size, hc) = (layout.size() as i64, adam_heaps().1);
        if hc.is_null() {
            return null_mut();
        }
        // SAFETY: `hc` is Adam's data heap, set up by `init`.
        without_interrupts(|| unsafe {
            if layout.align() <= 8 {
                heap::malloc(size, hc)
            } else {
                heap::malloc_aligned(size, layout.align() as i64, hc, 0)
            }
        })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _: Layout) {
        // SAFETY: `ptr` came from `alloc`.
        without_interrupts(|| unsafe { heap::free(ptr) });
    }
}

#[global_allocator]
static ALLOCATOR: AdamHeap = AdamHeap;
