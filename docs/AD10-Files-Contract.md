# AD10 file commands: behavior contract

This document is the preparation slice of issue #46 (AD10-files). It specifies, independently of implementation language and guest ABI, how the modern-profile commands `pwd`, `cd`, `ls`, `find`, `cp`, `mv`, `rm` and `mkdir` behave. It is a draft contract: nothing here is implemented, and it does not complete AD10.

The text commands of AD10 (`cat`, `grep`, `head`, `tail`, `wc`, `sort`, `uniq`, `diff`) belong to issue #47 and are not specified here. Reading file contents is therefore covered only as far as `cp` and `mv` need it.

## Status and gates

The contract may be refined, but implementation, integrated validation and completion of #46 wait for these gates:

| Gate | What it settles for this contract |
|---|---|
| #44 (AD9-shell) merged | Argument quoting, glob expansion (unmatched, hidden and escaped patterns), `~` expansion, who owns the current directory, the stream model, the exit status of a cancelled command, and the option convention. Section "Reconciliation with the shell contract" lists each point. |
| #41 (AD7-services) merged | The file service a command calls, standard streams, exit status delivery and source-linked diagnostics. |
| #43 (AD8-install) merged | The writable filesystem, its name rules, rename atomicity, flush semantics and crash recovery. Section "Durability" lists what this contract assumes from it. |
| Runtime selection (AD5, AD6) | The application language, executable format and cancellation delivery. The commands need not be HolyC. |

Only the published wording of issue #44 is used here. No text from an unmerged pull request of #44 or #47 is relied on.

## Evidence: the original commands and the current port

The original has no UNIX command set. Its file commands are HolyC functions called from the HolyC prompt. They are the behavior the modern commands replace, and the table lists what each does, so a difference below is deliberate.

