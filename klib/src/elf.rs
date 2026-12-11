//! Static position-independent ELF images of decision D15: ELF64 little-endian x86-64
//! `ET_DYN`, no interpreter, no needed libraries, `R_X86_64_RELATIVE` relocations only.
//! The application loader of AD7 (#40, decision I62) admits an image with `check_app`; the
//! experimental AD5 runner (`kernel/src/ad5.rs`) uses `check` and `load` without the ABI note.
//! Runtime metadata is read through the program headers only (`PT_DYNAMIC`, `PT_NOTE`);
//! section headers are ignored. Every offset, size and address is checked before use, so a
//! hostile image is rejected with a reason instead of reading or writing outside the file or
//! the destination. Every rule is checked by `check`; `load` only lays out a checked image.
//! An image is read through [`Src`]: a slice, or a file the kernel reads a window at a time,
//! so loading an installed application never holds its whole file in the kernel heap (X1).

/// Largest image `check` accepts, in bytes of memory.
pub const MAX_SIZE: u64 = 16 << 20;
/// Alignment the destination must have; no segment may ask for more.
pub const ALIGN: u64 = 4096;
const MAX_PHDRS: u64 = 16;
/// Relocations `check` accepts at most (#134's L04).
pub const MAX_RELAS: u64 = 262_144;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const PT_NOTE: u32 = 4;
const PT_TLS: u32 = 7;
const PT_GNU_STACK: u32 = 0x6474_E551;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;
const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const DT_RELAENT: u64 = 9;
const DT_FLAGS: u64 = 30;
const DF_TEXTREL: u64 = 4;
const R_X86_64_RELATIVE: u64 = 8;
/// The ABI note: name `TempleOS`, this type, and a 4-byte version as its descriptor.
const NOTE_NAME: &[u8] = b"TempleOS\0";
const NT_ABI: u64 = 1;

/// What a loader must reserve for an image.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    /// Bytes of memory from address 0 of the image to the end of its last `PT_LOAD`.
    pub size: usize,
    /// Offset of the entry point from the load address.
    pub entry: usize,
    /// The version its ABI note names, if it has one.
    pub abi: Option<u32>,
}

type R<T> = Result<T, &'static str>;

/// Where an image is read from.
pub trait Src {
    /// Bytes of the image.
    fn size(&self) -> u64;
    /// Fills `buf` from offset `off`; the caller has checked that both lie inside the image.
    fn read(&mut self, off: u64, buf: &mut [u8]) -> R<()>;
}

impl Src for &[u8] {
    fn size(&self) -> u64 {
        self.len() as u64
    }

    fn read(&mut self, off: u64, buf: &mut [u8]) -> R<()> {
        let at = usize::try_from(off).map_err(|_| "read outside the file")?;
        let part = at.checked_add(buf.len()).and_then(|end| self.get(at..end));
        buf.copy_from_slice(part.ok_or("read outside the file")?);
        Ok(())
    }
}

impl<S: Src + ?Sized> Src for &mut S {
    fn size(&self) -> u64 {
        (**self).size()
    }

    fn read(&mut self, off: u64, buf: &mut [u8]) -> R<()> {
        (**self).read(off, buf)
    }
}

/// The `n` (at most 8) bytes at `off` as a little-endian number.
fn num(f: &mut impl Src, off: u64, n: usize) -> R<u64> {
    let mut b = [0u8; 8];
    let inside = off.checked_add(n as u64).is_some_and(|end| end <= f.size());
    if !inside {
        return Err("read outside the file");
    }
    f.read(off, &mut b[..n])?;
    Ok(u64::from_le_bytes(b))
}

/// A program header: type, flags, file offset, address, file size, memory size, alignment.
struct Phdr {
    ty: u32,
    flags: u32,
    off: u64,
    vaddr: u64,
    filesz: u64,
    memsz: u64,
}

/// The checked header and program headers, and the relocation table as (file offset, count).
struct Parsed {
    image: Image,
    loads: [Option<Phdr>; MAX_PHDRS as usize],
    rela: (u64, u64),
}

