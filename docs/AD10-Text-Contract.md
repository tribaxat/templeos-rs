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

Propose a minimal utility option vocabulary: separate short options only, before
operands, plus `--` to end options. No bundles, abbreviations, long options, or
implicit option reordering. An unknown option or wrong operand count fails
before opening inputs or writing stdout. A dash-prefixed path uses `--`.
An operand exactly `-` means stdin where permitted below, and cannot designate
a literal file named `-` in this subset. An omitted input means stdin, except
for recursive `grep` and `diff`. No filename extension filtering or automatic
decompression applies. Explicit file operands must be regular files; directories
and links fail rather than being followed. This conservative link policy requires
service support to reject traversal through a link in any path component.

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

### Status, diagnostics, and partial output

Propose numeric result values as observable outcomes, not a calling convention:
`0` means success, `1` means no selected lines for `grep` or unequal inputs for
`diff`, `2` means usage/I/O/text/resource failure, and `130` means cancellation.
Other commands never use `1`. Error and cancellation override a provisional
match or difference. A completed command's result is not retroactively cancelled.
Pipeline aggregate status is explicitly left to #44/#45.

On failure emit one diagnostic on stderr, exactly `<command>: <code>\n`, then
stop the invocation; no continuation to later operands. Codes are `args`,
`not-found`, `denied`, `directory`, `link`, `type`, `read`, `write`, `text`,
`limit`, and `cancelled`. For example, `grep: text\n`. The first detected failure
wins; cancellation wins if it is already pending at the next work checkpoint.
These fixed codes avoid leaking paths or introducing another escaping format.
If stderr itself fails, stop without retry loops and retain the primary status.
Successful runs, grep no-match, and diff inequality have empty stderr.

Failures do not retract output already accepted by stdout. No success footer,
fake EOF marker, or added LF may conceal truncation. Text/resource rejection
occurs before writing the offending record; raw `cat` can leave any byte prefix.
A failed or short write can leave a prefix even within a UTF-8 character or LF;
resume short successful writes, but stop on terminal write failure with `write`.
A nonempty write request that makes zero progress is also `write`, not a retry
loop. No write result or handle representation is prescribed here.
Cancellation discards unsent buffers, stops discovery, closes acquired resources,
and reports `130`/`cancelled`. The consumer and shell must be able to distinguish
partial output from successful EOF through completion status.

## Minimal commands

| Delivered argument shape (command name omitted) | Proposed behavior |
| --- | --- |
| `cat [FILE ...]` | Copy inputs in operand order exactly, with no headers or separators. No operands means stdin; `-` is allowed at most once. Earlier files' bytes survive a later failure. |
| `grep [-r] [-i] [-n] PATTERN [FILE ...]` | Literal substring search, case-sensitive by default. `-i` folds ASCII A–Z to a–z in pattern and candidate only; emit original text. `-n` prefixes a decimal one-based line number and `:` with no padding, reset per input. Select each matching record once, even with repeated matches. Empty pattern selects every existing record, including an empty one; empty input still selects nothing. Pattern must satisfy text mode and contain no LF. |
| nonrecursive `grep` | Zero file operands means stdin; explicit `-` is allowed once. One file or stdin has no filename prefix. Two or more operands prefix every selected record with the displayed operand and `:`, before the optional line number. Operands are processed in given order. |
| recursive `grep -r` | Requires one or more directory or regular-file operands, with no stdin `-`. No default working-directory walk. Walk depth-first; sort each directory's entries by unsigned UTF-8 name bytes, including hidden names, excluding synthetic `.` and `..`. Process roots in operand order. Prefix every selected line with its displayed path and `:`, even for a single file root. Never follow links: skip discovered links silently, including dangling links; explicit link operands fail. Overlapping roots deliberately repeat results. |
| `head [-n N] [FILE]` | Emit first N records, default 10, retaining final termination. Stop at N records or EOF, whichever comes first. No further reads or validation after that point; read-ahead bytes are not inspected. |
| `tail [-n N] [FILE]` | Consume and validate through EOF, then emit last N records in original order, default 10. No follow mode. |
| `head -n 0`, `tail -n 0` | Validate arguments and open/check the named input, but do not read it; return empty stdout and success. Missing files still fail. For stdin, do not read or close the caller's endpoint except through normal invocation teardown. |
| `wc [-l OR -w OR -c] [FILE]` | With no flag emit `L W C\n`; with one flag emit only that decimal value and LF. No filename suffix, alignment, or totals. L counts LF bytes, not records. W counts maximal runs separated by ASCII whitespace bytes `09 0A 0B 0C 0D 20`; non-ASCII whitespace is ordinary word content. C counts raw input bytes. Multiple count flags are outside this subset. |
| `sort [FILE]` | Read all input within the sorting bounds, sort payloads in unsigned byte order, retain duplicates and blank records, and emit each payload with LF. Equal keys have indistinguishable output; no stability promise is needed. No keys, numeric/reverse sort, or temporary-file spill. |
| `uniq [FILE]` | Suppress adjacent duplicate payloads only; emit the first record of each run unchanged. No global deduplication, count option, or sorting. |
| `diff LEFT RIGHT` | Exactly two regular-file operands, or stdin `-` on at most one side. Validate both as text within comparison bounds, then compare exact bytes including CR, BOM, and final LF. Equal: stdout empty/status 0. Unequal: stdout exactly `files differ\n`/status 1. No headers, hunks, patch format, merge, or writes. This initial brief comparison supplies an equality check without committing to an edit algorithm. |

