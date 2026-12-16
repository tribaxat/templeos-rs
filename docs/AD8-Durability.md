# AD8: durable writes and crash recovery on drive C

Status: issue [#42](https://github.com/AMisljenovic/templeos-rs/issues/42) (`AD8-storage`). Implemented: the journal format, the commit protocol and recovery in `klib::journal` with host tests, the installer's journal partition, and the kernel integration for NVMe and AHCI disks. The QEMU crash runs of `tools/scripts/test_durable.py` cover the NVMe path and one commit cut on the AHCI path. Decision I59 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choice; it supersedes the directory-block design of draft PR #110.

## Choice

The writable file system stays RedSea, the original's own. `klib::dsk` already reads and writes it on NVMe and AHCI disks, the installer formats it, and `redsea_extract.py` reads it on the host. RedSea's on-disk format does not change: a disk written with the journal is still an ordinary RedSea volume to the original's code and to the host tools.

What RedSea lacks is crash consistency. The original writes through with no ordering (`BlkWrite`, `Kernel/BlkDev/DskBlk.HC:71`), and its operations are not ordered for recovery either: `RedSeaFileWrite` (`Kernel/BlkDev/FileSysRedSea.HC:509`) frees the old file's blocks before it allocates the new ones, so the new content can overwrite the old one in place, and a cut between the steps loses both. The port today flushes after every `BlkWrite`, which makes each write durable but not each operation.

The durability mechanism is a **redo journal of whole blocks in a separate GPT partition** on the same disk:

* Every block that one disk operation writes to the drive is held in memory, not written. Reads during the operation see the held blocks.
* When the operation ends, the held blocks are committed as one transaction: they go to the journal first, then a commit header, then to their homes.
* At mount, a committed transaction that did not reach its homes is written there again.

Alternatives considered, and why not:

| Option | Why not |
|---|---|
| Journal directory blocks only, with ordered data writes and the bitmap treated as derived state (draft PR #110) | It needs RedSea's write paths reordered (allocate before free, `dir_grow`, `MkDir`, delete) for the modern path, a full directory-tree walk and bitmap reconstruction at mount, and a fixed-size root. It journals less data but touches far more code. The block journal needs no change to `klib::dsk` at all. |
| Atomic rename or shadow copies on plain RedSea | Needs a directory block to be written atomically, which the device contract does not promise, and a rename across two directory blocks cannot be made atomic without a log. |
| FAT32 or a new copy-on-write file system | A second file system port or a new one, with new host tools. No durability advantage over the journal for the AD8 workload. |
| The journal inside the RedSea partition (a hidden file or a reserved tail) | HolyC code can reach every block of a mounted drive through `BlkWrite` and could overwrite it. A separate partition lies outside every drive's bound (`klib::dsk::Bound`), so no file function reaches it. |

## Device assumptions

The journal assumes only what the block contract promises ([P7-Block-Readiness.md](P7-Block-Readiness.md), "Errors"):

1. A write that completed and was followed by a successful flush is on the media.
2. Writes between two flushes may reach the media in any order, or not at all.
3. No write is atomic, not even one block: a write cut off can leave any mix of old and new bytes.
4. A failed write or flush leaves what reached the media unknown.

## On-disk format

All integers are little-endian. CRC-32 is `klib::gpt::crc32`, the GPT's. The journal partition's type GUID is `813610AB-182B-41A9-A0BA-9D3018503091`, generated for this project. Block numbers are absolute on the disk, like RedSea's cluster numbers. At most the first 16,384 blocks (8 MiB, `MAX_BLKS`) of the partition are used.

| Block | Content |
|---|---|
| `start` | The header: all zero when no transaction is committed |
| `start + 1` to `start + d` | `d = ceil(n / 64)` descriptor blocks: the home block of each data block as a `u64`, strictly ascending, zero after the last |
| `start + d + 1` to `start + d + n` | The `n` data blocks, in the order of their homes |

The header of a committed transaction:

| Offset | Width | Field |
|---|---|---|
| 0 | 8 | Magic `TOSJRNL1` |
| 8 | 8 | `start`, the journal's first block |
| 16 | 8 | `len`, the journal blocks in use |
| 24 | 8 | `n`, the number of data blocks |
| 32 | 4 | CRC-32 of the descriptor and data blocks |
| 36 to 39 | | Zero |
| 40 | 8 | First block of the drive's window (`home.0`) |
| 48 | 8 | Block past the drive's window (`home.1`) |
| 56 | 8 | The volume's id: RedSea's `unique_id` (`CRedSeaBoot`, `Kernel/KernelA.HH:2335`), bytes 40 to 47 of the drive's first block. A transaction that rewrites that block, a format, sets the id the following headers carry once it is home. Its own header carries the old id; recovery also accepts the new id its payload's boot block holds, because a cut can leave that block home already |
| 64 to 507 | | Zero |
| 508 | 4 | CRC-32 of bytes 0 to 507 |

A transaction holds at most `capacity(len)` data blocks, the largest `n` with `n + ceil(n / 64) <= len - 1`: 16,131 blocks for the full 8 MiB.

## Commit protocol

`Journal::commit` writes one transaction:

1. The descriptor and data blocks to `start + 1`. **Flush.**
2. The header. **Flush.** This is the commit point: once this flush has succeeded, the transaction is durable.
3. Each run of consecutive home blocks in one write. **Flush.**
4. A zero header. **Flush.**

Step 4 matters: a valid header always means "not yet fully at home", so the next transaction's step 1, which overwrites the journal's data, can never meet a header that still names it. Four flushes per operation is the cost; operations are serialized, so there is no group commit.

A failure anywhere in a commit, a device error or no memory, leaves its outcome unknown: the header may already be durable. The journal then refuses every further `write` and `commit` with `Failed`, because a new payload written under a valid header could be torn by the next cut. Only a new `Journal::open`, at the next mount, replays or discards that commit.

## Recovery

`Journal::open` runs before the drive is mounted. It checks before it writes anything:

* The journal must lie outside the drive and hold at least one data block.
* The header is read. A header whose magic or own CRC does not match is a commit that never completed: nothing is replayed. That covers the all-zero header and a torn header write.
* A header with a matching CRC must name this journal's `start` and `len`, the drive's window and the volume's id, have zero padding and `1 <= n <= capacity(len)`. Otherwise the result is `Corrupt("header")`. The window and id bind a committed transaction to the volume it was written for: a header left from an earlier file system on the same partitions, with another `unique_id`, never replays over a new one.
* The descriptor and data blocks are read and must match the header's payload CRC (`Corrupt("payload")`). Each home block must lie inside the drive and the list must be strictly ascending (`Corrupt("home block")`), with zero bytes after it (`Corrupt("descriptor")`).
* Only then are the blocks written home, flushed, and the header cleared and flushed, exactly as steps 3 and 4 of a commit. A crash during recovery leaves the header valid, so the next mount replays again; replaying is idempotent.

On `Corrupt`, nothing was written. A committed header must name the journal's current `len`, so a journal partition resized, or a build with another `MAX_BLKS`, refuses to replay a transaction left by the old size. The journal writes its descriptors, its data and each run of home blocks in requests of at most 64 KiB (`CHUNK`, 128 blocks), below every driver's transfer limit. Recovery reads the payload in one request of up to 8 MiB; the drivers split reads. Recovery reads at most `1 + d + n` blocks and writes at most `n + 1`, with two flushes.

Two rules keep a stale committed header from replaying old blocks over newer ones, which the id alone cannot catch when the same volume was written in between:

* The installer clears the journal's first block when it formats the drive.
* Nothing writes a journaled drive except through its journal. Every kernel from I59 on replays before it mounts the drive and sends all of the drive's writes through the journal, in both profiles. Kernels from before I59, host tools such as `mkimage.py`, and the original never write a journaled drive while a header is committed; the kernel integration (second part of #42) enforces this for the kernel's own paths.

A format that a cut tears in the drive's boot block leaves a block `blk::drives` does not recognise as RedSea, so `attach` finds no RedSea drive beside the journal, mounts nothing writable and does not replay. No kernel path formats drive C today, so this is not reachable yet; a future format command must keep the boot block intact or replay first.

If opening the journal fails, the kernel logs the error and leaves the drive unmounted. A later boot retries recovery. The kernel takes `start`, `len` and the window from `blk::drives`, which checks every partition against the device's real size before the journal sees it, and the id from the drive's RedSea boot block.

## Guarantees

| After a crash | The drive holds |
|---|---|
| Before the flush of step 2 was submitted | The state before the transaction |
| While the step 2 flush was in flight | The state before or the state after, never a mix |
| After the step 2 flush completed | The state after, once the next mount has replayed it |
| During a recovery | The state after, at the following mount |

A transaction larger than its capacity is committed in parts as the blocks arrive (`Journal::write` commits a full transaction before it holds another block), each part atomic. A crash between parts leaves the state after one of the parts, which can be a partly written operation, as on the original.

## Kernel integration

[Conditional file changes](AD7-Services.md#conditional-file-changes) compare the expected state before reserving journal space or staging a change. The same disk lock covers comparison and commit. A stale request leaves nothing to replay. A matching request uses the existing batch preflight and recovery rules.

* **Partition.** `blk::drives` reports a GPT partition of the journal type as `Fs::Journal`; it is never mounted. The installer ([P7-Install.md](P7-Install.md)) puts a 16,384-block journal partition after the data partition and clears its first block.
* **Mount.** Before `gpt_drvs_add` mounts the drives of an NVMe or AHCI disk, `journal::attach` looks for a journal partition. With exactly one RedSea drive beside it, `Journal::open` replays the journal and the device is registered as journaled; the log says `journal: partition <i> at <lba> for drive at <lba>, replayed <n> blocks`. A read-only disk with a journal, including NVMe namespace 2, must have an all-zero journal header. The kernel refuses a pending or indeterminate transaction without issuing replay writes. If the journal cannot be checked or replayed, or the data drive cannot be identified unambiguously, the kernel leaves the RedSea drives unmounted. On primary NVMe namespace 1 and AHCI, a disk without a journal partition retains write-through behavior. Each write is flushed separately without transaction atomicity. [NVMe namespace 2](AD17-SDK.md) is always read-only.
* **Writes.** All hardware I/O of `klib::dsk` goes through `ramdisk::hardware_io`. For a journaled device, a write is held by the journal instead of reaching the disk, a read is patched with the held blocks, and a flush does nothing. HolyC buffers are copied with `MemCpy`, never through a Rust slice.
* **Commit.** Every disk function HolyC code calls runs inside `api::dsk::d`, under the disk lock with interrupts off. At its end, before the lock is released, `journal::commit` commits what it wrote, so one call of `FileWrite`, `Del`, `CopySingle`, `DirMk`, `FBlkWrite`, `BlkWrite` and the like is one transaction. A call that throws half way commits what it wrote before the throw, as the original leaves it on disk. A failed commit throws `'BlkDev'`, makes the device read-only for the boot (`ramdisk::read_only`) and drops the journal if the header was never attempted. Once the header may be durable, the failed journal stays registered and rejects reads as well as writes until successful recovery. This prevents access to partially applied home blocks. Other devices continue to commit normally. `BlkDevDel`, which runs outside `d`, commits what the journal still holds before it drops it. With two journaled devices, each is committed even when the other fails.
* **Fault injection.** A debug kernel built with `KERNEL_JOURNAL_FAULT=data`, `commit` or `home` stops QEMU through the debug-exit port at the first commit of the boot: after the journal data is flushed, after the commit header is flushed, or after the first run of home blocks is written and flushed. It logs `journal: fault <point> stops the machine` first. `KERNEL_JOURNAL_FAULT=io` instead fails the first commit's first write request as a device error would, before anything reaches the disk, logs `journal: fault io fails a write`, and lets the machine run on with the drive read-only; `test_ad7_services.py` uses it (#235). The AD12 screenshot scenario uses `shot-read` to fail the first read of an empty reserved transaction and `shot-home` to interrupt the screen image after the first chunk reaches home. On the next boot `shot-replay` fails the first replay write. Release builds ignore the variable.

## Compatibility profile

Drive C's journal serves both profiles: modern applications write through the file service of [AD7-Services.md](AD7-Services.md), and the compatibility profile's HolyC code sees the same functions with the same results; the difference is only what a power cut leaves. The RAM disk B is not journaled and stays volatile (I32). The RedSea format, `redsea_extract.py` and `mkimage.py` are unchanged.

## Limitations

* An operation larger than the journal capacity (16,131 blocks, just under 8 MiB) is committed in parts, each atomic but not the whole: a crash between parts can leave a file deleted, partly written or with its old content, as on the original.
* Atomicity is per HolyC disk call. A HolyC function that makes several calls, such as `Move` (`Adam/ABlkDev/ADskA.HC:94`, a copy then a delete), is several transactions.
* Every write of drive C costs its journal copy and four flushes per call. There is no write-back cache or group commit.
* Held blocks live in the kernel heap until the call ends: at most 16,131 blocks of 520 bytes each (the block and its number), about 8.4 MiB, plus one 64 KiB chunk buffer and the descriptor blocks while a commit runs. Recovery holds the payload it read and the same blocks once more, about 17 MiB at most. Staging allocates with `try_reserve`, so running out of memory makes the drive read-only for the boot instead of stopping the kernel.
* A corrupt committed journal or a read-only disk that needs replay prevents a mount. There is no repair tool.
* Directory and data blocks carry no checksum of their own; silent media corruption outside the journal is not detected.
* One journaled disk per controller, NVMe and AHCI, each with exactly one RedSea drive.

## QEMU evidence

`py -I tools/scripts/test_durable.py` passed on 2026-12-11, writing 4 MiB versions of `Dur.TXT` (X1), under `-accel whpx`, QEMU 11.1.0 with its bundled OVMF, with debug kernels built with `KERNEL_NVME=qemu` or `KERNEL_AHCI=qemu` (and `KERNEL_JOURNAL_FAULT` for the cut runs), on the 256 MiB raw images `target/durable/disk.img` and, for AHCI, its copy `target/durable/ahci.img`. The journal partition is partition 2 at block 507,871; drive C starts at 264,192. Each boot writes `C:/Dur.TXT`, 3,000 bytes of one letter, through `FileWrite`; a commit of that call holds 8 blocks. Its runs, in order, were `20261210-060837-2416-0` to `20261210-061210-2416-0` under `target/runs/`, and it passed again after the rebase onto `47b7210` (runs `20261210-063827-2808-0` to `20261210-064200-2808-0`):

| Step | Result |
|---|---|
| Install onto a blank disk (NVMe) | `install: done`, `r=1` |
| First boot of the installed disk | `nvme: 1 of 3 partitions mounted`, `replayed 0 blocks`, `dur=none`, `wrote=A` |
| Cut `data`: after the journal data flush | Read `A`, then `journal: fault data stops the machine`; the host finds the journal header clear |
| Next boot | `replayed 0 blocks`, `dur=A`: the old version, nothing replayed |
| Cut `commit`: after the commit header flush | `journal: fault commit stops the machine`; the host finds a committed header |
| Next boot | `replayed 8196 blocks` (the 4 MiB file, 8,192 blocks, and its directory and free-map blocks), `dur=C`: the new version |
| Cut `home`: after the first home run is written and flushed | `journal: fault home stops the machine`; the host finds a committed header |
| Next boot | `replayed 8196 blocks`, `dur=D` |
| (host) `check_install.py check` | GPT with the three partitions, the journal header clear, `Dur.TXT` extracted as 4 MiB of `D` by `redsea_extract` |
| The copy on `ich9-ahci`, cut `commit` | `ahci: 1 of 3 partitions mounted`, read `D`, `journal: fault commit stops the machine`; the host finds a committed header |
| Next AHCI boot | `ahci: 1 of 3 partitions mounted`, the journal replayed, `dur=E` |

In the same gate run, `test_install.py` passed with the three-partition layout (the interrupted install and its recovery, the refusals, and two installed boots writing `C:/P7Persist.TXT` through the journal), and `test_nvme.py` and `test_ahci.py` passed on their own fixtures, which carry no journal partition.

These runs predate the AD19 layout ([AD19-Update.md](AD19-Update.md)). `test_durable.py` now installs onto 512 MiB images with six GPT partitions, so its boots of the installed disk and of its AHCI copy log `nvme: 1 of 6 partitions mounted` and `ahci: 1 of 6 partitions mounted` instead of `1 of 3`.

## Host tests

`cargo test -p klib --lib journal` runs them:

| Test | Shows |
|---|---|
| `capacity_fits` | The capacity formula is the largest `n` that fits, for every length up to 1,000, and is capped at `MAX_BLKS` |
| `commit_writes_home_and_clears` | Nothing reaches the disk before the commit; reads see held blocks; the commit writes home in three runs and clears the header, with the request count stated; writes outside the drive are refused |
| `full_transaction_commits_first` | A full transaction is committed before another block is held; rewriting a held block needs no room |
| `geometry` | A journal that overlaps the drive, is too small, or overflows is refused |
| `crash_points` | The fault-injection matrix below |
| `replay_counts_and_validates` | A committed journal is replayed; header fields resealed with a valid CRC give `Corrupt("header")`, flipped payload bytes give `Corrupt("payload")`, a damaged magic or header CRC counts as no commit; nothing is written in any of these cases |
| `bad_descriptors` | Descriptors with a valid payload CRC that name blocks outside the drive, out of order, or carry trailing bytes are refused, nothing written |
| `io_errors` | A failed read during recovery is reported; a failed flush during a commit keeps the blocks held |
| `failed_commit_poisons` | A device error at each request of a commit makes the journal refuse later writes and commits without touching the device; reopening replays or discards that commit |
| `chunked_transaction` | A transaction of 264 blocks goes to the journal and home in 64 KiB requests, with the request count stated, and replays correctly after a cut at its commit point |
| `format_moves_id` | After a committed format with a new `unique_id`, a later transaction cut after its commit point replays under the new id |
| `header_bound_to_volume` | A committed header opened with another window or volume id is `Corrupt("header")`, nothing written |

`crash_points` uses a simulated disk on which writes stay volatile until a flush. A transaction of 73 blocks in three home runs (two descriptor blocks) is cut off before each of its requests in turn. For each cut, every subset of the unflushed writes is applied, and the last of each subset is also torn halfway into its first block, after its first block and before its last block. Recovery then runs on each resulting disk. Each disk is opened with the id its boot block holds at that point, as the kernel does; the transaction replaces the boot block, so cuts during its home writes leave the new id. A cut before the commit flush was submitted must leave the old state, a cut after it completed the new state, and a cut with only the header unflushed either. For every resulting disk whose recovery replays, the recovery itself is cut off before each of its requests, with the same subsets and tears, and the next recovery must give the new state. Removing the flush after the journal data, or the one before the header is cleared, makes this test fail.
