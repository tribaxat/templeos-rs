//! The `.Z` codec of Kernel/Compress.HC: an LZW variant that recycles table entries one
//! at a time once the table is full.
//!
//! The original keeps its state in a `CArcCtrl` with pointers between entries and can
//! stop and resume in the middle of a buffer. `ExpandBuf` and `CompressBuf` never resume,
//! so the state here is private and uses indexes; index 0 stands for a null pointer,
//! because the table entries start at 128 or 256. A compressed buffer comes from disk:
//! every size in its header and every code is checked, and bad data is `Throw::Compress`.
use crate::dsk::Throw;
use crate::hc::{ARC_BITS_MAX, CHeapCtrl, CT_7_BIT, CT_8_BIT, CT_NONE};
use crate::mem::log::malloc;
use alloc::vec;
use alloc::vec::Vec;

/// `sizeof(CArcCompress)`: `compressed_size`, `expanded_size`, `compression_type`.
pub const HEADER: usize = 17;
const ENTRIES: usize = 1 << ARC_BITS_MAX;

/// The part of `CArcCtrl` that both directions use (Kernel/KernelA.HH, `CArcCtrl`).
struct Arc {
    basecode: Vec<u16>,
    ch: Vec<u8>,
    /// The next entry with the same `basecode`.
    next: Vec<u16>,
    /// `hash[code]`: the first entry whose `basecode` is `code`.
    hash: Vec<u16>,
    min_table_entry: usize,
    cur_entry: usize,
    next_entry: usize,
    cur_bits_in_use: usize,
    next_bits_in_use: usize,
    free_idx: usize,
    free_limit: usize,
    entry_used: bool,
}

impl Arc {
    /// `ArcCtrlNew` (Compress.HC:226).
    fn new(compression_type: i64) -> Arc {
        let min_bits = if compression_type == CT_7_BIT { 7 } else { 8 };
        let mut c = Arc {
            basecode: vec![0; ENTRIES],
            ch: vec![0; ENTRIES],
            next: vec![0; ENTRIES],
            hash: vec![0; ENTRIES],
            min_table_entry: 1 << min_bits,
            cur_entry: 0,
            next_entry: 0,
            cur_bits_in_use: 0,
            next_bits_in_use: min_bits + 1,
            free_idx: 1 << min_bits,
            free_limit: 2 << min_bits,
            entry_used: true,
        };
        let _ = c.entry_get(); // the table is not full yet, so it cannot fail
        c.entry_used = true;
        c
    }

    /// `ArcEntryGet` (Compress.HC:4-99). False when no entry can be recycled, which only
    /// a damaged stream causes; the original searches forever.
    fn entry_get(&mut self) -> bool {
        if !self.entry_used {
            return true;
        }
        let mut i = self.free_idx;
        self.entry_used = false;
        self.cur_entry = self.next_entry;
        self.cur_bits_in_use = self.next_bits_in_use;
        if (self.next_bits_in_use as i64) < ARC_BITS_MAX {
            self.next_entry = i;
            i += 1;
            if i == self.free_limit {
                self.next_bits_in_use += 1;
                self.free_limit = 1 << self.next_bits_in_use;
            }
        } else {
            let mut tries = 0;
            loop {
                i += 1;
                if i == self.free_limit {
                    i = self.min_table_entry;
                }
                if self.hash[i] == 0 {
                    break;
                }
                tries += 1;
                if tries > ENTRIES {
                    return false;
                }
            }
            self.next_entry = i;
            // Unlink it from the entries that share its basecode.
            let base = self.basecode[i] as usize;
            if self.hash[base] as usize == i {
                self.hash[base] = self.next[i];
            } else {
                let mut p = self.hash[base] as usize;
                while p != 0 {
                    if self.next[p] as usize == i {
                        self.next[p] = self.next[i];
                        break;
                    }
                    p = self.next[p] as usize;
                }
            }
        }
        self.free_idx = i;
        true
    }

    /// Defines the current entry as `basecode` followed by `ch` (Compress.HC:140-146).
    fn define(&mut self, basecode: usize, ch: u8) {
        let e = self.cur_entry;
        self.entry_used = true;
        self.basecode[e] = basecode as u16;
        self.ch[e] = ch;
        self.next[e] = self.hash[basecode];
        self.hash[basecode] = e as u16;
    }
}

