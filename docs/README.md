# Documentation index

Every document of `docs/`, by area. A new document gets a line here in the same change that adds it; `py -I tools/scripts/check_docs.py` fails on a file or directory of `docs/` that this index does not link, and the merge hook runs it on every pull request.

The kind tells how to read a document. A **plan** says what to do. A **contract** or **design** says what the code does today and is kept current. A **record** is the evidence or history of closed work: it is not updated, and a later document may supersede its numbers.

## Start here

[Shared rules and skills](../AGENTS.md) and [Claude commands](../CLAUDE.md) link to the procedures for each task. Use the [decision index](Decision-Index.md) to find the governing design and the [command reference](Commands.md) to verify the change.

| Document | Kind | Covers |
|---|---|---|
| [Claude import](CLAUDE.md) | Reference | Claude discovery |
| [Documentation rules](AGENTS.md) | Reference | Update checklist and guide maintenance |
| [Agent setup](AI-Setup.md) | Guide | Portable hooks, independent review and behavioral measurements |
| [AI workflow improvement plan](AI-Workflow-Plan.md) | Plan | CodeGraph guide discovery, context cost, MCP experiments and coordination |
| [RustPort-Plan.md](RustPort-Plan.md) | Plan | Phases, architecture, risks, and every decision (section 10) |
| [Implementation-Plan.md](Implementation-Plan.md) | Plan | The same plan as tasks with ticks; the status of each phase |
| [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) | Plan | The modern profile covers AD1 to AD35, phases 9 to 15, Eve Developer Preview 1, Phase 13.5 AI independence, first internet access on hardware, third-party WASI applications and the retired OpenCode host pilot. |
| [Decision-Index.md](Decision-Index.md) | Index | Each area's decisions and the document that describes it |
| [Layout.md](Layout.md) | Reference | What each top-level path holds and the rule that applies to it |
| [TempleOS-5.1.md](TempleOS-5.1.md) | Record | What version 5.1 is, how it was made, the AI setup, the first boots on a real PC and what is not confirmed |
| [Distribution.md](Distribution.md) | Contract | Monorepo boundaries, SDK export, application packages and image contents |
| [Commands.md](Commands.md) | Reference | Every build, test and run command, by section |
| [HolyC.md](HolyC.md) | Reference | HolyC as differences from C |
| [Coordination-Policy.md](Coordination-Policy.md) | Policy | The rules of the T3 backlog coordinator, its owners and reviewers |
| [Gate-Flakes.md](Gate-Flakes.md) | Register | Gates that fail under VM load, with their issues, and the one-rerun rule that applies to them |
| [Fleet-Self-Healing-Plan.md](Fleet-Self-Healing-Plan.md) | Plan | Checkpoint rollovers, quota and stall watchdog, automatic lane release and one neutral Eve bridge that follows the fleet switch |
| [Fleet-Provider-Switch-Plan.md](Fleet-Provider-Switch-Plan.md) | Plan | Proposed command to switch the coordinator fleet between Codex and Claude models through rollover |
| [Preview-Workflow-Plan.md](Preview-Workflow-Plan.md) | Plan | Proposed steps to reduce repeat repairs and waiting before the Eve preview demonstration |
| [Hotspot-Split-Plan.md](Hotspot-Split-Plan.md) | Plan | Move-only splits of the window service, `kernel/src/proc.rs` and the `desktop` crate out of `klib`, so parallel owners stop colliding |
| [Architecture.md](Architecture.md) | Contract | Crate graph, kernel layers, hardware access and Rust safety rules, enforced by `arch_check.py` (D37) |
| [Gate-Speed-Plan.md](Gate-Speed-Plan.md) | Plan | Proposed parallel boots, a split differential test, a flake register and module-to-scenario gate selection (GT1 to GT7) |
| [Architecture-Enforcement-Plan.md](Architecture-Enforcement-Plan.md) | Plan | Ratchet that fails new unsafe, panic, cast, crate-graph, kernel-layer and hardware-access violations (AE1 to AE4) |
| [reverse-engineering/](reverse-engineering/README.md) | Findings | TempleOS 5.03 taken apart: formats, source tree, kernel, compiler, Adam, hardware |

## Compatibility profile: phases 1 to 5

