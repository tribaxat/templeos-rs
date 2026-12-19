//! The installer for Adam and live Eve (docs/P7-Install.md): copies the running
//! system onto the blank QEMU NVMe disk that `nvme` admitted, in the layout of
//! `klib::install`. The ESP gets the boot volume's AD19 boot
//! selector, as `\EFI\BOOT\BOOTX64.EFI`, and, when the boot volume has them,
//! `\EFI\TOS\PROFILE.TXT` as `\Profile.TXT` and the desktop's fonts `\Fonts\Sans.TTF` and
//! `\Fonts\Mono.TTF`; the data partition gets an empty RedSea file system, drive C at the
//! next boot, and the journal partition a clear header (docs/AD8-Durability.md). Slot A of
//! AD19 gets the source kernel and drive B under an
//! unsigned manifest, and the boot-state record names it active and confirmed
//! (docs/AD19-Update.md, "Installer"); slot B stays empty.
//!
//! Write order keeps LBA 0 blank until the final step: the partitions' contents,
//! a flush, slot A's header, a flush, both GPT copies, a flush, and last the protective
//! MBR and a flush. Once the MBR write starts, failure leaves persistence uncertain.
use crate::{cpu, log, nvme, ramdisk};
use alloc::vec::Vec;
use klib::install::{
    BLK, DATA_START, Data, ESP_START, Esp, Gpt, Layout, SLOT_A, SLOT_B, STATE_START,
};
use klib::update::{COPY_AT, Record, Slot};

/// The boot volume's files the installer copies, as `boot` read them.
#[derive(Clone, Copy)]
pub struct Source {
    /// The live kernel in EFI/TOS/KERNEL.EFI or the direct boot kernel.
    pub efi: Option<&'static [u8]>,
    /// The live BOOTX64.EFI or the direct boot source’s SELECT.EFI.
    pub select: Option<&'static [u8]>,
    /// `\EFI\TOS\PROFILE.TXT`, at most 64 bytes: the profile the installed disk boots,
    /// written to its ESP as `\Profile.TXT` (I89). `Err` when it is there but unusable.
    pub profile: Result<Option<&'static [u8]>, &'static str>,
    /// `\Fonts\Sans.TTF` and `\Fonts\Mono.TTF`, at most 1 MiB each (docs/AD12-Look.md).
    pub fonts: [Option<&'static [u8]>; 2],
}

impl Source {
    pub const NONE: Source = Source {
        efi: None,
        select: None,
        profile: Ok(None),
        fonts: [None; 2],
    };
}

/// Set by `main` before any task runs.
static mut SOURCE: Source = Source::NONE;
static LIVE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn live() -> bool {
    LIVE.load(core::sync::atomic::Ordering::Relaxed)
}

pub const ADAM: &[u8] = b"compatibility\n";
pub const EVE: &[u8] = b"modern\n";

pub fn set_source(s: Source, live: bool) {
    LIVE.store(
        live && s.efi.is_some(),
        core::sync::atomic::Ordering::Relaxed,
    );
    // SAFETY: called once by `main` before tasks run.
    unsafe { (&raw mut SOURCE).write(s) };
}

pub enum Outcome {
    Installed,
    Uncertain,
}

const FAULT: &str = match option_env!("KERNEL_INSTALL_FAULT") {
    Some(f) => {
        assert!(
            nvme::same(f, "stop") || nvme::same(f, "flush"),
            "KERNEL_INSTALL_FAULT takes stop or flush"
        );
        if cfg!(debug_assertions) { f } else { "" }
    }
    None => "",
};

/// Blocks per write command batch: 64 KiB.
const CHUNK: u64 = 128;
/// A flush after every 16 MiB written: one flush of the whole install (over 100 MiB)
/// can outlast the driver's one-second command bound while the host writes it back.
/// The flushes only add ordering, so the write order below still holds.
const FLUSH_BLKS: u64 = 16 << 11;

/// Writes blocks `lba` to `lba + n` from `fill(i, block)`, `i` counted from `lba`.
fn write(
    index: usize,
    lba: u64,
    n: u64,
    mut fill: impl FnMut(u64, &mut [u8]),
) -> Result<(), &'static str> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(CHUNK as usize * BLK)
        .map_err(|_| "no memory")?;
    buf.resize(CHUNK as usize * BLK, 0);
    let mut i = 0;
    while i < n {
        let k = (n - i).min(CHUNK);
        for (j, b) in buf
            .as_chunks_mut::<BLK>()
            .0
            .iter_mut()
            .take(k as usize)
            .enumerate()
        {
            fill(i + j as u64, b);
        }
        let flush = (i + k).is_multiple_of(FLUSH_BLKS);
        nvme::install_write(index, lba + i, &buf[..k as usize * BLK], flush)?;
        i += k;
    }
    Ok(())
}

