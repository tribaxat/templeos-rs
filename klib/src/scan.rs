//! Kernel/StrScan.HC: `StrScan` and the conversions it uses. A string is the bytes
//! before its NUL; where the original reads on past the NUL, these read zeros.
use crate::date::{
    date2struct, first_day_of_mon, first_day_of_year, last_day_of_mon, last_day_of_year,
    struct2date,
};
use crate::hc::CDateStruct;
use crate::{Args, Defines, Fail, INF, cstr, pow10_i64};
use alloc::vec::Vec;

/// `char_bmp_white_space` (Kernel/StrA.HC:356): tab, line feed, return, shifted
/// space and space.
fn white(ch: u8) -> bool {
    matches!(ch, 9 | 10 | 13 | 31 | 32)
}

/// `Str2I64` (Kernel/StrScan.HC:1): the number and the offset where it ended.
pub fn str2i64(st: &[u8], mut radix: i64) -> (i64, usize) {
    let at = |i: usize| st.get(i).copied().unwrap_or(0);
    if !(2..=36).contains(&radix) {
        return (0, 0);
    }
    let mut p = 0;
    while white(at(p)) {
        p += 1;
    }
    let mut neg = false;
    loop {
        match at(p) {
            b'-' => neg = !neg,
            b'+' => {}
            b'0' => {
                let ch = at(p + 1).to_ascii_uppercase();
                if ch >= b'B' && (radix <= 10 || i64::from(ch) > 54 + radix) {
                    let r = match ch {
                        b'B' => 2,
                        b'D' => 10,
                        b'X' => 16,
                        _ => 0,
                    };
                    if r != 0 {
                        radix = r;
                        p += 1;
                    }
                }
                p += 1;
                break;
            }
            _ => break,
        }
        p += 1;
    }
    let mut res = 0i64;
    loop {
        let ch = at(p).to_ascii_uppercase();
        let d = match ch {
            b'0'..=b'9' => ch - b'0',
            b'A'..=b'Z' => ch - b'A' + 10,
            _ => break,
        };
        if i64::from(d) >= radix {
            break;
        }
        res = res.wrapping_mul(radix).wrapping_add(d.into());
        p += 1;
    }
    (if neg { res.wrapping_neg() } else { res }, p)
}

/// `Str2F64` (Kernel/StrScan.HC:55): the number and the offset where it ended. The
/// infinity character counts only as the second character of the number.
pub fn str2f64(src: &[u8]) -> (f64, usize) {
    let at = |i: usize| src.get(i).copied().unwrap_or(0);
    let mut ch = at(0);
    let mut p = 1;
    while white(ch) {
        ch = at(p);
        p += 1;
    }
    let neg = ch == b'-';
    if neg {
        ch = at(p);
        p += 1;
    }
    let d = 'end: {
        if (0..3).all(|j| at(p - 1 + j) == b"inf"[j]) {
            p += 3;
            break 'end f64::INFINITY;
        }
        if at(p) == INF {
            p += 1;
            break 'end f64::INFINITY;
        }
        let mut i = 0i64;
        let mut digit = |ch: u8| {
            if ch.is_ascii_digit() {
                i = i.wrapping_mul(10).wrapping_add(i64::from(ch - b'0'));
            }
            ch.is_ascii_digit()
        };
        while digit(ch) {
            ch = at(p);
            p += 1;
        }
        if !matches!(ch, b'.' | b'e' | b'E') {
            break 'end i as f64;
        }
        if ch == b'.' {
            ch = at(p);
            p += 1;
        }
        let mut k = 0;
        while digit(ch) {
            k += 1;
            ch = at(p);
            p += 1;
        }
        if !matches!(ch, b'e' | b'E') {
            break 'end i as f64 * pow10_i64(-k);
        }
        ch = at(p);
        p += 1;
        let neg_e = ch == b'-';
        if neg_e {
            ch = at(p);
            p += 1;
        }
        let mut j = 0i64;
        while ch.is_ascii_digit() {
            j = j.wrapping_mul(10).wrapping_add(i64::from(ch - b'0'));
            ch = at(p);
            p += 1;
        }
        let e = if neg_e { j.wrapping_neg() } else { j };
        i as f64 * pow10_i64(e.wrapping_sub(k))
    };
    (if neg { -d } else { d }, p - 1)
}