| Document | Kind | Covers |
|---|---|---|
| [Track-B-Front-End.md](Track-B-Front-End.md) | Plan, done | The HolyC front end, steps 1.4 to 1.13 |
| [Track-D-Back-End.md](Track-D-Back-End.md) | Plan, done | The HolyC back end, phase 2 |
| [Track-C-Kernel-Bring-Up.md](Track-C-Kernel-Bring-Up.md) | Plan, done | The first kernel steps, 3.1 to 3.5 |
| [Track-E-Kernel-Services.md](Track-E-Kernel-Services.md) | Plan, done | The kernel services, steps 3.6 to 3.13 |
| [Track-F-TempleOS-On-UEFI.md](Track-F-TempleOS-On-UEFI.md) | Plan, done | Phase 4: the original desktop under UEFI |
| [Phase-4-Remaining.md](Phase-4-Remaining.md) | Record | How phase 4 closed |
| [Track-G-Tools.md](Track-G-Tools.md) | Plan, done | Phase 5: unassembler, debugger, profiler, the test suite |
| [Phase-5-Remaining.md](Phase-5-Remaining.md) | Record | How phase 5 closed, and its open problems |
| [OSTestSuite-Reference.md](OSTestSuite-Reference.md) | Record | The OS test suite on the reference machine and the first Rust runs, 2026-12-06 and 07 |
| [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md) | Record | Issue #15: why TCG boots timed out, and the fix |

### G8 and G9: closing phase 5

| Document | Kind | Covers |
|---|---|---|
| [G8-Baseline-Preparation.md](G8-Baseline-Preparation.md) | Record | Issue #13: what the baseline run needed; no VM ran |
| [G8-Baseline-Results.md](G8-Baseline-Results.md) | Record | The suite baseline of 2026-12-08 |
| [G8-Baseline-Followup.md](G8-Baseline-Followup.md) | Record | The full gate pass after the baseline |
| [G8-Integrated-Results.md](G8-Integrated-Results.md) | Record | Integrated observations and the GlblVars repair |
| [G8-Debugkey.md](G8-Debugkey.md) | Design | Ctrl-Alt-D debugger input against the reference |
| [G8-Lowmem.md](G8-Lowmem.md) | Record | Issue #16: the 256 MiB boot gate and its memory budget |
| [G8-Terminal-Stall.md](G8-Terminal-Stall.md) | Record | Issue #14: the stall in a new terminal, its cause and repairs; why BattleLines is skipped |
| [G9-Close-Readiness.md](G9-Close-Readiness.md) | Record | Issue #18: the closing record of phase 5 |

## Phase 6: multicore

| Document | Kind | Covers |
|---|---|---|
| [P6-MADT-Topology.md](P6-MADT-Topology.md) | Design | `klib::madt`, the host-tested MADT parser |
| [P6-AP-Startup.md](P6-AP-Startup.md) | Design | Starting each AP to a parked state |
| [P6-Jobs-Design.md](P6-Jobs-Design.md) | Design | Seth tasks, cross-core jobs, the interrupts and locks between cores |
| [P6-Acceptance.md](P6-Acceptance.md) | Record | The acceptance record of phase 6 |

## Phase 7: modern drivers, QEMU only

| Document | Kind | Covers |
|---|---|---|
| [P7-PCI-Host.md](P7-PCI-Host.md) | Contract | `klib::pci`: decoding, scan, probe and Command policy shared by the drivers |
| [P7-Block-Readiness.md](P7-Block-Readiness.md) | Contract | Block-device semantics and bounded GPT validation |
| [P7-DMA-Integration.md](P7-DMA-Integration.md) | Contract | Pinned DMA memory, and the NVMe runtime |
| [P7-NVMe-Host-Logic.md](P7-NVMe-Host-Logic.md) | Design | `klib::nvme`, the hardware-independent NVMe logic |
| [P7-AHCI-Host.md](P7-AHCI-Host.md) | Design | The AHCI command model and QEMU disk driver |
| [P7-USB-Readiness.md](P7-USB-Readiness.md) | Record | The proposed xHCI implementation contract |
| [P7-USB-Host-Logic.md](P7-USB-Host-Logic.md) | Design | `klib::usb`, the hardware-independent logic |
| [P7-USB-Capabilities.md](P7-USB-Capabilities.md) | Design | xHCI capability and resource validation |
| [P7-USB-Extended-Capabilities.md](P7-USB-Extended-Capabilities.md) | Design | Extended-capability chain discovery |
| [P7-USB-Commands.md](P7-USB-Commands.md) | Design | Typed command and transfer construction |
| [P7-USB-DMA-Layout.md](P7-USB-DMA-Layout.md) | Design | Controller metadata addresses in DMA memory |
| [P7-USB-Integration.md](P7-USB-Integration.md) | Record | The controller integration design checkpoint |
| [P7-USB-Runtime.md](P7-USB-Runtime.md) | Design | `kernel::usb`: xHCI enumeration on QEMU |
| [P7-HID-Host-Logic.md](P7-HID-Host-Logic.md) | Design | `klib::hid`: boot-protocol reports to kernel input |
| [P7-HID-Integration.md](P7-HID-Integration.md) | Design | USB keyboards and mice on the kernel's input paths |
| [P7-Audio-Host.md](P7-Audio-Host.md) | Design | `klib::hda`, the host helpers |
| [P7-Audio-Integration.md](P7-Audio-Integration.md) | Record | The proposal for one emulated output path and its capture contract |
| [P7-Audio-Runtime.md](P7-Audio-Runtime.md) | Design | One bounded HD Audio tone on QEMU |
| [P7-Install.md](P7-Install.md) | Design | Installing the compatibility profile onto a QEMU NVMe image |
| [P7-Acceptance-Matrix.md](P7-Acceptance-Matrix.md) | Record | Every phase 7 driver and outcome, with the command that proves it |
| [P7-Acceptance.md](P7-Acceptance.md) | Record | The acceptance record of phase 7 |

