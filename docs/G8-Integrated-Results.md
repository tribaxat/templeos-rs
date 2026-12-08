# G8 integrated observations and GlblVars repair

Evidence for [issue #13](https://github.com/AMisljenovic/templeos-rs/issues/13), dated 2026-12-08. **G8 and phase 5 remain incomplete.** This is a set of bounded observations on integrated base `29c02c20a211404b742e4d254b8d86fa938096eb`, followed by a compiler repair. It is not a fresh complete 171-entry suite run. Earlier [baseline](G8-Baseline-Results.md) and [follow-up](G8-Baseline-Followup.md) counts remain unchanged.

## Integrated observations before the repair

These three runs used clean base `29c02c2`, including the merged #14 terminal, Bool and Mem32DevInit repairs. Their run manifests establish that the compiler draft was edited afterward.

| Trial | Run ID | Observation |
|---|---|---|
| Entries 156–170, after PCIRep | `20261208-134602-3232-0` | All 15 reached: 13 diagnostic-free advances, one observed CPURep one-core skip, and ATARep diagnostic failure. Raw runner: 14 ran, one skipped. |
| FileRead alone | `20261208-134658-35144-0` | Stock DoFileRead input completed without entry-segment diagnostics. Document output and closing screen were reviewed. |
| Entries 155–170, starting at PCIRep | `20261208-134740-31536-0` | PCIRep measured timeout at the unchanged 1374-second budget; the other 15 entries were not reached. The final screen still shows entry 155 and repeated zero-valued PCI rows. |

The tail15 trial ran from 12:46:02 to 12:46:51 UTC; isolated FileRead from 12:46:58 to 12:47:31 UTC; tail16 from 12:47:40 to 13:10:38 UTC. All used WHPX, 1024 MiB, one core, debug instrumentation and KERNEL_TRACE. FileRead retained its 1138-second containing-chunk budget. PCIRep's QEMU exit zero came from the runner's timeout quit and is not a pass.

The selected original commands, guards and shared-task grouping were preserved, but preceding Prof and HeapLog setup was omitted. ProfRep displays "Profiler Not Active" and HeapLogSizeRep "HeapLog Not Active"; this is not equivalence to a profiled full suite. MemBIOSRep now advances and its report appears in the following capture, but zero-valued map placeholders remain. Conditional bodies and full screen equivalence are not asserted.

ATARep remains missing. The `p` in `Misc/OSTestSuite.HC:1711` answers the original ATA probe prompt (`Kernel/BlkDev/DskATAId.HC:122-140`), leaving `Sleep(750)` to execute. It is not a misspelled export. Retained original screens show the ATA device listing and subsequent completion. The port's missing ATARep leaves the `p` unconsumed and produces a secondary `pSleep` compiler error. No original source, fake export or ATA implementation was added; its phase-closure disposition belongs to the coordinator.

## Compiler repair and reference behavior

An unspecified first array dimension becomes zero. Previously the back end reserved its minimum eight physical bytes for a zero-sized global/static, then emitted stores for every initializer element. This directly permits underallocation; the earlier faults in allocator, window-manager and debugger code are downstream observations, not a trace of each corrupting store.

Fresh 5.03 probes used the unchanged reference harness and private image. Results:

| Form | 5.03 result | Port result |
|---|---|---|
| Nonempty class/scalar `[]` list, global/static | One "Missing ';'" diagnostic | One declaration diagnostic before guest allocation or emission |
| Initialized local `[]`, class/scalar list or byte string | "Missing expression" and "Compiler Parse Error" | One declaration diagnostic before guest allocation or emission |
| Global/static byte-string `[]` | Accepted, sizeof zero, uninitialized bytes when printed as a string | Accepted, sizeof zero, no initializer stores |
| Global/static empty class/scalar list `[] = {}` | Accepted, sizeof zero | Accepted, sizeof zero, no initializer stores |
| Sized class control `[2]` | Value 20, size 24 | Existing sized differential controls remain unchanged |

The exact unmodified `Demo/GlblVars.HC` reproduction produced one original "Missing ';'" diagnostic. `PrsArrayDims` (`Compiler/PrsVar.HC:247-282`) writes zero for `[]`; the apparent inference paths in `PrsVarInit2` (`:123-204`) require a negative count and do not apply. No dimension inference was implemented.

The port keeps its existing eight-byte minimum physical allocation for logical size zero. The host regression fills that storage with `0xA5` and verifies that all six accepted global/static empty-string/list objects remain untouched. Long strings exceed the physical minimum, so the test also exercises the previous overrun hazard. Uninitialized text is deliberately not compared byte for byte: neither implementation initializes it, and the reference printed arbitrary bytes. The test compares size and absence of stores instead.

Rejected declarations trip panic callbacks if they reach host allocation or execution; the regression also checks that no backend global, static or function is published. Sized global/static controls still execute correctly. The corpus reports disjoint categories: **506 parsed, one rejected**, with the diagnostic and no filename exemption. A rejection is not a parsed success or an I31 suite pass.

## Validation and retention

The tested compiler source is committed as `9f9e78e4083dad58769fa7fb48abbd28a76a1ce0`. The run manifests retain their actual dirty-base identity at execution time; `validation-audit.json` binds the four final Rust source/test files by SHA-256. The evidence commit changes no runtime source.

| Gate on repaired source | Result |
|---|---|
| `cargo test` | 310 passed, including the rejection/no-store regression |
| `cargo fmt` and `cargo fmt --check` | Passed |
| `cargo clippy --all-targets` | Passed |
| `cargo clippy -p kernel --target x86_64-unknown-uefi` | Passed |
| `cargo build --target x86_64-unknown-uefi` | Passed; kernel UEFI builds also pass in every stock boot |
| `cargo test -p holyc --test diff` | Passed |
| Stock `test_kernel_diff.py`, WHPX | 45 programs; `20261208-142125-37624-0` |
| Stock `test_kernel_ref.py`, WHPX | 52 facts; `20261208-142223-28988-0` |
| Stock `test_kernel.py`, TCG included | All 15 cases passed, 13:22:51–13:29:51 UTC; no retries |

The stock gate's 15 run IDs are retained in `checks/kernel-stock.json` in the archive, from `20261208-142253-17352-0` through `20261208-142844-17352-0`. The known `-m 256` case passed on its first run, so no clean-main or standalone failure reruns were needed. Gate scripts are byte-identical to the base; the task-local wrapper supplies leases, logs and process audits only. The historical `kernel-whpx.py` scratch adapter was not used as a gate.

The repaired paired trial `20261208-142959-17304-0` ran from 13:29:59 to 13:30:35 UTC with the unchanged 1138-second budget. GlblVars produced one compiler rejection, and FileRead then completed without entry-segment diagnostics. No fault or panic appeared. Direct review of all three contact pages confirms the unspecified-array diagnostic, subsequent FileRead document output and closing screen. The suite's raw result calls both entries "ran"; GlblVars remains a rejection and therefore is not an I31 pass. The final validation audit at 13:30:44 UTC found no QEMU, cargo or rustc processes.

The repair updates CLAUDE's corpus testing rule, decision I9 in RustPort-Plan and the compiler findings in the same code commit. Direct code review, JIT boundary review and simplification cover the declaration callers, initializer emission and regression. No production unsafe code or allocator change is introduced. Independent exact-head review belongs to the coordinator; phase-end audit is not claimed.

All task runs use `CARGO_BUILD_JOBS=4`, `TOS_RUNS_KEEP=1000000`, isolated worktree assets, CPU leases for cargo and process audits before/after execution. The successor's repair bundle holds both lanes exclusively; earlier integrated trials used lane 1. Stock kernel scripts are unchanged, including TCG scenarios. No timing bounds or test oracles are loosened.

The [summary](evidence/g8-integrated/summary.json) and [raw archive](evidence/g8-integrated/raw-evidence.zip) retain commands, source snapshots, run IDs, serial logs, maps, reference output, screenshots, task-local scripts and process audits. [SHA256SUMS](evidence/g8-integrated/SHA256SUMS) covers published files; the archive contains an artifact hash manifest. VM images and firmware stay local. Earlier evidence bundles are untouched.

PCIRep, ATARep, strict-I31 diagnostics including Titanium Graphics and Prof/StkGrow OutMem, complete visual/conditional-body coverage, AsmAndC2 LIST output and the original GlblVars compile-error disposition remain phase-closure matters. Announcing all 171 IDs across different dated runs is not integrated full-suite acceptance.
