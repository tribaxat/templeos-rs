# Source tree

## Top level

| Path | Files | Lines of HolyC | How it runs | Role |
|---|---|---|---|---|
| `0000Boot/` | 1 | - | - | `0000Kernel.BIN.C`, the kernel binary the CD loader reads |
| `Kernel/` | 75 | 23,900 | AOT | Boot, memory, tasks, drivers, file systems, strings, hash tables |
| `Compiler/` | 37 | 18,700 | AOT | HolyC compiler, assembler, unassembler |
| `Adam/` | 126 | 36,300 | JIT at every boot | Graphics, DolDoc, window manager, tools |
| `Apps/` | 73 | 12,300 | JIT on demand | 12 applications |
| `Demo/` | 212 | 26,300 | JIT on demand | Demos and lectures |
| `Doc/` | 95 | - | DolDoc | Documentation |
| `Misc/` | 18 | 2,000 | JIT | Installer, test suite, tour, Bible text |
| `Downloads/` | 5 | - | - | Linux-side tools and a read-me |
| `Home/`, `Tmp/` | 0 | - | - | Empty |
| root files | 9 | 1,300 | JIT | Start-up scripts and personal menu |

Line counts include DolDoc markup and are approximate.

Only `Kernel/` and `Compiler/` are compiled ahead of time. Everything else is source that the compiler turns into machine code on the running system.

## Start-up order

1. The kernel finishes initialising, loads `Compiler.BIN`, then runs `ExeFile("StartOS")` (`Kernel/KMain.HC:210-216`).
2. `StartOS.HC` includes the Kernel and Compiler headers (`:8-12`), then `/Adam/MakeAdam` (`:18`). All of Adam is compiled here, on every boot.
3. `StartOS.HC` then opens a terminal document, spawns the window manager task (`:24`), runs `RegInit` (`:29`) and `WallPaperInit` (`:34`), and includes `~/MakeHome` (`:44`).
4. `MakeHome.HC:5-12` includes `HomeLocalize`, the boot tools, the utilities and `HomeWrappers`, loads the Kernel and Compiler `.MAP` files, then includes `HomeKeyPlugIns` and `HomeSys`.
5. `HomeSys.HC:22-34` spawns two user terminals, tiles them, sends `#include "Once"` to the first, and builds the AutoComplete word list from `Bible.TXT`.
6. `Once.HC` branches on the boot source: on a DVD boot it offers the installer (`:27`) and the tour (`:34`); on a disk boot it shows a tip of the day (`:41`).

A file in `/Home` overrides the root copy of the same name (`StartOS.HC:49-50`).

### MakeAdam include order

`Adam/MakeAdam.HC:2-31`: AExts, AMath, Training, AMem, TaskRep, AMathODE, Gr/MakeGr, ASnd, ABlkDev, Menu, Win, WinMgr, ADbg, GodExt, DolDoc/MakeDoc, Ctrls, InFile, ARegistry, InsReg, AutoComplete, God, AHash, TaskSettings, CPURep, DevInfo, ADefine, WallPaper, AMouse, Host.

## Adam by subsystem

| Subsystem | Lines |
|---|---|
| Top-level `.HC` files | 5,214 |
| `Gr/` | 13,335 |
| `DolDoc/` | 10,204 |
| `ABlkDev/` | 2,012 |
| `Opt/Utils/` | 2,023 |
| `Opt/Boot/` | 1,009 |
| `AutoComplete/` | 945 |
| `God/` | 905 |
| `Ctrls/` | 701 |

## Apps

Descriptions are inferred from file names and comments.

| App | Lines | What it is |
|---|---|---|
| Psalmody | 2,452 | Music composer and jukebox |
| ToTheFront | 1,984 | War game with computer players |
| X-Caliber | 1,729 | Space game |
| Titanium | 1,283 | Shooter |
| KeepAway | 1,168 | Game |
| Budget | 959 | Accounting |
| Span | 784 | Bridge physics, uses the ODE solver |
| Strut | 643 | Spring and truss physics |
| Logic | 599 | Logic-gate tables |
| GrModels | 483 | Mesh generators |
| TimeClock | 166 | Punch clock |
| Vocabulary | 65 | Quiz |