/// The ABI note among the notes at `off..off + len` of `f`, which lies inside the file, or
/// `abi` when there is none. Other notes are skipped.
fn abi_note(f: &mut impl Src, off: u64, len: u64, abi: Option<u32>) -> R<Option<u32>> {
    let (mut o, mut abi) = (0, abi);
    while o < len {
        if len - o < 12 {
            return Err("malformed note");
        }
        let at = off + o;
        let (name, desc, ty) = (num(f, at, 4)?, num(f, at + 4, 4)?, num(f, at + 8, 4)?);
        // Both sizes are below 2^32, so this cannot overflow.
        let size = 12 + name.next_multiple_of(4) + desc.next_multiple_of(4);
        if size > len - o {
            return Err("malformed note");
        }
        // The name lies in the note, which lies in the file.
        let mut n = [0u8; NOTE_NAME.len()];
        let named = name == n.len() as u64 && f.read(at + 12, &mut n).is_ok() && n == NOTE_NAME;
        if ty == NT_ABI && named {
            if desc != 4 || abi.is_some() {
                return Err("malformed or repeated ABI note");
            }
            abi = Some(num(f, at + 12 + name.next_multiple_of(4), 4)? as u32);
        }
        o += size;
    }
    Ok(abi)
}

fn parse(f: &mut impl Src) -> R<Parsed> {
    let id = num(f, 0, 8).unwrap_or(0).to_le_bytes();
    if &id[..4] != b"\x7fELF" || f.size() < 64 {
        return Err("not an ELF file");
    }
    if id[4] != 2 || id[5] != 1 || id[6] != 1 {
        return Err("not ELF64 little-endian version 1");
    }
    // EI_OSABI (byte 7) is ignored: rust-lld sets it to GNU when a section is retained with
    // `#[used]`, as the ABI note is.
    if num(f, 16, 2)? != 3 || num(f, 18, 2)? != 0x3E {
        return Err("not an x86-64 ET_DYN image");
    }
    if num(f, 20, 4)? != 1 || num(f, 52, 2)? != 64 {
        return Err("bad e_version or e_ehsize");
    }
    let (entry, phoff) = (num(f, 24, 8)?, num(f, 32, 8)?);
    let (phent, phnum) = (num(f, 54, 2)?, num(f, 56, 2)?);
    if phent != 56 || phnum == 0 || phnum > MAX_PHDRS {
        return Err("bad program header table");
    }
    let mut loads: [Option<Phdr>; MAX_PHDRS as usize] = Default::default();
    let (mut size, mut entry_ok, mut dynamic, mut abi) = (0, false, None, None);
    // The write and execute flags of the last `PT_LOAD`.
    let mut access = None;
    for i in 0..phnum {
        let o = phoff
            .checked_add(56 * i)
            .ok_or("bad program header table")?;
        let p = Phdr {
            ty: num(f, o, 4)? as u32,
            flags: num(f, o + 4, 4)? as u32,
            off: num(f, o + 8, 8)?,
            vaddr: num(f, o + 16, 8)?,
            filesz: num(f, o + 32, 8)?,
            memsz: num(f, o + 40, 8)?,
        };
        let align = num(f, o + 48, 8)?;
        let file_end = p
            .off
            .checked_add(p.filesz)
            .ok_or("segment outside the file")?;
        if file_end > f.size() {
            return Err("segment outside the file");
        }
        match p.ty {
            PT_INTERP => return Err("PT_INTERP present"),
            PT_TLS => return Err("PT_TLS present"),
            PT_GNU_STACK if p.flags & PF_X != 0 => return Err("executable stack requested"),
            PT_DYNAMIC if dynamic.is_some() => return Err("two PT_DYNAMIC"),
            PT_DYNAMIC => dynamic = Some((p.off, p.filesz)),
            // Read from the file; a note need not lie in a PT_LOAD.
            PT_NOTE => abi = abi_note(f, p.off, p.filesz, abi)?,
            PT_LOAD => {
                let end = p.vaddr.checked_add(p.memsz).ok_or("image too large")?;
                if p.filesz > p.memsz || end > MAX_SIZE {
                    return Err("bad or too large PT_LOAD");
                }
                // 0 and 1 mean no alignment; anything else must be a power of two.
                if align > ALIGN || (align > 1 && !align.is_power_of_two()) {
                    return Err("segment alignment over 4096 or not a power of two");
                }
                if p.flags & PF_R == 0 {
                    return Err("segment without read access");
                }
                if p.flags & (PF_W | PF_X) == PF_W | PF_X {
                    return Err("writable and executable segment");
                }
                if p.vaddr < size {
                    return Err("PT_LOAD segments overlap or are out of order");
                }
                // Each page is mapped with one access, so segments that differ share none.
                let a = p.flags & (PF_W | PF_X);
                if size.next_multiple_of(ALIGN) > p.vaddr && access.is_some_and(|b| b != a) {
                    return Err("segments of different access share a page");
                }
                (size, access) = (end, Some(a));
                // Not in the zero-filled tail, which holds no code.
                entry_ok |= p.flags & PF_X != 0 && p.vaddr <= entry && entry < p.vaddr + p.filesz;
                loads[i as usize] = Some(p);
            }
            _ => {}
        }
    }
    if !entry_ok {
        return Err("entry not in an executable PT_LOAD");
    }
    let mut rela = [None; 3]; // DT_RELA, DT_RELASZ, DT_RELAENT
    if let Some((off, len)) = dynamic {
        for i in 0..len / 16 {
            let tag = num(f, off + 16 * i, 8)?;
            let val = num(f, off + 16 * i + 8, 8)?;
            match tag {
                0 => break,
                DT_RELA | DT_RELASZ | DT_RELAENT => {
                    let slot = &mut rela[(tag - DT_RELA) as usize];
                    if slot.replace(val).is_some() {
                        return Err("repeated relocation entry");
                    }
                }
                // DT_NEEDED, DT_PLTRELSZ, DT_REL, DT_RELSZ, DT_RELENT, DT_TEXTREL, DT_JMPREL,
                // DT_RELRSZ, DT_RELR, DT_RELRENT
                1 | 2 | 17 | 18 | 19 | 22 | 23 | 35 | 36 | 37 => {
                    return Err("needed library, text, REL, RELR or PLT relocations");
                }
                // DT_INIT, DT_FINI, DT_INIT_ARRAY, DT_FINI_ARRAY, DT_PREINIT_ARRAY: nothing runs them.
                12 | 13 | 25 | 26 | 32 => return Err("initialisers or finalisers present"),
                DT_FLAGS if val & DF_TEXTREL != 0 => return Err("DF_TEXTREL set"),
                _ => {}
            }
        }
    }
    let rela = match rela {
        [None, None, _] => (0, 0),
        [Some(_), Some(sz), Some(24)] if sz / 24 > MAX_RELAS => {
            return Err("too many relocations");
        }
        [Some(addr), Some(sz), Some(24)] if sz % 24 == 0 => {
            // The table must be file data of one PT_LOAD.
            let p = loads
                .iter()
                .flatten()
                .find(|p| {
                    p.vaddr <= addr
                        && addr
                            .checked_add(sz)
                            .is_some_and(|e| e <= p.vaddr + p.filesz)
                })
                .ok_or("relocation table not in a PT_LOAD's file data")?;
            (p.off + (addr - p.vaddr), sz / 24)
        }
        _ => return Err("DT_RELA, DT_RELASZ and DT_RELAENT 24 are required together"),
    };
    for i in 0..rela.1 {
        let e = rela.0 + 24 * i;
        if num(f, e + 8, 8)? != R_X86_64_RELATIVE {
            return Err("relocation other than R_X86_64_RELATIVE");
        }
        // The eight bytes it writes lie in one writable PT_LOAD.
        let at = num(f, e, 8)?;
        let inside = |s: &&Phdr| {
            s.vaddr <= at
                && at
                    .checked_add(8)
                    .is_some_and(|end| end <= s.vaddr + s.memsz)
        };
        match loads.iter().flatten().find(inside) {
            None => return Err("relocation outside the image's segments"),
            Some(s) if s.flags & PF_W == 0 => return Err("relocation into a read-only segment"),
            Some(_) => {}
        }
    }
    Ok(Parsed {
        image: Image {
            size: size as usize,
            entry: entry as usize,
            abi,
        },
        loads,
        rela,
    })
}

