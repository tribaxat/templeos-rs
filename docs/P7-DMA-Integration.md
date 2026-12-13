# P7 DMA allocation and NVMe runtime integration

This document is part of [issue #24](https://github.com/AMisljenovic/templeos-rs/issues/24). It defines the shared pinned DMA memory contract that NVMe, AHCI ([#23](https://github.com/AMisljenovic/templeos-rs/issues/23)) and xHCI ([#25](https://github.com/AMisljenovic/templeos-rs/issues/25)) use, and describes the NVMe driver (`kernel/src/nvme.rs`) built on it: admission, controller states, waits, failure handling, start-up and the QEMU fixture. Two markers are used for what no code settles:

* **Proposed** means a contract that no code implements yet.
* **Assumption** means a hardware or firmware fact that no source read here settles. The hardware validation of #31 must check it.

The block-level read, write and flush semantics are in [P7-Block-Readiness.md](P7-Block-Readiness.md). The PCI and MMIO rules are in [P7-PCI-Host.md](P7-PCI-Host.md). The NVMe values and queue bookkeeping are in [P7-NVMe-Host-Logic.md](P7-NVMe-Host-Logic.md). The NVMe disk reaches HolyC through the hardware dispatch of `klib::dsk` (`Ctx::hw`) and the GPT mount of #22.

## Sources read for this pass

* **NVMe:** [NVM Express Base Specification 2.0a](https://nvmexpress.org/wp-content/uploads/NVMe-NVM-Express-2.0a-2021.07.26-Ratified.pdf), text extracted from the PDF:
  * Figure 46, `CC.EN` (printed page 56), and Figure 47, `CSTS.CFS` and `CSTS.RDY`.
  * `CAP.TO` (Figure 36, bits 31:24).
  * Section 3.5.1, memory-based controller initialization (page 108).
  * Section 3.7.2, Controller Level Reset (page 119).
  * Section 9.5, Controller Fatal Status Condition (pages 434–435).
* **NVMe over PCIe:** [NVMe over PCIe Transport Specification 1.0](https://nvmexpress.org/wp-content/uploads/NVMe-over-PCIe-Transport-Specification-1_0-2021.06.02-Ratified.pdf), section 3.8.1.2 (the Command register, `BME` and `MSE`).
* **QEMU:** `hw/nvme/ctrl.c`, `hw/block/block.c` and `include/block/nvme.h` at upstream master `1774f22`. The installed binary is QEMU 11.1.0. Its exact source was not read, so every QEMU fact below is checked against 11.1.0 on the first authorised boot.
* **EDK2:** `MdeModulePkg/Bus/Pci/NvmExpressDxe/NvmExpress.c` and `NvmExpressHci.c` at upstream master `e4f04ed`. The OVMF build bundled with QEMU was not read.
* **Original TempleOS:** `Kernel/Mem/MemPhysical.HC` and `Kernel/Mem/MemPag.HC`.
* **This repository:** `kernel/src/main.rs`, `task.rs`, `boot.rs`, `mem.rs`, `paging.rs`, `pci.rs` and `timer.rs` at `14d1ea5`.

## What exists today

**The original has no DMA allocator.** Every TempleOS 5.03 disk path is polled PIO (`Kernel/BlkDev/DskATA.HC`). `Mem32DevAlloc` (`Kernel/Mem/MemPhysical.HC:58`) allocates 32-bit *address space* for device registers, not RAM. Its own comment says "Doesn't work. Not used." `Mem64DevAlloc` (`MemPhysical.HC:108`) takes 1 GiB of address space below `dev.mem64_ptr` and marks it uncached for MMIO. Neither function hands memory to a bus master, and the Rust kernel exports neither. There is therefore no compatibility behaviour to reproduce, and the contract below is a modern-profile design.

**The pool allocators do not suit DMA.**

* `klib::mem::mem_pag_alloc` (`MemPagAlloc`, `Kernel/Mem/MemPag.HC:11`) works in 512-byte units (`MEM_PAG_BITS` = 9). Its blocks are only 512-byte aligned. The block's first 24 bytes are the `CMemBlk` header, which `mem_pag_free` reads back, so they cannot hold device data. It may return more than was asked for. It takes from the top of a free block, so its addresses depend on what was freed before. A 4 KiB-aligned region would have to be carved out of a larger block, and its address width could not be chosen.
* `kernel::mem::malloc_aligned` and `calloc` throw `'OutMem'` on failure instead of returning an error. The Rust global allocator (`AdamHeap`) uses Adam's data heap. Neither carries an address limit or an owner.
* Both pools belong to HolyC as well (`sys_code_bp`, `sys_data_bp`). HolyC code can allocate and free from them at any time, and can write any memory. A DMA buffer taken from them would share fate with HolyC heap corruption. No allocator can make that an isolation boundary in the compatibility profile. A separate reservation at least keeps the heaps from ever handing those bytes to another user.

**The memory map, paging and the heaps.**

* `paging::init` removes its page tables from the front of the first conventional descriptor at or above 1 MiB that is large enough, before the heaps exist. It identity-maps at least 4 GiB, plus RAM and the frame buffer, with write-back 2 MiB pages (leaf flags `0x87`).
* `mem::init` gives the heaps only `CONVENTIONAL` memory above 1 MiB. Boot-services, loader, ACPI and runtime memory are never reused.
* `paging::map_mmio` makes a BAR's 2 MiB leaves strong UC through PAT index 3. It first checks that no RAM, firmware memory, kernel image, page tables or frame buffer shares those leaves. Memory with no descriptor (a gap) is accepted. Its safety contract requires the memory map to be unchanged since `paging::init`.

**PCI.** `pci::scan`, `Device::claim`, `Device::probe_bars` and `Device::map_bar` exist. Only the NVMe driver calls them, and only after admission (see "Admission").

* `claim` and `probe_bars` are `unsafe`. Their caller must already have quiesced the function and its firmware owner, and must have proved that no DMA is in flight (`kernel/src/pci.rs:154-158`, `:185-188`).
* `probe_bars` restores the original Command register when it finishes, so memory decoding is whatever the firmware left.
* `map_bar` changes only the page tables.
* The owned Command stages are merged (PR100): `unsafe enable_decode` (memory decode on, bus mastering, I/O decode and INTx off), `unsafe enable_master` (bus mastering only, after `enable_decode`), `disable_master` (bus mastering off, decode kept) and `disable` (decode and mastering off). Their safety contracts and semantics are in `kernel/src/pci.rs` and [P7-PCI-Host.md](P7-PCI-Host.md). Clearing bus mastering never proves DMA has drained. `enable_decode` is not firmware takeover and does not establish initial quiescence. The NVMe driver calls `enable_decode`, `enable_master`, `disable_master` and `disable`.

**Start-up order (`kernel/src/main.rs`).** `bring_up` runs `mem::init`, ACPI, the interrupt controllers and the tick with interrupts off. Then `task::init` runs, `nvme::attach` maps a controller, `mp::start` parks the APs and seals page-table changes, and the RAM disk takes `boot.image`. `adam()` enables interrupts as its first statement and then runs `nvme::start`. See "Start-up sequence".

**Firmware NVMe driver (current upstream EDK2, not the bundled build).**

* `NvmExpressDxe` registers `NvmeShutdownAllControllers` (`NvmExpressHci.c:985`) only through the Reset Notification protocol (`NvmExpressHci.c:1132-1151`). That hook runs on a system reset, not at `ExitBootServices`.
* Neither file registers an `ExitBootServices` event.
* So, as far as this source shows, a controller that OVMF drove can still be enabled at `ExitBootServices`, with bus mastering set and its admin queues in firmware memory.
* **Observed (bundled OVMF, QEMU 11.1.0, one boot):** run `target/runs/20261208-074543-34772-0` of PR111 head `5e7b3c1` attached `-device nvme,serial=tos` to a blank 16 MiB raw image under `-accel whpx`. The read-only scan logged `nvme: refused, firmware quiescence unproven bdf=Bdf { bus: 0, device: 4, function: 0 } cmd=0x0007`. So the firmware left I/O decode, memory decode and bus mastering all set at `ExitBootServices`. The desktop booted and the image was still all zeros afterwards. This is one QEMU observation, not proof about other firmware.

## Shared DMA contract (implemented)

### One boot-time reservation

* `kernel/src/dma.rs` (`dma::init`, called from `main` just before `paging::init`) takes **256 contiguous 4 KiB pages (1 MiB)** from the front of one `CONVENTIONAL` descriptor that starts at or above 1 MiB. The reservation itself ends at or below 4 GiB; the rest of the descriptor may extend past 4 GiB.
* `paging::init` takes its tables through the same `dma::carve`, with no upper bound. The choice is the pure function `klib::dma::carve`, which is host-tested. Its rules:
  * A descriptor is refused when it overlaps any other non-empty descriptor of any type. Taking memory from an overlapping descriptor could hand the same pages to the heaps or the firmware as well.
  * The whole map is refused when any descriptor's end overflows.
  * A descriptor left with no pages becomes `RESERVED`. A zero-length `CONVENTIONAL` descriptor overlaps nothing, not even itself, so `mem::init`'s overlap check would halt the boot on it.
  * Nothing in the map changes when no descriptor qualifies.
* `dma::init` runs **before `paging::init`**, so that the map is unchanged after `paging::init`, as `map_mmio`'s safety contract requires. It is then necessarily also before `mem::init`, so the heaps never see these pages. The firmware's own identity map is still active at that point, which is how `paging::init` itself reads the map.
* "Below 4 GiB" serves every consumer, including AHCI without `CAP.S64A` and xHCI without `HCCPARAMS1.AC64`. NVMe accepts any 64-bit address.
* The region is page-aligned and physically contiguous, because physical address equals virtual address in the identity map. `paging::init` always maps at least 4 GiB, so the region is inside the map.
* If no descriptor fits, boot continues with no DMA memory. Every driver then fails its initialisation with `NoMemory`, before it sets Bus Master Enable. The desktop, the RAM disk and the compatibility gates do not depend on DMA.
* The reservation stays write-back cached (see "Coherence and ordering").

### Allocation, ownership and budget

* The 1 MiB reservation is the whole shared budget for pinned and quarantined memory. There is no fallback to the heaps, and no consumer is integrated until it fits under the ceiling.
* Each controller class has a cap inside it, so one stuck controller cannot starve the others. An `alloc` beyond a cap is refused even when other pages are free:

  | Owner | Cap (pages) | What it holds |
  |---|---|---|
  | `Nvme` | 38 | 6 queue/Identify/PRP-list pages plus 32 bounce pages for the 128 KiB per-command limit, see "NVMe budget" |
  | `Ahci` | 33 | 1 metadata page plus 32 bounce pages for the 128 KiB profile ([P7-AHCI-Host.md](P7-AHCI-Host.md), "DMA and transfer bounds") |
  | `Xhci` | 112 | Rings, contexts, scratchpads and bounce pages; `klib::usb::capability::DMA_PAGE_CAP` derives from it ([P7-USB-Capabilities.md](P7-USB-Capabilities.md)) |
  | `Hda` | 48 | 1 control page (CORB, RIRB, 64-entry BDL) plus 47 PCM pages for a 1 s, 48 kHz, 16-bit stereo tone ([P7-Audio-Integration.md](P7-Audio-Integration.md)) |
  | `Net` | 25 | Two 32-entry virtio-net queues at worst case, 99,360 bytes ([AD13-Net-Device.md](AD13-Net-Device.md)) |

  The caps total exactly 256 pages, the fixed 1 MiB (`klib::dma::Owner::ALL`, tested). Each cap equals its owner's largest supported profile, with no spare page. An owner that has quarantined pages may therefore be unable to initialise again in the same boot; that fails closed.
* `Hda` and `Net` are bookkeeping only. No HDA or network driver allocates. HDA's runtime contract (#27) and the network runtime (#53) remain gated.
* `alloc(owner, pages)` returns a non-`Clone` region handle or an error. The errors are `NoMemory` when the owner's cap or the reservation is exhausted, and `Invalid` for zero pages. It never throws and never panics. Its region is page-granular, contiguous and zero-filled, and carries its physical address (`Region::phys`, `Region::bytes`). The bookkeeping is `klib::dma::Pool`, with one state per page: free, owned by an owner, or quarantined for an owner. It is a 256-byte array instead of the bitmap plus owner tags first proposed. It sits behind one non-blocking lock, held with interrupts off, like `pci::with_config`. Allocation is first fit over at most 256 pages. The lock can be contended only by a second CPU or an interrupt handler, and neither allocates DMA memory today. So contention is reported as `NoMemory`, not waited out. If `free` or a drop meets contention, the pages stay owned with no handle. That is never reused either, the same as quarantine.
* Sub-page structures are placed inside pages by the driver: AHCI's 1 KiB command list and 256-byte FIS area, and xHCI's 64-byte-aligned contexts. A one-page region never crosses a 4 KiB boundary, and therefore never a 64 KiB boundary either. A driver whose hardware forbids crossing a 64 KiB boundary splits its multi-page buffers itself. `klib::usb::ring::Trb::normal` already refuses such a crossing.
* Region lifecycle:

  | From | Call | To | Condition |
  |---|---|---|---|
  | Owned | `free` (unsafe) | Free | The driver has an observed stop transition for the controller (see "NVMe controller states and the stop proof") |
  | Owned | `quarantine` | Quarantined | Any failure without such proof: timeout, clock fault, `Protocol`, `CSTS.CFS`, a register reading all ones, an undefined state, or a failed stop |

  A quarantined page stays counted against its owner's cap for the rest of the boot. No call ever returns it to Free.
* Dropping a region handle without calling `free` or `quarantine` quarantines it, so a Rust unwind or an early return cannot hand live DMA memory back. Region handles are never held across a call into HolyC, because a throw from HolyC drops Rust frames without running destructors (CLAUDE.md, "The HolyC boundary").
* The caller's buffer is never handed to the controller. HolyC buffers may be NULL, unaligned or overlapping. The driver copies between them and its bounce pages with `MemCpy`'s `rep movsb`, after `blk::Dev::check` has validated the length.

### How the caps were chosen

At the earlier per-command profiles, the five owners needed 70 (NVMe, 256 KiB bounce), 65 (AHCI, 256 KiB), 112 (xHCI), 48 (HDA) and 25 (network) pages: 320, 64 over the reservation. Option A lowered the NVMe and AHCI per-command transfer to 128 KiB (`klib::nvme::MAX_TRANSFER`, the AHCI 33-page profile). A larger logical request is still served in full: the block contract splits every request at the controller limit and copies it through driver memory (P7-Block-Readiness.md, "Operations"). Only the number of commands grows. xHCI keeps 112 pages and HDA its 1 s tone. The alternatives (a lower xHCI ceiling, a 500 ms HDA tone, a smaller network cap) each removed a supported profile.

### Coherence and ordering

* **Assumption:** x86 PCI and PCIe bus masters snoop the CPU caches for write-back memory, unless a transaction sets the PCIe No Snoop attribute. So no cache flush is needed around DMA to write-back pages. QEMU's device models access guest RAM directly and are coherent by construction. For physical hardware, #31 must confirm that the controller does not use No Snoop for these transfers, or the driver must clear Enable No Snoop in the PCIe Device Control register. Either step needs PCIe capability access, which `kernel::pci` does not offer yet.
* **Publication order** for one command, as `nvme::cmd` does it:
  1. Write the 64-byte submission entry into the queue page with volatile stores.
  2. `compiler_fence(Release)`.
  3. A volatile 32-bit write of the new tail to the doorbell in UC MMIO.

  The x86 memory-ordering rules forbid reordering a write with older writes, except for non-temporal and fast-string stores. The doorbell therefore cannot overtake the entry. The source is Intel SDM Volume 3A, "Memory Ordering" in the multiple-processor management chapter; the section number was not rechecked in this pass. The fence stops the compiler, not the CPU. Fast-string copies (`rep movsb`) into a submission entry are not used.
* **Consumption order:** volatile-read the completion's dword 3 and compare its phase tag. Then `compiler_fence(Acquire)`, then read the rest of the entry. Bounce data is read only after the matching completion has been consumed. On x86, loads are not reordered with other loads, so no CPU fence is needed.
* MMIO registers are accessed only through `map_bar`'s UC pointer, with volatile 32-bit accesses. The 64-bit registers `CAP`, `ASQ` and `ACQ` are accessed as two 32-bit halves, low then high. **Assumption:** the controller accepts split 64-bit accesses. QEMU's NVMe model does.

## NVMe controller states and the stop proof

The driver reads `CC.EN`, `CSTS.RDY`, `CSTS.CFS` and `CSTS.SHST`/`CSTS.ST`. It writes `CC.EN` only where the specification defines the result. The rules come from the NVMe Base Specification 2.0a:

* Figure 46, `CC.EN`: "When cleared to '0', then the controller shall not process commands nor post completion queue entries". The 1→0 transition is a Controller Reset. Also: "Setting this bit from a '0' to a '1' when CSTS.RDY is a '1' or clearing this bit from a '1' to a '0' when CSTS.RDY is cleared to '0' has undefined results."
* Figure 47, `CSTS.RDY`: it "shall be cleared to '0' when CC.EN is cleared to '0' once the controller is ready to be re-enabled".
* Section 3.7.2: a Controller Level Reset stops processing all outstanding commands, deletes the I/O queues, and brings the controller to Idle, "When this is complete, CSTS.RDY is cleared to '0'". The Admin Queue registers are not reset.
* `CAP.TO`: the worst-case time for `RDY` to follow either transition of `EN`.
* Section 9.5: on `CFS` the host "should issue a Controller Reset"; if that does not clear it, an NVM Subsystem Reset follows. This driver never uses NVM Subsystem Reset.

Several `CSTS` fields mean something only together with another field (Figure 47). The driver reads each one only where it is defined:

| Field | When it is meaningful | How the driver uses it |
|---|---|---|
| `RDY` (bit 0) | Always, but only relative to `CC.EN` | Read together with `EN`, as in the table below |
| `CFS` (bit 1) | Always | Fatal whenever it is set |
| `SHST` (bits 3:2) | Always; 00b means normal operation | The shutdown predicate: any nonzero value |
| `ST` (bit 6) | Only when `SHST` ≠ 00b. "If CSTS.SHST is cleared to 00b, then this bit is ignored", and its reset value is implementation specific | Read only to log which shutdown applies. `ST`=1 with `SHST`=00b is normal operation and is ignored |
| `NSSRO` (bit 4) | Only when `CAP.NSSRS` = 1 | Neither read nor written. It is RW1C, and the driver never writes `CSTS` |
| `PP` (bit 5) | Only when `CC.EN` = 1 | Not used as a state. With `EN`=1 and `PP`=1 the controller has paused command processing, for example for firmware activation. Waits cover that with their normal deadlines |

| Observed `EN`/`RDY` | Meaning | Allowed action |
|---|---|---|
| Any register reads `FFFFFFFFh` | Function gone or not decoding | None. `Offline`. |
| `SHST` ≠ 00b (01b in progress, 10b complete, 11b reserved) | A controller shutdown (`ST`=0) or an NVM subsystem shutdown (`ST`=1) | None. Refused as unsupported, because `CC.SHN` is never used. Figure 47 does allow a recovery: after a controller shutdown (`ST`=0, `SHST`=10b), a Controller Reset or a combined `EN`/`SHN` write restarts the controller. A completed subsystem shutdown needs an NVM Subsystem Reset. |
| `EN`=0, `RDY`=0 | Disabled and ready to be enabled (stable) | Program `AQA`, `ASQ` and `ACQ`, then set `EN`=1. This is the state section 3.5.1, step 1, waits for. It shows the controller processes no commands now. It is **not** a stop proof for memory the controller held before, because no transition was observed. |
| `EN`=0, `RDY`=1 | Reset in progress (transitional) | Wait for `RDY`=0 within `ready_ms`. Then the reset completed and the transition was observed. |
| `EN`=1, `RDY`=0 | Enable in progress, or an enable that failed (transitional) | Writing `EN`=0 now is undefined. Wait for `RDY`=1 within `ready_ms`, then continue from `EN`=1, `RDY`=1. If the wait ends without `RDY`=1, no legal stop exists: the state is undefined. |
| `EN`=1, `RDY`=1 | Running (stable), with or without `CFS` | Write `EN`=0 and wait for `RDY`=0 within `ready_ms`. |

**Stop proof.** The only stop proof is an *observed stop transition*, and both of these must be seen:

1. The driver observed `EN`=1 with `RDY`=1, or a reset already in progress (`EN`=0 with `RDY`=1).
2. The driver then observed `RDY`=0 with `EN`=0, within the deadline and with a running clock, and no register read all ones.

Only after such a proof may the driver `free` its regions, or reuse queue memory for a new admin queue. Every other ending quarantines all memory the controller could reach:

* a deadline or clock fault during the wait;
* the undefined `EN`=1, `RDY`=0 state that does not resolve;
* all-ones reads;
* a shutdown state;
* `CFS` that stays set after the reset.

In each of these cases the driver also clears bus mastering and marks the device `Offline`. Clearing bus mastering stops new requests: the PCIe transport (section 3.8.1.2) says that with `BME` clear the controller "is not allowed to issue any Memory or I/O Requests". It does not prove that requests issued earlier have drained, so the memory stays quarantined.

**Assumption:** the specification text does not say in so many words that the controller makes no more host-memory accesses once `RDY` reads 0 after a reset. The proof relies on section 3.7.2's "stops processing any outstanding ... commands" and "brought to an Idle state" before `RDY` clears. QEMU's model is stricter. A write that clears `EN` calls `nvme_ctrl_reset` (`hw/nvme/ctrl.c:8378-8380`), which drains every namespace's block backend and cancels every in-flight command before freeing the queues (`ctrl.c:8090-8120`). That happens before `CSTS` is updated.

## Admission: when the driver may touch the controller

`Device::claim` and `Device::probe_bars` require, from their caller, a function that is already quiescent with no DMA in flight. That includes the firmware's use of it. `map_bar` requires a quiescent device too.

* An `ExitBootServices` call does not establish this. Upstream EDK2's NVMe driver installs no `ExitBootServices` handler (see "Firmware NVMe driver").
* A reset by this driver does not establish it either. The reset needs MMIO, so it can only happen after the unsafe calls; it cannot justify them afterwards.
* That firmware queue memory is never reused by the heaps is not enough either. Firmware commands may target other memory, and the controller may still be writing.

`nvme::attach` (`kernel/src/nvme.rs`) runs the read-only `pci::scan` and takes the first function that `klib::pci` classifies as NVMe. It admits that function through one route only, the **development route for QEMU's NVMe model**. Every other function is refused with `nvme: refused, firmware quiescence unproven bdf=.. cmd=..` before any unsafe call. The route needs both of these:

* The kernel is built with `KERNEL_NVME=qemu`. The default build, which every repository gate boots, never admits a controller. `run_kernel.py` records the value in `run.json` (`build.env`).
* The function is QEMU's own model, vendor `1b36` and device `0010`. Hardware is always refused.

The route rests on two facts about QEMU and OVMF:

* QEMU's Controller Reset drains every namespace's block backend and cancels every in-flight command before `CSTS.RDY` clears (`hw/nvme/ctrl.c:8090-8120`, `:8378-8380`).
* OVMF leaves no NVMe command outstanding at `ExitBootServices`, because its Block I/O is synchronous. This is an **assumption**: the bundled OVMF build was not read.

**Observed with the bundled OVMF and QEMU 11.1.0.** At `ExitBootServices` the firmware leaves the controller enabled:
* `CC` reads `0x460001` and `CSTS` reads `0x1`, so `EN`=1 and `RDY`=1;
* the Command register reads `0x0007`, so I/O decode, memory decode and bus mastering are all on.

The driver therefore always takes the `EN`=1, `RDY`=1 path of the state table: it clears `EN` and observes `RDY`=0 before it programs anything of its own.

Routes for hardware remain open:
1. the firmware never bus-mastered the function, with platform evidence;
2. a firmware that documents quiescing the controller before `ExitBootServices`.

## Waits

Every wait in the driver polls a register or a completion entry (`nvme::wait`). It ends on the first of these:

1. **The HPET deadline.** `klib::nvme::wait_ms` for a command: `FLUSH_MS` (10 s) for an I/O Flush, `COMMAND_MS` (1 s) for any other. `Cap::ready_ms` for an `RDY` transition. The deadline is never shortened. A command whose wait reaches its deadline gets one more wait of the same length (see "Timeouts"), so a command waits at most `WAITS` (2) times its deadline.
2. **The frozen-clock watchdog.** One million consecutive identical HPET readings end the wait, with `nvme: the HPET is frozen` in the log. The HPET runs at 10 MHz or more (HPET 1.0a, 2.3.9.1), so two polls see the same value only within one tick of at most 100 ns, and a running counter never reaches the threshold. This is the bounded watchdog that P7-USB-Readiness.md asks for, with a threshold derived from the HPET's minimum rate rather than measured.

Waits **do not yield**. A disk request reaches the driver inside `klib::dsk`, which the kernel runs with interrupts off (`api/dsk.rs`, `d()`) and which has no drive locks. A yield there would let another task into the same disk structures. The driver therefore polls with interrupts off for the length of one command. This is how conflict 1 of P7-Block-Readiness.md is resolved for NVMe. The cost is a missed timer tick or two per command on QEMU. A stuck read or write can hold interrupts off for up to 2 s, and a stuck flush for up to 20 s, after which the controller goes offline and no further command waits. The start-up waits run on Adam with interrupts on.

## Timeouts

Decision I99. On QEMU, a command lasts as long as the host takes to serve the image file. A flush writes back the host's file cache, and with several QEMU guests on one host, a flush or even a one-block write has taken more than 1 s. The NVMe specification gives Flush no time bound. Before I99, one such command took the controller offline for the rest of the boot.

The policy is `klib::nvme::wait_ms` and `WAITS`, with host tests (`command_waits`):

* An I/O Flush waits `FLUSH_MS` (10 s). Every other command, admin or I/O, waits `COMMAND_MS` (1 s). Admin opcode 0 (Delete I/O Submission Queue) is not a flush.
* A wait that reaches its deadline gets one more wait of the same length. The second wait is the retry. The command is not resubmitted and not aborted. It is still the same submission, with the same command identifier, so a late completion is its own completion and `Queue::complete` matches it as usual. The driver writes the submission doorbell again with the same tail. A doorbell write that does not move the tail announces no new entry, so it adds no command; it only repeats the announcement of this one.
* The retry logs one line, `nvme: <admin|I/O> opcode <op> cid <cid>: no completion in <ms> ms; waiting once more`. When the second wait also ends without a completion, the command fails with `command timed out` and the controller goes offline, as before.
* A frozen clock is not retried. Its wait ends with `nvme: the HPET is frozen`, and the controller goes offline at once.

Why not resubmit or abort? A second submission of the same command would leave two copies outstanding. The first copy's late completion would then arrive while the driver waits for the second, which needs stray-completion handling that the one-command-at-a-time driver does not have. An Abort is an admin command with its own completion and timeout, and the controller may decline it ("Abort Command Limit Exceeded", or the command not aborted), so the driver would still have to wait. Waiting longer on the same submission is the smallest correct form.

Bounds per command before the controller goes offline: 2 s for a read, write or admin command, and 20 s for a flush. A request is split into commands of at most 128 KiB; each has its own bound. A single slow flush therefore stays well inside the 120 s of an AD15 step (`docs/AD15-Agent.md`), and an AD19 staging (`docs/AD19-Update.md`) still fails with `E_IO` only after a flush has waited 20 s. These figures hold for QEMU's NVMe model (D16).

## Error vocabulary

`klib::dsk` sees only `'Drv'` and `'BlkDev'`:

* A request outside the namespace or the partition is `'Drv'`. `klib::dsk` checks the partition bound and the device size, and `blk::Dev::check` the namespace (`impl From<blk::Error> for Throw`).
* Every device failure is `'BlkDev'`: a timeout, a frozen clock, a refused completion, a non-success status (its `SCT`, `SC` and `DNR` are logged), a fatal status or an all-ones register.

A command is never resubmitted; a timeout gets one more wait (see "Timeouts"). A non-success status fails only that command: the completion was consumed, so the queues stay consistent and the controller stays online. Any other failure (a timeout after both waits, a frozen clock, a refused completion) takes the controller offline for the rest of the boot (see "Failure and quarantine"). An offline controller refuses every request before it touches the bounce buffer.

## Failure and quarantine

One controller takes all 38 pages allowed by `Owner::Nvme`. The live installer divides that allowance equally among the mapped controllers, rounding down. Each needs six fixed pages and at least one bounce page, so at most five fit. Each region has this layout.
* page 0: the admin SQ;
* page 1: the admin CQ;
* page 2: Identify;
* page 3: the I/O SQ;
* page 4: the I/O CQ;
* page 5: the PRP list;
* page 6 through the end of the region holds the bounce buffer. The driver limits each command to the smaller of the controller limit and the buffer capacity (128 KiB with one controller).

Its pages are never freed. The queue sizes are checked before they are allocated. On a failure after the controller is enabled, other than an error status, the driver clears bus mastering (`disable_master`, or `disable` if that fails), marks itself offline and keeps the region owned. Since no re-initialisation exists, a stop proof is never needed to reuse memory, and none is attempted after a failure. A failure before the region is allocated only clears bus mastering. When the disk has no usable GPT, or a GPT with no mountable RedSea partition, the controller is idle but unusable. The driver then deletes the empty `BDT_ATA` device and takes the controller offline, unless drive `L` serves the SDK namespace ([AD17-SDK.md](AD17-SDK.md)), which keeps it online. Only the first NVMe function is used; each further one is logged as `nvme: ignored, one controller only`.

## High BARs

OVMF places the controller's 64-bit BAR0 at `0xC000000000`, above the identity map (`MAPPED_TOP`), even with `-fw_cfg opt/ovmf/X-PciMmio64Mb=0`. `paging::init` therefore keeps two zeroed table pages, a PDPT and a page directory, at the end of its page-table carve. `paging::map_mmio` uses them for regions that lie wholly above the identity map, each inside one 1 GiB-aligned gigabyte, and all in the gigabyte of the first. It creates new identity leaves with PWT and PCD set (PAT index 3, checked strong UC). A later region may reuse a leaf only when it is already that same UC identity leaf: on q35 with NVMe and xHCI (#29), OVMF puts both 64-bit BARs into one 2 MiB leaf. The existing checks still run first: the memory map, the frame buffer, the page tables, the DMA reservation, the kernel image, and the seal while APs share the tables. No alias is added. A high region in another gigabyte is refused.

## Start-up sequence (implemented)

| Step | Where | What |
|---|---|---|
| 1 | `main`, after `task::init`, before `mp::start` | `nvme::attach(&boot)`: scan, admission, `claim`, `probe_bars`, `map_bar(0)` and `enable_decode`. Mapping must precede the APs, which seal page-table changes. |
| 2 | `adam()`, right after `interrupts::enable()`, the RAM disk mounted | `nvme::start()`: `Cap::decode`, `version`, then the state table: `EN`=1 is cleared only after `RDY`=1, and `RDY`=0 is awaited within `ready_ms`. Allocate the 38 pages, write `AQA`, `ASQ` and `ACQ`, `enable_master`, write `CC_ENABLE` and await `RDY`=1. |
| 3 | same | Identify Controller and Namespace 1, then Create I/O CQ 1 and SQ 1, one command at a time on the admin queue. |
| 4 | same | `blk::drives` reads the GPT through the driver. Then, under `without_interrupts`, a `BDT_ATA` device is made in slot `C` with `max_blk` = `NSZE` − 1, and `gpt_drvs_add` mounts its RedSea partitions as drives C to L (C to K beside the SDK's drive L), each with its Rust-owned bound. A partition past the last free letter is not mounted; the drives before it stay. |
| 5 | any task, through `BlkRead` and `BlkWrite` | `klib::dsk` checks the drive, its bound, the read-only state and the device size. A hardware device is served only through a drive with a bound, so a device that HolyC code builds in a freed slot is refused with `'Drv'` (`hw_replacement_device_is_refused`). `klib::dsk` then calls `Ctx::hw` (`nvme::io`), which serves only the registered `CBlkDev` pointer; `BlkDevDel` clears that pointer (`nvme::forget`), so the check is not by pointer identity alone. `BlkWrite` is a `Write` then a `Flush`. `io` splits a request with `chunks` at `MAX_TRANSFER` and copies through the bounce buffer with `MemCpy`. Each chunk gets PRPs from `prp`, a `Sqe::rw`, and a completion checked by `Queue::complete`. `Flush` sends `Sqe::flush` only when `VWC` is set. |

The side table of conflict 2 is a single `CBlkDev` pointer, because one controller and one namespace are supported. A namespace with 4096-byte blocks, more than `i64::MAX` blocks, or no GPT gets no drives. A namespace with no MBR signature in LBA 0 (`Gpt(NoMbr)`) is a blank disk: the controller stays online, with no drive, for the installer ([P7-Install.md](P7-Install.md)); any other table failure takes it offline, unless the SDK is mounted.

## NVMe QEMU fixture and oracles

`py -I tools/scripts/test_nvme.py` runs the acceptance boots, one QEMU at a time, under `-accel whpx` unless `TOS_QEMU_ARGS_BASE` says otherwise. Each run is recorded in `target/runs/`.

**The image.** `py -I tools/scripts/mknvme_fixture.py make target/nvme/disk.img` writes a 64 MiB image:
* a protective MBR, then the primary and backup GPT headers and entry arrays, written with zlib's CRC32 independently of `klib::gpt`;
* a non-RedSea partition 1 at blocks 64 to 127;
* partition 2 at blocks 2048 to 67583, holding a RedSea file system formatted in place by `redsea_mkiso.build_volume`, with `Fixture.TXT`.

It also records the SHA-256 of every byte outside partition 2. `check` verifies that hash and looks for a given text inside partition 2. Both commands refuse any path that is not a regular file under `target/`.

**The device.** `-drive file=<img>,format=raw,if=none,id=nv0 -device nvme,serial=p7nvme0,drive=nv0`. The QEMU defaults apply: `write-cache` auto, which reports `VWC`, and `mdts=7`.

| Run | Build and image | Oracle in the serial log |
|---|---|---|
| 1 | `KERNEL_NVME=qemu`, fixture, a test program | `nvme: admitted by the QEMU development route`; `sn=p7nvme0 ... max=131072 nn=256 vwc=1 ns1 blocks=131072 blk=512`; `nvme: 1 of 2 partitions mounted`; `fixture=P7 NVMe fixture: read from partition 2` (`FileRead("C:/Fixture.TXT")`); `written` after `FileWrite("C:/Persist.TXT", ...)`; `past end throws 767244` (`'Drv'`) for a `BlkRead` one block past the drive. |
| check | host | `fixture check ok`: the written text is in partition 2, and every byte outside it is unchanged. |
| 2 | `KERNEL_NVME=qemu`, the same image, a new QEMU process | `persist=P7-NVMe-persist-ok`: the file written by run 1 reads back. |
| 3 | `KERNEL_NVME=qemu`, a blank 16 MiB image | `nvme: no drives` (`Gpt(NoMbr)`), and the desktop's `prompt`. |
| 4 | the default build, the fixture | `nvme: refused, firmware quiescence unproven` and `prompt`. |
| 5 | `KERNEL_NVME=qemu`, a corrupt fixture (`make-corrupt`: both GPT header CRCs broken) | `nvme: no drives: Gpt(Corrupt)`, `nvme: offline`, and `prompt`. The SHA-256 of the whole image file, taken just before and just after the boot, is the same (`corrupt image unchanged, sha256 ...`), so the image is byte for byte unchanged. |
| 6–11 | `KERNEL_NVME=qemu` and `KERNEL_NVME_FAULT=<fault>`, the fixture, a program that reads the drive's first block twice | See "Fault injection" below. |

`cache=unsafe` is never used, because it discards flushes. The fixture's `mdts=2` variant and a controller without `VWC` are not run. QEMU's model always reports `VWC`.

**A degraded table cannot reach the kernel through QEMU.** An image whose primary GPT header alone is broken is repaired by OVMF from the backup before the kernel runs. OVMF writes the image, so the kernel sees a valid table and mounts the drive writable. This was observed in run `20261209-175831-22360-0`: the drive was mounted with `read_only=false` and a write landed on the image. EDK2's partition driver restores the bad copy of a GPT from the good one. The read-only mount of a degraded table is therefore tested on the host only (`gpt_degraded_read_only` in `klib/tests/dsk.rs`). The boot oracle uses a table with both copies broken, which the firmware cannot repair.

## Fault injection

QEMU's NVMe model cannot inject faults, so the driver can inject one itself in a development build. `KERNEL_NVME_FAULT=<fault>` is read at build time. It is honoured only with `debug_assertions`, so release builds compile it out, and only after `KERNEL_NVME=qemu` admission. `run_kernel.py` records it in `run.json`. Once the drives are mounted the fault is armed (`nvme: fault <f> armed for the next I/O command`). The first I/O command after that takes the fault (`nvme: injecting fault <f>`); admin commands are never faulted. The program then reads the drive's first block twice, and catches and prints each exception (`'BlkDev'` prints as `7665446B6C42`).

| Fault | What is injected | Oracle (runs of `test_nvme.py`) |
|---|---|---|
| `timeout` | The doorbell is not rung in either wait, so the command never completes | `first throws 7665446B6C42`, `no completion in 1000 ms; waiting once more`, `command timed out`, `nvme: offline`, `second throws 7665446B6C42` |
| `frozen` | The doorbell is not rung, and the wait reads a stopped clock | `first throws ...`, `nvme: the HPET is frozen`, `nvme: offline`, `second throws ...`, and no `waiting once more` |
| `slow` | The doorbell is rung only by the retry, so the command completes in its second wait | `nvme: I/O opcode 0x2 cid ...`, `no completion in 1000 ms; waiting once more`, `first ok`, `second ok`, and no `nvme: offline` |
| `cid` | The completion's command identifier is changed before `Queue::complete` sees it | `first throws ...`, `completion refused`, `nvme: offline`, `second throws ...` |
| `status` | The command names namespace `0xFFFF`, so the device answers with an error status | `first throws ...`, `nvme: status sct=0 sc=0xb dnr=true` (Invalid Namespace or Format), `second ok`, and no `nvme: offline` |
| `offline` | The controller is taken offline before the command | `first throws ...`, `nvme: offline`, `second throws ...` |

`sdkwrite` is not armed and is not one of these runs: once the SDK namespace is mounted, the driver writes its block 0 through `rw_ns` directly, past every bound of `klib::dsk`, and logs the refusal (`nvme: sdk: injected write of lba 0: Err(BlkDev)`); `test_sdk.py` uses it ([AD17-SDK.md](AD17-SDK.md)).

Every fault run reaches `=== end`, so no path hangs. A timeout takes about two seconds, both waits of a read; a slow command about one. The out-of-range path ends in `'Drv'` in run 1.

## Acceptance of #24

| Criterion | Evidence |
|---|---|
| Initialize emulated NVMe controller, queues and namespace | Run 1 logs the state OVMF left (`cc=0x460001 csts=0x1`), then the reset and enable, `sn=p7nvme0 ... nn=256 vwc=1 ns1 blocks=131072 blk=512` after Identify, I/O queue creation, and the mounted partition. |
| Validate queue/data lengths and DMA ownership; bound completion and error paths | The host tests of `klib::nvme`, `klib::dma` and `klib/tests/dsk.rs` (`hw_device_dispatch`, `hw_replacement_device_is_refused`, `blk_error_throws`) cover the lengths, the 38-page owned region and the bounds. In boots: `'Drv'` past the drive (run 1); no drive and offline on a blank or corrupt disk (runs 3 and 5); each fault path of "Fault injection" ends in `'BlkDev'`, offline or still online as specified, and never hangs (runs 6–11). |
| Read/write/flush disposable NVMe image and verify persistence after reboot | Run 1 writes with `BlkWrite` (a write then a Flush). The host check passes. Run 2, a new QEMU process, reads the file back. All runs use image files under `target/`. |
| Exact validation evidence and documents | This section, the run records of `test_nvme.py` in `target/runs/`, and the PR description. |

**Handed on to phase 8.** Admission of a real controller (I43) stays refused. It needs a route that proves firmware quiescence, which only real machines can show (phase 8, #31). No Snoop behaviour on hardware belongs there too. This is not a criterion of #24, whose acceptance asks for the emulated controller.

## Open gates

1. **Admission on hardware**, in phase 8 (see "Acceptance of #24").
2. **Yielding waits.** Drive locks in `klib::dsk` and a narrower interrupt exclusion would let device waits yield (conflict 1 of P7-Block-Readiness.md). Until then, waits poll with interrupts off. This is shared disk-layer work for #23 and later, not an NVMe gap: NVMe's waits are bounded at one second per command.
3. **Several controllers or namespaces**, 4096-byte namespaces as compatibility drives, and re-initialisation after a failure.
