# AD23 driver workbench: access mediation, traces and device hypotheses

Status: first version for [#643](https://github.com/AMisljenovic/templeos-rs/issues/643), QEMU only (D16, D31). It builds on the [AD22 device grant](AD22-Driver-Agent.md#implementation-642). It is not yet a tool of the guest agent: this document defines the boundary such a tool must keep.

## What the agent writes and what runs

The agent writes a **protocol description**, which is text and never code. The trusted workbench `klib::workbench` parses it, checks it against the live device and the grant, and performs its operations itself. The workbench also generates an independent Rust **candidate** from a checked description. That candidate calls only the workbench's mediated operations, so it runs under the same checks. Nothing an agent writes reaches the BAR, a DMA buffer or a system call directly.

This replaces the trap-based trace mode sketched in [AD22-Driver-Agent.md](AD22-Driver-Agent.md#how-the-agent-learns-a-device-ad23). An unmapped BAR whose accesses fault into the kernel would need an instruction decoder for untrusted code in the kernel. Interpreting a description needs none, and it confines a hypothesis more tightly: only the four operations below exist. A hand-edited candidate that bypasses the workbench is ordinary driver code. The IOMMU still confines its DMA, but nothing enforces a register policy on it. That is AD24's concern and needs review like any driver.

## The description

A description is at most 4 KiB of ASCII lines. `#` starts a comment. Every keyword, number and name is checked, and anything else rejects the whole description before the device is touched.

| Line | Meaning |
|---|---|
| `desc NAME VERSION` | First line. The name and the revision of this hypothesis. |
| `device VVVV:DDDD rev RR class CCCCCC` | The PCI identity the description was written for. |
| `bar BYTES` | The register window the description assumes. |
| `budget N` | Device accesses one attempt may make, at most 512. Each poll read counts. |
| `source N "TEXT"` | A public document or open-driver behaviour summary, numbered 1 to 8. |
| `reg NAME OFF WIDTH ACCESS [WMASK] SOURCE` | A register of width 1, 2 or 4 bytes, aligned. `ACCESS` is `r` (a read without side effects), `rx` (a read with side effects), `w` or `rw`. A writable register names the bits a write may set. |
| `step read NAME SOURCE` | Read once and record the value. |
| `step expect NAME MASK WANT SOURCE` | Read once; a different masked value stops the attempt. |
| `step write NAME VALUE SOURCE` | Write once. |
| `step poll NAME MASK WANT TRIES SOURCE` | Read until the masked value matches, at most `TRIES` times (at most 256). |

Limits: 8 sources, 24 registers, 48 steps, names of 1 to 12 letters, digits, underscores or hyphens. Every register and step names a declared source. Two registers may not share a byte: an `r` alias over an `rx` register would otherwise expose a side-effecting read, so an overlapping declaration is refused like a duplicate one.

## Access mediation

Before the first access of an attempt the workbench checks, in this order, and refuses with a reason and no device access:

1. **Identity.** The live vendor, device, revision and class, which the kernel reports through `pci_list` (call 63), equal the description's `device` line. A mismatch is a stale match.
2. **Grant.** Every register lies inside both the description's `bar` and the BAR the grant mapped, aligned to its width.
3. **Steps.** Every step names a declared register; a read or poll needs `r` or `rw`; a write needs `w` or `rw` and a value inside the write mask. A step that reads an `rx` register is refused: even a read can change a device, and that needs the user's approval, which this version never grants automatically.
4. **Session.** A session allows at most four attempts. A fifth is refused. The count belongs to one `Session` in one driver process, so a restarted process starts a new session. The cap bounds retries within a run, not across runs; between processes the AD22 release resets the controller.

During an attempt it stops at the first of: an `expect` mismatch, a poll that runs out of tries, the access budget, a full trace (64 entries), or the caller's stop signal (cancellation or the deadline). A stopped attempt makes no further access. In particular it never repeats a write within that attempt; a later attempt starts from the first step and performs its writes again.

On a timeout, a cancellation or any stop in QEMU, the driver process closes the grant's handle. The kernel's AD22 release then clears bus mastering, stops and resets the controller and drops the domain. A cancelled process is released by the kernel without its help.

## The trace

Each access the workbench performs adds one entry: the step, the operation (`r`, `w` or `p` for a completed or exhausted poll), the offset, the width and the value read or written. A poll records its last value and the number of reads. Values from the device are untrusted data: they are only recorded as hexadecimal and compared, never used as an address, a length or an index. The trace line is

```
t STEP OP OFF WIDTH VALUE [n=READS]
```

Two traces are compared by operation, offset, width and value in order; steps and read counts may differ. The first difference is reported with both lines.

## Hypothesis, correction and evidence

A hypothesis is tested against the simulator `workbench::Sim` before any device. The simulator models the controller registers HD Audio bring-up uses, as the specification describes them: GCAP, VMIN, VMAJ, GCTL's reset bit with a delay, STATESTS after the reset ends and the immediate command interface (IC, IR, ICS) with QEMU's codec answer.

A **correction** changes a description by inserting at most two steps, each naming a source, and may declare the registers they use. Any other change, such as a removed or altered step or a different device line, is refused as unbounded. **Evidence** records the description's name, version and FNV-1a digest, the device identity, the result and the trace. A saved record is read back as the known-good trace for the next comparison only when it names the same description and exactly the live device, and records `result ok`. Any version of the description qualifies, so a correction's rerun compares with its predecessor's evidence. The digest names the version that produced the record, so it is checked for form only. Trace lines are read only in the exact form the workbench writes, with widths 1, 2 or 4.

## Fixtures and tests

| File | Role |
|---|---|
| `tools/fixtures/ad23/good.txt` | The known-good bring-up of QEMU's controller 8086:2668 revision 01: reset, codec presence and the codec's vendor ID through the immediate command interface. |
| `tools/fixtures/ad23/incomplete.txt` | The same without the two steps that submit the immediate command: the verb in IC and ICS.ICB. It waits for a response that never comes. |
| `tools/fixtures/ad23/stale.txt` | A short description written for revision 02. |
| `tools/fixtures/ad23/good.evidence` | The known-good evidence of `good.txt` on the simulator. |
| `tools/fixtures/ad23/candidate.rs` | The candidate generated from `good.txt`. A host test fails when it differs from the generator's output; `AD23_REGEN=1` rewrites it and `good.evidence`. |
| `tools/fixtures/ad23/sup.rs`, `drv.rs` | The QEMU supervisor and the workbench driver process. |

`cargo test -p klib workbench` runs the parser, mediation, trace, correction, evidence and generator tests against the simulator: the incomplete description stops at its poll after both GCTL writes, once each, and diverges from the known-good trace at entry 8; the two-step correction is accepted and its rerun matches; three or more inserted steps, a removed step, a changed step or a different device line are refused, while one inserted step is accepted; evidence naming another description or device is not reused, while the fixture's is; overlapping registers are refused, while adjacent ones are accepted; a stale match, an `rx` read, an undeclared register, a read of a write-only register, a write to a read-only register and a value outside the write mask are refused with no access; a 12-access budget stops each of four attempts after the same two writes and the fifth attempt is refused; a stop signal ends an attempt at once; the trace refuses a 65th entry; and the candidate's trace equals the interpreted one, while a description without GCTL write access refuses the candidate's first write.

`py -I tools/scripts/test_ad23_workbench.py` boots the modern profile with the AD22 build on QEMU's q35 fixture ([commands](Commands.md#durability-ahci-usb-audio-and-the-network-device)). The supervisor runs one driver process per case, with the AD6 peer answering between cases:

- `right`: without `GRANT_DEVICE`, `pci_list` returns `E_RIGHTS`.
- Between `right` and `list`, the oracle requires the argument results followed by exactly the seven PCI functions of the q35 fixture in scan order. It checks each address, vendor, device, revision and class, including 00:06.0 as 8086:2668 revision 01 class 040300. With `max=0`, call 63 returns seven and leaves a sentinel page unchanged. With `max=257`, it returns seven and writes the same records in exactly 256 writable slots, leaving the unused words intact. Moving the pointer forward one record leaves 255 slots and must return `E_FAULT` without changing the page. An unmapped stack guard also returns `E_FAULT`.
- `confined-grant` and `confined` exercise the reachable confinement checks for [#764](https://github.com/AMisljenovic/templeos-rs/issues/764). The supervisor launches the same driver from a disposable NVMe image with `LAUNCH_CONFINE`. The ABI prevents a confined holder of `GRANT_DEVICE` because `process_grant` returns `E_RIGHTS` before setting the right. The child then calls `pci_list` with the same valid capacity as the successful listing and must receive `E_RIGHTS` with its buffer unchanged. The host test `klib::grant::tests::who_may_ask` also checks the policy with both flags set.
- `stale`: `stale.txt` is refused as a stale match, and that process never asks for the grant.
- `good` and `after`: the generated candidate runs behind the grant, and its evidence matches `good.evidence`.
- `hypothesis`: `incomplete.txt` stops at its poll's bound, its trace is the known-good prefix with both writes once and then the exhausted poll, the correction inserts two steps and the corrected rerun matches.
- `deadline`: a passed deadline stops the attempt before its first access.
- `cancel`: a driver cancelled while it holds the grant is released by the kernel.

Every case that took the grant closes it when its attempt ends. The oracle requires five grants, five releases with a proven stop, no refusal, quarantine or IOMMU fault, and equal counts at the start and the end. It saves the first QEMU evidence record as `target/ad23/qemu-good.evidence`.

## Observed differences

QEMU 11.1's controller differs from the specification in ways a description must not rely on. Entering reset (writing GCTL.CRST 0) sets the codec's STATESTS bit at once, and the immediate command interface answers while the controller is in reset. A first incomplete fixture that never left reset therefore succeeded on QEMU while it failed on the simulator, which models the specification. The fixture now omits the command submission instead, which both reject. The simulator also needs four GCTL reads and three STATESTS reads where QEMU answers on the first; traces compare values, not read counts.

## Limits

- The workbench is not yet a tool of the guest agent. Exposing it must keep this boundary: the agent supplies description text and receives refusals, stops and evidence as data.
- No description runs on a real device. A run against a real device needs the user's approval for that device and machine, after Phase 14 QEMU acceptance (D31).
- `pci_list` reports identity, not BARs or capabilities. A side-effecting read is refused, not offered for approval: no approval path exists yet.
- The candidate is generated by trusted code. An agent that edits it, or writes a driver by hand, leaves this boundary; AD24 covers such drivers. AD24's RTL8139C+ driver is one: it runs only its identity probe through the workbench ([AD24-First-Driver.md](AD24-First-Driver.md)).
- `tools/sdk/tos.rs` has no wrappers for calls 61 to 63 yet: the fixtures call them directly.
- Access classes (`r`, `rx`, `w`, `rw`), write masks and sources are the agent's own assertions. The workbench enforces them consistently but cannot verify them: a description that calls a side-effecting register `r` is believed. On QEMU's fixture the AD22 reset and the IOMMU bound the damage. A real device needs a trusted per-device register table, or the user's approval of the description itself, before anything runs (D31, AD24). That table is follow-up [#763](https://github.com/AMisljenovic/templeos-rs/issues/763) and does not exist yet.
