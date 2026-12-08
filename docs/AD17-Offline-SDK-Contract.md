# AD17 offline SDK: observable contract preparation

## Status and authority

This is requirement and fixture design for [issue #62](https://github.com/AMisljenovic/templeos-rs/issues/62), stable key `AMisljenovic/templeos-rs:roadmap-2026-12:AD17-offline`. It prepares only the offline SDK slice of AD17. No SDK, toolchain, build tool, guest program, harness or fixture exists or is claimed. Every fixture below is **unrun**, and every bound is **proposed and unmeasured**. This preparation does not complete AD17, its prerequisite [#61 AD17-bootstrap](https://github.com/AMisljenovic/templeos-rs/issues/61), or any other issue.

The accepted scope comes from AD17 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md), the execution contract in #62, and decisions D10 to D14 in [RustPort-Plan.md](RustPort-Plan.md). D13 allows explicitly labelled remote builds first and requires local application compilation at a later gate; this contract describes that later gate. The inspected base is `main` at `55045b2`.

The application language, executable format, ABI, compiler, linker and runtime are **not selected**. [AD5-Application-Feasibility.md](AD5-Application-Feasibility.md) and [AD5-Prototype.md](AD5-Prototype.md) are preparation evidence for #36, not a selection. This document therefore names SDK parts by role only. It freezes no file layout, manifest syntax, command name, flag, path or wire format. Names such as "manifest", "verify step" or "sample" are test vocabulary.

In this document, **required** means an outcome already required by the issue criteria or the accepted plan. **Proposed** means a candidate rule, bound or fixture that needs acceptance by the integration owner and evidence from an implementation.

## Acceptance criteria traceability

These labels trace the issue's criteria. They are not new acceptance decisions.

| ID | Issue #62 acceptance criterion |
|---|---|
| SDK-AC1 | Ship pinned runtime libraries, build tools and dependencies for the sample. |
| SDK-AC2 | Disconnect the build host and edit, compile, link, test and launch locally. |
| SDK-AC3 | Label remote builds as an explicit alternative; record evidence that no host compilation occurred. |
| SDK-AC4 | Record exact validation evidence and update affected implementation and phase documents without marking unrelated work complete. |

## Dependency checkpoint

Implementation, integrated validation and completion of #62 wait for accepted, merged outcomes of the issues below. All were open when inspected on 2026-12-08. Issue closure alone would not establish an accepted interface; recheck merged outcomes on the actual implementation base.

