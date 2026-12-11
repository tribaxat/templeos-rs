//! What the installer writes to a blank disk of 512-byte blocks (docs/P7-Install.md,
//! docs/AD19-Update.md "Disk layout"): a GPT with a FAT32 EFI system partition holding
//! `\EFI\BOOT\BOOTX64.EFI` (the AD19 boot selector) and, when the source has them,
//! `\Profile.TXT` and the desktop's fonts `\Fonts\Sans.TTF` and `\Fonts\Mono.TTF`
//! (`Esp` can still hold `\TempleOS.IMG`; the installer leaves it out), the AD19 boot-state
//! partition and system slots A and B (`klib::update`), a data partition holding an empty
//! RedSea file system that becomes drive C, and the journal partition of drive C
//! (`klib::journal`, docs/AD8-Durability.md).
//! No I/O: the caller asks for each block's bytes and writes them itself. The original
//! installs onto MBR partitions with a BIOS boot loader (Misc/OSInstall.HC); none
//! of that applies under UEFI.
//!
//! The ESP is write-once: it is formatted with every file contiguous and is never changed
//! by the kernel afterwards, so there is no general FAT writer. Durable data lives on the
//! RedSea partition, which `klib::dsk` reads and writes.
use crate::gpt::crc32;

pub const BLK: usize = 512;
/// The ESP starts at 1 MiB, the usual alignment.
pub const ESP_START: u64 = 2048;
/// 128 MiB, the size it had while it held the RAM disk image (docs/AD19-Update.md).
pub const ESP_BLKS: u64 = 128 << 11;
/// The AD19 boot-state partition and the two system slots follow the ESP.
pub const STATE_START: u64 = ESP_START + ESP_BLKS;
pub const SLOT_A: u64 = STATE_START + crate::update::STATE_BLKS;
pub const SLOT_B: u64 = SLOT_A + crate::update::SLOT_BLKS;
pub const DATA_START: u64 = SLOT_B + crate::update::SLOT_BLKS;
/// The smallest data partition the installer makes: 16 MiB.
pub const DATA_MIN: u64 = 16 << 11;
/// The journal partition after the data partition: as much as `klib::journal` uses.
pub const JOURNAL_BLKS: u64 = crate::journal::MAX_BLKS;
/// The GPT's protective MBR, header and 128-entry array at each end.
const ARRAY_BLKS: u64 = 32;
const ENTRIES: u32 = 128;
/// EFI system partition, C12A7328-F81F-11D2-BA4B-00A0C93EC93B (UEFI 2.10 table 5.7).
pub const ESP_TYPE: [u8; 16] = guid(0x28732ac11ff8d211ba4b00a0c93ec93b);
/// This project's RedSea data partition, E124AEDC-6858-4106-96D9-5DB68FAFDB4C.
pub const DATA_TYPE: [u8; 16] = guid(0xdcae24e15868064196d95db68fafdb4c);

/// A GUID in its on-disk byte order, written as one big-endian number.
const fn guid(v: u128) -> [u8; 16] {
    v.to_be_bytes()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The disk has no room for the partitions.
    TooSmall,
    /// The files do not fit the ESP, or the disk has more blocks than `i64::MAX`.
    TooBig,
}

/// The partitions of a disk of `blocks` blocks. The data partition takes the usable
/// blocks between the ESP and the journal partition, which ends the usable blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    blocks: u64,
    /// One past the data partition's last block.
    data_end: u64,
}

impl Layout {
    pub fn new(blocks: u64) -> Result<Layout, Error> {
        // `CDrv` holds sectors as I64 (blk::drives refuses larger partitions).
        if blocks > i64::MAX as u64 {
            return Err(Error::TooBig);
        }
        // The backup array and header take the last 33 blocks.
        let data_end = blocks
            .checked_sub(ARRAY_BLKS + 1 + JOURNAL_BLKS)
            .filter(|&e| e >= DATA_START + DATA_MIN)
            .ok_or(Error::TooSmall)?;
        Ok(Layout { blocks, data_end })
    }

    pub fn data_blks(&self) -> u64 {
        self.data_end - DATA_START
    }

