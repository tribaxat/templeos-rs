# xHCI enumeration runtime

`kernel::usb` implements the development path for #25. Admission requires a debug build or the release build of the [look-only preview](#the-look-only-preview-808), `KERNEL_USB=qemu`, the xHCI class and an approved PCI identity, by default only QEMU's `1b36:000d` revision 01 ([Admission and take-over](#admission-and-take-over-809)). Other controllers and default builds are refused before claim/probe/map. Boot-protocol keyboards and mice are consumed as described in [P7-HID-Integration.md](P7-HID-Integration.md) (#26); debugger input is not redirected to USB.

## Ownership and startup

`main` calls `usb::attach` before APs seal the page tables. Adam calls `usb::start` after interrupts are enabled. Reset and a No Op command complete before a single CPU0 USB task starts. That task owns commands, EP0 transfers and port scanning; it sleeps 10 ms between bounded scans. Admission is one controller, four slots, seven interrupt-IN endpoints plus EP0 per slot, and USB2 root ports. Explicit PSI, hubs, streams, SuperSpeed and alternate/bulk configurations remain unsupported.

The route relies on the bundled QEMU/OVMF fixture, not a general claim that ExitBootServices quiesces hardware. EDK2 [XhcExitBootService](https://github.com/tianocore/edk2/blob/master/MdeModulePkg/Bus/Pci/XhciDxe/Xhci.c) cancels firmware polling and halts the controller; QEMU [xhci_reset / xhci_disable_slot](https://github.com/qemu/qemu/blob/master/hw/usb/hcd-xhci.c) cancel endpoint schedules. A matching PCI ID is an emulation assumption, not hostile-device authentication.

The PCI owner claims, sizes/maps BAR0 and enables decode. Every MMIO access checks alignment and BAR bounds. Production host helpers validate capabilities and copy the extended-capability chain, and a controller with the legacy support capability is first taken over from the firmware. Startup waits for CNR clear, halts, waits for HCHalted, resets, then waits for HCRST/CNR clear. DCBAAP, CRCR and ERSTBA use low/high DWORD writes while stopped. ERDP also uses low/high writes while running to acknowledge consumed events.

QEMU fetches the ERST synchronously on ERSTBA-high, even while halted (`xhci_er_reset`). The driver initializes owned DMA and the other stopped-controller registers, enables mastering, writes ERSTBA last, then starts.

## Admission and take-over (#809)

`KERNEL_USB_ALLOW` replaces the default list of approved controllers with its own, for example `KERNEL_USB_ALLOW=1022:43ee:00`: exact `vendor:device:revision` entries, separated by commas (`klib::usb::admission`). It is off by default and still needs `KERNEL_USB=qemu`. The boot log lists the approved identities and what became of each xHCI controller. The first approved one is driven. The others are only read during the PCI scan; nothing is written to their registers or configuration space. A build with its own list refuses to run its controller without an IOMMU domain, in both profiles.

The order for an approved controller is: bus mastering off, claim and map, translation on with every device blocked, its domain, take-over, halt, reset, and only then its first pages and bus mastering on.

`klib::usb::takeover` does the take-over when the controller has the legacy support capability. It sets the system's ownership byte, waits up to one second for the firmware to clear its own, then turns every SMI source of the controller off and checks that they read back off and that the firmware did not take the controller back. Firmware that does not let go keeps the controller: the request is withdrawn and USB stays off with bus mastering off. The halt and the reset follow in the same module. All of it runs against simulations in the host tests, which include firmware that never lets go and a controller that never becomes ready. QEMU has no controller with this capability, so the kernel's side of it has not run.

**What may reach a device.** Every control request goes through one function, `Usb::control`, and `admission::allowed` lets it send only these: read a descriptor of the device, an interface's report descriptor or the device status, SET_CONFIGURATION, and SET_PROTOCOL and SET_IDLE of a HID interface. None of them carries data to a device. A vendor request, a report (the keyboard LEDs too), a firmware download and every request of another class are refused before the controller learns of them. A device without a boot keyboard or mouse is refused before SET_CONFIGURATION, and of the others only the endpoints of their boot interfaces are configured. The input process has no way to ask for a request.

A USB 2 port may state its speeds in a list instead of using the implied IDs; the listed bit rate then decides. After a port reset the driver waits 10 ms, and 2 ms after Address Device, as USB 2.0 asks for real devices.

Test: `test_usb_iommu.py` cases `nec`, `necdma`, `refuse`, `two` and `foreign`. They use QEMU's `nec-usb-xhci` as the other identity, once behind a PCI Express port, so with a requester ID outside bus 0. `refuse` and `foreign` read QEMU's trace: a refused controller gets no register or configuration write after the kernel's PCI scan, and only the keyboard and the mouse get SET_CONFIGURATION.

Known limits: the guard is kernel code, so it does not hold against a fault in the kernel itself. Other devices that still send DMA when translation goes on are blocked. Behind VT-d they can fill the fault log, and lost records use up the controller's starts. The AMD unit is told not to log them ([AD22](AD22-Driver-Agent.md#amd-iommu-855)).

One real controller has run, `1022:43ee` of the Phase 8 PC ([its boots](#the-look-only-preview-808)). Not tested: any other, and ports whose power the controller switches. The driver relies on the reset turning port power on, which is the default in the specification.

## Memory, bounds and device isolation

One `kernel::dma::Region` owns the contiguous reservation. `Layout::from_region` places the host layout inside that extent; extra pages supply seven non-EP0 rings per slot and one serialized bounce buffer. Four slots and zero scratchpads use **45 pages / 180 KiB**, below the **112-page xHCI cap**. Unsupported requirements or allocation failure stop initialization. DCBAA bounds use CONFIG.MaxSlotsEn+1.

Every DMA address and copy extent is checked. Publication keeps the first TRB cycle hidden until the batch and Link are ready, release-orders cycle publication, then rings the doorbell. Event consumption checks cycle, acquire-orders the copy, validates type and owned pointer/slot/DCI, and updates ERDP. Event pointers are never dereferenced. Coherent x86/QEMU memory is assumed; hardware cache/No Snoop validation is outside admission.

Hardware waits have one-second HPET deadlines and a watchdog of one million consecutive identical readings. Enumeration has a ten-second absolute limit. Deadlines are checked between events. Descriptor requests are capped at 4096 bytes and parsed by the existing bounds-checked host parsers. A short Data stage is retained until Status; duplicate short events, mismatched identities and nonzero Status residuals fail closed.

Unsupported/malformed descriptors, interrupt-OUT endpoints, resource refusals and recognized device transfer errors (including STALL) reject only that device. The driver checks its enabled-slot budget before Enable Slot: QEMU's allocator uses its hardware slot count, not CONFIG.MaxSlotsEn. A matching No Slots Available completion is also a local refusal. After confirming controller health and no outstanding command, the service issues Disable Slot if a slot was allocated, waits for its completion, clears its DCBAA entry and logs `rejected port=... reason=...`. The port stays attempted until a connection change. A port refused for `slot limit` is also marked waiting: the next device removal (Disable Slot completed) clears its attempted flag once, so it is enumerated again on a later scan. A second refusal waits for the next removal; there is no retry loop. Existing devices remain active; failed rings/contexts are reused only after acknowledged cancellation.

Timeouts, controller faults, unexpected events and failed cancellation disable mastering and quarantine the Region for the boot. Without an IOMMU domain there is no allocation free, reset retry or automatic controller reinitialization; [Confinement](#confinement-761) describes the restart with one. Failure to disable mastering still retains the claim and memory. A disconnect observed during a pending EP0 transfer takes this conservative controller-offline path: the completion QEMU already queued is never consumed, the Region stays quarantined because no cancellation was acknowledged, and a later reconnect is not enumerated. Malformed events (an unowned pointer, a slot or DCI that no pending request owns, an unsupported type, a success code with a residual, a duplicate completion) take the same path with an exact reason; no request is retired for them and their pointers are never dereferenced.

Port scanning acknowledges only observed CSC/PEC/PRC bits while preserving PP. CSC tears down any previous slot even if CCS already reports connected, then admits the new connection with a fresh generation. A port reset ends when its change bit PRC is set and PR is clear (`klib::usb::port`). PR alone does not show the end: a controller may still read it as 0 before the reset starts. A port that stays disabled is reset up to three times. USB speed comes from PORTSC once PED is set. Normal removal uses Disable Slot before reuse. If the device is replaced between the CSC acknowledgement and the reset, the reset covers the new device: PED is set only for the device the port has now. A device that is gone when the reset ends is refused before Enable Slot, and CSC stays set for the next scan. A device refused for a USB transaction error is tried again, three times in all.

HID pipes stay inside the same service task: it submits and retires their interrupt-IN transfers and hands copied reports to bounded queues in `kbd` and `ms`. Input code never issues hardware operations.

## Confinement (#761)

A debug build with `KERNEL_USB=qemu KERNEL_IOMMU=qemu` gives the controller its own domain on the shared IOMMU ([AD22](AD22-Driver-Agent.md#storage-domains-760)). With VT-d it must be at 00:09.0. `KERNEL_IOMMU_UNIT=amd` selects the AMD unit, behind which it may lie on any bus. The driver itself runs in the kernel, so a crash in it is not contained; only the reports are worked out in [a process](#input-process-761). Without an admitted unit, the modern profile refuses USB and the compatibility profile logs `DMA unconfined` and runs as before.

The domain maps only the pages in use. `klib::usb::isolation::Pages` computes them from a slot and a part of it, never from an address:

| Pages | Mapped | Unmapped |
|---|---|---|
| DCBAA, command and event rings, ERST, scratchpads | Before bus mastering goes on | At a restart |
| A slot's contexts and EP0 ring | After Enable Slot, before Address Device | After Disable Slot completed |
| An interrupt ring with its report buffer | Before Configure Endpoint | With its slot |
| The control buffer | Before each control transfer | After it completed, or with its slot |

Every health check asks for faults of the controller's requester ID. A fault, or lost fault records of any device, takes the controller offline as any other controller failure does. A confined controller is then reset, all its pages are unmapped and invalidated, the reservation is freed, and the controller starts again. Held keys and buttons are released first. After four starts in one boot USB stays off; lost fault records of another device use up these starts too. When the reset or the invalidation fails, the pages stay in quarantine and there is no restart. This also covers failures that are not DMA faults, for example a command timeout.

A device that never answers would use up all four starts, because its port is enumerated again after each one. Each port therefore counts the failures that ended a start while it was enumerated, DMA faults excepted. After two the port is skipped until its device is unplugged (`usb: skipped port=...`), and the other devices work. A device replaced while the controller restarts cannot be told from the old one and must be plugged in again.

`py -I tools/scripts/test_usb_iommu.py` runs the modern profile under WHPX and TCG behind `intel-iommu` and under WHPX behind `amd-iommu`, and the USB desktop scenario of the compatibility profile. `KERNEL_USB_FAULT=dma` aims the first control transfer at an unmapped page: it faults, the page keeps its pattern and the keyboard works after one restart. The same transfer without a domain changes the page. `dma-stale` does this with the control buffer after its first use, when it is unmapped again. `dma-loop` repeats the fault at every start. `mute` (case `mute`) never starts the transfers of the device on port 7: the controller stops twice, then the port is skipped and the keyboard works. Not tested: scratchpads, which QEMU's controller does not ask for, and a restart in the compatibility profile. QEMU's `amd-iommu` logs a fault under the device and function number without the bus, so a restart after a fault is tested on bus 0 only.

## The look-only preview (#808)

`mkrelease.py --look-only` builds the one release kernel that drives USB. It sets `KERNEL_USB=qemu`, `KERNEL_USB_ALLOW=1022:43ee:00,1b36:000d:01`, `KERNEL_IOMMU=qemu` and `KERNEL_IOMMU_UNIT=amd`: the chipset controller of the Phase 8 PC, and QEMU's, so that the image that ships is the image the test boots. `kernel/build.rs` puts the IOMMU code and the input process into a release build only for these switches, and ends the build when a disk, sound or network driver is switched on beside them. A release kernel never runs a controller without a domain. The USB fault fixtures exist in debug builds only, and `mkrelease.py` passes no other `KERNEL_` setting on to the build.

A PC may have no serial port, so a build with `KERNEL_USB_ALLOW` also reports on the desktop, under the title `USB input`. When USB input is off, a card with the reason stays on the screen, for example `Off: absent IVRS` on a machine without an AMD IOMMU or with the IOMMU turned off in the firmware. Because the log cannot be read there, cards that stay also name every restart of the controller, an input process that does not start, and the state of the ports. All ports share one card, because the desk shows only the three newest: for example `5 Keyboard ready; 6 port stays disabled (0x2a1); 10 other`. The number in brackets is PORTSC or a completion code. A device is `ready` once it is set up and `in use` after its first report, so the card tells a silent device from an input process that drops reports. `other` has no boot keyboard or mouse; USB 3 ports are left out. A new card appears only when the text changed after a scan. The desk cuts a card at 64 bytes, so the highest ports are lost first. Further attempts after a transaction error are only logged.

`test_preview.py` boots the image twice. Without an IOMMU the controller is refused. Behind `amd-iommu`, without a PS/2 controller, a USB keyboard opens the editor and saves a file, a mouse is attached, and a hub and the boot stick on the same controller are refused. The boot media stay unchanged.

The user booted the Phase 8 PC three times on 2026-12-23. With the image of `75c85b17` the keyboard and the mouse work, the pointer included. The user reported this; no log was recorded, and unplugging a device with this image was not reported. The PC's NVMe SSD was installed. The image has no driver for it.

The two boots before it showed what QEMU does not. With the image of `a9b05252` the desktop came up, the controller ran behind the AMD unit, and both the keyboard on port 5 and the mouse on port 6 were refused as `port reset`, also after they were plugged in again. That driver took PR reading 0 for the end of the reset. This is the likely cause, since the devices were accepted after that fix; no register value was recorded. With the image of `f13a67bc` the keyboard, the mouse buttons and the wheel worked and the pointer stood still, because the mouse sends [its own format](P7-HID-Integration.md#transport-the-usb-service-task). No other real hardware has run the preview.

## Input process (#761)

In the modern profile the kernel does not act on what keyboard and mouse reports say. It finds in a mouse's report descriptor where the buttons and the motion lie (`klib::usb::mouse`) and sends that with each report. It checks only that a report has these fields and drops the others. `usb` keeps the controller, the enumeration and every control request, and hands each report to the process `tools/drivers/input.rs`, which `kernel/build.rs` builds into every kernel that may drive USB. The process answers with PS/2 set 1 bytes and the time of the next key repeat, or with one mouse packet (`klib::hidchan`), and `proc::input` gives them to the desk. The compatibility profile has no processes and decodes in the kernel as before.

The issue first asked for a process that owns the whole controller. It does not own it for a reason: such a process could send any request to any USB device, for example to a mainboard's lighting controller that holds firmware. With this split a faulty or taken-over process can type and move the pointer, and nothing else. The limit is that a crash in the kernel's own USB code is not contained.

- **One request at a time.** The kernel runs the process on the spot until it answers, as it does for the NVMe driver process; both use `proc::service`. Nothing waits in a queue, so no answer can reach the desk late or for another device. An answer that nobody asked for ends the process.
- **Few system calls.** It may end, log, use its two channels and get memory. Every other call returns `E_RIGHTS`, and it holds no device grant.
- **Checked answers.** The size, the scan codes and the mouse's ranges are checked. An `E0` prefix must have its code.
- **Its end.** A crash, a malformed answer or running out of time ends it. It may use two seconds at once and a third of the time in the long run (`klib::hidchan::Budget`), so slow answers end it as a hang does. The kernel keeps its own record of the keys and buttons it reported down (`klib::hid::Held`) and releases them. The next report starts another process, four in a boot; then USB keyboards and mice stay off. The controller runs on.

Limits: while the process hangs, nothing else runs for those two seconds. A process that answers slowly on purpose can take up to a third of the time without being ended. A host that stops the machine for two seconds costs one of the four starts. Also, if the kernel is enumerating another device at that moment, that transfer times out and takes the controller offline, which only a confined controller survives. The report that ended a process is lost. A key still held then counts as pressed again with the next report. The cost of the extra switches was not measured.

`test_usb_iommu.py` has the cases. With Shift held, the process crashes (`crash`), hangs (`hang`) or answers with half a scan code (`bad`) at the next key: the kernel releases exactly one key, the desk no longer holds Shift, and the keyboard then switches windows through a second process. `crashloop` does it four times and USB input stays off. `stick` presses Shift in the answer to a keyboard's removal, and the desk must not keep it. `reach` tries 122 other system calls and none is open.

## Reproduction and limits

With the documented Rust/QEMU tools and read-only reference assets available, run:

```text
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy -p kernel --target x86_64-unknown-uefi -- -D warnings
cargo test
py -I tools/scripts/test_usb.py
py -I tools/scripts/test_usb.py compat
```

Use `CARGO_BUILD_JOBS=4`. A worktree can set `TOS_TREE` to its read-only extracted source and `TOS_REF_BASE` to a read-only reference base image. `compat` runs the existing `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py` sequentially, adding WHPX to machine configurations that do not already specify an accelerator. It changes no test oracle or timeout; writable VM copies remain in the worktree.

The USB fixture uses q35, WHPX, one CPU and `qemu-xhci` with p2=4/p3=4, MSI/MSI-X/streams disabled. QEMU keyboard and mouse use external ports 1/2 (xHCI USB2 ports 5/6). QMP selects a free ephemeral TCP port. Each boot uses isolated images and records the kernel, firmware/image hashes, build environment and serial output. Hotplug records QMP commands and waits for DEVICE_DELETED. The runner records `KERNEL_USB` and `KERNEL_USB_FAULT` alongside its other build settings.

Selectors `normal`, `faults`, `failures`, `isolation`, `capacity`, `refusal`, `hid` and `hid-fault` run subsets; `hid` is described in [P7-HID-Integration.md](P7-HID-Integration.md). The full fixture checks cold enumeration, unplug/reconnect with a new generation, malformed-device-descriptor rejection, command timeout/quarantine, real QEMU STALL, and default admission refusal. The isolation boot adds a third keyboard whose control request STALLs, verifies that both accepted devices still answer GET_STATUS, then removes/reconnects the good keyboard. The capacity boot uses eight USB2 ports and five devices: the fifth is refused at the enabled-slot budget, while all four accepted devices still answer GET_STATUS; removing the port-5 keyboard then admits the fifth device with exactly one refusal logged. Every boot requires a desktop prompt without panic/CPU fault. Test exit uses QMP.

Compile-time `KERNEL_USB_FAULT=descriptor-zero|command-timeout|stall|isolation|capacity|hid-error` and the #190 values below only have effect behind development admission. `hid-error` turns the first HID keyboard completion into a transaction error. `capacity` does not inject a completion: it probes retained devices after the real slot-budget refusal. Assertions match `reason=...`, so an injection announcement cannot satisfy the timeout oracle. These are software fixtures, not malformed physical-device tests.

The `failures` selector holds the fixtures of [#190](https://github.com/tribaxat/templeos-rs/issues/190), one boot each:

| `KERNEL_USB_FAULT` | Injection | Oracle |
|---|---|---|
| `event-pointer` | The first transfer event of an enumeration names `0xdead0000` | `reason=unexpected transfer event` |
| `event-slot` | That event names slot 9 | `reason=unexpected transfer event` |
| `event-dci` | That event names DCI 3 | `reason=unexpected transfer event` |
| `event-type` | That event's type becomes Device Notification (38) | `reason=event type` |
| `event-residual` | That success event carries residual 5 | `reason=transfer completion` |
| `event-duplicate` | The Enable Slot completion is returned again by the next read | `reason=unexpected command event` |
| `hpet-frozen` | Every deadline check repeats its last HPET reading, and the No Op completion is ignored | `reason=frozen clock`: only the identical-reading watchdog ends the wait |
| `disconnect` | The first control transfer holds with its completion queued; the runner unplugs the keyboard | `reason=disconnect during transfer`; a reconnected keyboard is not enumerated |
| `reconnect-window` | The first scan holds after acknowledging CSC; the runner replaces the keyboard | `ready port=5` once, without a refusal and without going offline |
| `transfer-once` | The first control transfer ends with a USB transaction error (code 4) | `rejected port=5 reason=transfer completion`, `trying again port=5`, then `ready port=5` |
| `mouse-stall` | The mouse refuses (STALL) the read of its report descriptor, at every attempt | One refusal of port 6, `trying again port=6`, `mouse port=6 own format=false`, then `ready port=6` |
| `transfer-always` | Every control transfer of port 5 ends so | Three refusals of port 5, then none; `ready port=6` |

Each offline oracle also requires `quarantine=` in the same line, no admitted or refused device, and a desktop prompt without a CPU fault. These injections rewrite the copied event or the clock reading in the kernel; they are software fixtures for the driver's checks, not malformed controller behaviour. Host tests cover descriptor truncation, ring wrap/cycles, foreign and stale retirement, a stale ticket from the previous generation at the same EP0 address, duplicate completions, and a backlog of unsupported events that never advances the consumer. No VM evidence is claimed for SuperSpeed, hubs, explicit PSI, hardware or recovery from an offline controller.
