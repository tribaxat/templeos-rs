//! The hardware-free kernel library for HolyC code: queues, FIFOs, hash tables, maths,
//! dates and sorting (Kernel/KDataTypes.HC, KHashA.HC, KHashB.HC, KMathA.HC, KMathB.HC,
//! KDate.HC, QSort.HC), on `klib`.
use super::{Free, MAlloc, heap, lto, s};
use crate::{cpu, mem, task};
use core::ptr::null_mut;
use klib::hc::*;
use klib::que::{fifo_i64, fifo_u8, que_init, que_ins, que_rem};
use x86_64::instructions::interrupts::without_interrupts;

// Queues and vectors (KDataTypes.HC)

pub fn LinkedLstCnt(mut lst: *mut *mut u8) -> i64 {
    let mut res = 0;
    while !lst.is_null() {
        res += 1;
        // SAFETY: each node starts with the address of the next one.
        lst = unsafe { lst.read_unaligned() }.cast();
    }
    res
}

pub fn LinkedLstDel(mut lst: *mut *mut u8) {
    while !lst.is_null() {
        // SAFETY: as in `LinkedLstCnt`; each node is an allocation.
        let next = unsafe { lst.read_unaligned() }.cast();
        Free(lst.cast());
        lst = next;
    }
}

pub fn QueCnt(head: *mut CQue) -> i64 {
    let mut res = 0;
    // SAFETY: a well-formed queue.
    unsafe {
        let mut q = (*head).next;
        while q != head {
            res += 1;
            q = (*q).next;
        }
    }
    res
}

pub fn QueDel(head: *mut CQue, querem: bool) {
    // SAFETY: a well-formed queue of allocations.
    unsafe {
        let mut q = (*head).next;
        while q != head {
            let next = (*q).next;
            if querem {
                que_rem(q);
            }
            Free(q.cast());
            q = next;
        }
    }
}

pub fn QueVectU8New(min_idx: i64) -> *mut CQueVectU8 {
    let res = MAlloc(size_of::<CQueVectU8>() as i64, null_mut()) as *mut CQueVectU8;
    // SAFETY: a fresh allocation of that class.
    unsafe {
        que_init(res);
        (*res).total_cnt = 0;
        (*res).node_cnt = 0;
        (*res).min_idx = min_idx;
    }
    res
}

pub fn QueVectU8Put(v: *mut CQueVectU8, mut idx: i64, ch: u8) {
    // SAFETY: `v` is a vector made by `QueVectU8New`; indexes stay inside each node.
    unsafe {
        idx -= (*v).min_idx;
        if idx < 0 {
            return;
        }
        let mut tmpv = v;
        if idx < (*v).total_cnt {
            loop {
                idx -= (*tmpv).node_cnt;
                if idx < 0 {
                    (*tmpv).body[(idx + (*tmpv).node_cnt) as usize] = ch;
                    return;
                }
                tmpv = (*tmpv).next;
                if tmpv == v {
                    break;
                }
            }
        } else {
            idx -= (*v).total_cnt;
        }
        loop {
            tmpv = (*v).last;
            if (*tmpv).node_cnt >= QUE_VECT_U8_CNT {
                tmpv = MAlloc(size_of::<CQueVectU8>() as i64, null_mut()).cast();
                (*tmpv).node_cnt = 0;
                que_ins(tmpv, (*v).last);
            }
            let at = (*tmpv).node_cnt as usize;
            (*tmpv).node_cnt += 1;
            (*v).total_cnt += 1;
            if idx != 0 {
                idx -= 1;
                (*tmpv).body[at] = 0;
            } else {
                (*tmpv).body[at] = ch;
                break;
            }
        }
    }
}

pub fn QueVectU8Del(v: *mut CQueVectU8) {
    if !v.is_null() {
        QueDel(v.cast(), false);
        Free(v.cast());
    }
}

pub fn QueVectU8Get(v: *mut CQueVectU8, mut idx: i64) -> i64 {
    // SAFETY: as in `QueVectU8Put`.
    unsafe {
        idx -= (*v).min_idx;
        if !(0..(*v).total_cnt).contains(&idx) {
            return 0;
        }
        let mut tmpv = v;
        loop {
            idx -= (*tmpv).node_cnt;
            if idx < 0 {
                return (*tmpv).body[(idx + (*tmpv).node_cnt) as usize].into();
            }
            tmpv = (*tmpv).next;
            if tmpv == v {
                return 0;
            }
        }
    }
}

