# Track D: HolyC back end (phase 2)

Full work plan for phase 2 of [Implementation-Plan.md](Implementation-Plan.md), steps 2.1 to 2.14. Phase 3 can run beside it; the two tracks share no files.

Rules, layout and commands are in [../CLAUDE.md](../CLAUDE.md). Tick the steps in `Implementation-Plan.md` as they finish; this file gives the design, the order and the detail.

Contents: 1 goal, 2 starting point, 3 semantics to reproduce, 4 architecture, 5 choices and open questions, 6 steps, 7 differential test set, 8 mock kernel, 9 left to later phases, 10 risks, 11 size, 12 documentation.

## 1. Goal

A HolyC program is compiled to x86-64 one statement at a time and run inside a host test process, and a set of programs prints the same text there as on the reference machine.

Done when: the differential test set of section 7 passes. Floating-point output may differ in the last digits; each such case is recorded beside the program.

Not a goal: speed, the assembler, ahead-of-time output, or running Adam. Section 9 says where each of those goes.

## 2. Starting point

- The `holyc` crate parses all 507 source files into the tree of `holyc/src/ast.rs`. `Prs::file` returns a whole file as `Vec<Stmt>`; nothing is executed.
- The symbol table (`holyc/src/sym.rs`) has classes with packed layout, functions with arguments and locals as `Member` lists with offsets, globals, and layers where a new entry hides an older one. It has no addresses.
- Expressions carry no types. `Expr::Var` holds a name, not a resolved symbol.
- Compile-time execution is faked in the places marked `shortcut:` in `holyc/src/`: `#exe{}` inserts no text, `DefineLoad` and `DefinePrint` are recognised by name, `RegExe` is parsed in place, an array size that reads a variable is 0, and `__DATE__` and `__TIME__` are fixed.
- The reference machine runs one HolyC file in about 12 seconds (`tools/scripts/tos_ref.py run`). Each run uses its own disk copy, so several can go at once.

## 3. Semantics the back end must reproduce

The original has no separate language definition; its optimiser rewrites change what programs print. The rules below are what the code generator implements. "Reference" means the result was printed on the reference machine on 2026-12-06. "Source" means it was read from the source and not run.

### Integers

| Rule | Evidence |
|---|---|
| Every intermediate value is 64 bits. Only a store to memory truncates. | Source, `BackLib.HC:511-575` |
| A load extends by the raw type of the location: I8, I16 and I32 sign-extend; U8, U16 and U32 zero-extend. | Source, `BackLib.HC:517-536` |
| The class of a binary result is the operand with the larger `raw_type` (I8 < U8 < I16 < U16 < I32 < U32 < I64 = pointer < U64 < F64); a tie goes to the right operand. There is no promotion to `int`. | Source, `OptLib.HC:96-180` |
| `*`, `/`, `%` and `>>` are unsigned when that class is unsigned. `I32 -6 / U32 2` gives 9223372036854775805. | Reference |
| `<`, `<=`, `>`, `>=` are unsigned when either operand is unsigned. `-7 < 0x8000000000000000(U64)` is false; `(U8 200 - U8 250) < 0` is false. | Reference |
| Signed division by a constant power of two is an arithmetic shift, so it rounds toward minus infinity: `-7/2` is -4, and `/=` does the same. Division by other values truncates: `-7/3` is -2. | Reference |
| `%=` with a constant power of two is a bit AND even on signed values: `-7 %= 4` gives 1. Plain `%` keeps the sign: `-7%4` is -3. | Reference |
| `&&`, `\|\|` and `^^` used as a value evaluate both operands. They short-circuit only as the condition of `if`, `while`, `do` and `for`. | Reference |
| Comparisons and the logical operators give an I64 that is 0 or 1. `!5` is 0. | Reference |
| A chained comparison `a<b<c` evaluates `b` once. | Source, `PrsExp.HC:225-230` |
| An integer literal is I64, or U64 when it does not fit. | Source, `PrsExp.HC:679-685` |
| Unary minus on an unsigned type gives the signed type. | Source, `OptPass012.HC:190-191` |
| Pointer arithmetic scales the integer by the size of the pointee for `+`, `-`, `+=`, `-=`, `++`, `--` and indexing. Pointer minus pointer divides by it. An F64 operand is not scaled. | Source, `PrsExp.HC:20-60,173-181,1069-1098` |
| A postfix cast reinterprets and never converts. `5(F64)(I64)` is 5. | Reference |
| Operands are evaluated left to right. Call arguments are evaluated and pushed right to left. | Source, `PrsLib.HC:107-112`, `PrsExp.HC:548-554` |
| Local and global variables are not zeroed. | Reference |
| A constant division by zero is not folded and faults at run time. | Source, `OptPass012.HC:404-406` |

### F64

