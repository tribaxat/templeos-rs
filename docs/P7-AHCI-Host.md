# P7-ahci: host preparation

This is the host-only preparatory slice of [#23](https://github.com/AMisljenovic/templeos-rs/issues/23), consuming the merged `klib::blk` contract from #22. `klib::ahci` builds command bytes and models polling; it does not discover a controller or perform I/O. Issue #23 and phase 7 remain incomplete.

## Implemented boundary

- Decode CAP/GHC/PI/VS and PxCMD/PxTFD/PxSSTS/PxSIG snapshots. Accept AHCI versions 1.0 through 1.3.1, sparse implemented-port masks, and only an active SATA disk for execution. Reject unsupported signatures (including ATAPI and port multipliers).
- Use `blk::Dev::check` before constructing a transfer. Only 512-byte sectors are supported in this slice; the caller supplies validated IDENTIFY geometry. Writes honor `Dev.read_only`. When mounting a `blk::drives()` result, the future driver must additionally honor the drive's read-only flag (including degraded GPT), below HolyC-writable flags.
- Build READ DMA EXT, WRITE DMA EXT and FLUSH CACHE EXT FIS bytes, a 32-byte command header and a zero-filled command table. One command is limited to 65536 sectors and the 48-bit LBA space. A checked zero-count data request returns `None`, never ATA's 65536-sector zero encoding. Flush has no LBA, count or payload; successful write construction/completion does not imply durability.
- Validate even DMA addresses and even nonzero PRD lengths, at most 4 MiB per PRD, at most 65535 PRDs, exact payload coverage, 128-byte command-table address alignment, address overflow and CAP.S64A-dependent 32-bit address limits for the full table and every region. Allocation is fallible and bounded. Bytes are serialized little-endian without packed structs or unsafe code.
- Decode status/error from TFD or a complete register D2H FIS. BSY takes precedence over otherwise invalid status bits; ERR/DF retain raw error data; DRQ prevents command issue/completion.
- Model stop (clear ST, wait CR, clear FRE, wait FR), start (set FRE, wait FR, set ST, wait CR), and one non-NCQ slot-zero command. Every step consumes a caller-supplied total poll budget, including emitted actions. Exhaustion and errors are sticky. Terminal calls never reissue a command. This is a deterministic bound on observations, not an elapsed-time clock.

Wire format reference: Intel [AHCI 1.3.1](https://www.intel.com/content/dam/www/public/us/en/documents/technical-specifications/serial-ata-ahci-spec-rev1-3-1.pdf), sections 3.1, 3.3, 4.2 and 10.3. The original uses legacy ATA PIO instead (`Kernel/BlkDev/DskATA.HC`, summarized in [hardware dependencies](reverse-engineering/06-Hardware-dependencies.md)); no equivalence to a reference AHCI driver is claimed.

## Future kernel integration and ownership

The future `kernel/src/ahci.rs` will use the shared PCI walker for class/subclass/programming-interface **01/06/01**, validate the **BAR5 ABAR** memory BAR and mapping, perform firmware ownership handoff where required, and enable AHCI/bus mastering only after setup. `Hba` exposes AE/HR as data; decoding is not permission to issue commands. PCI, MMIO, cache attributes and DMA allocation remain outside this module.

The kernel owns a 1-KiB-aligned command list, 256-byte-aligned received-FIS area, 128-byte-aligned command table and bounce buffers. `Command.table` is an ordinary host allocation, **not** pinned/aligned DMA memory. Copy its bytes into separately validated, disjoint DMA storage, using CAP.S64A to select the address limit. Enforce the block readiness contract's smaller 1 MiB total pinned-memory budget and split transfers accordingly; the wire builder's 32 MiB ceiling is not an allocation policy. Keep ownership through completion, memory barriers and any error recovery; never hand a caller buffer directly to hardware.

Before starting, install CLB/FB while stopped and establish an active SATA link. Before issue, serialize the port, identify the device and its supported DMA/flush commands, publish descriptors with appropriate barriers and clear stale PxIS/SERR/D2H status. Apply each emitted action before passing a fresh snapshot to `Machine::step`; do not replay an old snapshot after an issue action. The driver must also check PxIS host-bus/interface errors and transferred byte counts; `Action::Done` alone is not a complete hardware success check. An observed clear PxCI after submission may be an immediate completion, so seeing the bit set first is not required.

Use an elapsed HPET deadline in addition to the finite poll budget, yield with interrupts enabled between polls, and never retry writes or flush silently. On timeout/error, quarantine DMA until a proven stop/reset; a stopped port is not a successful completion of its pending command. Failed recovery requires disabling bus mastering and marking the device offline. Stop the model and enter recovery on transport errors; it has no reset or abort machinery. IDENTIFY parsing, recovery, read retries, block registration, compatibility write-then-flush, and disposable-image reboot/persistence tests remain integration work under [P7-Block-Readiness.md](P7-Block-Readiness.md).

## Validation

### PR75 repair cycle 1

F1 (medium) is repaired: after FRE/FR are observed, start waits for task-file BSY/DRQ to clear and fails on ERR/DF before emitting ST. The regression test failed on the reviewed head `cf3a50a072765af05b550f1a2e4fc1187d7dc8c5` (ST emitted instead of Wait), then passed with the fix. It covers BSY, BSY+DRQ, DRQ alone, BSY with invalid ERR, ERR/DF with retained error bytes, sticky failure, readiness after busy, successful start and budget exhaustion before readiness.

Repair validation: `cargo test -p klib` passed 105 unit tests (10 AHCI) and 9 integration tests; `cargo fmt --check`, `cargo clippy --all-targets` (no warnings), `cargo build --target x86_64-unknown-uefi` and `git diff --check` passed. The timing marker was absent before each heavy command. No kernel/VM work ran. Fresh coordinator-owned Opus recheck is pending.

Low findings deferred by this bounded repair (owner: #23 AHCI implementation owner, coordinated by the roadmap coordinator):

- **F2:** The builder currently accepts final LBA `2^48-1`; the reviewer identified ATA's maximum as `2^48-2`. A supplied device count of `2^48` permits the extra sector. No hardware consumes this model yet. Tighten the bound and update boundary fixtures against the ATA reference before kernel integration; this cycle is limited to F1.
- **F3:** `command` validates each PRD and serializes it again after allocation; tests precede the state-machine definitions. This adds bounded duplicate computation and makes navigation less direct, but does not alter command bytes or validation. Defer cleanup to the next edit of these sections to avoid unrelated structural churn in the F1 recheck.
- **F4:** Flush construction accepts read-only devices because `Dev::check` applies read-only policy only to writes. Flush has no payload and may make previous writes durable, but the intended read-only flush policy is not explicit in the merged contract. Resolve/document that policy with the block owner before hardware dispatch; changing it here could reject a legitimate durability operation.

Host tests cover golden command/header/PRD bytes, max/zero/overflow transfers, device and buffer bounds, read-only writes, address width/alignment, malformed registers, truncated D2H FIS and ordered/bounded lifecycle transitions, including every wait phase and a 4096-input mutation sweep.

Validated on 2026-12-08: `cargo test -p klib` (104 unit tests, including 9 AHCI tests, and 9 integration tests), `cargo fmt --check`, `cargo clippy --all-targets` (no warnings), and `cargo build --target x86_64-unknown-uefi` passed. The coordinator's TCG timing marker was absent before each heavy host command. No QEMU/VM, kernel gates or physical disk access ran, as required for this host-only slice. Coordinator-owned opposite-provider review remains pending; no driver or durability acceptance is claimed.
