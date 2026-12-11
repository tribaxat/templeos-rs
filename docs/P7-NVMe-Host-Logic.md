# P7 NVMe host-tested logic

This slice of [issue #24](https://github.com/AMisljenovic/templeos-rs/issues/24) adds the hardware-independent part of the NVMe driver as `klib::nvme`. It does not touch PCI, MMIO or DMA, and nothing has been booted. The only shared-source change is `pub mod nvme;` in `klib/src/lib.rs`. The driver follows the block contract of [P7-Block-Readiness.md](P7-Block-Readiness.md) and its limits.

Field positions follow the NVM Express Base Specification 2.0 (section 3.1 for the controller registers, section 4 for queues, entries and PRPs, section 5 for the admin commands) and the NVM Command Set Specification 1.0 (Read, Write, Flush and Identify Namespace). The specification text was not re-read in this pass; the layouts were written from the published register and entry definitions and are checked only by host tests. A QEMU boot is the first check against a real controller model.

## What `klib::nvme` does

* **Registers.** `Cap::decode` reads `CAP`: `MQES` (0 is refused), `DSTRD` as the doorbell stride, `TO`, `CSS` (the NVM command set is required) and `MPSMIN`/`MPSMAX` (4 KiB pages are required). `Cap::doorbell` gives a queue's doorbell offset and checks it against the BAR length. `version` accepts `VS` 1.0 and later. `ready` reads `CSTS.RDY` and turns `CSTS.CFS` into `Fault`. A register that reads all ones is `Offline`. `aqa` and `CC_ENABLE` are the values to write.
* **Commands.** `Sqe` builds Identify, Create I/O Completion Queue (polled, physically contiguous), Create I/O Submission Queue, Read, Write and Flush, and encodes them as 64 little-endian bytes. `Cqe::decode` reads a 16-byte completion: dword 0, submission queue head and identifier, command identifier, phase tag, status code type, status code and `DNR`.
* **Queue pair.** `Queue` models one submission and completion queue of equal size, at most 64 entries (`MAX_ENTRIES`, the contract's budget) and never more than `MQES` + 1 (`Cap::entries`). `submit` hands out a free command identifier, the slot to write and the new tail doorbell value. At most `entries − 1` commands are outstanding, so neither ring can overflow. `complete` takes the entry at `cq_slot`: an unchanged phase tag means "not yet posted"; otherwise the queue identifier and the command identifier must name an outstanding command, and the submission head must lie between the last reported head and the tail. The queue records each command's submission slot; a command counts as fetched once a reported head has passed its slot, and only a fetched command may complete. Completions may arrive in any order among fetched commands. Any other entry returns `Protocol` and changes nothing. `submit` also refuses when the submission ring is full by the last reported head. The phase flips at each wrap.
* **Identify.** `identify_ctrl` reads the serial number, model and firmware strings (non-printable bytes become `?`), `MDTS`, `SQES`/`CQES` (64- and 16-byte entries must be allowed), `NN` (0 is refused) and the volatile write cache bit. `identify_ns` reads `NSZE` (0 is refused), `NLBAF` and `FLBAS`, whose bits 6:5 extend the format index only when there are more than 16 formats (`NLBAF` 16 or more, as `NLBAF` is 0-based) and are ignored otherwise; the selected format must exist, carry no metadata and have `LBADS` 9 or 12. Both need the whole 4096-byte page.
* **Transfers.** One command moves at most 128 KiB (`MAX_TRANSFER`, `MAX_MDTS` = 5), or less when `MDTS` says so. With the queues, the Identify page and the PRP list page, NVMe needs 38 pages of the shared 1 MiB DMA reservation. That is option A of [P7-DMA-Integration.md](P7-DMA-Integration.md). The host test `chunked_request_covers_every_byte` checks that a 1 MiB-plus-one-block request is split into commands that each fit `MAX_TRANSFER` and one PRP list page, and that together cover every byte once, in order, for 512- and 4096-byte blocks. `chunks` splits a request into commands of `Ns::max_blocks`. `prp` builds `PRP1`, `PRP2` or a one-page PRP list for a physically contiguous buffer; a transfer that would need a chained list is refused. `Ns::dev` gives the `blk::Dev` whose `check` every request passes before it is split.
* **Time.** No clock is read. `COMMAND_MS` (1 s per command), `FLUSH_MS` (10 s for an I/O Flush), `WAITS` (2: a command whose wait reaches its deadline waits once more, decision I99) and `Cap::ready_ms` (`CAP.TO` in 500 ms units, at least one unit, capped at 30 s) are the limits the kernel measures with HPET. The kernel adds the shared frozen-clock watchdog of P7-DMA-Integration.md ("Waits"), which never shortens these deadlines.

## The kernel driver

`kernel/src/nvme.rs` uses these values. Its admission, waits, failure handling, start-up and the QEMU fixture are described in [P7-DMA-Integration.md](P7-DMA-Integration.md):
* `Cap`, `version`, `ready` and `aqa` bring the controller up.
* `Sqe` and `Cqe` with `Queue` run each command.
* `identify_ctrl` and `identify_ns` give the namespace.
* `Ns::dev` gives the `blk::Dev` that every request is checked against.
* `chunks` and `prp` split and describe each transfer.

## Not in this slice

Shutdown through `CC.SHN`, interrupts, more than one I/O queue, namespaces other than 1, a read retry policy that uses `DNR`, and a finer error vocabulary than `'Drv'` and `'BlkDev'`.

## Validation

`cargo test -p klib --lib nvme::` runs the host tests of this module. The kernel driver's boot runs are `py -I tools/scripts/test_nvme.py` (P7-DMA-Integration.md, "NVMe QEMU fixture and oracles").