/// Seven random, distinct version-4 GUIDs: the disk's and the six partitions'.
fn guids() -> [[u8; 16]; 7] {
    // SAFETY: RDTSC has no side effects.
    let mut x = unsafe { core::arch::x86_64::_rdtsc() } ^ crate::api::Now() as u64;
    let mut next = || {
        // splitmix64
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    core::array::from_fn(|_| {
        let mut g = [0; 16];
        g[..8].copy_from_slice(&next().to_le_bytes());
        g[8..].copy_from_slice(&next().to_le_bytes());
        g[7] = (g[7] & 0x0F) | 0x40;
        g[8] = (g[8] & 0x3F) | 0x80;
        g
    })
}

/// Installs onto the blank disk. Runs with the disk lock held and interrupts off, on CPU0
/// (`nvme`'s state is CPU0's); no HolyC code runs inside.
pub fn run(index: usize, choice: Option<&'static [u8]>) -> Result<Outcome, &'static str> {
    let blocks = nvme::blank(index)?;
    // SAFETY: written once before tasks run.
    let src = unsafe { (&raw const SOURCE).read() };
    let efi = src.efi.ok_or("no source kernel was loaded")?;
    let select = src.select.ok_or("no source selector was loaded")?;
    let profile = choice.or(src
        .profile
        .map_err(|_| "EFI/TOS/PROFILE.TXT cannot be read or is over 64 bytes")?);
    if profile.is_some() && crate::boot::profile(profile).is_err() {
        return Err("the profile is unknown or needs a KERNEL_ADAM=dev kernel");
    }
    let l = Layout::new(blocks).map_err(|e| match e {
        klib::install::Error::TooSmall => "the disk is too small",
        klib::install::Error::TooBig => "the disk is too large",
    })?;
    let esp =
        Esp::new(select, None, profile, src.fonts).map_err(|_| "the files do not fit the ESP")?;
    let data = Data::new(&l, crate::api::Now());
    let ids = guids();
    let g = Gpt::new(&l, ids);
    // RDRAND when the CPU has it (QEMU's default model lacks it); otherwise as random as
    // the GUIDs. Never zero.
    let mut last = [0; 8];
    last.copy_from_slice(&ids[6][8..]);
    let stamp = cpu::rdrand64().unwrap_or(u64::from_le_bytes(last)).max(1);
    let manifest = klib::install::manifest(efi, ramdisk::image())
        .ok_or("the kernel or drive B does not fit slot A")?;
    let slot = Slot::new(&manifest, &[], efi, ramdisk::image(), stamp)
        .ok_or("the kernel or drive B does not fit slot A")?;
    if !nvme::take_blank() {
        return Err("install already attempted this boot");
    }
    log!(
        "install: {} blocks, ESP at {} {} blocks used, data at {} size {}, journal at {}, efi {} bytes, image {} bytes, selector {} bytes",
        blocks,
        ESP_START,
        esp.used(),
        DATA_START,
        l.data_blks(),
        l.journal_start(),
        efi.len(),
        ramdisk::image().len(),
        select.len()
    );
    let len = |f: Option<&[u8]>| f.map_or(0, <[u8]>::len);
    log!(
        "install: profile {} bytes, fonts Sans.TTF {} Mono.TTF {} bytes",
        len(profile),
        len(src.fonts[0]),
        len(src.fonts[1])
    );
    // First, since the blank check reads only LBA 0: a reused disk may still hold a slot
    // header that verifies or a record copy with a higher sequence number.
    for lba in [SLOT_B, STATE_START + COPY_AT[1], SLOT_A] {
        write(index, lba, 1, |_, b| b.fill(0))?;
    }
    write(index, ESP_START, esp.used(), |s, b| esp.sector(s, b))?;
    let rec = Record::installed(stamp).encode();
    write(index, STATE_START + COPY_AT[0], 1, |_, b| {
        b.copy_from_slice(&rec)
    })?;
    write(index, SLOT_A + 1, slot.used() - 1, |i, b| {
        slot.block(i + 1, b)
    })?;
    write(index, DATA_START, data.used(), |i, b| data.sector(i, b))?;
    // A clear journal header: no transaction to replay (docs/AD8-Durability.md).
    write(index, l.journal_start(), 1, |_, b| b.fill(0))?;
    nvme::install_write(index, 0, &[], true)?;
    log!("install: partitions written and flushed");
    // Only once its body is durable, so a valid header never describes lost bytes.
    nvme::install_write(index, SLOT_A, &slot.header.encode(), true)?;
    log!("install: slot A stamp {:#018x} written and flushed", stamp);
    nvme::install_write(index, Gpt::backup_array_lba(&l), &g.array, false)?;
    nvme::install_write(index, blocks - 1, &g.backup, false)?;
    nvme::install_write(index, 2, &g.array, false)?;
    nvme::install_write(index, 1, &g.primary, true)?;
    log!("install: GPT written and flushed");
    if FAULT == "stop" {
        log!("install: fault stop before the protective MBR");
        return Err("stopped by KERNEL_INSTALL_FAULT");
    }
    // Losing the final acknowledgement cannot tell us whether LBA 0 persisted.
    let result = nvme::install_write(index, 0, &g.mbr, true).and_then(|()| {
        if FAULT == "flush" {
            Err("simulated lost flush acknowledgement")
        } else {
            Ok(())
        }
    });
    if let Err(why) = result {
        log!("install: MBR persistence uncertain: {why}");
        return Ok(Outcome::Uncertain);
    }
    Ok(Outcome::Installed)
}