N is a nonempty ASCII decimal integer from 0 through 4096 inclusive; leading
zeroes are allowed, signs and overflow are errors. Each option may occur once;
repetition is `args`. `--` can precede operands in every shape. `--` does not
remove stdin's special `-` meaning. Grep patterns starting with `-` require `--`.
No option is added for capabilities outside these rows.
Invalid UTF-8, NUL, or LF in grep's pattern is `args`, checked before input I/O;
the `text` diagnostic applies to invalid input contents or path encoding.

For grep path prefixes, display the path as a JSON-style double-quoted UTF-8
string: escape `"` and backslash with backslash, and bytes 00–1F as `\u00XX`
using uppercase hexadecimal; all other UTF-8 bytes remain unchanged. This is
only a display rule, not a structured result or a JSON conformance promise.
Recursive child paths join the supplied root spelling and entry names with `/`,
without adding a second `/` when the root already ends with one. No canonical
absolute path substitution occurs. Paths with invalid UTF-8 are `text` failures;
directory entries are validated before sorting or processing that directory.
Spaces do not split operands or prefixes. Device/socket/other special entries
found during recursion fail with `type`; unreadable entries fail with `denied`.
A hard-linked regular file is processed once per discovered name, not once per
underlying identity; this does not permit symbolic-link traversal.
A disappearing entry or changing input produces the service's first reported
failure, or the bytes actually read if all reads succeed: no snapshot guarantee.

## Proposed finite limits and cancellation

These numbers are initial acceptance bounds, not measurements of a working
runtime. They favor a small, predictable first toolset over silent truncation.
Every exact limit is inclusive; attempting the next byte/record/entry fails.
Counters use checked arithmetic; allocation refusal is `limit`, not a panic.

| Resource | Proposed bound and reason |
| --- | --- |
| Arguments | At most 64 delivered arguments excluding the command name, 4096 UTF-8 bytes each, and 64 KiB total excluding separators. Bound path/pattern allocations; validate before I/O. |
| General input | At most 64 MiB raw bytes consumed in total across all operands, and 1,048,576 text records. `cat` and `wc -c` have only the byte bound. Early `head` consumption can be smaller than the file's size. |
| Text payload | At most 65,536 bytes per record excluding LF, including any CR. Reject before emitting that record. UTF-8 byte length, not display columns, controls memory. |
| Stdout | At most 64 MiB, including prefixes and inserted LF. Preflight each text output record or aggregate count/diff message; `cat` stops exactly at the byte cap if another byte is needed. Cap exhaustion is `limit`, never success. |
| Utility-owned live memory | At most 16 MiB per invocation including buffers, payloads, indexes, argument copies, sorting/comparison scratch, and traversal state; excludes runtime bookkeeping and #45's independently bounded pipe storage. No hidden whole-file copies. Failure to fit is `limit`. |
| `tail` | N at most 4096, with at most 8 MiB retained record bytes including LF, plus bounded metadata within the 16 MiB budget. Reject a new retained suffix exceeding this bound after evicting records outside N. |
| `sort` | At most 1 MiB raw input and 65,536 records, within the shared payload/memory/output limits. No spill storage until persistence and cleanup contracts exist. |
| `diff` | At most 1 MiB raw input and 65,536 records per side, within the shared total/memory limits. Both sides must validate before reporting inequality. |
| Recursive grep | At most 4096 discovered entries total across all roots (excluding explicit roots and synthetic `.`/`..`, including links and directories); at most 32 directory levels, with a directory root at level 0. Retain at most 4096 bytes per displayed path before escaping. Bound enumeration and check before descending into level 33. |