    /// The journal partition's first block.
    pub fn journal_start(&self) -> u64 {
        self.data_end
    }

    fn last(&self) -> u64 {
        self.blocks - 1
    }

    /// The six partitions in array order: type, first and last block, name.
    pub fn parts(&self) -> [([u8; 16], u64, u64, &'static str); 6] {
        [
            (ESP_TYPE, ESP_START, STATE_START - 1, "EFI system"),
            (
                crate::update::STATE_TYPE,
                STATE_START,
                SLOT_A - 1,
                "Boot state",
            ),
            (crate::update::SLOT_TYPE, SLOT_A, SLOT_B - 1, "System A"),
            (crate::update::SLOT_TYPE, SLOT_B, DATA_START - 1, "System B"),
            (DATA_TYPE, DATA_START, self.data_end - 1, "TempleOS"),
            (
                crate::journal::TYPE,
                self.data_end,
                self.data_end + JOURNAL_BLKS - 1,
                "Journal",
            ),
        ]
    }
}

fn put(b: &mut [u8], at: usize, v: &[u8]) {
    b[at..at + v.len()].copy_from_slice(v);
}

/// The GPT of `l`: the protective MBR for LBA 0, the entry array (written at LBA 2 and
/// at `blocks - 33`) and the two headers (LBA 1 and the last LBA). `guids` are the disk's
/// and then the unique GUIDs of the six partitions in the order of the entry array.
pub struct Gpt {
    pub mbr: [u8; BLK],
    pub array: [u8; ARRAY_BLKS as usize * BLK],
    pub primary: [u8; BLK],
    pub backup: [u8; BLK],
}

impl Gpt {
    pub fn new(l: &Layout, guids: [[u8; 16]; 7]) -> Gpt {
        let last = l.last();
        let mut mbr = [0; BLK];
        // One protective record from LBA 1 over the whole disk (UEFI 2.10 table 5.5).
        // CHS start 0/0/2 and end FFFFFF (table 5.4).
        put(
            &mut mbr,
            446 + 1,
            &[0x00, 0x02, 0x00, 0xEE, 0xFF, 0xFF, 0xFF],
        );
        put(&mut mbr, 446 + 8, &1u32.to_le_bytes());
        put(
            &mut mbr,
            446 + 12,
            &(last.min(0xFFFF_FFFF) as u32).to_le_bytes(),
        );
        put(&mut mbr, 510, &[0x55, 0xAA]);
        let mut array = [0; ARRAY_BLKS as usize * BLK];
        for (i, (ty, start, end, name)) in l.parts().into_iter().enumerate() {
            let e = &mut array[i * 128..(i + 1) * 128];
            put(e, 0, &ty);
            put(e, 16, &guids[i + 1]);
            put(e, 32, &start.to_le_bytes());
            put(e, 40, &end.to_le_bytes());
            for (k, c) in name.encode_utf16().enumerate() {
                put(e, 56 + 2 * k, &c.to_le_bytes());
            }
        }
        let crc = crc32(&[&array]);
        let header = |lba: u64, alt: u64, array_lba: u64| {
            let mut h = [0; BLK];
            put(&mut h, 0, b"EFI PART");
            put(&mut h, 8, &0x0001_0000u32.to_le_bytes());
            put(&mut h, 12, &92u32.to_le_bytes());
            for (at, v) in [
                (24, lba),
                (32, alt),
                (40, 2 + ARRAY_BLKS),
                (48, last - ARRAY_BLKS - 1),
                (72, array_lba),
            ] {
                put(&mut h, at, &v.to_le_bytes());
            }
            put(&mut h, 56, &guids[0]);
            put(&mut h, 80, &ENTRIES.to_le_bytes());
            put(&mut h, 84, &128u32.to_le_bytes());
            put(&mut h, 88, &crc.to_le_bytes());
            let c = crc32(&[&h[..92]]);
            put(&mut h, 16, &c.to_le_bytes());
            h
        };
        Gpt {
            mbr,
            array,
            primary: header(1, last, 2),
            backup: header(last, 1, last - ARRAY_BLKS),
        }
    }

