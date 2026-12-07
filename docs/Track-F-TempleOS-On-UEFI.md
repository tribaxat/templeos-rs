# Track F: TempleOS on UEFI (phase 4)

Work plan for phase 4 of [Implementation-Plan.md](Implementation-Plan.md), steps 4.1 to 4.13. It starts from the kernel of [Track-E-Kernel-Services.md](Track-E-Kernel-Services.md) and the compiler of [Track-D-Back-End.md](Track-D-Back-End.md). Rules, layout and commands are in [../CLAUDE.md](../CLAUDE.md). State on 2026-12-07: F1 to F12 are done; phase 4 is closed. [Phase-4-Remaining.md](Phase-4-Remaining.md) lists the open work in order.

## 1. Goal

Phase 4 is done when QEMU with OVMF and no BIOS support shows the TempleOS desktop, a command typed in a terminal compiles and runs, and the programs in `Apps/` start. The unassembler, the debugger, `Cmp` and `Load` are phase 5; a second core is phase 6; a real disk is phase 7.

## 2. Starting point

| Part | State |
|---|---|
| `holyc` | Compiles and runs HolyC one statement at a time on a Windows host. `asm{}` blocks are a compile error. It allocates from one fixed region by moving a pointer forward. It reaches global variables with RIP-relative operands and reads `Fs` from a fixed cell. |
| `klib` | Heap, queues, hash tables, strings, `StrPrint`, `StrScan`, dates, sort, maths, ACPI parser, scan-code decoding. No file system, no `.Z` codec. |
| `kernel` | Boots under OVMF, runs Rust tasks with the original scheduler, echoes the keyboard at a Rust prompt. It does not link `holyc` and has no disk, no mouse and no jobs. |
| Tools | `redsea_mkiso.py` builds a RedSea ISO from a directory. `redsea_extract.py` reads RedSea images and `.Z` files. |

## 3. What Adam needs, measured

A scratch script took every name in `Kernel/Kernel.MAP` and `Compiler/Compiler.MAP` that is not a constant or class of `KernelA.HH` or `CompilerA.HH` (1,444 names) and looked for it in the identifiers of `Adam/` without `Adam/Opt/`, `StartOS.HC`, `MakeHome.HC`, the `Home*.HC` files and `Once.HC`. Comments, strings and DolDoc markup were removed first. The count is approximate: a name used only in `Adam/Opt/Utils/` is missing, and a local variable with the name of a kernel symbol is counted.

- Adam and the home files use 416 of the 1,444 names. `Apps/` adds 21.
- 95 are functions declared in `KernelB.HH` that the original implements in assembly or as compiler intrinsics. 27 are global variables of `KGlbls.HC`.
- 65 come from `Kernel/BlkDev/`, 17 from `Job.HC`, 12 from `KTask.HC`, 11 from `KDbg.HC`, 16 from `KMisc.HC`.
- 30 come from the compiler: `ExeFile`, `ExeFile2`, `ExePrint`, `ExePrint2`, `RunFile`, `Cmp`, `Option`, `StreamPrint`, `LastFun`, `Lex`, `CmpCtrlNew`, `CmpCtrlDel`, `LexAttachDoc`, `LexFirstRem`, `LexGetChar`, `LexExcept`, `LexExtStr`, `LexExpression`, `LexExpressionI64`, `LexExpressionF64`, `LexD2I32`, `LexD3I32`, `PrsKeyWord`, `OptClassFwd`, `MemberMetaData`, `HashEntrySize`, `HashTableSize2`, `U`, `Un` and the global `cmp`.

Other facts that shape the phase:

- `asm{}` blocks in the code compiled at boot are in `Adam/Gr/GrAsm.HC` (410 lines) and `Adam/Gr/GrTextBase.HC` (363 lines) only. The five other files with `asm{}` are the boot loaders in `Adam/Opt/Boot/`, which step 4.8 removes from `MakeHome.HC`. No file in `Apps/` has an `asm{}` block.
- `interrupt` functions exist only in `Demo/Lectures/PCIInterrupts.HC` and `Demo/MultiCore/Interrupts.HC`. Adam has no `lock{}` statement. Neither is needed in phase 4.
- Port access in Adam, outside `Adam/Opt/`, is in `GrPalette.HC` (16 uses), `GrScrn.HC` (4) and `GrInitB.HC` (2).
- HolyC code calls the lexer and reads `CCmpCtrl` members in `Adam/DolDoc/DocCodeTools.HC`, `DocInit.HC`, `DocPlain.HC`, `DocTree.HC`, `Adam/Gr/SpriteCode.HC` and `Adam/Menu.HC`.
- HolyC code walks or edits hash tables in `Adam/AHash.HC`, `ADbg.HC`, `AutoComplete/ACFill.HC`, `ACInit.HC`, `ACTask.HC`, `DolDoc/DocForm.HC`, `DocHighlight.HC`, `DocInit.HC`, `DocLink.HC`, `DocPlain.HC`, `DocRecalc.HC`, `DocRun.HC`, `Gr/GrBitMap.HC`, `Gr/SpriteCode.HC` and `StartOS.HC`.
- The extracted tree is 39 MB uncompressed. The RAM disk image is therefore well under 64 MB.