// FIFOs. SAFETY of each block: the caller passes a FIFO made by the matching `New`.

pub fn FifoU8New(size: i64, mem_task: *mut CTask) -> *mut CFifoU8 {
    let hc = heap(mem_task);
    mem::must(without_interrupts(|| unsafe { fifo_u8::new(size, hc) }))
}

pub fn FifoU8Del(f: *mut CFifoU8) {
    without_interrupts(|| unsafe { fifo_u8::del(f) })
}

pub fn FifoU8Ins(f: *mut CFifoU8, b: u8) -> bool {
    unsafe { fifo_u8::ins(f, b) }
}

pub fn FifoU8Rem(f: *mut CFifoU8, b: *mut u8) -> bool {
    match unsafe { fifo_u8::rem(f) } {
        Some(v) => {
            // SAFETY: the caller's variable.
            unsafe { b.write(v) };
            true
        }
        None => false,
    }
}

pub fn FifoU8Peek(f: *mut CFifoU8, b: *mut u8) -> bool {
    match unsafe { fifo_u8::peek(f) } {
        Some(v) => {
            // SAFETY: the caller's variable.
            unsafe { b.write(v) };
            true
        }
        None => false,
    }
}

pub fn FifoU8Flush(f: *mut CFifoU8) {
    unsafe { fifo_u8::flush(f) }
}

pub fn FifoU8Cnt(f: *mut CFifoU8) -> i64 {
    unsafe { fifo_u8::cnt(f) }
}

pub fn FifoI64New(size: i64, mem_task: *mut CTask) -> *mut CFifoI64 {
    let hc = heap(mem_task);
    mem::must(without_interrupts(|| unsafe { fifo_i64::new(size, hc) }))
}

pub fn FifoI64Del(f: *mut CFifoI64) {
    without_interrupts(|| unsafe { fifo_i64::del(f) })
}

pub fn FifoI64Ins(f: *mut CFifoI64, q: i64) -> bool {
    unsafe { fifo_i64::ins(f, q) }
}

pub fn FifoI64Rem(f: *mut CFifoI64, q: *mut i64) -> bool {
    match unsafe { fifo_i64::rem(f) } {
        Some(v) => {
            // SAFETY: the caller's variable.
            unsafe { q.write_unaligned(v) };
            true
        }
        None => false,
    }
}

pub fn FifoI64Peek(f: *mut CFifoI64, q: *mut i64) -> bool {
    match unsafe { fifo_i64::peek(f) } {
        Some(v) => {
            // SAFETY: the caller's variable.
            unsafe { q.write_unaligned(v) };
            true
        }
        None => false,
    }
}

pub fn FifoI64Flush(f: *mut CFifoI64) {
    unsafe { fifo_i64::flush(f) }
}

pub fn FifoI64Cnt(f: *mut CFifoI64) -> i64 {
    unsafe { fifo_i64::cnt(f) }
}

// Hash tables (KHashA.HC, KHashB.HC). SAFETY of each block: the caller passes tables and
// entries of the kernel's hash classes; interrupts are off while a heap is used.

pub fn HashStr(st: *mut u8) -> i64 {
    klib::hash::hash_str(s(st))
}

pub fn HashSingleTableFind(
    needle_str: *mut u8,
    haystack_table: *mut CHashTable,
    mask: i64,
    instance: i64,
) -> *mut CHash {
    unsafe { klib::hash::hash_single_table_find(s(needle_str), haystack_table, mask, instance) }
}

pub fn HashBucketFind(needle_str: *mut u8, haystack_table: *mut CHashTable) -> *mut *mut CHash {
    unsafe { klib::hash::hash_bucket_find(s(needle_str), haystack_table) }
}

pub fn HashAdd(tmph: *mut CHash, table: *mut CHashTable) {
    unsafe { klib::hash::hash_add(tmph, table) }
}

pub fn HashRemDel(tmph: *mut CHash, table: *mut CHashTable, instance: i64) -> bool {
    without_interrupts(|| unsafe { klib::hash::hash_rem_del(tmph, table, instance) })
}

