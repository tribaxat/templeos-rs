# AD22 IOMMU feasibility in QEMU

**Go for polling tests on WHPX.** On 2026-12-13, QEMU 11.1.0
(`v11.1.0-12130-ge470268ff4`) translated the HD Audio ring traffic under
both WHPX and TCG. The mapped response succeeded, the unmapped write
produced a VT-d fault for the expected device and page, and all 4,096
bytes on that page retained their initial value. This answers
[#315](https://github.com/AMisljenovic/templeos-rs/issues/315).
The [driver process](AD22-Driver-Agent.md#implementation-642) of
[#642](https://github.com/AMisljenovic/templeos-rs/issues/642) reuses this fixture in the modern profile.

## Reproduce

Run from the repository root on the Windows development host with the
[host tool setup](../tools/scripts/AGENTS.md). The first command runs
all cases. The second selects only the two enforcement boots.

```powershell
py -I tools/scripts/test_iommu_probe.py
py -I tools/scripts/test_iommu_probe.py whpx tcg
```

The runner sets `KERNEL_IOMMU=qemu` and `KERNEL_HDA=qemu` for a debug
compatibility kernel. Each run uses a fresh OVMF boot with a disposable
ESP under `target/runs/`. No AD17 volume, network, host audio or physical
disk is involved. Reproduce through the script so the build flags are
set even though the general runner's replay manifest omits the probe flags.
The added arguments for WHPX follow. Replace `whpx` with `tcg` for TCG.

```text
-accel whpx -M q35 -smp 1 -nic none
-device intel-iommu,intremap=off,aw-bits=39
-audiodev none,id=silent
-device intel-hda,id=hda,bus=pcie.0,addr=06.0,msi=off
-device hda-duplex,bus=hda.0,cad=0,audiodev=silent,mixer=on
```

The [initial startup observations](https://github.com/AMisljenovic/templeos-rs/issues/315)
also covered AMD and virtio models with the CPUs paused. This fixture tests
only Intel VT-d for enforcement; [below](#amd-iommu-855) is what QEMU's AMD model enforces. WHPX refused the split irqchip configuration.
The device grant runs one domain per granted function and admits units with
CAP.RWBF, ECAP.QI and CAP.CM ([#759](https://github.com/AMisljenovic/templeos-rs/issues/759),
[implementation](AD22-Driver-Agent.md#several-domains-759)); the kernel NVMe and AHCI drivers
get their own domains on the same unit ([#760](AD22-Driver-Agent.md#storage-domains-760)). QEMU offers caching mode and
queued invalidation but never sets CAP.RWBF, so the write-buffer flush and fault overflow are
host-tested against a simulated unit only. Before physical validation (Phase 8, D16, D31) the
write-buffer flush, the context-cache invalidation, CLFLUSH, FRI and the drain of more than
one fault record still need a unit where they matter (QEMU has ECAP.C clear but reads memory
directly, and one fault record). Interrupt remapping, other controllers, domain reuse and
physical hardware remain untested. The one-shot probe itself still refuses RWBF and CM units,
because it writes its tables without invalidating anything.

## Guest evidence

Before reading a signature, header or table body, the kernel checks that
the whole span fits within one ACPI reclaim or ACPI nonvolatile descriptor.
It rejects holes, conflicting descriptors, arithmetic overflow and spans
outside the mapping. Both readers check the 20-byte root pointer prefix.
Revision 0 ends there. For revision 2 or later the kernel checks the
length field and the entire declared span, including the extended checksum,
before selecting the root table. The [host checks](Commands.md#durability-ahci-usb-audio-and-the-network-device)
use synthetic descriptors, including a header that fits while its body
would extend into MMIO.

Both boots found the same checksummed 120-byte DMAR. Host address width
was 38 plus one, flags zero. Its single 72-byte DRHD had flags zero and
segment zero. Eight-byte scopes named the IOAPIC on bus ff and endpoints
00:00.0, 00:01.0, 00:06.0, 00:1f.0, 00:1f.2 and 00:1f.3.
The probe requires explicit coverage of 00:06.0, QEMU's 8086:2668
controller with subsystem 1af4:1100, and codec 1af4:0022.

A fresh root selected bus zero. Only context 0030 was present. Domain 1
used three levels and one read/write identity leaf for the command and
response rings. The driver queried the codec vendor ID, stopped the
response ring, moved only its destination to the adjacent unmapped
fixture page, and repeated the same query. The second response advanced
the device pointer to slot 2. The configured response address was
0x101010 (base 0x101000 plus two eight-byte slots). The retained VT-d
record identifies page 0x101000 and does not resolve the byte offset.
The guest checked the pending primary fault, write direction, requester,
reason 5 and page address, cleared the fault and checked the entire
sentinel page. A timeout cannot satisfy this test.

Both accelerators produced these serial lines.

```text
iommu: segment=0 scope=00:06.0 base=0xfed90000 ver=0x10 cap=0x80d2008c22260206 ecap=0xf42
iommu: TE=1 sid=0030 domain=1 page=0x100000
iommu: mapped codec=1af40022 faults=0
iommu: FSTS=0x2 FRCD=0x8000000500000030/0x101000
iommu: protected page unchanged bytes=4096
hda: stopped run=0 srst=1,0 corb=0 rirb=0 bme=0 stable=250ms
iommu: TE=0 tables pinned until reset
iommu: result=Ok(()) cleanup=Ok(())
```

## Failure and shutdown controls

The WHPX cases below require a healthy compatibility desktop after each
refusal or shutdown. The host requires the case markers in order before
the first prompt event. At least two structured prompt events and the
line `Adam serves` must precede the first reboot event. Plain prompt text
does not count. The same run must have a zero QEMU exit without timeout. Run
`py -I tools/scripts/test_iommu_probe.py --host` for synthetic checks
of the exit and log requirements. The host bounds each boot at 120 seconds. The
VT-d command waits have a fixed poll limit. HDA uses its existing
bounded engine waits.

| Case | Change | Required observation |
|---|---|---|
| absent | Omit the IOMMU | Bus mastering cleared, absent DMAR |
| unsupported | Set `aw-bits=48` | Bus mastering cleared, unsupported DMAR |
| nodevice | Omit HDA | Absent controller before claim |
| ich9 | Substitute `ich9-intel-hda` | Unsupported controller before claim |
| competing | Enable `KERNEL_USB=qemu` | Refuse competing driver before publishing the root |
| extra | Attach `qemu-xhci` at 00:07.0 | Refuse the extra endpoint before publishing the root |
| abort | Set `KERNEL_IOMMU_ABORT=after-enable` | Stop after enabling translation, before enabling DMA, then confirm shutdown |
| default | Omit both build flags | No HDA or probe activity |

The kernel rejects NVMe, AHCI, USB or network driver opt-ins and requires
the six endpoint scopes above. This assumes a fresh machine with idle
firmware devices, no hotplug and no migration.

Shutdown stops the rings, checks bus mastering and stable positions, resets
the controller and disables translation before freeing the two data pages.
The five table pages stay reserved until VM reset because the root remains
latched. Failure to prove shutdown halts the guest with pages quarantined.
This one-shot compatibility fixture provides no device grant or revocation; the modern profile's
[device grant](AD22-Driver-Agent.md#implementation-642) does.

## AMD IOMMU (#855)

**Go.** On 2026-12-23 the `amd-iommu` device of QEMU 11.1.0 blocked and logged a stray write under both
WHPX and TCG. The unit translates only with `dma-remap=on`; without it every write below arrived, so a test
must set the option and must also show a blocked write.

The probe used no TempleOS kernel. A host script set up the unit and the `edu` device
(`-M q35 -device amd-iommu,dma-remap=on -device edu,addr=08.0,dma_mask=0xffffffff`) through QEMU's qtest
socket while the CPU idled in SeaBIOS. So the run shows what QEMU's device model enforces in a process that
uses each accelerator. It does not show a guest that programs the unit; the kernel fixture of #855 will repeat
these cases and must fail when a write is not blocked. The script is not in the repository. A page filled with
`a5` was the target of a 4 KiB device write of `5a`.

| Device table entry of the requester | Page after the write | Event log |
|---|---|---|
| Unit off (control) | Changed | None |
| V=1, TV=1, three levels, empty page table | Unchanged | Page faults of 0040 |
| V=1, TV=1, Mode=0, no IR and no IW | **Changed** | None |
| V=1, TV=0 | Unchanged | None |
| Three levels, one leaf, write to that page | Changed | None |
| Same, write to the next page | Unchanged | Page faults of 0040 |
| Leaf cleared, no invalidation | **Changed** | None |
| Leaf cleared, domain invalidated, wait completed | Unchanged | Page faults of 0040 |

- `klib::amdvi` therefore blocks a device with an empty page table. The specification (48882 revision 2.62,
  table 7) says that Mode=0 without IR and IW also aborts DMA, but QEMU lets it pass.
- QEMU reports the requester of a page fault, but always the address 0, and it does not set the write bit of
  the event. The page of a fault can be checked only on hardware.
- One 4 KiB write filled the 256-entry log to 255 entries, and the overflow bit of the status register stayed
  clear. The kernel must treat a full log as an overflow.
- The table QEMU describes the unit with (IVRS, 184 bytes) has one block of type 10h and one of type 11h, and
  names each device by itself. `klib::amdvi` tests it, and a made-up table with the entry kinds of the preview
  machine. A device with a reserved memory region, or one that shares its requester ID with another device or an
  interrupt controller, is refused. So is a table with a block of type 40h, or with two blocks that disagree.

A second run on the same day gave the same results. These are its lines under WHPX, and under TCG, with the
repeated events of one write left out:

```text
control, unit off: stray page 5a (5a = the write arrives)
enabled: control 0x1005 status 0x18
blocked by empty table: page a5 events ['200a000000000040/0', ...
mode 0, no IR/IW: page 5a events [] 0x18
V=1 TV=0: page a5 events [] 0x18
granted, mapped: page 5a events [] 0x18
granted, stray: page a5 events ['200a000000000040/0', ...
granted, stray read: page a5 events ['2009000000000040/0', ...
leaf cleared, no invalidation: page 5a events [] 0x18
leaf cleared, invalidated: page a5 events ['200a000000000040/0', ...
```

With `dma-remap=off` every write case ended with `page 5a events []`.

Interrupt remapping, device IOTLBs and a unit that firmware left on were not probed.
