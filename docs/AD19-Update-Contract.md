# AD19 recoverable system update contract (preparation)

This is the independent preparation slice of [issue #64](https://github.com/AMisljenovic/templeos-rs/issues/64), following AD19 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). It states the observable behaviour that staging, verifying, activating, booting, rolling back and recovering a modern-profile system update must show, and the QEMU image-file fixtures that will test it. It does not complete AD19, select a mechanism, or claim that any of the behaviour exists. Every requirement, bound and fixture below is unexecuted.

## Status and authority

- The baseline is `origin/main` at `3425bb1`. The plan task is AD19 in phase 12; decisions D10 to D14 of [RustPort-Plan.md](RustPort-Plan.md#10-decisions) put recovery in the modern profile and keep the compatibility profile separate.
- Issue #64 names three prerequisites whose acceptance PRs must merge before implementation: P7-install ([#29](https://github.com/AMisljenovic/templeos-rs/issues/29)), AD12-editor ([#52](https://github.com/AMisljenovic/templeos-rs/issues/52)) and AD16-policy ([#58](https://github.com/AMisljenovic/templeos-rs/issues/58)). AD8 storage and installation ([#110](https://github.com/AMisljenovic/templeos-rs/pull/110), [#121](https://github.com/AMisljenovic/templeos-rs/pull/121)) and AD18 packaging ([#63](https://github.com/AMisljenovic/templeos-rs/issues/63)) also feed this contract.
- The open preparation PRs [#117](https://github.com/AMisljenovic/templeos-rs/pull/117) (P7-install fixture), [#112](https://github.com/AMisljenovic/templeos-rs/pull/112) (AD16 policy core), [#123](https://github.com/AMisljenovic/templeos-rs/pull/123) (AD12 editor), [#110](https://github.com/AMisljenovic/templeos-rs/pull/110) (AD8 durability design) and [#121](https://github.com/AMisljenovic/templeos-rs/pull/121) (AD8 install contract) are unmerged proposals. They are cited where they touch this contract; none of their interfaces is adopted here.
- Shared plans, decision tables and command catalogues are not edited by this slice. AD19 stays unchecked.

## What exists today

| Area | Current behaviour | Consequence for AD19 |
|---|---|---|
| Firmware load | [boot.rs](../kernel/src/boot.rs) `load` (line 145) and `collect_and_exit` (line 169) read `Test.HC` and `TempleOS.IMG` from the volume of the loaded image with read-only file access, then exit boot services. The executable is the firmware's default `EFI/BOOT/BOOTX64.EFI` on that volume. | One fixed pair of boot artefacts, no slot choice, no boot-selection record, no firmware variable writes. |
| Running system | [ramdisk.rs](../kernel/src/ramdisk.rs) `init` (line 45) mounts the loaded image as a RAM drive. Decision I32 records that run-time writes are lost at power-off and reboot. | There is no durable place to stage, select or confirm anything, and no project data survives a reboot. |
| Host runs | AD1's [run_kernel.py](../tools/scripts/run_kernel.py) copies kernel, image and firmware variables into `target/runs/<id>/`, records hashes in `run.json`, replays a run after checking them (`replay_inputs`, line 243) and prunes to `TOS_RUNS_KEEP`. [AD4-Recovery.md](AD4-Recovery.md) proves host-side recovery of the last good run. | Host recovery is a development tool, not a guest update path. Pruning can remove a last-good run, so a fixture baseline must be kept outside the pruned set. |
| Proposals | #117 proposes a GPT image with an ESP and a separate data partition, and whole-image preservation as its rollback policy. #110 proposes a journaled RedSea data volume with old-or-new whole-file save. #121 proposes staged app installation with explicit recovery-needed states. #112 proposes `authorize_system` that allows `Install` and `BootActivate` only for a user-origin request. | AD19 consumes their accepted outcomes. If they change, the mapping in "Open dependencies" changes, not the observable requirements. |

## Terms

- **System image**: the complete set of replaceable boot artefacts of the modern profile for one version: kernel executable, system payload, desktop and bundled tools. Its identity is a version label plus a digest over its declared contents.
- **Slot**: a storage location that holds one system image. The number and placement of slots is open (dependency AD19-D01).
- **Active image**: the image that the boot selection names for a normal boot.
- **Known-good image**: an image that completed a confirmed boot (AD19-R07) and is retained for rollback.
- **Candidate**: a staged image that passed verification and is not yet confirmed.
- **Boot selection**: the persistent state that decides which image the next boot loads, including whether that boot is a trial. Its mechanism is open (AD19-D04).
- **Recovery entry**: a separately selectable boot path that loads neither the modern desktop nor the agent (AD19-R10).
- **User data**: projects, workspaces, checkpoints, installed applications and their data, settings and credentials. It is never part of a system image.
- **Cut point**: a moment in the update sequence where power can be lost; listed in "Interrupted updates".

## Acceptance criteria

These restate the issue's criteria as checkable outcomes. Each names the fixtures that close it.

| ID | Outcome | Closed by |
|---|---|---|
| AD19-A01 | A known-good image and a recovery entry remain bootable without the modern desktop, the agent, networking or a build host. | F11, F12, F13, F17 |
| AD19-A02 | A candidate is staged and verified, optionally validated in a disposable VM, activated as a separate step, and confirmed by a successful boot before the previous known-good image is retired. | F01, F02, F15, F16 |
| AD19-A03 | Bad manifests, failed builds, nonbooting candidates and interrupted writes are recovered from without losing project data. | F03 to F10, F14, F18 |
| AD19-A04 | The rollback limits in "What rollback restores" are documented in the product and match observed behaviour. | F09, F14, F19 |
| AD19-A05 | Each fixture run records exact validation evidence: source revision, image digests, firmware and variable-store hashes, QEMU arguments, cut point, serial log and the final boot-selection state. | All fixtures |

## Requirements

Each ID is a behaviour the implementation must show. None is enforced today.

### Staging and verification

| ID | Requirement |
|---|---|
| AD19-R01 | **Separate staging.** A candidate is written only to a slot that is neither the active image, the known-good image nor the recovery entry. Staging never writes user data, the boot selection or the recovery entry. A staging failure leaves the previous boot selection and images byte-identical. |
| AD19-R02 | **Manifest.** Every candidate has a manifest that lists each artefact with its path, size and digest, the image version, the ABI or compatibility identifiers required by AD18 and AD5, and the build provenance (source revision, toolchain identity, local or remote build). The manifest is size-bounded and parsed before any artefact is read. Malformed, truncated, oversized, duplicated or contradictory manifests are rejected with a named reason. Unknown fields are rejected until an explicit policy exists. |
| AD19-R03 | **Integrity.** Every staged artefact is read back after staging and its size and digest are compared with the manifest. A missing, extra, truncated or changed artefact rejects the candidate. Verification reads the staged bytes, not a cached copy of the source. |
| AD19-R04 | **Authenticity.** A candidate is activated only when its manifest is bound to a trusted origin: a signature from a trusted key, or a local build that the user confirmed, or another scheme chosen under AD19-D05. The scheme, key storage and trust roots are not selected here. An unauthenticated candidate is refused, never activated with a warning. A remote build output stays untrusted input, as AD14 requires. |
| AD19-R05 | **Authority.** Staging may be requested by a tool; activation, manual rollback and retirement require a user-origin confirmation for that request alone, as AD16 requires ("Separate ordinary edits from system installation and boot-image activation"). The confirmation names the candidate's version and digest. |

### Activation and confirmation

| ID | Requirement |
|---|---|
| AD19-R06 | **Atomic switch.** Activation changes the boot selection in one step that is observed after any interruption as either the old selection or the new trial selection, never a mixture, an empty selection, or a selection naming a partly written slot. Activation verifies the candidate again (AD19-R03) immediately before the switch, so a slot changed after verification is refused. |
| AD19-R07 | **Trial boot and confirmation.** The first boot of a candidate is a trial. It becomes confirmed only after a defined health check passes on that boot: the kernel reaches the modern-profile ready point, the system payload mounts, user data mounts without recovery errors, and the desktop shell reports ready. The check must not depend on the agent, a model, the network or a build host. Confirmation is a separate persistent write made after the check. |
| AD19-R08 | **Automatic rollback.** If a trial boot does not confirm within the attempt limit (AD19-B01) or the deadline (AD19-B02), for any reason including a hang, a fault, a reset loop or a failed check, the next boot loads the known-good image without user action. The candidate is then marked failed and is not tried again automatically. The boot after rollback reports the failed version and the reason that was recorded, or reports that no reason was recorded. |
| AD19-R09 | **Retirement.** The previous known-good image is retired only after the candidate is confirmed, and only by a separate step. Until retirement, manual rollback to it remains possible. At least one known-good image exists at every cut point. A failed or interrupted retirement leaves either the old image intact or the slot free, never a slot that the boot selection could load. |

### Recovery

| ID | Requirement |
|---|---|
| AD19-R10 | **Independent recovery entry.** A recovery entry is selectable from the firmware boot menu or an equivalent pre-OS path that works when the active and known-good images both fail. It shares no writable state with system images except the boot selection, and loads neither the modern desktop nor the agent. Ordinary system updates never write it. |
| AD19-R11 | **Recovery functions.** The recovery entry can: list slots with version, digest, verification state and confirmation state; verify any slot against its manifest; select a verified known-good image for the next boot; mark a candidate failed; and mount user data read-only and copy it to a separate medium. It does not edit, migrate or delete user data. |
| AD19-R12 | **Manual rollback.** From the running system or the recovery entry, the user can select any retained, verified image that was confirmed before. Manual rollback uses the same atomic switch (AD19-R06) and the same trial and confirmation rules (AD19-R07, AD19-R08). Selecting an older version than the active one requires an explicit confirmation that names both versions; whether a minimum version is enforced is open (AD19-D05). |
| AD19-R13 | **Recovery entry updates.** Replacing the recovery entry is a separate operation from system updates. The previous recovery entry stays bootable until the new one has passed its own verification and trial boot. If the chosen layout cannot keep two recovery copies, the implementation documents the unprotected window and refuses the operation by default. |
| AD19-R14 | **Compatibility profile.** The compatibility boot profile is not part of a modern system image. Modern updates and rollbacks do not change it, and it stays bootable at every cut point. |

### User data and failure reporting

| ID | Requirement |
|---|---|
| AD19-R15 | **Data separation.** User data lives on storage that no system image, staging step, switch, rollback or retirement writes. A fixture compares a user-data sentinel byte for byte before and after every scenario. |
| AD19-R16 | **No irreversible migration during trial.** A candidate does not convert user data to a format the known-good image cannot read until it is confirmed. A later migration declares itself in the manifest, keeps the pre-migration copy or a reversible form until the user retires the previous image, and is listed as a rollback limit when neither is possible. |
| AD19-R17 | **Failed builds.** A build that fails, is cancelled, or produces an incomplete artefact set never becomes a candidate: there is no manifest, or the manifest fails AD19-R02 or AD19-R03. A failed build's partial output is not staged over an existing slot. |
| AD19-R18 | **Space and concurrency.** Staging checks free space before it writes and refuses with a named reason when the candidate does not fit beside the active, known-good and recovery images. One update operation runs at a time; a second request is refused while one is staged, activated or in trial. |
| AD19-R19 | **Statuses.** Every update operation ends in one reported status: rejected, staged, activated (trial pending), confirmed, rolled back automatically, rolled back manually, retired, or recovery-needed. Each status names the version, digest, step and reason. A timeout or a missing error is never reported as success. These labels are not a wire format. |
| AD19-R20 | **Evidence after reboot.** The boot selection state, the trial result and the last update status survive power loss and are readable from the running system and from the recovery entry. |

## What rollback restores

Rollback returns the boot artefacts of a retained known-good image. It does not restore user data, installed applications or their data (AD18 owns application rollback), settings changed after the switch, credentials, firmware variables other than the boot selection, or any effect outside the machine. It cannot repair a damaged storage device, a damaged user-data filesystem or damaged firmware. When AD19-R16 permitted a migration, rollback to an image older than the migration restores only what the migration kept. The product text that states these limits is part of AD19-A04.

## Interrupted updates

Power can be lost at any cut point. The expected state at the next power-on follows. "Old" is the known-good image that was active before the update.

| Cut | Step that was in progress | Next boot loads | Expected state |
|---|---|---|---|
| C0 | Manifest received, nothing written | Old | No change. |
| C1 | Writing artefacts to the staging slot | Old | Staging slot holds an incomplete candidate; it is not selectable. The next update attempt discards or overwrites it. |
| C2 | Reading back and verifying the staged slot | Old | Candidate is unverified; it is not selectable until verification is repeated. |
| C3 | Writing the candidate's verified mark | Old | Candidate is verified or unverified; either way the boot selection is unchanged. |
| C4 | Writing the boot selection (the switch) | Old, or candidate as trial | Exactly one of the two, per AD19-R06. |
| C5 | First trial boot, before the health check passes | Old | Automatic rollback per AD19-R08; candidate marked failed. |
| C6 | Writing the confirmation | Candidate as trial, or candidate confirmed | Unconfirmed: one more trial within AD19-B01, or rollback when the limit is used. Confirmed: normal boot of the candidate. |
| C7 | Retiring the previous image | Candidate (confirmed) | Old image intact or its slot free, per AD19-R09; never selectable while partly erased. |
| C8 | Writing the recovery entry (AD19-R13 only) | Active image | Previous recovery entry still bootable. |

User data is byte-identical after every cut. A cut whose recovery the chosen storage mechanism cannot guarantee is reported as recovery-needed and the recovery entry is reachable; it is never reported as success.

## Proposed bounds

Every bound is proposed and unmeasured. Each must be measured on the reference QEMU configuration under `-accel whpx` and recorded before acceptance; a TCG run does not set or loosen one.

| ID | Bound | Proposed value |
|---|---|---|
| AD19-B01 | Automatic trial boots of one candidate before rollback | 1 |
| AD19-B02 | Time from kernel entry to confirmation on a trial boot before it counts as failed | 120 seconds |
| AD19-B03 | Known-good images retained at every cut point | at least 1 |
| AD19-B04 | Manifest size | 64 KiB |
| AD19-B05 | Artefacts per manifest | 256 |
| AD19-B06 | Persistent writes that make up the switch | 1 record update |
| AD19-B07 | Recovery entry from power-on to its prompt | 60 seconds |
| AD19-B08 | Free space required to stage | candidate size, plus the active, known-good and recovery images, plus 5 percent |

## Failure fixtures

All fixtures run in QEMU against image files and a private copy of the OVMF variable store. None writes a physical disk, a host partition or the host's EFI partition. Every fixture starts from a preserved baseline that the run retention cannot prune: a disk image holding a confirmed known-good image, the recovery entry, the compatibility profile and a user-data sentinel (a project with fixed bytes, including an empty file and a name with spaces). The oracle is the boot-selection state, slot digests and the sentinel read by host tools from the image after QEMU stops, plus the boot that follows; a guest status message alone is not an oracle.

Power loss is simulated by stopping QEMU at a cut point. Locating the cut needs a guest event (AD2) or a development-profile injection hook; neither exists yet. Torn writes at the cut are injected by a host tool that edits the stopped image file, within the device assumptions of AD19-D02.

| ID | Scenario | Expected outcome |
|---|---|---|
| AD19-F01 | Valid candidate, staged, verified, activated, trial boot passes the health check | Candidate confirmed; old image still bootable by manual rollback; sentinel unchanged. |
| AD19-F02 | F01, then retirement | Old slot freed; candidate is the only known-good image; recovery entry and compatibility profile still boot. |
| AD19-F03 | Bad manifests: malformed, truncated, over AD19-B04 or AD19-B05, duplicate path, digest mismatch, missing artefact, extra artefact, unsupported ABI | Rejected before activation with the named reason; boot selection and slots unchanged. |
| AD19-F04 | Unauthenticated candidate: untrusted origin, signature or provenance check fails (scheme per AD19-D05) | Rejected; no activation prompt is offered. |
| AD19-F05 | Failed build: compiler error, cancelled build, partial output directory | No candidate created; existing slots unchanged. |
| AD19-F06 | Candidate kernel halts or faults before the ready point | Next boot loads old automatically; candidate marked failed; reason recorded. |
| AD19-F07 | Candidate hangs after the ready point and misses AD19-B02 | As F06. |
| AD19-F08 | Candidate resets in a loop | Rollback after AD19-B01 trial boots; no further automatic trial. |
| AD19-F09 | Candidate boots but its user-data mount or desktop check fails | Rollback; user data unchanged and readable by old. |
| AD19-F10 | Staged slot modified between verification and activation | Activation refused by the second verification. |
| AD19-F11 | Active image damaged after confirmation | Boot falls back to a known-good image or the recovery entry; recovery verifies slots and selects a good one. |
| AD19-F12 | Active and known-good images both damaged | Recovery entry boots, lists the damage, copies the user data to a second image file read-only. |
| AD19-F13 | Recovery entry booted with the modern desktop and agent artefacts removed from every slot | Recovery reaches its prompt within AD19-B07 and performs every AD19-R11 function. |
| AD19-F14 | Power loss at each cut C0 to C8, with and without a torn block at the write in progress | The row of "Interrupted updates" holds; sentinel unchanged. |
| AD19-F15 | Candidate validated in a disposable VM copy before activation, then the copy discarded | Validation result recorded with the copy's digests; the real image is untouched until activation. |
| AD19-F16 | Activation or rollback requested by a non-user origin | Refused per AD19-R05; no switch. |
| AD19-F17 | Compatibility profile booted after F01, F06 and F14 | Boots to the original desktop. |
| AD19-F18 | Staging with insufficient space, and a second update during trial | Both refused with named reasons; first update unaffected. |
| AD19-F19 | Manual rollback to an older confirmed image, then forward again | Each step uses the trial rules; sentinel unchanged; rollback limits shown to the user. |
| AD19-F20 | Boot-selection record corrupted (bad checksum or unknown slot) | Boot loads a verified known-good image or the recovery entry, reports recovery-needed, never an unverified slot. |

## Open dependencies

These choices are not made here. Each is recorded by its owning task before AD19 implementation.

| ID | Open choice | Owner | What AD19 needs from it |
|---|---|---|---|
| AD19-D01 | Partition and slot layout: count and placement of system slots, recovery entry, compatibility profile and user data | P7-install (#29, proposal #117) and AD8 | Room for active, known-good, candidate and recovery images beside separate user data (AD19-B08). |
| AD19-D02 | Filesystem and device durability: write ordering, flush, torn-write model, atomic update primitive | AD8 (#42, proposal #110) and phase 7 storage | A primitive that makes AD19-R06, AD19-R09 and AD19-R20 hold at every cut, or an explicit recovery-needed state where it cannot. |
| AD19-D03 | Manifest format and artefact identity | AD18 and AD5 | Fields of AD19-R02 and a digest algorithm. |
| AD19-D04 | Boot manager and selection mechanism: firmware boot options and variables, a loader of our own, a record on the ESP, or a combination; how trial counting survives a reset | AD19 with P7-install | AD19-R06 to AD19-R08 and AD19-R10, under OVMF first and on supported hardware later (AD21). |
| AD19-D05 | Signing and trust: algorithm, key storage, trust roots, local-build trust, minimum-version policy | AD13 and AD14 dependency process; AD16 | AD19-R04 and AD19-R12. No cryptography is invented in-house (AD13). |
| AD19-D06 | Health check signals and the cut-point events | AD2, AD11 and AD12 | A ready point that AD19-R07 can observe and fixture cut points for F14. |
| AD19-D07 | Authority for activation | AD16 (#58, proposal #112) | User-origin confirmation for AD19-R05. |

## Validation of this preparation

This slice changes only this document. It was checked for LF line endings, `git diff --check`, unique IDs and resolving relative links. No code, image builder, QEMU or reference boot, Rust build or measurement was run; all fixtures and bounds are unexecuted. Implementation, integrated validation and the closing of #64 wait for the prerequisites above.
