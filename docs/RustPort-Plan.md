# Plan: TempleOS on modern x86-64 hardware, rewritten in Rust

Written 2026-12-06 from the TempleOS 5.03 ISO in this workspace. The detailed findings behind it are in [reverse-engineering/](reverse-engineering/README.md). Citations such as `Kernel/KMain.HC:216` are paths inside `extracted/TempleOS/`.

## 1. What the request actually means

TempleOS is **already an x86-64 long-mode operating system** (`Kernel/KStart64.HC:44-71`). There is no 32-bit to 64-bit port to do. What stops it running on a new machine is the platform around the CPU: it needs a BIOS, a VGA card, an 8259 PIC, PS/2 input and an IDE disk. A UEFI-only PC has none of these.

The compatibility port has two parts:

1. **Replace the platform layer**: BIOS with UEFI, VGA with a GOP framebuffer, PIC/PIT with APIC, PS/2 with USB, IDE with AHCI/NVMe, BIOS tables with ACPI.
2. **Rewrite the ahead-of-time compiled part in Rust**: the kernel and the HolyC compiler.

The accepted scope also includes an agent-first modern desktop, UNIX-style tools and development from inside the OS. [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) defines this extension and strengthens the host-assisted development workflow already in use. Its implementation is planned, not complete.

## 2. How the evidence was gathered

| Step | Tool | Result |
|---|---|---|
| Unpack the ISO | `tools/scripts/redsea_extract.py` (written for this) | 651 files, 38.6 MB, 0 failures, in `extracted/TempleOS/` |
| Read the source | Three read-only research passes over Kernel, Compiler, and Adam/Apps/Docs | Sections 3 and 4 below |
| Check the binary format | Parsed the `TOSB` header and patch table of both shipped binaries | Kernel: 931 exports, 19 imports. Compiler: 287 exports, 835 imports, 1 `MAIN` |
| `reverse-engineer-everything` (REE) | Cloned `gryszzz/reverse-engineer-everything` at `3e8f7df` into `tools/ree`, built it, ran `inspect`, `inspect-artifact`, `inspect-firmware-regions`, `inspect-binary-layout` | **No usable output.** See below |

**The ISO is not a normal ISO.** It is a stub ISO9660/El Torito wrapper around a RedSea file system (512-byte blocks, 64-byte directory entries, contiguous files). Standard ISO tools see an empty disc. Files ending `.Z` use TempleOS's own LZW variant (`Kernel/Compress.HC`). The extractor handles both.

**REE could not analyse this target.** It classified the ISO, the kernel binary and the source tree as "Unclassified target" and `Compiler.BIN` as "possible firmware". `inspect-artifact` returned `unsupported binary format`. The firmware and layout routes need Linux plus binwalk or pwntools, and neither knows the `TOSB` format. This did not cost anything: the ISO ships the complete source of every binary on it, so reading the source is stronger evidence than disassembly.

**Not verified at the time:** these findings were written before anything was booted. The reference machine has since confirmed the points that the later phases checked on it (class layout, CPU and paging state). The research passes read the core files and grepped the rest; files they did not read are listed in section 11.

## 3. What is on the ISO

| Part | Lines of HolyC | How it runs | Role |
|---|---|---|---|
| `Kernel/` | 23,900 | AOT, `0000Kernel.BIN.C` (190 KB) | Boot, memory, tasks, drivers, file systems, strings, hash tables |
| `Compiler/` | 18,700 | AOT, `Compiler.BIN` (194 KB) | HolyC JIT/AOT compiler, assembler, unassembler |
| `Adam/` | 36,300 | **JIT-compiled from source at every boot** (`StartOS.HC:18`) | Graphics, DolDoc, window manager, tools |
| `Apps/` | 12,300 | JIT on demand | 12 applications |
| `Demo/` | 26,300 | JIT on demand | 212 demo files |
| `Misc/`, root | 3,300 | JIT | Installer, test suite, start-up scripts |
| `Doc/` | 110 files | DolDoc | Documentation, including the design charter |

Only about 43,000 lines are compiled ahead of time. The other 78,000 lines are HolyC source that the compiler turns into machine code while the system runs. The command line is the compiler (`Kernel/KTask.HC:302`). That fact drives the whole plan.

The charter (`Doc/Charter.DD`) fixes several properties as design, not accident: ring 0 only (`:46`), one identity-mapped address space (`:50`), 640x480 in 16 colours (`:22`), no networking (`:52`), one 8x8 font (`:62`), and public domain (`:56`).

## 4. What breaks on a modern PC

| Area | TempleOS 5.03 does this | Citation | Replacement |
|---|---|---|---|
| Boot | Real-mode BIOS loaders, kernel loaded at 0x7C00 and must fit under 640 KB | `KernelA.HH:3835`, `Adam/Opt/Boot/*` | UEFI application |
| Memory map | INT 15h E801/E820 | `Kernel/KStart16.HC:92-116` | UEFI memory map |
| Display | VGA mode 12h, four planes at 0xA0000, ports 0x3C0-0x3DA | `Kernel/KMain.HC:65-87`, `Adam/Gr/GrScrn.HC:366-395` | GOP linear framebuffer |
| Interrupts | 8259 PIC; IOAPIC never used | `Kernel/KInts.HC:129-141` | LAPIC + IOAPIC from ACPI MADT |
| Timer | PIT at 1000 Hz; HPET assumed at 0xFED00000 and enabled through an Intel LPC register | `Kernel/KMain.HC:94-119` | LAPIC timer calibrated from TSC/HPET |
| Cores | INIT/SIPI broadcast, counts whoever answers | `Kernel/MultiProc.HC:283-352` | Enumerate from MADT |
| PCI | BIOS32 service calls, dropping to 32-bit mode for each | `Kernel/PCIBIOS.HC:68-288` | ECAM from ACPI MCFG, port 0xCF8 fallback |
| Disks | ATA/ATAPI polled PIO on IDE ports | `Kernel/BlkDev/DskATA.HC`, `DskATAId.HC:134-189` | AHCI and NVMe |
| Partitions | MBR only | `Kernel/BlkDev/DskAddDev.HC:80-152` | Add GPT |
| Input | i8042 PS/2 only | `Kernel/SerialDev/Keyboard.HC:424-438` | xHCI + USB HID, keep PS/2 as fallback |
| Sound | PC speaker through PIT channel 2 | `Kernel/KMisc.HC:179-204` | Square wave through Intel HD Audio |
| Clock, reset | CMOS ports, port 0x92 | `Kernel/KDate.HC:145-170`, `KMain.HC:122-133` | CMOS with UEFI time fallback; ACPI reset register |

The compiler has its own constraint: code must live below 2 GB. That assumption is spread across rel32 calls, U32 jump tables, the `.BIN` relocation format and debug info (`Compiler/OptPass4.HC:220-230`, `OptPass789A.HC:1129-1131`, `Kernel/KLoad.HC:102`, `KernelA.HH:725`).

## 5. Recommended architecture

### 5.1 Scope: compatibility port and modern environment

