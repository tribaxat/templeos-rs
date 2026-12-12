# TempleOS Rust port

## What this project is

A rewrite of the TempleOS 5.03 kernel and HolyC compiler in Rust, so that TempleOS runs on UEFI-era x86-64 machines. TempleOS is already a 64-bit long-mode OS. The work is replacing the BIOS-era platform layer and the two ahead-of-time compiled binaries. It is not a 32-bit to 64-bit port.

Status: phases 0 to 7 and 9 to 11 are done. Phase 12's native builds, packaging, recovery and application repair are implemented. Phase 13 integration is underway in QEMU. Physical validation remains postponed (D16). See [implementation evidence](docs/Implementation-Plan.md) and the [Eve preview checkpoints](docs/Agent-Desktop-Plan.md#eve-developer-preview-1).

Accepted extension: an agent-first modern desktop and UNIX-style tools, with an expanded host-assisted development workflow followed by an agent and application toolchain inside the OS. `docs/Agent-Desktop-Plan.md` defines AD1 to AD32 and phases 9 to 14. Keep the original environment as a separate compatibility profile; new desktop/tool languages are chosen by fit rather than mandated as Rust or HolyC.

Environment: Rust stable with the `x86_64-unknown-uefi` target is in `%USERPROFILE%/.cargo/bin`, which a project hook adds to `PATH` for the Bash tool (other shells may lack it). QEMU 11.1.0 is in `C:\Program Files\qemu` (not on `PATH`); its `share/edk2-x86_64-code.fd` is the OVMF firmware. `tools/scripts/tos_ref.py` runs a HolyC file on the original TempleOS (the reference machine) in QEMU and returns its output.

## Read before working

| Need | Document |
|---|---|
| Any other document: the index of `docs/`, by area | [docs/README.md](docs/README.md) |
| Phases, architecture, decisions, risks | [docs/RustPort-Plan.md](docs/RustPort-Plan.md) |
| Agent-first desktop, modern tools, host workflow and native development | [docs/Agent-Desktop-Plan.md](docs/Agent-Desktop-Plan.md) |
| What to do next, task by task | [docs/Implementation-Plan.md](docs/Implementation-Plan.md) |
| Repository boundaries, guest apps, SDK exports and distribution images | [docs/Distribution.md](docs/Distribution.md) |
| Detailed order for the HolyC front end, steps 1.4 to 1.13 | [docs/Track-B-Front-End.md](docs/Track-B-Front-End.md) |
| Detailed order for the HolyC back end, phase 2 | [docs/Track-D-Back-End.md](docs/Track-D-Back-End.md) |
| Detailed order for the first kernel steps, 3.1 to 3.5 | [docs/Track-C-Kernel-Bring-Up.md](docs/Track-C-Kernel-Bring-Up.md) |
| Detailed order and design of the kernel services, steps 3.6 to 3.13 | [docs/Track-E-Kernel-Services.md](docs/Track-E-Kernel-Services.md) |
| Detailed order and design of phase 4, steps 4.1 to 4.13 | [docs/Track-F-TempleOS-On-UEFI.md](docs/Track-F-TempleOS-On-UEFI.md) |
| What is left of phase 4, in order | [docs/Phase-4-Remaining.md](docs/Phase-4-Remaining.md) |
| Detailed order and design of phase 5, steps 5.1 to 5.8 | [docs/Track-G-Tools.md](docs/Track-G-Tools.md) |
| What is left of phase 5, in order | [docs/Phase-5-Remaining.md](docs/Phase-5-Remaining.md) |
| Index of findings, and which files were never read | [docs/reverse-engineering/README.md](docs/reverse-engineering/README.md) |
| RedSea, `.Z`, `TOSB`, DolDoc binary records | [docs/reverse-engineering/01-ISO-and-file-formats.md](docs/reverse-engineering/01-ISO-and-file-formats.md) |
| What is on the ISO, start-up order, charter | [docs/reverse-engineering/02-Source-tree.md](docs/reverse-engineering/02-Source-tree.md) |
| Kernel behaviour to reproduce | [docs/reverse-engineering/03-Kernel.md](docs/reverse-engineering/03-Kernel.md) |
| Compiler behaviour to reproduce | [docs/reverse-engineering/04-Compiler.md](docs/reverse-engineering/04-Compiler.md) |
| DolDoc, graphics, window manager, services | [docs/reverse-engineering/05-Adam.md](docs/reverse-engineering/05-Adam.md) |
| Legacy hardware assumptions and replacements | [docs/reverse-engineering/06-Hardware-dependencies.md](docs/reverse-engineering/06-Hardware-dependencies.md) |
| HolyC language differences from C | [docs/HolyC.md](docs/HolyC.md) |

