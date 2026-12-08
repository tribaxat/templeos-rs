# P7 USB controller integration checkpoint

This is the integration design for [issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25), based on merged PCI runtime `14d1ea5018385c1c1397cd5c5d45005ce154b624` and the production `klib::usb` builders. It is a source/fixture checkpoint, not a controller implementation or successful enumeration report. Read it with [P7-PCI-Host.md](P7-PCI-Host.md), [P7-USB-Host-Logic.md](P7-USB-Host-Logic.md) and [P7-USB-Commands.md](P7-USB-Commands.md). Where the original readiness document describes pre-PCI interfaces or unlimited backlog deferral, the merged source and the later USB host contract take precedence.

## Evidence and the first blocking boundary

Inspection covered `kernel/src/pci.rs` (`scan`, `Device::claim`, `probe_bars`, `map_bar`), `paging.rs::map_mmio`, `boot.rs::read`, `timer.rs::{init,hpet}`, and the USB parser/ring/lifecycle/builders. Neither checkout is CodeGraph indexed. The root checkout, original assets and other owners' files were read only. No unpublished #24 DMA proposal was read or assumed.

The merged PCI boundary deliberately requires **pre-existing quiescence** for claim, probing and mapping. Owned PCI Command operations (`enable_decode`, `enable_master`, `disable_master`, `disable`) merged subsequently at `64be9a7`, but they do not supply first access for firmware takeover. Consequently the following sequence is conditional on a coordinator-reviewed bootstrap/resource contract; USB cannot safely call `claim` on a live firmware controller and then argue that its later reset established the missing precondition. ExitBootServices and a cleared bus-master bit alone do not prove drained DMA. Destructive BAR sizing cannot precede that proof.

Two supported bootstrap choices need a shared-owner decision: firmware-side quiescence with recorded postconditions before ExitBootServices, or an exclusive takeover authority using trusted assigned resource extents and a reviewed initial mapping path before destructive probing. Neither exists in the merged API. The controller stays unattached until one is implemented. Do not bypass the claim table with legacy writes or duplicate CF8/CFC access in USB. The PCI claim persists after drop; a failed attach retains ownership and records the failure.