Check cancellation before each open/read/write and before changing from input
collection to output. Reading/scanning must also check at least every 16 KiB consumed and
between records/entries. Sorting and other CPU-only work must check at least
every 1024 comparisons or equivalent bounded work steps; comparisons of long
payloads also check every 16 KiB inspected. A recursion checkpoint precedes each
descent. Blocking reads, writes, and enumeration must be cancellable by runtime
services. Acceptance requires status/resource teardown within 100 ms of a
delivered cancellation under an otherwise responsive test runtime. The polling
budgets alone cannot establish that wall-clock bound; preemption, interruptible
I/O and scheduling remain requirements on #41/#45. No cooperative HolyC yield
is asserted to satisfy protected-process cancellation.

## Exact fixture notation

The tables are declarative test vectors, not implemented command tests. `b"..."`
denotes exact bytes: `\n` = 0A, `\r` = 0D, `\t` = 09, `\\` = 5C,
`\"` = 22, `\xHH` = one byte. Other characters inside a byte literal are ASCII.
`b""` is empty. `X * K` means K exact concatenated copies; `+` concatenates.
No newline is implied outside a literal. Argv arrays use ordinary quoted strings;
an empty quoted argument is delivered, not removed by a hypothetical shell.
All ordinary fixtures terminate at the listed EOF. Stderr is `b""` unless shown.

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
| T04 | `["cat", "empty", "missing"]` | `b""` | 2; `b"cat: not-found\n"` |
| T05 | `["grep", "error"]`; `notes.txt` | `b"error z\nerror a\nerror z\nerror a"` | 0 |
| T06 | `["grep", "-n", "-i", "error"]`; `notes.txt` | `b"1:error z\n3:error a\n4:error z\n5:ERROR b\n6:error a"` | 0 |
| T07 | `["grep", "absent"]`; `notes.txt` | `b""` | 1 |
| T08 | `["grep", ""]`; `empty` | `b""` | 1 |
| T09 | `["grep", "-n", ""]`; `file with spaces.txt` | `b"1:a\n2:\n3:b\n4:a"` | 0 |
| T10 | `["grep", "."]`; `b"a.b\naxb\n"` | `b"a.b\n"` | 0 |
| T11 | `["grep", "-i", "A"]`; `utf8` | `b"\xC3\xA9 A\n\xC3\x89 a\n"` | 0 |
| T12 | `["grep", "-i", "é"]`; `utf8` | `b"\xC3\xA9 A\n"` | 0 |
| T13 | `["grep", "ok"]`; `bad` | `b"ok\n"` | 2; `b"grep: text\n"` |
| T14 | `["grep", "a"]`; `nul` | `b""` | 2; `b"grep: text\n"` |
| T15 | `["head", "-n", "1"]`; `bad` | `b"ok\n"` | 0 |
| T16 | `["head", "-n", "9"]`; `file with spaces.txt` | `b"a\n\nb\na"` | 0 |
| T17 | `["tail", "-n", "2"]`; `file with spaces.txt` | `b"b\na"` | 0 |
| T18 | `["head", "-n", "0"]`; `bad` | `b""` | 0 |
| T19 | `["tail", "-n", "0", "missing"]` | `b""` | 2; `b"tail: not-found\n"` |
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
| T33 | `["diff", "-", "bad"]`; `b"different\n"` | `b""` | 2; `b"diff: text\n"` |
| T34 | `["tail"]`; `truncated` | `b""` | 2; `b"tail: text\n"` |
| T35 | `["grep", "x"]`; `bom` | `b"\xEF\xBB\xBFx\n"` | 0 |
| T36 | `["grep", "-n", "a", "file with spaces.txt", "empty"]` | `b"\"file with spaces.txt\":1:a\n\"file with spaces.txt\":4:a"` | 0 |
| T37 | `["diff", "-", "empty"]`; `empty` | `b""` | 0 |
| T38 | `["wc", "-c"]`; `utf8` | `b"10\n"` | 0 |
| T39 | `["wc", "-l"]`; `bad` | `b""` | 2; `b"wc: text\n"` |
| T40 | `["grep", "x"]`; `b"xx\nx"` | `b"xx\nx"` | 0 |
| T41 | `["sort"]`; `bad` | `b""` | 2; `b"sort: text\n"` |
| T42 | `["uniq"]`; `bad` | `b"ok\n"` | 2; `b"uniq: text\n"` |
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
| R01 | `["grep", "-r", "-i", "-n", "hit", "tree"]` | `b"\"tree/.hidden\":1:hit\n\"tree/a.txt\":2:hit A\n\"tree/sub/b space.txt\":1:HIT B\n\"tree/sub/b space.txt\":2:hit B"` | 0 |
| R02 | `["grep", "-r", "hit", "tree/loop"]` | `b""` | 2; `b"grep: link\n"` |
| R03 | `["grep", "hit", "tree"]` | `b""` | 2; `b"grep: directory\n"` |
| R04 | `["grep", "-r", "hit"]` | `b""` | 2; `b"grep: args\n"` |
| R05 | `["grep", "-r", "hit", "-"]` | `b""` | 2; `b"grep: args\n"` |
| R06 | `["head", "-n", "-1"]` or `["head", "-n", "4097"]` | `b""` | 2; `b"head: args\n"` |
| R07 | `["wc", "-l", "-c"]` | `b""` | 2; `b"wc: args\n"` |
| R08 | `["diff", "-", "-"]` | `b""` | 2; `b"diff: args\n"` |
| R09 | `["grep", "-E", "x"]` | `b""` | 2; `b"grep: args\n"` |
| R10 | `["grep", "--", "-x"]`; `b"-x\nx\n"` | `b"-x\n"` | 0 |
| R11 | `["cat", "-", "-"]` | `b""` | 2; `b"cat: args\n"` |
| R12 | `["cat", "unreadable"]`, service refuses open | `b""` | 2; `b"cat: denied\n"` |
| R13 | `["cat", "closed"]`, read fails before bytes | `b""` | 2; `b"cat: read\n"` |
| R14 | `["grep", "-in", "hit"]` | `b""` | 2; `b"grep: args\n"` |