/// Checks `f` against the rules above and says how much memory it needs.
pub fn check(mut f: impl Src) -> R<Image> {
    Ok(parse(&mut f)?.image)
}

/// `check` for an application of the modern profile, whose ABI note must name the version of
/// `sys` (I62).
pub fn check_app(f: impl Src) -> R<Image> {
    let image = check(f)?;
    match image.abi {
        Some(crate::sys::VERSION) => Ok(image),
        Some(_) => Err("unsupported ABI version"),
        None => Err("no ABI note"),
    }
}

/// The `PT_LOAD` segments of a checked image as (address, memory size, executable, writable),
/// in ascending order, for a loader that maps each page with its segment's access.
pub fn segments(mut f: impl Src) -> R<impl Iterator<Item = (u64, u64, bool, bool)>> {
    let p = parse(&mut f)?;
    Ok(p.loads
        .into_iter()
        .flatten()
        .map(|s| (s.vaddr, s.memsz, s.flags & PF_X != 0, s.flags & PF_W != 0)))
}

/// Lays `f` out for address `base` through `put(offset, bytes)`, which stores bytes at that
/// offset of a zeroed destination of `Image::size` bytes: copies each `PT_LOAD`'s file data
/// and applies every relocation, all inside the segments. Returns the number of relocations.
pub fn load(mut f: impl Src, base: u64, mut put: impl FnMut(usize, &[u8]) -> R<()>) -> R<usize> {
    let p = parse(&mut f)?;
    if !base.is_multiple_of(ALIGN) {
        return Err("destination not aligned");
    }
    let mut buf = [0u8; 512];
    for s in p.loads.iter().flatten() {
        // `parse` checked both ranges.
        let mut done = 0;
        while done < s.filesz {
            let n = (s.filesz - done).min(buf.len() as u64) as usize;
            f.read(s.off + done, &mut buf[..n])?;
            put((s.vaddr + done) as usize, &buf[..n])?;
            done += n as u64;
        }
    }
    let (table, count) = p.rela;
    for i in 0..count {
        let e = table + 24 * i;
        // `parse` checked the entry and that its target lies in a segment.
        let (at, addend) = (num(&mut f, e, 8)? as usize, num(&mut f, e + 16, 8)?);
        put(at, &base.wrapping_add(addend).to_le_bytes())?;
    }
    Ok(count as usize)
}

