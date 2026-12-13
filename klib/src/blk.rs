//! The read-only part of the block-device contract of docs/P7-Block-Readiness.md: range
//! checks that are aware of the block size, and the compatibility drives a GPT disk
//! offers. A drive gets the `drv_offset` and `size` that an MBR partition gets in
//! `BlkDevAdd` (Kernel/BlkDev/DskAddDev.HC:94-95).
//!
//! No I/O happens here. The caller passes a reader, as `gpt::parse` takes one, and every
//! request goes through [`Dev::check`] before the reader sees it. Writes are refused only
//! as data: a [`Drive`]'s `read_only` flag, which the layer that mounts it must honour
//! below any HolyC-writable flag such as `BDF_READ_ONLY_OVERRIDE`.
use crate::gpt;
use alloc::vec::Vec;

/// `BLK_SIZE`: the sector of the compatibility layer.
const SECTOR: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The blocks lie outside the device, or the buffer does not hold them.
    OutOfRange,
    /// A write to a read-only device or drive.
    ReadOnly,
    /// A block size the compatibility layer cannot mount.
    Unsupported,
    /// The reader failed.
    Io,
    NoMemory,
    /// The partition table was refused.
    Gpt(gpt::Error),
}

/// A device as the block layer sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dev {
    /// Logical block size in bytes.
    pub blk_size: usize,
    pub blocks: u64,
    pub read_only: bool,
}

impl Dev {
    /// Checks a request for `count` blocks from `lba` with a buffer of `len` bytes, and
    /// returns the number of bytes it moves. A zero count is valid and moves nothing.
    pub fn check(&self, lba: u64, count: u64, len: usize, write: bool) -> Result<usize, Error> {
        if write && self.read_only {
            return Err(Error::ReadOnly);
        }
        let end = lba.checked_add(count).ok_or(Error::OutOfRange)?;
        let bytes = count
            .checked_mul(self.blk_size as u64)
            .and_then(|b| usize::try_from(b).ok())
            .ok_or(Error::OutOfRange)?;
        if end > self.blocks || len < bytes {
            return Err(Error::OutOfRange);
        }
        Ok(bytes)
    }
}

/// Reads whole blocks from a memory image into `buf`: the RAM disk, and host fixtures.
pub fn read_mem(dev: &Dev, img: &[u8], lba: u64, buf: &mut [u8]) -> Result<(), Error> {
    if dev.blk_size == 0 || !buf.len().is_multiple_of(dev.blk_size) {
        return Err(Error::OutOfRange);
    }
    let n = dev.check(lba, (buf.len() / dev.blk_size) as u64, buf.len(), false)?;
    let at = usize::try_from(lba)
        .ok()
        .and_then(|l| l.checked_mul(dev.blk_size))
        .ok_or(Error::OutOfRange)?;
    let src = img.get(at..at.saturating_add(n)).ok_or(Error::Io)?;
    buf[..n].copy_from_slice(src);
    Ok(())
}

/// What a partition holds, as far as the compatibility layer is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fs {
    /// A RedSea boot block that fits its partition and was formatted in place.
    RedSea,
    /// The AD8 journal of the device's RedSea drive (`journal::TYPE`). It is not mounted.
    Journal,
    /// An AD19 system slot (`update::SLOT_TYPE`). It is not mounted.
    Slot,
    /// The AD19 boot-state partition (`update::STATE_TYPE`). It is not mounted.
    BootState,
    /// Anything else, a damaged RedSea boot block included. It is not mounted.
    Unknown,
}

/// A partition as a compatibility drive, in 512-byte sectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drive {
    /// The partition entry's index in the GPT.
    pub index: u32,
    /// `CDrv.drv_offset`: the partition's first sector.
    pub offset: i64,
    /// `CDrv.size`: the partition's length in sectors.
    pub size: i64,
    pub fs: Fs,
    /// Set for a read-only device and for every drive of a degraded table.
    pub read_only: bool,
}

