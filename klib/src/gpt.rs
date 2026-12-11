//! GUID partition tables, read-only: UEFI 2.10 sections 5.2.3 (protective MBR), 5.3.2
//! (header) and 5.3.3 (entries). The original knows only MBR partitions
//! (Kernel/BlkDev/DskAddDev.HC:31-151). The checks, limits and the choice between the two
//! copies are those of docs/P7-Block-Readiness.md, "Bounded GPT validation".
//!
//! A disk is untrusted: every number read from it is checked before it is used, with
//! checked arithmetic, and nothing is read outside the blocks the reader returned.
//!
//! The module does no I/O itself. The caller passes `read(lba, buf)`, which fills a buffer
//! this module allocated. Where the array lies and how big it is come from a header, so
//! the caller cannot know which blocks to read before the header is checked. The reader
//! is asked only for LBA 0, LBA 1, the last LBA, and an array span that has already passed
//! the bounds checks. Every buffer is at most 1 MiB plus one block. Retries, timeouts, DMA
//! and the read-only enforcement of a degraded table stay with the caller.
use alloc::vec::Vec;

/// Why a disk has no usable GPT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// LBA 0 has no 0xAA55 signature: neither a GPT nor an MBR disk.
    NoMbr,
    /// A valid MBR with no protective record: the MBR partitions apply.
    NotGpt,
    /// Allowed by the specification but outside this module's limits.
    Unsupported,
    /// The protective MBR claims the disk, but no copy of the GPT is valid.
    Corrupt,
    /// A buffer could not be allocated.
    NoMemory,
    /// The reader failed.
    Io,
}

/// A used partition entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The entry's index in the array.
    pub index: u32,
    pub type_guid: [u8; 16],
    pub guid: [u8; 16],
    /// First and last block, both inclusive.
    pub start: u64,
    pub end: u64,
    /// Kept, not interpreted.
    pub attrs: u64,
    /// UTF-16LE, possibly without a terminator.
    pub name: [u16; 36],
}

/// A validated table.
#[derive(Debug)]
pub struct Gpt {
    pub disk_guid: [u8; 16],
    pub first_usable: u64,
    pub last_usable: u64,
    /// Used entries, in array order.
    pub parts: Vec<Part>,
    /// Only one copy is valid, the copies differ, or the protective MBR is stale (a grown
    /// disk). The caller must not write to the disk.
    pub degraded: bool,
}

const SIGNATURE: &[u8; 8] = b"EFI PART";
const REVISION: u32 = 0x0001_0000;
const HEADER_MIN: usize = 92;
/// `EFI_GPT_PART_ENTRY_MIN_SIZE`: the smallest array a header may declare here.
const ARRAY_MIN: u64 = 16384;
/// Project limits (docs/P7-Block-Readiness.md).
const ENTRY_SIZE_MAX: u32 = 4096;
const ENTRIES_MAX: u32 = 1024;
const ARRAY_MAX: u64 = 1 << 20;
const USED_MAX: usize = 128;

/// CRC-32 (IEEE, reflected) of the concatenation of `parts`.
pub fn crc32(parts: &[&[u8]]) -> u32 {
    parts.iter().fold(0, |c, p| crc32_more(c, p))
}

/// The CRC-32 of the bytes whose CRC-32 is `crc` followed by `part`, so a long input is
/// checked in pieces; `crc32_more(0, x)` is `crc32(&[x])`.
pub fn crc32_more(crc: u32, part: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in part {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
    }
    !c
}

fn le<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    let mut v = [0; N];
    v.copy_from_slice(&b[at..at + N]);
    v
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(le(b, at))
}

fn u64le(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(le(b, at))
}

fn zeroed(len: usize) -> Result<Vec<u8>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| Error::NoMemory)?;
    v.resize(len, 0);
    Ok(v)
}

