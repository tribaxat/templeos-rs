//! The kernel library: code ported from the original HolyC that needs no hardware, so it
//! runs and is tested on the host. This file holds the `Print` formatter `StrPrintJoin`
//! (Kernel/StrPrint.HC:208-874) and the maths it uses; the modules hold the heap, hash
//! tables, strings and the rest. `holyc` uses the formatter, the kernel uses everything.
#![no_std]
extern crate alloc;
use alloc::vec::Vec;

pub mod acpi;
pub mod agent;
pub mod ahci;
pub mod app;
pub mod blk;
pub mod chan;
pub mod compress;
pub mod date;
pub mod display;
pub mod dma;
pub mod dsk;
pub mod edit;
pub mod elf;
pub mod font;
pub mod gpt;
pub mod handle;
pub mod hash;
pub mod hid;
#[rustfmt::skip] // generated; a test compares it with the generator's output
pub mod hc;
pub mod hda;
pub mod install;
pub mod journal;
pub mod kbd;
pub mod keys;
pub mod look;
pub mod madt;
pub mod math;
pub mod mem;
pub mod model;
pub mod net;
pub mod nvme;
pub mod pci;
pub mod pins;
pub mod pkg;
pub mod policy;
pub mod prefs;
pub mod procs;
pub mod profile;
pub mod qsort;
pub mod que;
pub mod rbuild;
pub mod scan;
pub mod sdk;
pub mod settings;
pub mod shell;
pub mod shell_session;
pub mod str;
pub mod sys;
pub mod syslog;
pub mod term;
pub mod text;
pub mod uaccess;
pub mod ui;
pub mod update;
pub mod usb;
pub mod virtio_net;
pub mod win;
pub mod xfile;

const PAD_ZERO: u32 = 0x001;
const LEFT_JUSTIFY: u32 = 0x002;
const TRUNCATE: u32 = 0x004;
const COMMA: u32 = 0x008;
const DOLLAR: u32 = 0x010;
const SLASH: u32 = 0x020;
const QUESTION: u32 = 0x040;
const AUX_FMT_NUM: u32 = 0x080;
const DECIMAL: u32 = 0x100;
const NEG: u32 = 0x200;
const NEG_E: u32 = 0x400;
const NEG_AUX_FMT_NUM: u32 = 0x800;

/// `TMP_BUF_LEN-SLOP`: where digit loops stop.
const TMP_MAX: usize = 256 - 8;
/// The infinity character of the TempleOS font.
const INF: u8 = 0xEC;
const POS_LETS: &[u8] = b"\x1FKMGTPEZY";
const NEG_LETS: &[u8] = b"\x1Fm\xE6npfazy";

/// Why formatting stopped.
#[derive(Debug, PartialEq)]
pub enum Fail {
    /// `throw('StrPrint')`, and `throw('Scan')` in `scan`: an argument is missing.
    Args,
    /// A code that needs kernel state not ported yet: `p`, `P`, `F`; or `S` and `Z`
    /// naming an undefined define.
    Code(u8),
}

/// The text of a define by name, for `%S` and `%Z`: a string, or a list of
/// NUL-terminated entries.
pub type Defines<'a> = &'a dyn Fn(&[u8]) -> Option<Vec<u8>>;

/// The text of `%p` (`false`) or `%P` (`true`) for a code address and the field length,
/// from `StrPrintFunSeg` (StrPrint.HC:414-431), which needs the kernel's symbol tables.
pub type FunSeg<'a> = &'a dyn Fn(i64, i64, bool) -> Vec<u8>;

/// The bytes of a NUL-terminated string, without the NUL; empty for a null pointer.
///
/// # Safety
/// `p` is null or points to readable memory up to a NUL byte.
pub unsafe fn cstr<'a>(p: *const u8) -> &'a [u8] {
    if p.is_null() {
        return &[];
    }
    let mut n = 0;
    // SAFETY: the caller guarantees the bytes up to the NUL are readable.
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        core::slice::from_raw_parts(p, n)
    }
}

/// `Log10` (Kernel/KMathA.HC:591): x87 `FLDLG2; FYL2X`.
pub fn log10(d: f64) -> f64 {
    let mut v = d;
    // SAFETY: x87 instructions on a stack slot owned by this function; the x87 stack
    // is left as it was found.
    unsafe {
        core::arch::asm!(
            "fldlg2",
            "fld qword ptr [{p}]",
            "fyl2x",
            "fstp qword ptr [{p}]",
            p = in(reg) &mut v,
            options(nostack),
        );
    }
    v
}