Primary reference: [Intel xHCI 1.2b, April 2023](https://cdrdv2-public.intel.com/625472/625472_xHCI_Rev1_2b.pdf), sections 4.2, 4.20, 4.22.1, 5, 6.1, 6.2.5 and tables 6-1, 6-61/63. **PR80-F1 / PR97-F1 correction:** Table 6-1 (printed pages 402–403) requires the Input Control Context at the Input Context base to be 64-byte aligned within PAGESIZE. The Command TRB pointer descriptions say 16-byte alignment and reserve only bits 3:0; this conflicts with the stronger structure requirement. The structure table governs: `InputContext::new` now rejects non-64-byte-aligned bases for both CSZ layouts. Output Device Context bases also require 64-byte alignment; contained Slot/Endpoint Contexts require at least 32-byte alignment. Input contexts remain contiguous within one page. Allocate input/output on separate 4-KiB pages by policy, and never overlay controller-owned output contexts with input contexts. Scratchpads are initialized before Run and subsequently private to the controller.

The following register and capability plan is cross-checked against the primary [Linux xHCI register definitions](https://github.com/torvalds/linux/blob/master/drivers/usb/host/xhci.h) and [capability masks](https://github.com/torvalds/linux/blob/master/drivers/usb/host/xhci-caps.h). Firmware semaphore and relative capability links are corroborated by [xhci-ext-caps.h](https://github.com/torvalds/linux/blob/master/drivers/usb/host/xhci-ext-caps.h). These upstream links were inspected on 2026-12-08; they are implementation evidence, not the exact installed QEMU revision or vendored code.

## Checked register envelope

The fixed-header/envelope and page/resource checks below now have a pure host implementation in `klib::usb::capability`; see [P7-USB-Capabilities.md](P7-USB-Capabilities.md). They are not an MMIO API or complete controller admission. Retain the probed lower BAR's base and size alongside the mapping. Before every access require `offset % width == 0`, checked `offset + width <= size` and checked `base + offset`; CPU mapping/cache ownership must already hold. Use volatile aligned 32-bit accesses. Pointer-register writes use documented low/high DWORD order while the controller/interrupter is stopped; compiler fences alone do not define the DMA contract. Never make a Rust slice over registers or derive a pointer from an unchecked capability offset.

| Region | Exact byte envelope to validate before use |
|---|---|
| Capability header | First `[0,0x1c)`; read DWORDs at 0,4,8,0xc,0x10,0x14,0x18. HCIVERSION policy recognizes released revisions 0x0100, 0x0110 and 0x0120; CAPLENGTH must be at least 0x20, divisible by four, and within the BAR. Require the snapshot through HCCPARAMS2 at 0x1c for version >= 0x0110, after checking `[0x1c,0x20)`. |
| Operational envelope | `op = CAPLENGTH`; reserve `[op,op+0x400)` against other regions/capabilities, including its reserved holes (PR142-F2). Only defined registers may be accessed: USBCMD +0, USBSTS +4, PAGESIZE +8, DNCTRL +0x14, CRCR +0x18 (8 bytes), DCBAAP +0x30 (8), CONFIG +0x38. The expanded exclusion does not authorize reserved-register reads or writes. |
| Root ports | Require `[op+0x400,op+0x400+16*MaxPorts)`; port p is `op+0x400+16*(p-1)`, p in 1..MaxPorts. Reject MaxPorts=0 or >16 by first-slice policy. |
| Runtime | `rt = RTSOFF & ~0x1f`; require `[rt,rt+0x20+0x20*MaxIntrs)`, with MaxIntrs in 1..1024. Interrupter zero starts at rt+0x20: IMAN +0, IMOD +4, ERSTSZ +8, ERSTBA +0x10 (8), ERDP +0x18 (8). Only interrupter zero is used. |
| Doorbells | `db = DBOFF & ~3`; require `[db,db+4*(MaxSlots+1))`, MaxSlots in 1..255. DB0 is command, DBslot is transfer; enabled slots are only 1..min(MaxSlots,8). |
| Extended capabilities | First offset `(HCCPARAMS1 >> 16)*4`; zero means absent. At most 64 headers, each checked before read. Next offset is current plus `4*((header >> 8)&255)`, never BAR-relative. Zero next terminates. Nonzero unsigned links strictly advance, so no cycle/visited set is needed; checked addition and the finite count still apply. All consumed bytes stay within BAR. Legacy capability consumes 8 bytes; Supported Protocol consumes 16 plus `4*PSIC` bytes. Unknown capabilities consume only their header and checked link. |

Reject nonzero reserved low DBOFF/RTSOFF bits rather than allowing masking to conceal malformed input. Capability, operational/port, runtime and doorbell envelopes must not overlap each other's defined register ranges; extended capabilities may occupy the non-fixed capability area (QEMU does this), but may not alias the fixed header or writable regions. Check each interpreted capability's complete record against its next header too. The copied-metadata [extended module](P7-USB-Extended-Capabilities.md) now checks these bounds and protocol port ranges, including overlap, and resolves only the USB2 implied speed map. Explicit PSI tails and unsupported protocols are retained as opaque metadata and cannot use implied mapping. Missing/unsupported protocol data is an explicit unsupported attach, not a guessed port mapping. The port's actual speed governs packet validation.

Writes use register-specific masks. In particular, no blind read-modify-write on PORTSC, USBSTS, IMAN or ERDP: keep reserved fields, acknowledge only intended W1C bits and preserve permitted ordinary fields. Do not clear PORTSC.PED by echoing it. A poll-only controller keeps USBCMD.INTE and IMAN.IE zero and never enables MSI/MSI-X; event-ring updates remain necessary. Debug/virtualization capabilities are not enabled. Mapping rejection, unsupported version/capability, all-ones reads or HSE/HCE leave USB offline.

## Ownership, reset and memory requirements

After the bootstrap gate, retain one CPU0 owner. The policy below does not authorize cache transitions after APs are online: merged `map_bar`/`map_mmio` require sole CPU0 page-table use, physical=PCI bus addresses, no aliases and quiescent users of the entire rounded 2-MiB region. Shared RAM, unexpected PAT index 3, high/unmapped BARs or conflicting reservations are attach failures until the mapping owner supplies a reviewed alternative.

1. Obtain exclusive resource authority and complete firmware handover through the bootstrap path. If a USB Legacy Support capability exists, request OS ownership (bit 24), wait for BIOS ownership (bit 16) to clear within 1 s, then disable its defined SMI enables and acknowledge only defined legacy status bits. Do not force-clear BIOS ownership on timeout. Absence of this capability is not proof that UEFI has stopped all controller use.
2. With MMIO available and firmware finished, wait for CNR=0, clear R/S and interrupt enables, and wait for HCHalted=1. Reset only while halted: set HCRST, wait for it to clear and for CNR=0. Each readiness/halt/reset wait is bounded to 1 s; fault leaves attachment failed. PCI configuration is not reset by HCRST. Bus mastering off is containment, not a substitute for halt/reset/drain evidence.
3. Re-read/check capabilities after reset; allocate the objects below under a fallible owned DMA contract. Zero new rings and contexts, set initial software producer/consumer cycle state to true, initialize the command/transfer Link TRBs, and populate ERST. Install CONFIG.MaxSlotsEn, DCBAAP, CRCR (RCS=1), ERSTSZ=1, ERDP at the event-ring base and ERSTBA in the controller-defined initialization sequence while stopped. Do not write owned output contexts after activation.
4. The bootstrap authority must establish prior quiescence before the existing owned `enable_decode` can be used for MMIO access with mastering disabled. The current API still cannot establish its own takeover preconditions. Only when all pointers, cache policy and publication barriers are ready may owned `enable_master` enable bus mastering while retaining memory decoding with a **16-bit** Command transaction, preserving Status. Then set R/S and wait for HCHalted=0. Issue a No Op command and require its matching completion before enumeration. No automatic retry after failed controller recovery.
5. For USB2 root ports, apply power only if supported, debounce 100 ms, reset with a constructed PORTSC write and bound completion to 1 s. Enable Slot, create zero output/input contexts, Address Device and fetch initial/full descriptors. Update full-speed EP0 packet size through Evaluate Context. Configure endpoint contexts and SET_CONFIGURATION must both succeed before Ready. Keep the 10 s per-connection absolute budget; report unsupported devices and retain PS/2.

The reset/handover mechanics are corroborated by the legacy masks above and [QEMU's controller implementation](https://github.com/qemu/qemu/blob/master/hw/usb/hcd-xhci.c), especially USBCMD/USBSTS handling and capability reads. Its fixed capability/operational/runtime/doorbell offsets explain why the fixture should exercise checked offsets rather than hard-code them in the driver. Upstream emulation defaults do not prove real firmware takeover or scratchpad behavior.

Requirements submitted to the **#24-owned DMA proposal**, without assuming its unpublished interface:

| Object | Required extent/alignment and lifetime |
|---|---|
| All allocations | Physical extent, CPU address, zeroing, address-limit check and pinned ownership must be explicit; allocation failure returns an error. AC64=0 requires every byte below 4 GiB. AC64=1 still requires a valid platform DMA aperture; BAR width does not imply DMA width. |
| DCBAA | `(MaxSlotsEn+1)*8` bytes, 64-byte aligned within a page; entry 0 points to scratchpad array or zero. |
| Contexts | CSZ=0: output 1024/input 1056 bytes; CSZ=1: output 2048/input 2112. Both bases 64-byte aligned; contiguous and contained within the selected page. Slot/endpoint entries are at least 32-byte aligned under either layout. Separate 4-KiB pages are the initial allocation policy. |
| Scratchpads | `count = (((HCSPARAMS2 >> 21)&31)<<5) | ((HCSPARAMS2 >> 27)&31)`; initial integration rejects >31. Require PAGESIZE bit 0 and select 4096; otherwise unsupported. Pointer array is count*8 bytes (at most 248), 64-byte aligned within one page; each scratchpad is a separately owned 4096-byte page. |
| Rings | One 4096-byte/256-TRB segment per command/event/endpoint ring, 4096-byte aligned by policy, never crossing 64 KiB. ERST is one 16-byte entry in a 64-byte-aligned reserved extent. Event ring has no Link TRB. |
| Payloads | Control <=4096; interrupt-IN <=validated endpoint packet size and <=1024. Each data TRB extent stays in a 64-KiB window. No caller stack buffers; OUT copied before publication, IN exposed after completion/acquire. |

Adjacent Table 6-1 audit: DCBAA and output contexts have 64-byte alignment and PAGESIZE boundaries; Input Control Context is 64-aligned and Slot/Endpoint Contexts 32-aligned. Transfer segments require 16-byte alignment; command/event segments require 64; all segments have a 64-KiB boundary. The existing `ProducerRing::new` requires 64-byte alignment for command and transfer rings, a safe stronger transfer constraint. ERST requires 64-byte alignment and has no table boundary restriction; the proposed single-entry reserved extent satisfies that. Scratchpad arrays require 64-byte alignment within PAGESIZE; buffers require page alignment and a page boundary. The [host DMA layout](P7-USB-DMA-Layout.md) now computes those object addresses using merged Pool bookkeeping, without initializing memory or performing kernel DMA allocation/publication. Those runtime operations remain gates. The count encoding permits more scratchpads than Table 6-1's listed 248-byte array maximum; the initial proposal conservatively caps at 31 instead of the earlier readiness bound of 32. Expanding that limit requires resolving the specification discrepancy, not silently exceeding the table.

The merged shared DMA proposal reserves 1 MiB across all owners; xHCI's proposed share is 112 pages (448 KiB), **including quarantine and allocation rounding**. The host resource validator confirms that ceiling with a conservative one-page-per-object peak plan, including a reserved recovery bounce page. Eight slots, up to eight endpoints each, up to 32 active transfers, and 31 scratchpads are independent limits, not a simultaneously guaranteed reservation: reject plans exceeding the quota before publication. See [P7-USB-Capabilities.md](P7-USB-Capabilities.md) for exact accounting. Unsupported limits are never silently clamped. RAM write-back/PCI snooping assumptions, scratchpad no-snoop behavior and CPU/device synchronization remain integration gates; strong UC control-register mapping does not establish DMA coherence. No unpublished allocator implementation, heap-to-bus cast or deallocation scheme is introduced here.

## Publication, event service and retirement

The merged `ProducerRing` is shadow bookkeeping, not live DMA memory. The future publisher must stage a complete validated transfer, reserve completion metadata and DMA, check lifecycle admission and ring capacity under CPU0 serialization, then commit bookkeeping without further fallible steps. Failed admission must leave no pending lifecycle request or published TRB. This atomic submission glue does not exist yet.

For a batch crossing a Link, prepare all payload/address/status fields and subsequent TRBs with their intended cycles, keep the first accessible TRB unowned, apply the DMA release barrier, then publish that first cycle bit last and ring the doorbell after the MMIO ordering barrier. Publish the Link as part of that ordered path. Rewriting a whole live ring from `entries()` is forbidden. A compiler fence is insufficient; the shared DMA contract must define coherent memory access and architecture barriers. Command DB0 value is zero; endpoint doorbells use the validated DCI with stream zero. A fresh epoch/ring identity is required after reset.

Event service loads the expected entry's control word coherently/volatile, checks cycle, then applies the DMA acquire ordering before copying/decoding its other words. Validate event type, physical TRB extent/alignment, active ticket, slot/DCI and generation against software ownership before using it. Never dereference the event's pointer. `EventConsumer::consume` errors are controller faults; repeatedly retrying its unchanged cursor would hang. Reclaiming event entries requires an ordered ERDP update to the next unread entry (DESI=0; handle EHB deliberately), plus separate intentional IMAN.IP/USBSTS acknowledgments. Acknowledge after each bounded batch to return capacity even when more events remain.

The ring ownership/publication principles are also visible in [Linux xhci-ring.c](https://github.com/torvalds/linux/blob/master/drivers/usb/host/xhci-ring.c). This proposal uses the existing project's initial cycle=true convention; source comments about a different initialization stage are not copied as a change to the host contract.

Service processes at most 256 events per call, then checks controller health and **all** pending command, connection, recovery and control-transfer deadlines even if more events exist. The merged control endpoint allows fewer than four calls/four ms of backlog deferral, then faults; interrupt-IN has no idle deadline. That endpoint rule must not be reused to kill idle input during unrelated bursts. Commands need their own 1 s deadline and the same finite backlog-fault policy; device enumeration retains its 10 s absolute cap, recovery 2 s, never restarted per recovery step. Yield between calls, target 1 ms CPU0 servicing, and record actual service gaps. Cooperative scheduling provides no hard latency guarantee.

Use HPET elapsed ticks with checked ceiling conversion from durations and wrapping comparisons below half-range. For the frozen-clock proposal, require a separately validated, invariant, CPU0 TSC progressing during waits. Compare raw HPET progress against TSC elapsed time: no HPET advance for 10 ms of calibrated TSC time becomes ClockFault and offline, not Timeout; normal HPET progress resets this watchdog. The 10 ms threshold is a development policy needing WHPX/TCG calibration before activation, not an observed property of the current timer. Do not use a fixed total poll count that can expire a healthy deadline early. If an independent counter/frequency cannot be established, refuse USB activation. If the CPU or both counters stop, only the 120 s host watchdog can terminate the run; no guest-time guarantee is claimed. Fault injection freezes the USB clock view only, leaving the independent watchdog source live.

For a control request, retain Data-stage short length until Status completes; Status residual is not the Data length. Terminal errors complete once and enter the merged bounded recovery sequence. For cancellation, first Stop Endpoint, then obtain `dequeue_after` for the still-live oldest ticket, Set Dequeue, prove event drainage and retire. Non-EP0 full pipe reset uses TSP=0 and successful CLEAR_FEATURE(ENDPOINT_HALT); EP0 starts the next request with SETUP. Do not restart failed TDs as hidden retries. Offline suppresses new doorbells, completes pending work once, attempts bounded global stop/reset and owned bus-master disable, and quarantines memory until DMA stoppage is proved. Merely disabling PCI mastering or returning a Timeout is not a free operation.

## Concrete development fault selector (proposed, not implemented)

Use the compile-time environment value `TOS_USB_TEST` read by the future USB controller module with `option_env!`. No runtime shell, fw_cfg parser, HolyC export or new dependency is needed. Absent means normal behavior. Accept exactly the strings below in debug/development builds; unknown/empty strings fail the build, and any supplied selector in release fails the build. One selector, one controller, one targeted generation, one injection per run; log selected, armed and fired milestones. The existing runner does not record this variable in `build.env`; preserve its value in a sidecar/transcript and verify the emitted selector and kernel hash. It is **not** an available feature of today's binary.

| Selector | One-shot action and oracle |
|---|---|
| `v1:observe` | No mutation; require No Op completion and keyboard/mouse Ready, then pending interrupt-IN. |
| `v1:descriptor-zero` | After a successful device-descriptor DMA read, mutate byte 0 in a private CPU copy to zero immediately before the production parser. Require rejection, no endpoint publication and bounded slot cleanup. |
| `v1:ep0-event-drop` | Consume/acknowledge the first real GET_DESCRIPTOR completion but withhold it from the completion dispatcher. Preserve its owned DMA/ticket. Require EP0 Timeout, Stop/Set-Dequeue/drain or offline within recovery budget; no early free. |
| `v1:command-event-drop` | Withhold the first No Op completion from the dispatcher after consuming it. Require command deadline and global bounded recovery/offline. |
| `v1:interrupt-stall` | Replace the first keyboard interrupt completion presented to lifecycle logic with code 6. Tag it synthetic; fail closed if the controller's actual endpoint state rejects Reset Endpoint. This exercises failure plumbing, not a real device STALL. |
| `v1:clock-freeze` | After an EP0 submission, return a fixed HPET value only through USB's clock adapter. Require independent-TSC ClockFault and quarantine/stop evidence. |
| `v1:event-backlog` | On four successive CPU0 service calls report synthetic `more_events=true` to an active control request, without fabricating DMA entries or endless events. Require bounded control fault while a separately pending interrupt-IN survives unless global recovery is explicitly invoked. |

The selectors must wrap the production parser/dispatcher/clock boundary; no parallel model or fabricated DMA pointer. Reset-stuck, physical DMA errors and a genuine on-bus stall still need an authorized emulator/real-device mechanism; these selectors cannot establish those acceptance cases. All synthetic evidence carries `injected=1`, selection and target generation/transfer identity. Stock HID QEMU options inspected here provide no arbitrary malformed descriptor or deterministic stuck-controller injection.

## Exact future fixture using existing tools

**No commands below that build/boot/control a VM were executed in this pass.** #14 currently owns the VM lease. Run only after that lease is handed over and the bootstrap, DMA and service gates are reviewed. The selector must first be implemented and identified in emitted evidence; setting an unused environment variable today cannot satisfy the oracle.

Use the existing `run_kernel.run` Python API: it makes a private `target/runs/<id>/esp`, firmware-variable copy, serial log and `run.json`. `keys=None` avoids automatic desktop reboot, and a QMP TCP endpoint is added alongside its existing HMP stdio monitor. This replaces the old readiness document's manually provisioned shared-output recipe. Use a leased loopback port (18250 below); fail if already occupied. No host USB passthrough is included.

```powershell
$env:TOS_TREE = 'C:/Projects/TempleOS/extracted/TempleOS'
$env:TOS_USB_TEST = 'v1:observe'
$env:TOS_QEMU_ARGS = '-machine pc-q35-11.1,usb=off -accel whpx -smp 1 -nic none -device qemu-xhci,id=xhci,p2=4,p3=0,msi=off,msix=off,streams=off -device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off -device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off -qmp tcp:127.0.0.1:18250,server=on,wait=off'
py -I -c "import sys; sys.path.insert(0, 'tools/scripts'); import run_kernel; print(run_kernel.run(timeout=120, keys=None))"
```

The module API, environment variables and argument composition exist in `tools/scripts/run_kernel.py`; the **combined xHCI feature run is unverified**. It builds the kernel and uses only this worktree's output. `TOS_TREE` affects the read-only RAM-image source, not Cargo corpus discovery. Do not change #19's build settings in a shared target. No new Test.HC is supplied. Record the exact selector before launch, then associate the returned run directory with this process and its QEMU PID/argv; never select another session's most recent directory. The host runner terminates its own VM after 120 s and records `timed_out`; an intentionally watchdog-ended run is not automatically a pass.

For hotplug, open a second PowerShell and connect once after the leased QMP endpoint is listening. These commands use the installed .NET runtime, no new helper script. Each read has a 5 s timeout and each response search consumes at most 128 lines. Save the full console transcript outside the guest capture; missing responses/timeouts are failures. Match the QMP greeting before negotiating capabilities.

```powershell
$usbClient = [Net.Sockets.TcpClient]::new()
if (-not $usbClient.ConnectAsync('127.0.0.1',18250).Wait(5000)) { throw 'QMP connect timeout' }
$usbStream = $usbClient.GetStream()
$usbStream.ReadTimeout = 5000
$usbStream.WriteTimeout = 5000
$usbReader = [IO.StreamReader]::new($usbStream)
$usbWriter = [IO.StreamWriter]::new($usbStream)
$usbWriter.AutoFlush = $true
$usbGreeting = $usbReader.ReadLine()
$usbGreeting
if (-not (($usbGreeting | ConvertFrom-Json).QMP)) { throw 'Missing QMP greeting' }
function Send-UsbQmp([string]$payload, [string]$id) {
    $payload
    $usbWriter.WriteLine($payload)
    for ($usbLineCount=0; $usbLineCount -lt 128; $usbLineCount++) {
        $usbLine = $usbReader.ReadLine()
        if ($null -eq $usbLine) { throw 'QMP EOF' }
        $usbLine
        $usbReply = $usbLine | ConvertFrom-Json
        if ($usbReply.id -eq $id) {
            if ($usbReply.error) { throw 'QMP command failed' }
            return
        }
    }
    throw 'QMP response budget exhausted'
}
Send-UsbQmp '{"execute":"qmp_capabilities","id":"caps"}' 'caps'
Send-UsbQmp '{"execute":"query-status","id":"status"}' 'status'
```

After serial evidence identifies the keyboard's pending transfer, remove it:

```powershell
Send-UsbQmp '{"execute":"device_del","arguments":{"id":"usbkbd"},"id":"remove"}' 'remove'
```

Wait for `DEVICE_DELETED` in the response transcript, or read up to 128 further QMP lines with the same read timeout until that event names usbkbd. The event can precede the command response and must not be discarded. Also require the guest's Removed/retired evidence for that generation. Only then issue:

```powershell
Send-UsbQmp '{"execute":"device_add","arguments":{"driver":"usb-kbd","id":"usbkbd2","bus":"xhci.0","port":"1","usb_version":2,"msos-desc":false},"id":"add"}' 'add'
# After the required serial oracles have been captured:
Send-UsbQmp '{"execute":"quit","id":"quit"}' 'quit'
$usbClient.Dispose()
```

These operations follow [QEMU USB hotplug documentation](https://www.qemu.org/docs/master/system/devices/usb.html) and [QMP negotiation/response semantics](https://www.qemu.org/docs/master/interop/qmp-spec.html). Do not send removal/addition immediately as a pre-canned stream: they are synchronized to guest ownership milestones. QMP deletion success does not prove guest DMA retirement.

For separate runs, select each fault value above, use USB version 1, omit HID devices for empty-controller acceptance, or omit all xHCI/HID devices for compatibility. WHPX is first; repeat under `-accel tcg` only after the shared timing marker and VM lease permit it, with unchanged guest bounds. Capability listings do not establish accelerator execution. Clear the three task environment variables afterward. Each new run gets its own firmware variables and boot-image copy.

## Oracles, actual checks and coordinator reservations

Use the existing AD2 framing (`@TOS-EVENT`, version 1, actual TAB delimiters) for future `ready usb.controller`, `ready usb.ready`, `test usb.<case> pass|fail`, and bounded diagnostic codes such as `usb.selector`, `usb.inject`, `usb.transfer`, `usb.retired`, `usb.offline`. Diagnostic messages carry run-local BDF/slot/DCI/generation/transfer ID, raw completion code, requested/actual bytes, HPET/TSC elapsed values and pinned/quarantined counts. Whole records must be serialized; this emitter is not implemented. The existing post-run `guest_events.py::Decoder` records evidence but does not decide success or provide live QMP synchronization. Its byte/line/event limit or malformed/truncated/missing milestones prevents a positive verdict.

| Case | Required evidence, beyond a desktop prompt or process exit |
|---|---|
| Controller/normal devices | Matching No Op completion; two distinct Ready generations with validated descriptor summaries; successful configuration and endpoint contexts; pending interrupt-IN may remain idle without reset traffic. |
| Detach/reconnect | One terminal result per accepted transfer; old handles rejected; Disable Slot/drain/quarantine accounted; re-add creates a new generation. Late events never resolve new requests. No increasing pinned total after successful retirement. |
| Descriptor/EP0 fault | Selector fired on the recorded request; parser error or deadline observed; no Ready for rejected descriptors; Stop/Set-Dequeue/drain or explicit bounded offline; zero unaccounted DMA frees. |
| Clock/backlog/command fault | Distinct fault reason and guest elapsed timing, exactly-once completion, bounded recovery deadline, offline/quarantine as needed, service-call bound recorded. Host timeout alone establishes only a failed/unfinished run. |
| Compatibility | No-controller fixture and repository kernel/reference/differential gates remain required after future kernel edits. These do not prove xHCI correctness. |

Retain source SHA/dirty diff, compile selector, toolchain, complete QEMU argv, firmware/kernel/image hashes, `run.json`, serial and QMP transcript, timing/lease identity and oracle verdict. An injected pass covers only the selected software boundary. Fresh emulator observations never substitute for cold firmware takeover or real DMA fault evidence.

The initial design pass checked source/specification, QEMU version and device/machine/accelerator listings, firmware hashes and fixture syntax without booting. `-fw_cfg help` was rejected at argument parsing and supplies no capability evidence. Installed QEMU reports `11.1.0 (v11.1.0-12130-ge470268ff4)`. Firmware SHA256: code `33090cc07675baa5190d9f1e84bf5176b33bcbfa9bacac522961150cdb6dbb2a`, variables template `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e`.

PR97-F1 adds a production alignment check and regression coverage: offsets 16/32/48/63 are rejected, offset 64 accepted, both CSZ layouts tested at their last legal 64-aligned position and first crossing position, plus null and overflow rejection. The regression failed against the former helper at address 0x10010 and passes after correction. Repair gates passed: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test -p klib` (180 unit tests and nine integration tests), `cargo build --target x86_64-unknown-uefi` and `git diff --check`. No shared timing marker was present before these gates. No VM/reference boot or USB feature oracle is claimed. PR97-F2's manual QMP deletion wait remains deferred to the first fixture execution.

Reserve these minimal later shared edits explicitly; none are made here:

1. **PCI owner:** resolve pre-claim takeover/resource mapping. Reuse the merged owned Command operations after their preconditions hold; retain quiescence, persistent claim, readback/failure containment and W1C invariants.
2. **#24 DMA owner:** publish/review the allocation, address-limit, cache/synchronization, ownership and quarantine contract meeting the table above. USB stops at this dependency, and does not consume its unpublished proposal.
3. **#19 boot/AP owner:** reserve one `mod usb` declaration and one fallible USB attach call with the retained BootInfo/map bounds after HPET is ready and before AP startup/cache transitions become unsafe. Exact scheduling order must be reconciled with #19 before implementation.
4. **CPU0 service owner:** reserve one scheduled service call outside interrupt-disabled/throw-capable HolyC frames, and access to validated independent TSC timing. No task/APIC hook is silently assumed.
5. **#14 VM lease / coordinator:** after prerequisites and exact-head Opus review, authorize the fixture and first oracle run. Existing runner methods suffice for the proposed manual checkpoint; automatic live event/QMP orchestration is a separate reservation if later needed.

Deferred host limitations remain visible: raw TRBs can bypass builders; InputContext stores an address, not contents/ownership; target tokens do not encode slot/generation or runtime endpoint state; transfer/lifecycle submission is not atomic; control completion aggregation and frozen-clock calibration are absent; composite-interface skipping is deferred. These are integration gates, not reasons to add disconnected kernel code now. Issue #25 remains open.
