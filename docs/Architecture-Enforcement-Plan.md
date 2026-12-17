# Enforcing the architecture and Rust safety rules

Status: AE1 to AE4 implemented on branch `ae-architecture-enforcement`; see "Implemented" below for what differs from the steps. Baseline `19d932d5` on branch `hs3-desktop-crate` (HS3 of [Hotspot-Split-Plan.md](Hotspot-Split-Plan.md)), 2026-12-18. The rules are in [Architecture.md](Architecture.md), decision D37.

## Implemented

- AE1: [Architecture.md](Architecture.md), routed by the path rule `.claude/rules/architecture.md` for `kernel/src`, `klib/src`, `desktop/src`, `holyc/src`, `clippy.toml` and the baseline, and by one line in the root `AGENTS.md`. No `desktop/AGENTS.md`: [guide maintenance](../.agents/skills/templeos-guide-maintenance/SKILL.md) creates a local guide only for distinct rules, and `desktop/` has none.
- AE2: `tools/scripts/arch_check.py` checks the crate graph against its `CRATES` table (path dependencies and, beyond the plan, external packages, which enforce decision 2 of the root guide), the kernel layers, and hardware access; `--test` covers each check, grouped and nested `use` trees, and moved files. `--init` writes the first baseline only while none exists.
- AE3: `[workspace.lints]` in `Cargo.toml`, `[lints] workspace = true` in every member, and `clippy.toml`. Only `unsafe_op_in_unsafe_fn` is denied. `unwrap_used` and `expect_used` are counted instead of denied: with `--all-targets` they report about 170 sites in test helpers outside `#[test]` functions, which `allow-unwrap-in-tests` does not cover. `clippy::allow_attributes_without_reason` replaces the planned `// reason:` comment with Rust's own `reason = "..."`. The baseline counts each diagnostic once per primary span.
- AE4: `gate_overlap.py` lists `arch_check.py` in `--focus` and in `--gates` (before the long boots) for every workspace crate, `Cargo.*`, `clippy.toml` and the baseline, with self-tests; CI runs it after the clippy lines.
- Correction to the evidence below: 503 of the kernel's 634 `undocumented_unsafe_blocks` are in the generated `kernel/src/exports.rs`, which the check skips; hand-written kernel code has 131. The first baseline holds 45 upward layer uses, 6 hardware sites in `kernel/src/main.rs`, and 1,275 host and 1,541 UEFI clippy diagnostics.

## Goal and scope

A change that adds an undocumented unsafe block, a panic path, an unchecked narrowing cast, a forbidden crate dependency, an upward kernel dependency or hardware access outside its device module fails a local gate and CI. Existing violations stay listed in a checked-in baseline that may only shrink.

- In scope: two rule families the user chose on 2026-12-18, Rust safety lints and architecture boundaries; one short architecture guide; a ratchet script; the lint table; wiring into `gate_overlap.py --gates` and CI.
- Out of scope: module size limits and API or error design (not chosen); fixing the existing violations (the ratchet only stops growth); guest applications in `tools/apps/`, which `rustc` builds without Cargo; `clippy::indexing_slicing`, which reports 1,919 sites in `klib` alone and conflicts with bounds-checked indexing that is already safe.

## Evidence

Measured at `19d932d5` unless noted. The lint counts come from `cargo clippy --message-format=json` on `main` at `e52af659` (before HS3, so `klib` still holds the desktop modules), with `-A clippy::all` and only the listed lints enabled.

- The rules exist only in prose. The root `AGENTS.md` asks for a `// SAFETY:` comment on each unsafe block, no unwrap or expect, hardware access centralized per device class, and says `tls/` and `wasirt/` never become kernel dependencies. No `Cargo.toml` has a `[lints]` table, no `clippy.toml` exists, and `.github/workflows/ci.yml` runs `cargo clippy` without `-D warnings`. Both clippy lines currently print warnings that nothing fails on.
- The exceptions that already exist: `kernel/src/exports.rs:4` allows `clippy::all` (generated), `klib/src/hc.rs:2` allows naming lints (generated). Both are written only by `tools/scripts/gen.sh`.

Unsafe code and panics:

