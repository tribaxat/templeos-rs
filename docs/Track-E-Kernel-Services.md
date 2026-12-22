# Track E: kernel services, steps 3.6 to 3.13

Work plan for the rest of phase 3 of [Implementation-Plan.md](Implementation-Plan.md). It starts from the kernel that [Track-C-Kernel-Bring-Up.md](Track-C-Kernel-Bring-Up.md) left: a UEFI application that owns its GDT, IDT and page tables and logs to the serial port. Rules, layout and commands are in [../CLAUDE.md](../CLAUDE.md). All steps are done; this file records the order, the design and the checks.

## Goal

Phase 3 is done when QEMU boots to a text prompt drawn on the frame buffer, two tasks alternate with `Yield`, and the keyboard echoes. `test_kernel.py` checks all three on every machine set-up, and `cargo test` covers everything that does not touch hardware. The condition was met on 2026-12-06.

## Where code goes

| Crate | Content | Tested by |
|---|---|---|
| `klib` | Everything that needs no hardware: the generated structs (`hc`), the heap (`mem`), queues and FIFOs (`que`), hash tables and `Define` tables (`hash`), strings (`str`), `StrScan` (`scan`), dates (`date`), `QSort` (`qsort`), maths (`math`), the ACPI table parser (`acpi`), scan-code decoding (`kbd`) | Host unit tests, with expected values printed on the reference machine by probes in `tools/scripts/probes/` |
| `kernel` | One module per device class, plus the glue: `mem` (pools from the memory map, the Rust allocator), `console` (frame-buffer text), `acpi` (finds the tables), `apic` (local APIC, IOAPIC, 8259 mask), `timer` (HPET, the 1,000 Hz tick, TSC calibration), `task` (scheduler, `Spawn`, exceptions), `kbd` (i8042, messages) | `test_kernel.py`, `test_kernel_ref.py` |

`klib` functions that only read strings take byte slices and return values or `Vec<u8>`; code that works on HolyC structures (heap, hash tables, queues) takes raw pointers to the generated structs. Phase 4's thunks convert between HolyC arguments and these signatures.

## Decisions taken here

They are recorded in section 10 of [RustPort-Plan.md](RustPort-Plan.md) as I10 to I16 and are open to review.

- **Generated structs are checked in.** `klib/src/hc.rs` is the output of `hcbindgen` for `Kernel/KernelA.HH`. A build script cannot make it, because `hcbindgen` depends on `holyc`, which depends on `klib`. A test in `hcbindgen` fails when the file is stale.
- **Kernel globals keep their HolyC shape.** `cnts`, `dev`, `text`, `kbd` and the others are statics of the generated classes (`CCntsGlbls`, `CDevGlbls`, `CTextGlbls`, `CKbdStateGlbls`), because HolyC code reads them by member.
- **Code pool and data pool.** The code pool is the conventional memory between 1 MB and the original's code heap limit (`BlkPool.HC:37-42`); the data pool is the conventional memory above it. A machine with no RAM above the limit uses one pool for both, as the original does.
- **Timer.** The local APIC timer gives the 1,000 Hz tick. It and the TSC are calibrated against the HPET found through ACPI. A 32-bit HPET counter, which wraps about every five minutes, is extended to 64 bits in software (`klib::hpet`) and read on every tick. A machine without an HPET table is refused.
- **Interrupt routing.** The 8259 is remapped and fully masked. The keyboard interrupt goes through the IOAPIC to vector 0x21, the original's number.
- **Exceptions use `CExcept` as the original does**, so HolyC catch blocks can share the chain in phase 4. A throw skips Rust frames without running destructors, so kernel code that can throw holds no owned values across the call. `Panic` prints and halts; the debugger is phase 5. The callers recorded by `throw` are zero when the throw comes from Rust code, which has no frame-pointer chain.
- **Keyboard polling.** The original's window manager calls `KbdMsHndlr` and `KbdMsgsQue`. Until Adam runs, the Adam task of the Rust kernel does it every 10 ms. While no keyboard interrupt has been seen it also polls the controller, so a byte left in its buffer cannot block the keyboard.

## Steps

### E1. Generated structs and reference runs in parallel

- Generate `klib/src/hc.rs`; add the staleness test. The generator is built from `klib`, so its output goes to a temporary file first: `cargo run -q -p hcbindgen -- extracted/TempleOS /Kernel/KernelA.HH > tmp.rs`, then move it over `klib/src/hc.rs`. `rustfmt` skips the file.
- `tos_ref.py run` uses a disk name per process, so several reference runs can go at once.

