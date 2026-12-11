# HolyC compiler

The compiler is the command line. It compiles and runs each statement as it is typed, compiles all of Adam at boot, and can also write ahead-of-time modules. The language itself is described in [../HolyC.md](../HolyC.md); this document covers how the compiler works.

## Build and start-up

- `Compiler/Compiler.PRJ` includes the source files in dependency order. The result is `Compiler.BIN`, loaded at boot by `Load("Compiler")` (`Kernel/KMain.HC:210`).
- At start-up `CInit` (`Compiler/CMain.HC:691`) parses `OpCodes.DD` with the compiler's own lexer (`AsmInit.HC:70`). The instruction table goes into `cmp.asm_hash`, which is chained under Adam's hash table.

## Pipeline

### Lexer and preprocessor

There is no separate preprocessor pass (`Doc/PreProcessor.DD`).

- `#include` reads a file as a DolDoc when the system is in document mode, otherwise as plain text (`Lex.HC:698-709`).
- `#define` is text replacement only, with no function-like macros (`:710-806`). Expansion works by pushing the text as if it were an included file (`:504-507`).
- `#if`, `#ifdef`, `#ifndef`, `#ifaot`, `#ifjit`, `#else`, `#endif` skip text by counting nesting depth (`:807-1024`). `#ifaot` tests the `CCF_AOT_COMPILE` flag.
- Bug in the original: `#ifjit` nested inside a skipped `#if` returns `TK_IFAOT` (`:992`).
- `#assert` (`:1025`), `#exe` (`:1031`), `#help_index`, `#help_file`.
- `/* */` comments nest (`:1123-1145`). Character constants hold up to 8 bytes, first character in the low byte (`:634-685`).
- Numbers (`:517-606`): `0x` and `0b` prefixes are accepted after any first digit, not only `0`. Digits accumulate in an I64 and wrap. A float is the digit string as an integer times `Pow10I64` of the exponent; the exponent accepts `-` but not `+`. `1...5` lexes as an integer, `TK_ELLIPSIS` and an integer through the `CCF_LAST_WAS_DOT` flag.
- String escapes are `\0`, `\'`, `` \` ``, `\`, `\"`, `\d`, `\n`, `\r`, `\t` and `\xHH`; `\d` is a dollar sign. An unknown escape keeps the backslash (`:376-425`).
- Characters with no case in the main switch, such as white space and a stray backslash, are skipped without an error (`:450`).
- An identifier may contain `@` and the bytes 128 to 255, and is limited to 143 characters (`:462-491`).

DolDoc inside source:

- `LexGetChar` walks the document's entries, not a flat character buffer (`:119-216`).
- `$IB$` yields `TK_INS_BIN` with the bytes of the referenced binary record; `$IS$` yields its size (`:158-181`). In an expression `TK_INS_BIN` becomes a string constant (`PrsExp.HC:698`).
- Sprites and other non-text entries are skipped, except inside quotes, where they are turned back into `$...$` text (`Lex.HC:93`).
- In plain-text mode `$...$` is skipped and `$$` is a literal dollar sign (`:1097-1114`). Inside a string the markup is kept as text and `$$` becomes one `$` (`LexInStr`, `:426-433`).
- A binary reference can carry `BP="file,num"`, which points at a record stored in another file. `Demo/Graphics/SpritePutExt.HC` is the only source file that uses it.
- Superscript and subscript characters in identifiers map to `>`, `<`, `=` (`:453-486`).

### Parser