| Crate | Unsafe blocks | `SAFETY` comments | `undocumented_unsafe_blocks` | `multiple_unsafe_ops_per_block` | `unwrap_used` + `expect_used` | `cast_possible_truncation` |
|---|---|---|---|---|---|---|
| kernel | 844 in 49 of 55 files | 731 | 634 | 792 | 1 | 462 |
| klib | 276 in 16 files | 277 | 0 | 342 | 2 | 776 |
| holyc | 43 | 42 | 6 | 22 | 0 | 128 |
| desktop (since HS3) | 0 | 0 | not measured | not measured | not measured | not measured |

- `unsafe_op_in_unsafe_fn` reports 0 hits, so it can be denied at once.
- Clippy's `undocumented_unsafe_blocks` needs the comment on the line before each block. The project often writes one comment for several blocks, for example `kernel/src/api/desk.rs:15` covers the zeroed globals below it and `holyc/src/svc.rs:501` covers a block two lines down. The 634 therefore counts blocks without an adjacent comment, not blocks without any stated invariant.

Crate graph (`path` dependencies in each `Cargo.toml`):

| Crate | Depends on |
|---|---|
| kernel | klib, desktop, holyc |
| desktop | klib |
| holyc | klib |
| hcbindgen | holyc |
| wasirt | klib |
| select | klib |
| klib, tls | none |

Kernel layering: all 55 files sit in `kernel/src/` with three subfolders (`api/`, `cpu/`, `paging/`, `proc/`). Fan-in is highest for `log` (33 files), `cpu` (26), `task` (23), `timer` and `mem` (20) and `api` (19). Under the usual order for an operating system kernel, with each layer using only itself and those below:

| Layer | Modules |
|---|---|
| 0 arch and boot | `boot`, `cpu`, `paging`, `apic`, `mp`, `ap_startup`, `acpi`, `acpi_span`, `serial`, `serial_events`, `log` |
| 1 core services | `mem`, `timer`, `task`, `dma`, `iommu_probe` |
| 2 buses | `pci` |
| 3 device drivers | `kbd`, `ms`, `nvme`, `ahci`, `usb`, `hda`, `snd`, `net`, `console`, `display`, `ramdisk`, `debugkey_trace` |
| 4 subsystems | `journal`, `install`, `update` |
| 5 protected processes | `proc` |
| 6 HolyC boundary | `api`, `hc`, `job`, `ad5`, `exports` |
| 7 entry | `main` |

