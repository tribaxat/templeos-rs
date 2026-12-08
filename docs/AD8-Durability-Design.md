# AD8: writable filesystem durability and crash recovery (design)

This is the design pass for the durability part of [issue #42](https://github.com/AMisljenovic/templeos-rs/issues/42) (AD8-storage, phase 9 of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md)). It selects a filesystem for the modern profile. It defines write ordering, flush and atomic-replace semantics, the recovery scan after power loss and its bound, and a fault-injection matrix to use as acceptance tests. It is based on `origin/main` at `e900af4`.

It implements nothing. No code, image, VM run or shared plan changed in this pass. Three prerequisites are not merged: the block-device contract (#22, PR 81), the NVMe driver (#24, PR 96) and the boot profile (#37, PR 79). This document does not read or depend on those PRs. Every place where it must be reconciled with them is listed in "Reconciliation with other work". The decision itself still has to be recorded in section 10 of [RustPort-Plan.md](RustPort-Plan.md) when AD8 implementation starts (Agent-Desktop-Plan, "Decisions still requiring implementation evidence"). That shared edit is outside this slice.

## What exists today

### The RedSea code in `klib`

`klib::dsk` is the only filesystem that is ported. It handles RedSea on `BDT_RAM` devices and leaves out FAT32, the disk cache and every other device type (`klib/src/dsk.rs:11-14`, `klib/src/dsk.rs:484-485`). The on-disk format is the original's:

* The boot block `CRedSeaBoot` (`Kernel/KernelA.HH:2335-2346`) holds `drv_offset`, `sects`, `root_clus`, `bitmap_sects` and `unique_id`. It has no checksum. Signatures are `0x88` at byte 3 and `0xAA55` at the end (`klib/src/dsk/redsea.rs:126-128`).
* The bitmap starts at `fat1 = drv_offset + 1` and is `bitmap_sects` blocks long, with `bitmap_sects = ceil(sects / 4096)` (`klib/src/dsk/redsea.rs:252`, `:289`; `RedSeaFmt`, `Kernel/BlkDev/FileSysRedSea.HC:94`). Its last block is therefore `drv_offset + bitmap_sects`, which is exactly `data_area` (`klib/src/dsk/redsea.rs:250`; `Kernel/BlkDev/FileSysRedSea.HC:71`). Bit `i` covers block `data_area + i`, so bit 0 covers the bitmap's own last block. Format reserves it with the first allocation (`klib/src/dsk/redsea.rs:303`; `Kernel/BlkDev/FileSysRedSea.HC:123`, "Alloc #1"). The first block a file or directory can get is `data_area + 1`.
* A directory entry is the 64-byte tail of `CDirEntry`: `attr`, a 38-byte name, `clus`, `size` and `datetime` (`Kernel/KernelA.HH:2519-2532`). Eight entries fit in a 512-byte block. Deletion sets `RS_ATTR_DELETED` (`Kernel/KernelA.HH:2506`) in place. An empty file has `clus = INVALID_CLUS` (-1) and size 0 (`klib/src/dsk/redsea.rs:704`).
* Every directory starts with two navigation entries. Entry 0 describes the directory itself: its `clus` is the directory's own first block and its `size` is the directory's length in bytes. It is named `.` in the root (`klib/src/dsk/redsea.rs:311-317`; `Kernel/BlkDev/FileSysRedSea.HC:132-135`) and carries the directory's own name in a subdirectory (`klib/src/dsk/redsea.rs:835`; `Kernel/BlkDev/FileSysRedSea.HC:613-616`). Entry 1 is `..` with size 0 and the parent's first block at creation time (`klib/src/dsk/redsea.rs:318`, `:836`). A moved directory updates entry 0 (`klib/src/dsk/redsea.rs:611-612`) but not the `..` entries of its subdirectories (`klib/src/dsk/redsea.rs:594-596`). Path resolution handles `..` on the path string and never reads that cluster (`klib/src/dsk/file.rs:171-176`).
* Every file and directory is one contiguous run of blocks (`RS_ATTR_CONTIGUOUS`, `Kernel/KernelA.HH:2509`). `clus` is an absolute sector, not relative to the drive (`klib/src/blk.rs:152-157`).

The consequence that matters here: the bitmap is derived state. Every allocated block outside the boot block and the bitmap belongs to exactly one run named by a live non-navigation directory entry or by the root's entry 0. The bitmap can therefore be recomputed from the directory tree, and recovery can compare the two.

### Write paths and their crash windows

All writes go through `blk_write` (`klib/src/dsk.rs:243-258`), which copies into the RAM image (`ram_blks`, `klib/src/dsk.rs:194-222`). There is no flush and no ordering, because a RAM disk needs neither. The higher operations write in the order of the original:

| Operation | Order of block writes | Window in which a power loss on a persistent device would lose or corrupt data |
|---|---|---|
| `FileWrite` replacing a file (`klib/src/dsk/file.rs:569-589` to `red_sea_file_write`, `klib/src/dsk/redsea.rs:682-725`; original `Kernel/BlkDev/FileSysRedSea.HC:509-535`) | 1. `red_sea_files_del` marks the old entry deleted (`redsea.rs:668-670`) and frees its blocks in the bitmap (`redsea.rs:671`). 2. `clus_alloc` takes the best-fitting free run and sets its bits (`redsea.rs:493-534`). 3. The data blocks are written (`redsea.rs:707-718`). 4. `red_sea_dir_new` writes the new entry (`redsea.rs:539-592`). | After step 1 the file has no entry, so both versions are lost. Because step 2 is best-fit over a list that now contains the old run, the new data can overwrite the old data in place. |
| Directory full (`dir_grow`, `klib/src/dsk/redsea.rs:597-636`; original `Kernel/BlkDev/FileSysRedSea.HC:379-414`) | Frees the old directory run, allocates one block more (which can overlap the old run), writes the whole directory, then rewrites the boot block (`redsea.rs:614-618`) or the parent's entry. | Between the allocation and the pointer update, the pointer names blocks that are free or partly overwritten. A torn boot-block write destroys the geometry. |
| `MkDir` (`klib/src/dsk/redsea.rs:815-840`; `Kernel/BlkDev/FileSysRedSea.HC:602-635`) | Writes a zero run and its parent entry through `FileWrite`, then the first block with the navigation entries. | A crash between the two leaves a directory whose entry 0 is empty. |
| `Del` (`klib/src/dsk/file.rs:594`, `redsea.rs:641-676`) | Entry block, then bitmap. | A leaked run (bit set, no entry). |
| Bitmap update (`drv_fat_blk_set`, `drv_fat_blk_clean`, `redsea.rs:146-193`) | One cached bitmap block, written when another block is needed or at the end of each operation. | A run that spans two bitmap blocks is written in two steps. |
| In-place file blocks (`fblk_write`, `klib/src/dsk/file.rs:842-863`) | Overwrites blocks of an existing file. | Any mixture of old and new blocks. |
| Rename (`Move`, `Adam/ABlkDev/ADskA.HC:94-101`) | `Copy`, then `Del`. | Both names, or a partial copy under the new name. Not atomic. |

The original behaves the same way. Its `BlkWrite` (`Kernel/BlkDev/DskBlk.HC:71`) writes through to the device and the read cache. Its ATA path never issues a cache flush (`Kernel/BlkDev/DskATA.HC:355-369`, as recorded in [P7-Block-Readiness.md](P7-Block-Readiness.md)). TempleOS was never crash-safe.

### The RAM disk and power-off

The kernel mounts the RedSea image that the firmware loaded as drive `B` (`kernel/src/ramdisk.rs:44-77`, called from `kernel/src/main.rs:185`). It is volatile: nothing written survives a reboot. `Reboot` and `PowerOff` (`kernel/src/api/desk.rs:626-641`, `kernel/src/acpi.rs:168`) flush nothing, because there is nothing to flush.

Every disk call from HolyC runs inside `d()`, which disables interrupts for the whole call (`kernel/src/api/dsk.rs:32-34`). The merged readiness document already names this as a conflict for hardware waits ([P7-Block-Readiness.md](P7-Block-Readiness.md), "Conflicts surfaced", item 1).

### Merged block code

* `klib::blk` is the read-only part of the block contract. `Dev::check` range-checks requests and refuses writes to read-only devices before I/O (`klib/src/blk.rs:40-57`). `drives` turns GPT partitions into 512-byte compatibility drives and recognizes RedSea boot blocks (`klib/src/blk.rs:100-168`). A degraded GPT makes every drive read-only (`klib/src/blk.rs:140`).
* `klib::nvme` builds the Flush command (`OP_FLUSH`, `klib/src/nvme.rs:49`; `Sqe::flush`, `klib/src/nvme.rs:253-254`) and reads the volatile-write-cache bit from Identify Controller (`klib/src/nvme.rs:468-469`, `:497`). One command moves at most `MAX_TRANSFER` = 128 KiB (`klib/src/nvme.rs:28`).
* `klib::ahci` builds `FLUSH CACHE EXT` (`Operation::Flush`, `klib/src/ahci.rs:166-170`, opcode `0xea` at `klib/src/ahci.rs:348`) with no LBA, count or payload (`klib/src/ahci.rs:313`).
* `klib::gpt::crc32` (`klib/src/gpt.rs:75`) computes CRC-32 over a list of slices. The journal below reuses it, so no new dependency is needed.

The merged text of [P7-Block-Readiness.md](P7-Block-Readiness.md) proposes the semantics this design relies on. A `write` returning `Ok` does not mean the data is durable. A failed or split write may leave any mixture of old and new data in the failing chunk (line 43). A `flush` returning `Ok` makes every earlier completed write durable, and the RAM disk's flush succeeds but stays volatile (line 44). The compatibility `BlkWrite` on hardware issues `write` then `flush`, while the modern profile calls them separately (line 63). [P7-DMA-Integration.md](P7-DMA-Integration.md) (line 125) caps NVMe and AHCI at 128 KiB per command and splits larger requests. The journal writes single blocks, and data runs are ordered before the commit, so that split limits neither. The readiness document is still the proposal under review in #22, so these are assumptions until PR 81 merges.

## Assumptions about the device

The design assumes only what the proposed contract promises:

1. A write that completed and was followed by a successful `flush` is on stable media.
2. Nothing else is ordered. Two writes not separated by a successful `flush` may reach the media in either order, or one without the other. A write submitted before a crash may reach the media even if its flush never completed.
3. No write is atomic, not even a single 512-byte block. A torn block may hold any mix of old and new bytes.
4. A failed `write` or `flush` leaves durability unknown, and the device is not retried silently.
5. Media does not silently change a block after a successful flush. This design detects such corruption where it can (see "Recovery at mount") but does not promise to.

Assumption 3 is stricter than real devices usually are (NVMe reports atomic write units), but the merged contract promises no whole-block integrity. Designing for torn blocks costs one checksum per journal record and removes the question.

## Choice of consistency mechanism

| Option | Reuse | Cost | Verdict |
|---|---|---|---|
| **RedSea with a directory-block redo journal, ordered data, and the bitmap as derived state** | Keeps `klib::dsk`, the on-disk format, `redsea_extract.py` and `mkimage.py`. A clean volume stays readable by the original and by the compatibility profile. | An 11-block journal region, a transaction buffer, a replay routine, a tree walk and a reordered write path in `red_sea_file_write`, `dir_grow`, `red_sea_mk_dir` and `del`. | **Recommended.** |
| Atomic rename or shadow update on plain RedSea, no journal | Same reuse, no new region. | Relies on a directory block being written atomically, which assumption 3 rules out. A cross-directory rename touches two directory blocks and cannot be made atomic without a log. | Rejected as the only mechanism. Its "write new data, then switch the pointer" order is kept inside the journal design. |
| FAT32 | The original has `Kernel/BlkDev/FileSysFAT.HC` (`FAT32FileWrite`, line 799), but `klib` does not port it (`klib/src/dsk.rs:11`). | A second filesystem port. FAT has no journal either; it would need the same log plus FAT-chain repair. | Rejected. No durability advantage, more code. |
| A new copy-on-write filesystem | None. | New allocator, tree, superblock rotation, garbage collection and host tools. | Rejected for AD8. It is the right answer only if RedSea's limitations (below) block AD8's acceptance scenarios, which they do not. |

Rationale: RedSea's contiguous files make a small journal sufficient. File and directory data never share a block with other metadata, and a new version can always go into fresh blocks before any pointer changes. Data therefore needs ordering, not journaling. Because the bitmap is derived from the tree, it need not be journaled either. Only directory blocks are journaled, and an operation touches at most two of them. That bounds the journal independently of file size. Recovery recomputes the bitmap and accepts only differences that the last committed transaction explains.

## Volume layout for the modern profile

A modern-profile volume is an ordinary RedSea filesystem with three restrictions fixed at format time. All block numbers are absolute sectors, as RedSea's `clus` values are.

| Blocks | Content | Source |
|---|---|---|
| `drv_offset` | Boot block, never written after format | `CRedSeaBoot` |
| `drv_offset + 1` to `drv_offset + bitmap_sects` (= `data_area`) | Bitmap; bit 0 (block `data_area`) reserved at format | `klib/src/dsk/redsea.rs:250-252`, `:303` |
| `data_area + 1` to `data_area + 11` | Journal, `J` = 11 blocks | This design |
| `data_area + 12` to `data_area + 75` | Root directory, 64 blocks (512 entries) | `init_root_dir_blks`, `klib/src/dsk/redsea.rs:305` |
| `data_area + 76` to `drv_offset + sects - 1` | Files and subdirectories | |

1. **The journal comes after the reserved bit.** Format reserves bit 0 as today, then allocates the journal, then the root. Each allocation takes the start of the only free run, so the journal lands at `data_area + 1` and the root at `data_area + 12`. The journal is named by a root entry `.Journal` with `clus = data_area + 1`, `size = 11 × 512 = 5632` and `RS_ATTR_HIDDEN | RS_ATTR_SYSTEM | RS_ATTR_FIXED | RS_ATTR_CONTIGUOUS`. Names that start with a dot are never deleted by `RedSeaFilesDel` (`klib/src/dsk/redsea.rs:661`). The original sees an ordinary file and will not allocate its blocks. Recovery finds the journal at `data_area + 1`, computed from boot-block fields that never change after format. It checks the `.Journal` entry against that location during the tree walk.
2. **The boot block is immutable.** The root has a fixed size. In the modern profile, a full root refuses new entries instead of moving (`dir_grow`'s root case, `redsea.rs:614-618`). After format the boot block is never written again, so its lack of a checksum and the torn-write risk of assumption 3 no longer matter. Subdirectories may still grow; their move is journaled.
3. **Minimum size.** A volume needs `sects >= 1 + bitmap_sects + 11 + 64`, so that the root ends inside it. Format refuses a smaller drive. Example: `sects` = 2048 (1 MiB) gives `bitmap_sects` = 1 and `data_area = drv_offset + 1`. The journal spans `drv_offset + 2` to `drv_offset + 12`, the root spans `drv_offset + 13` to `drv_offset + 76`, and the first free block is `drv_offset + 77`.

The modern volume is its own GPT partition. It is not exposed to the compatibility profile as a writable drive (see "Compatibility profile").

## Journal format and protocol

### Encoding

All integers are little-endian. `JS` = `data_area + 1` is the journal's first block. CRC-32 is `klib::gpt::crc32`.

**Header, block `JS`.** It is written once at format and never again.

| Offset | Width | Field |
|---|---|---|
| 0 | 8 | Magic `AD8JHDR1` |
| 8 | 8 | `unique_id`, copied from the boot block |
| 16 | 4 | `J` = 11 |
| 20 | 2 | `N` = 2, the largest number of images |
| 22 | 2 | `R` = 3, the largest number of runs |
| 24 to 507 | | Zero |
| 508 | 4 | CRC-32 of bytes 0 to 507 |

**Two transaction slots.** Transaction `seq` uses slot `k = seq mod 2`, which spans blocks `JS + 1 + 5k` to `JS + 5 + 5k`: the descriptor, image 0, image 1, commit copy A and commit copy B. Slot 0 is `JS + 1` to `JS + 5`, and slot 1 is `JS + 6` to `JS + 10 = data_area + 11`, the journal's last block. A transaction never writes the slot of the previous one, so the last committed transaction stays intact while the next one is written.

**Descriptor.**

| Offset | Width | Field |
|---|---|---|
| 0 | 8 | Magic `AD8JDSC1` |
| 8 | 8 | `seq` (starts at 1) |
| 16 | 2 | `n`, the number of images, 0 to `N` |
| 18 | 2 | `r`, the number of runs, 0 to `R` |
| 20 | 4 | Zero |
| 24 | 8 × `n` | Home block of each image |
| 24 + 8`n` | 16 × `r` | Runs: first block (8), length in blocks (8, high bit set for "allocated", clear for "freed") |
| to 507 | | Zero |
| 508 | 4 | CRC-32 of bytes 0 to 507 |

The encoding holds `8n + 16r <= 484` bytes of lists. With `N` = 2 and `R` = 3 the lists take 64 bytes, and the slot needs `1 + N + 2 = 5` blocks. A run length needs at most 63 bits, which the high-bit flag leaves free, because a drive is at most `i64::MAX` sectors (`klib/src/blk.rs:119-126`).

**Commit copy.**

| Offset | Width | Field |
|---|---|---|
| 0 | 8 | Magic `AD8JCMT1` |
| 8 | 8 | `seq` |
| 16 | 2 | `n` |
| 18 | 2 | `r` |
| 20 | 4 | Payload CRC-32 over the descriptor block and the `n` image blocks, in order |
| to 507 | | Zero |
| 508 | 4 | CRC-32 of bytes 0 to 507 |

A commit copy is valid when its magic and own CRC match. Copies A and B are identical. A slot is committed when at least one copy is valid.

### Capacity per operation

`N` and `R` are the maxima of the operations the modern profile offers, counted from the write paths above. Directory content that moves (a grown directory, a new directory) is written as ordered data to a fresh run, so it is not an image.

| Operation | Images (directory blocks) | Runs |
|---|---|---|
| Create a file, free slot in its directory | 1 (the entry's block) | 1 (file allocated) |
| Create a file, directory full (`dir_grow`) | 1 (the parent's block, entry updated in place) | 3 (file and new directory allocated, old directory freed) |
| Replace a file's content | 1 (entry overwritten in place) | 2 (new allocated, old freed) |
| Delete a file or an empty directory | 1 | 1 (freed) |
| Rename within one directory, no target | 1 (name overwritten in place) | 0 |
| Rename within one directory over a target | 2 (source and target blocks) | 1 (target freed) |
| Rename across directories, target slot free | 2 | 0 |
| Rename across directories over a target | 2 | 1 (target freed) |
| Rename across directories, target directory full | 2 (source block, target's parent block) | 2 (target directory moved) |
| Make a directory | 1 (parent block) | 1 (new directory allocated) |
| Make a directory, parent full | 1 (grandparent block) | 3 |

The largest values are 2 images and 3 runs. An operation that would need more is refused before any write. The table shows that none does, so the refusal only guards against bugs. A root that is full refuses, as above. The size of a file is not limited by the journal; it is limited only by the largest contiguous free run.

### Commit protocol for one operation

1. Allocate new runs from the in-memory free list. Runs freed by this operation stay allocated until it commits. This is the change from the original's order: allocate before free, so new data never overwrites the old version.
2. Write the new data runs: file content, a grown directory's copy, a new directory's first blocks with their navigation entries.
3. Build the new image of each touched directory block in memory, and the descriptor with the home blocks and runs.
4. Write the descriptor and the images into slot `seq mod 2`. **Flush.** This flush also covers step 2.
5. Write commit copies A and B. **Flush.** This is the commit point. Once this flush succeeds, the operation is durable.
6. Write the images to their home blocks, and the bitmap blocks for the transaction's runs. **Flush.** Then update the in-memory free list and return.

Invariant: the next operation starts only after step 6 has completed. Otherwise transaction `seq + 1` could commit while the home blocks of `seq` were still unwritten, and recovery, which replays only the latest committed transaction, would lose `seq`. Operations are serialized by the volume, so returning after step 6 enforces this.

Three flushes per operation is the cost. It is acceptable for whole-file saves and installs, which are the AD8 workload. Group commit is not part of this design.

## Semantics offered to modern-profile code

| Call | Guarantee after a crash at any point |
|---|---|
| Whole-file save (create or replace) | The name refers to the complete old content or the complete new content, never a mixture and never nothing. When the call returns `Ok`, the new content is durable. |
| Atomic rename, with or without replacing the target, within one volume | Exactly one of the before and after states, also when it moves an entry between two directories, because both directory blocks are in one transaction. When it returns `Ok`, the new state is durable. Cross-volume moves stay copy-then-delete and are not atomic. |
| Delete a file, or a directory that is empty | The entry and its blocks are both present or both gone. No leak and no double allocation. Durable on return. A non-empty directory is refused, so `rm -r` deletes bottom-up and an interruption leaves a consistent partial tree with no orphaned runs. |
| Make directory | Atomic and durable on return. The new directory's navigation entries are written before its entry appears. |
| In-place block writes through a file handle (`fblk_write`) | Not atomic. Each block is old or new, or torn within the failing chunk. `fsync(handle)` issues one `flush`, after which every completed earlier write is durable. Modern code should use whole-file save; the handle path exists for HolyC compatibility. |
| `sync` (whole volume) | Issues one `flush`. Every metadata operation already commits on return, so it matters only for in-place writes. |
| A failed `write` or `flush` in steps 2 to 6 | The call reports an error. The operation may or may not be durable; recovery decides. The volume becomes read-only for the rest of the boot, because the durability of later writes is unknown (assumption 4). |

`fsync` exists only for in-place handle writes; every other call is synchronous. This matches what the original's users already expect of `BlkWrite` (it returns when the write is done) and what the proposed compatibility `BlkWrite` does on hardware.

## Recovery at mount

Recovery runs before the volume is mounted writable and before any modern process can open a file. It decides everything in memory first and writes only when every check has passed. Any failure mounts the volume **read-only with no write at all**: no replay, no bitmap repair, never a format. It is reported in the log.

1. **Boot block.** Check it as `red_sea_init` does (`klib/src/dsk/redsea.rs:235-263`). In addition, require `sects >= 1 + bitmap_sects + 11 + 64` and `root_clus = data_area + 12`.
2. **Header.** Read block `JS`. Its magic, CRC, `J`, `N`, `R` and `unique_id` must match.
3. **Slots.** For each slot, check the descriptor: magic, own CRC, `n <= 2`, `r <= 3`, zero padding, `seq mod 2` equal to the slot index, every home block inside a directory run area (`data_area + 12` to `drv_offset + sects - 1`), and every run inside `data_area + 76` to `drv_offset + sects - 1` without overflow. A slot is *committed* when its descriptor is valid and at least one commit copy is valid with the same `seq`, `n` and `r`. A slot is *blank* when its descriptor block is all zeros, as format leaves it.
4. **Classify.** Let `C` be the committed slot with the highest `seq`.
   * **No committed slot.** Both slots must be blank, or exactly one may be non-blank with an invalid descriptor or no valid commit. That is an interrupted first transaction, which never reached the home blocks. Then the expected state is the formatted one, and the allowed bitmap difference is none. Any other combination is ambiguous: read-only.
   * **`C` with a payload CRC that does not match.** The commit record says the transaction was durable, so its home writes may have started. The journal can no longer restore them. This is a committed but corrupt log: read-only. Freeing anything here could free acknowledged data, for example the run of a file whose cross-directory rename had removed the source entry but not yet written the destination.
   * **`C` with a matching payload CRC.** The other slot must be blank, or carry `seq = C.seq - 1` and be committed (the previous transaction), or carry no valid commit (an interrupted `C.seq + 1`, which never reached the home blocks). A committed other slot with any other `seq` is ambiguous: read-only. The other slot's payload CRC is not checked. Its images may already be partly overwritten by an interrupted `C.seq + 1` whose descriptor has not landed yet. Only `C`'s payload is needed. A descriptor overwritten by `C.seq + 1` no longer matches the old commit copies' `seq`, so that slot is not committed.
5. **Tree walk, in memory.** Read the directory tree with `C`'s images substituted for their home blocks. Do not write yet. The walk follows the rules in "Directory walk" below. Any violation: read-only.
6. **Bitmap check, in memory.** Compute the bitmap the tree implies. Compare it with the bitmap on disk. Every differing bit must lie in one of `C`'s runs and differ in the expected direction: allocated runs set in the tree and possibly clear on disk, freed runs clear in the tree and possibly set on disk. These are exactly the bitmap writes of `C`'s step 6 that may not have reached the media. Any other difference, including bit 0 or a journal bit clear, means the tree and the bitmap disagree for a reason the journal does not explain: read-only. This also catches a later transaction whose two commit copies were both corrupted after its home writes had started (a breach of assumption 5). Its unowned or doubly owned runs fall outside `C`'s runs.
7. **Repair.** Only now write: `C`'s images to their home blocks, **flush**; then the differing bitmap blocks, **flush**. Both steps are idempotent, so a crash during recovery repeats them at the next mount.
8. Rebuild the in-memory free list (`red_sea_free_lst_build`, `klib/src/dsk/redsea.rs:196-218`).

### Directory walk

* Start at `root_clus`. Read its first block. Entry 0 must be a directory named `.` with `clus = root_clus` and a size that is a positive multiple of 512 and keeps the run inside the volume. That size gives the root's run.
* For every directory run, read its blocks once. Stop at the first entry with an empty name, or at the end of the run. Skip deleted entries.
* **Entries 0 and 1 are navigation entries.** They are never followed and never counted as owners. Entry 0 must have `RS_ATTR_DIR`, `clus` equal to the run's first block and `size` equal to the run's length in bytes; in a subdirectory its name must equal the parent entry's name. Entry 1 must be a directory named `..` with size 0. Its `clus` is not checked, because it is stale after a parent moves.
* Every other live entry owns one run. A file owns `ceil(size / 512)` blocks from `clus`; an empty file must have `clus = INVALID_CLUS` and owns nothing. A directory entry must have a size that is a positive multiple of 512, and its run is walked once.
* Each run is counted once. Owned runs, the root's run and `.Journal` must not overlap. They must lie inside the volume: `.Journal` exactly at `data_area + 1` with 11 blocks, the root at `data_area + 12`, and everything else from `data_area + 76`. A directory run reached a second time (a cycle, or two entries naming one directory) is a violation. `files_find_dir` already refuses cycles for the same reason (`klib/src/dsk/redsea.rs:727-730`).

### Bounded recovery time

Recovery reads the header and both slots (`J` = 11 blocks), the bitmap (`bitmap_sects` blocks) and each directory block once (`D` blocks in total, including the root). That is at most `11 + bitmap_sects + D` block reads. It writes at most 2 images plus the bitmap blocks that `C`'s runs touch, never more than `bitmap_sects`, with 2 flushes. A run of `s` blocks touches at most `1 + ceil((s - 1) / 4096)` bitmap blocks. The bound is stated in blocks because the per-command deadline belongs to the unmerged block contract. A time bound in seconds follows from it once that is merged.

## Compatibility profile

Nothing in the compatibility profile changes:

* `klib::dsk` keeps the original's write order for the compatibility profile, including delete-before-allocate in `red_sea_file_write`, the `dir_grow` root relocation and the stale `..` entries. The modern write path is a separate entry point that reuses the same block, bitmap and directory helpers.
* The RAM disk stays volatile (`kernel/src/ramdisk.rs`), and its flush is a no-op that promises nothing.
* `BlkWrite` keeps the semantics the block contract assigns to it.
* A volume the compatibility profile mounts writable is never replayed by the modern profile. A modern volume is a separate GPT partition. The compatibility profile does not mount it, or mounts it read-only. If the compatibility profile wrote to a modern volume, recovery would at best refuse it in step 6; at worst it would replay stale directory blocks over the changes. The read-only rule prevents both. A modern volume whose last transaction has completed step 6 can still be read by the original and by `redsea_extract.py`.

## Limitations recorded for AD8

* Every file is contiguous. Replacing a file needs a free run of its full new size **in addition to** the old run until commit. A fragmented volume can refuse a save although enough total space is free.
* Names are at most 37 bytes (`CDIR_FILENAME_LEN` 38 with the terminator, `Kernel/KernelA.HH:2519`). There are no owners, permissions, links or symbolic links, and only one timestamp.
* Directories are scanned linearly, and a directory that grows is copied whole.
* The root directory has a fixed 512 entries on a modern volume, including `.`, `..` and `.Journal`.
* One operation at a time, with three flushes per metadata operation. There is no write-back cache.
* An operation may touch at most 2 directory blocks and 3 runs. Every offered operation fits (see "Capacity per operation").
* In-place writes through a file handle are not atomic.
* A corrupted committed journal, or a tree and bitmap that disagree beyond the last transaction, leaves the volume read-only. Repair needs an offline tool that this design does not provide.
* Silent media corruption is detected only where a checksum or the bitmap check covers it. Directory blocks have no checksum of their own.
* Only 512-byte devices carry RedSea drives in the first block slice ([P7-Block-Readiness.md](P7-Block-Readiness.md), "Units and block size"). A 4096-byte device needs either a later read-modify-write layer or a filesystem block size change. Neither is designed here.

## Fault-injection test matrix

These tests become acceptance tests once the write path exists. They run on the host first, then in QEMU on a disposable image file.

**Harness (host).** A memory-backed fake device extends `klib::blk::read_mem` (`klib/src/blk.rs:60-72`) with a write log. Every `write` is recorded in order, and `flush` marks a barrier. A crash is simulated at a chosen write index. The image keeps every write before the last completed barrier. Of the writes after it, any subset survives, and the last one may be torn (first half new and second half old, or the reverse). The harness then runs recovery and checks the expected state. With at most eight unflushed writes, every subset is tried; otherwise a seeded random sample is tried and the seed is printed on failure. Fixtures are formatted with the layout above: journal at `data_area + 1`, root at `data_area + 12`.

**Harness (QEMU).** As in [P7-Block-Readiness.md](P7-Block-Readiness.md), "Commands", and the NVMe runs of [P7-DMA-Integration.md](P7-DMA-Integration.md): a disposable disk image, `cache=unsafe` forbidden, `write-cache=on`. A crash is a `quit` sent on the QEMU monitor when the guest logs a named point (`ad8 crash-point <op> <step>`). Boot 2 runs recovery and logs the recovered state. Data written without a following flush is never asserted durable.

**Crash points** refer to the commit protocol:

* **A**: before any write.
* **B**: during data writes (step 2).
* **C**: during the slot writes (step 4), before its flush.
* **D1**: after the step 4 flush, before the commit copies are submitted.
* **D2**: commit copies submitted, their flush not confirmed. Either copy may be absent, complete or torn (assumption 2).
* **E**: after the commit flush succeeded, before or during the home and bitmap writes (step 6), including a torn home block.
* **F**: after the step 6 flush, including the next operation's points A to D2.
* **G**: during recovery's own repair (a second crash at recovery step 7).

**Expected states.** "Old" and "new" are the complete states before and after the operation. At D2 either is correct, because a commit that was submitted may have reached the media. At E, F and G only "new" is correct.

| # | Operation | A, B, C, D1 | D2 | E, F, G |
|---|---|---|---|---|
| 1 | Create new file `F` | `F` absent | Old or new | `F` present with its full content |
| 2 | Replace `F` (old content O, new N) | `F` holds O byte for byte; O's blocks were never written | Old or new | `F` holds N; O's run free |
| 3 | Replace `F` with a size whose new run spans two bitmap blocks | As row 2 | Old or new | As row 2; both bitmap blocks repaired if E lost them |
| 4 | Delete `F` | `F` present | Old or new | `F` gone; its run free |
| 5 | Rename `F` to `G` in the same directory block | Only `F` | Old or new | Only `G`, same content |
| 6 | Rename `/a/F` to `/b/F` (two directory blocks) | Only `/a/F` | Old or new | Only `/b/F`; never both, never neither |
| 7 | Rename `F` over an existing `G` | `F` and old `G` | Old or new | Only `G` with `F`'s content; old `G`'s run free |
| 8 | Make directory `D` | No `D` | Old or new | `D` with valid entries 0 and 1 |
| 9 | Create a file in a full subdirectory (`dir_grow`) | Directory intact at its old run; parent entry names it | Old or new | Directory at its new, longer run with the new entry; old run free; parent entry and entry 0 updated |
| 10 | Install: stage a manifest and files under a `.`-prefixed name, then one rename to activate | Application absent | Absent or complete | Application complete |

Rows that do not depend on a crash point:

| # | Case | Expected |
|---|---|---|
| 11 | Create a file in a full root directory | Refused before any write; volume unchanged |
| 12 | Encoder asked for 3 images or 4 runs | Refused before any write; volume unchanged |
| 13 | In-place `fblk_write` of `k` blocks, crash before `fsync` returns | Each block old or new; a torn block only in the failing chunk; metadata unchanged |
| 14 | In-place `fblk_write`, crash after `fsync` returns | All `k` blocks new |
| 15 | Healthy volume with nested subdirectories, each with entries 0 and 1, and a moved subdirectory whose children's `..` are stale | Recovery accepts it and writes nothing |
| 16 | Two entries name the same directory run, or a directory contains itself | Read-only, nothing written |
| 17 | A subdirectory's entry 0 has the wrong `clus`, size or name | Read-only, nothing written |
| 18 | Committed log corrupted: a valid commit copy whose payload CRC fails after a byte of an image is flipped, during an interrupted cross-directory rename (source entry removed at home, destination not yet written) | Read-only; nothing written; the file's run still set in the bitmap and its data unchanged |
| 19 | Both commit copies of the latest transaction corrupted after its home writes started (the same rename) | `C` is the previous transaction; the bitmap check finds the renamed file's run unowned outside `C`'s runs; read-only, nothing written |
| 20 | One commit copy torn, the other valid; or the previous slot's images partly overwritten by an interrupted next transaction while its old descriptor and commit copies remain | Committed; replay of `C` proceeds; the previous slot is ignored |
| 21 | The other slot holds a committed transaction with a `seq` other than `C.seq - 1`, or a descriptor whose `seq mod 2` differs from its slot | Read-only, nothing written |
| 22 | Descriptor with `n > 2`, `r > 3`, non-zero padding, or a home block or run outside its area | Not a valid descriptor; if its slot has a valid commit, read-only |
| 23 | Header corrupt, or `unique_id` differs from the boot block | Read-only, nothing written |
| 24 | `.Journal` entry missing or not at `data_area + 1` with 11 blocks; bitmap bit 0 or a journal bit clear | Read-only, nothing written |
| 25 | Format of a drive with `sects < 1 + bitmap_sects + 75`, and of exactly that size | Refused; the exact size formats, and recovery accepts it |
| 26 | Flush fails at step 4, 5 or 6 (fake device returns an error) | Call returns an error; volume read-only for the boot; after reboot, the old or the new state per the classification |
| 27 | Compatibility profile boots with a modern volume present | Modern volume not mounted writable; its blocks unchanged after the boot |
| 28 | Recovery bound, after any of rows 1 to 10 | Reads `<= 11 + bitmap_sects + D`; writes `<= 2 +` bitmap blocks touched by `C`'s runs; flushes `<= 2` |

Rows 1 to 26 and 28 are host tests. Rows 1, 2 and 10 also run in QEMU across a real reboot ("saved file survives reboot", "interrupted writes recover"). Row 27 is a QEMU test that needs the boot profile of #37.

## Reconciliation with other work

* **#22, block contract (PR 81, unmerged).** This design assumes the `write` and `flush` semantics quoted above from the merged proposal. After PR 81 merges, check that `flush` still means "every earlier completed write is durable", that no write atomicity is promised, and how a failed flush is reported. Update "Assumptions about the device" if any differ. Map journal I/O errors onto its error enum (`Timeout`, `MediaError`, `DeviceFault`, `Offline`). Confirm that the modern profile's separate `write` and `flush` calls exist as proposed in line 63 of the merged document, and that the interrupt-exclusion change for `d()` (conflict 1) covers the modern write path. Confirm the read-only-device policy for `flush` (open as F4 in [P7-AHCI-Host.md](P7-AHCI-Host.md)). Recovery never writes or flushes when it ends read-only.
* **#24, NVMe (PR 96, unmerged).** The QEMU half of the matrix needs a persistent device. [P7-DMA-Integration.md](P7-DMA-Integration.md) (lines 336 and 404-412) defines the NVMe data path and a write-flush-reboot persistence run. QEMU always reports a volatile write cache there, so Flush is always sent. Reuse that run's disk set-up for rows 1, 2 and 10. If the namespace uses 4096-byte blocks, the 512-byte limitation above blocks the QEMU tests until a decision is made.
* **#37, boot profile (PR 79, unmerged).** The modern-volume mount, the read-only rule for the compatibility profile (row 27) and the place in the boot sequence where recovery runs depend on how the profile is selected and what each profile mounts. The GPT type GUID that marks a modern volume belongs to the installer decision recorded as open in [P7-Block-Readiness.md](P7-Block-Readiness.md), "Conflicts surfaced", item 3.
* **AD10 file commands ([AD10-Files-Contract.md](AD10-Files-Contract.md), merged).** Its "Durability" section (lines 127-135) assumes three things from AD8. This design provides them. Rule 1: rename within one volume is atomic, including over a target and across directories. Rule 2: success means durable; the commands need no flush call, because every metadata operation commits before it returns. Rule 3: an interrupted `rm -r` leaves no orphaned allocations, because each delete is one transaction and non-empty directories are refused. A cross-volume `mv` is copy then delete, each step atomic, as its contract already describes. AD10 (line 122) leaves the recovery of leftover `.`-prefixed temporary files to AD8. This design does not delete them at mount: they are consistent files, and removing them is a policy for the install and tool owners (#43), not for crash recovery. The name rules AD10 line 68 asks for are RedSea's, listed under "Limitations".

## Remaining gates

This slice delivers the design only. Before AD8 acceptance:

1. Record the filesystem and durability decision in section 10 of [RustPort-Plan.md](RustPort-Plan.md) and in "Decisions already made" of `CLAUDE.md` (shared files, outside this slice).
2. Merge #22, #24 and #37, then reconcile as listed above.
3. Implement the modern write path, the journal and recovery in `klib::dsk`, with the host half of the matrix.
4. Integrate with the NVMe (or AHCI) device in the kernel. Add the QEMU half of the matrix and the "saved file survives reboot" run, recorded through `run_kernel.py`.
5. Run the repository gates named in the issue and record the evidence.

Nothing in this document has been implemented, built or booted.