| Rule | Evidence |
|---|---|
| A binary operator with one F64 operand converts the other, also for the bit operators and `==`. Assignment converts to the type of the target. Fixed arguments and return values convert to the declared type; variadic arguments do not. | Source, `OptLib.HC:124-140`, `OptPass012.HC:858-873`, `PrsExp.HC:479-529`, `OptPass3.HC:249-257` |
| Integer to F64 is a signed conversion, so a U64 of 2^63 or more becomes negative. | Reference |
| F64 to integer truncates: 2.7 gives 2 and -2.7 gives -2. | Reference |
| `%` on F64 keeps the sign of the dividend, as C `fmod` does: `-7.5 % 2.0` is -1.5. | Reference |
| `` ` `` always works in F64. `` 0`0 `` is 1, and a negative base with an odd power gives a negative result: `` (-2.0)`3 `` is -8. | Reference; `Kernel/KMathA.HC:461-512` |
| `==` and `!=` on F64 compare the bits. | Source, `OptPass789A.HC:567-572` |
| An F64 travels in integer registers and on the stack as its bits, and a function returns it in RAX. | Source |

Known differences that are accepted under decision D3: intermediate results in 80-bit precision on the original, the order of NaN in comparisons (which the original itself treats inconsistently, `Templates.HC:39-85` against `OptPass789A.HC:188-227`), and `-0.0 < 0.0`, which the original answers with an integer comparison of the bits (`OptLib.HC:141-157`).

### Functions and statements

- Frame: `PUSH RBP; MOV RBP,RSP; SUB RSP,size`. Arguments are 8-byte slots from `[RBP+0x10]`. Locals are packed at negative offsets with their natural alignment (`PrsVar.HC:597-628`, `OptPass789A.HC:698-718`). RSP is aligned to 8 bytes only.
- Return: `LEAVE`, then `RET imm16` with `arg_cnt*8` when the function has arguments and is not variadic, or has `argpop`, and does not have `noargpop`; otherwise `RET` (`PrsStmt.HC:116-117`, `OptPass789A.HC:387-417`).
- Variadic call: the caller pushes the extra arguments, then their count, then the fixed arguments, and pops all of them after the call. Inside the function `argc` is at `[RBP+0x10+8*fixed]` and `argv` starts 8 bytes above it (`PrsVar.HC:373-401`, `PrsExp.HC:438-582`).
- A default argument is computed once, when the declaration is compiled, and the call site pushes that value (`PrsVar.HC:629-656`).
- A top-level statement is compiled without a frame, ended with `RET`, called, and its result stored in `Fs->answer`. Its code is freed afterwards unless it contains a string constant (`CMain.HC:1-33`, `Kernel/KTask.HC:339-351`). `return` and labels are errors at top level. A variable declared at top level is a global.
- A global or a static local is allocated in the code heap; its initialiser is compiled and run at once (`PrsStmt.HC:370-385`, `PrsVar.HC:53-107,542-586`).
- String constants are stored after the code of the function that uses them (`OptPass789A.HC:1101-1106`).
- `switch`: the value minus the lowest case is compared unsigned against the range. A lowest case from 1 to 16 is treated as 0. The range is 1 to 0xFFFF. Without a `default`, a value outside the cases skips the whole switch. A bare `case:` is the previous value plus one, or 0 for the first. The code between `start:` and the first case of a group is a subroutine that each case of the group calls; `break` inside the group jumps to the code after `end:` (`PrsStmt.HC:578-789`, `BackC.HC:613-755`).
- `break` leaves the innermost loop or switch. It is an error directly inside `try` and `lock`. There is no `continue`.
- `try`: section 4.6.

## 4. Architecture

### 4.1 No intermediate code

The original builds a postfix intermediate list and runs ten passes over it (`Compiler/PrsLib.HC:249-322`). The first back end walks the syntax tree once per function and writes machine code into a byte vector. A value is produced in RAX; a binary operator evaluates its left operand, pushes it, evaluates the right operand, pops into RCX and operates. F64 arithmetic moves the bits into XMM0 and XMM1 and back. Jumps are always `rel32` and are patched when the label is placed, so there is no sizing pass. The rewrites of section 3 that change results (shift for division, AND for `%=`) are done where the operator is generated.

### 4.2 Modules

| File | Content | Builds for |
|---|---|---|
| `holyc/src/enc.rs` | Instruction encoder: a function per instruction form, writing into `Vec<u8>`. Labels and `rel32` fix-ups | `no_std` |
| `holyc/src/gen.rs` | Code generator: expression typing, expressions, statements, function frames, switch tables, calls | `no_std` |
| `holyc/src/run.rs` | The back end as `Prs` sees it: code heap allocation, addresses of functions and globals, call slots, the statement loop, compile-time execution | `no_std` |
| `holyc/tests/host/mod.rs` | Executable memory, entry stub, thunk writer, mock kernel, output buffer | host, `std` |
| `holyc/tests/diff.rs` | The differential test | host |
| `holyc/tests/diff/` | `Name.HC` programs and `Name.txt` reference outputs | |
| `tools/scripts/diff_ref.py` | Runs `tos_ref.py` for each program whose `.txt` is missing or older than the program | |

`sym.rs` gains what the back end needs per symbol: the code address and call slot of a function, the address of a global, and the resolved type of an expression where the generator needs it again.

### 4.3 The interface to the surroundings

The generator and the loop see the system through one plain struct, filled in by the test support on the host and by the kernel in step 4.2:

- the code heap as a region of memory, with an allocation function;
- a function that gives the address of a kernel symbol by name, callable with the HolyC convention;
- how to reach the current task: through the FS segment, or by loading a pointer from a fixed cell.

It is a struct with function pointers, not a trait, because there is one implementation per build.

### 4.4 Statement-at-a-time execution

The original compiles one top-level statement, runs it, and only then reads the next (`ExeCmdLine`). Later source depends on that: a `#define` made by `DefineLoad`, text fed back by `StreamPrint`, an array size read from a variable. `Prs` therefore gets an optional back end. With it, the loop in `Prs::stmts` hands each top-level statement to the back end before parsing the next: a function is compiled and its slot filled, a global is allocated and initialised, any other statement is compiled, called and released. `#exe{}` runs a nested loop of the same kind (`PrsStreamBlk`, `PrsStmt.HC:805-840`). Without a back end the parser behaves as today, which `hcbindgen` and the corpus test over `Kernel.PRJ` and `Compiler.PRJ` need, since those sources are compiled ahead of time and cannot be run.