/// The checked header of a compressed buffer: its type and expanded size. `arc` is all the
/// bytes that are known to belong to the buffer; `compressed_size` may not claim more.
/// The original checks only the type, and the expanded size against the mapped memory
/// (Compress.HC:256).
fn header(arc: &[u8]) -> Result<(i64, usize), Throw> {
    let field = |at: usize| -> Option<i64> {
        Some(i64::from_le_bytes(arc.get(at..at + 8)?.try_into().ok()?))
    };
    let (Some(compressed), Some(expanded), Some(&kind)) = (field(0), field(8), arc.get(16)) else {
        return Err(Throw::Compress);
    };
    let kind = i64::from(kind);
    let body = arc.len() - HEADER;
    // A code is at least 8 bits and stands for fewer bytes than the table has entries.
    let most = if kind == CT_NONE {
        body
    } else {
        body.saturating_mul(ENTRIES)
    };
    if !(CT_NONE..=CT_8_BIT).contains(&kind)
        || compressed < HEADER as i64
        || compressed as u64 > arc.len() as u64
        || expanded < 0
        || expanded as u64 > most as u64
    {
        return Err(Throw::Compress);
    }
    Ok((kind, expanded as usize))
}

/// `ArcExpandBuf` (Compress.HC:164) for a whole buffer: fills `dst`, whose length is the
/// expanded size, from the codes of `arc`. A stream that ends early is an error; the
/// original leaves the rest of the result unset.
fn expand(arc: &[u8], kind: i64, dst: &mut [u8]) -> Result<(), Throw> {
    if kind == CT_NONE {
        dst.copy_from_slice(&arc[HEADER..HEADER + dst.len()]);
        return Ok(());
    }
    let compressed = i64::from_le_bytes(arc[..8].try_into().map_err(|_| Throw::Compress)?);
    let src_size = (compressed as usize) << 3;
    let mut src_pos = HEADER << 3;
    let mut c = Arc::new(kind);
    // `BFieldExtU32`: a code spans at most three bytes.
    let mut read = |bits: usize| -> Option<usize> {
        if src_pos + bits > src_size {
            return None;
        }
        let at = src_pos >> 3;
        let b = |i: usize| arc.get(at + i).map_or(0, |&b| b as usize);
        let v = (b(0) | b(1) << 8 | b(2) << 16) >> (src_pos & 7) & ((1 << bits) - 1);
        src_pos += bits;
        Some(v)
    };
    if dst.is_empty() {
        return Ok(());
    }
    let mut stk = [0u8; ENTRIES];
    let mut lastcode = read(c.next_bits_in_use).ok_or(Throw::Compress)?;
    dst[0] = lastcode as u8;
    let mut dst_pos = 1;
    c.entry_get();
    let mut last_ch = lastcode as u8;
    while dst_pos < dst.len() {
        let basecode = read(c.next_bits_in_use).ok_or(Throw::Compress)?;
        let mut sp = 0;
        let mut code = if c.cur_entry == basecode {
            stk[0] = last_ch; // the entry being defined: the last string plus its first byte
            sp = 1;
            lastcode
        } else {
            basecode
        };
        while code >= c.min_table_entry {
            // A damaged stream can link entries in a ring; a sound one never fills the stack.
            *stk.get_mut(sp).ok_or(Throw::Compress)? = c.ch[code];
            sp += 1;
            code = c.basecode[code] as usize;
        }
        *stk.get_mut(sp).ok_or(Throw::Compress)? = code as u8;
        sp += 1;
        last_ch = code as u8;
        c.define(lastcode, last_ch);
        if !c.entry_get() {
            return Err(Throw::Compress);
        }
        // The original keeps what does not fit for its next call; there is none here.
        while dst_pos < dst.len() && sp > 0 {
            sp -= 1;
            dst[dst_pos] = stk[sp];
            dst_pos += 1;
        }
        lastcode = basecode;
    }
    Ok(())
}

/// `ExpandBuf` (Compress.HC:249): the expanded bytes of the compressed buffer `arc` in a
/// new allocation of `hc`, with a zero behind them, and their count. `arc` is the bytes
/// the caller knows to be readable, for a file its whole content.
///
/// # Safety
/// `hc` is a live heap control.
pub unsafe fn expand_buf(arc: &[u8], hc: *mut CHeapCtrl) -> Result<(*mut u8, i64), Throw> {
    let (kind, size) = header(arc)?;
    // SAFETY: a non-null result has `size + 1` writable bytes, which are set before the
    // slice is made.
    unsafe {
        let res = malloc(size as i64 + 1, hc);
        if res.is_null() {
            return Err(Throw::OutMem);
        }
        res.write_bytes(0, size + 1);
        if let Err(e) = expand(arc, kind, core::slice::from_raw_parts_mut(res, size)) {
            crate::mem::log::free(res);
            return Err(e);
        }
        Ok((res, size as i64))
    }
}