/// True if `lba0` is an MBR with a protective record: the GPT claims the disk, whatever
/// state its tables are in, and nothing may treat it as a plain RedSea or MBR disk.
pub fn claimed(lba0: &[u8]) -> bool {
    lba0.len() >= 512
        && lba0[510..512] == [0x55, 0xAA]
        && lba0[446..510]
            .as_chunks::<16>()
            .0
            .iter()
            .any(|r| r[4] == 0xEE)
}

/// The protective MBR in LBA 0 (section 5.2.3). True if its size is stale: smaller than the
/// disk, as after the disk grew.
fn protective(b: &[u8], last: u64) -> Result<bool, Error> {
    if b[510] != 0x55 || b[511] != 0xAA {
        return Err(Error::NoMbr);
    }
    let (mut pmbr, mut others) = (None, 0);
    for r in b[446..510].as_chunks::<16>().0 {
        match r[4] {
            // "The remaining Partition Records shall each be set to zeros."
            0 if r.iter().all(|&x| x == 0) => {}
            0xEE if pmbr.is_none() => pmbr = Some(&r[..]),
            0xEE => return Err(Error::Corrupt),
            _ => others += 1,
        }
    }
    let r = pmbr.ok_or(Error::NotGpt)?;
    if others != 0 {
        return Err(Error::Unsupported); // a hybrid MBR, or a nonzero unused record
    }
    if u32le(r, 8) != 1 {
        return Err(Error::Corrupt);
    }
    // "Set to the size of the disk minus one", or 0xFFFFFFFF if that does not fit.
    let (size, want) = (u64::from(u32le(r, 12)), last.min(0xFFFF_FFFF));
    match size {
        0 => Err(Error::Corrupt),
        s if s == want => Ok(false),
        s if s < want => Ok(true),
        _ => Err(Error::Corrupt),
    }
}

/// The fields of a header that passed every check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hdr {
    alt: u64,
    first: u64,
    last: u64,
    disk_guid: [u8; 16],
    array_lba: u64,
    count: u32,
    size: u32,
    array_crc: u32,
    /// Blocks the array spans.
    array_blks: u64,
}

/// Checks the header in `b`, the block at `lba`, on a disk whose last block is `last`.
fn header(b: &[u8], lba: u64, last: u64, primary: bool) -> Result<Hdr, Error> {
    let l = b.len();
    if &b[..8] != SIGNATURE {
        return Err(Error::Corrupt);
    }
    if u32le(b, 8) != REVISION {
        return Err(Error::Unsupported);
    }
    let hs = u32le(b, 12) as usize;
    if !(HEADER_MIN..=l).contains(&hs)
        || crc32(&[&b[..16], &[0; 4], &b[20..hs]]) != u32le(b, 16)
        || u32le(b, 20) != 0
        || u64le(b, 24) != lba
    {
        return Err(Error::Corrupt);
    }
    let (count, size) = (u32le(b, 80), u32le(b, 84));
    if size < 128 || !size.is_power_of_two() {
        return Err(Error::Corrupt); // not 128 x 2^n
    }
    let bytes = u64::from(count) * u64::from(size);
    if size > ENTRY_SIZE_MAX || count > ENTRIES_MAX || !(ARRAY_MIN..=ARRAY_MAX).contains(&bytes) {
        return Err(Error::Unsupported);
    }
    let array_blks = bytes.div_ceil(l as u64);
    let (first, last_usable) = (u64le(b, 40), u64le(b, 48));
    // Room for LBA 0, both headers and both arrays outside the usable range, whichever copy
    // this is: a backup cannot claim the primary's blocks.
    let top = last.checked_sub(array_blks).ok_or(Error::Corrupt)?;
    if first > last_usable || first < 2 + array_blks || last_usable >= top {
        return Err(Error::Corrupt);
    }
    let array_lba = u64le(b, 72);
    let end = array_lba.checked_add(array_blks).ok_or(Error::Corrupt)?;
    let placed = if primary {
        array_lba >= 2 && end <= first
    } else {
        array_lba > last_usable && end <= last
    };
    if !placed {
        return Err(Error::Corrupt);
    }
    Ok(Hdr {
        alt: u64le(b, 32),
        first,
        last: last_usable,
        disk_guid: le(b, 56),
        array_lba,
        count,
        size,
        array_crc: u32le(b, 88),
        array_blks,
    })
}

