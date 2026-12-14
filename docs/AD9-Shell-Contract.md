# AD9 shell contract

This document defines the grammar and the observable behaviour of the modern profile's command shell, task AD9 of [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) (issue #44). It is implemented with bounded sequential pipelines: phases 2 to 5 below (tokenize, classify, expand, check limits) in `klib::shell` (`klib/src/shell/mod.rs`, `klib/src/shell/expand.rs`), tested on the host by `cargo test -p klib --lib shell` against the test vectors that need no running command; phases 6 to 9 in the shell application `tools/apps/shell.rs`, a Rust application on the SDK (D15), with calls 22 to 24 of the protected runtime; and the whole tested in a QEMU boot by `py -I tools/scripts/test_ad9_shell.py`. Section "Version 1" lists where the implementation narrows this contract, and decision I66 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. Issue #45 keeps the bounded sequential pipelines and tests their bound (decision I69, section "Evidence"); streaming pipes are not built, so unbounded pipelines stay unsupported.

## Source requirements

AD9 in [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) asks for a command shell with arguments, quoting, current directory, environment, standard input, output and error, exit status, redirection and cancellation; a specification of glob expansion covering unmatched patterns, hidden files and escaping; bounded sequential pipelines allowed first, with streaming pipes and backpressure required before unbounded pipelines; and the HolyC REPL kept in the compatibility profile. The phase 10 gate of the same plan names the pipeline `cat notes.txt | grep error | sort | uniq`. Issue #44 adds the acceptance items: define arguments, quoting, cwd, environment, stdio, status and redirection; specify globs including unmatched, hidden and escaped patterns; launch and cancel commands with errors surfaced.

No merged requirement sets numeric limits, status values or a syntax. Every such choice below is a project proposal, with its rationale, and can be changed before implementation begins.

## Scope

In scope: one command line at a time, made of one command or a pipeline of commands; words with quoting and escaping; environment variable references; `*` and `?` globs; redirection of standard input, output and error to files; a few built-in commands that must change shell state; exit status; cancellation of the running command line.

Out of scope, and rejected with a syntax error where the syntax could otherwise be mistaken for something else (see "Reserved syntax"): command lists (`;`, `&&`, `||`), background execution (`&`), job control (suspend, `fg`, `bg`), subshells and grouping, command substitution, arithmetic, tilde expansion, parameter operators such as `${X:-y}`, bracket expressions in globs, recursive `**` globs, here-documents, functions, aliases, control flow, script files, and line continuation. Full POSIX or GNU shell compatibility is not promised. Interactive line editing and history belong to the terminal (AD12), not to this contract.

## Relation to existing code

The compatibility profile has no word-splitting shell. Its terminal compiles every line as HolyC: `UserTaskCont` (`Kernel/KTask.HC:384`) calls `ExeCmdLine` (`Kernel/KTask.HC:302`), ported as `user_cmd_line` in [kernel/src/job.rs](../kernel/src/job.rs) (line 524). Output goes to the task's document; there are no environment variables, standard streams or redirection. `<CTRL-ALT-C>` breaks the running task by making it resume at `Break` ([kernel/src/api/dbg.rs](../kernel/src/api/dbg.rs), line 832; registered in [kernel/src/api/desk.rs](../kernel/src/api/desk.rs), line 84). This REPL stays unchanged in the compatibility profile and is not reachable from the modern shell; the modern shell never compiles HolyC.

Two original functions are related but are not reused as the modern glob matcher:

- `WildMatch` (`Kernel/StrA.HC:651`, ported as `wild_match` in [klib/src/str.rs](../klib/src/str.rs), line 335) retries only the last `*`, once. Reference-machine output in [klib/tests/ref/Str.txt](../klib/tests/ref/Str.txt) shows `WildMatch("abcbc","a*bc")=0` (line 490) and `WildMatch("abab","*ab")=0` (line 496); the modern glob must match both. It also returns true when the name ends while the pattern's remainder starts with `*`, so by reading the code `WildMatch("a","a*b")` is true; that case was not run on the reference machine.
- `FilesFindMatch` (`Kernel/BlkDev/DskStrA.HC:40`, ported in [klib/src/dsk/path.rs](../klib/src/dsk/path.rs), line 47) adds `;`-separated alternatives and `!` negation. The modern shell reserves `;` and does not adopt those masks.

The original `Cd` (`Kernel/BlkDev/DskDirB.HC:9`) and `DirCur` (`Kernel/BlkDev/DskStrA.HC:281`) keep a current directory per task, with drive letters. The modern shell keeps its own current directory as described below; it does not use drive letters.

## External reference

The reference standard for comparison is the Shell Command Language of POSIX.1-2024 (The Open Group Base Specifications Issue 8, IEEE Std 1003.1-2024), <https://pubs.opengroup.org/onlinepubs/9799919799/utilities/V3_chap02.html>. Its sections 2.2 (quoting), 2.6 (word expansions), 2.7 (redirection), 2.8.2 (exit status: 126 for found but not executable, 127 for not found, above 128 for termination by a signal), 2.9.2 (pipeline streams are assigned before redirections) and 2.14.3 (filename patterns: a leading period and every `/` must be matched explicitly; "If the pattern does not match any existing filenames or pathnames, the pattern string shall be left unchanged") are the reference behaviour. This document adopts some of them as project policy and departs from others; each departure is named in the section that makes it, under "Differs from POSIX".

## Processing phases

A command line is processed in these phases, in this order. A failure in a phase ends processing; later phases do not run.

1. **Read.** One line, ended by a newline or by the end of input. It is a byte string; the newline is not part of it.
2. **Tokenize.** Split the line into words and operators, recording which bytes of each word are quoted or escaped. Detect syntax errors and reserved syntax.
3. **Classify.** Split into pipeline stages at `|`. In each stage, separate leading assignments, redirections and the remaining words. Check structural rules (empty stages, redirection conflicts, built-ins in pipelines).
4. **Expand.** For every stage, in stage order and word order: substitute variable references, then expand globs, then remove quotes. Redirection targets are expanded the same way and must produce exactly one non-empty word.
5. **Check limits.** Apply the argument and environment limits to the expanded result.
6. **Resolve.** Resolve every stage's command name to a built-in or an executable. No stage starts until every stage resolves.
7. **Open redirections.** Stage by stage, and within a stage from left to right.
8. **Run.** Start the stages and wait for them (section "Pipelines").
9. **Report.** Set the status and return to the prompt.

Phases 1 to 6 have no side effects on files or processes. Directory reads made by glob expansion and executable lookup are the only file-system access before phase 7. Phase 7 can create and truncate files; phase 8 starts processes.

## Lexical grammar

Bytes are interpreted as follows. "Unquoted" means not inside quotes and not escaped.