/// `CompressBuf` (Compress.HC:281) into a vector: the header and the codes, or the header
/// and a copy of `src` when the codes would be longer.
pub fn compress(src: &[u8]) -> Vec<u8> {
    let stored = |src: &[u8]| {
        let mut arc = vec![0; HEADER];
        arc.extend_from_slice(src);
        finish(arc, CT_NONE, src.len())
    };
    if src.is_empty() {
        return stored(src); // the original reads one byte behind the empty buffer and stores
    }
    // `ArcDetermineCompressionType` (Compress.HC:103)
    let kind = if src.iter().any(|b| b & 0x80 != 0) {
        CT_8_BIT
    } else {
        CT_7_BIT
    };
    let mut c = Arc::new(kind);
    let dst_size = (src.len() + HEADER) << 3;
    // `BFieldOrU32` writes four bytes, so the last code can reach past `dst_size`.
    let mut dst = vec![0u8; src.len() + HEADER + 4];
    let mut dst_pos = HEADER << 3;
    let mut put = |dst_pos: usize, code: usize| {
        let at = dst_pos >> 3;
        let v = u32::from_le_bytes([dst[at], dst[at + 1], dst[at + 2], dst[at + 3]])
            | (code as u32) << (dst_pos & 7);
        dst[at..at + 4].copy_from_slice(&v.to_le_bytes());
    };
    // `ArcCompressBuf` (Compress.HC:111)
    let mut basecode = src[0] as usize;
    let mut src_pos = 1;
    'outer: while src_pos < src.len() && dst_pos + c.cur_bits_in_use <= dst_size {
        c.entry_get();
        let ch = loop {
            if src_pos >= src.len() {
                break 'outer;
            }
            let ch = src[src_pos];
            src_pos += 1;
            let mut e = c.hash[basecode] as usize;
            while e != 0 && c.ch[e] != ch {
                e = c.next[e] as usize;
            }
            if e == 0 {
                break ch;
            }
            basecode = e;
        };
        put(dst_pos, basecode);
        dst_pos += c.cur_bits_in_use;
        c.define(basecode, ch);
        basecode = ch as usize;
    }
    // `ArcFinishCompression` (Compress.HC:153)
    if dst_pos + c.cur_bits_in_use > dst_size || src_pos != src.len() {
        return stored(src);
    }
    put(dst_pos, basecode);
    dst_pos += c.next_bits_in_use;
    dst.truncate((dst_pos + 7) >> 3);
    finish(dst, kind, src.len())
}

/// Fills in the header of a compressed buffer.
fn finish(mut arc: Vec<u8>, kind: i64, expanded: usize) -> Vec<u8> {
    let size = arc.len() as i64;
    arc[..8].copy_from_slice(&size.to_le_bytes());
    arc[8..16].copy_from_slice(&(expanded as i64).to_le_bytes());
    arc[16] = kind as u8;
    arc
}