In the compatibility profile, Rust replaces the two ahead-of-time binaries. `Adam/`, `Apps/` and `Demo/` stay as HolyC source. Adam is compiled at boot; applications and demos are compiled when loaded.

Reason: a TempleOS without a live HolyC compiler is a different operating system. Keeping the HolyC layer also gives an objective finish line, which is the original desktop and the original test suite running unchanged.

A separate modern profile adds a new desktop, tools and native agent. The application language and toolkit remain open; Rust is not mandatory outside the existing kernel/compiler. Preserve the original profile and its tests while building the new one. See decisions D1, D10 to D14 and [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md).

### 5.2 Kernel design

- **One binary.** The kernel is itself a UEFI application (`x86_64-unknown-uefi` target). It reads what it needs from firmware, calls `ExitBootServices`, and carries on. No separate boot loader.
- **Compatibility profile: ring 0, one address space, identity-mapped.** HolyC code reads and writes kernel memory directly, so Rust's safety guarantees end at the HolyC boundary. The modern profile plans protected processes and validated service boundaries; these do not exist yet.
- **Compatibility scheduler:** cooperative, one ring of tasks per core, as in `Kernel/Sched.HC`. Modern processes require independent cancellation and preemption, designed in AD6.
- **Keep the internal abstractions** that HolyC code sees: `CTask`, `CHeapCtrl`, `CBlkDev`, `CDrv`, `CHashTable`, the `MSG_*` message queue.

### 5.3 The HolyC boundary

Adam calls kernel functions by name and pokes kernel structs by field. Two things make that work:

1. **Struct layout.** `KernelA.HH` stays the source of truth. A build-time tool (`hcbindgen`, built on the new compiler's parser) reads its class definitions and emits matching Rust structs. HolyC classes are packed with no alignment padding; 24 kernel classes match the reference machine.
2. **Calling convention.** HolyC pushes every argument on the stack and the callee pops them (`Compiler/PrsStmt.HC:116`). Rust has no such convention. The build generates a small assembly thunk for each kernel function listed in `KernelB.HH` and `KernelC.HH` (about 580 `public` declarations).

### 5.4 Compiler design

- A new HolyC compiler in Rust, built as a library that works both inside the kernel (`no_std`) and on a normal host for testing.
- Front end produces a syntax tree. The original emits intermediate code straight from the parser; the tree is needed anyway for `hcbindgen`.
- The lexer must read DolDoc: source files carry `$...$` markup and binary records after a NUL (`Adam/DolDoc/DocFile.HC:12-26`), and `$IB$` embeds binary data into code (`Compiler/Lex.HC:158-181`).
- Own x86-64 back end: a tree walk that writes machine code per function or top-level statement, values through the stack, with register variables and a right-operand peephole on top (decisions P1, I8). `F64` uses SSE2; remainder, power, trigonometry and the powers of ten use x87 as the original does (decisions D3, I7).
- 64-bit clean from the start. Keep the code heap one contiguous region so JIT code still calls JIT code with rel32, and reach the kernel through 64-bit thunks. This removes the "below 2 GB physical" requirement.
- Reuse `Compiler/OpCodes.DD` (325 opcode entries) as data to generate the assembler and unassembler tables.

### 5.5 Display

The compatibility display stays 640x480 in 16 colours. Adam renders into an 8-bit image, and `GrUpdateScrn` turns it into four colour planes (`DCBlotColor4`) that `GrUpdateVGAGraphics` writes to the VGA (`Adam/Gr/GrScrn.HC:366-395`). The patched `GrUpdateVGAGraphics` hands the planes to the kernel function `FBUpdate`, which maps each pixel through the 16-entry palette and scales by a whole number onto the GOP frame buffer, redrawing only the 8-pixel groups that changed. The palette is set and read through `FBPaletteSet` and `FBPaletteGet`, which keep the 6-bit values the VGA DAC keeps. The raw console of the kernel draws on the same screen.

The modern display plans available GOP resolutions, full-colour software composition, scalable text and a documented Unicode policy. It is separate from the legacy rendering contract. See AD11 and AD12.

### 5.6 HolyC files that are patched

Our copies live in `patches/` and `tools/scripts/mkimage.py` lays them over the original tree when it builds the RAM disk. Each change carries a comment that starts "UEFI port". Besides the hardware-touching files, a patch may fix undefined behaviour in the original, such as an uninitialised variable, when the port's compiler legitimately gives a different result; it must reproduce 5.03's observed behaviour (decision I44).

| File | Change |
|---|---|
| `Kernel/KernelUEFI.HH` (new) | Declares `FBUpdate`, `FBPaletteSet` and `FBPaletteGet`, the kernel functions the patches below call, `PowerOff` (decision I38) and `NVMeInstall` (decision I52). The kernel compiles it after the five headers |
| `StartOS.HC` | Lines 1-12 removed: the kernel compiles `Option` and the five headers, and our header, before it runs this file |
| `Adam/Gr/GrScrn.HC` | `GrUpdateVGAGraphics` calls `FBUpdate` with the planes (or the zoomed planes) instead of writing the VGA planes |
| `Adam/Gr/GrPalette.HC` | `GrPaletteIndicesSet` does nothing; `GrPaletteColorSet` and `GrPaletteColorGet` call `FBPaletteSet` and `FBPaletteGet` instead of the DAC ports |
| `Adam/Gr/GrInitB.HC` | The write of the VGA map mask is removed |
| `Adam/WinMgr.HC` | `Refresh` sets `old_full_refresh=TRUE` before using it (decision I44, #177). The original assigns it only when `cnt>1`, but always stores it into the document's `DOCF_DO_FULL_REFRESH` bit. 5.03 leaves the bit set (flags `0x1008600000`); the port's compiler left it clear, which let a pending wheel scroll move the terminal's cursor during the prompt after BattleLines |

Not patched, though section 4 expected it:

- `Adam/Opt/Boot/*` compiles unchanged: the boot loaders assemble, and `MakeHome.HC` keeps including them. Running `BootHDIns` or `BootRAM` does nothing useful; `BootRAM` stops the machine (`SYS_RAM_REBOOT` is a halt).
- `Adam/ABlkDev/Mount.HC` compiles; calling `Mount` reaches the ATA functions, which trap until phase 7.
- `Adam/DevInfo.HC` compiles against the kernel labels `MEM_E801`, `MEM_E820` and the page-table counts, which the kernel provides as zeros; `PCIRep` works through `PCIReadU8` and `PCIReadU16`.
- `Misc/OSInstall.HC` is not reached on a RAM boot. The UEFI installer is `NVMeInstall` (decision I52, [P7-Install.md](P7-Install.md)).
- Four demos that write VGA ports (`Demo/Graphics/Balloon.HC` and three others) will not work.

## 6. Phases

Each phase ends with something that can be run and checked. The task-level breakdown is in [Implementation-Plan.md](Implementation-Plan.md).

| # | Phase | Deliverable | Done when |
|---|---|---|---|
| 0 | Tooling and reference | Rust toolchain, QEMU with OVMF, git repository. The original ISO booted in QEMU (BIOS mode) as the reference machine | `Misc/OSTestSuite.HC` runs on the reference and its output is saved |
| 1 | HolyC front end (host) | Lexer with DolDoc input, parser, class layout, `hcbindgen` | All 500 `.HC` and 7 `.HH` files from the ISO parse without error; generated structs match sizes reported by the reference machine |
| 2 | HolyC back end (host) | x86-64 code generation and the calling convention, running JIT code inside a host test process with a mock kernel | Compute-only demos give the same output as the reference |
| 3 | Kernel bring-up (done) | UEFI boot, framebuffer console, serial log, memory map, page tables, heaps, IDT, LAPIC timer, tasks, hash tables, strings and `Print` formats, exceptions, PS/2 keyboard | Boots in QEMU/OVMF to a Rust prompt; unit tests pass |
| 4 | **TempleOS on UEFI** (done) | Compiler inside the kernel; assembler for `asm{}` blocks (Adam's `Gr/GrAsm.HC` and `Gr/GrTextBase.HC` need it at boot); RedSea image loaded from the EFI partition into a RAM disk; `.Z` support; PS/2 input; display path of 5.5; patches of 5.6 | `StartOS.HC` compiles Adam and the original desktop appears in QEMU with no BIOS |
| 5 | Tools (done) | Unassembler, debugger, line tables, `Cmp` as a compile check (I30) | `Demo/Asm/*` run; every `OSTestSuite` test runs to its end on one core, Titanium aside (I31) |
| 6 | Multicore (done) | Core start-up from MADT, Seth tasks, job queue | `Demo/MultiCore/*` run |
| 7 | Modern drivers | AHCI, NVMe, GPT, xHCI with HID keyboard and mouse, HD Audio tone, ACPI reset and power-off, UEFI installer | Installs to and boots from an NVMe disk with USB input in QEMU |
| 8 | Real hardware | Test on at least three physical machines | Boots, input and disk work, test suite passes |
| 9 | Modern application foundation | Application SDK/ABI, protected processes, executable loading, durable workspaces | A separately built application runs, faults safely, installs and survives reboot |
| 10 | Modern desktop and tools | Command shell, streams, UNIX-style utilities, compositor, widgets, terminal, editor, file browser | The desktop supports file editing, command pipelines and application launch |
| 11 | Connectivity and native agent | Network and TLS services, model adapter, guest-native agent tools and UI | The agent inside the guest creates, builds, tests and launches an application; build location is explicit |
| 12 | Native builds and recovery | Guest application toolchain, reproducible packages, rollback and recovery boot | An application builds without the build host; a bad update is recoverable |
| 13 | Integrated modern release | Repeatable agent-driven development and modern-profile hardware validation | AD20 and AD21 acceptance evidence exists |

The host workflow extension AD1 to AD4 is complete: recorded runs, bounded guest events, the development recipe and [controlled failure recovery](AD4-Recovery.md) have repeatable acceptance evidence. Phases 9 to 13 have detailed tasks and dependencies in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md). QEMU prototypes can proceed before phase 8; installation gates require durable phase 7 storage. Phase 8 validates the compatibility profile, not automatically the modern one. Networking is phase 11 work. Original phase 0 to 8 completion criteria remain unchanged.

Phase 4 is the milestone that proves the approach. It needs no new disk or USB driver, because the RAM disk and QEMU's PS/2 cover both.

**Original compatibility-port estimate only.** About 40,000 to 55,000 lines of Rust: kernel core 12,000 to 15,000, compiler and assembler 15,000 to 20,000, new drivers 12,000 to 18,000 (xHCI is the largest single one). The original 12 to 18 month estimate for one experienced developer came from line counts, not measured progress. Neither estimate covers the modern desktop and agent extension.

## 7. Testing

- **Reference machine:** the original ISO in QEMU. Every behavioural question is settled by running it there.
- **Compiler:** differential tests. The same HolyC program runs on the reference and on the new compiler; program output is compared, not machine code.
- **Corpus:** the 500 HolyC files on the ISO are the parser's test set.
- **Acceptance:** `Misc/OSTestSuite.HC` (1,723 lines) drives the demos automatically.
- **Kernel:** unit tests on the host for everything that does not touch hardware (RedSea, FAT32, the `.Z` codec, heap, hash tables, print formats). The Python extractor in `tools/scripts/` is a second implementation to check RedSea and `.Z` against.

## 8. Risks

| Risk | Why it matters | Mitigation |
|---|---|---|
| HolyC semantics are defined only by the original compiler | No type checking, 64-bit promotion, unusual precedence, callee-pop, `#exe`, defaults compiled at declaration time | Differential testing from phase 2; the whole ISO as corpus |
| Struct layouts drift between Rust and `KernelA.HH` | HolyC reads fields by offset with no checks | Generate Rust structs from the header; never hand-write them |
| xHCI and USB HID | Largest and most error-prone driver | Last phase; PS/2 fallback stays |
| x87 to SSE2 changes floating-point results | Physics demos and games may diverge slightly | Decision D3; compare demo output early |
| Laptops without a usable low-memory region or with odd ACPI tables | Core start-up needs memory under 1 MB | Reserve it before `ExitBootServices`; single-core fallback |
| Secure Boot | The kernel is unsigned | Document that Secure Boot must be off |
| Modernization scope | A desktop, protected runtime, network stack and native toolchain substantially exceed the compatibility port | Separate profiles, explicit AD gates and deferred non-goals in the modern roadmap |

## 9. Not in this plan

- Multi-user accounts, full POSIX/Linux binary compatibility, a KDE port, GPU acceleration and local model inference are not requirements for the first modern release. Networking, protected processes and higher-resolution graphics are now in the modern-profile scope.
- A full ACPI AML interpreter. Tables only (MADT, MCFG, HPET, FADT).
- BIOS boot. The original ISO already does that.
- ARM or any other CPU.
- A wholesale translation of Adam, Apps and Demo into Rust. New desktop components replace selected responsibilities while the original HolyC profile remains available; their implementation language is not fixed.

## 10. Decisions

D1 to D5 were accepted on 2026-12-06. D6 to D9 are the user's answers to the open questions of [Track-D-Back-End.md](Track-D-Back-End.md), also given on 2026-12-06.

| ID | Question | Decision |
|---|---|---|
| D1 | Rewrite only Kernel and Compiler in Rust, or everything including Adam and Apps? | For the compatibility profile, Kernel and Compiler only. The modern extension adds new desktop/tools components without requiring a wholesale Rust translation; see D10 and D11 |
| D2 | Allow third-party Rust crates? The charter bans third-party libraries | A short list for firmware and CPU plumbing (`uefi`, `x86_64`); drivers and the compiler are written in-house |
| D3 | Must floating-point results match the original bit for bit? | No. Use SSE2 |
| D4 | Keep 640x480x16 scaled up, or add higher resolutions? | Keep the legacy contract in the compatibility profile. The modern profile adds a separate full-colour, higher-resolution display path; see D12 |
| D5 | Is "runs in QEMU with UEFI" (phase 4) an acceptable first release, before real-hardware drivers? | Yes |
| D6 | `Print` in the phase 2 tests: compile the original or port it? | Port `StrPrintJoin` to Rust now, in the `no_std` crate `klib` that step 3.11 extends |
| D7 | Is the symbol table visible to HolyC code part of phase 2? | Yes: `HashFind` and member metadata work in phase 2 |
| D8 | Do step 2.14 (speed) before phase 4? | Yes, in phase 2 |
| D9 | Host platforms for the JIT tests | Windows only |

Direction accepted on 2026-12-07; implementation choices and gates are detailed in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md):

| ID | Question | Decision |
|---|---|---|
| D10 | Extend beyond the original Adam environment? | Yes. Build a modern desktop with UNIX-style tools and integrated agent-driven application development; preserve a separate compatibility profile |
| D11 | Must new desktop and tools use Rust? | No. Keep the existing Rust kernel/compiler; choose application language, runtime and toolkit by target feasibility and a working prototype. Existing dependency approval rules remain in force |
| D12 | Do original display, networking and ring-0 constraints apply to the modern profile? | No. Plan high-resolution full-colour graphics, networking and protected processes there. Preserve original constraints for compatibility behavior; separate boot profiles avoid claiming isolation from unrestricted HolyC |
| D13 | Where does the agent execute? | Expand the existing host-assisted workflow first, then implement guest-native orchestration and workspace tools. Remote inference and explicitly labelled remote builds are allowed initially; a later gate requires local application compilation |
| D14 | What proves the new product? | From the desktop, an agent creates, builds, tests and launches an application that persists across reboot; local-build and failed-update recovery gates follow. KDE and the user's Omarchy reference are experience/workflow inspiration, not compatibility commitments |
| D15 | Which language and executable format do modern-profile applications use? (AD5, #36) | Rust, `#![no_std]` with `alloc`, for the `x86_64-unknown-none` target, linked by `rust-lld` as a static position-independent ELF with no interpreter, no `DT_NEEDED` and `R_X86_64_RELATIVE` relocations only. The user chose it and approved adding the target on 2026-12-09 (installed with `rustup target add x86_64-unknown-none`). The kernel-entry ABI is not settled: AD6 decides how protected processes call the kernel; the prototype's service table is not that ABI. Accepted risk: AD17 then needs `rustc`, LLVM and LLD inside the guest, the largest native-toolchain port of the candidates. Evidence, the kernel run (I51) and the full selection record (code model, panic, interface versioning, dependency policy) in [AD5-Prototype.md](AD5-Prototype.md) |

Choices made in the phase 2 work plan (P1 to P6) and during phase 2 (I4 to I9). The user has not reviewed them:

| ID | Question | Decision |
|---|---|---|
| P1 | How does the back end work? | A tree walk straight to machine code; no intermediate code and no optimiser passes except those of I8 |
| P2 | Which of the original's optimiser effects are reproduced? | Those that change integer results (division and `%=` by a power of two, the folding of constant division). Not the NaN order or `-0.0 < 0.0` (inside D3) |
| P3 | Where does the host test support live? | Test code under `holyc/tests/`, not a crate |
| P4 | Which declarations do tests compile against? | The real `KernelA.HH`, `CompilerA.HH`, `KernelB.HH`, `KernelC.HH` and `CompilerB.HH`, as `StartOS.HC` includes them, plus the original `Kernel/KMathB.HC` |
| P5 | Zero variables? | No, as on the original; test programs read no variable before writing it |
| P6 | Compiler warnings | Collected in a list, never written to the program's output |
| I4 | How do `SysTry`, `SysUntry` and `throw` work? | Machine-code stubs the back end writes itself, because they move RSP and RBP; try frames are a stack in the code heap and save the register-variable registers as `SaveExceptRegs` does |
| I5 | How does HolyC code reach the compiler (`StreamPrint`, `Option`, the define table, `HashFind`, `Print` with `%S`)? | Rust functions in `holyc/src/svc.rs`, called through thunks that pass a context pointer. Defines made by running code enter the symbol table after the statement; a service raises an exception through `Svc::throw` |
| I6 | How is the symbol table shown to HolyC code (D7)? | `HashFind` builds `CHashClass`, `CMemberLst`, `CMemberLstMeta`, `CArrayDim` and `CHashDefineStr` records in the layout of the parsed `KernelA.HH` on demand; the compiler's own table stays the source of truth |
| I7 | Where SSE2 has no instruction (remainder, power, sine, cosine, tangent, arc tangent, `Log10`, `Pow10`, `Round`, `Floor`) | x87 instructions, in the original's order: `Pow10` repeats `_POW10`, so `Print` and float literals carry the original's rounding errors, which the reference output shows |
| I8 | Which variables go into registers (D8)? | 8-byte integer and pointer locals and arguments whose memory is never used directly, most used first, none in a function with `try`. Smaller integers stay in memory, where the original widens them to 64 bits with a warning. Constant and variable right operands skip the stack |
| I9 | `[]` arrays with an initialiser | No length inference. `[]`, `[0]` and a size that evaluates to zero are all a count of 0, which reads only `{}`, as `PrsVarInit2` does; a byte string writes at most the array's count of bytes. 5.03 rejects nonempty class/scalar lists globally and statically, and initialized local forms including byte strings. Global/static byte strings are accepted with size zero and no initialized bytes. The port rejects unsupported forms before storage/emission and emits no stores for accepted zero-sized strings; `Demo/GlblVars.HC` remains tested with sized arrays. See the measured forms in [04-Compiler.md](reverse-engineering/04-Compiler.md) |

I9 also preserves global/static empty class/scalar list initializers (`[] = {}`), which 5.03 accepts with size zero and no stores. No array length is inferred for these forms.

Choices made during implementation, where the work plan left them open. The user has not reviewed them:

| ID | Question | Decision |
|---|---|---|
| I1 | Which GDT selector values? (step 3.4) | The original's, with the 16-byte entry layout of `CGDT`, because HolyC code uses `offset(CGDT.member)` and `sys_gdt` is exported |
| I2 | Build the uncached alias of the low 4 GB? (step 3.5) | No. Only two demos and one documentation `Define` read `dev.uncached_alias`. The low 4 GB is identity-mapped instead, so the alias can be address 0 |
| I3 | Keep the firmware's CR0, CR4 and EFER, or set them? (step 3.5) | Set them to the original's values (0x80000031, 0xB0, 0x500), with OSFXSR and OSXMMEXCPT added to CR4 for SSE2. The kernel then behaves the same on every firmware |
| I10 | How does the kernel get the generated structs? (step 3.6) | `klib/src/hc.rs` is the checked-in output of `hcbindgen` for `Kernel/KernelA.HH`. A build script cannot make it, because `hcbindgen` depends on `holyc`, which depends on `klib`. A test in `hcbindgen` fails when the file is stale |
| I11 | What shape do kernel globals have? | `cnts`, `dev`, `text`, `kbd` and `sys_semas` are statics of the generated classes, because HolyC code reads them by member. The Adam task and core 0's `CCPU` come from the code heap, which lies below 2 GB as `TaskValidate` requires |
| I12 | Which memory goes to which pool? (step 3.6) | The limit of `BlkPool.HC:37-42`: conventional memory between 1 MB and the limit is the code pool, memory above it the data pool. With 2 GB or less there is one pool, as in the original. The code pool also starts no lower than 2 GB under the end of the kernel image, so code reaches the kernel's statics with RIP-relative operands (I23); memory below that goes to the data pool |
| I13 | Which clock gives the tick? (step 3.9) | The local APIC timer at 1,000 Hz on vector 0x20. It and the time stamp counter are measured against the HPET that ACPI names. A machine without a 64-bit HPET is refused; phase 8 adds another clock if a test machine needs one |
| I14 | How do interrupts arrive? (steps 3.9, 3.13) | The 8259s are remapped to 0x20-0x2F and masked for good. The keyboard's IRQ 1 goes through the IOAPIC to vector 0x21, the original's number. Other vectors acknowledge and return, as `IntNop` does. The mouse's IRQ 12 goes to vector 0x2C, the original's |
| I15 | How do exceptions work in Rust kernel code? (step 3.12) | With the original's `CExcept` chain, so HolyC catch blocks can share it in phase 4. A throw drops the Rust frames between it and the try without running destructors, so code that can throw holds nothing owned across the call. `Panic` prints and halts until the debugger exists. The callers that `throw` records are zero for a throw from Rust code |
| I16 | Who polls the keyboard before Adam runs? (step 3.13) | The Adam task of the Rust kernel calls `KbdMsHndlr` and `KbdMsgsQue` every 10 ms until `sys_winmgr_task` is set; from then on the window manager does it, as in the original. While no interrupt of a device has been seen, the controller is polled, and a byte with the auxiliary bit goes to the mouse |
| I17 | How does HolyC code call the kernel? (step 4.1) | `hcbindgen exports` generates, from the headers and `kernel/exports.txt`, one wrapper per function that unpacks the argument slots and calls a typed Rust function in `kernel/src/api`. The back end writes the thunk to it into the code heap at run time. No assembly file is generated |
| I18 | How does generated code reach a kernel global? (step 4.2) | Through a cell in the code heap that holds its address, so the kernel image may lie anywhere. A global that HolyC code defines is reached RIP-relative as before |
| I19 | How do tasks share the compiler? (step 4.2) | One symbol table and one back end for the system, one parser per compilation. The symbol table has a layer per task hash table and follows the tables' `next` links. No reference into the shared state is held while generated code runs |
| I20 | Where does the compiler's stack come from? (step 4.2) | The stack of the task that compiles. The `holyc` crate is built with `opt-level = 2` in every profile, because unoptimised its recursion overflows the 256 KB default stack on Adam's larger functions. The margin has not been measured |
| I21 | How does HolyC code see symbols? (step 4.2) | The compiler's table stays the source of truth. Each function, global variable, class and define is also written into the task's `CHashTable` as the class of `KernelA.HH` when it is defined. A define made by `DefineLoad` goes into both. The user has not confirmed this choice (open question 1 of [Track-F-TempleOS-On-UEFI.md](Track-F-TempleOS-On-UEFI.md)). Each function and global record also carries `src_link` (`FL:file,line`). The only HolyC caller that removes entries is `HashTablePurge(adam_task->hash_table)` (`StartOS.HC:16`); the compiler keeps knowing what it purges |
| I22 | What is the boot drive? (steps 4.4, 4.5) | `TempleOS.IMG`, a plain RedSea image on the EFI partition, read into memory before `ExitBootServices` and mounted as RAM drive B. Files are stored uncompressed under their names without `.Z`. Writes are lost at power-off. Because of that, `FileFind` tries a name that misses in its other form too, the name the file has on the ISO (`ACTask.HC:135` looks for `StandBy.DD.Z`); `FilesFind` and `Copy` do not, so `Copy("Accts.DD.Z",...)` in `Apps/Budget/Install.HC` copies nothing |
| I23 | Where is the kernel loaded? (step 4.6) | At a preferred base of 256 MB (`kernel/build.rs`, `/BASE:0x10000000`). lld's default, 0x140000000, lies above 4 GB on machines with more than 5 GB, too far for a RIP-relative operand from the code pool. The firmware may still relocate the image; `mem::init` then fails with a message if no code pool fits |
| I24 | How does HolyC code drive the lexer? (step 4.11) | `CmpCtrlNew` makes a real `CCmpCtrl` and a `holyc::prs::Prs` kept in a table by the record's address. After each call the kernel writes `token`, `cur_str`, `cur_str_len`, `cur_i64`, `cur_f64` and `hash_entry`; before each it reads `htc.hash_table_lst` (NULL stops define expansion) and `CCF_USE_LAST_U16`. `LexAttachDoc` lexes the text `DocSave` makes |
| I25 | Who are the built-in key devices and `<CTRL-ALT>` callbacks? (steps 4.10, 4.11) | Rust. Their entries in `keydev` hold small marks (1, 2, or the letter) instead of HolyC addresses, and the walks of `PutKey`, `PutS` and the keyboard handler run them directly; HolyC entries are called through `task::call` |
| I26 | What does the display call take? (step 4.7) | The four colour planes that `DCBlotColor4` makes, so the screen zoom of `GrZoomInScrn` keeps working, through `FBUpdate` of `patches/Kernel/KernelUEFI.HH`. Only 8-pixel groups that changed are redrawn |
| I27 | What does the kernel boot into? (step 4.12) | The desktop: Adam runs `StartOS.HC` after the self-checks. `\Test.HC` on the boot volume replaces it for the tests. The phase-3 prompt is gone; a terminal's prompt writes `prompt` to the serial log, and tests read results that `RawPrint` copies there |
| I28 | How does HolyC code reach the kernel's assembler labels? (step 4.11) | As `Export` symbols of the compiler: `MEM_E801`, `MEM_E820`, the page-table counts (zeros), `SYS_IDLE_PT` (the idle point of the scheduler), `SYS_RAM_REBOOT` (a halt) and the two core start-up bounds |
| I29 | How does `Caller` find HolyC frames? (step 4.11) | Each generated wrapper records the address of its argument slots; the thunk's frame lies just below, so `Caller` walks the RBP chain from there |
| I30 | `Cmp` and `Load` with `.BIN` files? (phase 5, question 1) | A compile check without `.BIN` files. `Cmp` compiles the file as `ExeFile(name,CCF_JUST_LOAD)` does, with the `#ifaot` branches, writes no file, prints `Errs:`, and returns the error count (0 or 1: the compiler stops at its first error). `Load` with `LDF_JUST_LOAD` returns NULL and reads nothing; without it, it traps. The editor's compile check (`DocCodeTools.HC:441`) then works. An AOT compile on the original starts from an almost empty table, so a file must include its headers as a `.PRJ` file does; the kernel's compile sees the task's symbols and accepts such a file too. The back end has no relocatable output, so `.BIN` modules can be neither written nor loaded; no phase plans it |
| I31 | What does "passes" mean for the test suite? (phase 5, question 2) | A test passes when it runs to its end without a stall, fault, throw or compile error, as on the reference machine; Titanium may stall, and BattleLines' body is not run (I53). In addition `test_kernel_suite.py` and `tos_suite.py` save a screen at each closing point of each test (before each `DeathWait`, and where the next test starts), for review by eye when a phase closes. There is no automatic comparison: many demos animate or call `Rand` |
| I32 | Do files written at run time survive? (phase 5, question 3; Track F question 4) | No. The RAM disk is lost at power-off and `Reboot` until the disk drivers of phase 7, including the registry and saved documents. The suite writes and reads its files within one boot |
| I33 | How fine are the line tables? (step 5.4) | One entry per statement: the parser marks each statement of a block, its closing brace and the statement after a local declaration, and the back end records the code there. The original's entries follow the lines its intermediate code was made on, look-ahead included, so the two differ line by line; the first and last entries, which `Uf`, `sizeof` of a function and Psalmody use, mean the same |
| I34 | How does the debugger run? (step 5.5) | As on the original, in the task that faulted, on its stack. `cpu::interrupt` hands `INT I_DBG`, breakpoints, single steps and exceptions in HolyC code (a `rip` outside the kernel image) to `cpu::debug`, which saves the registers into the task, runs the ported `Fault2` and puts them back into the interrupt frame. A double fault and a fault in Rust code still dump and halt, and so does an exception thrown in Rust code that nobody catches |
| I35 | Who removes the arguments of a variadic `argpop` function? (step 5.2, #13) | The callee, as in the original: for `Ff_ARGPOP` without `Ff_NOARGPOP` the caller removes nothing (`PrsExp.HC:572-583`, `IC_ADD_RSP1` emits no code, `OptPass789A.HC:1038`), and the function's `RET` removes its members, `argc` and `argv` counted (`OptPass789A.HC:409-416`). `CallStkGrow` is the only such function in the tree. Its slot holds `task::call_stk_grow_fast`, bound after the kernel headers compile (`hc::bind_call_stk_grow`). With enough stack left it removes its four fixed arguments and jumps to `fp`, as `KTask.HC:117-127` does, 32 bytes per level of StkGrow's `Recurse` like 5.03. Otherwise it calls the export's thunk, which grows the stack, on a copy of the arguments, then removes them all. It keeps 0x2000 bytes for the Rust frames of a grow on top of the caller's threshold. Painted stacks under the debug kernel used at most 4745 bytes, for an `OutMem` throw; a release kernel does not link on main, so its frames are unmeasured. With threshold 0x100 the port grows safely, while 5.03 itself faults. A user-defined `argpop` variadic function and a call through a function pointer both fault on 5.03, where the pointer's type has no `argpop`; the port keeps that behaviour |
| I36 | Where do `%p` and `%P` come from? (step 5.2) | `klib` prints them through a callback, `klib::str_print_join_fun_seg`, which the kernel fills from its symbol tables (`api::fun_seg`, `StrPrintFunSeg` without its cache). Without the callback they fail as before |
| I37 | May task stacks share hardware pages with generated code? (G8-tcg, #15) | No. Initial and grown `CTaskStk` allocations begin on a 4 KiB boundary and reserve a whole number of hardware pages. The original allocator uses 512-byte blocks; compiler allocation changes in 9dfc812 placed JIT code on a window-manager stack's boundary pages, making TCG treat stack writes as self-modifying code. `stk_size` reports the guaranteed stack span after the record (default `0x40FE8`, formerly `0x403C0`), not the aligned allocator's underlying size. `Free` follows the existing aligned-allocation header. Measured default backing grows from 263,168 to 525,312 bytes because of existing heap buckets; the 256 MiB boot gate passes. Keep the normal heap and calling conventions unchanged; do not disable debugger/profiler features or extend gate timeouts. See [TCG-Boot-Investigation.md](TCG-Boot-Investigation.md). A stack that `CallStkGrow` grows is at least what the original gives: its `stk_size` is the whole block `TaskStkNew` gets, its `MSize`, about twice a big request (`KTask.HC:104`), and StkGrow's exact grows depend on that. The port therefore asks for a block that holds the original's span (`klib::mem::msize_for`) after the 4 KiB alignment, which is the next power-of-two bucket, and reports every whole page of it. Initial task stacks keep the page-rounded request (#13) |
| I38 | How does the kernel reset and turn off the machine? (phase 7, issue #28) | Without an AML interpreter, from the tables alone (`kernel::acpi`, parsed by `klib::acpi`). `Reboot` and `<CTRL-ALT-DEL>` try the FADT's reset register (only when RESET_REG_SUP is set, the FADT revision is 2 or more, and the register is one whole byte in memory, I/O or PCI configuration space of bus 0), then the i8042 reset command 0xFE, then a triple fault, half a second apart, logging each step. `PowerOff`, declared in `patches/Kernel/KernelUEFI.HH` because the original has none, writes SLP_TYP and SLP_EN to the PM1a and PM1b control ports. A nonzero extended port field in I/O space takes precedence over the 32-bit one, as ACPI requires; one in another space falls back to the 32-bit field. SLP_TYPa and SLP_TYPb come from `Name(\_S5_, Package(){...})` in the DSDT, else the first SSDT that has it, found by a walk of the definitions: `Name` objects and `Scope` bodies are read, methods, devices, conditionals, buffers, strings and packages are skipped by their lengths, and only a root `_S5_` with constant integers counts. A definition the walk does not know stops it with an error; inside a `Scope` the error stays in that scope. An `_S5_` behind an `If` or computed by a method is not found. `PowerOff` returns FALSE and logs the reason when the FADT is hardware-reduced, names no PM1 control port, no usable `_S5_` exists, or SCI_EN is clear. ACPI mode is not switched on through SMI_CMD and `_PTS` is not run. Under QEMU 11.1 with OVMF, i440fx has a revision 1 FADT and resets through the i8042, q35 resets through port 0xCF9, and both turn off through S5 type 0; `tools/scripts/test_power.py` checks this |
| I39 | What is the P7-audio preparation boundary? | Pure protocol helpers in `klib::hda`, tested on the host. PCM fixtures use 48 kHz, 16-bit stereo and at most one second per buffer. Kernel integration must preserve the piano-key `Snd` boundary and enforce DMA stop and timeout policy; the host buffer limit does not replace those requirements. See [P7-Audio-Host.md](P7-Audio-Host.md) |
| I40 | How do the APs start? (#19) | Targeted xAPIC INIT/SIPI from MADT identities, with a reserved firmware low page, generated per-core CCPU/CTSS state, page-isolated stacks and private AP halt-only IDTs until an AP gets its Seth task. A failed attempt is atomically fenced and stops further startup, with permanent quarantined resources; online-only, truncated and unsupported IDs are reported. Each checked-in AP waits for its Seth task and takes it with a compare-and-exchange that Adam can fence first, then takes the shared IDT and runs it (I46). See [P6-AP-Startup.md](P6-AP-Startup.md) |
| I41 | How does AD2 instrument guest tests? | Opt-in `dev-guest-events` in Cargo's debug profile enables bounded version-1 COM1 records; release profiles compile emission out. The existing runner records them and uses structured prompt counts once a protocol marker is seen, retaining legacy fallback for older kernels. Test results mean normal execution without compilation error or uncaught throw, not assertion or output equivalence. Raw logs remain intact; the differential comparator removes only validated event frames from its comparison view. No input/command channel or new ABI is added. See [AD2-Guest-Events.md](AD2-Guest-Events.md) for validation evidence and limits. |
| I42 | What does `ATARep` do without ATA drivers? (G8, #18) | It reports what this kernel supports and does not probe. It keeps the original's prompt and key (`DskATAId.HC:123-141`) for compatibility, so `s` returns 0 and any other key continues, but no probe happens after the prompt. It then prints that ATA and ATAPI probing is not supported and that no ports were probed, with the count of registered ATA and ATAPI block devices (`klib::dsk::ata_blk_dev_cnt`, 0 on the RAM disk). It clears `*_head` when it is given and returns 0 probe hits. `just_ide` only narrows the probe, so it changes nothing. It does not claim that the machine has no ATA hardware: QEMU's boot volume is itself an IDE disk under `-M pc`. `ATARepFind`, `ATAProbe` and the ATA drivers stay in phase 7. This is not an exception to I31 |
| I43 | How does the NVMe driver attach, wait and reach HolyC? (#24) | Admission only through a development route: a `KERNEL_NVME=qemu` build and QEMU's model (1b36:0010). That route rests on QEMU's draining Controller Reset; hardware is refused until a firmware-quiescence route exists. Waits poll with a 1 s HPET deadline and a frozen-clock watchdog (one million identical readings) and do not yield, because `klib::dsk` runs with interrupts off and has no drive locks. The disk is a `BDT_ATA` device whose blocks `klib::dsk` sends to `Ctx::hw`, and `BlkWrite` is a write then a flush. A failure takes the controller offline for the boot with its DMA pages quarantined. OVMF's high BAR0 is mapped by one extra identity region in two spare table pages of `paging::init`. `KERNEL_NVME_FAULT` (debug builds only) injects one fault into the first I/O command, so the failure paths are shown in boots. Hardware admission is handed to phase 8. See `docs/P7-DMA-Integration.md` |
| I44 | What happens when the original's behaviour depends on undefined behaviour? (#177) | A minimal patch in `patches/` makes it defined, with the value 5.03 is observed to produce. The first case is `Refresh` in `Adam/WinMgr.HC`, whose uninitialised `old_full_refresh` decides the terminal's `DOCF_DO_FULL_REFRESH` bit: 5.03 keeps it set, the port's compiler cleared it, and BattleLines' first run in a boot then stalled the suite in 11 of 15 fresh boots. The patch sets it to TRUE: 1 stall in 56 boots after it, against 0 in 45 on 5.03; the cause of that remaining stall is unresolved and may be shared with 5.03. Each such patch carries a "UEFI port" comment and is listed in section 5.6. User approval: 2026-12-09 |
| I45 | How does xHCI attach and enumerate before HID consumers? (#25) | Only QEMU's model (1b36:000d), in a debug `KERNEL_USB=qemu` build using the bundled OVMF fixture. Reset precedes owned DMA publication; one CPU0 task serializes commands and control transfers, with one-second waits, a frozen-clock watchdog and a ten-second enumeration limit. Device refusals disable only their slot; controller faults disable mastering and quarantine memory for the boot. Acknowledged Disable Slot permits normal reconnect with a new generation. HID report consumption and USB-only debugger input remain #26; hardware remains refused. See `docs/P7-USB-Runtime.md` |
| I46 | How do cores share the kernel? (#20) | As the original does: a Seth and an idle task per AP, `JobQue`, `SpawnQue`, `MPInt` and the tick forwarded by IPI from core 0's LAPIC timer, with the original's spin locks on queues, heaps, the dying queue and the CMOS clock, and locked instructions for `++`, `--`, `+=`, `-=`, `&=`, `|=` and `^=` in `lock{}` (other operators there are refused). Where the port keeps state the original keeps per task, or where the Rust code took no lock the original takes, it adds one: a compiler lock per compiler operation (re-entrant for its task, given up while generated code or a HolyC callback runs and on a throw; a kill or break of its owner waits for the operation's end; a service's exception is copied out before the lock is given up), `#exe{}` streams per task, one disk lock around `klib::dsk`, `Caller`'s frame per core, one lock for COM1 and the raw console, and atomic access to `jiffies` and `mp_cnt`. A Seth task that does not start in time is fenced or halted before the count stops. `TaskExe` suspends a `JOBf_WAKE_MASTER` master before the job is visible. The `<CTRL-ALT>` keys never make core 0 run another core's task. See [P6-Jobs-Design.md](P6-Jobs-Design.md) |
| I47 | When does the runner type into a terminal it opened? (AD3, #184) | Every terminal prompt emits `ready prompt`, and a background terminal can reach its first prompt at any time, so neither a count nor an unseen task identifies the new terminal. The `<CTRL-ALT-T>` handler therefore emits `diagnostic info ctrlaltt.task <task_num>` for the task it spawned, and each prompt is preceded by `diagnostic info prompt.task <task_num>`. After byte 0x14, `run_kernel.run` types the rest of its keys only once the first `ctrlaltt.task` event after the key names a task that also has a `prompt.task` event; the two may arrive in either order. On kernels that name no task (older recorded runs, logs without events), one more readiness of the awaited stage is required instead. A suite chunk's typed `#include` once arrived garbled when typed after a fixed two-second wait. Liveness and the deadline are checked before a readiness is accepted and before every key. A typing that stops half way, because the new terminal never prompted, QEMU ended or the deadline passed, fails the run at stage `keys`: `run()` raises, so `test_kernel.py`, the suite and every other caller fail. See [AD3-Development-Recipe.md](AD3-Development-Recipe.md). |
| I48 | How does the AHCI driver attach, wait and reach HolyC? (#23) | Admission only in a `KERNEL_AHCI=qemu` build and only for QEMU's ICH9 model (8086:2922 with QEMU's subsystem 1af4:1100, and an IDENTIFY model starting `QEMU HARDDISK`; class 01/06/01, BAR5 32-bit non-prefetchable memory), following I43. The port is chosen by the firmware's completed SATA signature, then the HBA is reset before owned zero-filled DMA memory (one metadata page and a 128 KiB bounce buffer, 33 pages) is installed. One non-NCQ slot-zero command at a time; requests larger than the bounce buffer are split, never truncated. Waits poll with a 1 s HPET deadline, a frozen-clock watchdog and a poll ceiling, without yielding, as I43. QEMU's reset diagnostic task file (0x130) is admitted only before and during IDENTIFY. Any timeout, PxIS error, task-file error after completion or short transfer takes the disk offline for the boot, disables bus mastering and keeps its DMA pages quarantined; there is no retry. The disk is a `BDT_ATA` device in the same `klib::dsk` hardware dispatch as NVMe; `KERNEL_AHCI_FAULT` (debug builds only) injects one fault into the first I/O after mounting, or with `flush` into the first flush. A task-file error is not recovered by a port reset. See [P7-AHCI-Host.md](P7-AHCI-Host.md) |
| I49 | How do USB keyboards and mice reach the input paths? (#26) | Through the existing PS/2 paths, not new ones. The USB service task keeps one interrupt-IN transfer per boot interface and copies reports into bounded queues. Keyboard reports are decoded by `klib::hid` into PS/2 set 1 bytes from the timer tick, which first publishes the interrupted RIP, so `in_irq` `<CTRL-ALT>` keys act at interrupt level as with IRQ 1. A full keyboard queue replaces its newest report, and detach releases every held key. Mouse packets are applied at task level by `KbdMsHndlr`; a full queue merges into the newest packet with the new buttons. Key repeat follows the last `KbdTypeMatic` byte. Without an i8042 only the USB development admission build boots, and it never touches the controller's ports. Debugger input stays PS/2 only. See [P7-HID-Integration.md](P7-HID-Integration.md) |
| I50 | How does the first HD Audio playback attach and stop? (#27) | Only QEMU's `intel-hda` (8086:2668, `msi=off`) with one `hda-duplex,mixer=on` codec (`0x1af40022`), in a debug `KERNEL_HDA=qemu` build. CPU0 claims and maps it before the APs and clears the BME OVMF leaves set; Adam plays one 250 ms tone in a one-second, two-entry BDL built with `BdlEntry`, by polling with HPET deadlines and a frozen-clock bound, then stops it at 750 ms. Pages are freed only after RUN, SRST, both ring engines and BME are read back clear and positions stay stable for 250 ms; otherwise they stay quarantined for the boot. `Snd` is unchanged and remains the PC speaker. See [P7-Audio-Runtime.md](P7-Audio-Runtime.md) |
| I51 | How does the AD5 prototype run in the kernel before AD6 and AD7? (#36) | Only in a debug build with `KERNEL_AD5=qemu`; every other build, release included, boots the compatibility profile unchanged. Adam spawns a task instead of running `StartOS.HC`; it reads `/Proto.ELF` from the RAM disk, checks and relocates it with `klib::elf` (D15: ELF64 x86-64 `ET_DYN`, ascending non-overlapping `PT_LOAD` segments, no `PT_INTERP`, `PT_TLS`, `DT_NEEDED` or initialisers, no text, REL, RELR or PLT relocations, `R_X86_64_RELATIVE` only, at most 16 MiB, segment alignment at most 4096) into Adam's code heap, makes itself the focus task, and calls `proto_main` in the System V convention with the version-1 `Svc` table of `tools/prototypes/ad5/app.rs`. The application runs in ring 0 in the kernel's address space without isolation; `exit` throws to the runner's try, which logs `ad5 exit <status>` and halts. The table is experimental and not an application ABI: AD6 owns the kernel entry and AD7 the loader. See [AD5-Prototype.md](AD5-Prototype.md) |
| I52 | How is the compatibility profile installed and booted from disk? (#29) | `NVMeInstall()`, in a `KERNEL_NVME=qemu` build only, writes a blank QEMU NVMe disk (no MBR signature in LBA 0, model `QEMU NVMe Ctrl`, 512-byte blocks), once per boot, on core 0 under the disk lock: a GPT with a 128 MiB FAT32 ESP at block 2048 holding the boot volume's `\EFI\BOOT\BOOTX64.EFI` and drive B as `TEMPLEOS.IMG`, and a data partition over the rest, type E124AEDC-6858-4106-96D9-5DB68FAFDB4C, holding an empty RedSea file system. The ESP is written once by the pure `klib::install`; RedSea is the writable file system, drive C at the next boot through `gpt_drvs_add`. Order: partitions, flush, both GPT copies, flush, protective MBR last, flush, so an interrupted install leaves a blank disk that can be installed again; the source medium is only read. `KERNEL_INSTALL_FAULT=stop` (debug) stops before the MBR. A disk with any MBR or GPT, a disk under about 145 MiB and a default build are refused without a write. See [P7-Install.md](P7-Install.md) |
| I53 | Does BattleLines gate the suite? (#177, #21) | No. User decision of 2026-12-09: `tos_suite.chunks` keeps BattleLines' `TS` marker but drops its body for both runners, and `test_kernel_suite.py` reports it as `skipped: #177`. Its `Exit;` intermittently lands in the answer line, on 5.03 too (#177), and after PR191 it stalled chunk 0 in 4 of 4 fresh boots, blocking every suite run. The I44 patch stays. See [P6-Acceptance.md](P6-Acceptance.md) |
| I54 | How is the boot profile chosen, and what do modern processes rest on? (AD6, #37) | The file `Profile.TXT` in the root of the boot volume, at most 64 bytes, read before boot services end like `Test.HC` and checked by `klib::profile::select`: missing (only when the firmware reports it not found) or `compatibility` (trailing spaces, tabs, CR and LF ignored) boots the compatibility profile unchanged; `modern` logs that protected processes are not implemented, emits `diagnostic error profile.modern` and halts after the GDT and IDT are loaded but before paging, tasks or the RAM disk are set up; anything else, and a file that is there but cannot be read, is refused with `diagnostic error profile.invalid` and halts. No HolyC, export or AD5 ring-0 runner is reachable in the modern profile, so it never claims isolation it lacks (D12). A file, not a build setting or load option: one image serves both profiles, and OVMF's fallback boot passes no load options. The contract #38 to #40 implement: modern page tables of their own (supervisor-only kernel identity map in PML4 entry 0, user space in entries 1 to 255, W^X 4 KiB user pages, SMEP, SMAP, NXE), a CPUID check for SMEP, SMAP, NX and `syscall`, `syscall` with its own flat GDT, `SFMASK` and per-process kernel stacks, ABI version 1 (twelve calls including `process_spawn`, `map_anon` and `unmap`, negative errors, unsigned exit status), a start block in `rdi`, fixtures loaded at a fixed base by #38 until #40's loader, 16 MiB and 32 processes per bound, generation-checked handles (64 per process, no transfer in version 1), copying channels (16 messages of 4,096 bytes), 10 ms round-robin preemption on core 0 by the I13 timer, one terminal record per process, and ring-3 faults ending only the culprit. Scenarios S1 to S13 and their entry points are in [AD6-Process-Contract.md](AD6-Process-Contract.md). The events `profile.cpu`, `proc.start`, `proc.end` and the ready stage `modern` are specified, not yet emitted |

## 11. Gaps in the research

These files were grepped but not read in full. They may hold further hardware assumptions or semantics that change details of this plan.

- Kernel: `KMathA/B`, `StrA/B`, `StrPrint`, `StrScan`, `FileSysFAT`, most of `FileSysRedSea`, `DskDir*`, most of `KernelA.HH`, `KernelB.HH`, `KernelC.HH`.
- Compiler: the bodies of `BackA/B/C`, most of `OptPass012`, the instruction encoder in `Asm.HC`, `UAsm.HC`.
- Adam: `DocRecalc`, the sprite editor, `FileMgr`, `DskPrt`, `AMathODE`. Individual apps and demos were categorised, not read.