With `log` in layer 1 the first measurement found 51 upward uses; moving `log` to layer 0 as above leaves about 40 (to be recounted by AE2). Most go up to `api`, because the HolyC ABI keeps kernel state in HolyC-visible globals there (`kernel/src/api.rs` holds 20 and `kernel/src/api/desk.rs` 23 of the kernel's 120 `static mut`). The others: `cpu.rs` to `console`, `task.rs` to `console`, `kbd`, `ramdisk`, `hc` and `job`, `boot.rs` to `nvme` and `install`, `cpu/ring3.rs` to `proc`, `ahci.rs`, `nvme.rs` and `ramdisk.rs` to `journal`, `usb.rs` to `proc`, and `acpi.rs` to `pci` and `kbd`.

Hardware access: PCI configuration ports `0xCF8`/`0xCFC` appear only in `kernel/src/pci.rs`. `x86_64` port types are used in `acpi.rs`, `apic.rs`, `kbd.rs`, `pci.rs`, `serial.rs`, `snd.rs` and `timer.rs`. Volatile MMIO reads and writes appear in the driver modules and in `paging.rs` and `mem.rs`, plus six sites in `kernel/src/main.rs:73` to `:196` that are the memory self-test and deliberate fault triggers.

Not verified:

- How many of the 634 undocumented blocks have a nearby group comment that states their invariant.
- The lint counts for `desktop`, `tls`, `wasirt`, `select` and `hcbindgen`.
- Whether `-D warnings` on CI would pass today. It would not, because both clippy lines print warnings (the same set before and after HS3).

## Decisions for the user

Decided on 2026-12-18:

1. Enforcement is a ratchet: gates and CI fail only on new violations; a checked-in baseline lists the existing ones and may only shrink.
2. The rule families are Rust safety lints and architecture boundaries. Module size limits and API or error design are left out.
3. New and changed unsafe code puts a `// SAFETY:` comment on the line before each block, the convention `clippy::undocumented_unsafe_blocks` checks. Existing group comments stay until their file is touched.
4. The plan is kept in `docs/`; once approved, the rules become a short guide that the guide lookup routes to.

Decided on 2026-12-18, the recommendations accepted:

5. The layer check baselines each upward use of `api` like any other. The check stays one rule, and a later split of `api` into HolyC-visible state (low) and HolyC functions (high) would remove them in one change.
6. `multiple_unsafe_ops_per_block` is part of the ratchet: one operation per block is what makes a per-block `SAFETY` comment precise. The baseline absorbs the 1,156 existing hits.
7. The baseline counts per file and lint, a count that may not rise, because line numbers move with every edit.

This adds one script, one guide, one lint table and two wiring lines. It removes no existing violation.

## Steps

### AE1: the architecture guide

- Files: new `docs/Architecture.md`: the crate graph, the kernel layer table, the hardware-access rule, the Rust safety rules with the `SAFETY` convention, and how to read and shrink the baseline. One line in the root `AGENTS.md` "Read before working" and in `kernel/AGENTS.md`, `klib/AGENTS.md` and `desktop/` (a new `desktop/AGENTS.md` with its `CLAUDE.md` import, per [guide maintenance](../.agents/skills/templeos-guide-maintenance/SKILL.md)). Its index line in `docs/README.md`.
- Invariant: every rule the script checks is stated in the guide in one sentence, with its reason; the guide states nothing the script does not check except where it says so.
- Edge cases: the guide lookup (`check_docs.py --guides`) must list the guide for `kernel/`, `klib/`, `desktop/` and `holyc/` paths; the root guide stays within its size budget.
- Acceptance: `py -I tools/scripts/check_docs.py` passes and `--guides kernel/src/pci.rs` names the guide.
- Waits for: nothing. Blocks: nothing; AE2 and AE3 cite it.

### AE2: the boundary checks

- Files: new `tools/scripts/arch_check.py` with three checks and a `--test` self-test, and a new `tools/arch/baseline.json`.
  - Crate graph: reads `cargo metadata --no-deps` and compares each crate's path dependencies with the allowed table above. A new edge fails unless the guide's table is changed in the same change.
  - Kernel layers: parses `crate::<module>` uses in `kernel/src/**/*.rs` as the probe of this plan did. The layer table lives in the script and the guide. A new upward (file, module) pair fails. A new top-level module without a layer fails.
  - Hardware access: port types, `in`/`out` instructions, `0xCF8`/`0xCFC` and `read_volatile`/`write_volatile` are allowed only in the modules the guide lists as device or arch modules. The `main.rs` self-test sites are baselined.
- Invariant: for every check, the set or count of violations in the tree is a subset of (or at most) the baseline. `--update` rewrites the baseline only when no entry grows, and prints what shrank.
- Edge cases: a file that is moved or split carries its entries to the new path (the HS1 to HS3 moves are the test case); a deleted file drops its entries; generated `klib/src/hc.rs` and `kernel/src/exports.rs` are skipped; a module declared with `#[path]` is classified by its file; `use crate::{a, b}` groups and nested `use` trees are parsed; the baseline file is sorted so two branches that shrink it merge by union.
- Acceptance: `py -I tools/scripts/arch_check.py --test` covers each check with a passing tree and a tree with one new violation. `py -I tools/scripts/arch_check.py` passes on the baseline commit.
- Waits for: decisions 5 and 7. Blocks: AE4.

### AE3: the lint ratchet

- Files: `Cargo.toml` gets `[workspace.lints]`; each member crate's `Cargo.toml` gets `[lints] workspace = true`. A new `clippy.toml` sets `allow-unwrap-in-tests = true` and `allow-expect-in-tests = true`. `tools/scripts/arch_check.py` gains a `lints` check that runs both clippy lines with `--message-format=json` and compares per-file counts with the baseline.
  - Denied outright (zero today, or trivially fixed in this step): `unsafe_op_in_unsafe_fn`, `clippy::unwrap_used`, `clippy::expect_used` (the three existing hits are fixed here), `clippy::missing_safety_doc`.
  - Warned and counted by the ratchet: `clippy::undocumented_unsafe_blocks`, `clippy::multiple_unsafe_ops_per_block` (decision 6), `clippy::cast_possible_truncation`, and every other warning the two clippy lines already print, so the existing warnings cannot grow either.
- Invariant: no file's count of a counted lint rises; denied lints have no hits outside tests.
- Edge cases: the kernel line builds for `x86_64-unknown-uefi` and the host line for the host, so one file can have different counts per line (counted per line); `#[allow]` added in a change counts as a violation of its lint unless it carries a `// reason:` comment, which the guide requires; generated files keep their allows; `tls/tests/model_live.rs` and the `#[path]` includes in `tls` and `kernel/src/acpi_span.rs` are counted under the file they include.
- Acceptance: both clippy lines and `arch_check.py` pass on the baseline commit; a test branch that adds one undocumented unsafe block to `kernel/src/pci.rs` fails `arch_check.py` and passes again after the comment is added.
- Waits for: decision 6, AE2's baseline format. Blocks: AE4.

### AE4: wiring

- Files: `tools/scripts/gate_overlap.py` lists `py -I tools/scripts/arch_check.py` in `--gates` for any change to `*.rs`, `Cargo.toml` or `clippy.toml`, and in `--focus` for the same paths; its self-test covers the selection. `.github/workflows/ci.yml` runs it after the clippy lines. `docs/Commands.md` lists it under focused checks.
- Invariant: every change that can add a violation runs the check before review and on CI.
- Edge cases: a docs-only change runs nothing new; the check needs no VM lane.
- Acceptance: `gate_overlap.py --test` passes; `gate_overlap.py --focus kernel/src/pci.rs` names `arch_check.py`; a CI run on the AE pull request shows the step.
- Waits for: AE2, AE3. Blocks: nothing.

## Gates

- AE1: `py -I tools/scripts/check_docs.py`.
- AE2: `py -I tools/scripts/arch_check.py --test` and `py -I tools/scripts/arch_check.py`.
- AE3: changes `Cargo.toml`, which `gate_overlap.py` treats as booted, so the final gates include `cargo fmt`, both clippy lines, `cargo test` and the three [kernel checks](../kernel/AGENTS.md) (`test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py`), plus `arch_check.py`. Lint levels do not change code, so a kernel gate failure is an old flake or an unrelated regression; compare with the same gate on `main`.
- AE4: `py -I tools/scripts/gate_overlap.py --test`, `check_docs.py`.
- Security review: not due. No unsafe code, parser or JIT change; the step that fixes the three unwrap and expect hits is reviewed as a normal change.

## Parallel work

- AE1 can run beside everything; it touches only docs and guides.
- AE2 and AE3 both edit `tools/scripts/arch_check.py` and the baseline, so one owner does them in order, AE2 first.
- AE3 edits every member `Cargo.toml` and the root `Cargo.toml`. It needs a quiet window on those files and runs the kernel gates alone in its checkout. No other change to a `Cargo.toml` merges during its final gate run.
- AE4 edits `gate_overlap.py` and `ci.yml`, which other coordination work touches; land it last.

## Documentation

- AE1: `docs/Architecture.md` (new), its line in `docs/README.md`, the routing lines in `AGENTS.md`, `kernel/AGENTS.md`, `klib/AGENTS.md`, and the new `desktop/AGENTS.md` and `desktop/CLAUDE.md`.
- AE2 and AE3: `docs/Commands.md` lists `arch_check.py` and `--update`; `README.md` lists `tools/arch/`.
- Decisions 1 to 7 go into section 10 of `docs/RustPort-Plan.md` as D37 with AE1.

## Issues

On "go", file one issue for AE1 and one for AE2 to AE4 as a single owner's work, in that order. AE1 does not depend on the others.

## Risks

- The baseline becomes a place to hide new violations by running `--update`. Check: `--update` refuses any growth, and the review checklist in `REVIEW.md` asks for the reason when the baseline file changes.
- Per-file counts let a change fix one violation and add another in the same file. Check: AE3's acceptance test, and the guide's rule that a changed unsafe block gets an adjacent comment.
- Clippy's counts change with a new toolchain. Check: a toolchain update runs `arch_check.py`; a rise with no source change is rebaselined in the toolchain pull request with the counts in its description.
- The layer parser misreads a `use` form and misses an upward use. Check: AE2's self-test includes grouped, nested and renamed imports.
- CI and local runs disagree because CI builds on Linux. Check: the first AE pull request compares the two outputs.

## Next actions for the user

- The user said "go" on 2026-12-18, to start after the HS3 pull request merges. AE3 then needs a quiet window on the `Cargo.toml` files.

Not checked: the lint counts for `desktop`, `tls`, `wasirt`, `select` and `hcbindgen`, and how many undocumented blocks have a nearby group comment.
