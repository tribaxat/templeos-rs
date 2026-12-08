# G8 exclusive integration follow-up, 2026-12-08

Follow-up to [issue #13](https://github.com/AMisljenovic/templeos-rs/issues/13) and the [dated baseline](G8-Baseline-Results.md), published in evidence-only [PR #153](https://github.com/AMisljenovic/templeos-rs/pull/153). **The full unchanged `test_kernel.py` integration gate passed all 15 scenarios.** The requested 15-entry post-PCIRep supplement was interrupted at MemBIOSRep on an explicit coordinator scope revision; it contributes no new completed entry. G8 and phase 5 remain incomplete.

## Source, isolation and gate

This bundle used Codex `gpt-6-astra`, medium reasoning, in the retained worktree `C:/Users/AIITACO/.t3/worktrees/TempleOS/backlog-g8-baseline-pre-a1766202cff7866a`. Runtime head is **`75ecd652c8291645b37bddace463b399d6a4833d`**. The branch was rebased onto that merged main; the diff from publication base `8bee0e3` contains only PR153 documentation/evidence. Relative to the earlier runtime `ec8b3f9`, the only Rust addition remains a `#[cfg(test)]` keyboard test; other additions are docs/probes and `test_debugkey.py`. Production runtime and the suite/integration harness are unchanged. The later `b6f9bdc` merge was not rebased into or used by this bundle.

The coordinator granted both VM lanes exclusively after #16 Bundle T passed and released them. Initial process audit found zero QEMU/cargo/rustc processes. Each actual QEMU admission again audited global processes and ran only one VM at a time; each sequential build acquired/released the CPU lease using `C:/Users/AIITACO/.codex/skills/t3-task-coordinator/scripts/dispatch_lock.py` and `C:/Users/AIITACO/.codex/t3-coordination/templeos-rs/cpu-budget`. `CARGO_BUILD_JOBS=4` and `TOS_RUNS_KEEP=1000000` remained set. The existing task-local wrapper cleared inherited build/fixture overrides; private run directories, images, OVMF variables, serial logs and build roots were retained. No shared root assets or original source were edited, no dependencies installed and no production repair made.

Command: `py -I -B target/g8-followup/run-gate.py`, invoking the unchanged `tools/scripts/test_kernel.py` through the archived admission/lease wrapper. The script itself selected all stock TCG/WHPX configurations, fault builds, 150-second boot and 120-second jobs bounds, and original oracles. The wrapper's initial WHPX setting did not override the script's per-scenario assignments. UTC interval: **11:34:42.422952–11:41:32.072117**, exit **0**, final line `kernel boot ok`.

| Scenario | Run ID | Result |
|---|---|---|
| Deliberate divide fault | `20261208-123442-25564-0` | Pass |
| Deliberate double fault | `20261208-123455-25564-0` | Pass |
| Deliberate general protection fault | `20261208-123506-25564-0` | Pass |
| Deliberate page fault | `20261208-123517-25564-0` | Pass |
| Deliberate invalid opcode | `20261208-123528-25564-0` | Pass |
| Deliberate uncaught throw | `20261208-123539-25564-0` | Pass |
| 256 MiB, TCG | `20261208-123556-25564-0` | Pass |
| 5 GiB, TCG | `20261208-123641-25564-0` | Pass |
| q35, TCG | `20261208-123721-25564-0` | Pass |
| Four vCPUs, TCG | `20261208-123759-25564-0` | Pass |
| CPU max, TCG | `20261208-123845-25564-0` | Pass |
| WHPX | `20261208-123929-25564-0` | Pass |
| No VGA: expected refusal | `20261208-124001-25564-0` | Pass |
| Jobs, TCG | `20261208-124005-25564-0` | Pass |
| Debugger, WHPX | `20261208-124025-25564-0` | Pass |

The early manifests record a clean tracked tree; later manifests show only `docs/G8-Baseline-Results.md` dirty while the seven accepted review qualifications were written. Each exact source status/diff hash remains in its manifest; no runtime source changed. QEMU emitted `Ignoring request for interrupt vector 0` warnings on some WHPX boots; the stock integration assertions still passed. This is an integration result under exclusive load, not a general speed benchmark.

## Post-PCIRep supplement: interrupted, no completion

Command: `py -I -B target/g8-followup/run-tail.py`. It ran `tail.py` through the same lease/admission wrapper in one fresh WHPX VM, 1024 MiB, one core, debug `dev-guest-events`, `KERNEL_TRACE=1`. Run **`20261208-124137-31660-0`**, own QEMU **41216**. Original suite SHA-256 remains `7c781dd70b859572deb09764735dd4bf8a2acc5f95eb685e75cc16f61f6bf7e4`; generated input SHA-256 is `b9943be8f5c4f7be96743f62acddc49b2cd64168a946efb12fdc368e4795ba9f`.

The generator retained original IDs and the shared fresh task, commands, inputs and guards for MemBIOSRep through TaskRep (`Misc/OSTestSuite.HC:1691-1716`). Earlier TS lines became counter increments, as in the stock chunker. Prof/HeapLog(ON) and PCIRep were omitted, so preceding task state differs from the complete suite; this is an isolated supplement, not an equivalent full-sequence pass. The configured **1374-second containing-chunk budget** was unchanged.

The VM announced `suite 156. MemBIOSRep` and produced no subsequent entry marker. At the coordinator's explicit scope revision, the task verified PID 41216 and its exact run path, recorded the process identity, then stopped only that VM at **11:44:06.915392 UTC**. Reason supplied by the coordinator: this head lacks #14's Mem32DevInit repair; #14 had independently diagnosed zero `mem32_head` and runtime-verified repair `bcb62a4`. This worker did not independently verify that mechanism or import the repair. Original `Adam/DevInfo.HC:172` was read for context, with no code change or new VM.

**Adjudication:** MemBIOSRep is interrupted/incomplete, not a measured timeout or pass. The raw helper reports `stalled` because it only sees a final marker without suite end; the separate interruption record overrides that interpretation. `run.json` records the actual process termination, and wrapper exit 0 only means evidence collection returned. The original budget was not exhausted or changed. The Start screenshot, raw serial, input HC, run manifest, kernel map and interruption identity are retained; no closing MemBIOSRep screen was reached.

| Entry IDs | Outcome |
|---|---|
| 156 MemBIOSRep | Announced, then explicitly interrupted; incomplete |
| 157–170 MemPageRep, MemRep, ZipRep, ProfRep, HeapLogSizeRep, CPURep, DskChk, DrvView, DskView, ATARep, HashDepthRep, Who, DrvRep, TaskRep | Not reached |

All **15 requested tail entries remain unmet**, and FileRead remains unreached from the earlier GlblVars failure. The old primary table and supplementary **155 reached / 16 unreached** baseline remain unchanged. Across all dated observations, 156 distinct entry markers have now been seen and 15 names have never been announced; this bookkeeping is not new acceptance coverage. CPURep was not reached, so it still is not a sixth observed one-core skip. No identical retry or new VM followed the interruption.

## Evidence, qualifications and release

[summary.json](evidence/g8-followup/summary.json) records all 16 run manifests, exact toolchain/configuration/build/image/firmware hashes, per-entry raw and adjudicated outcomes, and release evidence. [raw-evidence.zip](evidence/g8-followup/raw-evidence.zip) retains this bundle's task-local scripts, generated HC, harness logs, guest serial logs, maps, run manifests, Start screenshot, admission/CPU lease events, interruption and release records. Every included artifact has size/SHA-256 in `artifact-manifest.json`; [SHA256SUMS](evidence/g8-followup/SHA256SUMS) covers the published summary and archive. The prior baseline archive is untouched.

Retention limit: Python stdout/stderr redirection captured harness text, but subprocess-inherited cargo/QEMU host stderr remained in tool-session output. `host-observations.json` summarizes those build/warning observations; it is not represented as a complete raw host stderr capture. Guest serial files are preserved byte for byte. Kernel binaries, private images and firmware variables remain local and are identified by their manifest hashes.

The seven low PR153 review findings are incorporated as small qualifications in the dated baseline report: nine is a strict log-rule count rather than nine proved regressions (likely intentional ToTheFront/Exceptions throws remain reference-unchecked); serial-only scans miss screen-only compile errors; stall numbers are chunk budgets with reviewer-observed PCIRep ~21-minute and RevFile ~17.6-minute dwell; concurrent load qualifies those observations; all eight port elapsed lines show unexplained `0.000000s`; reference ISO is local while debugcon is archived; ref/diff rows explicitly name `ec8b3f9`. Strict I31 is unchanged, including the Titanium Graphics failure.

Valid prior evidence is reused explicitly: original chunk 5 and eight ASM pairs, WHPX reference 52 facts and differential 45 programs at `ec8b3f9`, plus the host fmt/clippy/test results described in the baseline. Production source equivalence supports reuse; none of these was repeated. This slice adds no Rust code, so no new host suite or clippy build was needed. Archive/hash/row checks and direct diff review apply to the new evidence. No extra low-only review cycle, phase-end audit, or security/JIT review was started.

**BOTH lanes released at 2026-12-08T11:44:18.710076+00:00.** Own QEMU/cargo/rustc counts were zero and the independent global process audit was empty. #14 is next for its exclusive validation. No VM or heavy build is authorized from this completed bundle after release.

**Dependency-wait:** retain this owner/worktree and evidence. Revisit the unmet tail only after #14's repair is validated and integrated and new lane admission is granted; update the base and revalidate applicable evidence then. This completed integration gate does not resolve the existing diagnostic/stall findings, GlblVars fault, full visual/conditional-body coverage, FileRead, or AsmAndC2 LIST divergence. Shared phase plans and CLAUDE remain coordinator-owned; proposed update: link this follow-up and replace the prior pending full integration gate with this dated pass, while leaving #13/G8/phase 5 open and tail coverage unmet.

Refs #13.
