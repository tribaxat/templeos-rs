//! Static position-independent ELF images of decision D15: ELF64 little-endian x86-64
//! `ET_DYN`, no interpreter, no needed libraries, `R_X86_64_RELATIVE` relocations only.
//! EXPERIMENTAL: the AD5 prototype runner (`kernel/src/ad5.rs`) and the fixed-base fixture loading
//! of AD6 (`kernel/src/proc.rs`, until #40) are the users. AD7 owns the application loader; these
//! rules are D15's, not a reviewed loader contract.
//! Runtime metadata is read through the program headers only (`PT_DYNAMIC`); section headers
//! are ignored. Every offset, size and address is checked before use, so a hostile image is
//! rejected with a reason instead of reading or writing outside the file or the destination.

/// Largest image `check` accepts, in bytes of memory.
pub const MAX_SIZE: u64 = 16 << 20;
/// Alignment the destination must have; no segment may ask for more.
pub const ALIGN: u64 = 4096;
const MAX_PHDRS: u64 = 16;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const PT_TLS: u32 = 7;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const DT_RELAENT: u64 = 9;
const DT_FLAGS: u64 = 30;
const DF_TEXTREL: u64 = 4;
const R_X86_64_RELATIVE: u64 = 8;

/// What a loader must reserve for an image.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    /// Bytes of memory from address 0 of the image to the end of its last `PT_LOAD`.
    pub size: usize,
    /// Offset of the entry point from the load address.
    pub entry: usize,
}

type R<T> = Result<T, &'static str>;

