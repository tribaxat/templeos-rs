# AD13 device: independent host slice

This is preparation for [issue #53](https://github.com/AMisljenovic/templeos-rs/issues/53), not a working kernel NIC driver or completion of AD13. It introduces `klib::virtio_net`, a `no_std` + `alloc` module with no dependencies beyond the existing crate. It does not consume the unpublished PCI, scheduler, or installation contracts.

## Device decision and evidence

Choose **modern `virtio-net-pci` with split virtqueues**, one receive queue (index 0) and one transmit queue (index 1). Modern virtio gives this slice a specified little-endian descriptor format and explicit feature negotiation. One contiguous buffer per packet avoids descriptor-chain traversal and indirect tables. The alternative e1000/e1000e devices would require an Intel register/reset model and emulation-specific feasibility work without reusing more of this host-only slice. Physical NICs and legacy virtio are outside this decision.

Primary references checked on 2026-12-08:

- [OASIS Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html), sections 2.7, 3.1, 4.1.4.3 and 5.1. These define split descriptors, initialization/reset and network headers. The modern network header is 12 bytes even without mergeable RX buffers; a 10-byte header is a legacy-interface distinction. RX `num_buffers` is one without mergeable buffers; TX sets it to zero.
- [QEMU v11.1.0 virtio-net source](https://github.com/qemu/qemu/blob/v11.1.0/hw/net/virtio-net.c), `virtio_net_set_mrg_rx_bufs`, `virtio_net_device_realize`, `virtio_net_receive_rcu` and `virtio_net_flush_tx`. This implements modern headers and RX buffer counts, validates configured queue sizes starting at 256, and reports zero written bytes for TX completion. Modern guests may downsize queues.
- [QEMU v11.1.0 virtio-pci source](https://github.com/qemu/qemu/blob/v11.1.0/hw/virtio/virtio-pci.c) supplies the explicit legacy/modern switches. [QEMU networking documentation](https://www.qemu.org/docs/master/system/devices/net.html) describes the unprivileged user backend.

Read-only local checks, without starting a VM:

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

At the maximum, two queues describe at most 512 packet buffers (781312 bytes). Without event-index fields, each queue needs 4096 descriptor bytes (16-byte alignment), 516 available-ring bytes (2-byte alignment), and 2052 used-ring bytes (4-byte alignment): 13328 ring bytes for the pair, before allocator/page alignment. These are proposed DMA bounds, not allocations made by this module. The module allocates only a bounded ledger per queue and one bounded vector per `transmit` call. The caller must cap any backlog of those vectors and map distinct owned DMA buffers; numeric address checks cannot prove ownership or process protection.

`complete` consumes one element from `used_slot()` after the caller acquires the device's used index and snapshots the corresponding element/buffer. It bounds wrapping index progress by outstanding submissions, validates the 32-bit head without narrowing it first, rejects missing/duplicate heads, limits RX reads to written bytes, and requires zero writable bytes for TX. Heads may retire out of order. Device errors make the queue failed and retain its ledger; rejected submissions and stale epochs leave it unchanged. Reusing a head after valid retirement relies on the Virtio device obeying its ownership contract; epochs are not hardware authentication.

On reset, stop both queues and all host readers before writing zero to device status. `begin_reset` stops this queue's host operations without clearing anything. `finish_reset` requires a fresh post-request zero status; nonzero status or generation exhaustion retains the ledger. Success invalidates old host epochs and returns offline. Rebuild/zero both DMA rings, renegotiate, reinstall queue addresses and reinitialize the device before `activate`. Queue identities must be unique across reconstruction. A timeout, an error, dropping a `Queue`, or changing an epoch does not prove DMA retirement. A bounded deadline and safe buffer quarantine on reset failure belong to kernel integration.

## Validation and dependency checkpoint

Focused host tests cover golden bytes, unsupported feature subsets, truncated structures, malformed descriptor flags/lengths/addresses, frame boundaries and padding, RX written-length isolation, full queues, out-of-order and duplicate completions, index jumps/wrap, stale/cross-queue epochs, failed-queue recovery, unacknowledged reset, generation exhaustion and deterministic mutation sweeps. All functions are safe Rust; no hardware I/O is used.

Validation on 2026-12-08 (Cargo invoked from `%USERPROFILE%/.cargo/bin`):

| Command | Result |
|---|---|
| `cargo test -p klib virtio_net` | Passed all 11 new tests, including 4096 deterministic mutation iterations and 65538 submit/complete cycles across index wrap. |
| `cargo test -p klib` | Exit 0; 153 unit tests and 9 integration tests reported successful. Two source-dependent integration bodies return early because local reference assets are absent. |
| `cargo test` | Exit 0 on the initial base; the full suite rerun below covers the final base. |
| `cargo test -- --show-output` | Exit 0 on final base `e15d80bd35e092bc9a816e22068f6789190680ae`; 202 tests reported successful, including nine early returns with captured missing-asset messages. |
| `cargo fmt --check` | Passed. |
| `cargo clippy --all-targets` | Passed without warnings. |
| `cargo build --target x86_64-unknown-uefi` | Passed for the default workspace members, including the new `no_std` module. |
| `cargo clippy -p kernel --target x86_64-unknown-uefi` | Passed without warnings; no kernel edits. |
| `git diff --check` | Passed. |

The checkout lacks `extracted/TempleOS` and the ISO. Existing tests skip the three binding/export reference bodies, one source-backed assembler body, two corpus bodies, the differential body, and two disk-source bodies. The new network tests all execute and require no reference assets. No assets were created or modified. None of these host gates substitutes for DMA, VM or process-isolation validation.

Manual code and scope review checked untrusted lengths/indices, failure atomicity, reset retention and publication responsibilities against USB/AHCI patterns and the specification. Simplification review retained one device, one contiguous descriptor per packet and no kernel-facing trait. The named `code-review` and `simplify` skills are not installed in this session; no delegate was started. The security-review trigger (unsafe, disk/firmware parser or JIT changes) does not apply, and the whole-repository audit is deferred because this is an independent slice rather than a finished phase. The coordinator's opposite-provider exact-head review remains pending.

**Dependency-wait:** kernel PCI/DMA integration is gated by the #23 PCI contract merge, #39 (AD6-sched) and #43 (AD8-install). PR #89 merged during this slice; the final branch is rebased onto main `e15d80bd35e092bc9a816e22068f6789190680ae` and all gates were rerun there. This satisfies the shared host PCI-helper merge checkpoint, not #23 runtime PCI/DMA acceptance. #39 and #43 remain open. Do not infer their API from this module. After prerequisite outcomes integrate, update the branch/base, adapt to accepted contracts, and validate bounded TX/RX in the fixture, queue exhaustion, malformed completions, whole-device reset/reconnect and isolation of unrelated processes. #53 stays open; this PR uses `Refs #53`. No VM boot, kernel/export/Cargo edit, or original-source modification occurs in this slice.

The coordinator must record the device choice in section 10 of `docs/RustPort-Plan.md` and the relevant decision/layout notes in `CLAUDE.md`; record the partial host coverage and dependency checkpoint in the implementation/AD13 plans, keeping the transport and AD13 incomplete. Update README contents only if its existing module listing requires it. These shared-doc edits are deliberately left to the coordinator under this slice's ownership restrictions.
