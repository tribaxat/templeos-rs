# AD19: recoverable system updates

Status: designed in step U1 of [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md) ([issue #305](https://github.com/AMisljenovic/templeos-rs/issues/305)). U2 ([#307](https://github.com/AMisljenovic/templeos-rs/issues/307)) is implemented: `klib::update` holds the slot header, the record and the manifest, the installer writes the disk layout below with slot A and the record, and `check_install.py` reads and writes it. U3 ([#308](https://github.com/AMisljenovic/templeos-rs/issues/308)) is implemented: `klib::update` holds the layout check, the decision table and the selector's procedure with the record and slot writers under cut tests, and `select/` is the selector, which boots slot A of a U2 disk from a test run's ESP (`test_ad19_select.py`). U4 ([#309](https://github.com/AMisljenovic/templeos-rs/issues/309)) is implemented: the selector hands the slot's image and the profile to the kernel, the kernel confirms a compatibility-profile trial, and the installer writes the selector as the ESP's `BOOTX64.EFI`, so installed disks boot through it (`test_install.py`). U5 ([#310](https://github.com/AMisljenovic/templeos-rs/issues/310)) is implemented: calls 37 and 38 stage, activate and confirm a candidate for the supervisor (`kernel/src/update.rs` on `klib::update::Stage`), `update_sign.py` makes the key and signs candidates, and `test_ad19_stage.py` stages, activates and confirms one through the selector. U6 ([#311](https://github.com/AMisljenovic/templeos-rs/issues/311)) is implemented: `test_ad19_update.py` runs every fixture below, the candidate travelling over plain TCP from `update_server.py`, and an unknown `KERNEL_UPDATE_FAULT` fails a debug build. U7 ([#312](https://github.com/AMisljenovic/templeos-rs/issues/312)) is implemented: the menu has its `c` key and `test_ad19_menu.py` drives it by injected keys. With it AD19 is done. It records the details of the layout the user chose in D20 (section 10 of [RustPort-Plan.md](RustPort-Plan.md)); decision I85 there summarises it. Steps U2 to U7 implement it in the order of "Steps" below. This layout replaced the one of I52 ([P7-Install.md](P7-Install.md)) with U4; disks installed before it are installed again.

D20 fixes the frame: a boot selector that is the permanent `\EFI\BOOT\BOOTX64.EFI` and also the recovery entry, two system slots A and B as raw GPT partitions, a boot-state record stored twice in a partition of its own with a try counter, and drive C with its journal unchanged. D21 adds that SHA-256 comes from the RustCrypto `sha2` crate. This document settles the rest. The requirement list AD19-R01 to R20 of the closed preparation pull request #126 was read; where this design meets one of them, the text says so, and where it does not, "Limits" says so.

The user accepted three consequences of this design on 2026-12-11: the update signature is checked only in the supervisor, the compatibility profile shares the slots, and there is no watchdog. "Limits" states each with what follows from it.

## Safety

Every testing rule stands. All installs, updates, cuts and boots happen in QEMU against image files under `target/`; nothing writes a physical disk, a physical partition or the host's EFI partition. The installer admits only QEMU's NVMe model in a `KERNEL_NVME=qemu` build (I43, I52), and so do the kernel's slot and state writes, which go through the same drivers. Every test boot uses a copy of an image, so a broken candidate costs one file.

The selector follows decision 16 of `AGENTS.md` with the same variable. It writes only when it was built with `KERNEL_NVME=qemu`, and then only to a disk that passes two checks:

* The disk's GPT has exactly the layout below.
* The disk's device path ends in a PCI node and an NVMe namespace node, and the PCI I/O protocol of that PCI device reads vendor 1b36, device 0010 (QEMU's NVMe model).

Even then the selector writes only whole blocks inside the boot-state partition, from its first block up to slot A, as a second layer behind these checks (`klib::update::within`, #340). A selector built without the variable, or one facing any other disk, never writes. It boots the active slot if that slot verifies, and otherwise opens the menu. It spends no try, starts no trial, makes no rollback and writes no record.

## Disk layout

Every number is a 512-byte block. `N` is the disk's last block.

| Blocks | Partition | Type GUID | Name |
|---|---|---|---|
| 0 | Protective MBR | | |
| 1 to 33 | Primary GPT header and entry array | | |
| 2,048 to 264,191 | EFI system partition, 128 MiB, FAT32 | `C12A7328-F81F-11D2-BA4B-00A0C93EC93B` | "EFI system" |
| 264,192 to 266,239 | Boot state, 1 MiB | `796DED8A-B292-4525-B162-04BE53B61E77` | "Boot state" |
| 266,240 to 528,383 | Slot A, 128 MiB | `A16E0605-937C-4B20-B068-321C9FDB4BBC` | "System A" |
| 528,384 to 790,527 | Slot B, 128 MiB | `A16E0605-937C-4B20-B068-321C9FDB4BBC` | "System B" |
| 790,528 to N - 16,417 | Data (drive C), RedSea | `E124AEDC-6858-4106-96D9-5DB68FAFDB4C` | "TempleOS" |
| N - 16,416 to N - 33 | Journal of drive C, 8 MiB | `813610AB-182B-41A9-A0BA-9D3018503091` | "Journal" |
| N - 32 to N | Backup entry array and header | | |

The two new type GUIDs are random version-4 GUIDs generated for this project. The entry array lists the partitions in this order. Slot A is the slot partition with the lower first block; the selector, the kernel and `check_install.py` all require exactly one boot-state partition, exactly two slot partitions, and every partition at the blocks above except the data partition's end, which follows the disk size.

The disk must have at least `790,528 + 32,768 (DATA_MIN) + 16,384 + 33` = 839,713 blocks (about 410 MiB). The test disks grow from 256 MiB to 512 MiB; a 512 MiB disk leaves drive C 241,631 blocks (about 118 MiB).

Every partition except the journal starts on a 1 MiB boundary; the journal follows the disk's end, as under I52. Drive C keeps its type, its RedSea format and its journal, so `blk::drives`, `journal::attach` and `gpt_drvs_add` find it as before; they report the two new types as partitions that are never mounted, as they do for the journal. No drive's bound (`klib::dsk::Bound`) covers a slot or the state partition, so no file function and no HolyC `BlkWrite` of a drive reaches them.

**The ESP.** It keeps the 128 MiB FAT32 format of `klib::install::Esp`, written once by the installer and never by the kernel or the selector. Since U4 it holds `\EFI\BOOT\BOOTX64.EFI`, the selector, and, when the install source had them, `\PROFILE.TXT`, the boot profile (I54), from the source's `\EFI\TOS\PROFILE.TXT` (the kernel lets `C:/Modern/Profile.TXT`, which nothing in Eve writes since #775, replace it unless the menu forced a profile: [I135](AD12-Shell.md#power-menu-gui20)), and the desktop's fonts as `\FONTS\SANS.TTF` and `\FONTS\MONO.TTF` (I89). It no longer holds the kernel or `TEMPLEOS.IMG`. The fonts stay on the ESP: the kernel's device is the ESP (see "Hand-over to the kernel"), so it reads them there as before, and an update does not change them. The size stays 128 MiB, the size U2 and U3 needed for the old content, and FAT32 needs at least 65,525 clusters anyway.

## Slot format

A slot holds one system: a kernel and the RAM disk image it boots with. Offsets are blocks from the slot's first block.

| Blocks | Content |
|---|---|
| 0 | Header |
| 1 to 7 | Zero |
| 8 to 15 | Manifest, at most 4,096 bytes, zero after its end |
| 16 | Signature over the manifest, DER, at most 72 bytes, zero after its end |
| 17 to 2,047 | Zero |
| 2,048 to 32,767 | Kernel, a PE32+ UEFI image, at most 15 MiB |
| 32,768 to 262,143 | RAM disk image (drive B), at most 112 MiB |

The header, all integers little-endian:

| Offset | Width | Field |
|---|---|---|
| 0 | 8 | Magic `TOSSLOT1` |
| 8 | 4 | Format version, 1 |
| 12 | 4 | Zero |
| 16 | 8 | Stamp: a random 64-bit value (RDRAND) chosen for this write of the slot, never zero |
| 24 | 4 | Manifest length in bytes |
| 28 | 4 | Signature length in bytes; 0 for the slot the installer writes |
| 32 | 8 | Kernel length in bytes, at least 1 |
| 40 | 8 | Image length in bytes, at least 1 |
| 48 | 32 | SHA-256 of the manifest bytes |
| 80 | 32 | SHA-256 of the kernel bytes |
| 112 | 32 | SHA-256 of the image bytes |
| 144 to 507 | | Zero |
| 508 | 4 | CRC-32 of bytes 0 to 507 (`klib::gpt::crc32`) |

A slot **verifies** when the magic, version, CRC and zero fields hold, every length is within its region, and the three SHA-256 digests match the bytes read from the slot. Verification reads the whole slot through the device every time; nothing is cached across calls. SHA-256 is the RustCrypto `sha2` crate (D21) in `klib`, the kernel and the selector alike.

A slot is **vouched** when it verifies and its header's stamp equals the stamp the boot-state record holds for it. Only a vouched slot is booted as active, as a trial or as a fallback (see "Decision table").

**Write order.** The device assumptions are those of [AD8-Durability.md](AD8-Durability.md): only a completed write followed by a successful flush is durable, writes between flushes land in any order or not at all, and no write is atomic. A slot is written so that it verifies only once every byte is durable:

1. The header block is written as zeros. **Flush.** From here the slot does not verify.
2. The manifest, the signature, the kernel and the image, in requests of at most 64 KiB. **Flush.**
3. The whole body is read back and its digests are compared with the manifest's. A mismatch stops here; the slot stays without a header.
4. The header. **Flush.**
5. The header is read back and the slot is verified once more.

Only the blocks of the four parts are written in step 2. The blocks between them keep whatever they held, since verification reads only the parts. `klib::update::Stage` follows this order in pieces: `begin` is step 1, `data` writes the kernel and image bytes as they arrive, `body` writes the manifest and the signature and does steps 2 and 3, and `seal` does steps 4 and 5. `klib::update::write_slot` and the staging call use it, so `crash_points` cuts the staging call's own writer.

A cut before the flush of step 4 completes leaves a zero or torn header: its magic or CRC fails, so the slot does not verify. The header is submitted only after the flush of step 2 completed, so a header with a valid CRC never describes a body that was not durable. The digests also catch a body damaged after the write. The stamp ties the slot's present content to the boot-state record: rewriting a slot always changes its stamp.

## Boot-state record

The boot-state partition holds two copies of a 512-byte record: copy 0 at block 0 and copy 1 at block 8. The copies are 4 KiB apart, so a device with 4 KiB physical sectors behind 512-byte logical blocks cannot tear both with one write. The rest of the partition is zero and unused.

| Offset | Width | Field |
|---|---|---|
| 0 | 8 | Magic `TOSBOOT1` |
| 8 | 8 | Sequence number, at least 1 |
| 16 | 1 | Active slot: 0 for A, 1 for B. The slot booted when there is no trial |
| 17 | 1 | Trial slot: 0 for A, 1 for B, 0xFF for none. Never the active slot |
| 18 | 1 | Tries left for the trial, 0 to 2; 0 when there is no trial |
| 19 | 1 | Confirmed slots: bit 0 for A, bit 1 for B. The active slot's bit is always set |
| 20 | 1 | Failed slot of the last rollback: 0, 1, or 0xFF for none |
| 21 | 1 | Reason of that rollback: 0 none, 1 the trial did not verify, 2 its tries were used up |
| 22 to 23 | | Zero |
| 24 | 8 | Stamp of slot A that this record vouches for, 0 for none |
| 32 | 8 | Stamp of slot B, 0 for none |
| 40 | 8 | Stamp of the failed slot at its rollback |
| 48 to 507 | | Zero |
| 508 | 4 | CRC-32 of bytes 0 to 507 |

A slot counts as confirmed or as the trial only while its header's stamp equals the record's stamp for it. A slot rewritten behind the record's back is therefore never booted as confirmed.

**Which copy wins.** A copy is valid when its magic and CRC hold, its fields are in range, its padding is zero and the rules of the table above hold. The winner is the valid copy with the higher sequence number; with equal numbers, copy 0. When neither copy is valid there is no record.

**Writing.** A new record carries the winner's sequence number plus one and is written over the copy that is **not** the winner, then flushed. The winning copy is never written while a write is in flight. Following the reasoning of `klib::journal`'s header (a record is either whole, with a matching CRC, or ignored):

| Cut | Copy being written | Winner at the next read |
|---|---|---|
| Before the write reaches the media | Old content | The old record |
| Torn: any mix of old and new bytes | CRC fails, or it still holds its older content | The old record |
| Written but not flushed, then lost | Older content | The old record |
| Written and flushed | The new record, higher sequence number | The new record |

So every cut leaves the old record or the new one, never a mixture. A record whose sequence number is `u64::MAX` is terminal: no number lies above it, so nothing writes the record again, and the selector treats the disk as it treats one it may not write. A reader reads both copies before every write, so the selector and the kernel always write over the loser of the current state. When neither copy is valid, the next write goes to copy 0 with a sequence number one above the highest sequence number of any copy whose CRC holds, or 1 when none does. The installer writes copy 0 with sequence number 1 (active A, A confirmed, A's stamp, no trial) and writes copy 1 as zeros (see "Installer").

A record write that fails (a device error on the write or its flush) leaves the record old or new, as a cut does. The writer then treats the change as not made: the selector boots as if the record were unchanged, and never starts a trial whose try it could not record (see "Decision table").

## The selector

The selector is a second small UEFI program on the approved `uefi` crate and `sha2` (D21), with its rules in `klib` (U3). It never changes after the install, so it is also the recovery entry: it depends on nothing in a slot, on neither profile and on no agent or desktop code.

**Finding the disk.** Installed, the selector is started from the ESP of the disk it manages. It takes its loaded image's device path, strips the hard-drive and file nodes, opens the block I/O of the whole disk that remains, and reads the GPT with `klib::gpt`. If the layout is not exactly the one above, it prints why and opens the menu without writing anything.

**Test mode.** A selector built with `KERNEL_NVME=qemu` that finds its own disk without the layout (in a test run its own disk is the runner's `fat:rw` ESP) looks at every other block I/O handle that is a whole disk with 512-byte blocks, in handle order. It takes the first whose GPT has exactly the layout and which passes the QEMU NVMe check of "Safety". Before the search it calls `ConnectController`, recursively, on every handle, because OVMF connects only the devices in QEMU's boot order and the test disk has no boot index; this happens only in such a build and only when its own disk lacks the layout, and it writes nothing. A release build never searches. In a test run, `run_kernel.py` with its `selector` option puts the selector at `\EFI\BOOT\BOOTX64.EFI` of the run's ESP. It gives that drive `bootindex=0` and the NVMe disk none, so OVMF starts the selector from the run's ESP. No `startup.nsh` is used. The kernel the selector starts and its image come from the slot; the kernel reads `\Test.HC` from that ESP, and `\PROFILE.TXT` there is the profile the selector hands over.

It writes its log to the firmware console, which OVMF also sends to the serial port, as lines that start with `select: `. The rules are `klib::update::select`: it reads both record copies, verifies only the slots the table's rows ask for, at most once each, and writes each record a row asks for before it boots. The selector's block I/O refuses every write and flush unless both checks of "Safety" passed in a `KERNEL_NVME=qemu` build, so the read-only rule does not rest on the decision code alone.

**The menu key.** The selector prints `select: any key opens the menu` and reads the console for two seconds. Any keystroke in that time, including one typed before the selector started and still buffered, opens the menu. Without one it decides by the table below.

**Decision table.** `W` is the winning record. "Vouched" is defined under "Slot format": the slot verifies and its stamp equals `W`'s stamp for it.

| State | Action |
|---|---|
| No record | Boot A if it verifies, else B if it verifies, else the menu. Before booting, write copy 0 as "Writing" says, naming the booted slot as active and confirmed with its stamp |
| `W` has a trial `T` with tries left, and `T` is vouched | Write `W` with one try fewer. **Flush.** Then boot `T` as a trial. If that write fails, boot the active slot instead, by the rows for no trial, without writing |
| `W` has a trial `T` with tries left, and `T` is not vouched | Write: no trial, failed slot `T`, reason 1. Then continue with the rows for no trial |
| `W` has a trial `T` with no tries left | Write: no trial, `T` not confirmed, failed slot `T`, reason 2. Then continue with the rows for no trial |
| No trial; the active slot is vouched | Boot it |
| No trial; the active slot is not vouched; the other slot is confirmed and vouched | Write: the other slot active. Boot it |
| No slot can be booted | The menu, with the reason; nothing is booted |

A failed write in the rollback rows is not retried. The selector goes on to the rows for no trial with `W` as it was, so the next boot meets the same state and decides again. Only the trial row needs its write to succeed before it boots.

The try is spent before the trial starts, so a trial that halts, faults or resets has used its try whatever happens after. A trial gets two tries: one power cut during an otherwise good trial does not cost the update. A trial that halts needs a reset to return to the selector; on QEMU the test harness stops it at a deadline and starts the machine again. After two such boots the selector returns to the active slot without a key (R08). There is no watchdog: on a machine, a hang waits for the user to switch it off.

**The menu.** Text only, on the firmware console, so it also reaches the serial port as `select: menu: ` lines. It lists each slot with its letter, its state in the record (active, trial with its tries left, confirmed, failed, not confirmed), the `version` line of its manifest and whether it verifies (it verifies both slots each time it lists them), then the keys. Keys:

| Key | Action |
|---|---|
| `a`, `b` | Boot that slot, if it is confirmed and vouched; it becomes the active slot, the trial is dropped. Anything else prints why (with no valid record, that the record is missing) and stays in the menu. A slot whose start fails returns its memory to the firmware, so the menu can try again, and the record the key wrote is written again as it was before the key, so an unattended boot does not pick the failed slot (#416). A write that failed at its flush may still have landed, so after any attempted write the selector reads both copies and writes the old record back unless it still wins (`klib::update::restore`); a write-back that landed without its flush wins with a newer sequence number and is flushed, not written again (#432). A failed write-back is retried once from a fresh read. The menu logs that the record `was written back`, `is unchanged` or `was not written back` (#421) |
| `c`, `e` | Boot the active slot once as Adam (`c`, `compatibility`, only in a `KERNEL_ADAM=dev` selector, #775) or Eve (`e`, `modern`). The slot must verify and be confirmed and vouched. Neither key writes the record or `\PROFILE.TXT`, so a pending trial keeps all its tries. |
| `r` | Restart the machine |

The menu never boots a slot that is not vouched or that was never confirmed. It does not mount drive C or copy data (part of R11 is left out; see "Limits").

## Hand-over to the kernel

Direct kernel boots read the image and profile from the boot volume. Installed and live selectors pass both in memory. The installed path works as follows.

1. The selector reads the slot's kernel and image into `LOADER_DATA` pages, the memory type the kernel's own `load` uses for files, and verifies them in memory, so the bytes it boots are the bytes it hashed.
2. It reads `\PROFILE.TXT` of its own volume, at most 64 bytes, if present. A file that cannot be read or is longer refuses the boot, which returns to the menu with that reason. For `c` or `e`, the selector skips this read and passes `compatibility` or `modern` respectively with the forced flag set.
3. It fills one `LOADER_DATA` page with the hand-over record and installs it as a UEFI configuration table under the GUID `569448F7-E676-403A-A54D-E05DA42AB57C`.
4. It starts the kernel with `LoadImage` from the buffer and `StartImage`. The device path it passes is its own loaded image's device path, which names the ESP it was started from, with its file node replaced by `\EFI\TOS\SLOTA.EFI` or `\EFI\TOS\SLOTB.EFI`. No such file exists. The firmware resolves the device part to the ESP's simple file system, so the kernel's loaded image gets the ESP as its device handle and `boot::get_image_file_system` opens the ESP. In a test run that is the runner's ESP, so the kernel finds `\Test.HC` and the files of every test there. EDK2 resolves a `LoadImage` from a buffer in this way. U3 checked it on OVMF: after `LoadImage` the selector compares the child's `LoadedImage` device handle with its own and logs that it is the selector's ESP.

The hand-over record:

| Offset | Width | Field |
|---|---|---|
| 0 | 8 | Magic `TOSHAND1` |
| 8 | 4 | Version, 1 |
| 12 | 4 | Bit 0 marks a trial, bit 1 a forced profile and bit 2 a confirmed live install |
| 16 | 8 | Address of the image |
| 24 | 8 | Length of the image |
| 32 | 1 | Booted slot, 0 or 1, or 255 for a live boot |
| 33 to 39 | | Zero |
| 40 | 8 | Stamp of the booted slot |
| 48 | 8 | Sequence number of the record the selector wrote last |
| 56 | 4 | Length of the profile text, 0 to 64 |
| 60 | 4 | Zero |
| 64 | 64 | Profile text |
| 128 | 16 | Disk GUID of the GPT the selector read |

On the AD28 medium the selector tries its own installed layout first, then checks for `EFI/TOS/KERNEL.EFI` and `TEMPLEOS.IMG` before searching for a test disk. Both files must be nonempty and fit their slot bounds. The live hand-over uses slot 255, zero stamp, sequence and GUID, and exactly `compatibility` or `modern`. Only a confirmed Install may set flag bit 2, with `modern` (live Eve with the installer); a `KERNEL_ADAM=dev` selector also offers Try Adam with `compatibility`. Other flags must be clear. The kernel checks that the image also avoids the installer buffers. It excludes this hand-over from slot updates.

`collect_and_exit` looks for this table before anything else (`klib::update::Handover`). When it is there, the image and the profile come from it. `Test.HC`, `Display.TXT` and the fonts are still read from the kernel's volume, the ESP. The installed ESP holds no `Test.HC` or `Display.TXT`, and a test run's ESP holds what the test put there. When the ESP lacks `Display.TXT`, an installed modern QEMU kernel can read [the display request on C](AD11-Display.md#installed-request) before exiting boot services. The kernel copies the record into a page of its own, checks the magic, the version, the flags, the zero fields, the lengths (an image of 1 byte to 112 MiB that does not wrap, a profile of at most 64 bytes with zeros after it, a nonzero stamp for installed slots), and after `ExitBootServices` that the record and the image each lie inside one `LOADER_DATA` descriptor of the final memory map and that the image overlaps none of the kernel's own `LOADER_DATA` (its loaded image, its copy of the record, the low page, `Test.HC`, the fonts, the display's back buffer and the memory map), which can share a descriptor with the selector's pages; a record that fails these checks halts the boot with the reason, since the selector wrote it. When the table is absent, the kernel reads its files from its volume as before, so every runner boot from a FAT directory is unchanged. An installed slot is never an install source. The kernel finds the boot-state partition on the NVMe disk whose GPT disk GUID equals the record's and which has exactly the layout; AHCI disks are not searched, since the confirmation is a write and only QEMU's NVMe model is ever written (D16). Its writes there are confined to the boot-state partition.

**Confirmation.** The kernel writes the confirmation only on a trial boot. It reads both record copies first, and writes only if the winner still names the booted slot as the trial with the booted stamp. The new record makes the slot active and confirmed and drops the trial; the previous slot stays confirmed, so a manual rollback to it remains possible (R09). When the kernel confirms:

* **Compatibility profile:** once `StartOS.HC` has run without an exception (`main.rs`, `start_os`), before `Adam serves`. A boot that runs `Test.HC` instead of `StartOS.HC` never confirms. The kernel logs `update: slot B confirmed, record sequence N` or why not (`kernel/src/update.rs`).
* **Modern profile:** when the supervisor calls `boot_slot(CONFIRM)` (call 38), which it does once its desktop is ready. A supervisor that never confirms never keeps an update: the trial runs out of tries and the selector returns to the previous slot.

A boot without the hand-over table, and a non-trial boot, never write the boot-state partition.

## The candidate and its manifest

A candidate is built on the host or by a build service, never in the guest. It is a kernel, a RAM disk image, a manifest and a signature. A candidate whose release kernel is to boot the modern profile needs an image built with `mkimage.py --session`, which adds `/Modern/Session.ELF`; without it the modern profile refuses ([AD12-Shell.md](AD12-Shell.md)) and the trial is never confirmed.

The manifest is LF-terminated lines in this fixed order, ASCII, at most 4,096 bytes, like `Build.MAN` of AD14 (I80):

```
templeos-update 1
version <1 to 64 printable bytes>
abi 1
kernel <size> <sha256, 64 lowercase hex digits>
image <size> <sha256>
source <40 hex digits of the source revision>
```

The manifest the installer writes into slot A has `version installed`, the sizes and digests of what it copied, and `source` of 40 zeros, since a running system does not know its source revision.

`klib::update` parses it strictly: an unknown, missing, repeated or reordered line, a size out of its region, an upper-case or short digest, or a byte after the last line is refused. `abi` is the system-call table version of [AD6-Process-Contract.md](AD6-Process-Contract.md); a candidate with another value is refused, because the installed applications on drive C are built for that table.

**Signature and key.** The signature is ECDSA P-256 over the exact manifest bytes, DER, checked with `tls::verify_p256`, the verifier AD14 already uses (I80); no crate is added. The `tls` crate is never a dependency of the kernel, so the check runs in the supervisor, the one process that may call the staging call. The supervisor passes the very bytes it checked to the call in memory, not through a file, so there is no window between the check and the stage in which a process could swap them (the window I80 leaves for `app_install`). The kernel then binds those bytes to what it writes by the digests.

The signing key is the user's. `update_sign.py init` (U5) makes a P-256 key pair on the development host, by default in `.templeos-update` of the user's profile directory (`update.key`, and `update.pub`, the public key as the 130 hex digits of an uncompressed point); it refuses a directory inside the repository other than under `target/` and never replaces a key. The private key stays there, outside the repository and outside every image, and `update_sign.py sign <kernel> <image> <version> <out>` writes `<out>.MAN` and `<out>.SIG` there. The public key is compiled into the supervisor's update code, which lives in the RAM disk image of a slot. Changing the key therefore takes a candidate signed with the old key. The tests make a throwaway key per run, as `build_server.py` does. The bytes travel over a plain TCP connection from a host fixture (`update_server.py`, U6): the transport is not trusted, the signature and digests are.

## The two calls

Both are supervisor only. Any other process, confined or not, gets `E_RIGHTS` before anything is read or written (the Settings image reads one line per slot through [call 56](AD12-Settings.md#updates) instead); this satisfies AD16's "New calls" (boot-image activation is named there). They append to version 1 of the call table as 37 and 38; 36 is offered to #301 (X1) and 40 is a reserved probe. Neither exists in the compatibility profile, whose HolyC code runs in ring 0 and is trusted as before.

Without a hand-over table, or on a disk without exactly the layout above, both return `E_NOENT` and touch nothing.

### 37 `update_stage(op, ptr, len)`

Writes a candidate into the slot that is not running, in the order of "Slot format".

| `op` | Meaning |
|---|---|
| 0 `BEGIN` | `ptr` holds the manifest length (`u32`), the signature length (`u32`), the manifest and the signature. The kernel parses the manifest and checks the sizes before it writes anything. Then it writes the zero header of the target slot and flushes (step 1). That one write and one flush are all `BEGIN` writes. The record is not written: once the header is zero the slot is no longer vouched, and its next header carries a new stamp, so the record's old confirmation of that slot can never apply again. This is the retirement of the previous version (R09) |
| 1 `DATA` | The next at most 64 KiB of the kernel bytes followed by the image bytes, in order. The kernel writes them and hashes them as they pass |
| 2 `END` | The byte count must equal the manifest's; flush, read back, compare digests, write the header, read back (steps 2 to 5). Returns 0 when the slot verifies |
| 3 `ABORT` | Ends the staging; the slot stays without a header |

`BEGIN` and `DATA` copy in at most 8 + 4,096 + 72 bytes and 64 KiB; `END` and `ABORT` read nothing. The manifest and the signature are written by `END`, before its first flush, so `BEGIN`'s zero header stays its only write. `BEGIN` checks the record after the manifest: the running slot must be the record's active slot with the booted stamp and no trial may be pending.

Refusals, all with nothing written unless the row says so: `E_INVAL` for an unknown op, an op out of order, `BEGIN` lengths that do not add up to `len`, a manifest that does not parse or a different `abi`; `E_LIMIT` for a size over its region, a manifest over 4,096 bytes, a signature over 72 bytes or a `DATA` over 64 KiB; `E_INVAL` for a `DATA` with more bytes than the manifest names (the staging stays open); `E_EXIST` while a trial is pending or the running slot is not the active, confirmed one (one update at a time, R18); `E_INVAL` at `END` for a count or digest mismatch, which leaves the slot without a header and ends the staging; `E_IO` for a device error, which leaves the slot without a header, the record old or new, and ends the staging. A staging left open when the supervisor ends is aborted. The running slot is never the target, and the kernel's writes reach only whole blocks of the target slot's partition and the boot-state partition (`nvme::update_io`). A new header's stamp comes from RDRAND (the time stamp counter without it) and is never zero or the record's stamp for that slot.

### 38 `boot_slot(op, slot, ptr, cap)`

| `op` | Meaning |
|---|---|
| 0 `STATUS` | Copies a fixed status block of 680 bytes to `ptr` (`E_LIMIT` when `cap` is smaller): the winning record and, for each slot, whether its header is valid, its stamp and its manifest's `version` line. Returns its length |
| 1 `ACTIVATE` | `slot` becomes the trial with two tries. The kernel verifies the whole slot again immediately before the switch (R06). The switch is one record write: it sets the slot's stamp to the stamp just verified and clears the slot's confirmed bit |
| 2 `CONFIRM` | Confirms the running trial, as "Confirmation" above |

`ACTIVATE` is refused with `E_INVAL` for the running slot or a slot that does not verify, and with `E_EXIST` while a trial is pending or a staging is open. The record then vouches for the stamp the kernel just verified. Activating the other slot when it is the previous confirmed version is the manual rollback (R12): it follows the same trial rules. `CONFIRM` is `E_INVAL` when this boot is not a trial or the record no longer names it, and `E_IO` when the record cannot be written or is terminal. Activation does not reboot; the supervisor asks the user and reboots. Any other `op` is `E_INVAL`.

The status block (`klib::update::status`):

| Offset | Width | Field |
|---|---|---|
| 0 | 512 | The winning record's block as on disk |
| 512 | 1 | The booted slot, 0 or 1 |
| 513 | 1 | 1 when this boot is a trial |
| 514 to 519 | | Zero |
| 520, 600 | 80 | Slot A, slot B: 1 byte 1 when the header is valid, 1 byte the version's length (0 when the manifest does not parse), 6 zero bytes, the header's stamp (8), the version (64, zero after its end) |

**Fault points.** A debug kernel built with `KERNEL_UPDATE_FAULT` logs `update: fault point <name>, halting` and halts at that point. A debug build with any other value fails, as one with an unknown `KERNEL_NVME_FAULT` does; release builds ignore the variable whatever its value. `halt` halts a boot the selector started, right after the hand-over is taken; `slot` halts `END` after the body's flush, before the header; `state` and `state-flushed` halt `ACTIVATE` before its record write and after its flush; `confirm` and `confirm-flushed` do the same for `CONFIRM` and the compatibility confirmation. U6's fixtures use them.

## What rollback does not restore

A rollback, automatic or manual, returns the kernel and the RAM disk image of the other slot, and nothing else:

* Drive C: projects, checkpoints, the files of the file service and everything the candidate wrote there while it ran. Installed applications under `C:/Modern/Apps/` and their versions are AD18's (#63); a rollback does not return them.
* Settings that live on drive C, and `\PROFILE.TXT` on the ESP, which no update changes.
* The boot-state record itself, which only moves forward, and firmware variables, which nothing here writes.
* The selector: it is never updated, so it never rolls back (R13 has no operation to protect).
* What was written to drive B while the candidate ran: it is the RAM disk and is lost at every power-off anyway (I32).

Version 1 allows no migration of drive C: the candidate's kernel must read drive C as the active one does, and the manifest has no migration field (R16). The compatibility profile is not a separate image: it boots from whichever slot is active, so an update replaces it together with the modern system, and a rollback returns both (a consequence of D20 that differs from R14). The menu can boot either profile once from the active slot.

## Tests

### Host tests (U2, U3)

`klib::update` holds the slot header, the record, the manifest parser, the digest through `sha2` (D21), and the decision function of the table above, all pure. A simulated disk on which writes stay volatile until a flush, as in `klib::journal`'s `crash_points`, cuts the slot write, every record write of the selector, staging, activation and confirmation before each request, applies every subset of the unflushed writes with tears in the last, and runs the next decision on each result. It must give the old or the new state for every cut, never boot a slot that is not vouched, and never lose the last confirmed slot. Removing the flush after the body or after a record write must make it fail. The slot digests are checked against Python's `hashlib` on a fixed slot.

The cut test is `klib::update`'s `crash_points`, with `decision_table`, `failed_write_never_starts_a_trial`, `no_write_without_permission` and `layout_check` beside it. Without the flush after the body, or after a record write, `crash_points` fails.

### `test_ad19_select.py` (U3)

The selector is `\EFI\BOOT\BOOTX64.EFI` of the run's ESP (`run_kernel.run(selector=True)`), the U2 disk is QEMU's NVMe without a boot index. It boots slot A of a freshly installed disk, which writes nothing; boots a disk with both record copies zeroed and writes copy 0; writes nothing to a disk with another layout (slot B's entry given the data type) or when built without `KERNEL_NVME`; and verifies a full slot (a 15 MiB kernel and a 112 MiB image), logging the time.

### `test_ad19_stage.py` (U5)

A throwaway key under `target/ad19stage/key` signs a candidate: the run's kernel and a RAM disk image that holds only `/Modern` with the supervisor fixture `tools/fixtures/ad19/sup.rs`, version `u5-candidate`. A compatibility boot installs a 512 MiB disk whose slot A image holds the tree, the fixture and the candidate's four files under `/Cand`; a compatibility boot through the selector copies them to drive C's `C:/Modern/Files/`. Then three modern boots through the selector: on A the fixture checks the refusals (`E_INVAL`, `E_LIMIT`), the signature with `tls::verify_p256` (a changed manifest byte fails), an aborted staging, a staging with one changed image byte (`E_INVAL` at `END`, no header, `ACTIVATE` refused), a whole staging and the activation (`E_EXIST` for a second one and for a staging during the trial); on B as a trial the candidate gets `E_EXIST` for staging and activation and confirms; on B again it runs as the active slot, A and B confirmed. `check_install.py record` reads the record after the first and last. The confined probe's `E_RIGHTS` for both calls is `test_ad16_policy.py`'s.

### `test_ad19_update.py` (U6)

Each fixture starts from a copy of one installed 512 MiB image whose drive C holds the project file `C:/Modern/Files/u/Keep.TXT`, and boots it through the selector in the modern profile with the AD19 supervisor fixture. A good candidate differs from the installed system by a marker its supervisor logs. Every fixture also requires that `Keep.TXT` keeps its SHA-256, that the slot that was confirmed before the fixture still verifies unless the fixture overwrote it, and that the kernel never halts except where the fixture makes it. `check_install.py` reads the slots and the record on the host after each fixture.

| Fixture | Steps | Oracle |
|---|---|---|
| Good update | Stage B, activate, reboot, confirm, reboot | Second boot: the selector boots B as a trial with one try left; the marker; `CONFIRM` returns 0. Third boot: B active and confirmed, A still confirmed; `STATUS` shows both |
| Bad manifest | `BEGIN` with an unknown line, a reordered line, an image size over 112 MiB, a short digest and another `abi` | `E_INVAL` or `E_LIMIT`; the slot B region and the boot-state partition keep their SHA-256 |
| Wrong signature | A manifest signed by another key; then a correctly signed manifest whose image bytes differ by one byte | The supervisor refuses the first before `BEGIN`; the second ends in `E_INVAL` at `END`, B has no header, `ACTIVATE` of B is `E_INVAL`, the next boot runs A |
| Candidate halts at boot | A candidate whose kernel is built with `KERNEL_UPDATE_FAULT=halt` (debug only), activated | Boots 2 and 3 run B and halt (the harness stops each at its deadline); boot 4 runs A without a key; the record names B failed with reason 2; `STATUS` reports it |
| Cut during the slot write | `KERNEL_UPDATE_FAULT=slot` stops after the body flush, before the header; and, on the host, one byte of B's image flipped after a complete stage and activation | First: the next boot runs A, B does not verify, a second stage succeeds. Second: the selector refuses the trial with reason 1 and runs A |
| Cut during the state write | `KERNEL_UPDATE_FAULT=state` stops before the activation's record write, and after its flush; and, on the host, the newer record copy torn halfway | Before: A, no trial. After: B as a trial. Torn: the older copy wins |
| Cut during the confirmation | `KERNEL_UPDATE_FAULT=confirm` stops before the confirmation write, and after its flush | Before: the next boot is B's second trial, which confirms. After: B active and confirmed |
| Refusals | A confined probe and an unconfined non-supervisor call 37 and 38; a staging during a trial | `E_RIGHTS`; `E_EXIST`; nothing written |

**Where the fault kernels run.** The `KERNEL_UPDATE_FAULT` points act in the kernel that makes the write.
* `slot`, `state` and `state-flushed` cut writes of the running kernel (staging and activation). Their fixtures write the fault kernel into slot A with `check_install.py write-slot` and the record's stamp of A with `write-record`, which is the state an install from a source medium built with the variable leaves, without one install per point. The slot fixture then writes the normal kernel back for its second stage.
* `confirm`, `confirm-flushed` and `halt` act in the candidate: the candidate's kernel is built with them, signed, and written into B as a trial with two tries, the state an activation leaves (the good fixture covers the staging itself). After the `confirm` cut, B's kernel is replaced on the host by the signed normal one (the record's stamp of B follows), so B's second trial can confirm.
* Host-made states (a flipped byte, a torn record copy, zeroed headers or records) are written with `check_install.py`'s writer (U2).

QEMU writes the image file through the host's cache, so a stop between a write and its flush does not lose the write; the QEMU cuts therefore stop at flush boundaries, and torn and lost writes are the host tests' job and the host-made fixtures'.

**The run.** `py -I tools/scripts/test_ad19_update.py` (U6) builds the six fault kernels and the network kernel (`KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https`), two throwaway keys and the candidates under `target/ad19update/`, starts `update_server.py` on a loopback port and installs `base.img`. The two compatibility boots of the set-up run a kernel without `KERNEL_NET` and no NIC, since the install boot of a network kernel stalls after its lease; the network kernel then goes into slot A on the host with a manifest of version `installed`. Every later boot has QEMU's user network (`restrict=off`), and the supervisor fixture asks the server for its plan (`good`, `stage`, `badman`, `wrongsig`, `activate-refused`, `check`) and the candidate's files; the kernel's one TCP connection and its 4 s TIME-WAIT make each request wait for the last. Each copy of an image is synced on the host before its boot: QEMU's first flush of a freshly copied 512 MiB file can take seconds, and the kernel gives a flush two waits of 10 s before it takes the controller offline (I99). Beyond the table, the slot fixture stages B again, flips one byte of its image on the host and calls `ACTIVATE`, which the R06 verification refuses with `E_INVAL` and no record write (#340, U5-6). The non-supervisor probe is image 1 of slot A's `Run.TXT`, spawned unconfined by the supervisor in the `badman` boot, so that fixture's unchanged hashes also cover its refusals.

Evidence: on 2026-12-11, on `3b6920e2` with this change, `py -I tools/scripts/test_ad19_update.py` passed under `-accel whpx -cpu host` in about 8 minutes (cached builds): 24 boots (the install, the `Keep.TXT` boot and 22 fixture boots), seven of them halting at their fault point and nowhere else, 46 requests to the server. The good update ended with B active and A and B confirmed; the halting candidate left B failed with reason 2 after two halted boots; the flipped byte, reason 1; the `state` cut left A with no trial and `state-flushed` B the trial with two tries, which confirmed; the torn copy gave the older one; the `confirm` cut left B the trial with one try, whose second trial confirmed, and `confirm-flushed` B active and confirmed. `Keep.TXT` kept its SHA-256 after every fixture. With U7 (#312) the run also requires one try left on the good update's first trial boot, the boot-state partition unchanged by the refused `ACTIVATE` of the damaged slot, `Keep.TXT` after the `state` and `confirm` sub-fixtures and exactly 46 requests without an error; it passed so on 2026-12-11 on `34e9733f` (23 boots after the install).

### Recovery menu (U7)

`py -I tools/scripts/test_ad19_menu.py` (U7) normally runs the selector as `test_ad19_select.py` does, from the run's ESP with the disk as QEMU's NVMe, and types with QEMU's `sendkey` (`run_kernel.run` with `ready=('select', 0)`, whose wait byte holds each key until its log line): one key after `select: any key opens the menu`, and the menu's key after the menu's key line. The set-up installs a 512 MiB disk and, on the host, writes slot B with the same kernel and image under a manifest of version `u7-menu`, and a record with A active and A and B confirmed, so B is the confirmed previous slot. The `c` and `e` fixtures instead boot fresh installations from NVMe alone, with the AD11 windows fixture in both slots and B pending with two tries. They compare the installed FAT profile bytes and the boot-state partition hash before and after each override.

| Fixture | Steps | Oracle |
|---|---|---|
| `b` | A key, then `b` | The menu lists `slot A active, version installed, verifies` and `slot B confirmed, version u7-menu, verifies`; the selector starts B (not as a trial) and its kernel runs `Test.HC`; the record has B active, no trial, A and B confirmed |
| `c` | Save `modern`, select Adam, then reboot unattended | Adam reaches `Adam serves` on A. The next boot starts Eve on trial B with one try left. |
| `e` | Save `compatibility`, select Eve, then reboot unattended | Eve reaches `ready windows` on A. The next boot starts Adam on trial B and confirms it. |
| No slot | Both slot headers zeroed on the host; no key, then `a` | `menu: no slot can be booted`; `a` is refused (`slot A cannot be booted`); no slot is started and the image keeps its SHA-256 |
| Unvouched | The record's stamp of A changed to 1 on the host; a key, then `c` | `slot A is not confirmed and vouched`; no slot is started and the image keeps its SHA-256 |
| Bad kernel | Slot B holds bytes that are not an EFI image under a matching manifest, confirmed and vouched; a key, then `b`, then `r`; then a boot without a key | `b` fails in `LoadImage` with `the firmware does not load the kernel`, the selector gives back its three page allocations and writes the record back with A active; the next boot runs A |
| Start fails | Slot B holds a minimal EFI application that returns `EFI_LOAD_ERROR`, confirmed and vouched; a key, then `b`, then `a` | `b` loads B, `StartImage` fails with `the kernel did not start`, the pages and the record go back as for the bad kernel, and `a` boots A from the same menu |
| No record | Both record copies zeroed on the host; no key | The selector boots A and writes copy 0: sequence 1, A active and confirmed, no trial |

A failed `StartImage` of a kernel that ran and returned an error (the start-fails fixture) has already unloaded it, so the selector's `UnloadImage` after it is refused and ignored. The case in which that `UnloadImage` frees an image, a start the firmware refuses (a Secure Boot violation), runs in no gate: the test firmware has no Secure Boot.

The test saves the slot menu, the no-slot screen and both one-boot confirmations as `menu.ppm`, `none.ppm`, `Adam.ppm` and `Eve.ppm` under `target/ad19menu/`. The [gallery](screenshots/README.md) records the visible choices.

Evidence: on 2026-12-11, on `1d0fe874` with this change, `py -I tools/scripts/test_ad19_menu.py` passed under `-accel whpx -cpu host` in about 6 minutes with the builds: the install and five boots through the selector, every key typed on the first attempt. `b` left record sequence 3 with B active and A and B confirmed; `c` started A with the 13-byte profile `compatibility` while B stayed the trial with two tries, and the next boot started B as a trial (sequence 4, one try left); the zeroed headers gave the menu and no boot; the zeroed records gave A and copy 0 with sequence 1. With the unvouched fixture (#340) it passed on 2026-12-11 on `cab297a0` (run before its rebase, same code): `c` with the record's stamp of A changed was refused with `slot A is not confirmed and vouched`, and the image kept its SHA-256. With the badkernel fixture (#408) it passed on 2026-12-11. Slot B held bytes that are not an EFI image, under a matching manifest. `b` failed in LoadImage with `the firmware does not load the kernel` and logged `gave back 3 of 3 page allocations`. The menu returned, and `a` then booted A. With the record written back and the start-fails fixture (#416) it passed on 2026-12-11 under `-accel whpx -cpu host`: after the bad kernel the record went from sequence 3 (A active) through 4 (B active) to 5 (A active again), and the next boot without a key started A; the minimal application was loaded, `StartImage` failed with `the kernel did not start`, the pages and the record went back and `a` booted A.

### Install tests (U2, U4)

`check_install.py check` learns the new layout: the six partitions in order with their types and blocks, the ESP (U2 and U3: `BOOTX64.EFI` the kernel and `TEMPLEOS.IMG` as today; from U4: `BOOTX64.EFI` byte-identical to the built selector, no `TEMPLEOS.IMG`, `PROFILE.TXT` when one was installed), slot A verifying with its kernel byte-identical to the run's kernel and its image the size of the boot volume's, slot B without a header, copy 0 of the record valid with active A and copy 1 zero, RedSea at block 790,528 and the journal header clear. New subcommands `slots` and `record` print the slot headers, manifests and both record copies, and verify a signature when given the public key; the U6 fixtures use them. A writer, `write-slot <img> <a|b> <kernel> <image> [manifest signature]` and `write-record <img> <copy> <field=value ...>`, makes slot and record states on the host for U4, U6 and U7: a trial set up for the confirmation boot, a torn or zeroed copy, a damaged slot. Its own Python reads and writes both formats independently of `klib`, and refuses any path outside `target/`.

`test_install.py` keeps its steps with 512 MiB disks; the too-small refusal uses a 256 MiB disk, below the new minimum. From U4 the installed boots go through the selector (`select: ` lines in the log), and the oracle compares the run's selector with the ESP's `BOOTX64.EFI` and the run's kernel with slot A's kernel. `run_kernel.py` puts the built selector at `\EFI\TOS\SELECT.EFI` of the run's ESP for install runs, and `\EFI\TOS\PROFILE.TXT` when a test asks for an installed profile. The tests that install a disk only to get drive C move to 512 MiB disks and the new partition indices, and still boot from the run's ESP, without the selector. These are `test_durable.py`, `test_ad7_services.py`, `test_ad8_install.py`, `test_ad9_shell.py`, `test_ad10_files.py`, `test_ad10_text.py`, `test_ad12_shell.py`, `test_ad12_editor.py`, `test_ad12_terminal.py`, `test_ad14_model.py`, `test_ad14_bridge.py`, `test_ad15_agent.py` and `test_ad16_policy.py`. Each that asserts the log line `nvme: 1 of 3 partitions mounted` asserts `nvme: 1 of 6 partitions mounted` instead, as `test_install.py` does (its lines 120 and 162 today).

## Installer

`NVMeInstall()` keeps its checks, its blank-disk rule, its one attempt per boot and its order, extended:

1. Slot B's header block as zeros, then record copy 1 as zeros and slot A's header block as zeros. The blank check reads only LBA 0, so a reused disk can hold an old slot header that would verify or an old record copy with a higher sequence number; these writes come first so that neither survives. Then the ESP, record copy 0 with sequence number 1, slot A's body (the running kernel, drive B, and an unsigned manifest with `version installed`), the data partition and the cleared journal block. **Flush.**
2. Slot A's header. **Flush.**
3. The backup GPT, the primary GPT. **Flush.**
4. The protective MBR. **Flush.**

Slot B is left blank. On the live source the installer copies `EFI/TOS/KERNEL.EFI` into slot A and `EFI/BOOT/BOOTX64.EFI` onto the installed ESP. Direct kernel boots use `EFI/BOOT/BOOTX64.EFI` and `EFI/TOS/SELECT.EFI` respectively. Both files are required before a write. For direct boots the source’s `\EFI\TOS\PROFILE.TXT`, when present, must parse as a profile (`klib::profile`) and becomes the ESP's `\PROFILE.TXT`. A live install writes the selected default instead. Try Eve can read the live source without the Adam confirmation flag.

## Steps

U2 onwards change the kernel's boot or installer files, so each holds the kernel gates and none runs beside #301 (X1) or X2. They run in this order:

| Step | Scope | Leaves on `main` |
|---|---|---|
| U2 (#307) | `klib::update` formats (header, record, manifest) with digests from `sha2` (D21) and host tests; `install.rs` writes the new layout with the old ESP content and clears stale slot headers and record copy 1 first; `check_install.py` reads and writes it | Installed disks with slots and a record; the kernel still boots from the ESP; `test_install.py` and the drive C tests green on 512 MiB disks |
| U3 (#308) | The selector program and the decision function with the cut tests | The selector boots slot A of a U2 disk from a run's ESP; the kernel it starts still reads `TEMPLEOS.IMG` from the ESP |
| U4 (#309) | The hand-over table in `boot.rs`; the kernel's record write and confirmation; the installer writes the selector as `BOOTX64.EFI` | Installed disks boot through the selector; `test_install.py` checks it; P7-Install.md and I52 are replaced by this layout |
| U5 (#310) | Calls 37 and 38, the manifest check, `update_sign.py` | The supervisor can stage, activate and confirm |
| U6 (#311) | `test_ad19_update.py`, `update_server.py` and the fault builds | Every fixture above |
| U7 (#312) | The menu's `c` key and `test_ad19_menu.py` | The menu fixtures above |

## Limits

* QEMU only, as every disk feature (D16). The selector writes only in a `KERNEL_NVME=qemu` build and only to QEMU's NVMe model.
* **No watchdog (accepted by the user).** A hang during a trial needs a reset to return to the selector. On QEMU the harness resets at a deadline. On a machine the user must switch it off, so R08's deadline (B02 of #126) is not met by the system itself.
* The selector is never updated; a defect in it needs a reinstall.
* The decision table judges a slot by its digests and stamps only. When the firmware refuses to start the kernel of a vouched slot the table chose without a key, the selector opens the menu and writes nothing more; it does not fall back to the other slot. A trial has spent its try before it starts, so a trial that does not start rolls back after two boots as one that halts does. An active slot was confirmed by a boot of the same bytes, so it fails to start only if the firmware changed. Only the menu's `a` and `b` write the record back after a failed start (#416).
* The hand-over is trusted as far as everything before `ExitBootServices` is: the firmware, the selector and any other UEFI program that runs before the kernel could forge it. There is no Secure Boot, so the kernel's checks of the table catch a defect, not an attacker that runs before it.
* **The signature is checked only in the supervisor (accepted by the user).** The kernel and the selector do not check it, because the `tls` crate stays out of the kernel. So code running as the supervisor can stage and activate an unsigned image, as it can install an unchecked application today. The selector checks only the digests, which protect against damage, not against a hostile supervisor.
* **The compatibility profile shares the slots (accepted by the user; follows from D20).** It is not a separate image. An update replaces it together with the modern system, and a rollback returns both. A candidate that breaks the compatibility profile but confirms in the modern one is kept. This differs from R14.
* After a fresh install, slot B is empty until the first update is staged. Until then a damaged slot A leaves only the menu, which cannot boot anything.
* `abi` must equal the running call-table version, so an update can never deliver a kernel with a new table version; that needs a reinstall. Appending calls within version 1 is unaffected.
* No drive C migration in version 1 (R16).
* R02 in part: the manifest names the version, the ABI, the source revision and each part's size and digest. It has no toolchain identity and no local-or-remote build field.
* R05 in part: the kernel admits only the supervisor. A confirmation by the user that names the version and digest is the supervisor's duty; the kernel does not check it.
* R07 in part: confirmation means the compatibility desktop started, or the modern supervisor called `CONFIRM`. No separate check of the drive C mount is defined.
* R10, R11 and R13 in part: the selector is the recovery entry and is reached by a key, not by a firmware boot entry of its own. Its functions are those of "The menu". It is never updated, so R13 has no operation.
* R17: failed builds are the host's concern. A candidate exists only once a manifest is signed, and the kernel cannot tell a failed build from any other bad candidate. No disposable VM for validating a build is provided, though the requirement asks for one where available. The failed-build case is the U6 "Wrong signature" fixture: a candidate that is not signed by the user's key is refused before `BEGIN`, and one whose bytes differ from its signed manifest ends in `E_INVAL` at `END`.
* R18 in part: one update at a time is enforced. Free space needs no check, because the slots have a fixed size.
* R19: there are no named statuses beyond the record's fields and `STATUS`. The last rollback's slot and reason survive, but staging results do not.
* A slot holds at most a 15 MiB kernel and a 112 MiB RAM disk image.
* Verification hashes the whole slot at every boot. U3 measured it under WHPX with the debug selector (`sha2` built at `opt-level` 2): a full slot of 133,169,399 bytes, a 15 MiB kernel and a 112 MiB image, verified and decided in 628 ms, and a freshly installed slot A of about 57 MiB in 291 ms.
