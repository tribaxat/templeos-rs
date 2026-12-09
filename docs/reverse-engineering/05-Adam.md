# Adam: everything above the kernel and compiler

`Adam/` is HolyC source compiled at every boot. Start-up order and line counts are in [02-Source-tree.md](02-Source-tree.md).

## DolDoc

DolDoc is the document format behind the terminal, the editor, help, forms and menus. Source files are DolDoc too.

### Model

Structures are in `Kernel/KernelA.HH`:

- `CDoc` (`:1367`): a document. In memory it is a circular queue of entries (`Doc/DolDoc.DD:1`).
- `CDocEntry` (`:1191`): one entry, with callbacks `left_cb`, `right_cb`, `tag_cb`.
- `CDocBin` (`:1118`): a binary object such as a sprite.
- 43 entry types `DOCT_*` (`:904-948`), entry flags `DOCEF_*` (`:969-1029`), document flags `DOCF_*` (`:1269`).

### Command grammar

Inside `$...$`: a two-letter command, `+` or `-` flags, then comma-separated arguments of the form `ARG=expr` (`Doc/DolDocOverview.DD:7-14`).

Command codes in entry-type order (`Adam/DolDoc/DocInit.HC:10-12`):

`TX CR SR TB PB CU MK PT CL PL LM RM HD FO ID FG BG FD BD WW HL BK IV UL SX SY CM AN LK BT DA CB LS MA MU HX TR SP IB IS SO HC ER`

Notable ones: `TX` text, `LK` link, `BT` button, `DA` data field, `CB` check box, `LS` list, `MA` macro, `MU` menu value, `HX` hex editor, `TR` tree, `SP` sprite, `IB` insert binary, `IS` insert binary size, `SO` song, `HC` HTML code.

Flag codes: `DocInit.HC:14-18`. Default flags per command: `DocInit.HC:29` onward.

### Link types

`DocInit.HC:20`; enum at `DocLink.HC:29-45`; parsed by `EdLinkCvt` (`DocLink.HC:180`).

| Code | Target |
|---|---|
| FI, FA, FF, FL | File; file anchor; find text in file; file line |
| MN | Symbol: jumps to its source |
| PI, PF, PL | Plain-text file; find; line |
| BF | Find in the Bible |
| DN | Dictionary definition |
| HI | Help index |
| AD | Address |
| AI, AA, AF, AL | The same, on a document pointer |

### What is built on it

- Terminal: `DocTermNew` (`DocTerm.HC:39`). The command loop itself is in the kernel.
- Editor: `DocEd`, `Ed` (`DocEd.HC:84,204`).
- Forms and pop-up menus: `DocForm`, `DocMenu`, `PopUpMenu`, `PopUpForm` (`DocForm.HC:209,295,333,339`). A form is generated from a class whose members carry `format "$DA...$"` metadata (example: `KernelA.HH:1236-1253`).
- Help: `PopUpHelpIndex` (`Adam/AHash.HC:363`) and `#help_index`.
- Registry: a DolDoc tree; see below.
- Keyboard input reaches documents through `KeyDevAdd(&KDDocPutKey...)` (`DolDoc/MakeDoc.HC:65`).
- Pull-down menus are not DolDoc. They are parsed with the compiler's lexer (`Adam/Menu.HC:44-60`).

The on-disk format for binary data is in [01-ISO-and-file-formats.md](01-ISO-and-file-formats.md). `Adam/AMouse.HC`, for example, is 21 lines of text followed by the mouse-cursor sprites.

## Graphics

### Constants

640x480, 16 colours, 8x8 font (`KernelA.HH:3551-3556`, `:2931`). The window manager refreshes at 30000/1001 frames per second (`KernelA.HH:1478`).

### Device context

`CDC` (`KernelA.HH:3599`) holds a palette, colour and raster operation, brush, a 4x4 rotation matrix, `transform` and `lighting` callbacks, symmetry, a collision count and extents. Pixels are stored one byte each: `width_internal*height` bytes (`Adam/Gr/GrDC.HC:196-201`).

### Screen update

`GrUpdateScrn` (`Gr/GrScrn.HC:398`):

1. Draws the text layer's background and foreground into the 8-bit buffer.
2. Draws each task's window.
3. Converts to 4-bit with `DCBlotColor4`.
4. `GrUpdateVGAGraphics` (`:366-395`) writes the four VGA planes one at a time: it selects a plane through sequencer ports 0x3C4/0x3C5, then copies to the 0xA0000 alias set up in `Kernel/KMain.HC:69`.

In text mode it writes to the 0xB8000 alias (`GrScrn.HC:327-343`). Only step 4 touches hardware.

### Text layer