### 4.5 Memory and addresses

- The code heap is one contiguous region, 64 MB on the host. Functions, globals, static locals and string constants are allocated in it, as in the original, so generated code reaches all of them with `rel32` and RIP-relative operands wherever the host maps the region. No address is assumed to fit in 32 bits (plan section 5.4).
- A call to a function defined in the heap is `CALL rel32`. A call to a function that is declared but not yet defined goes through its slot, `CALL [slot]` (`OptPass789A.HC:345`). A function defined again gets new code, and code compiled earlier keeps calling the old one, as on the original.
- A call to something outside the heap goes through a thunk inside the heap.
- Switch tables hold 32-bit offsets relative to the table, not absolute addresses.
- The allocator in phase 2 only moves a pointer forward. The kernel's code heap of step 3.6 replaces it in phase 4.

### 4.6 Crossing between HolyC and Rust on the host

Both directions use small stubs written with our own encoder.

- **Entering.** A stub saves the registers the host convention treats as preserved (RBX, RBP, RSI, RDI, R12 to R15 on Windows), calls the HolyC code and restores them. The Rust caller touches about 1 MB of stack first, because HolyC functions do not probe the stack and Windows grows it one guard page at a time.
- **Leaving.** One thunk per mock kernel function. It passes a pointer to the HolyC argument slots as the single host argument, saves R10 and R11 (a HolyC callee preserves them, a Windows callee may not), aligns RSP to 16 bytes, reserves the shadow space, calls the Rust function, and returns with `RET imm16` or `RET` as the declaration of the function requires. A mock function has the signature `extern "C" fn(args: *const i64) -> i64`. An F64 travels as its bits.
- **Exceptions.** `try` pushes the addresses of the untry and catch labels and calls `SysTry`, which records them with RSP and RBP. `throw` calls the catch block of the newest frame as a subroutine; the block ends with `RET`. If it set `Fs->catch_except`, execution continues after the `try` with the recorded RSP and RBP; if not, the frame is dropped and the next one is tried (`PrsStmt.HC:842-902`, `Kernel/KExcept.HC:1-110`). The mock kernel keeps the frame list on the Rust side and writes `except_ch`, `catch_except` and `except_callers` into the mock task. The moves of RSP and RBP that `_TEST_EXCEPT` and `_TAKE_EXCEPT` perform are stubs written with the encoder, so no Rust frame is ever skipped. The entry stub installs the outermost frame, which ends the program and reports the exception.
- The thunk writer is the first version of the generator of step 4.1.

### 4.7 The task and `Fs`

The original compiles `Fs` to `MOV RAX,FS:[0]` (`OptPass789A.HC:421-428`). A host process cannot be relied on to set the FS base, so on the host `Fs` loads a pointer from a fixed cell. The mock task is a zeroed block of `sizeof(CTask)`; its size and the offsets of the members the mock kernel writes come from the parsed `KernelA.HH`, not from constants in the test code.

### 4.8 Kernel headers

Test programs are compiled after `KernelA.HH`, `KernelB.HH` and `KernelC.HH` have been parsed, as on the real system, so there are no hand-written prototypes. The headers are parsed once per test run into the base layer of the symbol table, and each program runs in a layer of its own that is dropped afterwards; this is the original's arrangement of a task table chained to Adam's. A kernel function that the mock implements is bound to its thunk. Every other one is bound to a trap that reports its name and ends the program. The names that trapped are printed at the end of a run and are the start of the gap list of step 4.3.

## 5. Choices and open questions