/// The used entries of an array of exactly `count * size` bytes (section 5.3.3).
fn entries(h: &Hdr, arr: &[u8]) -> Result<Vec<Part>, Error> {
    if crc32(&[arr]) != h.array_crc {
        return Err(Error::Corrupt);
    }
    let mut parts: Vec<Part> = Vec::new();
    for (i, e) in arr.chunks_exact(h.size as usize).enumerate() {
        let type_guid: [u8; 16] = le(e, 0);
        if type_guid == [0; 16] {
            continue;
        }
        if parts.len() == USED_MAX {
            return Err(Error::Unsupported);
        }
        let (start, end) = (u64le(e, 32), u64le(e, 40));
        if start > end || start < h.first || end > h.last {
            return Err(Error::Corrupt);
        }
        let guid: [u8; 16] = le(e, 16);
        if guid != [0; 16] && parts.iter().any(|p| p.guid == guid) {
            return Err(Error::Corrupt);
        }
        let mut name = [0u16; 36];
        for (j, c) in name.iter_mut().enumerate() {
            *c = u16::from_le_bytes(le(e, 56 + 2 * j));
        }
        parts.try_reserve(1).map_err(|_| Error::NoMemory)?;
        parts.push(Part {
            index: i as u32,
            type_guid,
            guid,
            start,
            end,
            attrs: u64le(e, 48),
            name,
        });
    }
    let mut spans: Vec<(u64, u64)> = Vec::new();
    spans
        .try_reserve_exact(parts.len())
        .map_err(|_| Error::NoMemory)?;
    spans.extend(parts.iter().map(|p| (p.start, p.end)));
    spans.sort_unstable();
    if spans.windows(2).any(|w| w[0].1 >= w[1].0) {
        return Err(Error::Corrupt);
    }
    Ok(parts)
}

/// One copy: the header at LBA 1 or at `last`, and its array.
fn copy(
    read: &mut impl FnMut(u64, &mut [u8]) -> bool,
    l: usize,
    last: u64,
    primary: bool,
) -> Result<(Hdr, Vec<Part>), Error> {
    let lba = if primary { 1 } else { last };
    let mut b = zeroed(l)?;
    if !read(lba, &mut b) {
        return Err(Error::Io);
    }
    let h = header(&b, lba, last, primary)?;
    // At most ARRAY_MAX rounded up to a block, as `header` checked.
    let mut arr = zeroed(h.array_blks as usize * l)?;
    if !read(h.array_lba, &mut arr) {
        return Err(Error::Io);
    }
    let n = h.count as usize * h.size as usize;
    Ok((h, entries(&h, &arr[..n])?))
}