## Host-assisted development: AD2 to AD5

| Document | Kind | Covers |
|---|---|---|
| [AD2-Guest-Events.md](AD2-Guest-Events.md) | Contract | Bounded serial events and the host run record |
| [AD3-Development-Recipe.md](AD3-Development-Recipe.md) | Recipe | Branch, diff, build, host tests, disposable boot, acceptance, evidence, keep or revert |
| [Workflow-Validation.md](Workflow-Validation.md) | Record | Focused checks, test selection, GUI completion and kernel build reuse |
| [AD4-Recovery.md](AD4-Recovery.md) | Record | The recipe exercised through build errors, stalls and recovery |
| [AD5-Application-Feasibility.md](AD5-Application-Feasibility.md) | Record | The candidates for the application stack, before the choice (D15) |
| [AD5-Prototype.md](AD5-Prototype.md) | Record | The prototype that selected the static PIE ELF |

## Modern profile: processes, storage and shell, AD6 to AD10

| Document | Kind | Covers |
|---|---|---|
| [AD6-Process-Contract.md](AD6-Process-Contract.md) | Contract | Boot profiles and protected processes, with the process and resource calls |
| [AD7-Services.md](AD7-Services.md) | Contract | Application services: streams, exit status, files, diagnostics |
| [AD8-Durability.md](AD8-Durability.md) | Design | The journal, the commit protocol and crash recovery on drive C |
| [AD8-Install.md](AD8-Install.md) | Contract | Projects, checkpoints and installed applications |
| [AD9-Shell-Contract.md](AD9-Shell-Contract.md) | Contract | The command shell's grammar and behaviour |
| [AD9-Pipes-Prototype.md](AD9-Pipes-Prototype.md) | Record | The host experiment behind bounded sequential pipelines |
| [AD10-Files-Contract.md](AD10-Files-Contract.md) | Contract | `pwd`, `cd`, `ls`, `find`, `cp`, `mv`, `rm`, `mkdir` |
| [AD10-Text-Contract.md](AD10-Text-Contract.md) | Contract | `cat`, `grep`, `head`, `tail`, `wc`, `sort`, `uniq`, `diff` |

## Modern profile: display and desktop, AD11 and AD12

| Document | Kind | Covers |
|---|---|---|
| [AD11-Display-Prototype.md](AD11-Display-Prototype.md) | Record | The host prototype of surfaces, clipping and damage |
| [AD11-Display.md](AD11-Display.md) | Design | The modern display and text service |
| [AD11-Windows.md](AD11-Windows.md) | Design | Windows, focus and input |
| [AD12-Shell.md](AD12-Shell.md) | Design | The desktop shell, shared widgets and the session supervisor |
| [AD12-Look.md](AD12-Look.md) | Design | Anti-aliased text, fonts and the look of the desktop |
| [AD12-Terminal-Contract.md](AD12-Terminal-Contract.md) | Record | The terminal's requirement design, settled by the next document |
| [AD12-Terminal.md](AD12-Terminal.md) | Design | The desktop terminal |
| [AD12-Editor.md](AD12-Editor.md) | Design | The editor and file browser |
| [AD12-Settings.md](AD12-Settings.md) | Design | The Settings application and who may write settings |
| [Modern-GUI-Roadmap.md](Modern-GUI-Roadmap.md) | Plan | GUI1 to GUI72, one issue per feature (D23, D27, D30) |
| [Desktop-Experience.md](Desktop-Experience.md) | Design | Approved Eve prototype, appearance, shortcuts and developer workflows (D30) |

