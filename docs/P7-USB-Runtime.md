# QEMU xHCI enumeration runtime

`kernel::usb` implements the QEMU-only development path for #25. Admission requires a debug build, `KERNEL_USB=qemu`, the xHCI class and QEMU's PCI identity `1b36:000d`. Other controllers and default builds are refused before claim/probe/map. This is not hardware support. HID input remains #26: this driver configures interrupt-IN endpoints but does not consume reports or redirect the debugger's PS/2 input.

## Ownership and startup

`main` calls `usb::attach` before APs seal the page tables, beside the existing NVMe attach. Adam calls `usb::start` after interrupts are enabled. The attached controller is reset and its No Op command completes before a single CPU0 USB task starts. That task owns all subsequent commands, EP0 transfers and port scanning; there is no interrupt handler, callback into HolyC or second transport caller. It sleeps 10 ms between bounded scans. Admission is one controller, four slots, seven interrupt-IN endpoints plus EP0 per slot, USB2 root ports only. Explicit PSI, hubs, streams, SuperSpeed and composite alternate/bulk configurations remain unsupported.

The development route relies on the bundled QEMU/OVMF fixture, not a general claim that ExitBootServices quiesces hardware. Primary evidence: EDK2 [XhcExitBootService](https://github.com/tianocore/edk2/blob/master/MdeModulePkg/Bus/Pci/XhciDxe/Xhci.c) cancels firmware polling and halts the controller; QEMU [xhci_reset / xhci_disable_slot](https://github.com/qemu/qemu/blob/master/hw/usb/hcd-xhci.c) cancel endpoint schedules during reset. The installed firmware image is the same one used by the existing development NVMe route. A matching PCI ID is an emulation fixture assumption, not a hostile-device authentication boundary. Real hardware admission is still refused.

The existing PCI owner performs claim, BAR sizing/mapping and decode enable. All register accesses check alignment and BAR bounds. Capabilities use the production host validator; the QEMU protocol window is bounded to CAPLENGTH and parsed by `extended::discover`. Legacy handover is not guessed: a legacy capability in this fixture is refused. The runtime waits for CNR clear, halts, waits for HCHalted, resets and waits for HCRST/CNR clear before installing owned DMA. Pointer registers use low/high DWORD writes while stopped.

QEMU reads the ERST immediately on ERSTBA-high, even while halted (`xhci_er_reset`); its DMA address space rejects the read with bus mastering off. The runtime initializes the table and all other stopped-controller state, enables mastering, writes ERSTBA last, then starts. This ordering corrected the first fixture failure; no failed boot is counted as acceptance.

## Memory and failure semantics

The actual `kernel::dma::Region` owns one contiguous reservation. `Layout::from_region` places the existing host layout inside that region without a second allocation against a fictitious Pool. Extra pages provide seven non-EP0 rings per slot and one serialized bounce buffer. With four slots and QEMU's zero scratchpads, the total is **45 pages / 180 KiB**, below the shared xHCI cap of 112 pages. Unsupported scratchpad/page/address requirements or allocation failure stop initialization.

Every DMA address and copy extent is checked against the owned Region. The driver publishes only changed CPU-owned ring entries, keeping the first cycle bit hidden until the rest of a batch/Link is ready, then release-orders the cycle publication and doorbell. Event consumption checks cycle first, acquire-orders the copy, validates event type and matching owned pointer/slot/DCI, and updates ERDP. It never dereferences an event-supplied pointer. This uses the same coherent x86/QEMU write-back-memory assumptions as the merged DMA/NVMe contract; hardware No Snoop/cache validation remains outside admission.

Each hardware wait has a one-second HPET deadline and a consecutive-identical-counter watchdog of one million polls, matching the existing NVMe wait policy. Enumeration has an additional ten-second absolute limit. Event storms cannot hide the deadline because it is checked after every consumed event. Input data is copied only after the matching completion; a Data-stage short packet is retained until Status, and Status must have zero residual. Wrong/duplicate completion identities fail closed. Descriptor requests are capped at 4096 bytes and processed by the existing bounded production parsers.

Any controller, command, transfer or descriptor error disables mastering, marks the controller offline and quarantines its Region for the boot. Failure of the PCI disable operation retains the claim and memory too. There is no free, reset retry or automatic reinitialization on failure. This conservative policy can stop both devices when one fails; it preserves kernel memory rather than pretending a failed endpoint is healthy. A normal disconnected device is removed after Disable Slot completion while no EP0 request is pending; queued port events are drained, and a later connection gets a new generation. Context/ring reuse is permitted only after that successful QEMU cancellation path. A disconnect observed during EP0 processing takes the whole controller offline and retains memory.

The reusable host contracts and typed command/transfer builders remain the basis for #26. The current runtime performs descriptor reads and no-data SET_CONFIGURATION internally; it does not yet expose a public concurrent HID transport queue. #26 must preserve this sole-owner serialization or add a reviewed request/completion queue, not issue hardware operations from input callbacks.

## Tests and remaining gates

`py -I tools/scripts/test_usb.py` uses isolated `run_kernel.run` images, QMP on lane4's port 18254 and WHPX. It exercises cold keyboard/mouse enumeration, removal plus `DEVICE_DELETED` synchronization and reconnect, an injected zero-length device descriptor, a consumed-but-withheld No Op completion (timeout), a real QEMU STALL from GET_DESCRIPTOR type 255, and default-build admission refusal. The fault selector is compile-time `KERNEL_USB_FAULT=descriptor-zero|command-timeout|stall`; it has effect only behind development admission. Fault boots require quarantine/offline evidence and continued desktop prompts. This is software fault injection, not a malformed physical USB device test.

The normal fixture uses p2=4/p3=4, so external USB2 ports 1/2 correspond to xHCI ports 5/6. Evidence is explicit Ready with slot/generation/vendor/product and endpoint count, Removed, and a new generation. The test uses QMP quit rather than typed reboot because #26 has not connected USB keyboard reports. Each run stores its source/image/serial evidence under `target/runs`; normal hotplug also stores `usb-qmp.jsonl`.

The initial ERST-order boot failed safely and was corrected. A subsequent attempted rerun found the existing QMP port occupied and did not start a VM; the stale task-owned runner/VM was stopped before the next run. An early fault harness waited for keyboard-driven reboot despite USB input not being implemented; it was stopped and replaced by the bounded QMP path. Only later completed runs count.

Validation passed on 2026-12-09, based on `85a09f6` plus this change. A task-local `target/usb_gate.py` wraps the existing kernel runner to force WHPX for every configuration and points the reference reader at the root's read-only base image; all temporary reference disks remain in this worktree. Lane4 ran one VM at a time, with acquired cargo slot 2 and `CARGO_BUILD_JOBS=4`.

| Command | Result and local evidence |
|---|---|
| `cargo fmt --check` | Pass, `target/usb-host-final.log` |
| `cargo clippy --all-targets -- -D warnings` | Pass, same log |
| `cargo clippy -p kernel --target x86_64-unknown-uefi -- -D warnings` | Pass, same log |
| `cargo test --quiet` | Pass across the workspace, including 256 klib unit tests, same log |
| `cargo build --target x86_64-unknown-uefi` | Pass, same log; kernel UEFI builds also passed in every boot |
| WHPX `test_kernel.py` | Pass: 15 boots including jobs/debugger, `target/usb-kernel-gate.log`, runs `20261209-180515-11504-0` through `20261209-181027-11504-0` |
| WHPX `test_kernel_ref.py` | Pass: 52 facts, `target/usb-ref-gate.log`, kernel run `20261209-181230-25360-0` |
| WHPX `test_kernel_diff.py` | Pass: 45 programs, `target/usb-diff-gate-final.log`, run `20261209-181310-24656-0` |
| `py -I tools/scripts/test_usb.py` | Pass: all five boots, `target/usb-acceptance-final.log` |

The final USB runs are `20261209-181357-24460-0` (normal/hotplug, 45 pages, ports 5/6, generation 1 removed and generation 3 ready), `20261209-181410-24460-0` (descriptor rejection), `20261209-181422-24460-0` (timeout), `20261209-181435-24460-0` (STALL/code 6) and `20261209-181448-24460-0` (default refusal). Each reached a desktop prompt without a panic or CPU fault. Records under `target/runs` retain the exact kernel, source diff, firmware/image hashes and serial output; QMP transcripts retain removal acknowledgement. Compatibility boots used default USB refusal; the final USB suite exercised the admitted path after the completion-identity review fixes. An initial differential-launcher invocation failed before VM creation because its script name was forwarded as a program filter; the corrected launcher below passed without changing the test.

Direct code-review and security-review covered admission, checked MMIO/DMA extents, publication order, completion validation, untrusted descriptor bounds and quarantine. They tightened command slot identity and duplicate short-packet rejection. Simplification and a USB-scoped ponytail audit retained the existing builders/layout/PCI/DMA ownership rather than adding a second allocator or framework. This is owner review, not independent approval; the latter remains coordinator-owned. Not exercised in a VM: in-flight disconnect, malformed event injection, frozen HPET, SuperSpeed, hubs, explicit PSI, physical hardware, or HID report delivery. Host tests cover descriptor truncation, ring wrap/cycles and bounded lifecycle/event-backlog behavior. No claim extends beyond the emulated fixture.

To reproduce the compatibility gates in a worktree, save this launcher as `target/usb_gate.py`, adjust only the read-only source paths, then run `py -I target/usb_gate.py test_kernel.py`, `py -I target/usb_gate.py test_kernel_ref.py` and `py -I target/usb_gate.py test_kernel_diff.py` sequentially. It changes no test oracle or deadline; it forces WHPX where the kernel test resets its own machine arguments.

```python
import os
from pathlib import Path
import runpy
import sys
root = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(root / 'tools/scripts'))
import run_kernel
import tos_ref
os.environ['CARGO_BUILD_JOBS'] = '4'
os.environ['TOS_TREE'] = 'C:/Projects/TempleOS/extracted/TempleOS'
os.environ['TOS_RUNS_KEEP'] = '1000000'
for name in ('KERNEL_USB', 'KERNEL_USB_FAULT', 'KERNEL_NVME', 'KERNEL_FAULT'):
    os.environ.pop(name, None)
original = run_kernel.run
def whpx(*args, **kwargs):
    extra = os.environ.get('TOS_QEMU_ARGS', '')
    if '-accel' not in extra:
        extra += ' -accel whpx'
    os.environ['TOS_QEMU_ARGS'] = extra
    return original(*args, **kwargs)
run_kernel.run = whpx
os.environ['TOS_QEMU_ARGS'] = '-accel whpx'
(root / 'vm').mkdir(exist_ok=True)
tos_ref.BASE = 'C:/Projects/TempleOS/vm/ref-base.img'
script = sys.argv.pop(1)
runpy.run_path(str(root / 'tools/scripts' / script), run_name='__main__')
```

Deferred lows are resolved: PR145-F1 sizes/checks DCBAA by the enabled slot count, and PR150-F1's construction-tautology assertions are removed. PR150-F2's duplicate stale gate records are replaced by one current evidence reference. No phase-7 HID-input or real-hardware acceptance is claimed.