pub fn HashTypeNum(tmph: *mut CHash) -> i64 {
    unsafe { klib::hash::hash_type_num(tmph) }
}

pub fn HashVal(tmph: *mut CHash) -> i64 {
    unsafe { klib::hash::hash_val(tmph) }
}

pub fn HashTableNew(size: i64, mem_task: *mut CTask) -> *mut CHashTable {
    let hc = heap(mem_task);
    mem::must(without_interrupts(|| unsafe {
        klib::hash::hash_table_new(size, hc)
    }))
}

pub fn HashDel(tmph: *mut CHashSrcSym) {
    without_interrupts(|| unsafe { klib::hash::hash_del(tmph.cast()) })
}

pub fn HashTableDel(table: *mut CHashTable) {
    crate::hc::table_gone(table);
    without_interrupts(|| unsafe { klib::hash::hash_table_del(table) })
}

pub fn HashTablePurge(table: *mut CHashTable) -> i64 {
    without_interrupts(|| unsafe { klib::hash::hash_table_purge(table) })
}

pub fn HashGenericAdd(
    name: *mut u8,
    r#type: i64,
    val: i64,
    u8_: i64,
    u16_: i64,
    task: *mut CTask,
) -> *mut CHashGeneric {
    let task = if task.is_null() { cpu::fs() } else { task };
    // SAFETY: a live task.
    let (table, hc) = unsafe { ((*task).hash_table, (*task).data_heap) };
    mem::must(without_interrupts(|| unsafe {
        klib::hash::hash_generic_add(s(name), r#type, [val, u8_, u16_], table, hc)
    }))
}

fn table_of(task: *mut CTask) -> *mut CHashTable {
    let task = if task.is_null() { cpu::fs() } else { task };
    // SAFETY: a live task.
    unsafe { (*task).hash_table }
}

pub fn FramePtr(name: *mut u8, task: *mut CTask) -> i64 {
    unsafe { klib::hash::frame_ptr(s(name), table_of(task)) }
}

pub fn FramePtrAdd(name: *mut u8, val: i64, task: *mut CTask) -> *mut CHashGeneric {
    HashGenericAdd(name, HTT_FRAME_PTR, val, 0, 0, task)
}

pub fn FramePtrSet(name: *mut u8, val: i64, task: *mut CTask) -> i64 {
    unsafe { klib::hash::frame_ptr_set(s(name), val, table_of(task)) }
}

pub fn FramePtrDel(name: *mut u8, task: *mut CTask) -> i64 {
    without_interrupts(|| unsafe { klib::hash::frame_ptr_del(s(name), table_of(task)) })
}

// Maths (KMathA.HC, KMathB.HC, KUtils.HC)

pub fn Clamp(d: f64, lo: f64, hi: f64) -> f64 {
    klib::math::clamp(d, lo, hi)
}

pub fn Min(n1: f64, n2: f64) -> f64 {
    klib::math::min(n1, n2)
}

pub fn Max(n1: f64, n2: f64) -> f64 {
    klib::math::max(n1, n2)
}

pub fn Pow(base: f64, power: f64) -> f64 {
    klib::math::pow(base, power)
}

pub fn Sqr(d: f64) -> f64 {
    klib::math::sqr(d)
}

pub fn Pow10I64(i: i64) -> f64 {
    klib::pow10_i64(i)
}

pub fn FloorI64(num: i64, to: i64) -> i64 {
    klib::floor_i64(num, to)
}

pub fn CeilI64(num: i64, to: i64) -> i64 {
    klib::math::ceil_i64(num, to)
}

pub fn RoundI64(num: i64, to: i64) -> i64 {
    klib::math::round_i64(num, to)
}

pub fn FloorU64(num: u64, to: u64) -> u64 {
    klib::math::floor_u64(num, to)
}

pub fn CeilU64(num: u64, to: u64) -> u64 {
    klib::math::ceil_u64(num, to)
}

pub fn ClampI64(num: i64, lo: i64, hi: i64) -> i64 {
    if num < lo {
        lo
    } else if num > hi {
        hi
    } else {
        num
    }
}

pub fn ClampU64(num: u64, lo: u64, hi: u64) -> u64 {
    if num < lo {
        lo
    } else if num > hi {
        hi
    } else {
        num
    }
}

/// Runs a random number function on the seed of `Fs` (KMathB.HC:77-145).
fn rand<T>(f: fn(&mut i64, Option<i64>) -> T) -> T {
    let task = cpu::fs();
    // SAFETY: `Fs` is the running task.
    unsafe {
        let mut seed = (*task).rand_seed;
        let tsc = (*task).task_flags >> TASKf_NONTIMER_RAND & 1 == 0;
        let r = f(&mut seed, tsc.then(|| core::arch::x86_64::_rdtsc() as i64));
        (*task).rand_seed = seed;
        r
    }
}

pub fn RandI16() -> i16 {
    rand(klib::math::rand_i16)
}

pub fn RandU16() -> u16 {
    rand(klib::math::rand_u16)
}

pub fn RandI32() -> i32 {
    rand(klib::math::rand_i32)
}

pub fn RandU32() -> u32 {
    rand(klib::math::rand_u32)
}

pub fn RandI64() -> i64 {
    rand(klib::math::rand_i64)
}

pub fn RandU64() -> u64 {
    rand(klib::math::rand_u64)
}

pub fn Rand() -> f64 {
    rand(klib::math::rand)
}

pub fn Seed(seed: i64, task: *mut CTask) -> i64 {
    let task = if task.is_null() { cpu::fs() } else { task };
    // SAFETY: a live task.
    unsafe {
        let (mut rs, mut flags) = ((*task).rand_seed, (*task).task_flags);
        let tsc = core::arch::x86_64::_rdtsc() as i64;
        let r = klib::math::seed(&mut rs, &mut flags, seed, tsc);
        ((*task).rand_seed, (*task).task_flags) = (rs, flags);
        r
    }
}

// SAFETY of each block below: the caller passes vectors of three F64.

pub fn D3Norm(d: *mut CD3) -> f64 {
    unsafe { klib::math::d3_norm(d) }
}

pub fn D3NormSqr(d: *mut CD3) -> f64 {
    unsafe { klib::math::d3_norm_sqr(d) }
}

pub fn D3Dist(d1: *mut CD3, d2: *mut CD3) -> f64 {
    unsafe { klib::math::d3_dist(d1, d2) }
}

pub fn D3DistSqr(d1: *mut CD3, d2: *mut CD3) -> f64 {
    unsafe { klib::math::d3_dist_sqr(d1, d2) }
}

pub fn D3Dot(d1: *mut CD3, d2: *mut CD3) -> f64 {
    unsafe { klib::math::d3_dot(d1, d2) }
}

pub fn D3Cross(prod: *mut CD3, d1: *mut CD3, d2: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_cross(prod, d1, d2) };
    prod
}