/// `Str2Date` (Kernel/StrScan.HC:138): `*+n`, `*-n`, `mm/dd`, `mm/dd/yy`, inside
/// `SM()`, `EM()`, `SY()` or `EY()` or not, with `+n` or `-n` days after it. `now`
/// is what `Now` returns.
pub fn str2date(src: &[u8], now: i64, local_time_offset: i64) -> i64 {
    // `MStrUtil(_src,SUF_REM_SPACES|SUF_TO_UPPER)` (Kernel/StrA.HC:519).
    let mut s: Vec<u8> = src.iter().filter(|c| !white(**c)).copied().collect();
    s.make_ascii_uppercase();
    let at = |s: &[u8], p: usize| s.get(p).copied().unwrap_or(0);
    // `StrFirstRem(ptr,"/",v)` and `Str2I64(v)`: the number before the first slash,
    // and the text loses both.
    let first = |s: &mut Vec<u8>, p: usize| {
        let end = s[p..].iter().position(|&c| c == b'/');
        let end = end.map_or(s.len(), |e| p + e);
        let v = str2i64(&s[p..end], 10).0;
        s.drain(p..s.len().min(end + 1));
        v
    };
    let local = now.wrapping_add(local_time_offset);
    let mut p = 0;
    let mut fun = [0; 2];
    if matches!(s.get(..3), Some(b"SM(" | b"EM(" | b"SY(" | b"EY(")) {
        fun = [s[0], s[1]];
        p = 3;
    }
    let mut res = 0;
    if at(&s, p) == b'*' {
        p += 1;
        if matches!(at(&s, p), b'+' | b'-') {
            let (v, end) = str2i64(&s[p..], 10);
            res = v << 32;
            p += end;
        }
        res = local.wrapping_add(res);
    } else {
        let mon = first(&mut s, p) as u8;
        let (day, year);
        if s[p..].contains(&b'/') {
            day = first(&mut s, p);
            let (v, end) = str2i64(&s[p..], 10);
            p += end;
            year = if (v as i32) < 100 {
                (v as i32).wrapping_add(2000)
            } else {
                v as i32
            };
        } else {
            let end;
            (day, end) = str2i64(&s[p..], 10);
            p += end;
            year = date2struct(local).year;
        }
        res = struct2date(&CDateStruct {
            sec10000: 0,
            sec100: 0,
            sec: 0,
            min: 0,
            hour: 0,
            day_of_week: 0,
            day_of_mon: day as u8,
            mon,
            year,
        });
    }
    if at(&s, p) == b')' {
        p += 1;
    }
    let date = res >> 32;
    let date = match &fun {
        b"SM" => first_day_of_mon(date),
        b"EM" => last_day_of_mon(date),
        b"SY" => first_day_of_year(date),
        b"EY" => last_day_of_year(date),
        _ => date,
    };
    res = date << 32 | res & 0xFFFF_FFFF;
    if matches!(at(&s, p), b'+' | b'-') {
        res = res.wrapping_add(str2i64(&s[p..], 10).0 << 32);
    }
    res.wrapping_sub(local_time_offset)
}

/// `LstMatch` (Kernel/StrA.HC:416) without flags: the number of the entry `needle`
/// names or abbreviates, -1 for none, -2 for more than one.
///
/// # Safety
/// `lst` is null or points to a list of NUL-terminated strings ending in an empty one.
unsafe fn lst_match(needle: &[u8], mut lst: *const u8) -> i64 {
    if lst.is_null() {
        return -1;
    }
    let (mut sub, mut res) = (0, -1);
    // SAFETY: the caller guarantees the list is readable up to its empty entry.
    unsafe {
        while *lst != 0 {
            if *lst == b'@' {
                sub -= 1;
                lst = lst.add(1);
            }
            let mut n = 0;
            while n < needle.len() && needle[n] == *lst {
                n += 1;
                lst = lst.add(1);
            }
            if n == needle.len() {
                if *lst == 0 {
                    return sub;
                }
                res = if res != -1 { -2 } else { sub };
            }
            while *lst != 0 {
                lst = lst.add(1);
            }
            lst = lst.add(1);
            sub += 1;
        }
    }
    res
}