    /// Where the backup array starts.
    pub fn backup_array_lba(l: &Layout) -> u64 {
        l.last() - ARRAY_BLKS
    }
}

/// FAT32 with one sector per cluster: 32 reserved sectors (boot sector at 0 and 6,
/// FSInfo at 1 and 7), two FATs, then the clusters from 2: the root directory, `EFI`,
/// `EFI\BOOT`, `Fonts`, then the files in the order of `Esp::files`, each contiguous.
/// Microsoft's FAT specification ("FAT: General Overview of On-Disk Format", 1.03): a
/// volume of 65525 clusters or more is FAT32.
pub struct Esp<'a> {
    /// `\TempleOS.IMG`, `\EFI\BOOT\BOOTX64.EFI`, `\Profile.TXT`, `\Fonts\Sans.TTF` and
    /// `\Fonts\Mono.TTF`; a file that is `None` has no directory entry.
    files: [Option<&'a [u8]>; 5],
    /// Sectors per FAT.
    fat: u64,
}

const RESERVED: u64 = 32;
const ROOT: u32 = 2;
const EFI_DIR: u32 = 3;
const BOOT_DIR: u32 = 4;
const FONTS_DIR: u32 = 5;
const FILES: u32 = 6;
const NAMES: [&[u8; 11]; 5] = [
    b"TEMPLEOSIMG",
    b"BOOTX64 EFI",
    b"PROFILE TXT",
    b"SANS    TTF",
    b"MONO    TTF",
];
const EOC: u32 = 0x0FFF_FFFF;
/// 1980-01-01, the first FAT date.
const DATE: u16 = (1 << 5) | 1;

fn clusters(len: usize) -> u32 {
    len.div_ceil(BLK) as u32
}

impl<'a> Esp<'a> {
    pub fn new(
        efi: &'a [u8],
        img: Option<&'a [u8]>,
        profile: Option<&'a [u8]>,
        [sans, mono]: [Option<&'a [u8]>; 2],
    ) -> Result<Esp<'a>, Error> {
        let mut fat = 1;
        let data = loop {
            let data = ESP_BLKS - RESERVED - 2 * fat;
            let need = (data + 2).div_ceil(BLK as u64 / 4);
            if need <= fat {
                break data;
            }
            fat = need;
        };
        let files = [img, Some(efi), profile, sans, mono];
        if files.iter().flatten().any(|f| f.len() > u32::MAX as usize) {
            return Err(Error::TooBig);
        }
        let esp = Esp { files, fat };
        if u64::from(esp.start(5) - 2) > data {
            return Err(Error::TooBig);
        }
        Ok(esp)
    }

    fn len(&self, i: usize) -> usize {
        self.files[i].map_or(0, <[u8]>::len)
    }

    /// The cluster where file `i` starts; `start(5)` is the first after the last file.
    fn start(&self, i: usize) -> u32 {
        FILES + (0..i).map(|j| clusters(self.len(j))).sum::<u32>()
    }

    /// The file whose clusters hold cluster `c`.
    fn file_at(&self, c: u32) -> Option<usize> {
        (0..5).find(|&i| c >= self.start(i) && c < self.start(i + 1))
    }

    fn data_start(&self) -> u64 {
        RESERVED + 2 * self.fat
    }

    fn data_clusters(&self) -> u64 {
        ESP_BLKS - self.data_start()
    }

    /// The sectors to write, from the ESP's first: the free clusters after the last file
    /// are left as they are.
    pub fn used(&self) -> u64 {
        self.data_start() + u64::from(self.start(5) - 2)
    }

    /// The FAT entry of cluster `c`: a chain for each file, one cluster for each directory.
    fn entry(&self, c: u32) -> u32 {
        match c {
            0 => 0x0FFF_FFF8,
            1 | ROOT | EFI_DIR | BOOT_DIR | FONTS_DIR => EOC,
            _ => match self.file_at(c) {
                Some(i) if c + 1 < self.start(i + 1) => c + 1,
                Some(_) => EOC,
                None => 0,
            },
        }
    }

