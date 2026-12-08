# P6-jobs: Seth tasks and cross-core jobs

Design for issue #20, the part of phase 6 that runs Seth tasks, idle tasks, cross-core jobs and tick forwarding once the application processors are running. Starting the processors from the MADT is issue #19 (P6-cores) and is not covered here.

Status: design only. Nothing in this document is implemented yet. Work on the kernel waits for #19's AP start-up to be merged into `main`, because this design needs a running second core and the per-core structures that #19 creates. This document does not specify #19's start-up procedure. Section 5 lists only what this work needs from it.

All original paths are inside `extracted/TempleOS/`. Rust paths are relative to the repository root, at the revision this document was written against (`e15d80b`).

## 1. Reference behaviour

### 1.1 Model

TempleOS uses a master and workers, not SMP (`Doc/MultiCore.DD:1-3`). Core 0 runs Adam and every window. The scheduler never moves a task from one core to another. Each core has an executive task: Adam on core 0, and a Seth task on every other core. The Seth task is the parent of every task on its core and the head of that core's circular run queue (`Sched.HC:1-6`, `:32-35`). Work reaches other cores in two ways. `JobQue` gives a function call to a core's Seth task. `Spawn` with `target_cpu>=0` asks the Seth task to spawn a task on that core (`KTask.HC:242-253`).

### 1.2 Per-core state

- `cpu_structs` is an array of `MP_PROCESSORS_NUM` (128) `CCPU` records (`KernelA.HH:316`, `:3391-3408`). It is allocated from Adam's code heap because the AP start-up code uses its 32-bit address (`MultiProc.HC:364-366`). Its GS base points to the core's own record. `Gs->num` is the core number.
- `CPUStructInit` (`MultiProc.HC:116-130`) zeroes the record. It sets `addr` (a pointer to itself), `num`, `idle_factor=0.01` and an empty dying queue. After the Adam heap is ready, it also spawns an idle task that is not queued, sets `TASKf_IDLE` on it and builds a TSS with `TSSNew`. Finally it stores `seth_task`. The AP spins until `seth_task` is no longer null (`MultiProc.HC:62-64`).
- `TSSNew` (`MultiProc.HC:76-114`) creates one TSS per core. It has three `MEM_INTERRUPT_STK` interrupt stacks and fills the GDT entries `tr[cpu_num]` and `tr_ring3[cpu_num]`.
- `MPAPICInit` (`MultiProc.HC:171-190`) turns on the local APIC and writes `dev.mp_apic_ids[Gs->num]` from the APIC ID register. It writes the logical destination and DFR registers, loads TR and, on an AP, loads the shared IDT (`IntInit1`, `KInts.HC:180-193`) and sets `RFLAGG_NORMAL`.

### 1.3 Start-up (context for #19 only)

`Core0StartMP` (`MultiProc.HC:283-352`) broadcasts INIT and then SIPI twice, and counts the cores that answer under `mp_cnt_lock`. For each AP, it spawns a task called `"Seth Task CPU%02X"` with entry `CoreAPSethInit` and stack size `MEM_SETH_STK` (`KernelA.HH:2841`, 2 MB). The spawn flags are `0`, so the task is not queued. Its `rflags` is set to `RFLAGG_START`. The new task becomes `cpu_structs[i].seth_task` (`:336-343`). The AP stores its `CCPU` pointer in `seth_task->gs` and restores the task's context (`:65-68`). `CoreAPSethInit` runs `MPAPICInit` and then jumps to `CoreAPSethTask` (`:275-281`). Core 0 waits until every Seth task sets `TASKf_AWAITING_MSG` (`:346-348`). Only then does it publish `mp_cnt` (`:351`). KMain sets `RLf_MP` afterwards (`KMain.HC:196-201`). If `mp_cnt>1` already, `Core0StartMP` first halts the other cores and deletes their job queues (`:298-306`).

### 1.4 The Seth loop and the idle path

`CoreAPSethTask` (`MultiProc.HC:194-211`) repeats these steps:

1. Turn interrupts on with `STI`.
2. Run `TaskKillDying`.
3. Take the `JOBCf_LOCKED` lock of its `srv_ctrl` and run `JobRunOne` while jobs are waiting.
4. With interrupts off (`CLI`), set `TASKf_AWAITING_MSG` while the lock is still held, and then release the lock.
5. Set `TASKf_IDLE`, call `Yield` and clear `TASKf_IDLE`.

Setting the waiting flag before the lock is released is what prevents a lost wake-up against `JobQue`. When the scheduler finds no ready task on a core, it borrows the idle task's stack and runs `STI; HLT` (`Sched.HC:191-209`). Any interrupt continues at `SYS_IDLE_PT`, which restarts the scan from the Seth task.

### 1.5 Jobs across cores

