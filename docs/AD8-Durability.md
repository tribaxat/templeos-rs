# AD8: durable writes and crash recovery on drive C

Status: issue [#42](https://github.com/AMisljenovic/templeos-rs/issues/42) (`AD8-storage`). The journal format, the commit protocol and recovery are implemented in `klib::journal` with host tests. Kernel integration, the installer's journal partition and the QEMU crash runs follow in the next change of #42; until then no disk carries a journal and drive C behaves as [P7-Install.md](P7-Install.md) describes. Decision I59 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choice.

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

On `Corrupt`, nothing was written. A committed header must name the journal's current `len`, so a journal partition resized, or a build with another `MAX_BLKS`, refuses to replay a transaction left by the old size. The journal sends its data and each home run as one request of up to 8 MiB; the caller's I/O function must split requests larger than its device takes. Recovery reads at most `1 + d + n` blocks and writes at most `n + 1`, with two flushes.

Two rules keep a stale committed header from replaying old blocks over newer ones, which the id alone cannot catch when the same volume was written in between:

* The installer clears the journal's first block when it formats the drive.
* Nothing writes a journaled drive except through its journal. Every kernel from I59 on replays before it mounts the drive and sends all of the drive's writes through the journal, in both profiles. Kernels from before I59, host tools such as `mkimage.py`, and the original never write a journaled drive while a header is committed; the kernel integration (second part of #42) enforces this for the kernel's own paths.

What the kernel does with each result, in the second part of #42: `Corrupt` and `Geometry` mount the drive read-only, with the reason in the log, and repair nothing; `Io` mounts it read-only and the next mount replays again. The kernel takes `start`, `len` and the window from `blk::drives`, which checks every partition against the device's real size before the journal sees it, and the id from the drive's RedSea boot block.

## Guarantees

| After a crash | The drive holds |
|---|---|
| Before the flush of step 2 was submitted | The state before the transaction |
| While the step 2 flush was in flight | The state before or the state after, never a mix |
| After the step 2 flush completed | The state after, once the next mount has replayed it |
| During a recovery | The state after, at the following mount |

A transaction larger than its capacity is committed in parts as the blocks arrive (`Journal::write` commits a full transaction before it holds another block), each part atomic. A crash between parts leaves the state after one of the parts, which can be a partly written operation, as on the original.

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
| `format_moves_id` | After a committed format with a new `unique_id`, a later transaction cut after its commit point replays under the new id |
| `header_bound_to_volume` | A committed header opened with another window or volume id is `Corrupt("header")`, nothing written |

`crash_points` uses a simulated disk on which writes stay volatile until a flush. A transaction of 73 blocks in three home runs (two descriptor blocks) is cut off before each of its requests in turn. For each cut, every subset of the unflushed writes is applied, and the last of each subset is also torn halfway into its first block, after its first block and before its last block. Recovery then runs on each resulting disk. Each disk is opened with the id its boot block holds at that point, as the kernel does; the transaction replaces the boot block, so cuts during its home writes leave the new id. A cut before the commit flush was submitted must leave the old state, a cut after it completed the new state, and a cut with only the header unflushed either. For every resulting disk whose recovery replays, the recovery itself is cut off before each of its requests, with the same subsets and tears, and the next recovery must give the new state. Removing the flush after the journal data, or the one before the header is cleared, makes this test fail.