| Unquoted byte or sequence | Meaning |
|---|---|
| Space (0x20), tab (0x09) | Separates words. Runs of them count as one separator; leading and trailing ones are ignored |
| `'` | Starts a single-quoted part, ended by the next `'`. Every byte inside, including `\` and `$`, is literal |
| `"` | Starts a double-quoted part, ended by the next unescaped `"`. Inside, `$` references are substituted, and `\` escapes only `"`, `\`, `$` and `` ` ``; before any other byte `\` is literal |
| `\` | Escapes the next byte, whatever it is. A `\` at the end of the line is a syntax error (no line continuation) |
| `$` | Starts a variable reference (section "Variables") |
| `\|` | Pipeline separator |
| `<`, `>`, `>>`, `2>`, `2>>`, `2>&1` | Redirection operators (section "Redirection") |
| `*`, `?` | Glob characters (section "Globs") |
| NUL (0x00) | Rejected anywhere in the line, quoted or not |
| Other bytes 0x01 to 0x1F and 0x7F | Syntax error when unquoted; literal when quoted or escaped. Invisible control bytes in a command are more likely a mistake than intent |
| Any other byte | Part of the current word |

A word is a maximal run of adjacent unquoted bytes, quoted parts and escaped bytes. `a'b'"c"` is one word, `abc`. A quoted part with nothing in it still makes a word exist: `''` is one empty word.

Operators are recognized without regard to what precedes them: an operator in the position of a redirection target is not read as a word. `2>`, `2>>` and `2>&1` are operators only when `2` starts a word; `a2>f` is the word `a2` followed by `>`. `2>&1` ends after the `1`; the next byte must be a space, a tab, the start of another operator or the end of the line, so `2>&1x` and `2>&12` are syntax errors and `2>&1>f` is `2>&1` followed by `>f`. A word made only of digits immediately followed by `<` or `>`, other than the three `2` forms, is a syntax error (`1>f`, `0<f`, `3>f`). In POSIX such digits name a file descriptor; rejecting them keeps a later addition from changing the meaning of a line that works today.

Bytes 0x80 to 0xFF are ordinary word bytes. The shell does not validate UTF-8; text encoding is defined for commands in AD10.

### Reserved syntax

These are syntax errors (status 2) so that adding the feature later does not silently change what a working command line does. Quote or escape them to use them literally.

| Unquoted | Reserved for |
|---|---|
| `;`, `&` (except in `2>&1`), `(`, `)` | Command lists, background execution, grouping |
| `` ` ``, also inside double quotes | Command substitution |
| `$` followed by anything other than a name start, `{` or `?` | `$(`, `$1`, `$$`, `$@` and similar |
| `${` not of the form `${NAME}` | Parameter operators |
| `#` at the start of a word | Comments (`a#b` is an ordinary word) |
| `~` at the start of a word | Tilde expansion (`a~` is an ordinary word) |
| `[` anywhere in a word | Bracket expressions in globs (`]` alone is literal) |
| `**` in a word | Recursive globs |
| `<&`, `>&` other than `2>&1`, `<>`, `>\|`, `<<` | Other redirection forms |

Braces `{` and `}` outside `${...}` are literal, as in POSIX.

## Variables

The shell holds one set of variables. Every variable is passed to every command it starts; there is no separate unexported kind and no `export` built-in. A name matches `[A-Za-z_][A-Za-z0-9_]*`.

- `$NAME` reads up to the longest name; `${NAME}` delimits it, so `${HOME}x` is the value of `HOME` followed by `x`.
- `$?` is the status of the last completed command line (section "Exit status"); it starts at 0.
- Referencing an unset variable is an error, status 2, and nothing runs. A set but empty variable substitutes an empty string.
- The substituted value is literal text: it is never split into several words and never globbed, quoted or unquoted.
- A word always yields exactly one argument before glob expansion, even when every part of it was an empty substitution.

Differs from POSIX: POSIX substitutes an empty string for an unset variable, splits unquoted results into fields on `IFS`, globs unquoted results, and removes an unquoted word whose expansion is empty. Here `rm -r $DIR/` with `DIR` unset fails instead of naming `/`, and a value containing spaces or `*` stays one literal argument. This makes a command line's argument count visible from its text, which matters when an agent writes it.

### Assignments

A word of the form `NAME=value`, where `NAME=` is unquoted and the word is at the start of a stage, is an assignment. The value is expanded like a double-quoted word: variables are substituted, globs are not expanded.

- The assignments of one stage are expanded left to right. Each value sees the shell's variables with the stage's earlier assignments applied, so after `unset X`, `X=1 Y=$X` gives `Y` the value `1`, with or without a command after it.
- A command line that consists only of assignments applies them to the shell after all of them have expanded, and its status is 0. If any value fails to expand (an unset variable, a limit), none is applied and the status is 2.
- Assignments followed by a command set them only in that command's environment. They do not change the shell's variables. Phase 5 checks that environment, the shell's variables with the assignments applied, against the variable limits.
- The command's arguments and redirection targets see the shell's variables only, not the stage's assignments: with `X` set to `old`, `X=new p $X` passes the argument `old` and gives `p` the environment value `new`. POSIX expands those words in the same order.
- Command lookup uses the stage's `PATH` after its assignments: `PATH=/new p` looks for `p` in `/new` only, and the shell's `PATH` stays unchanged. The command receives the same `PATH` that found it.
- Assignments before a built-in are a syntax error, status 2 (`HOME=/x cd`, `X=1 unset Y`). A built-in runs inside the shell, so a temporary assignment would have to be undone afterwards; rejecting it avoids defining that.
- A stage of a multi-stage pipeline that has assignments but no command is a syntax error, status 2. In `X=1 p | q`, only `p` receives `X=1`.
- `'X=1' p` and `\X=1 p` run a command named `X=1`. `p X=1` passes the argument `X=1`. `1X=2 p` runs a command named `1X=2`.
- The built-in `unset NAME ...` removes variables; unsetting an unset name is not an error.

The initial variables, including `HOME` and `PATH`, are supplied by the session that starts the shell (section "Required services").

## Current directory

The shell keeps one current directory as an absolute path. A command receives a copy when it starts; nothing a command does changes the shell's directory. Relative paths in redirection targets, globs and command names with a `/` are resolved against it.

The built-in `cd [dir]` changes it. Without an argument it uses `HOME`; with `HOME` unset it fails. The target is joined to the current directory when relative and then normalized lexically: empty and `.` components are removed and `..` removes the previous component (`..` at the root stays at the root). If the result does not exist or is not a directory, `cd` prints a diagnostic, returns status 1 and leaves the directory unchanged. More than one argument is a usage error, status 2. `pwd` is a command of AD10, not part of this contract.

Lexical `..` handling is correct only if the file system has no symbolic links, or if AD8 defines how they resolve; that is an open question for #43.

## Built-ins

