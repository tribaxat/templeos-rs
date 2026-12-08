# AD9 shell parser prototype (host only)

[tools/prototypes/ad9-shell/parse.rs](../tools/prototypes/ad9-shell/parse.rs) implements phases 2 and 3 of [AD9-Shell-Contract.md](AD9-Shell-Contract.md): it tokenizes one command line and classifies it into pipeline stages, assignments, words and redirections. It is a standalone file compiled with `rustc`; it is not a Cargo member, and nothing in the kernel or the other crates uses it. It does not choose the shell's implementation language, which follows AD5, and it defines no service, environment, glob, command lookup or execution interface.

This is a step toward AD9 (issue #44), not its completion. Expansion, limits after expansion, command resolution, redirection opening, launching, pipelines and cancellation still wait for the services of #41 and #43, as the contract's "Dependency checkpoint and stop boundary" states. The bounded pipeline model is a separate experiment, [AD9-Pipes-Prototype.md](AD9-Pipes-Prototype.md).

## What it does

`parse(line)` takes the line as bytes, without its newline, and returns either the stages or one error with a byte offset. Every error is a shell error with status 2. A blank line returns no stages, which means nothing runs.

- **Words** keep their parts: literal bytes marked quoted or unquoted, `$NAME` and `${NAME}` references, and `$?`. Adjacent literal bytes with the same quoting are merged. Each word also keeps its byte span in the line. The glob rules need the quoting ("a word is a pattern when it contains an unquoted `*` or `?`"), and diagnostics need the span. An empty word such as `''` has no parts but still exists.
- **Quoting and escapes** follow the contract's lexical table: single quotes are fully literal, double quotes substitute `$` and let `\` escape only `"`, `\`, `$` and `` ` ``, and an unquoted `\` escapes any byte.
- **Bytes**: NUL is rejected anywhere. Other control bytes are rejected unless quoted or escaped. Bytes 0x80 to 0xFF, valid UTF-8 or not, are ordinary.
- **Reserved syntax** from the contract's table is rejected: `;`, `&`, `(`, `)`, backticks, `$` not followed by a name start, `{` or `?`, `${...}` other than `${NAME}`, `#` or `~` at the start of a word, `[`, `**`, `<&`, `>&` other than `2>&1`, `<>`, `>|` and `<<`.
- **Operators**: `|`, `<`, `>`, `>>`, `2>`, `2>>` and `2>&1`. `2` forms an operator only at the start of a word. Any other run of digits directly before `<` or `>` is an error.
- **Redirections**: every operator except `2>&1` takes the next word as its target. `2>&1` takes none. The checks are: a missing target, a stream redirected twice in one stage (`2>&1` counts as standard error), standard input redirected in a stage after the first, and standard output redirected in a stage before the last.
- **Assignments**: leading `NAME=value` words, where `NAME=` is unquoted, are separated from the command. The value keeps its parts for expansion without globbing.
- **Stages**: empty stages, a stage with assignments or redirections but no command, and assignments-only stages in a multi-stage pipeline are errors.
- **Limits**: the line may be at most 4096 bytes, a pipeline at most 8 stages, and a stage at most 256 words.

## Choices where the contract leaves room

Each choice is the smallest rule that is consistent with the merged contract. None of them changes the contract.

1. **Assignments around redirections.** Assignments are the words before the first word that is not an assignment, and redirections between them do not end the run, so `X=1 >f Y=2 p` has two assignments. The contract says redirections may appear anywhere among a stage's words. POSIX also allows redirections in the assignment prefix.
2. **Redirections with assignments and no command.** `X=1 >f` is rejected as a missing command. The contract names only `> f`. Treating `X=1 >f` as a shell assignment would make a redirection with no command open a file, which the contract forbids for `> f`.
3. **The argument limit before expansion.** A stage with more than 256 words is rejected in phase 3. Expansion never turns a word into zero arguments: a variable gives one word, and an unmatched glob is an error. So more than 256 words guarantees more than 256 arguments. The check after expansion is still needed for globs. The per-argument and total-byte limits are checked only after expansion, because a variable can make a word shorter.
4. **What may follow `2>&1`.** The next byte must be a space, a tab, `|`, `<`, `>` or the end of the line. This is the contract's "the start of another operator" taken literally: `2` cannot start an operator directly after `2>&1`, because the contract requires `2>&12` to be an error.
5. **Digit runs.** Only unquoted digits at the start of a word count. `'1'>f` is the word `1` followed by `>f`, as in POSIX, where a quoted digit is not a file descriptor number.
6. **`**`.** It is reserved only as two adjacent unquoted stars. `*\*`, `*'*'` and `*$X*` are allowed. The contract's rule is "`**` in a word" among unquoted bytes, and a quoted star is literal.
7. **Extra operator characters.** `>>|`, `>>>` and `> >f` are missing-target errors, not reserved syntax. Both give status 2.
8. **Error order when a line has several errors.** The checks run in this order: line length, NUL, the first lexical error from left to right, empty stages, the number of stages, then each stage from left to right. The contract does not order errors, and all of them have status 2.
9. **Empty and variable targets.** `>''` and `>$E` parse. The contract rejects an empty target after phase 4 expansion; the parser does not expand.

## Not done, and why

- **Built-in rules.** The contract lists "built-ins in pipelines" under phase 3, and "assignments before a built-in" as status 2. The parser does not apply either. Open question for the expansion slice: is a built-in recognized from the literal command word, or from the name after expansion? A name such as `$C`, `c\d` or `'cd'` is ambiguous. Command resolution in phase 6 runs on expanded names, which suggests the expanded name. Decide this before the expansion slice and record it in the contract.
- Expansion, globbing, the limits after expansion (argument bytes, glob results, environment), command resolution, redirection opening, launching and cancellation. These belong to later phases or wait for #41 and #43.
- Diagnostic text. The parser returns an error kind and an offset; the `shell: ` message belongs to the shell.

The contract's deferred low findings F4 (POSIX comparison), F5 (cancellation cross-reference), F6 (status 125), F7 (`cd` with an empty argument) and F8 (unmatched glob) need no change for the parser. They stay deferred, and the contract is unchanged.

## Tests

The 13 tests use expectations written from the contract's tables, not results produced by the parser. They cover:

- The contract's vectors for words, quotes, escapes, variables, assignments, redirection and pipelines, including `p 2>&1 a` keeping `a`.
- Quoting kept for globs.
- Blank and truncated lines: unterminated quotes and a trailing backslash.
- Control, NUL and invalid UTF-8 bytes.
- Every reserved form.
- Each limit at its boundary and one past it.

A mutation check made 10 single changes to the parser and rebuilt it each time. The changes covered `2>&1` followers, pipe conflicts, word-start reserved characters, name validation, the argument limit, the `2>&1` target, `**`, double-quote escapes, duplicate streams and digit runs. At least one test failed for every one of them.

## Host validation evidence

The checks below ran on 2026-12-08 with `rustc 1.100.1` and `rustfmt 1.11.0-stable`, with `%USERPROFILE%/.cargo/bin` on `PATH`. Nothing was booted.

```text
rustc --edition 2021 --test tools/prototypes/ad9-shell/parse.rs -D warnings -o target/ad9-shell-parse-tests.exe
./target/ad9-shell-parse-tests.exe
rustfmt --edition 2021 --check tools/prototypes/ad9-shell/parse.rs
clippy-driver --edition 2021 --crate-type lib tools/prototypes/ad9-shell/parse.rs --emit=metadata -D warnings -o target/ad9-shell-parse.rmeta
clippy-driver --edition 2021 --test tools/prototypes/ad9-shell/parse.rs --emit=metadata -D warnings -o target/ad9-shell-parse-clippy.rmeta
cargo fmt --all -- --check
git diff --check
```

All 13 tests passed. Both Clippy runs were clean.