Read the document for the area you are about to touch. Do not load all of them for every task.

## Layout

The full table of paths, contents and rules is in [docs/Layout.md](docs/Layout.md). The hard rules:

- Never modify `TempleOS_v5-03.ISO`. `extracted/TempleOS/` (the original HolyC source) is a read-only reference; regenerate it with `py -I tools/scripts/redsea_extract.py TempleOS_v5-03.ISO extracted/TempleOS`.
- `tools/ree/` is a third-party clone: do not edit it. It cannot read TempleOS formats; do not spend time on it.
- `tls/` and `wasirt/` are never dependencies of `kernel`.
- Keep the base OS in one workspace. Use [the distribution guide](docs/Distribution.md) for the public app interface, shared modules, profile contents and checks. Build new external apps from the exported SDK. Keep the pinned AD17 compiler volume separate.
- `kernel` and `select` build only with `-p <crate> --target x86_64-unknown-uefi`; they are not default workspace members.
- Never edit the generated `klib/src/hc.rs` or `kernel/src/exports.rs`; see "Shell".

## Decisions already made

Accepted on 2026-12-06, with the modern-profile extension accepted on 2026-12-07. Do not reopen them without the user asking.

1. For the compatibility profile, Rust replaces `Kernel/` and `Compiler/` only. `Adam/`, `Apps/` and `Demo/` stay HolyC; Adam compiles at boot and apps/demos when loaded. The modern profile adds new desktop and tools without requiring a wholesale translation of the originals.
2. Third-party crates are limited to firmware and CPU plumbing (`uefi`, `x86_64`), and, for guest HTTPS and the signatures and digests of data from the same services, the TLS crates of D17, and, for the modern desktop's text and shapes, the font and drawing crates of D18, and, for AD19's slot digests in `klib`, the kernel and the boot selector, RustCrypto's `sha2` (D21), and, for AD17's guest toolchain, the Wild linker built for `wasm32-wasip1` (D24) and the Wasmi interpreter's 8 crates (D25). Drivers and the compiler are written in-house. Ask before adding any other dependency.
3. Floating point uses SSE2. Bit-exact results against the original x87 code are not required.
4. The compatibility display stays 640x480 in 16 colours, scaled onto GOP. The modern profile uses a separate high-resolution, full-colour display and text system.
5. The first release target is phase 4: the original desktop running in QEMU under UEFI.
6. `Print` is ported to Rust in `klib`, not compiled from the original.
7. The symbol table visible to HolyC code (`HashFind`, member metadata) is part of phase 2.
8. Register variables and the speed steps are part of phase 2.
9. The JIT tests run on a Windows host only.
10. Extend the existing host-assisted agent workflow, then add guest-native agent orchestration and workspace tools. Remote inference and explicitly identified remote builds are allowed initially; a later milestone requires local application compilation.
11. Modern tools and desktop languages remain open, selected by a working target prototype. Existing dependency approval rules remain in force. KDE and the user's Omarchy reference are interaction/workflow inspiration, not compatibility requirements.
12. Networking and protected processes are in scope for the modern profile. Unrestricted legacy HolyC stays in a separate compatibility boot profile until an explicit isolation design exists. See D10 to D14 in the main plan and AD1 to AD21 in the desktop plan.
13. Modern-profile applications are Rust, `no_std` + `alloc`, delivered as static position-independent ELF for `x86_64-unknown-none` (D15).
14. Phase 8 (real hardware, #31) is postponed and phase 9 follows phase 7. No agent writes to a physical disk, and every claim of support is for QEMU only (D16).
15. Undefined behaviour in the original HolyC is made defined by a minimal patch in `patches/` that reproduces 5.03's observed result (I44).
16. Every driver of phase 7 and every experimental runner admits only QEMU's model, in a build that sets its `KERNEL_<NAME>=qemu` variable. Any other build or device is refused.

The full text and the reasons are in section 10 of `docs/RustPort-Plan.md`: D1 to D17 are the user's decisions, and the I entries are choices made during implementation, which are open to review. Before working in an area, read its entries and its document; [docs/Decision-Index.md](docs/Decision-Index.md) maps each area to both.

The compatibility profile retains the TempleOS charter's ring 0 execution, one identity-mapped address space, cooperative scheduling and no networking. The modern profile explicitly revises those constraints through the new roadmap. Keep implementations small in both profiles. Existing kernel behavior and HolyC-boundary rules remain in force until the relevant changes are implemented and tested.

## Rules

### Source of truth

- The original HolyC source in `extracted/TempleOS/` defines correct compatibility behaviour. When compatibility docs and source disagree, source wins; then fix the doc. New modern-profile behavior follows its explicit specification and acceptance tests; do not invent reference equivalence for features absent from the original.
- Before reimplementing a function, read its original. The findings docs summarise; they do not replace reading the code. Many files were only grepped; the list is in the findings index.
- Cite originals as `Kernel/KMain.HC:216` (path inside `extracted/TempleOS/`) in commit messages and in doc updates.
- Do not guess behaviour. If the source does not settle a question, check it on the reference machine with `tos_ref.py run`, or say that it is unchecked.
- A screen that looks wrong, a demo that fails, or a review finding about HolyC behaviour is first run on the reference machine (the `ref-check` skill). Several were the original's own behaviour.

### The HolyC boundary

- Kernel structs that HolyC code touches must match `Kernel/KernelA.HH` byte for byte. Generate them with `hcbindgen` from the header. Never hand-write or reorder them. One exception stands: the GDT in `kernel/src/cpu.rs` is a hand-written array that follows `CGDT`.
- Kernel functions listed in `KernelB.HH` and `KernelC.HH` are called with the HolyC convention: all arguments on the stack, callee pops. Expose them through generated wrappers, not hand-written ones: add the name to `kernel/exports.txt`, write the function in `kernel/src/api` with the header's name and arguments, and run `sh tools/scripts/gen.sh`.
- A Rust function that HolyC code calls, and that calls back into HolyC or can throw, holds no owned value (`Vec`, `Box`, `String`) across that call: a throw drops the Rust frames without running destructors. Calls into HolyC include `MAlloc` (the HeapLog hook) and `PutS` (the key devices). Give such a value to `job::holding`, which drops it before throwing on (`strs::new_vec` and `strs::puts_vec` wrap the two common cases), or build it in HolyC's heap. This rule was broken several times (`cmp.rs`, `LexExtStr`, #174); before a commit, check every new or changed `api/*` function that calls back into HolyC for such values.
- HolyC code can read and write any memory. Do not rely on Rust invariants holding across a call into HolyC.
- Pointers from HolyC may be NULL, unaligned or overlapping. Do not pass them to `ptr::copy`, `slice::from_raw_parts` or other functions whose contract excludes that; `MemCpy` and `MemSet` use `rep movsb` and `rep stosb` for this reason. An address HolyC asks the kernel to read (debugger, unassembler) is checked and throws `'BadAddr'` instead of faulting in Rust.
- Changes to files under `Adam/`, `Apps/` or `Demo/` are limited to the hardware-touching files listed in section 5.6 of the plan, and to minimal fixes of undefined behaviour in the original (such as an uninitialised variable) where the port's compiler legitimately gives a different result. Such a fix reproduces 5.03's observed behaviour, carries a "UEFI port" comment and is listed in 5.6 (decision I44, approved 2026-12-09). Keep our patched copies outside `extracted/`.

### Rust

- `no_std` in the kernel. The compiler crate must also build and test on the host with `std`.
- Every `unsafe` block gets a `// SAFETY:` comment stating the invariant it relies on. Keep `unsafe` inside small functions with safe signatures where the HolyC boundary allows it.
- No `unwrap` or `expect` on values that come from disk, firmware tables, hardware or HolyC code. Validate at those boundaries and return an error.
- Hardware access goes through one module per device class. No port or MMIO access scattered through the kernel.
- A `global_asm!` label that Rust code names through `extern` is declared `.global`. A local label resolves only inside the object that holds the asm, and release builds may move the referring function into another codegen unit; debug links, release does not (#192).
- Keep the line count low. No abstraction, trait or generic parameter without a second user. No code "for later".
- Run `cargo fmt` and `cargo clippy` before calling a change done.

### Testing

- Crate-specific testing rules live in `holyc/CLAUDE.md` (parser corpus, differential set) and `klib/CLAUDE.md` (probes, reference lines, DolDoc output), and `tools/scripts/probes/CLAUDE.md` (DolDoc output of every probe).
- Everything that does not touch hardware gets host unit tests: RedSea, FAT32, the `.Z` codec, heap, hash tables, print formats, lexer, parser, code generation.
- Compiler correctness is checked by comparing program output against the reference machine, not by comparing machine code.
- `tools/scripts/redsea_extract.py` is an independent implementation of RedSea and `.Z`. Use its output to check the Rust versions.
- Kernel state that the original also has (control registers, descriptor tables, page table entries) is compared with the reference machine: print it there from a HolyC probe in `tools/scripts/probes/` as `ref key=value` lines, log the same lines in the kernel, and let `test_kernel_ref.py` compare. An intended difference goes into that script's `EXPECTED` table with its reason.
- A kernel change is not done until `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py` pass.
- During implementation start with `py -I tools/scripts/gate_overlap.py --focus path` and the affected feature scenario. Run the final commands from `py -I tools/scripts/gate_overlap.py --gates` once on stable inputs. A smoke boot never replaces the full gate. See [the development loop](docs/Commands.md#focused-checks).
- A kernel gate that fails is rerun on clean `main` (a worktree or `git stash push -u`) and under `TOS_QEMU_ARGS="-accel whpx"` before the change is blamed; TCG runs have failed on `main` itself. Never loosen a timing bound only to make TCG pass. The `kernel-gates` skill has the order.
- A test that exercises recursion or a cycle (macro expansion, include chains) carries a depth counter. A `cargo test` that hangs is stopped, not waited on.
- Report what was actually run. If something was not booted or not tested, say so.

### Documentation

An iteration is one completed unit of work: a feature, a fix, a refactor, a research pass. **An iteration is not finished until this check is done.** Before reporting the work as done, go through the table and update every file whose trigger applies, in the same change as the code.

| If this iteration... | Update |
|---|---|
| Learned something from the original source that the findings lack or get wrong | The matching file in `docs/reverse-engineering/` |
| Read a file listed under "Files not read in full" | Remove it from that list in `docs/reverse-engineering/README.md` |
| Completed, added, split or dropped a task | Tick or edit it in `docs/Implementation-Plan.md` |
| Finished a phase, changed its scope, or changed a "done when" condition | `docs/RustPort-Plan.md` |
| Made or changed a design decision | Section 10 of `docs/RustPort-Plan.md`. "Decisions already made" here only for a decision of the user that binds every area, or a new row of its table |
| Added, moved or removed a crate, directory, module or tool | The contents list or "Modules" in `README.md`. "Layout" here only for a top-level directory or a rule about one |
| Added or changed a build, test or run command | `docs/Commands.md` |
| Changed project status (toolchain installed, first code, phase reached) | "Status" at the top of this file |
| Introduced a convention others must follow, or found a rule here to be wrong | "Rules" here |
| Took a screenshot that shows the UI (a new screen, window, app or visible change) | Add it to `docs/screenshots/` with `py -I tools/scripts/shots.py add AREA IMAGE...`. Keep the `YYYY-MM-DD-HHMMSS` filename prefix and the gallery in newest-first order. |
| Patched a HolyC file | Section 5.6 of `docs/RustPort-Plan.md` |
| Changed a file format or the HolyC boundary | `docs/reverse-engineering/01-ISO-and-file-formats.md` or `04-Compiler.md` |
| Added, renamed or removed a document or a project skill | Its line in `docs/README.md`, or its row in "Skills to use" here |

- `py -I tools/scripts/check_docs.py` must pass before a pull request merges: every document is linked from `docs/README.md`, every project skill from this file, and every path a guide names exists. The merge hook runs it on the head of the pull request and refuses the merge when it fails.
- If no trigger applies, change nothing. Do not edit docs just to show activity.
- Keep this file small and rarely changed: every session loads it, and loads it again each time it changes. Detail belongs in `docs/` and `README.md`; a pull request edits this file only for a trigger above that names it.
- In the final report of each iteration, state which docs were updated, or that none needed it.
- Docs describe the current state, not the history. Replace outdated text; do not append change logs.
- Write docs in plain, complete sentences.
- `CLAUDE.md`, `README.md` and `docs/` are tracked. Edit them in the task's own checkout and include relevant changes in its commit. Older checkouts may still have local-only copies and `.git/info/exclude` entries; preserve those copies when bringing the tracked documentation in. `.github/README.md` is the public project overview. Reference sources and VM images remain local to the main checkout. Local memory notes describing guides and plans as untracked predate their publication; these rules take precedence.
- Plan items carry stable prefixed IDs (G1, D3, F6). When the user names a bare number, quote back the item meant before starting work.
- When the user asks for a plan or report "as md", write it as a file in `docs/`.

### Shell

- The Bash tool mangles backslashes in heredocs, `sed -i` scripts and `-c` one-liners (NUL, BEL and form-feed bytes, split string literals). The project hook `.claude/hooks/guard.py` refuses such commands. Write the text, or a script that holds it, with the Write or Edit tool, and run scripts as `py -I file.py`.
- Paths and values in docs or config are written with Write or Edit too; a shell-written Windows path lost its backslashes once.
- Files are LF. A Python script that writes a file opens it with `newline="\n"`.
- In PowerShell, a multi-line commit message goes into a file and `git commit -F <file>`.
- HolyC sources hold control bytes (0x1F shifted spaces, DolDoc markers) that `cat` hides; inspect them with `xxd` or `od -c` when text looks garbled.
- Regenerate `klib/src/hc.rs` and `kernel/src/exports.rs` only with `sh tools/scripts/gen.sh`: redirecting the generator straight onto a file the build needs empties it.

### Code search

- Use CodeGraph in checkouts with a `.codegraph/` index. When it is absent, skip CodeGraph. The user decides whether to index a checkout.
- After a pull or rebase in an indexed checkout, run `codegraph sync .`.
- In an indexed checkout use `codegraph_explore` (MCP) or `codegraph explore "<symbols or question>"` before grep for "where is X" and "who calls X" questions.
- CodeGraph indexes Rust and Python only. It does not read HolyC, so the original source in `extracted/TempleOS/` is still searched with grep or the `Explore` agent.

### Git and shipping

- Never work on `main`. Fetch, then branch from `origin/main`. Rebase on `origin/main` before the PR; the member lists of `Cargo.toml` and `Cargo.lock` conflict when branches add crates.
- Before a long gate run (`test_kernel.py`, the suite, the multicore sets), rebase, then run `py -I tools/scripts/gate_overlap.py`. An open pull request that shares gated files with the branch merges first, or is held until the branch merges. Pull requests that share only ungated files (`docs/`, `*.md`, `.github/`, `.claude/`, `.codex/`, `tools/prototypes/`) keep merging.
- A finished long gate run is not rerun because of a rebase. After a late rebase, `py -I tools/scripts/gate_overlap.py --gated <gated commit>` tells whether the run stands; the `kernel-gates` skill has the short check that applies when it does not.
- `docs/Implementation-Plan.md` and `docs/RustPort-Plan.md` merge by union on this machine (`merge=union` in the shared `.git/info/attributes`). After a rebase that touched them, read their diff for a line that now appears twice or in two versions.
- A red CI run is read before the pull request merges. A failure the pull request caused is fixed in it; one it did not cause is filed as a GitHub issue that the pull request names. It is never left as a red run alone.
- `docs/` is in a local exclude list that the main checkout needs. Stage a changed doc with `git add -u <path>` and a new one with `git add -f <path>`.
- Stage only the files of this task; other sessions may have changes in the same checkout.
- Shipping, when the user asks for it ("create PR, merge, delete branch"), follows the `ship` skill: the gates, the pull request, the merge at the head the gates ran on, branch and worktree cleanup. The local gates are the checks; the GitHub workflows repeat the host-only ones and are advisory. Built-in commands such as `/ship` do nothing in T3 Code sessions.
- Every final report ends with the branch, the commits, the PR and merge state, and a short list of what is left for the user to do.

### Definition of done

Before reporting work as done, in this order:

1. The gates of "Testing" that apply, plus `cargo fmt` and both `cargo clippy` lines. Long gates run in the background while the next steps proceed.
2. `code-review` on the diff; fix what it finds (after checking HolyC claims on the reference machine).
3. `security-review` when `unsafe` code, a parser of disk or firmware data, or the JIT changed.
4. `simplify`, then `ponytail:ponytail-audit` at the end of a phase or a large change.
5. The "Documentation" check, with `py -I tools/scripts/check_docs.py`.

The report names which of these ran and which were skipped.

### Parallel work and delegation

- Concurrent `run_kernel.py` boots in one checkout are safe: each has its own directory under `target/runs/`. Concurrent builds share `target/x86_64-unknown-uefi`, so a session that builds other `KERNEL_FAULT` or `KERNEL_TRACE` settings works in its own worktree.
- At most two delegated tasks run at once: every delegate that failed so far died on the account's usage limit, not on its task.
- Each delegate owns disjoint files; the parent alone edits shared files such as `klib/src/lib.rs` and `kernel/exports.txt`, and makes reference outputs the delegates need.
- A delegate does not read this file reliably. Write its brief with the `delegate-brief` skill, which holds the blocks to repeat; after a delegate fails, check which of its files landed before redoing it.
- Run long checks in the background while working on docs or review. Allow about ten minutes for `test_kernel.py` and up to two hours for the suite.

### Safety of the working machine

- Never write to a physical disk, partition or the host's EFI partition. All disk and boot testing happens in QEMU against image files.
- Ask before installing toolchains or system software.

## Skills to use

The review skills and their order are in "Definition of done". Codex discovers the project procedures through `.agents/skills/` as described in [AGENTS.md](AGENTS.md). The shared skills are in `.claude/skills/`; each holds a procedure, and the rules it applies stay in this file. Besides the review skills:

| Situation | Skill or note |
|---|---|
| Starting a new piece of a phase | `caveman:lean-build` |
| Small fix or behaviour change | `caveman:surgical-patch` |
| Choosing and running gates, a gate that fails, a late rebase | [kernel-gates](.claude/skills/kernel-gates/SKILL.md) |
| Kernel hang, reset, triple fault, memory corruption | [debug-hung-kernel](.claude/skills/debug-hung-kernel/SKILL.md); rebuild the image before sampling it |
| What the original does: a screen that looks wrong, a review finding about HolyC, a ported function | [ref-check](.claude/skills/ref-check/SKILL.md) |
| Reporting work as done, creating a pull request, merging | [ship](.claude/skills/ship/SKILL.md) |
| Briefing a delegate, a subagent or a reviewer | [delegate-brief](.claude/skills/delegate-brief/SKILL.md) |
| Coordinating the T3 backlog, or working under its coordinator | [coordinator](.claude/skills/coordinator/SKILL.md) and [docs/Coordination-Policy.md](docs/Coordination-Policy.md) |
| Finding where something lives in the original source | The `Explore` agent |
| Commit messages | `caveman:caveman-commit` |

## Commands

Every command, with what it does and how long it takes, is in [docs/Commands.md](docs/Commands.md). Read it before running a gate you have not run before. The everyday ones:

```sh
cargo fmt && cargo clippy --all-targets && cargo test
cargo clippy -p kernel --target x86_64-unknown-uefi
py -I tools/scripts/test_kernel.py        # fifteen boots, allow 10 minutes
py -I tools/scripts/test_kernel_ref.py    # about 40 seconds, needs vm/ref-base.img
py -I tools/scripts/test_kernel_diff.py   # one boot, about 40 seconds
py -I tools/scripts/gate_overlap.py [--gated <sha>|--gates|--test]
sh tools/scripts/gen.sh                   # the only way to regenerate hc.rs and exports.rs
```

In a worktree without `extracted/`, set `TOS_TREE` to a read-only extracted tree. Add `TOS_QEMU_ARGS="-accel whpx"` when a gate is rerun to check a failure.