/// x87 `FRNDINT` with rounding control `rc` (0 nearest even, 1 down): `Round`, `Floor`.
fn frndint(d: f64, rc: u32) -> f64 {
    let mut v = d;
    let mut cw = [0u16; 2];
    // SAFETY: x87 control word and stack use on slots owned by this function; the
    // control word is restored before returning.
    unsafe {
        core::arch::asm!(
            "fnstcw word ptr [{cw}]",
            "movzx {t:e}, word ptr [{cw}]",
            "and {t:e}, 0xF3FF",
            "or {t:e}, {rc:e}",
            "mov word ptr [{cw} + 2], {t:x}",
            "fldcw word ptr [{cw} + 2]",
            "fld qword ptr [{p}]",
            "frndint",
            "fstp qword ptr [{p}]",
            "fldcw word ptr [{cw}]",
            cw = in(reg) cw.as_mut_ptr(),
            t = out(reg) _,
            rc = in(reg) rc << 10,
            p = in(reg) &mut v,
            options(nostack),
        );
    }
    v
}

pub fn round(d: f64) -> f64 {
    frndint(d, 0)
}

pub fn floor(d: f64) -> f64 {
    frndint(d, 1)
}

pub fn ceil(d: f64) -> f64 {
    frndint(d, 2)
}

/// `Pow10` (Kernel/KMathA.HC:523-556): ten to the power `x` the way the original's
/// x87 code computes it, with the same truncating rounding and the same stores to
/// 64 bits, so the results carry the same errors.
pub fn pow10(x: f64) -> f64 {
    let mut a = x;
    let mut b = 0f64;
    let mut cw = [0u16; 2];
    // SAFETY: x87 control word and stack use on slots owned by this function; the
    // stack is left empty and the control word is restored.
    unsafe {
        core::arch::asm!(
            "fnstcw word ptr [{cw}]",
            "movzx {t:e}, word ptr [{cw}]",
            "or {t:e}, 0x0F00", // truncate, 64-bit precision as on TempleOS
            "mov word ptr [{cw} + 2], {t:x}",
            "fldcw word ptr [{cw} + 2]",
            "fldl2t",
            "fld qword ptr [{a}]",
            "fmulp st(1), st",
            "fst qword ptr [{a}]",
            "frndint",
            "fld qword ptr [{a}]",
            "fsubrp st(1), st",
            "f2xm1",
            "fld1",
            "faddp st(1), st",
            "fstp qword ptr [{b}]",
            "fld qword ptr [{a}]",
            "fld qword ptr [{b}]",
            "fscale",
            "fstp qword ptr [{b}]",
            "fstp st(0)",
            "fldcw word ptr [{cw}]",
            cw = in(reg) cw.as_mut_ptr(),
            t = out(reg) _,
            a = in(reg) &mut a,
            b = in(reg) &mut b,
            options(nostack),
        );
    }
    b
}

/// `Pow10I64` (Kernel/KMathB.HC:31): the table `KMain.HC:47-49` fills with `Pow10`.
pub fn pow10_i64(i: i64) -> f64 {
    if i > 308 {
        f64::INFINITY
    } else if i < -308 {
        0.0
    } else {
        pow10(i as f64)
    }
}

/// `FloorI64` (Kernel/KMathB.HC:56).
pub fn floor_i64(num: i64, to: i64) -> i64 {
    if num >= 0 {
        num - num % to
    } else {
        let num = num + 1;
        num - num % to - to
    }
}

/// F64 to integer as `CVTTSD2SI` and `FISTTP` do: out of range gives `I64_MIN`.
fn to_i64(d: f64) -> i64 {
    if d.is_nan() || d >= -(i64::MIN as f64) || d < i64::MIN as f64 {
        i64::MIN
    } else {
        d as i64
    }
}

/// `ModU64`: divides `m` by ten and returns the digit.
fn digit(m: &mut u64) -> u8 {
    let r = (*m % 10) as u8;
    *m /= 10;
    b'0' + r
}

