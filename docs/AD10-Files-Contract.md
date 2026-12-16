# AD10 file commands: behavior contract

This document specifies how the modern-profile commands `pwd`, `cd`, `ls`, `find`, `cp`, `mv`, `rm` and `mkdir` behave, issue #46 (AD10-files). They are implemented as one Rust application, `tools/apps/files.rs`, on the SDK (D15), installed under each command name and acting by the name it was launched as; `cd` is the AD9 shell's built-in. Section "Version 1" lists where the implementation narrows the contract to what the file service of AD7 and AD8 holds, and decision I70 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. `py -I tools/scripts/test_ad10_files.py` tests them in a QEMU boot.

The text commands of AD10 (`cat`, `grep`, `head`, `tail`, `wc`, `sort`, `uniq`, `diff`) belong to issue #47 and are not specified here. Reading file contents is therefore covered only as far as `cp` and `mv` need it.

## Relation to the services

The commands run under the shell of [AD9-Shell-Contract.md](AD9-Shell-Contract.md) (issue #44). That contract owns the command line, and this document does not restate it. Section "Relation to the shell contract" lists the shell rules the commands depend on. The file service of [AD7-Services.md](AD7-Services.md) and [AD8-Install.md](AD8-Install.md) is the filesystem: its name rules, its atomic replacement of a file at close and its journal (I59) settle what "Durability" below assumes.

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
| `FileNameChk(name)` | `Kernel/BlkDev/DskStrA.HC:249` | `.` and `..` are valid. Otherwise a name is at most 37 bytes (`CDIR_FILENAME_LEN` 38 with the terminator, `Kernel/KernelA.HH:2519`) of the set `char_bmp_filename` (`Kernel/StrA.HC:345`): bytes 0x20-0x7E except `"`, `*`, `+`, `/`, `:`, `;`, `<`, `=`, `>`, `?`, `\` and `\|`, plus bytes 0x80-0xFF. Space is allowed. |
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

Reuse: only the name check (`file_name_chk` with `CHAR_BMP_FILENAME`) can serve the RedSea profile of the modern commands as it is. The matcher cannot. `wild_match` retries only the last `*` (see the shell contract's "Relation to existing code") and has no escape, and `files_find_match` adds `;` lists and `!` exclusions that `find -name` does not accept. `find -name` therefore needs a new matcher with complete backtracking and backslash escapes. The tree walk of `FilesFind` cannot, because it holds the whole tree in memory and changes the task's directory while it walks (`FileSysRedSea.HC:575-577`). The copy and delete paths cannot be used as they are, because they are not atomic and `Del` with `del_dir` leaks a directory's contents.

## Common rules

### Arguments and options

- Operands are byte strings as the shell delivers them, after variable substitution, glob expansion and quote removal. The commands do not expand globs or variables themselves. The shell has no tilde expansion (an unquoted leading `~` is reserved syntax), so `~` in an operand is an ordinary name byte. `find -name` is the only place where a command interprets a pattern.
- Options are single letters after one `-`, and may be combined (`-rf`). `--` ends the options. An operand that starts with `-` follows `--`. The shell contract sets no option convention, so this one is AD10's.
- An unknown option, a missing required operand or a malformed option value is a usage error: one line on standard error, nothing done, exit status 2. The shell's own errors also use status 2, but they carry the `shell: ` prefix and no command starts, as the shell contract's "Exit status" section describes.

### Paths

- `/` separates components. A path that starts with `/` is absolute; any other path is resolved against the current directory the command received from the shell when it started (shell contract, "Current directory").
- Resolution is lexical, with the same normalisation as the shell's `cd` (and the original `DirNameAbs`): empty components and `.` are dropped, `..` removes the previous component, and `..` at the root stays at the root. This is correct only while the filesystem has no symbolic links; #43 decides that (shell contract, "Required services", #43 item 4).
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
- Commands write as they go. They do not collect a directory tree before printing (unlike `FilesFind`). A command keeps no output limit of its own. The caller bounds what it reads: in a sequential pipeline the shell stops a stage at 1 MiB of output with status 132 (shell contract, "Limits"), and the agent tools of AD15 and AD16 set their own limits.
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
| `too-deep` | A directory lies at the depth limit of "Tree traversal" and is not read. |
| `refused` | The operand of `rm` resolves to `/`, to the current directory or to one of its ancestors, or the operand of `mv` is the root. |
| `permission-denied` | The path is outside the process's granted capabilities (AD6, AD16) or on a read-only filesystem. |
| `no-space` | The filesystem has no room. |
| `io-error` | The filesystem or device reported a failure. |
| `cancelled` | The command was cancelled. |

Exit status: a command exits with 0 when every operand succeeded, 1 when at least one operand or entry failed and the command went on with the others, and 2 for a usage error. It never exits with any other value. The shell maps these values, and its own outcomes (126, 127, 130, 131, 132), as its "Exit status" table defines. An error on one operand, or on one entry of a tree, never stops the processing of the remaining operands and entries. The exceptions are checks that this document says run "before anything is written"; those refuse the whole operand.

### Tree traversal

`find`, `cp -r`, `mv` across filesystems and `rm -r` walk trees with the same rules:

- The starting operand is at depth 0, and its entries are at depth 1. A directory at depth 256 is never read. The command reports `too-deep` for it once, whether or not it has entries, and goes on with its siblings; the status is then 1. `find` still prints that directory. `cp -r` does not create it, and `rm -r` does not remove it, so its ancestors remain. With `find -maxdepth N` and N < 256, the limit is never reached and no error is reported.
- An entry whose resolved path would exceed 4096 bytes is not processed, and gives `name-too-long`. The command goes on with its siblings and the status is 1.
- An entry that cannot be read or is denied gives its error, and the walk goes on with its siblings. The status is 1.
- Memory use is bounded by the depth limit and the width of one directory, not by the size of the tree.

### Cancellation

Cancellation reaches the command through the process service, and the shell reports status 130 whatever the command exits with (shell contract, "Cancellation" and "Exit status"). The shell contract's grace period and forced termination apply. These are the command's own obligations within that period:

- A command checks for cancellation before each directory entry it visits, and between chunks of at most 64 KiB when copying.
- On cancellation it stops and writes nothing further to standard output. It writes `cancelled` for the operand in progress to standard error, cleans up as below, and exits. Its exit value is not used.
- A command that is terminated by force after the grace period cannot clean up. The guarantees below therefore rest on the order of its writes, not on the cleanup step.
- `cp` never leaves a partly written file under the destination name. A file is written to a temporary name in its destination directory and renamed when complete; a cancelled copy removes its temporary file. A replaced file keeps its old content until the rename. After forced termination, the temporary file can remain; its name starts with `.` so that the shell's globs skip it, and its recovery belongs to AD8.
- `cp -r` cancelled part of the way through keeps the entries it has completed, each of them whole, and its directories created so far. It does not roll back.
- `mv` across filesystems follows the two phases under `mv`: a cancellation in the copy phase leaves the source whole and the destination as it was before the command (absent if it was absent, the replaced file or empty directory unchanged if one existed); a cancellation in the removal phase leaves the destination whole and part of the source.
- `rm -r` may have removed part of a tree when cancelled. What remains is consistent: no directory is removed before its entries, and nothing is left allocated without an entry.

### Durability

The commands have no durability of their own; they depend on the file service of AD8 for the following:

1. Rename of an entry within one filesystem is atomic: after a crash, the destination holds either its old or its new content. `mv` within a filesystem and the final step of `cp` rely on it.
2. A command's success means its data reached the filesystem; whether it survives power loss is set by AD8's flush semantics. The commands do not call a flush unless AD8 requires one for that guarantee.
3. Crash recovery after an interrupted `rm -r` or a cross-filesystem `mv` leaves no orphaned allocations.

In version 1 each holds through the journal (I59): `file_rename` and the close of a write handle are each one transaction, `file_remove` frees a file's blocks in the transaction that removes its entry, and a commit reaches the disk before the call returns. The QEMU scenario does not cut power during a command; the journal's own crash tests (AD8) cover the transactions these calls make.

## Commands

### `pwd`

`pwd` takes no operands. It prints the absolute, resolved current directory and a line feed. Example: `/w`.

### `cd`

`cd` is a shell built-in, defined in the shell contract ("Current directory", "Built-ins"), and this document does not specify it. Unlike the original `Cd`, the built-in never leaves a partial path after a failure and never creates directories. Fixtures F2 to F5 check it together with `pwd`.

### `ls [-a] [-l] [-d] [PATH...]`

- Without an operand, `ls` lists `.`.
- A directory operand prints its entries' names, in byte order. A file operand, or any operand with `-d`, prints the operand itself as given.
- Names that begin with `.` are left out unless `-a` is given, which matches the shell's hidden-name glob rule. The entries `.` and `..` are never printed.
- Operands are taken in the order given; `ls` does not sort them. An operand that fails prints its error and nothing on standard output.
- With `-d`, each operand gives one record, in operand order, without headers.
- Without `-d` and with more than one operand, the file operands come first, one record each, in operand order. Each directory operand then follows in operand order, as a line `<path>:` and its entries. Groups are separated by one empty line. With a single operand there is no header.
- `-l` prints, per record, the type (`d` for a directory, `-` for a file), a space, the size in bytes in decimal, a space, the modification time as `YYYY-MM-DD HH:MM:SS` in UTC, a space and the name. A directory's size is 0. A filesystem without time stamps prints `-` for the time.
- `ls -ld PATH` is the file information command: there is no separate `stat`.
- An empty directory prints nothing and exits 0. The original's `No matching entries` is not printed.

### `find [PATH...] [-name PATTERN] [-type f|d] [-maxdepth N]`

- Without a path, `find` starts at `.`. Each starting path is printed as given, then the entries below it in pre-order, each directory's entries in byte order, each line prefixed with the starting path and `/`.
- Unlike `FilesFind`, entries whose names begin with `.` are printed and descended into. `.` and `..` entries are never visited.
- `-name PATTERN` matches the last component against PATTERN with the shell's glob rules 2 and 3: `*` matches any run of bytes, `?` matches one byte, matching is complete, and comparison is byte for byte and case sensitive. So `*?t` matches `a.txt`, which the original `WildMatch` does not. A backslash in PATTERN makes the next byte literal. PATTERN reaches `find` after the shell's quote removal, so it must be quoted (`find . -name '*.txt'`); otherwise the shell expands it or rejects it as unmatched.
- Differs from the shell's globs: the hidden-name rule (rule 4) does not apply, so `*` matches `.hidden`. `find` lists everything, as POSIX `find -name` does. A `[` in PATTERN is a usage error, status 2, so that bracket expressions stay reserved in both places. The `;` lists and `!` exclusions of `FilesFindMatch` are not supported.
- `-type f` keeps files, `-type d` keeps directories. `-maxdepth N` (N ≥ 0) does not descend below depth N; the starting path is depth 0.
- Tests filter what is printed but not what is visited, except `-maxdepth`.
- Depth, path length, unreadable directories and memory follow "Tree traversal".

### `cp [-r] [-n] SOURCE... DEST`

- With one source, if DEST is an existing directory the copy is `DEST/<last component of SOURCE>`; otherwise DEST is the new name. With several sources, DEST must be an existing directory, else `not-a-directory` and nothing is copied.
- A directory source without `-r` gives `is-a-directory` for that source. With `-r` the tree is copied in pre-order, under "Tree traversal"; directories are created before their contents.
- A source that resolves to the destination gives `same-file`. Lexical comparison of resolved paths suffices while there are no links; otherwise the check needs file identity from #43 (shell contract, #43 item 6). For a recursive copy, `into-self` means the resolved target lies below the source or is its ancestor. An existing destination directory contributes the source basename to the target. Both are checked for each source before anything is written for it.
- Collisions are decided entry by entry, for the top-level target and for every entry below it:
  - A file onto an existing file replaces it as described under "Cancellation". With `-n` the existing file is kept and no error is reported.
  - A directory onto an existing directory merges: the existing directory is kept, the source's entries are copied into it under these same rules, and entries that only the destination has are left untouched. `-n` does not stop a merge; it applies to the files inside.
  - A file onto an existing directory gives `is-a-directory`, and a directory onto an existing file gives `not-a-directory`. That entry, and for a directory its whole subtree, is skipped; the copy goes on with the siblings and the status is 1.
- A failure on one entry (`no-space`, `io-error`, `permission-denied`) skips that entry and, for a directory, its subtree. The copy goes on with the siblings and the status is 1. Entries copied before the failure stay. `cp` does not roll back.
- Content is copied byte for byte. The new file's modification time is the time of the copy. Other attributes are not copied.

### `mv SOURCE... DEST`

- Destination rules are those of `cp`; directories move without an option.
- `same-file`, `into-self` and moving the root (`refused`) are checked before anything changes.
- A file replaces an existing destination file. A directory replaces an existing destination directory only when that directory is empty; otherwise the result is `not-empty` and nothing changes. `mv` never merges. A file onto a directory gives `is-a-directory`, and a directory onto a file gives `not-a-directory`.
- Within one filesystem, `mv` renames, atomically by Durability rule 1.
- Across filesystems, `mv` works in two phases:
  1. **Copy.** The source is copied, under the rules of `cp -r`, to a temporary name that starts with `.` in the destination directory. The temporary name is then renamed to the final name; that rename, atomic by Durability rule 1, is the only step that touches an existing destination. If any entry fails, or the command is cancelled, before the rename, `mv` removes the temporary copy. The source stays whole, and the destination stays as it was: absent if it was absent, and an existing file or empty directory unchanged. The status is 1 (or 130 when cancelled). After forced termination, the temporary copy can remain, as for `cp`, and the destination is still unchanged.
  2. **Removal.** After the rename, the source is removed under the rules of `rm -r`. If an entry cannot be removed, the destination stays whole, and the source keeps that entry and its ancestors; the error names the entry and the status is 1. A cancellation in this phase gives the same two trees with status 130. `mv` never removes the destination to undo a partial removal.

### `rm [-r] [-f] PATH...`

- A file operand is removed. A directory operand without `-r` gives `is-a-directory`. With `-r` the tree is removed bottom up, under "Tree traversal", and an entry that cannot be removed leaves its parent in place.
- An operand that resolves to `/`, to the current directory or to one of its ancestors is `refused` before anything is removed. This covers `.`, `./`, `..` and the absolute form of the current directory (`/w` when the current directory is `/w`). The check is lexical, on the resolved path.
- `-f` suppresses `not-found` and its status; every other error is still reported. `-f` cannot silence an unmatched glob: in `rm -f *.bak` with no backups, the shell fails with status 2 before `rm` starts (shell contract, glob rule 9). To remove such files when present, use `find . -maxdepth 1 -name '*.bak'` and pass its result on.
- Unlike `Del` with `del_dir`, removing a directory never leaves its contents allocated.

### `mkdir [-p] DIR...`

- Each operand is created. An existing entry gives `exists`; a missing parent gives `not-found`.
- With `-p`, missing parents are created and an existing directory is not an error; an existing file in the path still gives `not-a-directory`.
- The name of each created component is checked first and gives `invalid-name` when the filesystem refuses it.

## Fixtures

The AD10 supervisor takes a snapshot and a confined writer changes one file to different bytes of the same length and creates another. [Call 60](AD7-Services.md#conditional-file-changes) rejects stale replacement, deletion and creation. The controls cover a mismatch beyond the first 4 KiB, empty versus absent, invalid pointers and sizes, confinement, live RAM and a full drive followed by a successful change.

An identical-byte rewrite still matches. Stale content returns `E_EXIST` even when the replacement would exceed available space or journal capacity. A matching-length extent marked free returns `E_IO` before the byte comparison. Separate call 40 and call 60 boots interrupt a staged root relocation, check the unchanged volume and empty journal header, then remount and retry.

These rows are the acceptance target; section "Version 1" says which run today and how. Every row starts from the tree F0, with the current directory `/w`. Each command is one shell command line, written as the shell contract's syntax requires. Where a row has several lines, they are separated by `/` in the table and run in order. The status is the shell's `$?`. `<t>` stands for a modification time. The trees `/g` (F43, F44) and `/t` (F44a to F44c) are generated for their rows. `big` (F27b2, F41, F42) is a generated 64 MiB file in `/w`. `/m` (F27b to F27d, including F27b1 to F27b3) is a second, separately mounted filesystem, so those rows wait for AD8 to provide one. A row marked RedSea applies only where the RedSea name rules hold; under the AD8 filesystem the same row uses that filesystem's documented limit.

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
| F2 | `cd sub/deep` / `pwd` | `/w/sub/deep` | none | 0, then 0 | cwd `/w/sub/deep` |
| F3 | `cd ../../..` / `pwd` | `/` | none | 0, then 0 | `..` at the root stays at the root |
| F4 | `cd missing` / `pwd` | `/w` | shell built-in diagnostic | 1, then 0 | cwd unchanged |
| F5 | `cd a.txt` / `pwd` | `/w` | shell built-in diagnostic | 1, then 0 | cwd unchanged |
| F6 | `ls` | `a.txt`, `b.bin`, `empty`, `sub`, `with space.txt` | none | 0 | |
| F7 | `ls -a` | `.hidden`, then the lines of F6 | none | 0 | |
| F8 | `ls empty` | none | none | 0 | |
| F9 | `ls missing a.txt` | `a.txt` | `not-found` for `missing` | 1 | |
| F10 | `ls -ld "with space.txt" empty` | `- 2 <t> with space.txt`, `d 0 <t> empty` (operand order, no headers) | none | 0 | |
| F10a | `ls sub a.txt empty` | `a.txt`, an empty line, `sub:`, `c.txt`, `deep`, an empty line, `empty:` | none | 0 | files first; directories in operand order |
| F11 | `find . -type f` | `./.hidden`, `./a.txt`, `./b.bin`, `./sub/c.txt`, `./sub/deep/d.txt`, `./with space.txt` | none | 0 | |
| F12 | `find sub -name '*.txt'` | `sub/c.txt`, `sub/deep/d.txt` | none | 0 | |
| F13 | `find . -maxdepth 1 -name '*?t'` | `./a.txt`, `./with space.txt` | none | 0 | backtracking match; the original `WildMatch` finds neither |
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
| F24a | `mkdir -p dst/sub` / `cp a.txt dst/sub/c.txt` / `cp a.txt dst/sub/keep.txt` / `cp -r sub dst` | none | none | 0 for each | merge: `dst/sub/c.txt` holds `"c\n"`, `dst/sub/keep.txt` holds `"alpha\n"`, `dst/sub/deep/d.txt` holds `"d\n"` |
| F24b | as F24a, but the last line is `cp -rn sub dst` | none | none | 0 for each | `dst/sub/c.txt` still holds `"alpha\n"`; `dst/sub/deep/d.txt` copied |
| F24c | `mkdir -p dst/sub/c.txt` / `cp -r sub dst` | none | `is-a-directory` for `dst/sub/c.txt` | 0, then 1 | `dst/sub/c.txt` stays an empty directory; `dst/sub/deep/d.txt` copied |
| F25 | `mv "with space.txt" "two words.txt"` | none | none | 0 | `/w/two words.txt` holds `"x\n"`; source gone |
| F26 | `mv sub sub/deep` | none | `into-self` | 1 | unchanged |
| F27 | `mv a.txt empty` | none | none | 0 | `/w/empty/a.txt`; no `/w/a.txt` |
| F27a | `mkdir -p x/sub` / `cp a.txt x/sub/z` / `mv sub x` | none | `not-empty` for `x/sub` | 0, 0, then 1 | unchanged: `sub` whole, `x/sub/z` kept |
| F27b | `mv sub /m/sub`, `/m` on a second filesystem with too little room for `sub` | none | `no-space` | 1 | `sub` whole; no `/m/sub` and no temporary entry in `/m` |
| F27b1 | `mv a.txt /m/t.txt`, `/m/t.txt` holding `"old\n"`, `/m` with too little room for the copy | none | `no-space` | 1 | `/w/a.txt` whole; `/m/t.txt` still holds `"old\n"`; no temporary entry in `/m` |
| F27b2 | `mv big /m/t.txt`, `/m/t.txt` holding `"old\n"`, cancelled after the first chunk | none | `cancelled` | 130 | `/w/big` whole; `/m/t.txt` still holds `"old\n"`; no temporary entry in `/m` |
| F27b3 | `mv sub /m/e`, `/m/e` an existing empty directory, cancelled during the copy phase | none | `cancelled` | 130 | `/w/sub` whole; `/m/e` still exists and is empty |
| F27c | `mv sub /m/sub`, `/m` on a second filesystem, `sub/deep/d.txt` cannot be removed | none | `permission-denied` for `sub/deep/d.txt` | 1 | `/m/sub` whole; `/w/sub/deep/d.txt` with its parents `sub/deep` and `sub` remains; `sub/c.txt` removed |
| F27d | `mv sub /m/sub`, `/m` on a second filesystem, cancelled after the rename and before the removal finishes | none | `cancelled` | 130 | `/m/sub` whole; part of `/w/sub` remains, consistent as for `rm -r` |
| F28 | `rm empty` | none | `is-a-directory` | 1 | unchanged |
| F29 | `rm -r empty sub` | none | none | 0 | no `/w/empty`, no `/w/sub` |
| F30 | `rm missing` | none | `not-found` | 1 | unchanged |
| F31 | `rm -f missing a.txt` | none | none | 0 | no `/w/a.txt` |
| F32 | `rm -r /` / `rm -r ..` | none | `refused` for each | 1, then 1 | unchanged |
| F32a | `rm -r /w` / `rm -r ./` / `rm -r sub/..` | none | `refused` for each | 1, 1, then 1 | unchanged; each resolves to the current directory |
| F33 | `mkdir empty` | none | `exists` | 1 | unchanged |
| F34 | `mkdir -p empty x/y` | none | none | 0 | `/w/x/y/` exists |
| F35 | `mkdir x/y` | none | `not-found` | 1 | no `/w/x` |
| F36 | `mkdir "bad*name"` (RedSea) | none | `invalid-name` | 1 | unchanged |
| F37 | `mkdir` with a 38-byte name (RedSea) | none | `invalid-name` | 1 | unchanged; a 37-byte name succeeds |
| F38 | `ls -x` | none | usage line | 2 | unchanged |
| F39 | `cp a.txt /denied/x`, where `/denied` lies outside the granted capability | none | `permission-denied` | 1 | nothing written; needs AD6/AD16 |
| F40 | `rm -r sub` where `sub/deep/d.txt` is denied | none | `permission-denied` for `sub/deep/d.txt` | 1 | `sub/c.txt` removed; `sub`, `sub/deep` and `d.txt` remain |
| F41 | `cp big dst`, `big` 64 MiB, cancelled after the first chunk | none | `cancelled` | 130 | no `/w/dst`, no temporary file |
| F42 | `cp big a.txt`, cancelled after the first chunk | none | `cancelled` | 130 | `/w/a.txt` still holds `"alpha\n"` |
| F43 | `find /g -type f >list`, where `/g` is a generated tree of exactly 10,000 files at depths 1 to 8 and nothing else, outside `/w` | none; `/w/list` holds exactly the 10,000 paths, each starting with `/g/`, in the order of the `find` rule | none | 0 | `list` lies outside the traversal root, so it is not listed; memory stays within the bound of "Tree traversal" |
| F44 | `find /g`, cancelled after 100 lines | at most the lines printed before the cancellation | `cancelled` | 130 | |
| F44a | `find /t`, where `/t` is a generated chain of 300 nested directories `/t/d/d/...` | 257 lines: `/t` and the directories at depths 1 to 256 | `too-deep` for the directory at depth 256 | 1 | |
| F44b | `find /t -maxdepth 10` | 11 lines | none | 0 | the limit is not reached |
| F44c | `rm -r /t` | none | `too-deep` for the directory at depth 256 | 1 | `/t` and its directories at depths 1 to 256 remain |
| F45 | `ls` in a directory holding a name with bytes `61 FF 62` (RedSea) | `a\xffb` (backslash, `x`, `ff`) | none | 0 | |

## Version 1

The implementation of #46 (decision I70) meets the contract with the services of AD6 to AD9 and two calls of its own, narrowed as follows. The fixtures above are the target; the QEMU scenario below is what runs today.

| Subject | Version 1 |
|---|---|
| Image | `tools/apps/files.rs`, one image installed as `pwd`, `ls`, `find`, `cp`, `mv`, `rm` and `mkdir`; the first argument selects the command. It includes the shell's `klib::shell` by path for `join` (the lexical resolution of "Paths") and `matches` (the complete glob match `find -name` uses, with a backslash making the next byte literal) |
| Tree | `/` is the service root. Its directories are projects. [AD7](AD7-Services.md) allows up to eight components and 75 bytes below `/`. `find`, `cp -r` and `rm -r` traverse nested directories. |
| Denied paths | AD16 applies to both endpoints of a rename. Shell commands resolve paths before the kernel checks their spelling and authority. |
| Names | AD7's rule: 1 to 37 bytes of `A-Z a-z 0-9 _ . -`, no leading dot, no `.Z` (`klib::app::name`). File and nested directory names may also hold spaces, not at its start or end (`klib::app::file`), so that names such as `with space.txt` work; a top-level directory (a project) and an installed application keep the rule without spaces, so `mkdir "two words"` is `invalid-name`. A name the service refuses is `invalid-name` where a call is made with it (`mkdir`, `cp` and `mv` destinations), and `not-found` where it is only looked up (`ls`, `find`, sources), since no entry can have it. There are no hidden names on drive C, so `-a` changes nothing there; the code still follows the rule. Printed names are escaped as "Names, encoding and binary content" says, which on this service never applies |
| `ls -l` | The size is the file's length, read through `file_open`; the service exposes no time, so the time is `-`. A file over 4 MiB (`FILE_MAX`), which only compatibility code can write, is `io-error` |
| Files | A file is at most 4 MiB (`FILE_MAX`, 64 KiB before X1); a larger source is `io-error`. `cp` reads the source whole, 64 KiB a read, and writes the destination through one write handle, which the kernel puts on drive C at close in one journal transaction or not at all, so no temporary name is needed: a cancelled or failed copy leaves the destination old or absent |
| Calls | Call 32 removes a file or an empty directory. A nonempty directory gives `E_EXIST`, including when a hidden entry remains. Call 33 renames in place or moves a file of up to 4 MiB between directories in one transaction. A missing source or destination parent gives `E_NOENT`. A directory cannot replace or be replaced by another entry (`E_EXIST`). Changing a directory’s parent gives `E_INVAL`. Removing or renaming a project with history gives `E_RIGHTS`. Before lengthening a directory name, the service checks up to 4,096 descendants. Too many entries, an invalid entry or a resulting path over 75 bytes gives `E_LIMIT` before any change. |
| `mv` | One atomic `file_rename`. A directory can change its name within its parent. The command reports `permission-denied` if a directory would change parents. |
| `mkdir -p` | Creates each missing directory in order. Existing directories succeed. An existing file gives `not-a-directory`. |
| Cancellation | The shell's cancel ends a command at once (`process_cancel`, AD9 "Version 1"), so the command's own cleanup never runs and every guarantee rests on the order of its writes: each file replaced in one transaction at close, each `file_remove` and `file_rename` one transaction, and `rm -r` removing a directory's files before the directory. `cp -r` cancelled keeps the files it completed, each whole |
| Not implemented | Time stamps, links and attributes; a second filesystem (F27b to F27d); paths beyond eight components or 75 bytes (F43, F44a to F44c as written), files over 4 MiB (F27b2, F41, F42 with a 64 MiB `big`) |

### Evidence

`test_ad10_files.py` installs the commands, the AD9 tool as `args` and `cat`, and makes `/w` with `a.txt`, `b.bin` (`00 FF 0A`) and `with space.txt`, `/sub` with `c.txt` and `d.txt`, the empty `/empty`, and `/t0` to `/t7` with 50 files of 4,000 bytes each. The session first checks the refusals and results of calls 32 and 33 on a scratch project (unmapped buffers, missing names, a project with an entry, `..` and a missing three-part path, a project moved into a project or onto a file, a file onto a project, a dot name, a move across directories that replaces a file, a rename to the same path, a rename to a name with a space and back through the service's directory, a project renamed to a name with a space, a project with a checkpoint removed and renamed), then types 97 lines into the shell and compares everything it writes. An ancestor-target copy must fail before writing anything, leave two distinct source files unchanged and create no target file. The lines cover `pwd` before and after `cd`; `ls` of files, of an empty directory, of several operands with headers, `-ld` with a name with spaces, `-l` and a missing operand; `find` with `-name` (a backtracking match and an escaped dot), `-type`, `-maxdepth` and a missing start; large traversals of 400 files and 10 files counted by the session; `cp` of a file, into a directory, onto itself, of a directory without `-r`, with `-r`, into itself, into a project and through a nested tree, onto a file with and without `-n`, and with several sources onto a file; `cp`, `cat` and `rm` of names with spaces; `mv` with spaces, into a directory, of a project, into itself, to depth 2 and across directories replacing a file; `rm` of a directory without `-r`, of two trees, of missing names with and without `-f`, and of `/`, `..`, the current directory and `./`; `mkdir` of an existing directory, with `-p`, at depth 2, under a missing parent, with a refused name and with names of 38 and 37 bytes; an unknown option (status 2); three missing nested paths and `rm -r` of a project with a checkpoint (status 1); `rm -r /t1` cancelled before it runs (status 130, all 50 files left); `cp -r /t0 /c0` cancelled once `/c0` exists (status 130; the session finds `c0` holding fewer than 50 files, each equal to its source); `rm -r /t2` cancelled once `/t2` holds fewer than 50 files (status 130; `t2` still exists and every file left is whole), then run again to the end (status 0, `t2` gone). The kernel's counts are equal at the start and the end of the boot, with no file, handle, channel or queued byte left.

## Relation to the shell contract

The following rules of [AD9-Shell-Contract.md](AD9-Shell-Contract.md) apply to these commands. They are referenced here, not restated:

| Topic | Shell contract section | Consequence for the file commands |
|---|---|---|
| Quoting and words | "Lexical grammar" | Names with spaces arrive as one operand when quoted or escaped (F10, F25). |
| Globs | "Globs" | Operands arrive expanded, sorted and literal. An unmatched pattern stops the line with status 2 before any command runs, so commands never see one. Hidden names follow rule 4. `find -name` follows rules 2 and 3 but not rule 4, as described under `find`. |
| Tilde | "Reserved syntax" | There is no tilde expansion. The home directory reaches commands only through `HOME`. |
| Current directory, `cd` | "Current directory", "Built-ins" | Commands receive a copy of the directory and cannot change it. `cd` is the built-in. |
| Environment | "Variables" | Commands read `HOME` and others from their environment; they define no variables of their own. |
| Streams and redirection | "Standard streams", "Redirection" | Commands use standard output for records and standard error for diagnostics. The shell opens redirections before a command starts, so `ls >f` lists `f`, as in POSIX. |
| Launch failures | "Launch failures" | A command that cannot be started never runs; statuses 126 and 127 are the shell's. |
| Exit status | "Exit status" | Commands exit 0, 1 or 2. The shell owns 125 to 132. |
| Cancellation | "Cancellation" | The shell reports 130; the command's duties are in "Cancellation" above. |
| Diagnostics | "Standard streams" | Shell diagnostics start with `shell: `; command diagnostics start with the command name. |
| Limits | "Limits" | 256 arguments and 1024 results per glob bound what one command line can pass; larger sets go through `find`. A stage's output in a sequential pipeline is limited to 1 MiB. |

## Not covered

- Full GNU or POSIX option compatibility, which AD10 does not promise.
- Symbolic links, ownership and permission bits beyond the capability check, and attribute-preserving copies.
- Compatibility-profile behaviour: the HolyC functions `Dir`, `Cd`, `Copy`, `Move`, `Del`, `DelTree` and `DirMk` keep their original behaviour there.