Check: `cargo test` passes.

### E2. Heap (plan step 3.6)

Read first: `Kernel/Mem/BlkPool.HC`, `MemPag.HC`, `MAllocFree.HC`, `HeapCtrl.HC`.

- `klib::mem`: `BlkPoolAdd`, `BlkPoolInit`, `MemPagAlloc`, `MemPagFree`, `MemPagTaskAlloc`, `MemPagTaskFree`, `HeapCtrlInit`, `HeapCtrlDel`, `MAlloc`, `Free`, `MSize`, `MSize2`, `MHeapCtrl`, `MAllocAligned`, on the generated `CBlkPool`, `CHeapCtrl`, `CMemBlk`, `CMemUsed` and `CMemUnused`. `MAlloc` returns null when memory is out; the kernel wrapper throws `'OutMem'` (E8).
- The heap-debug lists (`_CFG_HEAP_DBG`) and the heap log hook are left out; the original builds without the first and Adam installs the second.
- `kernel::mem`: builds the pools from the memory map, Adam's heap control, and a Rust global allocator on Adam's heap, which `klib` needs for `Vec`.

Check: host tests allocate, free and reuse through every path (hash bucket, free list, whole pages, merge with the last chunk, aligned). `MSize` values for a list of sizes match a probe on the reference machine. The kernel logs pool sizes and a round trip.

### E3. Text console (plan step 3.7)

Read first: `Kernel/Display.HC:1-86`, `Kernel/FontStd.HC`, `Kernel/KMain.HC:65-87`.

- `klib/src/font.rs` holds `sys_font_std`, converted once from `FontStd.HC`.
- `kernel::console`: `RawPutChar` with the original's column counter, tab, backspace, newline, scroll and `$` handling, drawn 80 by 60 on a 640x480 area that is scaled by a whole number and centred. Every character also goes to the serial log, which is what the tests read.
- The fault dump is printed on the screen as well.

Check: a screenshot shows the text; the serial log shows the same characters.

### E4. ACPI tables (plan step 3.8)

- `klib::acpi`: checks signatures, lengths and checksums and reads the RSDP, the XSDT or RSDT, the MADT (local APIC address, IOAPICs, interrupt source overrides, processor count), HPET (base address), MCFG (first ECAM segment) and FADT (reset register, the 8042 flag). No AML.
- `kernel::acpi` maps nothing, because the low 4 GB and all RAM are identity-mapped; it walks the root table and hands each table to the parser as a byte slice.

Check: host tests on hand-built tables, including truncated and corrupt ones. The kernel logs the result under the `pc` and `q35` machines; only `q35` has an MCFG.

### E5. Local APIC, tick and TSC (plan step 3.9)

Read first: `Kernel/KInts.HC`, `Kernel/KMain.HC:89-120`, `Kernel/KMisc.HC:47-160`.

- `kernel::apic`: mask the 8259, enable the local APIC, end-of-interrupt, IOAPIC redirection entries.
- `kernel::timer`: enable the HPET, calibrate the APIC timer and the TSC against it, start the periodic tick on vector 0x20. The handler does what `IntCore0TimerHndlr` does: `cnts.jiffies` and `cnts.timer`.
- The interrupt stubs grow from 32 to 256 vectors; unclaimed ones acknowledge and return, as `IntNop` does.

Check: the kernel logs the TSC frequency and counts the jiffies in 100 ms of HPET time. A machine run with `-accel whpx` must count 99 to 101. QEMU's emulated timer loses ticks on a Windows host (28 to 76 were seen, the fewest with `-cpu max`), so the other machines must count 10 to 101.

### E6. Kernel library (plan step 3.11)

It comes before tasks, because `TaskInit` needs `HashTableNew` and `Seed`.

- `que`: `QueInit`, `QueIns`, `QueRem`, and the `CFifoU8` and `CFifoI64` functions of `KDataTypes.HC`.
- `hash`: `KHashA.HC`, `KHashB.HC`, `KDefine.HC` on the generated `CHashTable` and `CHash` classes. `HashSrcFileSet`, `HashPublic` and the colour strings wait for the compiler and the graphics code of phase 4. `HashDel` leaves a class's member list alone until `ClassMemberLstDel` is connected.
- `str`: `StrA.HC` and `StrB.HC`. `scan`: `StrScan.HC`. `date`: `KDate.HC`, and with it the `Print` codes `%D` and `%T`. `qsort`: `QSort.HC`. `math`: the rest of `KMathA.HC` and `KMathB.HC`.
- Each function is ported from its original and checked against values printed on the reference machine. Results of floating-point code may differ in the last bits, because the original computes in x87 extended precision (decision 3); the tests of `math` and `scan` allow that and nothing else.