/// `LstSub` (Kernel/StrA.HC:397): entry `sub` of a list of NUL-terminated strings.
///
/// # Safety
/// `lst` is null or points to such a list ending in an empty string.
pub unsafe fn lst_sub(mut sub: i64, lst: *const u8) -> *const u8 {
    if lst.is_null() {
        return lst;
    }
    let mut p = lst;
    // SAFETY: the caller guarantees the list is readable up to its empty entry.
    unsafe {
        while *p != 0 && sub > 0 {
            while *p != 0 {
                p = p.add(1);
            }
            p = p.add(1);
            if *p == b'@' {
                p = p.add(1);
            } else {
                sub -= 1;
            }
        }
        if sub != 0 || *p == 0 {
            core::ptr::null()
        } else {
            p
        }
    }
}

/// `MPrintQ` (StrPrint.HC:56): quotes a string for use inside a string.
fn print_q(s: &[u8], flags: u32) -> Vec<u8> {
    let mut o = Vec::new();
    for &ch in s {
        match ch {
            b'$' if flags & DOLLAR != 0 => o.extend(b"\\d"),
            b'$' => o.extend(b"$$"),
            b'%' => {
                o.push(b'%');
                if flags & SLASH != 0 {
                    o.push(b'%');
                }
            }
            b'\n' => o.extend(b"\\n"),
            b'\r' => o.extend(b"\\r"),
            b'\t' => o.extend(b"\\t"),
            b'"' | b'\\' => o.extend([b'\\', ch]),
            _ if ch >= 0x1F && ch != 0x7F => o.push(ch),
            _ => {
                let h = |n: u8| b"0123456789ABCDEF"[usize::from(n)];
                o.extend([b'\\', b'x', h(ch >> 4), h(ch & 15)]);
            }
        }
    }
    o
}

/// `MPrintq` (StrPrint.HC:113): the reverse of `MPrintQ`.
fn print_unq(s: &[u8], flags: u32) -> Vec<u8> {
    let mut o = Vec::new();
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut i = 0;
    while i < s.len() {
        let ch = s[i];
        i += 1;
        let ch1 = at(i);
        match ch {
            b'\\' => match ch1 {
                b'0' | b'\'' | b'`' | b'"' | b'\\' | b'd' | b'n' | b'r' | b't' => {
                    o.push(match ch1 {
                        b'0' => 0,
                        b'd' => b'$',
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        c => c,
                    });
                    i += 1;
                }
                b'x' | b'X' => {
                    let mut v = 0u8;
                    i += 1;
                    for _ in 0..2 {
                        let c = at(i).to_ascii_uppercase();
                        i += 1;
                        match c {
                            b'0'..=b'9' => v = (v << 4).wrapping_add(c - b'0'),
                            b'A'..=b'F' => v = (v << 4).wrapping_add(c - b'A' + 10),
                            _ => {
                                i -= 1;
                                break;
                            }
                        }
                    }
                    o.push(v);
                }
                _ => o.push(ch),
            },
            b'$' => {
                o.push(ch);
                if ch1 == b'$' {
                    i += 1;
                }
            }
            b'%' => {
                o.push(ch);
                if flags & SLASH != 0 && ch1 == b'%' {
                    i += 1;
                }
            }
            _ => o.push(ch),
        }
    }
    o
}

/// `OutStr` (StrPrint.HC:20): a string padded to `len`.
fn out_str(out: &mut Vec<u8>, s: &[u8], len: i64, flags: u32) {
    let mut i = s.len() as i64;
    if flags & TRUNCATE != 0 && i > len {
        i = len.max(0);
    }
    let pad = (len - i).max(0) as usize;
    let s = &s[..i as usize];
    if flags & LEFT_JUSTIFY != 0 {
        out.extend_from_slice(s);
        out.resize(out.len() + pad, b' ');
    } else {
        out.resize(out.len() + pad, b' ');
        out.extend_from_slice(s);
    }
}