## 4. Design

### 4.1 Where code goes

| Crate | New content | Tested by |
|---|---|---|
| `holyc` | `asm` (assembler, tables from `Compiler/OpCodes.DD`), the lexer and compiler functions that HolyC code calls, allocation through the host instead of a fixed region | Host tests; the differential set; a byte comparison with the reference machine for the assembler |
| `klib` | `dsk` (block devices on memory, drives, RedSea, directories, files), `compress` (`.Z`), `job` structures that need no hardware | Host tests against `redsea_extract.py` and probes on the reference machine |
| `hcbindgen` | A second output: the export table and the argument-unpacking wrappers for the kernel functions the kernel implements | A host test that fails when the checked-in output is stale |
| `kernel` | `hc` glue (export table, `Host`, calls into HolyC), `ramdisk`, `gr` (the display call), `ms` (mouse), `snd`, `pci`, `job`, `keydev`, `dbg` entry points | `test_kernel.py`, `test_kernel_ref.py`, and a differential run inside the kernel |
| `tools/scripts` | `gap.py`, `mkimage.py` | `test_redsea.py` for the image |
| `patches/` | Our copies of the HolyC files of plan section 5.6 | The image build |

### 4.2 The boundary in both directions

- **HolyC to Rust.** `Back::thunk` (`holyc/src/run.rs:226`) already writes a thunk into the code heap for a function of type `extern "win64" fn(args: *const i64) -> i64`, and `extern "C"` on `x86_64-unknown-uefi` is that convention. Step 4.1 therefore generates no assembly. `hcbindgen` reads the prototypes of `KernelB.HH`, `KernelC.HH` and `CompilerB.HH` and writes, for each name in `kernel/exports.txt`, one wrapper that unpacks the argument slots and calls a Rust function with typed arguments, and one entry of a name table. A Rust function whose signature differs from the header then fails to compile. This follows the rule that thunks are generated, not hand-written.
- **Rust to HolyC.** The kernel calls HolyC function pointers: task entries, `fp_getstr2`, `fp_doc_put`, `fp_update_ctrls`, `fp_set_std_palette`, key device handlers, job functions and the compare function of `QSort`. One assembly routine pushes the arguments, calls, and keeps the registers the Rust convention treats as preserved. It replaces `Host::call`.
- **Exceptions.** A HolyC `throw` that passes a Rust frame drops it without running destructors (decision I15). Every exported Rust function that calls back into HolyC therefore holds no owned value across the call.

### 4.3 Compiler state when tasks interleave

The phase 2 compiler has one `Prs` that owns one `Back` and one symbol table, and it runs each statement to its end before it parses the next. In the kernel a statement can run for minutes and can `Yield`. Another task then compiles, or the running code calls `ExeFile` or `ExePrint` and enters the compiler again on the same task. The state is therefore split:

- **Per compilation** (`CCmpCtrl` in the original): lexer, include stack, current token, the stream buffers of `#exe{}`. One per call of `ExeFile`, `ExePutS` or the shell loop.
- **Per task**: the innermost symbol layer, which is the task's `hash_table`, and the heap that code and globals are allocated from, which is `Fs->code_heap`.
- **Shared**: Adam's symbol layer, call slots, the thunks, the exception stubs.

No `&mut` borrow of shared state is held while generated code runs. The compiler takes its state through a raw pointer before and after each call into HolyC, as `Svc` does today.

### 4.4 Memory and addresses

