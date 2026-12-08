# AD10 text commands: independent behavior proposal

Status: preparation only for [issue #47](https://github.com/AMisljenovic/templeos-rs/issues/47).
This document proposes observable behavior and finite acceptance vectors for
`cat`, `grep`, `head`, `tail`, `wc`, `sort`, `uniq`, and `diff`. None of these
modern utilities or vectors is implemented or guest-validated by this change.
The current [desktop plan](Agent-Desktop-Plan.md), AD10 and the phase 10 exit
condition, require literal search, ordinary pipe text, and eventually
`cat notes.txt | grep error | sort | uniq`. Full GNU compatibility and regular
expressions are not promised. No external standard conformance is claimed.

All rules below, except the explicitly identified source observations, are
proposed modern-profile project policy. They leave the HolyC compatibility
profile unchanged. They need acceptance and reconciliation with merged
prerequisites before implementation; they do not amend the shared roadmap.
This proposal is reconciled with the merged [Shell contract](AD9-Shell-Contract.md),
[Pipes preparation](AD9-Pipes-Prototype.md), and [Files contract](AD10-Files-Contract.md)
on main at `e76282a18db62e79642e67fe6e2b01e433106e0a`
([Files PR #107](https://github.com/AMisljenovic/templeos-rs/pull/107)).
The current text preparation is [PR #106](https://github.com/AMisljenovic/templeos-rs/pull/106),
branch `backlog/ad10-text-prep-1`; its published head and validation are recorded
in the PR body so this file need not embed its own commit hash.

## Evidence and reuse boundaries

The original source was inspected read-only at
`C:/Projects/TempleOS/extracted/TempleOS`. Original citations below are paths
inside that directory, with one-based source lines. These are static source
observations, not results from a reference boot.

| Original source | Confirmed source observation | Consequence for this proposal |
| --- | --- | --- |
| `Adam/DolDoc/DocFile.HC:300`, `:325` (`DocType`, `Type`) | Reads a document for text masks, also handles graphics, and by default adds a trailing newline after successful output. | Useful display equivalent, but modern `cat` must copy bytes without document interpretation or added newlines. |
| `Adam/Opt/Utils/Find.HC:26`, `:145` (`FindFile`, `Find`) | Searches with `StrFind`; `+r` and `+i` are documented recursion and ignore-case flags. Default flags include both. Search output uses file links and `doc_e->y+1`; the return counts occurrences, with first-on-line output suppression. The source explicitly excludes regex. | Reuse literal-search reasoning and one-based numbering; modern `grep` instead defaults to case-sensitive, nonrecursive matching, emits each selected line once, and returns a status rather than an occurrence count. |
| `Adam/Opt/Utils/StrUtils.HC:3`, `:8` (`DEPtrCompare`, `Sort`) | Compares document tags using `StrCmp`, collects text entries, sorts with `QSort`, writes a document, and offers optional uniqueness. Its comment says it removes blank lines. | Modern `sort` keeps blank records and duplicates; `uniq` is a separate adjacent-record filter. No input file is rewritten. |
| `Adam/Opt/Utils/StrUtils.HC:72`, `:103` (`DocWordsFile`, `Words`) | Extracts words using a caller-supplied character bitmap and emits words from document tags. | Related evidence, not a `wc` byte/word/line counting contract. |
| `Adam/Opt/Utils/Diff.HC:237` (`Diff`) | Reads two documents, computes differences, can merge and write the destination, and separately reports differing binary data. | Do not expose interactive merge or writes through the initial modern `diff`. |
| `Kernel/BlkDev/DskFile.HC:1` (`FileRead`) | Reads a whole file; tries alternate `.Z` names and parent directories, and expands compressed content. | Not a bounded stream reader or an exact-path modern file lookup. |
| `Kernel/StrA.HC:85`, `:109`, `:116` (`_STRCMP`, `TO_UPPER`, `_STRICMP`) | String comparison uses bytes; case conversion only changes ASCII `a` through `z`. | Supports a small ASCII case policy; does not establish UTF-8, Unicode folding, or modern collation. |

A source search for public `Head`, `Tail`, `Uniq`, `Wc`, `Grep`, and `Cat`
definitions in the original `.HC` tree found no such definitions. This is a
bounded search observation, not proof that no equivalent functionality exists.
`Words`, `Type`, `Find`, `Sort`, and `Diff` are the inspected nearby equivalents.

Current Rust evidence was read at repository revision
`14d1ea5018385c1c1397cd5c5d45005ce154b624`:

| Existing service | Reuse evidence and limitation |
| --- | --- |
| [kernel/src/api/dsk.rs](../kernel/src/api/dsk.rs), `FilesFind:322`, `FileRead:337`, `FileWrite:354` | Compatibility wrappers expose discovery and whole-file I/O; missing-file output is emitted by `FileRead`. A modern utility needs separately routed stderr and structured failure information. Do not silently adopt `.Z` fallback, parent lookup, or these wrappers as its filesystem API. |
| [kernel/src/ramdisk.rs](../kernel/src/ramdisk.rs), `init:45`, `read:81` | Mounts an in-memory RedSea drive; `read` copies a complete file into a vector. Useful existing storage evidence, not durable modern project storage or bounded streaming. |
| [klib/src/str.rs](../klib/src/str.rs), `str_cmp:79`, `str_icmp:84`, `str_match:107` | Slice comparison, ASCII case handling, and literal matching are reusable concepts. `str_icmp` allocates folded copies, so reuse is conditional on resource checks; these functions alone do not validate UTF-8. |
| [klib/src/qsort.rs](../klib/src/qsort.rs), `qsort:84` | Existing fixed-width comparator sort is a candidate, subject to bounded work, scratch space, and cancellation requirements. It does not settle a line sorter or interruptible comparison API. |
| [holyc/src/run.rs](../holyc/src/run.rs), `Host:13`; [holyc/src/svc.rs](../holyc/src/svc.rs), `Svc:12`, `stream_print:537`, `print:718` | Compiler host callbacks and `#exe` text buffers serve HolyC compilation. The name `StreamPrint` does not mean a process pipe. Do not expand this compiler interface into a modern task ABI. |

## Shared observable rules

### Arguments and inputs

Examples below use an already-delivered argument vector; a quoted table cell is
one argument even when it contains spaces. This is not a shell grammar proposal.
Utilities receive literal paths and never expand globs themselves. Path lookup,
current directory, capabilities, and links are filesystem-service obligations.
No command changes a file or directory. Redirecting stdout is the shell's work.

Use the Files contract's AD10 option vocabulary: short options may be bundled,
so `grep -in` and `grep -i -n` are equivalent. Options precede operands and `--`
ends options; no abbreviations, long options, or implicit option reordering.
A value-taking `-n` consumes the next argument, not an attached bundle suffix.
An unknown option or wrong operand count fails
before opening inputs or writing stdout. A dash-prefixed path uses `--`.
An operand exactly `-` means stdin where permitted below, and cannot designate
a literal file named `-` in this subset. An omitted input means stdin, except
for recursive `grep` and `diff`. No filename extension filtering or automatic
decompression applies. Explicit file operands must be regular files; directories
and symbolic links fail rather than being followed. This conservative link policy requires
service support to reject traversal through a link in any path component.
Paths, lexical resolution, allowed name bytes, and the 4096-byte resolved-path
limit follow the Files contract. Names are byte strings, not necessarily UTF-8;
content's UTF-8 policy below does not restrict names. Symbolic-link behavior
remains conditional on the #43 link decision; no link service is invented here.

### Bytes, records, and output

Text mode accepts strictly valid UTF-8, rejects NUL anywhere, and never inserts
replacement characters. A leading UTF-8 BOM is ordinary U+FEFF data, not stripped.
All other valid scalars, including control characters, are retained as data;
there is no DolDoc, colour, hyperlink, or terminal escape interpretation by the
utility. A terminal renderer must treat untrusted output safely itself.

Only byte `0A` (LF) separates records. The separator is not part of the record
payload. CR is retained: CRLF is a payload ending in CR followed by LF, not a
normalized newline. Empty input has zero records; LF alone has one empty record;
`a` and `a` followed by LF each have one record, with different termination.
A nonempty suffix after the last LF is the final unterminated record. No phantom
empty record is created after a final LF. A UTF-8 sequence split across reads
must be decoded incrementally; an incomplete sequence at consumed EOF fails.

`cat` and exactly `wc -c` are byte modes: arbitrary bytes, including NUL and
malformed UTF-8, are accepted, without text record or line-size limits. All other
forms use text mode, even `wc -l`. No heuristic binary detection, binary-match
message, encoding guessing, locale collation, Unicode normalization, or full
Unicode case folding is included. These choices make results independent of
host locale and permit safe transport through `cat` without pretending binary
content is searchable text.

`head`, `tail`, `grep`, and `uniq` retain the original selected record bytes and
its LF if present. `sort` deliberately emits one LF after every sorted payload,
including a formerly unterminated last record: moving that record between others
must not concatenate payloads. `uniq` compares payloads without their LF and
keeps the first record of each adjacent run. Sorting and equality use unsigned
UTF-8 bytes, with a shorter equal prefix ordered first. Blank payloads sort first.

Text filters validate a complete record before emitting it. Earlier complete
records can remain visible if a later record fails. Validation is required only
for consumed input: `head` may stop early as specified below. This is not an
atomic whole-file binary rejection promise. `tail`, `wc`, `sort`, and `diff`
defer all stdout until their required inputs have reached successful EOF.
This command-specific delay is necessary for last-record selection, final counts,
reordering, and validated comparison; it is not whole-tree/output collection.
`wc` keeps counters, `tail` a bounded suffix, and only `sort`/`diff` bounded input.

### Status, diagnostics, and partial output

Use the Files contract's own exits: 0 for success, 1 for operand/entry failures,
and 2 only for usage errors before input I/O. On an operand/entry failure, emit
one diagnostic, skip that failed input or subtree, and continue remaining
operands/siblings. Any failure makes the final own exit 1, even if other inputs
matched. Grep also exits 1 without a diagnostic when no record matched across
all successful inputs; otherwise it exits 0 if there were no failures. Diff's
unequal result likewise uses 1 without a diagnostic. These overlaps are deliberate
minimal command-specific results; stderr distinguishes inequality/no-match from
failure. Diff validates LEFT then RIGHT, continuing to check RIGHT if LEFT fails,
and prints no comparison result unless both succeeded.

Diagnostics follow `<command>: <displayed-path>: <class>[: <detail>]\n`, with
Files name escaping and no optional detail unless explicitly specified here.
Use `-` as displayed path for stdin, stdout failures, or command-wide usage.
Keep shared classes `not-found`, `not-a-directory`, `is-a-directory`,
`invalid-name`, `name-too-long`, `too-deep`, `permission-denied`, `no-space`,
`io-error`, and `cancelled` with their Files meanings. Content rejection is
`io-error: invalid-text`; exceeding a utility resource bound is
`io-error: resource-limit`; refused explicit symbolic links use
`permission-denied: symbolic-link`; unsupported special file types use
`io-error: unsupported-type`. Read/write failures use `io-error: read` or
`io-error: write`. These details refine shared classes, not a new error vocabulary.
Files leaves usage-line spelling unspecified; this text subset proposes exactly
`<command>: -: usage\n` for usage errors, not a filesystem error class.
Successful runs, grep no-match, and diff inequality have empty stderr.

Failures do not retract output already accepted by stdout. No success footer,
fake EOF marker, or added LF may conceal truncation. Text/resource rejection
occurs before writing the offending record; raw `cat` can leave any byte prefix.
A failed or short write can leave a prefix even within a UTF-8 character or LF;
resume short successful writes, but stop on terminal stdout failure with
`io-error: write`, own exit 1. A nonempty write request that makes zero progress
is also `io-error: write`, not a retry
loop. No write result or handle representation is prescribed here.
An unusable stdout or stderr stops the invocation because further reporting or
continuation cannot progress; already accepted output stays. This is a shared
endpoint failure, not an ordinary operand failure. Resource/input/text failures
stop only the affected input; free its state and continue remaining operands.
Cancellation discards unsent buffers, stops discovery, closes acquired resources,
and emits `cancelled` for the input in progress if stderr is writable. It ends
through the process service's cancellation termination report, not a normal exit
130; the own exit value is unused. The Shell contract maps normal exit 130 to
125, so that cannot represent cancellation. Only actual cancellation is
SHELL-OBSERVED 130. Cancellation stops all remaining work, overriding ordinary
operand continuation. The service must distinguish partial output and termination
kind from successful EOF.

The merged Shell contract already chooses last-stage aggregate status and no
`pipefail`; it records every stage's own result and termination kind. Nonzero
ordinary exits/faults permit following stages to consume partial output. Shell
cancellation, launch refusal, and sequential-buffer overflow override that ordinary
aggregate as 130, 126/127, and 132 respectively. The Pipes preparation models
these policies, not a completed guest stream service.

## Minimal commands

| Delivered argument shape (command name omitted) | Proposed behavior |
| --- | --- |
| `cat [FILE ...]` | Copy inputs in operand order exactly, with no headers or separators. No operands means stdin; `-` is allowed at most once. Earlier files' bytes survive a later failure. |
| `grep [-r] [-i] [-n] PATTERN [FILE ...]` | Literal substring search, case-sensitive by default. `-i` folds ASCII A–Z to a–z in pattern and candidate only; emit original text. `-n` prefixes a decimal one-based line number and `:` with no padding, reset per input. Select each matching record once, even with repeated matches. Empty pattern selects every existing record, including an empty one; empty input still selects nothing. Pattern must satisfy text mode and contain no LF. |
| nonrecursive `grep` | Zero file operands means stdin; explicit `-` is allowed once. One file or stdin has no filename prefix. Two or more operands prefix every selected record with the displayed operand and `:`, before the optional line number. Operands are processed in given order. |
| recursive `grep -r` | Requires one or more directory or regular-file operands, with no stdin `-`. No default working-directory walk. Walk depth-first; sort each directory's entries by unsigned raw name bytes, including hidden names, excluding synthetic `.` and `..`. Process roots in operand order. Prefix every selected line with its displayed path and `:`, even for a single file root. Never follow symbolic links: skip discovered links silently, including dangling links; explicit link operands fail but remaining roots continue. Overlapping roots deliberately repeat results. |
| `head [-n N] [FILE]` | Emit first N records, default 10, retaining final termination. Stop at N records or EOF, whichever comes first. No further reads or validation after that point; read-ahead bytes are not inspected. |
| `tail [-n N] [FILE]` | Consume and validate through EOF, then emit last N records in original order, default 10. No follow mode. |
| `head -n 0`, `tail -n 0` | Validate arguments and open/check the named input, but do not read it; return empty stdout and success. Missing files still fail. For stdin, do not read or close the caller's endpoint except through normal invocation teardown. |
| `wc [-l OR -w OR -c] [FILE]` | With no flag emit `L W C\n`; with one flag emit only that decimal value and LF. No filename suffix, alignment, or totals. L counts LF bytes, not records. W counts maximal runs separated by ASCII whitespace bytes `09 0A 0B 0C 0D 20`; non-ASCII whitespace is ordinary word content. C counts raw input bytes. Multiple count flags are outside this subset. |
| `sort [FILE]` | Read all input within the sorting bounds, sort payloads in unsigned byte order, retain duplicates and blank records, and emit each payload with LF. Equal keys have indistinguishable output; no stability promise is needed. No keys, numeric/reverse sort, or temporary-file spill. |
| `uniq [FILE]` | Suppress adjacent duplicate payloads only; emit the first record of each run unchanged. No global deduplication, count option, or sorting. |
| `diff LEFT RIGHT` | Exactly two regular-file operands, or stdin `-` on at most one side. Validate both as text within comparison bounds, then compare exact bytes including CR, BOM, and final LF. Equal: stdout empty/status 0. Unequal: stdout exactly `files differ\n`/status 1. No headers, hunks, patch format, merge, or writes. This initial brief comparison supplies an equality check without committing to an edit algorithm. |

N is a nonempty ASCII decimal integer from 0 through 4096 inclusive; leading
zeroes are allowed, signs and overflow are errors. Each option may occur once;
repetition is a usage error. `--` can precede operands in every shape. `--` does not
remove stdin's special `-` meaning. Grep patterns starting with `-` require `--`.
No option is added for capabilities outside these rows.
Invalid UTF-8, NUL, or LF in grep's pattern is a usage error before input I/O.
Rejecting `wc -lc` is a restriction on combined count selection, not a ban on
the AD10 bundled-option grammar: both flags parse, then this unsupported request
is rejected before reading. Single-flag bundles in grep are supported.

Grep path prefixes use exactly the Files display rule: preserve valid UTF-8 and
printable ASCII, double backslashes, and escape control bytes 00–1F, 7F and bytes
not forming valid UTF-8 as `\xhh` with lowercase hexadecimal. Do not add quotes.
Recursive child paths join the supplied root spelling and entry names with `/`,
without adding a second `/` when the root already ends with one. No canonical
absolute path substitution occurs. Sort entry names by raw unsigned bytes,
before escaping them. Invalid UTF-8 name bytes are escaped, not rejected.
Spaces do not split operands or prefixes. Device/socket/other special entries
found during recursion fail with `io-error: unsupported-type`; unreadable entries
fail with `permission-denied`; continue siblings in both cases.
A hard-linked regular file is processed once per discovered name, not once per
underlying identity; this does not permit symbolic-link traversal.
A disappearing entry or changing input produces the service's first reported
failure, or the bytes actually read if all reads succeed: no snapshot guarantee.

## Proposed finite limits and cancellation

These numbers are initial acceptance bounds, not measurements of a working
runtime. They favor a small, predictable first toolset over silent truncation.
Byte/count limits are inclusive; attempting the next byte/record/entry refuses
the affected input with `io-error: resource-limit`, own exit 1. Depth follows the
Files contract's exclusive directory boundary below. Counters use checked
arithmetic; allocation refusal is a diagnostic, not a panic.

| Resource | Proposed bound and reason |
| --- | --- |
| Arguments | Adopt Shell's 256 arguments including command name, 4096 bytes per argument, 64 KiB total including one terminator byte per argument. The shell checks expanded results before launch (shell status 2); no lower utility count limit. A direct non-shell caller must supply the same limits; invalid invocation is usage/own exit 2. Arguments and paths are byte strings. |
| Input work | At most 64 MiB raw bytes and 1,048,576 text records per regular-file/stdin input, resetting for each new file, not across the whole tree. `cat` and `wc -c` have only the input byte bound. This bounds work on one input, not aggregate output; early `head` consumption can be smaller than file size. |
| Text payload | At most 65,536 bytes per record excluding LF, including any CR. Reject before emitting that record. UTF-8 byte length, not display columns, controls memory. |
| Stdout | No utility aggregate output cap. Stream to the caller; Shell's sequential intermediate-stage buffer limit is 1 MiB, shell-observed 132 on overflow, with no subsequent stages. Final-stage/standalone output has no such pipe-buffer cap. AD15/AD16 consumers own any additional capture limits. |
| Utility-owned live memory | At most 16 MiB per invocation including buffers, payloads, indexes, argument copies, sorting/comparison scratch, and traversal state; excludes runtime bookkeeping and separately bounded pipe storage. No hidden whole-file copies. Refuse the affected input/subtree if it cannot fit; release state and continue remaining roots. |
| `tail` | N at most 4096, with at most 8 MiB retained record bytes including LF, plus bounded metadata within the 16 MiB budget. Reject a new retained suffix exceeding this bound after evicting records outside N. |
| `sort` | At most 1 MiB raw input and 65,536 records, within payload/memory limits. This command necessarily retains input to reorder it; it is not an stdout cap. No spill storage until persistence and cleanup contracts exist. |
| `diff` | At most 1 MiB raw input and 65,536 records per side, within payload/memory limits. Both sides must validate before reporting inequality. |
| Recursive grep | Follow Files: root at depth 0; never read a directory at depth 256, emit one `too-deep` diagnostic and continue siblings/other roots, own exit 1. Resolve paths within 4096 bytes; `name-too-long` skips only that entry. No global tree-entry cap. Bound each directory listing to 4096 entries excluding synthetic `.`/`..` (including links), checked before visiting its sorted children; larger listings refuse that directory with `io-error: resource-limit`, then continue siblings. Traversal memory is bounded by depth and retained directory widths within 16 MiB. |

Check cancellation before each open/read/write and before changing from input
collection to output. Reading/scanning must also check at least every 16 KiB consumed and
between records/entries. Sorting and other CPU-only work must check at least
every 1024 comparisons or equivalent bounded work steps; comparisons of long
payloads also check every 16 KiB inspected. A recursion checkpoint precedes each
descent. Blocking reads, writes, and enumeration must be cancellable by runtime
services. Use Shell's proposed 500 ms grace period and prompt bound of 2 seconds
for cooperative cancellation, or grace plus 2 seconds for forced termination;
there is no separate 100 ms text-command deadline. These bounds still need guest
measurement; preemption, interruptible I/O and scheduling remain requirements on
#41/#45. No cooperative HolyC yield
is asserted to satisfy protected-process cancellation.

## Exact fixture notation

The tables are declarative test vectors, not implemented command tests. `b"..."`
denotes exact bytes: `\n` = 0A, `\r` = 0D, `\t` = 09, `\\` = 5C,
`\"` = 22, `\xHH` = one byte. Other characters inside a byte literal are ASCII.
`b""` is empty. `X * K` means K exact concatenated copies; `+` concatenates.
No newline is implied outside a literal. Argv arrays use ordinary quoted strings;
an empty quoted argument is delivered, not removed by a hypothetical shell.
All ordinary fixtures terminate at the listed EOF. Stderr is `b""` unless shown.
Unless labelled SHELL-OBSERVED, statuses are the command's own exit. Standalone
boundary tests use a draining sink, not the shell's intermediate pipe buffer.

| Fixture | Exact contents |
| --- | --- |
| `empty` | `b""` |
| `notes.txt` | `b"error z\nok\nerror a\nerror z\nERROR b\nerror a"` |
| `file with spaces.txt` | `b"a\n\nb\na"` |
| `crlf` | `b"x\r\nx\nx\r"` |
| `utf8` | `b"\xC3\xA9 A\n\xC3\x89 a\n"` (é and É) |
| `bad` | `b"ok\n\xFF\n"` |
| `nul` | `b"a\x00b\n"` |
| `truncated` | `b"\xC3"` |
| `bom` | `b"\xEF\xBB\xBFx\n"` |
| `order` | `b"b\n\nA\na\n\xC3\xA9\naa\n"` |
| `adjacent` | `b"a\na\nb\na"` |
| `count` | `b"a\tb\r\nc"` |

In each row below, the named fixture is stdin unless argv names an operand.
`missing` does not exist; `closed` and `unreadable` are service-error fixtures,
not real host permissions. Every command token is included in argv for clarity.

### Ordinary and text-policy vectors

| ID | Argv; input | Exact stdout | Status; stderr if nonempty |
| --- | --- | --- | --- |
| T01 | `["cat"]`; `empty` | `b""` | 0 |
| T02 | `["cat", "file with spaces.txt", "empty"]` | `b"a\n\nb\na"` | 0 |
| T03 | `["cat"]`; `bad` | `b"ok\n\xFF\n"` | 0 |
| T04 | `["cat", "empty", "missing"]` | `b""` | 1; `b"cat: missing: not-found\n"` |
| T05 | `["grep", "error"]`; `notes.txt` | `b"error z\nerror a\nerror z\nerror a"` | 0 |
| T06 | `["grep", "-n", "-i", "error"]`; `notes.txt` | `b"1:error z\n3:error a\n4:error z\n5:ERROR b\n6:error a"` | 0 |
| T07 | `["grep", "absent"]`; `notes.txt` | `b""` | 1 |
| T08 | `["grep", ""]`; `empty` | `b""` | 1 |
| T09 | `["grep", "-n", ""]`; `file with spaces.txt` | `b"1:a\n2:\n3:b\n4:a"` | 0 |
| T10 | `["grep", "."]`; `b"a.b\naxb\n"` | `b"a.b\n"` | 0 |
| T11 | `["grep", "-i", "A"]`; `utf8` | `b"\xC3\xA9 A\n\xC3\x89 a\n"` | 0 |
| T12 | `["grep", "-i", "é"]`; `utf8` | `b"\xC3\xA9 A\n"` | 0 |
| T13 | `["grep", "ok"]`; `bad` | `b"ok\n"` | 1; `b"grep: -: io-error: invalid-text\n"` |
| T14 | `["grep", "a"]`; `nul` | `b""` | 1; `b"grep: -: io-error: invalid-text\n"` |
| T15 | `["head", "-n", "1"]`; `bad` | `b"ok\n"` | 0 |
| T16 | `["head", "-n", "9"]`; `file with spaces.txt` | `b"a\n\nb\na"` | 0 |
| T17 | `["tail", "-n", "2"]`; `file with spaces.txt` | `b"b\na"` | 0 |
| T18 | `["head", "-n", "0"]`; `bad` | `b""` | 0 |
| T19 | `["tail", "-n", "0", "missing"]` | `b""` | 1; `b"tail: missing: not-found\n"` |
| T20 | `["wc"]`; `count` | `b"1 3 6\n"` | 0 |
| T21 | `["wc", "-l"]`; `b"last"` | `b"0\n"` | 0 |
| T22 | `["wc", "-c"]`; `nul` | `b"4\n"` | 0 |
| T23 | `["wc"]`; `empty` | `b"0 0 0\n"` | 0 |
| T24 | `["wc", "-w"]`; `b"a\xC2\xA0b"` | `b"1\n"` | 0 |
| T25 | `["sort"]`; `order` | `b"\nA\na\naa\nb\n\xC3\xA9\n"` | 0 |
| T26 | `["sort"]`; `crlf` | `b"x\nx\r\nx\r\n"` | 0 |
| T27 | `["sort"]`; `b"b\na"` | `b"a\nb\n"` | 0 |
| T28 | `["uniq"]`; `adjacent` | `b"a\nb\na"` | 0 |
| T29 | `["uniq"]`; `b"a\na"` | `b"a\n"` | 0 |
| T30 | `["diff", "empty", "empty"]` | `b""` | 0 |
| T31 | `["diff", "-", "empty"]`; `b"\n"` | `b"files differ\n"` | 1 |
| T32 | `["diff", "-", "bom"]`; `b"x\n"` | `b"files differ\n"` | 1 |
| T33 | `["diff", "-", "bad"]`; `b"different\n"` | `b""` | 1; `b"diff: bad: io-error: invalid-text\n"` |
| T34 | `["tail"]`; `truncated` | `b""` | 1; `b"tail: -: io-error: invalid-text\n"` |
| T35 | `["grep", "x"]`; `bom` | `b"\xEF\xBB\xBFx\n"` | 0 |
| T36 | `["grep", "-n", "a", "file with spaces.txt", "empty"]` | `b"file with spaces.txt:1:a\nfile with spaces.txt:4:a"` | 0 |
| T37 | `["diff", "-", "empty"]`; `empty` | `b""` | 0 |
| T38 | `["wc", "-c"]`; `utf8` | `b"10\n"` | 0 |
| T39 | `["wc", "-l"]`; `bad` | `b""` | 1; `b"wc: -: io-error: invalid-text\n"` |
| T40 | `["grep", "x"]`; `b"xx\nx"` | `b"xx\nx"` | 0 |
| T41 | `["sort"]`; `bad` | `b""` | 1; `b"sort: -: io-error: invalid-text\n"` |
| T42 | `["uniq"]`; `bad` | `b"ok\n"` | 1; `b"uniq: -: io-error: invalid-text\n"` |
| T43 | `["grep", "é"]`; input supplied in two reads `b"\xC3"`, `b"\xA9\n"`, then EOF | `b"\xC3\xA9\n"` | 0 |

Also require empty-input success/empty stdout for `head`, `tail`, `sort`, `uniq`;
`grep` has status 1 as T08. Exercise default head/tail on `b"x\n" * 11`:
both emit exactly `b"x\n" * 10` with status 0. Exercise missing-final-LF
comparison with LEFT=`b"x"`, RIGHT=`b"x\n"`: `diff` emits
`b"files differ\n"`, status 1. These are exact additional vectors.

### Traversal and argument failures

The disposable logical tree `tree` has regular files `.hidden`=`b"hit\n"`,
`a.txt`=`b"no\nhit A\n"`, `sub/b space.txt`=`b"HIT B\nhit B"`, and
links `loop` to `tree`, `outside` to a file outside the selected root, and
`dangling` to a missing target. The sole real subdirectory is `sub`. Service
fixtures must model links if the eventual filesystem has no native link type.
No host link or permission mutation is needed for this proposal.

| ID | Argv / condition | Exact stdout | Status; stderr if nonempty |
| --- | --- | --- | --- |
| R01 | `["grep", "-r", "-i", "-n", "hit", "tree"]` | `b"tree/.hidden:1:hit\ntree/a.txt:2:hit A\ntree/sub/b space.txt:1:HIT B\ntree/sub/b space.txt:2:hit B"` | 0 |
| R02 | `["grep", "-r", "hit", "tree/loop"]` | `b""` | 1; `b"grep: tree/loop: permission-denied: symbolic-link\n"` |
| R03 | `["grep", "hit", "tree"]` | `b""` | 1; `b"grep: tree: is-a-directory\n"` |
| R04 | `["grep", "-r", "hit"]` | `b""` | 2; `b"grep: -: usage\n"` |
| R05 | `["grep", "-r", "hit", "-"]` | `b""` | 2; `b"grep: -: usage\n"` |
| R06 | `["head", "-n", "-1"]` or `["head", "-n", "4097"]` | `b""` | 2; `b"head: -: usage\n"` |
| R07 | `["wc", "-l", "-c"]` | `b""` | 2; `b"wc: -: usage\n"` |
| R08 | `["diff", "-", "-"]` | `b""` | 2; `b"diff: -: usage\n"` |
| R09 | `["grep", "-E", "x"]` | `b""` | 2; `b"grep: -: usage\n"` |
| R10 | `["grep", "--", "-x"]`; `b"-x\nx\n"` | `b"-x\n"` | 0 |
| R11 | `["cat", "-", "-"]` | `b""` | 2; `b"cat: -: usage\n"` |
| R12 | `["cat", "unreadable"]`, service refuses open | `b""` | 1; `b"cat: unreadable: permission-denied\n"` |
| R13 | `["cat", "closed"]`, read fails before bytes | `b""` | 1; `b"cat: closed: io-error: read\n"` |
| R14 | `["grep", "-in", "hit"]`; `b"HIT\nhit"` | `b"1:HIT\n2:hit"` | 0 |
| R15 | `["cat", "missing", "file with spaces.txt", "missing2", "bom"]` | `b"a\n\nb\na\xEF\xBB\xBFx\n"` | 1; `b"cat: missing: not-found\ncat: missing2: not-found\n"` |
| R16 | `["grep", "-n", "ok", "bad", "missing", "notes.txt"]` | `b"bad:1:ok\nnotes.txt:2:ok\n"` | 1; `b"grep: bad: io-error: invalid-text\ngrep: missing: not-found\n"` |
| R17 | `["diff", "missing", "missing2"]` | `b""` | 1; `b"diff: missing: not-found\ndiff: missing2: not-found\n"` |
| R18 | `["grep", "-r", "hit", "tree", "tree/loop", "tree/a.txt"]` | `b"tree/.hidden:hit\ntree/a.txt:hit A\ntree/sub/b space.txt:hit Btree/a.txt:hit A\n"` | 1; `b"grep: tree/loop: permission-denied: symbolic-link\n"` |

R01 must terminate after these seven discovered entries: `.hidden`, `a.txt`,
`dangling`, `loop`, `outside`, `sub`, and `sub/b space.txt`, reaching each regular
file once and never opening link targets. Repeating the same root twice doubles output, not
the visited identity set. Adding `tree/z` as an unreadable regular file leaves
R01's exact output prefix, then reports `b"grep: tree/z: permission-denied\n"`,
own exit 1. Add `tree/zz` containing `b"hit\n"` as well: append exactly
`b"tree/zz:1:hit\n"` after that prefix, showing sibling continuation. Because
the prior file ended without LF, these bytes are contiguous, with no invented
separator. A filename `a` + LF + `b` containing `b"hit\n"` as the only recursive
child of `q` emits `b"q/a\\x0ab:hit\n"`, status 0. Name bytes `b"\xFF"`
instead give `b"q/\\xff:hit\n"`, also 0; filesystem name admission is #43's gate.
R18 intentionally preserves the first root's unterminated last record before
the later root's output, rather than inserting a newline between operands.

### Limits, injected failures, and finite stops

MiB means 1,048,576 bytes; KiB means 1024 bytes. All generated inputs below have
the specified finite EOF unless an injected failure or cancellation stops them
first. Repeat counts define bytes exactly without a large checked-in fixture.

| ID | Exact input / event | Expected output, status, and stop condition |
| --- | --- | --- |
| B01 | `sort`, input `b"x\n" * 65536` | Exactly the input, own exit 0; 65,536 records is inclusive. |
| B02 | `sort`, input `b"x\n" * 65537` | Empty stdout, own exit 1, `b"sort: -: io-error: resource-limit\n"`; stop when record 65,537 is known, before sorting/output. |
| B03 | `sort`, input `(b"x" * 65535 + b"\n") * 16` | Exact input, own exit 0; exactly 1 MiB and valid payload sizes. Adding `b"z"` gives empty stdout/own exit 1/`b"sort: -: io-error: resource-limit\n"` on attempted byte 1,048,577. |
| B04 | `grep x`, input `b"x" * 65536 + b"\n"` | Exact input/own exit 0. With 65,537 x bytes instead, empty stdout/own exit 1/`b"grep: -: io-error: resource-limit\n"`; no partial offending record. |
| B05 | `wc -c`, input `b"x" * 67108864` | `b"67108864\n"`, own exit 0. One extra x: empty stdout/own exit 1/`b"wc: -: io-error: resource-limit\n"`. |
| B06 | `cat`, input `b"x" * 67108865` | Exactly `b"x" * 67108864`, own exit 1, `b"cat: -: io-error: resource-limit\n"`; byte 67,108,865 exceeds this input's work bound, not an stdout cap. |
| B07 | `tail -n 128`, input `(b"x" * 65535 + b"\n") * 128` | Exact 8 MiB input/own exit 0. `tail -n 129` on 129 such records: empty stdout/own exit 1/`b"tail: -: io-error: resource-limit\n"` at the 129th retained record. |
| B08 | `grep -r x tree`, generated root with 4096 empty regular files named four-digit decimal 0000–4095 | Empty stdout/own exit 1 (no matches) after enumeration. Adding file 4096: own exit 1/`b"grep: tree: io-error: resource-limit\n"`, empty stdout; refuse this directory listing before visiting children, continue other roots. |
| B09 | `grep -r x d`, root `d` at depth 0 with a single-child chain named `a` at depths 1–255 | Empty stdout/own exit 1 (no matches), empty stderr. Add a directory at depth 256 and root sibling `d/z.txt`=`b"x\n"`: stdout `b"d/z.txt:x\n"`, own exit 1, stderr exactly `b"grep: d" + b"/a" * 256 + b": too-deep\n"`; do not read depth 256, but process the sibling. |
| B10 | `sort`, input `b"b\na\n"`, cancel delivered after successful EOF, before first output write | Empty stdout, `b"sort: -: cancelled\n"`; service cancellation termination, own exit unused, SHELL-OBSERVED 130. |
| B11 | `grep x`, source `b"x\n" * 100000`, cancel after sink accepts first `b"x\n"`, before next work | Exactly `b"x\n"`, `b"grep: -: cancelled\n"`; service cancellation termination, own exit unused, SHELL-OBSERVED 130; no later records. |
| B12 | `cat`, source `b"abc"`, sink accepts `b"a"` then fails next write | Exactly `b"a"`/own exit 1/`b"cat: -: io-error: write\n"`; endpoint failure stops invocation, no retries. |
| B13 | `tail`, source provides `b"ok\n"` then read error instead of EOF | Empty stdout/own exit 1/`b"tail: -: io-error: read\n"`. |
| B14 | Any command blocked on stdin/stdout; cancel before output. Separate variant: `grep -r x tree` blocked enumerating `tree`, before any child. | Empty stdout, `<command>: -: cancelled\n` for the stream case or exactly `b"grep: tree: cancelled\n"` for enumeration, if stderr writable; service cancellation termination, own exit unused, SHELL-OBSERVED 130. Apply Shell's grace/prompt bounds, not a command exit value. |
| B15 | `cat left right`, each file `b"x" * 41943040` | Exactly `b"x" * 83886080`, own exit 0; two valid inputs produce 80 MiB with no utility aggregate stdout cap, then finite EOF. |
| B16 | `grep -r x d good`, `d` as B09 with depth 256 and no `z.txt`; `good`=`b"x\n"` | Exactly `b"good:x\n"`, own exit 1; stderr exactly `b"grep: d" + b"/a" * 256 + b": too-deep\n"`; later explicit root still runs. |
| B17 | `grep -r x ROOT good`; absolute ROOT bytes `b"/a" * 2048` (4096 bytes), modeled regular child `b` and `good`=`b"x\n"` | Root is admissible, but resolved child path is 4098 bytes: skip child, stderr exactly `b"grep: " + b"/a" * 2048 + b"/b: name-too-long\n"`; stdout `b"good:x\n"`, own exit 1. No child open; underlying hierarchy is a disposable service fixture, not a host path. |
| B18 | `cat` followed by 255 `empty` operands; then the variant with 256 `empty` operands | First: 256 arguments including name, empty stdout/own exit 0. Second: direct-caller usage/own exit 2, empty stdout, `b"cat: -: usage\n"`; when invoked through Shell it instead rejects before launch with shell status 2 and a shell-owned diagnostic, no command stderr. |
| B19 | `grep` with empty pattern, input `b"\n" * 1048576`; variant with one extra LF | Exactly 1 MiB stdout/own exit 0 at the record bound. Extra LF: same 1 MiB accepted prefix, own exit 1, `b"grep: -: io-error: resource-limit\n"`, stop before record 1,048,577 is emitted. |
| B20 | `diff LEFT RIGHT`, each side `(b"x" * 65535 + b"\n") * 16`; variant adds `b"z"` to RIGHT | First: empty stdout/own exit 0 after both finite 1 MiB inputs. Variant: empty stdout/own exit 1, `b"diff: RIGHT: io-error: resource-limit\n"`; no inequality message after validation failure. |

Allocation-failure tests inject refusal at each future utility-owned allocation:
expect own exit 1/`<command>: <path>: io-error: resource-limit\n`, no leaks, and only an already-accepted
stdout prefix. Also require exact-bound and bound-plus-one checks for argv
counts/bytes, memory, per-input records, diff's per-side limits, caller buffer size,
and path length; these require the eventual service/allocation fixtures, rather
than invented allocations or a second host harness here. Path overflow is
`name-too-long`, skips that entry and continues siblings, own exit 1; expanded
argv overflow is a shell-before-launch status 2, or direct-caller usage/own exit 2.
For a concrete stdout vector, `grep -n x` on
`(b"x" * 65535 + b"\n") * 1024` consumes 64 MiB. A draining standalone sink
receives all 1024 records, each prefixed by its decimal line number plus `:`,
exactly 67,112,877 bytes, own exit 0, empty stderr. No utility stdout cap refuses
record 1024. As an intermediate sequential stage, the same output instead trips
the shell's 1 MiB buffer bound: SHELL-OBSERVED 132, no later stage starts, and
collected intermediate bytes are discarded. Shell diagnostics are Shell-owned.

For B10/B11 the deterministic service fixture controls delivery between the
specified operations. For real concurrent cancellation, stdout can be any prefix
already accepted before observation; require service cancellation and
SHELL-OBSERVED 130 within Shell's bound, own exit unused,
not a timing-dependent byte count. Exercise cancellation during sorting, deep
traversal, long-line comparison, and stalled output, not only between reads.

## Reference pipeline and dependency checkpoint

The required eventual guest acceptance uses `notes.txt` above and the displayed
shell text `cat notes.txt | grep error | sort | uniq`. Exact stage outcomes are:

| Stage | Exact stdout | Own status |
| --- | --- | --- |
| cat | `b"error z\nok\nerror a\nerror z\nERROR b\nerror a"` | 0 |
| grep | `b"error z\nerror a\nerror z\nerror a"` | 0 |
| sort | `b"error a\nerror a\nerror z\nerror z\n"` | 0 |
| uniq | `b"error a\nerror z\n"` | 0 |

Every stage has empty stderr and the shell aggregate is 0. The lowercase selection, preserved grep suffix,
LF added by sort, byte order, and adjacent uniqueness are proposed policy, not
confirmed original utility output. All modern vectors in this document depend
on that policy; none is an original-reference oracle. This six-record fixture
extends, rather than replaces, Shell's four-line reference fixture. For that
separate fixture choose exact bytes `b"error b\nok\nerror a\nerror b\n"`.
Its exact stages, each own exit 0 and empty stderr, are:

| Stage (AD9 four-line fixture) | Exact stdout | Own exit |
| --- | --- | --- |
| cat | `b"error b\nok\nerror a\nerror b\n"` | 0 |
| grep | `b"error b\nerror a\nerror b\n"` | 0 |
| sort | `b"error a\nerror b\nerror b\n"` | 0 |
| uniq | `b"error a\nerror b\n"` | 0 |

Both fixtures produce Shell's expected two sorted unique error lines (different
letters reflect different fixture bytes) and shell aggregate 0. Six records also
exercise case sensitivity and an unterminated suffix, which Shell leaves to AD10.
The following aggregate vectors exercise the merged last-stage/no-pipefail rule.
They show command stderr only; shell-owned diagnostics, if any, retain `shell:`.

| ID | Shell pipeline / fixture | Per-stage outcomes in order | Exact final stdout; command stderr | SHELL-OBSERVED aggregate |
| --- | --- | --- | --- | --- |
| P01 | `cat missing \| grep error \| sort \| uniq` | normal exits 1, 1, 0, 0 | `b""`; `b"cat: missing: not-found\n"` | 0 |
| P02 | `cat bad \| grep ok \| sort \| uniq` | normal exits 0, 1, 0, 0 | `b"ok\n"`; `b"grep: -: io-error: invalid-text\n"` | 0 |
| P03 | `cat notes.txt \| grep absent \| sort \| uniq` | normal exits 0, 1, 0, 0 | `b""`; `b""` | 0 |
| P04 | Six-record pipeline; cancel in grep before its first output, after cat exited; sequential mode | cat normal exit 0, grep service-cancelled (own exit unused), sort/uniq not started | `b""`; `b"grep: -: cancelled\n"` if cooperative | 130 |

Thus earlier failures remain visible in per-stage records and stderr, even when
the correct ordinary `$?` is 0. Do not introduce pipefail to change P01/P02.
The shell's 1 MiB intermediate-output check precedes launching the next stage;
its overflow result 132 discards collected bytes, unlike an ordinary command
exit 1, which passes the accepted prefix to the next stage. Cancellation's late
race after all stages have already exited remains a Shell/runtime question,
not a normal command exit 130 or a decision of this text contract.

Implementation stops at these remaining integration obligations:

- [#44](https://github.com/AMisljenovic/templeos-rs/issues/44)'s merged Shell
  contract owns grammar, quoting, expansion, redirection, environment, current
  directory, last-stage aggregate and per-stage termination records. It was read
  and adopted in this repair; its document is unchanged. Its implementation and
  accepted service integration still remain to be demonstrated.
- [#45](https://github.com/AMisljenovic/templeos-rs/issues/45)'s merged Pipes
  preparation is a bounded host model, not guest acceptance. Real EOF/error,
  short writes, endpoint closure, interruption and cleanup still need #41/#43
  services; streaming additionally needs blocked-reader/writer release and
  backpressure evidence. No mock interface or small experiment constants become
  the guest ABI through this document.
- [#41](https://github.com/AMisljenovic/templeos-rs/issues/41) and the application
  runtime owners must settle invocation/lifetime, protected execution,
  interruptible I/O, accounting and teardown, exact-path file access,
  enumeration, link/type metadata and failure mapping.
- [#43](https://github.com/AMisljenovic/templeos-rs/issues/43) must settle real
  writable name/link rules and persistence; no spill file is introduced here.
  [#51](https://github.com/AMisljenovic/templeos-rs/issues/51)'s usable terminal,
  output rendering and real cancellation acceptance remain downstream gates;
  this text proposal cannot establish them.

After those outcomes integrate, reconcile the proposed limits/status vocabulary,
add feature tests through the accepted project test seam, run applicable Rust and
kernel gates, and demonstrate the real guest pipeline. VM/reference boots require
the coordinator's #14 lease. A doc PR does not complete #45 or #47, satisfy runtime
isolation/persistence, or authorize a worker merge. Retain this owner/worktree in
dependency-wait; a fresh opposite-profile Opus review is coordinator-owned.

Static review for this preparation must check byte lengths, counts, sorting and
uniqueness, prefix formatting, recursion counts, exact source citations, relative
links, LF/UTF-8, and that the diff contains this file only. Such checks can find
internal inconsistencies; they cannot demonstrate utility correctness, bounded
guest allocations, cancellation latency, or a working pipe.

## Review response and preparation validation

Repair 1 keeps the same owner/worktree and changes only this document. The
coordinator accepted F1 and F2 as medium integration blockers against reviewed
head `54fa3ae026eaf6e6a6cb1c0cd89b0ac1c8466575`; fresh Opus recheck is
coordinator-owned. These responses describe this revised proposal, not guest code.

| Finding | Response / evidence | Remaining owner |
| --- | --- | --- |
| F1, medium | Adopt Files bundles, byte-name escaping, diagnostic structure/classes, operand failure/continuation, directory depth 256, and no utility stdout cap. Recompute T/R/B/P results; R14–R18, B09/B15/B16 and P01/P02 exercise the formerly conflicting cases. Keep explicit input/record/sort/memory bounds as proposed work/storage limits, not an output budget. | This text owner; coordinator verifies repair at the new published PR head. |
| F2, medium | Cancellation is service termination; own exit unused, shell-observed 130. Adopt Shell's last-stage aggregate, no pipefail, per-stage records and cancellation timing. B10/B11/B14/P04 distinguish cancellation from normal exit 130 (which maps to 125). | This text owner; runtime #41/#45 must provide termination reports. |
| F3, low | Adopt Shell's 256 arguments including name and terminator-inclusive 64 KiB accounting; no text-only 64-argument limit. | This text owner; shell/service validation remains pending. |
| F4, low | Keep both the exact four-line AD9 reference fixture and the six-record edge-case fixture, with both sets of stage bytes and aggregate outcomes. | This text owner; guest integration remains pending. |
| F5, low | Link merged Shell/Pipes/Files documents and current PR/branch/base metadata. Remove obsolete claims that #44 was not consumed or that aggregate policy is undecided. | This text owner; published head is recorded in the PR body. |

Static validation uses disposable `py -I` host assertions for fixture bytes,
all T/R stdout/status/stderr triples, B/P arithmetic and status distinctions,
GFM table widths, unique IDs, local links/anchors, source declaration anchors,
UTF-8 and LF. Source evidence remains the original 13 HolyC and 13 Rust anchors
above; no reference boot or original behavior oracle was regenerated. The
checker is a disposable consistency aid, not a committed utility implementation
or a new test framework. Actual pass counts are recorded in the updated PR body.

The scope check and `git diff --cached --check` cover the single owned Markdown
file. A direct source/diff self-review checked the behavior proposals and their
dependency boundary; the fresh opposite-profile review remains pending. Cargo
tests, formatting, clippy, kernel builds, original-reference comparisons, and
QEMU boots were not run: no Rust, generated files, exports, harness, or guest
behavior changed. No unsafe/parser/JIT change requires a security-code review;
no phase is being completed, so phase-end audit gates do not apply. The shared
plans, findings index, README, and CLAUDE.md were left untouched as required by
the bounded task card; these proposals do not declare an accepted shared design
decision or a completed roadmap item.
