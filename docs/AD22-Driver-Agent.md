# Isolated drivers and agent-written drivers: feasibility and plan (phase 14)

Status: accepted as phase 14 (AD22 to AD24 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md)), decision D22. The AD22 first version runs in QEMU ([implementation](#implementation-642)); AD23 and AD24 are not implemented. The user proposed it on 2026-12-10 and set its goal, order and first scope on 2026-12-11.

## Goal

Driver isolation is a goal in itself: a driver that runs as a protected process behind an IOMMU cannot take the kernel or other processes down with a bug or a bad DMA address. Agent-written drivers (AD23, AD24) and drivers for real hardware are later uses of that isolation, not its reason.

## Order

- AD22 does not wait for phase 13. It needs only the protected-process runtime, which exists, and QEMU proves it. It may run beside phases 11 and 12.
- Its prerequisites are done: X1, large files (#301, I84), and X2, memory by grant (#321, I90, merged in #336). Both changed kernel process and paging code, as AD22 will.
- The [feasibility probe](AD22-IOMMU-Probe.md) demonstrated DMA enforcement for emulated HD Audio under WHPX and TCG. [AD22 implementation](https://github.com/AMisljenovic/templeos-rs/issues/642) can assume this QEMU fixture for polling tests.

## What the kernel offers today

- Every driver runs in ring 0, inside the kernel: NVMe, AHCI, xHCI with HID, HD Audio and power. The virtio-net driver of AD13 is kernel code too. Each admits only QEMU's model (decision 16).
- No driver uses MSI or MSI-X (checked on main `32fb1e3`): HD Audio runs with `msi=off`, virtio-net with `vectors=0`, and NVMe and xHCI poll.
- The modern profile's protected processes ([AD6-Process-Contract.md](AD6-Process-Contract.md)) run in ring 3 with their own page tables, preemption and fault containment. They have no path to a device:
  - device registers are mapped only in the kernel half, with the user bit clear;
  - `in`, `out`, `cli` and `hlt` in ring 3 end the process (S6);
  - device interrupts are not routed to processes; vectors 33 to 254 are counted as stray.
- Outside the opt-in debug probe, drivers use raw physical DMA addresses. The kernel provides no per-driver DMA isolation ([P7-Audio-Integration.md](P7-Audio-Integration.md)).

An agent-written driver therefore cannot be run safely today: it would be kernel code without review, with unrestricted DMA.

## AD22: drivers as processes behind an IOMMU

### First version

A driver becomes an ordinary protected process that holds a device grant:

1. **Registers.** A grant maps the BARs of one PCI function, and only that function, uncached into one driver process.
2. **DMA.** The driver asks for DMA buffers. The kernel allocates them and maps them only into that device's IOMMU domain (Intel VT-d or AMD-Vi), and nothing else is reachable from the device. A DMA access outside the domain is a recorded IOMMU fault that ends the driver process, not the machine.
3. **No interrupts.** The driver polls and yields, as the kernel drivers do today.
4. **Ending.** When the driver ends or is cancelled, the kernel clears bus mastering on the function and drops its IOMMU domain before freeing its pages.
5. **No IOMMU, no grant.** A machine without an enabled IOMMU refuses device grants with a logged reason.

Proof: HD Audio runs as a process. In QEMU with `-machine q35 -device intel-iommu`, a deliberately bad DMA address and a crash of the driver leave the kernel and other processes running.

Left out of the first version: interrupts, memory shared between a driver and its clients, port I/O, and any new device. Interrupts delivered on a channel are a later step.

### Implementation (#642)

A debug build with `KERNEL_HDA=qemu KERNEL_IOMMU=qemu` booting the modern profile on the [probe's q35 fixture](AD22-IOMMU-Probe.md) offers QEMU's HD Audio function 00:06.0 as a device grant. The compatibility profile of the same build still runs the kernel-only probe and diagnostic, and a build without both flags has no grantable device.

- **Admission at boot.** `hda::grant::attach` claims the function, validates the DMAR, BAR0 and the unit as the probe does (and requires register-based IOTLB invalidation at 0xf8, no caching mode and no write-buffer flushing), resets the controller with bus mastering off, and builds one domain (`klib::vtd`) whose second-level tables cover the 1 MiB DMA reservation by identity with no leaf present. After setting the root it invalidates the context cache and the IOTLB globally, and it writes table lines back with CLFLUSH when ECAP.C says the walks do not snoop. Translation is then on for the rest of the boot and is never turned off. A build that also enables the NVMe, AHCI, USB or network driver is refused (`competing DMA driver`), because their devices would sit behind the same unit without a domain. Any failure is logged as `hda grant: refused REASON`, and every later grant is refused with that reason.
- **Grant.** `device_grant` (call 61) needs the supervisor's `GRANT_DEVICE` right and an unconfined caller, an enforced domain (translation on, the root still latched) and no other holder (`klib::grant`). It maps the 16 KiB BAR uncached at `0x18000000000` in the holder's space as borrowed pages, which never return to the frame pool, and only then enables bus mastering. `dma_alloc` (call 62) takes zeroed pages from the HD Audio share of the reservation, maps them in the holder's window and adds their leaves to the domain. Nothing else is translated: the tables, the sentinel page and every other page fault.
- **Teardown.** Closing the handle, exit, a CPU fault, cancellation, the end of the launcher and an IOMMU fault all release the handle. The holder's window is unmapped; bus mastering is cleared first; all eight streams, both rings and the position buffer are stopped; every position must stay unchanged for 20 ms; the controller is reset; every leaf is cleared and a global IOTLB invalidation must complete. The guarantees rest on three steps: bus mastering read back as off, the leaves cleared and the invalidation completed. The engine stops and the 20 ms position check add little in QEMU once bus mastering is off; on real hardware clearing bus mastering does not drain posted transactions, which Phase 8 must address. Only after all of it are the pages poisoned with 0xa5 and freed, and the next grant gets a new token. A failed step quarantines the pages and the device for the rest of the boot. Each wait is bounded at 50 ms, so a teardown spins at most about 0.6 s on the kernel's stack.
- **Faults.** The scheduler polls the fault record that FSTS.FRI names, between slices. A pending fault of 00:06.0 is logged with its requester, reason, direction and page, cleared, and ends the holder with the record -300. The kernel then checks that the faulted page still holds the poison pattern, which the sentinel and every freed page carry. QEMU compresses later faults while one is pending. At most 64 fault lines are logged per boot.
- **QEMU's response counter.** QEMU resets the CORB/RIRB response count only when RINTFL is cleared, sets RINTFL only with RINTCTL on, and keeps the count across a controller reset. The driver therefore sets RINTCTL with INTCTL 0 (no interrupt reaches anything, and INTx is disabled) and a response interrupt count of 255.

`py -I tools/scripts/test_ad22_driver.py` runs the supervisor `tools/fixtures/ad22/sup.rs`, the AD6 peer and the driver `tools/fixtures/ad22/drv.rs` ([commands](Commands.md#durability-ahci-usb-audio-and-the-network-device)). Under WHPX and TCG the driver plays a looping 440 Hz square wave, recorded through QEMU's WAV audiodev, and is cancelled while the stream runs; a second driver with the right is refused while the first holds the grant; after a clean stop the closed handle is stale; a revoked window faults; a driver that exits with the grant open releases it; a response ring pointed at the sentinel page produces one recorded write fault (reason 5, requester 0030), ends the driver with -300 and leaves all 4,096 sentinel bytes unchanged; a driver that crashes with the stream running is contained; a driver that takes a second grant and points the response ring at the first grant's PCM page, which the stream had translated, gets a second recorded fault and leaves that freed page unchanged; and a new driver plays again after each end. The peer answers between every case, and the kernel's counts at the start and the end match. Without the VT-d unit (`noiommu`) the grant is refused for the absent DMAR. With `KERNEL_GRANT_FAULT=stop` (`quarantine`) every release that holds buffers fails its stop proof: the cancel case's release quarantines its 17 pages and the device, and the next grant is refused. The end of a launcher releases a grant through the same `terminate` path as cancellation; that path is not run by this fixture, whose drivers are spawned, not launched. Mutations that drop the leaf clearing, the IOTLB invalidation, the bus-mastering clear or the stop proof's verdict each fail a case. `klib::grant` and `klib::vtd` host-test the right and confinement checks (their wiring into `device_grant` is covered by the right case only, since `process_grant` never grants a confined process), the grant boundaries, stale tokens, reuse after teardown, poisoning after a failed stop and that only mapped pages translate.

The controller programming lives in the driver fixture and reuses the codec route of `kernel/src/hda.rs`; moving it into `klib` with a simulated device, as below, and wrappers for calls 61 and 62 in `tools/sdk/tos.rs` are left to AD23. QEMU keeps the response count across a controller reset, so a holder can leave the command ring stalled for the next one; that limits availability, not isolation. The holder learns the physical address of the debug fixture's sentinel page and of its own buffers, never the BAR's.

### Where driver logic lives

The present split stays a rule. A driver's logic lives in `klib` with host tests against a simulated device, as `klib::usb` and `klib::virtio_net` do today, and the same module links into the driver process. Only the grant, DMA and teardown paths are kernel code.

## How the agent learns a device (AD23)

| Source | Works for | Limits |
|---|---|---|
| Public class specifications (NVMe, AHCI, xHCI, USB HID, USB mass storage, HD Audio, virtio) | One driver per class covers most devices of that class | Vendor quirks still appear on real hardware |
| Vendor datasheets (Intel Ethernet, many Realtek, many SATA and USB parts) | Register-level programming | Some are under NDA or incomplete |
| Linux, BSD or other open drivers, read as documentation | Almost every device with an open driver | GPL code is not copied. The agent writes a behaviour summary, and the driver is written from the summary (clean room), with the source named in the commit |
| Live probing from the driver process | Confirming what the other sources said; simple devices | Writing unknown registers can hang or damage a device; limited to read-only probing without user approval |

Tracing closed vendor drivers through VFIO passthrough is not part of the plan. A device whose only driver is closed and undocumented stays unsupported.

The workbench the agent uses:

- PCI enumeration with vendor, device and class IDs, so the agent can name the device and look up its sources.
- A register trace mode for driver processes: every grant access is logged with its value. This needs the grant's pages unmapped so each access faults into the kernel, which is slow and used only while developing.
- QEMU models where they exist (QEMU emulates e1000, e1000e, rtl8139, several USB, SATA, NVMe, audio and display devices), so a new driver passes in QEMU before any real device sees it.

### Testing a device hypothesis

For [AD23](https://github.com/AMisljenovic/templeos-rs/issues/643), keep a protocol description with the device revision, sources, expected responses and observed differences. Test an incomplete description against a simulator first. Compare a bounded series of attempts with a known-good trace. Stop on a mismatched revision, an unknown operation, a timeout or cancellation. Even reads can have side effects. Use the mediated trace path to restrict exploratory operations. A device grant alone cannot enforce a register policy.

## AD24: the first new driver

The first proof, a driver for a device the kernel lacks, is written by a host agent, as the phase 7 drivers were. The guest agent repeats it later: who writes the code proves nothing about the driver model. For [AD24](https://github.com/AMisljenovic/templeos-rs/issues/644), record the unsupported baseline and a device-specific test. Restore that baseline before the guest attempt and withhold the finished implementation. Record both agents' sources, builds and QEMU results. Physical validation follows AD21.

## Can it cover every device?

No. The table gives the realistic reach of agent-written drivers, assuming AD22's isolation exists.

| Device class | Feasible | Why |
|---|---|---|
| Storage: NVMe, AHCI, USB mass storage | Yes | Public class specifications; NVMe and AHCI exist already |
| USB host and HID | Yes | xHCI and HID exist; other USB classes (mass storage, audio) follow public specifications |
| Wired Ethernet (Intel, Realtek) | Yes | Datasheets and open drivers; about 1 to 3 thousand lines a chip family; QEMU models e1000e and rtl8139 |
| Audio codecs on HD Audio | Mostly | The controller is standard; each codec needs its pin configuration, documented in open drivers |
| Sensors, fans, simple embedded controllers | Partly | Often undocumented, vendor-specific, and some are ACPI methods that need an AML interpreter the kernel does not have |
| Display beyond the GOP frame buffer (mode setting, acceleration) | Mode setting partly for Intel and AMD; acceleration no | Intel and AMD publish documentation and open drivers of hundreds of thousands of lines; NVIDIA needs signed firmware |
| Wi-Fi | Practically no | Every chip needs closed firmware loaded into it plus a large 802.11 and WPA stack; regulatory rules apply |
| Bluetooth | Practically no | Closed firmware per chip and a large protocol stack |
| Devices with only a closed driver and no documentation | No | Tracing closed drivers is not part of the plan |

Firmware blobs: the agent can load a vendor's firmware file into a chip but cannot write it, and redistributing it is a licensing question for the user. Firmware flashing is never done by an agent.

## Safety rules for this phase

- Agent-written drivers run only as AD22 driver processes behind an IOMMU, never as kernel code.
- A driver passes in QEMU first wherever QEMU models the device.
- A run against a real device needs the user's approval for that device and machine. Writes to storage go only to test media the user names; the development machine's own disks and EFI partition are never touched (D16 and the safety rules in `AGENTS.md`). Registers that write device flash or firmware are refused.
- Phase 14 QEMU acceptance comes before Phase 8. Before Phase 8, demonstrate isolation in QEMU for the drivers enabled by the hardware test candidate, including DMA confinement where applicable (D31). The physical AD24 follow-up waits for Phase 8 and AD21.

## First connection on hardware

[AD35](Agent-Desktop-Plan.md#ad35-first-internet-connection) breaks the dependency between a missing network driver and the agent that could write it. The connected preparation host can research the device using the AD23 sources. Ask before sharing selected hardware IDs. Keep provider credentials out of the image and manifest. Record the source revision, driver build, exact device match and validation status. A stale or unknown match must remain visible as unsupported.

Use a reviewed driver already on the candidate image for AD21. Keep agent-generated experiments separate until the physical AD24 follow-up after AD21. Test the shared network interface first, then USB Ethernet and tethering against the same disconnect and retry cases. Only the isolated controller driver owns xHCI registers and DMA. USB clients need a bounded transfer interface and must discard completions from earlier attachments.

Use simulations for missing models and QEMU wherever modeled. Follow D31 before physical tests. Record the machine, controller and peripheral revisions, image, negotiated protocol and results separately for link, address, DNS, verified HTTPS and a live agent turn. A successful QEMU run or a matching hardware ID alone cannot establish physical support.

## Cost

Each new chip family costs one agent task in the order of an existing phase 7 driver: the NVMe, AHCI and xHCI drivers each took one to several agent sessions with review and QEMU gates. Covering "everything" is not a fixed amount of work: the PC device space is open-ended, and the infeasible rows above stay infeasible however much agent time is spent. A useful target is a named list of supported machines, extended one device at a time on request.