### Choices made in this plan

They are recorded in section 10 of [RustPort-Plan.md](RustPort-Plan.md) with the choices made during the work (I4 to I9).

| ID | Choice | Reason |
|---|---|---|
| P1 | Tree walk straight to machine code; no intermediate code and no optimiser passes | Smallest back end that can be correct; the passes exist for speed |
| P2 | The result-changing rewrites of section 3 are reproduced; NaN ordering and `-0.0 < 0.0` are not | The first group changes integer results in ordinary programs. The second is inside decision D3 |
| P3 | The host support is test code under `holyc/tests/`, not a crate | Nothing else uses it |
| P4 | The real kernel headers are parsed for every test | Same symbols as on the real system; gives the gap list |
| P5 | Variables are not zeroed, as on the original | Zeroing would hide programs that depend on garbage; test programs must not read uninitialised variables |
| P6 | Compiler warnings are collected in a list and never written to the program's output | The original prints them to the terminal; test programs are written so that the original prints none |

### Open questions

Answered by the user on 2026-12-06 (decisions D6 to D9 in section 10 of [RustPort-Plan.md](RustPort-Plan.md)): 1. option B, `klib`; 2. yes, in phase 2; 3. yes, in phase 2; 4. Windows only. All steps D1 to D12 are done; the steps below are the plan as it was followed.

1. **`Print` in the tests: compile the original, or port it now?** The formatter is `StrPrintJoin` in `Kernel/StrPrint.HC`, 920 lines of plain HolyC. Option A: steps D1 to D8 use a formatter of about 60 lines of Rust for `%d`, `%u`, `%X`, `%c`, `%s` and widths, and step D9 compiles the original `StrPrint.HC` with the new compiler and uses that from then on; the Rust port stays in step 3.11 and can later be tested against it. Option B: port the formatter to Rust now, in a new `no_std` crate `klib` that step 3.11 extends. The recommendation is A: it adds no crate, and 920 lines of the original's own code are the strongest single test the compiler can get in this phase.
2. **Is the symbol table visible to HolyC code part of phase 2?** Plan step 2.12 names "member metadata lookup at run time". `MemberMetaData` and `HashFind` return `CMemberLst` and `CHashClass` records that HolyC code then reads by member (`Demo/ClassMeta.HC`, `Adam/ADbg.HC:24`). Providing them means deciding whether the compiler's symbol table is stored as the kernel's hash tables, which belongs with steps 3.11 and 4.2. The recommendation is to move that part of 2.12 to phase 4 and keep `Demo/ClassMeta.HC` out of the phase 2 set.
3. **Is step 2.14 worth doing before phase 4?** How slow stack-only code is in practice is unknown until Adam compiles and the desktop draws. The recommendation is to move 2.14 behind step 4.12 and decide there with a measurement.
4. **Windows only on the host for now.** Plan step 2.1 names `mmap` on Linux as well. The entry stub and the thunks differ between the two host conventions, and no Linux host is in use. The recommendation is to build and test the Windows path only.

## 6. Steps

Each step lists what to read, what to build, which programs it adds to the differential set, and its end condition. A step is done when its programs pass, `cargo test`, `cargo fmt` and `cargo clippy --all-targets` are clean, and `cargo build --target x86_64-unknown-uefi` still builds the crate. Changes to the generator and to the host stubs get the `security-review` skill, as [../CLAUDE.md](../CLAUDE.md) requires for the JIT.

The first step builds the whole path for the smallest program, so that every later step is checked against the reference machine from its first day.

### D1. One statement end to end

Plan steps 2.1, 2.2 and 2.6, and the first part of 2.7 and 2.13. Size: medium.

Read first: `Compiler/CMain.HC:1-33,560-620` (`LexStmt2Bin`, `ExePutS`), `Kernel/KTask.HC:302-351` (`ExeCmdLine`), `PrsExp.HC:394-413` (string and character statements), `BackLib.HC` (ModR/M encoding), and how `tos_ref.py` post-processes the saved terminal document.

- Executable memory on the host, declared by hand: `VirtualAlloc` with read, write and execute rights.
- Encoder for the instructions this step needs: `MOV` in its register, immediate and memory forms, `PUSH`, `POP`, `LEA`, `CALL`, `RET`, `RET imm16`, `ADD` and `SUB` on RSP. It grows by need in later steps; no instruction is added before the generator emits it. Each form has a unit test against bytes taken from the original's `U` unassembler output or from the Intel manual.
- The interface struct of 4.3, the entry stub and the thunk writer of 4.6, without exceptions.
- Mock `PutChars` that appends to a buffer.
- The statement loop of 4.4, enough for a character-constant statement and an integer constant.
- The headers of 4.8 parsed with a back end present. `#exe{}` blocks keep their stand-in until D9.
- The differential harness of section 7, with `diff_ref.py`.

Programs: `Chars` (character constants, tab, new line, an 8-byte constant).