/// `CompressBuf` (Compress.HC:281): `src` compressed, in a new allocation of `hc`. Its
/// first eight bytes hold its size.
///
/// # Safety
/// `hc` is a live heap control.
pub unsafe fn compress_buf(src: &[u8], hc: *mut CHeapCtrl) -> Result<*mut u8, Throw> {
    let arc = compress(src);
    // SAFETY: a non-null result has `arc.len()` writable bytes.
    unsafe {
        let res = malloc(arc.len() as i64, hc);
        if res.is_null() {
            return Err(Throw::OutMem);
        }
        res.copy_from_nonoverlapping(arc.as_ptr(), arc.len());
        Ok(res)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::tests::heap;

    fn expanded(arc: &[u8]) -> Result<Vec<u8>, Throw> {
        let (kind, size) = header(arc)?;
        let mut out = vec![0; size];
        expand(arc, kind, &mut out)?;
        Ok(out)
    }

    /// Bytes that fill the table and make the coder recycle entries.
    fn noise(n: usize, mask: u8) -> Vec<u8> {
        let mut x = 12345u32;
        (0..n)
            .map(|i| {
                x = x.wrapping_mul(1103515245).wrapping_add(12345);
                if i % 7 < 3 {
                    b'a'
                } else {
                    (x >> 16) as u8 & mask
                }
            })
            .collect()
    }

    #[test]
    fn round_trip() {
        let cases: [(Vec<u8>, i64); 7] = [
            (vec![], CT_NONE),
            (b"a".to_vec(), CT_7_BIT),
            (
                b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
                CT_7_BIT,
            ),
            (vec![0x80; 4000], CT_8_BIT),
            (noise(200_000, 0x7F), CT_7_BIT),
            (noise(200_000, 0xFF), CT_8_BIT),
            ((0..=255).collect(), CT_NONE),
        ];
        for (src, kind) in cases {
            let arc = compress(&src);
            assert_eq!(arc[16] as i64, kind, "{} bytes", src.len());
            assert_eq!(expanded(&arc).as_deref(), Ok(&src[..]));
        }
    }

    #[test]
    fn heap_results() {
        let (_ram, _bp, hc) = heap(4000);
        let src = noise(5000, 0x7F);
        // SAFETY: the heap is live; each result is checked and read within its size.
        unsafe {
            let arc = compress_buf(&src, hc).unwrap();
            let size = (arc as *const i64).read_unaligned() as usize;
            let (res, n) = expand_buf(core::slice::from_raw_parts(arc, size), hc).unwrap();
            assert_eq!(
                core::slice::from_raw_parts(res, n as usize + 1),
                [&src[..], &[0]].concat()
            );
        }
    }

    /// `tests/ref/Compress.txt` is what `tools/scripts/probes/CompressRef.HC` printed on
    /// the reference machine: `CompressBuf(mode,size,seed)=type,compressed size,hash,1`
    /// and, for a short result, its bytes.
    #[test]
    fn reference() {
        let mut lines = 0;
        for line in include_str!("../tests/ref/Compress.txt").lines() {
            let (call, want) = line.split_once(")=").unwrap();
            let args: Vec<usize> = call["CompressBuf(".len()..]
                .split(',')
                .map(|x| x.parse().unwrap())
                .collect();
            let mut seed = args[2] as i64;
            let mut nxt = || {
                seed = (seed * 1103515245 + 12345) & 0x7FFF_FFFF;
                seed >> 16
            };
            let src: Vec<u8> = (0..args[1])
                .map(|_| match args[0] {
                    0 => b'a',
                    1 => b'a' + (nxt() % 4) as u8,
                    2 => 0xC0 + (nxt() % 6) as u8,
                    3 => nxt() as u8,
                    _ if nxt() % 5 != 0 => b'a' + (nxt() % 26) as u8,
                    _ => b' ',
                })
                .collect();
            let arc = compress(&src);
            let hash = arc.iter().fold(0u32, |h, &b| h.wrapping_mul(33) + b as u32);
            let mut got = alloc::format!("{},{},{hash:X},1", arc[16], arc.len());
            if arc.len() <= 64 {
                got.push(',');
                arc.iter()
                    .for_each(|b| got.push_str(&alloc::format!("{b:02X}")));
            }
            assert_eq!(got, want, "{call}");
            assert_eq!(expanded(&arc).as_deref(), Ok(&src[..]), "{call}");
            lines += 1;
        }
        assert_eq!(lines, 160);
    }

    #[test]
    fn damaged_buffers_are_errors() {
        let good = compress(&noise(50_000, 0x7F));
        assert!(good.len() > 4000);
        for cut in [0, 1, 16, 17, 18, 100, good.len() - 1] {
            assert_eq!(expanded(&good[..cut]), Err(Throw::Compress), "cut at {cut}");
        }
        let with = |at: usize, val: &[u8]| {
            let mut bad = good.clone();
            bad[at..at + val.len()].copy_from_slice(val);
            expanded(&bad)
        };
        assert_eq!(with(16, &[0]), Err(Throw::Compress));
        assert_eq!(with(16, &[4]), Err(Throw::Compress));
        assert_eq!(with(0, &16i64.to_le_bytes()), Err(Throw::Compress));
        assert_eq!(with(0, &i64::MIN.to_le_bytes()), Err(Throw::Compress));
        assert_eq!(with(8, &(-1i64).to_le_bytes()), Err(Throw::Compress));
        assert_eq!(with(8, &i64::MAX.to_le_bytes()), Err(Throw::Compress));
        assert_eq!(with(8, &60_000i64.to_le_bytes()), Err(Throw::Compress)); // codes run out
        // Any bytes as codes: an error or some output, never a panic.
        for seed in 0..200u8 {
            let mut bad = good.clone();
            for (i, b) in bad[HEADER..].iter_mut().enumerate() {
                *b = (i as u8).wrapping_mul(seed).wrapping_add(seed ^ *b);
            }
            let _ = expanded(&bad);
            bad[16] = CT_8_BIT as u8;
            let _ = expanded(&bad);
        }
    }
}