Check: host tests pass; the differential set still passes, because `holyc` uses `klib`.

### E7. Tasks (plan step 3.10)

Read first: `Kernel/Sched.HC`, `Kernel/KTask.HC`, `Kernel/KStart64.HC:3-40`, `Kernel/MultiProc.HC` (`CPUStructInit`).

- Adam's `CTask` and core 0's `CCPU` come from the code heap; FS and GS bases point at them.
- `TaskInit`, `Spawn`, `TaskQueIns`, `TaskQueRem`, `TaskQueInsChild`, `TaskEnd`, `TaskKillDying`, `Exit`, `Kill`, `Suspend`, `TaskValidate`, `Sleep`, `SleepUntil`.
- `Yield`, the context save and restore, the idle halt and the timer interrupt's return through the scheduler are assembly, as in the original, with member offsets taken from the generated structs.
- A task entry is a Rust function in phase 3. `Spawn` passes its argument in RDI and on the stack, so the same task set-up serves HolyC entries later; the entry returns to a stub that calls `Exit`. The parts of `TaskEnd` that release drives and jobs wait for steps 4.5 and 4.10.
- The kernel leaves the firmware stack and runs on Adam's.

Check: two tasks print in turn; a third sleeps 50 ms and wakes within 2 ms of that; a task that returns is freed after `DYING_JIFFIES`.

### E8. Exceptions (plan step 3.12)

Read first: `Kernel/KExcept.HC`, `Kernel/KDbg.HC:638-647`.

- `SysTry`, `SysUntry`, `throw`, `PutExcept` and `Panic` with the original's two-step protocol: `throw` calls each catch handler with the registers of its `try`, and takes the exception when the handler sets `Fs->catch_except`.
- A Rust helper runs a function inside a try frame and reports whether it threw.
- Vector 0 throws `'DivZero'` (`KInts.HC:150-164`); `MAlloc` throws `'OutMem'`.

Check: a caught throw returns to the catcher with the right `except_ch`; a nested throw reaches the outer frame; an uncaught one prints `Except:` and panics.

### E9. Keyboard and messages (plan step 3.13)

Read first: `Kernel/SerialDev/Keyboard.HC`, `Message.HC`, `Mouse.HC` (`KbdMsHndlr`), `Kernel/Job.HC` (`TaskMsg`).

- `klib::kbd`: the three decode tables, `KbdBuildSC`, `ScanCode2Char`, `Char2ScanCode`, host-tested against the reference machine.
- `KbdInit` also writes the controller's configuration byte (interrupt on, translation on, clock released). The original inherits that state from the BIOS.
- `kernel::kbd`: i8042 set-up as `KbdInit` does it, the interrupt on vector 0x21 through the IOAPIC, `KbdPktRead`, `KbdHndlr`, `KbdMsgsQue`.
- Messages: `TaskMsg`, `ScanMsg`, `GetMsg`, `GetKey`, `GetChar`, and `GetS` without the document path. `JobsHndlr` is step 4.10.
- A prompt task prints `>` and echoes a line. The line `halt` stops the machine, which is how a test run ends.

Check: `test_kernel.py` types keys through the QEMU monitor and finds them in the log, on every machine set-up.

### E10. Close the phase

- `test_kernel.py`: the default build ends at the prompt; five fault builds end in a dump before the first task starts, and one ends in an exception that nobody catches. `run_kernel.py` types its keys when the kernel reports that the keyboard is ready.
- `test_kernel_ref.py` compares the task and timer facts that the original also has: the HPET frequency, Adam's name and stack size, and what `Spawn` writes into a new task.
- `code-review`, `simplify`, `security-review` (unsafe code, the ACPI parser), then the documentation check of `CLAUDE.md`.

## Risks

- **Packed structs.** Every generated struct is `repr(packed)`, so a reference to a member is not allowed. Members are read and written by value through raw pointers.
- **Context switch mistakes show as resets or silent corruption.** Bring the scheduler up with interrupts off first, then add the timer path. Use `TOS_QEMU_ARGS="-d int,cpu_reset"`.
- **Interrupts inside the heap.** The original disables interrupts while a heap is locked. The kernel wrapper does the same; a handler that allocates would otherwise deadlock on the lock bit.
- **Line count.** The ported library is large because the original is. No function is ported that phase 3 or phase 4 does not call.
