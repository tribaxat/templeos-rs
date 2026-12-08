# G8 baseline results, 2026-12-08

Later evidence: [exclusive integration follow-up](G8-Baseline-Followup.md) records the full gate pass and explicitly interrupted post-PCIRep supplement at `75ecd65`. The counts and runtime observations below remain the original dated baseline.

Fresh diagnostic baseline for [issue #13](https://github.com/AMisljenovic/templeos-rs/issues/13). **G8 and phase 5 remain incomplete.** All 171 entries are inventoried, but the primary suite reached 150, including five one-core skips. Its strict log classification is 133 diagnostic-free advances, nine diagnostic failures, three other stalls and 21 not reached. Supplementary attempts reached five additional entries; 16 remain unreached. A diagnostic-free advance is not an I31 acceptance claim: full screen and guard coverage is still incomplete.

The eight Demo/Asm programs have paired original/port captures. Seven visible outputs match; `AsmAndC2` lacks the original LIST output. Titanium logged a Graphics throw, so its historical stall exception does **not** apply. No kernel repairs, runner changes or relaxed deadlines/oracles accompany this baseline.

## Provenance and configuration

- Runtime source: clean merged main `ec8b3f95d8046c36ab88478617146c0f01683eb1`, including #32 isolation and #15 timing work. Every primary manifest records this head and an empty tracked diff. This execution used Codex `gpt-6.1-sol`, high reasoning; the earlier preparation was Astra medium and ran no VMs.
- Publication base: `8bee0e3f8f020e94b572f6ee6a939d98155c543c`. The intervening changes are documentation, probes, `test_debugkey.py` and a keyboard unit test under `#[cfg(test)]`; runtime code did not change. Host `cargo test` was repeated on this base. These VM results remain explicitly attributed to `ec8b3f9`, rather than relabelled as executions of a later head.
- Debug kernel, `--features dev-guest-events`, `KERNEL_TRACE=1`; WHPX, 1024 MiB, one core. Effective QEMU arguments contain the runner's earlier `-m 2048` followed by explicit `-m 1024 -smp 1`; boot evidence confirms 1 GiB, 871 MiB usable, code heap 869 MiB/data pool 0. The 1 GiB choice matches the historical original comparison, and is not a claim about the usual 2 GiB default or the cause of OutMem.
- Windows 11 build 26300, Python 3.14.6, QEMU 11.1.0 (`v11.1.0-12130-ge470268ff4`), cargo/rustc 1.100.1, LLVM 23.1.5. `CARGO_BUILD_JOBS=4`, `TOS_RUNS_KEEP=1000000`; inherited fixture/build overrides were cleared by the task-local driver. Complete arguments, environment, build and toolchain details are in each `run.json`.
- Dedicated worktree: `C:/Users/AIITACO/.t3/worktrees/TempleOS/backlog-g8-baseline-pre-a1766202cff7866a`. Mutable suite tree/image/shots/results, `target/runs/<id>` ESP/RAM image/OVMF variables/serial/map, `target/esp` cache and UEFI build roots are private to this checkout. Reference processes copy its private base disk and use private monitor stdin/stdout. No shared port or `CARGO_TARGET_DIR` override was used.
- Read-only assets came from `C:/Projects/TempleOS`; all 651 original files and critical assets were hashed against private copies. Original sources, `tools/ree` and root dirty files were preserved. No install, physical disk write, new worktree or manual cleanup occurred. The unchanged reference runner performs its normal per-process temporary-file deletion; that retention limit is described below.

| Asset | SHA-256 |
|---|---|
| Original `Misc/OSTestSuite.HC` | `7c781dd70b859572deb09764735dd4bf8a2acc5f95eb685e75cc16f61f6bf7e4` |
| Original ISO | `3c68ca395d0b64f779f1ffa330e2685798b17862e3c36ae4e349537fd676b40b` |
| Reference base disk | `2027d67af886a6b85b435a8510e82462cca360e8ef0ede3cac9a2fba832a0650` |
| Original tree manifest | `c3d784d6dddd7be8bd5b18c82f590848b7ea08de377618342bc2e2b7d64ac2ee` |
| Primary kernel | `bb8d82cacd05b584bf5aa61fee590228bfd9ff37e2d7ba4639b0706eef25ee43` |
| Primary RAM image | `e33d9826e8d11ae3c7c34d3e73d9b3557dcc1f9760b41fd73300c7521202da1b` |
| OVMF code | `33090cc07675baa5190d9f1e84bf5176b33bcbfa9bacac522961150cdb6dbb2a` |
| OVMF variables template | `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e` |

## Primary suite and strict I31 classification

[The CSV](evidence/g8-baseline/entries.csv) contains exactly IDs 0–170, with original line, chunk, expected action/guard, raw outcome, strict log classification and supplementary observations. [The preparation inventory](G8-Baseline-Preparation.md) explains the original `TS`, `TSFile` and guard contracts (`Misc/OSTestSuite.HC:4-38,1529-1691`). The runner calls an entry ran when the next marker appears; that alone cannot certify success. Empty throws and application control-flow throws are retained as failures under the current no-throw rule, without silently changing I31.

Command: `py -I -B target/g8-baseline/execute.py kernel`. This invokes unchanged `test_kernel_suite.py` sequentially in order `5 1 3 0 2 4 6`, preserving stock chunks and screenshot grouping. Chunk sizes are 26/26/26/26/26/40/1. Timeout budgets use the stock formula and were not extended. Run IDs use local UTC+1; `events.jsonl` records UTC.

| Chunk | Run ID | Diagnostic-free advances | Diagnostic failures | Observed CPU skips | Other stalls | Not reached |
|---|---|---:|---:|---:|---:|---:|
| 0 | `20261208-103030-30500-0` | 24 | 2 | 0 | 0 | 0 |
| 1 | `20261208-102708-30500-0` | 21 | 0 | 5 | 0 | 0 |
| 2 | `20261208-103313-30500-0` | 24 | 1 | 0 | 1 | 0 |
| 3 | `20261208-102841-30500-0` | 25 | 1 | 0 | 0 | 0 |
| 4 | `20261208-105658-30500-0` | 17 | 2 | 0 | 1 | 6 |
| 5 | `20261208-100358-30500-0` | 22 | 2 | 0 | 1 | 15 |
| 6 | `20261208-111558-30500-0` | 0 | 1 | 0 | 0 | 0 |
| **Total** | | **133** | **9** | **5** | **3** | **21** |

Raw runner counts are 141 ran, five skipped, four stalled and 21 not reached (146 ran-or-skipped). The raw stalled Titanium entry becomes a diagnostic failure in the strict view. A timeout run can report QEMU exit 0 after a monitor quit; this does not convert the timeout to a pass. Primary execution ended at 2026-12-08 10:31:15 UTC.

| ID | Entry | Diagnostic during its log segment |
|---:|---|---|
| 12 | Titanium | `throw Graphics in Adam Task CPU00`, then timeout at 914 seconds |
| 13 | ToTheFront | `PhaseOvr` and `ExitGame` throws |
| 17 | Strut | Empty throw |
| 55 | MorseCode | Empty throw |
| 104 | Exceptions | `Point1` and `Point3` throws |
| 114 | Hanoi | Empty throw |
| 123 | WebLog | Empty throw |
| 143 | StkGrow | `OutMem` throw |
| 154 | Prof | `OutMem` throw |

These are entry-segment associations, not proved root causes. Nine is a strict log-rule count, not nine proved regressions: ToTheFront's PhaseOvr/ExitGame and Exceptions' Point1/Point3 are likely intentional throws; their corresponding reference behavior remains unchecked. A serial-only scan also cannot detect desktop compile errors displayed only on screen. Titanium's I31 exception permits a stall while the reference also stalls; it never permits a throw, fault or compile error. This fresh throw is therefore not waived, and a fresh 40-minute reference Titanium run was unnecessary to decide its ineligibility.

The other primary stalls are `LightTable` (ID 78), `RevFile` (124) and `PCIRep` (155): their chunk budgets of 1422, 1138 and 1374 seconds expired with those entries current. These are not measured per-entry stall durations. Independent screenshot guest-clock review found about 21 minutes of PCIRep dwell and 17.6 minutes of RevFile dwell. The concurrent-QEMU load caveat below applies to these budget-based observations; no performance attribution is made. LightTable reached compilation including `fun LightTable`; RevFile compiled `/Demo/RevFileDemo/Rev.HC.Z` and `fun Rev`. This differs from historical descriptions of includes that never compiled, but does not establish a cause. First diagnostics, last markers and log-line links are retained in `coverage.json` inside the archive.

Six source branches are expected one-core skips: MPRadix 29, LoadTest 30, MPPrint 31, Lock 32, Interrupts 33 and CPURep 162. Only the first five were reached in the port. CPURep remains not reached and is **not** a sixth observed skip. Span's heap guard, Palindrome's Bible guard and writable-drive guards are separate from these CPU skips. Primes, MPAdd and source-spelled RadixDort still run on one core.

A later fresh focused boot reported `mp=1 heap=0 bible=1 root_writable=1 home_writable=1`. The original guard probe likewise found true guards; its writable values are nonzero pointers (`1005067940`), because original `DrvIsWritable` returns `CBlkDev*` (`Kernel/BlkDev/DskDrv.HC:206`, `Kernel/KernelC.HH:297`). Compare truth, not pointer equality with a boolean. These fixture snapshots do not prove the guard value at every primary entry or that every conditional body was exercised.

## Bounded supplementary observations

The primary counts above are unchanged by these attempts.

- `20261208-113135-41744-0`: the stock shared Prof–TaskRep tail, kept together on a fresh boot, reproduced Prof OutMem without preceding StkGrow. PCIRep then made no progress. Only this task's verified QEMU PID 41392 was stopped at 10:34:10.5056667 UTC after negative evidence; `interruption.json` records why. This supplementary PCIRep attempt is interrupted/incomplete, **not** a second measured timeout. Its 15 later entries were not reached.
- `20261208-113410-41744-0`: six entries after RevFile preserved stock inputs/filtering. SortFile, ToHtmlToTXT, RegistryDemo and Define advanced without logged diagnostics. GlblVars (129) then caused kernel #GP; FileRead (130) was not reached. Saved map associates RIP `0x100a527a` with `kernel::api::dbg::fun_seg_find + 0x40a`, with RAX `0x656d616e0000001e`. This is a reproduction location, not a repaired or fully diagnosed cause.
- The unchanged original GlblVars source was separately run with `ExeFile`, try/catch and `PutExcept` (300-second budget). It returned after the original compile error **Missing `;` at `{`**, `Demo/GlblVars.HC:11` (`{10,"Name1"},`). A returned harness outcome is not a demo pass. The original's source limitation does not excuse the port's kernel fault. Source SHA-256 is `cd4a874556f35a014357e670e43293ea9401db49e4cb797c22d3eaa2757b444d`.

Union coverage is 155 reached, including skips; **16 remain unreached**: FileRead, MemBIOSRep, MemPageRep, MemRep, ZipRep, ProfRep, HeapLogSizeRep, CPURep, DskChk, DrvView, DskView, ATARep, HashDepthRep, Who, DrvRep and TaskRep. An unreached entry is neither a pass nor proof that that entry is faulty.

## Fresh original and eight assembly comparisons

`py -I -B target/g8-baseline/execute.py reference 5` used existing `chunks()`/`with_shots()` and `tos_ref.run`, sequentially in lane 2. The `tos_suite.py` CLI was deliberately not used: it launches all chunks in parallel. Fresh reference run `reference-chunk5-20261208T103534Z` completed its 40-entry chunk and printed `Elapsed Time:1201.552`; its ISO, stdout/stderr, debugcon, process record and 66 screenshots remain local. This establishes chunk completion, not assertion-based acceptance of every entry. Original StkGrow screens show three result/time pairs (200000:200000 twice, then 200000:3E8); the port logged OutMem.

The initial supplementary focused reference attempt timed out at 300 seconds after four captures; it is retained as incomplete. Its interactive AsmAndC1/2 frames are usable paired evidence with the same `2`+Enter commands. The initial focused wrapper omitted child `Sleep(750)` for six noninteractive cases: both OSes can print an extra `ans=` under that variant. That difference is **not** claimed as a port regression. Corrected port run `20261208-120759-25984-0` restores exact stock child commands, captures all eight and reaches `g8 focused end`; it adds a 3000 ms parent visibility pause. There are no diagnostics during this focused segment. Deliberate bring-up fault/exception selfchecks before the G8 guard marker are not attributed to these demos.

All four final comparison pages (eight programs) were directly reviewed at 11:09:40 UTC. Original 640×480 pixels are unchanged; port 1280×800 captures are losslessly cropped at (320,160) to the 640×480 compatibility viewport, with labels outside. Raw PPMs and their hashes remain in the archive. No pixel-equality or audio claim is made; frame borders, drive labels, addresses and elapsed-time displays differ.

| Program / paired screen | Visible verdict |
|---|---|
| [AsmHelloWorld](evidence/g8-baseline/AsmHelloWorld.png) | Match: ten Hello World lines, 0A down to 01 |
| [AsmAndC1](evidence/g8-baseline/AsmAndC1.png) | Match: input 2 and final Beeps:2 |
| [AsmAndC2](evidence/g8-baseline/AsmAndC2.png) | Difference: prompt/input 2 and displayed Jiffies agree; original LIST assembler block is absent in port |
| [AsmAndC3](evidence/g8-baseline/AsmAndC3.png) | Match: three Meaning of life:42 lines |
| [MulByHand](evidence/g8-baseline/MulByHand.png) | Match: small E/3E8 products and displayed 128-bit product; original printed input-label typo retained |
| [DivByHand](evidence/g8-baseline/DivByHand.png) | Match: 123456/10=12345 |
| [BuzzFizz](evidence/g8-baseline/BuzzFizz.png) | Visible tail matches, including FIZZ/BUZZ placement and final 64 hex; all 100 rows were not separately asserted |
| [PutDec](evidence/g8-baseline/PutDec.png) | Match: 122333221 |

Six comparison originals come from completed stock chunk 5; AsmAndC1/2 use the partial focused original attempt for the settled interactive output. All eight port captures show `0.000000s` on the elapsed line, while the original shows roughly 11–22 seconds; the cause was not investigated. Visible program-output matches do not certify this timing display. The other focused original captures and the first port variant are retained without substituting them for the corrected comparisons. Original source wrappers are `Misc/OSTestSuite.HC:1508-1520,1679-1686`.

## Validation, concurrency and remaining gate

| Command / scope | Result |
|---|---|
| Preparation inventory and classification selfchecks | 171 unique IDs, 26/26/26/26/26/40/1 grouping, six expected CPU skips, eight Asm; Titanium diagnostic cannot be waived |
| `cargo fmt --check` at ec8b3f9 | Exit 0 |
| `cargo test` at ec8b3f9 | 307 passed, including host differential tests |
| `cargo clippy --all-targets` at ec8b3f9 | Exit 0 |
| `cargo clippy -p kernel --target x86_64-unknown-uefi` at ec8b3f9 | Exit 0 |
| `py -I tools/scripts/test_kernel_ref.py`, WHPX at ec8b3f9 | Exit 0, 52 facts; `20261208-120942-39792-0`, 11:09:30–11:10:00 UTC |
| `py -I tools/scripts/test_kernel_diff.py`, WHPX at ec8b3f9 | Exit 0, 45 programs; `20261208-121000-39792-0`, 11:10:00–11:10:34 UTC |
| `cargo test` after rebase to 8bee0e3 | 308 passed; added keyboard test included |
| `py -I -B target/g8-baseline/verify-package.py` | All 171 rows, eight paired-screen hashes, 557 archived artifacts, published hashes, LF and Markdown links verified |
| `py -I tools/scripts/test_kernel.py` | **Not run here**: includes TCG scenarios requiring explicit exclusive access to both lanes |

All VM admissions checked process count, with at most one task-owned QEMU and at most two global QEMUs. Each cargo build/test/clippy acquired and released the coordinator's atomic CPU lease; no BUSY retry or stale-lock removal was needed. At 09:57:00 UTC the other owner's QEMU PID 1104 was observed with no WHPX argument and `-smp 4`; the overlap was reported to the coordinator. These WHPX results are functional diagnostics and make no timing/performance claim or causal claim about concurrency. Other owners' processes were never stopped.

Direct diff/evidence review and simplification were completed: one report, CSV, JSON summary, eight panels and one raw archive; no production changes. Security/JIT review and phase-end audit were not applicable to this documentation/evidence slice. Shared documentation updates are proposed below for coordinator ownership.

**Lane 2 and CPU released at 2026-12-08T11:16:28.2985103Z:** own QEMU 0; global QEMU/cargo/rustc 0 in the final process audit. No new VM or heavy build was started afterward. The coordinator has reserved both lanes for #16 Bundle T, then queues this task's TCG integration gate, then #14. TCG is not granted to this task. Existing #16/#17 VM reports remain prior evidence and were not repeated merely because historical notes said pending.

Historical 2026-12-06 original 170/171 and 2026-12-07 Rust 121/171 or later 110/171 results remain in their original documents; none is presented as today's result. No fresh complete original 171-entry run or complete 171-entry visual review is claimed. Later #14 fixes are separate work and are not imported into this pinned baseline.

## Evidence and continuation checkpoint

- [summary.json](evidence/g8-baseline/summary.json): run IDs/results, configuration, strict/raw counts, guard scope, paired-screen provenance and verdicts.
- [entries.csv](evidence/g8-baseline/entries.csv): all 171 rows; supplementary observations do not replace primary statuses.
- [raw-evidence.zip](evidence/g8-baseline/raw-evidence.zip): byte-preserved retained serial/stdout/stderr, source chunks, all captured primary/reference/supplementary screenshots, run manifests/maps, asset hashes and task-local reproduction/adjudication scripts under original worktree-relative paths. Its `artifact-manifest.json` gives size/hash for every included artifact. Scratch checkpoints retain chronological observations; this document and summary.json give final adjudication.
- [SHA256SUMS](evidence/g8-baseline/SHA256SUMS): published-file integrity. VM disks, ISO, firmware and kernel binaries are excluded from git. Kernel run images/variables, private reference base, input ISO/tree and the chunk-5 reference ISO remain local in the same worktree; the chunk-5 debugcon log is included in the archive. Stock `tos_ref.run` deleted its ephemeral process disks and temporary files; the task-local wrapper copied chunk-5 ISO/debugcon before that deletion. Focused reference stdout or timeout screens are retained, but their ephemeral disk/debugcon was not separately preserved. No worktree or retained evidence was manually removed.

For reproduction, extract the archive into a separate evidence directory and copy only its task-local Python drivers into `target/g8-baseline` in a fresh isolated checkout at the recorded runtime head. Keep the extracted results untouched. Provision matching read-only assets using `execute.py prepare`, then use `py -I -B target/g8-baseline/execute.py kernel` or `reference 5` only after current lane/CPU admission. Focused scripts are run through `execute.py gate` (for example, `py -I -B target/g8-baseline/execute.py gate target/g8-baseline/focused-suite-inputs.py kernel`); their input HC and hashes are archived, including both wrapper variants. Scripts intentionally refuse to overwrite focused attempts. Reuse the unchanged stock chunk budgets and inspect raw logs/screens as well as summaries. Do not run the parallel reference CLI while sharing lanes. Never rerun onto retained attempt destinations or treat this historical admission as permission to boot now.

**Dependency-wait:** retain this owner/worktree and artifacts. After #16's verified release, wait for the coordinator's explicit exclusive TCG grant. Update the base and revalidate applicable evidence if production changes; preserve this baseline and failed attempts. Remaining G8 acceptance requires resolving or explicitly adjudicating all diagnostics/stalls under strict I31, exercising the 16 unreached entries and conditional bodies, completing required screen review, resolving the AsmAndC2 LIST difference and passing the queued integration gate. No phase-5 checkbox is changed here.

Proposed coordinator-owned updates (not applied to shared plans or CLAUDE):

- `Phase-5-Remaining.md`: link this baseline; replace any current-result implication of 110/171 or 121/171 with the dated raw 141 ran +5 skips / strict 133 diagnostic-free +9 diagnostics +3 stalls +21 not reached; supplementary union 155 reached/16 gaps; record Titanium Graphics failure, AsmAndC2 LIST difference and pending exclusive TCG gate.
- `Implementation-Plan.md` and `Track-G-Tools.md`: retain G8/5.8 unchecked; cite the new evidence and outstanding acceptance above, while preserving #14/#16/#17/#18 ownership and prior validated reports.
- `CLAUDE.md`: keep phase 5 in progress and point to this dated evidence; do not imply that chunk completion or the runner's ran count establishes strict I31 compliance.

Refs #13. Original-source basis: `Misc/OSTestSuite.HC:4-38,1508-1520,1529-1691`.
