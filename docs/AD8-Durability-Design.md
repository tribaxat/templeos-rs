# AD8: writable filesystem durability and crash recovery (design)

This is the design pass for the durability part of [issue #42](https://github.com/AMisljenovic/templeos-rs/issues/42) (AD8-storage, phase 9 of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md)). It selects a filesystem for the modern profile, defines write ordering, flush and atomic-replace semantics, the recovery scan after power loss and its time bound, and a fault-injection matrix to be used as acceptance tests. It is based on `origin/main` at `31a13b8`.

It implements nothing. No code, image, VM run or shared plan changed in this pass. Three prerequisites are not merged: the block-device contract (#22, PR 81), the NVMe driver (#24, PR 96) and the boot profile (#37, PR 79). This document does not read or depend on those PRs. Every place where it must be reconciled with them is listed in "Reconciliation with unmerged prerequisites". The decision itself still has to be recorded in section 10 of [RustPort-Plan.md](RustPort-Plan.md) when AD8 implementation starts (Agent-Desktop-Plan, "Decisions still requiring implementation evidence"); that shared edit is outside this slice.

## What exists today

### The RedSea code in `klib`

`klib::dsk` is the only filesystem that is ported. It handles RedSea on `BDT_RAM` devices and leaves out FAT32, the disk cache and every other device type (`klib/src/dsk.rs:11-14`, `klib/src/dsk.rs:484-485`). The on-disk format is the original's:

* The boot block `CRedSeaBoot` (`Kernel/KernelA.HH:2335-2346`) holds `drv_offset`, `sects`, `root_clus`, `bitmap_sects` and `unique_id`. It has no checksum. Signatures are `0x88` at byte 3 and `0xAA55` at the end (`klib/src/dsk/redsea.rs:126-128`).
* The bitmap follows the boot block, one bit per block, `bitmap_sects` blocks long (`RedSeaFmt`, `Kernel/BlkDev/FileSysRedSea.HC:94`; `klib/src/dsk/redsea.rs:278-322`). Bit 0 covers the first block after the bitmap.
* A directory entry is the 64-byte tail of `CDirEntry`: `attr`, a 38-byte name, `clus`, `size` and `datetime` (`Kernel/KernelA.HH:2519-2532`). Eight entries fit in a 512-byte block. Deletion sets `RS_ATTR_DELETED` (`Kernel/KernelA.HH:2506`) in place.
* Every file and directory is one contiguous run of blocks (`RS_ATTR_CONTIGUOUS`, `Kernel/KernelA.HH:2509`). `clus` is an absolute sector, not relative to the drive (`klib/src/blk.rs:152-157`).

The consequence that matters here: the bitmap is redundant. Every allocated block belongs to exactly one `(clus, size)` run named by a live directory entry, the boot block, the bitmap or a directory. The bitmap can therefore be recomputed from the directory tree, and a recovery check can compare the two.

### Write paths and their crash windows

All writes go through `blk_write` (`klib/src/dsk.rs:243-258`), which copies into the RAM image (`ram_blks`, `klib/src/dsk.rs:194-222`). There is no flush and no ordering, because a RAM disk needs neither. The higher operations write in the order of the original:

| Operation | Order of block writes | Window in which a power loss on a persistent device would lose or corrupt data |
|---|---|---|
| `FileWrite` replacing a file (`klib/src/dsk/file.rs:569-589` to `red_sea_file_write`, `klib/src/dsk/redsea.rs:682-725`; original `Kernel/BlkDev/FileSysRedSea.HC:509-535`) | 1. `red_sea_files_del` marks the old entry deleted (`redsea.rs:668-670`) and frees its blocks in the bitmap (`redsea.rs:671`). 2. `clus_alloc` takes the best-fitting free run and sets its bits (`redsea.rs:493-534`). 3. Data blocks are written (`redsea.rs:707-718`). 4. `red_sea_dir_new` writes the new entry (`redsea.rs:539-592`). | After step 1 the file has no entry: both versions are lost. Because step 2 is best-fit over a list that now contains the old run, the new data can overwrite the old data in place. |
| Directory full (`dir_grow`, `klib/src/dsk/redsea.rs:597-636`; original `Kernel/BlkDev/FileSysRedSea.HC:379-414`) | Frees the old directory run, allocates one block more (which can overlap the old run), writes the whole directory, then rewrites the boot block (`redsea.rs:614-618`) or the parent's entry. | Between the allocation and the pointer update, the pointer names blocks that are free or partly overwritten. A torn boot-block write destroys the geometry. Subdirectories keep a stale `..` cluster (`redsea.rs:594-596`). |
| `Del` (`klib/src/dsk/file.rs:594`, `redsea.rs:641-676`) | Entry block, then bitmap. | Small: a leaked run (bitmap set, no entry). |
| Bitmap update (`drv_fat_blk_set`, `drv_fat_blk_clean`, `redsea.rs:146-193`) | One cached bitmap block, written when another block is needed or at the end of each operation. | A run that spans two bitmap blocks is written in two steps. |
| In-place file blocks (`fblk_write`, `klib/src/dsk/file.rs:842-863`) | Overwrites blocks of an existing file. | Any mixture of old and new blocks. |
| Rename (`Move`, `Adam/ABlkDev/ADskA.HC:94-101`) | `Copy`, then `Del`. | Both names, or a partial copy under the new name. Not atomic. |

The original behaves the same way. Its `BlkWrite` (`Kernel/BlkDev/DskBlk.HC:71`) writes through to the device and to the read cache, and its ATA path never issues a cache flush (`Kernel/BlkDev/DskATA.HC:355-369`, as recorded in [P7-Block-Readiness.md](P7-Block-Readiness.md)). TempleOS was never crash-safe.

### The RAM disk and power-off

The kernel mounts the RedSea image that the firmware loaded as drive `B` (`kernel/src/ramdisk.rs:44-77`, called from `kernel/src/main.rs:166`). It is volatile: nothing written survives a reboot. `Reboot` and `PowerOff` (`kernel/src/api/desk.rs:626-635`, `kernel/src/acpi.rs:161`) flush nothing, because there is nothing to flush.

Every disk call from HolyC runs inside `d()`, which disables interrupts for the whole call (`kernel/src/api/dsk.rs:32-34`). The merged readiness document already names this as a conflict for hardware waits ([P7-Block-Readiness.md](P7-Block-Readiness.md), "Conflicts surfaced", item 1).

### Merged block code

* `klib::blk` is the read-only part of the block contract: `Dev::check` range checks and refuses writes to read-only devices before I/O (`klib/src/blk.rs:40-57`); `drives` turns GPT partitions into 512-byte compatibility drives and recognizes RedSea boot blocks (`klib/src/blk.rs:100-168`). A degraded GPT makes every drive read-only (`klib/src/blk.rs:140`).
* `klib::nvme` builds the Flush command (`OP_FLUSH`, `klib/src/nvme.rs:48`, `Sqe::flush`, `klib/src/nvme.rs:252-254`) and reads the volatile-write-cache bit from Identify Controller (`klib/src/nvme.rs:467-468`, `:496`).
* `klib::ahci` builds `FLUSH CACHE EXT` (`Operation::Flush`, `klib/src/ahci.rs:130-134`, opcode `0xea` at `klib/src/ahci.rs:233`) with no LBA, count or payload (`klib/src/ahci.rs:198`).
* `klib::gpt::crc32` (`klib/src/gpt.rs:75`) is a CRC-32 over a list of slices. The journal below reuses it; no new dependency is needed.

The merged text of [P7-Block-Readiness.md](P7-Block-Readiness.md) proposes the semantics this design relies on: `write` returning `Ok` does not mean durable, and a failed or split write may leave any mixture of old and new data in the failing chunk (line 43); `flush` returning `Ok` makes every earlier completed write durable, and the RAM disk's flush succeeds but stays volatile (line 44); the compatibility `BlkWrite` on hardware issues `write` then `flush`, while the modern profile calls them separately (line 63). That document is still the proposal under review in #22, so these are assumptions until PR 81 merges.

## Assumptions about the device

The design assumes only what the proposed contract promises:

1. A write that completed and was followed by a successful `flush` is on stable media.
2. Nothing else is ordered. Two writes not separated by a successful `flush` may reach the media in either order, or one without the other.
3. No write is atomic, not even a single 512-byte block. A torn block may hold any mix of old and new bytes.
4. A failed `write` or `flush` leaves durability unknown, and the device is not retried silently.

Assumption 3 is stricter than real devices usually are (NVMe reports atomic write units), but the merged contract promises no whole-block integrity. Designing for torn blocks costs one checksum per journal record and removes the question.

## Choice of consistency mechanism

| Option | Reuse | Cost | Verdict |
|---|---|---|---|
| **RedSea with a metadata redo journal and ordered data** | Keeps `klib::dsk`, the on-disk format, `redsea_extract.py` and `mkimage.py`. A clean volume stays readable by the original and by the compatibility profile. | A journal region, a transaction buffer, a replay routine and a reordered write path in `red_sea_file_write`, `dir_grow` and `del`. | **Recommended.** |
| Atomic rename or shadow update on plain RedSea, no journal | Same reuse, no new region. | Relies on a directory block being written atomically, which assumption 3 rules out. A run spanning two bitmap blocks, and `dir_grow` (which touches the directory, the parent or boot block, and up to three bitmap blocks), cannot be made atomic without a log. | Rejected as the only mechanism. Its "write new data, then switch the pointer" order is kept inside the journal design. |
| FAT32 | The original has `Kernel/BlkDev/FileSysFAT.HC` (`FAT32FileWrite`, line 799), but `klib` does not port it (`klib/src/dsk.rs:11`). | A second filesystem port. FAT has no journal either; it would need the same log plus FAT-chain repair. | Rejected. No durability advantage, more code. |
| A new copy-on-write filesystem | None. | New allocator, tree, superblock rotation, garbage collection, new host tools. | Rejected for AD8. It is the right answer only if RedSea's limitations (below) block AD8's acceptance scenarios, which they do not. |

Rationale for the recommendation: RedSea's contiguous files make a metadata-only journal sufficient. File data never shares a block with metadata, and a new file version can always go into fresh blocks before any metadata changes, so data needs no journaling, only ordering. The bitmap's redundancy gives a cheap, complete consistency check after recovery. The format stays the one every existing tool reads.

## Volume layout for the modern profile

A modern-profile volume is an ordinary RedSea filesystem with two restrictions fixed at format time:

1. **A journal region at the start of the data area.** At format, the first `J` blocks after the bitmap (`data_area`, `klib/src/dsk/redsea.rs:250`) are allocated in the bitmap and named by a root entry `.Journal` with `RS_ATTR_HIDDEN | RS_ATTR_SYSTEM | RS_ATTR_FIXED | RS_ATTR_CONTIGUOUS`. Names that start with a dot are never deleted by `RedSeaFilesDel` (`klib/src/dsk/redsea.rs:661`). The original sees an ordinary file and will not allocate its blocks. Recovery finds the journal at `drv_offset + bitmap_sects`, from geometry fields that never change after format; it never needs a directory lookup. Proposed `J` = 256 blocks (128 KiB).
2. **An immovable boot block.** The root directory is formatted with a fixed size (proposed 64 blocks, 512 entries, through `init_root_dir_blks`, `klib/src/dsk/redsea.rs:305`). In the modern profile a full root refuses new entries instead of moving (`dir_grow`'s root case, `redsea.rs:614-618`). After format, the boot block is never written again, so its lack of a checksum and the torn-write risk of assumption 3 no longer matter. Subdirectories may still grow; their move is journaled.

The modern volume is its own GPT partition. It is not exposed to the compatibility profile as a writable drive (see "Compatibility profile").

## Journal format and protocol

The journal is a single-transaction redo log, not a circular one: it holds at most one transaction at a time.

**Records.** Block 0 of the region is the header: magic, format version, journal size `J`, the volume's `unique_id` (from the boot block), the sequence number `seq` of the last transaction known to be checkpointed, and a CRC-32 of the header. A transaction occupies blocks 1 onwards:

* a descriptor block: magic, `seq`, the number `n` of metadata blocks, their home block numbers, and a CRC-32 over the descriptor and all `n` block images;
* `n` block images (directory blocks, bitmap blocks);
* a commit block: magic, `seq`, `n`, and the same CRC-32.

Only directory and bitmap blocks are journaled. The boot block is never journaled (it is immutable) and file data is never journaled (it is ordered instead).

**Commit protocol for one operation:**

1. Allocate new runs from the in-memory free list, excluding every run freed earlier in this same transaction. This is the change to the original's order: allocate before free, so new data can never overwrite the old version.
2. Write the new data blocks (file content, or the moved directory of a `dir_grow`) to their new runs.
3. Build the new images of every touched directory and bitmap block in memory. Nothing is written to their home locations yet.
4. Write the descriptor and the `n` images. **Flush.**
5. Write the commit block. **Flush.** The operation is durable here; this flush is its commit point.
6. Write the `n` images to their home locations. **Flush.**
7. Write the header with `checkpointed = seq`. No flush is needed: if it is lost, recovery replays an already-applied transaction, which is harmless because replay is idempotent.

Steps 2 and 4 may share the first flush, since both only have to precede the commit block. Three flushes per operation is the cost; it is acceptable for whole-file saves and installs, which are the AD8 workload. Group commit (several operations in one transaction) is a later optimization, not part of this design.

**Transaction size bound.** A transaction holds at most `J - 2` images. Each bitmap block covers 4096 blocks (2 MiB), so a contiguous run of `s` blocks touches at most `ceil(s/4096) + 1` bitmap blocks. With `J` = 256, a replace of a file up to about 240 MiB fits (old and new run, the directory block, and for a `dir_grow` the parent's block). A larger operation is refused before any write, with an error the modern API reports. This bound is a recorded limitation.

## Semantics offered to modern-profile code

| Call | Guarantee after a crash at any point |
|---|---|
| Whole-file save (create or replace) | The name refers to the complete old content or the complete new content, never a mixture and never nothing. When the call returns `Ok`, the new content is durable. |
| Atomic rename, with or without replacing the target, within one volume | Exactly one of the before and after states, including when it moves an entry between two directories, because both directory blocks are in one transaction. When it returns `Ok`, the new state is durable. Cross-volume moves stay copy-then-delete and are not atomic. |
| Delete | The entry and its blocks are both present or both gone. No leak, no double allocation. Durable on return. |
| Make directory | Atomic and durable on return; a growing parent is covered by the same transaction. |
| In-place block writes through a file handle (`fblk_write`) | Not atomic. Each block is old or new, or torn within the failing chunk. `fsync(handle)` issues one `flush`, after which every completed earlier write is durable. Modern code should use whole-file save instead; the handle path exists for HolyC compatibility. |
| `sync` (whole volume) | Issues one `flush`. Since every metadata operation already commits on return, it only matters for in-place writes. |
| A failed `flush` at step 4 or 5 | The call reports an error. The operation may or may not be durable; recovery decides by the commit CRC. The volume is marked read-only for the rest of the boot, as durability of later writes is unknown (assumption 4). |

`fsync` therefore exists only for in-place handle writes; every other call is synchronous. This matches what the original's users already expect of `BlkWrite` (returns when the write is done) and what the proposed compatibility `BlkWrite` does on hardware.

## Recovery at mount

Recovery runs before the volume is mounted writable and before any modern process can open a file:

1. Read and check the boot block exactly as `red_sea_init` does (`klib/src/dsk/redsea.rs:235-263`), plus the modern checks: the `.Journal` run sits at `data_area`, and the journal header's CRC and `unique_id` match. A failure mounts the volume read-only and reports it; it never formats.
2. Read the descriptor and commit blocks. If both carry the same `seq`, `seq` is greater than the header's `checkpointed`, and the CRC-32 over descriptor and images matches the commit block: **replay**. Write every image to its home block, flush, write the header with `checkpointed = seq`, flush. Otherwise the transaction never committed; the home blocks still hold the previous committed state and nothing is written. Every home block number in the descriptor is checked to lie in the bitmap or data area of this drive before any write, as `ram_blks` checks ranges (`klib/src/dsk.rs:209-219`).
3. **Bitmap check.** Walk the directory tree from `root_clus`, collect every live entry's run, and compare with the bitmap. Ignore `..` entries: their cluster is stale after a `dir_grow`, as in the original (`redsea.rs:594-596`), and path resolution uses the name string, not that cluster (`klib/src/dsk/file.rs:171-176`). Expected outcome after a replay: no difference. A block set in the bitmap but owned by no entry is a leak, which can only come from an uncommitted step 1 or 2 and is harmless; the check clears it inside a journaled transaction. Two entries that own the same block, or an entry that owns a block the bitmap marks free, cannot arise from this protocol; it is reported and the volume stays read-only.
4. Rebuild the in-memory free list (`red_sea_free_lst_build`, `klib/src/dsk/redsea.rs:196-218`).

**Bounded recovery time.** Step 2 reads at most `J` blocks and writes at most `J - 2`, with two flushes, independent of volume size. Step 3 reads every directory block and every bitmap block once; its cost is linear in the metadata size, which is bounded by `bitmap_sects` plus the total directory blocks. Each directory is read once, so a tree that names one directory twice is detected by a visited set and reported, as `files_find_dir` already refuses cycles (`klib/src/dsk/redsea.rs:727-730`). For acceptance, the bound is stated in blocks read, not seconds: at most `J + bitmap_sects + D` blocks read, where `D` is the number of directory blocks, and at most `J + 2` written with three flushes. A time bound in seconds follows from the device's per-command deadline in the block contract once that is merged.

If step 3 proves too slow on large volumes, it can run only after a replay or after an unclean shutdown, recorded by a clean flag in the journal header. That flag is not proposed now; there is no measured need.

## Compatibility profile

Nothing in the compatibility profile changes:

* `klib::dsk` keeps the original's write order for the compatibility profile, including delete-before-allocate in `red_sea_file_write`, the `dir_grow` root relocation and the stale `..` entries. The modern write path is a separate entry point that reuses the same block, bitmap and directory helpers.
* The RAM disk stays volatile (`kernel/src/ramdisk.rs`), and its flush is a no-op that promises nothing.
* `BlkWrite` keeps the semantics the block contract assigns to it.
* A volume the compatibility profile mounts writable is never replayed by the modern profile. A modern volume is a separate GPT partition. The compatibility profile does not mount it, or mounts it read-only. If the compatibility profile wrote to a volume with an unreplayed journal, a later replay would put back stale metadata over its changes. The read-only rule prevents that. A clean modern volume, with its journal checkpointed, can still be read by the original and by `redsea_extract.py`.

## Limitations recorded for AD8

* Every file is contiguous. Growing or replacing a file needs a free run of its full new size **in addition to** the old run until commit. A fragmented volume can refuse a save although enough total space is free.
* Names are at most 37 bytes (`CDIR_FILENAME_LEN` 38 with the terminator, `Kernel/KernelA.HH:2519`). There are no owners, permissions, links or symbolic links, and only one timestamp.
* Directories are scanned linearly; a directory that grows is copied whole.
* The root directory has a fixed number of entries on a modern volume.
* One transaction at a time and three flushes per metadata operation. There is no write-back cache.
* The largest single operation is bounded by the journal size (about 240 MiB with `J` = 256).
* In-place writes through a file handle are not atomic.
* Only 512-byte devices carry RedSea drives in the first block slice ([P7-Block-Readiness.md](P7-Block-Readiness.md), "Units and block size"). A 4096-byte device needs either a later read-modify-write layer or a filesystem block size change; neither is designed here.

## Fault-injection test matrix

These tests become acceptance tests once the write path exists. They run on the host first, then in QEMU on a disposable image file.

**Harness (host).** A memory-backed fake device extends `klib::blk::read_mem` (`klib/src/blk.rs:60-72`) with a write log: every `write` is recorded in order, and `flush` marks a barrier. A crash is simulated at a chosen write index: the image keeps every write before the last barrier, and for writes after it, any subset, with the last write optionally torn (first half new, second half old, and the reverse). The harness then runs recovery and checks the expected state. Each crash point is tried with all subsets of the unflushed writes when there are at most eight, and with a seeded random sample otherwise. The seed is printed on failure.

**Harness (QEMU).** As in [P7-Block-Readiness.md](P7-Block-Readiness.md), "Commands": a disposable disk image, `cache=unsafe` forbidden, `write-cache=on`. A crash is a `quit` sent on the QEMU monitor when the guest logs a named point (`ad8 crash-point <op> <step>`). Boot 2 runs recovery and logs the recovered state. Data written without a following flush is never asserted durable.

Crash points refer to the commit protocol's steps: **A** before any write; **B** during data writes (step 2); **C** during the descriptor and images (step 4), before its flush; **D** after the step 4 flush, before the commit block is durable, including a torn commit block; **E** after the commit flush, before or during home writes (step 6), including a torn home block; **F** after the step 6 flush, before the header update; **G** during recovery's own replay (a second crash while replaying).

| # | Operation | Crash point | Expected state after recovery |
|---|---|---|---|
| 1 | Create new file `F` | A, B, C, D | `F` does not exist. Bitmap check clean; leaked runs from B are freed. |
| 2 | Create new file `F` | E, F, G | `F` exists with its full new content. |
| 3 | Replace `F` (old content O, new N) | A, B, C, D | `F` holds O, byte for byte. O's blocks were never written. |
| 4 | Replace `F` | E, F, G | `F` holds N; O's run is free in the bitmap. |
| 5 | Replace `F` with a size that moves it across a bitmap-block boundary | C, D, E | As rows 3 and 4: both bitmap blocks are old, or both new. |
| 6 | Delete `F` | A to D | `F` exists with its content. |
| 7 | Delete `F` | E, F, G | `F` is gone; its run is free. |
| 8 | Rename `F` to `G` in the same directory block | A to D / E to G | Only `F` / only `G`, same content. |
| 9 | Rename `/a/F` to `/b/F` (two directory blocks) | A to D / E to G | Only `/a/F` / only `/b/F`; never both, never neither. |
| 10 | Rename `F` over an existing `G` | A to D / E to G | `F` and old `G` / only `G` with `F`'s content, old `G`'s run free. |
| 11 | Make directory `D` | A to D / E to G | No `D` / `D` with `.` and `..`. |
| 12 | Create a file in a full subdirectory (`dir_grow`) | A to D | Old directory intact at its old run; the parent entry names it. |
| 13 | Create a file in a full subdirectory | E to G | Directory at its new, longer run with the new entry; old run free; parent entry updated. |
| 14 | Create a file in a full root directory (modern volume) | any | Refused before any write; volume unchanged. |
| 15 | Operation larger than the journal bound | any | Refused before any write; volume unchanged. |
| 16 | In-place `fblk_write` of `k` blocks, then `fsync` | before `fsync` returns | Each block is old or new; a torn block is possible only in the failing chunk. Metadata unchanged. |
| 17 | In-place `fblk_write`, then `fsync` | after `fsync` returns | All `k` blocks new. |
| 18 | Install: stage a manifest and files, then one rename to activate | any point | The application is either absent or completely installed, as AD8's "interrupted installation" requires. |
| 19 | Journal header corrupt or `unique_id` mismatch at mount | n/a | Volume mounted read-only, error reported, nothing written. |
| 20 | Descriptor names a home block outside the bitmap or data area | n/a | Replay refused; volume read-only; nothing written. |
| 21 | Flush fails at step 4 or 5 (fake device returns an error) | n/a | Call returns an error; volume read-only for the boot; after reboot, row 1/3 or row 2/4 state according to the commit CRC. |
| 22 | Compatibility profile boots with a modern volume present | n/a | Modern volume is not mounted writable; its blocks are unchanged after the boot. |
| 23 | Recovery bound | after any of rows 1 to 13 | Blocks read during recovery `<= J + bitmap_sects + D`; blocks written `<= J + 2`; flushes `<= 3`. |

Rows 1 to 17 and 19 to 21 are host tests. Rows 2, 4 and 18 are also QEMU tests across a real reboot ("saved file survives reboot", "interrupted writes recover"). Row 22 is a QEMU test that needs the boot profile of #37.

## Reconciliation with unmerged prerequisites

* **#22, block contract (PR 81).** This design assumes the `write` and `flush` semantics quoted above from the merged proposal. After PR 81 merges, check that `flush` still means "every earlier completed write is durable", that no write atomicity is promised, and how a failed flush is reported; update "Assumptions about the device" if any differ. Map journal I/O errors onto its error enum (`Timeout`, `MediaError`, `DeviceFault`, `Offline`). Confirm that the modern profile's separate `write` and `flush` calls exist as proposed in line 63 of the merged document, and that the interrupt-exclusion change for `d()` (conflict 1) covers the modern write path. Confirm read-only-device policy for `flush` (open as F4 in [P7-AHCI-Host.md](P7-AHCI-Host.md)); recovery never flushes a read-only device.
* **#24, NVMe (PR 96).** The QEMU half of the matrix needs a persistent device. Check that the driver issues Flush when `volatile_cache` is set and that QEMU's NVMe model with `write-cache=on` reports it, so rows 2, 4 and 18 exercise a real flush. If the namespace uses 4096-byte blocks, the 512-byte limitation above blocks the QEMU tests until a decision is made.
* **#37, boot profile (PR 79).** The modern-volume mount, the read-only rule for the compatibility profile (row 22) and the place where recovery runs in the boot sequence depend on how the profile is selected and what each profile mounts. The GPT type GUID that marks a modern volume belongs to the installer decision recorded as open in [P7-Block-Readiness.md](P7-Block-Readiness.md), "Conflicts surfaced", item 3.

## Remaining gates

This slice delivers the design only. Before AD8 acceptance:

1. Record the filesystem and durability decision in section 10 of [RustPort-Plan.md](RustPort-Plan.md) and in "Decisions already made" of `CLAUDE.md` (shared files, outside this slice).
2. Merge #22, #24 and #37, then reconcile as listed above.
3. Implement the modern write path, the journal and recovery in `klib::dsk`, with the host half of the matrix.
4. Integrate with the NVMe (or AHCI) device in the kernel; add the QEMU half of the matrix and the "saved file survives reboot" run, recorded through `run_kernel.py`.
5. Run the repository gates named in the issue and record the evidence.

Nothing in this document has been implemented, built or booted.
