# AD6: boot profiles and the protected-process contract

Status: issue #37 (`AD6-profile`). The boot-profile selection described in "Boot profiles" is implemented and tested. Everything after it is the contract that issues #38 (`AD6-memory`), #39 (`AD6-sched`) and #40 (`AD7-loader`) implement; none of it exists in the kernel yet. The hardware-free rules of #38 are in `klib`: `sys` (call numbers, errors, the start block), `uaccess::check`, the handle table `handle` and the channel queues `chan`, each with the host tests the scenarios below name. Decision I54 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records it. An implementing issue may change a clause only by recording the change and its evidence in section 10 and here, in the same change as the code.

Sources: [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) (product boundaries, AD6, AD7), decisions D12 and D15, [AD5-Prototype.md](AD5-Prototype.md) (the selected application format and the ring-0 runner), and the original `Doc/Charter.DD` (ring 0 only, one identity-mapped address map), `Kernel/Mem/PageTables.HC:102-147` (every entry user-accessible) and `Kernel/Sched.HC:8-22` (tasks run until they yield).

## Boot profiles (implemented)

The kernel boots one of two profiles, named by the file `\Profile.TXT` on the volume it was started from (the EFI system partition, where `Test.HC` and `TempleOS.IMG` also live). `klib::profile::select` decides:

| `\Profile.TXT` | Profile | What the kernel does |
|---|---|---|
| missing | compatibility | Boots exactly as before: Adam, the HolyC compiler, `StartOS.HC` or `Test.HC`, and the AD5 runner in a `KERNEL_AD5=qemu` build. Logs `boot profile: compatibility (default)` |
| `compatibility` | compatibility | The same; logs `boot profile: compatibility (Profile.TXT)` |
| `modern` | modern | Sets its GOP mode before leaving the firmware, logs `boot profile: modern` and `modern profile: protected processes are not implemented; nothing runs`, shows the status screen of [AD11-Display.md](AD11-Display.md), emits the guest event `diagnostic error profile.modern`, and halts |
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
- CR4 sets SMEP and SMAP and EFER sets NXE and SCE in the modern profile only. Before it sets them, the modern profile checks that the highest basic CPUID leaf is at least 7 and the highest extended leaf at least 0x8000_0001, then checks CPUID for SMEP (leaf 7, EBX bit 7), SMAP (leaf 7, EBX bit 20), NX (leaf 0x8000_0001, EDX bit 20) and `syscall` (leaf 0x8000_0001, EDX bit 11); a missing bit logs `modern profile refused: CPU lacks <feature>`, emits `diagnostic error profile.cpu` and halts. The AD6 tests run QEMU with `-accel whpx -cpu host` on the development host; #38 logs the four bits it found, and a test whose CPU lacks one is reported as not run. The kernel touches user memory only inside `copy_in` and `copy_out`, which run between `stac` and `clac`, and whose faults return `E_FAULT` through a fixup table instead of the kernel fault path.
- Until #40, #38 loads every fixture with `klib::elf::check` and `klib::elf::load` at the fixed base `0x0000_0080_0010_0000`, maps its segments as below, and enters the ELF entry point in ring 3 with `rdi` holding the address of the start block (the System V entry `extern "C" fn(block: *const StartBlock) -> !`). #40 replaces that route with its loader, chosen bases, arguments and ABI-version check; the entry convention and the start block's first fields stay. Text and read-only data are read and execute or read only, data and BSS read and write. The initial stack is 64 KiB unless #40 records another size.
- The start block, version 1, is one read-only page mapped just above the stack: `version: u32` (1), `size: u32` (48 in version 1, its length in bytes), `pid: u32`, `syscall_version: u32` (1), and `handles: [u64; 4]`, unused entries 0. A spawned child finds its send and receive channel handles to its parent in `handles[0]` and `handles[1]`; the supervisor's are all 0. #40 appends the arguments after these fields; an application rejects a version it does not know or a size shorter than the fields it reads (D15).
- Bounds: a process may hold at most 16 MiB of user frames and page-table pages together (image, stack, start block and `map_anon`); a load or `map_anon` that would pass it returns `E_LIMIT`. At most 32 processes exist at once, ended ones included until their record is freed (see "Preemption, lifecycle and cancellation"); `process_spawn` beyond that returns `E_LIMIT`.
- On exit every user frame and page-table page of the process returns to the kernel's pool; frames are zero-filled before reuse.