- `JobQue(fp,data,target_cpu=1,flags=1<<JOBf_FREE_ON_COMPLETE,job_code=JOBT_CALL,...)` (`MultiProc.HC:213-245`) throws `'MultCore'` unless `0<=target_cpu<mp_cnt`. It allocates the job with `ACAlloc` on Adam's heap and targets `cpu_structs[target_cpu].seth_task->srv_ctrl`. With interrupts off, it acquires the lock with `while (LBts) Yield`. If the queue was empty and `LBtr(TASKf_AWAITING_MSG)` was set, it sends `MPInt(I_WAKE,target_cpu)`. It then inserts the job and releases the lock. The default flags free the job when it finishes, so a caller that wants the result passes `flags=0` (`Demo/MultiCore/Lock.HC:25-28`).
- `SpawnQue` (`MultiProc.HC:247-273`) queues `JOBT_SPAWN_TASK`. It waits for `JOBf_DONE` with `TASKf_IDLE` set and `Yield`, removes the job under the target's lock and returns `spawned_task`. On the target core, `JobRunOne` calls `Spawn` with `aux1` as the parent and `aux2` as the stack size (`Job.HC:279-289`). This means the parent and `task->gs` come from the target core's Seth task (`KTask.HC:257-259`).
- `JobRunOne` (`Job.HC:269-347`) handles `JOBT_CALL` and `JOBT_EXE_STR`. It removes the job, sets `JOBf_DISPATCHED`, releases the lock and runs the job inside `try`. A throw sets `Fs->catch_except=TRUE`, and `res` stays at its `ACAlloc` value of 0. If the job has no master, `JOBf_FREE_ON_COMPLETE` is clear and the call finished, the job goes to the done queue of the control it was queued on (that is, the Seth task's queue) and `JOBf_DONE` is set (`:336-344`).
- `JobResGet(rqst)` (`Job.HC:199-219`) waits for `JOBf_DONE` with `TASKf_IDLE` and `Yield`. `JobResScan` (`:164-197`) then takes the job out of `rqst->ctrl`'s done queue under that core's lock and frees it. All of this runs on the calling core and locks the other core's queue.
- `TaskExe`, `TaskText` and `TaskMsg` (`Job.HC:39-162`) work on a task on any core in the same way: lock, clear `TASKf_IDLE` and `TASKf_AWAITING_MSG`, insert, unlock. They send no IPI. A servant task on an AP learns about the job at that core's next scheduler pass, which the forwarded tick causes (section 1.6). `SrvTaskCont` (`KTask.HC:368-381`) sets `TASKf_AWAITING_MSG` after `JobsHndlr` has released the lock. This is a window for a lost wake-up that the original has for a servant on an AP (see risk R6).

### 1.6 Interrupts between processors and the tick

- `MPInt(num,cpu)` (`MultiProc.HC:132-147`): if `cpu>=mp_cnt`, it returns silently before `RLf_MP` and throws `'MultCore'` after it. Otherwise, with interrupts off, it waits until the ICR delivery-status bit (`0x1000`) is clear. It writes the destination APIC ID `dev.mp_apic_ids[cpu]<<24` to ICR high and `0x4000+num` to ICR low (fixed delivery, level assert).
- `MPIntAll(num)` (`:149-157`) sends to all cores except the caller (`0xC4800+num`). `MPNMInt` (`:159-162`) sends an NMI to all except the caller. `MPHalt` (`:164-169`) sets `mp_cnt=1`, sends `MPNMInt` and busy-waits for 10 ms. The NMI vector is `_SYS_HLT` (`KInts.HC:209`). `Reboot` calls `MPHalt` when `mp_cnt>1` (`KMain.HC:122-133`).
- Tick: only core 0 receives the timer interrupt. `IRQ_TIMER` (`KInts.HC:16-59`) is the same handler on every core. It counts `total_jiffies` and `idle_pt_hits` and calls the profiler hook. On core 0 it calls `IntCore0TimerHndlr`. On an AP it only sends the LAPIC EOI. `IntCore0TimerHndlr` (`KMisc.HC:47-59`) takes `SEMA_SYS_TIMER` when `mp_cnt>1`. It increments `cnts.jiffies` with a `lock` and advances `cnts.timer`, then sends `MPInt(I_TIMER,i)` to every AP. `SysTimerRead` takes the same semaphore (`KMisc.HC:61-78`). The forwarded tick is what wakes a halted AP, lets `Sleep` expire there and makes the AP scheduler notice `TASKf_KILL_TASK`.
- `I_WAKE` (`0x31`, `KernelA.HH:308`) is `INT_WAKE` (`KInts.HC:5-14`): an EOI and an `IRET`. It exists only to end the `HLT`.
- Crash on an AP: a divide fault or a debugger entry on core `n>0` sets `mp_cnt=1` and fills `dbg.mp_crash`. It sends `MPInt(I_MP_CRASH,0)` and halts (`KInts.HC:150-164`, `KDbg.HC:569-576`). On core 0, `IntMPCrash` (`MultiProc.HC:379-389`) switches to raw mode, prints the CPU, task and RIP, and panics.
- `HANDLE_SYSF_KEY_EVENT` handles `<CTRL-ALT>` keys only on core 0. On an AP it goes straight back to `RESTORE_RSI_TASK2` (`Sched.HC:211-217`).

### 1.7 Cancellation

`Kill` (`KTask.HC:48-75`) refuses the window manager and every `cpu_structs[i].seth_task` for `i<mp_cnt`. For any other task it sets `TASKf_KILL_TASK` and, with `wait`, yields until the task is invalid or the flag is clear. The task's own core ends it in the scheduler (`Sched.HC:177-178`, `TaskEnd` at `KTask.HC:445-526`). `TaskEnd` takes the task's `TASKf_TASK_LOCK` and `JOBCf_LOCKED`, and deletes the waiting and done job queues. It queues the task on **its own core's** dying queue under `CPUf_DYING_TASK_QUE`. That core's `TaskKillDying` frees it after `DYING_JIFFIES` (`KTask.HC:528-545`). A job that is already running cannot be cancelled. Only its task can be killed.

### 1.8 Locks the original relies on

| Shared state | Lock | Source |
|---|---|---|
| A task's job queues | `JOBCf_LOCKED` in `srv_ctrl.flags`, with interrupts off | `Job.HC:54`, `:104`, `:147`, `:175`, `:321`, `:355`; `MultiProc.HC:237` |
| Block pools and heaps | `BPlf_LOCKED` and `HClf_LOCKED`, with interrupts off | `Mem/BlkPool.HC:7`, `Mem/MemPag.HC:23`, `:90`, `Mem/HeapCtrl.HC:21` |
| Device memory | `SEMA_DEV_MEM` | `Mem/MemPhysical.HC:64-135` |
| Tick counters | `SEMA_SYS_TIMER` | `KMisc.HC:50-55`, `:66-75` |
| Dying queue | `CPUf_DYING_TASK_QUE` (per core) | `KTask.HC:520-523`, `:533-542` |
| Window values of a task | `TASKf_TASK_LOCK` | `KTask.HC:291-298`, `:481` |
| AP count at start-up | `mp_cnt_lock` | `MultiProc.HC:37-45` |
| Sound | `SEMA_SND`, try-lock | `KMisc.HC:183-202` |

The original compiler has no lock. Each task defines symbols in its own `Fs->hash_table`, and `HashAdd` only disables interrupts (`KHashA.HC:179-224`). `lock{}` sets `ICf_LOCK`, which puts a `LOCK` prefix on read-modify-write instructions (`Compiler/BackLib.HC:451`, `:658`).

### 1.9 Programs that use it

`Demo/MultiCore/`: `Lock.HC` (`JobQue` to cores 0 and 1, `flags=0`, `JobResGet`, `lock` increments), `MPAdd.HC` and `Primes.HC` (one job per core and `Gs->num`), `MPRadix.HC` (`Spawn(..,i)` and `LBtr` on a shared bit mask), `Palindrome.HC`, `MPPrint.HC` (jobs that print into a shared document), `LoadTest.HC` (three tasks spawned on core 1, one of them running `Cmp("Compiler")` in a loop while Adam logs, plus `lock{}` decrements) and `Interrupts.HC` (`IntEntrySet` and `MPInt(I_USER,1)`). In the OS test suite, the entries skipped when `mp_cnt==1` are MPRadix, LoadTest, MPPrint, Lock, Interrupts (`Misc/OSTestSuite.HC:1559-1564`) and CPURep (`:1697`). These are the suite IDs 29 to 33 and 162 (`docs/G8-Baseline-Preparation.md`). `Adam/CPURep.HC` runs a job on every core.

## 2. The Rust kernel today

| Area | Today | Change needed |
|---|---|---|
| `CCPU` storage | One record from `mem::calloc` in `task::init` (`kernel/src/task.rs:770-815`). `cpu_structs` is exported as `task::CPU0` (`kernel/src/exports.rs:2580`), so it points to one record | An array of `MP_PROCESSORS_NUM` records in the code heap. `cpu_structs` must point to element 0, because HolyC indexes it (`KTask.HC:62-63`, `MultiProc.HC:233`) |
| Idle task | Spawned on core 0 with `queue=false` (`task.rs:806-809`) | One for each core. `task::spawn` takes the parent's `gs`, so the caller passes that core's Seth task as the parent |
| Seth task | Adam is core 0's Seth task. There is no AP loop | A Rust port of `CoreAPSethTask` with the flag order of section 1.4 |
| `JobQue` | Always queues on `(*cpu::gs()).seth_task` and clears `TASKf_AWAITING_MSG` without an IPI (`kernel/src/api/desk.rs:1384-1424`) | Target `cpu_structs[target_cpu].seth_task`. Send `I_WAKE` under the original's condition. Take the lock with interrupts off, as the original does |
| `Spawn` | `_target_cpu` is ignored (`kernel/src/api.rs:379-395`) | Use `SpawnQue` when `target_cpu>=0` |
| `Kill` | Refuses only the caller core's Seth task (`task.rs:897-910`) | Loop over `cpu_structs[0..mp_cnt]` |
| IPIs | `apic.rs` has `eoi` and the timer, but no ICR (`kernel/src/apic.rs`) | `apic::ipi(apic_id, vector)`, `ipi_all_but_self(vector)` and `nmi_all_but_self()`, with the delivery-status wait. Exports `MPInt`, `MPIntAll`, `MPNMInt`, `MPHalt` |
| Tick | `irq_timer` always calls `timer::tick` (`task.rs:214-243`), and `tick` increments `jiffies` without a lock (`kernel/src/timer.rs:53-62`). The LAPIC timer runs on core 0 (I13) | Only core 0 calls `tick`, which forwards `I_TIMER` to cores `1..mp_cnt`. APs send only the EOI. `SEMA_SYS_TIMER` around the counters |
| `I_WAKE`, `I_MP_CRASH` | No gates | `I_WAKE`: EOI and return. `I_MP_CRASH`: core 0 prints and panics |
| TSS | One static `TSS` loaded on core 0 (`kernel/src/cpu.rs:38`, `:380-421`) | A TSS for each core in `tr[n]`, with its own IST stacks. Probably #19's work; see section 5 |
| Faults on an AP | `fault_common` (`cpu.rs:106`) dumps the fault and enters the debugger on the faulting task's stack | When `Gs->num>0`: set `mp_cnt=1`, fill `dbg.mp_crash`, send an IPI to core 0 and halt, as in `KDbg.HC:569-576` |
| `<CTRL-ALT>` keys | `handle_ctrl_alt` calls `ctrl_alt` on any core (`task.rs:197-203`, `:1065`) | Core 0 only, as in `Sched.HC:214-217` |
| `Reboot` | `kernel/src/api/desk.rs:626` | `MPHalt` first when `mp_cnt>1` |
| `task_num` | `NUM_SPAWNED` is incremented without `lock` (`task.rs:29`, `:614-616`) | `lock xadd`. The original's `sys_num_spawned_tasks++` (`KTask.HC:197`) is not locked; this is a deliberate improvement with no visible difference |
| Dying queue | Per core through `Gs` (`task.rs:1114-1145`). Its comment assumes one core | Already per core in the original. Only the comment's reasoning changes |
| Heap | `klib::mem` takes the pool and heap lock bits. The kernel turns interrupts off around every call (`kernel/src/mem.rs:162-224`) | None. The same bits protect it across cores |
| Compiler | `hc::STATE` is `Rc<UnsafeCell<..>>`, shared by every compilation (`kernel/src/hc.rs:12-28`, `:85-92`; `holyc/src/prs.rs:30`). `CmpCtrlNew` keeps a `Prs`, holding clones of those `Rc`s, in the `CCS` map after it returns to HolyC; `CmpCtrlDel` drops it later (`kernel/src/api/cmp.rs:30-35`, `:83-104`). It is safe now only because tasks switch inside generated code | A compiler lock taken per operation (section 3.4), plus the prerequisites of section 3.5 |
| Compiler services | The back end owns one `Svc` (`holyc/src/run.rs:74`, `:123`). Service thunks for names the kernel does not export (`StreamPrint`, `Option`, `GetOption`, `MemberMetaData`, `MemberMetaFind`) get its address baked in (`run.rs:201-218`, `:268-300`). They mutate it from generated code, which runs outside any compiler operation: `streams` (`holyc/src/svc.rs:15-16`, `:537-547`), `opts`, `copies`, `lists`, `recs`, `published` and the `throw` hand-off that the thunk reads after the service returns (`svc.rs:12-30`, `run.rs:287-299`). `#exe{}` pushes and pops `svc.streams`, one stack shared by every task (`run.rs:489-505`). The original keeps the stream per task in `Fs->last_cc` (`Compiler/CMisc.HC:68-80`) | Unresolved prerequisite (section 3.5) |
| `sys_focus_task` | Written from any core: `job_run_one` for `JOBf_FOCUS_MASTER` (`kernel/src/job.rs:353-358`, original `Job.HC:328-330`), `task_end` (`kernel/src/task.rs:998-1000`, original `KTask.HC:492-498`) and the debugger (`kernel/src/api/dbg.rs:663`, `:735-737`, original `KDbg.HC:550`, `:604`). Read by `Exit` (`kernel/src/api.rs:400`), key delivery (`kernel/src/kbd.rs:321`), `<CTRL-ALT>` handling (`task.rs:1039`, `:1080`) and `PutKey` (original `KeyDev.HC:7`, `:38`) | The protocol of section 3.6 |
| `lock{}` | No `LOCK` prefix is emitted (`holyc/src/codegen.rs:1866-1869`, marked as a shortcut for phase 6) | Emit `LOCK` on the read-modify-write instructions of the body, as `ICf_LOCK` does. This is a change to the compiler back end and needs the `diff` gate |
| Serial log | `serial.rs` has no lock (`kernel/src/serial.rs:45`), so lines from two cores interleave | A spin lock for each line. Fault handlers keep the lock-free path |
| Task stacks (I37) | Page-aligned heap blocks. The page tables do not change | None. No TLB shootdown is needed while the page tables stay fixed after boot |
| Job running | `job::job_run_one` follows `Job.HC` (`kernel/src/job.rs:287-369`) | None for cross-core use: its locks are already the `srv_ctrl` bits |

## 3. Target design

### 3.1 Per-core records and tasks

`task::init` allocates the array of 128 `CCPU` records in Adam's code heap, below 2 GB as required by I11. It initialises element 0 as it does today, and `CPU0` and `cpu_structs` point to element 0. For each AP that #19 starts, core 0 does the following, in the original's order:

1. Spawn `"Seth Task CPU%02X"` with stack `MEM_SETH_STK`, not queued, with `rflags=RFLAGG_START`.
2. Run `CPUStructInit(i, &cpu_structs[i], seth)`. This creates the idle task with the Seth task as its parent, so that `gs` is correct, and builds the TSS if #19 does not.
3. Publish `seth_task` last, with a release store.

The AP waits for `seth_task`, sets `seth->gs` and its own GS and FS bases, and restores the Seth task's context. This is the point where #19's start-up hands over (section 5). The Seth task runs the `MPAPICInit` work that remains after #19 and then enters the Seth loop. Core 0 publishes `mp_cnt` only after every Seth task shows `TASKf_AWAITING_MSG`, and then sets `RLf_MP`.

### 3.2 The Seth loop

A Rust function that follows `CoreAPSethTask` line by line and reuses `job::job_run_one` and `task::task_kill_dying`. The waiting flag is set while `JOBCf_LOCKED` is held and interrupts are off. Nothing in it owns a `Vec`, `Box` or `String`, because `job_run_one` calls HolyC code that can throw.

### 3.3 Interrupts between processors and the tick

`apic.rs` gets the ICR functions. It is the only module that touches APIC registers. `MPInt` and the other exported functions validate `cpu` against `mp_cnt` and `RLf_MP` as in section 1.6, then call `apic.rs`. `dev.mp_apic_ids` is filled from what #19 enumerates. `timer::tick` runs only when `Gs->num==0`. It takes `SEMA_SYS_TIMER` when `mp_cnt>1`, increments `jiffies` with `lock`, advances `timer`, releases the semaphore and sends `I_TIMER` to cores `1..mp_cnt` before the EOI. `irq_timer` on an AP sends only the EOI. This choice follows the reference: one writer of `jiffies` and one clock. It also keeps `CPURep`'s per-core `total_jiffies` comparable. The alternative, a LAPIC timer on each core, was rejected because `jiffies` and the idle wake would then depend on separate timers.

### 3.4 The compiler lock

Two cores must not use the shared compiler state at the same time. That state is `hc::STATE`, the `CCS` map, and the `Rc` counts of every `Prs`. Sharing it would race on the non-atomic `Rc` counts and on the `UnsafeCell` contents. A lock is necessary, but it is **not sufficient** on its own. Generated code also mutates shared compiler state through the service thunks. Section 3.5 lists what must be settled before a second core compiles.

**Lock lifetime is one compiler operation, not the life of a parser.** A `Prs` can outlive any single kernel call. `CmpCtrlNew` keeps it in `CCS` and returns a `CCmpCtrl` to HolyC. The task may then yield, run for a long time or die before `CmpCtrlDel` drops the parser. The lock is therefore never held between kernel calls.

- **The lock.** It lives in `kernel/src/hc.rs` and has an owner (`*mut CTask`) and a depth. If the owner is `Fs`, acquiring only increments the depth. Any other caller waits with `Yield`, never with interrupts off, because the owner may be a task on the same core.
- **What counts as an operation.** One entry from HolyC or from the kernel into the compiler, from its start to its return: an `ExePutS`, `ExePrint` or `#include` step, `CmpCtrlNew`, `CmpCtrlDel`, each `Lex*` and `LexExpression*` call of `kernel/src/api/cmp.rs`, `Cmp`, a `JOBT_EXE_STR` job, and each compiler service a thunk enters (section 3.5). Every clone and drop of the `Rc`s happens inside an operation. This covers `prs()`, `drop(p)` in `CmpCtrlNew`'s error path and the `CCS` remove in `CmpCtrlDel`. So does every lookup, insert and remove in the `CCS` map. A `Prs` stored in `CCS` holds `Rc` clones but no lock.
- **Release points inside an operation.** The lock is released around every call into generated code (`hc::call`, the `task::call` uses that run compiled code, `#exe` statements, `run_expr`). It is also released around every host callback that can yield or run HolyC: the `more` callback that `CCF_PMT` installs (`cmp.rs:98-99`, which reaches `cmd_line_pmt` and `GetStr`), and any later callback of the same kind. The depth is saved before the release and restored after it, so nested compilation (`ExePrint` inside `#exe`, `Cmp` inside a job) acquires the lock again. Invariant: **while generated code or a yielding callback runs, its task owns no compiler lock.**
- **Leaving without a return.** A throw drops the Rust frames between it and the catch without running destructors (I15). No guard type or destructor releases the lock on that path, and this design relies on none. Instead, three rules apply:
  1. A throw raised by Rust code inside an operation (`compile_error`, `unbound`, a `'Compiler'` throw in `cmp.rs`) calls `release_all` first. This drops the owner and the depth.
  2. As a backstop, `task::throw` releases a lock that `Fs` owns, and logs it as a missed release, before it walks the `CExcept` chain.
  3. A catch inside an operation, such as a Rust `tried` around generated code, re-acquires the lock with the saved depth before it touches compiler state again.

  By the invariant, a throw from generated code is raised while the task owns no lock. So a catch anywhere outside an operation finds the lock free.
- **Cancellation.** A task can be ended while it owns the lock. A timer tick lands on `restore_rsi_task`, which ends a task flagged `TASKf_KILL_TASK` (`task.rs:165-167`). `<CTRL-ALT-C>` redirects a task to `Break`. In both cases the task may be inside Rust compiler code with interrupts on. `task_end` therefore releases a lock the dying task owns and logs it. Ending a task in the middle of an operation can leave the shared compiler state half-updated. That is already possible on one core today. Whether such a state is safe to compile on afterwards is unsettled (section 3.5, item 4). A `Prs` left in `CCS` by a dead task holds `Rc` clones and memory, which leak. They hold no lock.

The rejected alternative is to compile only on core 0. It would run `Cmp("Compiler")` from `LoadTest` in another task's context and change `Fs`-dependent behaviour.

### 3.5 Unresolved prerequisites for compiling on a second core

The following must be designed, implemented and tested before step 3 lets an AP compile or run code that calls a compiler service. Each changes the holyc crate or its `Host` interface, so this document does not claim the holyc crate stays unchanged.

1. **Shared service state.** The `Svc` services mutate one shared `Svc` from generated code, outside any operation (section 2). Every `FUNS` service the kernel does not shadow must run as a compiler operation: it takes the lock on entry and releases it before it returns or throws. This needs a hook from `Svc` or the thunk into the kernel's lock, through `Host` or a service wrapper in `kernel/src/hc.rs`. Undecided.
2. **The `throw` hand-off.** A service stores an exception in `Svc::throw`, and the thunk reads and clears it after the service returns (`run.rs:287-299`). Under the lock alone, another core's service can overwrite it in between. The hand-off must happen inside the operation or move to per-task storage. Undecided.
3. **The `#exe{}` stream context.** `svc.streams` is one stack for every task. Two overlapping `#exe{}` blocks, in tasks on two cores or in two tasks on one core whose `#exe` code yields, put `StreamPrint` text into each other's blocks. They can also pop each other's buffers. The original keeps the stream per compilation in `Fs->last_cc` (`Compiler/CMisc.HC:68-80`). The stream stack must become per task or per `Prs`, and be found from `Fs` when the service runs. This is a behaviour fix and needs reference evidence (probe P7).
4. **Generated-code thunks.** Every thunk the back end makes must be audited: service thunks, kernel thunks whose kernel function reaches `hc::state()`, `hc::prs()`, `CCS` or the symbol mirror (`HashFind`, `Define*`, `ExePrint`, the `Lex*` family), late binding through `bind` and `slot` (`run.rs:201-266`), and the mirrored hash tables. Each one is classified as an operation, a lock-free read, or a single aligned store that is safe across cores. The audit also decides whether a compile that follows a task killed mid-operation is accepted, or whether the kill must be deferred until the operation ends.

### 3.6 `sys_focus_task` across cores

`sys_focus_task` is not a core-0-only variable. A Seth or servant task on an AP writes it when it finishes a `JOBf_FOCUS_MASTER` job (`Job.HC:328-330`). `TaskEnd` on the dying task's own core reads it and clears it (`KTask.HC:492-498`). The debugger writes it (`KDbg.HC:550`, `:604`). Readers include `PutKey` on any core (`KeyDev.HC:7`, `:38`) and `Exit` (`KTask.HC:3`). Core 0 reads it for key delivery and `<CTRL-ALT>` handling. This is supported compatibility behaviour and stays.

The protocol:

- Every write is one aligned 8-byte store. On x86-64 that is atomic, so a reader sees either the old pointer or the new one.
- Every reader loads it once into a local and calls `TaskValidate` on the local before it dereferences it. Readers on core 0 already do so in the original's paths that dereference it.
- `TaskEnd`'s clear becomes a compare-and-exchange from the dying task to NULL. The original's plain read and write (`KTask.HC:492-495`) can wipe out a focus change that another core made in between. Using a compare-and-exchange removes only that lost update.
- Pointer lifetime: `TaskEnd` zeroes `task_signature` (`KTask.HC:501`), and the record is freed only after `DYING_JIFFIES` (`KTask.HC:519`, `:528-545`). So a stale pointer fails `TaskValidate` until the memory is reused. After reuse it may validate as a different task, as it can in the original.

Whether the compare-and-exchange and the read-once rule change anything visible to HolyC code is unsettled. It is checked by probe P8.

**This protocol is not lifetime-safe, and step 5 is gated on fixing that.** Validating readers and a compare-and-exchange clear do not stop a later publication of a dead task. `JobRunOne` reads `master` from the job and publishes it without revalidating it (`Job.HC:318`, `:328-330`; `kernel/src/job.rs:338`, `:353-358`). A `JOBf_FOCUS_MASTER|JOBf_FREE_ON_COMPLETE` job can finish on an AP after its master's `TaskEnd` has cleared focus and zeroed the signature. The job then stores the dead pointer into `sys_focus_task` again, and the compare-and-exchange has already run, so nothing clears it. After `DYING_JIFFIES` the record is freed, and `sys_focus_task` names freed or reused memory. Reader validation only narrows the window to "until reuse". It is not lifetime safety. The same gap exists for the other writes `JobRunOne` makes to the master (section 3.9, rows 1 and 2).

The missing piece is a **master-publication and retirement protocol**: an agreement between a publisher on one core and `TaskEnd` on the master's core. Candidates are publishing under the master's `TASKf_TASK_LOCK` or `JOBCf_LOCKED` with revalidation (which `TaskEnd` already takes before zeroing the signature, `KTask.HC:481-501`), or having `TaskEnd` cancel pending jobs whose `master_task` is the dying task. Neither is chosen. It is an unresolved prerequisite of step 5. Probe P8 includes a case where completion is delayed beyond `DYING_JIFFIES` after the master dies, to show what the original does.

### 3.7 Cancellation

`Kill` follows `KTask.HC:61-70` for every core. Ending a task stays on its own core. `JobQue` and `TaskExe` revalidate their target under its lock, as the original does. Jobs still waiting when their Seth or servant task ends are deleted by `TaskEnd` (already in `job.rs` and `task.rs`). A job that is running cannot be cancelled, in the original or here.

### 3.8 Crashes and halts

A fault or debugger entry on an AP goes through the `mp_crash` path. Core 0's `I_MP_CRASH` handler prints the CPU, task and RIP and panics. `Reboot` and a panic on core 0 call `MPHalt` (an NMI to every other core, with the NMI gate halting) before they reset or stop.

### 3.9 Acting on a task that another core owns

A task belongs to the core whose run ring holds it. Only that core may restore it, end it, suspend it, or edit its saved context. Turning interrupts off on one core does not stop another core, and it does not order one core's steps against another's.

**Rule: default deny.** Every action by which one core publishes, kills, redirects, wakes, suspends or schedules a task owned by another core is an unresolved prerequisite of step 5. The same applies to every submission and completion whose order across cores matters. A row is accepted only with a cited proof that **every** path stays on the owning core or is a single atomic operation whose effect the owner applies itself. Such a proof covers return values that a scheduler consumes, and the order of publication against suspension and against retirement. A row that only relies on `TaskValidate`, on the `DYING_JIFFIES` grace period, or on the original doing the same is **not** proved. Such a row stays unresolved.

The unresolved rows need a protocol in which the owning core performs the action. One example is a request flag or a job that the owner turns into the action at its next scheduler pass. Another is a restriction to tasks on the same core that is shown acceptable on the reference machine. Neither is chosen here.

| # | Action by a core that does not own the target | Source | Status |
|---|---|---|---|
| 1 | Publish `master` as `sys_focus_task` after a job | `Job.HC:318`, `:328-330`; `job.rs:338`, `:353-358` | Unresolved: the master may already be retired (section 3.6) |
| 2 | `Suspend(master,FALSE)` for `JOBf_WAKE_MASTER`, and inserting the finished job into `master->srv_ctrl.next_done` | `Job.HC:318-332`; `job.rs:338-361` | Unresolved: no revalidation under a lock that `TaskEnd` also takes (`KTask.HC:481-501`), so a dead master can be woken or receive a job in a deleted queue |
| 3 | Order of `JOBf_WAKE_MASTER` submission and completion. `TaskExe` queues the job and unlocks the servant, then suspends the master and yields | `Job.HC:62-69`; `job.rs:100-113`, used by `Adam` from any core (`Job.HC:415-416`; `job.rs:435-446`) and by `PopUp` (`Job.HC:387`) | Unresolved. On one core, `CLI` keeps the servant from running between the insert and the `Suspend`. Across cores, the servant can run the job and call `Suspend(master,FALSE)` before the submitter's `Suspend(master,TRUE)`, which then suspends the master for ever. Needs the suspension to be ordered before the job is visible (for example, suspend before the insert, under the servant's lock), or a completion flag that the master checks after it suspends |
| 4 | `<CTRL-ALT-C>` break of a focus task on an AP: `redirect` edits its saved `rip` and `rsp` and writes `wake_jiffy` | `Sched.HC:240-262`; `task.rs:1092-1108`, `:866-879` | Unresolved: `redirect` requires a stopped task |
| 5 | `<CTRL-ALT-X>` of a focus task on an AP: the task is returned to core 0's scheduler, which ends it there | `Sched.HC:264-275`; `task.rs:1081-1090` | Unresolved: core 0 would restore and end a foreign task |
| 6 | `TaskFocusNext` walks the run ring from `sys_focus_task->next_task` | `Sched.HC:38-52`; `task.rs:1036-1058` | Unresolved: core 0 walks another core's ring while that core changes it (`Sched.HC:287-312`) |
| 7 | `TaskEnd` of a pop-up whose parent is on another core: it clears `parent->popup_task`, kills the parent and **returns the parent** to the scheduler of the dying task's core | `KTask.HC:461-465`; `task.rs:955-960`, consumed by `task_end_now` (`task.rs:136-142`) | Unresolved: the dying task's core would restore, and then end, a task that its own core may be running. Needs the parent kill to be left to the parent's core, or proof that a pop-up always shares its parent's core (`PopUp` spawns the servant on the caller's core with `Spawn` and no `target_cpu`, `Job.HC:380`, but `Spawn` from HolyC can name any parent) |
| 8 | `TaskEnd` sets `TASKf_KILL_TASK` on every child, which may live on another core | `KTask.HC:469-477`; `task.rs` `task_end` | Unresolved: the bit write is atomic and the owner ends the child, but no proof covers a child that is retired and freed while the parent's loop still walks its sibling ring |
| 9 | `TaskEnd` clears `sys_focus_task` | `KTask.HC:492-498`; `task.rs:998-1000` | Unresolved: section 3.6 |
| 10 | `Kill` from another core | `KTask.HC:61-70`; `task.rs:897-910` | Unresolved: setting the flag is one atomic `LBts` and the owner ends the task (`Sched.HC:177-178`), but `Kill(..,wait)` reads a task that may be freed, and the break variant (`just_break`) calls `Break` |
| 11 | `TaskExe`, `TaskText`, `TaskMsg` and `PostMsg` wake a servant: they clear `TASKf_IDLE` and `TASKf_AWAITING_MSG` | `Job.HC:54-65`, `:104-113`, `:147-156`; `job.rs:80-117` | Unresolved. The servant itself is revalidated under its `JOBCf_LOCKED`, which `TaskEnd` holds while it zeroes the signature (`KTask.HC:483-516`). `TaskRstAwaitingMsg` then walks `popup_task` (`Job.HC:25-37`) without the pop-ups' locks |
| 12 | `Spawn` on an AP with a `parent` on another core: `TaskQueInsChild` edits the parent's child ring | `Job.HC:279-289`, `Sched.HC:314-325`, `KTask.HC:257-258` | Unresolved: the ring is edited with only the AP's interrupts off while the parent's core walks it |
| 13 | `JobQue` with `JOBT_CALL` to a Seth task, `MPInt(I_WAKE)`, and the caller's `JobResGet` | `MultiProc.HC:213-245`, `Job.HC:269-347`, `:164-219` | Unresolved. `JobQue` leaves `master_task` NULL (`ACAlloc`, `MultiProc.HC:224-232`), so completion writes only the job and the Seth task's own `srv_ctrl` (`Job.HC:290-301`, `:334-344`). It suspends, focuses and wakes nobody, because those need a master (`Job.HC:318-333`). However, the claim that "the Seth task never dies" holds only against `Kill` (`KTask.HC:61-64`). `flags` is a caller argument. With `JOBf_EXIT_ON_COMPLETE`, `JobRunOne` returns `JOB_EXIT` and `JobsHndlr` calls `Exit` (`Job.HC:274-275`, `:362-363`; `kernel/src/job.rs:294`, `:387`). `Exit` sets `TASKf_KILL_TASK` itself (`KTask.HC:17-18`; `kernel/src/task.rs:880-886`), which bypasses the Seth protection. `TaskEnd` then deletes the done queue (`KTask.HC:486-487`; `kernel/src/task.rs:984`), so a later `JobResGet` from another core reads a freed job. The original has the same route. Needs a decision on which flags a cross-core `JobQue` accepts, or on what happens to the done queue of an executive task that exits. The wake clears its own `TASKf_AWAITING_MSG` with `LBtr` under the queue lock, and the AP clears `TASKf_IDLE` itself (`MultiProc.HC:199-209`). The caller removes the job from that queue under the same lock (`Job.HC:173-187`). Nothing is returned to any scheduler. `job_code` is a caller argument, so `JOBT_SPAWN_TASK` is row 12 and `JOBT_EXE_STR` is section 3.5 |

Rows 1 to 13 must be resolved before step 5 is accepted. No cross-core action is accepted now.

## 4. Order of steps

Each step boots and passes the existing gates before the next one starts. Steps 1 and 2 still behave the same with one core.

1. `CCPU` array, `cpu_structs` pointing at element 0, `Kill` looping over the Seth tasks, `task_num` with `lock`, a serial lock, `<CTRL-ALT>` keys on core 0 only. These change nothing when `mp_cnt==1`.
2. Settle and implement the prerequisites of section 3.5. Then add the per-operation compiler lock of section 3.4, and `LOCK` prefixes for `lock{}` with a differential program. All of these are needed before any second core compiles, calls a compiler service or runs `lock{}`. Prerequisite 3, the per-task `#exe{}` stream, also fixes the one-core overlap and is accepted on one core first, against probe P7. Until all of step 2 is accepted, step 3 starts the Seth tasks but runs no compiler operation on an AP.
3. *(Needs #19 merged.)* The handover from #19: Seth and idle tasks for each AP, the Seth loop, `mp_cnt` and `RLf_MP`.
4. ICR functions, the `I_WAKE` gate, `MPInt`, `MPIntAll`, `MPNMInt` and `MPHalt`, tick forwarding with `SEMA_SYS_TIMER`.
5. `JobQue` targeting other cores, `SpawnQue` and `Spawn(target_cpu)`. This step is gated on the unresolved rows 1 to 12 of section 3.9. These are:
   - the master-publication and retirement protocol of section 3.6;
   - the order of `JOBf_WAKE_MASTER` submission and completion;
   - owner-core handling of `<CTRL-ALT-C>`, `<CTRL-ALT-X>` and pop-up-parent teardown, including the task that `TaskEnd` returns to a scheduler;
   - `TaskFocusNext` over another core's ring;
   - `Kill`, child kills and servant wakes across cores;
   - cross-core child rings.

   Each one is designed, checked against probe P8 and accepted before step 5 is. Row 13, `JobQue` with `JOBT_CALL`, is gated as well, on the `JOBf_EXIT_ON_COMPLETE` route by which an executive task can exit. Until all thirteen rows are resolved, step 5 enables no cross-core action.
6. The AP crash path, `MPHalt` in `Reboot` and `Panic`.
7. Demos and suite entries (section 6), then documentation.

## 5. What this work needs from #19

These are requirements, not a design of #19's start-up:

- The list of started APs, with each core's number and local APIC ID, so that `dev.mp_apic_ids` can be filled. Core numbers must be dense from 1 in the order the cores were started, as `Gs->num` and `mp_cnt` require.
- A defined handover point on each AP, after long mode, GDT, IDT, paging, TR and the local APIC are ready and interrupts are still off. At that point the AP waits for `cpu_structs[n].seth_task`, sets GS and FS and enters the scheduler (`_TASK_CONTEXT_RESTORE`). If #19 handles the TSS for each core, it says so. Otherwise step 3 adds it.
- Which machine configurations are guaranteed (QEMU `-smp` counts, WHPX, TCG), so that the gates know which `mp_cnt` to expect.

If #19's merged contract differs from this list, section 3.1 changes before step 3 starts.

## 6. Validation plan

Host checks (where code is added): `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets`, `cargo build --target x86_64-unknown-uefi` and `cargo clippy -p kernel --target x86_64-unknown-uefi`. For the `LOCK` prefix: a new `holyc/tests/diff/` program that uses `lock{}` on `++`, `--`, `+=`, `|=` and `Bts`-style operations, with its `.txt` from `diff_ref.py`, an assembler check that the `0xF0` prefix appears in `U` output, and `cargo test -p holyc --test diff`.

Kernel gates, at every step: `test_kernel.py`, `test_kernel_ref.py` and `test_kernel_diff.py`, first with the default single core to prove nothing changed, then with `TOS_QEMU_ARGS="-accel whpx -smp 4"`. A failure is first rerun on clean `main` and under WHPX before it is blamed, as CLAUDE.md requires.

Multicore evidence. Each item is recorded as a `target/runs/<id>/run.json` entry with its serial log and screenshot:

1. Boot with `-smp 2` and `-smp 4` (WHPX). The log shows one `Seth Task CPU0n` for each AP, `mp_cnt` equal to the `-smp` count, and `TASKf_AWAITING_MSG` on each Seth task before the desktop appears.
2. A `TOS_TEST_HC` program (to be added under `tools/scripts/`) prints `JobQue(&F,i,i,0)` results with `Gs->num` for every core, the `'MultCore'` throw for `target_cpu=mp_cnt`, the result 0 and `catch_except` for a job that throws, `Kill` returning FALSE for each Seth task, a task spawned on core 1 being killed from core 0 with `wait` (and freed later), `Sleep(100)` completing on core 1 (tick forwarding), and `cpu_structs[i].total_jiffies` increasing on each core. Its expected lines come from the same program on the reference machine (`tos_ref.py run`, with `TOS_QEMU_ARGS="-accel whpx -smp 4"`), except for lines that depend on time.
3. `Demo/MultiCore/Lock.HC`: the locked count equals `CNT*2`. The unlocked count depends on timing; it is usually smaller, but it is recorded rather than used as an oracle. `MPAdd`, `Primes`, `Palindrome`, `MPRadix`, `MPPrint`, `Interrupts` (sound on and off through `MPInt(I_USER,1)`; the log shows the speaker calls) and `CPURep` run without throws.
4. `LoadTest.HC` for at least 60 seconds with `Cmp("Compiler")` on core 1 while Adam logs, followed by a clean shutdown (`app_done_ack` reaches 0). After it, `HeapChk` and a compile on core 0 still pass. This is the stress test for the compiler lock and heap locks.
5. `test_kernel_suite.py` on chunk 6 and the chunk that holds IDs 29 to 33 and 162, under `-smp 4`. These entries move from "Skipped on one core" to "Ran" by the classification contract of `docs/G8-Baseline-Preparation.md`, with screens compared against `tos_suite.py` run with the same `-smp`.
6. The crash path: a `TOS_TEST_HC` program that divides by zero in a job on core 1. The log shows `MP Crash CPU01` and a panic on core 0.
7. `Reboot` from the desktop with `-smp 4` resets cleanly, which shows that `MPHalt` worked.
8. Compiler lifetime cases, in a `TOS_TEST_HC` program on core 0 and in jobs on core 1. Each case ends by compiling and running a fresh statement on **both** cores, which must succeed and print its sentinel. This shows that no lock or shared state was left behind.
   - `CmpCtrlNew` in a task, then `Yield` and `Sleep(100)` while another core compiles, then `Lex` and `CmpCtrlDel`.
   - `CmpCtrlNew` in a task on core 1 that is then killed from core 0 before `CmpCtrlDel`.
   - A compile error caught with `try`/`catch` (an `ExePrint` of bad text), followed by a good compile in the same task and on the other core.
   - A throw from generated code inside `#exe{}`, caught outside, followed by a compile.
   - A task killed while it runs a long compile (`Cmp` of a large file), with the outcome recorded as section 3.5 item 4 decides.
9. Overlapping `#exe{}` and `StreamPrint`. Two tasks, on two cores and also on one core, each compile a `#exe{}` block that calls `StreamPrint` with its own sentinel. The block yields (`Sleep`) between two `StreamPrint` calls, while the other task compiles its own block. Each compiled result must contain only its own sentinels, in order. This runs alongside a concurrent `Cmp` on a third task. It also covers `Option` and `GetOption` set in one task and read in the other, whose expected values come from probe P7.
10. Cross-core actions of section 3.9, once their protocols exist:
   - `JOBf_FOCUS_MASTER` jobs, with and without `JOBf_FREE_ON_COMPLETE`, run on core 1 while core 0 changes focus and the master is killed. One case delays the job's completion beyond `DYING_JIFFIES` after the master dies. `sys_focus_task` must end as a live task or NULL, never a dead or freed record. `JOBf_WAKE_MASTER` and the done-queue insert must not touch the dead master.
   - `<CTRL-ALT-C>` and `<CTRL-ALT-X>` while focus names a task that is running a loop on core 1. The task breaks or ends on core 1, and core 0 never restores it. `<CTRL-ALT-TAB>` with focus on a core-1 task while core 1 spawns and ends tasks.
   - `Spawn(..,1)` with a core-0 parent, while that parent ends.
   - Pop-up-parent teardown across cores. A task on core 1 is the `popup_task` of a parent on core 0, and the reverse. The pop-up ends while the parent runs a loop. The parent must be killed and ended only on its own core. The dying task's core must never restore the parent, and both run rings must stay intact (checked by walking each ring afterwards).
   - Immediate completion of `JOBf_WAKE_MASTER`. A task on core 1 calls `Adam("1;")` and `PopUp` with text that finishes at once, in a loop of 10,000 calls, while Adam is idle. A second variant runs the servant on core 1 and the master on core 0. Every call must return, and no master may stay `TASKf_SUSPENDED` after its call returns. The loop runs under a watchdog that logs the master's flags if a call does not return within one second.
   - `Kill(task,TRUE)` from core 0 of a task on core 1 that is ending, and of a parent whose children live on core 1, with the freed records checked by a heap check afterwards.
   - `JobQue` with `JOBT_CALL` (row 13) to every core in a loop, with `flags=0` and with the default flags.
   - `JobQue(&F,NULL,0,1<<JOBf_EXIT_ON_COMPLETE)` from a task on core 1, then a `JobResGet` on that job delayed beyond `DYING_JIFFIES`. The outcome must follow the decision row 13 needs: the call is refused, or the result stays readable, or Adam survives. A heap check afterwards finds no freed job read. The same case runs with an AP's Seth task as the target.

   Each expected outcome comes from probe P8 where the original is defined, and from the chosen protocol where the original is unsafe.

## 7. Risks

- **R1 Compiler state.** Concurrent compiles corrupt the symbol table, the code heap's slots, the `CCS` map or the `Svc` state. The per-operation lock (section 3.4) covers only kernel entries. The service thunks, the `throw` hand-off and the `#exe{}` streams stay unsafe until the prerequisites of section 3.5 are settled. A missed release on a throw or kill shows as a hung compile; `task::throw` and `task_end` release and log it as a backstop. Tests: validation items 4, 8 and 9, and a debug assertion in `state()` and `ccs()` that the owner is `Fs`.
- **R2 Code patched at run time.** If the back end patches thunks or slots after placing them (late binding, I17 and I18), a core running through a slot while another writes it needs the write to be one aligned 8-byte store. This must be checked in `holyc/src/run.rs` before step 3.
- **R3 Heap.** The heap is already locked by its bits. However, `mem::must` and the Rust allocator run with interrupts off while spinning, so a core that holds a heap lock for a long time stalls the others. This is acceptable; it is the original's behaviour.
- **R4 Task state.** `TaskEnd`, `Kill` and the scheduler read and write `task_flags` across cores only with `LBts` and `LBtr` (atomic). The `<CTRL-ALT>` keys are handled on core 0 only, but that does not make their target local. Focus can name a task on an AP, because `sys_focus_task` is written and read on every core (`Job.HC:328-330`, `KTask.HC:492-498`, `KeyDev.HC:7`). The `rip`, `rsp` and `wake_jiffy` writes of `redirect` and the core-0 `TaskEnd` of `<CTRL-ALT-X>` are then unsafe. Section 3.9 applies a default-deny rule to every such cross-core action. Rows 1 to 13 are unresolved prerequisites of step 5. Atomic `LBts` and `LBtr`, `TaskValidate` and the `DYING_JIFFIES` grace period are not accepted as proof. No row carries a full-path proof.
- **R5 Lost wake-ups.** The Seth loop must set `TASKf_AWAITING_MSG` while the lock is held. The tick forwarded every millisecond is the backstop for any missed `I_WAKE`.
- **R6 The original's servant window.** `SrvTaskCont` sets `TASKf_AWAITING_MSG` after it releases the lock (`KTask.HC:374-378`). A servant on an AP can miss a job until the next message. Keep the original's order unless the reference machine shows a difference (probe P5).
- **R7 Debugger and profiler.** I34 runs the debugger on the faulting task's stack. On an AP, the original goes to the crash path instead (section 3.8). Profiler hooks (`profiler_timer_irq`) are per core and keep working.
- **R8 TCG.** The TCG gates already fail on `main` (memory note `tcg-gates-time-out`). The multicore gates run under WHPX only, and a TCG failure is not blamed on this work without a rerun on clean `main`.
- **R9 The original's own races.** The reference itself can produce lost updates (`Lock.HC`'s unlocked count) and output that depends on timing (`MPPrint`). The expected outputs keep only facts that do not depend on timing.

## 8. Probes for the reference machine (to be run later)

These are to be added under `tools/scripts/probes/` and run with `tos_ref.py run` and `TOS_QEMU_ARGS="-accel whpx -smp 4"`. None has been run yet.

- **P1 `MPState.HC`**: `mp_cnt`, `Gs->num`, and for each core `cpu_structs[i].num`, the Seth task's name and `task_flags`, the idle task's flags, `dev.mp_apic_ids[i]`, `Bt(&sys_run_level,RLf_MP)`, and whether `tr` and the TSS addresses are distinct. Output as `ref key=value` lines for `test_kernel_ref.py`.
- **P2 `JobRef.HC`**: `JobQue` to every core with `flags=0` returning `Gs->num`. Also `JobQue` to `mp_cnt` (expected throw `'MultCore'`), the result and `catch_except` of a job that throws, `JobResGet(NULL)` ordering, and `Spawn(..,1)` returning a task whose `gs` is `&cpu_structs[1]` and whose parent is the Seth task.
- **P3 `KillRef.HC`**: `Kill(cpu_structs[i].seth_task)` for each `i`, then killing a looping task on core 1 from core 0, with and without `wait`, and how many jiffies pass before `TaskValidate` turns false.
- **P4 `TickRef.HC`**: `Sleep(100)` measured on core 1 in jiffies and HPET ticks, and the growth of `total_jiffies` on each core over one second.
- **P5 `SrvRef.HC`**: a `SrvCmdLine` task spawned on core 1 and fed with `TaskExe` in a tight loop, counting jobs that are delayed beyond one tick (R6).
- **P6 `MPIntRef.HC`**: `MPInt` to `cpu>=mp_cnt` before and after `RLf_MP` (before is only reachable at boot, so this records only the after case), and `MPIntAll` with a counting `I_USER` handler.
- **P7 `ExeStreamRef.HC`**: two tasks, on one core and on two cores, each compile a `#exe{}` block that calls `StreamPrint` with its own sentinel and `Sleep`s in between. Records where each sentinel lands. Also records `Option` and `GetOption` values set in one task and read in the other. This settles section 3.5 item 3 and the expected output of validation item 9.
- **P8 `FocusRef.HC`**: `JOBf_FOCUS_MASTER` jobs on core 1 against focus changes on core 0, and a master killed while its job runs. Records `sys_focus_task` and `TaskValidate` on it after each step. Adds a `JOBf_FOCUS_MASTER|JOBf_FREE_ON_COMPLETE` job whose completion is delayed beyond `DYING_JIFFIES` after its master dies, and records whether the dead pointer is published again. Adds `<CTRL-ALT-C>` and `<CTRL-ALT-X>` (sent through `sys_ctrl_alt_flags`) while focus names a task looping on core 1, and records on which core the task breaks or ends and whether the machine survives. Adds `Spawn(..,1)` with a core-0 parent. Adds a pop-up on core 1 whose parent is on core 0, ended while the parent runs, and records which core ends the parent. Adds the `JOBf_WAKE_MASTER` immediate-completion loop of validation item 10 from a task on core 1, and records whether a master is ever left suspended. This informs sections 3.6 and 3.9; where the original is unsafe, the probe shows the hazard and does not define the target.

## 9. Shared documents to update at integration

These files are not changed in this slice:

- `docs/Implementation-Plan.md`, phase 6: split it into the steps of section 4 and link this document.
- `docs/RustPort-Plan.md`: phase 6's done-when condition (`Demo/MultiCore/*` run, plus suite IDs 29 to 33 and 162). Section 10 gets new choices: tick forwarding by IPI rather than a timer on each core, the per-operation compiler lock with the settled answers to section 3.5, the `sys_focus_task` protocol, and a locked `task_num`.
- `CLAUDE.md`: Status and Commands (the `-smp` gate runs and the new test program), and `Layout` if a script is added.
- `docs/reverse-engineering/03-Kernel.md:125-128`: the `Kill` and `TaskEnd` rules for each core, the servant window and the crash path from section 1.
- `docs/Track-F-TempleOS-On-UEFI.md:95` and `docs/Track-G-Tools.md:35`: the one-core notes, once they are no longer true.
