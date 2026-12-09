# AD6: boot profiles and the protected-process contract

Status: issue #37 (`AD6-profile`). The boot-profile selection described in "Boot profiles" is implemented and tested. Everything after it is the contract that issues #38 (`AD6-memory`), #39 (`AD6-sched`) and #40 (`AD7-loader`) implement; none of it exists in the kernel yet. Decision I54 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records it. An implementing issue may change a clause only by recording the change and its evidence in section 10 and here, in the same change as the code.

This document replaces the preparation drafts of PRs #79, #133 and #135, which were written before AD5 was selected. Their requirement and fixture tables are folded into the scenarios below.

Sources: [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) (product boundaries, AD6, AD7), decisions D12 and D15, [AD5-Prototype.md](AD5-Prototype.md) (the selected application format and the ring-0 runner), and the original `Doc/Charter.DD` (ring 0 only, one identity-mapped address map), `Kernel/Mem/PageTables.HC:102-147` (every entry user-accessible) and `Kernel/Sched.HC:8-22` (tasks run until they yield).

## Boot profiles (implemented)

The kernel boots one of two profiles, named by the file `\Profile.TXT` on the volume it was started from (the EFI system partition, where `Test.HC` and `TempleOS.IMG` also live). `klib::profile::select` decides:

| `\Profile.TXT` | Profile | What the kernel does |
|---|---|---|
| missing | compatibility | Boots exactly as before: Adam, the HolyC compiler, `StartOS.HC` or `Test.HC`, and the AD5 runner in a `KERNEL_AD5=qemu` build. Logs `boot profile: compatibility (default)` |
| `compatibility` | compatibility | The same; logs `boot profile: compatibility (Profile.TXT)` |
| `modern` | modern | Logs `boot profile: modern` and `modern profile: protected processes are not implemented; nothing runs`, emits the guest event `diagnostic error profile.modern`, and halts |
| anything else | none | Logs `boot profile refused: Profile.TXT names no known profile (compatibility or modern)`, emits `diagnostic error profile.invalid`, and halts |
| present but unusable | none | A file over 64 bytes, a directory, or one the firmware fails to open or read: logs `boot profile refused: Profile.TXT is too large`, `is a directory`, `cannot be read` or `does not fit in memory`, emits `diagnostic error profile.invalid`, and halts |

Trailing spaces, tabs, CR and LF are ignored; nothing else is, so `Modern`, a leading space or a byte-order mark is refused. Only a file the firmware reports as not found selects the default; a file that is there but cannot be used never does. The decision is made right after the kernel loads its GDT and IDT, so a fault in it is dumped, and before paging, the heap, tasks or the RAM disk are set up. In the modern profile no HolyC is compiled or run, the AD5 ring-0 runner is not reachable, and no kernel export is callable: until #38 lands there is nothing to protect and nothing that claims protection. An unknown name never falls back to either profile.

Why a file and not a build setting or a firmware load option: one kernel image serves both profiles, the runner already writes files to the boot volume per run, and OVMF's fallback boot of `BOOTX64.EFI` passes no load options. A second boot entry with load options can be added when a recovery entry needs it (AD19).

Run it with `TOS_PROFILE=modern py -I tools/scripts/run_kernel.py` (the runner writes the value to `Profile.TXT` and records it in `run.json`, and `--replay` checks its hash) or with the five-case test `py -I tools/scripts/test_profile.py`.

The compatibility profile keeps the charter: ring 0, the identity map with the user bit everywhere, cooperative tasks, the HolyC calling convention and every existing gate. Nothing below changes it, and no compatibility gate may be weakened to make a modern test pass.

## Trust boundaries

| Party | Trusted for | Not trusted for |
|---|---|---|
| Firmware and the boot volume's files | Memory map, ACPI tables, GOP, the content of `Profile.TXT` and the images (as today) | Nothing new; the kernel validates their formats as it does now |
| Modern kernel (ring 0) | Profile selection, page tables, syscall validation, handle tables, IPC queues, the scheduler, fault handling | It must never dereference a user pointer outside the copy routines, run user code to clean up, or trust a value it read from user memory twice |
| Modern process (ring 3) | Nothing. Every register at a syscall, every pointer, length, handle and message byte is hostile | |
| Another modern process | Nothing toward its peers; it reaches them only through channels it holds handles to | |
| Host harness (`run_kernel.py` and the test scripts) | Choosing the profile and the fixtures, reading serial evidence | Its timeout bounds an experiment; it never counts as a guest cancellation |
| Legacy HolyC | Everything, in the compatibility profile only | It never runs in the modern profile (D12) |

