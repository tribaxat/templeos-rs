# P7 USB host-tested logic

This slice of [issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25) implements hardware-independent logic in `klib::usb`. It does not initialize hardware or enumerate a guest device. The only shared-source registration is `pub mod usb;` in `klib/src/lib.rs`. No dependencies, Cargo files, kernel code, scripts or original assets change.

## Implemented boundaries

* `usb::ring` encodes and decodes 16-byte little-endian TRBs, decodes supported events, and maintains bounded single-segment command/transfer rings. A complete submission either fits or leaves the ring unchanged. Link TRBs toggle cycle ownership at wrap; an additional producer position remains unused. FIFO retirement uses opaque ring-identity/sequence tickets and validates the completion pointer. The event consumer advances through its ERST segment without Link TRBs; host tests supply hardware producer cycle transitions. Hardware, not the guest, produces the actual event ring.
* `usb::descriptor` validates device, configuration, interface, endpoint and HID metadata. Results borrow descriptor storage and use bounded arrays: at most 4096 configuration bytes, eight interfaces and seven non-EP0 endpoints. Only alternate setting zero and interrupt endpoint descriptors are supported. Other transfer kinds and high-bandwidth endpoints return `Unsupported`. Class/report interpretation, strings, hubs and SuperSpeed remain outside this slice.
* `usb::endpoint` accepts one outstanding transfer per endpoint generation and produces at most one terminal completion. Control deadlines are 1–1000 ms; interrupt-IN has no idle timeout. Cancel, detach and recovery actions block reuse until explicitly acknowledged. Repeated cancellation and late completions cannot complete a transfer twice.

These structures are normal Rust memory, not a DMA allocation or a memory-ordering abstraction. Raw TRB fields remain available for future type-specific command/control-transfer construction; ring insertion validates ring type and capacity, not every hardware field. A kernel caller must validate slot/endpoint identity, DMA range, address width and type-specific fields before publication. It must copy/acquire event TRBs coherently before decoding them, use barriers and correct cycle-bit publication, and establish transfer completion or quiescence before ring retirement. A completion pointer for an early error/short packet is not automatically the TD's last pointer; the kernel must resolve the owned TD and its cancellation/retirement proof.

Ring identities must be unique across live/reconstructed rings. Endpoint identities must include controller, slot and endpoint; generations must change on reconnect. Tokens are software bookkeeping only: generation checks cannot protect a reused physical address from a stale hardware event. The kernel must prevent that reuse until event retirement is proved.

## Review follow-ups resolved in this slice

The event-backlog policy here supersedes the unbounded deferral sentence in the readiness contract. After processing at most 256 events, the caller must invoke `Endpoint::service` even if more remain. A pending control transfer can defer deadline evaluation for fewer than four successive service calls and fewer than four elapsed milliseconds. Persistent backlog produces `ControllerFault` and `Offline`, never a guessed transfer timeout. Interrupt-IN has no deadline to defer and ignores this accounting, so unrelated event bursts cannot kill an idle keyboard. Recovery deadlines are never deferred. Tests cover both the bounded control path and an interrupt request surviving the same storm.

Device revisions through `0x02ff`, including `0x0201` and `0x0210`, are accepted; the port speed determines packet-size validation. Composite configurations with any bulk/isochronous endpoint or nonzero alternate setting remain rejected as a whole. Skipping unsupported interfaces is deferred rather than claiming such composites are usable. Link TRBs preserve the preceding TRB's CH bit regardless of submission batch length. An event-consumer error leaves the cursor unchanged and requires controller-fault handling, not repeated draining. Successful control completion is reported only after Status, not on an intermediate short Data stage. Non-EP0 lifecycle instances are interrupt-IN only; interrupt-OUT is unsupported.

Recovery is bounded for every completion code. Babble (3), USB transaction error (4) and STALL (6) start the same full-pipe recovery sequence. Data-buffer errors, TRB errors, unexpected stopped codes and all unsupported/reserved/vendor codes fail closed immediately to `Offline`; they are not assumed to be in a state that accepts Reset Endpoint. Tests cover all 256 code values for both EP0 and interrupt endpoints. `Offline` requires the future driver to stop/reset the controller, disable bus mastering and quarantine memory until DMA stoppage is proved; it is not permission to free buffers.

Data-toggle policy follows [xHCI 1.2b section 4.6.8](https://cdrdv2-public.intel.com/625472/625472_xHCI_Rev1_2b.pdf): reset uses TSP=0; non-EP0 recovery then requires successful CLEAR_FEATURE(ENDPOINT_HALT) before Set TR Dequeue Pointer and event retirement. This resets both host and device toggles. EP0 omits CLEAR_FEATURE and the next request starts with SETUP. No failed TD is silently retried. A failure or an elapsed 2000 ms at any recovery step moves offline; acknowledging a step never restarts the budget. Stop Endpoint for cancellation preserves transfer state and skips the retired TD without an unnecessary toggle reset. Detach during recovery retains the original budget.

Time inputs are monotonic wrapping milliseconds, with each compared interval less than half the counter range. The future driver's calibrated frozen-clock watchdog remains required, and must call `fault` on clock failure. Pure lifecycle tests do not calibrate HPET or guarantee a cooperative scheduler's service interval. The four-call event-storm bound is independent of this unresolved hardware clock gate.

## Validation and handoff

Executed on this branch:

```powershell
cargo fmt
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test -p klib usb:: -- --nocapture
cargo test
cargo build --target x86_64-unknown-uefi
git diff --check
```

The 16 USB unit tests pass. They include USB 2.x revision acceptance, Link CH preservation, idle interrupt requests under backlog, more than two ring traversals, full-ring atomic failure, stale/foreign/out-of-order retirement, invalid event pointers, all completion codes, recovery sequencing, timeout wraparound, detach races, descriptor prefix truncation and deterministic single-byte mutation sweeps across all three speeds. Workspace tests pass after copying the extracted reference tree into this worktree; no VM or original image was written. Tests that require the absent original ISO may still self-skip. The UEFI command builds the workspace default members, including `klib`; it is not a kernel boot test.

Direct code/security review checked slice bounds, integer ranges, terminal-completion uniqueness, recovery budgets, cycle transitions and the absence of unsafe code. The coordinator supplied Opus change requests on `bbcf96f`; the repaired head requires re-review. The shared implementation plan and readiness document were left unchanged under the coordinator's shared-file restriction; this task-specific document records the completed host slice and contract refinements.

Next, review this PR head before hardware integration. The remaining owner work is typed control/command construction, PCI/DMA/MMIO ownership, scheduled service and calibrated clock-fault detection, then #32-coordinated isolated QEMU enumeration/hotplug/fault validation. No phase-7, USB input or issue-25 acceptance is marked complete by these host tests.
