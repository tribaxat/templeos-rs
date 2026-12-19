# AD20: the product scenario

The merged scripted results satisfy [AD20 #65](https://github.com/AMisljenovic/templeos-rs/issues/65) in QEMU. [PR #584](https://github.com/AMisljenovic/templeos-rs/pull/584) delivered the [installed release session](#installed-release-session) for #543. [PR #612](https://github.com/AMisljenovic/templeos-rs/pull/612) recorded [release stability](#release-stability-at-b9464fee) at `b9464fee`. [PR #617](https://github.com/AMisljenovic/templeos-rs/pull/617) recorded the [two-service switch](#two-remote-services) at `1d78242f`. Each result applies to its tested revision. No live model run is required for closure.

The scenario joins the parts of phases 9 to 12 on one machine: the modern profile, the desktop, the guest agent with its panel ([AD15-Agent.md](AD15-Agent.md)), the local build ([AD17-Build.md](AD17-Build.md)), packages and the previous version ([AD18-Packages.md](AD18-Packages.md)), the system update's rollback ([AD19-Update.md](AD19-Update.md)) and the repair of a faulting application (AD25, D26).

## Preview qualification

The readiness report reads these row names. Only scripted release evidence counts toward AD20 acceptance. The other rows provide context.

| Evidence | Merged result |
|---|---|
| Fixture regression | Passed on `0ffb677e` with the debug HTTPS network case and the `Run.TXT` fixture supervisor. See [Evidence](#evidence). |
| Release qualification | Scripted acceptance complete. The [installed Session](#installed-release-session) passed [Q4](#release-stability-at-b9464fee) at `b9464fee` with five isolated passes per stage and three fresh chains. [X3](#two-remote-services) passed separately at `1d78242f`. |
| Live bridge (Claude) | Outside AD20 acceptance. [PR #542](https://github.com/AMisljenovic/templeos-rs/pull/542) records a [historical debug fixture run](#real-model) at `5ac318eb` with `claude-opus-5-5`. |
| Live bridge (Codex) | Outside AD20 acceptance. No live run is required. |

## Installed Eve preview (#641)

The [preview runner](../tools/scripts/test_eve_preview.py) joins the [D29 checkpoints](Agent-Desktop-Plan.md#eve-developer-preview-1) on one QEMU installation. Run the [commands](Commands.md#focused-checks) with the extracted tree and the pinned AD17 compiler. The release medium boots alone first. The live installer gets a blank 512 MiB NVMe disk. After installation the selector boots the NVMe disk without the release medium. Provisioning boots use the test ESP only to write input files on that disk. No stage restores or copies an installed image.

The stock, scripted and desktop boots use different payloads. The stock release lacks the scripted model's network and trust configuration. After both installed choices, the runner writes the [#543 release session](#installed-release-session) into slot A, with the test CA and panel trace. Only the model profile goes in `Agent.CFG`. The harness starts no build service. The guest gets the read-only SDK as namespace 2. The final desktop uses the distribution packages plus the existing GUI27 Spin and GUI36 Probe fixtures. These boots have no NIC. The slot transitions preserve drive C.

The distribution proof builds on [media](https://github.com/AMisljenovic/templeos-rs/pull/557), [live selection](https://github.com/AMisljenovic/templeos-rs/pull/560), [live Eve](https://github.com/AMisljenovic/templeos-rs/pull/609), [installation](https://github.com/AMisljenovic/templeos-rs/pull/629) and [one-boot selection](https://github.com/AMisljenovic/templeos-rs/pull/593). The scripted workflow uses [#584](https://github.com/AMisljenovic/templeos-rs/pull/584) and its [release stability checks](#release-stability-at-b9464fee).

The desktop follows D27 through [prompt](https://github.com/AMisljenovic/templeos-rs/pull/558), [directories](https://github.com/AMisljenovic/templeos-rs/pull/610), [completion and history](https://github.com/AMisljenovic/templeos-rs/pull/653), [built-ins](https://github.com/AMisljenovic/templeos-rs/pull/654) and [colour and draft recall](https://github.com/AMisljenovic/templeos-rs/pull/660). It uses [Files](https://github.com/AMisljenovic/templeos-rs/pull/688), [registered open](https://github.com/AMisljenovic/templeos-rs/pull/677), [Time Zone](https://github.com/AMisljenovic/templeos-rs/pull/679) with the [settings store](https://github.com/AMisljenovic/templeos-rs/pull/666), [Logs](https://github.com/AMisljenovic/templeos-rs/pull/640) and [Task Manager](https://github.com/AMisljenovic/templeos-rs/pull/684). Other Settings pages and physical hardware are outside this run.

### Final release gate on 15–16 December 2026

All 22 QEMU boots and three slot transitions passed without retries on the reviewed commit `9031ad28c1ae955f9c81ecdb7599a7afc499b896`, based on `9f986f2829c8c09b19e5cc07ba245f73489559a0`. Every source diff was empty. The [live bridge changes](https://github.com/AMisljenovic/templeos-rs/pull/690) affected only docstrings in the imported AD15 and AD20 test helpers. No live bridge ran.

The local logs in `target/final-9031ad28/` include `times.log` with UTC start and end times. All four commands exited zero. The SDK check took 0.68 seconds, the release build 141.06 seconds, the default preview gate 1,036.70 seconds and the documentation check 0.52 seconds. The rebuilt medium reproduced the previous digest. The build emitted two existing unreachable-code warnings in the terminal app.

The local `target/preview/chain.json` has SHA-256 `2f3a2f5f68b3bf4aaa13175db5895d2be8044449a6c4ad3c214e3611ad28bd31`. It binds each run below to `target/runs/<id>/run.json`, `serial.log`, `source.diff` and its required artifacts. The 512 MiB file had device ID `11997298975166669163` and file ID `2251799815527293`. The initially blank disk hashed to `9acca8e8c22201155389f65abbf6bc9723edc7384ead80503839f49dcc56d767`. From installer readback through both detached profile boots it remained `04ab8d3ed5ba53d09eca64432801a156506d54cf77e6147ac4e8b4b1fcd861ce`. The final digest was `08c154ada891fa887fc86b4eec5124c7f03f71b56b2b3758970e85b8e0e6f9a9`.

| Input | SHA-256 |
|---|---|
| Release GPT medium | `deb34819738b93c673e3b3193da1ca2645a35aa05da4260cc899ff10e09f2d5b` |
| Stock selector | `249c652a31762cb27023219fcaf6d244dc7295a12a9e5929d346d6a97a77849b` |
| Stock kernel | `a17bbdeb701838c4f2a1ef0af13459efa0dcfb7a4bdd90df1f2c30b7d7a6e010` |
| Stock slot A image | `d9fb2ba5cbe3772671911bafba75063810167514dcc5358bab12b965181462fa` |
| AD17 image | `8f2c79bb5c057de5260a9a2ae54d97f00e0be16687d0e18d51c980d8163921e6` |
| Network release kernel | `a28dd29225abb8824a16702530001a1bc08685440d2fd17b0c63fe0d7f74b08d` |
| Scripted slot A image | `2440ad71b577eaf9d8904ff5315f7a7128d28c8e1907a9a056f4d64f905a7caf` |
| Missing-Session trial B | `a7375d4f2bdf1d967aba218bff194954ecfaebe1bce612f4eae18b195060507b` |
| Desktop slot A image | `ccdb4a18585a71e1e1460c6d821172981b4e1bfd35d20596341dbf811999e5b2` |

QEMU used WHPX, host CPU, 2,048 MiB RAM, OVMF, 1280×800 and NVMe serial `prod0`. The snapshot IDE medium was the only boot disk until installation. Installed choices used NVMe boot index 0. Only the scripted boots added virtio-net on `pc-i440fx-11.1` with user networking. The TLS fixture served `fixture-model` at `tls.test:63216` through `10.0.2.2`. The harness compared the model-only profile on disk, rejected RBuild and checked local build transcripts. The guest export of Find matched all 146,262 bytes of the independent export, SHA-256 `3e7279c05c9e1d2b5dc21a82cbe943275ab0b3964efcf86a193a52fafbe0ae60`.

| Stage and capture | Run directory | Serial SHA-256 prefix |
|---|---|---|
| [stock-live-adam](screenshots/2026-12-15-234901-preview-stock-live-adam.png) | `20261215-234831-9940-0` | `e9d9baee0b8e9b6f` |
| [stock-live-eve](screenshots/2026-12-15-234936-preview-stock-live-eve.png) | `20261215-234904-9940-0` | `041a6df248e28bcf` |
| [stock-install](screenshots/2026-12-15-235010-preview-stock-install.png) | `20261215-234940-9940-0` | `795e978c3dbafe4f` |
| [stock-default](screenshots/2026-12-15-235033-preview-stock-default.png) | `20261215-235013-9940-0` | `527e639592ba946d` |
| [stock-alternate](screenshots/2026-12-15-235056-preview-stock-alternate.png) | `20261215-235037-9940-0` | `9aee1c80afc38f3d` |
| seed | `20261215-235100-9940-0` | `8db141505c3b68e9` |
| refusal | `20261215-235149-9940-0` | `dc10a3ccba29e03b` |
| [create](screenshots/2026-12-15-235346-preview-created.png) | `20261215-235240-9940-0` | `5155b767a9c44e93` |
| reboot | `20261215-235401-9940-0` | `28739dcbe70d880b` |
| update-1 | `20261215-235525-9940-0` | `4c766a9d9c023255` |
| update-2 | `20261215-235549-9940-0` | `85837e420b7f6646` |
| [fault](screenshots/2026-12-15-235745-preview-repaired.png) | `20261215-235612-9940-0` | `5047e8bb01221a84` |
| offline | `20261215-235753-9940-0` | `d1e0b42879de6004` |
| colour | `20261215-235907-9940-0` | `facd00a8e0a55694` |
| [terminal](screenshots/2026-12-16-000100-preview-terminal.png) | `20261216-000000-9940-0` | `1ea62707a41bc7ae` |
| [history](screenshots/2026-12-16-000132-preview-history.png) | `20261216-000107-9940-0` | `8620441df7e2257e` |
| [edit](screenshots/2026-12-16-000213-preview-edit.png) | `20261216-000139-9940-0` | `841c5dcc1a8591f6` |
| [settings](screenshots/2026-12-16-000253-preview-settings.png) | `20261216-000220-9940-0` | `3ab08879ecc994c6` |
| [logs](screenshots/2026-12-16-000332-preview-logs.png) | `20261216-000259-9940-0` | `7fcd636b0f15f36c` |
| [tasks](screenshots/2026-12-16-000422-preview-tasks.png) | `20261216-000339-9940-0` | `5bfee0c120fd428a` |
| [reopen](screenshots/2026-12-16-000501-preview-reopen.png) | `20261216-000429-9940-0` | `e799a44b1343d51a` |
| [read-settings](screenshots/2026-12-16-000535-preview-read-settings.png) | `20261216-000507-9940-0` | `5f1a819a4861ec98` |

Find 2 failed its test. Restoring version 1 restored the source and the search succeeded. The journal records the signed slot B payload write separately from arming the trial. The boot record advanced from sequence 3 with two tries to 4 with one and 5 with none. Both trials halted without Session. Slot A recovered at sequence 6. The fault stage retained 16 host TLS fixture events and 16 independent guest exchanges. App 1 faulted with vector 14 and the repaired App 2 returned 49. When the model dropped the connection, Find still launched manually. The resumed panel built and tested Find 3 and launched it successfully.

The desktop payload took sequence 7. The terminal completed a command and a filename under `/A/src`, cleared output, listed processes, denied `kill 1`, restored the colour command draft and recalled `echo persisted` after reboot. [Files](screenshots/2026-12-16-000208-preview-edit-files.png) opened 13 source bytes. Edit saved `//fn main() {}` plus LF. Settings refused +15:00 and saved +05:30. Logs filtered the Probe fault. Task Manager cancelled once and then ended [hung Spin](screenshots/2026-12-16-000416-preview-hung.png). [Files reopened the project](screenshots/2026-12-16-000458-preview-reopen-files.png) and a separate boot read 330 minutes. Extraction after both confirmed all 15 source bytes and the two LF-terminated settings lines `settings=1` and `utc_offset_minutes=330`.

### Continuity and limits

One writer holds the checkout lock. An atomic journal records a pending operation before any boot or slot change. Resume accepts only a committed prefix on the same clean revision, with unchanged inputs, evidence, file identity and disk bytes. An interrupted operation leaves its pending record and diagnostics. Keep that directory and repeat on a fresh installation. A completed run can be checked after rebase with its independently recorded SHA-256. That option cannot resume a partial chain.

The harness trusts the local host. It checks file identity and bytes on one open handle before launch and after return. It checks again between the slot write and boot record update. Another process with host write access could ignore the lock and modify the same file during QEMU execution, or swap and restore a path between checks. The journal cannot attribute such writes or defend against a host that replaces the verifier.

The final run used exclusive allocation of the run directory before preparation and repeated input checks at launch, slot handoff and stage acceptance. The installer report must match the GPT layout, ESP files, slot A stamp and payloads, empty slot B, initial boot record, RedSea volume and clear journal. A disposable fixture replayed the archived installer handoff with an intact input set, a mismatched release digest and a stale capture. Separate host controls changed the medium and SDK bytes and removed individual report lines. Resume coverage at `seed` and `update-1` used committed and pending host checkpoints. The 22-boot run proceeded without intentional interruptions.

The host verifier also checks the entire provisioning ESP for `seed` and `colour`. Only the boot kernel, selector, RAM image, test script and their parent directories are allowed. New runs compare their identities and file hashes at launch, return and commit. Replay confirms the retained membership and hashes. It cannot reconstruct earlier file identities. The installer report must place the RedSea root immediately after the boot sector and bitmap. For the 241,631-sector data partition starting at 790528, this requires 59 bitmap sectors and root block 790588.

The earlier focused run at `510e62c17de171dd466f428415281cb9b50f3182` is preserved under `target/preview-510e62c1/` with manifest SHA-256 `f380aee5ff0b2b6fe35fe434a7a74dc0ed48b7ee2ce7c136e6183d777b82874f`.

The original diagnostic run is archived under `target/preview-8c775c96/` with manifest SHA-256 `2b33f8270ebb410dffdcc75e0800292088d4138564436acd8ebe5db0c96e3131`. Its fault-stage server list was lost after the old checker misread quoted SDK documentation. The guest transcript remains diagnostic evidence only. The new run started from a separate blank image and needed no retries.

## Installed release session

[Issue #543](https://github.com/AMisljenovic/templeos-rs/issues/543) uses `test_ad20_release.py` with the [installed desktop](AD15-Agent.md#installed-desktop-i120). The preparation boots create the disk and store the scripted service profile and test credential. The selector then loads the release kernel with `KERNEL_NVME=qemu KERNEL_NET=qemu` and the normal session overlay. The scripted run supplies a test CA to Agent and enables panel transcript logging. The normal image uses the production roots and keeps the conversation out of the supervisor log. Neither image contains a test supervisor or needs `Run.TXT`.

A separate disconnect test ends the session while a question is pending. On the fresh disk the Agent button provisions the four applications. The run refuses one request and cancels another. The model writes the search data and source in a newly seeded project. The user exports the guest package for independent byte comparison, reboots, installs a failing change and uses `previous Find` to restore the application and source. A signed trial image missing Session fails twice. After rollback, the panel builds the disposable App from the AD25 sample, the desktop launches it, and the model repairs it from the fault log. Finally the model connection drops, Find still launches and a new panel continues the task.

Session remains alive after a panel closes. The checks compare free frames, file and channel counts, handles, queued messages and window resources at idle. The monitor quits QEMU after the last action. Each stage records its run ID and serial digest under `target/ad20release/`. The test checks the kernel and image digests in the actual slot. A resumed stage reuses the preceding disk, binaries and model port.

The WHPX run at `ad90db1c` passed all 27 release boots on 2026-12-12. The [creation screen](screenshots/2026-12-12-230031-x4-ad20release-created.png) shows Find after its local build, install, test and launch. Its 142,379-byte export matched the host package byte for byte (SHA-256 `53a9b26bfedfe8a27fbe91772898de60b2252ffba9451d1656535b8d5fba708d`). The [repair screen](screenshots/2026-12-12-231303-x4-ad20release-repaired.png) shows the recovered App. The debug fixture passed separately. These runs cover X4.

The release selector boots from the installed disk's own EFI partition. The test verifies the selector and profile on that partition and saves each run manifest with the serial log. A retained disk keeps its older Agent while the image runtime refuses a launch outside the selected workspace. A separate image without the product panel launches the installed Agent and AgentPanel as ordinary applications. Two process samples two seconds apart found Session blocked, with one additional millisecond of charged CPU time.

Separate copies start with the same staged Find 2 build. Refusal, cancellation, a late confirmation, a mismatch between the approved and staged records, expiry at journal publication and a supervisor restart leave Find 1, its source revision, history and staged files unchanged. An on-time approval installs Find 2. Export to the existing Find 1 package fails and preserves the original bytes.

A separately compiled test kernel advances the final clock sample after mapping. The rejected launch publishes no child or handles and releases the staged resources. On a separate disk copy, the same test kernel fails the first home write after the journal header flush. The panel reports recovery pending. The normal kernel replays 519 blocks, starts Find and reproduces the successful installation and checkpoint hashes. The ordinary installed panel and the current packaged Agent also completed a launch on the non-product image.

The interruption boot cuts power after the first two product packages. The next boot installs only wasi and build and checks every existing package and workspace file plus the settings against their prior hashes. A 120-file workspace exceeded the 4 KiB listing buffer and reopened successfully. The ordinary installed panel accepted project input and closed on Ctrl+Q. The launcher also started Find while the trusted panel had a workspace open. Each Agent launch needed a separate key. Refusal, Ctrl+C and an expired prompt each left the target unstarted.

## Release stability at b9464fee

On 12–13 December 2026, all 25 isolated stage attempts and three consecutive fresh chains passed on WHPX at `b9464fee968134710bc3f22ddc3494a803843b5f`. There were no retries. The [AD1 run ledger](evidence/AD20-Q4-b9464fee.json) lists 60 boots across 48 steps, including preparation. It records the raw disk hashes, run IDs, manifest and serial hashes, toolchain, QEMU arguments and service outcomes. Each run recorded six untracked local skill directories. The tracked diff was empty throughout.

| Fixed input | SHA-256 |
|---|---|
| Installed selector | `a24a870b006542b4103c90349123aa5d3d65f8deb4a80c87a3f1e53e7929c6fc` |
| Release kernel | `85787734e7506dfabd5bc893c350552011a109f11c58c271aad91bdba80e5448` |
| System image | `515dfb84a1afd1d763c645a4901e9ca1e8624135faa516158abdd610b48e004d` |
| Read-only AD17 SDK | `f618410aeee4c70a3775125c65586f77f856db7033b3dcc43225f3dda3be52ac` |
| Trial image without Session | `25e70a8c433392a2db7eb3b80d879a960f70a6b77b12bd7024b322c2aa5a4208` |

A local driver used the pinned [release test](../tools/scripts/test_ad20_release.py)'s desktop keys, scripted server, boot checks, stage judgments and export comparison. It built the system image once and reused the same signed trial. It restored and verified a fresh copy of the recorded input before each attempt, flushed it before boot and saved the resulting disk separately. The isolated create input came from the first-use refusal and cancellation check. Each subsequent group used the fifth successful output of the preceding stage. The separate X4 variant tests above were excluded from the streaks.

| Stage | Isolated passes | Observed result |
|---|---:|---|
| Create | 5/5 | Find 1 built locally, installed after confirmation, passed its test, searched the workspace, read the matching source and launched. The user exported the package. |
| Reboot | 5/5 | Find 2 failed its test. Restoring Find 1 and source revision 1 recovered the match. |
| Update | 5/5 | Both trial boots halted at the missing session in each attempt. The pair counted once. |
| Fault | 5/5 | The selector returned to A. The agent diagnosed App's page fault, rebuilt App 2 locally and verified the square of 7 was 49. |
| Offline | 5/5 | A dropped reply stopped the task. Find still launched. Continuing built and launched Find 3. |

Each full chain started with a new blank 512 MiB disk, two installation boots and a first-use session. Each then ran all five stages using its own preceding output. All eight create exports matched the host byte for byte at 142,379 bytes, SHA-256 `53a9b26bfedfe8a27fbe91772898de60b2252ffba9451d1656535b8d5fba708d`. See [Find after creation](screenshots/2026-12-12-235205-ad20-q4-created.png) and [App after repair](screenshots/2026-12-13-004946-ad20-q4-repaired.png).

| Chain | First install run | Last offline run | Result |
|---|---|---|---|
| 1 | `20261213-002522-39856-0` | `20261213-003234-39856-0` | Pass |
| 2 | `20261213-003353-39856-0` | `20261213-004114-39856-0` | Pass |
| 3 | `20261213-004233-39856-0` | `20261213-004953-39856-0` | Pass |

**Coverage.** Q1 used the installed selector, release networking and X4 Session without a debug network case or fixture supervisor. Q2 used only the scripted TLS model with the test CA and transcript logging. It served 344 replies and deliberately dropped eight. Q3 retained each predecessor and checked the booted slot against the pinned images. The [agent](../tools/apps/agent.rs) closes both model handles when the exchange returns, before dispatching a build. These runs exercised local builds without a build host, so they do not establish a switch between two remote services. No live inference ran during qualification. The [separate X3 run](#two-remote-services) covers that switch.

## Debug fixture machine

One 512 MiB NVMe disk, installed by `NVMeInstall` with compatibility boots, as for every modern test; its credential and `Agent.CFG` are written by a second compatibility boot. `Agent.CFG` holds only a model line: there is no build line, and no build service runs on the host. Slot A then gets the network kernel (`KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https`) and one RAM disk image, written with `check_install.py write-slot` under an unsigned manifest of version `installed`, as the installer makes it. Every boot of the scenario starts in the AD19 boot selector, which verifies and starts a slot; nothing boots the kernel from the host's own volume. The SDK image is NVMe namespace 2 (drive `L`), the display 1280x800 at scale 1, and the host types through the QEMU monitor after the line it needs.

The image's `Run.TXT` starts the supervisor fixture `tools/fixtures/ad20/sup.rs` for every boot. The stage is the file `C:/Modern/Files/Stage.TXT`, absent on a fresh drive; the supervisor writes the next stage there when its own ends. So the scenario's progress lives on drive C, like the user's projects, and a rollback of the system slot returns the same supervisor.

The model is `model_server.py` with a scripted reply per request, chosen by the user's latest prompt. The scripted model tests the orchestration, not a model's ability.

## Stages

Each stage runs on the disk the stage before left. After a stage passes, its disk is saved as `target/ad20/after-<stage>.img`, and `--from <stage>` reruns the chain from that stage on its predecessor's disk (Q3 in [Hard-Work-Decomposition.md](Hard-Work-Decomposition.md)).

| Stage | Steps | Oracle |
|---|---|---|
| `create` | The supervisor installs `Agent`, `AgentPanel`, `wasi` and `build` and makes the workspace `Find` (the SDK and `notes.txt`). The user opens the panel on `Find` and asks for a file-search application. The model lists the workspace, writes `main.rs` (the panel shows the diff), builds `Find 1` in the guest, asks for the install (the user answers `y`), tests it, runs `Find needle`, opens `main.rs` with `read`, launches `Find` and claims completion. The user closes the panel and starts `Find` from the launcher. The supervisor exports `Find` as `C:/Modern/Files/Find.XFILE` | Results 1 to 8 succeed; the build is `location local` with the SDK drive's toolchain; `notes.txt:2: the needle is here` in the run's output; the `read` result holds the line of `main.rs` that calls `find(b"needle", &mut out);`, one of the two lines of `main.rs` the run matched; `work done`; the launcher's `Find` prints its usage and exits 0. On the host, `app_export.py export` of the same disk gives the guest's package byte for byte, with the members `App.TXT`, `App.ELF`, `Build.REC`, `src/main.rs` and `src/tos.rs` |
| `reboot` | A new boot. The launcher starts `Find` again. The panel resumes `Find`'s record (`8 invocations, 9 exchanges`), and the user asks for a deliberately failing change: match only at the start of a line. The model reads and patches `main.rs`, builds `Find 2`, which installs (`y`), and its test fails; the model reads the test's diagnostics and stops, asking to return to the last working version. The user does that: `app_previous` returns `Find 1`, and `restore` returns the workspace to that version's revision (the checkpoint its install made) | Test 13 `failed`, diagnostics 14 shows `main.rs:<line>:16: error: find missed notes.txt:2` at the changed line, `work waiting`; then `sup previous Find 1 revision Some(1) restore 0`, the restored `main.rs` without the change, and `Find needle` running confined in the workspace finds `notes.txt:2` again |
| `update` | A bad system update. The host writes a signed candidate whose kernel halts at boot (`KERNEL_UPDATE_FAULT=halt`) into slot B as the trial with two tries, the state an activation leaves (`test_ad19_update.py` covers staging and activation in the guest). Two boots | Both boots start slot B as a trial and halt at the fault point; the supervisor never runs |
| `fault` | The third boot: the selector rolls back to slot A. The supervisor logs the boot slots, installs AD25's `broken.rs` (built on the host) as `App` from the workspace `Fix` and runs it: it faults. The user asks the panel on `Fix` what went wrong; the model runs `test_ad25_repair.py`'s script: `log App`, `source App`, `doc`, `procs`, `read`, a patch, `build App 2`, install (`y`), `test`, `run App probe`, `launch` | `select: starting slot A`; `sup slots booted 0 active 0 trial 255 confirmed 1 failed 1 reason 2`, and the host reads the same record; `App` ends with the page fault (-114) before the agent runs; the log tool shows its fault record; results 1 to 11 succeed, `App 2` installs and prints `the square of 7 is 49`; `work done`. Drive C kept `Find` and its record across the rollback |
| `offline` | The panel resumes `Find`; the user asks for a small change. The model server cuts the first reply: the model fails. The user closes the panel and starts `Find` from the launcher, which works. A new panel session resumes the record, and `continue` runs the change: read, patch, `build Find 3`, install (`y`), test, launch | `work incomplete model error Disconnected; manual use is unaffected`; the launcher's `Find` exits 0; then results 15 to 20 succeed and `work done`; `Find 3` installed |

Every boot but the two halting ones also needs the kernel's counts equal at its start and end with no file, handle, channel or queued byte left, every process ended, nothing halted or faulted outside the expected `App` fault, and the fixture credential nowhere in the serial log. No line may name a remote build location or the build adapter: all builds are the guest's own, without a build host.

## Evidence

On 2026-12-12, on `0ffb677e` (this change, based on main `f11781f1`, with a clean worktree), `py -I tools/scripts/test_ad20_product.py` passed under `-accel whpx -cpu host` with cached builds, after the install's two compatibility boots. An earlier run on `df3171dd`, before the rebase and the review's fixes, passed with the same application bytes and the same package:

| Stage | Run directory | Seconds | Recorded |
|---|---|---|---|
| `create` | `20261212-055311-33744-0` | 72 | `Find 1` built locally, 114,576 bytes; `Find.XFILE` 142,070 bytes, SHA-256 `6f6a6886…44bf1`, equal to the host's export |
| `reboot` | `20261212-055423-33744-0` | 71 | `Find 2` built (113,112 bytes) and installed; test 13 failed with `main.rs:25:16: error: find missed notes.txt:2`; `Find 1` and revision 1 back, the needle found again |
| `update` | `20261212-055536-33744-0`, `20261212-055544-33744-0` | 8 each | Slot B started as a trial and halted at `update: fault point halt, halting`, twice |
| `fault` | `20261212-055552-33744-0` | 66 | Rolled back to A: record sequence 6, active 0, failed 1 (B), reason 2, both slots verifying; `App` faulted (-114); `App 2` built (80,640 bytes), installed, tested and launched |
| `offline` | `20261212-055658-33744-0` | 75 | `work incomplete model error Disconnected`; the launcher's `Find` ran; after `continue`, `Find 3` built (114,600 bytes), installed, tested and launched, `work done` |

The image identities of that run: SDK image `c23f7387…1fff75`, slot kernel `K.efi` `6ea43465…d46b07`, slot image `Slot.IMG` `0e40526d…58c3ab6c`, the halting candidate's kernel `8b50d97c…eb0cd2b`.

An earlier run of the same chain found that `Find` searched its own `App.ELF` and printed binary bytes as a match; the application the model writes now skips a file that holds a NUL, as the agent's `search` does. The run writes `target/ad20/evidence.txt` with the source revision, the SHA-256 of the SDK image, both kernels, the slot image, the halting candidate's manifest and every guest image, each stage's run directory under `target/runs/` and serial log `target/ad20/<stage>.log`, and the screen dumps. The key screens are in [screenshots/](screenshots/README.md) as `2026-12-12-HHMMSS-ad20-*.png`: the diff of `create`, its end, the failed update with its diagnostic, the repaired fault, the model down and the continued task, for example [the failed update](screenshots/2026-12-12-054927-ad20-reboot-failed.png).

## Stability

The earlier debug runs did not establish isolation. On 2026-12-12 the full scripted chain passed three consecutive times under `-accel whpx -cpu host` across two revisions. Each stage inherited its predecessor's disk. The table lists the run directories under `target/runs/`.

| Pass | Revision | `create` | `reboot` | `update` (two boots) | `fault` | `offline` |
|---|---|---|---|---|---|---|
| 1 | `5ac318eb` | `20261212-095212-35396-0` | `20261212-095327-35396-0` | `20261212-095455-35396-0`, `20261212-095503-35396-0` | `20261212-095511-35396-0` | `20261212-095617-35396-0` |
| 2 | `563adcaa` | `20261212-101107-29188-0` | `20261212-101221-29188-0` | `20261212-101332-29188-0`, `20261212-101339-29188-0` | `20261212-101347-29188-0` | `20261212-101452-29188-0` |
| 3 | `563adcaa` | `20261212-101711-11520-0` | `20261212-101824-11520-0` | `20261212-101936-11520-0`, `20261212-101943-11520-0` | `20261212-101951-11520-0` | `20261212-102058-11520-0` |

All three passes exported the same `Find.XFILE`: 142,266 bytes, SHA-256 `6c038435…dc966053`.

The separate WHPX regression at `25b407cc` also passed the full scripted chain with the same export. Its runs under `target/runs/` on 2026-12-12 were `20261212-104636-11628-0` (create), `20261212-104749-11628-0` (reboot), `20261212-104901-11628-0` and `20261212-104908-11628-0` (update), `20261212-104915-11628-0` (fault) and `20261212-105022-11628-0` (offline). The [screenshots index](screenshots/README.md) lists the six screens under that revision.

## Two remote services

Run `py -I tools/scripts/test_ad20_release.py x3` after the SDK preflight. This separate scenario uses the installed release selector and Session with opt-in QEMU networking. A setup boot puts the AD15 RBuild adapter and fixture profiles on drive C. The SDK volume stays detached so the agent selects RBuild. Both TLS clients use test roots. The scripted model and builder listen on distinct loopback ports.

`Down` checks that the guest names the selected model and exact reserved port before reporting a transport failure. After QEMU exits, every model and builder listener has five seconds in total to acknowledge an empty TCP backlog. Both fixtures must then show zero accepts and zero protocol events. A control queues a connection before the listener starts and checks that the accept counts before acknowledgment. Two more controls connect without sending bytes and check that each fixture counts the accept before TLS starts.

`Control` uses only the model. `Refused` checks that an untrusted builder certificate leaves no job, `App.ELF` or `App.TXT` and that the model gets another turn.

`Switch` selects the trusted builder and requires a signed, verified build and a return to the model in the same boot. The harness checks the guest transcript against both servers, pins the 2,184-byte fixture ELF by SHA-256 and compares both staged files on drive C byte for byte with the single successful job. It keeps the file sizes and hashes, slot hashes, run IDs and serial logs under `target/ad20x3/`. It neither installs the remote artifact nor runs live inference. Q4 evidence remains specific to `b9464fee`.

The four boots at `1d78242fcedaf676c3f86104520926da5760ca95` used the same installed disk. The kernel SHA-256 was `8ec830448e708a7d9a627bb25976c9fba84e8261b4d1183521c69b8c50d9676a` and the slot image SHA-256 was `1ab3e348a3cc42eeef6710d205ce736ba4a50ab13dd8c33f93aebad612bb4438`.

| Case | Run under `target/runs/` | Observation |
|---|---|---|
| Down | `20261213-100124-30776-0` | The model at `tls.test:61040` failed in transport. All 20 listeners acknowledged. Both accept counts and both event counts were zero. |
| Control | `20261213-100335-30776-0` | The model served one exchange. The builder logged no events. |
| Refused | `20261213-100412-30776-0` | The builder saw only a failed handshake. Neither output was staged. The model served the third exchange. |
| Switch | `20261213-100511-30776-0` | The builder served one job. Both staged files matched its outputs, and the model served the third exchange. |

The staged ELF had SHA-256 `14f282e4e680efa96e67e42584cb3f2c8cc31764ad8095c94b4937881f988d25`. The 48-byte manifest had SHA-256 `1accd2f375fc88a5e998775e771b20179a175ccc9a29d63a43db5335d6132e41`.

## Direct providers without host services (#627)

AD34.6 repeats the loop on a fresh installed release image with the SDK volume and live direct inference: `test_ad20_release.py live` ([commands](Commands.md#distributions-and-the-host-sdk)). No host bridge, model fixture, provider proxy or build service runs. The harness refuses to start while this project's bridges, fixtures or builders run, and fails a stage when a new TCP listener appears. QEMU networking is ordinary user-mode networking. The check that every exchange reached the provider is post-hoc, from the host the agent announces before each request. The image keeps the production Agent and Mozilla roots. Only AgentPanel is built with `session_trace`, so the harness can wait on its lines. The key is typed into Ctrl+K from memory, never written to a run record, and every output is scanned for it after each stage.

Revision `2f4a6f5b` ran create and fault on 19 December 2026; the resumed run at `b02f0ebf` ran repair and offline from the disk saved after fault. Anthropic used `claude-sonnet-5-5`. The requests sent no thinking parameter, so the model ran at its default effort. OpenAI used `gpt-4.1-mini` through the Responses adapter, which sends no reasoning parameter. Every build ran locally on the SDK volume.

| Stage | Provider | Exchanges | Outcome |
|---|---|---|---|
| create | Anthropic | 18 | Judged ok: built, tested, installed and launched; Find printed `notes.txt:1: the needle is here` |
| fault | Anthropic | 3 | Judged ok: main.rs changed to match at line starts and built; nothing installed or launched |
| repair (first attempt) | Anthropic | 6 | Stopped by the spend estimate after diagnosis, patch, build, install and test; not judged |
| repair (resumed) | Anthropic | 7 | Judged ok: diagnosed, patched, rebuilt, tested, installed and relaunched; the needle line again |
| offline | Anthropic | 4 | Observed, not judged: the edit survived the cut, the task ended `work incomplete model error Transport("deadline")`, the explicit `continue` retried and `Find offline` printed `notes.txt:2: offline check` once; no host fallback; the harness stopped at the estimated 5 USD before the closing reply was judged |
| reboot | Anthropic | 0 | Not run live. Only the unbilled rehearsal (`live dry`) shows that a reboot reopens the workspace locked without restoring the credential |
| ping | OpenAI | 1 | Judged ok: one exchange to `api.openai.com:443` with `gpt-4.1-mini`; the reply was `pong` |

The spend ledger records estimated worst cases, because TLS hides each reply's usage: every exchange counts its full `tokens 4096` output and the transcript it repeats. Anthropic was estimated at 4.79 USD after a floor of 1.00 USD set on the user's instruction, when the provider console showed no charge for the first 4.41 USD of estimate. OpenAI was estimated at 0.01 USD. The provider consoles hold the billed amounts. Every key scan was clean. The deterministic rehearsal and its resume (`live dry`, `live dry --resume repair`) pass without billing.

## Real model

This historical debug fixture result is outside AD20 acceptance. At `5ac318eb`, the Claude subscription bridge handled the `create` stage for the request “Create an application Find that searches the files of this workspace for a text.” The harness confirmed installation once, checked the local build and package export, and launched Find from the desktop. The last bridge change at that revision was `067e9887`.

The smoke requires one new run directory for the harness process. Its manifest must identify that run, match the serial transcript's SHA-256 and record completed keys with no timeout or failed stage. The smoke decodes the same bytes with the bounded guest event decoder. It checks schema 1, every counter and the full event sequence in order. Schema, counters and event versions must be integers. A decoder error or exhausted budget fails the run.

The runner enables `isa-debug-exit`. The kernel writes zero to that device, which gives QEMU exit status 1. The smoke requires that mode and status together with a final `termination.halt` diagnostic in both the decoded event record and the serial log after all processes have ended. Listener cleanup covers startup failures as well as failures during setup and boot.

The live result below belongs to `5ac318eb`. The revised harness validates the model name before setup, invalidates its temporary key before stopping the listener and propagates setup and boot failures. `py -I tools/scripts/test_ad20_bridge.py` checks these changes with host-only stand-ins. No further live run was made.

| Run | Date | Revision | Model | Outcome | Run directory, screens |
|---|---|---|---|---|---|
| 1 | 2026-12-12 | `5ac318eb` | `claude-opus-5-5` | Passed. 12 exchanges, all `served`, and 11 tools, all `success`: `list`, `doc doc/SDK.TXT`, `doc doc/Calls.TXT`, two searches of `tos.rs`, a read of it, `patch main.rs new`, `build Find 1` (local), `install` (`y`), `test Find` (8 tests pass), `run Find pub fn read`. Then `work done`. The launcher's `Find` without arguments exited 2, the usage error the model's application documents. The package `Find.XFILE` of 183,333 bytes, SHA-256 `f82fb064…1942376`, equals the host's export | `20261212-095855-31216-0`; [confirm](screenshots/2026-12-12-100103-ad20-real-run1-confirm.png), [done](screenshots/2026-12-12-100117-ad20-real-run1-done.png) |

The model's own steps differ from the script in three ways. It read the context pack and `tos.rs` before it wrote `main.rs`. It searched with its own application (`run`) instead of launching it from the panel. It did not open a matching source line, which the request did not ask for. The bridge credential was not in the serial log. The kernel's counts were equal at the start and the end.

While the harness was written, a NVMe serial number holding the readiness word (`ad20`) made `run_kernel.py` type the keys at boot: before the first guest event it counts the word in the plain text. The disk's serial is `prod0` for that reason.

## Limits

* The scripted model gives the same replies each run and exercises orchestration, the kernel and the tools. [PR #542](https://github.com/AMisljenovic/templeos-rs/pull/542) records the separate live create-stage result. Only `create` ran with the real model. The [AD15 ladder](AD15-Agent.md) also exercised create, build, install, test and launch on 2026-12-11.
* The original debug regression retains `Run.TXT` and `KERNEL_NET_CASE=https`. The installed release runs use the scripted TLS model. Q4 exercises local builds without a build host. X3 separately tests the remote builder with the SDK detached.
* In the debug regression only, the supervisor fixture creates workspaces and performs recovery. The release scenario drives the desktop commands for both actions.
* The bad system candidate is written into slot B by the host. Its staging, signature check and activation in the guest are `test_ad19_update.py`'s. As AD19 designs it, the candidate's signature is checked only by the supervisor before staging, never at boot: the selector verifies the slot's digests, not its signature.
* The keys reach the desk through QEMU's PS/2 keyboard. The installed machine of P7 uses USB input, which `test_gui41_usb.py` tests on the desk.
