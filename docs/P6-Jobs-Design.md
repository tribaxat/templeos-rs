# P6-jobs: Seth tasks and cross-core jobs

How the kernel runs its application processors once #19 ([P6-AP-Startup.md](P6-AP-Startup.md)) has started them: per-core Seth and idle tasks, cross-core jobs, the interrupts between cores, tick forwarding, and the locks that keep shared state whole ([issue #20](https://github.com/AMisljenovic/templeos-rs/issues/20), decision I46).

All original paths are inside `extracted/TempleOS/`.

## 1. Reference behaviour

### 1.1 Model

TempleOS uses a master and workers, not SMP (`Doc/MultiCore.DD:1-3`). Core 0 runs Adam and every window. The scheduler never moves a task from one core to another. Each core has an executive task: Adam on core 0, and a Seth task on every other core. The Seth task is the parent of every task on its core and the head of that core's circular run queue (`Sched.HC:1-6`, `:32-35`). Work reaches other cores in two ways. `JobQue` gives a function call to a core's Seth task. `Spawn` with `target_cpu>=0` asks the Seth task to spawn a task on that core (`KTask.HC:242-253`).

### 1.2 Per-core state

- `cpu_structs` is an array of `MP_PROCESSORS_NUM` (128) `CCPU` records (`KernelA.HH:316`, `:3391-3408`). It is allocated from Adam's code heap because the AP start-up code uses its 32-bit address (`MultiProc.HC:364-366`). Its GS base points to the core's own record. `Gs->num` is the core number.
- `CPUStructInit` (`MultiProc.HC:116-130`) zeroes the record. It sets `addr` (a pointer to itself), `num`, `idle_factor=0.01` and an empty dying queue. After the Adam heap is ready, it also spawns an idle task that is not queued, sets `TASKf_IDLE` on it and builds a TSS with `TSSNew`. Finally it stores `seth_task`. The AP spins until `seth_task` is no longer null (`MultiProc.HC:62-64`).
- `TSSNew` (`MultiProc.HC:76-114`) creates one TSS per core. It has three `MEM_INTERRUPT_STK` interrupt stacks and fills the GDT entries `tr[cpu_num]` and `tr_ring3[cpu_num]`.
- `MPAPICInit` (`MultiProc.HC:171-190`) turns on the local APIC and writes `dev.mp_apic_ids[Gs->num]` from the APIC ID register. It writes the logical destination and DFR registers, loads TR and, on an AP, loads the shared IDT (`IntInit1`, `KInts.HC:180-193`) and sets `RFLAGG_NORMAL`.

### 1.3 Start-up

`Core0StartMP` (`MultiProc.HC:283-352`) broadcasts INIT and then SIPI twice, and counts the cores that answer under `mp_cnt_lock`. For each AP, it spawns a task called `"Seth Task CPU%02X"` with entry `CoreAPSethInit` and stack size `MEM_SETH_STK` (`KernelA.HH:2841`, 512 pages of 512 bytes, 256 KB). The spawn flags are `0`, so the task is not queued. Its `rflags` is set to `RFLAGG_START`. The new task becomes `cpu_structs[i].seth_task` (`:336-343`). The AP stores its `CCPU` pointer in `seth_task->gs` and restores the task's context (`:65-68`). `CoreAPSethInit` runs `MPAPICInit` and then jumps to `CoreAPSethTask` (`:275-281`). Core 0 waits until every Seth task sets `TASKf_AWAITING_MSG` (`:346-348`). Only then does it publish `mp_cnt` (`:351`). KMain sets `RLf_MP` afterwards (`KMain.HC:196-201`). If `mp_cnt>1` already, `Core0StartMP` first halts the other cores and deletes their job queues (`:298-306`).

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
- `TaskExe`, `TaskText` and `TaskMsg` (`Job.HC:39-162`) work on a task on any core in the same way: lock, clear `TASKf_IDLE` and `TASKf_AWAITING_MSG`, insert, unlock. They send no IPI. A servant task on an AP learns about the job at that core's next scheduler pass, which the forwarded tick causes (section 1.6). `SrvTaskCont` (`KTask.HC:368-381`) sets `TASKf_AWAITING_MSG` after `JobsHndlr` has released the lock. This is a window for a lost wake-up that the original has for a servant on an AP; the port keeps the original's order (section 4).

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

## 2. The Rust kernel