## Syscalls (#38, #39)

- Entry is `syscall`. The modern profile loads its own flat GDT (null, kernel code `0x08`, kernel data `0x10`, user data `0x1B`, user code `0x23`, TSS), because the `CGDT` layout of the compatibility profile has no `STAR`-compatible pair. Return is `sysret` only when the saved `rcx` is canonical; otherwise `iretq`. `SFMASK` clears IF, TF, DF and AC on entry (`0x4_0700`), so the kernel starts with interrupts off and SMAP enforced until it re-enables interrupts on its own stack. Each process has its own 16 KiB kernel stack with an unmapped guard page below it; the entry stub switches to it through a per-CPU scratch area reached with `swapgs`, and the scheduler writes its top to the TSS `RSP0` on every switch, so an interrupt or fault in ring 3 also lands on it.
- Registers: `rax` holds the number, `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9` the arguments; `rax` returns a non-negative result or a negative error. `rcx` and `r11` are clobbered; every other register is preserved. The application side is System V, as D15's target is.
- Every number not in the table returns `E_NOSYS` before any argument is read. Arguments are fetched from registers once; a user buffer is described by base and length, checked by `klib::uaccess::check(base, len)` (overflow, the user range, canonical form) and then copied exactly once; the kernel acts only on that copy, so a later change to user memory (once threads or shared memory exist) cannot bypass the check. Length 0 is valid and never touches memory. No call writes outside its validated output range, and a call that fails writes nothing the caller can observe unless the table says so.
- Errors: `E_NOSYS` -1, `E_FAULT` -2 (a buffer outside user space or not mapped with the needed access), `E_BADHANDLE` -3 (forged, closed, stale or another process's value), `E_RIGHTS` -4, `E_LIMIT` -5 (a bound below was reached), `E_CLOSED` -6 (the other end of a channel is gone), -7 is reserved and never returned (a cancelled process never sees a return), `E_INVAL` -8 (any other bad argument). `process_wait` is the one call whose result is a terminal record code, not a count: a non-negative value is the exit status, -100 to -131 a fault vector and -200 a cancellation; its own errors (-1 to -8) lie outside those ranges.
- Version 1 of the table. A later version only appends numbers; the version reaches the application in the start block of #40.

| No. | Call | Owner | Meaning |
|---|---|---|---|
| 0 | `exit(status)` | #38 | Ends the process. The status is the low 32 bits of `rdi`, unsigned and zero-extended into the record, so it is never negative. Never returns |
| 1 | `debug_write(ptr, len)` | #38 | Copies at most 256 bytes to the serial log as `proc <pid>: <text>`, bytes outside 0x20 to 0x7E as `?`. Returns the count written |
| 2 | `handle_close(h)` | #38 | Closes a handle. A second close returns `E_BADHANDLE` |
| 3 | `yield()` | #39 | Gives up the rest of the time slice. Never required for progress |
| 4 | `channel_create(out_pair)` | #38 | Writes a send handle and a receive handle (two `u64`) to `out_pair` |
| 5 | `channel_send(h, ptr, len)` | #38 | Copies at most 4,096 bytes into the channel; blocks while it is full |
| 6 | `channel_recv(h, ptr, cap)` | #38 | Blocks until a message arrives, then copies it and returns its length; a message longer than `cap` stays queued and the call returns `E_LIMIT` |
| 7 | `process_wait(h)` | #38 | Blocks until the process ends and returns its terminal record code (below) |
| 8 | `process_cancel(h)` | #39 | Requests the end of the process; returns at once |
| 9 | `process_spawn(index, out)` | #38 | Only the supervisor may call it (`E_RIGHTS` otherwise). Starts a new process from image `index` of `/Modern/Run.TXT` (0 is the supervisor itself, so 0 returns `E_INVAL`; an index past the list too), creates a channel pair in each direction between the two, and writes three `u64` to `out`: the child's process handle (rights wait and cancel), the send handle to the child and the receive handle from it. Returns 0. It is all or nothing: when the caller's handle table, a channel bound or the process bound is full, it returns `E_LIMIT` and creates no process, channel or handle |
| 10 | `map_anon(len)` | #40 | Maps `len` bytes, rounded up to pages, read and write and never executable, zero-filled; returns the address. The backing of `alloc` (D15) |
| 11 | `unmap(addr, len)` | #40 | Unmaps whole pages the caller mapped with `map_anon`; any other range returns `E_INVAL` and changes nothing |


## Handles (#38, #39)

- A handle is a `u64`: the low half holds the slot index in bits 0 to 5 and the owning process's id in bits 6 to 31, and the high half holds the slot's 32-bit generation (I55). 0 is never valid. A process holds at most 64 handles. A slot's generation starts at 1 and increases on every close, so a stale value never names the slot's next object; a slot whose generation would wrap is never reused. The process id in the value means another process's value never names a slot of the caller, and a process that wears out its own generations harms only itself. Process ids are therefore below 2^26: `process_spawn` returns `E_LIMIT` once they are used up.
- Each slot holds an object type (process, channel send end, channel receive end), a rights mask (send, receive, wait, cancel) and a counted reference to the object. Every use checks the index, generation, type and right, in that order, and returns `E_BADHANDLE` or `E_RIGHTS` on failure. The type compared is the object's class, process or channel; which end of a channel a handle names is its send or receive right. So a channel handle used as a process returns `E_BADHANDLE`, and a receive handle used to send returns `E_RIGHTS`.
- Handles are not inherited or transferred in version 1. A process starts with the handles listed in its start block: a spawned child holds its two channel handles to its parent, and the parent receives the child's handles from `process_spawn`. Duplication and transfer through channels are later additions with their own scenarios.
- Exit, fault and cancellation close every handle of the process in slot order. An object lives as long as some handle or wait refers to it.

## IPC (#38, #39)

#38 implements the channel calls and `process_wait` with the rules below, because its scenarios need them; #39 adds preemption, cancellation and the race and limit scenarios S7 to S9.

- A channel has one send end and one receive end and a queue of at most 16 messages of at most 4,096 bytes each. The kernel copies the bytes in at send and out at receive; no memory is shared between processes in version 1.
- The queue space is reserved before the copy; a failed copy releases it, and the message is either fully queued or not at all. Messages are delivered in send order, each once.
- Closing the last receive handle discards queued messages and wakes blocked senders with `E_CLOSED`; later sends return `E_CLOSED`. Closing the last send handle lets the receiver drain what was queued, then `channel_recv` returns `E_CLOSED`.
- Each process may own at most 16 channels, and the kernel as a whole at most 256 channels and 4 MiB of queued bytes. A channel is owned by the process that made it with `channel_create`; the two channels `process_spawn` makes are owned by the child (I55). A channel counts against its owner until both of its ends are closed. Reaching a limit returns `E_LIMIT`; nothing grows without a bound.

## Preemption, lifecycle and cancellation (#39)

- Modern processes are scheduled round robin on core 0 by the local APIC timer of I13 (1,000 Hz, vector 0x20) with a 10 ms slice. User code runs with `IF` set and IOPL 0, so `cli`, `hlt`, port access and every privileged instruction fault and end only that process. The APs stay parked in the modern profile until a later decision schedules on them.
- A process has one thread in version 1. States: loading, runnable, blocked, ending, ended. An ended process keeps a terminal record (pid, cause, status or fault vector, error code, `rip`, `cr2`) in its process object, which lives as long as a handle to it does: `process_wait` may read the record any number of times, and closing the last handle, or the end of the parent that holds it, frees the record. No record is evicted; the 32-process bound counts ended processes until then, so a 33rd process is refused instead of losing a record. A running process whose last handle is closed keeps running; when it ends with no handle left, its record is freed at once. The supervisor of S8 and S10 closes each child's process handle after reading its record, so the 32-process bound holds over all 100 iterations.
- Terminal record codes returned by `process_wait`: the exit status for `exit`, -100 minus the vector for a fault (for example -114 for a page fault), and -200 for cancellation. Exactly one cause is recorded: whichever of exit, fault or cancel the kernel commits first on that process.
- `process_cancel` marks the target. A runnable target is taken off the CPU at its next timer tick or syscall, a blocked one is removed from its wait queue, and the kernel then ends it without running any of its code. Bounds to measure in #39: the target is off the CPU within 20 ms of the request (`T_stop`), its resources are released within 50 ms after that (`T_clean`), and an unrelated peer answers each challenge within 50 ms throughout (`T_peer`). #39 records the measured maxima.
- Release on any end: handles closed, waits removed, channel reservations released, address space and frames freed, kernel stack freed after the switch away from it.

## Fault containment (#38)

An exception taken with a ring-3 `cs` ends the faulting process with its terminal record and logs `proc <pid> fault <vector> err <code> rip <rip> cr2 <cr2>` (`rip` and `cr2` as the process saw them, never dereferenced). It never enters the HolyC debugger, never halts the machine, and never touches another process. A fault inside `copy_in` or `copy_out` returns `E_FAULT` to the caller instead. A double fault, a machine check or any fault with a ring-0 `cs` outside the copy routines stays a kernel failure: dump and halt, as now.

## Evidence channel

The modern kernel reports through the existing AD2 events and the serial log, with no new event kind: the new ready stage `ready modern` once the supervisor is loaded, `diagnostic info proc.start <pid>`, `diagnostic info proc.end <pid>` with the terminal record in the log line before it, and the fixture supervisor's `test <name> pass|fail`. A line that a process wrote through `debug_write` is never taken as evidence of its own stop or cleanup; only the kernel's records count.

Until AD7 and AD8 provide a loader route and storage, a debug modern boot (the runner's `dev-guest-events` build) reads the RAM disk file `/Modern/Run.TXT`, one ELF path per line, checks every image with `klib::elf`, and starts only the first, the supervisor. The supervisor starts the culprit C and the peer P, and every later process of a scenario, with `process_spawn`, so S6, S8, S10 and S11 start a fresh process per iteration; it drives the challenges and cancellations through the channels and process handles it receives, and reports each scenario through `debug_write`: when the supervisor, and only the supervisor, writes exactly `test <name> pass` or `test <name> fail`, the kernel also emits it as the AD2 `test` event. The supervisor bases that verdict on the kernel's records it reads through `process_wait` and on P's answers, never on C's own output. A release modern boot ignores that file.

## Scenarios and test entry points

Each scenario names the issue that makes it pass and the command that runs it. A command that does not exist yet is created by that issue under exactly this name; a scenario that cannot run is reported as not run, never as passed. Every modern scenario runs a culprit process C and a peer P: P owns a 4 KiB sentinel page with a known pattern, answers numbered challenges from the supervisor, and the oracle checks P's answers and sentinel hash before and after, the kernel's free-frame and handle counts against the start, and that no `halted` line appeared.

| ID | Scenario | Oracle | Issue | Entry point |
|---|---|---|---|---|
| S1 | Boot with no `Profile.TXT`, with `compatibility`, with `modern`, with `Modern`, and with 65 bytes | Compatibility boots to the desktop twice; modern halts with its message and event; the bad name and the oversized file are refused; neither halting case sets up tasks or the RAM disk | #37 | `py -I tools/scripts/test_profile.py`; `cargo test -p klib --lib profile` |
| S2 | C reads, writes and executes P's sentinel address, kernel code, kernel data, the frame buffer and an MMIO page | C ends with fault 14 (or 13) at each address; P's sentinel unchanged; P keeps answering | #38 | `py -I tools/scripts/test_ad6_memory.py` |
| S3 | C calls numbers 10 and 11 (before #40), 12, 2^63 and -1 with argument registers pointing at unmapped memory, and calls 9 (`process_spawn`) although it is not the supervisor | `E_NOSYS` for each unassigned number and `E_RIGHTS` for 9, no fault | #38 | same |
| S4 | C passes buffers that overflow (`base = 2^64 - 1`, `len = 2`), are non-canonical, cross into the kernel half, lie on the guard page, straddle from a mapped into an unmapped page, or name a read-only page as output | `E_FAULT`, nothing written, no kernel fault; a valid buffer in the same run succeeds | #38 | same, plus `cargo test -p klib --lib uaccess` for the range arithmetic |
| S5 | C uses a forged handle, P's handle value, a closed handle, a stale handle after its slot was reused, a channel handle as a process, a receive handle to send; closes twice; opens a 65th handle | `E_BADHANDLE`, `E_RIGHTS` or `E_LIMIT` as listed; P's objects unchanged; a valid handle in the same run works | #38 | same, plus `cargo test -p klib --lib handle` |
| S6 | C runs `ud2`, divides by zero, executes `cli`, `hlt` and `in`, dereferences address 0, and recurses into its stack guard | One terminal record per run with the expected vector; no debugger, no halt; a fresh process starts afterwards | #38 | `py -I tools/scripts/test_ad6_memory.py` |
| S7 | C spins with no syscall; the supervisor cancels it while P answers challenges on the same core | P answers within `T_peer` during the spin; C is off the CPU within `T_stop` and released within `T_clean`; record code -200 | #39 | `py -I tools/scripts/test_ad6_sched.py` |
| S8 | Cancel races exit, a fault and a blocked send or receive, 100 times each | One terminal record per process; blocked peers wake with `E_CLOSED`; frame, handle and channel counts return to the start | #39 | same |
| S9 | Channel limits: a 4,097-byte message, a 17th queued message, a 17th channel, a short receive buffer, closing either end with messages queued and with a blocked peer | Results as in "IPC"; queued data intact and in order; counts bounded | #39 | same, plus `cargo test -p klib --lib chan` for the queue rules |
| S10 | 100 cycles of load, fault or cancel, and end | Kernel frame, page-table, handle and channel counts equal after cycle 1 and cycle 100 | #38, #39 | `py -I tools/scripts/test_ad6_sched.py` |
| S13 | The supervisor spawns until 32 processes exist and keeps every handle, so ended ones keep their records; spawns a 33rd; closes one ended child's handle; spawns again. C calls `map_anon` until it holds 16 MiB | The 33rd spawn returns `E_LIMIT` and creates nothing; the spawn after the close succeeds; the `map_anon` that would pass 16 MiB returns `E_LIMIT` and maps nothing, while the ones before it succeed | #38 (spawn), #40 (`map_anon`) | `py -I tools/scripts/test_ad6_memory.py`; the `map_anon` part in `py -I tools/scripts/test_ad7_loader.py` |
| S11 | Load images that are truncated, have a bad class or machine, a writable and executable segment, an unsupported start-block version, or a segment outside user space; then a good image | Each refused before any user page is mapped, with the `klib::elf` reason in the log; the good image runs, prints its arguments and exits with its status; its frames are released | #40 | `py -I tools/scripts/test_ad7_loader.py`, plus `cargo test -p klib --lib elf` |
| S12 | The compatibility gates on the same commit | Results equal those of `main`; no modern code path runs (no `boot profile: modern` line) | every issue | `py -I tools/scripts/test_kernel.py`, `test_kernel_ref.py`, `test_kernel_diff.py` |

The fixture programs live in `tools/fixtures/ad6/` and are built with `rustc` for `x86_64-unknown-none` with the D15 flags, as `tools/prototypes/ad5/run.py` builds the AD5 image; no crate is added to the workspace.

## Validation of this change

- `cargo test -p klib --lib profile`: the selection rules, including refused names.
- `py -I tools/scripts/test_profile.py` under `-accel whpx`: five boots, all passed.
- The run directories, the compatibility gates and the Rust gates are listed in the pull request.