- Code and globals are allocated with `MAlloc` on the task's code heap, which is what the original does. The code pool is one region of at most 2 GB (decision I12), so `rel32` calls between any two pieces of generated code still reach.
- Generated code reaches a global that HolyC code defines through a RIP-relative operand. The firmware may load the kernel image more than 2 GB away from the code pool, so a kernel global (`cnts`, `dev`, `text`, `kbd`, `blkdev`, `sys_semas` and the rest of `KGlbls.HC`) is reached through a cell in the code heap that holds its address (decision I18). The globals stay statics of the kernel.
- `Fs` and `Gs` compile to `MOV RAX,FS:[0]` and `MOV RAX,GS:[0]` (`OptPass789A.HC:421-428`). The cell of `Host::fs` goes away in the kernel build.
- The Rust compiler runs on the stack of the task that compiles. A task stack is 256 KB and the identity map has no guard pages. Built without optimisation, the compiler overflowed that stack in `Adam/AMathODE.HC` and damaged the heap; the `holyc` crate is therefore optimised in every profile (decision I20). The depth it then needs has not been measured. If Adam still overflows it, each compilation gets a stack of its own.

### 4.5 The symbol table that HolyC code sees

The compiler keeps its own table (`holyc/src/sym.rs`) and `HashFind` builds HolyC records on demand (decision I6). That is not enough for Adam: the files listed in section 3 walk `Fs->hash_table->body[]` directly, `MapFileLoad` writes `src_link` into entries, and `DocForm` reads class members.

The compiler's table is the source of truth, and every symbol is also written into the task's real `CHashTable` when it is defined, in the layout of `KernelA.HH`: `CHashFun`, `CHashGlblVar`, `CHashClass` with its `CMemberLst` list and `CHashDefineStr` (decision I21, `Svc::publish`). A kernel function is entered as a `CHashFun` when its header declaration is compiled. Each function and global record carries `src_link` (`FL:file,line`), from which `SrcEdLink` and `Man` work. Not written: `CHashExport` entries for the kernel's functions and globals (only the compiler knows them), and the removal of an entry when its symbol is defined again; a newer entry shadows the older one, as a redefinition does in the original. A task's symbol layer is found by the address of its `CHashTable`, and it is dropped when `TaskEnd` deletes the table. What HolyC code adds to a table itself (frame pointers, words, defines through `DefineLoad`) the compiler does not need, except defines, which already flow back through `Svc`. This is open question 1 below.

### 4.6 Disk

- The image is a RedSea file system in a plain file, `TempleOS.IMG`, built by `mkimage.py` from `extracted/TempleOS` with the files of `patches/` laid over it. Files are stored uncompressed under their names without `.Z`, as `redsea_extract.py` leaves them; `FileRead` falls back to the other form of a name as the original does.
- `kernel::boot` reads the file from the EFI partition into memory taken from the firmware before `ExitBootServices`. The memory map then marks it as used, so no pool takes it.
- The image becomes a `BDT_RAM` block device with one RedSea drive, which is also the boot drive `:`. Writes go to memory and are lost at power-off. `Kernel/BlkDev/DskCache.HC`, the ATA and ATAPI files, `FileSysFAT.HC` and ISO files are not ported in this phase.
- The block layer and RedSea need no hardware and live in `klib::dsk`, so the host tests run them on the same image file that the kernel boots from.

### 4.7 Display

Adam draws into `gr.dc2`, an 8-bit 640x480 image, and `GrUpdateScrn` ends in `GrUpdateVGAGraphics`, which writes the four VGA planes (`Adam/Gr/GrScrn.HC:366-395`). The patched file hands the planes (zoomed when the screen is zoomed) to the kernel function `FBUpdate`, which maps each pixel through a 16-entry palette and scales by a whole number onto the frame buffer, as the text console of step 3.7 does. The patched `GrPalette.HC` writes and reads the palette through `FBPaletteSet` and `FBPaletteGet`. The three functions are declared in `patches/Kernel/KernelUEFI.HH`, which the kernel compiles after the five headers; `KernelB.HH` and `KernelC.HH` stay unchanged. Raw mode (`Raw`, `RawPrint`, `text.raw_col`) keeps using the console of step 3.7.

### 4.8 What stays out

| Item | Until | In phase 4 |
|---|---|---|
| `U`, `Un`, `Cmp`, `Load`, breakpoints, single step | Phase 5 | Bound to the trap, which reports the name and ends the statement |
| `Dbg`, `Fault2`, `Panic` | Phase 5 | Print the dump to the raw screen and the serial log and halt, as today (open question 3) |
| `Core0StartMP`, Seth tasks, `MPInt` | Phase 6 | `mp_cnt` is 1; `JobQue` accepts core 0 only |
| ATA, ATAPI, FAT32, `Mount`, `Fmt`, `DVDImageWrite` | Phase 7 | Trap; the patched `Mount.HC` offers nothing |
| `interrupt` functions, `lock` prefixes, `BP=` binary references | When a demo needs them | Compile error or the existing shortcut |

