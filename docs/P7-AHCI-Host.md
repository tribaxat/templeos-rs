# P7-ahci: command model and QEMU disk driver

The driver for [#23](https://github.com/AMisljenovic/templeos-rs/issues/23) is `kernel/src/ahci.rs`, using `klib::ahci`, the merged [block contract](P7-Block-Readiness.md), [PCI ownership](P7-PCI-Host.md) and [DMA reservation](P7-DMA-Integration.md). It discovers an emulated AHCI controller, resets it, identifies one SATA disk and mounts its GPT RedSea partitions through `klib::dsk::gpt_drvs_add`. When the disk has more RedSea partitions than free ATA letters from `C`, the ones that got a letter stay mounted and the rest are not mounted; the log reads `ahci: <n> of <m> partitions mounted`, as for NVMe ([AD17-SDK.md](AD17-SDK.md)). `<m>` counts every GPT partition that `klib::blk::drives` found, not only RedSea ones: on an installed AD19 disk it includes the ESP, both slots, the boot-state record and the journal, so the installed disk logs `1 of 6`. HolyC accesses that disk through the hardware callback as `BDT_ATA`; no HolyC layout or export changes.

## Admission and ownership

Live Adam boots skip AHCI attachment and startup even with `KERNEL_AHCI=qemu`. This includes confirmed Install, whose only possible target is a blank QEMU NVMe disk. Live Eve uses the modern profile, which does not start AHCI.

The explicit `KERNEL_AHCI=qemu` build admits only the QEMU ICH9 AHCI identity `8086:2922` with QEMU's default PCI subsystem `1af4:1100`, read from configuration space before any claim. `8086:2922` alone is also real ICH9 silicon, whose subsystem names the board vendor, so a real board is refused before any claim, reset or write. After IDENTIFY, the disk's model (words 27-46) must start with `QEMU HARDDISK`, or the disk is taken offline before anything is mounted or written. The default build refuses before claims, BAR probes or writes. PCI class/subclass/interface is `01/06/01`. BAR5 must be non-prefetchable 32-bit memory, and every implemented port bank must fit its checked extent. Up to eight matching controllers are inspected, choosing the first with a SATA disk; additional disks/controllers are not mounted. On `-M q35` the built-in controller carries the runner's ESP, so that disk would be chosen (and refused for lacking a GPT, after reads only); the acceptance therefore runs on `-M pc` with an added `ich9-ahci`. ATAPI and port multipliers are refused.

This development route assumes OVMF's synchronous disk requests have finished at ExitBootServices. It does not prove firmware takeover on physical hardware. It follows the accepted QEMU-only NVMe admission pattern. The device ID alone is not hardware safety evidence; physical hardware remains outside the admitted deployment profile.

`attach` claims/probes/maps before APs share page tables; `start` runs on Adam. A host reset completes before DMA structures are published. The port is selected using the completed firmware signature: after reset QEMU sets PxSIG to all ones until FIS reception begins. CLB and FB are installed with engines stopped, interrupts masked, and owned zero-filled DMA memory. After FRE/FR, the fresh SATA signature and task state are validated before ST/CR. QEMU's exact reset diagnostic TFD `0x130` (SEEK|WRERR with error=1) is allowed only for startup and IDENTIFY; subsequent command errors are failures.

Primary references: Intel [AHCI 1.3.1](https://www.intel.com/content/dam/www/public/us/en/documents/technical-specifications/serial-ata-ahci-spec-rev1-3-1.pdf), sections 2.1.11, 3.3, 4.2 and 10.3; [QEMU ahci.c](https://github.com/qemu/qemu/blob/master/hw/ide/ahci.c), `ahci_reset`, `ahci_reset_port`, `ahci_init_d2h` and `ahci_clear_cmd_issue`; [EDK2 Atapi.h](https://github.com/tianocore/edk2/blob/master/MdePkg/Include/IndustryStandard/Atapi.h), ATA IDENTIFY word layout. QEMU master source was inspected; installed QEMU acceptance validates the shipped model separately. The original `Kernel/BlkDev/DskATA.HC:355-369` uses legacy PIO with retries; this driver is not a port of that hardware path.

## DMA and transfer bounds

One port owns 33 pages: one metadata page plus a 128 KiB bounce buffer. `PortDma::pages` uses the merged `Owner::Ahci.cap()` dynamically. The retained `dma::Region` is checked against the computed layout; it supplies initialized, page-aligned physical backing below 4 GiB. The pure layout alone grants no runtime authority (PR143-F1). No allocation is ever released by this driver, including after errors or device deletion. Failed initialization drops its region into quarantine; an offline mounted device retains its region for the rest of the boot.

| Offset | Structure | Bytes | Alignment |
|---|---|---|---|
| 0 | 32 command headers | 1024 | 1024 |
| 1024 | Received FIS | 256 | 256 |
| 1280 | Slot-zero command table, one PRD | 144 | 128 |
| 4096 | Bounce buffer | 131072 | 4096 |

Only slot zero is active. The other headers remain zero. FIS-based switching and NCQ are not enabled. Host builders still support the generic 65536-sector command ceiling, 65535 PRDs and 4 MiB per PRD; they do not define the runtime allocation budget. PRDs have even nonzero lengths and word-aligned addresses; full extents and CAP.S64A limits are checked.

IDENTIFY requires a SATA disk supporting DMA, with LBA48 and FLUSH CACHE EXT both supported (word 83) and enabled (word 86), a valid checksum when word 255 carries the A5h signature, a nonzero bounded sector count and 512-byte logical sectors. Other geometries are refused without mounting. The all-ones 48-bit LBA is reserved; the host builder and identified capacity exclude it (PR75-F2 resolved).

Larger logical requests are validated in full with `Dev::check`, then split at the granted 128 KiB bounce budget. Both LBA and buffer offset advance for every chunk, including a final partial chunk. Success covers every requested byte; no remainder is discarded. On an error the request fails, completed earlier chunks remain completed, the failed chunk is indeterminate and later chunks are not submitted. No request-wide atomicity is promised. User buffers never become DMA addresses.

Command headers/tables are published before PxCI using volatile writes and a release compiler fence. Completion consumes CI/TFD/PxIS, an acquire fence, then PRDBC; a short transfer is an error. Cache coherence uses the same x86/QEMU write-back snooping assumption as NVMe. Physical-hardware coherence remains #31.

## Waits, failures and compatibility

Every controller/command wait has a one-second HPET deadline, a one-million-identical-clock-read watchdog and a ten-million-poll ceiling. Like the merged NVMe driver, AHCI does not yield inside the existing interrupt-off, CPU0-only `klib::dsk` path: that layer has no drive locks and cannot safely admit another task mid-operation. Introducing yielding waits requires the shared locking change described in the block contract.

Timeout, frozen clock, task-file/transport error, malformed completion, short transfer or offline status takes the disk offline for the boot. Bus mastering is disabled, but this is never treated as proof that DMA drained. All DMA pages remain retained/quarantined. Later requests fail; no write or flush retry, reset/reuse or silent recovery occurs. Read retries are also omitted in this conservative offline policy. In particular a task-file error (PxIS.TFES) halts the port, and the driver does not clear it with an ST toggle or a COMRESET: one device error, even a recoverable one, ends the disk's use for the boot. QEMU's reset diagnostic task file `0x130` is accepted before and during IDENTIFY only because admission is QEMU-only; real controllers report reset status differently.

`BlkWrite` already performs write then flush through the merged block dispatch. AHCI always issues FLUSH CACHE EXT, even on a read-only view if explicitly flushed: no payload is written, and pending writes may become durable (PR75-F4 policy resolved). Rust-owned partition bounds/read-only authority remain below HolyC-writable flags. `BlkDevDel` clears AHCI's device identity so a reused slot cannot reach the old disk. Both AHCI and NVMe use the dispatcher; the RAM disk is unchanged.

## Validation

`py -I tools/scripts/test_ahci.py` uses WHPX and unique disposable images under this worktree's `target/ahci`. It reuses the independently generated GPT/RedSea image from `mknvme_fixture.py`:

- Read a fixture file, write and flush a persistence file (the log must show `ahci: FLUSH CACHE EXT completed`, written once per boot at the first completed flush), and reject a read beyond partition bounds.
- Write/read a 300 KiB + 512-byte file across multiple bounce transfers; read both files after starting a second QEMU process.
- Host-check the written text and the hash of every byte outside the writable partition.
- Refuse admission in the default build; reject corrupt GPT without changing its image; tolerate an unformatted disk; refuse a disk whose model is not QEMU's (`ide-hd,model=OTHERDISK`) without changing its image. QEMU 11.1's `ich9-ahci` has no subsystem property, so the subsystem refusal has no boot fixture; the admitted runs show that QEMU's value passes.
- Inject timeout, frozen clock, ATA error, short transfer and offline faults after mounting; the first request and a subsequent request fail while the guest reaches its end. The `flush` fault fails only the first FLUSH CACHE EXT (an invalid opcode in its place): the `FileWrite` that needs it throws, and later reads fail too.

Subcommands `normal`, `refusal` and `faults` select these groups. `compat` runs the repository kernel, reference and differential gates with WHPX in every machine setup, using the existing USB compatibility wrapper. Run records include `KERNEL_AHCI` and `KERNEL_AHCI_FAULT` and exact QEMU device arguments. Fault injection is debug-only. Unknown fault names refuse attachment.

Host tests cover wire/status/lifecycle boundaries, malformed register snapshots, synthetic PCI BAR probes, sparse PI spans, layout alignment/extents/address widths, the dynamic owner budget, quarantine/fragmentation, IDENTIFY geometry/features and truncated input. PR75-F3 (low, owner #23) remains deferred: the generic builder validates then serializes each PRD; this is bounded duplicate work, with no wire difference. Reordering its tests is also cosmetic.

The phase 7 acceptance runs and their run IDs are in [P7-Acceptance.md](P7-Acceptance.md). QEMU image persistence is not physical-hardware acceptance, and phase 7 remains broader than this driver.