/// `sp_out_num` and `sp_out_comma_num`: the reversed digits in `tmp`, padded.
fn out_num(out: &mut Vec<u8>, tmp: &[u8], len: i64, flags: u32, comma: Option<(i64, i64)>) {
    let mut i: i64 = if flags & NEG != 0 { 1 } else { 0 };
    let len = len.max(0);
    let mut k = tmp.len() as i64;
    if flags & TRUNCATE != 0 && k + i > len {
        k = len - i;
    }
    k = k.max(0);
    if flags & PAD_ZERO != 0 {
        if flags & NEG != 0 {
            out.push(b'-');
        }
        match comma {
            Some((fmt_cnt, cnt)) => {
                let mut cnt = (len - k - i + fmt_cnt - cnt + 1) % (fmt_cnt + 1) + 1;
                while i < len - k {
                    cnt -= 1;
                    if cnt == 0 {
                        out.push(b',');
                        cnt = fmt_cnt;
                        i += 1;
                        if i >= len - k {
                            break;
                        }
                    }
                    out.push(b'0');
                    i += 1;
                }
            }
            None => {
                while i < len - k {
                    out.push(b'0');
                    i += 1;
                }
            }
        }
    } else {
        while i < len - k {
            out.push(b' ');
            i += 1;
        }
        if flags & NEG != 0 {
            out.push(b'-');
        }
    }
    out.extend(tmp[..k as usize].iter().rev());
}

/// `sp_out_inf`
fn out_inf(out: &mut Vec<u8>, len: i64, flags: u32) {
    let mut i: i64 = if flags & NEG != 0 { 1 } else { 0 };
    let len = len.max(0);
    let mut k: i64 = 1;
    if flags & TRUNCATE != 0 && k + i > len {
        k = len - i;
    }
    k = k.max(0);
    while i < len - k {
        out.push(b' ');
        i += 1;
    }
    if flags & NEG != 0 {
        out.push(b'-');
    }
    out.resize(out.len() + k as usize, INF);
}

/// `sp_out_f`: fixed point with `dec_len` decimals, after what `tmp` already holds.
fn out_f(out: &mut Vec<u8>, mut tmp: Vec<u8>, mut d: f64, mut dec_len: i64, len: i64, flags: u32) {
    if dec_len < 0 {
        dec_len = 0;
    }
    let mut n = to_i64(log10(d));
    let mut i = dec_len;
    if i != 0 {
        if flags & COMMA != 0 {
            i -= i / 4;
        }
        if n + i > 17 {
            n += i - 17;
            d *= pow10_i64(i - n);
        } else {
            n = 0;
            d *= pow10_i64(i);
        }
        i = dec_len;
    } else if n > 17 {
        n -= 17;
        d *= pow10_i64(-n);
    } else {
        n = 0;
    }
    let mut m = to_i64(round(d)) as u64;
    let put = |tmp: &mut Vec<u8>, n: &mut i64, m: &mut u64| {
        if *n != 0 {
            *n -= 1;
            tmp.push(b'0');
        } else {
            tmp.push(digit(m));
        }
    };
    if flags & COMMA != 0 {
        let mut cnt = i & 3;
        loop {
            let old = i;
            i -= 1;
            if old == 0 || tmp.len() >= TMP_MAX {
                break;
            }
            if i > 2 {
                let old = cnt;
                cnt -= 1;
                if old == 0 {
                    tmp.push(b',');
                    cnt = 2;
                    i -= 1;
                    if i == 0 {
                        break;
                    }
                }
            }
            put(&mut tmp, &mut n, &mut m);
            if i == 0 {
                break;
            }
        }
    } else {
        loop {
            let old = i;
            i -= 1;
            if old == 0 || tmp.len() >= TMP_MAX {
                break;
            }
            put(&mut tmp, &mut n, &mut m);
        }
    }
    if dec_len != 0 {
        tmp.push(b'.');
    }
    let mut cnt = 3;
    loop {
        put(&mut tmp, &mut n, &mut m);
        if m == 0 {
            break;
        }
        if flags & COMMA != 0 {
            cnt -= 1;
            if cnt == 0 {
                tmp.push(b',');
                cnt = 3;
            }
        }
        if tmp.len() >= TMP_MAX {
            break;
        }
    }
    out_num(out, &tmp, len, flags, None);
}

/// The exponent digits, reversed, then `-` and `e` (`do ... while (n && i--)`).
fn exp_digits(tmp: &mut Vec<u8>, n: i64, flags: u32) {
    let mut n = n as u64;
    let mut i = 3;
    loop {
        tmp.push(digit(&mut n));
        if n == 0 {
            break;
        }
        let old = i;
        i -= 1;
        if old == 0 {
            break;
        }
    }
    if flags & NEG_E != 0 {
        tmp.push(b'-');
    }
    tmp.push(b'e');
}