R01 must terminate after these seven discovered entries: `.hidden`, `a.txt`,
`dangling`, `loop`, `outside`, `sub`, and `sub/b space.txt`, reaching each regular
file once and never opening link targets. Repeating the same root twice doubles output, not
the visited identity set. Adding `tree/z` as an unreadable regular file leaves
R01's exact output prefix, then returns 2 with `b"grep: denied\n"`; there are
no later opens. A filename `a` + LF + `b` containing `b"hit\n"` as the only
recursive child of `q` emits `b"\"q/a\\u000Ab\":hit\n"`, status 0.

### Limits, injected failures, and finite stops

MiB means 1,048,576 bytes; KiB means 1024 bytes. All generated inputs below have
the specified finite EOF unless an injected failure or cancellation stops them
first. Repeat counts define bytes exactly without a large checked-in fixture.

| ID | Exact input / event | Expected output, status, and stop condition |
| --- | --- | --- |
| B01 | `sort`, input `b"x\n" * 65536` | Exactly the input, status 0; 65,536 records is inclusive. |
| B02 | `sort`, input `b"x\n" * 65537` | Empty stdout, status 2, `b"sort: limit\n"`; stop when record 65,537 is known, before sorting/output. |
| B03 | `sort`, input `(b"x" * 65535 + b"\n") * 16` | Exact input, status 0; exactly 1 MiB and valid payload sizes. Adding `b"z"` gives empty stdout/status 2/`b"sort: limit\n"` on attempted byte 1,048,577. |
| B04 | `grep x`, input `b"x" * 65536 + b"\n"` | Exact input/status 0. With 65,537 x bytes instead, empty stdout/status 2/`b"grep: limit\n"`; no partial offending record. |
| B05 | `wc -c`, input `b"x" * 67108864` | `b"67108864\n"`, status 0. One extra x: empty stdout/status 2/`b"wc: limit\n"`. |
| B06 | `cat`, input `b"x" * 67108865` | Exactly `b"x" * 67108864`, status 2, `b"cat: limit\n"`; do not write byte 67,108,865. |
| B07 | `tail -n 128`, input `(b"x" * 65535 + b"\n") * 128` | Exact 8 MiB input/status 0. `tail -n 129` on 129 such records: empty stdout/status 2/`b"tail: limit\n"` at the 129th retained record. |
| B08 | `grep -r x tree`, generated root with 4096 empty regular files named four-digit decimal 0000–4095 | Empty stdout/status 1 after finite enumeration. Adding file 4096: status 2/`b"grep: limit\n"`, empty stdout; never open a 4097th discovered entry. |
| B09 | `grep -r x d`, single-child empty directories at levels 0–32 | Empty stdout/status 1. Add a child directory at level 33: status 2/`b"grep: limit\n"`, empty stdout; never descend into it. |
| B10 | `sort`, input `b"b\na\n"`, cancel delivered after successful EOF, before first output write | Empty stdout/status 130/`b"sort: cancelled\n"`; release buffers within the cancellation deadline. |
| B11 | `grep x`, source `b"x\n" * 100000`, cancel after sink accepts first `b"x\n"`, before next work | Exactly `b"x\n"`/status 130/`b"grep: cancelled\n"`; no later records. |
| B12 | `cat`, source `b"abc"`, sink accepts `b"a"` then fails next write | Exactly `b"a"`/status 2/`b"cat: write\n"`; no retries after failure. |
| B13 | `tail`, source provides `b"ok\n"` then read error instead of EOF | Empty stdout/status 2/`b"tail: read\n"`. |
| B14 | Any command blocked on input/output/enumeration; cancel before any output | Empty stdout/status 130/`<command>: cancelled\n`; unblock/teardown within 100 ms in a responsive runtime. |

