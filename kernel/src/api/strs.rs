//! Strings, `Print` and `StrScan` for HolyC code (Kernel/StrA.HC, StrB.HC, StrPrint.HC,
//! StrScan.HC), on `klib`.
use super::{MAlloc, PutS, lst, lto, s};
use crate::{console, cpu, job, task};
use alloc::vec::Vec;
use core::ptr::null_mut;
use klib::hc::*;

/// Writes `text` and a NUL to a buffer of the caller.
pub(super) fn put(dst: *mut u8, text: &[u8]) {
    // SAFETY: the HolyC caller provides room, as for the original.
    unsafe {
        core::ptr::copy(text.as_ptr(), dst, text.len());
        dst.add(text.len()).write(0);
    }
}

/// `text` as a new string on the heap of `Fs`.
pub(super) fn new(text: &[u8]) -> *mut u8 {
    let p = MAlloc(text.len() as i64 + 1, null_mut());
    put(p, text);
    p
}

/// Where `at` lies in the string `base`, or NULL.
fn ptr(base: *mut u8, at: Option<usize>) -> *mut u8 {
    at.map_or(null_mut(), |i| base.wrapping_add(i))
}

pub fn StrMatch(needle: *mut u8, haystack_str: *mut u8) -> *mut u8 {
    ptr(
        haystack_str,
        klib::str::str_match(s(needle), s(haystack_str)),
    )
}

pub fn StrIMatch(needle: *mut u8, haystack_str: *mut u8) -> *mut u8 {
    ptr(
        haystack_str,
        klib::str::str_imatch(s(needle), s(haystack_str)),
    )
}

pub fn StrFind(needle: *mut u8, haystack_str: *mut u8, flags: i64) -> *mut u8 {
    ptr(
        haystack_str,
        klib::str::str_find(s(needle), s(haystack_str), flags),
    )
}

pub fn StrOcc(src: *mut u8, ch: u8) -> i64 {
    klib::str::str_occ(s(src), ch.into())
}

pub fn StrLastOcc(src: *mut u8, marker: *mut u8) -> *mut u8 {
    ptr(src, klib::str::str_last_occ(s(src), s(marker)))
}

pub fn StrFirstRem(src: *mut u8, marker: *mut u8, dst: *mut u8) -> *mut u8 {
    let mut v = s(src).to_vec();
    let first = klib::str::str_first_rem(&mut v, s(marker));
    put(src, &v);
    if !dst.is_null() {
        put(dst, &first);
    }
    dst
}

pub fn StrLastRem(src: *mut u8, marker: *mut u8, dst: *mut u8) -> *mut u8 {
    let mut v = s(src).to_vec();
    let last = klib::str::str_last_rem(&mut v, s(marker));
    put(src, &v);
    if !dst.is_null() {
        put(dst, &last);
    }
    dst
}

pub fn StrUtil(src: *mut u8, flags: i64) -> *mut u8 {
    let mut v = s(src).to_vec();
    klib::str::str_util(&mut v, flags);
    put(src, &v);
    src
}

pub fn MStrUtil(src: *mut u8, flags: i64, indent_scale_factor: f64) -> *mut u8 {
    if src.is_null() {
        return src;
    }
    new_vec(klib::str::mstr_util(s(src), flags, indent_scale_factor))
}

pub fn LstSub(sub: i64, lst: *mut u8) -> *mut u8 {
    // SAFETY: NULL or a list that ends in an empty entry.
    unsafe { klib::lst_sub(sub, lst) as *mut u8 }
}

pub fn LstMatch(needle: *mut u8, lst_: *mut u8, flags: i64) -> i64 {
    klib::str::lst_match(s(needle), lst(lst_), flags)
}

/// Throws `'ScanFlag'` for a name that is not in the list (StrB.HC:123).
pub fn ScanFlags(dst_flags: *mut u8, lst_: *mut u8, src: *mut u8) {
    let l = lst(lst_);
    let entries = l.split(|&c| c == 0).count();
    // SAFETY: the caller's bit field has a bit for every list entry.
    let dst = unsafe { core::slice::from_raw_parts_mut(dst_flags, entries.div_ceil(8)) };
    if !klib::str::scan_flags(dst, l, s(src)) {
        task::throw(u64::from_le_bytes(*b"ScanFlag"));
    }
}

pub fn StrPrintFlags(dst: *mut u8, lst_: *mut u8, flags: i64) -> *mut u8 {
    put(dst, &klib::str::str_print_flags(lst(lst_), flags));
    dst
}

/// The text of a define of the running task, for `%S` and `%Z`.
pub(super) fn define_text(name: &[u8]) -> Option<Vec<u8>> {
    // SAFETY: `Fs` is the running task; its table chain is alive.
    unsafe {
        let h = klib::hash::define_find(name, (*cpu::fs()).hash_table);
        (!h.is_null()).then(|| klib::hash::define_bytes(h))
    }
}