pub fn D3Add(sum: *mut CD3, d1: *mut CD3, d2: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_add(sum, d1, d2) };
    sum
}

pub fn D3Sub(diff: *mut CD3, d1: *mut CD3, d2: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_sub(diff, d1, d2) };
    diff
}

pub fn D3Mul(prod: *mut CD3, s: f64, d: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_mul(prod, s, d) };
    prod
}

pub fn D3Div(quot: *mut CD3, d: *mut CD3, s: f64) -> *mut CD3 {
    unsafe { klib::math::d3_div(quot, d, s) };
    quot
}

pub fn D3Zero(dst: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_zero(dst) };
    dst
}

pub fn D3Copy(dst: *mut CD3, src: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_copy(dst, src) };
    dst
}

pub fn D3Equ(dst: *mut CD3, x: f64, y: f64, z: f64) -> *mut CD3 {
    unsafe { klib::math::d3_equ(dst, x, y, z) };
    dst
}

pub fn D3AddEqu(sum: *mut CD3, d: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_add_equ(sum, d) };
    sum
}

pub fn D3SubEqu(diff: *mut CD3, d: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_sub_equ(diff, d) };
    diff
}

pub fn D3MulEqu(prod: *mut CD3, s: f64) -> *mut CD3 {
    unsafe { klib::math::d3_mul_equ(prod, s) };
    prod
}

pub fn D3DivEqu(quot: *mut CD3, s: f64) -> *mut CD3 {
    unsafe { klib::math::d3_div_equ(quot, s) };
    quot
}

