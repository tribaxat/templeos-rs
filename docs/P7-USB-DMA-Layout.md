# P7 USB host DMA layout

This slice of [issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25) computes controller metadata addresses using the merged `klib::dma::{Pool,Owner,PAGES}` API, starting from `639db762ccd594e5c02309b2a6ebea883b4a0aa9`. `usb::layout::Layout::reserve` performs one contiguous `Pool::alloc(Owner::Xhci, pages)` transaction and then computes the layout without further fallible work. Pool remains the sole allocation/quarantine/cap policy. There is no memory write, zeroing, MMIO, firmware handoff, run/stop, kernel wiring or new allocator interface.

## Objects and actual page count

Each object occupies its own 4096-byte page, with its used byte length retained separately:

| Object | Used bytes | Pages |
|---|---|---|
| DCBAA | `(hardware MaxSlots + 1) * 8`, at most 2048 | 1 |
| Command ring | 256 TRBs * 16 | 1 |
| Event ring segment | 256 TRBs * 16 | 1 |
| ERST | One 16-byte entry | 1 |
| Scratchpad pointer array, when count >0 | `count * 8`, at most 248 | 1 |
| Scratchpad buffers | 4096 each | count |
| Output Device Context, per enabled slot | 1024 for CSZ=0; 2048 for CSZ=1 | 1 |
| Input Context, per enabled slot | 1056 for CSZ=0; 2112 for CSZ=1 | 1 |
| EP0 transfer ring, per enabled slot | 256 TRBs * 16 | 1 |

Enable between one and eight slots, never more than hardware MaxSlots. The DCBAA backing allocation is intentionally large enough for hardware MaxSlots+1 entries, even when fewer are planned. Section 6.1 specifies the logical table as CONFIG.MaxSlotsEn+1 entries; extra backing capacity is not permission to use additional slots (PR145-F1). The current host `dcbaa_entry` checks backing capacity, not a live CONFIG register: it returns the scratchpad-array address at entry zero (or zero when absent), the planned output-context address for reserved slots, zero for other in-capacity entries, and an error outside the allocation. Live enabled-slot validation remains a runtime integration gate. These are prospective values, not writes into a controller-owned table. `erst_entry` encodes the event base, size 256 and zero reserved bytes into a 16-byte value for later use.

The exact infrastructure page count is `4 + (scratchpads == 0 ? 0 : 1 + scratchpads) + 3 * enabled_slots`. It ranges from **7 pages** (one slot, no scratchpads) to **60 pages / 240 KiB** (eight slots, 31 scratchpads), under the actual merged **112-page / 448-KiB xHCI cap** returned by `Owner::Xhci.cap()`. `capability::DMA_PAGE_CAP` now derives from that API rather than duplicating 112. Existing quarantined allocations remain charged by Pool; 52 prior pages plus the maximum layout exactly fill the cap, while 53 prior pages refuse it.

This infrastructure count excludes payload/bounce pages and non-EP0 endpoint rings. It is not a complete operating-controller budget. The existing `Resources` peak planner still reserves those objects and a recovery bounce page: the maximum EP0-only plan with eight ordinary payloads and one recovery payload would total 69 pages. Further HID endpoints/transfers must pass that planner and actual pool admission. No larger reservation or fallback to the heaps is introduced.

## Alignment, boundaries and address limits