Done when: `'A';` prints `A` through generated code, and the test compares it with stored reference output.

### D2. Integer expressions and global variables

Plan step 2.3. Size: large.

Read first: `Compiler/OptPass012.HC` in full (1,288 lines), `OptLib.HC:96-227,484-534`, `PrsExp.HC:1-262`, and `BackA.HC` to `BackC.HC` for the instruction chosen per operation and type. Remove what has been read from "Files not read in full".

- Expression typing by the rules of section 3. Write them into [04-Compiler.md](reverse-engineering/04-Compiler.md) where they are not there yet.
- All integer operators: arithmetic, shifts, bit operations, comparisons, chained comparisons, `&&`, `||`, `^^` in their value form, `!`, `~`, unary minus, assignment and the compound assignments, prefix and postfix `++` and `--`.
- The rewrites that change results: division and `/=` by a constant power of two, `%=` by a constant power of two.
- Global variables of every integer size, pointers, `&` and `*`, pointer arithmetic, postfix casts.
- The small Rust `Print` of open question 1, and the string statement that calls it.

Programs: `IntOps` (every operator on I64), `IntTypes` (each operator on mixed signed and unsigned operands of each size, loads and stores of each size), `IntQuirks` (the reference-confirmed rows of section 3), `Ptr` (scaling, pointer difference, casts).

Done when: the four programs pass.

### D3. Functions and the calling convention

Plan steps 2.4 and 2.5. Size: large.

Read first: `PrsExp.HC:394-583` (calls), `PrsVar.HC:373-406,597-656` (variadics, frame offsets, defaults), `PrsStmt.HC:100-180` (`PrsFun`), `OptPass789A.HC:300-420,698-718`, `Kernel/KHashA.HC`.

- Frames, arguments and locals as in section 3. Loads of an argument use its declared type.
- Callee and caller clean-up, `argpop`, `noargpop`, variadic calls with `argc` and `argv`.
- Default arguments at the call site from a value stored at declaration time. Until D9 that value comes from the constant evaluator; a default that is not constant is a compile error naming the function.
- Argument gaps, `lastclass`, calls without parentheses, calls through function pointers, `&Fun`.
- Symbol behaviour of 4.5: redefinition, slots for functions declared before they are defined, the trap for a slot never filled.
- `return` with conversion to the return type, recursion, static locals.

Programs: `Calls` (argument order shown by side effects, defaults, gaps, callee and caller clean-up checked by reading RSP with `GetRSP` before and after), `VarArgs`, `Recurse`, `Redefine` (old callers keep the old code; an `extern` caller sees the new one), `FunPtr`.

Done when: the five programs pass.

### D4. Control flow and switch

Plan step 2.9. Size: medium.

Read first: `PrsStmt.HC:472-544` (conditions), `:578-789` (switch), `OptLib.HC:230-482` (branch rewrites), `BackC.HC:613-755`.

- `if`, `while`, `do`, `for`, `goto`, labels, `break`, with short-circuit evaluation of `&&`, `||` and chained comparisons in conditions.
- `switch` by the rules of section 3, `switch [x]` without the bounds check, ranges, the bare `case:`, and `start:`/`end:` groups.

Programs: `Flow`, `CondOrder` (which operands of a condition run, shown by side effects), `Switch` (ranges, bare cases, no default, lowest case above and below 16, the 0xFFFF range limit as a compile error), `Demo/SubSwitch.HC` and `Demo/NullCase.HC` unchanged.

Done when: the programs pass.

### D5. Classes, arrays and initialisers

Plan step 2.12 without run-time metadata (open question 2). Size: medium.

Read first: `PrsExp.HC:900-1100` (member access and indexing), `PrsVar.HC:1-250` (initialisers).

- Member access with `.` and `->`, nested classes and unions, inherited members, arrays, multi-dimensional arrays, pointer indexing.
- Sub-integer access (`i.u8[2]`), which is member access on a typed union.
- Initialisers of globals, locals and static locals: expressions, `{}` lists, strings into arrays, arrays without a stated size.
- An array size that reads a variable, which replaces one `shortcut:` in `stmt.rs`.

Programs: `Class`, `Arrays`, `Init`, `Demo/SubIntAccess.HC` unchanged.

Done when: the programs pass.

### D6. Mock kernel breadth

Plan step 2.7. Size: medium.

Read first: `Kernel/KernelB.HH` (the 60 `_intern` declarations), `BackB.HC` and `BackC.HC` for what each of them emits, `Kernel/Mem/MAllocFree.HC` for `MSize` rounding.

- The `_intern` functions as inline code, added in this order and only as programs need them: bit tests and `Bsf`/`Bsr`; `StrLen`, `ToUpper`; the four queue operations; `ToI64`, `ToF64`, `ToBool`; minimum, maximum, absolute value, sign, square and swap; `ModU64`; `GetRAX` to `SetRSP`, `Push`, `Pop`, `Carry`, `GetTSC`. The port and cache instructions are emitted as the original emits them and are not run on the host.
- Rust mocks for the kernel functions that are assembly in the original and that programs need: `MAlloc`, `CAlloc`, `Free`, `MSize`, `MemCpy`, `MemSet`, `StrCpy`, `StrCmp`, `StrNCmp`.
- The trap for unbound kernel functions and the printed list of names (4.8).

