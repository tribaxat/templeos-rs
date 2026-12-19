# P7 install: the compatibility profile on a QEMU NVMe image

This document is the design and the acceptance record of [issue #29](https://github.com/AMisljenovic/templeos-rs/issues/29): install the compatibility profile onto an NVMe disk image and boot it from there with USB input. It builds on the NVMe driver of #24 ([P7-DMA-Integration.md](P7-DMA-Integration.md)), the GPT and block contract of #22 ([P7-Block-Readiness.md](P7-Block-Readiness.md)) and USB input of #26 ([P7-HID-Integration.md](P7-HID-Integration.md)). Decision I52 in [RustPort-Plan.md](RustPort-Plan.md) summarises it.

The original installs onto MBR partitions with a BIOS boot loader (`Misc/OSInstall.HC`, `Adam/Opt/Boot/`). None of that applies under UEFI, so the installer is new code, not a port.

## Scope and safety

On the [live medium](Commands.md#nvme-and-install), choose Install at the live menu or Try Eve, then Install from the Eve launcher. `NVMeInstall()` in Adam exists only in a `KERNEL_ADAM=dev` build (#775). Each row shows a one-based number, Identify model, size in MiB and blank status. The list covers namespace 1 of up to five admitted QEMU controllers in PCI order, the [DMA limit](P7-DMA-Integration.md). Namespace 2 remains reserved for the SDK. Select a blank row, choose Eve (`modern`) and confirm with Y. Only `NVMeInstall()` of the dev build also offers Adam (`compatibility`). Esc cancels. Neither profile mounts these targets.

The live supervisor sends the list to the Install package it launches and accepts one disk index and profile on that child's private output channel. Only the supervisor may use [call 54](AD6-Process-Contract.md). The kernel validates the index and profile, checks the entire first sector again under the disk lock and holds that lock through the final flush. Adam prompts outside the lock and enters the same writer. Direct development boots keep the unattended source profile.

* The installer writes only through the NVMe driver, and the driver admits only QEMU's own NVMe model (1b36:0010) in a kernel built with `KERNEL_NVME=qemu` (decision I43). The installer also requires the Identify model string `QEMU NVMe Ctrl` and 512-byte blocks. A default build has no controller, and its `NVMeInstall` returns FALSE without a write.
* The installer requires every byte of LBA 0 to be zero. Even a partial MBR without a valid signature, another file system or a key header makes the disk ineligible. Outside live boots, the driver mounts a GPT RedSea partition as drive C.
* Cancellation and failed checks leave the disk unchanged and allow another choice. The first write attempt consumes the boot-wide permission to install, even if the write fails. Live disk lists still read LBA 0 on each online target.
* Tests use disposable images under `target/`. Host disks, physical partitions and the host EFI partition are never touched.

## Supported layout

The layout is the one of "Disk layout" in [AD19-Update.md](AD19-Update.md) (decision I85, which replaced I52 in U4, [#309](https://github.com/AMisljenovic/templeos-rs/issues/309)): the ESP holds the AD19 boot selector, a boot-state partition and two system slots lie between it and drive C, and the installed disk boots its kernel and RAM disk image from slot A through the selector. Disks installed before U4 kept the kernel and `TEMPLEOS.IMG` on the ESP; they are installed again.

Every number is a 512-byte block. `N` is the disk's last block. The disk must have at least `DATA_START + DATA_MIN + JOURNAL_BLKS + 33` = 839,713 blocks (about 410 MiB); a smaller disk is refused before any write. The test disks are 512 MiB.

| Blocks | Content |
|---|---|
| 0 | Protective MBR: one record of type 0xEE from LBA 1 over the disk |
| 1 | Primary GPT header |
| 2 to 33 | Primary entry array: 128 entries of 128 bytes |
| 34 to 2047 | Unused |
| 2048 to 264,191 | EFI system partition, 128 MiB, type `C12A7328-F81F-11D2-BA4B-00A0C93EC93B`, name "EFI system" |
| 264,192 to 266,239 | Boot state, 1 MiB, type `796DED8A-B292-4525-B162-04BE53B61E77`, name "Boot state": record copy 0 at its block 0, copy 1 at block 8 (`klib::update::Record`) |
| 266,240 to 528,383 | Slot A, 128 MiB, type `A16E0605-937C-4B20-B068-321C9FDB4BBC`, name "System A": header, manifest, kernel and RAM disk image (`klib::update::Slot`) |
| 528,384 to 790,527 | Slot B, 128 MiB, the same type, name "System B"; the installer leaves it without a header |
| 790,528 to N - 16,417 | Data partition, the rest of the disk, type `E124AEDC-6858-4106-96D9-5DB68FAFDB4C` (this project's RedSea data type, generated for it), name "TempleOS" |
| N - 16,416 to N - 33 | Journal partition of drive C, 16,384 blocks (8 MiB), type `813610AB-182B-41A9-A0BA-9D3018503091`, name "Journal"; the installer clears its first block ([AD8-Durability.md](AD8-Durability.md)) |
| N - 32 to N - 1 | Backup entry array |
| N | Backup GPT header |

The disk GUID and the six partition GUIDs are random version-4 GUIDs from the time-stamp counter and the clock. `blk::drives` reports the boot-state partition and the slots as `Fs::BootState` and `Fs::Slot`, which are never mounted, like the journal.

**Slot A and the record.** Slot A holds the source kernel as its kernel and drive B as its image, under an unsigned manifest with `version installed` and a `source` of 40 zeros (`klib::install::manifest`), with SHA-256 digests from the `sha2` crate (D21). Its stamp comes from RDRAND, or from the time-stamp counter on a CPU without it (QEMU's default model). Record copy 0 has sequence number 1 and names A active and confirmed with that stamp, without a trial; copy 1 is zero.

**ESP: FAT32, written once.** One sector per cluster, 32 reserved sectors (boot sector at 0 and 6, FSInfo at 1 and 7), two FATs, root directory at cluster 2. It holds `\EFI\BOOT\BOOTX64.EFI`, the AD19 boot selector. The selector passes the installed `\PROFILE.TXT` to the kernel (I54). Live installs write the selected profile, overriding the source default. Direct development installs copy `\EFI\TOS\PROFILE.TXT` when present. The ESP also holds any available `\FONTS\SANS.TTF` and `\FONTS\MONO.TTF`, the modern desktop's fonts ([AD12-Look.md](AD12-Look.md)), which the kernel still reads from the ESP; the `\FONTS` directory is always there (decision I89). It holds neither the kernel nor `TEMPLEOS.IMG`, which live in slot A. Names are 8.3 only; the firmware matches them without regard to case, so the `PROFILE.TXT` and `Fonts\Sans.TTF` lookups find them. Each file is contiguous, in the order `BOOTX64.EFI`, `PROFILE.TXT`, `SANS.TTF`, `MONO.TTF`, after the four directories (`klib::install::Esp` can still place a `TEMPLEOS.IMG` first; the installer leaves it out). The ESP stays 128 MiB, 258,016 clusters, above FAT32's 65,525 minimum. The free count in FSInfo is "unknown". Nothing in the kernel or the selector writes the ESP after the install, so there is no general FAT writer: the format is the pure function `klib::install::Esp`.

**Data: RedSea, the writable file system.** The durable file system is RedSea, the original's own, because `klib::dsk` already reads and writes it on NVMe and AHCI disks through the hardware dispatch, with a flush after every write (P7-Block-Readiness.md). The installer formats it as `RedSeaFmt` (`Kernel/BlkDev/FileSysRedSea.HC:94`) does at the partition's offset: the boot block, the bitmap, and a one-block root directory after the last bitmap block (`klib::install::Data`). At the next boot `blk::drives` sees the ESP as unknown, the data partition as RedSea and the journal partition as its journal; the kernel replays the journal if needed and `gpt_drvs_add` mounts the data partition as drive C. Each disk operation on drive C is then one atomic transaction through the journal ([AD8-Durability.md](AD8-Durability.md), decision I59); the RedSea format itself is the original's.

The boot drive stays the RAM disk B, now the image the selector read from the booted slot and handed over; writes to B are still lost at power-off (decision I32). What must survive goes on C.

## Install procedure

`NVMeInstall()` (declared in `patches/Kernel/KernelUEFI.HH`, implemented in `kernel/src/install.rs`) runs on core 0 under the disk lock with interrupts off, so no file function changes drive B while it is copied. In order:

1. Checks: an admitted, online, 512-byte QEMU NVMe disk whose LBA 0 reads back all zero; a disk large enough; the kernel and selector from the source layout below, read before `ExitBootServices` in a `KERNEL_NVME=qemu` build; the source profile file, if present, is readable and at most 64 bytes, and the selected profile (or the source profile on a direct install) is valid when supplied (`klib::profile::select`); the files fit the ESP; the kernel and drive B fit slot A (15 MiB and 112 MiB). The same build loads `\Fonts\Sans.TTF` and `\Fonts\Mono.TTF` (at most 1 MiB each); a font that is missing or cannot be read is not copied, and the installed modern boot then falls back to the 8x8 font for it. A failed check writes nothing. The log line `install: profile N bytes, fonts Sans.TTF N Mono.TTF N bytes` says what is copied (0 for a file left out).
2. Slot B's header block, record copy 1 and slot A's header block as zeros: the blank check reads only LBA 0, so a reused disk may still hold a slot header that verifies or a record copy with a higher sequence number. Then the ESP's used sectors (metadata, directories and files), record copy 0, slot A's body (manifest, kernel and image, zero between them), the data partition's boot block, bitmap and root directory, and the journal partition's cleared first block, in 64 KiB commands with a flush after every 16 MiB of a part (one flush of the whole install could outlast the driver's one-second command bound); then a flush.
3. Slot A's header, a flush (`install: slot A stamp ... written and flushed`).
4. The backup array and header, the primary array and header, a flush.
5. The protective MBR, a flush.

Before step 5, an interruption can leave partial data but LBA 0 remains zero. Boot the source medium again to retry. Once the protective MBR write starts, a failed write or flush leaves persistence uncertain. Some or all of LBA 0 may have reached disk. Adam warns and returns FALSE. Eve receives `E_RECOVERY` and warns the user. Reboot and inspect the target before deciding what to do. Only an entirely zero LBA 0 permits a retry. A successful final flush completes the install.

Debug builds support two fault points. `KERNEL_INSTALL_FAULT=stop` stops after step 4. `KERNEL_INSTALL_FAULT=flush` simulates a lost acknowledgement after the final flush. `test_release.py` verifies that the latter reports uncertainty despite a persisted MBR, lists a separate blank disk and refuses to write it during the same boot.

## Installed boot

OVMF boots `\EFI\BOOT\BOOTX64.EFI`, the selector, from the NVMe ESP (removable-media path) when the NVMe device has `bootindex=0` and no other disk exists. The selector finds the layout on its own disk, decides by the boot-state record, verifies the slot, and starts its kernel with the image and `\PROFILE.TXT` in the hand-over table ([AD19-Update.md](AD19-Update.md), "Hand-over to the kernel"). The kernel's device is the ESP, so it reads the fonts there; the NVMe driver resets the controller through the QEMU route and mounts drive C. A trial boot is confirmed by the kernel once `StartOS.HC` has run (compatibility profile). `run_kernel.run(..., esp=False)` leaves out the run's own FAT directory drive, so the image is the only boot medium.

## Acceptance

`py -I tools/scripts/test_install.py` runs every step below under `-accel whpx`, one QEMU at a time, with kernels built with `KERNEL_NVME=qemu KERNEL_USB=qemu`. `tools/scripts/check_install.py` reads the image independently of the Rust code: zlib's CRC32 for the GPT and the AD19 headers and records, hashlib's SHA-256 for the slot digests, its own FAT32 reader, and `redsea_extract.walk` for the data partition. Its writers make slot and record states for the AD19 tests; `test_check_install.py` tests them against fixed bytes that `klib::update`'s tests also recompute (`klib/tests/ref/Update.txt`).

| Step | Oracle |
|---|---|
| Interrupted install (fault build, blank 512 MiB disk) | Both GPT copies written and flushed, the MBR not; `NVMeInstall` returns FALSE; the host sees a disk without MBR signature |
| Recovery (normal build, same disk) | The kernel finds the disk blank again, installs, returns TRUE; `check_install.py check` passes: GPT copies valid and equal, the six partitions of AD19 at their blocks, FAT32 geometry, `BOOTX64.EFI` byte-identical to the boot volume's `\EFI\TOS\SELECT.EFI`, no `TEMPLEOS.IMG`, slot A verifying with its kernel byte-identical to the boot volume's `BOOTX64.EFI`, its image the size of the boot volume's `TEMPLEOS.IMG` and the installer's manifest, slot B's header block zero, record copy 0 the installer's and copy 1 zero, RedSea boot block at the data partition's offset. The image is kept as `last-good.img` |
| Refusals | A second install onto the installed disk (drive C mounted, `nvme: 1 of 6 partitions mounted`), an install onto a blank 256 MiB disk (below the minimum) and an install onto a 512 MiB disk whose LBA 0 holds other data without the MBR signature return FALSE; both images keep their SHA-256. A default build refuses the controller and returns FALSE; the blank image keeps its SHA-256 |
| Reused disk (#307) | A copy of the installed disk gets a slot B that verifies and a record copy 1 with sequence number 5 from `check_install.py`'s writers, then a zero LBA 0. The install finds it blank and returns TRUE; `check` passes, `slots` finds B without a valid header and `record` finds copy 1 zero and copy 0 the winner |
| Installed boot, twice | q35 without i8042, NVMe with `bootindex=0`, no ESP of the run, USB keyboard and mouse; every key arrives through the USB keyboard. Each boot goes through the selector (`select: the selector's own disk has the layout`, `select: starting slot A`, the kernel's `hand-over: slot A`) and writes no record. The first boot writes `C:/P7Persist.TXT` = `gen1`, the second reads `gen1` and writes `gen2`. Neither run attaches another disk (no `fat:rw` ESP in the recorded QEMU arguments), and the kernel and the selector the runner built for the run, recorded in `run.json`, are byte-identical to slot A's kernel and the installed `BOOTX64.EFI`. That shows deterministic rebuilds equal the installed files; they are not hashes taken from the booted machine. |
| Trial confirmation (#309) | On a copy of the installed disk `check_install.py write-slot` puts the same kernel and image into slot B and `write-record` names B the trial with two tries (copy 1, sequence 2). The installed boot logs `select: starting slot B as a trial`, `hand-over: slot B as a trial`, `boot profile: compatibility` and, after `StartOS.HC`, `update: slot B confirmed, record sequence 4`; `check_install.py record` finds copy 1 with sequence 4, B active, no trial, A and B confirmed |
| Persistence on the host | `check_install.py` extracts the data partition: `P7Persist.TXT` holds `gen2` |
| Installed modern desktop (#330, normal build, blank 512 MiB disk) | The source boots the compatibility profile from a volume with `Fonts\Sans.TTF`, `Fonts\Mono.TTF`, `\EFI\TOS\PROFILE.TXT` `modern` and the RAM disk image of `test_ad11_windows.py`; `install: profile 7 bytes, fonts Sans.TTF 20084 Mono.TTF 13480 bytes`, `r=1`. `check_install.py check` finds `\PROFILE.TXT` and both fonts byte-identical to the source's. The installed disk alone (q35, `-cpu host`, NVMe `bootindex=0`, no `fat:rw` ESP) boots through the selector, which hands over the 7-byte profile, and logs `boot profile: modern`, `modern font: Sans.TTF loaded, 20084 bytes`, `modern font: Mono.TTF loaded, 13480 bytes` and the ready stage `windows`; the screen is saved to `target/install/modern.ppm` |

Evidence of the accepted run is under "Evidence" below.

## Limits

* QEMU only. Hardware NVMe is refused (no firmware-takeover route, phase 8), and so is every disk that is not blank.
* No update in place: reinstalling needs a blank disk. No repair of a damaged GPT or ESP.
* Slot A's image is drive B at the moment of the install, including what the running system changed on B.
* A release kernel installed with the profile `modern` boots only if that image holds `/Modern/Session.ELF`, which only `mkimage.py --session` puts there; the cached `target/esp/TempleOS.IMG` of `run_kernel.py` lacks it, and the modern profile then refuses ([AD12-Shell.md](AD12-Shell.md)).
* Crash consistency is per disk operation, through the journal; its limits are in [AD8-Durability.md](AD8-Durability.md).
* A kernel over 15 MiB or a RAM disk image over 112 MiB does not fit slot A and is refused.
* An installed slot and Try Adam (`KERNEL_ADAM=dev` only) are never install sources. Direct kernel boots provide `EFI/BOOT/BOOTX64.EFI` as the kernel and `EFI/TOS/SELECT.EFI` as the selector. Try Eve or a [confirmed live Install boot](AD19-Update.md#hand-over-to-the-kernel), live Eve since #775, provides `EFI/TOS/KERNEL.EFI` as the kernel and `EFI/BOOT/BOOTX64.EFI` as the selector. It never mounts the target or replays a journal. The user installs from the Eve launcher; `NVMeInstall()` in Adam remains only in the dev build.

## Evidence

`py -I tools/scripts/test_install.py` passed on 2026-12-10 under `-accel whpx`, QEMU 11.1.0 with its bundled OVMF, on this branch's working tree after the LBA 0 rule (recorded per run in `source.diff`). Run directories under `target/runs/`, in order:

| Run | Step | Result |
|---|---|---|
| `20261210-000533-21712-0` | Fault build (`KERNEL_INSTALL_FAULT=stop`, kernel `dd4b0ac8…`), blank 256 MiB disk | Partitions and both GPT copies written and flushed, stopped before the MBR, `r=0`. Host: `blank primary_gpt=True backup_gpt=True`; image `b3378b60…` |
| `20261210-000555-21712-0` | Normal build (kernel `f72870b3…`), the interrupted disk | `nvme: no drives: Gpt(NoMbr)`, LBA 0 still all zero, `install: done`, `r=1`; image `7c19c5f0…` |
| (host) | `check_install.py check` | GPT parts `c12a7328-…` 2048–264191 and `e124aedc-…` 264192–524254, copies equal; `BOOTX64.EFI` 2,501,632 bytes `f72870b3…`, 0 blocks differ; `TEMPLEOS.IMG` 55,625,728 bytes `5830e954…`, 0 blocks differ from the boot volume's; RedSea at 264192, 260,063 sectors, root 264257, bitmap 64 |
| `20261210-000619-21712-0` | Install onto the installed disk | `nvme: 1 of 2 partitions mounted`, refused, `r=0`, image still `7c19c5f0…` |
| `20261210-000639-21712-0` | Install onto a blank 128 MiB disk | `the disk is too small`, `r=0`, image unchanged (`254bcc3f…`) |
| `20261210-000659-21712-0` | Install onto a 256 MiB disk with data in LBA 0 and no MBR signature | `nvme: blank disk kept for the installer`, then `LBA 0 is not all zero`, `r=0`, image unchanged (`2aa31769…`) |
| `20261210-000719-21712-0` | Installed boot 1: q35, `i8042=off`, NVMe `bootindex=0`, xHCI with keyboard and mouse, no `fat:rw` ESP | `keyboard: no PS/2 controller`, `usb: hid Keyboard`, drive C mounted, typed `FileWrite` of `gen1`, `persist=gen1`; QEMU exit 0 through `Reboot` |
| `20261210-000751-21712-0` | Installed boot 2, same set-up | `persist=gen1` read first, then `persist=gen2`; QEMU exit 0 |
| (host) | Both installed-only runs | No other disk attached; the kernel the runner built for them (`run.json` `kernel_sha256` `f72870b3…`) equals the installed `BOOTX64.EFI`, a deterministic rebuild rather than a hash of the booted machine. `check_install.py` extracts `P7Persist.TXT` = `gen2` |
| `20261210-000833-21712-0` | Default build (no `KERNEL_NVME`), blank 256 MiB disk | `nvme: refused, firmware quiescence unproven`, `r=0`, image unchanged (`a6d72ac7…`) |

The first attempt found one defect, now fixed: on q35 OVMF places the NVMe and xHCI 64-bit BARs in the same 2 MiB leaf above the identity map (NVMe at `0xC000004000`), and `paging::map_high` accepted only one high region, so the USB controller was not attached (`usb: attach failed Mmio(...)`) and no key arrived. `map_high` now admits further regions in the same gigabyte (see P7-DMA-Integration.md, "High BARs").

The installed modern desktop step (#330) passed on 2026-12-11 under `-accel whpx`, with every earlier step again, in one `test_install.py` run (runs `20261211-034247-26352-0` to `20261211-034832-26352-0`). The installs without a profile or fonts on the source wrote neither (`check_install.py`: absent, as in the source). Run `20261211-034603-26352-0` installed with `install: profile 7 bytes, fonts Sans.TTF 20084 Mono.TTF 13480 bytes`, and the host found `\PROFILE.TXT` and both fonts byte-identical to the source's. Run `20261211-034627-26352-0` booted the installed disk alone: `boot profile: modern`, `modern font: Sans.TTF loaded, 20084 bytes`, `modern font: Mono.TTF loaded, 13480 bytes`, ready stage `windows`. Its screen is `docs/screenshots/2026-12-11-034933-install-modern-modern.png`. The run's first attempt exposed a defect of `check_install.py`, now fixed: a name missing from a directory returned the directory itself instead of "not found".