Allocation-failure tests inject refusal at each future utility-owned allocation:
expect status 2/`<command>: limit\n`, no leaks, and only an already-accepted
stdout prefix. Also require exact-bound and bound-plus-one checks for argv
counts/bytes, memory, total records, diff's per-side limits, escaped stdout size,
and path length; these require the eventual service/allocation fixtures, rather
than invented allocations or a second host harness here. For a concrete output
overflow vector, `grep -n x` on `(b"x" * 65535 + b"\n") * 1024` consumes
64 MiB: the 1024th prefixed record would exceed 64 MiB stdout. Emit exactly the
first 1023 records, each with its decimal line number plus `:`, return 2 with
`b"grep: limit\n"`, and emit none of record 1024.

For B10/B11 the deterministic service fixture controls delivery between the
specified operations. For real concurrent cancellation, stdout can be any prefix
already accepted before observation; require status 130 and the teardown bound,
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

Every stage has empty stderr. The lowercase selection, preserved grep suffix,
LF added by sort, byte order, and adjacent uniqueness are proposed policy, not
confirmed original utility output. All modern vectors in this document depend
on that policy; none is an original-reference oracle. Empty/malformed/oversized
pipeline runs must retain all stage statuses so a downstream empty success does
not hide an upstream error. Selecting the pipeline's aggregate status remains
the shell/pipe owners' decision.

Implementation stops here until these obligations have accepted merged answers:

- [#44](https://github.com/AMisljenovic/templeos-rs/issues/44) owns shell grammar,
  quoting, option-independent argv delivery, expansion, redirection, environment,
  current-directory semantics, and presentation of result values. Its concurrently
  owned preparation document was neither consumed nor modified by this task.
- [#45](https://github.com/AMisljenovic/templeos-rs/issues/45) must supply bounded
  streams, EOF versus error, short writes, cancellation while blocked, backpressure,
  endpoint closure, early-consumer exit, per-stage status collection, and aggregate
  pipeline policy. There is no chosen pipe implementation or shared stream ABI here.
- [#41](https://github.com/AMisljenovic/templeos-rs/issues/41) and the application
  runtime owners must settle invocation/lifetime, protected execution, interruptible
  I/O, resource accounting and teardown, plus exact-path file access, enumeration,
  link/type metadata and failure mapping. Durable workspace storage remains a
  separate unsettled integration gate; this proposal uses no sort spill files.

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

## Preparation validation record

On 2026-12-08, a disposable host-only assertion script checked this Markdown's
UTF-8/LF encoding, all 156 byte literals, 12 fixture definitions, all 57 T/R
stdout expectations, the four pipeline stage byte strings, generated boundary
arithmetic, all 26 cited source declaration anchors, and all seven local links.
It also checked that the 71 matrix IDs are unique. All passed after correcting
source line references and the literal backslash in the escaped filename vector.
The four distinct issue link targets were read through the connected tracker;
the shell, pipe, and application-service issues remain open. This checker is a
disposable consistency aid, not a committed harness or implementation of commands.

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