Programs: `Bits`, `Queue`, `Heap` (no addresses and no `MSize` of odd sizes in the output unless the rounding has been ported), `Str`, `Demo/Carry.HC` if the carry flag survives between the addition and the call to `Carry` in stack-only code; if it does not, record why and leave the demo out.

Done when: the programs pass and a program that calls an unbound function ends with that function's name.

### D7. F64

Plan step 2.8. Size: medium.

Read first: `Compiler/BackFA.HC`, `BackFB.HC`, `Templates.HC:1-90`, the conversion cases in `OptPass012.HC`, `Kernel/KMathA.HC:379-530` (`Round`, `SYS_POW`, `Pow10`).

- SSE2 arithmetic, comparison in value and branch form, unary minus, `++` and `--`, the compound assignments including those on an integer target.
- The conversion points of section 3, with `CVTSI2SD` and `CVTTSD2SI`.
- `%` as `fmod`, computed without the C library.
- `` ` `` by the rules of `SYS_POW`: zero cases first, then the absolute base raised to the power, negated for a negative base and an odd truncated power.
- The `_intern` maths functions: `Sqrt` and `Abs` inline; `Sin`, `Cos`, `Tan`, `ATan`, `Sqr` as needed.
- Until D9 results are shown through `ToI64` of scaled values, because the small `Print` has no `%f`.

Programs: `Float` (each operator and each conversion point), `FloatQuirks` (the reference-confirmed F64 rows of section 3).

Done when: the programs pass, or differ only in recorded last digits.

### D8. Exceptions

Plan step 2.10. Size: medium.

Read first: `Kernel/KExcept.HC` in full (149 lines), `PrsStmt.HC:842-902`.

- `try`, `catch`, `throw`, `PutExcept` and the stubs of 4.6.
- `return` inside `try`, which calls `SysUntry` once per enclosing level.
- A `catch` that does not set `Fs->catch_except` passes the exception on.
- An exception that nothing catches ends the program and is reported by the test, as the harness on the reference machine reports it with `PutExcept`.

Programs: `Try` (nested frames, rethrow, return inside `try`, an exception thrown from a mock kernel function), `Exceptions` (`Demo/Exceptions.HC` with `YorN` replaced by fixed answers and `%P` removed).

Done when: the programs pass.

### D9. The original `Print`, or its port

Depends on open question 1. Size: medium for option A.

Read first: `Kernel/StrPrint.HC` in full, `Doc/Print.DD`, `Kernel/KMathB.HC:1-60` (`Pow10I64`, `FloorI64`), `Kernel/KMain.HC:40-50` (the table of powers of ten).

Option A:

- Compile `Kernel/StrPrint.HC`, and the plain HolyC functions it calls (`PutHex`, `LstSub`, `Pow10I64`, `FloorI64`), from `extracted/TempleOS` after the headers. They fill the slots that the headers declared.
- Rust mocks for the assembly functions they call: `Log10`, `Round` with round-half-to-even, `Floor`, `Ceil`, `Pow10`.
- Fill the `pow10_I64` table as `KMain.HC:47-49` does.
- Codes that need kernel state trap: `%S` and `%Z` (define tables), `%D` and `%T` (date), `%p` and `%P` (symbol lookup), `%F` (files).
- Remove the small Rust `Print`.

Programs: `Demo/Print.HC` unchanged, `PrintInt` (flags, widths, `,`, `h` codes on integers), `PrintFloat` (`%f`, `%e`, `%g`, `%n`), `PrintStr` (`%s`, `%c`, `%C`, `%z`, `%Q`, `%q`).

Done when: the programs pass, or differ only in recorded last digits of floats.

### D10. Compile-time execution

Plan step 2.11. Size: medium.

Read first: `PrsStmt.HC:805-840`, `Compiler/CMisc.HC`, `PrsVar.HC:629-656`, `CMain.HC:660-680` (`StreamExePrint`), `Kernel/KDefine.HC`.

- `#exe{}` runs its statements; `StreamPrint` feeds text back into the lexer; `Option` is accepted.
- Default-argument values are compiled and run when the function is declared.
- `DefineLoad`, `DefineLstLoad` and `DefinePrint` run as calls. The define table they fill is the compiler's own, reached through mock functions.
- Each remaining `shortcut:` of section 2 is replaced by the real behaviour when a back end is present and stays as the fallback when none is. The corpus test must still pass without a back end.
- The kernel headers are parsed with their `#exe{}` blocks running. Each block that needs a kernel function the mock lacks is listed; add the function or keep that block's stand-in with a `shortcut:` comment naming the reason.

