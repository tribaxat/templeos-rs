# Phase 4: what remains

Phase 4 is done (2026-12-07). All steps of [Track-F-TempleOS-On-UEFI.md](Track-F-TempleOS-On-UEFI.md), F1 to F12, are complete: the kernel boots under OVMF to the original desktop, a command typed in a terminal compiles and runs, and every program of `Apps/` reaches its first screen. `code-review`, `simplify`, `security-review` and `ponytail-audit` ran over the phase and their findings were fixed or recorded here. This document keeps the weak points that phase 5 and later inherit.

## 1. How to see the desktop

`py -I tools/scripts/run_kernel.py 60 target/desk.ppm` boots the kernel with `-display none` and saves the screen after 60 seconds; without a screenshot path the run opens a terminal with `<CTRL-ALT-T>` once both terminals of `HomeSys.HC` log `prompt`, types `Reboot;` there and ends. Add `TOS_QEMU_ARGS="-accel whpx"` for speed. `TOS_IMAGE=new` rebuilds the RAM disk after a change in `patches/`.

## 2. Known weak points

- A task stack has no guard page, and the stack depth the compiler needs on Adam was not measured; the `holyc` crate is built with `opt-level = 2` in every profile (decision I20).
- `test_kernel_diff.py` was only run with `-accel whpx`.
- `test_kernel.py` accepts 2 ticks in 100 ms on machines without WHPX.
- The tests read results from the serial log through `RawPrint`; what a terminal shows is checked by eye only.
- Shortcuts in the code, each marked `shortcut:`: `EdLite` prints the file name and returns FALSE; `KeyDescSet` leaves `keydev.hndlr` NULL; the kernel labels `MEM_E820`, `MEM_E801` and the page-table counts read as zero; `BootRAM` copies the kernel file over the image header before it stops the machine; `LexAttachDoc` does not follow `CDocEntry` lists, so `EdRI` sees none; PCI registers above 0xFF are out of reach.
- The RAM disk stores the ISO's `.Z` files expanded under names without `.Z` (decision I22). `FileFind` tries the other form of a name; `FilesFind` and `Copy` do not, so `Apps/Budget/Install.HC` copies no `Accts.DD.Z`. Budget's empty page is the same on the reference machine.
- `Mount`, `Fmt`, `DVDImageWrite` and the ATA functions trap until phase 7. Files written to the RAM disk are lost at power-off until phase 7 (decision I32).
- `<CTRL-ALT>` keys typed on the keyboard were not tested; `test_jobs.HC` sets the scheduler's flags directly.
- The debug aids `KERNEL_TRACE` (function addresses and every throw in the serial log) and `target/kernel.map` exist for fault dumps; there is still no unassembler (phase 5).
- The two delegated tasks of the first part of phase 4 (disk layer, assembler) ended without a final report, so "Files not read in full" in [reverse-engineering/README.md](reverse-engineering/README.md) was not pruned for the `BlkDev` files and `Asm.HC`.
- Of the open questions of section 5 of the track document, question 2 is settled by the code (the assembler is table-driven), question 3 is answered by the debugger of [Track-G-Tools.md](Track-G-Tools.md), and question 4 moved there as its question 3. Question 1 was implemented as option (a), and the only HolyC caller that removes entries from a table is `HashTablePurge(adam_task->hash_table)` in `StartOS.HC:16`, which leaves the compiler knowing the purged private names; nothing was seen to depend on that.