| Issue | What this contract needs from it | Requirements that wait |
|---|---|---|
| [#36 AD5](https://github.com/AMisljenovic/templeos-rs/issues/36) stack selection | Language, toolchain version, executable format, ABI versioning rule, dependency policy, and the recorded native-compiler route | All; every role below gets a concrete part only after selection |
| [#61 AD17-bootstrap](https://github.com/AMisljenovic/templeos-rs/issues/61) | Compiler, linker and runtime running as guest programs; approved dependencies; required OS services; exact guest commands for a minimal application | SDK-R1 to SDK-R12 |
| [#40 AD7-loader](https://github.com/AMisljenovic/templeos-rs/issues/40) | Validation and loading of the selected executable format; rejection of malformed images and unsupported ABI versions | SDK-R7, SDK-R9, SDK-F4 |
| [#41 AD7-services](https://github.com/AMisljenovic/templeos-rs/issues/41) | Standard streams, exit status, file services and source-linked diagnostics | SDK-R7 to SDK-R9 |
| [#42 AD8-storage](https://github.com/AMisljenovic/templeos-rs/issues/42) | Writable, durable filesystem with crash recovery and a defined out-of-space error | SDK-R2, SDK-R6, SDK-F3, SDK-F8 |

Related, not blocking this slice: [#37 AD6-profile](https://github.com/AMisljenovic/templeos-rs/issues/37) for containment of a crashing compiler (SDK-F4), [#57 AD14-build](https://github.com/AMisljenovic/templeos-rs/issues/57) for the remote-build adapter (SDK-R11), [#53 AD13-device](https://github.com/AMisljenovic/templeos-rs/issues/53) for the network device that SDK-F5 removes, [#47 AD10-text](https://github.com/AMisljenovic/templeos-rs/issues/47) for the editor used in the loop, and [#63 AD18](https://github.com/AMisljenovic/templeos-rs/issues/63), which consumes the reproducibility record of SDK-R10.

This preparation consumes no unpublished contract of those issues. The current kernel has a volatile RAM disk (`kernel/src/ramdisk.rs`), so nothing built in the guest survives power-off today.

## SDK contents by role

Required (SDK-AC1, AD17 plan text): the SDK holds everything needed to build, test and launch the sample application in the guest with no other input. The parts below are roles. AD5 and #61 decide which concrete files fill them, and a role may be empty when the selected stack does not need it (for example, a language without headers).

| ID | Role | Requirement |
|---|---|---|
| SDK-P1 | Compiler and linker | The guest programs delivered by #61, at the pinned version recorded in the manifest |
| SDK-P2 | Build driver | Whatever turns the sample's sources into its executable and runs its tests, as a guest program or script; no host step |
| SDK-P3 | Runtime libraries | Everything the sample links against or loads, pinned |
| SDK-P4 | Interface declarations | Headers, module interfaces or equivalent for the OS application interface of #41, at the ABI version the loader accepts |
| SDK-P5 | Pinned dependencies | Every third-party library the sample uses, as source or prebuilt, each approved under the existing dependency rule (decision 2 of `CLAUDE.md`) |
| SDK-P6 | Sample application | The sample's sources, its tests and its build description |
| SDK-P7 | Documentation | How to create, build, test, run and debug the sample in the guest, readable in the guest |
| SDK-P8 | Manifest | For each part: role, version, content hash, size and licence identifier; plus the SDK's own version and the ABI version it targets |
| SDK-P9 | Licence texts | The full licence and notice text of every component in SDK-P1 to SDK-P6 |

## Observable requirements

| ID | Traces to | Requirement | Kind |
|---|---|---|---|
| SDK-R1 | SDK-AC1 | Every part in SDK-P1 to SDK-P6 is named in the manifest with a fixed version and a content hash. No build step resolves "latest" or a version range. | required |
| SDK-R2 | SDK-AC1 | A verify step checks each manifest entry against the installed files and reports the first missing or mismatched part by manifest name. A build refuses to start while verify fails. | proposed |
| SDK-R3 | SDK-AC2 | Creating a project from the sample, editing it, building, testing, running and debugging use only files in the SDK and the project. No step opens a network connection, reads a host share, or calls the build host. | required |
| SDK-R4 | SDK-AC2 | The offline guarantee is proven, not assumed: the recorded run shows that the VM had no network device and no host-shared directory, and the guest log shows no attempted network access (see "Offline proof"). | required |
| SDK-R5 | SDK-AC2 | The edit-build-run loop completes in one guest session: edit a source line, rebuild, run the tests, launch the sample and see the edit's effect on screen and in the serial evidence. | required |
| SDK-R6 | SDK-AC2 | A build writes its output to a staging location and replaces the previous output only after compile, link and tests succeed. A failed build leaves the previous output and all sources unchanged. | proposed |
| SDK-R7 | SDK-AC2 | A compile or link error reports file, line and, where the tool knows it, column, in a stable text form the editor can open at that position. The build's exit status is nonzero. | proposed |
| SDK-R8 | SDK-AC2 | A fault in the launched sample is reported with an address that the build's map or debug information resolves to a function and source line, as `target/kernel.map` does for the kernel today. | proposed |
| SDK-R9 | SDK-AC2 | Debugging the sample needs only guest tools: at least a symbolized fault report (SDK-R8); breakpoints or stepping only if #41 or a later issue provides them. | proposed |
| SDK-R10 | SDK-AC1, SDK-AC4 | Each guest build records its reproducibility evidence: SDK version and manifest hash, toolchain identity, source hashes, build command and options, output hash. Two clean builds of the same inputs produce the same output hash, or the record names each difference and its cause (for example an embedded time). | proposed |
| SDK-R11 | SDK-AC3 | A remote build runs only when the user selects it explicitly, is labelled remote in every record and on screen, and is never a silent fallback when a local build fails or the network is absent. | required |
| SDK-R12 | SDK-AC3 | The evidence that no host compilation occurred covers the sample's executable: it is produced in the guest, its hash first appears in the guest's build record, and the host's build directories hold no file with that hash before the guest run. | proposed |
| SDK-R13 | SDK-AC1 | The licence inventory (see below) is complete before the SDK is shipped, and the SDK carries the texts it requires. | required |

### Local edit-build-run-debug loop

The loop of SDK-R5, as test steps. The commands are whatever #61 and the selected stack define; this list fixes only what each step must show.

1. Verify the SDK (SDK-R2): success, with the SDK version and manifest hash logged.
2. Create a project from the sample: sources and build description appear in the workspace; nothing is fetched.
3. Build: compile, link and test succeed; the build record of SDK-R10 is written.
4. Launch: the sample reaches its first screen and logs its source revision and interface version, as the AD5 prototype requires.
5. Edit one visible string and rebuild: only the edited source and its dependents rebuild if the build driver supports that; the record shows the new source hash.
6. Launch again: the new string appears.
7. Introduce a compile error: the build fails with the location of SDK-R7; opening the location in the editor shows the faulty line; the previous executable still launches (SDK-R6).
8. Introduce a deliberate fault (null dereference) and launch: the fault report resolves to the source line (SDK-R8); the desktop and the editor keep running once AD6/AD7 containment exists.

### Offline proof

Required by SDK-R4 and SDK-R12. The proof consists of recorded evidence from one run, kept under `target/runs/<id>/` like every boot today:

- The QEMU command line in `run.json` contains no network device and states that explicitly (for example `-nic none`), and no host-shared directory. `run_kernel.py` passes no network option today, so the default NIC policy of the chosen machine type applies and is **unchecked**; the offline run must not rely on it.
- The guest's event log, in the format AD2 settles ([AD2-Guest-Events.md](AD2-Guest-Events.md)), records the network stack's state as absent and counts zero attempted network operations during the run. Until a network stack exists, the absence of a device is the proof.
- Hashes of the SDK image and the source tree at boot, and of the sample's executable after the build, are recorded. The executable is read back from the guest's disk image after shutdown and its hash compared.
- The host's build output directories are listed with hashes before the run, so SDK-R12 can show the executable did not exist on the host.

## Bounds

All proposed, none measured. They are placeholders for AD5 and #61 to replace with measured values. A bound that a correct implementation exceeds is re-proposed with its measurement; it is never loosened only to make a slow emulation path pass.

| ID | Bound | Proposed value | Measured under |
|---|---|---|---|
| SDK-B1 | Installed SDK size, all parts | at most 256 MiB | not measured |
| SDK-B2 | Free space a clean sample build needs beyond the SDK | at most 64 MiB | not measured |
| SDK-B3 | Guest memory for a clean sample build | the build succeeds in a VM with 1 GiB of RAM | not measured |
| SDK-B4 | Clean build of the sample, compile through tests | at most 120 s under `-accel whpx` | not measured |
| SDK-B5 | Rebuild after a one-line edit | at most 30 s under `-accel whpx` | not measured |
| SDK-B6 | SDK verify step | at most 30 s under `-accel whpx` | not measured |
| SDK-B7 | Launch of the built sample to its first screen | at most 5 s under `-accel whpx` | not measured |

## Licence inventory

Required by SDK-R13 before any SDK is shipped. For every component in SDK-P1 to SDK-P6 the inventory records:

- name, exact version and the origin it was taken from (repository and revision, or release archive and its hash);
- SPDX licence identifier, or the full text where no identifier fits, and any exceptions (for example a runtime-library exception);
- whether the SDK ships source, binaries or both, and any obligation that follows (offering source, keeping notices, stating changes);
- the approval reference under the dependency rule of decision 2, for each third-party component;
- local changes made for the guest port, with their licence.

A component with an unknown licence, or an obligation the SDK cannot meet offline (for example source available only by download), blocks shipping. The inventory is checked against the manifest: every manifest entry has an inventory row and every row a manifest entry.

## Failure fixtures

All **unrun**. Each states the injected failure and the expected outcome. "Unchanged" means the files' hashes match those recorded before the step.

| ID | Fixture | Expected outcome |
|---|---|---|
| SDK-F1 | Missing SDK part: delete one runtime library or interface declaration named in the manifest | Verify fails and names the part by manifest name; build refuses to start with a nonzero status; no output written; sources unchanged |
| SDK-F2 | Corrupt SDK part: flip one byte in a manifest-listed file | Verify reports a hash mismatch for that file; build refuses to start; nothing in the SDK is repaired or replaced silently |
| SDK-F3 | Out of space: fill the volume until less than SDK-B2 remains, then build | Build fails with an out-of-space diagnostic and a nonzero status; previous output unchanged (SDK-R6); staging files removed or reported; filesystem consistent after reboot (#42) |
| SDK-F4 | Compiler crash: a source that makes the compiler fault, or an injected fault in the compiler process | Build reports the compiler's failure and its fault address; the desktop, editor and previous output stay intact once AD6/AD7 containment exists; until then, the run records where it stopped |
| SDK-F5 | Network absent: boot with no network device (Offline proof) and run the whole loop | The loop succeeds with the same output hash as a run with a network device present but unused; zero network attempts logged |
| SDK-F6 | Remote build requested while the network is absent | An explicit error naming the missing network; no local build substituted silently; no remote label on any local output |
| SDK-F7 | Host contamination: place a prebuilt executable with the sample's name in the project before the build | The build ignores or replaces it from source; the build record's output hash comes from the guest build; SDK-R12 evidence still holds |
| SDK-F8 | Power-off during the output replacement step | After reboot, either the previous or the new complete output is present, never a partial one (#42) |
| SDK-F9 | Unsupported ABI version: the manifest targets an ABI version the loader rejects | Verify or launch reports the version mismatch; the loader refuses the image (#40); nothing runs |

## Future execution and evidence

Once the dependencies above are merged, the implementation records in #62 and in this document: the exact guest commands for each loop step, the run ids under `target/runs/`, the measured bounds replacing SDK-B1 to SDK-B7, the outcome of each fixture, the licence inventory, and the build records of SDK-R10. It then ticks AD17's offline part in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) and the implementation plan, and nothing else.

## Validation of this document and limits

- Read: `CLAUDE.md`, issue #62 and the acceptance criteria of #61, AD5, AD7, AD17 and AD18 in `Agent-Desktop-Plan.md`, decisions D10 to D14, `AD5-Application-Feasibility.md`, `AD5-Prototype.md`, and the network options of `tools/scripts/run_kernel.py`.
- Not done: no build, no boot, no VM or QEMU run, no download, no measurement. No code, Cargo, kernel or shared-plan file changed.
- Checked: identifiers are unique, links resolve to files in this tree or to issues, the file is LF without trailing whitespace (`git diff --check`).