pub fn D3Unit(d: *mut CD3) -> *mut CD3 {
    unsafe { klib::math::d3_unit(d) };
    d
}

// Bit fields (KUtils.HC:1-66)

/// Sets bit `bit` to `val` and returns what it was (`_BEQU`).
pub fn BEqu(bit_field: *mut u8, bit: i64, val: bool) -> bool {
    // SAFETY: the caller's bit field holds the bit.
    unsafe {
        let p = bit_field.offset((bit >> 3) as isize);
        let mask = 1u8 << (bit & 7);
        let old = *p & mask != 0;
        *p = if val { *p | mask } else { *p & !mask };
        old
    }
}

pub fn LBEqu(bit_field: *mut u8, bit: i64, val: bool) -> bool {
    without_interrupts(|| BEqu(bit_field, bit, val))
}

/// `size` bits, at most 32, starting at bit `bit` (`_BIT_FIELD_EXT_U32`).
pub fn BFieldExtU32(bit_field: *mut u8, bit: i64, size: i64) -> u32 {
    // SAFETY: the caller's bit field holds the bits; the original reads eight bytes too.
    let v = unsafe {
        bit_field
            .offset((bit >> 3) as isize)
            .cast::<u64>()
            .read_unaligned()
    };
    ((v >> (bit & 7)) & ((1u64 << (size & 63)) - 1)) as u32
}

pub fn BFieldOrU32(bit_field: *mut u8, bit: i64, pattern: u32) {
    // SAFETY: as in `BFieldExtU32`.
    unsafe {
        let p = bit_field.offset((bit >> 3) as isize).cast::<u64>();
        p.write_unaligned(p.read_unaligned() | u64::from(pattern) << (bit & 7));
    }
}

pub fn BCnt(d: i64) -> i64 {
    d.count_ones().into()
}

// Dates (KDate.HC)

pub fn Date2Struct(ds: *mut CDateStruct, cdt: i64) {
    // SAFETY: the caller's structure.
    unsafe { ds.write_unaligned(klib::date::date2struct(cdt)) }
}

pub fn Struct2Date(ds: *mut CDateStruct) -> i64 {
    // SAFETY: the caller's structure.
    klib::date::struct2date(&unsafe { ds.read_unaligned() })
}

pub fn Now() -> i64 {
    let (reg, is_bcd) = crate::timer::cmos_time();
    klib::date::now(reg, is_bcd, lto())
}

pub fn YearStartDate(year: i64) -> i64 {
    klib::date::year_start_date(year)
}

pub fn DayOfWeek(i: i64) -> i64 {
    klib::date::day_of_week(i)
}

pub fn FirstDayOfMon(i: i64) -> i64 {
    klib::date::first_day_of_mon(i)
}

pub fn LastDayOfMon(i: i64) -> i64 {
    klib::date::last_day_of_mon(i)
}

pub fn FirstDayOfYear(i: i64) -> i64 {
    klib::date::first_day_of_year(i)
}

pub fn LastDayOfYear(i: i64) -> i64 {
    klib::date::last_day_of_year(i)
}

// Sorting (QSort.HC). The compare function is HolyC code.

pub fn QSortI64(base: *mut i64, num: i64, fp_compare: usize) {
    // SAFETY: the caller's array of `num` values and its compare function of two I64.
    unsafe {
        let v = core::slice::from_raw_parts_mut(base, num.max(0) as usize);
        klib::qsort::qsort_i64(v, &mut |a, b| task::call(fp_compare as u64, &[a, b]));
    }
}

pub fn QSort(base: *mut u8, num: i64, width: i64, fp_compare: usize) {
    let (num, width) = (num.max(0) as usize, width.max(0) as usize);
    // SAFETY: the caller's array of `num` items of `width` bytes and its compare
    // function of two pointers.
    unsafe {
        let v = core::slice::from_raw_parts_mut(base, num * width);
        klib::qsort::qsort(v, width, &mut |a, b| {
            task::call(fp_compare as u64, &[a as i64, b as i64])
        });
    }
}

// Keyboard tables (SerialDev/Keyboard.HC)

