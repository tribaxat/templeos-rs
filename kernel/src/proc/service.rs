//! A driver process the kernel calls and waits for: the NVMe driver (#767) and the USB input
//! process (#761). Its image is built into the kernel. Handle 0 receives requests, handle 1
//! sends the answers, and the kernel holds the other ends in no handle table. A call is an
//! upcall: the process runs on its own kernel stack and address space, switched to from the
//! caller's, until it answers or the caller's deadline passes.
use super::*;

/// What `start` needs to know about a driver process.
pub(super) struct Service {
    pub image: &'static [u8],
    pub name: &'static str,
    /// Its line in the log.
    pub label: &'static str,
    /// It may ask for a device grant.
    pub drive: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Inst {
    pub slot: usize,
    pub pid: u32,
    /// The kernel's ends: the requests' send end and the answers' receive end.
    pub req: u32,
    pub ans: u32,
}

pub(super) fn now_us() -> u64 {
    crate::timer::us_since(0) as u64
}

/// The first free slot after the supervisor's.
pub(super) fn free_slot(k: &Kernel) -> Result<usize, &'static str> {
    (1..MAX_PROCS)
        .find(|&s| k.procs[s].is_none())
        .ok_or("no process slot")
}

/// Starts `s` as `pid`, which lies outside the supervisor's sequence, in the free slot `slot`
/// with `arg` (a fixture's fault, or nothing). Not inside an upcall: `load` uses the load stack.
pub(super) fn start(
    k: &mut Kernel,
    s: &Service,
    slot: usize,
    pid: u32,
    arg: &str,
) -> Result<Inst, &'static str> {
    let req = k.chans.create(pid).map_err(|_| "no channel")?;
    let ans = match k.chans.create(pid) {
        Ok(c) => c,
        Err(_) => {
            k.chans.close(req, true);
            k.chans.close(req, false);
            return Err("no channel");
        }
    };
    let close = |k: &mut Kernel| {
        for c in [req, ans] {
            k.chans.close(c, true);
            k.chans.close(c, false);
        }
    };
    let Some(mut table) = Table::new(pid) else {
        close(k);
        return Err("no handle table");
    };
    let start = [
        table.insert(net::chan_end(req, handle::RECV)).unwrap_or(0),
        table.insert(net::chan_end(ans, handle::SEND)).unwrap_or(0),
        0,
        0,
    ];
    let mut img = Img {
        elf: Elf::Mem(s.image.to_vec()),
        args: if arg.is_empty() {
            Vec::new()
        } else {
            [arg.as_bytes(), b"\0"].concat()
        },
        argc: u32::from(!arg.is_empty()),
        name: s.name.as_bytes().to_vec(),
        module: None,
    };
    // `load` names the process `next_pid`; this pid lies outside that sequence.
    let next = core::mem::replace(&mut k.next_pid, pid);
    let made = load(k, slot, Some(&mut img), 0, start, vm::PROC_FRAMES);
    k.next_pid = next;
    let mut p = match made {
        Ok(p) => p,
        Err(_) => {
            close(k);
            return Err("the driver image does not load");
        }
    };
    p.handles = table;
    p.may_drive = s.drive;
    started(&p, s.label, vm::PROC_FRAMES);
    k.procs[slot] = Some(p);
    Ok(Inst {
        slot,
        pid,
        req,
        ans,
    })
}

impl Inst {
    /// Whether `slot` holds this instance, ended or not.
    pub fn is(&self, k: &Kernel, slot: usize) -> bool {
        self.slot == slot
            && (k.procs.get(slot).and_then(|p| p.as_deref())).is_some_and(|p| p.pid == self.pid)
    }

    /// Whether it has not ended.
    pub fn live(&self, k: &Kernel) -> bool {
        k.procs[self.slot]
            .as_deref()
            .is_some_and(|p| p.pid == self.pid && p.state != State::Ended)
    }

    /// Ends it from outside, if it runs.
    pub fn cancel(&self, k: &mut Kernel) {
        if self.live(k) {
            // As `force_end`: no process of `terminate`'s caller may be spared.
            let ran = core::mem::replace(&mut k.current, usize::MAX);
            terminate(k, self.slot, Cause::Cancel);
            k.current = ran;
        }
    }

    /// Frees what the ended instance left, with the kernel's ends of its channels.
    pub fn close(self, k: &mut Kernel) {
        if self.is(k, self.slot) {
            // Ended during an upcall: no scheduler switched back to free it.
            free_space(k, self.slot);
            if k.procs[self.slot].as_deref().is_some_and(|p| p.refs == 0) {
                k.procs[self.slot] = None;
            }
        }
        k.chans.close(self.req, true);
        k.chans.close(self.ans, false);
    }

    /// Queues `m` for it; false when the queue is full or closed.
    pub fn send(&self, k: &mut Kernel, m: &[u8]) -> bool {
        let room = matches!(k.chans.reserve(self.req, m.len()), Ok(true));
        if room {
            k.chans.commit(self.req, m.len(), m.to_vec());
        }
        room
    }

    /// Runs it until it has sent a message, it ended or `deadline` passed; returns whether a
    /// message is there.
    pub fn wait(&self, deadline: u64) -> bool {
        loop {
            let k = state();
            if !self.live(k) {
                return false;
            }
            if matches!(k.chans.peek(self.ans), Ok(Some(_))) {
                return true;
            }
            if now_us() >= deadline {
                return false;
            }
            if runnable(k, self.slot) {
                enter(self.slot);
            } else {
                core::hint::spin_loop(); // a timed wait of the process's
            }
        }
    }
}

/// Runs the instance in `slot` until it leaves the CPU, from wherever the caller is: the
/// boot, the scheduler, or a call's disk work on the load stack, which may run with
/// interrupts on (`files::disk_on`). The caller's process, slice, open call, address space
/// and interrupt flag are restored afterwards.
fn enter(slot: usize) {
    let on = x86_64::instructions::interrupts::are_enabled();
    let k = state();
    let Some(p) = k.procs[slot].as_deref_mut() else {
        return;
    };
    let (Some(space), ktop, ksp) = (&p.space, p.ktop, p.ksp) else {
        return;
    };
    let root = space.root;
    p.state = State::Runnable;
    let (current, sched_sp, slice) = (k.current, k.sched_sp, k.slice);
    let call = finish_call(k); // the caller's call is charged up to here
    let (cr3, _) = x86_64::registers::control::Cr3::read();
    k.current = slot;
    k.slice = SLICE;
    ring3::set_kstack(ktop);
    vm::activate(root);
    // SAFETY: `ksp` is the instance's saved or first stack, on which nothing runs; its
    // `leave` and `end` switch back to the stack saved in `sched_sp`, this one, which stays
    // alive and unused until then. No reference to the state crosses the switch.
    unsafe { ring3::switch(&raw mut k.sched_sp, ksp) };
    vm::activate(cr3.start_address().as_u64());
    let k = state();
    k.current = current;
    k.sched_sp = sched_sp;
    k.slice = slice;
    if let Some(p) = k.procs.get(current).and_then(|p| p.as_deref()) {
        ring3::set_kstack(p.ktop);
    }
    if call {
        k.call = Some(ring3::TICKS.load(core::sync::atomic::Ordering::Relaxed));
    }
    // `ring3::switch` turned them off; a call's disk work keeps taking PS/2 input (I107).
    if on {
        x86_64::instructions::interrupts::enable();
    }
}
