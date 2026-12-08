# P7-usb: xHCI readiness and implementation contract

This is the proposed implementation contract for [issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25), based on `40e5748be576092a021423f660683b3c362384c1`. It does not implement a driver, complete phase 7, or prove USB input.

## Evidence and scope

The baseline interfaces below constrain the proposed driver. Capability inspection establishes available emulator options, not successful guest behavior.

| Baseline interface | Finding and consequence |
|---|---|
| `kernel/src/pci.rs`, `read` / `write` | Configuration mechanism 1; no discovery, BAR sizing or capability walker. Interrupt exclusion protects CF8/CFC only on the current CPU. Add bounded BDF discovery and typed access in this owner; coordinate multicore serialization before another CPU uses it. |
| `kernel/src/paging.rs`, `init` | Identity maps at least 4 GiB with 2 MiB pages, leaf flags `0x87`. It provides no device mapping/cache-attribute API. Identity mapping alone does not prove safe MMIO or coherent DMA. Reject an unmapped BAR; coordinate mapping/cache policy rather than adding an alias. |
| `kernel/src/mem.rs`, `malloc_aligned`, `AdamHeap` | Alignment exists, but the public helper throws on failure and no allocation carries a DMA address limit or controller lifetime. Use fallible allocation, checked physical extent and explicit ownership. Never keep owned buffers across a HolyC callback/throw. |
| `kernel/src/timer.rs`, `hpet`, `jiffies` | HPET is initialized and checked as a 64-bit counter. Use elapsed HPET ticks with checked conversion and a secondary finite polling budget; do not use an unbounded `busy` wait. |
| `kernel/src/main.rs`, `bring_up`; `kernel/src/task.rs` | Memory, APIC and HPET precede input initialization; only PS/2 IRQs are routed. The baseline still rejects a missing i8042 controller. Polling xHCI can avoid an initial MSI/IRQ integration, but needs an explicitly scheduled CPU0 service point. |
| `tools/scripts/run_kernel.py`, `run` | Accepts `TOS_QEMU_ARGS`; uses mutable `target/esp`, `target/serial.log` and `target/ovmf-vars.fd`, and normally types a reboot at desktop readiness. It has no USB acceptance oracle or deterministic detach/fault timing. Do not treat its exit as USB success. |

The phase-7 outline in `Implementation-Plan.md` and `RustPort-Plan.md` still requires USB input, storage installation and other drivers. This slice is one controller, directly attached USB 1.x/2.0 devices, endpoint-zero enumeration, and the reusable interrupt-transfer boundary for later HID consumers. Hubs, SuperSpeed devices, streams, isochronous transfers, bulk class drivers, HID report interpretation and physical hardware qualification are outside this first slice; unsupported capabilities must fail explicitly. PS/2 remains available. Enumeration alone cannot close the broader phase gate.