/// `sp_out_e`
fn out_e(out: &mut Vec<u8>, mut d: f64, mut n: i64, len: i64, mut flags: u32) {
    d /= pow10_i64(n);
    let mut tmp = Vec::new();
    let mut dec_len = 0;
    for _ in 0..2 {
        let n0 = n;
        if n < 0 {
            n = -n;
            flags |= NEG_E;
        } else {
            flags &= !NEG_E;
        }
        exp_digits(&mut tmp, n, flags);
        dec_len = len - tmp.len() as i64 - 2;
        if flags & NEG != 0 {
            dec_len -= 1;
        }
        if d == 0.0 {
            break;
        }
        let d1 = d + pow10_i64(-dec_len) / 2.0;
        if d1 < 1.0 {
            d *= 10.0;
            n = n0 - 1;
            tmp.clear();
        } else if d1 >= 10.0 {
            d /= 10.0;
            n = n0 + 1;
            tmp.clear();
        } else {
            break;
        }
    }
    out_f(out, tmp, d, dec_len, len, flags);
}

/// `sp_out_eng`: engineering notation, exponents in multiples of three.
fn out_eng(out: &mut Vec<u8>, mut d: f64, mut dec_len: i64, len: i64, mut flags: u32, aux: i64) {
    if d == f64::INFINITY {
        return out_inf(out, len, flags);
    }
    let mut n = if d != 0.0 {
        floor_i64(to_i64(floor(log10(d))), 3)
    } else {
        0
    };
    d /= pow10_i64(n);
    if n < 0 {
        n = -n;
        flags |= NEG_E;
    }
    let mut tmp = Vec::new();
    let fix = |d: f64, dec_len: &mut i64| {
        let d1 = d + pow10_i64(-*dec_len + 1) / 2.0;
        if d1 >= 10.0 {
            *dec_len -= 1;
            if d1 >= 100.0 {
                *dec_len -= 1;
            }
        }
    };
    if flags & AUX_FMT_NUM != 0 && (-24..=24).contains(&n) {
        let (i, j);
        if flags & QUESTION != 0 {
            i = if flags & NEG_E != 0 { -n / 3 } else { n / 3 };
            j = 0;
        } else {
            j = if flags & NEG_E != 0 {
                -n - aux
            } else {
                n - aux
            };
            d *= pow10_i64(j);
            i = aux / 3;
        }
        let at = |l: &[u8], i: i64| l.get(i as usize).copied().unwrap_or(0);
        if i < 0 {
            tmp.push(at(NEG_LETS, -i));
        } else if i > 0 {
            tmp.push(at(POS_LETS, i));
        } else if len != 0 {
            tmp.push(b' ');
        }
        if flags & DECIMAL == 0 {
            dec_len = len - tmp.len() as i64 - 2;
            if flags & NEG != 0 {
                dec_len -= 1;
            }
            if j > 0 {
                dec_len -= if flags & COMMA != 0 { 4 * j / 3 } else { j };
            }
            fix(d, &mut dec_len);
        }
    } else {
        exp_digits(&mut tmp, n, flags);
        if dec_len == 0 {
            dec_len = len - tmp.len() as i64 - 2;
            if flags & NEG != 0 {
                dec_len -= 1;
            }
            fix(d, &mut dec_len);
        }
    }
    if flags & COMMA != 0 {
        if len != 0 && dec_len > 0 && dec_len & 3 == 0 {
            tmp.push(b',');
        }
        dec_len -= dec_len / 4;
    }
    out_f(out, tmp, d, dec_len, len, flags);
}

struct Args<'a> {
    v: &'a [i64],
    i: usize,
}

impl Args<'_> {
    fn next(&mut self) -> Result<i64, Fail> {
        let a = *self.v.get(self.i).ok_or(Fail::Args)?;
        self.i += 1;
        Ok(a)
    }
}

/// A signed F64 argument: `NEG` set and the magnitude returned. The original tests
/// `d<0` as an integer comparison of the bits, so -0.0 is negative (OptLib.HC:141-157).
fn f64_arg(a: &mut Args, flags: &mut u32) -> Result<f64, Fail> {
    let bits = a.next()?;
    let mut d = f64::from_bits(bits as u64);
    if bits < 0 {
        *flags |= NEG;
        d = -d;
    }
    Ok(d)
}

