# P8 compatibility hardware validation protocol

Preparation for [issue #31](https://github.com/AMisljenovic/templeos-rs/issues/31) only. No machine or media is authorized, no hardware run has occurred, and no compatibility result is claimed. This document does not complete phase 8 or authorize execution. The current worker must not run on hardware, write physical disks, partitions, USB sticks or the host EFI partition, run a VM, or install anything.

The acceptance scope comes from [RustPort-Plan.md, phase 8](RustPort-Plan.md#6-phases) and [Implementation-Plan.md, phases 6 to 8](Implementation-Plan.md#phases-6-to-8-outline). It covers the original compatibility desktop; it makes no modern-profile hardware claim. [CLAUDE.md, working-machine safety](../CLAUDE.md#safety-of-the-working-machine) remains binding. The [hardware dependency inventory](reverse-engineering/06-Hardware-dependencies.md) explains the legacy assumptions each feature must replace.

## Readiness and dependency checkpoint

Checkpoint: 2026-12-08. All execution and integrated acceptance remain blocked. Recheck accepted outputs on main when resuming; an open or preparation-only PR is not an accepted prerequisite.

| Gate ID | Required accepted output | Current checkpoint and affected work |
|---|---|---|
| P8-GATE-01 | [#21, P6-accept](https://github.com/AMisljenovic/templeos-rs/issues/21), acceptance merged into main | Open; [PR #116](https://github.com/AMisljenovic/templeos-rs/pull/116) is an unaccepted preparation proposal. Required for usable multicore tasks/jobs and the SMP/demo criteria, not merely parked AP check-in. |
| P8-GATE-02 | [#30, P7-close](https://github.com/AMisljenovic/templeos-rs/issues/30), acceptance merged into main | Open; [PR #127](https://github.com/AMisljenovic/templeos-rs/pull/127) is an unaccepted preparation proposal. Required for accepted media layout/boot procedure, persistent storage, USB HID, audio and reset/power-off contracts. |
| P8-GATE-03 | [#18, G9-close](https://github.com/AMisljenovic/templeos-rs/issues/18), acceptance merged into main | Open; [PR #118](https://github.com/AMisljenovic/templeos-rs/pull/118) is an unaccepted preparation proposal. Required for the suite manifest, reference screens, allowed exceptions and baseline acceptance. |
| P8-GATE-04 | Explicit user authorization, named inventory and machine-specific procedure for at least three physical machines and their media | Missing for all slots below. Inventory collection and document preparation may proceed without booting anything. |

Every future hardware run requires all four gates. The feature-specific mappings identify which accepted contracts must supply the procedure; they do not permit partial execution before the other gates. Baseline VM/reference gates must be scheduled separately by their owner with the VM lease. No QEMU result substitutes for physical evidence, and this preparation runs no baseline gates.

## Stable identifiers and initial matrix

Definitions use permanent IDs: `P8-AC-*` for acceptance criteria, `P8-CHK-*` for checks, `P8-GATE-*` for readiness and `P8-EV-*` for evidence types. Never renumber or reuse an ID; retire an obsolete definition explicitly. References may repeat. Machine IDs identify distinct physical machines, not configurations of the same machine.

| Machine ID | User-assigned name / physical identity | Authorized media ID | Authorization | Outcome |
|---|---|---|---|---|
| P8-M01 | Unassigned | None | Missing | BLOCKED |
| P8-M02 | Unassigned | None | Missing | BLOCKED |
| P8-M03 | Unassigned | None | Missing | BLOCKED |

These are reserved slots, not three named or approved machines. Add further machines as `P8-M04`, etc. Assign each physical medium its own `P8-MEDIA-001` ID. Each attempt has a unique ID such as `P8-M01-R001`; changing firmware settings, peripherals, binaries or boot parameters creates a new attempt. Evidence instances combine run ID, type and sequence, for example `P8-M01-R001-EV-003-01`. Do not overwrite an earlier attempt or evidence object.

## Per-machine record

Copy this field list into each machine record. Use `unknown` with a reason instead of guessing; unresolved fields needed to identify a target or judge a check block that check.

| Field | Required content |
|---|---|
| Machine | Stable machine ID, user name, manufacturer/model, board revision and distinguishing asset label; owner/operator. Keep private serial numbers in a restricted record if necessary. |
| Explicit user authorization | Exact user approval text or durable link, approving identity, UTC timestamp, machine ID and media IDs; allowed actions, firmware changes, ports/devices, test window, stop conditions and revocation. State who operates the machine. A filled template, issue assignment or backlog automation is not hardware authorization. |
| Firmware / boot | Vendor, firmware/UEFI version and date, UEFI versus CSM setting, Secure Boot enabled/disabled and setup/user mode, boot selection method and original settings. Record authorized changes and restoration procedure. No agent key enrollment or security-setting changes. |
| CPU / topology | Vendor/model, family/model/stepping, microcode version when known, sockets, physical cores, logical processors, SMT state, firmware-enabled cores and MADT/APIC identities seen by the port. Separate enumerated, checked-in and usable cores. |
| Memory | Installed and firmware-visible RAM, usable RAM reported by the port, relevant memory-map reservations and any discrepancy. |
| Display | GPU vendor/device IDs, firmware/GOP version when exposed, connector and monitor, all enumerated GOP modes with mode number, width, height, pixel format/masks and stride; selected mode and compatibility scaling. Mark unavailable firmware details as unknown. |
| Storage | Every connected controller and drive: PCI vendor/device/class IDs and location, AHCI/NVMe/other type, firmware, drive model, capacity, sector size, partition layout and connection. Distinguish boot media, disposable test target and protected/non-test disks. |
| USB | Controller vendor/device IDs and PCI location, xHCI version, port and hub topology, port speeds and firmware legacy-USB settings. Record which controller carries boot media and each input device. |
| Input | Keyboard/mouse model, PS/2 or USB path, USB VID/PID and HID boot/report protocol, layout, hub/port, wireless receiver if any. Declare USB-only and PS/2 configurations separately. |
| Timer / interrupts | ACPI HPET presence, address and counter width, LAPIC/IOAPIC topology, selected tick source, TSC/calibration report and failure messages. |
| Audio / power | Audio controller/codec IDs, output connection and safe volume; available FADT reset/S5 information, reset path and unsupported-table messages. |
| Recovery / isolation | User confirmation that protected disks are physically disconnected or disabled, exact disposable target identity, baseline firmware/boot-order record, user recovery method and accessible power control. If isolation or identity is uncertain, stop. |

## User-operated media preparation and handover

This is a future handover protocol, not an imaging or installation instruction. It grants the agent no physical-device access, including after the user approves a machine.

1. After the accepted prerequisites integrate, select the exact reviewed compatibility commit. Create a machine-specific procedure from those accepted contracts, including literal commands or UI steps, input sequence, expected output, time limits, timer tolerance and storage test range. Review the suite for direct device access before including it. Unknown steps remain BLOCKED; do not improvise raw ATA/VGA operations or an installer.
2. Prepare only regular-file artifacts in a disposable workspace through the accepted build workflow. Record commit, clean/dirty state and patch, toolchain/build settings, compatibility profile, image/kernel/RAM-disk hashes and the required EFI directory/file layout in the manifest. Do not point tools at raw devices, physical-drive paths or the host EFI partition. This slice neither builds nor runs these artifacts.
3. Give the user the immutable artifact bundle, its SHA-256 manifest and the reviewed preparation procedure. The user identifies and labels an expendable medium, confirms its capacity and identity, accepts loss of its existing contents, and independently creates the boot medium. The agent supplies no physical-write command and does not operate imaging software. A boot medium that is also a data target needs both roles explicitly authorized.
4. The user verifies the copied artifacts against the manifest and returns the medium ID, preparation method/tool version, verification outcome and authorization record. Record the intended machine, boot port and any separate disposable storage target. USB boot does not by itself prove the kernel has a working xHCI or persistent-storage driver; firmware can load the RAM image.
5. Before boot, the user isolates protected disks, records original firmware settings and uses a one-time boot selection where available. No persistent boot entry, Secure Boot change, repartitioning or firmware update is implicit. The user performs all physical boot, input, storage, reset and recovery actions under the later authorization. The agent may analyze supplied evidence files only.

Never use the development machine's own disk as the target. Neither a RAM disk nor a successfully copied boot file proves persistent disk I/O. No host installer, firmware flashing, boot-sector tool or original `Misc/OSInstall.HC` is part of this protocol.

## Acceptance criteria and feature checklist

The four criteria preserve issue #31's acceptance requirements; the checklist supplies the per-machine observations. Every check needs a run record and evidence references.

| Criterion ID | Requirement | Required checks |
|---|---|---|
| P8-AC-01 | Name at least three distinct physical machines and authorized test media before any execution. | P8-CHK-01, P8-CHK-02 for all three |
| P8-AC-02 | Record boot, input, disk and compatibility-suite outcomes on each; investigate timer fallback only when evidence requires it. | P8-CHK-03 through P8-CHK-12 on each |
| P8-AC-03 | Publish exact supported configurations and unresolved failures. | P8-CHK-13 |
| P8-AC-04 | Publish exact validation evidence and update affected phase/implementation documents without completing unrelated work. | P8-CHK-13, P8-CHK-14 |

| Check ID | User-operated observation and passing condition | Contract / evidence |
|---|---|---|
| P8-CHK-01 | Complete machine inventory and explicit authorization; confirm three named, distinct machines and approved media before the first run. | All gates; P8-EV-001 |
| P8-CHK-02 | Match physical labels and artifact hashes to the manifest, confirm protected disks isolated, and review recovery and the exact bounded procedure. | #30; P8-EV-001, P8-EV-002 |
| P8-CHK-03 | Boot via the recorded UEFI path to the original desktop and terminal prompt; a typed arithmetic command compiles and returns its expected result. Record boot-to-prompt wall time and any warnings/faults. Firmware menus alone do not pass. | #18, #30; P8-EV-003, P8-EV-004 |
| P8-CHK-04 | Exercise the declared keyboard and mouse: text, modifiers, editing keys, terminal shortcut, pointer motion and buttons. Record each expected/observed action and missing, repeated or stuck events. | #18, #30; P8-EV-003, P8-EV-004 |
| P8-CHK-05 | Review the 640x480, 16-colour compatibility desktop, palette, integer scaling, text, cursor and redraw against reference screens in each claimed GOP configuration. No clipping, corruption or wrong colour mapping. Enumerated but untested modes remain untested. | #18; P8-EV-004 |
| P8-CHK-06 | Record the actual timer source/calibration and compare guest elapsed time/ticks with an independent wall clock over the predeclared interval and accepted tolerance; exercise sleep and continued input/redraw. No stall or unexplained drift. Missing calibration or an unset tolerance blocks a pass. | #18, #21; P8-EV-003, P8-EV-004 |
| P8-CHK-07 | Match usable cores to the accepted topology policy, then run the accepted `Demo/MultiCore/*` inventory and remote-job/tick checks. Record per-core results. AP check-in with parked cores or `mp_cnt=1` is insufficient. | #21; P8-EV-003, P8-EV-005 |
| P8-CHK-08 | On the user-operated, isolated disposable target only, use the accepted storage procedure to identify controller/drive, read a known pattern, write/flush/read back a bounded test range, then reboot and verify persistence and unaffected data outside that range. Record offsets, length, hashes and errors. Cover each claimed AHCI/NVMe path separately; no RAM-disk substitution. Missing authorization or isolation blocks the operation. | #30; P8-EV-002, P8-EV-003, P8-EV-005 |
| P8-CHK-09 | With PS/2 absent/disabled as recorded, repeat keyboard/mouse actions via the claimed xHCI USB HID path, including repeat/release and LEDs where supported by the accepted contract. Test only preauthorized ports/hubs and replug scenarios. Log transport identity; firmware keyboard emulation alone does not pass. | #30; P8-EV-003, P8-EV-004 |
| P8-CHK-10 | Play the accepted HD Audio tone and stop it at safe volume; record controller, codec, output, expected pitch/duration and capture. Verify rest/stop and no lingering playback. A PC speaker beep or host-generated PCM fixture is insufficient. | #30; P8-EV-003, P8-EV-006 |
| P8-CHK-11 | After storage is quiescent, perform the accepted reset and power-off sequences separately. Capture logged path, actual reset to firmware/boot and actual power-off, including any refusal. A manual power cut is recovery evidence, not a successful software power-off. | #30; P8-EV-003, P8-EV-004 |
| P8-CHK-12 | Run the accepted compatibility-suite manifest with per-entry outcomes, completion evidence and closing-point screens; review `Demo/Asm/*` screens against the accepted reference. No unexplained compile error, fault, throw or stall. Use the accepted exceptions only. | #18; P8-EV-003, P8-EV-004, P8-EV-005 |
| P8-CHK-13 | Publish the configuration-level outcome matrix, every failed/blocked/untested item, linked follow-ups, evidence index and human review of the exact tested revision. | All gates; P8-EV-007 |
| P8-CHK-14 | After accepted hardware evidence exists, update affected implementation/phase documents with exact supported configurations and limits. Do not tick phase 8, close #31 or imply modern-profile acceptance from this preparation. | All gates; P8-EV-007 |

The baseline [I13 clock decision](RustPort-Plan.md#10-decisions) requires a 64-bit HPET; it is not a claim of timer fallback support. If a named machine lacks a usable HPET or shows calibration/drift failure, preserve its ACPI/serial evidence, mark the affected checks failed or blocked, and open a narrowly scoped investigation. Do not add a fallback, change firmware or loosen timing limits speculatively.

The [suite baseline](OSTestSuite-Reference.md) and decision I31 distinguish completion from correct drawing and document Titanium's reference stall. Import the accepted #18 manifest/exceptions at resume time, with its revision. List every suite entry, including not-reached tests and justified one-core skips; a one-core skip does not satisfy multicore acceptance. A new hardware-specific skip, unsafe test or unexplained stall requires disposition and cannot silently count as passing. Do not execute raw-hardware demos merely because they appear in the original suite.

## Evidence records

Archive evidence outside transient run-retention directories in a durable, reviewable bundle. Paths below are a proposed hardware bundle layout, not a claim that the VM harness captures physical runs. Store originals unchanged; publish redacted copies with separate hashes where private machine identifiers need removal.

| Evidence type ID | Content and suggested path within the run bundle |
|---|---|
| P8-EV-001 | `machine.md` and `authorization.md`: full inventory, settings, machine/media identity and user approval; reference a restricted approval record if needed. |
| P8-EV-002 | `manifest.json`: tested revision/patch and artifact SHA-256 values, build settings, media handover and verification, exact procedure revision and accepted prerequisite merge SHAs. |
| P8-EV-003 | `serial/`: complete raw serial capture from before boot through completion/failure, adapter/interface and capture settings, start/end UTC, gaps or truncation, plus an indexed transcript with timestamps/line references. |
| P8-EV-004 | `photos/` or `video/`: firmware settings, boot selection, desktop/display/input and reset/power-off observations. Label timestamps and check IDs; retain suite closing-point screens beside reference IDs and reviewer observations. |
| P8-EV-005 | `results/`: per-check and per-suite-entry expected/actual results, timing/topology measurements, storage range/pattern/hash records and post-reboot comparisons. |
| P8-EV-006 | `audio/`: tone/stop recording with device, capture method and time alignment; do not infer pitch or silence from a serial success message. |
| P8-EV-007 | `run.md`, `index.json` and `summary.md`: action timeline, result matrix, evidence-instance index/hashes, failure/follow-up links, recovery result and reviewer sign-off. |

Each run record must contain:

- Machine ID, run ID, media IDs, operator, authorization reference, UTC start/end, compatibility profile, exact revision/dirty patch, artifact hashes and accepted prerequisite SHAs.
- Literal user-executed steps/commands and boot options, input actions, predeclared timeouts/tolerances, expected output, actual output and recovery sequence. Never copy VM-only monitor commands into a physical procedure.
- A row per check: check ID, criterion IDs, status, expected versus observed behavior, start/end, evidence-instance IDs and exact path plus timestamp/line/frame, failure reason, follow-up and reviewer/date. Suite entries also retain their accepted manifest ID and source path.
- An evidence index with unique instance IDs, type, machine/run ownership, file path, SHA-256, capture method/time and any missing interval. Verify that every referenced object exists and hashes match before sign-off.

If a machine has no usable serial connector/capture path, record that limit before running. Use continuous video and explicit before/after observations where sufficient. A photo of the desktop cannot prove timer calibration, usable cores, durable storage or suite completion. Checks without enough observable evidence stay BLOCKED; do not fabricate serial telemetry or mark them passed.

## Results, failure handling and rollback

Use `NOT-RUN`, `BLOCKED`, `PASS`, `FAIL` and `SKIP` consistently. NOT-RUN means no attempt; BLOCKED means a named prerequisite, authorization, procedure or evidence requirement is missing. FAIL means an attempted check missed an expected result or exceeded its predeclared timeout. SKIP requires an exact exception in the accepted manifest and a reason; it is never a synonym for PASS.

A check passes only with complete, reviewed evidence for that configuration and all its required observations. Preserve first failures even when a later run passes. One machine passes only when every mandatory check passes, with only the accepted suite exceptions; unsupported mandatory features prevent full acceptance. Three configurations on one physical machine do not satisfy the three-machine criterion.

The published summary must list each exact tested firmware/settings, CPU/RAM, GOP mode, storage controller/drive, input topology, audio route, artifact revision and per-feature status, plus evidence and unresolved follow-ups. Limit support claims to that combination. A partial boot/input success can be reported as such; an untested controller or GOP mode is not supported by inference. A phase-8 completion claim needs three authorized physical-machine passes, accepted prerequisite evidence, reviewed results and the later document updates. This PR supplies none of those passes.

On an identity mismatch, missing authorization, unexpected disk access, firmware warning, panic, hang, display loss, stuck input or failed checksum, stop the procedure. Record the last successful step, wall time, bounded timeout, complete available capture, error and machine state. Do not continue storage writes, retry automatically or modify firmware/drivers to work around it. Classify the affected checks and later dependent checks separately; not reached is not passed.

The user performs recovery: use the preapproved stop/power procedure, remove test media, restore recorded firmware/boot settings, reconnect protected disks only after the test environment is stopped, and verify normal boot. Do not restore or rewrite any host partition through the agent. Preserve failed media/evidence where safe; the user alone may recreate a disposable medium or target. If normal boot fails, record an incident and stop for user-directed recovery. A forced power cut, changed settings or rebuilt medium requires a new run ID and renewed authorization if outside the prior scope.

After triage, file or link a focused failure report with the machine/run/check IDs, exact revision, expected/actual result, evidence, recovery outcome and smallest safe reproduction proposal. Retesting waits for an accepted fix, the necessary authorization and a new bounded procedure; retain both outcomes. The coordinator owns integration, reviews and eventual phase status. Current disposition: dependency-wait on #21, #30, #18 and explicit hardware/media authorization.