fn num(f: &[u8], off: u64, n: usize) -> R<u64> {
    let start = usize::try_from(off).map_err(|_| "read outside the file")?;
    let b = f
        .get(start..start.checked_add(n).ok_or("read outside the file")?)
        .ok_or("read outside the file")?;
    Ok(b.iter().rev().fold(0, |v, &x| v << 8 | x as u64))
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

fn parse(f: &[u8]) -> R<Parsed> {
    if f.get(..4) != Some(b"\x7fELF".as_slice()) || f.len() < 64 {
        return Err("not an ELF file");
    }
    if f[4] != 2 || f[5] != 1 || f[6] != 1 {
        return Err("not ELF64 little-endian version 1");
    }
    if num(f, 16, 2)? != 3 || num(f, 18, 2)? != 0x3E {
        return Err("not an x86-64 ET_DYN image");
    }
    let (entry, phoff) = (num(f, 24, 8)?, num(f, 32, 8)?);
    let (phent, phnum) = (num(f, 54, 2)?, num(f, 56, 2)?);
    if phent != 56 || phnum == 0 || phnum > MAX_PHDRS {
        return Err("bad program header table");
    }
    let mut loads: [Option<Phdr>; MAX_PHDRS as usize] = Default::default();
    let (mut size, mut entry_ok, mut dynamic) = (0, false, None);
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
        if file_end > f.len() as u64 {
            return Err("segment outside the file");
        }
        match p.ty {
            PT_INTERP => return Err("PT_INTERP present"),
            PT_TLS => return Err("PT_TLS present"),
            PT_DYNAMIC if dynamic.is_some() => return Err("two PT_DYNAMIC"),
            PT_DYNAMIC => dynamic = Some((p.off, p.filesz)),
            PT_LOAD => {
                let end = p.vaddr.checked_add(p.memsz).ok_or("image too large")?;
                if p.filesz > p.memsz || end > MAX_SIZE {
                    return Err("bad or too large PT_LOAD");
                }
                // 0 and 1 mean no alignment; anything else must be a power of two.
                if align > ALIGN || (align > 1 && !align.is_power_of_two()) {
                    return Err("segment alignment over 4096 or not a power of two");
                }
                if p.vaddr < size {
                    return Err("PT_LOAD segments overlap or are out of order");
                }
                size = end;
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
    Ok(Parsed {
        image: Image {
            size: size as usize,
            entry: entry as usize,
        },
        loads,
        rela,
    })
}

/// Checks `f` against the rules above and says how much memory it needs.
pub fn check(f: &[u8]) -> R<Image> {
    Ok(parse(f)?.image)
}

/// The `PT_LOAD` segments of a checked image as (address, memory size, executable, writable),
/// in ascending order, for a loader that maps each page with its segment's access.
pub fn segments(f: &[u8]) -> R<impl Iterator<Item = (u64, u64, bool, bool)>> {
    let p = parse(f)?;
    Ok(p.loads
        .into_iter()
        .flatten()
        .map(|s| (s.vaddr, s.memsz, s.flags & PF_X != 0, s.flags & PF_W != 0)))
}

/// Lays `f` out in `dest`, which the image will run at address `base`: zeroes it, copies each
/// `PT_LOAD`'s file data and applies every relocation. Returns the number of relocations.
pub fn load(f: &[u8], dest: &mut [u8], base: u64) -> R<usize> {
    let p = parse(f)?;
    if dest.len() < p.image.size || !base.is_multiple_of(ALIGN) {
        return Err("destination too small or not aligned");
    }
    dest[..p.image.size].fill(0);
    for s in p.loads.iter().flatten() {
        // `parse` checked both ranges.
        let (v, o, n) = (s.vaddr as usize, s.off as usize, s.filesz as usize);
        dest[v..v + n].copy_from_slice(&f[o..o + n]);
    }
    let (table, count) = p.rela;
    for i in 0..count {
        let e = table + 24 * i;
        let (at, info, addend) = (num(f, e, 8)?, num(f, e + 8, 8)?, num(f, e + 16, 8)?);
        if info != R_X86_64_RELATIVE {
            return Err("relocation other than R_X86_64_RELATIVE");
        }
        let at = usize::try_from(at).map_err(|_| "relocation outside the image")?;
        let slot = at
            .checked_add(8)
            .filter(|&end| end <= p.image.size)
            .map(|end| &mut dest[at..end])
            .ok_or("relocation outside the image")?;
        slot.copy_from_slice(&base.wrapping_add(addend).to_le_bytes());
    }
    Ok(count as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    const DYN: usize = 176;
    const RELA: usize = 240;
    const SLOT: usize = 264;
    const ENTRY: usize = 272;
    const LEN: usize = 280;
    const BSS: usize = 32;

    fn put(f: &mut [u8], o: usize, v: u64, n: usize) {
        f[o..o + n].copy_from_slice(&v.to_le_bytes()[..n]);
    }

    /// One RWX `PT_LOAD` over the whole file plus `BSS` bytes, a `PT_DYNAMIC` and one relocation
    /// that puts base + 0x40 at `SLOT`.
    fn good() -> Vec<u8> {
        let mut f = std::vec![0u8; LEN];
        f[..8].copy_from_slice(b"\x7fELF\x02\x01\x01\x00");
        put(&mut f, 16, 3, 2);
        put(&mut f, 18, 0x3E, 2);
        put(&mut f, 24, ENTRY as u64, 8);
        put(&mut f, 32, 64, 8);
        put(&mut f, 52, 64, 2);
        put(&mut f, 54, 56, 2);
        put(&mut f, 56, 2, 2);
        let ph = |f: &mut [u8], o, ty, flags, off, sz, mem| {
            put(f, o, ty, 4);
            put(f, o + 4, flags, 4);
            put(f, o + 8, off, 8);
            put(f, o + 16, off, 8);
            put(f, o + 32, sz, 8);
            put(f, o + 40, mem, 8);
            put(f, o + 48, 4096, 8);
        };
        ph(&mut f, 64, 1, 7, 0, LEN as u64, (LEN + BSS) as u64);
        ph(&mut f, 120, 2, 6, DYN as u64, 64, 64);
        for (i, (tag, val)) in [(7, RELA as u64), (8, 24), (9, 24), (0, 0)]
            .into_iter()
            .enumerate()
        {
            put(&mut f, DYN + 16 * i, tag, 8);
            put(&mut f, DYN + 16 * i + 8, val, 8);
        }
        put(&mut f, RELA, SLOT as u64, 8);
        put(&mut f, RELA + 8, 8, 8);
        put(&mut f, RELA + 16, 0x40, 8);
        f[ENTRY] = 0xC3;
        f
    }

    fn try_load(f: &[u8]) -> R<Vec<u8>> {
        let img = check(f)?;
        let mut dest = std::vec![0xAAu8; img.size];
        load(f, &mut dest, 0x10_0000)?;
        Ok(dest)
    }

    #[test]
    fn loads_and_relocates() {
        let f = good();
        assert_eq!(
            check(&f),
            Ok(Image {
                size: LEN + BSS,
                entry: ENTRY
            })
        );
        let d = try_load(&f).unwrap();
        assert_eq!(&d[SLOT..SLOT + 8], &0x10_0040u64.to_le_bytes());
        assert_eq!(d[ENTRY], 0xC3);
        assert!(d[LEN..].iter().all(|&b| b == 0));
        let segs: Vec<_> = segments(&f).unwrap().collect();
        assert_eq!(segs, [(0, (LEN + BSS) as u64, true, true)]);
        let mut small = std::vec![0u8; LEN];
        assert!(load(&f, &mut small, 0x10_0000).is_err());
        let mut dest = std::vec![0u8; LEN + BSS];
        assert!(load(&f, &mut dest, 0x10_0008).is_err());
    }

    #[test]
    fn rejects_with_reason() {
        type Edit = fn(&mut Vec<u8>);
        let cases: [(Edit, &str); 5] = [
            (|f| put(f, 56, 17, 2), "bad program header table"),
            (|f| f.copy_within(120..176, 64), "two PT_DYNAMIC"),
            (
                |f| put(f, DYN + 8, 2 * LEN as u64, 8),
                "relocation table not in a PT_LOAD's file data",
            ),
            (
                |f| put(f, DYN + 24, 25, 8),
                "DT_RELA, DT_RELASZ and DT_RELAENT 24 are required together",
            ),
            (
                |f| put(f, 64 + 48, 24, 8),
                "segment alignment over 4096 or not a power of two",
            ),
        ];
        for (edit, want) in cases {
            let mut f = good();
            edit(&mut f);
            assert_eq!(check(&f), Err(want));
        }
    }

    #[test]
    fn rejects_bad_images() {
        type Edit = fn(&mut Vec<u8>);
        let cases: [(&str, Edit); 23] = [
            ("magic", |f| f[0] = 0),
            ("class 32", |f| f[4] = 1),
            ("big-endian", |f| f[5] = 2),
            ("ET_EXEC", |f| put(f, 16, 2, 2)),
            ("machine", |f| put(f, 18, 3, 2)),
            ("phentsize", |f| put(f, 54, 32, 2)),
            ("phnum 0", |f| put(f, 56, 0, 2)),
            ("phoff outside", |f| put(f, 32, LEN as u64, 8)),
            ("segment outside", |f| put(f, 64 + 32, LEN as u64 + 1, 8)),
            ("filesz over memsz", |f| put(f, 64 + 40, 8, 8)),
            ("too large", |f| put(f, 64 + 40, MAX_SIZE + 1, 8)),
            ("PT_INTERP", |f| put(f, 120, 3, 4)),
            ("PT_TLS", |f| put(f, 120, 7, 4)),
            ("entry outside", |f| put(f, 24, (LEN + BSS) as u64, 8)),
            ("entry in zero fill", |f| put(f, 24, LEN as u64, 8)),
            ("overlapping PT_LOAD", |f| put(f, 120, 1, 4)),
            ("DT_INIT", |f| put(f, DYN, 12, 8)),
            ("not executable", |f| put(f, 64 + 4, 6, 4)),
            ("DT_NEEDED", |f| put(f, DYN, 1, 8)),
            ("DT_REL", |f| put(f, DYN, 17, 8)),
            ("R_X86_64_64", |f| put(f, RELA + 8, 1, 8)),
            ("relocation outside", |f| {
                put(f, RELA, (LEN + BSS - 4) as u64, 8)
            }),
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

    /// Every truncation is rejected; every byte changed to a few values gives an error or a
    /// load, never a panic.
    #[test]
    fn mutations_never_panic() {
        let f = good();
        for n in 0..f.len() {
            assert!(try_load(&f[..n]).is_err(), "{n} bytes accepted");
        }
        for i in 0..f.len() {
            for v in [0, 1, 0x7F, 0xFF] {
                let mut g = f.clone();
                g[i] = v;
                let _ = try_load(&g);
            }
        }
    }
}