/// The GPT of a disk with blocks of `l` bytes and last block `last`. `read(lba, buf)` fills
/// `buf`, a whole number of blocks, from block `lba` on, and returns false on failure.
pub fn parse(
    l: usize,
    last: u64,
    mut read: impl FnMut(u64, &mut [u8]) -> bool,
) -> Result<Gpt, Error> {
    if l != 512 && l != 4096 {
        return Err(Error::Unsupported);
    }
    let mut b = zeroed(l)?;
    if !read(0, &mut b) {
        return Err(Error::Io);
    }
    let stale = protective(&b, last)?;
    // From here the disk is claimed: no failure sends the caller to the MBR path.
    if last < 3 {
        return Err(Error::Corrupt);
    }
    let primary = copy(&mut read, l, last, true);
    let backup = copy(&mut read, l, last, false);
    let ((h, parts), degraded) = match (primary, backup) {
        (Ok(p), Ok(b)) => {
            let same = p.0.disk_guid == b.0.disk_guid
                && (p.0.first, p.0.last) == (b.0.first, b.0.last)
                && (p.0.count, p.0.size, p.0.array_crc) == (b.0.count, b.0.size, b.0.array_crc)
                && p.0.alt == last
                && b.0.alt == 1
                && p.1 == b.1; // equal CRCs do not prove equal entries
            (p, stale || !same)
        }
        (Ok(p), Err(_)) => (p, true),
        (Err(_), Ok(b)) => (b, true),
        (Err(e), Err(_)) => return Err(e),
    };
    Ok(Gpt {
        disk_guid: h.disk_guid,
        first_usable: h.first,
        last_usable: h.last,
        parts,
        degraded,
    })
}