Programs: `Exe` (text produced by `StreamPrint`, a default argument that calls a function, a define made at run time and used on the next line), `Define` (`Demo/Define.HC` with its prompts replaced by constants), `GlblVars` (`Demo/GlblVars.HC` without the time and address lines).

Done when: the programs pass and the corpus test passes.

### D11. The full differential set

Plan step 2.13. Size: small.

- Add the remaining programs of section 7.
- Run `diff_ref.py` over the whole directory once from a clean state, so every expected file comes from one version of the harness.
- Run the set. List every program that differs in float digits, with the difference, in `holyc/tests/diff/README.md`.
- Check the "done when" condition of phase 2 with the `caveman:verify-and-stop` skill, tick phase 2 and update the status in `CLAUDE.md`.

### D12. Speed

Plan step 2.14. Not started before D11 passes; see open question 3.

## 7. Differential test set

### How it works

- `holyc/tests/diff/Name.HC` is a program. `Name.txt` beside it is what the reference machine printed, saved by `diff_ref.py`. Both are committed, so the test needs neither QEMU nor `vm/`.
- `holyc/tests/diff.rs` compiles and runs each program with the mock kernel and compares the bytes that reached `PutChars` with `Name.txt`. It prints each program's name before running it.
- A demo that is used with edits is a copy in this directory. Its first comment names the original file and each edit.

### Rules for programs

The terminal of the original is a DolDoc document, and `DocSave` writes it back as text (`Adam/DolDoc/DocFile.HC:56-165`). To keep the comparison a plain byte comparison:

- A program prints no dollar sign and no control byte other than new line and tab. A dollar sign starts a DolDoc command: the probe `'A$B\tC\n'` printed only `A`.
- The harness side strips carriage returns, the cursor byte 0x05 and the trailing NUL. Check in D1 which of these `tos_ref.py` already removes.
- A program compiles on the original without warnings, since warnings go to the same terminal. Unused variables and small integer locals that the original would place in a register produce them ("Using 64-bit reg var").
- A program prints no addresses, times or random values without a fixed seed, and stays under about 4,000 lines of output, the size the terminal keeps (`Adam/DolDoc/DocTerm.HC:43`).
- A program reads no variable before writing it.

### Programs from `Demo/`

Classified by reading each file. "Kernel functions" are those the mock or the compiled originals must supply.

| File | Use | Needs |
|---|---|---|
| `SubSwitch.HC`, `NullCase.HC` | Unchanged, D4 | |
| `SubIntAccess.HC` | Unchanged, D5 | |
| `Carry.HC` | Unchanged, D6, if the flag survives | `Carry` |
| `Print.HC` | Unchanged, D9 | the full formatter |
| `Exceptions.HC` | Edited, D8 | fixed answers instead of `YorN`; no `%P` |
| `Define.HC` | Edited, D10 | constants instead of `YorN` and `GetStr`; `Define` functions |
| `GlblVars.HC` | Edited, D10 | no `tS`, no address output; `#exe`, `Option` |
| `LastClass.HC` | Edited, D11 | no `PressAKey`, `ClassRep` or address |
| `RadixSort.HC` | Edited, D11 | `Seed(1)` first; `RandU16` compiled from `Kernel/KMathB.HC` |
| `ExtChars.HC` | Edited, D11 | no `text.font` line |
| `Lectures/FixedPoint.HC` | Edited, D11 | only `DoIt2`; no `CPURep`, no timing |
| `MemDemo.HC` | D11, only if `MSize` rounding has been ported | prints DolDoc colour codes, so it also breaks the dollar rule; likely out |
| `MagicPairs.HC` | Out unless time remains | needs the job queue removed and a smaller N |

Not usable in phase 2, with the reason:

- Assembler: everything in `Demo/Asm/`, `StkGrow.HC`, `Lectures/FixedPointAdvanced.HC`, `Lectures/Optimization.HC`, `Lectures/MiniCompiler.HC`. They come back in phase 4.
- Symbol table read by HolyC code: `ClassMeta.HC` (open question 2).
- Keyboard or mouse input: `Prompt`, `PhoneNumWords`, `SuggestSpelling`, `PullDownMenu`, `MsgLoop`, `KeyBitMap`, `Spy`, `OnceDemo`.
- Time, date, files or the registry: `DateTime`, `Directives`, `TimeIns`, `RegistryDemo`, `Progress`.
- Graphics: `RandDemo`, `ScrnCodes`.
- The compiler at run time or its warnings: `CompileDemo`, `ParenWarn`.
- Other: `DbgDemo` (does not end), `WordSearch` (Adam dictionary).

## 8. Mock kernel