## 5. Open questions

The recommendation is the first option of each. Work on F1 to F3 and on F5 and F6 does not depend on the answers.

1. **Symbol table for HolyC code.** (a) Mirror, which is what steps F3 and F4 built so far (decision I21): the compiler's table stays the truth and each symbol is also written into the task's `CHashTable`, as in 4.5. It keeps the host tests and the phase 2 design. Its limit is that an entry which HolyC code removes stays known to the compiler. The only such caller in the code compiled at boot and in `Apps/` is `HashTablePurge(adam_task->hash_table)` (`StartOS.HC:16`), and nothing was seen to depend on it. (b) One table: `sym.rs` is rebuilt on `klib::hash`, so the kernel's hash tables are the only table, as in the original. It removes the double bookkeeping and changes most of the front end.
2. **Assembler scope.** (a) Table-driven from `OpCodes.DD` for every opcode, as plan step 4.6 says; the unassembler of phase 5 uses the same tables. (b) Only the instruction forms of `GrAsm.HC` and `GrTextBase.HC`, which is smaller now and is rewritten in phase 5 for `Demo/Asm/`.
3. **A fault in a HolyC task.** (a) Dump and halt until the debugger of phase 5 exists. (b) Dump, then end the faulting task unless it is Adam or the window manager, which makes step 4.13 quicker to work through and adds a path that phase 5 replaces.
4. **Files written at run time.** Answered (a) by decision I32 of the plan. (a) Accept that the registry and everything else written to the RAM disk is lost at power-off until phase 7. (b) Write the image back through firmware, which is not possible after `ExitBootServices` and would need a disk driver.

## 6. Steps

A step is done when its check passes, `cargo test`, `cargo fmt`, `cargo clippy --all-targets` and `cargo clippy -p kernel --target x86_64-unknown-uefi` are clean, the differential set passes, and `test_kernel.py` and `test_kernel_ref.py` pass. Changes to `unsafe` code, to the parsers of disk data and to the JIT get the `security-review` skill.

Each step that ports functions from the original starts by reading them, and adds a probe in `tools/scripts/probes/` where the function can run on the reference machine.

### F1. Gap list (plan step 4.3)

It comes first, because it sizes every later step.

- `tools/scripts/gap.py`: the scratch script of section 3, made exact. It parses the `public`, `extern` and `_extern` declarations of `KernelB.HH`, `KernelC.HH` and `CompilerB.HH`, finds which of them the files reached from `StartOS.HC` and `MakeHome.HC` use, and separately which `Apps/` and `Adam/Opt/Utils/` use. It prints the names that are not in `kernel/exports.txt` and are not compiler intrinsics, grouped by the original file that defines them.
- Sort the missing names into three lists in the script's output: needed to reach the desktop, needed by an application, and left to a later phase (section 4.8).

Check: the script runs on the extracted tree and its first list is the work list of F7 to F10.

### F2. Export table and calls in both directions (plan step 4.1)

Read first: `Compiler/PrsStmt.HC:116`, `Kernel/KernelB.HH`, `Kernel/KernelC.HH`, `holyc/tests/host/mod.rs`.

- `hcbindgen` gains the second output of 4.2: `kernel/src/exports.rs`, checked in like `klib/src/hc.rs` (decision I10), with a staleness test.
- Type mapping for wrappers: integers and pointers by size and sign, `F64` from its bits, `Bool` as `bool`, a variadic function gets `argc` and `argv`. Default arguments need nothing: the caller pushes them.
- The assembly routine that calls a HolyC address with N arguments from Rust.
- Global variables: the table also maps each exported global to the address the kernel allocated for it (4.4).
- Wrap what phase 3 already has: heap, strings, `Print`, hash tables, queues, dates, maths, `Spawn`, `Yield`, `Sleep`, messages, exceptions.

Check: the staleness test passes. A host test calls a generated wrapper with an argument block and gets the result of the Rust function.

### F3. Compiler inside the kernel (plan step 4.2)

Read first: `Kernel/KTask.HC:302-420` (`ExeCmdLine`, `SrvCmdLine`, `UserCmdLine`, `UserTaskCont`), `Compiler/CMain.HC` (`ExePutS`, `ExeFile`, `ExePrint`, `RunFile`), `Compiler/Lex.HC:1-120` (`CmpCtrlNew`, `LexGetChar` with `CCF_PMT`).