`gr.text_base` is an array of U32 cells, `TEXT_ROWS` by `TEXT_COLS`: character, attribute, and blink, invert, select and underline flags (`Gr/GrInitB.HC:187`). DolDoc writes into it (`DolDoc/DocRecalc.HC:1273`). It is rasterised with the kernel's 8x8 font by `GrUpdateTextBG` and `GrUpdateTextFG` (`GrScrn.HC:166,255`).

### Palette

16 entries written to the VGA DAC (`Gr/GrPalette.HC:30-59`).

### Sprites

A sprite is a list of drawing elements. 30 element types `SPT_*` (`Adam/Gr/Gr.HH:120-150`): colour, dither colour, thickness, planar symmetry, transform on/off, shift, point, poly-point, line, polyline, rectangle, rotated rectangle, circle, ellipse, polygon, B-splines of order 2 and 3 (open and closed), flood fill, bitmap, mesh, shiftable mesh, arrow, text, text box, text diamond.

Plotted by `Sprite3` (`Gr/GrSpritePlot.HC:18`). The sprite editor is about 3,900 lines.

### 3D and recording

4x4 matrix functions, symmetry, Bezier and B-spline curves (`Gr/GrMath.HC:80-725`); `Gr3Mesh` and `GrFillPoly3` (`Gr/GrComposites.HC`). `Gr/ScrnCast.HC` records the screen to `.GR`/`.MV` files and sound to `.AU`.

### Window manager

`WinMgrTask` (`Adam/WinMgr.HC:418`) loops on `WinMgrSleep` (`:220`). Each pass (`:266-310`) it:

1. Queues keyboard messages.
2. Turns mouse state into messages (`WinQueIPMsgs`, `:36`).
3. Calls `GrUpdateScrn`.
4. Services the song task.
5. Polls the kernel's keyboard and mouse handler (`:309`).
6. Sleeps until the next frame.

The rest of the loop handles the menu bar, ctrl-drag scrolling, clicks on controls, and moving and resizing by the border.

- Z-order is kept per text cell in `win_z_buf` (`Gr/GrInitB.HC:146`).
- A task's window is drawn by `GrUpdateTaskWin` (`GrScrn.HC:18-56`): border, the task's documents, the task's own `draw_it` callback (`:35-37`), then controls.
- Only core 0 tasks have windows.

## Input

- PS/2 decoding is in the kernel (`Kernel/SerialDev/Keyboard.HC`, `Mouse.HC`). Adam only polls it from the window manager (`WinMgr.HC:241,309`).
- The window manager's loops run with interrupts off while they walk the task ring: `WinRefocus` stops at `sys_winmgr_task` (`Win.HC:256`), and the main loop of `WinMgrTask` stops at `Fs` (`WinMgr.HC:447-456`). A wrong value of `sys_winmgr_task` therefore hangs the machine with interrupts off.
- Message types `MSG_*` (`KernelA.HH:3174-3193`): null, command, key down and up, mouse move, left and right button down, up and double-click.
- Key hooks: `KeyDevAdd` (`HomeKeyPlugIns.HC:202`) and `CtrlAltCBSet` (`Gr/GrEnd.HC:10`, `Adam/Win.HC:120`).
- Automation: an `.IN` file is HolyC included as a task's input (`InStr`, `InFile`, `In` in `Kernel/Job.HC:464-487`). `Adam/InFile.HC` adds `InGetStr`, `InPrint`, `InGetKey`, `InSetMs`. The tour and the test suite use this.

## Sound

PC speaker only. The kernel's `Snd(ona)` programs PIT channel 2 (`Kernel/KMisc.HC:179-195`); the argument is a piano-key number.

`Adam/ASnd.HC` (409 lines) adds:

- Waveform helpers (saw, triangle and others).
- `Play(st)` (`:205`): music notation with note letters, octave digits, durations `w h q e t .`, `(` for a tie, `M3/4` for the meter, `#` and `b` accidentals.
- `Noise` and `Sweep` effects (`:381,396`).
- Songs attached to documents (`DOCT_SONG`).

## Storage tools

`Adam/ABlkDev/` (2,012 lines):

- `ADskA`, `ADskB`: copy, move, tree copy, tree delete, touch, zip and unzip, size, dumps.
- `DskChk`: RedSea and FAT32 checking.
- `DskPrt`: partitioning.
- `Mount`: asks for the two ATA I/O port bases (`Mount.HC:56-72`).
- `FileMgr`: file manager with format, make ISO, burn ISO and mount ISO actions (`FileMgr.HC:372-413`).
- `DskISORedSea.HC`: `RedSeaISO` builds the ISO9660 and El Torito wrapper (`:136`).