Authoritative references are [Intel xHCI 1.2b](https://cdrdv2-public.intel.com/625472/625472_xHCI_Rev1_2b.pdf), particularly sections 4.2–4.4, 4.6, 4.9, 4.19, 4.20 and 4.22; [USB-IF USB 2.0 specification](https://www.usb.org/document-library/usb-20-specification), chapter 9 for descriptors/requests; and [QEMU USB emulation](https://www.qemu.org/docs/master/system/devices/usb.html). Intel covers controller initialization, slot/device lifecycle, command/transfer/event rings and firmware handoff. QEMU documents an xHCI bus with explicitly attached devices and monitor hotplug. The policy limits below are proposed project limits, not claims of full specification compliance. Before hardware support, review the newer xHCI revision/errata against the selected controller.

## Reusable transfer and lifecycle contract

Use concrete private Rust types first, without a driver framework or exported HolyC ABI. Keep descriptor parsing and ring/state arithmetic in a hardware-independent `klib` module so the existing Cargo host tests exercise production logic. MMIO and device access remain in the kernel's controller module.

* A device handle contains controller identity, slot and generation. An endpoint handle additionally identifies the endpoint address and active configuration. A recycled slot never validates an old handle.
* The lifecycle is `Disconnected -> Debouncing -> Resetting -> Addressing -> Describing -> Configuring -> Ready -> Quiescing -> Disconnected`. Any active state may enter `Quiescing` on removal/error; unrecoverable controller faults enter `Offline`. Publish `Ready` only after validated descriptors, successful SET_CONFIGURATION and Configure Endpoint. Address assignment uses xHCI Address Device, not an independently sent SET_ADDRESS. For full-speed endpoint zero, fetch its initial descriptor bytes and use Evaluate Context to update the maximum packet size before the full read.
* `submit_control(handle, setup, data, deadline)` and `submit_interrupt_in(endpoint, capacity)` return a transfer ID or a synchronous error. Interrupt-IN may remain pending while a device has no data; it has no automatic idle timeout. Completion, explicit cancellation, detach or a controller fault ends it. Setup direction and `wLength` must agree with the bounded data buffer; zero-data requests have no data stage. Reject unsupported transfer kinds before reserving DMA or ringing a doorbell.
* Submission copies OUT data into driver-owned DMA memory. IN data is exposed only as a bounded completed result; callers never lend stack memory to hardware. No callback is invoked from ring processing. Consumers poll a completion queue and explicitly submit the next interrupt read.
* Accepted transfers produce exactly one terminal result: `Success(actual_length)`, `ShortPacket(actual_length)`, `Stall`, `Disconnected`, `Timeout`, `Cancelled`, `ControllerFault` or `ProtocolError`. Synchronous failures include `InvalidHandle`, `InvalidDescriptor`, `Unsupported`, `NoMemory` and `QueueFull`. Preserve the raw completion code for diagnosis; clamp nothing silently. A residual length greater than the submitted length is a protocol fault.
* `cancel(id)` is idempotent. A terminal timeout/cancel result invalidates the caller's transfer, but does **not** release DMA memory. Stop Endpoint and establish a safe dequeue position (or Disable Slot on detach); retire pending events before reusing ring storage. If bounded recovery fails, stop/reset the controller and disable PCI bus mastering. Quarantine allocations until DMA is demonstrably stopped; an unresponsive controller must remain offline with its finite allocation budget retained.
* A STALL completes the affected transfer once and blocks further submissions to that endpoint until recovery. Reset Endpoint transitions the halted xHCI endpoint to stopped; Set TR Dequeue Pointer skips the retired TD. For non-EP0 endpoints, also clear the device halt with CLEAR_FEATURE(ENDPOINT_HALT) over EP0 before resuming traffic. EP0 does not use that request: its next SETUP clears the device-side protocol stall, after controller-side recovery. Complete all recovery within the 2 s budget or take the controller offline with DMA quarantined. See xHCI sections 4.6.8 and 4.6.10.
* On detach, invalidate handles first, reject new submissions and complete pending requests once. `Disconnected` is observable without waiting indefinitely for a command. Internal cleanup may continue with memory quarantined. A late event cannot complete a newly connected device's transfer: validate active TRB ownership, endpoint, slot and generation, and never reuse a DMA address while a stale event can still refer to it.

CPU0 owns controller mutation initially. Target a service call each millisecond while transfers are active; cooperative scheduling cannot guarantee that interval. Process pending event-ring completions before evaluating deadlines, so late service does not misclassify already completed transfers. Process at most 256 events per call; if more are pending, defer deadline decisions until the backlog is drained. Yield between calls. Interrupt-disabled sections protect short bookkeeping only, never an entire hardware wait. Coordinate this service point in `main.rs`/`task.rs`; it is not available in the baseline.

## Bounded implementation policy

| Resource or operation | Proposed bound and invariant |
|---|---|
| PCI and capabilities | At most 256 buses × 32 devices × 8 functions; class/subclass/prog-if `0x0c/0x03/0x30`. Validate BAR type, width, alignment, checked extent and mapping before MMIO. Probe sizes only with decoding disabled and restore configuration. Walk at most 64 extended-capability nodes, all within the BAR, with visited offsets and checked forward progress. |
| Controller | One controller, at most 8 active slots and 16 root ports; reject excess ports for this slice instead of silently indexing past arrays. Read context size, address width, supported protocols and page-size capabilities. Support both context sizes or reject explicitly. Support up to 31 scratchpad pages; reject larger requirements, following Table 6-1's 248-byte scratchpad-array bound in [P7-USB-Integration.md](P7-USB-Integration.md). The hardware count encoding is wider; expanding this conservative policy requires resolving that discrepancy. |
| DMA | At most 1 MiB total pinned/quarantined controller allocation. Use 4 KiB aligned, physically contiguous pages for ring segments and scratchpads; validate all extents and controller address width. Reject unsupported page sizes/address limits. DCBAA, contexts and ERST have their required alignment. MMIO is volatile; publish descriptors before ownership/cycle bits and doorbells, and acquire completed data before exposing it. Specify architecture barriers and cache policy in the unsafe implementation review. |
| Rings | One 256-TRB command segment, one 256-TRB event segment and one 256-TRB segment per active endpoint. Command/transfer segments reserve a Link TRB; event ring uses ERST, no Link TRB. Keep one additional producer position unused to distinguish full/empty. Never cross a 64 KiB boundary with a segment or data TRB buffer extent. Track occupancy and cycle transitions explicitly. |
| Submission | At most 32 outstanding transfers controller-wide and one per endpoint initially; at most 8 endpoints including EP0 per device. Control payload at most 4096 bytes; interrupt-IN at most 1024 bytes and no larger than the validated endpoint allowance. Reserve an entire TD atomically; rollback a failed reservation without publishing partial TRBs. |
| Descriptors | Device descriptor exactly 18 bytes with correct type; initial EP0 read at least 8. Configuration header at least 9 bytes, `9 <= wTotalLength <= 4096`, at most 4 configurations and 8 interfaces. Fetch each configuration by index, select a supported configuration with alternate setting zero. Reject too many endpoints/interfaces rather than truncating. |
| Parsing | Parse only the actual returned bytes. Every nested descriptor has `bLength >= 2` and lies within `wTotalLength` and the returned length. Known descriptors meet their minimum size. Checked addition advances the cursor; unknown bounded descriptors are skipped. Validate interface association, unique active endpoint addresses, declared counts, direction/type, speed-specific packet size and interval. Reject unsupported alternate settings needed to operate a device. Optional strings are not required for readiness. |
| Time | 100 ms stable-connect debounce; 1 s each for firmware handoff, controller halt/reset readiness, port reset, command completion and EP0 transfer; 10 s absolute enumeration budget. Interrupt-IN has no idle deadline; its resources remain bounded by submission limits and explicit cancel/detach recovery. Recovery, including STALL recovery, gets at most 2 s total, then offline/quarantine. At most one automatic port retry per connection generation, inside the original enumeration budget. |
| Clock failure | Use wrapping elapsed-tick arithmetic with durations below half the counter range, not unchecked absolute additions. HPET deadlines govern normal waits. A separate finite watchdog counts consecutive identical HPET readings, resets on progress, and reports ClockFault rather than transfer Timeout when exhausted. Establish and test its conservative threshold against the HPET period and fastest supported polling rate before implementation; a fixed total poll count must not shorten a functioning-clock deadline. Guest deadlines and the host watchdog are separate measurements. |

Treat PORTSC change bits, ERDP.EHB, USBSTS status bits and IMAN.IP according to their write-one-to-clear semantics: construct writes from permitted fields, not blind read-modify-write. Validate event type, aligned in-range TRB address, active owner and lengths before dereferencing. An unexpected/corrupt event fails the affected controller safely. The 32-transfer submission cap limits transfer-completion bursts, but commands and port events also consume the event ring. Event Ring Full requires bounded recovery, never success with dropped completions. Test wraparound after more than two complete ring traversals.

## Exact QEMU fixture

The following read-only commands **ran successfully** in this pass:

```powershell
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' --version
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -device qemu-xhci,help
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -device usb-kbd,help
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -device usb-mouse,help
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -machine help
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' -accel help
```

Observed: `11.1.0 (v11.1.0-12130-ge470268ff4)`; `pc-q35-11.1` and `pc-i440fx-11.1`; `tcg` and `whpx`. xHCI exposes `p2`, `p3`, `msi`, `msix`, `streams`; HID devices expose `port`, `usb_version`, `msos-desc`. Firmware files exist: `edk2-x86_64-code.fd` (3,653,632 bytes), `edk2-i386-vars.fd` (540,672 bytes). Accelerator listing does not prove WHPX can run on this host. No descriptor injection or deterministic controller-stall option appeared in these device help outputs.

The exact future fixture is below. It is **unrun**, and combined argument acceptance, firmware enumeration, speed and port mapping must be confirmed by the first coordinated boot. Issue [#32](https://github.com/AMisljenovic/templeos-rs/issues/32) owns harness scripts and VM resources. It must provision a unique `target/p7-usb/run-001/` directory containing a private `esp/EFI/BOOT/BOOTX64.EFI`, matching `esp/TempleOS.IMG`, no stale `Test.HC`, and a fresh private `ovmf-vars.fd`. Never copy over a live run. The command runs from this worktree, using relative FAT paths to avoid QEMU's drive-letter parsing problem.

```powershell
& 'C:/Program Files/qemu/qemu-system-x86_64.exe' `
  -machine pc-q35-11.1,usb=off -accel whpx -m 2048 -smp 1 `
  -drive 'if=pflash,format=raw,readonly=on,file=C:/Program Files/qemu/share/edk2-x86_64-code.fd' `
  -drive 'if=pflash,format=raw,file=target/p7-usb/run-001/ovmf-vars.fd' `
  -drive 'format=raw,file=fat:rw:target/p7-usb/run-001/esp' `
  -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off,streams=off `
  -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off `
  -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off `
  -serial file:target/p7-usb/run-001/serial.log `
  -qmp stdio -monitor none -display none -nic none -no-reboot
```

Retain QMP input/output separately from serial. After the greeting, send these exact JSON messages, one per line, waiting for each response. Issue the removal only after the guest has logged a pending transfer on `usbkbd`; finish the removal before adding a new device on the same port.

```json
{"execute":"qmp_capabilities","id":"caps"}
{"execute":"device_del","arguments":{"id":"usbkbd"},"id":"remove"}
{"execute":"device_add","arguments":{"driver":"usb-kbd","id":"usbkbd2","bus":"xhci.0","port":"1","usb_version":2,"msos-desc":false},"id":"add"}
{"execute":"quit","id":"quit"}
```

The harness must wait for `DEVICE_DELETED` and the guest's removal/retirement evidence before `device_add`; an initial `device_del` return only acknowledges the request. The host watchdog terminates only its own process after 120 s and records timeout as failure. Use WHPX first; repeat with `-accel tcg`, a new run directory and unchanged guest deadlines, comparing failures against clean main because baseline TCG failures are known. Also run an empty-controller fixture (omit both HID `-device` arguments), a no-controller compatibility fixture (omit all three), and USB 1.x variants (`usb_version=1`, observed speed logged). These are separate runs, never changes to a live ESP.

## Validation matrix and oracles

All rows below are **pending implementation/execution**. Stock HID emulation supplies valid descriptors and hotplug, not arbitrary malformed descriptors. Host tests must exercise the actual parser/ring/lifecycle code, not a parallel model. Development-only injection at the driver's completion/descriptor boundary must be visibly tagged in logs and excluded from normal boots; it cannot prove physical-controller fault handling.

| Case | Injection or action | Required result |
|---|---|---|
| Cold enumeration | QEMU keyboard + mouse fixture | Two distinct ready generations; valid device/config/interface/endpoint summaries; SET_CONFIGURATION and endpoint setup complete; no HID input claim. |
| Empty/absent controller | Two fixtures above | Bounded discovery; desktop and PS/2 regression gates preserved. |
| Truncation | Host parser tests for every prefix of a valid device/configuration blob | Only complete valid inputs accepted; no read outside slice, no panic. |
| Malformed lengths | `bLength` 0/1/overrun; total length 0/8/4097/65535; returned bytes shorter than declared total | Explicit descriptor error and no configured endpoint; finite cursor progress. |
| Malformed hierarchy | Endpoint before interface, duplicate address, incorrect counts, too many interfaces/endpoints, invalid packet size/interval, unsupported alternate setting | Reject deterministically with no ring publication or leak. |
| Short/stall/failure | Host completion tests plus guest injected residual too large, short descriptor, STALL, transaction error | Correct typed result; no out-of-bounds result length; subsequent supported transfer succeeds or controller is explicitly offline. |
| Ring boundaries | Fill to capacity, overfill, wrap >512 completions, wrong cycle, unaligned/out-of-range event pointer, duplicate completion | QueueFull before overwrite; correct cycle accounting; duplicate cannot complete twice; invalid pointer never dereferenced. |
| Disconnect race | QMP removal while EP0 or interrupt-IN is pending; deterministic host event permutations before/after completion | Exactly one terminal result; no DMA reuse until quiesced; mouse remains usable unless controller-wide recovery is explicitly logged. |
| Reconnect/stale event | Re-add same port, then replay old completion in host/guest injection | New generation; stale handle rejected; no completion delivered to new device. Repeat 100 cycles with bounded allocation totals. |
| Idle interrupt-IN | Leave keyboard idle beyond 1 s, then deliver input or cancel | No automatic timeout/reset traffic while idle; exactly one completion or cancellation with safe DMA retirement. |
| Transfer timeout | Suppress an EP0 completion in host and development guest injection | Deadline result and bounded Stop Endpoint/recovery; no free while hardware may write. No change to production timeout constants. |
| Late service | Queue a completion, advance fake HPET beyond deadline, then service | Pending completion wins over timeout; remaining events are drained before deadline decisions. |
| STALL recovery | Stall EP0 and a non-EP0 endpoint separately | Reset Endpoint and safe dequeue repair precede reuse; non-EP0 device halt is cleared; subsequent transfer succeeds or bounded recovery takes controller offline. |
| Controller/clock stuck | Suppress command completion, freeze fake HPET, force never-clearing reset, fail recovery | Poll budget/host watchdog detects failure; controller offline and allocations quarantined, no repeated unbounded allocations. |
| DMA/setup limits | Allocation failure, address above 32-bit limit when AC64 is clear, unsupported scratchpad/page requirements, BAR arithmetic overflow | Clean failure before bus mastering/doorbells; existing desktop remains available. |

Proposed production module, **not present in this baseline**: `klib/src/usb.rs`, containing hardware-independent descriptor parsing and ring/lifecycle arithmetic with unit tests. Register it in `klib/src/lib.rs`; the kernel consumes the same logic. Tests then run under the existing workspace gate without a standalone harness or new dependency. The filtered command must execute real tests, not count zero matching tests as coverage:

```powershell
cargo test -p klib usb:: -- --nocapture
cargo test
```

Guest fault-injection selection and automation commands remain a readiness gate with #32; no nonexistent `test_usb.py` command is presented as usable. Agree a development-only selection mechanism before implementation launch. Each run must record source SHA/dirty diff, tool versions, exact argv, firmware and image hashes, case ID, injected-vs-real classification, device generation, transfer ID, raw completion code, actual bytes, elapsed guest ticks, allocation/retirement counters, serial/QMP transcript and final verdict. A desktop prompt or zero process exit code is not the oracle. Require one terminal completion per accepted transfer, no outstanding DMA after successful quiescence, no increasing allocation total across reconnect cycles, and explicit bounded quarantine after failed recovery.

The implementation additionally retains the issue's existing gates (run in a prepared worktree under #32's VM ownership):

```powershell
cargo test
cargo fmt --check
cargo clippy --all-targets
cargo build --target x86_64-unknown-uefi
cargo clippy -p kernel --target x86_64-unknown-uefi
py -I tools/scripts/test_kernel.py
py -I tools/scripts/test_kernel_ref.py
py -I tools/scripts/test_kernel_diff.py
```

Reference/corpus assets must be provisioned read-only or copied into isolated fixtures; do not run these against mutable shared root outputs. Reproduce failures on clean main and WHPX without relaxing bounds. This documentation-only pass runs no Rust or kernel behavior gates; its checks are source/capability inspection, document review and `git diff --check`.

## Remaining readiness gates and handoff

1. Resolve shared DMA/MMIO and service contracts, including a calibrated frozen-clock watchdog threshold and host tests proving normal deadlines are not shortened. The proposed contract is not implemented behavior.
2. #32 confirms isolated image/output provisioning, serialized VM ownership, QMP transcript capture and watchdog cleanup. Agree the exact automation command and guest fault-injection selector; those do not exist yet. Confirm the combined fixture in a first authorized boot before claiming feature readiness.
3. Coordinate narrow changes to `main.rs`/`task.rs` service scheduling and `paging.rs` MMIO/cache policy; define a fallible pinned DMA allocation path and cross-core PCI serialization if phase 6 lands first. The USB owner owns `pci.rs` and new USB/xHCI modules, not unrelated shared infrastructure.
4. Implement host-testable parser, ring accounting and lifecycle first; pass the matrix's host cases. Then implement DMA/MMIO, controller reset and command/event rings, root-port enumeration and cancellation. Add interrupt-IN transport only through the same lifecycle contract before handing to HID consumers.
5. Record actual guest enumeration, hotplug, error and timeout evidence plus compatibility gates. Recheck CI/branch requirements. Keep issue #25 open until its implementation acceptance is met; HID/phase-7 input acceptance remains separate.

The fixture capability prerequisite is investigated and the contract is reviewable. Implementation readiness remains conditional on gates 1–3; no successful USB feature tests are claimed.