- `holyc` allocates through a function of `Host` instead of a region it owns; the host test support passes its bump allocator, the kernel passes `MAlloc` on `Fs->code_heap`.
- The state split of 4.3. `Fs` and `Gs` through the segment registers when `Host` says so.
- `kernel::hc`: fills `Host` from the export table; `fun` and `data` look names up there; `trap` logs the name and throws.
- `ExePutS`, `ExePrint`, `ExePrint2`: compile and run text. `ExeFile` and `#include` wait for F5 and use an embedded copy of the five headers until then.
- The prompt task of step 3.13 becomes the shell loop: each typed line is compiled and run, a compile error or an uncaught exception prints and returns to the prompt. Compiler warnings print as on the original instead of being collected (choice P6 holds for the host only).
- Measure the compiler's stack depth on the host over the corpus (4.4).

Check: `test_kernel.py` types `"%d\n",6*7;` and a two-line function definition with a call, and finds the results in the log on every machine set-up. A second task compiles while the first sleeps inside a statement.

### F4. Symbols for HolyC code

Read first: `Kernel/KHashA.HC`, `KHashB.HC`, `Kernel/KLoad.HC:1-100` (`LoadKernel`, `SysSymImportsResolve`), `Compiler/CHash.HC`, `Compiler/PrsVar.HC:408-721`, `Adam/AHash.HC`, `Adam/ADbg.HC`, and every use of `HashRemDel`, `HashDel` and `HashTablePurge` in `Adam/`.

- After open question 1 is answered: write the records of 4.5 at definition time, one symbol layer per task table, `HashSrcFileSet` and `src_link` on each entry, `ClassMemberLstDel` connected so `klib/src/hash.rs:265` no longer leaks.
- Adam's table gets a `CHashExport` entry per exported kernel function and global, which is what `LoadKernel` gives the original.
- `Spawn` chains a new task's table to its parent's, and a statement compiled in a task defines its symbols in that task's table.

Check: a probe on the reference machine prints, for a fixed list of symbols of each kind, the entry type bits, sizes and member counts that `HashFind` returns; the same HolyC file run in the kernel prints the same lines. `Demo/ClassMeta.HC` stays in the differential set.

### F5. RAM disk, block layer, RedSea, `.Z` (plan steps 4.4 and 4.5)

It needs only F2 and can run beside F3, F4 and F6.

Read first: `Kernel/BlkDev/DskStrA.HC`, `DskDrv.HC`, `DskBlkDev.HC`, `DskBlk.HC`, `DskClus.HC`, `FileSysRedSea.HC`, `DskDirA.HC`, `DskDirB.HC`, `DskDirContext.HC`, `DskFind.HC`, `DskFile.HC`, `DskCFile.HC`, `DskCopy.HC`, `Kernel/Compress.HC`, and [01-ISO-and-file-formats.md](reverse-engineering/01-ISO-and-file-formats.md).

- `klib::compress`: `ExpandBuf`, `CompressBuf` and the `CArcCompress` header checks. Every length and offset read from a file is validated before use.
- `klib::dsk` on the generated `CBlkDev`, `CDrv`, `CDirEntry`, `CDirContext` and `CFile`: the `BDT_RAM` path of `BlkRead` and `BlkWrite`, drive letters, the current directory per task, the path functions, `FileFind`, `FilesFind`, `FileRead`, `FileWrite`, `DirMk`, `Del`, `Cd`, `Dir`, `FOpen`, `FBlkRead`, `FBlkWrite`, `FClose`, cluster allocation in the RedSea bitmap.
- `tools/scripts/mkimage.py`: tree plus overlay to `TempleOS.IMG`. `run_kernel.py` puts the image beside the kernel on the EFI directory.
- `kernel::boot` loads the file; `kernel::ramdisk` mounts it. `ExeFile`, `RunFile` and `#include` read through `FileRead`; the embedded headers of F3 go away.
- The differential run inside the kernel: an image that also holds `holyc/tests/diff/*.HC`; the kernel runs each program in a task of its own and logs its output; a script compares with the `.txt` files.

Check: host tests read every file of an image through `klib::dsk` and compare with the tree it was built from, write files and read the image back with `redsea_extract.py`, expand every `.Z` file of the ISO to the bytes `redsea_extract.py` gives, and compress then expand. Corrupt images (a cluster chain out of range, a directory loop, a size larger than the image) return an error. In the kernel, `Dir;` lists the root and all 43 differential programs print the reference bytes.

### F6. Assembler (plan step 4.6)

It needs nothing from the kernel and can run beside F3 to F5.