    fn boot(&self, out: &mut [u8]) {
        put(out, 0, &[0xEB, 0x58, 0x90]);
        put(out, 3, b"TEMPLEOS");
        put(out, 11, &(BLK as u16).to_le_bytes());
        put(out, 13, &[1]); // sectors per cluster
        put(out, 14, &(RESERVED as u16).to_le_bytes());
        put(out, 16, &[2]); // FATs
        put(out, 21, &[0xF8]); // fixed media
        put(out, 24, &63u16.to_le_bytes()); // sectors per track and heads: unused
        put(out, 26, &255u16.to_le_bytes());
        put(out, 28, &(ESP_START as u32).to_le_bytes()); // hidden sectors
        put(out, 32, &(ESP_BLKS as u32).to_le_bytes());
        put(out, 36, &(self.fat as u32).to_le_bytes());
        put(out, 44, &ROOT.to_le_bytes());
        put(out, 48, &1u16.to_le_bytes()); // FSInfo
        put(out, 50, &6u16.to_le_bytes()); // backup boot sector
        put(out, 64, &[0x80, 0, 0x29]);
        put(out, 67, &0x5445_4D50u32.to_le_bytes()); // volume serial
        put(out, 71, b"TEMPLEOS   FAT32   ");
        put(out, 510, &[0x55, 0xAA]);
    }

    fn fsinfo(&self, out: &mut [u8]) {
        put(out, 0, &0x4161_5252u32.to_le_bytes());
        put(out, 484, &0x6141_7272u32.to_le_bytes());
        put(out, 488, &u32::MAX.to_le_bytes()); // free count unknown
        put(out, 492, &u32::MAX.to_le_bytes()); // no hint
        put(out, 508, &0xAA55_0000u32.to_le_bytes());
    }

    /// A directory's cluster: `.` and `..` (`up`) unless it is the root, its
    /// subdirectories, then the entries of the files `files` that are present.
    fn dir(
        &self,
        out: &mut [u8],
        c: u32,
        up: Option<u32>,
        subs: &[(&[u8; 11], u32)],
        files: &[usize],
    ) {
        let dots = up.map(|up| [(b".          ", c), (b"..         ", up)]);
        let dirs = dots.into_iter().flatten().chain(subs.iter().copied());
        let ents = dirs
            .map(|(n, c)| (n, true, c, 0))
            .chain(files.iter().filter_map(|&i| {
                let first = if self.len(i) == 0 { 0 } else { self.start(i) };
                self.files[i].map(|_| (NAMES[i], false, first, self.len(i)))
            }));
        for (i, (name, dir, clus, size)) in ents.enumerate() {
            let e = &mut out[i * 32..(i + 1) * 32];
            put(e, 0, name);
            e[11] = if dir { 0x10 } else { 0x20 };
            for at in [16, 18, 24] {
                put(e, at, &DATE.to_le_bytes());
            }
            put(e, 20, &((clus >> 16) as u16).to_le_bytes());
            put(e, 26, &(clus as u16).to_le_bytes());
            put(e, 28, &(size as u32).to_le_bytes());
        }
    }

    /// Sector `s` of the ESP into `out`, a whole block.
    pub fn sector(&self, s: u64, out: &mut [u8]) {
        out.fill(0);
        let start = self.data_start();
        if s == 0 || s == 6 {
            self.boot(out);
        } else if s == 1 || s == 7 {
            self.fsinfo(out);
        } else if (RESERVED..start).contains(&s) {
            let first = (s - RESERVED) % self.fat * (BLK as u64 / 4);
            for (i, e) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let c = first + i as u64;
                if c < self.data_clusters() + 2 {
                    e.copy_from_slice(&self.entry(c as u32).to_le_bytes());
                }
            }
        } else if (start..ESP_BLKS).contains(&s) {
            let c = (s - start) as u32 + 2;
            match c {
                ROOT => self.dir(
                    out,
                    c,
                    None,
                    &[(b"EFI        ", EFI_DIR), (b"FONTS      ", FONTS_DIR)],
                    &[0, 2],
                ),
                EFI_DIR => self.dir(out, c, Some(0), &[(b"BOOT       ", BOOT_DIR)], &[]),
                BOOT_DIR => self.dir(out, c, Some(EFI_DIR), &[], &[1]),
                FONTS_DIR => self.dir(out, c, Some(0), &[], &[3, 4]),
                _ => {
                    if let Some(i) = self.file_at(c) {
                        let data = self.files[i].unwrap_or_default();
                        let at = (c - self.start(i)) as usize * BLK;
                        let n = (data.len() - at).min(BLK);
                        out[..n].copy_from_slice(&data[at..at + n]);
                    }
                }
            }
        }
    }
}