/// `load` into `dest`, which it zeroes first; too small a destination is an error.
pub fn load_into(f: &[u8], dest: &mut [u8], base: u64) -> R<usize> {
    let size = check(f)?.size;
    dest.get_mut(..size).ok_or("destination too small")?.fill(0);
    load(f, base, |at, b| {
        dest[at..at + b.len()].copy_from_slice(b);
        Ok(())
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    const DYN: usize = 288;
    const RELA: usize = 352;
    const NOTE: usize = 376;
    const ENTRY: usize = 404;
    /// Where the data segment starts in the file; its one word is the relocation's target.
    const DATA: usize = 408;
    const LEN: usize = 416;
    /// The data segment's address: the page after the code.
    const DATA_VA: usize = 0x1000;
    const BSS: usize = 32;
    const SIZE: usize = DATA_VA + LEN - DATA + BSS;
    /// Where each program header starts: code `PT_LOAD`, data `PT_LOAD`, `PT_DYNAMIC`,
    /// `PT_NOTE`.
    const PH: [usize; 4] = [64, 120, 176, 232];

    fn put(f: &mut [u8], o: usize, v: u64, n: usize) {
        f[o..o + n].copy_from_slice(&v.to_le_bytes()[..n]);
    }

    fn ph(f: &mut [u8], o: usize, ty: u64, flags: u64, off: u64, sz: u64, mem: u64) {
        put(f, o, ty, 4);
        put(f, o + 4, flags, 4);
        put(f, o + 8, off, 8);
        put(f, o + 16, off, 8);
        put(f, o + 32, sz, 8);
        put(f, o + 40, mem, 8);
        put(f, o + 48, 4096, 8);
    }

    /// A read-and-execute `PT_LOAD` over the file up to `DATA`, a read-and-write `PT_LOAD` of
    /// the rest at `DATA_VA` plus `BSS` bytes, a `PT_DYNAMIC` with one relocation that puts
    /// base + 0x40 at `DATA_VA`, and a `PT_NOTE` naming ABI 1.
    pub(crate) fn good() -> Vec<u8> {
        let mut f = std::vec![0u8; LEN];
        f[..8].copy_from_slice(b"\x7fELF\x02\x01\x01\x00");
        put(&mut f, 16, 3, 2);
        put(&mut f, 18, 0x3E, 2);
        put(&mut f, 20, 1, 4);
        put(&mut f, 24, ENTRY as u64, 8);
        put(&mut f, 32, 64, 8);
        put(&mut f, 52, 64, 2);
        put(&mut f, 54, 56, 2);
        put(&mut f, 56, 4, 2);
        ph(&mut f, PH[0], 1, 5, 0, DATA as u64, DATA as u64);
        let data = (LEN - DATA) as u64;
        ph(&mut f, PH[1], 1, 6, DATA as u64, data, data + BSS as u64);
        put(&mut f, PH[1] + 16, DATA_VA as u64, 8);
        ph(&mut f, PH[2], 2, 6, DYN as u64, 64, 64);
        ph(&mut f, PH[3], 4, 4, NOTE as u64, 28, 28);
        for (i, (tag, val)) in [(7, RELA as u64), (8, 24), (9, 24), (0, 0)]
            .into_iter()
            .enumerate()
        {
            put(&mut f, DYN + 16 * i, tag, 8);
            put(&mut f, DYN + 16 * i + 8, val, 8);
        }
        put(&mut f, RELA, DATA_VA as u64, 8);
        put(&mut f, RELA + 8, 8, 8);
        put(&mut f, RELA + 16, 0x40, 8);
        for (i, v) in [9, 4, 1].into_iter().enumerate() {
            put(&mut f, NOTE + 4 * i, v, 4);
        }
        f[NOTE + 12..NOTE + 21].copy_from_slice(NOTE_NAME);
        put(&mut f, NOTE + 24, 1, 4);
        f[ENTRY] = 0xC3;
        f
    }

    fn try_load(f: &[u8]) -> R<Vec<u8>> {
        let img = check(f)?;
        let mut dest = std::vec![0xAAu8; img.size];
        load_into(f, &mut dest, 0x10_0000)?;
        Ok(dest)
    }

    #[test]
    fn loads_and_relocates() {
        let f = good();
        let want = Image {
            size: SIZE,
            entry: ENTRY,
            abi: Some(1),
        };
        assert_eq!(check(&f[..]), Ok(want));
        assert!(check_app(&f[..]).is_ok());
        let d = try_load(&f).unwrap();
        assert_eq!(&d[DATA_VA..DATA_VA + 8], &0x10_0040u64.to_le_bytes());
        assert_eq!(d[ENTRY], 0xC3);
        assert!(d[DATA..DATA_VA].iter().all(|&b| b == 0));
        assert!(d[DATA_VA + 8..].iter().all(|&b| b == 0));
        let segs: Vec<_> = segments(&f[..]).unwrap().collect();
        let data = (LEN - DATA + BSS) as u64;
        assert_eq!(
            segs,
            [
                (0, DATA as u64, true, false),
                (DATA_VA as u64, data, false, true)
            ]
        );
        let mut small = std::vec![0u8; SIZE - 1];
        assert!(load_into(&f, &mut small, 0x10_0000).is_err());
        let mut dest = std::vec![0u8; SIZE];
        assert!(load_into(&f, &mut dest, 0x10_0008).is_err());
    }

    #[test]
    fn rejects_with_reason() {
        type Edit = fn(&mut Vec<u8>);
        let cases: [(Edit, &str); 25] = [
            (|f| put(f, 56, 17, 2), "bad program header table"),
            (|f| put(f, 20, 2, 4), "bad e_version or e_ehsize"),
            (|f| put(f, 52, 56, 2), "bad e_version or e_ehsize"),
            (
                |f| f.copy_within(PH[2]..PH[2] + 56, PH[3]),
                "two PT_DYNAMIC",
            ),
            (
                |f| put(f, DYN + 8, 2 * LEN as u64, 8),
                "relocation table not in a PT_LOAD's file data",
            ),
            (
                |f| put(f, DYN + 24, 25, 8),
                "DT_RELA, DT_RELASZ and DT_RELAENT 24 are required together",
            ),
            (
                |f| put(f, DYN + 24, 24 * (MAX_RELAS + 1), 8),
                "too many relocations",
            ),
            (
                |f| put(f, PH[0] + 48, 24, 8),
                "segment alignment over 4096 or not a power of two",
            ),
            (
                |f| put(f, PH[0] + 4, 7, 4),
                "writable and executable segment",
            ),
            (|f| put(f, PH[0] + 4, 1, 4), "segment without read access"),
            (|f| put(f, PH[0] + 4, 0, 4), "segment without read access"),
            (
                |f| put(f, PH[0] + 4, 6, 4),
                "entry not in an executable PT_LOAD",
            ),
            (
                |f| ph(f, PH[2], 1, 6, DYN as u64, 64, 64),
                "PT_LOAD segments overlap or are out of order",
            ),
            // The data segment moved onto the code segment's last page.
            (
                |f| put(f, PH[1] + 16, DATA as u64, 8),
                "segments of different access share a page",
            ),
            (
                |f| ph(f, PH[2], PT_GNU_STACK as u64, 7, 0, 0, 0),
                "executable stack requested",
            ),
            (
                |f| put(f, RELA + 8, 1, 8),
                "relocation other than R_X86_64_RELATIVE",
            ),
            (
                |f| put(f, RELA, (SIZE - 4) as u64, 8),
                "relocation outside the image's segments",
            ),
            (
                |f| put(f, RELA, u64::MAX - 3, 8),
                "relocation outside the image's segments",
            ),
            (
                |f| put(f, RELA, ENTRY as u64 - 8, 8),
                "relocation into a read-only segment",
            ),
            (|f| put(f, PH[3] + 32, 11, 8), "malformed note"),
            (|f| put(f, NOTE, 0xFFFF_FFFF, 4), "malformed note"),
            (|f| put(f, NOTE + 4, 8, 4), "malformed note"),
            (|f| put(f, PH[3] + 32, 13, 8), "malformed note"),
            (|f| put(f, NOTE + 4, 0, 4), "malformed or repeated ABI note"),
            (
                |f| put(f, PH[3] + 8, LEN as u64 - 27, 8),
                "segment outside the file",
            ),
        ];
        for (edit, want) in cases {
            let mut f = good();
            edit(&mut f);
            assert_eq!(check(&f[..]), Err(want), "{want}");
        }
        // EI_OSABI is ignored (rust-lld sets GNU for a retained section).
        let mut f = good();
        f[7] = 3;
        assert!(check_app(&f[..]).is_ok());
    }

    /// A segment of the same access may share the previous one's last page.
    #[test]
    fn same_access_shares_a_page() {
        let mut f = good();
        ph(&mut f, PH[2], 1, 6, DYN as u64, 64, 64);
        put(&mut f, PH[2] + 16, SIZE as u64, 8);
        let segs: Vec<_> = segments(&f[..]).unwrap().collect();
        assert_eq!(segs[2], (SIZE as u64, 64, false, true));
    }

    #[test]
    fn abi_versions() {
        let version = |v: Option<u32>| {
            let mut f = good();
            match v {
                Some(v) => put(&mut f, NOTE + 24, v as u64, 4),
                None => put(&mut f, PH[3], 0, 4), // PT_NULL
            }
            check_app(&f[..]).map(|i| i.abi)
        };
        assert_eq!(version(Some(1)), Ok(Some(1)));
        for v in [0, 2, u32::MAX] {
            assert_eq!(version(Some(v)), Err("unsupported ABI version"));
        }
        assert_eq!(version(None), Err("no ABI note"));
        // Another owner's note of the same type is skipped.
        let mut f = good();
        f[NOTE + 12] = b't';
        assert_eq!(check(&f[..]).map(|i| i.abi), Ok(None));
        // A second ABI note, in a second PT_NOTE over the same bytes (no PT_DYNAMIC left).
        let mut f = good();
        f.copy_within(PH[3]..PH[3] + 56, PH[2]);
        assert_eq!(check(&f[..]), Err("malformed or repeated ABI note"));
        // The ABI note after another owner's note in the same segment, past every PT_LOAD.
        let mut f = good();
        let note = f[NOTE..NOTE + 28].to_vec();
        f.extend_from_slice(&note);
        f.extend_from_slice(&note);
        f[LEN + 12] = b'G';
        put(&mut f, LEN + 52, 1, 4);
        put(&mut f, PH[3] + 8, LEN as u64, 8);
        put(&mut f, PH[3] + 32, 56, 8);
        assert_eq!(check_app(&f[..]).map(|i| i.abi), Ok(Some(1)));
    }

    #[test]
    fn rejects_bad_images() {
        type Edit = fn(&mut Vec<u8>);
        let cases: [(&str, Edit); 22] = [
            ("magic", |f| f[0] = 0),
            ("class 32", |f| f[4] = 1),
            ("big-endian", |f| f[5] = 2),
            ("ET_EXEC", |f| put(f, 16, 2, 2)),
            ("machine", |f| put(f, 18, 3, 2)),
            ("phentsize", |f| put(f, 54, 32, 2)),
            ("phnum 0", |f| put(f, 56, 0, 2)),
            ("phoff outside", |f| put(f, 32, LEN as u64, 8)),
            ("phoff wraps", |f| put(f, 32, u64::MAX - 8, 8)),
            ("segment outside", |f| put(f, PH[0] + 32, LEN as u64 + 1, 8)),
            ("offset wraps", |f| put(f, PH[0] + 8, u64::MAX, 8)),
            ("filesz over memsz", |f| put(f, PH[0] + 40, 8, 8)),
            ("too large", |f| put(f, PH[1] + 40, MAX_SIZE, 8)),
            ("vaddr wraps", |f| put(f, PH[0] + 16, u64::MAX - 8, 8)),
            ("PT_INTERP", |f| put(f, PH[2], 3, 4)),
            ("PT_TLS", |f| put(f, PH[2], 7, 4)),
            ("entry in data", |f| put(f, 24, DATA_VA as u64, 8)),
            ("entry in zero fill", |f| {
                put(f, PH[0] + 40, 0x800, 8);
                put(f, 24, 0x7F0, 8);
            }),
            ("DT_INIT", |f| put(f, DYN, 12, 8)),
            ("DT_NEEDED", |f| put(f, DYN, 1, 8)),
            ("DT_REL", |f| put(f, DYN, 17, 8)),
            ("RELAENT 16", |f| put(f, DYN + 40, 16, 8)),
        ];
        for (name, edit) in cases {
            let mut f = good();
            edit(&mut f);
            assert!(try_load(&f).is_err(), "{name} accepted");
        }
        let mut f = good();
        put(&mut f, DYN + 48, DT_FLAGS, 8); // in place of DT_NULL
        put(&mut f, DYN + 56, DF_TEXTREL, 8);
        assert!(try_load(&f).is_err(), "DF_TEXTREL accepted");
    }

    /// What every image `check` accepts holds, whatever its bytes: segments in order, apart,
    /// never writable and executable, and inside `size`; the entry in an executable one; and
    /// `check_app` admits only ABI 1.
    fn holds(f: &[u8]) {
        let Ok(img) = check(f) else { return };
        let segs: Vec<_> = segments(f).unwrap().collect();
        let mut end = 0;
        for &(va, mem, x, w) in &segs {
            assert!(va >= end && !(x && w), "{segs:?}");
            end = va + mem;
        }
        assert!(end as usize == img.size && img.size as u64 <= MAX_SIZE);
        let entry = img.entry as u64;
        assert!(
            segs.iter()
                .any(|&(va, mem, x, _)| x && va <= entry && entry < va + mem)
        );
        try_load(f).unwrap();
        if let Ok(app) = check_app(f) {
            assert_eq!(app.abi, Some(1));
        }
    }

    /// Every truncation is rejected; every bit of the file flipped, and every byte changed to
    /// a few values, gives an error or an image that keeps the rules, never a panic. The
    /// image carries the ABI note, so the loop also runs `check_app` over the mutations.
    #[test]
    fn mutations_never_panic() {
        let f = good();
        for n in 0..f.len() {
            assert!(try_load(&f[..n]).is_err(), "{n} bytes accepted");
        }
        for i in 0..f.len() {
            for bit in 0..8 {
                let mut g = f.clone();
                g[i] ^= 1 << bit;
                holds(&g);
            }
            for v in [0, 1, 0x7F, 0xFF] {
                let mut g = f.clone();
                g[i] = v;
                holds(&g);
            }
        }
    }
}
