# TempleOS Rust port

## What this project is

A rewrite of the TempleOS 5.03 kernel and HolyC compiler in Rust, so that TempleOS runs on UEFI-era x86-64 machines. TempleOS is already a 64-bit long-mode OS. The work is replacing the BIOS-era platform layer and the two ahead-of-time compiled binaries. It is not a 32-bit to 64-bit port.

Status: phases 0 to 6 are done. The ticks in `docs/Implementation-Plan.md` are the detailed status. The kernel boots under OVMF to the original desktop, compiles all of Adam at boot, and every program of `Apps/` reaches its first screen. Phase 5 closed on 2026-12-09. It added the suite runner, the missing names, the unassembler, line tables, the debugger with breakpoints and single step, `Cmp` as a compile check and the profiler call. On clean main `01ac06b`, `Misc/OSTestSuite.HC` ran 171 of 171 entries or skipped them on one core, BattleLines included after the I44 fix (#177). Phase 6 closed on 2026-12-09: under WHPX, the eight programs of `Demo/MultiCore` and `CPURep(TRUE)` match the original at 2 and 4 cores, the three that need no second core also at 1 core, and the suite runs every entry at 1, 2 and 4 cores, Titanium aside (I31), except BattleLines' body, skipped by user decision (#177) (`docs/P6-Acceptance.md`).

Accepted extension: an agent-first modern desktop and UNIX-style tools, with an expanded host-assisted development workflow followed by an agent and application toolchain inside the OS. `docs/Agent-Desktop-Plan.md` defines AD1 to AD21 and phases 9 to 13. These capabilities are planned, not implemented. Keep the original environment as a separate compatibility profile; new desktop/tool languages are chosen by fit rather than mandated as Rust or HolyC.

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
| `Cargo.toml` | Cargo workspace | Members: `holyc`, `hcbindgen`, `klib`, `kernel`. All but `kernel` are default members, so plain `cargo test` and `cargo clippy` skip the kernel |
| `holyc/` | HolyC compiler, a `no_std` + `alloc` library crate. Front end: `lex`, `prs`, `exp`, `stmt`, `sym`. Back end: `enc` (encoder), `codegen`, `run` (code heap, slots, thunks, the `Host` interface), `svc` (compiler services HolyC calls). `uasm`: the unassembler | Must build for the host and for `x86_64-unknown-uefi`. `tests/corpus.rs` runs it over `extracted/TempleOS`; `tests/diff.rs` with `tests/host/` (Windows x86-64 only) runs `tests/diff/*.HC` and compares with `*.txt`; `tests/asm.rs` and `tests/uasm.rs` compare the assembler and unassembler with `tests/ref/`, printed by `tools/scripts/probes/AsmRef.HC` and `UAsmRef.HC` |
| `klib/` | `no_std` + `alloc` kernel library ported from HolyC, everything that needs no hardware: `hc` (the generated structs), `mem` (heap), `que` (queues, FIFOs, bit operations), `hash` (hash tables, `Define` lists), `str`, `scan`, `date`, `qsort`, `math`, `acpi` (table parser), `install` (the installer's GPT, FAT32 ESP and RedSea data layout), `kbd` (scan-code decoding), `elf` (the D15 static PIE ELF checker and relocator, used only by the experimental AD5 runner), `profile` (the boot-profile choice, I54), `sys`, `uaccess`, `handle` and `chan` (the modern profile's version-1 call numbers and errors, user-range check, handle table and channel queues, AD6), and `StrPrintJoin` in `lib.rs` | Used by `holyc` and `kernel`. `src/hc.rs` is generated: never edit it, regenerate it (see "Commands"). Each module's tests recompute `tests/ref/*.txt`, printed on the reference machine by `tools/scripts/probes/*Ref.HC` |
| `hcbindgen/` | Host binary and library: HolyC class definitions to `#[repr(C, packed)]` Rust structs and constants, with size and offset assertions | `tests/reference.rs` compares its layouts with `tests/ref_layouts.txt`, printed on the reference machine by `tests/ref_layouts.HC` |
| `kernel/` | The Rust kernel, a `no_std` UEFI application. Modules: `serial` (COM1 log), `boot` (firmware data, `ExitBootServices`), `cpu` (GDT, TSS, IDT, interrupt stubs, fault dumps), `paging`, `mem` (pools, Adam's heap, Rust allocator), `console` (frame buffer: raw text and the desktop's 16-colour image), `acpi`, `apic` (8259 mask, local APIC, IOAPIC), `timer` (HPET, tick), `task` (scheduler, exceptions, `<CTRL-ALT>` events), `kbd` (i8042, keyboard, messages, USB keyboard queues drained by the timer tick), `ms` (PS/2 mouse, USB mouse packets), `pci` (configuration ports), `dma` (the shared DMA reservation), `nvme` (the NVMe driver: QEMU's model in a `KERNEL_NVME=qemu` build, refused otherwise; its disk is drive C through `klib::dsk`'s hardware dispatch), `install` (the NVMe installer of decision 24), `ahci` (the AHCI driver: QEMU's ICH9 model in a `KERNEL_AHCI=qemu` build, one SATA disk, refused otherwise; same dispatch as `nvme`), `usb` (QEMU-only xHCI enumeration in a debug `KERNEL_USB=qemu` build, and the interrupt-IN pipes of HID boot keyboards and mice), `hda` (one bounded HD Audio tone on QEMU's `intel-hda` in a debug `KERNEL_HDA=qemu` build), `snd` (PC speaker), `ad5` (EXPERIMENTAL: in a debug `KERNEL_AD5=qemu` build only, loads `/Proto.ELF` and runs it instead of `StartOS.HC`; not an application ABI), `ramdisk`, `hc` (the compiler in the kernel), `job` (jobs, filters, command lines), `api` (what HolyC code calls; `api/desk.rs`, `cmp.rs`, `dbg.rs` hold the desktop's functions, the lexer for HolyC code and the debugger subset). `build.rs` sets the image base and writes `target/kernel.map` | Builds only with `-p kernel --target x86_64-unknown-uefi`. Port and control-register access stays inside the module that owns the device |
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
2. Third-party crates are limited to firmware and CPU plumbing (`uefi`, `x86_64`). Drivers and the compiler are written in-house. Ask before adding any other dependency.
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
13. P7-audio preparation lives in the hardware-free `klib::hda` module. Its one-second, 48 kHz stereo PCM limit is a host fixture bound, not a change to the HolyC `Snd` interface or a claim of working HD Audio playback. See `docs/P7-Audio-Host.md` and decision I39.
14. APs start from the MADT and run as in the original: `mp` owns startup orchestration and the Seth/idle tasks; `apic`, `cpu` and `paging` own their hardware operations and the low-page transition. Per-core CCPU/CTSS layouts stay generated, stacks obey I37, and a timed-out AP's resources are never reused. Each checked-in AP gets a Seth and an idle task, `mp_cnt` counts them and `RLf_MP` is set; jobs, `Spawn` on a core, `MPInt` and the tick forwarded from core 0 work across cores. Shared state the port keeps where the original keeps it per task, or guards where the Rust code did not, has its own lock: the compiler (whose owner is killed or broken only between operations), the disks, `Caller`'s frame, COM1 with the raw console, and the CMOS clock; `jiffies` and `mp_cnt` are atomics in Rust code. `lock{}` locks `++`, `--`, `+=`, `-=`, `&=`, `|=` and `^=` and refuses other operators. See `docs/P6-AP-Startup.md`, `docs/P6-Jobs-Design.md` and decisions I40 and I46.
15. AD2 serial events are opt-in development instrumentation (`dev-guest-events` in Cargo's debug profile); release profiles compile emission out. The runner records them and prefers structured prompt readiness, with legacy text fallback for older kernels. See `docs/AD2-Guest-Events.md` and I41 in the main plan.
16. The NVMe driver admits only QEMU's model in a `KERNEL_NVME=qemu` build; its waits poll without yielding inside the interrupt-off disk calls; its disk reaches HolyC as a `BDT_ATA` device through `klib::dsk`'s hardware dispatch. See `docs/P7-DMA-Integration.md` and I43.
17. Undefined behaviour in the original HolyC is made defined by a minimal patch in `patches/` that reproduces 5.03's observed result. The first is `Refresh`'s uninitialised `old_full_refresh` in `Adam/WinMgr.HC` (#177). See I44.
18. Modern-profile applications are Rust, `no_std` + `alloc`, for `x86_64-unknown-none`, delivered as static position-independent ELF with relative relocations only (D15, user decision 2026-12-09). The kernel-entry ABI is left to AD6.
19. The xHCI runtime admits QEMU's model only in a debug `KERNEL_USB=qemu` build. One CPU0 service task owns bounded enumeration; device refusals disable only their slot, while controller faults quarantine DMA for the boot. See `docs/P7-USB-Runtime.md` and I45.
20. The AHCI driver admits only QEMU's ICH9 model (8086:2922 with QEMU's subsystem 1af4:1100, disk model `QEMU HARDDISK`) in a `KERNEL_AHCI=qemu` build, mounts one SATA disk through the same `klib::dsk` hardware dispatch as NVMe, polls without yielding, and takes the disk offline with its DMA quarantined on any failure. See `docs/P7-AHCI-Host.md` and I48.
21. USB boot keyboards and mice reach the existing input paths: the USB service task queues reports, the timer tick decodes keyboard reports into PS/2 set 1 bytes at interrupt level, and the mouse queue is applied at task level. Only the USB development admission build boots without an i8042, with USB input only. See `docs/P7-HID-Integration.md` and I49.
22. The HD Audio runtime admits QEMU's `intel-hda` (8086:2668 with QEMU's subsystem 1af4:1100) with one `hda-duplex` codec only, in a debug `KERNEL_HDA=qemu` build. It attaches on CPU0 before the APs, identifies the codec through the immediate-command registers before any DMA, plays one bounded tone once on Adam by polling, frees its 48 DMA pages only after a proven stop and quarantines them otherwise. `Snd` stays the PC speaker. See `docs/P7-Audio-Runtime.md` and I50.
23. The AD5 prototype runs in the kernel only in a debug `KERNEL_AD5=qemu` build: `kernel/src/ad5.rs` loads `/Proto.ELF` through `klib::elf` (D15's rules), in ring 0 without isolation, and calls it with the experimental version-1 `Svc` table instead of running `StartOS.HC`. It is not AD6's entry ABI or AD7's loader. See `docs/AD5-Prototype.md` and I51.
24. The installer `NVMeInstall()` exists only in a `KERNEL_NVME=qemu` build and writes only a blank QEMU NVMe disk (no MBR signature, model `QEMU NVMe Ctrl`, 512-byte blocks): GPT, a write-once FAT32 ESP with `BOOTX64.EFI` and `TempleOS.IMG`, and an empty RedSea data partition, drive C at the next boot. RedSea is the writable file system. The protective MBR is written last, so an interrupted install leaves a blank disk. See `docs/P7-Install.md` and I52.
25. `\Profile.TXT` on the boot volume selects the boot profile: missing or `compatibility` boots the compatibility profile unchanged, `modern` halts with a message until #38 to #40 provide protected processes, and any other content, or a file that is there but unreadable or over 64 bytes, is refused; no HolyC ever runs in the modern profile. The protected-process contract (address spaces, `syscall` ABI version 1, handles, channels, preemption, fault containment, test entry points) is `docs/AD6-Process-Contract.md`. See I54.
26. Phase 8 (real hardware, #31) is postponed and phase 9 follows phase 7 directly (D16, user decision 2026-12-10). It needs physical machines and test media the user names and authorizes; no agent writes to a physical disk. Until then every claim of support is for QEMU only.

Section 10 of the plan also lists choices made during implementation (I1 to I40 and I43 to I55: GDT selector values, no uncached alias, control register values, checked-in generated structs, pool split, tick source, interrupt routing, exceptions in Rust code, keyboard polling, generated export wrappers, cells for kernel globals, one shared compiler, the optimised `holyc` crate, symbols mirrored into hash tables, the RAM disk image, the kernel's load address, the lexer for HolyC code, Rust key devices, the display call, booting to the desktop, kernel labels, `Caller`, `Cmp` as a compile check, what passes in the suite, files lost at power-off, line tables per statement, the debugger on the faulting task's stack, callee-popped variadic `argpop` as in the original, `%p` through a callback, page-isolated task stacks, table-only ACPI reset and power-off, the P7-audio host preparation boundary, the AP startup boundary, how cores share the kernel, the AHCI development route, the QEMU-only HD Audio tone, the debug-only AD5 runner, the boot-profile file with the protected-process contract, and #38's readings of that contract: owner-tagged handles, the handle class check and child-owned spawn channels). I42 makes `ATARep` report that this kernel does not probe ATA or ATAPI ports, with its count of registered ATA and ATAPI devices, instead of trapping. I47 makes the runner type after `<CTRL-ALT-T>` only once that terminal prompts. I49 feeds USB keys through the IRQ 1 decode from the timer tick. I53 (user decision, 2026-12-09) takes BattleLines out of the suite: both runners keep its marker and skip its body, reported as `skipped: #177`. I52 is the NVMe installer. Those are open to review.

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
| Made or changed a design decision | Section 10 of `docs/RustPort-Plan.md` and "Decisions already made" here |
| Added, moved or removed a crate, directory or tool | "Layout" here and the contents list in `README.md` |
| Added or changed a build, test or run command | "Commands" here |
| Changed project status (toolchain installed, first code, phase reached) | "Status" at the top of this file |
| Introduced a convention others must follow, or found a rule here to be wrong | "Rules" here |
| Patched a HolyC file | Section 5.6 of `docs/RustPort-Plan.md` |
| Changed a file format or the HolyC boundary | `docs/reverse-engineering/01-ISO-and-file-formats.md` or `04-Compiler.md` |

- If no trigger applies, change nothing. Do not edit docs just to show activity.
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

Available now:

```sh
# Extract a RedSea ISO or MBR disk image; an optional third argument picks the MBR slot (0-3)
py -I tools/scripts/redsea_extract.py TempleOS_v5-03.ISO extracted/TempleOS
# Build a RedSea data ISO from a directory
py -I tools/scripts/redsea_mkiso.py <srcdir> <out.iso>
# Host tool tests
py -I tools/scripts/test_redsea.py
py -I tools/scripts/test_guest_events.py
# Recovery: deterministic host fixtures, then real WHPX acceptance (requires VM/cargo leases).
# Set TOS_TREE to a read-only extracted tree; the evidence directory must be new.
py -I tools/scripts/test_dev_recovery.py
py -I tools/scripts/test_dev_recovery_vm.py target/evidence/ad4-recovery
# Check a recorded recovery sample against its event/output/no-timeout specification.
py -I tools/scripts/test_dev_recovery_vm.py --check <recorded-run-directory>
# AD5 prototype on the host only: builds tools/prototypes/ad5 for Windows, x86_64-unknown-uefi and x86_64-unknown-none
# with rustc, runs the Windows control's cases, checks the map, inspects the PE32+ image with dumpbin and checks
# the ELF header against the loader rules of D15 (output in target/ad5/)
py -I tools/prototypes/ad5/run.py
# AD5 prototype in the kernel: run.py, then a debug kernel built with KERNEL_AD5=qemu boots three RAM disk images
# (normal with key a and a screenshot, missing Proto.TXT, broken ELF magic) under -accel whpx; the serial lines
# "ad5 text", "ad5 exit" and "ad5 load" are the oracle (about 2 minutes). Needs TOS_TREE or extracted/TempleOS.
py -I tools/scripts/test_ad5.py
# Pure guest event formatter tests (after cargo creates target/; no VM).
rustc --edition=2024 --test kernel/src/serial_events.rs -o target/test-serial-events.exe
./target/test-serial-events.exe
# Rust: tests (the corpus test needs extracted/TempleOS), lint, no_std build
cargo test
# Host-only production AP mailbox and deadline tests; no VM.
cargo test -p klib --test ap_startup
# Static check of the copied AP bytes after building the kernel; no VM.
py -I tools/scripts/test_ap_trampoline.py
# Reference-comparator boundary fixtures only; no VM.
py -I tools/scripts/test_kernel_ref_host.py
# Suite and multicore result parsers (skips, core-count warning, MPAdd sums, required demos); no VM.
py -I tools/scripts/test_suite_host.py
cargo fmt && cargo clippy --all-targets
cargo build --target x86_64-unknown-uefi
# Kernel: lint, then build and boot in QEMU under OVMF to the desktop. run_kernel.py prints the serial log.
# Once both terminals log "prompt" and Adam logs "Adam serves", it opens a third with <CTRL-ALT-T> and
# types "Reboot;", which ends the run (about 20 seconds with -accel whpx). With a screenshot path nothing is typed by default and the
# screen is saved at the timeout. In typed keys, bytes 0x14, 0x03 and 0x04 are <CTRL-ALT-T>, -C and -D, and 0x01 waits
# two seconds; after 0x14 the rest waits until the terminal it opened prompts (the prompt.task of the task its ctrlaltt.task event names),
# and without that prompt, or past the deadline, the run fails at stage keys and run() raises. The debugger logs "dbg prompt" when it waits
# for a line. The whole edit, build, boot, accept, evidence, keep-or-revert loop is docs/AD3-Development-Recipe.md.
# test_kernel.py boots it fifteen times (six deliberate faults, seven machine set-ups, one of them with
# -accel whpx, tools/scripts/test_jobs.HC, and the debugger driven on the desktop under -accel whpx); on the
# desktop it types RawPrint lines into a terminal and finds their output in the log (about 6 minutes).
# test_kernel_ref.py runs probes/CpuState.HC on the reference machine and compares its "ref key=value" lines
# with the kernel's (about 40 seconds). Needs vm/ref-base.img.
# Built with KERNEL_TRACE set, the kernel logs each HolyC function's address and every throw; the linker
# writes target/kernel.map, which names the Rust function a fault dump's rip lies in.
# Every boot is recorded in target/runs/<id>/: its own esp/ (kernel, RAM disk image, Test.HC), ovmf-vars.fd,
# serial.log, kernel.map, source.diff and run.json (source revision and dirty state, toolchain versions, build
# settings, QEMU command line, firmware and image hashes, typed keys, and the result or the stage that failed).
# run.json also holds guest_events: bounded decoded serial events, counters, limits and recording errors,
# recorded after the VM stops. The runner's dev-guest-events build emits bounded events; release does not.
# Once a protocol marker appears, key injection waits for validated ready/prompt counts instead of text.
# --replay boots a recorded run's kernel, image and firmware again with its QEMU arguments and keys, and
# refuses when any of them no longer has its recorded hash. Of the finished runs, the TOS_RUNS_KEEP (default 20)
# that ended last are kept, failed runs included; a run without a result is never removed.
# In a worktree without extracted/, TOS_TREE names a read-only extracted tree, for example the main checkout's
# (run_kernel.py and test_kernel_suite.py). test_run_kernel.py tests the run records without booting.
cargo clippy -p kernel --target x86_64-unknown-uefi
py -I tools/scripts/run_kernel.py [timeout-seconds] [screenshot.ppm]
# Optional Ctrl-Alt-D development trace; adds dev-debugkey-trace to dev-guest-events and records the
# environment value and build command in run.json. Only the exact value 1 enables it; default unchanged.
TOS_DEBUGKEY_TRACE=1 py -I tools/scripts/run_kernel.py [timeout-seconds] [screenshot.ppm]
# Boot profile (I54): TOS_PROFILE is written to Profile.TXT of the boot volume. compatibility, or no file, boots as
# always; modern logs that protected processes are not implemented and halts; any other value is refused.
TOS_PROFILE=modern py -I tools/scripts/run_kernel.py [timeout-seconds]
# Five boots under -accel whpx: no file, compatibility, modern, an invalid name and a 65-byte file (about 1 minute).
py -I tools/scripts/test_profile.py
# The release kernel (dev features compiled out, so no guest events; readiness uses the "prompt" text).
# TOS_RELEASE=1 makes run_kernel.py build and boot it and records profile "release" in run.json.
cargo build -p kernel --target x86_64-unknown-uefi --release
TOS_RELEASE=1 py -I tools/scripts/run_kernel.py [timeout-seconds] [screenshot.ppm]
py -I tools/scripts/run_kernel.py --replay target/runs/<id>
py -I tools/scripts/test_run_kernel.py
py -I tools/scripts/test_kernel.py
py -I tools/scripts/test_kernel_ref.py
# Multicore. TOS_SMP=<n> gives every boot of test_kernel.py "-smp <n>"; test_kernel_ref.py takes -smp from
# TOS_QEMU_ARGS for both machines. test_mp.HC (jobs, Spawn, Kill, ticks and lock{} on every core) runs as
# TOS_TEST_HC and with tos_ref.py run under the same -smp, with identical output. test_multicore.py runs every
# Demo/MultiCore program on both desktops at each core count and compares them (about 10 minutes a count).
TOS_SMP=4 py -I tools/scripts/test_kernel.py
TOS_QEMU_ARGS="-accel whpx -smp 4" TOS_TEST_HC=tools/scripts/test_mp.HC py -I tools/scripts/run_kernel.py 120
py -I tools/scripts/test_multicore.py [cores ...]
# The multicore fault and cancellation paths, one KERNEL_FAULT build each under WHPX: cmp_pause (Kill of a task inside a
# compiler operation waits for its end), ap_slow, ap_stuck and ap_noack (the Seth hand-over's fence, NMI and fail-closed
# panic); about 2 minutes.
py -I tools/scripts/test_mp_faults.py [cmp_pause|ap_slow|ap_stuck|ap_noack ...]
# Reset and power-off under -accel whpx: Reboot on -M pc and -M q35, PowerOff on both, and PowerOff refused
# with SCI_EN clear; checks the logged path and QEMU's exit code (five boots, about 2 minutes).
py -I tools/scripts/test_power.py
# NVMe on QEMU's emulated device, image files under target/ only: builds with KERNEL_NVME=qemu (the development
# admission route) and boots: read, write with flush and an out-of-range throw on the GPT fixture, a host check of the
# image, persistence in a second QEMU process, a blank disk, a default build refused at admission, a corrupt table, and
# one boot per injected fault (KERNEL_NVME_FAULT=timeout|frozen|cid|status|offline, debug builds only), about 3 minutes.
# mknvme_fixture.py makes the 64 MiB GPT and RedSea image (or a corrupt one) and checks it afterwards.
py -I tools/scripts/test_nvme.py
py -I tools/scripts/mknvme_fixture.py make|make-corrupt|check <img> [text]
# Install onto QEMU NVMe images under target/install only (KERNEL_NVME=qemu KERNEL_USB=qemu, WHPX, about 4 minutes):
# an install stopped before the MBR (KERNEL_INSTALL_FAULT=stop), its recovery, refusals with unchanged hashes, and two boots
# of the installed image alone (run_kernel.run(esp=False)) with USB input, writing C:/P7Persist.TXT gen1 then gen2.
# check_install.py reads an installed image independently (GPT, FAT32 ESP files, RedSea data) or reports blank/installed.
py -I tools/scripts/test_install.py
py -I tools/scripts/check_install.py check <img> <BOOTX64.EFI> <TempleOS.IMG> [data-out-dir] | state <img>
# AHCI on QEMU's ich9-ahci with an ide-hd image under target/ahci only, WHPX: read, write+flush, a 300 KiB multi-chunk
# file, persistence in a second QEMU process (normal); default-build refusal, corrupt GPT, blank disk, non-QEMU disk model (refusal); five
# injected faults and a failed flush via KERNEL_AHCI_FAULT=timeout|frozen|status|short|offline|flush, debug builds (faults); compat runs the
# kernel, reference and differential gates under WHPX. No argument runs normal, refusal and faults (about 6 minutes).
py -I tools/scripts/test_ahci.py [normal|refusal|faults|compat]
# QEMU-only USB enumeration, hotplug, descriptor/timeout/STALL faults and refusal; WHPX, one VM at a time.
# Requires the owner's VM and cargo leases. hid boots without an i8042 and drives the desktop, key repeat,
# <CTRL-ALT-C>, and keyboard and mouse reconnects through QMP input events to the USB devices; hid-fault
# (KERNEL_USB_FAULT=hid-error) fails the first keyboard report and types on the re-enumerated keyboard.
py -I tools/scripts/test_usb.py [normal|isolation|capacity|faults|refusal|hid|hid-fault]
# Existing kernel, reference and differential gates, all under WHPX; optional TOS_REF_BASE is read-only.
py -I tools/scripts/test_usb.py compat
# QEMU-only HD Audio tone: one WHPX boot per case with a WAV audiodev under target/hda/, checked by hda_wav.py;
# square, sine, silence, early stop, absent codec, default build, and injected timeout, frozen clock and stop faults.
py -I tools/scripts/test_hda.py [case ...]
# Before a long gate: open pull requests that share files with this branch, and the merge order to fix first (needs gh).
# After a late rebase: whether the gate run finished at <sha> still stands. --gates lists the gates the
# branch's changed files need. --test is its self-check.
py -I tools/scripts/gate_overlap.py [--gated <sha>|--gates|--test]
# The generated files: klib/src/hc.rs (from Kernel/KernelA.HH) and kernel/src/exports.rs (from kernel/exports.txt)
sh tools/scripts/gen.sh
# Which kernel symbols the HolyC code uses and the kernel does not export yet (-v prints the names)
py -I tools/scripts/gap.py [-v]
# The RAM disk image: the original tree with overlay directories laid over it. run_kernel.py builds the cache
# target/esp/TempleOS.IMG when it is missing and copies it into each run; TOS_IMAGE=new rebuilds it.
py -I tools/scripts/mkimage.py [--free MB] <out.img> <tree> [overlay ...]
# HolyC inside the kernel: TOS_TEST_HC names a file the kernel compiles and runs instead of StartOS.HC.
# test_kernel_diff.py runs the differential programs that way and compares (one boot, about 40 seconds).
# Compile errors reach the serial log only in this mode; on the desktop they appear only on screen, so
# code that needs Adam (GetI64 and the like) is checked with a screenshot instead.
TOS_TEST_HC=Prog.HC py -I tools/scripts/run_kernel.py [timeout-seconds]
py -I tools/scripts/test_kernel_diff.py [Name ...]
# HolyC back end: the differential test (DIFF=Name runs one program; outputs go to target/tmp/diff/),
# and reference outputs for programs whose .txt is missing or stale (about 15 seconds each; --all redoes all)
cargo test -p holyc --test diff
py -I tools/scripts/diff_ref.py [Name ...|--all]
# Reference machine. make-base installs the original into vm/ref-base.img once (about 4 minutes).
# run executes a HolyC file there and prints its output as DolDoc text (about 12 seconds).
py -I tools/scripts/tos_ref.py make-base
# With a shots directory, each "shot <name>" line the program writes to port 0xE9 saves the screen there.
py -I tools/scripts/tos_ref.py run Prog.HC [timeout-seconds] [shots-dir]
# Extra QEMU arguments for the reference machine come from TOS_QEMU_ARGS, for example "-accel whpx".
# The original OS test suite, split over parallel reference machines (about 15 minutes with WHPX)
TOS_QEMU_ARGS="-accel whpx -m 1024" py -I tools/scripts/tos_suite.py <workdir>
# The same chunks on the Rust kernel, one boot each (-accel whpx by default, built with KERNEL_TRACE).
# Prints each test's outcome and the throws and unbound functions logged in it; target/suite/ keeps the
# logs, result.md, the table, and shots/chunk<k>/, a screen at each closing point of each test (tos_suite.py saves the
# same under <workdir>/shots/ for comparison by eye, about 2 MB a screen). Up to about two hours; chunk numbers pick chunks (0-5, 6 is Titanium).
# TOS_SUITE_JOBS=N boots N chunks at once, each a QEMU that counts as one VM lane.
py -I tools/scripts/test_kernel_suite.py [chunk ...]
# New terminals spawned, sent text and keys, and ended in a loop, each wait with a deadline; a missed one logs the
# terminal's flags and job queues (docs/G8-Terminal-Stall.md). --ref runs it on the reference machine, --exe the
# TaskExe-before-keys case, --battle the suite's BattleLines test with the terminal's document dumped around Exit.
py -I tools/scripts/test_terminal_stall.py [--ref] [--exe|--battle] [cycles]
# --battle-suite repeats the suite's DoBattleLines step for step (with the runner's second before each DeathWait) for
# [cycles] (default 10); a stall dumps what Exit; left in the terminal's document and the job queues (issue #177).
py -I tools/scripts/test_terminal_stall.py [--ref] --battle-suite [cycles]
# The original ISO as a live CD, BIOS mode, with a window. It stops at "Install onto hard drive (y or n)?"
"C:/Program Files/qemu/qemu-system-x86_64.exe" -m 2048 -cdrom TempleOS_v5-03.ISO -boot d
```

When the kernel resets without a message, set `TOS_QEMU_ARGS="-d int,cpu_reset"` before `run_kernel.py`.