// Fixture IDs of docs/P7-Block-Readiness.md, "Fixtures", are the test names with `-` as `_`.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloc::vec;

    const TYPE: [u8; 16] = [0xA0; 16];

    /// A valid disk: `count` entries of 128 bytes, `parts` used, both copies in place.
    pub(crate) fn build(l: usize, blocks: u64, count: u32, parts: &[(u64, u64)]) -> Vec<u8> {
        let last = blocks - 1;
        let a = (u64::from(count) * 128).div_ceil(l as u64);
        let mut img = vec![0u8; blocks as usize * l];
        img[446 + 4] = 0xEE;
        img[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        img[446 + 12..446 + 16].copy_from_slice(&(last.min(0xFFFF_FFFF) as u32).to_le_bytes());
        img[510..512].copy_from_slice(&[0x55, 0xAA]);
        let mut arr = vec![0u8; count as usize * 128];
        for (i, &(s, e)) in parts.iter().enumerate() {
            let o = i * 128;
            arr[o..o + 16].copy_from_slice(&TYPE);
            arr[o + 16..o + 18].copy_from_slice(&(i as u16 + 1).to_le_bytes());
            arr[o + 32..o + 40].copy_from_slice(&s.to_le_bytes());
            arr[o + 40..o + 48].copy_from_slice(&e.to_le_bytes());
            arr[o + 56] = b'P';
        }
        let crc = crc32(&[&arr]);
        for (lba, alt, alba) in [(1, last, 2), (last, 1, last - a)] {
            let at = alba as usize * l;
            img[at..at + arr.len()].copy_from_slice(&arr);
            let h = &mut img[lba as usize * l..][..l];
            h[..8].copy_from_slice(SIGNATURE);
            h[8..12].copy_from_slice(&REVISION.to_le_bytes());
            h[12..16].copy_from_slice(&92u32.to_le_bytes());
            for (off, v) in [
                (24, lba),
                (32, alt),
                (40, 2 + a),
                (48, last - a - 1),
                (72, alba),
            ] {
                h[off..off + 8].copy_from_slice(&v.to_le_bytes());
            }
            h[56..72].copy_from_slice(&[0xD1; 16]);
            h[80..84].copy_from_slice(&count.to_le_bytes());
            h[84..88].copy_from_slice(&128u32.to_le_bytes());
            h[88..92].copy_from_slice(&crc.to_le_bytes());
            fix(h);
        }
        img
    }

    /// Recomputes a header's CRC over its declared size, where that fits the block.
    fn fix(h: &mut [u8]) {
        let hs = (u32le(h, 12) as usize).clamp(20, h.len());
        let crc = crc32(&[&h[..16], &[0; 4], &h[20..hs]]);
        h[16..20].copy_from_slice(&crc.to_le_bytes());
    }

    fn last(img: &[u8], l: usize) -> u64 {
        (img.len() / l) as u64 - 1
    }

    fn hdr(img: &mut [u8], l: usize, primary: bool) -> &mut [u8] {
        let lba = if primary { 1 } else { last(img, l) as usize };
        &mut img[lba * l..][..l]
    }

    /// Writes `v` at `off` in the chosen headers and fixes their CRCs.
    fn set(img: &mut [u8], l: usize, copies: &[bool], off: usize, v: &[u8]) {
        for &p in copies {
            let h = hdr(img, l, p);
            h[off..off + v.len()].copy_from_slice(v);
            fix(h);
        }
    }

    /// Changes both arrays with `f`, then fixes the array and header CRCs.
    fn arrays(img: &mut [u8], l: usize, f: impl Fn(&mut [u8])) {
        for p in [true, false] {
            let h = hdr(img, l, p);
            let (alba, n) = (u64le(h, 72) as usize, u32le(h, 80) as usize * 128);
            let arr = &mut img[alba * l..][..n];
            f(arr);
            let crc = crc32(&[arr]);
            set(img, l, &[p], 88, &crc.to_le_bytes());
        }
    }

    fn reader(img: &[u8], l: usize) -> impl FnMut(u64, &mut [u8]) -> bool + '_ {
        move |lba, buf| {
            let at = (lba as usize).checked_mul(l);
            match at.and_then(|a| img.get(a..a.checked_add(buf.len())?)) {
                Some(s) => {
                    buf.copy_from_slice(s);
                    true
                }
                None => false,
            }
        }
    }

    fn run(img: &[u8], l: usize) -> Result<Gpt, Error> {
        parse(l, last(img, l), reader(img, l))
    }

    pub(crate) const P512: [(u64, u64); 3] = [(64, 127), (128, 1023), (1024, 1500)];
    fn ok512() -> Vec<u8> {
        build(512, 2048, 128, &P512)
    }

    fn degraded(img: &[u8]) {
        let g = run(img, 512).expect("one copy is valid");
        assert!(g.degraded);
        assert_eq!(g.parts.len(), 3);
    }

    fn both(img: &mut [u8], off: usize, v: &[u8]) -> Result<Gpt, Error> {
        set(img, 512, &[true, false], off, v);
        run(img, 512)
    }

    #[test]
    fn crc_check_value() {
        assert_eq!(crc32(&[b"1234", b"56789"]), 0xCBF4_3926);
    }

    #[test]
    fn g_ok_512() {
        let g = run(&ok512(), 512).unwrap();
        assert!(!g.degraded);
        assert_eq!((g.first_usable, g.last_usable), (34, 2047 - 33));
        let spans: Vec<_> = g.parts.iter().map(|p| (p.start, p.end)).collect();
        assert_eq!(spans, P512);
        assert_eq!(g.parts[1].name[0], u16::from(b'P'));
    }

    #[test]
    fn g_ok_4096() {
        let parts = [(8, 15), (16, 100), (101, 200)];
        let g = run(&build(4096, 256, 128, &parts), 4096).unwrap();
        assert!(!g.degraded);
        assert_eq!(g.first_usable, 6);
        assert_eq!(
            g.parts.iter().map(|p| (p.start, p.end)).collect::<Vec<_>>(),
            parts
        );
    }

    #[test]
    fn g_ok_one() {
        let mut img = build(512, 2048, 128, &[(64, 127)]);
        arrays(&mut img, 512, |a| {
            for e in a.as_chunks_mut::<128>().0.iter_mut().skip(1) {
                e[16..].fill(0x5A);
            }
        });
        let g = run(&img, 512).unwrap();
        assert_eq!(g.parts.len(), 1);
        assert!(!g.degraded);
    }

    #[test]
    fn g_hdr_sig() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 0, b"EFI PARU");
        degraded(&img);
    }

    #[test]
    fn g_hdr_rev() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 8, &0x0002_0000u32.to_le_bytes());
        degraded(&img);
        set(&mut img, 512, &[false], 8, &0x0002_0000u32.to_le_bytes());
        assert_eq!(run(&img, 512).unwrap_err(), Error::Unsupported);
    }

    #[test]
    fn g_hdr_size_91() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 12, &91u32.to_le_bytes());
        degraded(&img);
    }

    #[test]
    fn g_hdr_size_gt_l() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 12, &513u32.to_le_bytes());
        degraded(&img);
    }

    #[test]
    fn g_hdr_reserved() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 20, &[1, 0, 0, 0]);
        degraded(&img);
    }

    #[test]
    fn g_hdr_crc() {
        let mut img = ok512();
        hdr(&mut img, 512, true)[16] ^= 1;
        degraded(&img);
    }

    #[test]
    fn g_hdr_mylba() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 24, &2u64.to_le_bytes());
        degraded(&img);
    }

    #[test]
    fn g_both_crc() {
        let mut img = ok512();
        hdr(&mut img, 512, true)[16] ^= 1;
        hdr(&mut img, 512, false)[16] ^= 1;
        assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt);
    }

    #[test]
    fn g_arr_crc() {
        let mut img = ok512();
        img[2 * 512 + 100] ^= 1; // unused bytes of entry 0 in the primary array
        degraded(&img);
    }

    /// Sets the entry count and size in both copies; the array must never be read. The
    /// usable range leaves room for a 2 MiB array, so only the entry rules can reject.
    fn entry_fields(count: u32, size: u32, want: Error) {
        let mut img = build(512, 16384, 128, &[(4300, 4400)]);
        set(&mut img, 512, &[true, false], 40, &4200u64.to_le_bytes());
        set(&mut img, 512, &[true, false], 48, &12000u64.to_le_bytes());
        assert!(run(&img, 512).is_ok(), "the base image must be valid");
        set(&mut img, 512, &[true, false], 80, &count.to_le_bytes());
        set(&mut img, 512, &[true, false], 84, &size.to_le_bytes());
        let mut biggest = 0;
        let mut rd = reader(&img, 512);
        let res = parse(512, 16383, |lba, buf: &mut [u8]| {
            biggest = biggest.max(buf.len());
            rd(lba, buf)
        });
        assert_eq!(res.unwrap_err(), want);
        assert_eq!(biggest, 512);
    }

    #[test]
    fn g_esize_0() {
        entry_fields(128, 0, Error::Corrupt);
    }

    #[test]
    fn g_esize_100() {
        entry_fields(128, 100, Error::Corrupt);
    }

    #[test]
    fn g_esize_192() {
        entry_fields(128, 192, Error::Corrupt);
    }

    #[test]
    fn g_esize_8192() {
        entry_fields(128, 8192, Error::Unsupported);
    }

    #[test]
    fn g_ecount_overflow() {
        entry_fields(0xFFFF_FFFF, 4096, Error::Unsupported);
        entry_fields(0xFFFF_FFFF, 128, Error::Unsupported);
        entry_fields(1024, 2048, Error::Unsupported); // 2 MiB, over the 1 MiB limit
        entry_fields(64, 128, Error::Unsupported); // 8192 bytes, under the 16384 minimum
    }

    /// Moves a copy's array, with its contents, to block `to`.
    fn move_array(img: &mut [u8], l: usize, primary: bool, to: u64) {
        let h = hdr(img, l, primary);
        let (alba, n) = (u64le(h, 72) as usize, u32le(h, 80) as usize * 128);
        img.copy_within(alba * l..alba * l + n, to as usize * l);
        set(img, l, &[primary], 72, &to.to_le_bytes());
    }

    #[test]
    fn g_arr_in_usable() {
        // Each copy alone, its array intact, so only the placement rule can fail.
        let mut img = ok512();
        move_array(&mut img, 512, true, 34);
        degraded(&img);
        let mut img = ok512();
        move_array(&mut img, 512, false, 2000);
        degraded(&img);
        move_array(&mut img, 512, true, 40);
        assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt);
    }

    #[test]
    fn g_arr_over_hdr() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 72, &1u64.to_le_bytes());
        set(&mut img, 512, &[false], 72, &(2047u64 - 31).to_le_bytes());
        assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt);
    }

    #[test]
    fn g_arr_past_end() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 72, &u64::MAX.to_le_bytes());
        set(&mut img, 512, &[false], 72, &2048u64.to_le_bytes());
        assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt);
    }

    #[test]
    fn g_usable_inverted() {
        let mut img = ok512();
        set(&mut img, 512, &[true, false], 40, &1000u64.to_le_bytes());
        assert_eq!(
            both(&mut img, 48, &900u64.to_le_bytes()).unwrap_err(),
            Error::Corrupt
        );
    }

    #[test]
    fn g_usable_past_end() {
        let mut img = ok512();
        assert_eq!(
            both(&mut img, 48, &2047u64.to_le_bytes()).unwrap_err(),
            Error::Corrupt
        );
    }

    fn part_fault(f: impl Fn(&mut [u8])) {
        let mut img = ok512();
        arrays(&mut img, 512, f);
        assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt);
    }

    #[test]
    fn g_part_inverted() {
        part_fault(|a| a[40..48].copy_from_slice(&63u64.to_le_bytes()));
    }

    #[test]
    fn g_part_outside() {
        part_fault(|a| a[128 * 2 + 40..128 * 2 + 48].copy_from_slice(&2015u64.to_le_bytes()));
        part_fault(|a| a[32..40].copy_from_slice(&33u64.to_le_bytes()));
    }

    #[test]
    fn g_part_overlap() {
        part_fault(|a| a[128 + 32..128 + 40].copy_from_slice(&127u64.to_le_bytes()));
    }

    #[test]
    fn g_part_dup_guid() {
        part_fault(|a| a.copy_within(16..32, 128 + 16));
    }

    #[test]
    fn g_part_129() {
        let parts: Vec<_> = (0..129).map(|i| (100 + i, 100 + i)).collect();
        let img = build(512, 2048, 256, &parts);
        assert_eq!(run(&img, 512).unwrap_err(), Error::Unsupported);
        let img = build(512, 2048, 256, &parts[..128]);
        assert_eq!(run(&img, 512).unwrap().parts.len(), 128);
    }

    #[test]
    fn g_mbr_none() {
        let mut img = ok512();
        img[446 + 4] = 0;
        assert_eq!(run(&img, 512).unwrap_err(), Error::NotGpt);
        img[510] = 0;
        assert_eq!(run(&img, 512).unwrap_err(), Error::NoMbr);
    }

    #[test]
    fn g_mbr_hybrid() {
        let mut img = ok512();
        img[446 + 16 + 4] = 0x0C;
        assert_eq!(run(&img, 512).unwrap_err(), Error::Unsupported);
        img[446 + 16 + 4] = 0xEE;
        assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt);
        // A type-zero record with other bytes set is not an unused record.
        let mut img = ok512();
        img[462 + 8] = 123;
        assert_eq!(run(&img, 512).unwrap_err(), Error::Unsupported);
    }

    #[test]
    fn g_mbr_size() {
        for size in [0u32, 2048, 0xFFFF_FFFF] {
            let mut img = ok512();
            img[446 + 12..446 + 16].copy_from_slice(&size.to_le_bytes());
            assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt, "size {size}");
        }
        let mut img = ok512();
        img[446 + 8] = 2;
        assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt);
    }

    #[test]
    fn claimed_disks() {
        let mut img = ok512();
        assert!(claimed(&img[..512]));
        assert!(claimed(&img[..4096]));
        hdr(&mut img, 512, true)[16] ^= 1; // a damaged table still claims the disk
        assert!(claimed(&img[..512]));
        assert!(!claimed(&img[..511]));
        img[446 + 4] = 0x0C;
        assert!(!claimed(&img[..512]));
        img[446 + 48 + 4] = 0xEE; // any record
        assert!(claimed(&img[..512]));
        img[510] = 0;
        assert!(!claimed(&img[..512]));
    }

    #[test]
    fn g_mbr_saturated() {
        // 0xFFFFFFFF is right exactly when the last LBA does not fit in 32 bits.
        assert_eq!(protective(&ok512()[..512], 2047), Ok(false));
        let mut b = ok512()[..512].to_vec();
        b[446 + 12..446 + 16].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert_eq!(protective(&b, 0xFFFF_FFFF), Ok(false));
        assert_eq!(protective(&b, 0x1_0000_0000), Ok(false));
        assert_eq!(protective(&b, 0xFFFF_FFFE), Err(Error::Corrupt));
    }

    #[test]
    fn g_backup_metadata() {
        let mut img = ok512();
        hdr(&mut img, 512, true)[16] ^= 1;
        set(&mut img, 512, &[false], 40, &0u64.to_le_bytes());
        arrays(&mut img, 512, |a| {
            a[32..40].copy_from_slice(&0u64.to_le_bytes())
        });
        hdr(&mut img, 512, true)[16] ^= 1; // `arrays` fixed it; break it again
        assert_eq!(run(&img, 512).unwrap_err(), Error::Corrupt);
    }

    #[test]
    fn g_trunc_k() {
        let img = ok512();
        for k in 1..2048 {
            let res = run(&img[..k * 512], 512);
            assert!(res.is_err(), "prefix of {k} blocks was accepted");
        }
        assert!(!run(&img, 512).unwrap().degraded);
    }

    #[test]
    fn g_grown() {
        let mut img = ok512();
        img.resize(img.len() + 64 * 512, 0);
        degraded(&img);
    }

    #[test]
    fn g_wrong_l() {
        let img = ok512();
        assert_eq!(run(&img, 4096).unwrap_err(), Error::Corrupt);
        assert_eq!(
            parse(1024, 1023, reader(&img, 1024)).unwrap_err(),
            Error::Unsupported
        );
    }

    #[test]
    fn alternate_lba_mismatch() {
        let mut img = ok512();
        set(&mut img, 512, &[true], 32, &2046u64.to_le_bytes());
        degraded(&img);
    }

    /// The reader fails past block `k` of an intact disk: arrays and the backup header
    /// become unreadable while the geometry stays valid.
    #[test]
    fn g_trunc_read() {
        let img = ok512();
        for k in 0..=2048u64 {
            let mut rd = reader(&img, 512);
            let res = parse(512, 2047, |lba, buf: &mut [u8]| {
                lba + (buf.len() / 512) as u64 <= k && rd(lba, buf)
            });
            match k {
                0..34 => assert_eq!(res.unwrap_err(), Error::Io, "k={k}"),
                34..2048 => assert!(res.unwrap().degraded, "k={k}"),
                _ => assert!(!res.unwrap().degraded),
            }
        }
    }

    /// Backup entry 0 starts at 65, not 64; name bytes 58..62 are chosen so the array CRC
    /// stays 0xC48EA280, so the copies agree on every header field.
    #[test]
    fn g_crc_collision() {
        let mut img = ok512();
        let at = 2015 * 512;
        let crc = crc32(&[&img[at..at + 16384]]);
        img[at + 32] = 65;
        img[at + 58..at + 62].copy_from_slice(&[151, 166, 29, 231]);
        assert_eq!(crc32(&[&img[at..at + 16384]]), crc);
        assert_eq!(crc, 0xC48E_A280);
        let g = run(&img, 512).unwrap();
        assert!(g.degraded);
        assert_eq!(g.parts[0].start, 64, "the primary copy is used");
    }

    #[test]
    fn copies_differ() {
        let mut img = ok512();
        set(&mut img, 512, &[false], 56, &[0xD2; 16]);
        degraded(&img);
    }
}
