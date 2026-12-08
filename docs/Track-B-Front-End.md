# Track B: HolyC front end

Work plan for steps 1.4 to 1.13 of [Implementation-Plan.md](Implementation-Plan.md). This track needs no QEMU until its last step, so it can run beside tracks A and C.

Rules, layout and commands are in [../CLAUDE.md](../CLAUDE.md). Tick the steps in `Implementation-Plan.md` as they finish; this file only gives the order and the detail.

## Starting point

- Crate `holyc` (`no_std` + `alloc`) exists with two modules.
- `source::split` separates a file's text from its DolDoc binary records.
- `lex::Lexer` is a port of the plain-text path of `Lex` (`Compiler/Lex.HC:441-1195`). It yields `Tok` values and returns `#` as an ordinary token.
- `holyc/tests/corpus.rs` lexes all 507 `.HC` and `.HH` files under `extracted/TempleOS`.

## Goal

Every HolyC file on the ISO parses into a syntax tree, and `hcbindgen` turns the class definitions of `Kernel/KernelA.HH` into Rust structs whose layout matches the reference machine.

Done when: the corpus test accounts for all 507 files along the real include chains, and step B8 matches for every class checked. Today 506 files parse and one, `Demo/GlblVars.HC`, is rejected by a declaration rule verified on 5.03; the test asserts both counts.

## Design points to settle first

1. **A syntax tree, not intermediate code.** The original parser emits intermediate code directly (`Compiler/PrsExp.HC`, `PrsStmt.HC`). We build a tree, because `hcbindgen` needs one and the back end of phase 2 will walk it. Keep the node set small: add a node kind only when a file in the corpus needs it.
2. **The parser depends on the symbol table.** HolyC cannot be parsed without knowing which identifiers are types, which are functions and how many arguments they take: `Foo;` is a call when `Foo` is a function, and a call without parentheses takes its argument count from the declaration. The front end therefore needs a symbol table from the start, with the original lookup order: local variables, then the chained hash tables (`Compiler/Lex.HC:493-503`).
3. **`#exe{}` blocks.** They run HolyC at compile time and feed text back into the lexer through `StreamPrint`. Phase 1 cannot run them. 20 source files use `#exe`, mostly `Kernel/` and `Compiler/` files that read the kernel configuration. The plan is to capture each block as a token-stream node and to supply the text it would have produced from a small table keyed by file and position, each entry marked with a `shortcut:` comment. This decision is open; confirm it with the user before B2. Phase 2 replaces the table by really running the blocks.
4. **Kernel and compiler files are corpus only.** `Kernel/` and `Compiler/` will not be compiled by the new compiler in the final system, because Rust replaces them. They still must parse, since they are the largest body of real HolyC and `KernelA.HH`, `KernelB.HH` and `KernelC.HH` define the boundary.

## Steps

Order differs from the numbering in `Implementation-Plan.md` because `#if` needs an expression evaluator.

### B1. Expression parser (plan step 1.5)

Read first: `Compiler/PrsExp.HC` in full (1,178 lines), `Compiler/CInit.HC:287-329` (the precedence table `cmp.binary_ops`), `Compiler/LexLib.HC`, and the "Semantics that differ from C" section of [04-Compiler.md](reverse-engineering/04-Compiler.md).

- Add the keyword table and the symbol table skeleton: keywords, types, functions, global variables, defines, class members.
- Port the precedence levels and associativity from `CInit.HC:287-329` as data. Do not rewrite them from memory of C; the order differs.
- Unary and postfix forms: `&`, `*`, `-`, `!`, `~`, `++`, `--`, postfix casts `x(Type)`, member access with `.` and `->`, indexing, calls.
- Chained comparisons (`a<b<c`), calls without parentheses, omitted arguments that take their default (`F(,2)`), `sizeof`, `offset`, `$` as the current position.
- `TK_INS_BIN` in an expression is a string constant (`PrsExp.HC:698`).
- A constant evaluator over the tree for integer and float expressions. `#if`, `#assert`, array sizes and `case` values use it.

Tests: unit tests on small expressions that compare the printed tree with the expected one, with at least one test per precedence level and one per HolyC-specific form.

### B2. Preprocessor (plan step 1.4)

Read first: `Compiler/Lex.HC:686-1054` (already ported in outline; see [04-Compiler.md](reverse-engineering/04-Compiler.md)), `Compiler/PrsStmt.HC:805-840` for `#exe`.

- `#define`: text replacement by pushing the body as a nested input (`Lex.HC:504-507`, body reading at `:710-806`). No function-like macros.
- `#include`: default extension `HC.Z`, resolved through a host-side file provider so that tests read from `extracted/TempleOS`, where files are stored without the `.Z` suffix. Paths can be absolute (`/Kernel/KernelA.HH`), drive-relative (`::/Adam/God/GodExt`), home-relative (`~/MakeHome`) or relative to the including file. Read `FileNameAbs` (`Kernel/BlkDev/DskStrA.HC:172`) before writing the resolver.
- `#if`, `#ifdef`, `#ifndef`, `#ifaot`, `#ifjit`, `#else`, `#endif`, with the skipping rules of `Lex.HC:807-1024`. Keep the original bug at `:992` (`#ifjit` inside a skipped `#if` yields `TK_IFAOT`) only if a corpus file depends on it; otherwise note it and move on.
- `#assert`, `#help_index`, `#help_file`.
- `#exe{}` as decided under design point 3.

