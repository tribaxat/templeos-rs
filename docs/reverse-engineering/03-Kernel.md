# Kernel

The kernel runs only on a BIOS machine. It does no ACPI parsing. All hardware assumptions are collected in [06-Hardware-dependencies.md](06-Hardware-dependencies.md).

## Build order

`Kernel/Kernel.PRJ:13-59` includes, in order: KernelA.HH, KStart16, KStart32, KStart64, KMathA, KUtils, the Compiler headers, KernelB.HH, KExts, StrA, KGlbls, KMathB, Sched, Mem/*, FontStd, FontCyrillic, StrB, KHashA, KInts, KDataTypes, Compress, KHashB, KLoad, KDate, StrPrint, StrScan, KDefine, Display, KMisc, KDbg, KeyDev, KExcept, SerialDev/*, QSort, KTask, Job, PCIBIOS, MultiProc, EdLite, BlkDev/*, FunSeg, KMain.

`KCfg.HC` runs at compile time (`:4-11`) and asks the build-time configuration questions.

## Boot chain

### Boot loaders (`Adam/Opt/Boot/`)

| Loader | What it does |
|---|---|
| BootDVD | El Torito no-emulation loader. Checks CPUID for long mode (bit 29) and reads 2 KB blocks with INT 13h AH=42h (`BootDVD.HC:85-184`) |
| BootHD | Partition boot record. Relocates itself, reads `Kernel.BIN.C` block by block with INT 13h AH=42h from a block number patched in at install time, and jumps with EAX=`BOOT_SRC_HARDDRV` (`BootHD.HC:57-86`) |
| BootMHD | MBR stage 1, at most 440 bytes. Loads stage 2 from the file `/0000Boot/BootMHD2.BIN.C` (`BootMHD.HC:71-106`) |
| BootMHD2 | Boot menu through INT 10h and 16h; chain-loads a partition's boot record (`BootMHD2.HC:70-119`) |
| BootRAM | Soft reboot. Copies a new kernel image to 0x7C00, leaves long mode and jumps to `CORE0_32BIT_INIT` (`BootRAM.HC:33-60`, `Kernel/KStart64.HC:74-97`) |

The installers patch the kernel's block number and count into the loaders (`BootHDIns.HC:38-50`, `BootMHDIns.HC:99-145`) and read and write the MBR by calling `ATAReadBlks`/`ATAWriteBlks` directly.

The kernel is loaded at `BOOT_RAM_BASE` = 0x7C00 and must end below `BOOT_RAM_LIMIT` = 0x97000 (`KernelA.HH:3835-3836`). It must fit under 640 KB (`Doc/Boot.DD:9`).

### KStart16: real mode

`Kernel/KStart16.HC`:

1. Sets the video mode with VBE call 0x4F02, BX=0x12: VGA mode 12h, 640x480 in 16 colours. Skipped when the text-mode option is set (`:80-88`).
2. Reads memory size with INT 15h E801 (`:92-95`) and E820, up to 48 entries (`:97-116`). The highest E820 end address becomes the size of physical space (`:119-145`).
3. Reads the PCI bus count with INT 1Ah B101 (`:148-156`): the last bus number plus one, 1 under QEMU, or 256 when there is no PCI BIOS. `PCILookUpDevs` scans that many buses, and with 256 it stops after 512 empty functions in a row (`Adam/DevInfo.HC:129-146`). The port has no BIOS; `pci::set_bus_count` sets `sys_pci_busses` at boot to the last bus a function answers on, plus one, so `PCIRep` prints `PCI Busses:1` under QEMU as 5.03 does.
4. Enables A20 through port 0x92 (`:160-162`).
5. Loads the GDT, sets CR0.PE and far-jumps to 32-bit code (`:186-204`).

### KStart32: protected mode

`Kernel/KStart32.HC:75-114`:

1. Applies the absolute-address patch table, relocating the image to where it was loaded.
2. Searches 0xE0000-0xFFFFF for the BIOS32 `_32_` signature, then the `$PCI` service (`Kernel/PCIBIOS.HC:7-55`).
3. Builds page tables, sets up the first 16 MB code pool and enters long mode: CR4 |= 0xB0, CR3 = PML4, EFER.LME, CR0.PG, far jump to `cs64` (`Kernel/KStart64.HC:44-71`).

### KStart64 and KMain

`KStart64.HC:3-40` initialises the FPU and saves an initial FXSAVE image, sets up core 0's `CCPU` and loads GS from it, initialises Adam's heap control and task, loads FS, and jumps to `KMain`.

`KMain` (`Kernel/KMain.HC:135-226`) runs, in order:

1. `BlkPoolsInit`, `SysGlblsInit`, `Mem32DevInit`, `UncachedAliasAlloc`, `LoadKernel`, `SysGrInit`, `SysDefinesLoad`.
2. `Core0Init`, `IntInit1`, `TimersInit`, `IntsInit` (PIC), `STI`, `IntInit2`, `TimeCal`.
3. `BlkDevsInitAll`, then `Core0StartMP`.
4. `KbdMsInit`, `MsInit`, `KbdInit`; spawns `MsHardDrvrInstall`.
5. Loads `/Compiler`, runs `ExeFile("StartOS")`, then `SrvTaskCont`.

## Memory

### Page tables

- Identity map with 2 MB pages. A 1 GB-page path exists but is commented out (`Kernel/Mem/PageTables.HC:7-13`).
- The map covers all physical memory plus 4 GB (`:23`).
- Every entry is 0x87: present, writable, user-accessible, large page (`:102`). The PML4 and PML3 entries are 7 (`:113`, `:147`).
- Control registers, read on the reference machine with `tools/scripts/probes/CpuState.HC`: CR0 = 0x80000031 (PE, ET, NE, PG; `KernelA.HH:318`, `KStart64.HC:57-59`), CR4 = 0xB0 (PSE, PAE, PGE; `KStart64.HC:45-47`), EFER = 0x500 (long mode only). Write protection, no-execute and SMEP are all off. CR4.OSFXSR is off, so SSE instructions fault on the original; it uses the x87 only.
- An uncached alias of the low 4 GB sits at the top of the mapped space (`Kernel/Mem/MemPhysical.HC:138-149`, `Doc/MemOverview.DD:11,39`). `Mem64DevAlloc` hands out 1 GB uncached windows downward from there (`MemPhysical.HC:108-125`).
- Outside the kernel, nothing calls `Mem64DevAlloc`. `dev.uncached_alias` is read in three places: `Adam/ADefine.HC:30` prints it into a `Define` for the documentation, and `Demo/Lectures/PCIInterrupts.HC:14-41` and `Demo/MultiCore/Interrupts.HC:3-9` add local APIC and IOAPIC register offsets to it. The Rust kernel therefore builds no alias. It identity-maps the low 4 GB, so setting `dev.uncached_alias` to 0 keeps those demos working; caching of device memory is then left to the MTRRs the firmware set.

### Privilege

Ring 0 only (`Doc/Charter.DD:46`). The GDT also holds ring-3 descriptors, kept for a demo (`KStart16.HC:44-47`).

Each GDT entry is 16 bytes (`CGDT`, `KernelA.HH:343-360`), so the selectors are 0x30 `cs32`, 0x40 `cs64`, 0x50 `cs64_ring3`, 0x60 `ds`, 0x70 `ds_ring3`, and 0x80 plus 16 per core for the task registers. HolyC code never writes these numbers; it uses `offset(CGDT.member)`: `IntEntrySet` (`KInts.HC:120`), `TSSNew` (`MultiProc.HC:91-92`) and `Demo/Lectures/Ring3.HC:17-51`. `sys_gdt` is exported to HolyC (`KernelB.HH:275`) and `TSSBusy` writes into it (`MultiProc.HC:71-74`). The Rust kernel keeps the same layout and selector values. `boot_ds` and `boot_cs` describe the real-mode boot image and are left null.

### Heaps

- **Code heap and data heap.** The code heap is memory below 2 GB, because the compiler emits 32-bit relative calls and jumps (`Doc/MemOverview.DD:5`).
- `BlkPoolsInit` sizes the code pool: all RAM when total is at most 2 GB; a quarter of RAM when total is 2 to 4 GB; otherwise 2 GB. E820 RAM above the limit becomes the data pool `sys_data_bp` (`Kernel/Mem/BlkPool.HC:29-73`).
- Allocator "pages" are 512 bytes (`MEM_PAG_BITS` = 9, `KernelA.HH:2832`).
- `MemPagAlloc` keeps a free-page hash for runs under 256 pages and power-of-two buckets above that (`Kernel/Mem/MemPag.HC:11-81`). For a request so large that its bucket number passes the end of `free_pag_hash2`, the original reads the pool members that follow the array; the Rust port stops at the last bucket.
- `MemPagAlloc` and `MemPagFree` take a null pool to mean `sys_code_bp` (`Kernel/Mem/MemPag.HC:20,87`). `HeapCtrlInit` keeps the null in `hc->bp` (`Kernel/Mem/HeapCtrl.HC:8`), so a heap made with no pool, such as HeapLog's `HeapCtrlInit(,,sys_data_bp)` on a machine without a data pool (`Adam/Opt/Utils/HeapLog.HC:90`), allocates from the code pool. The port does the same through `klib::mem::set_sys_code_bp`, which the kernel calls once at start-up with its code pool.
- While bit 0 of `sys_semas[SEMA_HEAPLOG_ACTIVE]` is set, `MAlloc` calls `ext[EXT_HEAPLOG_MALLOC]` with the new block after unlocking the heap, and `Free` calls `ext[EXT_HEAPLOG_FREE]` before freeing, with an aligned pointer moved back to its block (`Kernel/Mem/MAllocFree.HC:193-204,230-246`). HeapLog installs `HeapLogMAlloc` and `HeapLogFree` there (`Adam/Opt/Utils/HeapLog.HC:91-92`). The port calls them from `kernel/src/mem.rs` `malloc`, `malloc_aligned` and `free`. The Rust allocator's own blocks skip the hooks, so HeapLog does not list them.
- Every kernel function allocates through these hooked functions in the original, so HeapLog also lists the blocks of `HashTableNew`, `FifoU8New`, `CompressBuf`, `FilesFind`, `FileRead` and the rest. In the port those functions are in `klib`, which allocates with interrupts off and drive or heap locks held, where a hook that throws would leave them so. `klib::mem::log` therefore queues klib's blocks while HeapLog is on: an allocation queues the block, and a free queues the block and leaves it allocated. The kernel delivers the queue in order (`mem::logged`, `mem::heaplog_deliver`) after the klib call returns, with interrupts on and no lock held: the allocation hook for an allocated block, then the free hook and the free for a freed one, so the free hook still finds the block's heap control. A free of a block whose allocation is still queued cancels both, and `HeapCtrlDel` cancels the events of its heap, whose blocks go without `Free` in the original too (`Kernel/Mem/HeapCtrl.HC:15`). A throwing hook loses its event; a freed block then leaks, as when the hook throws inside the original's `Free`. The queue holds 1024 events; beyond that an allocation goes unlisted and a free happens at once. `tools/scripts/probes/HeapLogRef.HC` lists the same blocks on 5.03 and the port.
- `MSize` of an allocation is the request plus the 16-byte header, rounded up to 8 bytes, minus the header; a request that gets pages of its own is rounded up to whole 512-byte pages (`tools/scripts/probes/HeapRef.HC` prints 31 cases).
- `StrNew`, `MAlloc` and the other allocators take a task or a heap control: a `CTask` is replaced by its data heap, which the shared position of the two signatures makes possible (`MAllocFree.HC:16-22`).
- `MAlloc` is written in assembly. Each task has a `CHeapCtrl`. Requests under 1,024 bytes come from `heap_hash`; larger ones from a free list or whole pages. It throws `'OutMem'` on failure (`Kernel/Mem/MAllocFree.HC:4-140`).
- Each task has its own code heap control and data heap control, freed when the task dies (`Kernel/KTask.HC:260-265`).

### Stacks

Default task stack is 256 KB (`KernelA.HH:2840-2843`). `CallStkGrow` adds stack segments on demand (`KTask.HC:110-178`). When `UnusedStk` (`KDbg.HC:46-57`) is at least the threshold, it removes its threshold, size, function and count and jumps to the function, which adds no frame (`KTask.HC:117-127`). Otherwise it copies the arguments to the top of a new `TaskStkNew` stack, calls there and returns by jumping, removing all of its arguments itself. A big request gets a power-of-two block, so the stack is about twice the size asked for. `Demo/StkGrow.HC` depends on that: its `Recurse2` and `Recurse3` frames are 32 and 64 bytes, not the 16 and 32 its comments assume, and they fit the 64 MiB and 128 MiB stacks with 872 bytes to spare. The TSS holds interrupt stacks rsp0 to rsp2 (`Kernel/MultiProc.HC:76-114`).

## Tasks

`TaskStkNew` (`Kernel/KTask.HC:100-106`) stores the usable allocation size after the `CTaskStk` record in `stk_size`; `CallStkGrow` starts at `stk_base + stk_size` (`:133`). The allocator's pages are 512-byte blocks (`Kernel/KernelA.HH`, `MEM_PAG_BITS=9`; `Kernel/Mem/MemPag.HC:1-75`), not hardware pages. In the UEFI port, initial task stacks are isolated on 4 KiB boundaries (decision I37), because sharing a page with JIT code caused TCG to treat stack writes as self-modifying code. The aligned allocation is freed through the existing negative-offset header (`MAllocFree.HC:257-261,423-444`); `stk_size` is not used to free it. A stack grown by `CallStkGrow` keeps the original layout and gets 5.03's block and span exactly (I37). On 5.03, StkGrow's `Recurse2` leaves 808 bytes of its 67,109,824-byte stack at the deepest level and `Recurse3` leaves 744 of 134,218,688 (`tools/scripts/probes/StkSpanRef.HC`).

- `CTask` (`KernelA.HH:3271-3353`) holds a self pointer reached through FS, the two heaps, saved registers, a per-task symbol hash table, a job control (`srv_ctrl`), the exception chain, breakpoints and window fields.
- **Scheduling is cooperative.** Each core has its own round-robin ring and tasks switch by calling `Yield` (`Kernel/Sched.HC:1-36`).
  - A task is skipped while it waits for a message, is suspended, or has not reached its `wake_jiffy` (`:176-189`).
  - When nothing is ready the core halts on its idle task (`:191-204`).
  - A context switch saves the general registers and an FXSAVE image into the `CTask` and returns with IRET (`:55-145`).
  - The timer interrupt returns to the task it interrupted (`Kernel/KInts.HC:16-59`). There is no preemption.
  - Ctrl-Alt-Del, Tab, X and C are handled inside the scheduler (`Sched.HC:211-275`).
- **Adam** is the core 0 executive task and never dies. Every other core runs a **Seth** task (`Doc/MultiCore.DD:7`).
- **Symbol inheritance.** A new task's hash table points to its parent's table (`KTask.HC:272`), and lookups walk that chain (`Kernel/KHashA.HC:96`).
- **Jobs:** `TaskExe`, `TaskText`, `TaskMsg`, `JobQue`, `JobResGet` (`Kernel/Job.HC:39-349`).
- **Exceptions:** `try` and `throw` keep a per-task `CExcept` list. An unhandled throw calls `Panic` (`Kernel/KExcept.HC:64-113`).
- **The shell** is a loop in the kernel that compiles and runs each statement typed (`KTask.HC:302-303`).

## Interrupts and timers

- IDT of 256 entries, all pointing at `IntNop` by default (`KInts.HC:180-193`). CPU faults 0 to 0x1F go to stubs that call `Fault2`, which enters the debugger (`:166-178`, `:195-213`). The stubs are generated at run time, 7 bytes each: `PUSH vector` and a jump to `INT_FAULT`. Entries are interrupt gates (`IDTET_IRQ`, type 0x0E) on selector `CGDT.cs64` (`:110-125`).
- **Debugger entry and exit.** `INT_FAULT` (`KInts.HC:61-91`) records the fault number, saves the whole context into the task (`TASK_CONTEXT_SAVE`, which also writes the original byte back at every breakpoint of the task, `Sched.HC:89`), pops the error code into `fault_err_code` for the vectors of `INT_FAULT_ERR_CODE_BITMAP`, moves RSP to the faulting stack, and calls `Fault2(fault_num,err)` there; when that returns it jumps to `RESTORE_FS_TASK`, which resumes from the task's saved registers and writes `OC_BPT` back unless `TASKf_DISABLE_BPTS` is set (`Sched.HC:106`). So the debugger runs in the task that faulted, on its own stack, with interrupts off, and changes to the saved registers (`_RIP=`, `G(ip)`) take effect on return. `Fault2` (`KDbg.HC:596`) sets single-user mode, takes the focus, steps RIP back by one for a breakpoint, switches to raw output with `RWF_SHOW_DOLLAR|RWF_SCROLL`, prints the task, the fault with its `ST_INT_NAMES` name, RIP and RSP, and CR2 for a page fault, sets debug mode and calls `Fault3`. `Fault3` prints the banner, beeps, prints the message of `Dbg`/`Panic` and, when `dbg.panic` is set, `CallerRep`; `Dbg2` (`KDbg.HC:533`) unassembles the instruction at RIP (only when `dbg.panic` was already set; otherwise it sets it, so the first entry after boot shows less), clears `kbd.scan_code`, sets `fp_getstr2=&SysGetStr2` (a raw `GetS`), waits for the mouse probe, and runs `UserTaskCont`, the normal command line. `GetKey` polls the keyboard with interrupts off while in debug mode (`Message.HC:159-167`), and `Fault3` itself runs between `PUSHFD CLI` and `POPFD` (`KDbg.HC:567-593`), so interrupts are off in the debugger whatever gate entered it. Task-level `<CTRL-ALT>` callbacks therefore run from that poll with interrupts off, in debug and single-user mode. `Yield` does not switch tasks in single-user mode (`Sched.HC:157`), so a callback cannot wait for another task: a task it spawns, or a `PopUp` it starts, runs after the debugger returns. A callback that throws is reported by `UserTaskCont` and the command line goes on. `tools/scripts/probes/DbgCtrlAlt.HC` shows this on 5.03 (`docs/G8-Debugkey.md`). `G` clears `TASKf_DISABLE_BPTS` and `RFLAGf_TRAP` and ends the command line by clearing `CCf_PMT` of the compiler control; `S` sets both, so one instruction runs and `#DB` enters the debugger again. `Exit` inside the debugger sets `TASKf_KILL_AFTER_DBG` and calls `G`; `Fault2` ends the task once the debugger returns. `Panic` and `Dbg` store the message in `dbg` and raise `INT I_DBG` (vector 0x32). `<CTRL-ALT-d>` sets a breakpoint at the return address of the keyboard interrupt (`keydev.ctrl_alt_ret_addr`), or at the window manager's RIP when the idle task was interrupted (`KeyDev.HC:138`). Breakpoints are per task: `BptS` keeps the original byte in a `CBpt` of `task->bpt_lst` and writes `OC_BPT` only when the task is the running one.
- Vectors (`KernelA.HH:299-314`): 0x20 timer, 0x21 keyboard, 0x2C mouse, 0x30 multicore crash, 0x31 wake, 0x32 debug, 0x40 user.
- The 8259 PIC is remapped to 0x20/0x28 with only IRQ0 and the cascade unmasked (`KInts.HC:129-141`). The keyboard and mouse drivers later unmask IRQ1 and IRQ12.
- The local APIC is used only for end-of-interrupt and inter-processor interrupts. The IOAPIC is defined but never used (`KernelA.HH:529`).
- PIT channel 0 runs at 1,000 Hz (`KMain.HC:94-96`, `KernelA.HH:570-573`).
- HPET is assumed at 0xFED00000 and enabled through the Intel LPC RCBA register on device 31 (`KMain.HC:98-119`).
- The TSC is calibrated against HPET or PIT (`Kernel/KMisc.HC:85-120`).
- The timer interrupt saves the whole task into its `CTask` and leaves through the scheduler, not with `IRET` to the interrupted code. It resumes the same task unless that task was told to die or has begun to wait, so `<CTRL-ALT-x>` can end a task that never yields (`KInts.HC:15-59`, `Sched.HC:166-181`).
- The idle task never runs code. The scheduler borrows its stack and its `CTask` for the `HLT` that waits for an interrupt when no task is ready (`Sched.HC:186-192`, `MultiProc.HC:124`).
- A dead task's `CTask` overlays `CTaskDying`: its first two members become the links of the core's dying queue, and the memory is freed 200 ms later by `TaskKillDying`, which the window manager calls (`KTask.HC:519-545`, `Adam/WinMgr.HC:442`).
- `throw` calls the catch handler of each `try` on the thrower's stack with the registers of that `try`, and only moves the stack pointer when the handler has set `Fs->catch_except` (`KExcept.HC:3-24`, `:86-114`).
- The real-time clock is read through CMOS ports 0x70/0x71 (`Kernel/KDate.HC:145-170`).
- There is no system-call vector. Everything is a direct call.

## Multicore

- A real-mode trampoline is copied to 0x97000. Core 0 broadcasts INIT, then SIPI twice (`MultiProc.HC:283-352`). The core count is however many answer, capped at 128. The ACPI MADT is not read.
- Each application processor enters long mode and waits for its Seth task (`:29-68`).
- `CCPU.tr` is left zero by `CPUStructInit`; `MPAPICInit` loads the selector from `Gs->tss->tr` instead (`MultiProc.HC:116-130,183-184`). The CCPU self pointer, logical number, empty dying queue and initial `idle_factor=0.01` are set before the Seth task pointer is published. The Rust parked-AP slice preserves those fields without creating an AP task; see [P6-AP-Startup.md](../P6-AP-Startup.md).
- GS points to the core's `CCPU` (`KernelA.HH:3391`) and FS to the current `CTask`, both set through the base MSRs (`Kernel/KUtils.HC:432-456`).
- The model is master and workers, not symmetric. Core 0 hands work out with `JobQue` and `Spawn` (`MultiProc.HC:213-245`) and forwards timer ticks to the other cores as IPIs (`KMisc.HC:56-57`).

## Devices

| Device | Implementation |
|---|---|
| Keyboard, mouse | PS/2 only, i8042 at ports 0x60/0x64 (`Kernel/SerialDev/Keyboard.HC:424-438`, `Mouse.HC:294-311`). The `SerialDev` directory holds these drivers; there is no UART code |
| PC speaker | PIT channel 2 and port 0x61 (`KMisc.HC:179-204`) |
| Display | VGA planar mode 12h at 0xA0000, or 80x25 text at 0xB8000 (`KMain.HC:65-87`, `Kernel/Display.HC:45-83`); ports 0x3C0-0x3DA (`KernelA.HH:3667-3679`) |
| PCI | BIOS32 calls B103 and B108-B10D only. Each call drops back to 32-bit mode with paging off (`PCIBIOS.HC:68-288`). No port 0xCF8 or ECAM access |
| Disks | ATA and ATAPI, polled PIO, no interrupts, no DMA (`Kernel/BlkDev/DskATA.HC:24-65`, `:361`, `:473`). Found through PCI class 0x0101 BARs or legacy ports 0x1F0/0x3F6 and 0x170/0x376 (`DskATAId.HC:34-88`, `:134-189`). `MountIDEAuto` probes the legacy ports only (`:269`). `ATARep(pmt=TRUE,just_ide=FALSE,_head=NULL)` (`DskATAId.HC:134-195`) first sets `*_head` to NULL. With `pmt` set, it prints a warning and reads one key with `GetChar(,FALSE)`: `s` or `S` returns 0, and any other key goes on to probe (`:123-132`). It then locks every registered block device, walks PCI class 0x0101 controllers unless `just_ide` is set, falls back to the legacy pairs, and returns the number of devices that answered `ATAProbe`. It does not count devices that are already registered |
| Reset | `Reboot` halts the other cores, clears the BIOS warm-boot flag at 0x472, writes the CMOS shutdown byte and pulses port 0x92 (`KMain.HC:122-133`). There is no power-off and no ACPI code |

There is no AHCI, NVMe or USB code.

## Block layer and file systems

- Structures: `CBlkDev` (a device), `CDrv` (a mounted drive), `CCacheBlk`. Sector size is 512 bytes (`KernelA.HH:2601-2744`, `:2308`).
- Device types: RAM disk, ATA, ISO file for reading, ISO file for writing, ATAPI.
- Drive letters by type (`Kernel/BlkDev/DskDrv.HC:172-186`): A-B RAM, C-L ATA, M-P ISO file read, Q-S ISO file write, T-Z ATAPI. `:` means the boot drive and `~` the home directory (`:161-170`).
- Partitions: MBR primary and extended. Type 0x88 is RedSea; FAT32 types are supported (`DskAddDev.HC:80-152`). No GPT.
- File systems: RedSea and FAT32. ISO9660 is read only far enough to recognise a "TempleOS RedSea" disc (`DskCDDVD.HC:1-63`); the file-system enum marks ISO9660 as not supported (`KernelA.HH:2661`).
- Disk cache: least-recently-used with a hash table (`DskCache.HC:1-60`).
- Compressed files: `FileRead` and `FileWrite` expand and compress `.Z` files transparently (`DskFile.HC:66-91`).

On-disk formats are in [01-ISO-and-file-formats.md](01-ISO-and-file-formats.md).

## Other services

| Service | File |
|---|---|
| String hash and hash tables. `HashTablePurge` reads the link of an entry it may have just freed (`KHashB.HC:118-134`) | `KHashA.HC:3-27`, `KHashB.HC:50` |
| `Define` string tables. `DefineLstLoad` indexes into the caller's list, not into its own copy. The unused entries of `ST_HTT_TYPES`, `ST_FILE_ATTRS` and `ST_INT_NAMES` are the shifted space (character 31), which the lexer turns into a space; an empty entry would end the list | `KDefine.HC` |
| Strings and `Print` | `StrA`, `StrB`, `StrPrint`, `StrScan` |
| Date and time. `YearStartDate` divides by 4 with a shift, which rounds down, so years before 1 start a day earlier than truncating division would give | `KDate.HC:8` |
| Math | `KMathA`, `KMathB` |
| Sort | `QSort.HC` |
| Debugger: breakpoints, single step, `Fault2`, `Panic` | `KDbg.HC` |
| Address to source line | `FunSeg.HC` |
| Minimal line editor | `EdLite.HC:58` |
| Fonts: 8x8 standard and Cyrillic | `FontStd.HC`, `FontCyrillic.HC` |
| Raw character output | `Display.HC:1-86` |
| Keyboard device hooks. `PutKey` and `PutS` walk `keydev.put_key_head` from the lowest priority; an entry takes the output by returning TRUE. `KeyDevInit` adds the input-filter device (priority 0x40000000) and the raw-screen device (0x60000000), and the `<CTRL-ALT>` callbacks C, D, F, M, N, T, V and X; Adam adds its document device and more letters with `CtrlAltCBSet` | `KeyDev.HC` |
| Message queue: `GetMsg`, `ScanMsg`. `ScanMsg` throws away the messages in front of the one it returns. `GetKey` sleeps with `TASKf_AWAITING_MSG`; `GetMsg` yields in a loop | `SerialDev/Message.HC:37,95,146` |
| Keyboard: the interrupt reads one byte and decodes it once (`KbdPktRead`); the window manager decodes the same bytes again at task level (`KbdHndlr`) and queues the keys for the focus task (`KbdMsgsQue`). `KbdBuildSC` is exported but in no header | `SerialDev/Keyboard.HC:283-425`, `Mouse.HC:313` |
| `<CTRL-ALT>` letters: `KbdBuildSC` runs the letter's callback at the level it was registered for, in the interrupt or at task level, and clears the key's new-key bit so it is not delivered. C, N, X and Del only set bits of `sys_ctrl_alt_flags`; the scheduler acts on them when it next picks a task (`HANDLE_SYSF_KEY_EVENT`): Del reboots, N (Tab) moves the focus, X kills the focus task, C points it at `Break` or marks a pending break if breaks are locked. A task with `WIf_SELF_FOCUS` set in `win_inhibit`, which every task has until the window manager clears it, is never killed or broken this way | `Keyboard.HC:333-357`, `Sched.HC:211-275` |
| Mouse: the packet handler of the window manager turns the bytes of IRQ 12 into `ms_hard`; `MsHardDrvrInstall`, spawned at boot, resets the mouse and asks for a wheel (4-byte packets) | `SerialDev/Mouse.HC` |
| Text sent to a task (`TaskText`, `XTalk`, `InStr`) runs in an "Input Filter" child task. It prints; its key device turns the characters into `MSG_KEY_DOWN` messages, and `PostMsg` sends a filter task's messages to the task it filters, flagged not to be filtered again | `Job.HC:74,242`, `SerialDev/Message.HC:1` |
| `TaskEnd` releases the task's drive and device locks, deletes its waiting and done jobs, clears the focus and resets the palette if it had the focus | `KTask.HC:445` |

## Size

| Group | Lines |
|---|---|
| KStart16/32/64 | 423 |
| Headers KernelA/B/C | 4,969 |
| KCfg and Kernel.PRJ | 234 |
| Mem/ | 1,131 |
| Sched, KTask, Job, KExcept, MultiProc | 1,910 |
| KInts, KMisc, KMain | 779 |
| PCIBIOS | 289 |
| SerialDev, KeyDev, Display | 1,448 |
| BlkDev/ | 5,609 |
| Str* | 2,132 |
| Hash, Load, Define, DataTypes, Exts, Glbls | 1,450 |
| Math, Date, QSort, Compress | 1,413 |
| KDbg, FunSeg, EdLite | 1,367 |
| Fonts | 264 |
| KUtils | 471 |

`Kernel.MAP` (2,920 lines) is a generated symbol map. `KernelB.HH` and `KernelC.HH` hold 155 and 427 `public` declarations: the kernel's interface to HolyC code.
