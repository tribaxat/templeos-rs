# TempleOS 5.03 reverse-engineering notes

Findings from taking apart `TempleOS_v5-03.ISO` on 2026-12-06. Citations such as `Kernel/KMain.HC:216` are paths inside `extracted/TempleOS/`.

## Documents

| File | Covers |
|---|---|
| [01-ISO-and-file-formats.md](01-ISO-and-file-formats.md) | ISO wrapper, RedSea file system, `.Z` compression, `TOSB` binaries, DolDoc binary records |
| [02-Source-tree.md](02-Source-tree.md) | What is on the ISO, sizes, start-up order, apps and demos, design charter |
| [03-Kernel.md](03-Kernel.md) | Boot chain, memory, tasks, interrupts, multicore, devices, block layer |
| [04-Compiler.md](04-Compiler.md) | HolyC compiler pipeline, assembler, JIT and AOT, symbol table, language semantics |
| [05-Adam.md](05-Adam.md) | DolDoc, graphics, window manager, input, sound, storage tools, services |
| [06-Hardware-dependencies.md](06-Hardware-dependencies.md) | Every legacy hardware and firmware assumption, with its modern replacement |

Related: [../HolyC.md](../HolyC.md) (language notes) and [../RustPort-Plan.md](../RustPort-Plan.md) (the rewrite plan built on these findings).

## How the findings were produced

| Step | Tool | Result |
|---|---|---|
| Unpack the ISO | `tools/scripts/redsea_extract.py` | 651 files, 38,590,248 bytes expanded, 0 failures |
| Read the source | Three read-only passes over Kernel, Compiler, and Adam/Apps/Doc | Documents 02 to 06 |
| Check the binary format | Parsed the header and patch table of both shipped binaries | Document 01 |
| `reverse-engineer-everything` | `gryszzz/reverse-engineer-everything` at commit `3e8f7df`, in `tools/ree` | No usable output; see below |

### The reverse-engineer-everything tool

It was built and run against the ISO, the kernel binary, `Compiler.BIN` and the extracted tree.

- `ree.mjs inspect`: "Unclassified target" for the ISO, the kernel binary and the tree. "Possible firmware or raw binary" for `Compiler.BIN`, from the file extension only.
- `rea inspect-artifact`: `unsupported binary format`.
- `rea inspect-firmware-regions`: needs Linux and binwalk.
- `rea inspect-binary-layout`: needs Linux and pwntools.

The tool has no route for RedSea or `TOSB`. This lost nothing, because the ISO carries the full source of every binary on it.

## How far to trust these notes

- **Verified by running code:** the ISO layout, RedSea structures, `.Z` codec and `TOSB` header in document 01. The extractor reads all 651 files with them, and `redsea_mkiso.py` rebuilds an image that extracts to the same 651 files. Both are used by the reference machine: TempleOS mounts an ISO built by `redsea_mkiso.py`, and `redsea_extract.py` reads files that TempleOS wrote to a RedSea partition.
- **Read from source, with citations:** documents 02 to 06. Items marked "(inferred)" were deduced, not read.
- **Checked on the reference machine since:** class layout (document 04) and the CPU and paging state (document 03). Everything else in documents 02 to 06 was not observed on a running system.

### Files not read in full

These were grepped only. They may hold details that these notes miss.

- Kernel: `KExts`, `FontCyrillic`, `FileSysFAT`, `DskDir*`, `DskStr*`, `DskFind`, `DskFmt`, `DskCopy`, `DskCFile`, `KernelB.HH`, `KernelC.HH`, most of `KernelA.HH`. Parts only of `KUtils`, `Job`, `EdLite`, `DskATA`, `MultiProc`.
- Compiler: bodies of `BackA/B/C`, the instruction encoder in `Asm.HC`, part of `AsmResolve`, `LexLib`, `CHash`, most of `Templates`.
- Adam: bodies of `DocRecalc`, the sprite editor, `FileMgr`, `DskPrt`, `AMathODE`, `ACTask`. Individual apps and demos were categorised, not read.
- Doc: only Boot, MemOverview, MultiCore, Charter, DolDocOverview, Features, Requirements, StdTempleOSPC, Snd, Options, PreProcessor, Lex, HolyC, Asm.