## Demos

| Category | Files |
|---|---|
| Graphics | 50 |
| Games | 34 |
| Loose top-level files | 34 |
| AcctExample | 15 |
| DolDoc | 14 |
| Lectures | 13 |
| Asm | 8 |
| MultiCore | 8 |
| Templates | 8 |
| InFile | 7 |
| Dsk | 6 |
| Snd | 4 |
| ToHtmlToTXTDemo | 4 |
| WebLogDemo | 3 |
| RevFileDemo, SortFileDemo | 2 each |

Four demos write VGA ports directly: `Demo/Graphics/Balloon.HC:15`, `Demo/Lectures/MiniGrLib.HC:22`, `Demo/Lectures/ScrnMemory.HC:14`, `Demo/Lectures/GraphicsCPULoad.HC:9`.

## Misc and Downloads

- `Misc/Bible.TXT`: 100,117 lines, 4.3 MB. Used by AutoComplete, the God tools and `BF:` links.
- `Misc/OSTestSuite.HC`: 1,723 lines. Drives the demos automatically.
- `Misc/OSInstall.HC`: installer wizard. Partitions, formats FAT32 or RedSea (`:147-149`), copies the tree, installs boot loaders.
- `Misc/DoDistro.HC`: builds a distribution ISO.
- `Misc/PCIDevices.DD`: 9,429 lines of PCI ID names.
- `Misc/Tour/*.IN`: 13 scripted tour files.
- `Downloads/ReadMe.TXT`: needs a 64-bit CPU and 512 MB of RAM; ATA port numbers may have to be typed in.
- `Downloads/Linux/TOSZ.CPP`: Linux tool for `.Z` files. `gw`: a random-word shell script.

## Use of assembly and port I/O

| Directory | Files with `asm{}` blocks | Files with port I/O calls |
|---|---|---|
| Kernel | 18 | 8 |
| Compiler | 2 | 0 |
| Adam | 7 | 3 |
| Apps | 0 | 0 |
| Demo | 12 | 4 |
| Misc | 0 | 0 |

In Adam the `asm{}` files are `Gr/GrAsm.HC`, `Gr/GrTextBase.HC` and the five boot loaders in `Opt/Boot/`. The port I/O files are `Gr/GrInitB.HC`, `Gr/GrPalette.HC` and `Gr/GrScrn.HC`.

## Design charter

`Doc/Charter.DD` states these as fixed properties:

| Line | Rule |
|---|---|
| 22 | 640x480 in 16 colours; no GPU acceleration |
| 24 | Single-voice 8-bit sound |
| 30 | No hooks for future changes |
| 32 | "Low line count is the highest good" |
| 34 | 100,000-line limit for everything except apps and demos; third-party libraries banned |
| 42 | I/O by IN and OUT only, with the VGA frame buffer as the exception |
| 44 | One driver per device class |
| 46 | Ring 0 only |
| 48 | Full access to everything |
| 50 | One identity-mapped address map |
| 52 | No networking |
| 54 | No encryption or passwords |
| 56 | Free and public domain |
| 58 | 100% open source |
| 62 | One 8x8 font, no Unicode |
| 64 | No multimedia |

`Doc/Features.DD:9` repeats "Free, public domain". `Doc/Requirements.DD:22-30` adds: no GPU, no sound cards, no networking, no USB except legacy keyboard and mouse.

## Other design documents worth reading

Welcome, DolDocOverview, DolDoc, GraphicsOverview, Sprite*, TextBase, Transform, Msgs, Mouse, KeyDev, Snd, RedSea, Boot, Install, Once, Requirements, Features, StdTempleOSPC, WhyNotMore, MemOverview, MultiCore, CompilerOverview, HolyC, Directives, ScopingLinkage, Asm, Options, PreProcessor, Lex.
