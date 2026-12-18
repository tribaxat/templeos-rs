# Splitting the two collision hotspots

Status: HS1 merged (#725, format fix #726); HS2 merged (#727); HS3 implemented on branch `hs3-desktop-crate` (#729). Baseline `13732e3f` on `origin/main`, 2026-12-17. Decisions are recorded as D36 in section 10 of [RustPort-Plan.md](RustPort-Plan.md).

## Goal and scope

Two owners can edit different parts of the window service, or different system calls, without touching the same file, while `cargo test -p klib` and the kernel gates give the same results as before.

- In scope: moving code out of `klib/src/win.rs` (HS1) and then out of `kernel/src/proc.rs` (HS2) into submodules. Only moves; no behaviour, symbol or public path changes.
- Out of scope: splitting the `klib` crate (HS3, deferred, see decision 2), `tools/apps/agent.rs`, the generated `klib/src/hc.rs` and `kernel/src/exports.rs`, and any change to `gate_overlap.py`.

## Evidence

- `klib/src/win.rs` has 9,960 lines, the largest Rust file. It changed in 32 of the last 300 non-merge commits, more than any other code file.
- Its parts: constants and `Act`, `GLOBAL_KEYS` and `Bindings` (`klib/src/win.rs:21` to `:416`); panel, notice and launcher types (`:417` to `:556`); `Event`, `Cursor` and `Window` (`:557` to `:960`); `Keys` (`:961` to `:1109`); `Desk` (`:1148`) with one `impl Desk` of about 3,050 lines (`:1263` to `:4309`); cursor bitmaps and layout helpers (`:4315` to `:4459`); `mod tests` (`:4460`) and `mod gui56_tests` (`:9517`). The two test modules hold about 5,500 lines.
- Hunk headers over the last 300 commits: `impl Desk` 357, `mod tests` 110, `impl Window` 14, `impl Keys` 11. Almost every edit lands in the same impl block or the same test module.
- `impl Desk` falls into groups by line: panel, notices, launcher and menus (`:1329` to `:2069`); shell drawing (`:2370` to `:2690`); window lifecycle (`:2692` to `:2930`); input, focus, geometry and snapping (`:2932` to `:3653`); pointer, mouse and capture (`:3653` to `:4113`); composition (`:4114` to `:4309`).
- `docs/Modern-GUI-Roadmap.md:162` already limits GUI rows to two at a time "since all of them edit `klib/src/win.rs`".
- `kernel/src/proc.rs` has 2,623 lines and changed in 30 of the last 300 commits. It already has two submodules, `proc/window.rs` (883 lines) and `proc/workspace.rs` (1,781 lines). Hunks: `fn syscall` 39, `new_proc` 33, `run` 31, `schedule` 18, `images` 15, `settings_write` 14.
- Groups in `proc.rs`: boot and images (`:327` to `:602`); process creation, scheduling and termination (`:617` to `:1258`, with `syscall` at `:1176`); user copies and test calls (`:1259` to `:1373`); files (`:1374` to `:1660`); channels, TCP and DNS (`:1661` to `:1844`); process calls (`:1845` to `:2054`, `:2234`, `:2381` to the end); display and settings (`:2055` to `:2233`); memory (`:2260` to `:2336`). The dispatcher in `syscall` has about 61 match arms.
- Outside `proc.rs` only `kernel/src/main.rs:105` (`proc::run`) and `kernel/src/usb.rs:7` (`proc::window`) use it.
- `klib` is a dependency of `holyc` and `kernel`, so any `klib` edit rebuilds both. `gate_overlap.py:63` gates every path except `docs/`, `.github/`, `.claude/`, `.codex/`, `tools/prototypes/` and `*.md`, so splits change reservations and textual conflicts, not which gates run.
- No open pull requests on the baseline. `gate_overlap.py --plan klib/src/win.rs kernel/src/proc.rs` reports no conflicts. Focused gates: `cargo test -p klib` for `win.rs`, `py -I tools/scripts/test_kernel.py --smoke` for `proc.rs`.

Not verified:

- Compile time of `klib`, `holyc` and `kernel` before and after. Churn counts stand in for conflict counts; the ledger was not read for actual conflicts per pull request.
- Whether any `global_asm!` block or the system-call entry names `syscall` by a path that depends on its module. It is `pub extern "sysv64"` at `kernel/src/proc.rs:1176`; HS2 keeps it in `proc.rs` so the question does not arise.

## Decisions for the user

Decided on 2026-12-17:

1. Scope: both hotspots, `win.rs` first, as two pull requests in sequence.
2. The `klib` crate split (HS3) was first deferred until the ten measurements of item 21 of the [coordination policy](Coordination-Policy.md). Later on 2026-12-17 the user chose to do it after HS2 without waiting for them.
3. This plan is kept as a file in `docs/`.

4. HS1 is one pull request, so open branches rebase across `win.rs` once.
5. Each split lands in a quiet window: the coordinator dispatches no other work on the file until the split merges, because a branch that edits moved code gets a conflict Git cannot resolve by rename detection.
6. HS3 moves the desktop modules out of `klib` into a new crate, rather than moving a small core out for `holyc`.
7. HS3 steps are reviewed by the user before implementation.
8. The new crate is called `desktop`: it says what it holds and clashes with no crate, module or HolyC name in the tree. The user approved the HS3 steps below on 2026-12-17.

## Steps

### HS1: split `klib/src/win.rs`

- Files: `klib/src/win.rs` stays the module root and keeps the types, constants, `Act`, `Bindings`, `Keys`, `Window`, the `Desk` struct with its constructor and accessors, the cursor bitmaps and the layout helpers. New files under `klib/src/win/`: `panel.rs`, `shell.rs`, `life.rs`, `input.rs`, `pointer.rs` and `compose.rs`, each holding one `impl Desk` block from the groups above, and `tests.rs` and `gui56_tests.rs`. `Keys` and `Bindings` stay in the root because their private fields are read by the desk, and they changed in only 16 of the hunks measured.
- Done: `win.rs` is 1,607 lines. `cargo test -p klib` passes 915 tests before and after, 157 of them in `win`; both clippy lines report the same warnings as the baseline; sorted, unindented lines differ only by rustfmt rewrapping, the module headers and the `mod` lines. Private methods that moved became `pub(super)`, so they stay visible inside `win` and nowhere else.
- Invariants: every path `klib::win::X` that compiles today still compiles, by `pub use` where an item moves; the number of tests `cargo test -p klib` reports is unchanged; no line other than `use`, `mod` and visibility changes.
- Edge cases: a private method called from a sibling submodule needs `pub(super)`, never `pub`; a private constant moved into a child and used by the parent needs `pub(super)`; `#[cfg(test)]` stays on both test modules; the `const _: () = assert!` at `:269` moves with `GLOBAL_KEYS`; the test modules use `use super::*` and need the moved items re-exported into `win`.
- Acceptance: `cargo test -p klib` passes with the same test count as the baseline; `git diff --stat -M -C` shows only moves plus `use`, `mod` and visibility lines; `cargo clippy` shows no new warnings.
- Waits for: decisions 4 and 5. Blocks: HS2 (decision 1).

### HS2: split `kernel/src/proc.rs`

- Files: `kernel/src/proc.rs` keeps the state (`Kernel`, `Proc`, `K`, `state`, `cur`), `run`, `syscall` and the dispatcher. New files under `kernel/src/proc/`: `sched.rs` (creation, scheduling, termination and `user_fault`), `files.rs`, `net.rs` (channels, TCP, DNS), `calls.rs` (process, log, update, install and boot-slot calls and `spawn`), `prefs.rs` (display and settings; not `settings.rs`, which would clash with the imported `klib::settings`), `mem.rs` (`map_anon`, `unmap`). The user-copy helpers, the policy checks (`supervisor`, `allowed`, `listable`, `unconfined`) and `on_load_stack` stay in `proc.rs`, because every call group uses them. `proc.rs` glob-imports each submodule so the dispatcher and the siblings reach one another, and re-exports `tick` and `user_fault` for `cpu/ring3.rs`.
- Done: `proc.rs` is 868 lines. Both clippy lines report the same warnings as the baseline, all 26 `SAFETY` comments remain, and sorted, unindented lines differ only by the module headers and the `mod` and `use` lines.
- Invariants: no exported, `no_mangle` or `global_asm!` symbol changes name; every `unsafe` block keeps its `// SAFETY:` comment; `main.rs` and `usb.rs` compile unchanged.
- Edge cases: handler functions called from the dispatcher need `pub(super)`; `static mut K` and `SYSLOG` stay in `proc.rs` so no submodule owns kernel state; functions that never return (`schedule`, `finish`, `end`) keep `-> !`; a changed function order may change code layout, which the kernel gates must show is harmless.
- Acceptance: the three kernel checks pass; `git diff -M -C` shows only moves plus `use`, `mod` and visibility lines.
- Waits for: HS1 merged. Blocks: nothing.

### HS3: move the desktop modules into their own crate

Evidence, at `96c32a72`:

- `holyc` uses only `klib::hc`, `hash`, `str`, `qsort`, `pow`, `cstr` and `str_print_join`, so desktop edits rebuild it today for nothing.
- The desktop set is `win` (with `win/`), `ui`, `look`, `edit`, `term`, `pins`, `keys`, `display`, `settings` and `shell_session`: 19,857 of 72,892 `klib` lines. `display`, `settings` and `shell_session` must come along, because they use `look`, `ui`, `win` and `term`.
- No other `klib` module uses the set, apart from a test in `klib/src/prefs.rs:184` to `:192` that calls `crate::settings`. No test under `klib/tests/` uses it. The set uses only `klib` modules (`app`, `date`, `font`, `hc`, `hid`, `install`, `journal`, `kbd`, `pci`, `sys`), so there is no cycle.
- `fontdue` and `tiny-skia` are used only by `look.rs`.
- The kernel names the set on 36 lines (`klib::display` 14, `win` 8, `look` 5, `pins` 5, `ui` 1). 37 `#[path]` lines in `tools/apps/`, `tools/sdk/tos.rs` and `tls/tests/` include its files. 20 lines of `tools/scripts/*.py` and `tools/sdk/tos.rs` name their paths. Docs name `klib::<module>` 74 times in 13 files and `klib/src/<module>` 16 times.
- The kernel depends on all of it, so kernel builds and kernel gates do not get shorter. The gain is that `holyc` and the `klib` host tests no longer rebuild for desktop edits, and `gate_overlap.py` can reserve the desktop separately.

Steps, one pull request:

- **HS3a, the crate.** Create `desktop/` as a workspace and default member that depends on `klib`, `fontdue` and `tiny-skia`. `git mv` the ten files and `klib/src/win/` into `desktop/src/` unchanged. `desktop/src/lib.rs` declares them and brings the `klib` modules they use into the crate root (`use klib::{app, date, font, hc, hid, install, journal, kbd, pci, sys};`), so each `crate::font` and so on inside a moved file still resolves and every `#[path]` include keeps working. `fontdue` and `tiny-skia` move from `klib/Cargo.toml` to `desktop/Cargo.toml`, with no version change. This stays inside D18's approved scope. Move the `prefs.rs` test that calls `settings` into `desktop`.
  - Invariant: the moved files are byte-identical (`git diff -M100%` shows pure renames). The test count of `cargo test -p klib` plus that of `cargo test -p desktop` equals the baseline. No crate other than `desktop` depends on `fontdue` or `tiny-skia`.
  - Edge cases: a moved file that names a `klib` item through `crate::` needs that module in the root `use`; a `pub(crate)` item in `klib` that the set uses must become `pub`, and the plan counts them before editing; `Cargo.lock` changes only by the new member; the `[profile.dev.package.*]` lines keep working because they name packages.
- **HS3b, the users.** Kernel: add the `desktop` dependency and change the 36 `klib::<module>` lines to `desktop::<module>`. Update the 37 `#[path]` lines and the 20 script and SDK path lines. Add `desktop/` to `HOST` and to the `cargo test -p` list in `tools/scripts/gate_overlap.py:67` and `:208`, and move its `klib/src/<module>` path entries.
  - Invariant: every app that included a moved file builds to the same bytes. Check this by building the apps before and after.
  - Edge cases: a `#[path]` include that sits two or three directories deep; generated SDK kits, which are not edited but regenerated by their command; the AD17 SDK preflight.
- Acceptance: all gates below pass. `gate_overlap.py --focus desktop/src/win.rs` names `cargo test -p desktop` and not `cargo test -p holyc`. `cargo test -p holyc` does not recompile after an edit to `desktop/src/win.rs`.
- Waits for: HS2 merged and decision 8. Blocks: nothing.
- Done: `klib` 615 and `desktop` 300 tests, 915 together as before; the clippy warnings are unchanged; `fontdue` is a dependency of `desktop` only. Four guest apps build byte-identical and `AgentPanel.ELF` differs only by its panic path string `desktop/src/ui.rs` (`.rodata` 16 bytes longer, `.text` the same size). Beyond the plan, the app builds in `mkimage.py`, `distribution.py`, `test_ad6_memory.py` and `test_gui36_log.py` now build `desktop` for `fontdue` and `tiny-skia`, the host tests of `test_gui37_input.py`, `test_gui55_keys.py` and `test_gui56_pins.py` run both crates, `distribution.py` copies the shared desktop modules from `desktop/src/`, and `tools/sdk/Manifest.TXT` is regenerated for two comment lines of `tools/sdk/tos.rs`. `desktop/src/lib.rs` imports `install` and `pci` only for test and UEFI builds, where `display` uses them.

## Gates

- HS1: focused `cargo test -p klib`. Final: the commands `py -I tools/scripts/gate_overlap.py --gates` prints, `cargo fmt && cargo clippy --all-targets` and `cargo clippy -p kernel --target x86_64-unknown-uefi`, then `py -I tools/scripts/check_docs.py`.
- HS2: focused `py -I tools/scripts/test_kernel.py --smoke`. Final: `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py` from the [kernel checks](../kernel/AGENTS.md), both clippy lines, the `--gates` list and `check_docs.py`.
- HS3: focused `cargo test -p klib`, `cargo test -p desktop` and `cargo build -p kernel --target x86_64-unknown-uefi`. Final: every command `--gates` prints, which for these paths includes the three kernel checks and the app scenario scripts that build by `#[path]`, the [SDK preflight](Commands.md#focused-checks), both clippy lines and `check_docs.py`.
- Telling old failures from new: run the focused gate on the baseline commit first and keep its output. A failure present on the baseline is filed, not fixed in the split.
- Security review: not due. No new `unsafe`, parser or JIT code. The reviewer checks that moved `unsafe` blocks keep their `// SAFETY:` comments.

## Parallel work

- HS1 and HS2 run one after the other (decision 1). Each needs the whole file it splits, so neither can be shared with another owner.
- HS2 changes the kernel gates and runs alone in its checkout. Under item 9 of the coordination policy, no pull request touching `kernel/src/proc.rs` or `kernel/src/proc/` merges during its final gate run.
- While each split is open, work that does not touch its file keeps going.
- HS3's quiet window is wider: no dispatch may touch the ten moved modules, `tools/apps/`, `tools/sdk/` or the kernel lines that name them until HS3 merges. It changes the kernel gates and runs alone.

## Documentation

- HS1: `docs/Modern-GUI-Roadmap.md:162`, which limits parallel GUI rows because of `win.rs`, is rewritten to name the submodules each row touches. `README.md:120` stays valid, because the module `win` keeps its path.
- HS2: the `kernel/src/proc.rs` references in `docs/AD16-Policy.md:11` and `docs/Hard-Work-Decomposition.md:25` are pointed at the submodules that now hold the code they describe.
- HS3: add `desktop` to the contents list and "Modules" in `README.md` and move the ten modules' descriptions from the `klib` line to it. Change the 74 `klib::<module>` and 16 `klib/src/<module>` mentions in 13 docs. Point `docs/Modern-GUI-Roadmap.md:162` at `desktop/src/win/`. Note in D18 that `fontdue` and `tiny-skia` now belong to `desktop`. Update D36 with decisions 6 to 8.
- All: tick the HS step in this file. Run `codegraph sync .` after each merge.

## Issues

HS1 is #724 and HS3 is #729.

## Risks

- A branch open during the split edits code that moved. Check: `gate_overlap.py --plan` of every active reservation before the split starts.
- Moved code loses `git blame` history. Check: `git blame -C -C` on a moved function still names its original commit.
- A test module stops compiling or is skipped. Check: compare the test count to the baseline.
- HS2 changes code layout and a timing-sensitive boot changes. Check: `test_kernel_diff.py` against the baseline run.
- HS3 leaves an app including a moved file by a stale `#[path]`. Check: `grep -rn 'klib/src/(win|ui|look|edit|term|pins|keys|display|settings|shell_session)'` finds nothing, and every app scenario in `--gates` builds.
- HS3 changes what the guest SDK ships. Check: the SDK preflight and `distribution.py` output list the same files under their new paths.
- CI's rustfmt is stricter than the local 1.11.0 (#726). Check: `cargo fmt --all --check` on CI before merging.

## Next actions for the user

- Hold dispatches on `kernel/src/proc.rs` and `kernel/src/proc/` until the HS2 pull request merges.
- Hold dispatches on the desktop modules, `tools/apps/` and `tools/sdk/` until the HS3 pull request merges.

Not checked: compile times and per-PR conflict counts from the ledger.
