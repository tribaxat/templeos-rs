# P7 DMA allocation and NVMe runtime integration

This document is part of [issue #24](https://github.com/AMisljenovic/templeos-rs/issues/24). It proposes the shared pinned DMA memory contract that NVMe, AHCI ([#23](https://github.com/AMisljenovic/templeos-rs/issues/23)) and xHCI ([#25](https://github.com/AMisljenovic/templeos-rs/issues/25)) need. It also gives the exact order in which the NVMe driver will use the merged `kernel::pci` and `kernel::paging` interfaces, and the QEMU fixture and oracles for NVMe acceptance. It is a checkpoint, not an implementation. No kernel code changes here, and nothing has been booted. Three markers are used below:

* **Current** means behaviour of `origin/main` at `14d1ea5`, read in the source for this document.
* **Proposed** means a contract that no code implements yet.
* **Assumption** means a hardware or firmware fact that no source read here settles. The first authorised boot or the hardware validation of #31 must check it.

The block-level read, write and flush semantics are in [P7-Block-Readiness.md](P7-Block-Readiness.md). The PCI and MMIO rules are in [P7-PCI-Host.md](P7-PCI-Host.md). The NVMe values and queue bookkeeping are in [P7-NVMe-Host-Logic.md](P7-NVMe-Host-Logic.md). The interfaces of #22 PR81 (drive side table, hardware dispatch in `klib::dsk`) are not merged, so this document does not use them, and block integration is not claimed.

## What exists today (current)

**The original has no DMA allocator.** Every TempleOS 5.03 disk path is polled PIO (`Kernel/BlkDev/DskATA.HC`). `Mem32DevAlloc` (`Kernel/Mem/MemPhysical.HC:58`) allocates 32-bit *address space* for device registers, not RAM. Its own comment says "Doesn't work. Not used." `Mem64DevAlloc` (`MemPhysical.HC:108`) takes 1 GiB of address space below `dev.mem64_ptr` and marks it uncached for MMIO. Neither function hands memory to a bus master, and the Rust kernel exports neither. There is therefore no compatibility behaviour to reproduce, and the contract below is a modern-profile design.

**The pool allocators do not suit DMA.**

* `klib::mem::mem_pag_alloc` (`MemPagAlloc`, `Kernel/Mem/MemPag.HC:11`) works in 512-byte units (`MEM_PAG_BITS` = 9). Its blocks are only 512-byte aligned. The block's first 24 bytes are the `CMemBlk` header, which `mem_pag_free` reads back, so they cannot hold device data. It may return more than was asked for. It takes from the top of a free block, so its addresses depend on what was freed before. A 4 KiB-aligned region would have to be carved out of a larger block, and its address width could not be chosen.
* `kernel::mem::malloc_aligned` and `calloc` throw `'OutMem'` on failure instead of returning an error. The Rust global allocator (`AdamHeap`) uses Adam's data heap. Neither carries an address limit or an owner.
* Both pools belong to HolyC as well (`sys_code_bp`, `sys_data_bp`). HolyC code can allocate and free from them at any time, and can write any memory. A DMA buffer taken from them would share fate with HolyC heap corruption. No allocator can make that an isolation boundary in the compatibility profile. A separate reservation at least keeps the heaps from ever handing those bytes to another user.

**The memory map, paging and the heaps.**

* `paging::init` (`kernel/src/paging.rs`) removes its page tables from the front of the first conventional descriptor at or above 1 MiB that is large enough, before the heaps exist. It identity-maps at least 4 GiB, plus RAM and the frame buffer, with write-back 2 MiB pages (leaf flags `0x87`).
* `mem::init` gives the heaps only `CONVENTIONAL` memory above 1 MiB. Boot-services, loader, ACPI and runtime memory are never reused. So queues that firmware drivers left behind in boot-services data cannot be reallocated to Rust or HolyC.
* `paging::map_mmio` makes a BAR's 2 MiB leaves strong UC through PAT index 3, after checking that no RAM, firmware memory, kernel image, page tables or frame buffer shares those leaves. Memory with no descriptor (a gap) is accepted.

**PCI (current).** `pci::scan`, `Device::claim`, `Device::probe_bars` and `Device::map_bar` exist and no boot path calls them. `probe_bars` restores the original Command register when it finishes. There is no call that turns on memory decoding or bus mastering for an owned device, and no call that turns bus mastering off again.

**Time (current).** `timer::hpet()` and `timer::hpet_after(us)` give an elapsed HPET deadline. `timer::busy` spins without yielding.

## Shared DMA contract (proposed)

### One boot-time reservation

* Before `mem::init`, a new module `kernel/src/dma.rs` takes **256 contiguous 4 KiB pages (1 MiB)** from one `CONVENTIONAL` descriptor that starts at or above 1 MiB and ends at or below 4 GiB. It removes them from the map the way `paging::init` removes its tables. The heaps never see these pages.
* "Below 4 GiB" serves every consumer, including AHCI without `CAP.S64A` and xHCI without `HCCPARAMS1.AC64`. NVMe accepts any 64-bit address.
* The region is page-aligned and physically contiguous, because physical address equals virtual address in the identity map. Its end must lie below `MAPPED_TOP`; it always does, since it lies below 4 GiB.
* If no descriptor fits, boot continues with no DMA memory. Every driver then fails its initialisation with `NoMemory`, before it sets Bus Master Enable. The desktop, the RAM disk and the compatibility gates do not depend on DMA.
* The reservation stays write-back cached (see "Coherence and ordering").

### Allocation, ownership and budget

* The 1 MiB reservation is the whole shared budget for pinned and quarantined memory. There is no fallback to the heaps.
* Each controller class has a cap inside it, so one stuck controller cannot starve the others:

  | Owner | Pages | What it holds |
  |---|---|---|
  | NVMe | 72 | 70 needed: 6 queue/Identify/PRP-list pages plus 64 bounce pages, see "NVMe budget" |
  | AHCI | 72 | Proposed for #23 to confirm |
  | xHCI | 112 | Proposed for #25 to confirm. It covers rings, contexts, scratchpads and bounce buffers |

  The caps total 256 pages. They are proposals: #23 and #25 may trade pages, but the total stays at 1 MiB.
* `alloc(owner, pages)` returns a non-`Clone` region handle or an error: `NoMemory` when the owner's cap or the reservation is exhausted, `Invalid` for zero pages. It never throws and never panics. Its region is page-granular, contiguous and zero-filled, and carries its physical address. Bookkeeping is a 256-bit bitmap plus an owner tag per page, behind one non-blocking lock with interrupts off while held, like `pci::with_config`. Allocation scans at most 256 bits.
* Sub-page structures are placed inside pages by the driver: AHCI's 1 KiB command list and 256-byte FIS area, and xHCI's 64-byte-aligned contexts. A one-page region never crosses a 4 KiB boundary, and therefore never a 64 KiB boundary either. A driver whose hardware forbids crossing a 64 KiB boundary splits its multi-page buffers itself. `klib::usb::ring::Trb::normal` already refuses such a crossing.
* Region lifecycle:

  | From | Call | To | Condition |
  |---|---|---|---|
  | Owned | `free` (unsafe) | Free | The driver proves that the controller can no longer touch the region (see "Stop proof") |
  | Owned | `quarantine` | Quarantined | Any failure without such proof: timeout, `Protocol`, `CSTS.CFS`, a register reading all ones, or a failed stop |

  A quarantined page stays counted against its owner's cap for the rest of the boot. No call ever returns it to Free.
* Dropping a region handle without calling `free` or `quarantine` quarantines it, so a Rust unwind or an early return cannot hand live DMA memory back. Region handles are never held across a call into HolyC, because a throw from HolyC drops Rust frames without running destructors (CLAUDE.md, "The HolyC boundary").
* The caller's buffer is never handed to the controller. HolyC buffers may be NULL, unaligned or overlapping. The driver copies between them and its bounce pages with `MemCpy`'s `rep movsb`, after `blk::Dev::check` has validated the length.

### Coherence and ordering

* **Assumption:** x86 PCI and PCIe bus masters snoop the CPU caches for write-back memory, unless a transaction sets the PCIe No Snoop attribute. So no cache flush is needed around DMA to write-back pages. QEMU's device models access guest RAM directly and are coherent by construction. For physical hardware, #31 must confirm that the controller does not use No Snoop for these transfers, or the driver must clear Enable No Snoop in the PCIe Device Control register. Either step needs PCIe capability access, which `kernel::pci` does not offer yet.
* **Proposed publication order** for one command:
  1. Write the 64-byte submission entry into the queue page with volatile stores.
  2. `compiler_fence(Release)`.
  3. A volatile 32-bit write of the new tail to the doorbell in UC MMIO.

  The x86 memory-ordering rules forbid reordering a write with older writes, except for non-temporal and fast-string stores. The doorbell therefore cannot overtake the entry. The source is Intel SDM Volume 3A, "Memory Ordering" in the multiple-processor management chapter; the section number was not rechecked in this pass. The fence stops the compiler, not the CPU. Fast-string copies (`rep movsb`) into a submission entry are not used.
* **Proposed consumption order:** volatile-read the completion's dword 3 and compare its phase tag. Then `compiler_fence(Acquire)`, then read the rest of the entry. Bounce data is read only after the matching completion has been consumed. On x86, loads are not reordered with other loads, so no CPU fence is needed.
* MMIO registers are accessed only through `map_bar`'s UC pointer, with volatile 32-bit accesses. The 64-bit registers `CAP`, `ASQ` and `ACQ` are accessed as two 32-bit halves, low then high. **Assumption:** the controller accepts split 64-bit accesses. QEMU's NVMe model does; the specification text was not reread in this pass.

### Stop proof and quarantine

* For NVMe, the stop proof is a controller reset. Write `CC.EN` = 0, then poll until `CSTS.RDY` reads 0, within `Cap::ready_ms` measured on the HPET. Clearing `EN` resets the controller, deletes all I/O queues and ends every outstanding command. Only after `RDY` reads 0 may the driver `free` its regions or reuse queue memory. **Assumption:** this is the NVMe Base Specification 2.0 controller-reset behaviour. The text was not reread in this pass.
* If `RDY` does not clear in time, or a register reads all ones, the driver clears Bus Master Enable, then quarantines every region it owns and marks the device `Offline`. Clearing Bus Master Enable alone does not prove that DMA has drained (P7-PCI-Host.md), so the memory is never freed.
* No step waits without a deadline. Every wait uses `hpet_after` and yields between polls with interrupts enabled. The block contract forbids waiting with interrupts off. The current `api/dsk.rs` wrapper runs every disk call with interrupts off; that is conflict 1 in P7-Block-Readiness.md, owned by #22. So the NVMe driver cannot sit behind `BlkRead` until #22 has changed `d()`.

### Error vocabulary

The driver maps its failures onto the block contract's errors as follows:

| Driver condition | Block error |
|---|---|
| `alloc` failed | `NoMemory` |
| Deadline passed | `Timeout` |
| NVMe status of type 2 (media and data integrity) | `MediaError` |
| `CSTS.CFS` | `DeviceFault` |
| A register reading all ones, or the device already marked offline | `Offline` |
| `klib::nvme::Error::Protocol`, or any other non-success completion | `ProtocolError` |

The raw status code type, status code and `DNR` are logged. Read retries, at most three, happen only when `DNR` is clear and the completion was not a protocol error.

## Required shared edits (proposed diffs for coordinator reservation)

None of these edits are made in this change. Each touches a file this slice may not edit.

**1. `kernel/src/main.rs`: the reservation and the NVMe start.**

```rust
 mod pci;
+mod dma;
+mod nvme;
@@ fn main
     let top = match paging::init(&mut boot) {
         ...
     };
+    // Before mem::init: the heaps must never see the DMA pages.
+    if let Err(e) = dma::init(&mut boot) {
+        log!("DMA: {e}; no controller will be started");
+    }
@@ fn bring_up, after the tick has started
+    nvme::start(boot); // logs and returns on any failure; never halts boot
```

`nvme::start` runs after the HPET, the tick and the scheduler's yielding are available. Without the reservation it returns `NoMemory` before touching the device.

**2. `kernel/src/paging.rs`: refuse the DMA pages in `map_mmio`.** The reservation leaves a gap in the memory map, and `map_mmio` accepts gaps. Without this check, a BAR that shares a 2 MiB leaf with the reservation would make the DMA pages UC. That costs speed, not correctness, but it is never intended.

```rust
     if overlaps(root, TABLE_END.load(Ordering::Relaxed))
         || overlaps(boot.fb.base, boot.fb.base + boot.fb.size)
+        || { let (s, e) = crate::dma::range(); overlaps(s, e) }
     {
```

**3. `kernel/src/pci.rs`: owned Command control.** These calls are the "owned-Command enabling API" that P7-PCI-Host.md leaves open. They write Command as 16 bits so that W1C Status bits are never written, preserve the other bits, and verify the readback. They use the same `with_config` transaction as `probe_bars`.

```rust
+    /// Memory decode and bus mastering on, INTx off (bit 10): completions are polled.
+    /// # Safety
+    /// BARs were probed and mapped; every region the device can reach is owned DMA memory.
+    pub unsafe fn enable_master(&mut self) -> Result<(), Error>; // sets bits 1, 2, 10
+    /// Bus mastering off. Not a proof that DMA has drained.
+    pub fn disable_master(&mut self) -> Result<(), Error>;      // clears bit 2
```

**4. `kernel/src/dma.rs` (new, about 100 lines).** `init`, `range`, `alloc`, `free`, `quarantine` and the handle `Drop`, as specified above. Its bitmap and cap logic has a second user only once NVMe and either AHCI or xHCI attach. Until then it is still one small module, not a framework. Host tests for the bitmap and the caps could live in a `klib::dma` module if the coordinator prefers that split.

## NVMe runtime sequence (proposed, against merged APIs)

`kernel/src/nvme.rs` is owned by #24. Each step names the call it uses, and a failure at any step logs the reason and leaves the device unbound.

1. **Find the device.** `pci::scan()`, then take the first `Function` that `klib::pci` classifies as `Controller::Nvme` (01/08/02, the same as `klib::nvme::PCI_CLASS`). Later functions are logged and ignored, since one controller is supported. With none present, log `nvme: none` and return.
2. **Claim and probe.** `unsafe Device::claim(bdf)`, then `unsafe probe_bars()`. Safety argument: after `ExitBootServices`, no firmware code runs and nothing in the kernel has used the function. **Assumption:** the firmware's NVMe driver left no command outstanding at `ExitBootServices`. Step 4 resets the controller anyway before any queue memory of ours is published. BAR0 must be a memory BAR of at least `0x1000 + 4 × stride` bytes. That holds the four doorbells of queues 0 and 1; `Cap::doorbell` checks each one against the BAR length.
3. **Map.** `unsafe map_bar(0, boot)`. Safety argument: CPU0 is the only CPU running (phase 6 is not merged), no alias exists, and the device is quiescent. **Assumption:** OVMF places BAR0 below `MAPPED_TOP`. A 64-bit BAR placed in a high aperture is refused by `map_mmio` and logged; the first boot must record the address.
4. **Reset.** Read `CAP` and pass it to `Cap::decode`, then read `VS` and pass it to `version`. Write `CC` = 0 and wait up to `ready_ms` for `ready(CSTS)` to read false. This is also the stop proof for whatever the firmware left.
5. **Admin queues.** `dma::alloc(Nvme, 2)` gives the admin submission and completion pages. `Cap::entries(64)` gives the entry count. Write `AQA` (from `aqa`), then `ASQ` and `ACQ`. Only now, `enable_master()`.
6. **Enable.** Write `CC_ENABLE`, then wait up to `ready_ms` for `ready(CSTS)` to read true. A `Fault` result is `DeviceFault`.
7. **Identify.** `dma::alloc(Nvme, 1)` gives one page, used once for `Sqe::identify(.., CNS_CONTROLLER, ..)` and then for namespace 1 with `CNS_NAMESPACE`. Each command goes through `Queue::submit`, the publication order and the doorbell, then polls `Queue::complete` within `COMMAND_MS`. The pages are parsed with `identify_ctrl` and `identify_ns`.
8. **I/O queues.** Two more pages. `Sqe::create_cq(.., qid 1, ..)` first, then `Sqe::create_sq(.., qid 1, .., cqid 1, ..)`.
9. **Data path.** One PRP-list page and 64 bounce pages. Each request is checked with `Ns::dev(..).check`, split with `chunks(lba, count, ns.max_blocks(&ctrl))`, and turned into `prp(bounce, len, list_page)` and `Sqe::rw`. One command is outstanding at a time. `flush` sends `Sqe::flush` only when `ctrl.volatile_cache` is set.
10. **Failure.** Use the stop proof above. On success the device may be re-initialised once from step 4. Otherwise it is marked `Offline` with its regions quarantined.

### NVMe budget

| Use | Pages |
|---|---|
| Admin SQ (64 × 64 B) and admin CQ (64 × 16 B) | 2 |
| Identify | 1 |
| I/O SQ and I/O CQ | 2 |
| PRP list (at most 63 entries for 256 KiB) | 1 |
| Bounce buffer (`klib::nvme::MAX_TRANSFER`) | 64 |
| **Total** | **70**, within the 72-page cap |

## NVMe QEMU fixture and oracles (proposed, unrun)

No VM was started for this document. #14 holds the VM lease, and #32 owns isolated run directories and the image-path guard. The commands below fit the existing `run_kernel.py`, which takes extra arguments from `TOS_QEMU_ARGS` (split on spaces, so no path may contain one), uses `-m 2048` and the default `pc` machine, and stops at `Reboot;` because of `-no-reboot`. Persistence is therefore tested across two separate QEMU processes on one image file, which is a stronger test than a warm reboot. The kernel log lines named here are proposals for `nvme::start` and a development-only self-test. That self-test needs shared edit 1, and the coordinator must reserve it. Without #22, `BlkRead` cannot reach the NVMe disk.

**Image** (a regular file inside the run directory, never a device path):

```sh
mkdir -p target/p7-nvme/run-001
"C:/Program Files/qemu/qemu-img.exe" create -f raw target/p7-nvme/run-001/disk.img 64M
py -I tools/scripts/mknvme_fixture.py target/p7-nvme/run-001/disk.img   # proposed: fills each LBA i with the pattern A(i)
```

Pattern A(i) is the 512-byte block holding `"P7NV"`, the little-endian `u64` value `i`, then bytes `(i + k) & 0xFF` up to the end. The generator also records the image's SHA-256 and the CRC32 values of the ranges below. It is an independent Python implementation, as the testing rules require.

**Boot**, one run per variant:

```sh
TOS_QEMU_ARGS="-accel whpx -drive if=none,id=nvm0,format=raw,cache=writeback,file=target/p7-nvme/run-001/disk.img -device nvme,serial=p7nvme0,drive=nvm0,logical_block_size=512,physical_block_size=512,write-cache=on" \
  py -I tools/scripts/run_kernel.py 120
```

`cache=unsafe` is forbidden, because it discards flushes.

**Oracles.** The serial log is the evidence; reaching the desktop is not.

| Step | Expected log and host check |
|---|---|
| Init | `nvme: bdf=…` with BAR0 base and size; `vs=` at least 1.0 (the first run records QEMU's value); `mqes`, `dstrd` and `to` as decoded from `CAP` and logged raw; `sn=p7nvme0`; `mdts=7 max=262144`; `nn` at least 1 (QEMU may report its namespace limit rather than 1, recorded on the first run); `vwc=1`; `ns1 blocks=131072 blk=512`. No `Offline` line. |
| Read | CRC32 of LBAs 0–1099, read as three commands (512, 512 and 76 blocks), equals the generator's value for A. A read at LBA 131071 with count 2 gives `OutOfRange` and no command is submitted. |
| Write and flush | Pattern B(i), A with `"P7NW"`, is written to LBAs 4096–4695 (600 blocks, two commands), then `flush ok`. The run ends with `Reboot;`. |
| Host check | In `disk.img`, LBAs 4096–4695 hold B. Every other byte equals the generator's A, checked by CRC32 of `[0, 4096)` and `[4696, N)`. |
| Reboot | A second `run_kernel.py` run on the same `disk.img` reads LBAs 4096–4695, and their CRC32 equals B's. |
| `write-cache=off` | `vwc=0`; `flush ok (no command)`; the persistence check still passes. |
| `mdts=2` | `max=16384`; the 1100-block read takes 35 commands (34 × 32 + 12 blocks); the CRC is unchanged. |
| `logical_block_size=4096` | `blk=4096 blocks=16384`. The namespace is enumerated with no compatibility drive (`Unsupported`, block contract). |
| No NVMe device | `nvme: none`. The compatibility gates are unchanged. |

After the NVMe runs, the compatibility gates (`test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py`) must still pass with no NVMe device attached. Every run keeps its `target/runs/<id>/run.json` and the image hashes before and after. Repeating a run under TCG uses the same guest deadlines and compares any failure with clean `main`.

## Open gates

1. The coordinator reserves shared edits 1–3. #23 and #25 agree to the reservation and their caps, or propose a different split within the 1 MiB.
2. #22 changes `api/dsk.rs` so that device waits run with interrupts enabled, and publishes the drive side table. Only then can `BlkRead`/`BlkWrite` reach NVMe.
3. An authorised boot checks the assumptions marked above: BAR0 placement below `MAPPED_TOP`, a clean controller reset after the firmware, and split 64-bit register access. #31 checks No Snoop on physical hardware.
4. The fixture generator (`mknvme_fixture.py`) and its image-path guard are added under #32's harness rules.
