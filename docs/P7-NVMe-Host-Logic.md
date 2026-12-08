# P7 NVMe host-tested logic

This slice of [issue #24](https://github.com/AMisljenovic/templeos-rs/issues/24) adds the hardware-independent part of the NVMe driver as `klib::nvme`. It does not touch PCI, MMIO or DMA, and nothing has been booted. The only shared-source change is `pub mod nvme;` in `klib/src/lib.rs`. The driver follows the block contract of [P7-Block-Readiness.md](P7-Block-Readiness.md) and its limits.

Field positions follow the NVM Express Base Specification 2.0 (section 3.1 for the controller registers, section 4 for queues, entries and PRPs, section 5 for the admin commands) and the NVM Command Set Specification 1.0 (Read, Write, Flush and Identify Namespace). The specification text was not re-read in this pass; the layouts were written from the published register and entry definitions and are checked only by host tests. A QEMU boot is the first check against a real controller model.

## What `klib::nvme` does

* **Registers.** `Cap::decode` reads `CAP`: `MQES` (0 is refused), `DSTRD` as the doorbell stride, `TO`, `CSS` (the NVM command set is required) and `MPSMIN`/`MPSMAX` (4 KiB pages are required). `Cap::doorbell` gives a queue's doorbell offset and checks it against the BAR length. `version` accepts `VS` 1.0 and later. `ready` reads `CSTS.RDY` and turns `CSTS.CFS` into `Fault`. A register that reads all ones is `Offline`. `aqa` and `CC_ENABLE` are the values to write.
* **Commands.** `Sqe` builds Identify, Create I/O Completion Queue (polled, physically contiguous), Create I/O Submission Queue, Read, Write and Flush, and encodes them as 64 little-endian bytes. `Cqe::decode` reads a 16-byte completion: dword 0, submission queue head and identifier, command identifier, phase tag, status code type, status code and `DNR`.
* **Queue pair.** `Queue` models one submission and completion queue of equal size, at most 64 entries (`MAX_ENTRIES`, the contract's budget) and never more than `MQES` + 1 (`Cap::entries`). `submit` hands out a free command identifier, the slot to write and the new tail doorbell value. At most `entries − 1` commands are outstanding, so neither ring can overflow. `complete` takes the entry at `cq_slot`: an unchanged phase tag means "not yet posted"; otherwise the queue identifier, the command identifier and the submission head must match an outstanding command, or the call returns `Protocol` and changes nothing. The phase flips at each wrap.
* **Identify.** `identify_ctrl` reads the serial number, model and firmware strings (non-printable bytes become `?`), `MDTS`, `SQES`/`CQES` (64- and 16-byte entries must be allowed), `NN` (0 is refused) and the volatile write cache bit. `identify_ns` reads `NSZE` (0 is refused), `NLBAF` and `FLBAS`, including the upper index bits; the selected format must exist, carry no metadata and have `LBADS` 9 or 12. Both need the whole 4096-byte page.
* **Transfers.** One command moves at most 256 KiB (`MAX_TRANSFER`), or less when `MDTS` says so. That leaves the rest of the contract's 1 MiB budget for the queues, the Identify page and the PRP list page. `chunks` splits a request into commands of `Ns::max_blocks`. `prp` builds `PRP1`, `PRP2` or a one-page PRP list for a physically contiguous buffer; a transfer that would need a chained list is refused. `Ns::dev` gives the `blk::Dev` whose `check` every request passes before it is split.
* **Time.** No clock is read. `COMMAND_MS` (1 s, the contract's per-command bound) and `Cap::ready_ms` (`CAP.TO` in 500 ms units, at least one unit, capped at 30 s) are the limits the kernel measures with HPET.

## Where the kernel driver plugs in

The driver is `kernel/src/nvme.rs`, owned by #24 and not written yet. It waits for the shared `pci.rs` discovery and BAR sizing, the `paging.rs` MMIO cache policy and the fallible DMA allocator named in the block contract.

1. Find the function with class, subclass and programming interface `PCI_CLASS` (01h, 08h, 02h). Size BAR0 with decoding disabled; it must be a memory BAR inside the identity map and at least as long as the I/O queue's completion doorbell. Enable memory decoding and bus mastering, and disable INTx: completions are polled.
2. Read `CAP` and `VS`. Clear `CC.EN` and wait up to `ready_ms` for `RDY` to clear. Allocate the admin queues (64 entries each, one page each), write `AQA`, `ASQ` and `ACQ`, write `CC_ENABLE`, and wait up to `ready_ms` for `RDY`.
3. Identify Controller (`CNS_CONTROLLER`), then Identify Namespace 1 (`CNS_NAMESPACE`), both into one driver page. Create I/O completion queue 1, then I/O submission queue 1 bound to it.
4. `read`, `write` and `flush` follow the block contract: check with `blk::Dev::check`, split with `chunks`, copy through the driver's bounce buffer, one command at a time. Flush is sent only when `volatile_cache` is set.

**DMA ownership.** The driver owns every page the controller can reach: both queue pairs, the Identify page, the PRP list page and the bounce buffer. A caller's buffer is never given to the controller. The values here are copied into that memory with the kernel's write ordering: the entry is written before the doorbell, and a completion is read only after its phase tag shows it is new. After a timeout, a `Protocol` error, `Fault` or `Offline`, the driver clears `CC.EN` and waits for `RDY` to clear before it reuses or frees any of that memory. If `RDY` does not clear in time, bus mastering is disabled and the memory stays quarantined.

## Not in this slice

The kernel driver, PCI discovery, MMIO and DMA, the mapping of NVMe status codes to the contract's errors (`MediaError`, `DeviceFault` and the others), the read retry policy that uses `DNR`, shutdown through `CC.SHN`, interrupts, more than one I/O queue, namespaces other than 1, and every QEMU test. The acceptance criteria of #24 (controller initialized in QEMU, read/write/flush and persistence after reboot) remain open.

## Validation

Run on this branch with host commands only: `cargo test -p klib` (13 `nvme` tests among the library's tests), `cargo fmt`, `cargo clippy -p klib --all-targets` and `cargo build -p klib --target x86_64-unknown-uefi`. No QEMU boot or kernel gate was run.
