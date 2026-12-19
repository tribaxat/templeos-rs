# Isolated drivers and agent-written drivers: feasibility and plan (phase 14)

Status: accepted as phase 14 (AD22 to AD24 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md)), decision D22. The AD22 first version runs in QEMU ([implementation](#implementation-642)); the AD23 workbench's first version runs in QEMU ([AD23-Workbench.md](AD23-Workbench.md)); AD24 is not implemented. The user proposed it on 2026-12-10 and set its goal, order and first scope on 2026-12-11.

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

- **Admission at boot.** `hda::grant::attach` claims the function, validates the DMAR, BAR0 and the unit as the probe does (with the IOTLB register at 0xf8), resets the controller with bus mastering off, publishes a root whose bus-0 context table is empty, and gives the function its own domain (`klib::vtd`) whose second-level tables cover the 1 MiB DMA reservation by identity with no leaf present. After setting the root it invalidates the context cache and the IOTLB globally, and it writes table lines back with CLFLUSH when ECAP.C says the walks do not snoop. Translation is then on for the rest of the boot and is never turned off, even when every grant has ended. A build that also enables the USB or network driver is refused (`competing DMA driver`), because neither driver has a domain yet ([#761](https://github.com/AMisljenovic/templeos-rs/issues/761)); the NVMe and AHCI drivers get their own domains ([storage domains](#storage-domains-760)). Any failure is logged as `hda grant: refused REASON`, and every later grant is refused with that reason.
- **Grant.** `device_grant` (call 61) needs the supervisor's `GRANT_DEVICE` right and an unconfined caller, an enforced domain (translation on, the root still latched) and no other holder (`klib::grant`). It maps the 16 KiB BAR uncached at `0x18000000000` in the holder's space as borrowed pages, which never return to the frame pool, and only then enables bus mastering. `dma_alloc` (call 62) takes zeroed pages from the HD Audio share of the reservation, maps them in the holder's window and adds their leaves to the domain. Nothing else is translated: the tables, the sentinel page and every other page fault.
- **Teardown.** Closing the handle, exit, a CPU fault, cancellation, the end of the launcher and an IOMMU fault all release the handle. The holder's window is unmapped; bus mastering is cleared first; all eight streams, both rings and the position buffer are stopped; every position must stay unchanged for 20 ms; the controller is reset; every leaf is cleared and an IOTLB invalidation of the domain must complete. The guarantees rest on three steps: bus mastering read back as off, the leaves cleared and the invalidation completed. The engine stops and the 20 ms position check add little in QEMU once bus mastering is off; on real hardware clearing bus mastering does not drain posted transactions, which Phase 8 must address. Only after all of it are the pages poisoned with 0xa5 and freed, and the next grant gets a new token. A failed step quarantines the pages and the device for the rest of the boot. Each HD Audio engine wait is bounded at 50 ms, so the controller stop spins at most about 0.6 s on the kernel's stack. Each VT-d command, invalidation and queue wait is bounded at 100,000 polls of its register or status word, not by time.
- **Faults.** Between slices the scheduler takes the next drained fault. When none is left, the kernel reads and clears every fault record from the one FSTS.FRI names on, then clears an overflow and logs `iommu: fault overflow: records were lost`. A pending fault of 00:06.0 is logged with its requester, reason, direction and page, cleared, and ends the holder with the record -300. The kernel then checks that the faulted page still holds the poison pattern, which the sentinel and every freed page carry. QEMU compresses later faults while one is pending. At most 64 fault lines are logged per boot.
- **QEMU's response counter.** QEMU resets the CORB/RIRB response count only when RINTFL is cleared, sets RINTFL only with RINTCTL on, and keeps the count across a controller reset. The driver therefore sets RINTCTL with INTCTL 0 (no interrupt reaches anything, and INTx is disabled) and a response interrupt count of 255.

`py -I tools/scripts/test_ad22_driver.py` runs the supervisor `tools/fixtures/ad22/sup.rs`, the AD6 peer and the driver `tools/fixtures/ad22/drv.rs` ([commands](Commands.md#durability-ahci-usb-audio-and-the-network-device)). Under WHPX and TCG the driver plays a looping 440 Hz square wave, recorded through QEMU's WAV audiodev, and is cancelled while the stream runs; a second driver with the right is refused while the first holds the grant; after a clean stop the closed handle is stale; a revoked window faults; a driver that exits with the grant open releases it; a response ring pointed at the sentinel page produces one recorded write fault (reason 5, requester 0030), ends the driver with -300 and leaves all 4,096 sentinel bytes unchanged; a driver that crashes with the stream running is contained; a driver that takes a second grant and points the response ring at the first grant's PCM page, which the stream had translated, gets a second recorded fault and leaves that freed page unchanged; and a new driver plays again after each end. The peer answers between every case, and the kernel's counts at the start and the end match. Without the VT-d unit (`noiommu`) the grant is refused for the absent DMAR. With `KERNEL_GRANT_FAULT=stop` (`quarantine`) every release that holds buffers fails its stop proof: the cancel case's release quarantines its 17 pages and the device, and the next grant is refused. The end of a launcher releases a grant through the same `terminate` path as cancellation; that path is not run by this fixture, whose drivers are spawned, not launched. Mutations that drop the leaf clearing, the IOTLB invalidation, the bus-mastering clear or the stop proof's verdict each fail a case. `klib::grant` and `klib::vtd` host-test the right and confinement checks (their wiring into `device_grant` is covered by the right case only, since `process_grant` never grants a confined process), the grant boundaries, stale tokens, reuse after teardown, poisoning after a failed stop and that only mapped pages translate.

The controller programming lives in the driver fixture and reuses the codec route of `kernel/src/hda.rs`; AD23 added `klib::workbench` with a simulated controller for bring-up hypotheses; moving the playback programming into `klib` and wrappers for calls 61 to 63 in `tools/sdk/tos.rs` remain open. QEMU keeps the response count across a controller reset, so a holder can leave the command ring stalled for the next one; that limits availability, not isolation. The holder learns the physical address of the debug fixture's sentinel page and of its own buffers, never the BAR's.

### Several domains (#759)

The unit holds one root and one bus-0 context table for every domain. `Unit::add_domain` gives a bus-0 function its own five table pages and a new domain ID (`klib::vtd::Ids`: never 0, at most `vtd::DOMAINS`, never reused, limited by CAP.ND) and writes its context entry last. A function without a domain has no context entry, so all of its requests fault. When the IDs or the slots are exhausted, the request is refused before anything is allocated or written. Domains live for the boot; a grant's teardown clears only its leaves, and the next grant of the function gets a new token from `klib::grant`. Tokens of different functions never match: `Grant::for_function` puts the requester ID in their high 16 bits. The unit's interface (`add_domain`, `set_leaf`, `commit`, `take_faults`) serves any bus-0 function. Since #760 one shared owner in `iommu_probe` holds the unit and its drained faults for the boot (`share`, `with`, `next_fault`); `hda::grant` and the storage drivers reach the unit only through it, and a nested or concurrent use is refused, not aliased. The scheduler's poll takes the next drained fault of any requester and routes it to the grant of that requester: only a fault of 00:06.0 ends a holder.

Every table change goes through `Unit::commit`, which runs the steps `vtd::Caps::plan` names, in this order and before the device is told about the change: a write-buffer flush (GCMD.WBF) when CAP.RWBF is set; a device-selective context-cache invalidation (domain 0) after a context entry was made present on a caching-mode unit; and a domain-selective IOTLB invalidation after leaves were cleared, and on a caching-mode unit also after they were made present. When ECAP.QI is set, the invalidations go through a 256-entry invalidation queue, each batch followed by a wait descriptor whose status word the kernel polls at most 100,000 times. A batch with both a context and an IOTLB invalidation has a fenced wait (FN, with a status write, since QEMU refuses a wait without SW or IF) between them, so a unit that processes descriptors out of order cannot refill the IOTLB through the stale context entry. Otherwise they go through CCMD and the IOTLB register. A debug build with `KERNEL_IOMMU_QI=off` keeps the register interface. A wait that times out, a queue error or any refused invalidation marks the unit broken. The release then fails, its pages and the device are quarantined, nothing is freed, and every later grant is refused.

`klib::vtd` host-tests these rules against a simulated unit. With RWBF, the unit sees memory only at a flush. It caches context entries and translations, and with CM it also caches not-present ones. The tests cover two domains over one window, each device's access to the other's page, one domain's teardown while the other keeps translating, the first access after a caching-mode map, the write-buffer order, the exhaustion of domain IDs, the order in which fault records are drained (from FRI, wrapping, PFO alone included) and the register and descriptor encodings. A busy simulated device re-asks between steps, so an IOTLB invalidation run before the flush fails a test; the kernel and the simulation both run `Plan::steps` in its order. Mutations that drop the caching-mode IOTLB or context invalidation, the write-buffer flush or the distinct domain ID, or that swap the flush after the invalidation, each fail a test.

In QEMU, a debug build with `KERNEL_IOMMU_EDU=qemu` puts QEMU's `edu` device (1234:11e8, `-device edu,addr=08.0,dma_mask=0xffffffff`) in a second domain. Its only leaves are the HD Audio grant's sentinel page and a page of its own. The DMAR must then also name 00:08.0. The kernel drives the edu engine (`kernel/src/hda/grant/edu.rs`) one step at a time from the scheduler's fault poll, without waiting. The engine reads the sentinel and writes it to its own page, which must then match. While the HD Audio holder runs, it writes a page that holder was granted, which must fault with requester 0040 and leave the holder running. Once the engine is idle and the holder still holds that page, the page must not hold the sentinel's bytes, which the engine would have written. After that holder's release, it writes its own page again. The HD Audio driver's bad DMA to the sentinel is therefore aimed at the other domain's page. It faults with requester 0030 and leaves all 4,096 bytes unchanged.

`py -I tools/scripts/test_ad22_domains.py` boots the AD22 driver scenario with the edu domain ([commands](Commands.md#durability-ahci-usb-audio-and-the-network-device)) and applies the oracle of `test_ad22_driver.py`, with the edu lines set aside, plus checks of both domains and the edu steps. It runs in four configurations: queued invalidation under WHPX (`whpx`), with `caching-mode=on` (`cm`), with register-based invalidation (`regs`) and under TCG (`tcg`). The `wait` case uses `KERNEL_GRANT_FAULT=wait` without edu: the queued invalidation of every release that holds buffers is never submitted, so the cancel case's release times out, quarantines its 17 pages and the device, and the next grant is refused. `test_ad22_driver.py` runs unchanged on the single-domain path as the control. QEMU never sets CAP.RWBF and has one fault record, so the write-buffer flush and the drain of several records run only in the host tests.

### Storage domains (#760)

A debug build with `KERNEL_IOMMU=qemu` and `KERNEL_NVME=qemu` or `KERNEL_AHCI=qemu` gives each kernel storage driver its own domain on the shared unit, in both profiles. The q35 fixture then expects QEMU's NVMe controller at 00:04.0 (requester 0020) and the AHCI disk's `ich9-ahci` controller at 00:05.0 (requester 0028); the DMAR must name exactly the endpoints of the build, and a controller at another address is refused. This is AD22.2a. Running these drivers as AD22 processes in the modern profile is the follow-up AD22.2b (NVMe) and AD22.2c (AHCI), after #643; until then a crash of the kernel driver is not contained in either profile.

**Invariant.** The controller translates only its queue pages and the pages of the command in flight. NVMe keeps its admin and I/O queue pages mapped; AHCI keeps the port's metadata page (command list, received FIS, command table). Every other page, the Identify page, the PRP list and the bounce pages, is mapped only while a command that names it runs: from `klib::nvme::Prp::pages` for NVMe and `klib::vtd::span` over the PRDT regions for AHCI, at most 33 pages. Both drivers run one command at a time, so the deepest queue is one command, which never exceeds that limit or the domain's 1 MiB window.

**Transitions of one command.** The leaves are set and committed (`Storage::map`) before the doorbell or PxCI write; then the command runs as before. After its completion, or after a timeout or protocol failure took the controller offline with bus mastering cleared, the leaves are cleared and the domain's IOTLB invalidated (`Storage::release`). Only then does the driver copy from the bounce buffer or reuse a page, so a late DMA of the finished command faults. `release` then drains the unit and takes every fault of the controller's requester; any such fault fails the command with an I/O error (`DMA fault`), and the controller stays online. Faults of other requesters stay for the scheduler's poll, at most 64: the compatibility profile has no poll, so older ones are dropped with a log line.

**Failures.** A map, an unmap or an invalidation that fails marks the unit broken and takes the controller offline; its pages stay owned, never reused, as before. A fault that arrives after the release of its command fails the next command instead, which errs on the safe side. When the unit is absent or its DMAR is refused, the compatibility profile logs `storage unconfined: REASON` and runs the driver unconfined with translation off; the modern profile refuses the controller (`refused without its IOMMU domain`), so a Phase 8 candidate cannot run storage unconfined. With translation on, a controller that cannot get its domain is refused in both profiles. A build that also enables USB or the network, or the compatibility profile's one-shot HD Audio probe, is refused, because they have no domain. The boot volume's own files are read by the firmware before translation goes on; drive C and the SDK volume are mounted only after their controller's domain exists. QEMU completes a DMA to an untranslated page without an error (the write goes nowhere, a read returns no data), so the kernel's fault check is what fails such a command; on real hardware a fault record may lag its completion, which Phase 8 must check. No storage process holds a `klib::grant` yet, so `Grant::for_function` gets its first kernel user in AD22.2b.

`klib::vtd` host-tests the rule against the simulated unit and simulated controllers that decode their commands as the hardware does: NVMe reads of 512 bytes to 128 KiB through PRP1, PRP2 and a PRP list, and AHCI reads of up to 128 KiB through the PRDT. Every page the controller touches is mapped for its command and faults after the release under every combination of RWBF and CM, the queue or metadata pages keep translating, a forged PRP1 faults, the largest command needs exactly 33 pages, and a release without the IOTLB invalidation leaves the page reachable (the control). They also check that a caching-mode plan invalidates the context before the IOTLB and the fenced wait's encoding.

`py -I tools/scripts/test_storage_iommu.py` boots the compatibility profile on q35 with `-device intel-iommu`. Under WHPX the test_nvme fixture's write, persistence and past-end runs and test_ahci's normal runs (a 300 KiB file, so the whole bounce buffer is mapped once) pass confined. A `KERNEL_NVME_FAULT=forge` kernel points the first read's PRP1 at the Identify page, which only the Identify commands mapped; a `KERNEL_AHCI_FAULT=forge` kernel points a one-page read's PRD at the second bounce page, which an earlier larger command mapped. Each produces one recorded write fault of its requester on that page, the read throws `BlkDev`, all 4,096 bytes of the poisoned page stay unchanged and the next read succeeds. A mutation that leaves those pages mapped, or that skips the IOTLB invalidation (QEMU caches the earlier translation), lets the forged read through and fails the case. The NVMe forge case also runs under TCG. Without `intel-iommu`, the compatibility profile logs that storage is unconfined and reads, and the modern profile refuses the controller. With `TOS_STORAGE_IOMMU=1`, `test_durable.py` and `test_ad8_install.py` run every boot confined and also require the controller's domain and no fault; without it they are the unconfined control. On q35 `run_kernel.py` attaches the run's ESP to port 0 of the machine's own SATA controller with boot index 0, because that controller (00:1f.2) enumerates after every added one and OVMF would otherwise boot an installed NVMe disk's ESP. OVMF then connects only controllers in the boot order, so the AHCI disk at 00:05.0 gets boot index 1.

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
- A register trace mode: every access the workbench makes for a hypothesis is logged with its value. The hypothesis is a description the workbench interprets, not code, so no access escapes the trace and the kernel needs no trap path ([AD23-Workbench.md](AD23-Workbench.md)).
- QEMU models where they exist (QEMU emulates e1000, e1000e, rtl8139, several USB, SATA, NVMe, audio and display devices), so a new driver passes in QEMU before any real device sees it.

### Testing a device hypothesis

For [AD23](https://github.com/AMisljenovic/templeos-rs/issues/643), keep a protocol description with the device revision, sources, expected responses and observed differences. Test an incomplete description against a simulator first. Compare a bounded series of attempts with a known-good trace. Stop on a mismatched revision, an unknown operation, a timeout or cancellation. Even reads can have side effects. Use the mediated trace path to restrict exploratory operations. A device grant alone cannot enforce a register policy. The first version implements this for HD Audio bring-up ([AD23-Workbench.md](AD23-Workbench.md)).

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
