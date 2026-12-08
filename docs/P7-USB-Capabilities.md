# P7 USB capability and resource validation

The `klib::usb::capability` validator for [issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25) was validated against merged base `64be9a7ef782adf62d1cf21af5b8a58f8c8bd872` before PR137 merged. The evidence base is corrected here for PR137-F1. The existing USB modules also cover descriptors, transfer construction, ring bookkeeping and endpoint lifecycle. This validator reuses `klib::pci::Bar` and `Bar::within` rather than adding PCI probing or mapping code. Its registration is `pub mod capability;` inside `klib/src/usb.rs`.

## Inputs and staged result

`Capabilities::parse(snapshot, bar, aperture)` takes a copied little-endian capability snapshot and the existing decoded BAR0 metadata. It never reads MMIO or turns that metadata into a pointer. The fixed snapshot is at least 28 bytes for revision 1.0, or 32 bytes for 1.1/1.2; bytes beyond the fixed header are ignored. The caller must obtain those bytes through a separately reviewed ownership/mapping path, with the fixed header extent checked before each read. A parse result cannot establish its own read preconditions.

The parser checks:

* Recognized HCIVERSION values 0x0100, 0x0110, 0x0120; CAPLENGTH >=0x20 and DWORD-aligned.
* Nonzero MaxSlots, MaxIntrs in 1..1024, MaxPorts in 1..16, and the split high/low scratchpad count <=31. Hardware may advertise more than eight slots; the requested resource plan cannot enable more than eight.
* AC64 and CSZ decoding, without confusing the BAR's address width with DMA address width. Returned context size uses the existing `transfer::ContextSize` enum. PAGESIZE is a later operational-register snapshot, not part of the capability header.
* Memory BAR0, aligned/nonzero base, consistent checked exclusive end, the whole BAR within the supplied aperture and low canonical address space. PCI BAR sizing/type/mask validation remains with the existing PCI decoder; cache policy, alias exclusion, identity translation and mapping ownership are not inferred.
* Checked byte envelopes for the capability area, full operational area through +0x400, root-port registers, all advertised interrupter sets and all advertised doorbells. Operational reserved holes are excluded from other regions and extended capabilities (PR142-F2); this is not permission to access the holes. Reserved low RTSOFF/DBOFF bits, overlapping regions, truncation and out-of-BAR offsets fail. DWORD offsets are widened to u64 before additions so near-u32::MAX ranges cannot wrap into a small BAR.
* The first extended-capability header, when present, must fit inside the BAR and avoid the fixed header and operational/port/runtime/doorbell regions. It may occupy the non-fixed CAPLENGTH area. The parser retains the BAR size so the separate [extended-capability discovery](P7-USB-Extended-Capabilities.md) can reuse the same envelope check for every linked record. Calling this fixed parser alone does not discover protocols or perform handover.

After a separately safe read of Operational.PAGESIZE, `Capabilities::admit(page_sizes, resources)` requires the 4-KiB bit. It rejects reserved high bits and unsupported page-size choices. Other low supported-size bits do not prevent choosing 4 KiB. A successful result is the planned peak page count, not an allocation handle or controller activation token. `Error::Invalid` denotes malformed input/request, `Unsupported` a capability outside this slice, and `Full` a page-budget excess or accounting overflow. Failure produces no partial result or mutable state.