The kernel's own faults are not contained: a fault with a ring-0 `cs` keeps the present dump-and-halt path and is reported as a kernel failure, never as a contained application fault.

## Address spaces (#38)

- The modern profile builds its own page tables; the compatibility tables of `paging.rs` are not used. The kernel half is the identity map of RAM and MMIO up to the present `mem_mapped_space` top, in PML4 entry 0 only, with the user bit clear on every level, no-execute set on everything except the kernel image's code pages, and write clear on those code pages. A machine whose mapped top exceeds 512 GiB is refused in the modern profile with a logged reason.
- User space is the canonical range `0x0000_0080_0000_0000` to `0x0000_7FFF_FFFF_F000` (PML4 entries 1 to 255). Each process has its own PML4; entry 0 is shared with the kernel and entries 1 to 255 are private. 4 KiB user pages only, each either readable and writable (never executable) or readable and executable (never writable). Page 0 of user space stays unmapped as a guard, and one unmapped page lies below the user stack.
- CR4 sets SMEP and SMAP and EFER sets NXE in the modern profile only. The kernel touches user memory only inside `copy_in` and `copy_out`, which run between `stac` and `clac`, and whose faults return `E_FAULT` through a fixup table instead of the kernel fault path.
- The ELF segments are laid out by `klib::elf` rules (D15) at a base the loader chooses in user space (#40); text and read-only data are read and execute or read only, data and BSS read and write. The initial stack is 64 KiB unless #40 records another size.
- On exit every user frame and page-table page of the process returns to the kernel's pool; frames are zero-filled before reuse.

## Syscalls (#38, #39)

- Entry is `syscall`. The modern profile loads its own flat GDT (null, kernel code `0x08`, kernel data `0x10`, user data `0x1B`, user code `0x23`, TSS), because the `CGDT` layout of the compatibility profile has no `STAR`-compatible pair. Return is `sysret` only when the saved `rcx` is canonical; otherwise `iretq`.
- Registers: `rax` holds the number, `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9` the arguments; `rax` returns a non-negative result or a negative error. `rcx` and `r11` are clobbered; every other register is preserved. The application side is System V, as D15's target is.
- Every number not in the table returns `E_NOSYS` before any argument is read. Arguments are fetched from registers once; a user buffer is described by base and length, checked by `klib::uaccess::check(base, len)` (overflow, the user range, canonical form) and then copied exactly once; the kernel acts only on that copy, so a later change to user memory (once threads or shared memory exist) cannot bypass the check. Length 0 is valid and never touches memory. No call writes outside its validated output range, and a call that fails writes nothing the caller can observe unless the table says so.
- Errors: `E_NOSYS` -1, `E_FAULT` -2 (a buffer outside user space or not mapped with the needed access), `E_BADHANDLE` -3 (forged, closed, stale or another process's value), `E_RIGHTS` -4, `E_LIMIT` -5 (a bound below was reached), `E_CLOSED` -6 (the other end of a channel is gone), `E_CANCELLED` -7 (the caller is being cancelled), `E_INVAL` -8 (any other bad argument).
- Version 1 of the table. A later version only appends numbers; the version reaches the application in the start block of #40.

| No. | Call | Owner | Meaning |
|---|---|---|---|
| 0 | `exit(status)` | #38 | Ends the process with a 32-bit status. Never returns |
| 1 | `debug_write(ptr, len)` | #38 | Copies at most 256 bytes to the serial log as `proc <pid>: <text>`, bytes outside 0x20 to 0x7E as `?`. Returns the count written |
| 2 | `handle_close(h)` | #38 | Closes a handle. A second close returns `E_BADHANDLE` |
| 3 | `yield()` | #39 | Gives up the rest of the time slice. Never required for progress |
| 4 | `channel_create(out_pair)` | #39 | Writes a send handle and a receive handle (two `u64`) to `out_pair` |
| 5 | `channel_send(h, ptr, len)` | #39 | Copies at most 4,096 bytes into the channel; blocks while it is full |
| 6 | `channel_recv(h, ptr, cap)` | #39 | Blocks until a message arrives, then copies it and returns its length; a message longer than `cap` stays queued and the call returns `E_LIMIT` |
| 7 | `process_wait(h)` | #39 | Blocks until the process ends and returns its terminal record code (below) |
| 8 | `process_cancel(h)` | #39 | Requests the end of the process; returns at once |

Memory allocation for `alloc` (D15) uses a syscall `#40` adds as number 9, `map_anon(len)`, read and write, never executable.

## Handles (#38, #39)

- A handle is a `u64`: a 32-bit slot index in the low half and a 32-bit generation in the high half. 0 is never valid. A process holds at most 64 handles. A slot's generation increases on every close, so a stale value never names the slot's next object; a slot whose generation would wrap is never reused.
- Each slot holds an object type (process, channel send end, channel receive end), a rights mask (send, receive, wait, cancel) and a counted reference to the object. Every use checks the index, generation, type and right, in that order, and returns `E_BADHANDLE` or `E_RIGHTS` on failure.
- Handles are not inherited or transferred in version 1. A process starts with the handles the kernel gives it at load, listed in its start block (#40): for the fixtures, a channel pair to the supervisor and, for a supervisor process, the process handles of its children. Duplication and transfer through channels are later additions with their own scenarios.
- Exit, fault and cancellation close every handle of the process in slot order. An object lives as long as some handle or wait refers to it.

## IPC (#39)

- A channel has one send end and one receive end and a queue of at most 16 messages of at most 4,096 bytes each. The kernel copies the bytes in at send and out at receive; no memory is shared between processes in version 1.
- The queue space is reserved before the copy; a failed copy releases it, and the message is either fully queued or not at all. Messages are delivered in send order, each once.
- Closing the last receive handle discards queued messages and wakes blocked senders with `E_CLOSED`; later sends return `E_CLOSED`. Closing the last send handle lets the receiver drain what was queued, then `channel_recv` returns `E_CLOSED`.
- Each process may own at most 16 channels, and the kernel as a whole at most 256 channels and 4 MiB of queued bytes. Reaching a limit returns `E_LIMIT`; nothing grows without a bound.

## Preemption, lifecycle and cancellation (#39)

- Modern processes are scheduled round robin on core 0 by the local APIC timer of I13 (1,000 Hz, vector 0x20) with a 10 ms slice. User code runs with `IF` set and IOPL 0, so `cli`, `hlt`, port access and every privileged instruction fault and end only that process. The APs stay parked in the modern profile until a later decision schedules on them.
- A process has one thread in version 1. States: loading, runnable, blocked, ending, ended. An ended process keeps a terminal record (pid, cause, status or fault vector, error code, `rip`, `cr2`) until a `process_wait` reads it or its parent ends; at most 64 records are kept.
- Terminal record codes returned by `process_wait`: the exit status for `exit`, -100 minus the vector for a fault (for example -114 for a page fault), and -200 for cancellation. Exactly one cause is recorded: whichever of exit, fault or cancel the kernel commits first on that process.
- `process_cancel` marks the target. A runnable target is taken off the CPU at its next timer tick or syscall, a blocked one is removed from its wait queue, and the kernel then ends it without running any of its code. Bounds to measure in #39: the target is off the CPU within 20 ms of the request (`T_stop`), its resources are released within 50 ms after that (`T_clean`), and an unrelated peer answers each challenge within 50 ms throughout (`T_peer`). #39 records the measured maxima.
- Release on any end: handles closed, waits removed, channel reservations released, address space and frames freed, kernel stack freed after the switch away from it.

## Fault containment (#38)

An exception taken with a ring-3 `cs` ends the faulting process with its terminal record and logs `proc <pid> fault <vector> err <code> rip <rip> cr2 <cr2>` (`rip` and `cr2` as the process saw them, never dereferenced). It never enters the HolyC debugger, never halts the machine, and never touches another process. A fault inside `copy_in` or `copy_out` returns `E_FAULT` to the caller instead. A double fault, a machine check or any fault with a ring-0 `cs` outside the copy routines stays a kernel failure: dump and halt, as now.

## Evidence channel

The modern kernel reports through the existing AD2 events and the serial log, with no new event kind: `ready modern` once the first process is loaded, `diagnostic info proc.start <pid>`, `diagnostic info proc.end <pid>` with the terminal record in the log line before it, and the fixture supervisor's `test <name> pass|fail`. A line that a process wrote through `debug_write` is never taken as evidence of its own stop or cleanup; only the kernel's records count.

Until AD7 and AD8 provide a loader route and storage, a debug modern boot (the runner's `dev-guest-events` build) starts the processes named in the RAM disk file `/Modern/Run.TXT`, one ELF path per line, the first being the supervisor. A release modern boot ignores that file.

## Scenarios and test entry points

Each scenario names the issue that makes it pass and the command that runs it. A command that does not exist yet is created by that issue under exactly this name; a scenario that cannot run is reported as not run, never as passed. Every modern scenario runs a culprit process C and a peer P: P owns a 4 KiB sentinel page with a known pattern, answers numbered challenges from the supervisor, and the oracle checks P's answers and sentinel hash before and after, the kernel's free-frame and handle counts against the start, and that no `halted` line appeared.

| ID | Scenario | Oracle | Issue | Entry point |
|---|---|---|---|---|
| S1 | Boot with no `Profile.TXT`, with `compatibility`, with `modern`, with `Modern`, and with 65 bytes | Compatibility boots to the desktop twice; modern halts with its message and event; the bad name and the oversized file are refused; neither halting case sets up tasks or the RAM disk | #37 | `py -I tools/scripts/test_profile.py`; `cargo test -p klib --lib profile` |
| S2 | C reads, writes and executes P's sentinel address, kernel code, kernel data, the frame buffer and an MMIO page | C ends with fault 14 (or 13) at each address; P's sentinel unchanged; P keeps answering | #38 | `py -I tools/scripts/test_ad6_memory.py` |
| S3 | C calls number 9 (before #40), number 2^63 and -1, with argument registers pointing at unmapped memory | `E_NOSYS` each time, no fault | #38 | same |
| S4 | C passes buffers that overflow (`base = 2^64 - 1`, `len = 2`), are non-canonical, cross into the kernel half, lie on the guard page, straddle from a mapped into an unmapped page, or name a read-only page as output | `E_FAULT`, nothing written, no kernel fault; a valid buffer in the same run succeeds | #38 | same, plus `cargo test -p klib --lib uaccess` for the range arithmetic |
| S5 | C uses a forged handle, P's handle value, a closed handle, a stale handle after its slot was reused, a channel handle as a process, a receive handle to send; closes twice; opens a 65th handle | `E_BADHANDLE`, `E_RIGHTS` or `E_LIMIT` as listed; P's objects unchanged; a valid handle in the same run works | #38 (channels from #39) | same, plus `cargo test -p klib --lib handle` |
| S6 | C runs `ud2`, divides by zero, executes `cli`, `hlt` and `in`, dereferences address 0, and recurses into its stack guard | One terminal record per run with the expected vector; no debugger, no halt; a fresh process starts afterwards | #38 | `py -I tools/scripts/test_ad6_memory.py` |
| S7 | C spins with no syscall; the supervisor cancels it while P answers challenges on the same core | P answers within `T_peer` during the spin; C is off the CPU within `T_stop` and released within `T_clean`; record code -200 | #39 | `py -I tools/scripts/test_ad6_sched.py` |
| S8 | Cancel races exit, a fault and a blocked send or receive, 100 times each | One terminal record per process; blocked peers wake with `E_CLOSED`; frame, handle and channel counts return to the start | #39 | same |
| S9 | Channel limits: a 4,097-byte message, a 17th queued message, a 17th channel, a short receive buffer, closing either end with messages queued and with a blocked peer | Results as in "IPC"; queued data intact and in order; counts bounded | #39 | same, plus `cargo test -p klib --lib chan` for the queue rules |
| S10 | 100 cycles of load, fault or cancel, and end | Kernel frame, page-table, handle and channel counts equal after cycle 1 and cycle 100 | #38, #39 | `py -I tools/scripts/test_ad6_sched.py` |
| S11 | Load images that are truncated, have a bad class or machine, a writable and executable segment, an unsupported start-block version, or a segment outside user space; then a good image | Each refused before any user page is mapped, with the `klib::elf` reason in the log; the good image runs, prints its arguments and exits with its status; its frames are released | #40 | `py -I tools/scripts/test_ad7_loader.py`, plus `cargo test -p klib --lib elf` |
| S12 | The compatibility gates on the same commit | Results equal those of `main`; no modern code path runs (no `boot profile: modern` line) | every issue | `py -I tools/scripts/test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py` |

The fixture programs live in `tools/fixtures/ad6/` and are built with `rustc` for `x86_64-unknown-none` with the D15 flags, as `tools/prototypes/ad5/run.py` builds the AD5 image; no crate is added to the workspace.

## Validation of this change

- `cargo test -p klib --lib profile`: the selection rules, including refused names.
- `py -I tools/scripts/test_profile.py` under `-accel whpx`: five boots, all passed on 2026-12-10 (runs `target/runs/20261210-000156-22892-0` to `-000305-22892-0`). An earlier four-case run on 2026-12-09, before the review fix that refuses an unusable file, also passed, and a `--replay` of its modern run booted the same kernel and `Profile.TXT` again and printed the same two lines.
- The compatibility gates and the Rust gates are listed in the pull request with their results.