- Statements: recursive descent (`PrsStmt.HC:904`).
- Expressions: a table-driven precedence machine with an explicit stack (`CPrsStk`) and 13 states (`PrsExp.HC:1-262`). The precedence table is `cmp.binary_ops` (`CInit.HC:287-329`).
- The parser emits intermediate code directly. There is no syntax tree.
- A name that is neither a local nor in the hash table is "Invalid lval at" (`PrsExp.HC:812`), so an undefined function reads as that error, not as an unknown symbol. Every error then prints the current token in quotes and a space, `LexPutToken` (`CExcept.HC:1`), before the file and line: `ERROR: Invalid lval at "Nope" T:/Prog.HC,3` (reference machine, 2026-12-10). The port keeps the token in `prs::Error::tok` and prints it after the message (#241). A float token prints with `Print`'s `%e`, whose default width of 12 trims the mantissa: `FLOAT:2.50000000e0`, `FLOAT:2.5000000e-3`, `FLOAT:1.000000e100`, `FLOAT:1.00000e-300` (reference machine, 2026-12-10). An error past the end of the text still names the text's file: a compile's own file is never popped from its include stack (`Lex.HC:218`). The token prints as raw bytes: an infinite float is `FLOAT:` with 11 spaces and 0xEC, and an identifier or string keeps its bytes above 0x7F, so the port keeps `Error::tok` as bytes (#263). An error inside an expression prints a second error at the same token, `Compiler Parse Error at`: `PrsExpression` without a caller's parse stack catches the `'Compiler'` and finds its stack not empty (`PrsExp.HC:280-289`). Nested expressions (parentheses, indices, arguments) share the outer stack, so there is one extra line however deep the error is, and errors outside an expression, such as `Missing ';'` or `Undefined identifier` at statement level, get none (reference machine, 2026-12-10). Each line is a `LexExcept`, so `error_cnt` counts two (`CExcept.HC:90`). This holds on every path into `PrsExpression` without a stack: the typed command line (`ExeCmdLine` through `PrsStmt`), `LexExpression` and `LexExpression2Bin` (`PrsExp.HC:1124`), and `#if` in `Lex`; `tools/scripts/probes/ExceptErr.HC` prints `excepterr:2 1 2 2 0` (reference machine, 2026-12-10, #274). The port sets `Error::parse_error` in `Prs::expr`; `Error::text` prints both lines for `ExePutS`, and `except_err` in `kernel/src/api/cmp.rs` prints them, with the token of `Error::tok`, for the HolyC-called entry points. Known limits of `except_err`: the token is cut to 96 bytes and the two lines to 1024 bytes, and when printing throws, `error_cnt` still counts both lines.
- An assignment operator checks its left operand while parsing, after it has read the token past the operator: if the last intermediate code is not a load (`IST_DEREF`), it is "Invalid lval at" the right operand (`PrsExp.HC:200-206`). `1=2;`, `1+=2;`, `(1)=2;`, `-x=3;`, `&x=3;`, `x+1=2;` and `x=1=2;` print `Invalid lval at "INT:2"` (or `"INT:3"`) and then `Compiler Parse Error at` the same token. The same error follows when the load's class is neither a pointer nor an internal type (`PrsExp.HC:204-205`): a class instance (`s=t;` at `"t"`) or an array name (`a=1;`). A typecast straight after a parenthesised value or a constant adds no load, because the value is already in RAX (`CCF_RAX`, `PrsExp.HC:91,746,1046`), so `(x)(I32)=1;` and `5(I32)=1;` fail while `x(I32)=1;` stores. An exported assembler label is such a constant address too (`PrsExp.HC:861`): `_LBL=1;` and `_LBL(I32)=1;` fail. The check also runs inside arguments and indices: `"a"=2;`, `ToUpper(1=2);` and `a[1=2];` print both lines at `"INT:2"`; a string statement's arguments are parsed with no parse stack (`PrsStmt.HC:1202`), so their second line comes from that inner `PrsExpression`. Only the last term is checked, and the check replaces its load by a no-op (`PrsExp.HC:206`), so the rest of the left side becomes an address: `x++=3;`, `++x=3;` and `x--=3;` set x to 3 without the increment, `x++ +=3;` adds 3 once, and `x+y=v;` (or `x*y=v;`) stores 8 bytes at `x+&y`. The address of y keeps the class of a pointer to y, so when x is a single non-pointer term (a variable, a constant, a call) the `+` scales x by the size of y: the store goes to `&y+8*x` for an I64, F64 or pointer y (`U8 *y` too), to `&y+4*x` for an I32 and to `&y+x` for a U8. This holds for a global, a local, a member (`.` or `->`), `*p` and a cast, which scales by the size of the cast type: `x+y(I64)=v;` stores at `&y+8*x`, `(I32)` at `&y+4*x`, `(I32 *)` at `&y+8*x`. After a non-pointer x, the address of an index is unscaled: `x+b[i]=v;` stores at `&b[i]+x`. A compound left side is unscaled too: `x+x+y=v;` stores at `&y+2*x` for an I32 y and also for a pointer y, and `x+3+y` at `&y+x+3`, but a parenthesised `(x+x)+y` is scaled. When x is a pointer, the `+` scales the address of y by the size of x's target instead, and adds the address of a pointer y as is: with `I64 *p`, `p+y=v;` stores at `p+8*&y` for an I32 y and at `p+&y` for a `U8 *y`. This holds for an index too: `p+a[i]=v;` stores at `p+&a[i]` when the elements are pointers and at `p+8*&a[i]` when they are I64. `x-y=v;` stores at `x-&y` for a U8 y; for a wider y it stores neither there nor at `x-4*&y` or `(x-&y)/4`, and where it goes is unchecked. An F64 x faults on 5.03 with a non-canonical address. (Reference machine, 2026-12-10 and 2026-12-11, #271, #281, #294; `holyc/tests/diff/Lval.HC`.) A local whose address is never taken differs: after `I64 a=1,b=0; a+b=7;` inside a function, a and b keep their values, probably because b is a register variable; where that store goes is unchecked. The port makes these checks on the last term in `Prs::expr2`, with the class from `Prs::term_ty`, and rewrites such a left side to `*(I64 *)(x+&y)` where 5.03 scales (`Prs::keeps_class`), and otherwise to `*(I64 *)(x+(I64)&y)`. Known differences: the port cannot tell `(x+x)+y` from `x+x+y` and leaves both unscaled, and it stores `x-y=v;` at `x-&y` for every y. `&&`, `||` and chained comparisons on the left follow the same rule, because each leaves a no-op after its operands (`IC_NOP1`, `PrsExp.HC:36-39` and `:225-230`) and a chain ends in an `IC_AND_AND` (`:49-53`). The store goes to their truth value, address 0 or 1: `a&&b=3;` stores 8 bytes at `a&&&b`, `a||b=3;` at `a||&b` (always 1), and `a<b<c=3;` at `a<b&&b<&c`; the assignment's value is still the right side (`Un` on the reference machine, 2026-12-10, #287). The port rewrites the last term of these the same way (`Prs::addr_last`). `a&&b=3;` and `a||b=3;` already compiled in the port before #287, as an `Expr::Bin`; only a chained comparison (`Expr::Chain`) was rejected. A term whose type the parser cannot work out (a member of a computed pointer) is still checked in code generation.

### Intermediate code

- 185 opcodes (`IC_ICS_NUM` = 0xB9, `CompilerA.HH:237`; arity table at `CInit.HC:16-202`).
- A postfix, stack-machine list. Each `CIntermediateCode` has two argument slots and a result slot (`Kernel/KernelA.HH:1666`), which later passes rewrite into register or memory operands.
- `ic_body[0x83]` holds the emitted bytes, in a union with the tree links (`KernelA.HH:1674-1685`).

### Optimiser passes

Driver: `COCCompile` (`PrsLib.HC:249-322`).

| Pass | Work |
|---|---|
| 0 | Type probe of call-argument expressions (`PrsExp.HC:474`) |
| 1-2 | Constant folding, type propagation, pointer-arithmetic scaling, short-circuit branches, three-way comparisons (`OptPass012.HC:1-20`) |
| 3 | Assigns stack modes, scores `[RBP]` offsets, allocates register variables (`OptPass3.HC:514-610`) |
| 4 | Peephole: LEA and SIB folding, RIP-relative operands, dead code after jumps |
| 5 | Folds moves and immediates into the consuming operand; integer and F64 conversions |
| 6 | Stack slots become RAX and R8; one stack temporary goes in R9; computes clobber masks (`OptPass6.HC:96-185`) |
| 7-9 | Sizing. Pass 9 repeats until the code stops shrinking (short jumps) and throws if it grows |
| 10 | Final emit into the buffer (`OptPass789A.HC:1-8`) |

`PassTrace(i)` (`CMisc.HC:50`) sets `cc->pass_trace`, and `cc->saved_pass_trace` when `i` is nonzero. Each intermediate code made while `pass_trace` is nonzero gets `ICF_PASS_TRACE` and sets `CCf_PASS_TRACE_PRESENT` (`PrsLib.HC:87-90`). When the function or top-level statement is compiled, bit `n` of `saved_pass_trace` makes pass `n` print an inverted `Pass n:` header and its flagged codes: passes 0 to 6 the intermediate code (`ICPut`), passes 7 to 10 also each code's bytes through `Un` in red, pass 10 after a "This code gets merged together and patched." banner (`PrsLib.HC:229-246`, `OptPass789A.HC:37-49,1080-1087`). Pass 3 prints `Fun:` and the register variables whenever a code is flagged (`OptPass3.HC:555-600`). At the end `saved_pass_trace` takes `pass_trace` (`PrsLib.HC:321`). On 5.03, `Demo/TimeIns.HC` prints the listing of its second `#exe{}` statement, then `Fun:TimeIns` and its register variables, then pass 10 of `d*=1.00001`, all before the program runs. The port's equivalent is decision I65.

### Back end

- `BackA`, `BackB`, `BackC`: integer operations. `BackLib`: ModR/M encoding.
- **Floating point is x87 only.** No SSE is emitted. `Templates.HC` holds assembly stubs (FLD, FSTP, FPREM and so on) that `ICCopyTemplate` copies into place. F64 values travel in integer registers or on the stack and pass through `[RSP]` to reach the FPU.

### Registers

`KernelA.HH:1801-1805`, `OptPass3.HC:516-531`:

- RAX, RCX, RDX, RBX, R8: clobbered freely. RAX and R8 carry values between intermediate-code steps.
- R9: stack temporary. RBP: frame pointer.
- Register variables: RSI, RDI, R10, R11, R14, R15; R12 and R13 for non-pointer values only.
- Locals are ranked by use count. A local whose address is taken, or of type F64, is never put in a register.
- `reg` forces a register, optionally a named one; `noreg` forbids it (`PrsVar.HC:452-519`). A named register is the variable's even when the variable is used only by assembler statements in the function, which name the register directly: `GrUpdateTextBG` declares `reg RSI *dst`, `reg R13 c` and `reg R12 w1` and then fills each text cell with `MOV U64 [RSI],R13` and `ADD RSI,R12` (`Adam/Gr/GrScrn.HC:168,233`). Automatic register variables must avoid the named ones.
- `try` disables register variables for the whole function (`PrsStmt.HC:852`). Member access on a local forces `noreg` (`PrsExp.HC:975`).

### Calling convention

- All arguments on the stack, pushed right to left. The first argument is at `[RBP+0x10]` (`Kernel/KHashA.HC:123`).
- The callee pops its arguments with `RET imm16`, unless it is variadic or has none (`PrsStmt.HC:116`, `OptPass789A.HC:409-416`). Otherwise the caller pops (`PrsExp.HC:572-583`).
- Result in RAX. An F64 result is returned as raw bits in RAX.
- A function saves only the register-variable registers it uses (`OptPass789A.HC:698-710`). Callers save their own clobbered registers around a call (`IC_CALL_START`, `IC_CALL_END`).
- Variadic functions receive hidden `argc` and `argv[]` (`PrsVar.HC:373-406`).

## Assembler and unassembler

- `OpCodes.DD` format: register lines (`R8`, `R16`, `R32`, `R64`, `SEG`, `FSTK`, `MM`, `XMM`), keyword lines (`:140-213`), then `OPCODE name bytes,/r|+R size flags args ; :aliases`. Flag characters are explained at `:3-21`.
- 325 `OPCODE` entries: integer x86, string operations, system instructions (control registers, MSRs, CPUID, LGDT and so on), x87 and FXSAVE.
- XMM and MM registers are declared but their operand types are marked "Not implemented" (`KernelA.HH:1948-1956`). There is no SSE or AVX.
- `asm{}` inside a function: `CmpJoin` produces a `CAOT` block, inserted as `IC_ASM` and patched by `CmpFixUpJITAsm` or `CmpFixUpAOTAsm` (`PrsStmt.HC:944-961`, `CMain.HC:174-417`). At global scope it is assembled directly.
- `LIST` and `NOLIST` turn a listing on and off for the rest of the block (`Asm.HC:990-995`). While it is on, each stored byte prints as `%02X `, a 4-byte field as `%08X ` and an 8-byte one as `%016X `, with a new line once the column reaches 24 (`AsmLib.HC:1-99`). Before each statement `AsmLineLst` (`AsmLib.HC:147`) prints every source line since the last statement, each padded to column 24, then the block offset where that statement began as `%08X`, a space and the line. The last statement's bytes print without their line. The line pointer moves when the lexer reads a newline, so a keyword at the end of a line already counts the next line: 5.03 lists the `NOLIST` line itself. Each line prints through `LexPutLine` (`CExcept.HC:22`), which for a document calls `DocPutLine` (`Adam/DolDoc/DocPutS.HC:272`): only each entry's tag text, with every `$` doubled, so `$LK,"Snd",A="MN:Snd"$` lists as `Snd`, a command without a tag such as `$FG,2$` lists as nothing, and a source `$$` lists as `$$$$` and shows as `$$` (checked on 5.03). The port lists the same way (`Lexer::line_text` in `holyc/src/lex.rs`, without the check box, list and tree prefixes of a tag) and prints the text with `PutS` when the block is done (`holyc/src/asm.rs`).
- Directives: `ORG`, `ALIGN`, `DU8` to `DU64`, `BINFILE`, `IMPORT`. Labels: `label::` exported, `label:` plain, `@@label:` local. `$` is the current address (`Doc/Asm.DD`).
- `UAsm.HC` builds sorted 16/32-bit and 64-bit tables from the same instruction data. Entry points: `U`, `Ui`, `Un`.
  - `UAsmHashLoad` (`:200`) collects every non-alias encoding in the order `cmp.asm_hash` holds them, bucket by bucket with the newest entry of a bucket first, and sorts with `QSortI64` and `InstEntriesCompare` (`:1`). Encodings that compare equal keep the place this order gives them, and `InstEntryFind` (`:66`), a binary search over the bytes at `rip`, can land on either; the port rebuilds the same order to decode the same way.
  - `Ui` (`:240`) prints `%24tp `, six code bytes and the instruction on the first line, and the next six bytes on a second line when the instruction is longer than six bytes. With `just_ins` only the instruction is printed. An operand is its size (`I32 `, `U64 `, signed for `REL` and `IMM` types), then registers from the `ST_*_REGS` lists, `[reg+reg*scale]` with the displacement in front (`%02X` or `%08X`), or an immediate in hex padded to its size. A branch target prints as a source link or `%P`, followed by a space. `INT n` adds the name from `ST_INT_NAMES` after a space.
  - The source holds three shifted-space characters (0x1F), which the lexer turns into spaces: the space before the `INT` name (`:534`) and the two unused entries of the fixed-register list (`:574`), so `ARGT_SS` to `ARGT_ST0` print their names.

## JIT and AOT

### JIT

- `ExePutS` creates a `CCmpCtrl`; `ExeCmdLine` loops: compile one statement, call it (`CMain.HC:571`, `Kernel/KTask.HC:302`). `ExeFile` and `ExePrint` wrap this. `ExePutS` catches `'Compiler'` and `'Break'`, whether thrown while compiling or by the code it runs, and returns 0; other exceptions pass on (`CMain.HC:589-594`). A missing file in `ExeFile` is a `'Compiler'` too. `ExePutS2`, `ExePrint2` and `ExeFile2` catch nothing (`:631-665`). The reference machine prints this in `tools/scripts/probes/ExeCatch.HC`. Without a file name, `ExePutS` and `ExePutS2` name the text `blkdev.tmp_filename` (`CMain.HC:578`, `:636`), `~/Tmp.DD.Z` from `Kernel/KMain.HC:14`, which `CmpCtrlNew` makes absolute (`Lex.HC:48`): its errors show `C:/Home/Tmp.DD.Z,1` (reference machine, 2026-12-10). The port, which drops drive letters, shows `/Home/Tmp.DD.Z`. With a file name, `ExePutS(text,"X.HC")` names the text `C:/Home/X.HC`; an empty name gives the directory, `C:/Home/`. `ExeFile(name)` runs `#include "<name with .HC.Z by default>";` named after `name` as given, so an error after the included file has ended names `C:/Home/Ef1` for `ExeFile("Ef1")` (`CMain.HC:613-622`). `CmpCtrlNew` without a name copies `~/Tmp.DD.Z` as it is (`Lex.HC:50`). A `#define` body and the text an `#exe` block streams are pushed by `LexIncludeStr` under the raw name `~/Tmp.DD.Z`, with lines counted from 1 (`Lex.HC:293-303`): an error while one is read shows `~/Tmp.DD.Z,1` and the body's line, and `__FILE__` there gives `~/Tmp.DD.Z`. The look-ahead after the body's last token pops it, so an error at that token, or a `__FILE__` that ends a body, names the enclosing file (reference machine, 2026-12-10, `tools/scripts/probes/ErrName.HC`). Statement line markers do not follow the body: `last_line_num` is taken before a body is pushed (`Lex.HC:447`, `PrsLib.HC:94`), and a statement that starts with a body's token gets the file's line in the line table (reference machine, 2026-12-10). The line `LexPutPos` names (`CExcept.HC:50`) is the lexer's count after the token, and `Lex` ends by reading the character after the token and giving it back (`Lex.HC:1192`). A given-back newline stays counted, as `LexGetChar` counts a newline only when it first reads it (`Lex.HC:113`, `:247`), so an error at a token that ends its line names the next line: `#if 1+` followed by `#endif` names line 3, and `I64 x=y` followed by `;` names line 2 (reference machine, 2026-12-10, #282). The port's `Lexer::put_pos` gives this line.
- With `CCF_JUST_LOAD`, `ExeCmdLine` compiles each statement but does not call it, and returns 1 when `error_cnt` is zero, else 0 (`Kernel/KTask.HC:341`, `:359`). `#exe{}` blocks inherit the flag, so they do not run either (`PrsStmt.HC:818`). A compile error throws `'Compiler'`, which `ExePutS` catches and turns into 0 (`CMain.HC:593`). The only caller is the compile check of the editor, `ExeFile(name,CCF_JUST_LOAD)` (`Adam/DolDoc/DocCodeTools.HC:482`).
- The lexer is one token ahead of the statement that runs. An `#include` that follows a statement is therefore opened, with the current directory of that moment, before the statement has run. `Adam/MakeAdam.HC:1` writes `Cd(__DIR__);;` for this reason: the second semicolon is the token read ahead, so the directory has changed when the first `#include` is resolved. A relative `#include` name is resolved against `Fs->cur_dir`, not against the directory of the including file.
- Code is allocated with `MAlloc(size, Fs->code_heap)` (`PrsLib.HC:301`). Classes, functions and global variables also live in the code heap (`PrsLib.HC:48,65`, `PrsStmt.HC:375`).
- Calls use `E8 rel32` when the target is in range, otherwise `MOV RBX,imm64; CALL RBX` (`OptPass789A.HC:323-333`).
- A call to a function declared but not yet defined goes through `MOV RBX,&fun->exe_addr; CALL [RBX]` (`:345`). The pointer starts as `UndefinedExtern`.

### AOT

- `Cmp()` compiles with `CCF_AOT_COMPILE` set and writes a `.BIN` file (`CMain.HC:419-569`). The format is in [01-ISO-and-file-formats.md](01-ISO-and-file-formats.md). It prints `Errs:%d Warns:%d Code:%X Size:%X` and returns the error count; the default extension is `.PRJ.Z`.
- An AOT compile does not see the running task's types. Checked on the reference machine: `Cmp` of a file whose first line is `I64 CcFun(I64 x) {...}` fails with `Use Asm Blk at "I64"` (`PrsStmt.HC:1175`), because `I64` is found only as an assembler keyword. The same file with `#include "/Kernel/KernelA.HH"` first compiles with no error, as `Kernel.PRJ` and `Compiler.PRJ` include their headers. The port's `Cmp` compiles in the task's table and accepts both (decision I30).
- `Load()` (`Kernel/KLoad.HC:181`) allocates aligned memory in the code heap, then:
  - Pass 1 adds exports to the task's hash table and resolves imports. A missing import becomes an `HTT_IMPORT_SYS_SYM` placeholder, patched later by `SysSymImportsResolve` when the symbol appears. `ABS_ADDR` entries are patched with a 32-bit add of the module base (`KLoad.HC:102`).
  - Pass 2 calls each `MAIN` entry.

## Symbol table

- `CHashTable`: a power-of-two bucket array plus a `next` pointer to another table (`KernelA.HH:647`).
- New entries go at the head of their bucket and so hide older ones of the same name (`KHashA.HC:169-189`). This is what lets a file be included repeatedly during development.
- `HashFind` walks the `next` chain (`KHashA.HC:88-106`): task, parent task, up to Adam, then `cmp.asm_hash`.
- Entry type bits `HTT_*` and flag bits `HTF_*`: `KernelA.HH:685-714`.
- A class or function is allocated as 5 consecutive `CHashClass` structures. A pointer type with `n` stars is `base+n` (`PrsLib.HC:40-77`).
- Class members (`CMemberLst`, `KernelA.HH:801`) carry offset, size, dimensions, default value, register and a metadata list. An identifier after a member declaration, followed by a string or expression, becomes metadata (`PrsVar.HC:675-687`).
- Metadata is read at run time: `MemberMetaData("format"/"data")` by `DocForm` (`Adam/DolDoc/DocForm.HC:230,257`); `ClassRep` walks the member list (`Adam/ADbg.HC:24`).
- `lastclass` as a default argument makes the call site pass the previous argument's class name as a string (`PrsVar.HC:631`, `PrsExp.HC:458-466`).
- Class layout: members are packed with no padding (`PrsVar.HC:408-721`). Sizes and member offsets of 24 kernel classes were printed on the reference machine and match (`hcbindgen/tests/ref_layouts.txt`).

## Semantics that differ from C

- **Precedence** (`CInit.HC:288-329`): power, `<<` and `>>` bind tightest; then `*`, `/`, `%`; then `&`, `^`, `|`; then `+`, `-`. No `?:` and no `continue`.
- **Chained comparisons** emit `IC_PUSH_CMP` and an implicit `&&` (`PrsExp.HC:225-230`).
- **Casts** are postfix only; `(Type)x` is an error (`PrsExp.HC:731`).
- **No type checking.** Every value is widened to 64 bits.
- **switch**: always a jump table, range at most 0xFFFF. `switch [x]` skips the bounds check. `case:` with no value means the previous value plus one. Ranges are `a...b`. `start:`/`end:` groups compile to an internal call and return (`PrsStmt.HC:578-789`).
- **try/catch** calls the kernel's `SysTry` and `SysUntry` (`PrsStmt.HC:842-902`, `Kernel/KExcept.HC:64-110`). `return` inside `try` calls `SysUntry` once per enclosing level.
- **String and character statements**: a string literal as a statement is a `Print` call; a character constant is `PutChars`. An empty `""` means the format string is the next argument (`PrsExp.HC:394-413`).
- **Calls**: a function with no arguments, or only default ones, can be called without parentheses. Default arguments may appear anywhere in the list (`PrsExp.HC:455-468`). **Default values are compiled and run when the function is declared** (`PrsVar.HC:637-640`).
- **`lock{}`** adds LOCK prefixes to the instructions inside (`PrsLib.HC:91`).
- **Function flags**: `interrupt` saves clobbered registers and returns with IRETQ; `haserrcode` adds `ADD RSP,8` first (`OptPass789A.HC:389-408`). `argpop` and `noargpop` force or suppress callee clean-up. A variadic `argpop` function removes its variable arguments too: `CallStkGrow` (`KTask.HC:110`) does it in assembly, and the port's `call_stk_grow_fast` does the same (decision I35). Its `RET` removes `arg_cnt<<3` bytes, and `arg_cnt` counts `argc` and `argv`, so a user-defined `argpop` variadic function leaves the stack wrong on 5.03 and faults. The caller of an `argpop` function emits only `IC_ADD_RSP1`, which generates no code (`PrsExp.HC:572-578`, `OptPass789A.HC:1038`); an indirect call removes only the pointer it pushed.
- **Line tables**: `CDbgInfo` is `U32 min_line,max_line` and `U32 body[]` with `max_line-min_line+2` entries (`KernelA.HH:722`). `PrsFun` sets both lines to the header's line and `max_line` again to the closing brace's line, when it is in the same file (`PrsStmt.HC:148`, `:927`). `COCCompile` fills entry `i` with the code address of the first intermediate instruction made on line `min_line+i`, and the last entry with the end of the code (`OptPass789A.HC:26-35`, `:1075-1079`, `:1145-1149`). Lines are those of the lexer when each instruction was made, so look-ahead puts code on the next line; on the reference machine a small function had entries for 11 of its 15 lines, among them a blank one. `SrcLineNum` (`FunSeg.HC:206`) interpolates in the table and then finds the line whose code starts at the address, so it answers only for addresses where a line starts, within `cnt` bytes; `SrcFileName` and `SrcEdLink` answer under the same condition when there is a table, and give the definition's `src_link` when there is none. `CHashFun.size` is the size of the locals, negative (`PrsStmt.HC:170`); `FunRep` prints it.
- **Assembler output routines**: `PUT_HEX_U64`, `PUT_HEX_U32`, `PUT_HEX_U16`, `PUT_HEX_U8` (number in RAX), `PUT_CHARS` (RAX) and `PUT_STR` (RSI) are kernel labels for `asm {}` code; each keeps every register (`StrA.HC:20-62`). `Demo/Asm/` uses them.
- **`#exe{}`** runs code at compile time; text passed to `StreamPrint` is fed back into the lexer (`PrsStmt.HC:805-840`, `CMisc.HC:68`).
- **Typed unions**: `I64i union I64` gives the union a type for whole-value access (`PrsVar.HC:311-318`). `i.u8[2]` is then ordinary member access.
- **`$`** is the instruction pointer in code and the current offset inside a class body (`PrsExp.HC:707-720`).
- **Linkage keywords**: `extern`, `_extern`, `import`, `_import`, `_intern` (`PrsStmt.HC:996-1062`). `_intern` maps 60 kernel functions straight to intermediate-code operations (`Kernel/KernelB.HH`).
- **`&` of a value** that has no address is the value itself: `&7` is 7, `Bt(&x,&2)` tests bit 2 (`PrsExp.HC:153`; `Adam/Gr/SpriteSideBar.HC:50` writes `&SPf_SEL`).
- **`*` of a class variable** that is not a pointer is the variable's address as a value: with `Q head`, `*head==&head`, and `(*head).v` is the error "Must be address, not value". `Apps/ToTheFront/TTFFire.HC:218` ends a queue walk with `tmpi!=*indirect_head`. Checked on the reference machine.
- **An assembler label is a value**, its address: `*MEM_PML2(U64 *)` reads the qword at the kernel label (`Adam/DevInfo.HC:213`).
- **`#assert` inside an `asm {}` block** sees the block's labels defined so far: `#assert BDVD_END-BDVD_START<DVD_BOOT_LOADER_SIZE` (`Adam/Opt/Boot/BootDVD.HC:188`).
- **Array sizes from variables**: a global array may take its size from global variables computed earlier (`Apps/ToTheFront/TTFGlbls.HC:20`, `U8 terrain[map_rows][map_cols]`); the JIT compiler runs the size expression.
- **`#include` after a statement on the same line or in the same file** is opened when the lexer reaches it, which is before the statement before it runs: `Cd("::/Demo");` followed by `#include "NullCase"` looks for the file in the old directory ("File not found: C:/Home/NullCase.HC.Z" on the reference machine). `Run.HC` files use `Cd(__DIR__);;` for their own includes, which works because those name files beside them.
- **`Option`** flags `OPTf_*` (`KernelA.HH:1546-1558`) are stored per compile in `Fs->last_cc->opts`.

## Results that the optimiser changes

Printed on the reference machine on 2026-12-06 unless a citation says otherwise. The full list for the new back end is in section 3 of [../Track-D-Back-End.md](../Track-D-Back-End.md).

- Signed division by a constant power of two is an arithmetic shift: `-7/2` is -4 and `/=` does the same, while `-7/3` is -2 (`OptPass012.HC:419-431,839-845`).
- `%=` by a constant power of two is a bit AND: `-7 %= 4` gives 1, while `-7%4` is -3 (`OptPass012.HC:847-853`).
- `&&` and `||` used as a value evaluate both operands (`BackB.HC:30-74`). They short-circuit only as the condition of `if`, `while`, `do` and `for` (`OptLib.HC:230-482`).
- The class of a binary result is the operand with the larger `raw_type`, with no promotion to a common integer type (`OptLib.HC:96-180`). Division, modulo and right shift are unsigned when that class is unsigned; a comparison is unsigned when either operand is. `I32 -6 / U32 2` gives 9223372036854775805, and `-7 < 0x8000000000000000` is false.
- Integer to F64 is a signed conversion, so a U64 of 2^63 or more becomes negative. F64 to integer truncates.
- `%` on F64 keeps the sign of the dividend. `` 0`0 `` is 1 and `` (-2.0)`3 `` is -8 (`Kernel/KMathA.HC:461-512`).
- `==` and `!=` on F64 compare the bits (`OptPass789A.HC:567-572`, read, not run).
- Local and global variables are not zeroed.
- A dollar sign written with `PutChars` starts a DolDoc command in the terminal document and swallows the text after it.
- Compiler warnings are printed to the terminal of the task that compiles, between the program's own output.
- A constant division by a power of two is folded with truncation, so `-7/2` written as constants is -3, while a variable divided by 2 gives -4 (reference).
- A postfix cast of a variable reinterprets its memory even inside parentheses: with `I64 big=0x123456789`, `(big)(U8)` and `big(U8)` are both 137 (reference).
- Call arguments are evaluated right to left, `Print` arguments too: `"%d %d",Counter,Counter` prints the second call's value first (reference).
- `lastclass` gives the name of the previous argument's base class after typed unions: an `I64` or `I64 *` argument gives `I64i`, a `U8 *` gives `U8` (reference).
- An `extern` declaration in the same task table is filled in by the later definition, so code compiled against the declaration calls it; defining a function again makes a new entry, and code compiled earlier keeps the old one (`PrsStmt.HC:70-95`, reference).
- Default arguments are computed once, when the function is declared (reference).
- `!`, `&&`, `||` and chained comparisons in a condition short-circuit through `OptBrZero`/`OptBrNotZero`; `^^` and bitwise `&` do not (`OptLib.HC:230-482`, reference).
- Float literals are `i*Pow10I64(n)` (`Lex.HC:579-600`), and `Pow10I64` reads a table filled by the x87 `_POW10`, which is not exact: `2e3` is 1999.9999999999998 and `%f` of `1e18` prints 999999999999997280 (reference).
- `F64` `d<0` against a literal zero compares the bits as integers, so `-0.0` is negative to `Print` (`OptLib.HC:141-157`).
- On 5.03, nonempty class and scalar list initializers for global/static `[]` arrays fail with "Missing ';'"; `Demo/GlblVars.HC` fails as shipped. Local initialized `[]` forms, including byte strings, report "Missing expression" and "Compiler Parse Error". Global/static byte-string `[]` forms are accepted with size zero and no initialized bytes: the reference prints uninitialized storage if it is read as a string. `PrsArrayDims` (`PrsVar.HC:247-282`) sets the missing dimension to zero, so the negative-count inference paths in `PrsVarInit2` (`:123-204`) do not apply. The port rejects the unsupported declarations before guest storage or code emission and emits no stores for accepted zero-sized byte strings; it retains its minimum physical allocation without inferring a length. Fresh minimal probes on 2026-12-08 verified these forms and a sized class control. Array parameters are an error, "No arrays in fun args" at the `[`, with or without an initialiser (`PrsVar.HC:256-257`, reference). A class member `I64 a[]={1,2}` fails with "Missing ';'" at the `=` (reference, 2026-12-10).
- A local's initialiser is not `PrsVarInit2`: `PrsVarLst` rewinds to the name and compiles `name[dims]=value` as an ordinary expression (`PrsVar.HC:607-612`). A local array therefore keeps its elements uninitialised and stores one element at index `[count]`, one past its end: `U8 l[4]=0x33` and `U8 l[0]=0x22` change the low byte of an `I64` guard declared before them, and `U8 l[0]="abc"` stores the low byte of the string's address there (reference, 2026-12-10). `l[]=` has no index, so it reports "Missing expression" at the `]`. No program in the tree initialises a local array. The port compiles the same assignment.
- `throw` with a code of byte 1 hangs: the log line cannot print it (reference).
- The `start:` code of a `switch` group is a subroutine every case entered from the table calls; falling into a case from above skips it (`PrsStmt.HC:621-662`).

The same 2026-12-08 reference check accepts empty class/scalar list initializers (`[] = {}`) globally and statically with size zero. The port preserves these no-store forms too; the rejection applies to nonempty lists. Reading the accepted zero-sized objects is not a deterministic output comparison: neither compiler initializes their storage.

`[]`, `[0]` and a size expression that evaluates to zero all give a count of 0, and `PrsVarInit2` reads no element for a count of 0 (`PrsVar.HC:191-197`): it skips a `{`, and skips a `}` only if it follows at once. A second 2026-12-08 probe confirmed this for globals and statics. `I64 g[0]={1,...,10}`, `g[2][0]={{1,2},{3,4}}`, `g[0][2]={{1,2}}`, `g[zn]={1,2}` with `zn` zero, and `static I64 s[0]={1,2}` all fail with "Missing ';'". `g[0]={}`, `g[2][0]={{},{}}`, `g[zn]={}`, `U8 g[0]="..."`, `U8 g[2][0]={"ab","cd"}`, and the static `{}` and byte-string forms are accepted with size zero. A local `I64 l[0]` with `{1,2}` or `{}` reports "Missing expression" at `{`, and a local `I64 b[]={}` reports it at `]`, each followed by "Compiler Parse Error". With `]` and `=` on separate lines, the `]` error names the line of the `=` (reference machine, 2026-12-10, #274). A local `U8 l[0]="abc"` compiles and writes one byte past the array, as the local-initialiser entry above describes. For globals and statics, a byte string copies exactly the array's count of bytes (`PrsVar.HC:148`), so a string longer than a sized array is cut. That count is the first dimension's, so `U8 z[100][0]="long"` copies 100 bytes into an object of size zero (read from the source, not run). The port follows all of this with the same diagnostics, `[]` included. For a global or static it never writes past the array for a byte string, and writes nothing when any dimension is zero.

## What the compiler needs from the kernel

- Heap: `MAlloc`, `CAlloc`, `Free`, `MAllocAligned`, with `Fs->code_heap` and `Fs->data_heap`.
- Hash tables: `HashFind`, `HashAdd`, `HashSingleTableFind`, `HashTableNew`, `HashDel`, `HashSrcFileSet`.
- Exceptions: `throw`, `SysTry`, `SysUntry`, `Fs->except_ch`, `Fs->catch_except`.
- Task fields: `last_cc`, `next_cc`, `last_fun`, `answer`, `hash_table`.
- Others: `Call`, `FileRead`, `FileWrite`, `ExtDft`, `StrPrintJoin`, queue functions, `QSort`, `DefineLstLoad`, `DefineMatch`, `sys_var_init_flag`, `sys_run_level`.
- DolDoc functions imported from Adam (`CExts.HC:1-9`).
- Errors: `PrintErr`, `AdamErr`, `Dbg` (`CExcept.HC:81-96`), with `DocPutLine` for the source line (`:28`). Until `RLf_ADAM_SERVER` is set in `sys_run_level` (`Kernel/KMain.HC:225`), a compile error switches to raw text mode and enters the debugger instead of only throwing `'Compiler'`. `~/Once.HC` can still run inside that window; this was seen on the reference machine.

## The 2 GB assumption

Code and its data must sit below 2 GB. The assumption is spread across several places:

- RIP-relative rewriting requires addresses in 0 to `I32_MAX` (`OptPass4.HC:220-230,400-410`).
- Switch jump tables hold absolute U32 entries (`OptPass789A.HC:1129-1131`).
- `ABS_ADDR` relocations are 32-bit adds (`KLoad.HC:102`).
- `IC_ADDR_IMPORT` uses a 32-bit immediate with sign extension (`OptPass789A.HC:125-135`).
- Debug info stores code addresses as U32 (`KernelA.HH:725`).
- The code heap is capped at 2 GB (`Kernel/Mem/BlkPool.HC:42`). AOT globals sit in the code heap unless `OPTf_GLBLS_ON_DATA_HEAP` is set.

Related: memory is writable and executable at once. The JIT writes code into the heap and calls it immediately; loaded modules are patched in place when a symbol appears later (`KLoad.HC:55`); an `ORG` block is copied to a fixed address (`CMain.HC:126`).

## Size

| Item | Count |
|---|---|
| `Compiler/*.HC` | 18,149 lines |
| `Compiler/*.HH` | 485 lines |
| `OpCodes.DD` | 1,297 lines |
| Largest files | OptPass012 1,288; PrsStmt 1,222; Lex 1,195; PrsExp 1,178; OptPass789A 1,152; Asm 1,114 |
| `KLoad`, `KHashA`, `KHashB` | 250, 265, 250 lines |
| Intermediate-code opcodes | 185 |
| Assembler `OPCODE` entries | 325 |