| Area | Implementation |
|---|---|
| Per-core records | `task::init` allocates the 128 `CCPU` records in Adam's code heap; `cpu_structs` is element 0. `mp::start` (#19, [P6-AP-Startup.md](P6-AP-Startup.md)) prepares and starts the APs from the MADT. An AP that checked in no longer parks: it waits in `mp::ap_run` for its `seth_task` (`MultiProc.HC:62-64`) |
| Seth and idle tasks | `mp::seths`, called by Adam after the RAM disk, the desktop's key devices and the shared IDT are ready and before the compiler runs (where `Core0StartMP` runs in `KMain.HC:196-201`), spawns `Seth Task CPU<nn>` with `MEM_SETH_STK` and its idle task, as `Core0StartMP` and `CPUStructInit` do (`MultiProc.HC:336-343`, `:116-130`). The Seth task's `gs` is set before the idle task is spawned from it, so the idle task inherits the AP's `CCPU`. Each AP's TSS gets three heap privilege stacks for MemRep's `TSSSize`. `seth_task` is published with a release store; the AP takes the shared IDT, lowers its TPR and enters the Seth task with `task::resume` (`_TASK_CONTEXT_RESTORE`). Adam publishes one AP's Seth task at a time and waits up to 500 ms for it to wait for jobs (`:346-348`). An AP takes its task with a compare-and-exchange; when the wait runs out, Adam fences an AP that has not taken it, so it parks, and halts one that has with an NMI, and counts no further core. `mp_cnt` is the ready prefix and `RLf_MP` is set |
| The Seth loop | `job::seth_task` is `CoreAPSethTask` line by line (`MultiProc.HC:194-211`): it sets `TASKf_AWAITING_MSG` while its queue is still locked, so `JobQue`'s wake cannot be lost. `JOBf_EXIT_ON_COMPLETE` does not end it, as in the original |
| Jobs | `JobQue` queues on `cpu_structs[target].seth_task` under the queue's `JOBCf_LOCKED`, with interrupts off, and sends `I_WAKE` when the queue was empty and the task waited (`MultiProc.HC:213-245`). `Spawn` with `target_cpu>=0` goes through `job::spawn_que` (`SpawnQue`, `:247-273`), except when the caller is that core's own Seth task, which would wait for itself |
| Interrupts between cores | `apic::ipi` is `MPInt`'s ICR sequence. `MPInt`, `MPIntAll`, `MPNMInt` and `MPHalt` are exported (`KernelC.HH:629-638`). `I_WAKE` only acknowledges (`KInts.HC:5-14`). `Reboot` halts the other cores first (`KMain.HC:125-126`) |
| Tick | Only core 0 has the LAPIC timer (I13). Its handler counts `jiffies` and sends `I_TIMER` to cores 1 to `mp_cnt-1` (`KMisc.HC:47-59`); an AP's handler only acknowledges (`KInts.HC:45-53`). Both run the same `irq_timer`, which counts each core's `total_jiffies` and calls its profiler hook |
| Crashes | An exception on an AP sets `mp_cnt=1`, fills `dbg.mp_crash` and interrupts core 0 with `I_MP_CRASH`, then halts (`KInts.HC:150-164`, `KDbg.HC:569-576`). Core 0 prints `MP Crash CPU<nn>` and panics (`MultiProc.HC:379-389`). An NMI halts an AP (`MPHalt`) |
| `Kill` | Refuses every core's Seth task (`KTask.HC:61-64`) |
| `<CTRL-ALT>` keys | Handled on core 0 only (`Sched.HC:214-217`). `<CTRL-ALT-X>` of a focus task that lives on another core only sets its `TASKf_KILL_TASK`, so its own core ends it; core 0 never restores another core's task. `<CTRL-ALT-C>` does not break a task of another core (shortcut: that core would have to redirect it) |
| `lock{}` | `++` and `--` in `lock{}` become `LOCK XADD`, whose old value gives the result at the variable's width (`ICf_LOCK`, `Compiler/BackLib.HC:451`); `+=`, `-=`, `&=`, `|=` and `^=` of integer memory become the locked instruction with the right side in a register. `*=`, `/=`, `%=`, the shifts and `F64` targets are refused with a compile error. The original compiles some of these forms, and narrow `+=`, to invalid instructions; Demo/MagicPairs.HC and Templates/MultiCore1.HC use `+=`. `holyc/tests/diff/LockInc.HC` checks the forms the original runs against it; `holyc/tests/lock.rs` checks the old values and the refusals on the host |
| `task_num` | Incremented atomically: two cores spawn |
| `TaskExe` with `JOBf_WAKE_MASTER` | The master is suspended before the job is queued. In the original, a servant on another core could finish the job and wake the master before `Job.HC:66-69` suspends it, for good; on one core the two orders are the same |

## 3. Shared state

The original runs on all cores with spin locks around shared queues, heaps and devices (section 1.8). The port keeps those locks: the job queues use `JOBCf_LOCKED`, the heaps their lock bits, the dying queue `CPUf_DYING_TASK_QUE`. Where the port keeps state the original keeps per task, or where the original takes a lock the Rust code does not, the port adds one:

- **The compiler.** The port has one compiler state for all tasks (I19); the original's is per task. `hc::lock` gives it to one task at a time for one compiler operation: an entry into the compiler from HolyC or the kernel (`ExePutS` and the other `hc` entries, `CmpCtrlNew`, `CmpCtrlDel`, `Lex`, `LexExpression*`, `ExeCmdLine`, `LexAttachDoc`, `HashTableDel`, `DefineLoad`), and each compiler service that generated code calls (`Host::serve`). The owner may enter again. It gives the lock up while generated code or a callback that runs HolyC code executes (`hc::unlocked`: the back end's calls, `put`, the answer, the prompt), so code that compiles may compile in its turn, and when it throws (`task::throw`) or ends itself (`Exit`). A throw does not run destructors (I15), so no guard type does this. The owner is never ended or broken in the middle of an operation. A kill of the owner keeps its `TASKf_KILL_TASK`, so `Kill(task,TRUE)` keeps waiting; `task_end` finds it owning the lock (`hc::defer_end`) and tells the scheduler to run it on, and its next pass through the scheduler after the lock is given up ends it. A `<CTRL-ALT-C>` of the owner sets a bit in the lock word beside the owner's address (`hc::defer_break`); giving the lock up takes address and bit in one swap and hands the break to core 0's scheduler for that task (`hc::BREAK_TARGET`), so a pending request always stays with its own task. A service thunk copies the service's result and raised exception into its own frame while it still holds the lock, and only then gives it up (`svc::done`), so no task takes another's exception. The `CCS` map of parsers is touched only under the lock. A lexer error (`except`) is put together under it in a buffer on the stack and printed outside it, inside a try, because printing runs the key devices' HolyC code; a parser that a dead task left in the map holds no lock.
- **`#exe{}` streams.** Each `#exe{}` block's `StreamPrint` buffer belongs to the task that compiles it (`Host::task`), as `Fs->last_cc` does in the original (`Compiler/CMisc.HC:68-80`), so two tasks inside `#exe{}` blocks at once do not write into each other's.
- **Disks.** `klib::dsk` takes no `DrvLock`. `api::dsk::locked` lets one disk operation run at a time on all cores, with interrupts off, around every disk function and the compiler's file reads.
- **`Caller`.** The frame of the kernel call being served is kept per core.
- **COM1 and the raw console.** One lock, re-entrant on its core, covers log lines, guest events, raw text (`TEXT`, `IMAGE` and the serial copy) and the window manager's frame-buffer update; every writer waits for it. Only a fault report waits a bounded time and then writes to COM1 alone, without the lock.
- **Counters.** `cnts.jiffies` and `mp_cnt`, which one core writes while others read, are read and written as atomics in Rust code; their layouts stay the generated ones.
- **CMOS.** The clock's index and data ports are taken under `SEMA_SYS_DATE` with interrupts off, as `Kernel/KDate.HC:142-175` does.

Not locked, as in the original: `sys_focus_task` and other single-word globals, which are written with one store; window and document state, which only core 0's tasks use, apart from documents that jobs print into under the document's own lock.

## 4. Limits

- Concurrent `Cmp` calls, as LoadTest makes on core 1, compile into the shared state. `Cmp("::/Compiler/Compiler")` already fails at `Lex.HC:293` on one core, and a second `Cmp` of the same project finds its symbols defined (I30); each call adds to the shared state, so many calls in a row run out of memory. LoadTest runs ten seconds in the multicore test.
- `<CTRL-ALT-C>` cannot break a task of another core, and `TaskFocusNext` walks the ring of the focus task's core, as the original does. Only core 0's tasks have windows, so focus names another core's task only through `JOBf_FOCUS_MASTER`.
- `SrvTaskCont` marks a servant as waiting only after it unlocks its queue (section 1.5), as the original does, so a job queued for a servant on an AP in between waits for the next message.
- `JOBf_EXIT_ON_COMPLETE` on a job for Adam ends Adam's job loop in the original (`Job.HC:362-363`); the port keeps that.

## 5. Validation

`tools/scripts/test_mp.HC` runs as `TOS_TEST_HC` on the kernel and with `tos_ref.py` on the original, both under `-accel whpx -smp 4`: `JobQue` to every core with `Gs->num`, the `'MultCore'` throw, a throwing job's result, `Kill` of every Seth task, `Sleep` on every AP (tick forwarding), `Spawn` on every AP with its `gs`, `lock{}` increments from all cores, and `total_jiffies` on every AP. Its output is identical on both machines.

`tools/scripts/test_mp_faults.py` drives the paths no normal run reaches, each in a `KERNEL_FAULT` build: `cmp_pause` (`test_mp_cancel.HC`: `Kill(task,TRUE)` of a task paused inside a compiler operation on core 1 waits until the operation ends, a second task that took the compiler next is killed the same way, and cores 0, 1 and 2 compile afterwards), `ap_slow` (an AP held before it takes its Seth task is fenced and parks), `ap_stuck` (an AP that took its task is halted by an NMI and acknowledges) and `ap_noack` (without the acknowledgement the kernel panics).

`tools/scripts/test_multicore.py` runs every program of `Demo/MultiCore` on the desktop of both machines, at the same core count, and compares their documents after removing what depends on timing. `test_kernel_ref.py` compares the per-core facts of `probes/CpuState.HC`, now with each core's Seth and idle task, under the same `-smp`. `test_kernel.py` takes `TOS_SMP`.
