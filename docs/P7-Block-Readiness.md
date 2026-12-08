# P7-block: block-device and GPT readiness contract

This is the proposed implementation contract for [issue #22](https://github.com/AMisljenovic/templeos-rs/issues/22), based on `782c9b4` (`origin/main` when this pass started). It defines the durable block-device semantics, bounded GPT validation, fixtures and acceptance commands that AHCI and NVMe consumers will need. It does not implement a driver, change the HolyC boundary, or complete phase 7. The GPT parser and a read-only block layer exist as registered host modules (`klib::gpt`, `klib::blk`); nothing has been booted.

## Evidence and scope

The baseline interfaces below constrain the proposed design. Original-source citations are paths inside `extracted/TempleOS/`.

| Baseline interface | Finding and consequence |
|---|---|
| `klib/src/dsk.rs`, `blk_read`, `blk_write`, `ram_blks` | The only device type is `BDT_RAM`. Both functions return `Ok(true)` for `cnt <= 0`, check the drive window with checked addition and refuse blocks outside `max_blk+1`, then copy with `core::ptr::copy`. A hardware type must be added behind the same checks, before any copy or DMA. |
| `kernel/src/api/dsk.rs`, `BlkRead`, `BlkWrite`, `d` | The HolyC exports run the whole `klib::dsk` call inside `without_interrupts`. That is safe for a memory copy. It conflicts with a hardware wait (see "Conflicts"). |
| `kernel/src/ramdisk.rs`, `init`, `throw` | Mounts the firmware-loaded `TempleOS.IMG` as drive `B` with `drv_offset` 0 and maps `Throw` to the original exception names. This path must stay unchanged and keep passing its gates. |
| `Kernel/BlkDev/DskBlk.HC:31`, `:71` | Original `BlkRead`/`BlkWrite`: `cnt <= 0` is success; the range check is `drv_offset && blk < drv_offset` or `blk+cnt > drv_offset+size`, throwing `'Drv'`; a write to a read-only device throws `'BlkDev'`. Blocks are absolute device sectors of `BLK_SIZE` (512, `KernelA.HH:2308`). |
| `Kernel/BlkDev/DskATA.HC:355-369`, `:465-500` | The original ATA path waits with `Yield`, uses a 1 s deadline per wait, retries three times, then throws `'BlkDev'`. It never issues a cache flush; a write returns when the PIO transfer ends. |
| `Kernel/BlkDev/DskAddDev.HC:31-151` | Partitions come from the MBR and extended MBR chain. `dv->drv_offset` and `dv->size` are set from the partition record, and RedSea is recognised by the boot block signature `MBR_PT_REDSEA` (`:114`). The original has no GPT code: a search of `extracted/TempleOS` for `GPT`, `EFI PART` and `0xEE` finds no partition handling. |
| `KernelA.HH:2601-2650`, `CBlkDev` | HolyC-visible fields include `type` (`BDT_RAM` … `BDT_ATAPI`, `BDT_TYPES_NUM` 6), `flags`, `base0`, `base1`, `unit`, `blk_size`, `drv_offset` and `max_blk`. The layout is generated and must not change. |
| `kernel/src/pci.rs`, `kernel/src/paging.rs`, `kernel/src/mem.rs`, `kernel/src/timer.rs` | Same baseline as [P7-USB-Readiness.md](P7-USB-Readiness.md): configuration mechanism 1 only, no BAR or capability walker, 4 GiB identity map with no cache-attribute API, `malloc_aligned` throws on failure and carries no DMA limit, HPET ticks are available. |

This slice is: one block contract shared by the RAM disk, AHCI and NVMe; a hardware-independent GPT reader; and the fixtures and commands that prove both. Out of scope for this slice: the AHCI and NVMe drivers themselves, partition-table writing and repair, the installer, FAT32, a disk cache, TRIM/discard, multiple NVMe I/O queues, hot removal of disks, and physical hardware.

Authoritative references: [UEFI Specification 2.10](https://uefi.org/specs/UEFI/2.10/), chapter 5, sections 5.2.3 (protective MBR), 5.3.2 (GPT header) and 5.3.3 (partition entry array); [NVM Express Base Specification 2.0](https://nvmexpress.org/specifications/) and the NVM Command Set specification for Flush, Read, Write, Identify, `CAP.TO` and the volatile write cache; [Serial ATA AHCI 1.3.1](https://www.intel.com/content/www/us/en/io/serial-ata/ahci.html) and ACS-3 for `READ/WRITE DMA EXT` and `FLUSH CACHE EXT`. In this pass the uefi.org pages returned an HTTP 403 browser challenge, so the GPT text was not re-read. The header and entry layouts below were cross-checked against EDK2's [`MdePkg/Include/Uefi/UefiGpt.h`](https://github.com/tianocore/edk2/blob/master/MdePkg/Include/Uefi/UefiGpt.h), fetched in this pass. That file confirms the field order, `EFI_GPT_PART_ENTRY_MIN_SIZE` of 16384, `SizeOfPartitionEntry` as 128 × 2^n, a zero type GUID marking an unused entry, and attribute bits 3–47 reserved. Rules marked "spec" but not in that header must be confirmed against the specification text before the parser is merged.

## Block-device contract

### Layers and ownership

1. **Device layer (kernel).** One module per controller class (`kernel/src/ahci.rs`, `kernel/src/nvme.rs`, proposed) owns its MMIO, DMA memory and PCI function. Each exposes the same four operations on a device handle: `read`, `write`, `flush` and `info`. Dispatch is a `match` on the device kind, the way the original switches on `bd->type`. With RAM, AHCI and NVMe there are three users, so one small enum is justified; no trait object or generic framework is proposed.
2. **Partition layer (`klib`, host-testable).** Proposed `klib/src/gpt.rs`: pure functions over byte slices. It never performs I/O and never allocates more than its bounded tables.
3. **Compatibility drive layer (`klib::dsk`).** `CDrv` keeps `drv_offset` and `size` in 512-byte sectors. A GPT partition becomes a `CDrv` exactly as an MBR partition does in `DskAddDev.HC:94-95`.

### Units and block size

* A device reports its logical block size `L` and its block count. AHCI takes them from IDENTIFY DEVICE; NVMe takes them from Identify Namespace (`LBAF[FLBAS].LBADS`). Only `L` = 512 and `L` = 4096 are accepted. Any other value fails device initialization with `Unsupported`.
* The device API addresses blocks of size `L`. The compatibility layer addresses 512-byte sectors (`BLK_SIZE`). In the first slice a compatibility drive may sit only on a device with `L` = 512. A 4096-byte device can be enumerated and its GPT read, but its partitions are not mounted as `CDrv`s (`Unsupported`). Read-modify-write emulation of 512-byte sectors is not proposed.
* All LBA arithmetic uses `u64` with checked addition and multiplication. A request is range-checked against the device's block count before any DMA descriptor is built.

### Operations

| Operation | Contract |
|---|---|
| `read(dev, lba, count, buf)` | `count == 0` succeeds without I/O. Otherwise `lba + count` must not exceed the block count, and `buf` must hold `count × L` bytes. `Ok` means every byte is valid. On `Err` the contents of `buf` are unspecified; they may be partly written. The driver splits a request at the controller limit (NVMe `MDTS`, the AHCI PRD table size) and bounces data through driver-owned DMA memory. A caller's buffer is never handed to hardware. |
| `write(dev, lba, count, buf)` | Same range and length checks. A read-only device fails with `ReadOnly` before any I/O. `Ok` means the device completed every command. It does **not** mean the data is durable. Submit chunks sequentially and stop on the first error: earlier completed chunks precede an indeterminate failed chunk; later unsubmitted chunks are untouched by this request. The failed chunk may contain a mixture of old and new data subject to the device's reported atomicity guarantees; this layer promises neither prefix-only modification nor whole-block integrity. Split requests are not atomic. |
| `flush(dev)` | On persistent devices, `Ok` is the durability point: every write that returned `Ok` before `flush` was called is on stable media. NVMe issues Flush when the controller reports a volatile write cache, and otherwise succeeds without a command. AHCI issues `FLUSH CACHE EXT`. The RAM disk succeeds immediately but remains volatile: flush gives it no power-loss persistence. A failed flush is reported, never retried silently, and leaves durability unknown. |
| `info(dev)` | Block size, block count, read-only flag, volatile-write-cache presence and the controller's model/serial strings, all validated and bounded. |

Proposed time bounds, measured in elapsed HPET ticks as in the USB contract: 1 s per command wait, matching the original ATA deadline; three retries for `read` only; no automatic retry for `write` or `flush`, because a retried write can reorder with later work; a controller-ready bound from NVMe `CAP.TO` (in 500 ms units, capped at 30 s by project policy). These are proposed project limits, not specification requirements.

### Errors

One error enum is shared by all device kinds: `OutOfRange`, `ReadOnly`, `Unsupported`, `NoMemory`, `Timeout`, `MediaError`, `DeviceFault`, `Offline` and `ProtocolError`. The raw status (NVMe status code and type, ATA status and error registers) is kept for the log. The compatibility mapping preserves the original exceptions:

| Error | `Throw` / HolyC exception | Original source |
|---|---|---|
| `OutOfRange` | `Drv` | `DskBlk.HC:42`, `:84` |
| `ReadOnly` | `BlkDev` | `DskBlk.HC:81` |
| every other error | `BlkDev` | `DskATA.HC:369` |

A `Timeout` does not free DMA memory. The driver aborts the command or resets the controller and keeps the buffer quarantined until DMA is shown to have stopped, as in the USB contract. If recovery fails, the device enters `Offline`, bus mastering is disabled, and every later call fails with `Offline`.

### Compatibility semantics of `BlkWrite`

HolyC code has no sync call: the original's writes were complete when `BlkWrite` returned. Proposed: on a hardware device, the compatibility `BlkWrite` issues `write` and then `flush` before it returns `TRUE`. This is slow but keeps the original's expectation. The modern profile calls `write` and `flush` separately. The RAM disk path does not change.

### Concurrency

CPU0 owns every controller. Queue depth is one command per device in the first slice. Completion is polled. A wait must run with interrupts enabled and must `Yield` between polls, as `DskATA.HC` does. Interrupt-disabled sections cover only short bookkeeping. Cross-CPU locking is deferred to phase 6 and must be in place before a second CPU calls a driver.

## Shared DMA and MMIO assumptions

These match [P7-USB-Readiness.md](P7-USB-Readiness.md) and add no incompatible interface:

* MMIO comes only from a validated 64-bit or 32-bit memory BAR, sized with decoding disabled, whose whole extent lies inside the identity map. An unmapped BAR is rejected; no alias mapping is added. Cache attributes for MMIO need the same `paging.rs` policy the USB contract requests. Both drivers wait for that single change.
* DMA memory is allocated fallibly, 4 KiB aligned and physically contiguous, and checked against the controller's address width (AHCI `CAP.S64A`, NVMe 64-bit always). Proposed budget: at most 1 MiB pinned per controller, including quarantined memory. NVMe uses one admin queue pair and one I/O queue pair of 64 entries, with PRP lists inside that budget. AHCI uses one port command list, one received-FIS area and one command table per active slot.
* Ownership is explicit. Memory handed to a controller stays owned by the driver until completion or a proven stop. No owned Rust value is held across a call into HolyC.
* `pci.rs` gains bounded discovery and BAR sizing once. The USB contract already places those helpers in `pci.rs`. Whichever issue lands first adds them, and the other reuses them. The block owner must not add a second discovery walker.

## Conflicts surfaced

1. **`api/dsk.rs` runs disk calls with interrupts off.** `d()` wraps every `klib::dsk` call in `without_interrupts`. A hardware wait inside it would block the timer and the keyboard for up to the command deadline, against the USB contract's rule that interrupt-off sections never cover a hardware wait. Selected direction: restrict interrupt exclusion to structure updates and run device waits outside it with serialized device ownership. Audit every filesystem path through `d()`, including `FBlkRead`, file operations and RedSea helpers, not just exported `BlkRead`/`BlkWrite`. Preserve state validity across yields; this shared-file change requires coordinated ownership.
2. **Device type value for HolyC.** `BDT_TYPES_NUM` is 6 and the `CBlkDev` layout is fixed. Selected direction: AHCI and NVMe disks appear to HolyC as `BDT_ATA` on letters `C`–`L` (`dsk.rs`, `let2blk_dev_type`). A Rust side table, indexed by the `blkdevs` slot, records the real controller and device handle. This keeps the generated layout unchanged. It must be checked against `Adam/` code that reads `base0`, `base1` or `unit`, and against `Mount`, which calls ATA probing (Implementation-Plan step 4.8).
3. **Recognizing a TempleOS partition on GPT.** The original has no GPT type GUID. Proposed for reading: probe each used partition's first block for the RedSea boot signature, the way `DskAddDev.HC:114` probes MBR partitions. Writing a partition table needs a project-assigned type GUID. That choice belongs to the installer issue and is open.
4. **4096-byte devices.** These are rejected for compatibility drives (see "Units and block size"). If the phase-7 acceptance image must use 4096-byte blocks, this slice is insufficient.
5. **Pre-existing:** `klib::dsk::blk_read` and `blk_write` pass HolyC's `buf` to `core::ptr::copy`. A NULL `buf` with `cnt > 0` is undefined behaviour there, and the project rules require `MemCpy`-style copies for HolyC pointers. It is outside this documentation pass. It should be fixed when the hardware dispatch is added to these functions.

## Bounded GPT validation

`klib/src/gpt.rs` (implemented; see "Host slice status") receives `L`, the device's last LBA `N` and block buffers read by the caller. It returns a bounded table of at most 128 used partitions, or an error. Validation never panics, never reads outside the given slices and uses checked arithmetic throughout. CRC-32 is the IEEE polynomial with reflected input and output, initial value and final XOR `0xFFFFFFFF`. Its check value for `"123456789"` is `0xCBF43926`, confirmed in this pass with Python 3.14.6 `zlib.crc32`.

Order of checks:

1. **Protective MBR (LBA 0)** — spec 5.2.3. Signature `0x55 0xAA` at bytes 510–511. Exactly one partition record has type `0xEE` and starts at LBA 1, and the other three records are entirely zero (a nonzero one is `Unsupported`); normal size is `min(N, 0xFFFFFFFF)`. Recovery policy: a nonzero smaller size is accepted only as a stale protective size, forcing read-only `Degraded` status, and only if a complete GPT copy independently validates against the actual device bounds. A size exceeding the actual device extent (unless correctly saturated at `0xFFFFFFFF`) is rejected. Only a valid MBR with no `0xEE` record can enter the original MBR path. Once a protective record exists, missing headers or a wrong logical-block interpretation are corrupt/unsupported, never permission for MBR fallback. A hybrid MBR (`0xEE` plus other records) is rejected as `Unsupported` in the first slice.
2. **Header** — spec 5.3.2, checked on the primary at LBA 1 and on the backup at LBA `N`:
   * signature `EFI PART`; revision `0x00010000` (project policy: any other value is `Unsupported`);
   * `92 <= HeaderSize <= L`; `HeaderCRC32` over `HeaderSize` bytes with the CRC field taken as zero; the 4 reserved bytes at offset 20 are zero;
   * `MyLBA` equals the LBA the block was read from;
   * `FirstUsableLBA <= LastUsableLBA`, and `LastUsableLBA < N`; validate metadata exclusion independently for each copy, even if its peer is invalid;
   * `SizeOfPartitionEntry` is 128 × 2^n. Project limits: at most 4096 bytes per entry, `NumberOfPartitionEntries <= 1024`, and the array at most 1 MiB, computed with checked multiplication;
   * let `A = ceil(max(Number × Size, 16384) / L)`, computed with checked arithmetic. Require `FirstUsableLBA >= 2 + A` and `LastUsableLBA < N - A`, rejecting an undersized device before subtraction. These bounds reserve both headers and minimum table areas even during backup-only recovery; for 128 entries of 128 bytes the minimum first usable LBA is 34 at 512 bytes or 6 at 4096 bytes;
   * the actual entry-array span is `ceil(Number × Size / L)` blocks from `PartitionEntryLBA`. It lies inside the device, excludes LBA 0, LBA 1 and LBA `N`, and never overlaps the usable range. The primary array starts at or above LBA 2 and ends before `FirstUsableLBA`; the backup array starts after `LastUsableLBA` and ends before LBA `N`;
   * the declared entry array is at least 16384 bytes (`EFI_GPT_PART_ENTRY_MIN_SIZE`); smaller arrays are rejected in this slice rather than inferred to have unrepresented reserved space.
3. **Entry array.** `PartitionEntryArrayCRC32` over exactly `Number × Size` bytes.
4. **Entries** — spec 5.3.3. A zero type GUID marks an unused entry, and its other fields are ignored. For a used entry: `StartingLBA <= EndingLBA` (both inclusive); both lie inside the usable range; no two used entries overlap (sort by start, then compare neighbours); no two used entries share a nonzero unique GUID; and at most 128 entries are used, more being `Unsupported`. The name is 36 UTF-16LE code units and may lack a terminator. Attribute bits are preserved and not interpreted. Bytes of an entry beyond 128 are ignored.
5. **Primary and backup.**

| Primary | Backup | Result |
|---|---|---|
| valid | valid, consistent | Mount. "Consistent" means the same disk GUID, usable range, entry count, entry size and entry-array CRC, with each header's `AlternateLBA` naming the other, and identical parsed used entries (index, type GUID, unique GUID, range, attributes and name); equal CRCs alone do not suffice. |
| valid | invalid, missing or inconsistent | Mount read-only, report `Degraded`, only if protective-MBR recovery policy and all actual-device bounds pass. A grown disk may qualify; truncation beyond an advertised usable range does not. |
| invalid | valid | Mount read-only from the backup, report `Degraded`. The spec permits restoring the primary when platform policy allows. This slice's policy forbids automatic repair. |
| invalid | invalid | `Corrupt`. Nothing is mounted. The MBR path is not tried, because the protective MBR claimed the disk. |

"Read-only" means no partition-table writes and write rejection in the Rust device/partition authority below mutable HolyC flags. Also expose `BDF_READ_ONLY` on each resulting drive, but `BDF_READ_ONLY_OVERRIDE` must not bypass degraded-state enforcement. No explicit repair tool exists in this slice.

### Specification evidence for the parser

Direct downloads from uefi.org still return an HTTP 403 browser challenge. The URLs tried were the 2.10, 2.10 Errata A and 2.11 HTML chapter 5 pages, their `_sources` text, the specifications index, and the 2.10, 2.10 A and 2.11 PDFs. The full text of 2.10 chapter 5 was instead read from the Internet Archive's copy of the official page: `https://web.archive.org/web/20260918003715/https://uefi.org/specs/UEFI/2.10/05_GUID_Partition_Table_Format.html`, retrieved 2026-12-08, 63,586 bytes of HTML, SHA-256 `462007ddbbb7ab7dd246ff375439b3ed4ad5bbf22417083731efda0aea825a57`. This is an archive of the official page, not a retrieval from uefi.org. Whether it satisfies the parser's merge gate for the full specification text is the reviewer's decision. This document does not claim full conformance.

The parser was checked clause by clause against that text:
* **5.2.3, protective MBR:**
  * The partition record has OSType `0xEE`, StartingLBA 1, and SizeInLBA "set to the size of the disk minus one", or `0xFFFFFFFF` when that does not fit.
  * "The remaining Partition Records shall each be set to zeros." The parser now requires each non-`0xEE` record to be entirely zero. A nonzero one is reported as `Unsupported`, the same as a hybrid MBR.
  * The signature is `0xAA55` at offset 510.
* **5.3.2, header:**
  * The signature is `EFI PART` and the revision is `0x00010000`.
  * `92 <= HeaderSize <=` the logical block size.
  * The header CRC is taken over HeaderSize bytes with its own field zeroed.
  * The reserved field at offset 20 "must be zero".
  * The fields lie at offsets 24 to 88.
  * `SizeOfPartitionEntry` is 128 × 2^n.
  * The array CRC covers `NumberOfPartitionEntries × SizeOfPartitionEntry` bytes. Slack in the array's last block is not covered.
* **5.3.1 and 5.3.2, layout and validity:**
  * The primary header is at LBA 1 and the backup header at the last LBA.
  * The primary array lies "after the primary GPT Header and end[s] before the First Usable LBA". The backup array lies "after the Last Usable LBA and end[s] before the backup GPT Header". The spec does not require the backup array to end exactly at the block before the header. The parser accepts any placement inside those bounds, which settles the previously open question.
  * At least 16,384 bytes are reserved for the array. FirstUsableLBA is at least 34 with 512-byte blocks and at least 6 with 4096-byte blocks.
  * The validity test is: signature, header CRC, MyLBA, array CRC, then AlternateLBA for the primary. If the primary is corrupt, check the last LBA. If both copies are corrupt, the device has no valid GPT.
* **5.3.3, entries:**
  * A zero PartitionTypeGUID "defines that this partition entry is not being used".
  * UniquePartitionGUID is unique for every entry.
  * Partitions lie inside the usable range, are inclusive of StartingLBA and EndingLBA, and do not overlap.

Unused entries: section 5.3.1 says an entry whose fields are all zero is not in use. Table 5.6 says a zero PartitionTypeGUID defines an entry that is not used. An all-zero entry meets both. The parser tests the type GUID, as EDK2 `UefiGpt.h` does, so an entry with a zero type GUID and other nonzero fields is also unused.

Project policy, or a departure from text that the spec addresses to writers:
* Recovery and repair:
  * The specification says software "must restore" the bad copy when the other is valid. This slice never writes. It reports `degraded` and leaves repair to a future tool.
  * Hybrid MBRs are rejected.
  * A stale protective-MBR size is accepted, with the disk reported as degraded.
* Arrays and limits:
  * A declared array smaller than 16,384 bytes is rejected. The specification requires that space to be reserved; it does not say the declared array must be that large.
  * The entry-size, entry-count and total-array limits, and the limit of 128 used entries, are project limits.
* Agreement between the two copies: the copies must have equal header fields and equal parsed used entries (type, unique GUID, range, attributes and name). Matching CRCs are not taken as proof that the entries match.
* Fields the specification says "must be zero" or "Set to zero", which the parser does not check, because the validity test does not list them and writers in the field set some of them:
  * the protective MBR's disk signature and the bytes at offsets 440–445;
  * the rest of LBA 0;
  * header bytes from 92 up to the block size;
  * entry bytes from 128 up to the entry size.
* A partition name without a terminator is accepted, although the specification calls the name null-terminated.

### Host slice status

`klib/src/gpt.rs` implements this section as `gpt::parse(l, last, read)` and `gpt::crc32`. It is registered in `klib/src/lib.rs`. It has 40 tests inside the module, named after the fixture IDs with `-` written as `_`. Two of them do not correspond to a fixture ID above:
* `g_trunc_read`: the disk geometry stays valid, but the reader fails past block k, for every k. When the primary array is unreadable the result is `Io`. When the primary is readable and the backup is not, the disk is degraded.
* `g_crc_collision`: the backup entry 0 changes while the array CRC stays `0xC48EA280`. The result is degraded, and the primary copy is used.

`klib/src/blk.rs` is the read-only part of the block contract:
* `Dev { blk_size, blocks, read_only }` and `Dev::check(lba, count, len, write)`. The check rejects a range past the device or an overflowing range (`OutOfRange`), a buffer smaller than `count × blk_size`, and a write to a read-only device (`ReadOnly`).
* `read_mem` reads whole blocks from a memory image. It is used for the RAM disk and for the fixtures.
* `blk::drives(dev, read)` turns a GPT disk's used partitions into compatibility drives. Each drive carries `offset` and `size` in 512-byte sectors, as `CDrv.drv_offset` and `CDrv.size` would hold them. The reader is reached only through `Dev::check`. Only 512-byte devices are accepted; any other block size is `Unsupported`.
* A partition counts as RedSea only if all of the following hold. Otherwise it is `Fs::Unknown` and is not mounted.
  * Its boot block carries `0x88` and `0xAA55`.
  * The boot block's `drv_offset` equals the partition start. RedSea cluster numbers are absolute sectors (`Clus2Blk`), so the file system must have been formatted in place.
  * `1 <= sects <=` the partition length.
  * `1 <= bitmap_sects < sects`.
  * The root cluster lies in the data area.
* Every drive of a degraded table, or of a read-only device, has `read_only` set. The integration layer must enforce this flag below `BDF_READ_ONLY_OVERRIDE`.

G-redsea runs end to end as `gpt_redsea_partition` in `klib/tests/dsk.rs`. The steps are:
1. `BlkDevInit` formats RedSea at block 2048 of a device that ends at block 6143, and the files of the small tree are written there.
2. The test writes a GPT around those blocks. It uses its own encoder, separate from `klib::gpt`'s test builder.
3. `blk::drives` finds partition 2 as RedSea at offset 2048, with 4096 sectors, writable.
4. `klib::dsk` mounts the drive at that offset and reads every file back.
5. `redsea_extract.py` reads the same bytes after the protective record is replaced by an MBR record of type `0x88`. It finds the same tree.

### Mounting GPT drives

`klib::dsk::gpt_drvs_add(cx, bd, drives)` mounts the `Fs::RedSea` drives that `blk::drives` found on a device, the way `BlkDevAdd` mounts MBR partitions (`Kernel/BlkDev/DskAddDev.HC:88-101`):
* Letters come from `DrvNextFreeLet(bd->first_drv_let + n)`.
* `drv_offset` and `size` are copied from the drive, and `prt_num` is the GPT index.
* Then `RedSeaInit` runs. It never formats.

Before it mounts anything, it marks the device `BDF_INITIALIZED`, so `BlkDevInit` (`DskBlkDev.HC:45-50`) never takes its format path. A drive whose range overflows, or which no longer fits the device, makes the call fail.

Each mounted drive gets a `klib::dsk::Bound` in a Rust-owned table, `Ctx.bounds`, with one entry per slot of `blkdev.drvs`. The kernel keeps it in `ramdisk::BOUNDS`, and no HolyC structure points to it. A bound holds the device, the partition's first block, the block past its last, and the read-only state. `ram_blks`, the one check every `BlkRead` and `BlkWrite` passes through, enforces it on every request, whatever the HolyC-writable fields say:
* A request outside the partition fails with `'Drv'`, even if HolyC code changed the drive's `drv_offset` or `size`.
* A write to a read-only bound fails with `'BlkDev'`, even with `BDF_READ_ONLY_OVERRIDE` set and `BDF_READ_ONLY` cleared.
* A device with bounds serves only drives that have one. A copy of a drive, or another slot pointed at the device, gets `'Drv'`.

`RedSeaInit` refuses a boot block that would reach past the bound, before it changes any drive state. When `BlkDevInit` runs again on a bounded drive, which happens after HolyC code clears `BDF_INITIALIZED` (`Adam/ABlkDev/DskPrt.HC:155`), it restores the drive's window from the bound instead of widening it to the device. Unlike the original, a `BlkDevInit` that fails, for example because `RedSeaInit` refuses the re-initialisation, also clears `BDF_INIT_IN_PROGRESS`. A drive that `RedSeaInit` refuses at mount time is left unmounted and its slot is freed, but its bound stays. Only `BlkDevDel` clears bounds, all of the device's at once. `DrvMakeFreeSlot` leaves the slot's bound in place, so HolyC code that frees a partition drive and rebuilds the slot on the same device, with `drv_offset` 0, a whole-device `size` and `BDF_READ_ONLY_OVERRIDE` set, still gets only the partition's window and its read-only state. `gpt_drvs_add` refuses with `'Drv'` a free slot whose bound names another device, because taking it would leave that device unbounded. A read-only drive also sets `BDF_READ_ONLY` on the device, so HolyC code sees the state. That flag is informative only; the bound is the authority.

`blk_dev_init` no longer formats a GPT disk. When the boot block at the drive's offset fails `RedSeaValidate` on a RAM device whose block 0 the GPT claims (`gpt::claimed`: signature `0xAA55` and any `0xEE` record), it now restores the drive's size and returns `'BlkDev'`. This matters because original HolyC code clears `BDF_INITIALIZED` (`Adam/ABlkDev/DskPrt.HC:155`). A RAM disk whose boot block validates, such as the boot image, is unaffected, as is an unclaimed one. The guard is not tied to a HolyC flag; it reads the disk itself.

Host fixtures in `klib/tests/dsk.rs` run the production code on a second RAM device, letter A, that holds the G-redsea disk:
* `gpt_drive_mount`: drive A gets offset 2048, size 4096 and partition index 1. Reads before the partition and after it fail with `'Drv'`. Every file reads back, and drive B is unchanged.
* `gpt_device_never_formatted`: after `BDF_INITIALIZED` is cleared, a valid boot block is initialised again with the same window. A damaged one gives `'BlkDev'` and leaves the disk byte for byte unchanged.
* `gpt_degraded_read_only`: a degraded table mounts read-only. Reads work. `BlkWrite` and `FileWrite` are refused, also after HolyC code sets `BDF_READ_ONLY_OVERRIDE` and clears `BDF_READ_ONLY`, and the disk stays byte for byte unchanged.
* `gpt_mount_rechecks_size`: a boot block that grew after the scan is not mounted, and a drive rebuilt in the freed slot still cannot write block 0.
* `gpt_bound_survives_free_slot`: after `DrvMakeFreeSlot`, a drive rebuilt in slot A over the whole device with the override set cannot write block 0 or block 6144, and the disk is unchanged. A second device cannot be mounted into that slot. On a degraded table, the rebuilt drive cannot write inside the partition either.
* `gpt_bound_holds`: with the drive's `size` widened to the device, the first sector past the partition (6144) cannot be read or written. With `drv_offset` set to 0, block 0 is refused. A boot block that claims one sector more is refused when the device is initialised again, and the window stays 2048 to 6143. A copy of the drive is refused. `BlkDevDel` leaves no bound behind.
* `gpt_redsea_partition`: G-redsea through `gpt_drvs_add`. It also checks that the whole disk, mounted as one RAM drive from block 0, is refused rather than formatted.

What is still open:
* **Device types.** Only `BDT_RAM` has storage today. That gives letters A and B only, and the boot drive is B. Hardware disks on `BDT_ATA` letters C to L need the dispatch of conflict 2. Nothing in the kernel calls `gpt_drvs_add` yet, and the kernel's boot RAM disk has no bounds, so it takes the unchanged path.
* **Devices without a RedSea partition.** A bound exists only for a RedSea drive that `gpt_drvs_add` tried to mount. A GPT device with no such partition has no bound, so a drive that HolyC code builds on it is checked only by the original's flags, as in the original.
* **Memory writes.** HolyC code runs in ring 0 and can write any memory, the bound table included. That covers a RAM disk's storage too, which HolyC code can reach directly or through a second, unbounded `CBlkDev` whose `RAM_dsk` points at the same memory. Bounds are keyed by the device, not by its storage. A hardware device needs its storage identity in the Rust side table of conflict 2. The bound holds against every disk path the kernel offers, not against direct memory writes.

## Fixtures

Fixture images are built in memory by the host tests from one valid template, then altered one fault at a time, so every case is reproducible from source with no binary checked in. An independent Python generator using `zlib.crc32` cross-checks the Rust encoder, the way `redsea_extract.py` checks RedSea. Because `tools/scripts/` belongs to #32 at present, that generator (`tools/scripts/mkgpt.py`, proposed) is written after #32 releases the directory.

| ID | Fixture | Expected result |
|---|---|---|
| G-ok-512, G-ok-4096 | Valid protective MBR, 128 × 128-byte entries, three partitions, 512 and 4096 block sizes | Three partitions; spans match the template |
| G-ok-one | One used entry, 127 unused entries with garbage in their non-type fields | One partition |
| G-hdr-sig, G-hdr-rev, G-hdr-size-91, G-hdr-size-gt-L, G-hdr-reserved, G-hdr-crc, G-hdr-mylba | One header fault, primary only | `Degraded`, mounted from the backup, read-only |
| G-both-crc | Header CRC wrong in both copies | `Corrupt` |
| G-arr-crc | Primary entry-array CRC wrong | `Degraded` from the backup |
| G-esize-0, -100, -192, -8192; G-ecount-overflow (`0xFFFFFFFF` × 4096) | Bad or excessive entry size or count, in both copies | Rejected with no allocation larger than the limit |
| G-arr-in-usable, G-arr-over-hdr, G-arr-past-end | Entry array overlapping the usable range, a header LBA, or past `N` | Rejected |
| G-usable-inverted, G-usable-past-end | `First > Last`; `Last >= N` | Rejected |
| G-part-inverted, G-part-outside, G-part-overlap, G-part-dup-guid, G-part-129 | Bad partition records (CRCs recomputed so only the rule under test fails) | Rejected |
| G-mbr-none, G-mbr-hybrid, G-mbr-size | No `0xEE`; `0xEE` plus a FAT record; zero or excessive protective size | Not GPT; `Unsupported`; rejected |
| G-backup-metadata | Invalid primary, CRC-valid backup advertising FirstUsableLBA=0 and a partition over LBAs 0–1 | Rejected independently of primary validity; no metadata can become a partition |
| G-trunc-k | Every block-granular prefix of G-ok-512 from 0 blocks to its full length | No panic/out-of-slice read. Reject every shortened prefix whose protective size or advertised metadata/usable range exceeds actual bounds; the full unchanged image succeeds. Merely retaining the primary array does not permit mounting. |
| G-grown | G-ok-512 with 64 zero blocks appended | `Degraded`, read-only |
| G-wrong-L | A 512-byte image presented with `L` = 4096 | Corrupt/unsupported; protective `0xEE` forbids MBR fallback despite missing headers at the interpreted LBAs |
| G-redsea | G-ok-512 with a RedSea boot block in partition 2 | Partition 2 becomes a compatibility `CDrv` with `drv_offset` equal to its `StartingLBA` |

Block-layer host tests use a memory-backed device: range checks at `N`, `N + 1` and `u64::MAX`; a zero count; read-only rejection; a short buffer; the error-to-`Throw` mapping; and the `BlkWrite` write-then-flush order, recorded by a fake device.

## Commands

**Known and run in this pass** (read-only host capability queries):

```powershell
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' --version
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -device nvme,help
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -device ide-hd,help
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -device ich9-ahci,help
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -device help
& 'C:/Program Files/qemu/qemu-img.exe' --version
py -I -c "import zlib; print(hex(zlib.crc32(b'123456789')))"
```

Observed: QEMU and qemu-img `11.1.0 (v11.1.0-12130-ge470268ff4)`. `nvme` exposes `drive`, `serial`, `logical_block_size` and `physical_block_size` (powers of two from 512 B to 2 MiB, default 0), `write-cache` (on/off/auto, default auto), `mdts` (default 7) and `num_queues`. `ide-hd` exposes `drive`, `logical_block_size`, `physical_block_size` and `write-cache`. `ich9-ahci` (alias `ahci`) is a PCI device. `nvme-ns` and `nvme-subsys` exist. The CRC check printed `0xcbf43926`. What QEMU does with a block size of 0, and the AHCI bus names on `pc-q35-11.1`, were not established in this pass.

**Known commands, not run in this pass** (the existing repository gates; this pass changes documentation only):

```powershell
cargo test
cargo fmt --check
cargo clippy --all-targets
cargo build --target x86_64-unknown-uefi
cargo clippy -p kernel --target x86_64-unknown-uefi
py -I tools/scripts/test_kernel.py
py -I tools/scripts/test_kernel_ref.py
py -I tools/scripts/test_kernel_diff.py
```

**Valid now** (the modules are registered; see "Host slice status"):

```powershell
cargo test -p klib gpt:: -- --nocapture
cargo test -p klib gpt:: -- --list
cargo test -p klib --lib blk::
cargo test -p klib --test dsk gpt_
```

**Proposed, not yet valid**: tests of the write and flush path, the error-to-`Throw` mapping and the `BlkWrite` write-then-flush order. These need the device enum that the hardware slice adds.

A filtered run counts as coverage only if `--list` shows every fixture ID of the table above as a test name; zero matched tests is a failure.

**Proposed virtual-disk integration fixture** (unrun; harness, run directories and VM serialisation belong to #32, as for USB). The run directory `target/p7-block/run-001/` holds a private ESP, a fresh `ovmf-vars.fd` and `disk.img`. The image is created with `qemu-img create -f raw target/p7-block/run-001/disk.img 64M` and then partitioned by the proposed generator. Validate backend roles separately after canonicalizing paths and resolving links: writable disk/variable-store backends must be regular files inside this private run directory; the `fat:rw:` backend must be this run's private ESP directory; external firmware is allowed only as an explicitly allowlisted regular firmware file with `readonly=on` and a recorded hash. Reject device/physical-drive paths, unexpected backend protocols and writable paths escaping the run directory. Never apply a regular-file check to the FAT directory itself or authorize arbitrary external files as firmware.

```powershell
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' `
  -machine pc-q35-11.1 -accel whpx -m 2048 -smp 1 `
  -drive 'if=pflash,format=raw,readonly=on,file=C:/Program Files/qemu/share/edk2-x86_64-code.fd' `
  -drive 'if=pflash,format=raw,file=target/p7-block/run-001/ovmf-vars.fd' `
  -drive 'format=raw,file=fat:rw:target/p7-block/run-001/esp' `
  -drive 'if=none,id=nvm0,format=raw,cache=writeback,file=target/p7-block/run-001/disk.img' `
  -device nvme,serial=p7blk0,drive=nvm0,logical_block_size=512,physical_block_size=512,write-cache=on `
  -serial file:target/p7-block/run-001/serial.log `
  -display none -nic none -no-reboot
```

The AHCI variant replaces the two NVMe lines with an explicit controller, so the bus name does not depend on the machine's built-in AHCI:

```powershell
  -device ich9-ahci,id=ahci1 `
  -drive 'if=none,id=sata0,format=raw,cache=writeback,file=target/p7-block/run-001/disk.img' `
  -device ide-hd,bus=ahci1.0,drive=sata0,logical_block_size=512,write-cache=on `
```

`pc-q35` also has a built-in AHCI controller with no disk. The driver must skip a controller with no attached device rather than bind only the first. `cache=unsafe` is forbidden because it discards flushes. `write-cache=on` makes the guest see a volatile cache, so the flush path is exercised.

Acceptance oracle for each controller, each in a new run directory:

1. Boot 1: the guest logs the GPT summary (disk GUID, `L`, `N`, partitions and degraded state) for G-ok-512, then writes a known pattern to a reserved test partition, flushes, logs the flush result and powers off.
2. The host checks `disk.img` with the independent generator: the pattern is present, every byte outside the test partition is unchanged, and both GPT copies are untouched.
3. Boot 2, on the same image: the guest reads the pattern back and the result matches.
4. Degraded and corrupt images (G-hdr-crc, G-both-crc, G-trunc at the primary array, G-grown) boot to the desktop. Each logs the expected result and mounts nothing writable.
5. The compatibility gates still pass with no extra disk attached. The RAM drive `B` behaves as before.

Every run records the source SHA and dirty diff, the exact argv, firmware, ESP and disk-image hashes before and after, the fixture ID, the serial log and the verdict. A desktop prompt or a zero exit code is not the oracle. Repeat with `-accel tcg` and unchanged guest deadlines, comparing failures with clean `main`. Data written without a following flush is never asserted durable.

## Remaining implementation gates

1. Implement the compatible directions above: narrow interrupt exclusion across all filesystem paths, `BDT_ATA` with a Rust side table, 512-byte compatibility mounts and write-then-flush for hardware only. Validate read-only RedSea signature recognition before exposing GPT partitions; installer type-GUID assignment stays outside this slice. Decide whether the archived full text of chapter 5 (see "Specification evidence for the parser") satisfies the specification-text gate before the parser merges. Otherwise, check it again against a direct copy from uefi.org.
2. Agree with the USB owner on a single change for `pci.rs` discovery and BAR sizing, the `paging.rs` MMIO cache policy and the fallible DMA allocator. Whichever lands first owns it.
3. #32 provides isolated run directories, VM serialisation, the image-path guard and the place for `mkgpt.py`, and confirms the fixture commands in a first authorised boot.
4. `klib::gpt`, `klib::blk`, G-redsea and the GPT mount (`gpt_drvs_add`), with its Rust-owned drive bounds, pass on the host. Then add the hardware dispatch to `klib::dsk` with the RAM path unchanged, and fix pre-existing finding 5 there.
5. Implement NVMe, then AHCI, against this contract. Record the integration evidence above and the repository gates. Keep #22 open until then. Installation, partition writing and NVMe boot remain separate phase-7 work.
