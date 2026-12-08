# AD13 device: independent host slice

This is preparation for [issue #53](https://github.com/AMisljenovic/templeos-rs/issues/53), not a working kernel NIC driver or completion of AD13. `klib::virtio_net` supplies packet/queue logic, copied PCI resource admission and pure split-queue DMA layout planning in `no_std` + `alloc`, with no new dependencies. It reuses merged PCI/DMA helpers and does not consume unpublished APIs. Packet/queue and admission preparation merged in [PR90](https://github.com/AMisljenovic/templeos-rs/pull/90) and [PR141](https://github.com/AMisljenovic/templeos-rs/pull/141). Layout planning creates no DMA allocation or ownership.

## Device decision and evidence

Choose **modern `virtio-net-pci` with split virtqueues**, one receive queue (index 0) and one transmit queue (index 1). Modern virtio gives this slice a specified little-endian descriptor format and explicit feature negotiation. One contiguous buffer per packet avoids descriptor-chain traversal and indirect tables. The alternative e1000/e1000e devices would require an Intel register/reset model and emulation-specific feasibility work without reusing more of this host-only slice. Physical NICs and legacy virtio are outside this decision.

Primary references checked on 2026-12-08:

- [OASIS Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html), sections 2.7, 3.1, 4.1.4.3 and 5.1. These define split descriptors, initialization/reset and network headers. The modern network header is 12 bytes even without mergeable RX buffers; a 10-byte header is a legacy-interface distinction. RX `num_buffers` is one without mergeable buffers; TX sets it to zero.
- [QEMU v11.1.0 virtio-net source](https://github.com/qemu/qemu/blob/v11.1.0/hw/net/virtio-net.c), `virtio_net_set_mrg_rx_bufs`, `virtio_net_device_realize`, `virtio_net_receive_rcu` and `virtio_net_flush_tx`. This implements modern headers and RX buffer counts, validates configured queue sizes starting at 256, and reports zero written bytes for TX completion. Modern guests may downsize queues.
- [QEMU v11.1.0 virtio-pci source](https://github.com/qemu/qemu/blob/v11.1.0/hw/virtio/virtio-pci.c) supplies the explicit legacy/modern switches. [QEMU networking documentation](https://www.qemu.org/docs/master/system/devices/net.html) describes the unprivileged user backend.

Earlier device-selection evidence used these read-only local checks, without starting a VM. They are not rerun by the copied-admission slice:

```powershell
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' --version
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -device virtio-net-pci,help
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -machine help
```

The installed binary reports `QEMU emulator version 11.1.0 (v11.1.0-12130-ge470268ff4)`. Its device help exposes `disable-legacy`, `disable-modern`, `packed`, `mq`, `rx_queue_size`, `tx_queue_size`, `mrg_rxbuf`, `csum`, `guest_csum`, `gso`, `indirect_desc`, `event_idx`, `in_order` and `queue_reset`. Device availability and property names are verified; realization and packet transfer are not.

## Exact proposed fixture

After dependency integration and acquisition of the VM lease, use the existing per-run OVMF/ESP harness with these exact extra arguments. This command is a proposed fixture, **not executed by this slice**:

```powershell
$env:TOS_QEMU_ARGS = '-machine pc-i440fx-11.1 -accel whpx -nic none -netdev user,id=ad13net,net=10.0.2.0/24,dhcpstart=10.0.2.15,ipv6=off,restrict=on -device virtio-net-pci,id=ad13nic,netdev=ad13net,mac=52:54:00:13:00:01,disable-legacy=on,disable-modern=off,rx_queue_size=256,tx_queue_size=256,mq=off,packed=off,mrg_rxbuf=off,csum=off,guest_csum=off,gso=off,ctrl_vq=off,indirect_desc=off,event_idx=off,in_order=off,queue_reset=off,romfile='
py -I tools/scripts/run_kernel.py 60
```

The harness supplies 2048 MiB RAM, read-only OVMF code, a private variable store and ESP under `target/runs/<id>/`, serial logging, source/build identities and the full QEMU command in `run.json`. No physical media, TAP setup or extra dependency is needed. Explicit `-nic none` suppresses the default NIC; the explicit device remains. The restricted IPv4 user backend is for local fixture traffic, such as raw ARP to the virtual gateway `10.0.2.2`. It is not an Internet/TLS acceptance fixture. The current compatibility boot cannot exercise this new module; the future modern-profile integration must provide the send/receive probe.

The driver must negotiate only `VIRTIO_F_VERSION_1` (bit 32) and, when offered, `VIRTIO_NET_F_MAC` (bit 5). It must validate feature acceptance and status, and read the fixture MAC from device configuration. No other feature is accepted, even if QEMU offers it: no checksum/segmentation offloads, mergeable buffers, control queue, multiple queue pairs, packed/indirect/in-order rings, event index, notification data, IOMMU platform or individual queue reset. With MAC absent, the caller must choose a valid local MAC; that policy is outside this slice. QEMU properties reduce the offered features but do not replace negotiation.

## Host contract and bounds

`Queue::new` validates a power-of-two size from 1 through 256 before allocating its fixed ledger. The fixture uses 256. `post` validates descriptor direction, length, address arithmetic and canonical zero `next`, then returns the descriptor head, available-ring slot and new 16-bit index. NEXT, INDIRECT, reserved flags and wrong WRITE direction are rejected. There is no descriptor chaining, device-directed allocation or pointer dereference. A full queue fails without mutation. Address zero is not inherently invalid here; DMA mapping validity belongs to integration.

Each RX descriptor has exactly 1526 writable bytes: a 12-byte header plus at most 1514 Ethernet bytes excluding FCS. Each TX descriptor is read-only and holds 72 through 1526 bytes. Logical frames shorter than the 14-byte Ethernet header or longer than 1514 bytes are rejected. `transmit` pads frames below 60 bytes with zeros and supplies a header with no offload requests. RX accepts 14 through 1514 bytes because a virtual backend can omit physical-layer padding. It requires no known offload flags, no GSO and one buffer; unknown flag bits and unused checksum/header hints are ignored as specified. This layer does not validate EtherTypes, protocol lengths or checksums, or provide jumbo/VLAN coverage.

At the maximum, two queues describe at most 512 packet buffers (781312 bytes). The layout below includes both event tails and alignment padding. These are computed DMA bounds, not allocations made by this module. The module allocates only a bounded ledger per queue and one bounded vector per `transmit` call. The caller must cap any backlog of those vectors and map distinct owned DMA buffers; numeric address checks cannot prove ownership or process protection.

`complete` consumes one element from `used_slot()` after the caller acquires the device's used index and snapshots the corresponding element/buffer. It bounds wrapping index progress by outstanding submissions, validates the 32-bit head without narrowing it first, rejects missing/duplicate heads, limits RX reads to written bytes, and requires zero writable bytes for TX. Heads may retire out of order. Device errors make the queue failed and retain its ledger; rejected submissions and stale epochs leave it unchanged. Reusing a head after valid retirement relies on the Virtio device obeying its ownership contract; epochs are not hardware authentication.

On reset, stop both queues and all host readers before writing zero to device status. `begin_reset` stops this queue's host operations without clearing anything. `finish_reset` requires a fresh post-request zero status; nonzero status or generation exhaustion retains the ledger. Success invalidates old host epochs and returns offline. Rebuild/zero both DMA rings, renegotiate, reinstall queue addresses and reinitialize the device before `activate`. Queue identities must be unique across reconstruction. A timeout, an error, dropping a `Queue`, or changing an epoch does not prove DMA retirement. A bounded deadline and safe buffer quarantine on reset failure belong to kernel integration.

## Copied modern PCI admission

Inspection of merged main `f1f6fb0a491b9bb232261fceb7a28e1efae621b5` found packet/queue helpers in `klib/src/virtio_net.rs`, BAR/header decoding in `klib/src/pci.rs`, and owned runtime PCI access in `kernel/src/pci.rs`. There was no capability walker or virtio register-resource admission checker. `virtio_net::admission::admit` fills only that pure-data gap; it does not create an attach/activation API.

The primary basis is [Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html), sections 4.1.2–4.1.4.6 and 5.1.4: identity, capability fields/order/extensions, register layouts, notification formula and network configuration. The checker selects the fixture's non-transitional `1AF4:1041` endpoint, independently of revision/subsystem IDs. Transitional IDs, I/O interfaces, PCI-config-window access and optional capabilities remain outside this fixture profile.

Inputs are an exact 256-byte conventional configuration copy, six BAR probe words collected under the merged PCI contract, assembled feature pages 0/1, and two copied common-register byte arrays of at least 56 bytes, selected for queues 0 and 1. `pci::Header::decode` and `pci::decode_bars` retain their existing validation/error semantics; `virtio_net::features` selects only VERSION_1 and optional MAC. There is no second BAR decoder, live callback, pointer conversion or allocation driven by a capability length.

The linked-list walk masks the reserved low two pointer bits with `0xfc`, visits at most 48 aligned header positions, rejects loops/out-of-range links and overlapping capability records, and bounds every declared vendor capability to the copy. One occupied-byte map detects both overlap and cycles. It checks generic headers only for non-vendor capabilities. Unknown types, reserved BAR selectors and unsupported interfaces cannot hide a later supported memory interface; the first supported instance wins. Capability extensions/padding are accepted. Malformed supported resource declarations fail closed rather than silently selecting a later duplicate. Notification length is checked with each queue's computed access extent, without a redundant earlier width check. These resolve PR141-F2/F3/F4.

The four selected memory regions require common/notification/ISR/device extents of at least 56/2/1/6 bytes, with 4/2/1/4-byte offset alignment respectively. Only actual lower BAR indices returned by the shared decoder qualify. Offset, length and bus-address additions are checked in u64; large advertised extents are retained without allocating or mapping them. The notification multiplier may be zero or an even power of two. Per-queue products and access extents must fit the advertised notification region. When NOTIFICATION_DATA is offered, its stronger four-byte advertised constraints are checked, though that feature is never negotiated and the result describes 16-bit notifications.

Both copied queues must be available, disabled, selected correctly and have power-of-two maxima; selected sizes are capped at the existing 256-entry bound. Queue-count, status and generation copies must agree. DRIVER_OK, FAILED and DEVICE_NEEDS_RESET snapshots are refused. These checks cannot authenticate a snapshot, prove takeover/quiescence or replace feature acceptance/readback. Firmware ownership, reset sequencing/deadlines, interrupt masking, CPU aperture/translation/cache policy, resource conflicts, mapping, DMA budget/ownership and service/process integration remain separate obligations. Only operational register extents should be mapped; an advertised `length` is not a mapping request. Plain returned metadata conveys no hardware authority.

## Pure split-queue DMA layout

`virtio_net::layout::plan` computes addresses and lengths only. It uses the merged `klib::dma::PAGES` bound (256 pages); 4096-byte pages and the reservation's [1 MiB, 4 GiB) address contract come from the merged [P7 DMA contract](P7-DMA-Integration.md). Inputs describe a proposed page run inside that reservation, an exclusive device address limit, a common queue size, and both admitted queue-size bounds. They are plain planning coordinates, not a new allocator/handle interface. No Pool allocation, memory access, owner tag, feature negotiation, MMIO or device-status write occurs.

The format follows [Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html) sections 2.7/2.7.1/2.7.6/2.7.8 and 5.1: each descriptor table is 16N bytes aligned to 16; each available ring is 6+2N bytes aligned to 2, including used_event; each used ring is 6+8N bytes aligned to 4, including avail_event. The tails are reserved even though EVENT_IDX remains unnegotiated and their values are ignored under the existing feature assumptions. Both rings precede two separately 16-byte-aligned packet pools. Each pool contains N contiguous 1526-byte slots (the existing 12-byte modern header plus 1514 Ethernet bytes); individual buffer addresses need no extra alignment. The final run rounds up to whole pages.

The planner rejects non-power-of-two/zero/excessive queue sizes, sizes larger than either admitted bound, invalid admitted sizes, non-page-aligned/low/overflowing reservation bases, invalid page indices/counts, a reservation extending beyond 4 GiB, a page run beyond the device's exclusive address limit, and insufficient run pages. It checks whole-page address coverage, not just initialized payload bytes. It returns `Invalid` for invalid coordinates/limits and `Full` for a valid run too short for the layout. Returned metadata is no proof of availability, ownership, coherence or DMA retirement.

Host-computed, asserted footprints: N=256 uses **794656 bytes / 195 pages** (798720 reserved bytes, 4064 final padding bytes). Each ring has 4096 descriptor, 518 available and 2054 used bytes; both rings and alignment occupy 13344 bytes before the packet pools. N=32 uses **99360 bytes / 25 pages** (102400 reserved bytes, 3040 final padding bytes). N=64 does not fit 32 pages.

There is **no virtio-net Owner or cap** in the merged DMA API. The coordinator selected future DMA option A: Nvme 38 / Ahci 33 / Xhci 112 / Hda 48 / Net 25 pages, totaling 256. This is a selected future allocation policy, not an implemented owner/cap change or a throughput/latency measurement. It must wait for reviewed, merged consumer compatibility; this slice edits neither the shared DMA API nor its integration document. The planner performs no allocation and does not borrow another owner's identity. A quarantined 25-page run would exhaust the future Net share, so another such attempt cannot be admitted. Any new Owner or allocation method remains a shared DMA API checkpoint.

`layout::runtime_candidate` now makes the network candidate policy explicit, separately from general wire/Queue/layout support. From copied `Admission` metadata it selects `min(32, RX size, TX size)` and passes both bounds to the existing layout validator. A valid smaller split-queue maximum is honored; 32 is not mandatory. As Virtio 1.2 section 4.1.4.3.1 requires power-of-two split maxima (or zero for an unavailable queue), invalid maxima are rejected rather than rounded. The existing copied admission stage normalizes larger valid device maxima to its general 256-entry bound. The candidate accepts only the existing VERSION_1/optional MAC feature subset and proposed runs of at most 25 pages. Its measured worst case is 99360 bytes/25 pages, including both rings and packet pools. A valid but too-short run fails without retrying smaller queues; it does not create a memory-pressure fallback policy.

Candidate selection never writes queue_size or features, negotiates with the device, allocates a DMA region or establishes ownership. The existing fixture may advertise 256 entries while this candidate selects at most 32. All proposed run coordinates, page/address checks and feature-acceptance limitations remain those documented above. The general descriptor codec, `Queue::new`, copied resource admission and `layout::plan` retain their 256-entry support without silently applying candidate limits.

## Validation and dependency checkpoint

The original packet/queue/admission/layout tests retain their boundaries. Three additional tests cover 121 copied RX/TX maximum combinations (1..32768), independent size/byte/page expectations, asymmetric and sub-32 queues, feature and forged-metadata rejection, zero/short/excessive page runs, exact/short address limits, and no metadata mutation. The compatibility case checks the unchanged golden descriptor bytes, 256-entry Queue capacity and generic 195-page layout. All functions are safe Rust; no hardware I/O is used.

Validation on 2026-12-08 for the layout/candidate slice, updated against main `e76282a18db62e79642e67fe6e2b01e433106e0a` (Cargo invoked from `%USERPROFILE%/.cargo/bin`):

| Command | Result |
|---|---|
| `cargo test -p klib virtio_net` | Passed all 28 tests, including the three candidate/compatibility cases. |
| `cargo test -p klib -- --show-output` | Exit 0; 240 unit, 6 AP host integration and 9 disk integration tests reported successful. Two disk bodies self-skip missing reference assets. |
| `cargo fmt` / `cargo fmt --check` | Passed. |
| `cargo clippy --all-targets -- -D warnings` | Passed. |
| `cargo build -p klib --target x86_64-unknown-uefi` | Passed. |
| `git diff --check` | Passed. |

The checkout lacks `extracted/TempleOS` and the ISO; two existing disk-source test bodies self-skip. All network tests execute without reference assets. No assets were created or modified. Full-workspace tests, kernel-target checks and VM gates are outside this requested host-only validation slice. None of these host gates substitutes for DMA, VM or process-isolation validation.

Manual code/scope and security review checked pointer masking/cycle termination, layout arithmetic/page/address bounds, candidate feature/queue/budget rejection, disjointness and lack of allocation authority. Simplification review retains an explicit candidate wrapper over the existing general layout helper. Named code-review/security-review/simplify skills are unavailable; targeted reviews were performed directly without delegates. A whole-repository audit is deferred because this is an unfinished independent slice. PR141 was approved and merged; fresh exact-head review of the updated PR144 remains with the coordinator.

**Dependency-wait:** the #23 host PCI contract/runtime and staged Command operations are merged in PR89/PR92/PR100. PR111's host DMA reservation/bookkeeping is merged at `1070b78` (PR141-F1 corrected). Option A's future Net25 policy is selected; implementing its shared owner/cap changes and network runtime ownership remains gated on reviewed, merged consumer compatibility, along with #39 (AD6-sched), #43 (AD8-install) and VM validation. Do not infer unpublished APIs or allocate as another owner. After prerequisite outcomes integrate, update the base and adapt to accepted contracts, then validate actual send/receive, queue exhaustion, reset recovery and process isolation. #53 stays open; PR144 uses `Refs #53`. No QEMU/network/VM, hardware access, kernel/root-lib/PCI/DMA/Cargo/shared-plan/harness edit, or original-source modification occurs in this slice.

The coordinator must record the device choice in section 10 of `docs/RustPort-Plan.md` and the relevant decision/layout notes in `CLAUDE.md`; record the partial host coverage and dependency checkpoint in the implementation/AD13 plans, keeping the transport and AD13 incomplete. Update README contents only if its existing module listing requires it. These shared-doc edits are deliberately left to the coordinator under this slice's ownership restrictions.