`Adam/Opt/Boot/`: the BIOS boot loaders and their installers. See [03-Kernel.md](03-Kernel.md).

`Adam/Opt/Utils/`: Diff, DocUtils, Find, HeapLog, LineRep, LinkChk, MemRep, Merge, Profiler, StrUtils, TOS, ToDolDoc, ToTXT.

## Other services

- **Registry.** `~/Registry.HC.Z` is a DolDoc tree of HolyC code that is executed to load settings (`Adam/ARegistry.HC:2,19-47`). `Once`, `AOnce` and `OnceExe` store code to run at next boot (`:144-179`).
- **AutoComplete.** Word list built from files by `ACInit`. Dictionary in `ACDefs.DATA` (26 MB) and `ACWords.DATA` (1.25 MB), generated from a Project Gutenberg dictionary.
- **God.** Random bits come from the timing of keyboard and mouse events (`KbdMsEvtTime>>4`) when the user presses a key, and from the TSC for display (`Adam/God/HolySpirit.HC:5,12,33-40`). The bits go into a FIFO. `GodWord` picks from `Vocab.DD` (7,569 lines); `GodBible` picks a passage from `Bible.TXT`; `GodSong` and `GodDoodle` use the same bits.
- **Controls.** `CCtrl`: buttons, sliders, a view-angle control (`Adam/Ctrls/`).
- **Math.** `AMath`: complex numbers. `AMathODE` (688 lines): adaptive Runge-Kutta solver with masses and springs. The window manager steps ODEs for tasks on all cores (`GrScrn.HC:76-84`).
- **Debugging and reports.** `ADbg` (`ClassRep`, `FunRep`, `Uf`), `AMem` (heap walk), `AHash` (`Who`, help index, `MapFileLoad`), `CPURep`, `DevInfo` (`PCIRep`, `MemBIOSRep`), Profiler (samples in the timer interrupt).
- **Host.** `Adam/Host.HC`: instructions for changing discs under VMware and QEMU.
- **Others.** `InsReg`: install registration. `Training`: `KeyMap`, `TipOfDay`. `HomeWrappers.HC`: `F`, `R`, `FD`, `RD` find and replace wrappers. `HomeLocalize.HC`: typematic rate, time zone, mouse scale.

## Hardware touched directly from Adam

| Where | What |
|---|---|
| `Gr/GrPalette.HC:13-59` | VGA DAC ports |
| `Gr/GrInitB.HC:74-75` | VGA ports |
| `Gr/GrScrn.HC:331-395` | VGA sequencer ports; 0xA0000 and 0xB8000 aliases |
| `Opt/Boot/*` | BIOS INT 13h, MBR, partition boot record, El Torito |
| `DevInfo.HC:132-140` | PCI configuration reads |
| `DevInfo.HC:172-200` | BIOS E801/E820 memory report |
| `ABlkDev/Mount.HC:56-72` | ATA port numbers |
| `God/HolySpirit.HC:5` | TSC |
| `WinMgr.HC:447` | `CLI` |

## `Refresh` and the full-refresh bit (#177)

`Refresh` (`Adam/WinMgr.HC:9-31`) assigns its local `old_full_refresh` only when `cnt>1`, but always stores it into
the current document's `DOCF_DO_FULL_REFRESH` bit with `LBEqu`. The bit's value after a one-frame `Refresh` is
whatever the variable held. On 5.03 it comes out set: a terminal at its prompt shows flags `0x1008600000`.
`DocRecalc` (`Adam/DolDoc/DocRecalc.HC:305-309`) does a full refresh every frame while the bit is set, and otherwise
only every `winmgr.fps/10+1` updates.

That matters for the mouse wheel. When `ms.pos.z` changes, the window manager passes the difference to the focus
task's vertical scroll control (`Adam/WinMgr.HC:641-655`, `WheelChangeWinScroll` in `Adam/Ctrls/CtrlsA.HC:190`),
which sets `WSSf_SET_TO_POS`. The window manager does this only for a task whose `win_inhibit` lacks
`WIf_SELF_CTRLS`, so a change made while a game runs with `WIG_TASK_DFT` waits until the game restores its
settings. `DocRecalc` acts on that flag only in a full refresh, and then moves the document's
cursor to the middle of the view (`DocRecalc.HC:359-373`). BattleLines sets the wheel to 25 in `Init`. With the bit
clear, the move could land after the game, while the terminal prints its answer and prompt, and leave the cursor on
the line above the prompt. The port patches `Refresh` to set the variable to TRUE (decision I44), so the scroll applies on the next eligible
full refresh after the controls resume. A rare stall remains on the port (1 of 56 boots, 0 of 45 on 5.03); its
cause is unresolved and may be shared with 5.03.
