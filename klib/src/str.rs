//! The string functions of Kernel/StrA.HC and Kernel/StrB.HC. A string is its bytes
//! without the terminating NUL, and a read past its end sees that NUL. A list is its
//! entries, each followed by a NUL; the empty entry that ends it is implied.
use crate::hc::{
    LMF_EXACT, LMF_IGNORE_CASE, SFF_IGNORE_CASE, SFF_WHOLE_LABELS_AFTER, SFF_WHOLE_LABELS_BEFORE,
    SUF_REM_CTRL_CHARS, SUF_REM_LEADING, SUF_REM_SPACES, SUF_REM_TRAILING, SUF_S2T,
    SUF_SAFE_DOLLAR, SUF_SCALE_INDENT, SUF_SINGLE_SPACE, SUF_T2S, SUF_TO_LOWER, SUF_TO_UPPER,
};
use alloc::vec::Vec;

const F: u32 = 0xFFFFFFFF;

// The character bitmaps (Kernel/StrA.HC:324-395): bit `ch` is set for a member. They
// cover 0 to 511 because the lexer indexes them with token codes.
pub static CHAR_BMP_ALPHA: [u32; 16] = [
    0, 0, 0x87FFFFFF, 0x07FFFFFE, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_ALPHA_NUMERIC: [u32; 16] = [
    0, 0x03FF0000, 0x87FFFFFF, 0x07FFFFFE, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_ALPHA_NUMERIC_NO_AT: [u32; 16] = [
    0, 0x03FF0000, 0x87FFFFFE, 0x07FFFFFE, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_WORD: [u32; 16] = [
    0, 0x03FF0080, 0x87FFFFFE, 0x07FFFFFE, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_FILENAME: [u32; 16] = [
    0, 0x03FF73FB, 0xEFFFFFFF, 0x6FFFFFFF, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_DEC_NUMERIC: [u32; 16] =
    [0, 0x03FF0000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub static CHAR_BMP_HEX_NUMERIC: [u32; 16] = [
    0, 0x03FF0000, 0x7E, 0x7E, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_WHITE_SPACE: [u32; 16] =
    [0x80002600, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub static CHAR_BMP_NON_EOL_WHITE_SPACE: [u32; 16] =
    [0x80000200, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub static CHAR_BMP_ZERO_CR_NL_CURSOR: [u32; 16] =
    [0x00002421, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub static CHAR_BMP_ZERO_TAB_CR_NL_CURSOR: [u32; 16] =
    [0x00002621, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub static CHAR_BMP_ZERO_TAB_CR_NL_CURSOR_DOLLAR: [u32; 16] =
    [0x00002621, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
pub static CHAR_BMP_MACRO: [u32; 16] = [
    0x80002600, 0xFFFFFFDF, F, 0x7FFFFFFF, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_PRINTABLE: [u32; 16] = [
    0x80002600, F, F, 0x7FFFFFFF, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_DISPLAYABLE: [u32; 16] = [
    0x80000000, F, F, 0x7FFFFFFF, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
/// `CHAR_BMP_DISPLAYABLE` without the dollar sign.
pub static CHAR_BMP_SAFE_DOLLAR: [u32; 16] = [
    0x80000000, 0xFFFFFFEF, F, 0x7FFFFFFF, F, F, F, F, 0, 0, 0, 0, 0, 0, 0, 0,
];
pub static CHAR_BMP_NON_EOL: [u32; 16] = [0xFFFFDBFE, F, F, F, F, F, F, F, F, F, F, F, F, F, F, F];

/// `Bt` on a character bitmap.
fn bt(bmp: &[u32; 16], ch: u8) -> bool {
    bmp[usize::from(ch >> 5)] >> (ch & 31) & 1 != 0
}

/// The byte at `i`, or the terminating NUL.
fn at(s: &[u8], i: usize) -> u8 {
    s.get(i).copied().unwrap_or(0)
}

/// `StrPrintHex` (Kernel/StrA.HC:1): the low `width` hex digits of `num`. Digits past
/// the sixteenth repeat the sign. A negative `width`, which runs away in the original,
/// gives nothing.
pub fn str_print_hex(num: i64, width: i64) -> Vec<u8> {
    let digit = |i: i64| b"0123456789ABCDEF"[(num >> (4 * i.min(16)).min(63) & 15) as usize];
    (0..width).rev().map(digit).collect()
}

/// `StrCmp` (Kernel/StrA.HC:85): -1, 0 or 1; bytes compare unsigned.
pub fn str_cmp(st1: &[u8], st2: &[u8]) -> i64 {
    st1.cmp(st2) as i64
}

/// `StrICmp` (Kernel/StrA.HC:116): `StrCmp` with `a` to `z` taken as upper case.
pub fn str_icmp(st1: &[u8], st2: &[u8]) -> i64 {
    let up = |s: &[u8]| s.to_ascii_uppercase();
    str_cmp(&up(st1), &up(st2))
}

/// The first `n` bytes of `s`. `n` is an unsigned count in the original, so a negative
/// one means all of them.
fn head(s: &[u8], n: i64) -> &[u8] {
    &s[..s.len().min(n as usize)]
}

/// `StrNCmp` (Kernel/StrA.HC:153): `StrCmp` of the first `n` bytes.
pub fn str_ncmp(st1: &[u8], st2: &[u8], n: i64) -> i64 {
    str_cmp(head(st1, n), head(st2, n))
}

/// `StrNICmp` (Kernel/StrA.HC:182): `StrICmp` of the first `n` bytes.
pub fn str_nicmp(st1: &[u8], st2: &[u8], n: i64) -> i64 {
    str_icmp(head(st1, n), head(st2, n))
}

/// `StrMatch` (Kernel/StrA.HC:222): where `needle` first occurs in `haystack`. An empty
/// needle is found at the start.
pub fn str_match(needle: &[u8], haystack: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// `StrIMatch` (Kernel/StrA.HC:261): `StrMatch` ignoring the case of `a` to `z`.
pub fn str_imatch(needle: &[u8], haystack: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

/// `LstMatch` (Kernel/StrA.HC:416): the number of the list entry that `needle` equals
/// or, without `LMF_EXACT`, starts; -1 if there is none, -2 if it starts more than one.
/// An entry starting with `@` is an alias of the entry before it. An equal entry only
/// wins when it comes before the second partial match; the original's `exact_match` is
/// never set.
pub fn lst_match(needle: &[u8], lst: &[u8], flags: i64) -> i64 {
    let up = |c: u8| {
        if flags & LMF_IGNORE_CASE != 0 {
            c.to_ascii_uppercase()
        } else {
            c
        }
    };
    let (mut h, mut sub, mut res) = (0, 0, -1);
    while at(lst, h) != 0 {
        if lst[h] == b'@' {
            sub -= 1;
            h += 1;
        }
        let mut p = 0;
        while p < needle.len() && up(needle[p]) == up(at(lst, h)) {
            p += 1;
            h += 1;
        }
        if p == needle.len() {
            if at(lst, h) == 0 {
                return sub;
            }
            if res != -1 {
                res = -2;
            } else if flags & LMF_EXACT == 0 {
                res = sub;
            }
        }
        while at(lst, h) != 0 {
            h += 1;
        }
        h += 1;
        sub += 1;
    }
    res
}

/// `StrOcc` (Kernel/StrA.HC:462): how often the character `ch` occurs.
pub fn str_occ(src: &[u8], ch: i64) -> i64 {
    src.iter().filter(|&&c| i64::from(c) == ch).count() as i64
}

/// `Spaces2Tabs` (Kernel/StrA.HC:472): `src` with runs of spaces that reach a tab stop
/// replaced by tabs, and the number of bytes saved. The original's test for one space
/// in column 7 before a tab (line 494) can never hold, so it is left out.
pub fn spaces2tabs(src: &[u8]) -> (Vec<u8>, i64) {
    let mut dst = Vec::new();
    let (mut chged, mut col, mut s) = (0, 0, 0);
    loop {
        let mut s2 = s;
        while at(src, s2) == b' ' {
            s2 += 1;
        }
        let mut space_cnt = (s2 - s) as i64;
        while col + space_cnt >= 8 {
            let n = 8 - col;
            if n == 1 {
                dst.push(b' ');
            } else {
                dst.push(b'\t');
                chged += n - 1;
            }
            space_cnt -= n;
            col = 0;
        }
        let ch = at(src, s2);
        if ch == b'\t' {
            chged += space_cnt;
            dst.push(ch);
            col = 0;
        } else {
            dst.resize(dst.len() + space_cnt as usize, b' ');
            if ch == 0 {
                return (dst, chged);
            }
            dst.push(ch);
            col = (col + space_cnt + 1) % 8;
        }
        s = s2 + 1;
    }
}

/// `StrUtil` (Kernel/StrA.HC:519): edits `s` in place as the `SUF_` flags say, except
/// `SUF_T2S` and `SUF_SCALE_INDENT`, which are `mstr_util`'s. `SUF_REM_TRAILING` never
/// removes the first byte.
pub fn str_util(s: &mut Vec<u8>, flags: i64) {
    let ws = |c: u8| bt(&CHAR_BMP_WHITE_SPACE, c);
    let mut o = Vec::new();
    let mut i = 0;
    if flags & SUF_REM_LEADING != 0 {
        while ws(at(s, i)) {
            i += 1;
        }
    }
    while i < s.len() {
        let ch = s[i];
        i += 1;
        if !ws(ch) {
            if flags & SUF_REM_CTRL_CHARS == 0 || ch >= 31 {
                o.push(ch);
            }
        } else if flags & SUF_REM_SPACES == 0 {
            o.push(if flags & SUF_SINGLE_SPACE != 0 {
                b' '
            } else {
                ch
            });
            while flags & SUF_SINGLE_SPACE != 0 && ws(at(s, i)) {
                i += 1;
            }
        }
    }
    if flags & SUF_REM_TRAILING != 0 {
        while o.len() > 1 && ws(o[o.len() - 1]) {
            o.pop();
        }
    }
    if flags & SUF_TO_UPPER != 0 {
        o.make_ascii_uppercase();
    }
    if flags & SUF_TO_LOWER != 0 {
        o.make_ascii_lowercase();
    }
    if flags & SUF_SAFE_DOLLAR != 0 {
        for c in &mut o {
            if !bt(&CHAR_BMP_SAFE_DOLLAR, *c) {
                *c = b'.';
            }
        }
    }
    if flags & SUF_S2T != 0 {
        o = spaces2tabs(&o).0;
    }
    *s = o;
}

/// `StrFirstOcc` (Kernel/StrA.HC:567): the first byte that is one of `marker`.
pub fn str_first_occ(src: &[u8], marker: &[u8]) -> Option<usize> {
    src.iter().position(|c| marker.contains(c))
}

/// `StrFirstRem` (Kernel/StrA.HC:577): removes the part of `src` up to and including
/// the first marker, or all of it, and returns that part without the marker.
pub fn str_first_rem(src: &mut Vec<u8>, marker: &[u8]) -> Vec<u8> {
    match str_first_occ(src, marker) {
        Some(i) => {
            let rest = src.split_off(i + 1);
            src.pop();
            core::mem::replace(src, rest)
        }
        None => core::mem::take(src),
    }
}

/// `StrLastOcc` (Kernel/StrA.HC:594): the last byte that is one of `marker`.
pub fn str_last_occ(src: &[u8], marker: &[u8]) -> Option<usize> {
    src.iter().rposition(|c| marker.contains(c))
}

/// `StrLastRem` (Kernel/StrA.HC:604): cuts `src` at the last marker and returns what
/// followed it; without a marker it returns all of `src` and leaves it empty.
pub fn str_last_rem(src: &mut Vec<u8>, marker: &[u8]) -> Vec<u8> {
    match str_last_occ(src, marker) {
        Some(i) => {
            let dst = src.split_off(i + 1);
            src.pop();
            dst
        }
        None => core::mem::take(src),
    }
}

/// `StrFind` (Kernel/StrA.HC:619): `StrMatch` or `StrIMatch` that, with the
/// `SFF_WHOLE_LABELS_` flags, rejects a match with a letter or digit next to it. When
/// both tests reject one match the search resumes two bytes on, not one, as in the
/// original.
pub fn str_find(needle: &[u8], haystack: &[u8], flags: i64) -> Option<usize> {
    let alnum = |i: usize| bt(&CHAR_BMP_ALPHA_NUMERIC, at(haystack, i));
    let mut h = 0;
    loop {
        h += if flags & SFF_IGNORE_CASE != 0 {
            str_imatch(needle, &haystack[h..])?
        } else {
            str_match(needle, &haystack[h..])?
        };
        let before = flags & SFF_WHOLE_LABELS_BEFORE != 0 && h != 0 && alnum(h - 1);
        if before {
            h += 1;
            if at(haystack, h) == 0 {
                return None;
            }
        }
        if flags & SFF_WHOLE_LABELS_AFTER != 0 && alnum(h + needle.len()) {
            h += 1;
            if at(haystack, h) == 0 {
                return None;
            }
        } else if !before {
            return Some(h);
        }
    }
}

/// `WildMatch` (Kernel/StrA.HC:651): matches `*` and `?`. The character after a `*` is
/// taken literally, and only the last `*` is retried, once.
pub fn wild_match(test: &[u8], wild: &[u8]) -> bool {
    let (mut t, mut w) = (0, 0);
    let mut fall_back = None;
    loop {
        let mut ch1 = at(test, t);
        t += 1;
        if ch1 == 0 {
            return matches!(at(wild, w), 0 | b'*');
        }
        let mut ch2 = at(wild, w);
        w += 1;
        if ch2 == 0 {
            return false;
        }
        if ch2 == b'*' {
            fall_back = Some((w - 1, t));
            ch2 = at(wild, w);
            w += 1;
            if ch2 == 0 {
                return true;
            }
            while ch2 != ch1 {
                ch1 = at(test, t);
                t += 1;
                if ch1 == 0 {
                    return false;
                }
            }
        } else if ch2 != b'?' && ch1 != ch2 {
            match fall_back.take() {
                Some(f) => (w, t) = f,
                None => return false,
            }
        }
    }
}

/// `Tabs2Spaces` (Kernel/StrB.HC:1): tabs expanded to stops of eight.
pub fn tabs2spaces(src: &[u8]) -> Vec<u8> {
    let mut dst = Vec::new();
    for &ch in src {
        if ch == b'\t' {
            dst.resize((dst.len() + 8) & !7, b' ');
        } else {
            dst.push(ch);
        }
    }
    dst
}

/// `ScaleIndent` (Kernel/StrB.HC:35): the leading indentation multiplied by the factor
/// and written as tabs, then spaces. A negative product gives no tabs and its low three
/// bits as spaces.
pub fn scale_indent(src: &[u8], indent_scale_factor: f64) -> Vec<u8> {
    let (mut col, mut i) = (0i64, 0);
    loop {
        match at(src, i) {
            b'\t' => col = (col + 8) & -8,
            b' ' => col += 1,
            _ => break,
        }
        i += 1;
    }
    let col = crate::to_i64(crate::round(indent_scale_factor * col as f64));
    let mut dst = Vec::new();
    dst.resize((col / 8).max(0) as usize, b'\t');
    dst.resize(dst.len() + (col & 7) as usize, b' ');
    dst.extend_from_slice(&src[i..]);
    dst
}

/// `MStrUtil` (Kernel/StrB.HC:58): `StrUtil` on a copy, then `SUF_T2S` and
/// `SUF_SCALE_INDENT`.
pub fn mstr_util(src: &[u8], flags: i64, indent_scale_factor: f64) -> Vec<u8> {
    let mut dst = src.to_vec();
    str_util(&mut dst, flags);
    if flags & SUF_T2S != 0 {
        dst = tabs2spaces(&dst);
    }
    if flags & SUF_SCALE_INDENT != 0 {
        dst = scale_indent(&dst, indent_scale_factor);
    }
    dst
}

/// `ScanFlags` (Kernel/StrB.HC:123): for each `+Name` in `src` sets, and for each
/// `-Name` clears, the bit of `dst` with the number `LstMatch` gives the name in `lst`.
/// False where the original throws `'ScanFlag'`: an unknown or ambiguous name, and here
/// also a bit outside `dst`. The bits of the names before it stay changed.
pub fn scan_flags(dst: &mut [u8], lst: &[u8], src: &[u8]) -> bool {
    let mut s = 0;
    while let Some(i) = src[s..].iter().position(|c| matches!(c, b'+' | b'-')) {
        let set = src[s + i] == b'+';
        s += i + 1;
        if s == src.len() {
            break;
        }
        let end = |c: &u8| matches!(c, b'+' | b'-' | b' ' | 31);
        let n = src[s..].iter().position(end).unwrap_or(src.len() - s);
        let bit = lst_match(&src[s..s + n], lst, 0);
        s += n;
        let Some(b) = usize::try_from(bit).ok().and_then(|i| dst.get_mut(i / 8)) else {
            return false;
        };
        if set {
            *b |= 1 << (bit & 7);
        } else {
            *b &= !(1 << (bit & 7));
        }
    }
    true
}

/// `StrPrintFlags` (Kernel/StrB.HC:177): `+Name` for each set bit, lowest first.
pub fn str_print_flags(lst: &[u8], flags: i64) -> Vec<u8> {
    let mut l = lst.to_vec();
    l.extend([0, 0]);
    let mut dst = Vec::new();
    for i in (0..64).filter(|i| flags >> i & 1 != 0) {
        dst.push(b'+');
        // SAFETY: `l` ends in two NULs, so it is a list that ends in an empty entry.
        dst.extend(unsafe { crate::cstr(crate::lst_sub(i, l.as_ptr())) });
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::{String, ToString};

    /// The arguments of a probe line: strings unquoted, numbers as their text.
    fn args(s: &str) -> Vec<Vec<u8>> {
        let (b, mut v, mut i) = (s.as_bytes(), Vec::new(), 0);
        while i < b.len() {
            let start = i;
            if b[i] == b'"' {
                i += 1;
                while b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                v.push(crate::print_unq(&b[start + 1..i], 0));
                i += 2;
            } else {
                while i < b.len() && b[i] != b',' {
                    i += 1;
                }
                v.push(b[start..i].to_vec());
                i += 1;
            }
        }
        v
    }

    fn n(a: &[u8]) -> i64 {
        core::str::from_utf8(a).unwrap().parse().unwrap()
    }

    /// A list as the probe prints it, with `|` after each entry.
    fn l(a: &[u8]) -> Vec<u8> {
        a.iter().map(|&c| if c == b'|' { 0 } else { c }).collect()
    }

    fn q(s: &[u8]) -> String {
        format!(
            "\"{}\"",
            String::from_utf8(crate::print_q(s, crate::DOLLAR)).unwrap()
        )
    }

    fn ix(i: Option<usize>) -> String {
        i.map_or(-1, |i| i as i64).to_string()
    }

    fn bmp(name: &str) -> &'static [u32; 16] {
        match name {
            "char_bmp_alpha" => &CHAR_BMP_ALPHA,
            "char_bmp_alpha_numeric" => &CHAR_BMP_ALPHA_NUMERIC,
            "char_bmp_alpha_numeric_no_at" => &CHAR_BMP_ALPHA_NUMERIC_NO_AT,
            "char_bmp_word" => &CHAR_BMP_WORD,
            "char_bmp_filename" => &CHAR_BMP_FILENAME,
            "char_bmp_dec_numeric" => &CHAR_BMP_DEC_NUMERIC,
            "char_bmp_hex_numeric" => &CHAR_BMP_HEX_NUMERIC,
            "char_bmp_white_space" => &CHAR_BMP_WHITE_SPACE,
            "char_bmp_non_eol_white_space" => &CHAR_BMP_NON_EOL_WHITE_SPACE,
            "char_bmp_zero_cr_nl_cursor" => &CHAR_BMP_ZERO_CR_NL_CURSOR,
            "char_bmp_zero_tab_cr_nl_cursor" => &CHAR_BMP_ZERO_TAB_CR_NL_CURSOR,
            "char_bmp_zero_tab_cr_nl_cursor_dollar" => &CHAR_BMP_ZERO_TAB_CR_NL_CURSOR_DOLLAR,
            "char_bmp_macro" => &CHAR_BMP_MACRO,
            "char_bmp_printable" => &CHAR_BMP_PRINTABLE,
            "char_bmp_displayable" => &CHAR_BMP_DISPLAYABLE,
            "char_bmp_safe_dollar" => &CHAR_BMP_SAFE_DOLLAR,
            "char_bmp_non_eol" => &CHAR_BMP_NON_EOL,
            _ => panic!("{name}"),
        }
    }

    /// Recomputes every line that tools/scripts/probes/StrRef.HC printed on the
    /// reference machine.
    #[test]
    fn reference() {
        let mut lines = 0;
        for line in include_str!("../tests/ref/Str.txt").lines() {
            lines += 1;
            let Some((name, rest)) = line.split_once('(') else {
                let (name, want) = line.split_once('=').unwrap();
                let got: String = bmp(name).iter().map(|w| format!("{w:08X}")).collect();
                assert_eq!(got, want, "{name}");
                continue;
            };
            let (a, want) = rest.split_once(")=").unwrap();
            let a = args(a);
            let got = match name {
                "StrCmp" => str_cmp(&a[0], &a[1]).to_string(),
                "StrICmp" => str_icmp(&a[0], &a[1]).to_string(),
                "StrNCmp" => str_ncmp(&a[0], &a[1], n(&a[2])).to_string(),
                "StrNICmp" => str_nicmp(&a[0], &a[1], n(&a[2])).to_string(),
                "StrMatch" => ix(str_match(&a[0], &a[1])),
                "StrIMatch" => ix(str_imatch(&a[0], &a[1])),
                "StrFind" => ix(str_find(&a[0], &a[1], n(&a[2]))),
                "WildMatch" => i64::from(wild_match(&a[0], &a[1])).to_string(),
                "StrOcc" => str_occ(&a[0], n(&a[1])).to_string(),
                "StrFirstOcc" => ix(str_first_occ(&a[0], &a[1])),
                "StrLastOcc" => ix(str_last_occ(&a[0], &a[1])),
                "StrFirstRem" | "StrLastRem" => {
                    let mut src = a[0].clone();
                    let dst = if name == "StrFirstRem" {
                        str_first_rem(&mut src, &a[1])
                    } else {
                        str_last_rem(&mut src, &a[1])
                    };
                    format!("{},{}", q(&dst), q(&src))
                }
                "StrUtil" => {
                    let mut s = a[0].clone();
                    str_util(&mut s, n(&a[1]));
                    q(&s)
                }
                "Spaces2Tabs" => {
                    let (dst, chged) = spaces2tabs(&a[0]);
                    format!("{chged},{}", q(&dst))
                }
                "Tabs2Spaces" => q(&tabs2spaces(&a[0])),
                "ScaleIndent" => q(&scale_indent(&a[0], n(&a[1]) as f64 / 100.0)),
                "MStrUtil" => q(&mstr_util(&a[0], n(&a[1]), n(&a[2]) as f64 / 100.0)),
                "LstMatch" => lst_match(&a[0], &l(&a[1]), n(&a[2])).to_string(),
                "LstSub" => {
                    let mut lst = l(&a[1]);
                    lst.extend([0, 0]);
                    // SAFETY: `lst` ends in two NULs, so it is a list with its empty entry.
                    let p = unsafe { crate::lst_sub(n(&a[0]), lst.as_ptr()) };
                    ix((!p.is_null()).then(|| p as usize - lst.as_ptr() as usize))
                }
                "ScanFlags" => {
                    let mut f = n(&a[0]).to_le_bytes();
                    if scan_flags(&mut f, &l(&a[1]), &a[2]) {
                        i64::from_le_bytes(f).to_string()
                    } else {
                        "throw".into()
                    }
                }
                "StrPrintFlags" => q(&str_print_flags(&l(&a[0]), n(&a[1]))),
                "StrPrintHex" => q(&str_print_hex(n(&a[0]), n(&a[1]))),
                "Str2I64" => {
                    let (v, end) = crate::scan::str2i64(&a[0], n(&a[1]));
                    format!("{v},{end}")
                }
                "Str2F64" => {
                    let (v, end) = crate::scan::str2f64(&a[0]);
                    format!("{:016X},{end}", v.to_bits())
                }
                _ => panic!("{name}"),
            };
            assert_eq!(got, want, "{line}");
        }
        assert_eq!(lines, 1714);
    }
}