/// `StrScan` (Kernel/StrScan.HC:212): reads `src` by `fmt` into the variables `argv`
/// points to, and returns how far `src` was read, which can be past its end.
/// `Fail::Args` is `throw('Scan')`; what was stored before it stays. `now` is what
/// `Now` returns, for `%D`. A format that ends inside a code ends the scan; the
/// original goes on reading the memory behind the format.
///
/// # Safety
/// `argv` holds what the original receives: for a `*` the length itself, for `%s` the
/// address of a pointer to a buffer with room for the text and a NUL, for `%c` and
/// `%C` the address of a byte, for `%d`, `%X`, `%b`, `%D`, `%e`, `%f`, `%g` and `%n`
/// the address of eight writable bytes, for `%z` and `%Z` such an address and then a
/// list or the name of a define, null or NUL-terminated.
pub unsafe fn str_scan(
    src: &[u8],
    fmt: &[u8],
    argv: &[i64],
    defs: Defines,
    now: i64,
    local_time_offset: i64,
) -> Result<usize, Fail> {
    let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let mut a = Args { v: argv, i: 0 };
    let (mut s, mut f) = (0usize, 0);
    loop {
        let ch = at(f);
        if ch == 0 {
            break;
        }
        f += 1;
        if ch != b'%' {
            s = s.wrapping_add(1);
            continue;
        }
        if at(f) == b'%' {
            s = s.wrapping_add(1);
            f += 1;
            continue;
        }
        if at(f) == b'-' {
            f += 1;
        }
        let mut len = 0i64;
        while at(f).is_ascii_digit() {
            len = len.wrapping_mul(10).wrapping_add(i64::from(at(f) - b'0'));
            f += 1;
        }
        if at(f) == b'*' {
            f += 1;
            len = a.next()?;
        }
        let mut code = at(f);
        f += 1;
        let rest = src.get(s..).unwrap_or(&[]);
        if code != 0 && len == 0 {
            // Up to the character that follows the code in the format.
            let end = rest.iter().position(|&c| c == 0 || c == at(f));
            len = end.unwrap_or(rest.len()) as i64;
        } else if code == b'.' {
            while at(f).is_ascii_digit() {
                f += 1;
            }
            if at(f) == b'*' {
                f += 1;
                a.next()?;
            }
            code = at(f);
            f += 1;
        }
        let len = len.max(0) as usize;
        let buf = &rest[..len.min(rest.len())];
        let buf = &buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())];
        s = s.wrapping_add(len);
        if matches!(code, b'z' | b'Z') && a.i + 1 >= argv.len() {
            return Err(Fail::Args);
        }
        // SAFETY: the caller guarantees each address is writable as its code needs
        // and that lists and names are readable; `d` ends in two NULs, so it is a list.
        unsafe {
            match code {
                b's' => {
                    let dst = (a.next()? as *const *mut u8).read_unaligned();
                    dst.copy_from(buf.as_ptr(), buf.len());
                    *dst.add(buf.len()) = 0;
                }
                b'c' | b'C' => {
                    let mut c = buf.first().copied().unwrap_or(0);
                    if code == b'C' {
                        c.make_ascii_uppercase();
                    }
                    *(a.next()? as *mut u8) = c;
                }
                b'z' => {
                    let dst = a.next()? as *mut i64;
                    dst.write_unaligned(lst_match(buf, a.next()? as *const u8));
                }
                b'Z' => {
                    // `DefineMatch` (Kernel/KDefine.HC:85).
                    let dst = a.next()? as *mut i64;
                    let name = a.next()? as *const u8;
                    let mut res = -1;
                    if !name.is_null() {
                        let mut d = defs(cstr(name)).ok_or(Fail::Code(code))?;
                        d.extend([0, 0]);
                        res = lst_match(buf, d.as_ptr());
                    }
                    dst.write_unaligned(res);
                }
                b'd' | b'X' | b'b' => {
                    let radix = match code {
                        b'd' => 10,
                        b'X' => 16,
                        _ => 2,
                    };
                    (a.next()? as *mut i64).write_unaligned(str2i64(buf, radix).0);
                }
                b'e' | b'f' | b'g' | b'n' => {
                    (a.next()? as *mut f64).write_unaligned(str2f64(buf).0);
                }
                b'D' => {
                    let cdt = str2date(buf, now, local_time_offset);
                    (a.next()? as *mut i64).write_unaligned(cdt);
                }
                _ => {}
            }
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{print_q, print_unq};
    use alloc::format;
    use alloc::string::String;

    /// Splits `name(args)=result`; a quoted argument loses its `%Q` escapes.
    /// The lines are bytes, not UTF-8: some arguments hold the font's infinity character.
    fn parse(line: &[u8]) -> (&str, Vec<Vec<u8>>, &str) {
        let at = line.iter().position(|&c| c == b'(').unwrap();
        let (name, b) = (core::str::from_utf8(&line[..at]).unwrap(), &line[at + 1..]);
        let (mut args, mut cur, mut quoted, mut i) = (Vec::new(), Vec::new(), false, 0);
        loop {
            match b[i] {
                b'\\' if quoted => {
                    cur.extend([b[i], b[i + 1]]);
                    i += 1;
                }
                b'"' => quoted = !quoted,
                b',' | b')' if !quoted => {
                    args.push(print_unq(&cur, 0));
                    cur.clear();
                    if b[i] == b')' {
                        return (name, args, core::str::from_utf8(&b[i + 2..]).unwrap());
                    }
                }
                c => cur.push(c),
            }
            i += 1;
        }
    }

    fn q(s: &[u8]) -> String {
        String::from_utf8(print_q(s, 0)).unwrap()
    }

    /// Recomputes every line the original printed for tools/scripts/probes/ScanRef.HC.
    #[test]
    fn reference() {
        // The probe's clock: 2023-12-15 12:00 and some seconds.
        let now = 739233i64 << 32 | 0x8000_0000;
        let lst = b"zero\0one\0@uno\0two\0twelve\0\0";
        let dname = b"ST_SCAN_REF\0";
        let defs = |n: &[u8]| (n == b"ST_SCAN_REF").then(|| b"red\0green\0@grn\0blue\0".to_vec());
        for line in include_bytes!("../tests/ref/Scan.txt").split(|&c| c == b'\n') {
            if line.is_empty() {
                continue;
            }
            let (name, a, want) = parse(line);
            let n = |i: usize| core::str::from_utf8(&a[i]).unwrap().parse::<i64>().unwrap();
            let mut v = [match name {
                "ScanC" => 0x1111,
                "ScanF" => (-1f64).to_bits() as i64,
                _ => -99,
            }; 3];
            let p = v.as_mut_ptr();
            // SAFETY: each family passes the arguments its formats need, as the probe does.
            let scan = |argv: &[i64]| match unsafe { str_scan(&a[0], &a[1], argv, &defs, now, 0) } {
                Ok(r) => r as i64,
                Err(_) => -1,
            };
            let ptrs = [p as i64, p.wrapping_add(1) as i64, p.wrapping_add(2) as i64];
            let got = match name {
                "Str2I64" => {
                    let (r, end) = str2i64(&a[0], n(1));
                    format!("{r},{end}")
                }
                "Str2F64" => {
                    let (r, end) = str2f64(&a[0]);
                    format!("{},{end}", r.to_bits() as i64)
                }
                "Str2Date" => format!("{}", str2date(&a[0], now, 0)),
                "Str2DateDay" => format!("{}", str2date(&a[0], now, 0) >> 32),
                "ScanI" => {
                    let r = scan(&ptrs[..n(2) as usize]);
                    format!("{r},{},{},{}", v[0], v[1], v[2])
                }
                "ScanL" => {
                    let r = scan(&[n(2), ptrs[0], ptrs[1]]);
                    format!("{r},{},{}", v[0], v[1])
                }
                "ScanC" => {
                    let r = scan(&ptrs[..2]);
                    format!("{r},{},{}", v[0], v[1])
                }
                "ScanF" => {
                    let r = scan(&ptrs[..2]);
                    format!("{r},{},{}", v[0], v[1])
                }
                "ScanZ" => {
                    let r = scan(&[ptrs[0], lst.as_ptr() as i64]);
                    format!("{r},{}", v[0])
                }
                "ScanDef" => {
                    let r = scan(&[ptrs[0], dname.as_ptr() as i64]);
                    format!("{r},{}", v[0])
                }
                "ScanS" => {
                    let mut b = [[b'?'; 64], [b'?'; 64]];
                    b[0][1] = 0;
                    b[1][1] = 0;
                    let bp = [b[0].as_mut_ptr(), b[1].as_mut_ptr()];
                    let r = scan(&[&bp[0] as *const _ as i64, &bp[1] as *const _ as i64]);
                    // SAFETY: both buffers hold a NUL.
                    let (s0, s1) = unsafe { (cstr(bp[0]), cstr(bp[1])) };
                    format!("{r},\"{}\",\"{}\"", q(s0), q(s1))
                }
                _ => panic!("{}", line.escape_ascii()),
            };
            // `Str2F64` scales with x87 extended precision; SSE2 may differ in the last bit.
            let bits = |s: &str| s.split_once(',').and_then(|(b, _)| b.parse::<i64>().ok());
            let near = name == "Str2F64"
                && bits(&got)
                    .zip(bits(want))
                    .is_some_and(|(g, w)| g.abs_diff(w) <= 1);
            assert!(got == want || near, "{} {got}", line.escape_ascii());
        }
    }

    #[test]
    fn format_end() {
        let none = |_: &[u8]| None;
        // SAFETY: no code that stores is reached.
        unsafe {
            assert_eq!(str_scan(b"abc", b"a%", &[], &none, 0, 0), Ok(1));
            assert_eq!(str_scan(b"abc", b"%2", &[], &none, 0, 0), Ok(2));
            let d = b"NONE\0";
            let mut v = 0i64;
            let argv = [&mut v as *mut i64 as i64, d.as_ptr() as i64];
            assert_eq!(
                str_scan(b"abc", b"%Z", &argv, &none, 0, 0),
                Err(Fail::Code(b'Z'))
            );
        }
    }
}