## Modern profile: network, model and agent, AD13 to AD16

| Document | Kind | Covers |
|---|---|---|
| [AD13-Net-Device.md](AD13-Net-Device.md) | Design | The virtio-net transport |
| [AD13-IP-Stack.md](AD13-IP-Stack.md) | Design | `klib::net`: address configuration, IPv4, DNS and TCP |
| [AD13-TLS.md](AD13-TLS.md) | Design | The TLS client, wall clock and entropy (D17) |
| [AD14-Model.md](AD14-Model.md) | Contract | The model contract, the Anthropic adapter and credentials |
| [AD14-Bridge.md](AD14-Bridge.md) | Design | Codex and Claude subscription bridges, isolation and switching |
| [AD34-Subscription-Paths.md](AD34-Subscription-Paths.md) | Contract and record | Agent Panel ChatGPT plan access, live and simulated QEMU checks, Codex and Claude client requirements |
| [AD14-Remote-Build-Contract.md](AD14-Remote-Build-Contract.md) | Record | The preparation proposal for the remote-build adapter |
| [AD14-Remote-Build.md](AD14-Remote-Build.md) | Design | The remote-build adapter as implemented |
| [AD15-Tools-Contract.md](AD15-Tools-Contract.md) | Record | The wider proposal for the guest tools |
| [AD15-Agent.md](AD15-Agent.md) | Design | The guest agent runtime, its workspace tools and the desktop panel |
| [AD16-Policy-Contract.md](AD16-Policy-Contract.md) | Contract | The host model of the tool policy |
| [AD16-Policy.md](AD16-Policy.md) | Contract | Tool authority and workspaces in the kernel |

## Modern profile: local builds, updates and drivers, AD17 to AD24

| Document | Kind | Covers |
|---|---|---|
| [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md) | Plan | The hardest remaining work in steps: T1 to T9 (AD17) and U1 to U7 (AD19) |
| [AD17-Route-Probe.md](AD17-Route-Probe.md) | Record | T1: the host probe of a wasm-hosted compiler |
| [AD17-Linker.md](AD17-Linker.md) | Record | T2: the choice of the Wild linker (D24) |
| [AD17-Runtime.md](AD17-Runtime.md) | Record | T3: the choice of the Wasmi interpreter (D25) |
| [AD17-SDK.md](AD17-SDK.md) | Design | T5: the offline SDK volume, and host against guest builds |
| [AD17-WASI.md](AD17-WASI.md) | Design | T6: the WASI runtime in the guest |
| [AD26-WASI-Survey.md](AD26-WASI-Survey.md) | Record | AD26.1: what seven third-party tools do under the WASI runtime |
| [AD17-Build.md](AD17-Build.md) | Design | T7 and T8: the local `build` command and its acceptance |
| [AD18-Packages.md](AD18-Packages.md) | Design | Application packages: the build record, revisions, the previous version and the export |
| [AD19-Update.md](AD19-Update.md) | Design | Recoverable system updates: slots, the boot selector, signing, the recovery menu |
| [AD20-Product.md](AD20-Product.md) | Record | The product scenario: create, rebuild after a reboot, a failed update and its recovery, a repaired fault, the model down |
| [AD22-Driver-Agent.md](AD22-Driver-Agent.md) | Plan | Phase 14 isolated drivers and agent-written drivers |
| [AD22-IOMMU-Probe.md](AD22-IOMMU-Probe.md) | Evidence | QEMU VT-d enforcement for HD Audio under WHPX and TCG, and what QEMU's AMD unit enforces |
| [AD23-Workbench.md](AD23-Workbench.md) | Design | AD23 driver workbench: access mediation, traces and device hypotheses |
| [AD24-First-Driver.md](AD24-First-Driver.md) | Evidence | AD24 first new driver: QEMU's RTL8139C+ in an isolated driver process, its baseline, sources and QEMU results |

## Directories

| Directory | Holds |
|---|---|
| [reverse-engineering/](reverse-engineering/README.md) | The findings about the original, with their own index |
| [screenshots/](screenshots/README.md) | UI screenshots kept as progress records; added only with `py -I tools/scripts/shots.py add` |
| [evidence/](evidence/) | Saved run records, logs and tables that the records above cite; never edited |
| [art/](art/) | The project's mark and wallpaper as SVG |
