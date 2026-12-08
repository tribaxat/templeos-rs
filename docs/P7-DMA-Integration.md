# P7 DMA allocation and NVMe runtime integration

This document is part of [issue #24](https://github.com/AMisljenovic/templeos-rs/issues/24). It proposes the shared pinned DMA memory contract that NVMe, AHCI ([#23](https://github.com/AMisljenovic/templeos-rs/issues/23)) and xHCI ([#25](https://github.com/AMisljenovic/templeos-rs/issues/25)) need. It also gives the exact order in which the NVMe driver will use the merged `kernel::pci` and `kernel::paging` interfaces, and the QEMU fixture and oracles for NVMe acceptance. It is a checkpoint, not an implementation. No kernel code changes here, and nothing has been booted. Three markers are used below:

* **Current** means behaviour of `origin/main` at `14d1ea5`, read in the source for this document.
* **Implemented** means code on the branch that carries this mark: the reservation, its caps and `alloc` API, the `map_mmio` check, and the NVMe admission refusal. These have host tests or pass the kernel build and lint. No boot has run them yet.
* **Proposed** means a contract that no code implements yet.
* **Assumption** means a hardware or firmware fact that no source read here settles. The first authorised boot or the hardware validation of #31 must check it.

The block-level read, write and flush semantics are in [P7-Block-Readiness.md](P7-Block-Readiness.md). The PCI and MMIO rules are in [P7-PCI-Host.md](P7-PCI-Host.md). The NVMe values and queue bookkeeping are in [P7-NVMe-Host-Logic.md](P7-NVMe-Host-Logic.md). The interfaces of #22 PR81 (drive side table, hardware dispatch in `klib::dsk`) are not merged, so this document does not use them, and block integration is not claimed. Unmerged PR100 is not used either.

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

## What exists today (current)

**The original has no DMA allocator.** Every TempleOS 5.03 disk path is polled PIO (`Kernel/BlkDev/DskATA.HC`). `Mem32DevAlloc` (`Kernel/Mem/MemPhysical.HC:58`) allocates 32-bit *address space* for device registers, not RAM. Its own comment says "Doesn't work. Not used." `Mem64DevAlloc` (`MemPhysical.HC:108`) takes 1 GiB of address space below `dev.mem64_ptr` and marks it uncached for MMIO. Neither function hands memory to a bus master, and the Rust kernel exports neither. There is therefore no compatibility behaviour to reproduce, and the contract below is a modern-profile design.

**The pool allocators do not suit DMA.**

* `klib::mem::mem_pag_alloc` (`MemPagAlloc`, `Kernel/Mem/MemPag.HC:11`) works in 512-byte units (`MEM_PAG_BITS` = 9). Its blocks are only 512-byte aligned. The block's first 24 bytes are the `CMemBlk` header, which `mem_pag_free` reads back, so they cannot hold device data. It may return more than was asked for. It takes from the top of a free block, so its addresses depend on what was freed before. A 4 KiB-aligned region would have to be carved out of a larger block, and its address width could not be chosen.
* `kernel::mem::malloc_aligned` and `calloc` throw `'OutMem'` on failure instead of returning an error. The Rust global allocator (`AdamHeap`) uses Adam's data heap. Neither carries an address limit or an owner.
* Both pools belong to HolyC as well (`sys_code_bp`, `sys_data_bp`). HolyC code can allocate and free from them at any time, and can write any memory. A DMA buffer taken from them would share fate with HolyC heap corruption. No allocator can make that an isolation boundary in the compatibility profile. A separate reservation at least keeps the heaps from ever handing those bytes to another user.

**The memory map, paging and the heaps.**

* `paging::init` removes its page tables from the front of the first conventional descriptor at or above 1 MiB that is large enough, before the heaps exist. It identity-maps at least 4 GiB, plus RAM and the frame buffer, with write-back 2 MiB pages (leaf flags `0x87`).
* `mem::init` gives the heaps only `CONVENTIONAL` memory above 1 MiB. Boot-services, loader, ACPI and runtime memory are never reused.
* `paging::map_mmio` makes a BAR's 2 MiB leaves strong UC through PAT index 3. It first checks that no RAM, firmware memory, kernel image, page tables or frame buffer shares those leaves. Memory with no descriptor (a gap) is accepted. Its safety contract requires the memory map to be unchanged since `paging::init`.

**PCI (current).** `pci::scan`, `Device::claim`, `Device::probe_bars` and `Device::map_bar` exist, and no boot path calls them.

* `claim` and `probe_bars` are `unsafe`. Their caller must already have quiesced the function and its firmware owner, and must have proved that no DMA is in flight (`kernel/src/pci.rs:154-158`, `:185-188`).
* `probe_bars` restores the original Command register when it finishes, so memory decoding is whatever the firmware left.
* `map_bar` changes only the page tables.
* The owned Command stages are merged (PR100): `unsafe enable_decode` (memory decode on, bus mastering, I/O decode and INTx off), `unsafe enable_master` (bus mastering only, after `enable_decode`), `disable_master` (bus mastering off, decode kept) and `disable` (decode and mastering off). Their safety contracts and semantics are in `kernel/src/pci.rs` and [P7-PCI-Host.md](P7-PCI-Host.md). Clearing bus mastering never proves DMA has drained. `enable_decode` is not firmware takeover and does not establish initial quiescence. No boot path calls any of them.

**Start-up order (current, `kernel/src/main.rs`).**

1. `main` keeps `BootInfo` as a local value on the boot stack.
2. `bring_up(&boot, ..)` runs `mem::init`, ACPI, the interrupt controllers and the tick with interrupts off.
3. `task::init` runs, then the RAM disk takes `boot.image`.
4. `task::run_on_adam_stack(adam)` switches stacks and never returns.
5. `adam()` enables interrupts as its first statement (`main.rs:364-365`). Yielding works only from there on.

Nothing after `bring_up` keeps a reference to `boot`.

**Time (current).** `timer::hpet()` reads the HPET main counter and `timer::hpet_after(us)` gives a deadline in HPET ticks. Nothing detects a counter that has stopped: a frozen HPET makes every such deadline last forever. `timer::busy` spins without yielding.

**Firmware NVMe driver (current upstream EDK2, not the bundled build).**

* `NvmExpressDxe` registers `NvmeShutdownAllControllers` (`NvmExpressHci.c:985`) only through the Reset Notification protocol (`NvmExpressHci.c:1132-1151`). That hook runs on a system reset, not at `ExitBootServices`.
* Neither file registers an `ExitBootServices` event.
* So, as far as this source shows, a controller that OVMF drove can still be enabled at `ExitBootServices`, with bus mastering set and its admin queues in firmware memory.
* **Observed (bundled OVMF, QEMU 11.1.0, one boot):** run `target/runs/20261208-074543-34772-0` of PR111 head `5e7b3c1` attached `-device nvme,serial=tos` to a blank 16 MiB raw image under `-accel whpx`. The read-only scan logged `nvme: refused, firmware quiescence unproven bdf=Bdf { bus: 0, device: 4, function: 0 } cmd=0x0007`. So the firmware left I/O decode, memory decode and bus mastering all set at `ExitBootServices`. The desktop booted and the image was still all zeros afterwards. This is one QEMU observation, not proof about other firmware.

## Shared DMA contract (implemented, unbooted)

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

  | Owner | Pages | What it holds |
  |---|---|---|
  | NVMe | 72 | 70 needed: 6 queue/Identify/PRP-list pages plus 64 bounce pages, see "NVMe budget" |
  | AHCI | 72 | Proposed for #23 to confirm |
  | xHCI | 112 | Proposed for #25 to confirm. It covers rings, contexts, scratchpads and bounce buffers |

  The caps total 256 pages. They are proposals: #23 and #25 may trade pages, but the total stays at 1 MiB.
* HD Audio and virtio-net have no `Owner` and no cap. Their merged requirements do not fit beside the merged consumers' requirements; see "Adding HDA and virtio-net: budget conflict". Until owners choose smaller bounded profiles, neither can allocate. The 1 MiB ceiling does not grow.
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

### Adding HDA and virtio-net: budget conflict (checkpoint, no cap change)

Issues #27 (HDA) and #53 (virtio-net) need an `Owner` and a cap. The figures below are what each consumer needs at its largest merged profile; unmerged numbers are marked as such.

| Owner | Pages needed | Source | Coupling in merged code |
|---|---|---|---|
| NVMe | 70 | "NVMe budget" below: 6 queue/Identify/PRP-list pages plus 64 bounce pages for `klib::nvme::MAX_TRANSFER` = 256 KiB | Cap 72 |
| AHCI | 65 | [P7-AHCI-Host.md](P7-AHCI-Host.md), "Copied DMA layout": 1 metadata page plus 64 bounce pages for the 256 KiB profile | `klib/src/ahci.rs` tests allocate a 72-page run (`PortDma::pages(71 * 4096)`, `PAGES - 72`) |
| xHCI | ≤ 112 | [P7-USB-Capabilities.md](P7-USB-Capabilities.md): `admit` refuses peak plans above 112 pages. Unmerged PR145 measures 7–60 infrastructure pages, with payload pages separate | `klib::usb::capability::DMA_PAGE_CAP = 112`, tested at exactly 112 |
| HDA | 48 | [P7-Audio-Integration.md](P7-Audio-Integration.md), "HDA-specific DMA accounting": 1 control page (CORB, RIRB, 64-entry BDL) plus 47 PCM pages for `MAX_TONE_MS` = 1000 at 48 kHz, 16-bit stereo (192,000 bytes) | None; no `Owner` |
| virtio-net | 195 (256 entries) or 25 (32 entries, unmerged PR144 proposal) | [AD13-Net-Device.md](AD13-Net-Device.md): `Queue::new` accepts 1–256 entries. PR144 measures 195 pages at 256 entries and 25 at 32, and proposes a 32-page cap | None; no `Owner` |

With virtio-net at its 32-entry proposal, the needs total 70 + 65 + 112 + 48 + 25 = **320 pages, 64 more than the 256-page reservation**. At 256 entries virtio-net alone needs 195. So no split of 256 pages keeps every merged profile:

* Lowering NVMe below 70 or AHCI below 65 removes part of their 256 KiB bounce buffer.
* Lowering xHCI below 112 refuses plans that `DMA_PAGE_CAP` admits today.
* Lowering HDA below 48 refuses the merged 1 s tone.

Each of these is a support reduction that only the owning issue may choose. This checkpoint therefore leaves `klib::dma` unchanged: three owners, caps 72/72/112.

**Bounded choices that would close the gap** (arithmetic only, none chosen):

| Choice | Owner decides | Pages saved |
|---|---|---|
| A. NVMe `MAX_TRANSFER` 256 → 128 KiB: 6 + 32 = 38 pages, cap 38 | #24 | 34 from cap 72 |
| A. AHCI transfer profile 256 → 128 KiB: 1 + 32 = 33 pages, cap 33 | #23 (`ahci.rs` tests change) | 39 from cap 72 |
| B. xHCI ceiling lower than 112 | #25 (`DMA_PAGE_CAP` and its tests change) | 112 − new ceiling |
| C. HDA `MAX_TONE_MS` 1000 → 500: 1 + 24 = 25 pages (96,000 PCM bytes) | #27 (decision 13 records the 1 s bound) | 23 |
| D. virtio-net bounded to 32 entries, cap 25 rather than the proposed 32 | #53 | 7 against the 32-page proposal |

Choice A alone gives 38 + 33 + 112 + 48 + 25 = 256 exactly: HDA keeps its 1 s tone, xHCI keeps 112, and virtio-net is bounded to 32 entries, with no spare page in any cap. A only lowers throughput, not function: the block contract already splits every request at the controller limit and bounces it through driver memory (P7-Block-Readiness.md, "Operations"). With caps equal to needs, an owner that quarantines pages cannot initialise again in the same boot. That fails closed, as "Allocation, ownership and budget" requires.

Once the owners agree on a set of choices, the change here is small. Add `Owner::Hda` and `Owner::Net`, set the five caps to the agreed figures with a total of 256, and extend the host tests:

* each owner's cap;
* a full pool;
* isolation between owners;
* quarantine counted against the cap;
* fragmentation.

### Coherence and ordering

* **Assumption:** x86 PCI and PCIe bus masters snoop the CPU caches for write-back memory, unless a transaction sets the PCIe No Snoop attribute. So no cache flush is needed around DMA to write-back pages. QEMU's device models access guest RAM directly and are coherent by construction. For physical hardware, #31 must confirm that the controller does not use No Snoop for these transfers, or the driver must clear Enable No Snoop in the PCIe Device Control register. Either step needs PCIe capability access, which `kernel::pci` does not offer yet.
* **Proposed publication order** for one command:
  1. Write the 64-byte submission entry into the queue page with volatile stores.
  2. `compiler_fence(Release)`.
  3. A volatile 32-bit write of the new tail to the doorbell in UC MMIO.

  The x86 memory-ordering rules forbid reordering a write with older writes, except for non-temporal and fast-string stores. The doorbell therefore cannot overtake the entry. The source is Intel SDM Volume 3A, "Memory Ordering" in the multiple-processor management chapter; the section number was not rechecked in this pass. The fence stops the compiler, not the CPU. Fast-string copies (`rep movsb`) into a submission entry are not used.
* **Proposed consumption order:** volatile-read the completion's dword 3 and compare its phase tag. Then `compiler_fence(Acquire)`, then read the rest of the entry. Bounce data is read only after the matching completion has been consumed. On x86, loads are not reordered with other loads, so no CPU fence is needed.
* MMIO registers are accessed only through `map_bar`'s UC pointer, with volatile 32-bit accesses. The 64-bit registers `CAP`, `ASQ` and `ACQ` are accessed as two 32-bit halves, low then high. **Assumption:** the controller accepts split 64-bit accesses. QEMU's NVMe model does.

### Waits: deadline and progress budget

Every wait in the driver polls a register or a completion entry. It ends on the first of three limits:

1. **The HPET deadline.** This is the normal limit: `COMMAND_MS` for a command, and `Cap::ready_ms` for an `RDY` transition. These deadlines are never shortened, and they are measured from the first poll.
2. **The frozen-clock watchdog.** It counts consecutive polls that read the same HPET value. Any change of the counter resets the count. When the count reaches its threshold, the wait ends with `ClockFault`, not `Timeout`. This is the secondary finite polling budget that [P7-USB-Readiness.md](P7-USB-Readiness.md) ("Clock failure") already requires.
   * The threshold is the one shared value that the USB readiness gate assigns to a calibrated measurement. It must be set conservatively enough that a running HPET never reaches it.
   * This document invents no value for it. Until the shared value exists, the NVMe driver is not enabled.
3. **Yielding.** The wait yields between polls with interrupts enabled, so it can only run in a task context (see "Where the driver starts").

A `ClockFault` is handled like a timeout that cannot be recovered. No stop transition can be shown without a working clock, so the driver clears bus mastering, quarantines every region it owns, and marks the device `Offline`. This also applies during reset and recovery waits.

### Error vocabulary

The driver maps its failures onto the block contract's errors as follows:

| Driver condition | Block error |
|---|---|
| `alloc` failed | `NoMemory` |
| HPET deadline passed | `Timeout` |
| `ClockFault` | `Offline`; the device is taken offline, and the log names the clock fault |
| NVMe status of type 2 (media and data integrity) | `MediaError` |
| `CSTS.CFS` | `DeviceFault` |
| A register reading all ones, an undefined controller state, or a device already marked offline | `Offline` |
| `klib::nvme::Error::Protocol`, or any other non-success completion | `ProtocolError` |

The raw status code type, status code and `DNR` are logged. Read retries, at most three, happen only when `DNR` is clear and the completion was not a protocol error.

## NVMe controller states and the stop proof (proposed)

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

## Admission: when the driver may touch the controller (refusal implemented)

`Device::claim` and `Device::probe_bars` require, from their caller, a function that is already quiescent with no DMA in flight. That includes the firmware's use of it. `map_bar` requires a quiescent device too.

* An `ExitBootServices` call does not establish this. Upstream EDK2's NVMe driver installs no `ExitBootServices` handler (see "Firmware NVMe driver").
* A reset by this driver does not establish it either. The reset needs MMIO, so it can only happen after the unsafe calls; it cannot justify them afterwards.
* That firmware queue memory is never reused by the heaps is not enough either. Firmware commands may target other memory, and the controller may still be writing.

**No proven admission route exists today.** So `kernel/src/nvme.rs` (`nvme::start`) **refuses attachment** before any unsafe call. It runs the read-only `pci::scan`, then refuses every function classified as NVMe. It logs `nvme: refused, firmware quiescence unproven bdf=..` and returns. Firmware takeover stays an open problem, owned by #24 with the coordinator. The candidate routes, none of them accepted yet, are:

1. **The firmware never bus-mastered the function.** The scan snapshot (a read-only configuration read, `pci::scan`) shows `BME`=0. In addition, platform evidence must show that no firmware driver set it earlier this boot. Neither the snapshot alone nor a cleared `BME` proves that earlier requests drained.
2. **The firmware quiesced the controller before `ExitBootServices`.** No upstream EDK2 evidence exists for this (see above). It would need a firmware with a documented handoff.
3. **A development-only route for the QEMU fixture.** It would be selected explicitly, recorded in `run.json`, and never used on hardware. It would rest on two things:
   * The QEMU source fact above: a Controller Reset drains and cancels everything before `RDY` clears.
   * An **assumption** that OVMF has no NVMe command outstanding at `ExitBootServices`. OVMF reads disks through synchronous Block I/O during boot. This kernel's loader reads only the ESP, which is a FAT drive on another controller in the fixture. It is an assumption because the bundled OVMF build was not read.

   This route needs review and the coordinator's acceptance before any unsafe call is written for it.

## Shared edits

What is implemented, and what is left:

* **Edit 1 (`main.rs`) is in part.** `mod dma; mod nvme;` are added. `dma::init` runs just before `paging::init`. `nvme::start()` runs in `adam()` right after `interrupts::enable()`. The `'static` `BOOT` move is deferred: `nvme::start` takes no `BootInfo` while it refuses every controller. It is added when an admission route is accepted and `map_bar` needs the map.
* **Edit 2 (`paging.rs`) is in full.** `map_mmio` refuses a region that shares a 2 MiB leaf with `dma::range()`.
* **Edit 3 (`pci.rs`, the Command stages) is implemented by PR100**, with the names proposed here and an added full `disable`. Nothing calls them while attachment is refused.
* **Edit 4 (`dma.rs`) is in full**, with its page states in `klib::dma`.

The diffs below are the original proposal.

**1. `kernel/src/main.rs`: the reservation, a `'static` boot record and the start point.**

```rust
 mod pci;
+mod dma;
+mod nvme;
@@ fn main
+    // Before paging::init: map_mmio requires the map unchanged after paging::init,
+    // and the heaps (mem::init, later) must never see the DMA pages.
+    if let Err(e) = dma::init(&mut boot) {
+        log!("DMA: {e}; no controller will be started");
+    }
     let top = match paging::init(&mut boot) {
@@ fn main, after `boot.image.take()` and before run_on_adam_stack
+    // SAFETY: written once, before any task runs; never written again. Adam and the
+    // drivers only read it.
+    unsafe { (&raw mut BOOT).write(MaybeUninit::new(boot)) };
     task::run_on_adam_stack(adam)
@@
+/// The boot record, moved off the boot stack so that drivers can borrow it for 'static.
+static mut BOOT: MaybeUninit<boot::BootInfo> = MaybeUninit::uninit();
@@ extern "sysv64" fn adam() -> !
     x86_64::instructions::interrupts::enable();
+    // SAFETY: `main` initialised BOOT before switching to this stack, and nothing writes it.
+    nvme::start(unsafe { (*(&raw const BOOT)).assume_init_ref() });
```

`BootInfo` is moved, not borrowed. Its `map` is a `MemoryMapOwned` in a `LOADER_DATA` pool block, which the firmware never reclaims (`boot.rs:184`), and `image` has already been taken. `nvme::start` runs synchronously on the Adam task. At that point the scheduler is initialised (`task::init` has run) and interrupts are enabled, so its waits can yield. No work is handed to another task, and no borrowed stack value escapes. The call happens before `desk_init`, so boot is delayed by at most the bounded waits. With the driver refusing attachment (see "Admission"), it returns after the scan.

**2. `kernel/src/paging.rs`: refuse the DMA pages in `map_mmio`.** The reservation leaves a gap in the memory map, and `map_mmio` accepts gaps. Without this check, a BAR that shares a 2 MiB leaf with the reservation would make the DMA pages UC. That costs speed, not correctness, but it is never intended.

```rust
     if overlaps(root, TABLE_END.load(Ordering::Relaxed))
         || overlaps(boot.fb.base, boot.fb.base + boot.fb.size)
+        || { let (s, e) = crate::dma::range(); overlaps(s, e) }
     {
```

**3. `kernel/src/pci.rs`: owned Command control, in two stages.** These are the "owned-Command enabling API" that P7-PCI-Host.md leaves open. Each writes Command as 16 bits, so that W1C Status bits are never written. Each preserves the other bits, verifies the readback, and uses the same `with_config` transaction as `probe_bars`. `probe_bars` restores whatever Command the firmware left, so this stage exists to make `MSE` and `BME` known before the first MMIO access.

```rust
+    /// Stage 1: memory decode on (bit 1), bus mastering and I/O decode off (bits 2, 0),
+    /// INTx off (bit 10). Called after map_bar and before the first MMIO access.
+    /// # Safety
+    /// The admission conditions hold, and a mapped memory BAR exists.
+    pub unsafe fn enable_decode(&mut self) -> Result<(), Error>;
+    /// Stage 2: bus mastering on (bit 2). Called only with `EN`=0, `RDY`=0 and the
+    /// admin queue registers holding owned DMA pages.
+    /// # Safety
+    /// Every address the controller can be given is an owned DMA region.
+    pub unsafe fn enable_master(&mut self) -> Result<(), Error>;
+    /// Bus mastering off. Stops new requests; not a proof that DMA has drained.
+    pub fn disable_master(&mut self) -> Result<(), Error>;
```

**4. `kernel/src/dma.rs` (new, about 100 lines).** `init`, `range`, `alloc`, `free`, `quarantine` and the handle `Drop`, as specified above. Its bitmap and cap logic has a second user only once NVMe and either AHCI or xHCI attach. Until then it is still one small module, not a framework. Host tests for the bitmap and the caps could live in a `klib::dma` module if the coordinator prefers that split.

## NVMe runtime sequence (proposed, against merged APIs)

`kernel/src/nvme.rs` is owned by #24. Each step names the call it uses. A failure at any step logs the reason and follows "NVMe controller states and the stop proof".

1. **Find the device.** `pci::scan()`, then take the first `Function` that `klib::pci` classifies as `Controller::Nvme` (01/08/02, the same as `klib::nvme::PCI_CLASS`). Later functions are logged and ignored, since one controller is supported. With none present, log `nvme: none` and return. Log the snapshot's Command register.
2. **Admission gate.** Refuse unless an accepted route of "Admission" applies. Today none does, so the sequence ends here with `nvme: refused`. Steps 3 onward describe the path once a route is accepted.
3. **Claim, probe, map.** `unsafe Device::claim(bdf)`, then `unsafe probe_bars()`, then `unsafe map_bar(0, boot)`. The safety argument for all three is the admission route, together with CPU0 being the only CPU running (phase 6 is not merged) and no alias existing.
   * BAR0 must be a memory BAR of at least `0x1000 + 4 × stride` bytes. That holds the four doorbells of queues 0 and 1; `Cap::doorbell` checks each one against the BAR length.
   * **Assumption:** OVMF places BAR0 below `MAPPED_TOP`. A 64-bit BAR placed in a high aperture is refused by `map_mmio` and logged.
4. **Decode only.** `unsafe enable_decode()`, with readback showing `MSE`=1 and `BME`=0. No MMIO access happens before this step.
5. **Registers.** Read `CAP` and pass it to `Cap::decode`, then read `VS` and pass it to `version`. Read `CC` and `CSTS`, then follow the state table:
   * `EN`=0 with `RDY`=0 proceeds as is.
   * A reset in progress is waited out.
   * A running controller gets `EN`=0 and an observed stop transition.
   * An unresolvable or undefined state, a shutdown state, all-ones reads, or a deadline or clock fault ends with the device `Offline`. Nothing of ours has been allocated at this point, so nothing needs quarantining yet. Bus mastering is already off from step 4.
6. **Admin queues.** `dma::alloc(Nvme, 2)` gives the admin submission and completion pages. `Cap::entries(64)` gives the entry count. With `EN`=0 and `RDY`=0, write `AQA` (from `aqa`), then `ASQ` and `ACQ`. Only now, `enable_master()`.
7. **Enable.** Write `CC_ENABLE` and wait for `RDY`=1 within `ready_ms`. `CFS`, a deadline or a clock fault now leaves the controller in the `EN`=1, `RDY`=0 state, where clearing `EN` is undefined. So the driver does not write `EN`=0. It clears bus mastering, quarantines both pages, and marks the device `Offline`.
8. **Identify.** `dma::alloc(Nvme, 1)` gives one page, used once for `Sqe::identify(.., CNS_CONTROLLER, ..)` and then for namespace 1 with `CNS_NAMESPACE`. Each command goes through `Queue::submit`, the publication order and the doorbell, then polls `Queue::complete` under "Waits". The pages are parsed with `identify_ctrl` and `identify_ns`.
9. **I/O queues.** Two more pages. `Sqe::create_cq(.., qid 1, ..)` first, then `Sqe::create_sq(.., qid 1, .., cqid 1, ..)`.
10. **Data path.** One PRP-list page and 64 bounce pages. Each request is checked with `Ns::dev(..).check`, split with `chunks(lba, count, ns.max_blocks(&ctrl))`, and turned into `prp(bounce, len, list_page)` and `Sqe::rw`. One command is outstanding at a time. `flush` sends `Sqe::flush` only when `ctrl.volatile_cache` is set.
11. **Failure while running.** A command error, deadline or `Protocol` result with the controller at `EN`=1, `RDY`=1 leads to the stop transition: write `EN`=0, then observe `RDY`=0.
    * On success, the regions may be freed, and the driver may re-initialise once from step 5, reusing the same regions.
    * Any other ending clears bus mastering, quarantines every NVMe region, and marks the device `Offline`.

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

No VM was started for this document. #14 holds the VM lease, and #32 owns isolated run directories and the image-path guard.

These runs need three things first: an accepted development admission route (route 3 under "Admission"), the shared watchdog threshold, and shared edit 1. Without them, the only valid oracle is the refusal line. Without #22, `BlkRead` cannot reach the NVMe disk. The kernel log lines named here are proposals for `nvme::start` and a development-only self-test.

The commands below fit the existing `run_kernel.py`:

* It takes extra arguments from `TOS_QEMU_ARGS`, split on spaces, so no path may contain one.
* It uses `-m 2048` and the default `pc` machine.
* It stops at `Reboot;` because of `-no-reboot`.

Persistence is therefore tested across two separate QEMU processes on one image file, which is a stronger test than a warm reboot.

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

**QEMU facts the oracles rely on** (upstream master, to be confirmed for 11.1.0):

| Fact | Source |
|---|---|
| `VS` is 1.4 | `ctrl.c:224`, `NVME_SPEC_VER 0x00010400` |
| `CAP.TO` is 0xF (7.5 s); `MQES` defaults to 0x7FF; `DSTRD` is never set, so it is 0 | `ctrl.c:9438-9440`, `:9853` |
| `MDTS` defaults to 7 | `ctrl.c:9833` |
| `NN` is `NVME_MAX_NAMESPACES` (256) | `ctrl.c:9412`, `hw/nvme/nvme.h:28` |
| Identify Controller always reports `VWC` present | `ctrl.c:9425` |
| `write-cache` sets only whether the backend's cache is enabled | `hw/block/block.c`, `blkconf_apply_backend_options`. The Get Features answer for the volatile write cache follows it (`ctrl.c:6531`) |
| A `logical_block_size` larger than `physical_block_size` is refused with "logical_block_size > physical_block_size not supported" | `block.c`, `blkconf_blocksizes` |

**Oracles.** The serial log is the evidence; reaching the desktop is not.

| Step | Expected log and host check |
|---|---|
| No admission route | `nvme: refused, firmware quiescence unproven`. No `claim`, no BAR probe, no MMIO. The compatibility gates are unchanged. |
| Init | `nvme: bdf=…` with the snapshot Command, BAR0 base and size; `cmd mse=1 bme=0` after `enable_decode`; the initial `CC.EN`/`CSTS` state and the action taken; `vs=1.4`; `mqes=2047 to=15 dstrd=0` and the raw `CAP`; `sn=p7nvme0`; `mdts=7 max=262144`; `nn=256 vwc=1`; `ns1 blocks=131072 blk=512`. No `Offline` line. |
| Read | CRC32 of LBAs 0–1099, read as three commands (512, 512 and 76 blocks), equals the generator's value for A. A read at LBA 131071 with count 2 gives `OutOfRange` and no command is submitted. |
| Write and flush | Pattern B(i), A with `"P7NW"`, is written to LBAs 4096–4695 (600 blocks, two commands). Then a Flush command is sent and completes: `flush ok (command)`. The run ends with `Reboot;`. |
| Host check | In `disk.img`, LBAs 4096–4695 hold B. Every other byte equals the generator's A, checked by CRC32 of `[0, 4096)` and `[4696, N)`. |
| Reboot | A second `run_kernel.py` run on the same `disk.img` reads LBAs 4096–4695, and their CRC32 equals B's. |
| `write-cache=off` | Identify still reports `vwc=1`, so the Flush command is still sent: `flush ok (command)`. The persistence check still passes. This variant shows that flush is harmless with the backend cache disabled. It does not exercise a controller without `VWC`. |
| `mdts=2` | `max=16384`; the 1100-block read takes 35 commands (34 × 32 + 12 blocks); the CRC is unchanged. |
| `logical_block_size=4096,physical_block_size=4096` | `blk=4096 blocks=16384`. The namespace is enumerated with no compatibility drive (`Unsupported`, block contract). The image size, 64 MiB, is a multiple of 4096. |
| No NVMe device | `nvme: none`. The compatibility gates are unchanged. |

**A controller without `VWC` cannot come from QEMU's NVMe model,** which always sets `VWC` present. Only the parser side is tested. The `klib::nvme` host test `identify_controller` checks that VWC byte 525 with bit 0 clear (upper bits set) gives `volatile_cache` = false. The runtime behaviour, that `flush` then sends no command (`flush ok (no command)`), is **pending**. No kernel driver exists yet, and it needs a separately defined fixture or physical hardware under #31.

After the NVMe runs, the compatibility gates (`test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py`) must still pass with no NVMe device attached. Every run keeps its `target/runs/<id>/run.json` and the image hashes before and after. Repeating a run under TCG uses the same guest deadlines and compares any failure with clean `main`.

## Open gates

1. **Admission.** A route of "Admission" is reviewed and accepted. Without one, the driver refuses every controller, and firmware takeover stays unresolved.
2. **Shared edits.** The coordinator reserves shared edits 1–3. #23 and #25 agree to the reservation and their caps, or propose a different split within the 1 MiB. HDA's footprint remains unassigned.
3. **Watchdog.** The shared frozen-clock watchdog threshold is calibrated and agreed (USB readiness gate 1).
4. **Block path.** #22 changes `api/dsk.rs` so that device waits run with interrupts enabled, and publishes the drive side table. Only then can `BlkRead`/`BlkWrite` reach NVMe.
5. **First boot.** An authorised boot checks the QEMU 11.1.0 facts above against the installed binary. It also checks the assumptions marked above: BAR0 placement below `MAPPED_TOP`, split 64-bit register access, and the absence of an outstanding OVMF command at `ExitBootServices`. #31 checks No Snoop on physical hardware.
6. **Fixture generator.** The generator (`mknvme_fixture.py`) and its image-path guard are added under #32's harness rules.