/// `StrPrintJoin` (StrPrint.HC:209) to bytes. A missing argument throws `'StrPrint'`.
pub(super) fn format(fmt: *mut u8, argc: i64, argv: *const i64) -> Vec<u8> {
    // SAFETY: `argv` holds `argc` values, and the strings the format names are the
    // caller's, as for the original.
    let r = unsafe {
        let argv = core::slice::from_raw_parts(argv, argc.max(0) as usize);
        klib::str_print_join_fun_seg(s(fmt), argv, &define_text, lto(), Some(&super::fun_seg))
    };
    match r {
        Ok(text) => text,
        Err(klib::Fail::Args) => task::throw(u64::from_le_bytes(*b"StrPrint")),
        Err(klib::Fail::Code(c)) => {
            let mut t = b"Print: %".to_vec();
            t.extend([c, b'\n']);
            t
        }
    }
}

pub fn StrPrintJoin(dst: *mut u8, fmt: *mut u8, argc: i64, argv: *mut i64) -> *mut u8 {
    let text = format(fmt, argc, argv);
    if dst.is_null() {
        return new_vec(text);
    }
    put(dst, &text);
    dst
}

pub fn StrPrint(dst: *mut u8, fmt: *mut u8, argc: i64, argv: *const i64) -> *mut u8 {
    put(dst, &format(fmt, argc, argv));
    dst
}

pub fn CatPrint(dst: *mut u8, fmt: *mut u8, argc: i64, argv: *const i64) -> *mut u8 {
    put(dst.wrapping_add(s(dst).len()), &format(fmt, argc, argv));
    dst
}

pub fn MStrPrint(fmt: *mut u8, argc: i64, argv: *const i64) -> *mut u8 {
    new_vec(format(fmt, argc, argv))
}

pub(super) fn puts(text: &[u8]) {
    puts_vec(text.to_vec());
}

/// `PutS` of text the caller gives up: `PutS` runs the key devices, which can throw.
pub(super) fn puts_vec(mut v: Vec<u8>) {
    v.push(0);
    job::holding(v, |v| PutS(v.as_mut_ptr()));
}

/// `new` of text the caller gives up: the allocation runs HeapLog's hook, which can throw.
pub(super) fn new_vec(text: Vec<u8>) -> *mut u8 {
    job::holding(text, |t| new(t))
}

pub fn Print(fmt: *mut u8, argc: i64, argv: *const i64) {
    puts_vec(format(fmt, argc, argv));
}

/// `GetOutOfDollar` (StrPrint.HC:889): ends a `$...$` command that raw output is inside.
fn get_out_of_dollar() {
    // SAFETY: a read of the console's flags.
    let flags = unsafe { (&raw const console::TEXT.raw_flags).read_unaligned() };
    if super::IsRaw() && flags & RWF_IN_DOLLAR != 0 {
        puts(b"$");
    }
}

/// `PrintErr` and `PrintWarn` (StrPrint.HC:896-920): the define's text, then the message.
fn print_with(define: &[u8], fmt: *mut u8, argc: i64, argv: *const i64) {
    get_out_of_dollar();
    puts_vec(define_text(define).unwrap_or_default());
    puts_vec(format(fmt, argc, argv));
}

pub fn PrintErr(fmt: *mut u8, argc: i64, argv: *const i64) {
    print_with(b"ST_ERR_ST", fmt, argc, argv)
}

pub fn PrintWarn(fmt: *mut u8, argc: i64, argv: *const i64) {
    print_with(b"ST_WARN_ST", fmt, argc, argv)
}

pub fn Str2I64(st: *mut u8, radix: i64, end_ptr: *mut *mut u8) -> i64 {
    let (v, used) = klib::scan::str2i64(s(st), radix);
    if !end_ptr.is_null() {
        // SAFETY: the caller's variable.
        unsafe { end_ptr.write_unaligned(st.wrapping_add(used)) };
    }
    v
}

pub fn Str2F64(src: *mut u8, end_ptr: *mut *mut u8) -> f64 {
    let (v, used) = klib::scan::str2f64(s(src));
    if !end_ptr.is_null() {
        // SAFETY: the caller's variable.
        unsafe { end_ptr.write_unaligned(src.wrapping_add(used)) };
    }
    v
}

pub fn Str2Date(src: *mut u8) -> i64 {
    klib::scan::str2date(s(src), super::Now(), lto())
}

/// Returns the position in `src` where the scan ended (StrScan.HC:212).
pub fn StrScan(src: *mut u8, fmt: *mut u8, argc: i64, argv: *const i64) -> *mut u8 {
    // SAFETY: `argv` holds `argc` values that point where the format says, as for the
    // original.
    let r = unsafe {
        let argv = core::slice::from_raw_parts(argv, argc.max(0) as usize);
        klib::scan::str_scan(s(src), s(fmt), argv, &define_text, super::Now(), lto())
    };
    match r {
        Ok(used) => src.wrapping_add(used),
        Err(_) => task::throw(u64::from_le_bytes(*b"Scan\0\0\0\0")),
    }
}

/// An error message in three parts, after the text of `ST_ERR_ST`.
pub(super) fn print_err(a: &[u8], b: &[u8], c: &[u8]) {
    get_out_of_dollar();
    puts_vec(define_text(b"ST_ERR_ST").unwrap_or_default());
    puts_vec([a, b, c].concat());
}