The shell implements `cd`, `unset` and the [AD10 terminal commands](AD10-Text-Contract.md#terminal-built-ins-gui50) `echo`, `clear`, `ps` and `kill`. Resolution uses the expanded command name, so `'cd'` and `$C` with `C=cd` both invoke `cd`. A built-in cannot be part of a multi-stage pipeline (syntax error, status 2). It accepts the redirections of section "Redirection" and sends diagnostics to its standard error. Closing the session is a terminal action (AD12) and needs no `exit` built-in.

## Command resolution

The first word after the assignments of a stage is the command name.

- A name containing `/` is a path, resolved against the current directory.
- Otherwise the built-ins are checked first, then each entry of `PATH`, split at `:`, in order. Empty entries are skipped; a relative entry is resolved against the current directory.
- No match gives status 127, in phase 6, before anything runs. An empty command name, from `''` or an empty variable, is not found: 127.
- Phase 6 checks only that a file exists at the resolved path. Whether it can run is known only when it is launched (section "Launch failures").

What counts as an executable and where installed commands live are defined by AD7 and AD8.

## Globs

A word is a pattern when it contains an unquoted `*` or `?`. Quoted and escaped `*` and `?`, and those that came from a variable, are literal. A word that is not a pattern is passed on unchanged and is not checked for existence.

Matching rules (project policy):

1. The pattern is split at `/`. Components without glob characters are taken literally, including `.` and `..`. Each component with glob characters is matched against the names in the directory reached so far. `/` is never matched by `*` or `?`.
2. `*` matches any sequence of bytes, including the empty one; `?` matches exactly one byte. Matching is complete: `a*bc` matches `abcbc` and `*ab` matches `abab`, unlike `WildMatch`.
3. Comparison is byte for byte and case sensitive.
4. A name that starts with `.` is hidden. It matches only a component whose first byte is a literal `.`, quoted or not. `.*` therefore matches hidden names, and `*` and `?x` do not.
5. The entries `.` and `..` are never produced by matching, not even by `.*`.
6. A pattern that ends with `/` matches directories only, and each result keeps the trailing `/`.
7. A result keeps the pattern's literal prefix: `./*.txt` gives `./a.txt`, `/w/*.txt` gives `/w/a.txt`.
8. The results of one pattern are sorted in ascending byte order of the whole result and replace that word in place, in order.
9. A pattern that matches nothing is an error, status 2, and nothing runs. The diagnostic names the pattern.

Differs from POSIX on rule 9: POSIX leaves an unmatched pattern unchanged (section 2.14.3), so `rm *.bak` in a directory without backups would remove a file literally named `*.bak` or report a confusing error from the command. Failing in the shell makes the cause visible before anything runs. Rules 1, 2, 4 and 5 follow POSIX 2.14.3; rule 8 makes output independent of the file system's directory order, which POSIX leaves to the collating sequence.

Glob expansion reads directories but never creates, opens for writing or changes anything.

## Redirection

| Operator | Effect when the redirection is opened |
|---|---|
| `< path` | Standard input reads the file. It must exist and be a readable file |
| `> path` | Standard output writes the file, creating it if absent and truncating it if present |
| `>> path` | Standard output appends to the file, creating it if absent |
| `2> path` | As `>`, for standard error |
| `2>> path` | As `>>`, for standard error |
| `2>&1` | Standard error goes where standard output goes at that point of the left-to-right order |

Rules:

- `<`, `>`, `>>`, `2>` and `2>>` take a target: the next word, with or without spaces between. When the operator is followed by another operator, `|` or the end of the line instead of a word, the target is missing, which is a syntax error.
- `2>&1` takes no target. The word after it is an ordinary argument or the target of a following operator: in `p 2>&1 a` the argument list is `["p","a"]`.
- A target is expanded in phase 4 like an argument (variables, then globs) and must give exactly one non-empty word. A pattern that matches more than one name is an "ambiguous redirect" error, one that matches none is the unmatched-pattern error, and an empty result (`>''`, `>$E`) is an "empty redirection target" error, all status 2, before any file is opened.
- A redirection may appear anywhere among a stage's words: `p >f a` and `p a >f` are the same.
- A stage may redirect each stream at most once; `2>&1` counts as a redirection of standard error. `p >f >g` and `p 2>&1 2>f` are errors, status 2. `>f 2>&1` and `2>&1 >f` are both allowed, and differ: the first sends both streams to `f`, the second sends standard error to the previous standard output and standard output to `f`, as in POSIX 2.7.
- In a pipeline, a stage's standard input from the previous stage and its standard output to the next stage are fixed before its redirections are applied (POSIX 2.9.2). Redirecting standard input of any stage but the first, or standard output of any stage but the last, is an error, status 2, because the pipe would silently receive or deliver nothing. `2>` and `2>&1` are allowed in every stage; in a stage other than the last, `2>&1` sends standard error into the pipe.
- A command line of redirections without a command (`> f`) is a syntax error, status 2.

Order of side effects: phase 7 opens redirections in stage order, and within a stage from left to right. When an open fails (missing input file, target is a directory, permission, no space), the shell prints one diagnostic naming the target and the reason, closes everything it opened in this command line, starts nothing, and sets status 1. Files created or truncated by redirections opened before the failure stay created or truncated; there is no rollback. Example: `p >a <missing` leaves `a` empty, because `>a` was opened first.

A command whose input and output name the same file (`sort f > f`) loses the file's contents, as in POSIX. Detecting this needs file identity from AD8 and is deferred; see "Open questions".

## Standard streams

Every command starts with three streams: standard input (0), standard output (1) and standard error (2). Without redirection or a pipe, all three are the shell's terminal. Standard input from the terminal reaches only the foreground command line; when the terminal reports end of input, the command reads end of file. Built-ins have the same three streams. The shell writes its own diagnostics to its standard error, prefixed with `shell: ` so they are distinguishable from command output.

## Pipelines

A pipeline is two or more stages joined by `|`. Each stage's standard output becomes the next stage's standard input. Empty stages (`| p`, `p |`, `p | | q`, `p || q`) are syntax errors.

### First implementation: bounded sequential pipelines

Until streaming pipes exist, stages run one after another:

1. Stage 1 runs with its standard output collected in a buffer held by the shell.
2. When a stage exits, its buffer becomes the next stage's standard input, which reads end of file after the last byte. The next stage then starts.
3. The last stage writes to the terminal or its redirection.
4. Standard error of every stage goes directly to its destination while the stage runs.

A stage that exits with a nonzero status does not stop the pipeline; later stages run with whatever it wrote, as in POSIX. A stage that faults also does not stop the pipeline, but the shell prints a diagnostic naming the stage. A stage whose output would exceed the per-stage buffer limit is stopped by the shell (cancelled as in "Cancellation"), the later stages are not started, a diagnostic names the stage and the limit, and the status is 132.

Observable differences from streaming, accepted for this mode: a stage does not start until the previous one exits; standard error of different stages is never interleaved; a command that produces output for ever (a generator piped into `head`) ends with status 132 instead of stopping when `head` is satisfied; and the reference pipeline below works only while `notes.txt` stays within the buffer limit.

### Launch failures

A stage fails to launch when the process service refuses to start it after phase 6 resolved it: the loader rejects the file (not a supported executable, an invalid manifest, an unsupported ABI version), the service lacks resources (a process slot, memory, a stream endpoint), the shell cannot allocate the stage's pipe buffer, or the file disappeared after phase 6. The rules are the same for every stage and both pipeline modes:

1. The shell prints one diagnostic, `shell: <name>: <reason>`, naming the command, its stage number in a pipeline, and the reason the service reported.
2. No further stage is started. In streaming mode, stages already started are cancelled as in "Cancellation", steps 3 and 4, and the shell waits for them to end.
3. Stages that already ran keep their effects: files they wrote stay written and their standard error output stays shown. The collected output waiting for the failed stage is discarded, not shown.
4. Every redirection handle of the command line is closed. Files created or truncated in phase 7 stay so, including those of the failed stage and of stages that never started.
5. The status is 126 for a loader rejection or lack of resources and 127 for a file that disappeared, whatever earlier stages returned. If a cancellation request arrived before the failure, the status is 130 instead.

Example: in `p | q | r`, when `p` exits 0 and `q` is rejected by the loader, `p`'s output is discarded, `r` never starts and the status is 126.

### Later: streaming pipelines

Unbounded pipelines are not allowed until all of the following hold, with tests: all stages run concurrently; a pipe has a fixed capacity; a writer to a full pipe waits until the reader consumes data (backpressure) or is cancelled; a reader of an empty pipe waits until data arrives or every writer has closed, which gives end of file; a writer whose reader has closed or exited receives an error and the shell reports that stage as stopped by a closed pipe, not as a fault. The exit status rule and the error rules of this document stay the same in both modes, except that status 132 for buffer overflow no longer occurs.

### Reference pipeline

`cat notes.txt | grep error | sort | uniq` parses into four stages with arguments `[cat, notes.txt]`, `[grep, error]`, `[sort]`, `[uniq]` and no redirections. It is the eventual integration evidence for AD9 with AD10, and none of these commands exists yet. With a fixture `notes.txt` containing the four lines `error b`, `ok`, `error a`, `error b`, the expected output is the two lines `error a` and `error b`, and the status is 0, in both pipeline modes.

## Exit status

The status of a command line is a number from 0 to 255, available as `$?` and in the agent tool's structured result (AD15).

| Status | Meaning |
|---|---|
| 0 | Success, or a command's own exit value 0 |
| 1 to 125 | The last stage's own exit value; or 1 for a redirection that could not be opened, or for a failed built-in |
| 2 | Also a shell error before anything ran: syntax, reserved syntax, unset variable, unmatched or ambiguous glob, an empty redirection target, a limit of "Limits", a built-in in a pipeline, an assignment before a built-in, a redirection conflict |
| 125 | A command exited normally with a value outside 0 to 125; the shell also prints the actual value |
| 126 | A stage was found but could not be started: the loader rejected it or resources were lacking (section "Launch failures") |
| 127 | The command was not found, in phase 6 or at launch |
| 130 | The command line was cancelled |
| 131 | The last stage ended abnormally (a fault or forced termination other than cancellation) |
| 132 | A pipeline stage exceeded the sequential buffer limit |

Rules:

- A pipeline's status is that of its last stage, as in POSIX, except that a cancelled command line is 130, a launch failure is 126 or 127 and a buffer overflow is 132 whatever the last stage did. The shell records every stage's status and termination kind for diagnostics and for the agent's structured result; this does not change `$?`. Reporting earlier failures through `$?` (`pipefail`) is not part of this contract.
- An empty or blank line runs nothing and leaves `$?` unchanged.
- Statuses 126 to 132 come from the launch results and termination kinds that the process service reports, not from interpreting a command's exit value. A command cannot report "cancelled" by exiting with 130; that becomes 125.

Status 2 is shared with commands that use 2 for their own usage errors. A shell error is distinguished by its `shell: ` diagnostic and by the fact that no stage started, which the structured result records.

## Cancellation

The user cancels the foreground command line with the terminal's interrupt key, and the agent through its tool's cancel operation (AD15). Both reach the shell as the same request. There is no background execution, so the foreground command line is the only one.

Obligations, in order:

1. Cancellation is accepted in every phase. During phases 1 to 6 the shell stops expanding and resolving, including inside a long directory read, starts nothing, and reports 130.
2. During phase 7 the shell stops opening, closes what it opened, starts nothing, and reports 130. Files already created or truncated stay so.
3. During phase 8 the shell asks the process service to cancel every started stage that has not exited, and starts no further stage. The service lets a stage end itself within a grace period, then terminates it without its cooperation (AD6 requires preemption of CPU-bound programs). Proposed grace period: 500 milliseconds.
4. When a stage ends by any route, the service closes all its handles and releases its memory. The shell discards collected pipe buffers and closes its redirection handles. Data already written to files stays.
5. The shell reports 130 once, after every started stage has ended, and shows the prompt. Further cancel requests before that are ignored, not queued.
6. Proposed bound: from the request to the prompt within 2 seconds when every stage cooperates, and within the grace period plus 2 seconds when one does not. The bound is a target for the acceptance test, to be measured on the implemented services.

Cancellation affects only the shell's command line. It never ends the shell, the terminal or other applications.

## Limits

No merged requirement sets these values. They are proposals, chosen so that one command line's memory use is bounded and small, and large enough for the AD10 commands on project-sized inputs. Exceeding any of them before phase 8 is an error, status 2, and nothing runs.

| Limit | Proposed value | Rationale |
|---|---|---|
| Line length | 4096 bytes | Ample for a typed or generated line; bounds tokenizer memory |
| Pipeline stages | 8 | The reference pipeline needs 4 |
| Arguments per command, including the name, after expansion | 256 | Bounds the argument block a launch must copy |
| Bytes in one argument | 4096 | Fits a long path |
| Total argument bytes of one command, counting one terminator byte per argument | 64 KiB | Bounds the launch copy |
| Results of one glob pattern | 1024 | Larger sets belong to `find` (AD10) |
| Directory entries read by one glob expansion | 16384 | Bounds expansion time on a large tree |
| Variables in the shell | 128 | Bounds the environment copied into every command |
| Variable name / value | 64 bytes / 4096 bytes | Same reason |
| Total environment bytes, counting `NAME=value` and a terminator for each | 32 KiB | Same reason |
| Collected output per stage, sequential pipelines | 1 MiB | Sequential mode holds at most one stage's output at a time plus the next stage's input; this gives a bound of about 2 MiB per command line (the shell's own peak, with its other buffers, is about 2.5 MiB). At run time exceeding it gives status 132 |

Limits are checked on the expanded results, so the diagnostic can name the limit and the stage.

## Test vectors

These vectors are the acceptance oracle for the parser and expander. `cargo test -p klib --lib shell` runs those of "Words, quotes and escapes", "Variables and assignments", "Globs" (on a fixture listing of `/w`) and the parse part of "Redirection and pipelines"; the vectors that need a running command, a file or a launch are for the runtime. `p` stands for any external command that exists; the expected value is the argument list it receives, written with `[` `]` around arguments, so `["p",""]` is `p` and one empty argument. Unless stated otherwise the shell has `HOME=/home`, `E` set to the empty string, `V` set to `a b`, `P` set to `*.txt`, and no variable `UNSET`. The status shown is the shell's own status for errors; for successful parses it is whatever `p` returns.

### Words, quotes and escapes

| Line | Result |
|---|---|
| `p a b` | `["p","a","b"]` |
| ` <tab>p   a<tab>b  ` (tabs and extra spaces) | `["p","a","b"]` |
| `p a\ b` | `["p","a b"]` |
| `p 'a b' "c d"` | `["p","a b","c d"]` |
| `p a'b'"c"d` | `["p","abcd"]` |
| `p ''` | `["p",""]` |
| `p "" ''` | `["p","",""]` |
| `p a''` | `["p","a"]` |
| `p 'it'\''s'` | `["p","it's"]` |
| `p "a\"b"` | `["p","a\"b"]`, the argument being the 3 bytes `a"b` |
| `p "a\nb"` | One argument of 4 bytes: `a`, `\`, `n`, `b` |
| `p 'a\nb'` | One argument of 4 bytes: `a`, `\`, `n`, `b` |
| `p a\nb` | `["p","anb"]` |
| `p "a\\b"` | One argument of 3 bytes: `a`, `\`, `b` |
| `p '$HOME' \$HOME "\$HOME"` | `["p","$HOME","$HOME","$HOME"]` |
| `p {a,b} a#b a~ ]` | `["p","{a,b}","a#b","a~","]"]` |
| (empty line) or (only spaces) | Nothing runs; `$?` unchanged |
| `p "abc` | Syntax error, unterminated quote, status 2 |
| `p 'abc` | Syntax error, unterminated quote, status 2 |
| `p abc\` | Syntax error, trailing backslash, status 2 |
| `p a<0x01>b` (unquoted control byte) | Syntax error, status 2 |
| `p 'a<0x01>b'` | One argument of 3 bytes |
| `p a<0x00>b` | Error, NUL byte, status 2 |

### Variables and assignments

| Line | Result |
|---|---|
| `p "$HOME/x" $HOME/x ${HOME}x` | `["p","/home/x","/home/x","/homex"]` |
| `p $V` | `["p","a b"]` (POSIX would give two arguments) |
| `p $E` | `["p",""]` (POSIX would give none) |
| `p "$E"` | `["p",""]` |
| `p $P` | `["p","*.txt"]`, not globbed |
| `p $UNSET` | Error, unset variable `UNSET`, status 2 |
| `p $HOMEx` | Error, unset variable `HOMEx`, status 2 |
| `p $?` after a command line with status 3 | `["p","3"]` |
| `p $1`, `p $$`, `p $`, `p $(x)`, `` p `x` ``, `` p "`x`" ``, `p ${HOME:-x}` | Reserved syntax, status 2 |
| `X=1` | Sets `X` in the shell; status 0 |
| `X=1 Y=$HOME` | Sets both, in order; status 0 |
| `X=1 p` | `["p"]`; `p`'s environment has `X=1`; the shell's `X` is unchanged |
| `X=*.txt p` | `p`'s `X` is `*.txt`, not globbed |
| `p X=1` | `["p","X=1"]` |
| `'X=1' p` | Command `X=1` not found, status 127 |
| `1X=2 p` | Command `1X=2` not found, status 127 |
| `X=1 \| p` | Syntax error, status 2 |
| `X=1 Y=$X` with `X` unset before | Sets `X` and `Y` to `1`; status 0 |
| `X=1 Y=$X p` with `X` unset before | `["p"]`; `p`'s environment has `X=1` and `Y=1`; the shell's `X` stays unset |
| `X=1 p $X` with `X` unset before | Error, unset variable `X`, status 2; arguments do not see the stage's assignments |
| `X=new p $X` with `X=old` | `["p","old"]`; `p`'s environment has `X=new`; the shell's `X` stays `old` |
| `X=f p >$X` with `X` unset before | Error, unset variable `X`, status 2 |
| `X=1 Y=$UNSET` | Error, unset variable `UNSET`, status 2; `X` is not set |
| `PATH=/new p`, `p` only in `/new` | `p` runs with `PATH=/new`; the shell's `PATH` is unchanged |
| `PATH=/new p`, `p` only in the shell's `PATH` | Command `p` not found, status 127 |
| `X=1 p \| q` | Only `p`'s environment has `X=1` |
| `HOME=/x cd`, `X=1 unset Y` | Error, assignment before a built-in, status 2 |
| `'' a` | A command with an empty name is not found, status 127 |
| `$E a` | A command with an empty name is not found, status 127 |

### Globs

Fixture: the current directory `/w` holds the files `a.txt`, `b.txt`, `.hidden.txt`, `sp ace.txt` and `star*.txt`, and the directories `sub` (with files `c.txt` and `.d.txt`) and `dir2` (empty). The file `star*.txt` requires AD8 to allow `*` in names; drop the vectors that use it if it does not.

| Line | Result |
|---|---|
| `p *.txt` | `["p","a.txt","b.txt","sp ace.txt","star*.txt"]` |
| `p *` | `["p","a.txt","b.txt","dir2","sp ace.txt","star*.txt","sub"]` |
| `p ?.txt` | `["p","a.txt","b.txt"]` |
| `p .*` | `["p",".hidden.txt"]` (never `.` or `..`) |
| `p .h*` | `["p",".hidden.txt"]` |
| `p '.'*` | `["p",".hidden.txt"]` (a quoted leading `.` is still literal) |
| `p sub/*` | `["p","sub/c.txt"]` |
| `p sub/.*` | `["p","sub/.d.txt"]` |
| `p */*.txt` | `["p","sub/c.txt"]` |
| `p */` | `["p","dir2/","sub/"]` |
| `p ./a*` | `["p","./a.txt"]` |
| `p /w/?.txt` | `["p","/w/a.txt","/w/b.txt"]` |
| `p ../w/b*` | `["p","../w/b.txt"]` |
| `p "sp "*` | `["p","sp ace.txt"]` |
| `p star\*.txt` | `["p","star*.txt"]`, literal |
| `p 'star*'.txt` | `["p","star*.txt"]`, literal |
| `p "*.txt"` | `["p","*.txt"]`, literal, not checked for existence |
| `p "a*"*` | Only the second `*` is a glob; no name starts with `a*`, so error, unmatched pattern, status 2 |
| `p *.md` | Error, unmatched pattern `*.md`, status 2, nothing runs |
| `p dir2/*` | Error, unmatched pattern, status 2 |
| `p a.txt *.md` | Error, unmatched pattern, status 2; `a.txt` is never checked |
| `p missing.txt` | `["p","missing.txt"]` (not a pattern) |
| `p **` | Reserved syntax, status 2 |
| `p [ab].txt` | Reserved syntax, status 2 |
| `p '[ab].txt'` | `["p","[ab].txt"]` |

### Redirection and pipelines

| Line | Result |
|---|---|
| `p >f a` | `["p","a"]`, standard output to `f`, created or truncated |
| `p a > f` | Same |
| `p a2>f` | `["p","a2"]`, standard output to `f` |
| `p 2 >f` | `["p","2"]`, standard output to `f` |
| `p 2>f` | `["p"]`, standard error to `f` |
| `p >>f 2>>g` | Appends standard output to `f` and standard error to `g` |
| `p >f 2>&1` | Both streams to `f` |
| `p 2>&1 >f` | Standard error to the terminal, standard output to `f` |
| `p 2>&1 a` | `["p","a"]`; `a` stays an argument |
| `p >f 2>&1 a b` | `["p","a","b"]`, both streams to `f` |
| `p 2>&1>f` | Same as `p 2>&1 >f` |
| `p 2>&1x`, `p 2>&12` | Syntax error, status 2 |
| `p 2>&1 2>f` | Error, standard error redirected twice, status 2 |
| `p < a b` | `["p","b"]`, standard input from `a` |
| `p >2` | `["p"]`, standard output to the file `2` |
| `p > 2>f`, `p >2>&1`, `p > \| q`, `p 2>`, `p <` | Syntax error, missing target, status 2 |
| `p >''`, `p >$E` | Error, empty redirection target, status 2; no file is touched |
| `p >'2>&1'` | `["p"]`, standard output to the file named `2>&1` |
| `p '2>&1' 2\>f` | `["p","2>&1","2>f"]`, no redirection |
| `p <in.txt` | Standard input from `in.txt` |
| `p >*.txt` in the glob fixture | Error, ambiguous redirect, status 2; no file is touched |
| `p >*.md` in the glob fixture | Error, unmatched pattern, status 2 |
| `p <missing` | Diagnostic naming `missing`, status 1, `p` not started |
| `p >sub` (a directory) | Diagnostic, status 1 |
| `p >a <missing` | Status 1; `a` exists and is empty afterwards |
| `p >` | Syntax error, status 2 |
| `>f` | Syntax error, missing command, status 2 |
| `p >f >g` | Error, standard output redirected twice, status 2 |
| `p 1>f`, `p 0<f`, `p 3>f` | Reserved syntax, status 2 |
| `p >&2`, `p <<x`, `p <>f`, `p >\|f` | Reserved syntax, status 2 |
| `cat notes.txt \| grep error \| sort \| uniq` | Four stages: `[cat, notes.txt]`, `[grep, error]`, `[sort]`, `[uniq]` |
| `p \| q <f` | Error, standard input of a later stage redirected, status 2 |
| `p >f \| q` | Error, standard output of an earlier stage redirected, status 2 |
| `p 2>&1 \| q` | Allowed; `p`'s standard error goes into the pipe |
| `p \|`, `\| p`, `p \| \| q`, `p \|\| q` | Syntax error, status 2 |
| `p ; q`, `p & q`, `p && q`, `(p)` | Reserved syntax, status 2 |
| `cd /w \| p` | Error, built-in in a pipeline, status 2 |
| `p \| missingcmd` | Status 127; `p` is not started |

### Status, cancellation and limits

| Situation | Status |
|---|---|
| `p` exits with 0 / 7 / 300 / -1 | 0 / 7 / 125 / 125 (the last two with a diagnostic) |
| `p \| q`, `p` exits 1, `q` exits 0 | 0 |
| `p \| q`, `p` exits 0, `q` exits 4 | 4 |
| `p \| q`, `p` faults | `q` runs; diagnostic for `p`; the status is `q`'s |
| `p` faults | 131 |
| Loader rejects `p` | 126, with a `shell: ` diagnostic naming `p` and the reason |
| `p 2>e \| q`, loader rejects `p` (first stage) | 126; `q` never starts; `e` exists, created by phase 7, and is empty |
| `p \| q \| r`, `p` exits 0, loader rejects `q` | 126; `p`'s collected output is discarded; `r` never starts |
| `p \| q \| r`, `p` exits 5, service out of resources for `q` | 126; diagnostic names stage 2 and the reason; `r` never starts |
| `p \| q >f`, `p` exits 0, loader rejects `q` | 126; `f` was created or truncated in phase 7 and stays empty |
| `p \| q`, `q` deleted after phase 6, `p` exits 0 | 127 at launch of `q`; `p`'s output is discarded |
| `p \| q`, streaming mode, `p` started and `q` rejected | 126 after `p` is cancelled and has ended |
| `cd /missing`, `cd a.txt` | 1, directory unchanged |
| `cd a b` | 2 |
| `cd` with `HOME` unset | 1 |
| Cancel while `p` runs and cooperates | 130, within the bound of "Cancellation" |
| Cancel while `p` ignores cancellation | 130, after the grace period and forced termination |
| Cancel during stage 2 of `p \| q \| r` | 130; `r` never starts; `p`'s collected output is discarded |
| Cancel during `p >f` after `p` wrote data | 130; `f` keeps the data written |
| Line of 4096 bytes / 4097 bytes | Parsed / error, status 2 |
| 9 stages | Error, status 2 |
| A command with 256 / 257 arguments after expansion | Runs / error, status 2 |
| A glob with 1025 matches | Error, status 2 |
| An argument of 4097 bytes | Error, status 2 |
| `p \| q` where `p` writes 1 MiB / 1 MiB + 1 byte (sequential mode) | `q` receives it all / 132, `q` never starts |
| A 129th variable assignment | Error, status 2, variable not set |

## Required services

The shell needs the following from AD7 (issue #41, process streams and files) and AD8 (issue #43, persistence and installs). They are stated as behaviour; the interfaces are for those tasks to define. Section "Version 1" says how the implementation meets each of them with the calls of AD6 to AD8 and calls 22 to 24.

From #41:

1. **Launch** an executable with an argument list of byte strings, an environment of name and value pairs, a current directory, and three stream endpoints, within the limits above. Report distinctly, with a reason the shell can print: not found (status 127), rejected by the loader (126), and out of resources (126). A refused launch leaves no process behind and takes no ownership of the endpoints passed to it, so the shell closes them as in "Launch failures".
2. **Stream endpoints** of four kinds: a file opened for reading, for writing with create and truncate, or for appending with create; the terminal; a shell-owned buffer of bounded size (sequential pipelines); later, a pipe between two processes with the backpressure and end-of-file rules of "Later: streaming pipelines". A write that would exceed a bounded buffer fails with a distinct error and does not block.
3. **Termination report** that distinguishes a normal exit with its value from a fault, a cancellation and forced termination.
4. **Cancellation** of a process: a request the program can observe, then forced termination after a grace period without its cooperation, then a completion report. All of a process's handles are closed and its memory is released however it ended.
5. **Waiting** for a process without busy polling, while still receiving the terminal's interrupt and the agent's cancel request.
6. **File operations** for redirection, globs and `cd`: the opens of item 2 with distinct errors for not found, is a directory, permission and no space; reading a directory's entry names as byte strings with each entry's kind (directory or not); checking that a path exists and is a directory.
7. **Terminal interrupt** delivered to the shell while a foreground command runs, and end of input on the terminal delivered as end of file to the reading command.

From #43:

1. **File name rules**: allowed bytes (in particular `*`, `?`, space, and bytes above 0x7F), maximum name and path lengths, and whether names compare case sensitively. Globs compare bytes case sensitively; a case-insensitive file system would need a decision here.
2. **Hidden files**: whether the file system has its own hidden attribute. This contract uses the leading-`.` name convention only.
3. **Locations**: where installed commands live, so that the session can set `PATH`; the initial `HOME` and current directory; how the session supplies the initial variables.
4. **Links**: whether symbolic links or other aliases exist, which decides whether lexical `..` handling in `cd` is correct.
5. **Consistency and durability**: what a directory read returns while entries change; whether create-and-truncate is atomic; when data written through a redirection is durable across reboot (the flush semantics of AD8).
6. **File identity**: a way to tell whether two paths name the same file, needed only for the deferred same-file check.

## Open questions

- Two redirections of one command to the same file (`p >f 2>f`) are two write handles on one name; the last to close wins (AD7), so one stream's output is lost.
- Same-file redirection (`sort f > f`) loses data as in POSIX. A check needs item 6 of #43; it is deferred, not promised.
- A case-insensitive file system (#43 item 1) would change glob matching and sorting; this contract assumes case-sensitive names.
- The proposed limits, the 500-millisecond grace period and the 2-second cancellation bound are to be confirmed or changed with measurements once the services exist.
- The terminal's interrupt key in the modern profile is chosen with AD12; `<CTRL-ALT-C>` remains the compatibility profile's key.

## Version 1

The implementation of #44 (decision I66) meets the contract with the services of AD6 to AD8, narrowed as follows.

| Subject | Version 1 |
|---|---|
| Commands | A name resolves to an installed application of AD8 (`C:/Modern/Apps/<name>/`), checked in phase 6 with `app_launch`'s `LAUNCH_CHECK` flag; a missing one is 127. `PATH` is an ordinary variable and is not searched, and a name containing `/` is not found (127): the file service holds no executables. Other refusals (a manifest that no longer matches its image) show at launch |
| Paths | `/` maps to `C:/Modern/Files/`. `cd`, globs and redirections use [AD7 paths](AD7-Services.md) after the shell resolves absolute and relative components. The current directory can be a project or any directory beneath it. |
| Globs | Directory reads use call 23, `dir_list`, which lists the file service's directory or any directory beneath it, kind and name, only names the service admits, at most 4,096 of each kind read from disk. Only listed entries count against the caller's buffer, so one that exactly holds them succeeds beside entries that are not listed and one byte less returns `E_LIMIT`; the shell reads at most 64 KiB of a listing and reports a longer one. A path that maps to no directory matches nothing |
| Launch | Call 22, `app_launch`, starts the application named by the first argument with the arguments, the current directory and the environment in the child's start block (AD6), so together they must fit its 4,040 bytes: a line past that is status 2 before anything runs. Any process may call it; the 32-process and 16 MiB bounds apply. A launched process ends with its launcher: when the launcher ends by any route, the kernel cancels what it launched, recursively, before closing its handles, since those were the only ones that could. A name the service refuses is `E_NOENT`, so the shell reports it as not found (127) in phase 6, before any redirection is opened. A refusal for memory or handles is 126, as is one by the loader; a launch that finds no application is 127 |
| Streams | The shell relays every stream. A stage's standard input, output and error are its channels to the shell (AD7, `SPAWN_STDERR`); the shell sends it the file's or the previous stage's bytes, and writes its output and error messages to its own streams (the terminal), a redirection's file or the pipe buffer. A file opened by `>` or `2>` is written when the command line ends, as one replacement (AD7), at most 64 KiB; more output is dropped with a `shell: ` diagnostic. `>>` reads the file first and writes it back before the new output, since the service has no append. `<` reads the whole file, at most 64 KiB |
| Terminal | The shell's standard input carries one command line per message, without or with one final newline. Before reading each line it sends the two messages below (GUI48, I121). While a stage reads the terminal, every message is that stage's input; a message of the single byte 4 ends that input, and the single byte 3 cancels the command line in any stage. Messages that arrive while a stage reads a file or a pipe wait as the next command lines. The shell holds at most 64 KiB of terminal input for a stage and 16 waiting lines; past either it stops reading its input, so the session's channel holds the rest, and a cancel sent then is read once there is room. While it reads, its input is watched before the stage's output, so a cancel is not delayed by an output flood. The shell exits with `$?` when its standard input ends |
| Waiting | Call 24, `handle_wait`, blocks until one of up to 8 handles is ready: the stage's output and error, its process, the shell's input and, while bytes wait to be sent, the stage's input. Nothing polls |
| Cancellation | `process_cancel` (AD6) ends the stage at once, so the grace period of "Cancellation" is not used; the status is 130 and no further stage starts. A request is read while a stage runs; one sent during phases 1 to 7 cancels the first stage as it starts |
| Built-ins | `cd` checks the target with `dir_list`. The [GUI50 vectors](AD10-Text-Contract.md#terminal-built-ins-gui50) define output, process visibility and failure statuses. |
| Pipelines | Sequential only (I69, #45). A stage's output to the next stage is held in one buffer of at most 1 MiB (`PIPE_MAX`); the chunk that would pass it is not kept, the stage is cancelled, no later stage starts, and the status is 132 with the diagnostic `shell: <name> (stage <k>): output exceeds the 1 MiB pipe buffer`. A stage that writes for ever therefore ends with 132 too. Every other stream the shell holds is bounded as well: a `<` file and a `>` or `2>` file at 64 KiB, waiting terminal input at 64 KiB and 16 lines. Between a stage and the shell, the AD6 channels give backpressure: a stage writing to a full channel (16 messages) blocks until the shell reads, and a cancel ends a blocked stage and closes its channels (AD6 S8 and S9) |
| Not implemented | Streaming pipes and therefore unbounded pipelines (I69), the same-file check, a `PATH` search, and the reference pipeline, whose text commands are #47's. The file commands of AD10 are [AD10-Files-Contract.md](AD10-Files-Contract.md) |

Call 22 is `app_launch(req, len, out, flags)`: `req` holds `argc` as a `u32`, then the arguments, the current directory and the `NAME=value` environment entries, each ending in NUL (`klib::sys::launch` checks it, and that every entry after the current directory holds `=`, so an argument with an embedded NUL cannot move the current directory; `E_INVAL` otherwise); `out` and `flags` are those of `app_spawn` (AD8), and `LAUNCH_CHECK` (2) only checks that the application is installed. The start block's argument area holds the same bytes after the `argc` arguments, which a process started otherwise lacks; the SDK reads them with `cwd()` and `env()`. Call 23 is `dir_list(name, len, buf, cap)`: the entries of the file service's directory (`len` 0) or of any directory beneath it, each a kind byte (`d` or `f`), the name and a NUL; `E_NOENT` without the directory, `E_LIMIT` when they pass `cap`. Entries whose full paths fail the AD7 rules are omitted. Call 24 is `handle_wait(ptr, n, flags)`: `n` handles from 1 to 8 at `ptr`, the index of the first ready one (since #51 a third argument of exactly `WAIT_POLL` returns `n` at once when none is ready, which the shell does not use); a channel's receive end is ready with a message or without a sender, a send end with room or without a receiver, a process when it has ended, and since #362 a window when an event is queued (GUI11, I104). The rows of the syscall table in [AD6-Process-Contract.md](AD6-Process-Contract.md) carry them.

### Command completion (GUI48, I121)

On startup and after every command line, including a blank line, an error or a cancellation, the shell sends two messages on standard output in order.

1. A nine-byte control message holds a zero byte followed by a little-endian `u64`. Zero means startup. The maximum value is reserved for `clear` (GUI50). Every other count includes one command line and every message accepted as that command's terminal input. It excludes cancel and end-of-input bytes and lines queued for later commands.
2. The prompt is one display message with the shell's current directory followed by ` $ `. It reads `/ $ ` at startup in the terminal and `/t $ ` after `cd t`. A client can display or skip this message without inspecting its text.

A client launching exactly `shell --term-stderr-v1` or `shell --term-status-v2` with a separate stderr requests ordered stderr completion. The shell acknowledges with one message of nine zero bytes on stderr before its startup announcement and repeats that marker before each stdout completion. A plain launch leaves stderr free of completion traffic, even when its reader closes or never drains it. This private marker follows the command’s last diagnostic and precedes all stderr from the next command, even with `2>` or `2>&1`. It never enters a redirected file or pipe. The receiver can observe either stream first. Only the stdout count retires input and identifies the next prompt. The terminal finishes each stream’s colour parser on that stream’s own marker. The scripted readers use the plain launch.

Only a whole message of that size and prefix carries a control. The shell sends the reserved `clear` marker first to its standard error, then to its standard output, even with command redirection. Neither marker retires a line. The negotiated stderr completion (if requested), stdout completion and prompt follow. A failed stderr send gives status 1 without sending the stdout marker. A failed second send closes stdout and ends the session with status 1. The shared and AD10 file fixture readers skip both markers and wait for the ordinary completion and prompt before sending the next command. When relaying a stage to either stream the shell splits control lookalikes after their first byte. This preserves all bytes, even through `2>&1`. Files and pipe buffers carry ordinary data. The kernel's existing channel calls preserve message boundaries. The AD9 supervisor checks that an eight-byte receive returns `E_LIMIT` and leaves the startup message queued, and that receiving on the process handle returns `E_BADHANDLE`.

If any completion or prompt send fails, the shell exits with its last status before taking another line, including one already queued. The AD9 supervisor closes the output reader while `spin` reads a file, queues `status 7` and cancels `spin`. The shell must exit with 130. The host test also injects a failure at each of the three sends.

### Terminal results (GUI60)

An exact launch of `shell --term-status-v2` requests the same stderr markers as v1 when stderr is present. The startup, clear and prompt messages are unchanged. For command completion the shell keeps the protected nine-byte stdout envelope and encodes the following little-endian word.

| Bits | Value |
|---|---|
| 0 through 31 | The same consumed line count |
| 32 through 47 | Elapsed RTC seconds from command dispatch through completion, capped at 65534. The value 65535 means unavailable or the clock went backwards. |
| 48 through 55 | The shell's exit status including 130 for cancellation |
| 56 through 63 | The tag 0x80 |

Counts above the 32-bit range retain the ordinary count format. Only the count retires input. The result adds no channel writes. Plain and v1 launches receive the original counts. Older shells ignore the new argument and send ordinary counts, which Term accepts without claiming a status. Their stderr stays literal.

### Evidence

`test_ad9_shell.py` installs a fixture command image under the names `args`, `warn`, `env`, `cat`, `status`, `spin`, `fault`, `launch`, `flood` and `count`, and an image too large to start as `big`; makes the project `w` with `a.txt` and `b.txt`; checks the refusals of calls 22 to 24 (unmapped buffers, names the service refuses, a missing application or project, a bad flag, a short buffer, too few or too many handles, a forged and a file handle); and types 62 lines into the shell, a line per prompt, comparing everything the shell writes with its expectations. The lines cover words, quotes and escapes; variables, `$?`, assignments before a command and alone, and `unset`; `cd`; globs with `*`, `?`, quoted and escaped stars, `*/`, `..`, absolute patterns and an unmatched pattern; reserved syntax; `<`, `>`, `>>`, `2>`, `>f 2>&1` and `2>&1 >f`; a missing input file; a three-stage pipeline and standard error into a pipe; exit values 7 and 300; a fault (131); a command not found in stage 2 (127, the first stage not started); a command name the service refuses, whose redirection file is left untouched (127); a launch refused for lack of memory (126); a built-in in a pipeline; a command that launches `spin` and exits, after which the kernel cancels `spin`; terminal input ended with byte 4; a spinning command cancelled with byte 3 (130); blank lines. Since #45 they also cover the pipe buffer's bound: `flood 1048576 | count` passes exactly 1 MiB (`count` writes `1048576`); `flood 1048577 | count` and the endless `flood | count | args` end with 132 and the buffer diagnostic naming stage 1, and no later stage writes anything; and `args x | spin | args`, cancelled while stage 2 runs, gives 130 without starting stage 3. The kernel's counts are equal at the start and the end of the boot, with no file, handle, channel or queued byte left.

Evidence for #45: `py -I tools/scripts/test_ad9_shell.py` under `-accel whpx -cpu host` passed on 2026-12-10 (run `20261210-122315-16232-0`, and `20261210-122813-1416-0` after rebasing onto main `f988b2a`) with the 62 lines; the counts were `files 0 handles 0 channels 0 queued 0` at the start and the end, with equal free frames.

The compatibility profile keeps the HolyC REPL: nothing of this runs there, and `test_kernel.py` boots it unchanged.