Tests: unit tests per directive, plus nested `#if` and a define that expands to another define.

### B3. Statements (plan step 1.6)

Read first: `Compiler/PrsStmt.HC` in full (1,222 lines).

- `if`, `while`, `do`, `for`, `goto`, labels, `return`, `break`, blocks.
- `switch` with ranges (`case 1...5:`), bare `case:`, `start:`/`end:` groups, and `switch [x]` without a bounds check (`PrsStmt.HC:578-789`).
- `try`/`catch`, `lock{}`, `no_warn`.
- String and character statements: a string literal at statement start is a `Print` call and a character constant is `PutChars` (`PrsExp.HC:394-413`).

### B4. Declarations (plan step 1.7)

Read first: `Compiler/PrsVar.HC` in full (721 lines), `Compiler/PrsStmt.HC:996-1062` for linkage keywords.

- Variables with `reg`, `noreg`, `static`, initialisers and array dimensions.
- Functions with flags (`interrupt`, `haserrcode`, `public`, `argpop`, `noargpop`), default arguments, `lastclass`, variadics with `...`.
- `extern`, `import`, `_extern`, `_import`, `_intern`.
- Function pointers and pointer-to-pointer types.

### B5. Classes and unions (plan step 1.8)

- Single inheritance, typed unions (`I64i union I64`), anonymous nested unions and classes.
- Repeated `pad` and `reserved` member names, which are legal.
- Member metadata: an identifier after a member, followed by a string or expression (`PrsVar.HC:675-687`).
- `U0` members used as position markers (for example `start` and `end` in `CDocBin`, `Kernel/KernelA.HH:1118`).
- `#assert` and `$` inside a class body, where `$` is the current offset.

### B6. `asm{}` blocks and the corpus test (plan steps 1.9 and 1.11)

- Capture an `asm{}` block as an unparsed token stream. 40 source files contain one. The assembler belongs to phase 4.
- Extend `tests/corpus.rs` to parse along the real include chains:
  - `Kernel/Kernel.PRJ`
  - `Compiler/Compiler.PRJ`
  - `StartOS.HC`, which includes the five headers, `Adam/MakeAdam.HC` and `~/MakeHome`
  - every remaining `.HC` file on its own, with the Adam symbols loaded, since apps and demos are compiled that way
- The test prints the file and line of each parse error. It counts parsed and rejected files separately and asserts 506 parsed and one rejected, with no exemption by file name.

This step is the gate for B1 to B5: none of them is done until the corpus passes.

### B7. Class layout and `hcbindgen` (plan steps 1.10 and 1.12)

Read first: `Compiler/PrsVar.HC` again for how member offsets and sizes are assigned, and the union handling at `:311-318`.

- Compute size and member offsets for every class. The findings say members are packed with no padding; confirm it from the source and update [04-Compiler.md](reverse-engineering/04-Compiler.md) either way.
- `hcbindgen`: a host binary in the workspace that reads HolyC headers and writes Rust: `#[repr(C, packed)]` structs, constants from `#define`, and a compile-time size assertion per struct.
- Record the new crate in "Layout" in `CLAUDE.md` and in `README.md`.

### B8. Check layouts on the reference machine (plan step 1.13)

Needs track A's harness, which exists: `py -I tools/scripts/tos_ref.py run Prog.HC`.

- Write a HolyC program that prints `sizeof` and member offsets for about 20 kernel classes, among them `CTask`, `CHeapCtrl`, `CBlkDev`, `CDrv`, `CHashTable`, `CDirEntry`, `CDoc`, `CDocEntry`, `CJob`, `CCPU`.
- Run it on the reference machine and compare with `hcbindgen`'s numbers in a test.
## Risks

- **Symbol-dependent parsing.** A wrong symbol-table lookup order shows up as parse errors far from their cause. Mitigation: port the lookup order exactly and get the kernel headers parsing first, since everything else depends on them.
- **`#exe` output.** If the table of supplied text grows beyond the 20 files, stop and bring the question back to the user rather than extending it.
- **Line count.** The original parser files total about 3,400 lines. The Rust front end should stay in that range; a much larger result means an abstraction crept in.

## Documentation to update while working

- Remove `LexLib` from "Files not read in full" in [reverse-engineering/README.md](reverse-engineering/README.md) once it has been read, and correct anything [04-Compiler.md](reverse-engineering/04-Compiler.md) gets wrong.
- Tick steps in [Implementation-Plan.md](Implementation-Plan.md).
- Update "Status" and "Layout" in [../CLAUDE.md](../CLAUDE.md) when `hcbindgen` appears.
