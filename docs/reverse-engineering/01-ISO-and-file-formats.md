# ISO and file formats

Eve's [application manifest](../AD8-Install.md#the-manifest) has an optional icon hint (GUI34). The raw artwork is compiled into the modern desktop. Neither format is part of the original ISO.

Eve's [ChatGPT registration file](../AD34-Subscription-Paths.md#registration-and-session-lifetime)
stores account identifiers on drive C. The original ISO and AD15 work record
are unchanged.

The modern profile defines its own [versioned settings file](../AD12-Shell.md#settings-gui28) on drive C, which also keeps the [file type choices](../AD12-Shell.md#file-types-gui32). It is separate from the original ISO formats below.

Everything here is implemented in `tools/scripts/redsea_extract.py` (reader) and `tools/scripts/redsea_mkiso.py` (writer) and was checked by extracting the whole image and rebuilding it, except where a section says otherwise. The original TempleOS in QEMU mounts the writer's output, and the reader extracts files that TempleOS wrote to a RedSea hard-disk partition.

The Rust port's [raw GPT release image](../Commands.md#nvme-and-install) has its own format. Its EFI system partition holds the live selector at `EFI/BOOT/BOOTX64.EFI`, a separate `EFI/TOS/KERNEL.EFI` and the RedSea RAM disk `TEMPLEOS.IMG`. The [installed format](../AD19-Update.md#disk-layout) puts the kernel and RAM disk in slots.

## The ISO image

`TempleOS_v5-03.ISO` is 17,346,560 bytes (8,470 sectors of 2,048 bytes). It is **not a usable ISO9660 file system**. It is a RedSea file system with just enough ISO9660 and El Torito structure to boot from a CD.

| Sector (2,048 B) | Content |
|---|---|
| 0-15 | System area, all zero |
| 16 | Primary volume descriptor (`CD001`, type 1). Volume ID empty. Publisher ID `TempleOS RedSea` at byte 314. Volume size in sectors at byte 80. The RedSea root block number is written over the first 8 bytes of the root record (byte 152), so the record has length 0 |
| 17 | El Torito boot record. Boot catalog pointer at byte 71 = sector 20 |
| 18 | Supplementary volume descriptor (type 2), a copy of sector 16 with the type changed |
| 19 | Descriptor set terminator (type 255) |
| 20 | Boot catalog. Validation entry with ID `TempleOS`; boot entry: bootable (0x88), no emulation, 4 sectors, load from sector 21 |
| 21 | CD boot loader (`Adam/Opt/Boot/BootDVD.HC`), real-mode code |
| 22 | RedSea boot block (512-byte block 88) |

Ordinary ISO tools show an empty disc because both root directory records have size 0. The source that writes this wrapper is `Adam/Opt/Boot/DskISORedSea.HC:48-117`.

TempleOS mounts a disc with `ISOInit` (`Kernel/BlkDev/DskCDDVD.HC:1-63`). It walks the descriptors from sector 16. A boot record adds 12 blocks to the drive offset. A supplementary descriptor ends the walk: if its publisher ID is `TempleOS RedSea`, the drive is RedSea with its boot block at block 76 plus that offset (88 when a boot record is present), and its size comes from the volume size field. A disc without a supplementary descriptor, or without a boot record, is not recognised as RedSea at block 88. The boot catalog is not read when mounting, so a data disc needs no boot loader.

## RedSea file system

Blocks are 512 bytes. Block numbers are absolute from the start of the image or disk, not relative to the partition (`Clus2Blk`, `Kernel/BlkDev/DskClus.HC:31`). A volume therefore cannot be moved to another offset without rewriting every block number in it.

### Boot block

At block 88 on this ISO. From `CRedSeaBoot` in `Kernel/KernelA.HH`:

| Offset | Size | Field | Value on this ISO |
|---|---|---|---|
| 0 | 3 | jump and nop | 00 00 00 |
| 3 | 1 | signature | 0x88 |
| 4 | 4 | reserved | 0 |
| 8 | 8 | `drv_offset` | 88 |
| 16 | 8 | `sects` | 33,792 |
| 24 | 8 | `root_clus` | 98 |
| 32 | 8 | `bitmap_sects` | 9 |
| 40 | 8 | `unique_id` | |
| 48 | 462 | boot code | |
| 510 | 2 | 0xAA55 | |

0x88 is also the MBR partition type for RedSea on a hard disk. `BlkDevAdd` (`Kernel/BlkDev/DskAddDev.HC:80-152`) also treats a partition with a FAT32 type (0x0B, 0x0C, 0x1B, 0x1C, 0x8B, 0x8C) as RedSea when byte 3 of its boot block is 0x88, and follows extended partitions (types 5 and 15). A drive formatted whole has the boot block at block 0 and no partition table.

The virtual-machine install (`Misc/OSInstall.HC`) splits the disk into two partitions of MBR type 0x0B and formats both as FAT32. `Fmt('D',,FALSE,FSt_REDSEA)` turns one into RedSea; the MBR type stays 0x0B and only the boot block signature changes.

### Bitmap

The free-block bitmap starts at `drv_offset+1` and is `bitmap_sects` blocks long, where `bitmap_sects` is `sects` divided by 4,096 and rounded up (`RedSeaFmt`, `Kernel/BlkDev/FileSysRedSea.HC:94-153`). A set bit means the block is in use. Bit 0 stands for block `drv_offset+bitmap_sects`, which is the last bitmap block itself; `RedSeaFmt` marks it used and puts the root directory in the next block. On this ISO the bitmap is blocks 89 to 97, bit 0 is block 97 and the root is block 98. Every bit is set on this ISO.

### Directory entry

64 bytes each:

| Offset | Size | Field |
|---|---|---|
| 0 | 2 | `attr` |
| 2 | 38 | `name`, NUL-terminated |
| 40 | 8 | `clus`: first block |
| 48 | 8 | `size` in bytes |
| 56 | 8 | `datetime` (`CDate`) |

Attribute bits seen: 0x10 directory, 0x100 deleted, 0x400 compressed, 0x800 contiguous. RedSea always allocates contiguously (`RedSeaFileWrite`, `Kernel/BlkDev/FileSysRedSea.HC:509-535`), so a file is `size` bytes starting at block `clus`. There is no allocation chain to follow. An empty file has `clus` -1. The compressed bit is set from the name, not the content: a name ending in `.Z` gets it (`FileAttr`, `Kernel/BlkDev/DskStrA.HC:238`).

`datetime` holds the day number in its high 32 bits and the fraction of the day, scaled to 2^32, in its low 32 bits. The day number is `year*365` plus leap days up to the previous year, plus the day of the year counted from 0 (`Kernel/KDate.HC:8-28`). The files on this ISO are dated day 737,017, which is 20 November 2017.

A name is at most 37 characters from the set in `char_bmp_filename` (`Kernel/StrA.HC:345`).

A directory is itself a contiguous file of entries, ended by an entry with an empty name. Entry 0 describes the directory itself and entry 1 is `..`, with the parent's block number and size 0. In the root, entry 0 is named `.` and `..` points at the root; in a subdirectory entry 0 carries the directory's own name. A new directory is sized for its entries plus three, rounded up to a block (`RedSeaMkDir`, `Kernel/BlkDev/FileSysRedSea.HC:602`). A directory that fills up is copied to a new, larger run of blocks. Writing a file marks the old entry deleted and may reuse a deleted slot. An extractor must skip the first two entries by position, not by name, or it recurses forever.

## `.Z` compression

Files whose names end in `.Z` are compressed (`Kernel/Compress.HC`). The file system layer expands them on read and compresses on write (`Kernel/BlkDev/DskFile.HC:66-91`). 644 of the 651 files on the ISO are compressed.

Header, 17 bytes (`CArcCompress`):

| Offset | Size | Field |
|---|---|---|
| 0 | 8 | `compressed_size`, header included |
| 8 | 8 | `expanded_size` |
| 16 | 1 | `compression_type`: 1 none, 2 seven-bit, 3 eight-bit |

Body: an LZW variant.

- Codes are read least-significant bit first from a little-endian bit stream.
- Code width starts at 9 bits (8 for seven-bit mode) and grows to a maximum of 12.
- The table has 4,096 entries. Entries 0-255 (0-127 in seven-bit mode) are literals.
- **When the table is full it is not reset.** The coder recycles entries one at a time: it advances a cursor and takes the next entry that no other entry uses as its prefix. Standard LZW decoders therefore fail on these files.
- A code equal to the entry about to be defined is the usual "KwKwK" case: output the previous string plus its first byte.

The Python port in `redsea_extract.py` (`expand`) follows `ArcExpandBuf` and `ArcEntryGet` line by line.

The ISO also carries a host-side tool for this format: `Downloads/Linux/TOSZ.CPP`.

## `TOSB` binary modules

The two ahead-of-time compiled modules are `0000Boot/0000Kernel.BIN.C` and `Compiler/Compiler.BIN`. Header (`CBinFile`, `Kernel/KernelA.HH:383-393`):

| Offset | Size | Field |
|---|---|---|
| 0 | 2 | short jump over the header (`EB 1E`) |
| 2 | 1 | `module_align_bits` |
| 3 | 1 | reserved |
| 4 | 4 | signature `TOSB` |
| 8 | 8 | `org` (0x7FFFFFFFFFFFFFFF means "not fixed") |
| 16 | 8 | `patch_table_offset` |
| 24 | 8 | `file_size` |

Code and data follow the header. The patch table follows the code and is a list of records: one type byte, a U32, then a NUL-terminated name. Type 0 ends the table. An `ABS_ADDR` record is followed by a list of U32 offsets, its count given by the U32.

Record types (`Kernel/KernelA.HH:404-427`):

| Type | Name | Meaning |
|---|---|---|
| 4-11 | `IET_REL_I8` ... `IET_IMM_I64` | Import: patch a relative or immediate field of 8, 16, 32 or 64 bits with the named symbol |
| 16, 17 | `IET_REL32_EXPORT`, `IET_IMM32_EXPORT` | Export a symbol |
| 20 | `IET_ABS_ADDR` | Offsets of 32-bit absolute addresses to rebase |
| 21-24 | code and data heap allocation | Mostly unused |
| 25 | `IET_MAIN` | Top-level code to run after loading |

Measured on the ISO:

| | Kernel | Compiler |
|---|---|---|
| File size | 189,760 | 193,792 |
| Align bits | 7 | 0 |
| Patch table offset | 0x299C0 | 0x2BBBF |
| Imports (type 8) | 19 | 801 |
| Imports (type 9) | 0 | 34 |
| Exports (type 16) | 931 | 287 |
| `ABS_ADDR` tables | 1 | 1 |
| `MAIN` | 0 | 1 |

The loader is `Load()` in `Kernel/KLoad.HC:67-238`; see [04-Compiler.md](04-Compiler.md).

## DolDoc files with binary data

Not exercised by the extractor; read from `Adam/DolDoc/DocFile.HC:12-26` (reader) and `:153-164` (writer).

Source (`.HC`) and document (`.DD`) files are text with `$...$` markup. A file can carry binary objects such as sprites after its text:

1. The text.
2. One NUL byte.
3. Zero or more records, each a 16-byte header (`U32 num, flags, size, use_cnt`) followed by `size` bytes.

The text refers to a record by number: `$SP,"",BI=n$` for a sprite, `$IB,"",BI=n$` to insert the bytes into compiled code. Any tool that treats these files as plain text must stop at the first NUL.

## Other file types on the ISO

| Extension | Count | Meaning |
|---|---|---|
| `.HC` | 500 | HolyC source |
| `.DD` | 110 | DolDoc document |
| `.IN` | 18 | Input script: HolyC that is fed to a task as if typed |
| `.HH` | 7 | HolyC header |
| `.PRJ` | 2 | AOT project file (`Kernel.PRJ`, `Compiler.PRJ`) |
| `.MAP` | 2 | Symbol map for an AOT module |
| `.DATA` | 2 | AutoComplete dictionary |
| `.BIN`, `.BIN.C` | 2 | `TOSB` modules. `.C` marks a file that must stay contiguous (inferred from the `C` attribute letter) |
| `.TXT`, `.GR`, `.CPP`, others | 8 | Bible text, a screen capture, Linux-side tools |