These rules were rechecked in the **specification, not recalled from memory**: [Intel xHCI 1.2, May 2019](https://www.intel.com/content/dam/www/public/us/en/documents/technical-specifications/extensible-host-controler-interface-usb-xhci.pdf), chapter 6 introductory boundary rule and Table 6-1 (printed pages 439–440), §6.1 for DCBAA, §6.2.5 for Input Contexts, §6.5 for ERST and §6.6/§4.20 for scratchpads. Each page-aligned object satisfies the 64-byte base constraints; transfer-ring alignment is stronger than the 16-byte minimum. Page-local contexts/tables fit PAGESIZE, and the chapter's 64-KiB no-crossing rule is satisfied for both contexts and rings. Input's initial Input Control Context remains 64-aligned despite weaker command-pointer wording. Contained Slot/Endpoint Context entries are at least 32-aligned under either CSZ layout.

The copied HCSPARAMS2 count comes from the existing capability parser's validated high/low decoding and conservative 31-scratchpad limit. The shared PAGESIZE validator requires bit zero and rejects reserved high bits, selecting 4096; unsupported sizes fail before allocation. Scratchpad pages and their pointer-array page are separate. An exact 4096-byte page at offset 0xf000 ends at, rather than crosses, the next 64-KiB boundary; tests vary the allocation across all 16 possible page offsets.

The reservation base must be page aligned, at least 1 MiB, and its entire `PAGES * 4096` extent must have a checked exclusive end at or below 4 GiB. AC64=0 cannot exceed the 32-bit limit. AC64=1 also uses the below-4-GiB shared reservation; it does not permit an alternate high-memory pool. A reservation ending exactly at 4 GiB is accepted. Pool guarantees that the returned run lies within its 256 pages, so every calculated address and used extent fits that reservation. The caller must supply the same actual reservation base associated with that Pool for every owner; Pool itself stores page states, not a physical-base binding. Numerical checks do not prove actual RAM backing, CPU mapping, cache coherence or physical=bus translation.

All validation precedes the single allocation; malformed base/slot/page inputs, owner-cap exhaustion and fragmentation leave Pool unchanged. The resulting Layout is plain metadata, not a DMA Region handle. Dropping it does not free Pool pages. Future kernel integration must retain real owned allocations and apply its stop/quarantine rules, zero/init the structures, publish with the agreed barriers and write addresses only at permitted controller states. None of those operations occurs here.

## Deferred findings and verification

PR142-F1 is resolved with exact citations, without changing fail-closed behavior: Table 7-7 (printed page 522) specifies the Name String alphabet; §7.2.2's note (printed page 526) requires a protocol beginning at port 1. The matching code comments and discovery document now cite those locations.

PR142-F2 is also resolved: the checked operational envelope excludes `[op,op+0x400)`, including reserved holes, from other regions and extended records. Reserved holes are not spare capability storage; no reserved reads/writes are authorized. A focused regression rejects capabilities and runtime/doorbell regions placed in those holes, while accepting a capability after the full port area.

Six layout tests cover every object under both CSZ layouts, scratchpad counts 0/1/31, maximum hardware DCBAA size, DCBAA zero/error cases, ERST golden bytes, ring/helper compatibility, all 16 page positions, exact 32-bit end, overflow/misalignment, invalid slots/PAGESIZE, quota/quarantine and atomic fragmentation failure. The tests consume the actual merged DMA Pool API; they never allocate physical memory or touch a device. The operational-hole regression is an additional test.

PR147-F2's USB fixtures derive peer-owner allocations and assertions from `Owner::Nvme.cap()` / `Owner::Ahci.cap()`, and expected placement from the actual Pool allocation. The reservation still ends exactly at 4 GiB; the last layout object may end earlier when other owners leave free pages. No USB oracle requires peer caps to sum with xHCI to the full reservation.

| Fixture | Cap-independent setup and required result |
|---|---|
| 32-bit boundary | Fill the known peer owners to their declared caps, reserve the remaining xHCI credit before the 60-page layout, and derive its first index from Pool. All objects fit below the reservation's exact 4-GiB exclusive end. |
| Fragmentation | Fill the known owners to their caps. If a free tail could fit 60 pages, move enough xHCI pages from isolated prefix holes into that tail to make it shorter than 60. Then release exactly 60 fragmented xHCI pages. Quota permits 60, no contiguous run does; failure preserves all owner usage, and page zero remains reusable. |

Local compatibility proof used a temporary, uncommitted edit of only the two existing cap values to NVMe=38/AHCI=33, with xHCI=112 unchanged. All 45 USB tests passed. No Hda/Net variants were added: their planned 73 pages remained free, so the fragmentation fixture was tested with that extra available headroom rather than assuming those pages occupied. The USB code never matches exhaustively on Owner or refers to the future variants. `dma.rs` was then restored byte for byte (SHA256 `1945754647a62b2852f6e98cb83db7b9f376d0dc10e33f667699dab08c982ed6`) before the current-cap gates. The selected shared-cap migration itself remains #24-owned; no cap or owner change is part of this PR.

After restoration and rebase onto `e900af4`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test -p klib` (242 unit tests, six AP-startup host tests and nine disk integration tests) and `cargo build -p klib --target x86_64-unknown-uefi` passed. `git diff --check` passed. Production layout/activation behavior is unchanged; this compatibility change affects fixtures and this document only.

Executed and passed: `cargo fmt`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test -p klib` (231 unit tests, six AP-startup host tests, nine disk integration tests), `cargo test -p klib usb::` (45 tests), `cargo build -p klib --target x86_64-unknown-uefi` and `git diff --check`. The shared timing marker was absent before heavy checks. Direct code/security review checked the address proof, page accounting, unchanged-pool failures, no ownership grant and source citations. Broader workspace/kernel/VM gates were skipped for this bounded host-only slice; no runtime acceptance is implied. Independent review is coordinator-owned and was not requested by this worker.

Runtime checkpoint: safe firmware takeover, DMA publication/execution, service/watchdog calibration, atomic transfer/lifecycle integration, explicit PSI interpretation and USB-only debugger input remain open. No VM/QEMU/reference/physical-device evidence is claimed. This preparatory PR references #25 and cannot close it.