Read first: `Compiler/Asm.HC`, `AsmInit.HC`, `AsmLib.HC`, `AsmResolve.HC`, `Compiler/OpCodes.DD`, `Adam/Gr/GrAsm.HC`, `Adam/Gr/GrTextBase.HC`. Remove the first four from "Files not read in full".

- Tables from `OpCodes.DD`, read at start-up as `Syms::load_opcodes` already reads the names.
- Instruction encoding by argument type as `PrsAsmInst` chooses it, local and global labels, `@@` labels, expressions resolved when the block ends, `DU8` to `DU64`, `ALIGN`, `ORG` if the two files need it, `IMPORT`, `USE64`, struct member offsets and `&` of HolyC symbols in operands.
- `asm{}` at global scope places code and exports its `::` labels; `_extern` binds a HolyC prototype to a label. `asm{}` inside a function joins the function's code.
- The shortcut at `stmt.rs:449` (operands not parsed by the opcode's table entry) is removed.

Check: `tools/scripts/probes/AsmRef.HC` assembles a list of instructions on the reference machine, one per form the tables hold, with no external reference, and prints the bytes; a host test assembles the same list and compares. Two differential programs call functions written in `asm{}`. `GrAsm.HC` and `GrTextBase.HC` assemble on the host without error.

### F7. Jobs, the shell and inter-task calls (plan step 4.10)

Read first: `Kernel/Job.HC`, `Kernel/KTask.HC` whole, `Kernel/MultiProc.HC:116-245` (`JobQue`, `JobResGet`), `Kernel/Sched.HC:211-275`.

- `JobsHndlr`, `TaskExe`, `TaskText`, `JobQue` on core 0, `JobResGet`, `JobResScan`, `JobDel`, `PopUp`, `PopUpPrint`, `XTalk`, `XTalkWait`, `XTalkStrWait`, `In`, `InStr`, `InFile`, `Msg`, `PostMsg`, `PostMsgWait`, `Adam`, `User`, `SrvCmdLine`, `UserCmdLine`, `SrvTaskCont`, `UserTaskCont`, `BirthWait`, `DeathWait`, `TaskWait`, `CallStkGrow` if the gap list names it.
- The parts of `TaskEnd` that phase 3 left out: releasing drives and jobs.
- The `<CTRL-ALT>` keys of the scheduler that need no debugger: `C`, `X`, `Del`.

Check: in the kernel, `Adam("I64 g=5;");` from a task makes `g` visible to another task; `PopUpPrint` returns the value of its expression; a task ended with `<CTRL-ALT-X>` is freed. `test_kernel_ref.py` compares what `Spawn` and `User` write into a task where the original has the same.

### F8. Display and patches (plan steps 4.7 and 4.8)

Read first: `Adam/Gr/GrScrn.HC`, `GrPalette.HC`, `GrInitB.HC`, `GrGlbls.HC`, `Kernel/Display.HC`, `Kernel/KMain.HC:65-87`, `Adam/ABlkDev/Mount.HC`, `Adam/DevInfo.HC`, `Adam/Opt/Boot/MakeBoot.HC`, `Once.HC`, `Misc/OSInstall.HC`.

- `kernel::gr`: the two functions of 4.7, and the `text` members Adam reads (`cols`, `rows`, `font`, `aux_font`, `raw_scrn_image`, the VGA alias members set to buffers of the right size so that unpatched reads stay in memory).
- `patches/`: `Adam/Gr/GrScrn.HC`, `GrPalette.HC`, `GrInitB.HC`, `Adam/ABlkDev/Mount.HC`, `Adam/DevInfo.HC`, `MakeHome.HC` without `/Adam/Opt/Boot/MakeBoot`, `StartOS.HC` with our header. Each patch changes the fewest lines that remove the hardware access and carries a comment that names the reason. `Once.HC` is patched only if the boot-source value the kernel reports cannot keep it away from the installer.
- Record every patched file and what changed in section 5.6 of [RustPort-Plan.md](RustPort-Plan.md).

Check: a HolyC statement typed at the prompt fills `gr.dc2` with a test pattern through the unpatched `Gr` library and the screenshot of `run_kernel.py` shows it in the right colours and scale. `py -I tools/scripts/test_redsea.py` checks that the image holds the patched copies and that `extracted/` is unchanged.

### F9. Mouse and the rest of the gap list (plan steps 4.9 and 4.11)

Read first: `Kernel/SerialDev/Mouse.HC`, `Kernel/KeyDev.HC`, `Kernel/KMisc.HC`, `Kernel/KDate.HC:145-170`, `Kernel/FunSeg.HC`, `Kernel/KDbg.HC`, `Kernel/PCIBIOS.HC:68-288`, `Kernel/EdLite.HC` if the gap list names it.

- `kernel::ms`: the second i8042 port, IRQ 12 through the IOAPIC to vector 0x2C, `MsHardDrvrInstall`, the packet handler, `MsSet`, `MsUpdate`, `GridInit`, `KbdMsHndlr` as the window manager calls it. The polling of decision I16 stops when `sys_winmgr_task` is set.
- `KeyDev.HC`: `KeyDevAdd`, `KeyDescSet`, `PutKey`, `CtrlAltCBSet`, `PutChars` through the key devices and `fp_doc_put`.
- `kernel::snd`: `Snd`, `SndRst`, `Beep` on PIT channel 2 and port 0x61, with `Ona2Freq` and `Freq2Ona` in `klib`.
- `kernel::pci`: `PCIReadU8` to `PCIWriteU32` and `PCIClassFind` through ECAM from the MCFG, with port 0xCF8 when there is no MCFG.
- Clock: `NowDateTimeStruct` from the CMOS ports, falling back to the time the firmware gave at boot plus jiffies.
- `FunSeg.HC` and source links: `SrcEdLink`, `Man`, `E`, the `Print` codes `%p` and `%P`, from the `src_link` of F4. Line numbers inside a function (`CDbgInfo`) are phase 5.
- `KDbg.HC` without the debugger: `ChkPtr`, `UnusedStk`, `TaskCaller`, `Caller`, `D`, `Dm`, `RawPrint`, `Raw`, `IsRaw`, `Silent`, `Panic`, and `Dbg` as in section 4.8.
- Everything else in the first list of F1: `Busy`, `tS`, `TimeCal`, `ScrnCast` as a stub that records nothing, `Reboot` through the ACPI reset register with port 0x92 as fallback, `ProgressBarsRst`, the colour strings of `KDefine.HC`.

Check: `gap.py` prints an empty first list. `test_kernel.py` moves the mouse through the QEMU monitor and finds the position in the log; a `Snd(60)` leaves the speaker gate bit set. Each ported function that can run on the reference machine has its probe and its `klib` test.

### F10. Run `StartOS.HC` (plan step 4.12)

Read first: `StartOS.HC`, `Adam/MakeAdam.HC`, `Adam/WinMgr.HC`, `MakeHome.HC`, `HomeSys.HC`, `Once.HC`, and each Adam file as it fails.

- The kernel's main task does what `KMain.HC:195-226` does: drives, keyboard and mouse, then `ExeFile("StartOS")` inside a try block, then `SrvTaskCont`.
- The compiler logs each file it opens to the serial port, so a failure names the file and line it stopped in.
- Work through the include order of `MakeAdam.HC` with these stops: the five headers; through `Gr/MakeGr`; through `WinMgr`; through `DolDoc/MakeDoc`; the end of `MakeAdam`; the window manager task draws; `MakeHome`; two terminals from `HomeSys.HC`.
- Every failure is fixed where it belongs: a compiler difference gets a differential program, a kernel function gets a probe. A workaround in a patched HolyC file is not allowed unless the cause is hardware.
- Settle the open question of the plan: whether Adam relies anywhere on a code address that fits in 32 bits.
- Measure the time from power-on to the desktop under WHPX and under plain emulation, and record it in [Implementation-Plan.md](Implementation-Plan.md).

Check: `test_kernel.py` boots to the desktop, waits for the log line of the second terminal, types `RawPrint(500,"%d\n",6*7);` into the terminal and finds `42` in the serial log, which the raw console copies there. A screenshot is saved beside one of the reference machine for comparison by eye; the wallpaper shows times and counters, so the two are not compared byte for byte.

### F11. Applications and demos (plan step 4.13)

- Start each of the 12 programs of `Apps/` and the demos that `Misc/OSTestSuite.HC` runs first, by typing in the terminal through the QEMU monitor. `OSTestSuite.HC` itself is the condition of phase 5.
- List what fails, with the cause where it is known, in a new section of [OSTestSuite-Reference.md](OSTestSuite-Reference.md) or a file beside it. Fix what is a defect of phase 4 work; leave what needs phase 5 to 7 and say which phase.

Check: every program of `Apps/` reaches its first screen. The list exists and each entry names a cause or says that the cause is unknown.

### F12. Close the phase

- `test_kernel.py` covers the prompt of phase 3 no longer; its machine set-ups boot to the desktop, and the fault builds still end in their dumps.
- `code-review`, `simplify`, `security-review` (the `.Z` and RedSea parsers, the assembler, the export wrappers, every new `unsafe` block), `ponytail:ponytail-audit` against the line-count rule, then the documentation check of `CLAUDE.md`.

## 7. Order

```
F1 ─► F2 ─┬─► F3 ─► F4 ─┬─► F7 ─► F8 ─► F9 ─► F10 ─► F11 ─► F12
          ├─► F5 ───────┤
          └─► F6 ───────┘
```

F5 and F6 are host work in `klib` and `holyc` and touch no file that F3 and F4 touch, so they can be done in parallel or handed to separate sessions. F10 is where the unknowns are; everything before it is sized by reading the original.

## 8. Risks

| Risk | Why it matters | Mitigation |
|---|---|---|
| Adam is the first large program the compiler runs | 36,000 lines against 43 small test programs; a wrong result shows far from its cause | The differential run inside the kernel (F5) before any Adam code; every Adam failure becomes a differential program |
| Compiler re-entry | A borrow held across running code is undefined behaviour and shows as corruption | The state split of 4.3 is done in F3, before any second task compiles; a test compiles in two tasks at once |
| The mirror of the symbol table drifts from the compiler's table | HolyC code reads stale or freed records | One function writes both; the probe of F4 compares with the reference machine |
| HolyC code reads `CCmpCtrl` members the Rust lexer does not keep | `DocCodeTools`, `SpriteCode` and `Menu` misbehave | F4 reads those six files and fills only the members they read after each `Lex` |
| A kernel global more than 2 GB from the code heap | A RIP-relative operand cannot reach it; the encoder refuses and the compile fails | Globals in the code heap (4.4); a machine set-up of `test_kernel.py` with 8 GB of RAM |
| Compiler stack use | No guard pages; an overflow corrupts the neighbouring allocation | Measured in F3; own stack per compilation if needed |
| A throw through Rust frames | Leaks or half-updated state | Exported functions that call HolyC hold nothing owned across the call (I15) |
| Boot time | All of Adam compiles at every boot, and QEMU without WHPX is slow | Measured in F10; the speed steps of phase 2 are already in |
| x87 against SSE2 in graphics and physics code | Pictures and motion may differ (decision D3) | Noted per program in F11, not fixed |
| Line count | The original block layer and assembler are about 5,000 lines | Only the RAM path and RedSea are ported; no function that the gap list does not name |

## 9. Size

Estimates from the size of the originals, not measurements.

| Part | Original lines | Rust lines |
|---|---|---|
| Export generator and call glue (F2) | - | 400, plus generated wrappers |
| Compiler in the kernel, state split, `Exe*` (F3) | 500 | 700 |
| Symbol records and `CCmpCtrl` members (F4) | 600 | 700 |
| Block layer, RedSea, `.Z` (F5) | 3,300 | 2,600 |
| Assembler (F6) | 1,700 | 1,400 |
| Jobs and shell (F7) | 1,000 | 800 |
| Display, mouse, key devices, sound, PCI, clock, the rest (F8, F9) | 2,000 | 1,600 |
| Scripts and patches | - | 400 |

The total is about 8,500 lines of Rust.

## 10. Documentation to update while working

- Tick steps 4.1 to 4.13 in [Implementation-Plan.md](Implementation-Plan.md) and rewrite step 4.1 once F2 is done, because no assembly is generated.
- Record the answers to section 5 and the choices of section 4 (globals in the code heap, the state split, the RAM disk form, the two new kernel functions) in section 10 of [RustPort-Plan.md](RustPort-Plan.md) and in "Decisions already made" of `CLAUDE.md`.
- Remove each file from "Files not read in full" in [reverse-engineering/README.md](reverse-engineering/README.md) as it is read: the `BlkDev` files, `Asm.HC`, `KernelB.HH`, `KernelC.HH`, `DocRecalc`.
- Put what the reading finds into [03-Kernel.md](reverse-engineering/03-Kernel.md), [04-Compiler.md](reverse-engineering/04-Compiler.md) and [05-Adam.md](reverse-engineering/05-Adam.md).
- Add `gap.py`, `mkimage.py`, `patches/`, the new modules and the new commands to "Layout" and "Commands" of `CLAUDE.md` and to `README.md`.
- Update "Status" in `CLAUDE.md` when the compiler first runs in the kernel, when the desktop first appears, and when the phase is done.