/// The drives of a GPT disk. `read(lba, buf)` reads whole blocks; it is called only for
/// blocks inside the device. Only 512-byte devices have compatibility drives (decision
/// in docs/P7-Block-Readiness.md, "Units and block size").
pub fn drives(dev: &Dev, read: impl FnMut(u64, &mut [u8]) -> bool) -> Result<Vec<Drive>, Error> {
    drives_if(dev, read, |_| true)
}

/// Like [`drives`], with a device-specific admission check on the same GPT
/// snapshot, before probing filesystems loses the original partition types.
pub fn drives_if(
    dev: &Dev,
    mut read: impl FnMut(u64, &mut [u8]) -> bool,
    admit: impl FnOnce(&gpt::Gpt) -> bool,
) -> Result<Vec<Drive>, Error> {
    if dev.blk_size != SECTOR {
        return Err(Error::Unsupported);
    }
    let last = dev.blocks.checked_sub(1).ok_or(Error::OutOfRange)?;
    let mut read = |lba: u64, buf: &mut [u8]| {
        let count = (buf.len() / SECTOR) as u64;
        buf.len().is_multiple_of(SECTOR)
            && dev.check(lba, count, buf.len(), false).is_ok()
            && read(lba, buf)
    };
    let g = gpt::parse(SECTOR, last, &mut read).map_err(Error::Gpt)?;
    if !admit(&g) {
        return Err(Error::Unsupported);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(g.parts.len())
        .map_err(|_| Error::NoMemory)?;
    for p in &g.parts {
        // `CDrv` holds sectors as I64: the exclusive end must fit, so every sum of an
        // offset and a length inside the partition does too.
        let end = i64::try_from(p.end)
            .ok()
            .and_then(|e| e.checked_add(1))
            .ok_or(Error::Unsupported)?;
        let offset = i64::try_from(p.start).map_err(|_| Error::Unsupported)?;
        let size = end - offset; // `parse` checked start <= end
        let mut b = [0u8; SECTOR];
        if !read(p.start, &mut b) {
            return Err(Error::Io);
        }
        out.push(Drive {
            index: p.index,
            offset,
            size,
            fs: if p.type_guid == crate::journal::TYPE {
                Fs::Journal
            } else if p.type_guid == crate::update::SLOT_TYPE {
                Fs::Slot
            } else if p.type_guid == crate::update::STATE_TYPE {
                Fs::BootState
            } else if redsea(&b, offset, size) {
                Fs::RedSea
            } else {
                Fs::Unknown
            },
            read_only: dev.read_only || g.degraded,
        });
    }
    Ok(out)
}

fn i64le(b: &[u8], at: usize) -> i64 {
    let mut v = [0; 8];
    v.copy_from_slice(&b[at..at + 8]);
    i64::from_le_bytes(v)
}

/// A RedSea boot block (`CRedSeaBoot`, Kernel/KernelA.HH:2335) the partition can mount.
/// Cluster numbers are absolute sectors (`Clus2Blk`, Kernel/BlkDev/DskClus.HC:31), so the
/// file system must have been formatted at this offset (`RedSeaFmt` stores it in
/// `drv_offset`, Kernel/BlkDev/FileSysRedSea.HC:108) and must end inside
/// the partition: the drive code checks its size only against the whole device.
fn redsea(b: &[u8], offset: i64, size: i64) -> bool {
    let (drv_offset, sects, root, bitmap) = (i64le(b, 8), i64le(b, 16), i64le(b, 24), i64le(b, 32));
    b[3] == 0x88
        && b[510..512] == [0x55, 0xAA]
        && drv_offset == offset
        && (1..=size).contains(&sects)
        && (1..sects).contains(&bitmap)
        && match (offset.checked_add(bitmap), offset.checked_add(sects)) {
            (Some(data), Some(end)) => (data..end).contains(&root),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpt::tests::{P512, build};
    use alloc::collections::BTreeMap;
    use alloc::vec;

    fn dev(img: &[u8]) -> Dev {
        Dev {
            blk_size: 512,
            blocks: (img.len() / 512) as u64,
            read_only: false,
        }
    }

    /// A RedSea boot block at partition 2 (blocks 128 to 1023) of the GPT fixture.
    fn disk() -> Vec<u8> {
        let mut img = build(512, 2048, 128, &P512);
        boot(&mut img, 128, 896);
        img
    }

    fn boot(img: &mut [u8], offset: i64, sects: i64) {
        let b = &mut img[offset as usize * 512..][..512];
        b[3] = 0x88;
        for (at, v) in [(8, offset), (16, sects), (24, offset + 2), (32, 2)] {
            b[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        b[510..512].copy_from_slice(&[0x55, 0xAA]);
    }

    fn run(img: &[u8], d: &Dev) -> Result<Vec<Drive>, Error> {
        drives(d, |lba, buf| read_mem(d, img, lba, buf).is_ok())
    }

    #[test]
    fn check_ranges() {
        let d = Dev {
            blk_size: 512,
            blocks: 2048,
            read_only: false,
        };
        assert_eq!(d.check(0, 0, 0, false), Ok(0));
        assert_eq!(d.check(2047, 1, 512, false), Ok(512));
        assert_eq!(d.check(2048, 0, 0, false), Ok(0));
        assert_eq!(d.check(2048, 1, 512, false), Err(Error::OutOfRange));
        assert_eq!(d.check(2047, 2, 1024, false), Err(Error::OutOfRange));
        assert_eq!(d.check(u64::MAX, 1, 512, false), Err(Error::OutOfRange));
        assert_eq!(
            d.check(0, u64::MAX, usize::MAX, false),
            Err(Error::OutOfRange)
        );
        assert_eq!(d.check(0, 2, 1023, false), Err(Error::OutOfRange));
        assert_eq!(d.check(0, 1, 512, true), Ok(512));
        let d = Dev {
            read_only: true,
            ..d
        };
        assert_eq!(d.check(0, 1, 512, true), Err(Error::ReadOnly));
        assert_eq!(d.check(0, 1, 512, false), Ok(512));
        let d = Dev {
            blk_size: 4096,
            blocks: 16,
            read_only: false,
        };
        assert_eq!(d.check(15, 1, 4096, false), Ok(4096));
        assert_eq!(d.check(15, 1, 512, false), Err(Error::OutOfRange));
    }

    #[test]
    fn read_mem_blocks() {
        let img: Vec<u8> = (0..4096u32).map(|i| (i / 512) as u8).collect();
        let d = dev(&img);
        let mut b = [0u8; 1024];
        read_mem(&d, &img, 3, &mut b).unwrap();
        assert!(b[..512].iter().all(|&x| x == 3) && b[512..].iter().all(|&x| x == 4));
        assert_eq!(read_mem(&d, &img, 7, &mut b), Err(Error::OutOfRange));
        assert_eq!(read_mem(&d, &img, 0, &mut b[..100]), Err(Error::OutOfRange));
        // A device that claims more blocks than its image holds fails as I/O.
        let big = Dev { blocks: 9, ..d };
        assert_eq!(read_mem(&big, &img, 7, &mut b), Err(Error::Io));
    }

    #[test]
    fn g_redsea() {
        let img = disk();
        let ds = run(&img, &dev(&img)).unwrap();
        let summary: Vec<_> = ds
            .iter()
            .map(|d| (d.index, d.offset, d.size, d.fs))
            .collect();
        assert_eq!(
            summary,
            [
                (0, 64, 64, Fs::Unknown),
                (1, 128, 896, Fs::RedSea),
                (2, 1024, 477, Fs::Unknown)
            ]
        );
        assert!(ds.iter().all(|d| !d.read_only));
    }

    #[test]
    fn redsea_must_fit() {
        for (field, v) in [
            (8, 0),     // formatted for another offset
            (16, 897),  // larger than the partition
            (16, 0),    // no sectors
            (32, 896),  // bitmap fills the drive
            (24, 129),  // root inside the bitmap
            (24, 1024), // root past the end
        ] {
            let mut img = disk();
            img[128 * 512 + field..][..8].copy_from_slice(&(v as i64).to_le_bytes());
            let ds = run(&img, &dev(&img)).unwrap();
            assert_eq!(ds[1].fs, Fs::Unknown, "field {field} = {v}");
        }
        let mut img = disk();
        img[128 * 512 + 511] = 0;
        assert_eq!(run(&img, &dev(&img)).unwrap()[1].fs, Fs::Unknown);
    }

    #[test]
    fn admission_sees_degradation_before_read_only_policy() {
        let mut img = disk();
        let d = Dev {
            read_only: true,
            ..dev(&img)
        };
        let discover = |image: &[u8]| {
            drives_if(
                &d,
                |lba, buf| read_mem(&d, image, lba, buf).is_ok(),
                |g| !g.degraded,
            )
        };
        assert!(discover(&img).unwrap().iter().all(|p| p.read_only));
        img[512 + 16] ^= 1;
        assert_eq!(discover(&img), Err(Error::Unsupported));
        assert_eq!(run(&img, &d).unwrap()[1].fs, Fs::RedSea);
    }

    #[test]
    fn degraded_is_read_only() {
        let mut img = disk();
        img[512 + 16] ^= 1; // primary header CRC
        let ds = run(&img, &dev(&img)).unwrap();
        assert_eq!(ds[1].fs, Fs::RedSea);
        assert!(ds.iter().all(|d| d.read_only));
        let img = disk();
        let d = Dev {
            read_only: true,
            ..dev(&img)
        };
        assert!(run(&img, &d).unwrap().iter().all(|d| d.read_only));
    }

    #[test]
    fn refused_disks() {
        let img = disk();
        let d = Dev {
            blk_size: 4096,
            blocks: 256,
            read_only: false,
        };
        assert_eq!(run(&img, &d), Err(Error::Unsupported));
        assert_eq!(
            run(
                &[],
                &Dev {
                    blocks: 0,
                    ..dev(&img)
                }
            ),
            Err(Error::OutOfRange)
        );
        let mut img = disk();
        img[446 + 4] = 0;
        assert_eq!(run(&img, &dev(&img)), Err(Error::Gpt(gpt::Error::NotGpt)));
    }

    /// The device is shorter than the image: no block past it is read, and the table,
    /// whose geometry no longer fits, is refused.
    #[test]
    fn truncated_device() {
        let img = disk();
        for blocks in [1, 2, 33, 1024, 2047] {
            let d = Dev {
                blocks,
                ..dev(&img)
            };
            let mut top = 0;
            let res = drives(&d, |lba, buf| {
                top = top.max(lba + (buf.len() / 512) as u64);
                read_mem(&d, &img, lba, buf).is_ok()
            });
            assert!(matches!(res, Err(Error::Gpt(_))), "{blocks}: {res:?}");
            assert!(top <= blocks, "{blocks}: read up to {top}");
        }
        let short = &img[..1100 * 512];
        let d = dev(&img); // claims the full size; the image behind it is short
        let res = drives(&d, |lba, buf| read_mem(&d, short, lba, buf).is_ok());
        assert!(
            res.unwrap().iter().all(|d| d.read_only),
            "backup unreadable: degraded"
        );
    }

    #[test]
    fn drive_read_fails() {
        let img = disk();
        let d = dev(&img);
        let res = drives(&d, |lba, buf| {
            lba != 128 && read_mem(&d, &img, lba, buf).is_ok()
        });
        assert_eq!(res, Err(Error::Io));
    }

    /// The blocks a GPT with 128 entries around `parts` occupies on a disk whose last block
    /// is `last`, and nothing else: a sparse disk of any size.
    fn sparse_gpt(last: u64, parts: &[(u64, u64)]) -> BTreeMap<u64, Vec<u8>> {
        let mut disk = BTreeMap::new();
        let mut arr = vec![0u8; 128 * 128];
        for (i, &(s, e)) in parts.iter().enumerate() {
            let en = &mut arr[i * 128..][..128];
            en[..16].fill(0xA0);
            en[16] = i as u8 + 1;
            en[32..40].copy_from_slice(&s.to_le_bytes());
            en[40..48].copy_from_slice(&e.to_le_bytes());
        }
        let mut mbr = vec![0u8; 512];
        mbr[446 + 4] = 0xEE;
        mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        mbr[446 + 12..446 + 16].copy_from_slice(&(last.min(0xFFFF_FFFF) as u32).to_le_bytes());
        mbr[510..512].copy_from_slice(&[0x55, 0xAA]);
        disk.insert(0, mbr);
        for (lba, alt, alba) in [(1, last, 2), (last, 1, last - 32)] {
            for (i, blk) in arr.chunks(512).enumerate() {
                disk.insert(alba + i as u64, blk.to_vec());
            }
            let mut h = vec![0u8; 512];
            h[..8].copy_from_slice(b"EFI PART");
            h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
            h[12..16].copy_from_slice(&92u32.to_le_bytes());
            for (at, v) in [(24, lba), (32, alt), (40, 34), (48, last - 33), (72, alba)] {
                h[at..at + 8].copy_from_slice(&v.to_le_bytes());
            }
            h[80..84].copy_from_slice(&128u32.to_le_bytes());
            h[84..88].copy_from_slice(&128u32.to_le_bytes());
            h[88..92].copy_from_slice(&gpt::crc32(&[&arr]).to_le_bytes());
            let crc = gpt::crc32(&[&h[..16], &[0; 4], &h[20..92]]);
            h[16..20].copy_from_slice(&crc.to_le_bytes());
            disk.insert(lba, h);
        }
        disk
    }

    /// A partition near `i64::MAX` on a disk of more than 2^63 blocks, with a RedSea boot
    /// block that matches it. Only the blocks the GPT and the boot block use exist.
    fn huge(start: u64, sects: i64) -> Result<Vec<Drive>, Error> {
        let last = (1u64 << 63) + 1000;
        let mut disk = sparse_gpt(last, &[(start, start + 31)]);
        let mut b = vec![0u8; 512];
        b[3] = 0x88;
        let offset = start as i64;
        for (at, v) in [
            (8, offset),
            (16, sects),
            (24, offset.wrapping_add(2)),
            (32, 2),
        ] {
            b[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        b[510..512].copy_from_slice(&[0x55, 0xAA]);
        disk.insert(start, b);
        let d = Dev {
            blk_size: 512,
            blocks: last + 1,
            read_only: false,
        };
        drives(&d, |lba, buf| {
            for (i, c) in buf.chunks_mut(512).enumerate() {
                match disk.get(&(lba + i as u64)) {
                    Some(b) => c.copy_from_slice(b),
                    None => c.fill(0),
                }
            }
            true
        })
    }

    #[test]
    fn end_past_i64() {
        let max = i64::MAX as u64;
        // Exclusive end i64::MAX + 22: refused before any sum is formed.
        assert_eq!(huge(max - 10, 32), Err(Error::Unsupported));
        // Last sector i64::MAX: the exclusive end overflows.
        assert_eq!(huge(max - 31, 32), Err(Error::Unsupported));
        // Exclusive end exactly i64::MAX: the largest partition a `CDrv` can hold.
        let ds = huge(max - 32, 32).unwrap();
        assert_eq!(
            (ds[0].offset, ds[0].size, ds[0].fs),
            (i64::MAX - 32, 32, Fs::RedSea)
        );
        // A boot block claiming more sectors than the partition is refused, not summed.
        assert_eq!(huge(max - 32, i64::MAX).unwrap()[0].fs, Fs::Unknown);
    }
}