Field evidence: [Intel xHCI 1.2b](https://cdrdv2-public.intel.com/625472/625472_xHCI_Rev1_2b.pdf), sections 5.3–5.5, especially Table 5-9 and HCSPARAMS1/2, HCCPARAMS1, DBOFF, RTSOFF and PAGESIZE; cross-checked against the primary [Linux xhci-caps.h](https://github.com/torvalds/linux/blob/master/drivers/usb/host/xhci-caps.h). The returned ranges implement the explicit register-envelope formulas in [P7-USB-Integration.md](P7-USB-Integration.md). Released-version selection and the 16-port/31-scratchpad limits are bounded project policy, not the full architectural maximum.

## Confirming the proposed xHCI page share

The merged `klib::dma::Owner::Xhci.cap()` now implements the [P7-DMA-Integration.md](P7-DMA-Integration.md) 112-page xHCI share inside the shared 256-page reservation. This USB plan derives its limit from that API and rejects over-budget requests. The separate [host DMA layout](P7-USB-DMA-Layout.md) uses the merged Pool bookkeeping; neither helper activates DMA or claims allocator/device boot validation.

`Resources` requests 1..8 slots, 1..8 endpoints per slot including EP0, 1..32 ordinary transfers, and an existing quarantined-page total. Slots cannot exceed the controller's MaxSlots; transfer capacity cannot exceed the number of reserved endpoints. Each object uses its own 4-KiB page initially, including both context layouts. This favors conservative admission over implicit sub-page packing.

The exact peak count is:

```text
5                                         DCBAA + ERST + command/event rings + recovery bounce
+ (scratchpads == 0 ? 0 : 1 + scratchpads) pointer-array page + scratchpad pages
+ slots * (2 + endpoints_per_slot)         separate input/output context pages + ring pages
+ transfers                               ordinary bounce pages
+ quarantined_pages                       retained pages still charged to this owner
<= 112 pages
```

The extra bounce page is reserved for serialized EP0 recovery while failed ordinary transfers retain ownership. Input contexts and rings are already reserved in the per-slot terms. This formula does not authorize concurrent recovery commands or extra hidden allocations. Runtime allocation must recheck actual ownership/quarantine totals, preserve the spare recovery capacity and refuse allocation if the shared reservation is unavailable. Post-fault retry cannot replace quarantined pages without charging them again.

For example, two slots with two endpoints each and four transfers require 17 pages without scratchpads, or 49 with 31 scratchpads. With 31 scratchpads, eight slots/four endpoints/26 transfers plus one quarantined page exactly consume 112; a second quarantined page is refused. Eight slots/eight endpoints/32 transfers already need 117 pages without scratchpads and are refused. No count is silently clamped to fit.

## Verification and runtime checkpoint

Seven focused tests cover wire decoding/returned envelopes; revision-specific truncation; zero/max/excess hardware counts; misaligned, overlapping and truncated register ranges; near-u32::MAX offsets and overflowing physical extents; exact aperture/page-budget boundaries; scratchpad high/low decoding and PAGESIZE; invalid resource requests; and a deterministic single-byte snapshot mutation sweep. A mutated MaxSlots may legitimately reject the requested resource plan even after a successful parse. Existing descriptor/ring/lifecycle tests remain relevant, but do not establish MMIO behavior.

Executed and passed: the seven focused capability tests, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (including 197 klib unit tests, six AP-startup host tests and nine disk integration tests after rebase onto `64be9a7`), `cargo build --target x86_64-unknown-uefi`, `cargo clippy -p kernel --target x86_64-unknown-uefi` and `git diff --check`. The local read-only extracted copy permits corpus checks; absent-original-ISO tests may self-skip. No shared timing marker was present before heavy validation. No QEMU/reference boot, hardware call, unsafe code, dependency, allocator or shared-kernel change belongs to this slice. Direct code/security review checked untrusted lengths, arithmetic, region overlap and resource accounting; independent review is coordinator-owned.

The 31-versus-32 scratchpad inconsistency is corrected in the USB readiness document, retaining Table 6-1's conservative 248-byte pointer-array bound. Merged PCI Command operations at `64be9a7` provide staged decode/master enable and containment, but still require prior quiescence; this validator does not call them. The separate extended module supplies bounded structural discovery and USB2 implied speed mapping; explicit PSI interpretation, live device identity, firmware takeover, reviewed allocator activation, cache/DMA ordering, service/watchdog calibration, atomic ring/lifecycle publication, control completion aggregation and guest evidence remain open. The device-runtime/USB-only debugger-input gap remains explicit: this validator does not provide a USB input service or make a PS/2-only debugger reachable on USB-only systems. No unreviewed PR102 proposal is treated as the settled solution.
