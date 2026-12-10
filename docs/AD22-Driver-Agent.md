# Agent-written drivers: feasibility and plan (phase 14)

Status: proposed on 2026-12-10 at the user's request; nothing here is implemented. Phase 14 (AD22 to AD24 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md)) places the work after phase 13.

## Question

Can an agent, eventually the guest-native agent of phase 11, write or reverse-engineer drivers for hardware the kernel does not support, and could that cover every device?

## What the kernel offers today

- Every driver runs in ring 0, inside the kernel: NVMe, AHCI, xHCI with HID, HD Audio and power. The virtio-net driver of AD13 (#53) is planned the same way; only its host-side queue logic exists in `klib::virtio_net`. Each admits only QEMU's model (decision 16).
- The modern profile's protected processes ([AD6-Process-Contract.md](AD6-Process-Contract.md)) run in ring 3 with their own page tables, preemption and fault containment. They have no path to a device:
  - device registers are mapped only in the kernel half, with the user bit clear;
  - `in`, `out`, `cli` and `hlt` in ring 3 end the process (S6);
  - device interrupts are not routed to processes; vectors 33 to 254 are counted as stray.
- No IOMMU is programmed anywhere. Every DMA address a driver gives a device is a raw physical address, and `map_mmio` cannot translate a bus address through an IOMMU ([P7-Audio-Integration.md](P7-Audio-Integration.md)). A driver bug, or a hostile driver, can make a device overwrite any memory, the kernel included.

An agent-written driver therefore cannot be run safely today: it would be kernel code without review, with unrestricted DMA.

## What is needed first: user-mode drivers behind an IOMMU (AD22)

A driver becomes an ordinary protected process that holds a device grant:

1. **Registers.** A syscall maps the BARs of one PCI function, and only that function, uncached into the driver's address space. Port I/O is not granted; legacy port-only devices stay out of scope.
2. **Interrupts.** MSI or MSI-X vectors of that function are delivered as messages on a channel the driver waits on. Legacy INTx is not offered.
3. **DMA.** The driver asks for DMA buffers. The kernel allocates them and maps them into the device's IOMMU domain (Intel VT-d or AMD-Vi), and nothing else is reachable from the device. A DMA access outside the domain is a recorded IOMMU fault that ends the driver process, not the machine.
4. **Ending.** When the driver ends or is cancelled, the kernel disables bus mastering on the function, resets it where the device supports function-level reset, and tears down its IOMMU domain before freeing its pages.
5. **No IOMMU, no grant.** A machine without an enabled IOMMU refuses device grants with a logged reason.

QEMU 11.1.0 on the development host provides `intel-iommu` (with `-machine q35`), `amd-iommu` and `virtio-iommu`, so all of this is testable in QEMU. Proof for AD22: move one existing driver (HD Audio, the smallest that uses DMA and interrupts) into a process, and show that a deliberately bad DMA address and a crash of the driver leave the kernel and other processes running.

## How the agent learns a device (AD23)

| Source | Works for | Limits |
|---|---|---|
| Public class specifications (NVMe, AHCI, xHCI, USB HID, USB mass storage, HD Audio, virtio) | One driver per class covers most devices of that class | Vendor quirks still appear on real hardware |
| Vendor datasheets (Intel Ethernet, many Realtek, many SATA and USB parts) | Register-level programming | Some are under NDA or incomplete |
| Linux, BSD or other open drivers, read as documentation | Almost every device with an open driver | GPL code is not copied. The agent writes a behaviour summary, and the driver is written from the summary (clean room), with the source named in the commit |
| Tracing a vendor driver | Devices whose only driver is closed | Needs a Linux host with an IOMMU and VFIO passthrough, logging register access (mmiotrace-style) while the vendor driver runs in a VM. The Windows development host with WHPX cannot pass a device through, so this route needs a separate machine the user authorizes |
| Live probing from the driver process | Confirming what the other sources said; simple devices | Writing unknown registers can hang or damage a device; limited to read-only probing without user approval |

The workbench the agent uses:

- PCI enumeration with vendor, device and class IDs, so the agent can name the device and look up its sources.
- A register trace mode for driver processes: every grant access is logged with its value. This needs the grant's pages unmapped so each access faults into the kernel, which is slow and used only while developing.
- QEMU models where they exist (QEMU emulates e1000, e1000e, rtl8139, several USB, SATA, NVMe, audio and display devices), so a new driver passes in QEMU before any real device sees it.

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
| Devices with only a closed driver and no documentation | Only by tracing, slowly | Each is a research project; success is not guaranteed |

Firmware blobs: the agent can load a vendor's firmware file into a chip but cannot write it, and redistributing it is a licensing question for the user. Firmware flashing is never done by an agent.

## Safety rules for this phase

- Agent-written drivers run only as AD22 driver processes behind an IOMMU, never as kernel code.
- A driver passes in QEMU first wherever QEMU models the device.
- A run against a real device needs the user's approval for that device and machine. Writes to storage go only to test media the user names; the development machine's own disks and EFI partition are never touched (D16 and the safety rules in `CLAUDE.md`). Registers that write device flash or firmware are refused.
- Hardware runs depend on phase 8 and AD21, which are postponed (D16).

## Cost

Each new chip family costs one agent task in the order of an existing phase 7 driver: the NVMe, AHCI and xHCI drivers each took one to several agent sessions with review and QEMU gates. Covering "everything" is not a fixed amount of work: the PC device space is open-ended, and the infeasible rows above stay infeasible however much agent time is spent. A useful target is a named list of supported machines, extended one device at a time on request.