/// An empty RedSea file system over the data partition, as `RedSeaFmt`
/// (Kernel/BlkDev/FileSysRedSea.HC:94) makes it at the partition's offset: the boot
/// block, the bitmap, and a one-block root directory after the last bitmap block, which
/// bitmap bit 0 stands for.
pub struct Data {
    offset: u64,
    sects: u64,
    bitmap: u64,
    now: i64,
}

impl Data {
    /// `now` is the `CDate` of the file system's id and of its root directory entries.
    pub fn new(l: &Layout, now: i64) -> Data {
        let sects = l.data_blks();
        Data {
            offset: DATA_START,
            sects,
            bitmap: sects.div_ceil(BLK as u64 * 8),
            now,
        }
    }

    /// The blocks to write, from the partition's first.
    pub fn used(&self) -> u64 {
        self.bitmap + 2
    }

    fn root(&self) -> u64 {
        self.offset + self.bitmap + 1
    }

    /// Block `i` of the partition into `out`, a whole block.
    pub fn sector(&self, i: u64, out: &mut [u8]) {
        out.fill(0);
        if i == 0 {
            // CRedSeaBoot (Kernel/KernelA.HH:2335).
            put(out, 3, &[0x88]); // MBR_PT_REDSEA
            for (at, v) in [
                (8, self.offset),
                (16, self.sects),
                (24, self.root()),
                (32, self.bitmap),
                (40, self.now as u64),
            ] {
                put(out, at, &v.to_le_bytes());
            }
            put(out, 510, &[0x55, 0xAA]);
        } else if i == 1 {
            out[0] = 0b11; // the last bitmap block and the root directory
        } else if i == self.used() - 1 {
            // CDirEntry (Kernel/KernelA.HH): attr, name, clus, size, datetime.
            let attr = 0x10u16 | 0x800; // RS_ATTR_DIR | RS_ATTR_CONTIGUOUS
            for (k, name, size) in [(0, &b"."[..], BLK as u64), (1, b"..", 0)] {
                let e = &mut out[k * 64..(k + 1) * 64];
                put(e, 0, &attr.to_le_bytes());
                put(e, 2, name);
                put(e, 40, &self.root().to_le_bytes());
                put(e, 48, &size.to_le_bytes());
                put(e, 56, &self.now.to_le_bytes());
            }
        }
    }
}

