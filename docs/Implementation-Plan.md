# Implementation plan

Task-level plan for the approach accepted on 2026-12-06. [RustPort-Plan.md](RustPort-Plan.md) explains why; this file says what to do, in order. Tick a box when its task is done and verified.

The first release target, the original desktop in QEMU under UEFI, was reached in phase 4.

- [x] **I122 distribution tooling** — Build the four [distribution images](Distribution.md), export a standalone host SDK and package guest applications independently. AD20 release-session acceptance stays with X4.

[Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) owns the AD1 to AD35 checkboxes and [Eve preview checkpoints](Agent-Desktop-Plan.md#eve-developer-preview-1). The coordinator ledger records the active work separately.

## Status

- [x] AD27 (#490) builds [one raw GPT image](Commands.md#nvme-and-install) that boots alone in QEMU and installs onto a blank QEMU NVMe disk.
- [x] AD28 (#492) adds the [live menu](Commands.md#nvme-and-install). Adam and Eve run with NVMe unmounted. Confirming Install enables the blank-disk installer in Adam.
- [x] AD31 (#495) adds [one-boot choices](AD19-Update.md#the-selector) for Adam (`c`) and Eve (`e`) on the installed disk. Both preserve the saved default and any pending trial.
- [x] AD29 (#493) gives Try Eve a temporary RedSea drive C and the [desktop applications](Distribution.md#image-contents). The launcher, file round trip and clean reboot run from the release image alone.
- [x] AD30 (#494) lets live Eve and Adam [select a blank QEMU NVMe disk and default profile](P7-Install.md). Cancellation and refusal leave the target unchanged.

- [x] AD14 subscription selection (#540). The modern agent can use the [Codex bridge](AD14-Bridge.md) with Astra at medium effort and Fast speed. Stand-in checks cover the guest tool loop. A live subscription exchange needs separate approval.
- [x] AD14 bridge switch (I82d). The Claude bridge serves `claude-sonnet-5-5` at default effort and is the default again. `bridge_profile.py use claude|codex` switches the host listener, the `--bridge` harness default and, with `guest IMAGE`, an installed disk's bridge files.

Phases 0 to 7 and 9 to 11 are done. Phase 8 physical validation waits for Phase 14 QEMU acceptance and driver isolation for the hardware test configuration (D16, D31). The kernel boots under OVMF to the original desktop, compiles all of Adam at boot, and every program of `Apps/` reaches its first screen.

- Phase 5 closed on 2026-12-09. It added the suite runner, the missing names, the unassembler, line tables, the debugger with breakpoints and single step, `Cmp` as a compile check and the profiler call. On clean main `01ac06b`, `Misc/OSTestSuite.HC` ran 171 of 171 entries or skipped them on one core, BattleLines included after the I44 fix (#177).
- Phase 6 closed on 2026-12-09: under WHPX, the eight programs of `Demo/MultiCore` and `CPURep(TRUE)` match the original at 2 and 4 cores, the three that need no second core also at 1 core, and the suite runs every entry at 1, 2 and 4 cores, Titanium aside (I31), except BattleLines' body, skipped by user decision (#177) ([P6-Acceptance.md](P6-Acceptance.md)).
- Phase 7 closed on 2026-12-10: the kernel installs to and boots from a QEMU NVMe image with USB-only input, and the NVMe, AHCI, xHCI/HID, HD Audio and power acceptance runs pass on QEMU's models only ([P7-Acceptance.md](P7-Acceptance.md)).
- Phase 9 closed on 2026-12-10: in the modern profile on QEMU, a host-built application is loaded, contained when it faults, installed from a validated manifest onto the journaled drive C and runs again after a reboot or a cut install ([AD8-Install.md](AD8-Install.md)).
- Phase 10 closed on 2026-12-10: in the modern profile on QEMU, the desktop shell, command shell with pipelines, file and text commands, windows, editor, file browser and terminal run as protected processes ([AD12-Shell.md](AD12-Shell.md), [AD12-Editor.md](AD12-Editor.md), [AD12-Terminal.md](AD12-Terminal.md)).
- Phase 11 closed on 2026-12-11 by user decision: in the modern profile on QEMU, the guest agent creates an application from a prompt, shows its diff, builds it remotely with the build location disclosed, installs it after the user's confirmation, tests and launches it, within workspaces the kernel enforces ([AD15-Agent.md](AD15-Agent.md), [AD16-Policy.md](AD16-Policy.md)). DNS is tested by `test_ad13_dns.py` (#54).
- Phase 12 has implementation evidence for [local builds](AD17-Build.md) without a build host, [package export and restoration](AD18-Packages.md), [system rollback with project preservation](AD19-Update.md) and [repair of a faulting application](AD15-Agent.md) (#445). D26 orders AD20 next.
- Phase 13 is in progress. The [scripted AD20 chain](AD20-Product.md) passes with a fixture supervisor. The [release session](AD20-Product.md#installed-release-session) provisions the product apps, serves the workspace panel and supports export and recovery (#543). [Scripted release stability](AD20-Product.md#release-stability-at-b9464fee) passed on `b9464fee`. The [two-service switch](AD20-Product.md#two-remote-services) passed separately at `1d78242f`, completing scripted AD20 acceptance (#65). AD21 waits for phase 8 and explicit hardware authorization.
- The [combined Eve preview](AD20-Product.md#installed-eve-preview-641) exercised 13B, 13A and 13C in 22 boots on one QEMU installation at `9031ad28` (#641). Both the nested source and the Settings time zone survived reboot. The scripted model used no build host. Other Settings pages remain under #380.
- [Phase 13.5](Agent-Desktop-Plan.md#phase-135-eve-ai-independence) follows the three Phase 13 QEMU checkpoints and precedes Phase 14 QEMU acceptance. AD34.1 to AD34.6 (#622 to #627) are complete. They cover direct provider access, credentials, account settings, subscription feasibility and a live installed repair run with host services stopped.
- AD34.3 ([#624](https://github.com/AMisljenovic/templeos-rs/issues/624)) adds [native credential controls](AD15-Agent.md#native-credentials). The owner accepted it on 2026-12-18 (PR #717 and #728).
- AD34.6 ([#627](https://github.com/AMisljenovic/templeos-rs/issues/627)) runs the installed loop with direct providers and no host services: `test_ad20_release.py live` judged create, fault and repair with Anthropic and one OpenAI turn ([evidence](AD20-Product.md#direct-providers-without-host-services-627)). The offline control was observed live but not judged. The reboot control was checked only in the unbilled rehearsal.
- AD34.4 ([#625](https://github.com/AMisljenovic/templeos-rs/issues/625)) adds the [account page](AD15-Agent.md#native-credentials): provider and model choice, billing and build location, connection test and sign-out. The owner accepted it on 2026-12-18 (PR #751).
- [Phase 15](Agent-Desktop-Plan.md#phase-15-third-party-wasi-applications) has started. AD26 runs [C and Rust programs](screenshots/2026-12-13-114840-ad26-wasi-terminal.png) and [four offline tools](screenshots/2026-12-14-001345-ad26-offline-terminal.png) in Term under QEMU. See the [runner and limits](AD17-WASI.md#project-programs-ad26). Compatibility measurements and module packages follow. Browser evaluation is optional.
- [AD35](Agent-Desktop-Plan.md#ad35-first-internet-connection) is planned under D35. Prepare an image before Phase 8 (#633). Validate native Ethernet, USB Ethernet and Android tethering by device revision (#634 to #636). After AD21, verify direct cloud access and recovery (#637). Optional transport and distribution studies (#638) do not block acceptance.

- AD33 (#618), the [OpenCode host pilot](Agent-Desktop-Plan.md#retired-opencode-host-pilot), is retired. The scripted Windows-to-Eve feasibility result remains recorded.

## Change from the first plan

`Adam/Gr/GrAsm.HC` and `Adam/Gr/GrTextBase.HC` contain `asm{}` blocks and are compiled at every boot. The assembler is therefore needed in phase 4, not phase 5. It has moved.

## Phase 0: tooling and reference machine

Goal: a way to build, a way to run, and a way to ask the original system questions.

- [x] 0.1 `git init`. Ignore `target/`, `extracted/`, `tools/ree/` and the ISO. The ISO's SHA256 is already in `README.md`.
- [x] 0.2 Install Rust (stable) with the `x86_64-unknown-uefi` target. Ask the user first.
- [x] 0.3 Install QEMU and obtain OVMF firmware. Ask the user first.
- [x] 0.4 Boot the original ISO in QEMU in BIOS mode. Record the working command in `CLAUDE.md`.
- [x] 0.5 Install the original to a QEMU disk image, so the reference machine can write files that survive a shutdown. `tos_ref.py make-base` does it. The installer formats both partitions as FAT32, so the script reformats drive D as RedSea for output files.
- [x] 0.6 Extend `tools/scripts/redsea_extract.py` to read a RedSea partition from an MBR disk image. This is how results come out of the reference machine; TempleOS has no serial or network output.
- [x] 0.7 Write a host tool that builds a RedSea ISO from a directory (uncompressed, contiguous files). This is how test programs go into the reference machine. Done as `tools/scripts/redsea_mkiso.py`. TempleOS mounts its output as drive T.
- [x] 0.8 Reference harness: put a HolyC file in, boot, run it, shut down, read its output file back. One command: `py -I tools/scripts/tos_ref.py run Prog.HC`, about 12 seconds per run.
- [x] 0.9 Run `Misc/OSTestSuite.HC` on the reference machine and save what it produces. Result: 170 of the 171 tests run to their end under QEMU with WHPX; test 12, `Apps/Titanium`, stalls. Details are in [OSTestSuite-Reference.md](OSTestSuite-Reference.md).

Done when: one command runs a HolyC snippet on the original TempleOS and returns its output as text on the host.

Key presses: `sendkey` through the QEMU monitor works. `make-base` types the installer answers with fixed waits between them. A run needs one key, the boot-menu choice; everything else is started by `C:/Home/Once.HC` on the base image.

## Phase 1: HolyC front end on the host

Goal: read every HolyC file on the ISO into a syntax tree, and generate Rust structs from kernel headers.

Read first: [04-Compiler.md](reverse-engineering/04-Compiler.md), [HolyC.md](HolyC.md), `Compiler/Lex.HC`, `PrsExp.HC`, `PrsStmt.HC`, `PrsVar.HC`, `CInit.HC:287-329`.

- [x] 1.1 Cargo workspace. Crate `holyc`: a library, `no_std` with `alloc`, tested on the host.
- [x] 1.2 Source reader: split a file at the first NUL into text and binary records (format in [01](reverse-engineering/01-ISO-and-file-formats.md)). The lexer strips `$...$` markup, keeps `$$` as a dollar sign, and keeps `$IB$` and `$IS$` as tokens. A `BP=` reference to a record in another file is not carried in the token yet.
- [x] 1.3 Lexer: identifiers, numbers, strings, character constants of up to 8 bytes, nested `/* */` comments, all operators including `` ` ``, `^^` and `...`.
- [x] 1.4 Preprocessor inside the lexer: `#include`, `#define` (text only), `#if`/`#ifdef`/`#ifndef`/`#ifaot`/`#ifjit`/`#else`/`#endif`, `#assert`, `#help_index`, `#help_file`. `#exe{}` blocks are kept as tokens and insert no text; they run in phase 2 (step 2.11).
- [x] 1.5 Expression parser, using the original precedence table. Postfix casts, chained comparisons, calls without parentheses, default-argument gaps, string and character statements.
- [x] 1.6 Statement parser: `if`, `while`, `do`, `for`, `goto`, labels, `switch` with ranges, bare `case:`, `start:`/`end:` and `switch []`, `try`/`catch`, `lock{}`, `no_warn`.
- [x] 1.7 Declarations: variables with `reg`/`noreg`, functions with flags (`interrupt`, `haserrcode`, `public`, `argpop`, `noargpop`), variadics, `extern`/`import`/`_extern`/`_import`/`_intern`.
- [x] 1.8 Classes and unions: single inheritance, typed unions (`I64i union I64`), repeated `pad`/`reserved` members, member metadata, `lastclass`, `offset`, `sizeof`.
- [x] 1.9 `asm{}` blocks: capture the token stream unparsed. The assembler comes in phase 4.
- [x] 1.10 Class layout: compute member offsets and sizes. Members are packed with no padding (`PrsVar.HC:408-721`).
- [x] 1.11 Corpus test: parse all 500 `.HC` and 7 `.HH` files, following includes the way `Kernel.PRJ`, `Compiler.PRJ` and `StartOS.HC` do.
- [x] 1.12 `hcbindgen`: a host binary that turns HolyC class definitions into Rust structs and constants.
- [x] 1.13 Check layouts against the reference machine: `hcbindgen/tests/reference.rs` compares 24 kernel classes with `ref_layouts.txt`, which `ref_layouts.HC` printed there. All match.

Done when: the corpus test passes and step 1.13 matches for every class checked. Both held on 2026-12-06. The stand-ins that phase 2 must replace are marked `shortcut:` in `holyc/src/`.

## Phase 2: HolyC back end on the host

Goal: compile HolyC to x86-64 and run it inside a host test process.

Read first: `Compiler/PrsLib.HC:249-322`, `OptPass789A.HC`, `BackLib.HC`, `PrsExp.HC:394-583`, `Kernel/KExcept.HC`, `Kernel/KHashA.HC`. The working order and the design points are in [Track-D-Back-End.md](Track-D-Back-End.md).

- [x] 2.1 Executable memory on the host, declared by hand (`VirtualAlloc`). Windows only (decision D9); no Linux host is in use.
- [x] 2.2 x86-64 instruction encoder for the subset the code generator emits (`holyc/src/enc.rs`).
- [x] 2.3 Code generator, simple first: every value through the stack, no register variables. Integer operations with implicit 64-bit promotion (`holyc/src/codegen.rs`).
- [x] 2.4 Calling convention: arguments on the stack right to left, callee pops with `RET imm16`, caller pops for variadics, hidden `argc`/`argv`, result in RAX.
- [x] 2.5 Symbol tables with the original semantics: chained tables, newest entry shadows older ones, forward references through an indirect call slot.
- [x] 2.6 Statement-at-a-time execution: compile one top-level statement, run it, continue. This is `ExeCmdLine`.
- [x] 2.7 Mock kernel for tests: `Print` with the original format codes, `MAlloc`, `Free`, `PutChars`, `throw` support. `Print` is the Rust port of `StrPrintJoin` in `klib` (decision D6), not a mock.
- [x] 2.8 `F64` with SSE2, including the int/float conversion rules and `` ` `` (power).
- [x] 2.9 `switch` jump tables with relative entries, sub-switches, unchecked `switch []`.
- [x] 2.10 `try`/`catch`/`throw`, including `return` inside `try`.
- [x] 2.11 `#exe{}` and `StreamPrint`; default-argument values evaluated at declaration time.
- [x] 2.12 Class member access, sub-integer access (`i.u8[2]`), member metadata lookup at run time (decision D7).
- [x] 2.13 Differential tests: a set of HolyC programs run on both the reference harness and the new compiler; outputs must be equal. Start from the compute-only files in `Demo/`. 43 programs in `holyc/tests/diff/` match.
- [x] 2.14 Only after 2.13 is green: register variables and the peephole steps that matter for speed (decision D8). Measured on the host: `Fib(34)` plus a 10^9-step loop took 1.14 s with stack-only code and 0.71 s after this step.

Done when: the differential test set passes. Floating-point output may differ in the last digits; record each such case. Met on 2026-12-06: every program matches byte for byte, so no float differences are recorded.

## Phase 3: kernel bring-up

Goal: a Rust kernel that boots under UEFI in QEMU and runs tasks.

Read first: [03-Kernel.md](reverse-engineering/03-Kernel.md), [06-Hardware-dependencies.md](reverse-engineering/06-Hardware-dependencies.md), and the original of each piece before writing it. The order and the design of steps 3.6 to 3.13 are in [Track-E-Kernel-Services.md](Track-E-Kernel-Services.md).

- [x] 3.1 Crate `kernel` for `x86_64-unknown-uefi`. Run script: build, copy to an EFI directory, start QEMU with OVMF. Done as `tools/scripts/run_kernel.py`; `tools/scripts/test_kernel.py` boots the kernel and checks the serial log.
- [x] 3.2 Serial log on the 16550 port for debugging under QEMU.
- [x] 3.3 Before leaving firmware: GOP frame buffer details, memory map, ACPI root pointer, current time, a block of memory below 1 MB for later core start-up. Then `ExitBootServices`.
- [x] 3.4 Own GDT, IDT and fault handlers that print registers to serial. The dump on the screen is part of step 3.7, which brings the text console. The GDT keeps the original selector values (see [03-Kernel.md](reverse-engineering/03-Kernel.md)). A double fault has its own stack. The identity map has no guard pages, so a stack that overflows into mapped memory is not caught.
- [x] 3.5 Identity-mapped page tables with 2 MB pages over all RAM, the frame buffer and at least the low 4 GB. No uncached alias. CR0, CR4 and EFER are set to the original's values plus the two SSE bits, not left as the firmware had them. `tools/scripts/test_kernel_ref.py` compares 27 facts about steps 3.4 and 3.5 with the reference machine.
- [x] 3.6 Memory: block pools and per-task heap controls with the semantics of `BlkPool.HC` and `MAllocFree.HC`, including `MSize` and one contiguous code heap. The heap is `klib::mem`; its sizes match a probe on the reference machine. `kernel::mem` builds the pools from the firmware memory map and puts the Rust allocator on Adam's data heap.
- [x] 3.7 Frame-buffer text console with the original 8x8 font (`Kernel/FontStd.HC`): a port of `RawPutChar`, 80 by 60 characters, scaled by a whole number and centred. Fault dumps go to the screen too.
- [x] 3.8 ACPI table reader: MADT, HPET, MCFG, FADT. No AML. The parser is `klib::acpi`, with host tests on corrupt tables.
- [x] 3.9 Local APIC and timer giving a 1,000 Hz tick; TSC calibration. Both are measured against the HPET. A machine without a 64-bit HPET is refused until phase 8.
- [x] 3.10 Tasks: `CTask` generated by `hcbindgen`, FS and GS bases, `Spawn`, `Yield`, sleep, per-core ring, idle task, context switch with FXSAVE. The scheduler is the assembly of `Sched.HC`, without breakpoint patching and without the `<CTRL-ALT>` keys, which need the debugger and the window manager.
- [x] 3.11 Kernel library with host tests: hash tables, `Define` tables, string functions, `StrPrint` formats, `StrScan`, date and time, `QSort`, math. Each module of `klib` recomputes lines that a probe in `tools/scripts/probes/` printed on the reference machine (`klib/tests/ref/`). Not ported yet: the `Print` codes `%p`, `%P` and `%F`.
- [x] 3.12 Exceptions: `SysTry`, `SysUntry`, `throw`, `Panic`. Rust code catches through `task::try_call`. `Panic` prints and halts until the debugger of phase 5 exists.
- [x] 3.13 PS/2 keyboard through the IOAPIC, scan-code decoding and the message queue (`GetMsg`, `ScanMsg`). `JobsHndlr`, the mouse and the `<CTRL-ALT>` handlers come with steps 4.10 and 4.7.

Done when: QEMU boots to a text prompt drawn on the frame buffer, two tasks alternate with `Yield`, and the keyboard echoes. Met on 2026-12-06: `tools/scripts/test_kernel.py` checks all three in seven machine set-ups.

## Phase 4: TempleOS on UEFI (first release)

Goal: the original Adam source compiles at boot and the desktop appears.

The working order, the design and the open questions are in [Track-F-TempleOS-On-UEFI.md](Track-F-TempleOS-On-UEFI.md). It starts with the gap list of step 4.3.

- [x] 4.1 Export table: `hcbindgen exports` reads the prototypes of `KernelB.HH`, `KernelC.HH` and `CompilerB.HH` and writes, for each name of `kernel/exports.txt`, a wrapper that unpacks the HolyC argument slots and calls a typed Rust function of `kernel/src/api`. The thunk itself is written into the code heap by the back end (`Back::thunk`), so no assembly is generated. A test fails when the checked-in `kernel/src/exports.rs` is stale.
- [x] 4.2 Compiler inside the kernel: the `holyc` crate linked in, code in the task's code heap, `Fs` and `Gs` through the segment registers, the kernel's `SysTry`, `SysUntry` and `throw`, one symbol layer per task table, and a prompt that compiles and runs each line. All 43 differential programs print the reference bytes inside the kernel (`test_kernel_diff.py`). The `holyc` crate is built optimised in every profile, because unoptimised its recursion overflows a 256 KB task stack on Adam's larger functions.
- [x] 4.3 Symbol gap list: `tools/scripts/gap.py` compares what the HolyC code uses with `kernel/exports.txt` and prints the missing names by defining file. It lists no name for the desktop and none for `Apps/`; 13 names remain for phases 5 to 7 (`U`, `Un`, the ATA functions, `Fmt`, `MPInt` and others).
- [x] 4.4 RAM disk: `kernel::boot` reads `TempleOS.IMG` from the boot volume before leaving firmware, and `kernel::ramdisk` mounts it as drive B, the boot drive. `tools/scripts/mkimage.py` builds the image from `extracted/TempleOS` with the files of `patches/` laid over it.
- [x] 4.5 Block layer and RedSea on the RAM disk: `klib::dsk` and `klib::compress`, with host tests against `redsea_extract.py` and three probes on the reference machine. The kernel exports them; `#include` and `FileRead` work from HolyC code. Not ported: the disk cache, ATA, FAT32 and ISO files.
- [x] 4.6 Assembler: `holyc::asm` reads its tables from `Compiler/OpCodes.DD`; 865 instruction encodings match bytes from the reference machine (`holyc/tests/ref/Asm.txt`), three differential programs with `asm{}` pass on the host and inside the kernel, and a host test assembles `Adam/Gr/GrAsm.HC` and `Adam/Gr/GrTextBase.HC`. An operand that names a kernel global (`U64 [&rev_bits_table]`) is RIP-relative: the kernel is linked at a preferred base of 256 MB and the code pool starts no lower than 2 GB under the image, so the global is always in reach. `#assert` inside a block sees the labels defined so far.
- [x] 4.7 Display call: `FBUpdate` takes the four colour planes that `DCBlotColor4` makes (640x480, 16 colours), maps them through the VGA palette of `FBPaletteSet` and draws the 8-pixel groups that changed onto the GOP frame buffer, scaled by a whole number (`kernel::console`). The two functions and `FBPaletteGet` are declared in `patches/Kernel/KernelUEFI.HH`.
- [x] 4.8 Patched HolyC files (plan section 5.6) in `patches/`: `Adam/Gr/GrScrn.HC`, `GrPalette.HC`, `GrInitB.HC`, `StartOS.HC`, and the header `Kernel/KernelUEFI.HH`. `Mount.HC`, `DevInfo.HC` and `MakeHome.HC` stay unpatched: `DevInfo.HC` compiles against kernel labels the kernel provides, `MakeHome.HC` compiles the BIOS boot tools, which assemble, and `Mount` reaches the ATA functions only when it is called, which traps until phase 7.
- [x] 4.9 PS/2 mouse: `kernel::ms` on the i8042's second port, IRQ 12 at vector 0x2C, `MsHardDrvrInstall` as a task, `KbdMsHndlr`, `MsSet`, `MsUpdate`, `GridInit`. A wheel mouse (4-byte packets) is found under QEMU.
- [x] 4.10 Jobs and inter-task calls: `kernel::job` ports `Job.HC`, the command line tasks and `InputFilterTask`; `JobQue` runs on core 0; `Break`, `BreakLock` and `BreakUnlock`; the `<CTRL-ALT>` keys dispatch from the keyboard handler at interrupt and task level, and the scheduler acts on Del, Tab, X and C (`Sched.HC:211`); `TaskEnd` releases drive locks and job queues. `tools/scripts/test_jobs.HC` checks `Adam()`, `PopUpPrint`, `TaskExe`, `ExePrint`, messages, `<CTRL-ALT-X>`, `<CTRL-ALT-C>` and `Break` in `test_kernel.py`.
- [x] 4.11 Remaining kernel functions from the gap list: key devices (`PutKey`, `PutS` through `keydev`), `Snd` on PIT channel 2 (`kernel::snd`), PCI configuration space through ports 0xCF8 and 0xCFC (`kernel::pci`), the debugger subset without the debugger (`Caller`, `D`, `ChkPtr`, `Panic`, `Dbg`), `SrcEdLink` from the `src_link` the compiler now writes into each record, the compiler interface for HolyC (`CmpCtrlNew`, `Lex`, `LexExpression`, `ExeCmdLine` and the rest, on a `Prs` kept beside each `CCmpCtrl`), `Dir`, `DrvRep` and `PutFileLink`. `EdLite` prints the file name and returns FALSE.
- [x] 4.12 Run `StartOS.HC`: the kernel runs it in Adam after its self-checks, as `KMain.HC:213-225` does, and the desktop appears with the two terminals of `HomeSys.HC`; the first runs `Once.HC`. `test_kernel.py` boots every machine set-up to the desktop, opens a terminal with `<CTRL-ALT-T>`, types `RawPrint(500,"%d\n",6*7);` and a function call and finds the results in the serial log. From QEMU's start to the typed results takes about 20 s under WHPX and about 35 s under plain emulation, building the RAM disk excluded. A screenshot matches the reference machine's by eye, the AutoComplete window included.
- [x] 4.13 Every program of `Apps/` reaches its first screen when started from a terminal; [OSTestSuite-Reference.md](OSTestSuite-Reference.md) lists them. The demos of `Misc/OSTestSuite.HC` were not run.

Done when: QEMU with OVMF and no BIOS support shows the TempleOS desktop, a command typed in a terminal compiles and runs, and `Apps/` programs start. Met on 2026-12-07, after `code-review`, `simplify`, `security-review` and `ponytail-audit` passes over the phase.

## Phase 5: tools

Goal: `Misc/OSTestSuite.HC` runs to its end on one core, as on the reference machine, and `Demo/Asm/*` run.

The working order, the design and the open questions are in [Track-G-Tools.md](Track-G-Tools.md). Its three questions are answered (decisions I30 to I32 of the plan).

- [x] 5.1 The suite on the Rust kernel: `tools/scripts/test_kernel_suite.py` runs `OSTestSuite.HC` in chunks and records each test's result beside the reference's (G1). 121 of 171 ran; the rest are in `OSTestSuite-Reference.md`.
- [x] 5.2 The 11 names the suite's programs use and the kernel lacked (`CallerRep`, `StkRep`, `CallStkGrow`, `MemSetI64`, `IntEntrySet` with `interrupt` functions, and others), `%p` and `%P`, and the assembler routines `PUT_HEX_*`, `PUT_CHARS` and `PUT_STR` (G2).
- [x] 5.3 Unassembler: `Ui`, `U`, `Un` in `holyc` on the opcode tables of the assembler, checked line by line against the reference machine; the fault dump shows the instruction at `rip` (G3).
- [x] 5.4 Line tables: `CDbgInfo` for each function, one entry per statement (decision I33), `SrcLineNum`, `SrcEdLink`; `Uf` covers whole functions (G4).
- [x] 5.5 Debugger: a fault in HolyC code enters the original's nested command line in the faulting task (decision I34); `G`, `G2`, `Exit`, `Dbg`, `Panic`, `DbgMode`, `SingleUser`, `Dr`, `Da`, `Dm`, `Help` (G5).
- [x] 5.6 Breakpoints and single step: `BptS`, `BptR`, `BptFind`, `B`, `B2`, `S`, the scheduler's breakpoint patching, `<CTRL-ALT-d>` (G6).
- [x] 5.7 `Cmp` as a compile check without `.BIN` files, and `Load` with `LDF_JUST_LOAD` returning NULL (decision I30, G7). `test_jobs.HC` checks the error counts against the reference machine.
- [x] 5.8 The profiler call in the timer interrupt, and the rest of the suite until every test runs to its end (G8, #13). The suite result and the weak points phase 6 inherits are in [Phase-5-Remaining.md](Phase-5-Remaining.md).
- [x] 5.9 Close the phase (G9, #18). `code-review`, `security-review`, `simplify` and `ponytail-audit` ran over the phase. Their findings were fixed or given the follow-up issues #172 to #177, #179 and #184. BattleLines' stall was a port-side bug, fixed by I44 (#177). The closing suite ran on clean main `01ac06b`: 171 of 171 entries ran or were skipped on one core. [Record](G9-Close-Readiness.md).
- [x] G8-tcg (#15): isolate initial task stacks from JIT code pages (grown stacks keep the original layout, I37, #173); restore the unchanged q35 boot gate and retain debugger/profiler checks. [Measurements and validation limits](TCG-Boot-Investigation.md). The full-suite work in 5.8 remains open.
- [x] G8-lowmem (#16): retained historical controls attribute the measured failure to the #15 TCG regression; integrated 256 MiB TCG/WHPX runs and unchanged kernel/reference/differential gates pass, with independent artifact and assertion verification. No separate memory fix or timing-bound change was needed. The unrecorded December 7 WHPX failure remains unexplained. [Evidence and limits](G8-Lowmem.md). This does not complete 5.8 or phase 5.
- [x] G8-stkgrow (#13): `CallStkGrow` calls the function from a HolyC-convention entry instead of from Rust frames, and grown stacks are exactly the original's whole block (I35, I37, #173). `Demo/StkGrow.HC` prints the reference's lines at 1024 MiB. The rest of #13 remains open in 5.8.
- [x] G8-terminal (#14): the stall at a new terminal's prompt (`GetKey` slept without `TASKf_IDLE`), `ScanMsg` running the task's jobs, `BEqu`/`LBEqu` testing their `Bool` argument in full (RevFile), and `Mem32DevInit` (LightTable, `MemBIOSRep`) are repaired, with the bounded fixture `test_terminal_stall.py`. BattleLines' exit failure turned out to be a port-side bug, fixed by I44 (#177). GlblVars no longer corrupts the heap: the compiler rejects an initialised array with a zero count, as 5.03 does ([G8-Integrated-Results.md](G8-Integrated-Results.md)). Accepted with #14. [Evidence](G8-Terminal-Stall.md).

Done when: `test_kernel_suite.py` reports every test as run or skipped on one core, Titanium aside, and `Demo/Asm/*` run. Met on 2026-12-09 on clean main `01ac06b`. Chunks 1 to 6 are runs `20261209-163638-3432-0` to `20261209-164529-3432-0`. That run's chunk 0, `20261209-160334-3432-0`, failed before any test started, because the runner's typed `#include` threw `Compiler` before the suite loaded (#184). Its replacement is the separate boot `20261209-164652-15296-0`. The `code-review`, `security-review`, `simplify` and `ponytail-audit` passes over the phase came first.

## Phases 6 to 8: outline

P6-cores ([issue #19](https://github.com/AMisljenovic/templeos-rs/issues/19)) starts the APs the MADT names ([P6-AP-Startup.md](P6-AP-Startup.md)): reserved low-page trampoline, per-core resources, targeted INIT/SIPI and bounded check-in.

P6-jobs ([issue #20](https://github.com/AMisljenovic/templeos-rs/issues/20)) runs them ([P6-Jobs-Design.md](P6-Jobs-Design.md)): a Seth and an idle task per AP, `mp_cnt` and `RLf_MP`, `JobQue` and `Spawn` on any core, `MPInt`, the tick forwarded from core 0, the crash report of an AP, `LOCK` prefixes in `lock{}`, and locks for the compiler, the disks, `Caller`'s frame and the serial log (I46). `test_mp.HC` and `test_multicore.py` compare it with the original. The phase's done-when is met (#21, [P6-Acceptance.md](P6-Acceptance.md)): on 2026-12-09, under WHPX the eight programs of `Demo/MultiCore` and `CPURep(TRUE)` matched the original at 2 and 4 cores, and the three that need no second core also at 1 core. The suite ran every entry at 1, 2 and 4 cores, Titanium aside (I31), the six tests that need two cores included at 2 and 4, except BattleLines' body, which is skipped by user decision (#177, I53).

P7-pci ([shared #23 prerequisite](https://github.com/AMisljenovic/templeos-rs/issues/23)) has merged host decoders and a [shared PCI contract](P7-PCI-Host.md). The runtime slice adds serialized scan/probe ownership and restricted identity-MMIO cache handling; every driver below claims its controller through it.

P7-block ([issue #22](https://github.com/AMisljenovic/templeos-rs/issues/22)) has its [block-device and GPT contract](P7-Block-Readiness.md). Its host implementation is in `klib::gpt` (bounded GPT validation, 41 fixture tests), `klib::blk` (range and read-only checks, GPT compatibility drives) and `klib::dsk::gpt_drvs_add` (RedSea mounts with Rust-owned drive bounds that never auto-format a GPT disk). That document's "Acceptance status" records the evidence. The hardware dispatch, device side table, write and flush path and the virtual-disk fixture come with the first driver (P7-nvme, then P7-ahci).

P7-ahci ([issue #23](https://github.com/AMisljenovic/templeos-rs/issues/23)) has its command model in `klib::ahci` and the driver in `kernel::ahci` ([P7-AHCI-Host.md](P7-AHCI-Host.md)). In a `KERNEL_AHCI=qemu` build, QEMU's ICH9 AHCI controller is reset, one SATA disk is identified, and its GPT's RedSea partition is mounted as drive C through the same hardware dispatch as NVMe. Reads, writes with flush, a request split over several 128 KiB bounce transfers, persistence across two QEMU processes, refusal in the default build, a corrupt table, a blank disk and five injected faults pass on image files (`tools/scripts/test_ahci.py`). Every controller other than QEMU's model, and every controller in a default build, is refused; firmware-takeover on hardware is handed to phase 8 with NVMe's.

P7-audio ([issue #27](https://github.com/AMisljenovic/templeos-rs/issues/27)) has host-tested protocol and bounded PCM helpers in `klib::hda` (decision I39). The [host slice](P7-Audio-Host.md) feeds the [kernel runtime](P7-Audio-Runtime.md) (decision I50): in a debug `KERNEL_HDA=qemu` build, `kernel/src/hda.rs` initializes QEMU's `intel-hda` with `hda-duplex`, plays one bounded 250 ms, 440 Hz tone at boot through a 48-page DMA region, proves the stop and frees the pages; `tools/scripts/test_hda.py` checks it from a WAV capture, with refusal and fault cases. Routing `Snd` to HD Audio is not done; the PC speaker stays the `Snd` device.

P7-usb ([issue #25](https://github.com/AMisljenovic/templeos-rs/issues/25)) is complete for the [QEMU-only xHCI runtime](P7-USB-Runtime.md) behind `KERNEL_USB=qemu`: shared DMA, bounded command/control processing, keyboard/mouse enumeration, device-local rejection, disconnect/reconnect and quarantine on controller faults. `test_usb.py` validates enumeration, malformed descriptor, timeout, STALL, device isolation, slot-budget refusal and default admission refusal. Independent review approved the implementation and its acceptance evidence. HID reports and USB-only debugger input belong to #26; real hardware remains refused. The `failures` selector of [#190](https://github.com/AMisljenovic/templeos-rs/issues/190) boots malformed-event, frozen-HPET, disconnect-during-transfer and reconnect-window fixtures; a slot-limit refusal is retried once after the next removal.

P7-nvme ([issue #24](https://github.com/AMisljenovic/templeos-rs/issues/24)) has its [host-tested register, queue, Identify and PRP logic](P7-NVMe-Host-Logic.md) in `klib::nvme`. The shared 1 MiB DMA reservation with per-controller caps (`kernel::dma`, `klib::dma`) and the NVMe driver (`kernel::nvme`) are implemented ([P7-DMA-Integration.md](P7-DMA-Integration.md)). In a `KERNEL_NVME=qemu` build, QEMU's emulated controller is initialised, and its GPT's RedSea partition is mounted as drive C through the hardware dispatch of `klib::dsk`. Reads, writes with flush, persistence across two QEMU processes, a corrupt table and six injected device faults (`KERNEL_NVME_FAULT`, debug builds) pass on image files (`tools/scripts/test_nvme.py`); the acceptance evidence is in P7-DMA-Integration.md, "Acceptance of #24". Every controller on hardware is refused, because no admission route proves firmware quiescence; that is handed to phase 8.

P7-hid ([issue #26](https://github.com/AMisljenovic/templeos-rs/issues/26)) is complete for the same QEMU-only route: [USB boot keyboards and mice](P7-HID-Integration.md) feed the existing key and mouse paths, with software key repeat, release on disconnect and a desktop that boots without an i8042. `test_usb.py hid` checks it. Debugger input over USB, keyboard LEDs and Pause remain outside it.

P7-install ([issue #29](https://github.com/AMisljenovic/templeos-rs/issues/29)): `NVMeInstall()` installs the compatibility profile onto a blank QEMU NVMe disk in a `KERNEL_NVME=qemu` build: a GPT, a write-once FAT32 ESP with `BOOTX64.EFI` and `TempleOS.IMG`, and an empty RedSea data partition that becomes drive C ([P7-Install.md](P7-Install.md), decision I52). The protective MBR is written last, so an interrupted install leaves a blank disk to install again. `tools/scripts/test_install.py` interrupts an install, recovers it, refuses an installed disk, a too-small disk and a default build with unchanged hashes, and boots the installed image twice with no other disk and USB input only, writing generation 1 and then 2 of a file on C; `tools/scripts/check_install.py` reads the image independently. Hardware NVMe stays refused.

P7-power ([issue #28](https://github.com/AMisljenovic/templeos-rs/issues/28)): ACPI reset and power-off are implemented from the tables alone, without AML (decision I38). `Reboot` tries the FADT reset register, the i8042 and a triple fault in that order; `PowerOff` enters S5 or returns FALSE with the reason. `klib::acpi` host tests cover QEMU-shaped FADTs, conflicting 32-bit and extended PM1 fields, `_S5_` bytes inside buffers, strings, methods and other scopes, and broken or unsupported tables (no reset register, no `_S5_`, hardware-reduced ACPI), for which QEMU has no machine. `tools/scripts/test_power.py` boots QEMU 11.1 under WHPX five times: `Reboot` on `-M pc` (i8042 fallback, revision 1 FADT) and `-M q35` (reset register 0xCF9), `PowerOff` on both through S5, and `PowerOff` on q35 after SCI_EN is cleared, which must refuse. It checks the logged path, no panic, and QEMU's exit code without a timeout. Not run under QEMU: the triple-fault and PCI-configuration reset paths.

P7-close ([issue #30](https://github.com/AMisljenovic/templeos-rs/issues/30)): Phase 7 closed on 2026-12-10 (#30, [P7-Acceptance.md](P7-Acceptance.md)): on the integrated `main` at `c36e9b6`, under WHPX, a fresh install onto a QEMU NVMe image booted twice from that disk alone with USB input only, and the NVMe, AHCI, xHCI, HID, HD Audio and power tests, the three kernel gates and the suite (163 ran, 7 skipped of 171, Titanium stalled as I31 allows) passed. Every driver admits only QEMU's model in its development build; hardware is phase 8. The commands, run IDs and the supported device and limitation matrix are in P7-Acceptance.md; the per-row criteria are in [P7-Acceptance-Matrix.md](P7-Acceptance-Matrix.md).

| Phase | Work | Done when |
|---|---|---|
| 6 Multicore | Start cores listed in the MADT, Seth tasks, multicore jobs, tick forwarding | `Demo/MultiCore/*` run |
| 7 Drivers (done) | AHCI, NVMe, GPT, xHCI with HID keyboard and mouse, HD Audio tone, ACPI reset and power-off, installer that writes to the EFI partition | Installs to and boots from an NVMe image with USB input in QEMU |
| 8 Hardware | Three physical machines; never the development machine's own disk. Its preparation in QEMU is the live medium and installer, AD28 to AD32 of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) (D28) | Boots, input and disk work, test suite passes |

## Phases 9 to 14: agent-first modern environment

These extend the project without changing the compatibility gates of phases 0 to 8. New tools and desktop components may use the language that fits best; the kernel and HolyC compiler remain Rust.

| Phase or track | Detailed tasks | Done when |
|---|---|---|
| Host workflow extension (complete) | AD1 to AD4: reproducible runs, [AD2 bounded guest test interface](AD2-Guest-Events.md), [AD3 development loop](AD3-Development-Recipe.md) and [AD4 failure recovery](AD4-Recovery.md) | Successful, failed and recovered runs have saved inputs and diagnostics; [AD4 acceptance](evidence/AD4-2026-12-09.md) verifies preservation and replay under WHPX |
| 9 Application foundation (complete) | AD5 to AD8: stack selection, protected processes, executable loading, durable storage and installs ([AD8-Install.md](AD8-Install.md)) | A separately built application runs, faults safely, installs and survives reboot |
| 10 Desktop and tools (complete) | AD9 to AD12: shell/streams, UNIX-style utilities, display services and desktop applications | The user can edit files, compose commands and launch an application |
| 11 Native agent (complete) | AD13 to AD16: networking/TLS, service adapters, native agent runtime and authority boundaries | The guest agent creates, builds, tests and launches an application, with build location disclosed |
| 12 Native builds and recovery (implemented) | AD17 to AD19 and AD25 (D26): guest toolchain, packaging, recoverable updates, and the agent's system context and runtime observation | Local application compilation works without the build host; a bad update is recoverable; the agent finds and repairs a faulting application |
| 13 Integrated release | AD20 to AD21: full product scenario and modern-profile hardware validation | Recorded end-to-end acceptance in QEMU and on the explicitly supported hardware |
| 13.5 AI independence (D34) | AD34.1 to AD34.6 after the three preview checkpoints | Direct replies from both providers and a live installed build and repair loop without host services |
| 14 Isolated and agent-written drivers (D22) | AD22 to AD24 (#642 to #644): the IOMMU probe #315 first, then drivers as isolated processes behind an IOMMU (polling, no interrupts, HD Audio as the proof), an agent driver workbench, and one new driver, first by a host agent and later by the guest agent ([AD22-Driver-Agent.md](AD22-Driver-Agent.md)). AD22 may run beside phases 11 and 12. AD22's first version (#642) runs HD Audio in a protected driver process behind VT-d under WHPX and TCG: grant, polling playback, cancellation, a bad DMA address, a stale DMA address after revocation, a crash and a quarantined teardown, with teardown before page reuse ([implementation](AD22-Driver-Agent.md#implementation-642)). AD22.1 (#759) runs one domain per granted function and admits write-buffer flushing, queued invalidation and caching-mode units; in QEMU, the edu device in a second domain faults on the HD Audio holder's page while that holder runs, with caching mode on and with queued invalidation on and off ([several domains](AD22-Driver-Agent.md#several-domains-759)). Phase 8 items before hardware: the [probe limits](AD22-IOMMU-Probe.md) on a real unit, and DMA confinement for NVMe and AHCI (AD22.2 #760) and xHCI (AD22.3 #761) under D31 | HD Audio runs as an isolated process, and both host and guest agents independently demonstrate a new isolated driver in QEMU after the #315 go decision. Full acceptance follows Phase 13.5 |
| 14 Isolated and agent-written drivers (D22) | AD22 to AD24 (#642 to #644): the IOMMU probe #315 first, then drivers as isolated processes behind an IOMMU (polling, no interrupts, HD Audio as the proof), an agent driver workbench, and one new driver, first by a host agent and later by the guest agent ([AD22-Driver-Agent.md](AD22-Driver-Agent.md)). AD22 may run beside phases 11 and 12. AD22's first version (#642) runs HD Audio in a protected driver process behind VT-d under WHPX and TCG: grant, polling playback, cancellation, a bad DMA address, a stale DMA address after revocation, a crash and a quarantined teardown, with teardown before page reuse ([implementation](AD22-Driver-Agent.md#implementation-642)). AD23's first version (#643) tests agent-written protocol descriptions against a simulator and behind the grant in QEMU: `pci_list` (call 63), mediated access, traces, a stale match, a side-effecting read, exhausted budgets, a bounded correction, saved evidence and a generated candidate ([AD23-Workbench.md](AD23-Workbench.md)). Phase 8 items before hardware: write-buffer flushing, queued invalidation, caching-mode units and multiple domains ([probe limits](AD22-IOMMU-Probe.md)) | HD Audio runs as an isolated process, and both host and guest agents independently demonstrate a new isolated driver in QEMU after the #315 go decision. Full acceptance follows Phase 13.5 |
| 14 Isolated and agent-written drivers (D22) | AD22 to AD24 (#642 to #644): the IOMMU probe #315 first, then drivers as isolated processes behind an IOMMU (polling, no interrupts, HD Audio as the proof), an agent driver workbench, and one new driver, first by a host agent and later by the guest agent ([AD22-Driver-Agent.md](AD22-Driver-Agent.md)). AD22 may run beside phases 11 and 12. AD22's first version (#642) runs HD Audio in a protected driver process behind VT-d under WHPX and TCG: grant, polling playback, cancellation, a bad DMA address, a stale DMA address after revocation, a crash and a quarantined teardown, with teardown before page reuse ([implementation](AD22-Driver-Agent.md#implementation-642)). AD22.1 (#759) runs one domain per granted function and admits write-buffer flushing, queued invalidation and caching-mode units; in QEMU, the edu device in a second domain faults on the HD Audio holder's page while that holder runs, with caching mode on and with queued invalidation on and off ([several domains](AD22-Driver-Agent.md#several-domains-759)). Phase 8 items before hardware: the [probe limits](AD22-IOMMU-Probe.md) on a real unit, and DMA confinement for NVMe and AHCI (AD22.2 #760: the kernel drivers' own domains with per-command mapping, [storage domains](AD22-Driver-Agent.md#storage-domains-760), then their modern-profile driver processes AD22.2b and AD22.2c) and xHCI (AD22.3 #761) under D31 | HD Audio runs as an isolated process, and both host and guest agents independently demonstrate a new isolated driver in QEMU after the #315 go decision. Full acceptance follows Phase 13.5 |

See [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) for individual checkboxes, acceptance tests, decisions and non-goals. Do not mark these phases complete from compatibility-profile test results.

The [GUI roadmap](Modern-GUI-Roadmap.md) tracks GUI1 to GUI72 with one GitHub issue per row (D23, D27, D30). The [interaction guide](Desktop-Experience.md) defines the approved design and the GUI72 workflow. The HTML demo is a visual reference only.

- [x] GUI53 (#561) — [Offline first boot](Distribution.md#offline-first-boot-gui53). Desktop and developer open the sample in Editor from Terminal, save a new file and retry interrupted provisioning without replacing user data. The [distribution tests](Commands.md#distributions-and-the-host-sdk) cover both scales in QEMU.
- [x] GUI58 (#566) — [Agent task recovery](AD15-Agent.md#task-recovery-gui58). The panel restores workspace conversations, separates history from raw output and waits for explicit input after refusal. Scripted AD15 scenarios cover both display scales. AD20 exercises app and source rollback.

- [x] GUI10 (#361) — [Preview window titles in focus order](AD11-Windows.md) and restore the selection on Alt release.
- [x] GUI13 (#364) adds [transient windows](AD11-Windows.md#transient-windows-gui13) to the modern desk. Host tests and the two-scale AD11 scenario cover ownership, input and cleanup.
- [x] GUI21 (#372) adds [window snapping](AD11-Windows.md) with edge previews, keyboard tiling and drag-away restoration. AD11 checks the controls at both QEMU scales.
- [x] GUI22 (#373) adds [four workspaces](AD11-Windows.md#workspaces-gui22). AD12 moves Notes away from Pad and back, checks the active panel button and task list, and returns by pointer at both WHPX scales. Host tests cover hidden damage, modal routing, stale focus, invalid moves and remapping.
- [x] GUI14 (#365) extends the [shared widgets](AD12-Shell.md#shared-widgets) with check boxes, radio groups, tabs, drop-downs, command menus, context menus, scroll views, sliders, progress bars, tooltips and multiline labels. The [GUI14 scenarios](Commands.md#ad15-agent-and-ad25-repair) cover both display scales.

- [x] GUI15 (#366) uses [shared modal dialogs](AD12-Shell.md#common-dialogs-gui15) for [Open, Save As and unsaved changes](AD12-Editor.md) at both scales.
- [x] GUI35 (#386), editor part: [find and replace, redo and a typed tab](AD12-Editor.md#find-replace-redo-and-tab-gui35) in `desktop::edit` with host tests, and Save As through GUI15. A third editor boot covers them at both scales. The terminal part is in [AD12-Terminal.md](AD12-Terminal.md#foreground-colours-gui35-655).
- [x] GUI69 (#578) adds [Rust highlighting, nested project search and quick-open](AD12-Editor.md#project-search-and-rust-highlighting-gui69). Host tests cover the 64 KiB boundary. The project boot checks keyboard selection, changed targets and byte-identical saves at both scales.
- [x] GUI71 (#580, #698) adds [autosave, recovery and confirmed orphan cleanup](AD12-Editor.md#drafts-and-recovery-gui71). Installed Edit uses an atomically initialized bounded draft directory and still reads legacy drafts. Tests cover colliding names, journal replay, competing writers, interrupted recovery, capacity refusal and explicit removal at both scales.

GUI30 (#381, I124) extends the [application file service](AD7-Services.md) and shell to nested directories. The AD10 and AD16 scenarios cover tree operations and confinement. The terminal scenario runs its pipeline in a nested project at both scales. GUI31 owns the file manager.
- [x] GUI16 (#367) — [Panel clock and month view](AD12-Shell.md) at both desktop scales.
- [x] GUI18 (#369) — [Status area](AD12-Shell.md#status-area-gui18): network, update (AD19) and agent indicators before the clock, unknown until reported, each opening Settings at its first page until GUI29 has their pages; no volume indicator before GUI42. `cargo test -p desktop --lib gui18` and `test_gui18_status.py` cover both scales. Claimed for QEMU only (D16).
- [x] GUI31 (#382, I132) — [Files](Distribution.md) browses nested directories and shows sizes, dates and properties. The installed desktop test exercises workspace changes, cancelled and confirmed deletion, registered Edit launch, save and reopen after reboot with independent disk checks at both QEMU scales.
- [x] GUI68 (#577) — [Files recovery](AD7-Services.md#trash-and-recovery-gui68) moves regular files to Trash and restores without replacement. The installed GUI31 scenario checks both scales, competing files, cancelled and confirmed removal of Trash copies and empty folders, and refusal of nonempty folders. Additional cases cover the full 75-byte path, ordinary reads from a conflicting project, corrupt records, full storage, failed writes and replay on either side of move commit. A 512-block store accepts its last record and payload, refuses overflow and restores an earlier item.
- [x] GUI32 (#383) — [File types and default applications](AD12-Shell.md#file-types-gui32): the manifest's `opens=` line, call 58 and the launcher entry with a file, and the choice among candidates kept in the settings store. Claimed for QEMU only (D16).
- [x] GUI28 (#379) — [Settings store](AD12-Shell.md#settings-gui28), calls 56 and 57, a supervisor-granted writer and change events for windows. GUI29 owns the application.
- [x] GUI33 (#384, I128) — [Themes](AD12-Look.md#themes-gui33): dark, light and high contrast with four accents, stored as `theme` and `accent` in the settings store. A commit repaints the desk, and the bundled applications reload their palette on event 7. `test_gui33_themes.py` covers scales 1 and 2.
- [ ] GUI29 (#380) — [Settings](AD12-Settings.md), split by page. Done: display through `Display.TXT` (I133), keyboard and pointer, date and time zone, network and about, written only by the fixed image the session grants right 4 (I129), checked across reboots at both scales. Open: installed applications with removal, updates and slots. Settings follows the GUI33 palette. Appearance controls remain a separate follow-up.
- [x] GUI37 (#388) — [Keyboard layouts, dead keys, key repeat and pointer speed](AD12-Shell.md#keyboard-and-pointer-gui37) as settings keys (I130), with a two-scale PS/2 and USB scenario. Letters outside ASCII wait for GUI38 (#389).
- [x] GUI55 (#563) — [Configurable shortcuts](AD12-Shell.md#shortcuts-gui55): every global key but Alt+Tab moves through calls 56 and 57 into `Keys.TXT`, conflicts and keys without Super or Alt are refused, and Super+Enter, E, I and A open Terminal, Files, Settings and Agent. `test_gui55_keys.py` covers keyboard-only Settings, persistence, reset and terminal keys at scales 1 and 2.
- [x] GUI56 (#564) — [Pins and recent projects](AD12-Shell.md#pins-and-recent-projects-gui56): pinned applications lead the task area with launch buttons, context menus pin, move and unpin by name, tasks show running and attention marks and a full-title tip, and `Pins.TXT` and `Recent.TXT` keep pins and recent projects across boots. `cargo test -p klib --lib gui56 pins::` and `test_gui56_pins.py` cover the bound, overflow, removal, clearing during a launch, corrupt files and reboot at scales 1 and 2.
- [x] GUI27 (#378) — [Tasks](Distribution.md), the task manager, sorts processes, shows totals with histories and ends a process only after a confirmation. Ctrl+Shift+Esc opens it. The two-scale Eve scenario ends a spinner marked not responding and checks a culprit's bad arguments.
- [x] GUI36 (#387) — [Logs](Distribution.md) pages and filters caller-visible records from call 48. The two-scale Eve scenario checks a confined launch, diagnostics and a fault.
- [x] GUI17 (#368) — [Post and silence notifications](AD12-Shell.md) and browse the last 32 messages, including failed launches and application faults.
- [x] GUI25 (#376) — [Save the screen or focused window](AD12-Shell.md#screenshots-gui25) on drive C and post the filename after commit.

- [x] GUI49 (#485) adds [bounded terminal history and Tab completion](AD12-Terminal.md#completion-and-recall-gui49). Call 55 lists installed names. The two-scale reboot scenario covers install, removal, nested files, recall and confinement.
- [x] GUI50 (#486) adds [echo, clear, ps and kill](AD10-Text-Contract.md#terminal-built-ins-gui50). The installed terminal checks redirection, scrollback, confinement and process rights at both scales.
- [x] GUI60 (#568) adds [terminal tabs, splits and search](AD12-Terminal.md#tabs-panes-and-search-gui60), pane-local cancellation, inline editing, zoom, command results and opening source locations.
- [x] GUI65 (#574) adds [offline command examples and shortcut search](AD12-Terminal.md#offline-help-gui65). At both scales, Ctrl+K shows help for a Terminal draft without submitting it.

## Order and dependencies

```
0 ──► 1 ──► 2 ──┐
      │         ├──► 4 ──► 5 ──► 6 ──► 7
      └──► 3 ───┘

7 → 9 → 10 and 11 → 12 → 13A + 13B + 13C → combined preview (#641)
  → 13.5 → 14 (QEMU acceptance) → 8 (authorized hardware) → AD21
13A (AD20) → 15 (parallel WASI work)
```

Phase 3 needs only `hcbindgen` from phase 1, so phases 2 and 3 can run side by side.

AD1 to AD4 can proceed alongside existing phase 5 work. Phase 8 is postponed (D16) and phase 9 follows phase 7 directly; modern application and graphics work proceeds in QEMU; phase 9 persistence acceptance depends on phase 7's durable storage path. Phases 10 and 11 depend on phase 9's protected runtime. Phase 12 adds native application builds and recovery; phase 13 validates the combined product. Multicore is useful but does not block an initial desktop prototype. Networking belongs to phase 11 and is not implied by phase 7 drivers.

Two parts are planned in more detail so they can be worked on in parallel: [Track-B-Front-End.md](Track-B-Front-End.md) covers steps 1.4 to 1.13, and [Track-C-Kernel-Bring-Up.md](Track-C-Kernel-Bring-Up.md) covers steps 3.1 to 3.5, which do not need `hcbindgen`. Both are finished. [Track-D-Back-End.md](Track-D-Back-End.md) covers phase 2.

## Open questions to settle on the reference machine

- Which `Print` format behaviours are not obvious from `StrPrint.HC`? (step 2.7)
- Which demos depend on x87 precision? (step 2.13)
- Does Adam rely on code addresses fitting in 32 bits anywhere outside the compiler? Not settled: the code pool lies below 2 GB, so such a reliance cannot show (step 4.12).
