# P7 USB typed command and transfer construction

This preparatory slice for [issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25) builds on merged host logic at `ba282b92e88069ca567b8d2cbda4886196054a09`. It adds `klib::usb::transfer`, a checked post-ticket dequeue accessor, and public lifecycle constructors that enforce interrupt-IN direction. It does not execute commands or access hardware.

## API and wire contract

`Command::trb` constructs No Op, Enable/Disable Slot, Address Device, Configure Endpoint, Evaluate Context, Reset Endpoint, Stop Endpoint and Set TR Dequeue Pointer. Slot zero, endpoint DCI outside 1–31 and slot types above 31 fail before any ring mutation. Reset uses TSP=0 and Stop uses Suspend=0, matching the merged recovery policy. Set Dequeue uses no streams. Input context addresses are nonzero, 16-byte aligned, and fit a full 33-context layout (32- or 64-byte contexts) in a 4 KiB page. Context contents and controller-specific limits are still the caller's responsibility.

`ControlTransfer::new` returns two or three TRBs: Setup, optional Data and Status. The builder validates `wLength`, buffer length/direction, the 4096-byte policy limit and checked address extent within one 64 KiB window. Data addresses may be byte-aligned; no artificial TRB-pointer alignment is imposed on data. Standard SET_ADDRESS is rejected because Address Device owns it. Setup is immediate data; each stage is a separate single-TRB TD. Status direction is opposite Data, or IN when there is no Data. Status is the only IOC; IN Data has ISP so its short-packet residual can be retained until Status. No stage is chained to the next. Returned cycle bits are clear; the producer ring assigns cycle ownership.

`ProducerRing::dequeue_after` accepts only the oldest live transfer ticket. It rejects foreign, retired, out-of-order and command-ring tickets. The returned address skips Link TRBs and includes the expected consumer cycle state after wrap. Reading it neither retires the ticket nor proves DMA quiescence. The target must be used while its ticket remains live and the endpoint is stopped; do not retain it across retirement or ring reconstruction. Successful Set Dequeue and stale-event drainage precede reuse.

`Endpoint::control` replaces the public boolean constructor for EP0. `Endpoint::interrupt_in` validates USB addresses `0x81..=0x8f` before constructing lifecycle state. The interrupt TRB builder applies the same address/direction check and bounds the buffer by the supplied validated packet size. OUT endpoints cannot enter either public interrupt-IN constructor. The previous boolean constructor is private. No merged external callers needed migration.

Layout reference: [Intel xHCI 1.2b](https://cdrdv2-public.intel.com/625472/625472_xHCI_Rev1_2b.pdf), sections 4.11.2.2, 6.4.1.2 and 6.4.3, especially tables 6-23 through 6-32 and 6-59 through 6-69. The reference specifies Setup/Data/Status field layouts and command identity/address fields; the payload and page restrictions above are this implementation's bounded policy.

## Validation

The new tests compare golden wire bytes for no-data, IN and OUT control transfers and each supported command; exercise malformed lengths, directions, identities, aligned context extents, overflow and 64 KiB crossings; and verify failed construction/full-ring insertion leaves ring and lifecycle state unchanged. Coupled tests cover a transfer ending at a Link TRB, cancellation, Stop Endpoint, Set Dequeue, event drainage and retirement. All 256 USB address values are tested at both interrupt-IN construction boundaries.

Executed and passed: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --target x86_64-unknown-uefi` and `git diff --check`. The filtered USB suite passed 22 tests; the full workspace run passed, including 101 klib unit tests. No shared `tcg-timing.active` marker was present during checks before heavy validation. No VM was booted. The local extracted reference copy permits corpus checks; absent-original-ISO tests may self-skip. The UEFI build covers default workspace members, not a kernel boot. Direct review checked wire fields, boundary arithmetic, state preservation and unsafe-code absence; independent review remains pending.

## Remaining integration boundary

These are ordinary Rust values, not DMA storage. The next owner must validate live slot/endpoint identity and generation, controller limits, input-context contents/layout, physical address width, pinned ownership and mapping before publication. Build errors are pure; there is no new transaction coordinator across ring and lifecycle objects. The controller owner must prevalidate and serialize submission so a failed lifecycle admission cannot publish a ring entry, and a full ring cannot leave a pending lifecycle transfer.

Control completion aggregation remains driver work: an intermediate Data short-packet event is not terminal, and Status residual does not describe Data length. Track the Data residual and finish only after Status or a terminal error. The existing bounded recovery, event backlog, late-event and data-toggle contracts still apply. Captured dequeue targets are not authority to free memory.

PCI discovery, DMA allocation/barriers, MMIO/cache policy, scheduled service, calibrated clock-fault detection, command/event execution and #32-coordinated guest fixtures remain unimplemented. Composite-interface skipping, interrupt-OUT, hubs, streams, isochronous transfers and SuperSpeed remain deferred. No kernel/shared registration/Cargo/script/root-checkout changes or unrelated unpublished driver code are included. This PR must not close issue #25 or claim USB enumeration/input acceptance.