pub fn ScanCode2Char(sc: i64) -> u8 {
    klib::kbd::scan_code2char(sc)
}

pub fn Char2ScanCode(ch: i64, sc_flags: i64) -> i64 {
    klib::kbd::char2scan_code(ch, sc_flags)
}

// Heap controls (Mem/HeapCtrl.HC)

pub fn HeapCtrlInit(hc: *mut CHeapCtrl, task: *mut CTask, bp: *mut CBlkPool) -> *mut CHeapCtrl {
    let hc = if hc.is_null() {
        super::ACAlloc(size_of::<CHeapCtrl>() as i64).cast()
    } else {
        hc
    };
    // SAFETY: `hc` is writable and `bp` is one of the system's pools.
    unsafe { klib::mem::heap_ctrl_init(hc, task, bp) };
    hc
}

pub fn HeapCtrlDel(hc: *mut CHeapCtrl) {
    mem::heap_ctrl_del(hc)
}

pub fn Call(machine_code: *mut u8) -> i64 {
    // SAFETY: the caller says this is code that takes no arguments.
    unsafe { task::call(machine_code as u64, &[]) }
}

// Symbols and defines (KHashA.HC:88, KDefine.HC). HolyC code looks in the real tables;
// the compiler is told of every define, because it expands them.

pub fn HashFind(
    needle_str: *mut u8,
    haystack_table: *mut CHashTable,
    mask: i64,
    instance: i64,
) -> *mut CHash {
    unsafe { klib::hash::hash_find(s(needle_str), haystack_table, mask, instance) }
}

fn fs_heap() -> (*mut CHashTable, *mut CHeapCtrl) {
    // SAFETY: `Fs` is the running task.
    unsafe { ((*cpu::fs()).hash_table, (*cpu::fs()).data_heap) }
}

pub fn DefineLoad(dname: *mut u8, st: *mut u8) -> *mut CHashDefineStr {
    let (table, hc) = fs_heap();
    crate::hc::define(s(dname), s(st));
    mem::must(without_interrupts(|| unsafe {
        klib::hash::define_load(s(dname), s(st), 0, table, hc)
    }))
}

pub fn DefineLstLoad(dname: *mut u8, lst: *mut u8) -> *mut CHashDefineStr {
    let (table, hc) = fs_heap();
    let l = super::lst(lst);
    crate::hc::define(s(dname), l);
    mem::must(without_interrupts(|| unsafe {
        klib::hash::define_lst_load(s(dname), l, 0, table, hc)
    }))
}

pub fn DefinePrint(dname: *mut u8, src: *mut u8, argc: i64, argv: *const i64) {
    let mut text = super::strs::format(src, argc, argv);
    text.push(0);
    DefineLoad(dname, text.as_mut_ptr());
}

/// The define entry named `dname`. A name that is not defined throws `'UndefDef'`
/// (`UndefinedDefine`, KDefine.HC:38); NULL gives NULL.
fn define_entry(dname: *mut u8) -> *mut CHashDefineStr {
    // SAFETY: the table chain of the running task.
    let h = unsafe { klib::hash::define_find(s(dname), fs_heap().0) };
    if h.is_null() && !dname.is_null() {
        super::strs::print_err(b"Undefined Define: '", s(dname), b"'.\n");
        task::throw(u64::from_le_bytes(*b"UndefDef"));
    }
    h
}

pub fn Define(dname: *mut u8) -> *mut u8 {
    let h = define_entry(dname);
    if h.is_null() {
        return null_mut();
    }
    // SAFETY: a define entry.
    unsafe { (*h).data }
}

pub fn DefineSub(sub: i64, dname: *mut u8) -> *mut u8 {
    let h = define_entry(dname);
    if h.is_null() {
        return null_mut();
    }
    // SAFETY: a define entry.
    unsafe { klib::hash::define_sub(sub, h) }
}

pub fn DefineCnt(dname: *mut u8) -> i64 {
    let h = define_entry(dname);
    if h.is_null() {
        return -1;
    }
    // SAFETY: a define entry.
    unsafe { (*h).cnt }
}

pub fn DefineMatch(needle: *mut u8, haystack_lst_dname: *mut u8, flags: i64) -> i64 {
    super::LstMatch(needle, Define(haystack_lst_dname), flags)
}