/// The manifest of slot A as the installer writes it (docs/AD19-Update.md, "Installer"):
/// version `installed`, the kernel's and drive B's sizes and digests, and a source revision
/// of zeros, since a running system does not know its own. `None` when a part does not fit
/// its region.
pub fn manifest(kernel: &[u8], image: &[u8]) -> Option<alloc::vec::Vec<u8>> {
    use crate::update::{Manifest, sha256};
    Manifest {
        version: b"installed",
        kernel_len: kernel.len() as u64,
        kernel_sha: sha256(kernel),
        image_len: image.len() as u64,
        image_sha: sha256(image),
        source: [0; 20],
    }
    .encode()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blk::{self, Fs};
    use crate::gpt;
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;

    /// A sparse disk: the blocks written, zero elsewhere.
    struct Disk(u64, BTreeMap<u64, Vec<u8>>);

    impl Disk {
        fn write(&mut self, lba: u64, b: &[u8]) {
            for (i, c) in b.chunks(BLK).enumerate() {
                self.1.insert(lba + i as u64, c.to_vec());
            }
        }
        fn read(&self, lba: u64, buf: &mut [u8]) -> bool {
            for (i, c) in buf.chunks_mut(BLK).enumerate() {
                match self.1.get(&(lba + i as u64)) {
                    Some(b) => c.copy_from_slice(b),
                    None => c.fill(0),
                }
            }
            lba + (buf.len() / BLK) as u64 <= self.0
        }
        fn blk(&self, lba: u64) -> Vec<u8> {
            let mut b = vec![0; BLK];
            self.read(lba, &mut b);
            b
        }
    }

    fn install(blocks: u64, efi: &[u8], img: &[u8]) -> Disk {
        install_with(blocks, Esp::new(efi, Some(img), None, [None; 2]).unwrap())
    }

    fn install_with(blocks: u64, esp: Esp) -> Disk {
        let l = Layout::new(blocks).unwrap();
        let mut d = Disk(blocks, BTreeMap::new());
        let mut b = [0; BLK];
        for s in 0..esp.used() {
            esp.sector(s, &mut b);
            d.write(ESP_START + s, &b);
        }
        let data = Data::new(&l, 0x1234);
        for i in 0..data.used() {
            data.sector(i, &mut b);
            d.write(DATA_START + i, &b);
        }
        // The journal's header is cleared, as the kernel's installer does.
        d.write(l.journal_start(), &[0; BLK]);
        let g = Gpt::new(&l, core::array::from_fn(|i| [i as u8 + 1; 16]));
        d.write(Gpt::backup_array_lba(&l), &g.array);
        d.write(blocks - 1, &g.backup);
        d.write(2, &g.array);
        d.write(1, &g.primary);
        d.write(0, &g.mbr);
        d
    }

    fn u32at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// A FAT32 reader for the test: the file `path` (8.3 names) from the root, `None`
    /// when an entry is missing.
    fn fat_find(d: &Disk, path: &[&[u8; 11]]) -> Option<Vec<u8>> {
        let bs = d.blk(ESP_START);
        let (res, fats, fat) = (
            u64::from(u16::from_le_bytes([bs[14], bs[15]])),
            u64::from(bs[16]),
            u64::from(u32at(&bs, 36)),
        );
        let data = ESP_START + res + fats * fat;
        let next = |c: u32| {
            let s = d.blk(ESP_START + res + u64::from(c) / 128);
            u32at(&s, (c % 128) as usize * 4)
        };
        let read = |mut c: u32| {
            let mut v = Vec::new();
            while (2..0x0FFF_FFF8).contains(&c) {
                v.extend(d.blk(data + u64::from(c) - 2));
                c = next(c);
            }
            v
        };
        let mut c = u32at(&bs, 44);
        let mut size = 0;
        for name in path {
            let dir = read(c);
            let e = dir.chunks(32).find(|e| &e[..11] == *name)?;
            c = u32::from(u16::from_le_bytes([e[20], e[21]])) << 16
                | u32::from(u16::from_le_bytes([e[26], e[27]]));
            size = u32at(e, 28) as usize;
        }
        let mut v = read(c);
        v.truncate(size);
        Some(v)
    }

    fn fat_file(d: &Disk, path: &[&[u8; 11]]) -> Vec<u8> {
        fat_find(d, path).expect("entry")
    }

    #[test]
    fn layout_bounds() {
        let min = DATA_START + DATA_MIN + JOURNAL_BLKS + 33;
        assert_eq!(min, 839_713);
        assert_eq!(Layout::new(min - 1), Err(Error::TooSmall));
        assert_eq!(Layout::new(0), Err(Error::TooSmall));
        let l = Layout::new(min).unwrap();
        assert_eq!(l.data_blks(), DATA_MIN);
        assert!(Layout::new(i64::MAX as u64).is_ok());
        assert_eq!(Layout::new(i64::MAX as u64 + 1), Err(Error::TooBig));
    }

    #[test]
    fn esp_cluster_limit() {
        // 258016 data clusters; the root, the two EFI directories and Fonts take four.
        let fit = (258_016 - 4) * BLK;
        let big = vec![0u8; fit + 1];
        let esp = Esp::new(&big[..fit], None, None, [None; 2]).unwrap();
        assert_eq!(esp.data_clusters(), 258_016);
        assert_eq!(esp.used(), ESP_BLKS);
        assert_eq!(
            Esp::new(&big, None, None, [None; 2]).err(),
            Some(Error::TooBig)
        );
        assert_eq!(
            Esp::new(&big[..fit - BLK], Some(&[1]), None, [None; 2]).map(|e| e.used()),
            Ok(ESP_BLKS)
        );
        assert_eq!(
            Esp::new(&big[..fit - BLK], Some(&[1, 2]), None, [None; 2]).err(),
            None
        );
        assert_eq!(
            Esp::new(&big[..fit - BLK + 1], Some(&[1]), None, [None; 2]).err(),
            Some(Error::TooBig)
        );
    }

    #[test]
    fn protective_mbr() {
        let l = Layout::new(1 << 40).unwrap();
        let g = Gpt::new(&l, core::array::from_fn(|i| [i as u8 + 1; 16]));
        assert_eq!(
            &g.mbr[446..462],
            &[
                0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF
            ]
        );
        assert!(g.mbr[462..510].iter().all(|&b| b == 0));
        assert!(gpt::claimed(&g.mbr));
    }

    #[test]
    fn installed_disk_reads_back() {
        let blocks = 1024 << 11; // 512 MiB
        let efi: Vec<u8> = (0..300_001u32).map(|i| (i * 7) as u8).collect();
        let img: Vec<u8> = (0..1_000_000u32).map(|i| (i >> 3) as u8).collect();
        let d = install(blocks, &efi, &img);
        let g = gpt::parse(BLK, blocks - 1, |lba, b| d.read(lba, b)).unwrap();
        assert!(!g.degraded);
        // docs/AD19-Update.md "Disk layout", block by block.
        use crate::update::{SLOT_TYPE, STATE_TYPE};
        let want = [
            (ESP_TYPE, 2048, 264_191),
            (STATE_TYPE, 264_192, 266_239),
            (SLOT_TYPE, 266_240, 528_383),
            (SLOT_TYPE, 528_384, 790_527),
            (DATA_TYPE, 790_528, blocks - 16_418),
            (crate::journal::TYPE, blocks - 16_417, blocks - 34),
        ];
        assert_eq!(
            g.parts
                .iter()
                .map(|p| (p.type_guid, p.start, p.end))
                .collect::<Vec<_>>(),
            want
        );
        let dev = blk::Dev {
            blk_size: BLK,
            blocks,
            read_only: false,
        };
        let drives = blk::drives(&dev, |lba, b| d.read(lba, b)).unwrap();
        assert_eq!(
            drives.iter().map(|d| d.fs).collect::<Vec<_>>(),
            [
                Fs::Unknown,
                Fs::BootState,
                Fs::Slot,
                Fs::Slot,
                Fs::RedSea,
                Fs::Journal
            ]
        );
        assert_eq!(fat_file(&d, &[b"TEMPLEOSIMG"]), img);
        assert_eq!(
            fat_file(&d, &[b"EFI        ", b"BOOT       ", b"BOOTX64 EFI"]),
            efi
        );
        // FAT32 by cluster count, and both FAT copies equal.
        let bs = d.blk(ESP_START);
        let fat = u64::from(u32at(&bs, 36));
        assert!(ESP_BLKS - 32 - 2 * fat >= 65525);
        assert!(fat * 128 >= ESP_BLKS - 32 - 2 * fat + 2);
        for s in 0..fat {
            assert_eq!(d.blk(ESP_START + 32 + s), d.blk(ESP_START + 32 + fat + s));
        }
        assert_eq!(d.blk(ESP_START), d.blk(ESP_START + 6));
        assert_eq!(d.blk(ESP_START + 1), d.blk(ESP_START + 7));
        assert_eq!(&d.blk(ESP_START + 7)[..4], b"RRaA");
    }

    #[test]
    fn slot_a_and_record() {
        use crate::update::{self, COPY_AT, Record, Slot};
        let (efi, img) = ([5u8; 3000], [6u8; 70_000]);
        let m = manifest(&efi, &img).unwrap();
        assert_eq!(update::parse(&m).map(|p| p.version), Ok(&b"installed"[..]));
        let s = Slot::new(&m, &[], &efi, &img, 42).unwrap();
        let mut d = install(1024 << 11, &efi, &img);
        let mut b = [0; BLK];
        for i in 1..s.used() {
            s.block(i, &mut b);
            d.write(SLOT_A + i, &b);
        }
        d.write(SLOT_A, &s.header.encode());
        d.write(STATE_START, &Record::installed(42).encode());
        let h = update::verify(|i, b| d.read(SLOT_A + i, b)).unwrap();
        assert_eq!(h.stamp, 42);
        assert_eq!(
            update::verify(|i, b| d.read(SLOT_B + i, b)),
            Err("the slot has no valid header")
        );
        let copy = |c: usize| d.blk(STATE_START + COPY_AT[c]).try_into().unwrap();
        let st = update::state([&copy(0), &copy(1)]);
        assert_eq!(st.winner, Some((0, Record::installed(42))));
        assert_eq!((st.next_copy, st.next_seq), (1, Some(2)));
    }

    #[test]
    fn empty_and_oversized_files() {
        let d = install(DATA_START + DATA_MIN + JOURNAL_BLKS + 33, &[], &[9; 513]);
        assert_eq!(fat_file(&d, &[b"TEMPLEOSIMG"]), [9; 513]);
        assert!(fat_file(&d, &[b"EFI        ", b"BOOT       ", b"BOOTX64 EFI"]).is_empty());
        let big = vec![0u8; ESP_BLKS as usize * BLK];
        assert_eq!(
            Esp::new(&big, None, None, [None; 2]).err(),
            Some(Error::TooBig)
        );
    }

    #[test]
    fn profile_and_fonts() {
        let blocks = 1024 << 11;
        let (efi, img, sans) = ([1; 700], [2; 1025], [3; 513]);
        let d = install_with(
            blocks,
            Esp::new(&efi, None, Some(b"modern\n"), [Some(&sans), Some(&[])]).unwrap(),
        );
        // The ESP of an AD19 install: the selector, the profile and the fonts, no image.
        assert_eq!(fat_find(&d, &[b"TEMPLEOSIMG"]), None);
        assert_eq!(
            fat_file(&d, &[b"EFI        ", b"BOOT       ", b"BOOTX64 EFI"]),
            efi
        );
        assert_eq!(fat_file(&d, &[b"PROFILE TXT"]), b"modern\n");
        assert_eq!(fat_file(&d, &[b"FONTS      ", b"SANS    TTF"]), sans);
        assert!(fat_file(&d, &[b"FONTS      ", b"MONO    TTF"]).is_empty());
        // Without them: no entries, and the Fonts directory is empty.
        let d = install(blocks, &efi, &img);
        assert_eq!(fat_find(&d, &[b"PROFILE TXT"]), None);
        assert_eq!(fat_find(&d, &[b"FONTS      ", b"SANS    TTF"]), None);
        assert_eq!(fat_find(&d, &[b"FONTS      ", b"MONO    TTF"]), None);
        // Every file counts against the ESP.
        let big = vec![0u8; (258_016 - 4) * BLK];
        assert_eq!(
            Esp::new(&big[..BLK], Some(&big[BLK..]), Some(&[1]), [None; 2]).err(),
            Some(Error::TooBig)
        );
    }

    #[test]
    fn data_volume_matches_redsea_fmt() {
        let l = Layout::new(DATA_START + 100_000 + JOURNAL_BLKS + 33).unwrap();
        let d = Data::new(&l, 7);
        let mut b = [0; BLK];
        d.sector(0, &mut b);
        let bitmap = 100_000u64.div_ceil(4096);
        assert_eq!(u64::from_le_bytes(b[32..40].try_into().unwrap()), bitmap);
        assert_eq!(
            u64::from_le_bytes(b[24..32].try_into().unwrap()),
            DATA_START + bitmap + 1
        );
        assert_eq!(d.used(), bitmap + 2);
        d.sector(d.used() - 1, &mut b);
        assert_eq!(&b[2..4], b".\0");
        assert_eq!(&b[66..69], b"..\0");
    }
}