| Group | Functions | Form |
|---|---|---|
| Output | `PutChars`, `PutS` | Rust; append to a buffer |
| Heap | `MAlloc`, `CAlloc`, `Free`, `MSize` | Rust, on the host allocator |
| Memory and strings in assembly | `MemCpy`, `MemSet`, `StrCpy`, `StrCmp`, `StrNCmp` | Rust |
| Exceptions | `SysTry`, `SysUntry`, `throw`, `PutExcept` | Rust plus encoder stubs (4.6) |
| Maths in assembly | `Log10`, `Round`, `Floor`, `Ceil`, `Pow10`, `Pow` | Rust; `Round` is half-to-even |
| Compiler services | `StreamPrint`, `Option`, `DefineLoad`, `DefineLstLoad`, `Define`, `DefinePrint` | Rust; they reach into the compiler state |
| Intrinsics | the 60 `_intern` functions | inline code from the generator, not mocks |
| Plain HolyC in the original | `Print`, `StrPrintJoin`, `MStrPrint`, `PutHex`, `LstSub`, `Pow10I64`, `FloorI64`, `RandU16`, `Seed`, `StrNew` | compiled from `extracted/TempleOS` (open question 1, option A) |
| Everything else in `KernelB.HH` and `KernelC.HH` | | the trap of 4.8 |

Mock functions validate nothing about their arguments beyond what the original does: HolyC code can pass any pointer, and a bad one faults on both systems.

## 9. Left to later phases

- `asm{}` blocks, in functions and at global scope: step 4.6. Reaching one in phase 2 is a compile error that names the file and line.
- `lock{}`: the body is compiled without LOCK prefixes, marked `shortcut:`. The prefixes matter from phase 6, when a second core runs.
- `interrupt` and `haserrcode` functions: phase 4, if Adam defines any; the kernel's own are replaced by Rust.
- Named register variables (`reg R15 x`) and all register allocation: with step 2.14.
- `Cmp`, `Load`, `#ifaot` code generation and the `TOSB` format: phase 5.
- The unassembler behind `OPTf_TRACE`, and source-line debug information: phase 5.
- `Fs` through the FS segment: step 4.2, when the kernel fills in the interface struct.
- `BP="file,num"` binary references (`lex.rs:133`): when `Demo/Graphics/SpritePutExt.HC` is first run.

## 10. Risks

| Risk | Why it matters | Mitigation |
|---|---|---|
| A typing rule read wrongly | Wrong numbers far from their cause | `OptPass012.HC` is read before D2; `IntTypes` and `IntQuirks` hold one case per rule and run against the reference |
| A fault in generated code ends the test process | No report of which program failed | The test prints each program's name before it runs |
| A panic in a mock function cannot unwind through HolyC frames | The process aborts without a message | Mock functions do not panic; they report an error through the trap path |
| Float text differs because `Log10`, `Pow10` and rounding differ from x87 | `%f`, `%e` and `%n` are in `Demo/Print.HC` | Port the rounding rule exactly; record last-digit differences; a larger difference stops the step |
| The original `StrPrint.HC` needs more of the kernel than expected | D9 option A grows | Stop at five further mock functions and bring the choice of option B back to the user |
| Headers run `#exe{}` blocks that need kernel state | D10 grows | Each such block is listed; its stand-in stays with a `shortcut:` comment |
| The carry flag, `GetRSP` and similar intrinsics observe the generated code itself | A correct program can print different values | Such programs are compared only where the observed value does not depend on code shape; otherwise left out with the reason |
| Line count | The charter caps the system | Section 11; much more than the estimate means an abstraction crept in |

## 11. Size

The original back end and optimiser are about 8,000 lines of HolyC (`Back*.HC` 4,100, `OptPass*.HC` and `OptLib.HC` 4,600). The stack-only back end should come to about 3,000 lines of Rust:

| Part | Lines |
|---|---|
| `enc.rs` | 400 |
| `gen.rs` | 1,700 |
| `run.rs` | 350 |
| `tests/host/` | 450 |
| `tests/diff.rs`, `diff_ref.py` | 120 |

The test programs come to about 30 files of 20 to 80 lines each. These are estimates from the size of the original, not measurements.

## 12. Documentation to update while working

- Tick steps in [Implementation-Plan.md](Implementation-Plan.md); edit steps 2.7, 2.12 and 2.14 there once the open questions are answered.
- Remove `OptPass012`, `BackA/B/C`, `Templates`, `StrPrint` and `KMathA/B` from "Files not read in full" in [reverse-engineering/README.md](reverse-engineering/README.md) as they are read.
- [04-Compiler.md](reverse-engineering/04-Compiler.md) holds the reference-confirmed rules of section 3 already. Add what D2 and D7 find beyond them, and correct this file's section 3 at the same time.
- Record the choices P1 to P6 and the answers to the open questions in section 10 of [RustPort-Plan.md](RustPort-Plan.md).
- Add the differential test and `diff_ref.py` to "Commands" and "Layout" in [../CLAUDE.md](../CLAUDE.md) and to `README.md` in D1, and the rule "a back-end change is not done until the differential set passes" to "Testing".
- Update "Status" in `CLAUDE.md` when D1 lands and when phase 2 is done.