/// `StrPrintJoin`: formats `argv` by `fmt`. `local_time_offset` is the kernel
/// variable of that name, which `%D` and `%T` add to their `CDate`.
///
/// # Safety
/// Arguments that `fmt` uses as strings (`%s`, `%z`, `%Q`, `%q`, `%S`, `%Z`) are null
/// or point to readable NUL-terminated strings, as in the original.
pub unsafe fn str_print_join(
    fmt: &[u8],
    argv: &[i64],
    defs: Defines,
    local_time_offset: i64,
) -> Result<Vec<u8>, Fail> {
    // SAFETY: as for this function.
    unsafe { str_print_join_fun_seg(fmt, argv, defs, local_time_offset, None) }
}

/// `str_print_join` with the text of `%p` and `%P`; without it they fail as `Fail::Code`.
///
/// # Safety
/// As for `str_print_join`.
pub unsafe fn str_print_join_fun_seg(
    fmt: &[u8],
    argv: &[i64],
    defs: Defines,
    local_time_offset: i64,
    fun_seg: Option<FunSeg>,
) -> Result<Vec<u8>, Fail> {
    let mut out = Vec::new();
    let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let mut a = Args { v: argv, i: 0 };
    let mut f = 0;
    let digits = |f: &mut usize, v: &mut i64| {
        while at(*f).is_ascii_digit() {
            *v = v.wrapping_mul(10).wrapping_add(i64::from(at(*f) - b'0'));
            *f += 1;
        }
    };
    loop {
        let ch = at(f);
        if ch == 0 {
            break;
        }
        f += 1;
        if ch != b'%' {
            out.push(ch);
            continue;
        }
        let mut flags = 0;
        if at(f) == b'-' {
            flags |= LEFT_JUSTIFY;
            f += 1;
        }
        if at(f) == b'0' {
            flags |= PAD_ZERO;
            f += 1;
        }
        let mut len = 0;
        digits(&mut f, &mut len);
        if at(f) == b'*' {
            f += 1;
            len = a.next()?;
        }
        let mut dec_len = 0;
        if at(f) == b'.' {
            f += 1;
            digits(&mut f, &mut dec_len);
            if at(f) == b'*' {
                f += 1;
                dec_len = a.next()?;
            }
            flags |= DECIMAL;
        }
        let mut aux = 0;
        loop {
            match at(f) {
                b'$' => flags |= DOLLAR,
                b'/' => flags |= SLASH,
                b',' => flags |= COMMA,
                b't' => flags |= TRUNCATE,
                b'l' => {}
                b'h' => {
                    f += 1;
                    flags |= AUX_FMT_NUM;
                    if at(f) == b'?' {
                        f += 1;
                        flags |= QUESTION;
                    } else if at(f) == b'*' {
                        f += 1;
                        aux = a.next()?;
                    } else {
                        if at(f) == b'-' {
                            f += 1;
                            flags |= NEG_AUX_FMT_NUM;
                        }
                        digits(&mut f, &mut aux);
                        if flags & NEG_AUX_FMT_NUM != 0 {
                            aux = -aux;
                        }
                    }
                    continue;
                }
                _ => break,
            }
            f += 1;
        }
        let code = at(f);
        if code == 0 {
            break;
        }
        f += 1;
        let mut tmp = Vec::new();
        match code {
            b'Q' | b'q' => {
                // SAFETY: see the function's contract.
                let s = unsafe { cstr(a.next()? as *const u8) };
                let q = if code == b'Q' {
                    print_q(s, flags)
                } else {
                    print_unq(s, flags)
                };
                out_str(&mut out, &q, len, flags);
            }
            b's' => {
                // SAFETY: see the function's contract.
                let s = unsafe { cstr(a.next()? as *const u8) };
                out_str(&mut out, s, len, flags);
            }
            b'z' => {
                let sub = a.next()?;
                let lst = a.next()? as *const u8;
                // SAFETY: see the function's contract.
                let s = unsafe { cstr(lst_sub(sub, lst)) };
                out_str(&mut out, s, len, flags);
            }
            b'c' | b'C' => {
                let mut b = a.next()?.to_le_bytes();
                if code == b'C' {
                    b.make_ascii_uppercase();
                }
                let n = b.iter().position(|&c| c == 0).unwrap_or(8);
                if flags & AUX_FMT_NUM == 0 {
                    aux = 1;
                }
                while aux > 0 {
                    aux -= 1;
                    out_str(&mut out, &b[..n], len, flags);
                }
            }
            b'd' | b'u' => {
                let mut m = a.next()? as u64;
                if code == b'd' && (m as i64) < 0 {
                    flags |= NEG;
                    m = m.wrapping_neg();
                }
                if flags & AUX_FMT_NUM != 0 {
                    if len == 0 {
                        len = 12;
                    }
                    out_eng(&mut out, m as i64 as f64, dec_len, len, flags, aux);
                } else if flags & COMMA != 0 {
                    let mut cnt = 3;
                    loop {
                        tmp.push(digit(&mut m));
                        if m == 0 {
                            break;
                        }
                        cnt -= 1;
                        if cnt == 0 {
                            tmp.push(b',');
                            cnt = 3;
                        }
                        if tmp.len() >= TMP_MAX {
                            break;
                        }
                    }
                    out_num(&mut out, &tmp, len, flags, Some((3, cnt)));
                } else {
                    loop {
                        tmp.push(digit(&mut m));
                        if m == 0 || tmp.len() >= TMP_MAX {
                            break;
                        }
                    }
                    out_num(&mut out, &tmp, len, flags, None);
                }
            }
            b'X' | b'x' | b'b' | b'B' => {
                let mut m = a.next()? as u64;
                let (shift, case) = match code {
                    b'X' => (4, b'A'),
                    b'x' => (4, b'a'),
                    _ => (1, b'A'),
                };
                let mask = (1u64 << shift) - 1;
                let mut cnt = 4;
                loop {
                    let d = (m & mask) as u8;
                    tmp.push(if d > 9 { d - 10 + case } else { d + b'0' });
                    m >>= shift;
                    if m == 0 {
                        break;
                    }
                    if flags & COMMA != 0 {
                        cnt -= 1;
                        if cnt == 0 {
                            tmp.push(b',');
                            cnt = 4;
                        }
                    }
                    if tmp.len() >= TMP_MAX {
                        break;
                    }
                }
                let comma = (flags & COMMA != 0).then_some((4, cnt));
                out_num(&mut out, &tmp, len, flags, comma);
            }
            b'f' => {
                let d = f64_arg(&mut a, &mut flags)?;
                if d == f64::INFINITY {
                    out_inf(&mut out, len, flags);
                } else {
                    out_f(&mut out, tmp, d, dec_len, len, flags);
                }
            }
            b'e' | b'g' | b'n' => {
                if len == 0 {
                    len = 12;
                }
                flags |= TRUNCATE;
                let d = f64_arg(&mut a, &mut flags)?;
                if code == b'n' {
                    out_eng(&mut out, d, dec_len, len, flags, aux);
                } else if d == f64::INFINITY {
                    out_inf(&mut out, len, flags);
                } else {
                    let n = if d != 0.0 { to_i64(floor(log10(d))) } else { 0 };
                    if code == b'e' || n >= len - 1 - dec_len || n < -(dec_len - 1) {
                        out_e(&mut out, d, n, len, flags);
                    } else {
                        out_f(&mut out, tmp, d, dec_len, len, flags);
                    }
                }
            }
            b'%' => out.push(b'%'),
            b'S' | b'Z' => {
                // `Define` and `DefineSub` (Kernel/KDefine.HC:49-72).
                let sub = if code == b'Z' { a.next()? } else { 0 };
                // SAFETY: see the function's contract.
                let name = unsafe { cstr(a.next()? as *const u8) };
                let mut d = defs(name).ok_or(Fail::Code(code))?;
                d.extend([0, 0]);
                // SAFETY: `d` ends in two NULs, so it is a list.
                let s = unsafe {
                    if code == b'Z' {
                        cstr(lst_sub(sub, d.as_ptr()))
                    } else {
                        cstr(d.as_ptr())
                    }
                };
                out_str(&mut out, s, len, flags);
            }
            b'D' | b'T' => {
                // `MPrintDate` and `MPrintTime` (StrPrint.HC:42-54).
                let ds = date::date2struct(a.next()?.wrapping_add(local_time_offset));
                let (f, v): (&[u8], _) = if code == b'D' {
                    let year = i64::from(ds.year % 100);
                    (
                        b"%02d/%02d/%02d",
                        [ds.mon.into(), ds.day_of_mon.into(), year],
                    )
                } else {
                    (b"%02d:%02d:%02d", [ds.hour, ds.min, ds.sec].map(i64::from))
                };
                // SAFETY: the format takes no string argument.
                let s = unsafe { str_print_join(f, &v, defs, 0) }?;
                out_str(&mut out, &s, len, flags);
            }
            b'p' | b'P' => {
                let fun_seg = fun_seg.ok_or(Fail::Code(code))?;
                let field_len = if flags & TRUNCATE != 0 { len } else { 0 };
                let s = fun_seg(a.next()?, field_len, code == b'P');
                out_str(&mut out, &s, len, flags);
            }
            b'F' => return Err(Fail::Code(code)),
            _ => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    fn p(fmt: &str, args: &[i64]) -> String {
        // SAFETY: the tests pass no string arguments except valid literals.
        let defs = |n: &[u8]| (n == b"D").then(|| b"one\0two\0".to_vec());
        // SAFETY: the tests pass only NUL-terminated literals as string arguments.
        let v = unsafe { str_print_join(fmt.as_bytes(), args, &defs, 0) }.unwrap();
        String::from_utf8_lossy(&v).into_owned()
    }

    fn f(x: f64) -> i64 {
        x.to_bits() as i64
    }

    #[test]
    fn integers() {
        // `-` only left-justifies strings; numbers ignore it (StrPrint.HC:492-513).
        assert_eq!(
            p("%d|%5d|%-5d|%05d", &[-12, 34, 56, -7]),
            "-12|   34|   56|-0007"
        );
        assert_eq!(
            p("%u %X %x %b", &[-1, 255, 255, 5]),
            "18446744073709551615 FF ff 101"
        );
        // The zero padding of a comma number starts with a comma, as in the original.
        assert_eq!(
            p("%,d %,X %08,d", &[1234567, 0x12345, 12345]),
            "1,234,567 1,2345 ,012,345"
        );
        assert_eq!(
            p("%3td %c%C %h3c", &[123456, 0x6261, 0x61, 0x78]),
            "456 abA xxx"
        );
        assert_eq!(p("%*d %%", &[4, 7]), "   7 %");
    }

    #[test]
    fn fun_seg() {
        // The field length reaches `StrPrintFunSeg` only with `t` (FunSeg.HC:140).
        let fs = |a: i64, l: i64, link: bool| alloc::format!("{a}:{l}:{link}").into_bytes();
        let none = |_: &[u8]| None;
        // SAFETY: no string arguments.
        let v = unsafe {
            str_print_join_fun_seg(b"[%p][%12p][%9tp][%P]", &[1, 2, 3, 4], &none, 0, Some(&fs))
        };
        assert_eq!(
            v.unwrap(),
            b"[1:0:false][   2:0:false][3:9:false][4:0:true]"
        );
        // SAFETY: as above.
        let v = unsafe { str_print_join(b"%p", &[1], &none, 0) };
        assert!(matches!(v, Err(Fail::Code(b'p'))));
    }

    #[test]
    fn strings() {
        let s = b"a\"b\n\0";
        let l = b"zero\0one\0@uno\0two\0\0";
        let args = [
            s.as_ptr() as i64,
            s.as_ptr() as i64,
            1,
            l.as_ptr() as i64,
            0,
        ];
        assert_eq!(p("%s|%Q|%z|%5s|", &args), "a\"b\n|a\\\"b\\n|one|     |");
        let none = |_: &[u8]| None;
        // SAFETY: no string arguments.
        assert_eq!(
            unsafe { str_print_join(b"%d", &[], &none, 0) },
            Err(Fail::Args)
        );
        let d = b"D\0";
        assert_eq!(
            p("%S|%Z", &[d.as_ptr() as i64, 1, d.as_ptr() as i64]),
            "one|two"
        );
    }

    #[test]
    fn floats() {
        assert_eq!(
            p("%f %5.2f %.3f", &[f(2.5), f(1.23456), f(-0.5)]),
            "2  1.23 -0.500"
        );
        assert_eq!(p("%e", &[f(12345.678)]), "1.23456780e4");
        assert_eq!(p("%f", &[f(f64::INFINITY)]), "\u{FFFD}");
    }
}
