# TempleOS Rust port

## What this project is

A rewrite of the TempleOS 5.03 kernel and HolyC compiler in Rust, so that TempleOS runs on UEFI-era x86-64 machines. TempleOS is already a 64-bit long-mode OS. The work is replacing the BIOS-era platform layer and the two ahead-of-time compiled binaries. It is not a 32-bit to 64-bit port.

Status: phases 0 to 7 are done; phase 8 (real hardware) is postponed (D16). The ticks in `docs/Implementation-Plan.md` are the detailed status. The kernel boots under OVMF to the original desktop, compiles all of Adam at boot, and every program of `Apps/` reaches its first screen. Phase 5 closed on 2026-12-09. It added the suite runner, the missing names, the unassembler, line tables, the debugger with breakpoints and single step, `Cmp` as a compile check and the profiler call. On clean main `01ac06b`, `Misc/OSTestSuite.HC` ran 171 of 171 entries or skipped them on one core, BattleLines included after the I44 fix (#177). Phase 6 closed on 2026-12-09: under WHPX, the eight programs of `Demo/MultiCore` and `CPURep(TRUE)` match the original at 2 and 4 cores, the three that need no second core also at 1 core, and the suite runs every entry at 1, 2 and 4 cores, Titanium aside (I31), except BattleLines' body, skipped by user decision (#177) (`docs/P6-Acceptance.md`). Phase 7 closed on 2026-12-10: the kernel installs to and boots from a QEMU NVMe image with USB-only input, and the NVMe, AHCI, xHCI/HID, HD Audio and power acceptance runs pass on QEMU's models only (`docs/P7-Acceptance.md`). Phase 9 closed on 2026-12-10: in the modern profile on QEMU, a host-built application is loaded, contained when it faults, installed from a validated manifest onto the journaled drive C and runs again after a reboot or a cut install (`docs/AD8-Install.md`). Phase 10 closed on 2026-12-10: in the modern profile on QEMU, the desktop shell, command shell with pipelines, file and text commands, windows, editor, file browser and terminal run as protected processes (`docs/AD12-Shell.md`, `docs/AD12-Editor.md`, `docs/AD12-Terminal.md`).

Accepted extension: an agent-first modern desktop and UNIX-style tools, with an expanded host-assisted development workflow followed by an agent and application toolchain inside the OS. `docs/Agent-Desktop-Plan.md` defines AD1 to AD24 and phases 9 to 14. Phases 9 and 10 (AD5 to AD12) are implemented; phases 11 to 13 are planned. Keep the original environment as a separate compatibility profile; new desktop/tool languages are chosen by fit rather than mandated as Rust or HolyC.

Environment: Rust stable with the `x86_64-unknown-uefi` target is in `%USERPROFILE%/.cargo/bin`, which a project hook adds to `PATH` for the Bash tool (other shells may lack it). QEMU 11.1.0 is in `C:\Program Files\qemu` (not on `PATH`); its `share/edk2-x86_64-code.fd` is the OVMF firmware. `tools/scripts/tos_ref.py` runs a HolyC file on the original TempleOS (the reference machine) in QEMU and returns its output.

## Read before working

| Need | Document |
|---|---|
| Phases, architecture, decisions, risks | [docs/RustPort-Plan.md](docs/RustPort-Plan.md) |
| Agent-first desktop, modern tools, host workflow and native development | [docs/Agent-Desktop-Plan.md](docs/Agent-Desktop-Plan.md) |
| What to do next, task by task | [docs/Implementation-Plan.md](docs/Implementation-Plan.md) |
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

| Path | Content | Rule |
|---|---|---|
| `TempleOS_v5-03.ISO` | Original image | Never modify |
| `extracted/TempleOS/` | Original HolyC source, 651 files | Read-only reference. Regenerate with `py -I tools/scripts/redsea_extract.py TempleOS_v5-03.ISO extracted/TempleOS` |
| `Cargo.toml` | Cargo workspace | Members: `holyc`, `hcbindgen`, `klib`, `kernel`, `select`, `tls`, `wasirt`. All but `kernel` and `select` are default members, so plain `cargo test` and `cargo clippy` skip them |
| `holyc/` | HolyC compiler, a `no_std` + `alloc` library crate. Front end: `lex`, `prs`, `exp`, `stmt`, `sym`. Back end: `enc` (encoder), `codegen`, `run` (code heap, slots, thunks, the `Host` interface), `svc` (compiler services HolyC calls). `uasm`: the unassembler | Must build for the host and for `x86_64-unknown-uefi`. `tests/corpus.rs` runs it over `extracted/TempleOS`; `tests/diff.rs` with `tests/host/` (Windows x86-64 only) runs `tests/diff/*.HC` and compares with `*.txt`; `tests/asm.rs` and `tests/uasm.rs` compare the assembler and unassembler with `tests/ref/`, printed by `tools/scripts/probes/AsmRef.HC` and `UAsmRef.HC` |
| `klib/` | `no_std` + `alloc` kernel library ported from HolyC, everything that needs no hardware, with the generated structs in `src/hc.rs`. `README.md` lists the modules | Used by `holyc` and `kernel`. `src/hc.rs` is generated: never edit it, regenerate it (see "Commands"). Each module's tests recompute `tests/ref/*.txt`, printed on the reference machine by `tools/scripts/probes/*Ref.HC` |
| `hcbindgen/` | Host binary and library: HolyC class definitions to `#[repr(C, packed)]` Rust structs and constants, with size and offset assertions | `tests/reference.rs` compares its layouts with `tests/ref_layouts.txt`, printed on the reference machine by `tests/ref_layouts.HC` |
| `kernel/` | The Rust kernel, a `no_std` UEFI application: one module per device class in `kernel/src/`, and what HolyC code calls in `kernel/src/api/`. `README.md` lists the modules | Builds only with `-p kernel --target x86_64-unknown-uefi`. Port and control-register access stays inside the module that owns the device |
| `select/` | The AD19 boot selector, a second `no_std` UEFI application (`docs/AD19-Update.md`) | Builds only with `-p select --target x86_64-unknown-uefi`. Crates: `uefi`, and `sha2` through `klib` (D21), nothing else. Writes only in a `KERNEL_NVME=qemu` build, to QEMU's NVMe disk with exactly the layout (D16) |
| `tls/`, `.cargo/config.toml` | The TLS client crate of guest applications (D17), and the cargo settings of its `x86_64-unknown-none` build | Never a dependency of `kernel`. Applications still link with plain `rustc` (D15); see `docs/AD13-TLS.md` |
| `wasirt/` | The WASI layer of the AD17 runtime (`tools/apps/wasi.rs`), over Wasmi (D25) | Never a dependency of `kernel`; built like `tls`, and the runtime links with plain `rustc` (I105); see `docs/AD17-WASI.md` |
| `kernel/exports.txt` | The kernel functions and globals HolyC code can reach, by name | `kernel/src/exports.rs` is generated from it: never edit that file, run `sh tools/scripts/gen.sh`. Each function is implemented under `kernel/src/api` with the name and arguments of its header declaration |
| `patches/` | Our copies of the HolyC files of plan section 5.6, and `Kernel/KernelUEFI.HH`, the header of the kernel functions the port adds; `mkimage.py` lays them over the original tree | Each change carries a comment that starts "UEFI port"; list every patched file in section 5.6 of the plan |
| `tools/scripts/` | Our own host tools. Each script documents itself in its first lines; `probes/` holds HolyC programs that print facts about the original. `guest_events.py` decodes bounded serial evidence; its contract is in `docs/AD2-Guest-Events.md` | |
| `tools/prototypes/ad5/` | AD5 application prototype: a `no_std` program built with plain `rustc` as a Windows host control, as a PE32+ image for `x86_64-unknown-uefi` and as the selected static PIE ELF for `x86_64-unknown-none` (D15); `run.py` builds, runs and inspects it, and `tools/scripts/test_ad5.py` runs the ELF in the kernel under QEMU. Evidence in `docs/AD5-Prototype.md` | Experimental: its `Svc` table is not an application ABI. Only the debug `KERNEL_AD5=qemu` runner (`kernel/src/ad5.rs`, decision I51) uses it; AD6 and AD7 define the real entry and loader |
| `vm/` | Disk images of the reference machine, not in git | Rebuild with `py -I tools/scripts/tos_ref.py make-base` |
| `tools/ree/` | Third-party clone | Do not edit. It cannot read TempleOS formats; do not spend time on it |
| `docs/` | Plan and findings | Keep current, see "Documentation" below |
| `.claude/` (local integration, when present) | Project settings for Claude Code: `settings.json` and `hooks/guard.py` (refuses shell-written text with backslashes; puts `cargo` on `PATH`) | Not included in this documentation publication. Keep the hook small; test a change with sample commands before relying on it |
| `.github/workflows/ci.yml` | GitHub Actions on pull requests that change Rust or Cargo files: `cargo fmt`, both clippy lines, `cargo test` and three host Python tests on a Linux runner | No VM, no Windows host and no extracted tree there: the kernel gates, the JIT differential test and the tests that read `extracted/` run locally only. Keep it within the account's free minutes: a Windows runner costs double |
| `AGENTS.md`, `.codex/` (local integration, when present) | Codex entry point to this shared guide, shell guard, local Rust PATH configuration and copies of the Claude project notes | Where installed, `py -I .codex/setup_local.py` prepares local config and missing notes; `py -I .codex/hooks/test_guard.py` checks the guard. These integration files are not included in this documentation publication |
| `.gitattributes` (when present) | LF line endings for every text file except reference output kept byte for byte | Preserve LF even in checkouts without this local file |

## Decisions already made

Accepted on 2026-12-06, with the modern-profile extension accepted on 2026-12-07. Do not reopen them without the user asking.

1. For the compatibility profile, Rust replaces `Kernel/` and `Compiler/` only. `Adam/`, `Apps/` and `Demo/` stay HolyC; Adam compiles at boot and apps/demos when loaded. The modern profile adds new desktop and tools without requiring a wholesale translation of the originals.
2. Third-party crates are limited to firmware and CPU plumbing (`uefi`, `x86_64`), and, for guest HTTPS and the signatures and digests of data from the same services, the TLS crates of D17, and, for the modern desktop's text and shapes, the font and drawing crates of D18, and, for AD19's slot digests in `klib`, the kernel and the boot selector, RustCrypto's `sha2` (D21), and, for AD17's guest toolchain, the Wild linker built for `wasm32-wasip1` (D24) and the Wasmi interpreter's 8 crates (D25). Drivers and the compiler are written in-house. Ask before adding any other dependency.
3. Floating point uses SSE2. Bit-exact results against the original x87 code are not required.
4. The compatibility display stays 640x480 in 16 colours, scaled onto GOP. The modern profile plans a separate high-resolution, full-colour display and text system.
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

The full text and the reasons are in section 10 of `docs/RustPort-Plan.md`: D1 to D17 are the user's decisions, and the I entries are choices made during implementation, which are open to review. Before working in one of these areas, read its entries and its document:

| Area | Decisions | Document |
|---|---|---|
| Multicore: AP start-up, Seth tasks, shared-state locks, `lock{}` | I40, I46 | `docs/P6-AP-Startup.md`, `docs/P6-Jobs-Design.md` |
| Guest serial events | I41 | `docs/AD2-Guest-Events.md` |
| NVMe | I43 | `docs/P7-DMA-Integration.md` |
| AHCI | I48 | `docs/P7-AHCI-Host.md` |
| xHCI | I45 | `docs/P7-USB-Runtime.md` |
| USB keyboards and mice | I49 | `docs/P7-HID-Integration.md` |
| HD Audio | I39, I50 | `docs/P7-Audio-Host.md`, `docs/P7-Audio-Runtime.md` |
| NVMe installer (I52, replaced by I85's layout) | I85 | `docs/P7-Install.md` |
| AD5 runner | I51 | `docs/AD5-Prototype.md` |
| Boot profile and the protected-process contract | I54 | `docs/AD6-Process-Contract.md` |
| Application loader and ABI note (AD7) | I62 | `docs/AD6-Process-Contract.md` |
| Application services: streams, files, diagnostics (AD7), large files (X1) | I63, I84 | `docs/AD7-Services.md` |
| Durable drive C, projects, checkpoints and installs (AD8) | I59, I64 | `docs/AD8-Durability.md`, `docs/AD8-Install.md` |
| Command shell, launches and stream relay (AD9) | I66, I69 | `docs/AD9-Shell-Contract.md` |
| File commands, `file_remove` and `file_rename` (AD10) | I70 | `docs/AD10-Files-Contract.md` |
| Text commands (AD10) | I71 | `docs/AD10-Text-Contract.md` |
| Modern display, windows and input (AD11), and the desktop's text and look | I57, I58, I67, I83 | `docs/AD11-Display.md`, `docs/AD11-Windows.md`, `docs/AD12-Look.md` |
| Desktop shell, widgets, clipboard, editor, file browser and terminal (AD12) | I68, I72, I73 | `docs/AD12-Shell.md`, `docs/AD12-Editor.md`, `docs/AD12-Terminal.md` |
| Networking (AD13) | I60, I74 | `docs/AD13-IP-Stack.md`, `docs/AD13-Net-Device.md` |
| Tool authority and workspaces (AD16) | I75, I77 | `docs/AD16-Policy.md` |
| TLS and HTTPS (AD13) | D17, I76 | `docs/AD13-TLS.md` |
| Model contract, adapter and credentials (AD14) | I79 | `docs/AD14-Model.md` |
| Remote builds (AD14) | I80 | `docs/AD14-Remote-Build.md` |
| Agent runtime and workspace tools (AD15), multi-file writes, resume snapshots | I81, I92, I93 | `docs/AD15-Agent.md` |
| Agent desktop panel and install confirmation (AD15) | I87 | `docs/AD15-Agent.md` |
| Claude Code bridge to the user's subscription (AD14) | I82 | `docs/AD14-Bridge.md` |
| Recoverable system updates: selector, slots, boot-state record (AD19) | D20, D21, I85 | `docs/AD19-Update.md` |
| The suite: BattleLines skipped, `ATARep`, typing after `<CTRL-ALT-T>` | I53, I42, I47 | section 10 |

The compatibility profile retains the TempleOS charter's ring 0 execution, one identity-mapped address space, cooperative scheduling and no networking. The modern profile explicitly revises those constraints through the new roadmap. Keep implementations small in both profiles. Existing kernel behavior and HolyC-boundary rules remain in force until the relevant changes are implemented and tested.

## Rules

### Source of truth

- The original HolyC source in `extracted/TempleOS/` defines correct compatibility behaviour. When compatibility docs and source disagree, source wins; then fix the doc. New modern-profile behavior follows its explicit specification and acceptance tests; do not invent reference equivalence for features absent from the original.
- Before reimplementing a function, read its original. The findings docs summarise; they do not replace reading the code. Many files were only grepped; the list is in the findings index.
- Cite originals as `Kernel/KMain.HC:216` (path inside `extracted/TempleOS/`) in commit messages and in doc updates.
- Do not guess behaviour. If the source does not settle a question, check it on the reference machine with `tos_ref.py run`, or say that it is unchecked.
- A screen that looks wrong, a demo that fails, or a review finding about HolyC behaviour is first run on the reference machine. Several were the original's own behaviour: `(U8)` casts, `throw(1)` hanging, `g1[]={...}` failing on 5.03, an empty `Budget` page, and two of seven `code-review` findings.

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

- Everything that does not touch hardware gets host unit tests: RedSea, FAT32, the `.Z` codec, heap, hash tables, print formats, lexer, parser, code generation.
- The 500 `.HC` and 7 `.HH` files from the ISO are the parser's corpus. Account for every file as parsed or rejected by a declaration rule verified on 5.03, with disjoint counts and the rejection diagnostic reported. Rejected files are not parsed successes; do not exempt files by name.
- Compiler correctness is checked by comparing program output against the reference machine, not by comparing machine code.
- `tools/scripts/redsea_extract.py` is an independent implementation of RedSea and `.Z`. Use its output to check the Rust versions.
- Kernel state that the original also has (control registers, descriptor tables, page table entries) is compared with the reference machine: print it there from a HolyC probe in `tools/scripts/probes/` as `ref key=value` lines, log the same lines in the kernel, and let `test_kernel_ref.py` compare. An intended difference goes into that script's `EXPECTED` table with its reason.
- A kernel change is not done until `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py` pass.
- `py -I tools/scripts/gate_overlap.py --gates` lists the gates the changed files of a branch need. A gate it does not list is not run for that branch: a change to `docs/`, to a crate's `tests/` directory, to a script the kernel gates do not import or to a test script alone boots nothing, and a change to `kernel/` alone skips `cargo test`. Every boot of `test_kernel.py` compiles Adam with the `holyc` crate, so a change to any crate or to `patches/` still needs all three kernel gates.
- A kernel gate that fails is rerun on clean `main` (a worktree or `git stash push -u`) and under `TOS_QEMU_ARGS="-accel whpx"` before the change is blamed. On 2026-12-07 the TCG runs (`test_kernel_diff.py` without WHPX, the `-cpu max` and `-m 256` set-ups of `test_kernel.py`) failed on `main` too; two sessions lost close to an hour each bisecting them. Never loosen a timing bound only to make TCG pass.
- A function ported into `klib` gets a probe in `tools/scripts/probes/` that prints `name(arguments)=result` lines on the reference machine, and a test that recomputes the saved lines in `klib/tests/ref/`. Floating-point results may differ in the last bits (decision 3); nothing else may. Compare floats by their bits, so NaN matches NaN.
- Probe output passes through DolDoc: `$` doubles, and the terminal document keeps about 1000 lines unless the probe calls `DocMax;` or packs several facts per line. A probe key that differs only through the probe itself is fixed or dropped, with the reason in the commit.
- A test that exercises recursion or a cycle (macro expansion, include chains) carries a depth counter. A `cargo test` that hangs is stopped, not waited on.
- A back-end change is not done until the differential set (`cargo test -p holyc --test diff`) passes. A new program gets its `.txt` from `diff_ref.py`; it prints no `$`, no addresses or times, and compiles on the original without warnings.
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
| Took a screenshot that shows the UI (a new screen, window, app or visible change) | Add it to `docs/screenshots/` with `py -I tools/scripts/shots.py add AREA IMAGE...`, which converts, names, deduplicates and lists it |
| Patched a HolyC file | Section 5.6 of `docs/RustPort-Plan.md` |
| Changed a file format or the HolyC boundary | `docs/reverse-engineering/01-ISO-and-file-formats.md` or `04-Compiler.md` |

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
- Files are LF (`.gitattributes`). A Python script that writes a file opens it with `newline="\n"`.
- In PowerShell, a multi-line commit message goes into a file and `git commit -F <file>`.
- HolyC sources hold control bytes (0x1F shifted spaces, DolDoc markers) that `cat` hides; inspect them with `xxd` or `od -c` when text looks garbled.
- Regenerate `klib/src/hc.rs` and `kernel/src/exports.rs` only with `sh tools/scripts/gen.sh`: redirecting the generator straight onto a file the build needs empties it.

### Code search

- The user chose CodeGraph for this project on 2026-12-09, for Claude and Codex alike. Each checkout and worktree keeps its own index in `.codegraph/`, which `.git/info/exclude` keeps out of git for every worktree.
- In a checkout or worktree without `.codegraph/`, run `codegraph init .` once before searching Rust or Python code (about 15 seconds). After a pull or rebase, run `codegraph sync .`.
- Then use `codegraph_explore` (MCP) or `codegraph explore "<symbols or question>"` before grep for "where is X" and "who calls X" questions.
- CodeGraph indexes Rust and Python only. It does not read HolyC, so the original source in `extracted/TempleOS/` is still searched with grep or the `Explore` agent.

### Git and shipping

- Never work on `main`. Fetch, then branch from `origin/main`. Rebase on `origin/main` before the PR; the member lists of `Cargo.toml` and `Cargo.lock` conflict when branches add crates.
- Before a long gate run (`test_kernel.py`, the suite, the multicore sets), rebase, then run `py -I tools/scripts/gate_overlap.py`. An open pull request that shares gated files with the branch merges first, or is held until the branch merges; fix that order before the run starts. Pull requests that share only ungated files (`docs/`, `*.md`, `.github/`, `tools/prototypes/`) keep merging.
- A finished long gate run is not rerun because of a rebase. After a late rebase, run `py -I tools/scripts/gate_overlap.py --gated <gated commit>`: when only ungated files changed the run stands; otherwise build the kernel, run both clippy lines and one `test_kernel_diff.py` boot. Rerun one long gate only when a conflict was in code it covers, and say why in the PR.
- `docs/Implementation-Plan.md` and `docs/RustPort-Plan.md` are edited by almost every pull request. On this machine they merge by union (`merge=union` for both paths in the shared `.git/info/attributes`), so a rebase keeps both sides instead of stopping. After a rebase that touched them, read their diff for a line that now appears twice or in two versions.
- A red CI run is read before the pull request merges. A failure the pull request caused is fixed in it. A failure it did not cause (the runner's environment, a test that depends on the host, something already broken on `main`) is filed as a GitHub issue with the run's number, the failing line and what is known about the cause, and the pull request names that issue; it is never left as a red run alone.
- `docs/` is in a local exclude list that the main checkout needs. Stage a changed doc with `git add -u <path>` and a new one with `git add -f <path>`.
- Stage only the files of this task; other sessions may have changes in the same checkout.
- Shipping, when the user asks for it ("create PR, merge, delete branch"): run the gates, open the PR, merge it at the head the gates ran on (the local gates are the checks; `.github/workflows/ci.yml` repeats the host-only ones on GitHub and is advisory), delete the branch locally and on the remote, and remove scratch worktrees.
- Built-in commands such as `/ship` do nothing in T3 Code sessions; do the steps above directly.
- Every final report ends with the branch, the commits, the PR and merge state, and a short list of what is left for the user to do.

### Definition of done

Before reporting work as done, in this order:

1. The gates of "Testing" that apply, plus `cargo fmt` and both `cargo clippy` lines. Long gates run in the background while the next steps proceed.
2. `code-review` on the diff; fix what it finds (after checking HolyC claims on the reference machine).
3. `security-review` when `unsafe` code, a parser of disk or firmware data, or the JIT changed.
4. `simplify`, then `ponytail:ponytail-audit` at the end of a phase or a large change.
5. The "Documentation" check.

The report names which of these ran and which were skipped.

### Parallel work and delegation

- Each `run_kernel.py` boot has its own directory under `target/runs/` with its own kernel, RAM disk image and `Test.HC`, so concurrent runs in one checkout no longer replace each other's boot files. Concurrent builds still share `target/x86_64-unknown-uefi`, and different `KERNEL_FAULT` or `KERNEL_TRACE` settings rebuild it; a session that builds other settings works in its own worktree.
- At most two delegated tasks run at once. Every delegate that failed so far died on the account's usage limit, not on its task, and several at once reach the limit sooner.
- Each delegate owns disjoint files; the parent alone edits shared files such as `klib/src/lib.rs` and `kernel/exports.txt`, and makes reference outputs the delegates need.
- A delegate commits work in progress early in its worktree. After a delegate fails, check which of its files landed before redoing it.
- A delegate brief repeats the rules of "Shell" above; delegates do not read this file reliably.
- Long runs (the suite, up to two hours; `test_kernel.py`, about 6 minutes) run in the background, and the session keeps working on docs or review meanwhile.

### Safety of the working machine

- Never write to a physical disk, partition or the host's EFI partition. All disk and boot testing happens in QEMU against image files.
- Ask before installing toolchains or system software.

## Skills to use

The review skills and their order are in "Definition of done". Besides those:

| Situation | Skill or note |
|---|---|
| Starting a new piece of a phase | `caveman:lean-build` |
| Small fix or behaviour change | `caveman:surgical-patch` |
| Kernel hang, triple fault, memory corruption | The memory note `debugging-hung-kernel` (QEMU monitor sampling, `target/kernel.map`, `KERNEL_TRACE`, DR0 watchpoints under TCG); rebuild the image before sampling it |
| Finding where something lives in the original source | The `Explore` agent |
| Commit messages | `caveman:caveman-commit` |

## Commands

Every command, with what it does and how long it takes, is in [docs/Commands.md](docs/Commands.md). Read it before running a gate you have not run before. The everyday ones:

```sh
cargo fmt && cargo clippy --all-targets && cargo test
cargo clippy -p kernel --target x86_64-unknown-uefi
py -I tools/scripts/test_kernel.py        # fifteen boots, about 6 minutes
py -I tools/scripts/test_kernel_ref.py    # about 40 seconds, needs vm/ref-base.img
py -I tools/scripts/test_kernel_diff.py   # one boot, about 40 seconds
py -I tools/scripts/gate_overlap.py [--gated <sha>|--gates|--test]
sh tools/scripts/gen.sh                   # the only way to regenerate hc.rs and exports.rs
```

In a worktree without `extracted/`, set `TOS_TREE` to a read-only extracted tree. Add `TOS_QEMU_ARGS="-accel whpx"` when a gate is rerun to check a failure.