| Original | Source | Behavior relevant to this contract |
|---|---|---|
| `Cd(dir, make_dirs)` | `Kernel/BlkDev/DskDirB.HC:9` | No argument goes home (`"~"`). An empty string succeeds without change. `..` at the root stays at the root (lines 43-46). With `make_dirs` it creates missing components (line 67). The new directory string is stored even when a component failed (lines 79-80), so a failed `Cd` can leave the task in a partial path. |
| `DirNameAbs`, `FileNameAbs` | `Kernel/BlkDev/DskStrA.HC:108`, `:171` | Paths are resolved lexically against the task's directory: `.` is dropped, `..` removes the last component, `~` is the home directory, a leading `/` restarts at the root, `X:` names a drive. Leading and trailing spaces and control characters are stripped first (lines 114-115). |
| `Dir(mask, full)` | `Kernel/BlkDev/DskDirB.HC:102` | Prints a DolDoc header with a `$MA` macro link (line 130), a date, a hexadecimal size, and a DolDoc link per entry. Prints `No matching entries` when nothing matches (line 156). |
| `DirEntryCompareName` | `Kernel/BlkDev/DskDirA.HC:59` | Sorts directories before files, then by name without extension, then by the whole name, byte by byte. |
| `FilesFind(mask, flags)` | `Kernel/BlkDev/DskFind.HC:27` | Builds the whole matching tree in memory before returning. With `FUF_RECURSE` it does not descend into directories whose name starts with `.` (`Kernel/BlkDev/FileSysRedSea.HC:569-570`); without it, `.` and `..` are returned when the mask matches them. |
| `FilesFindMatch(name, mask)` | `Kernel/BlkDev/DskStrA.HC:40` | A mask is a list of `;`-separated parts; a part beginning `!` excludes. A part without `/` is matched against the last component only. |
| `WildMatch(test, wild)` | `Kernel/StrA.HC:651` | `*` and `?` only, case-sensitive. The character after a `*` is compared literally (lines 670-672), so `*?` does not match `?` as a wildcard. |
| `FileNameChk(name)` | `Kernel/BlkDev/DskStrA.HC:249` | `.` and `..` are valid. Otherwise a name is at most 37 bytes (`CDIR_FILENAME_LEN` 38 with the terminator, `Kernel/KernelA.HH:2519`) of the set `char_bmp_filename` (`Kernel/StrA.HC:345`): bytes 0x20-0x7E except `"`, `*`, `+`, `/`, `:`, `;`, `<`, `=`, `>`, `?`, `\` and `|`, plus bytes 0x80-0xFF. Space is allowed. |
| `CopySingle(f1, f2)` | `Kernel/BlkDev/DskCopy.HC:23` | Refuses to copy a file onto itself (line 28). Compresses or expands the content when only one name ends in `.Z` (line 35, `CopySingleZ` at line 1). Keeps the source's time stamp (lines 65-66). |
| `RedSeaFileWrite` | `Kernel/BlkDev/FileSysRedSea.HC:509` | Overwrites an existing file of the same name without asking, by deleting it before the new data is written (line 521). A failure between the two loses the old file. |
| `Copy(src, dst)` | `Adam/ABlkDev/ADskA.HC:61` | Copies every file of a mask into a directory, or one file to a name. Skips directories silently (line 76). |
| `Move(f1, f2)` | `Adam/ABlkDev/ADskA.HC:94` | `Copy`, then `Del` of the source. Not atomic; a rename costs a full copy. |
| `CopyTree(src, dst)` | `Adam/ABlkDev/ADskA.HC:122` | Refuses a destination inside the source and returns 0 (line 134). |
| `Del(mask, , del_dir)` | `Kernel/BlkDev/DskCopy.HC:82`, `RedSeaFilesDel` at `FileSysRedSea.HC:456` | Marks matching entries deleted and frees their clusters. With `del_dir` it deletes a directory entry without deleting its contents, which stay allocated. |
| `DelTree(mask)` | `Adam/ABlkDev/ADskA.HC:193` | Deletes the files of a tree, then the directories, bottom up. |
| `DirMk(name)` | `Kernel/BlkDev/DskDirB.HC:162` | Fails when the directory exists (line 168) and on an invalid name (line 172). Does not create parents. |
| `Find(needle, mask)` | `Adam/Opt/Utils/Find.HC:145` | A text search over files, the ancestor of `grep` (issue #47), not of `find`. |

The port reproduces these functions in Rust for the compatibility profile, with RedSea on the RAM disk only:

- `klib/src/dsk.rs:11` leaves out FAT32 and every device type but the RAM disk; `klib/src/dsk.rs:16` treats an image as untrusted input.
- `klib/src/dsk/path.rs:47` (`files_find_match`), `klib/src/dsk/path.rs:248` (`file_name_chk`), `klib/src/str.rs:27` (`CHAR_BMP_FILENAME`) and `klib/src/str.rs:335` (`wild_match`) are the name rules and matcher above.
- `klib/src/dsk/file.rs:147` (`cd`), `:217` (`dir_mk`), `:376` (`files_find`), `:594` (`del`) and `:638` (`copy_single`) are the directory and copy operations.
- `kernel/src/ramdisk.rs:1` mounts the RAM disk as drive B. Decision I22 of `docs/RustPort-Plan.md` records that its writes are lost at power-off.

Reuse: the matcher and the name check can serve the RedSea profile of the modern commands. The tree walk of `FilesFind` cannot, because it holds the whole tree in memory and changes the task's directory while it walks (`FileSysRedSea.HC:575-577`). The copy and delete paths cannot be used as they are, because they are not atomic and `Del` with `del_dir` leaks a directory's contents.

## Common rules

### Arguments and options

- Options are single letters after one `-`, and may be combined (`-rf`). `--` ends the options. An operand that starts with `-` follows `--`.
- An unknown option, a missing required operand or a malformed option value is a usage error: one line on standard error, nothing done, exit status 2.
- Operands are byte strings delivered by the shell after its expansion. The commands do not expand globs, `~` or variables themselves. `find -name` is the one place a command interprets a pattern.

### Paths

- `/` separates components. A path that starts with `/` is absolute; any other path is resolved against the process's current directory.
- Resolution is lexical, as in `DirNameAbs`: empty components and `.` are dropped, `..` removes the previous component, and `..` at the root stays at the root. The modern filesystem has no symbolic links until AD8 says otherwise; if it adds them, this rule must be revisited.
- Paths are not trimmed. Leading and trailing spaces are part of a name, unlike `DirNameAbs` and `Cd`, which strip them.
- Drive letters (`B:`) are a compatibility-profile feature. Modern paths have one root; the mount layout belongs to AD8.
- A resolved path longer than 4096 bytes is rejected with `name-too-long`. A component is checked against the filesystem's name rules: on RedSea those of `FileNameChk` above, on the AD8 filesystem whatever it records. A rejected name gives `invalid-name`.
- A name never contains the byte 0x00 or `/`.

### Names, encoding and binary content

- Names are byte sequences. Commands do not require them to be UTF-8 and do not normalise them.
- When a command prints a name, it prints UTF-8 sequences and printable ASCII unchanged and escapes the rest, so each output record stays on one line: a backslash becomes two backslashes, and any byte that is a control character (0x00-0x1F, 0x7F) or part of an invalid UTF-8 sequence becomes a backslash, `x` and two lowercase hexadecimal digits. Spaces are printed unchanged. On RedSea, `char_bmp_filename` already excludes control characters and the backslash, so no RedSea name is escaped except for invalid UTF-8 bytes 0x80-0xFF.
- File content is never interpreted. `cp` and `mv` copy bytes exactly, including a file whose name ends in `.Z`. There is no compression or expansion by name as in `CopySingle`.

### Output

- Standard output carries ordinary text records, one per line, terminated by a line feed (0x0A), with no DolDoc markup, colour or links. A command with nothing to report prints nothing.
- Standard error carries one line per error: `<command>: <path>: <class>`, where `<class>` is a token from the table below, optionally followed by `: ` and a free-text detail. Agents parse the class; the detail is for people.
- Commands write as they go. They do not collect a directory tree before printing (unlike `FilesFind`). A command keeps no output limit of its own; the caller (the shell, or the agent tools of AD15/AD16) bounds what it reads.
- Directory entries are printed in byte order of their names (memcmp order). Directories are not grouped first, unlike `DirEntryCompareName`.

### Errors and exit status

| Class | Meaning |
|---|---|
| `not-found` | A path or one of its parents does not exist. |
| `not-a-directory` | A directory was needed and the path names a file, or a parent component is a file. |
| `is-a-directory` | A file was needed and the path names a directory. |
| `exists` | The destination exists and the command does not replace it. |
| `not-empty` | A directory to be replaced or removed without `-r` has entries. |
| `same-file` | Source and destination resolve to the same entry. |
| `into-self` | A directory would be copied or moved into itself or its own subtree. |
| `invalid-name` | A component breaks the filesystem's name rules. |
| `name-too-long` | The resolved path exceeds 4096 bytes. |
| `refused` | The operand is `/`, `.` or `..` for `rm`, or the root for `mv`. |
| `permission-denied` | The path is outside the process's granted capabilities (AD6, AD16) or on a read-only filesystem. |
| `no-space` | The filesystem has no room. |
| `io-error` | The filesystem or device reported a failure. |
| `cancelled` | The command was cancelled. |

Exit status: 0 when every operand succeeded; 1 when at least one operand failed and the command went on with the others; 2 for a usage error. A cancelled command stops at once and reports the status #44 defines for cancellation. An error on one operand never stops the processing of the remaining operands, except a cancellation.

### Cancellation

- A command checks for cancellation before each directory entry it visits, and between chunks of at most 64 KiB when copying.
- On cancellation it stops, writes nothing further to standard output, writes `cancelled` for the operand in progress to standard error, and exits with the cancellation status.
- `cp` and the copying form of `mv` never leave a partly written file under the destination name. A copy is written to a temporary name in the destination directory and renamed when complete; a cancelled copy removes its temporary file. A replaced file keeps its old content until the rename.
- `rm -r` may have removed part of a tree when cancelled. What remains is consistent: no directory is removed before its entries, and nothing is left allocated without an entry.

### Durability

The commands have no durability of their own; they depend on AD8 for the following, and must be revalidated when AD8 is merged:

1. Rename of an entry within one filesystem is atomic: after a crash, the destination holds either its old or its new content. `mv` within a filesystem and the final step of `cp` rely on it.
2. A command's success means its data reached the filesystem; whether it survives power loss is set by AD8's flush semantics. The commands do not call a flush unless AD8 requires one for that guarantee.
3. Crash recovery after an interrupted `rm -r` or a cross-filesystem `mv` leaves no orphaned allocations.

Until AD8 lands, the only writable store is the RAM disk (decision I22), whose writes are lost at power-off. Tests may run the commands against it, but must not report durability.

## Commands

### `pwd`

`pwd` takes no operands. It prints the absolute, resolved current directory and a line feed. Example: `/w`.

### `cd [DIR]`

`cd` changes the current directory of the shell, so it must be a shell built-in (see reconciliation). Without an operand it goes to the home directory. The operand is resolved as above and must name an existing directory; otherwise the error is `not-found` or `not-a-directory`, and the current directory does not change. Unlike `Cd`, a failure never leaves a partial path, and `cd` never creates directories. `cd ""` is a usage error.

### `ls [-a] [-l] [-d] [PATH...]`

- Without an operand, `ls` lists `.`.
- A directory operand prints its entries' names, in byte order. A file operand, or any operand with `-d`, prints the operand itself as given.
- Names that begin with `.` are left out unless `-a` is given. The entries `.` and `..` are never printed.
- With more than one operand, files are printed first, as one group; each directory then follows as a line `<path>:`, its entries, and an empty line between groups.
- `-l` prints, per record, the type (`d` for a directory, `-` for a file), a space, the size in bytes in decimal, a space, the modification time as `YYYY-MM-DD HH:MM:SS` in UTC, a space and the name. A directory's size is 0. A filesystem without time stamps prints `-` for the time.
- `ls -ld PATH` is the file information command: there is no separate `stat`.
- An empty directory prints nothing and exits 0. The original's `No matching entries` is not printed.

### `find [PATH...] [-name PATTERN] [-type f|d] [-maxdepth N]`

- Without a path, `find` starts at `.`. Each starting path is printed as given, then the entries below it in pre-order, each directory's entries in byte order, each line prefixed with the starting path and `/`.
- Unlike `FilesFind`, entries whose names begin with `.` are printed and descended into. `.` and `..` entries are never visited.
- `-name PATTERN` matches the last component against PATTERN: `*` matches any run of bytes, `?` one byte, and a backslash makes the next byte literal. Matching is case-sensitive and uses full backtracking, so `*?t` matches `a.txt` (the original `WildMatch` does not). `;` lists and `!` exclusions of `FilesFindMatch` are not supported.
- `-type f` keeps files, `-type d` keeps directories. `-maxdepth N` (N ≥ 0) does not descend below depth N; the starting path is depth 0.
- Tests filter what is printed but not what is visited, except `-maxdepth`.
- Memory use is bounded by the depth of the tree and the width of one directory, not by its total size. A tree deeper than 256 levels gives `name-too-long` or a depth error on that branch and `find` continues with the rest.
- An unreadable or denied directory gives its error and `find` continues with its siblings; the exit status is then 1.

### `cp [-r] [-n] SOURCE... DEST`

- With one source, if DEST is an existing directory the copy is `DEST/<last component of SOURCE>`; otherwise DEST is the new name. With several sources, DEST must be an existing directory, else `not-a-directory` and nothing is copied.
- A directory source without `-r` gives `is-a-directory` for that source. With `-r` the tree is copied in pre-order; directories are created before their contents.
- A source that resolves to the destination gives `same-file`. A destination inside a directory source gives `into-self`. Both are checked before anything is written.
- An existing destination file is replaced as described under "Cancellation". With `-n`, an existing destination is skipped without an error. A file never replaces a directory (`is-a-directory`), and a directory never replaces a file (`not-a-directory`).
- Content is copied byte for byte. The new file's modification time is the time of the copy. Other attributes are not copied.

### `mv SOURCE... DEST`

- Destination rules are those of `cp`; directories move without an option.
- Within one filesystem, `mv` renames, atomically by Durability rule 1. Across filesystems, it copies as `cp -r` does and removes the source only after the whole copy succeeded. A failure leaves the source in place.
- `same-file`, `into-self` and moving the root (`refused`) are checked before anything changes.
- A directory replaces an existing destination directory only when that directory is empty; otherwise `not-empty`.

### `rm [-r] [-f] PATH...`

- A file operand is removed. A directory operand without `-r` gives `is-a-directory`. With `-r` the tree is removed bottom up, and an entry that cannot be removed leaves its parent in place.
- The operands `/`, `.` and `..`, and any operand resolving to `/` or to an ancestor of the current directory, are `refused`.
- `-f` suppresses `not-found` and its status; every other error is still reported.
- Unlike `Del` with `del_dir`, removing a directory never leaves its contents allocated.

### `mkdir [-p] DIR...`

- Each operand is created. An existing entry gives `exists`; a missing parent gives `not-found`.
- With `-p`, missing parents are created and an existing directory is not an error; an existing file in the path still gives `not-a-directory`.
- The name of each created component is checked first and gives `invalid-name` when the filesystem refuses it.

## Fixtures

These rows are acceptance tests to automate once the commands exist. Every row starts from the tree F0, with the current directory `/w`. `<t>` stands for a modification time and `<cancel>` for the cancellation status of #44. A row marked RedSea applies only where the RedSea name rules hold; under the AD8 filesystem the same row uses that filesystem's documented limit.

Tree F0 (contents in C-string notation):

```
/w/.hidden            "h\n"
/w/a.txt              "alpha\n"
/w/b.bin              "\x00\xff\n"
/w/empty/             (empty directory)
/w/sub/c.txt          "c\n"
/w/sub/deep/d.txt     "d\n"
/w/with space.txt     "x\n"
```

| ID | Command | Standard output | Standard error class | Status | State afterwards |
|---|---|---|---|---|---|
| F1 | `pwd` | `/w` | none | 0 | unchanged |
| F2 | `cd sub/deep; pwd` | `/w/sub/deep` | none | 0 | cwd `/w/sub/deep` |
| F3 | `cd ../../..; pwd` | `/` | none | 0 | `..` at the root stays at the root |
| F4 | `cd missing; pwd` | `/w` | `not-found` from `cd` | 1, then 0 | cwd unchanged |
| F5 | `cd a.txt` | none | `not-a-directory` | 1 | cwd unchanged |
| F6 | `ls` | `a.txt`, `b.bin`, `empty`, `sub`, `with space.txt` | none | 0 | |
| F7 | `ls -a` | `.hidden`, then the lines of F6 | none | 0 | |
| F8 | `ls empty` | none | none | 0 | |
| F9 | `ls missing a.txt` | `a.txt` | `not-found` for `missing` | 1 | |
| F10 | `ls -ld "with space.txt" empty` | `- 2 <t> with space.txt`, `d 0 <t> empty` | none | 0 | |
| F11 | `find . -type f` | `./.hidden`, `./a.txt`, `./b.bin`, `./sub/c.txt`, `./sub/deep/d.txt`, `./with space.txt` | none | 0 | |
| F12 | `find sub -name "*.txt"` | `sub/c.txt`, `sub/deep/d.txt` | none | 0 | |
| F13 | `find . -maxdepth 1 -name "*?t"` | `./a.txt`, `./with space.txt` | none | 0 | backtracking match; the original `WildMatch` finds neither |
| F14 | `find empty` | `empty` | none | 0 | |
| F15 | `find missing .` | the lines of `find .` | `not-found` for `missing` | 1 | |
| F16 | `cp a.txt new.txt` | none | none | 0 | `/w/new.txt` holds `"alpha\n"` |
| F17 | `cp b.bin sub` | none | none | 0 | `/w/sub/b.bin` holds the three bytes of `b.bin` |
| F18 | `cp a.txt ./a.txt` | none | `same-file` | 1 | unchanged |
| F19 | `cp sub dst` | none | `is-a-directory` | 1 | no `/w/dst` |
| F20 | `cp -r sub copy` | none | none | 0 | `/w/copy/c.txt`, `/w/copy/deep/d.txt` as in `sub` |
| F21 | `cp -r sub sub/deep` | none | `into-self` | 1 | unchanged |
| F22 | `cp a.txt sub/c.txt` | none | none | 0 | `/w/sub/c.txt` holds `"alpha\n"` |
| F23 | `cp -n a.txt sub/c.txt` | none | none | 0 | `/w/sub/c.txt` still holds `"c\n"` |
| F24 | `cp a.txt b.bin new.txt` | none | `not-a-directory` | 1 | no `/w/new.txt` |
| F25 | `mv "with space.txt" "two words.txt"` | none | none | 0 | `/w/two words.txt` holds `"x\n"`; source gone |
| F26 | `mv sub sub/deep` | none | `into-self` | 1 | unchanged |
| F27 | `mv a.txt empty` | none | none | 0 | `/w/empty/a.txt`; no `/w/a.txt` |
| F28 | `rm empty` | none | `is-a-directory` | 1 | unchanged |
| F29 | `rm -r empty sub` | none | none | 0 | no `/w/empty`, no `/w/sub` |
| F30 | `rm missing` | none | `not-found` | 1 | unchanged |
| F31 | `rm -f missing a.txt` | none | none | 0 | no `/w/a.txt` |
| F32 | `rm -r /` and `rm -r ..` | none | `refused` for each | 1 | unchanged |
| F33 | `mkdir empty` | none | `exists` | 1 | unchanged |
| F34 | `mkdir -p empty x/y` | none | none | 0 | `/w/x/y/` exists |
| F35 | `mkdir x/y` | none | `not-found` | 1 | no `/w/x` |
| F36 | `mkdir "bad*name"` (RedSea) | none | `invalid-name` | 1 | unchanged |
| F37 | `mkdir` with a 38-byte name (RedSea) | none | `invalid-name` | 1 | unchanged; a 37-byte name succeeds |
| F38 | `ls -x` | none | usage line | 2 | unchanged |
| F39 | `cp a.txt /denied/x`, where `/denied` lies outside the granted capability | none | `permission-denied` | 1 | nothing written; needs AD6/AD16 |
| F40 | `rm -r sub` where `sub/deep/d.txt` is denied | none | `permission-denied` for `sub/deep/d.txt` | 1 | `sub/c.txt` removed; `sub`, `sub/deep` and `d.txt` remain |
| F41 | `cp big dst`, `big` 64 MiB, cancelled after the first chunk | none | `cancelled` | `<cancel>` | no `/w/dst`, no temporary file |
| F42 | `cp big a.txt`, cancelled after the first chunk | none | `cancelled` | `<cancel>` | `/w/a.txt` still holds `"alpha\n"` |
| F43 | `find . -type f` over a generated tree of 10,000 files at depths up to 8 | 10,000 lines, in the order of the `find` rule | none | 0 | memory stays within the bound of the `find` rule |
| F44 | `find .` over a 10,000-entry tree, cancelled after 100 lines | at most the lines printed before the cancellation | `cancelled` | `<cancel>` | |
| F45 | `ls` in a directory holding a name with bytes `61 FF 62` (RedSea) | `a\xffb` (backslash, `x`, `ff`) | none | 0 | |

## Reconciliation with the shell contract

When #44 is merged, each of these points is checked against its accepted contract, and this document is changed where the two disagree:

1. Glob expansion of operands, including unmatched patterns, hidden names and escaping, is the shell's. This contract assumes commands receive expanded operands. The `find -name` pattern syntax should match the shell's glob syntax.
2. Quoting delivers names with spaces as single operands (fixtures F10, F25).
3. `cd` is a shell built-in and the current directory belongs to the shell process; how a child inherits it is the shell's.
4. `~` expansion and the home directory are the shell's.
5. The stream model (standard input, output and error) and the exit status of a cancelled command (`<cancel>`) come from #44, as does how cancellation reaches a command.
6. If #44 sets a common option or usage-error convention, this contract adopts it instead of the one in "Arguments and options".

## Not covered

- Full GNU or POSIX option compatibility, which AD10 does not promise.
- Symbolic links, ownership and permission bits beyond the capability check, and attribute-preserving copies.
- Compatibility-profile behaviour: the HolyC functions `Dir`, `Cd`, `Copy`, `Move`, `Del`, `DelTree` and `DirMk` keep their original behaviour there.
