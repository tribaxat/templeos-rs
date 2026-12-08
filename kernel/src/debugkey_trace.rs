//! Opt-in one-shot memory trace. Host ring tests: rustc --test this file.
//! Keep the last 128 pre-trigger records; after Ctrl-Alt-D, never overwrite.
//! No output occurs until the first nonzero debugger character has frozen it.

const CAPACITY: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    RawIrq,
    RawPoll,
    BuildBefore,
    BuildAfter,
    Target,
    ResetBefore,
    ResetAfter,
    KeyScan,
    KeyPoll,
    KeyReturn,
    Message,
    MessageRead,
}

#[derive(Clone, Copy)]
struct Record {
    seq: u64,
    tsc: u64,
    site: Site,
    task: u64,
    irq_rip: u64,
    raw: i64,
    detail: i64,
    target: u64,
    // task scan, IRQ scan, last task raw, raw FIFO count, scan FIFO count
    state: [i64; 5],
}

const EMPTY: Record = Record {
    seq: 0,
    tsc: 0,
    site: Site::RawIrq,
    task: 0,
    irq_rip: 0,
    raw: 0,
    detail: 0,
    target: 0,
    state: [0; 5],
};

struct Ring {
    records: [Record; CAPACITY],
    start: usize,
    len: usize,
    sequence: u64,
    triggered: bool,
    frozen: bool,
    overflow: bool,
    dumped: bool,
}

impl Ring {
    const fn new() -> Self {
        Self {
            records: [EMPTY; CAPACITY],
            start: 0,
            len: 0,
            sequence: 0,
            triggered: false,
            frozen: false,
            overflow: false,
            dumped: false,
        }
    }

    fn push(&mut self, mut record: Record) {
        if self.frozen {
            return;
        }
        self.sequence += 1;
        record.seq = self.sequence;
        if record.site == Site::Target && !self.triggered {
            // Reserve half the buffer for reset/first-key evidence.
            if self.len > CAPACITY / 2 {
                self.start = (self.start + self.len - CAPACITY / 2) % CAPACITY;
                self.len = CAPACITY / 2;
            }
            self.triggered = true;
        }
        if self.len == CAPACITY {
            if self.triggered {
                self.overflow = true;
                if record.site == Site::KeyReturn && record.raw != 0 {
                    self.frozen = true;
                }
                return;
            }
            self.start = (self.start + 1) % CAPACITY;
            self.len -= 1;
        }
        self.records[(self.start + self.len) % CAPACITY] = record;
        self.len += 1;
        if self.triggered && record.site == Site::KeyReturn && record.raw != 0 {
            self.frozen = true;
        }
    }
}

#[cfg(not(test))]
static mut TRACE: Ring = Ring::new();

#[cfg(not(test))]
pub fn record(site: Site, raw: i64, detail: i64, target: u64) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        // SAFETY: only core 0 runs input/tasks; interrupts serialize writers.
        // Snapshot and push neither allocate nor call HolyC or output routines.
        unsafe {
            let trace = &raw mut TRACE;
            let ring = &mut *trace;
            if ring.frozen {
                return;
            }
            ring.push(Record {
                seq: 0,
                tsc: core::arch::x86_64::_rdtsc(),
                site,
                task: crate::cpu::fs() as u64,
                irq_rip: crate::cpu::irq_rip(),
                raw,
                detail,
                target,
                state: crate::kbd::trace_state(),
            });
        }
    });
}

#[cfg(not(test))]
pub fn dump() {
    // SAFETY: called by debugger after a returned character, with IRQs off.
    // Frozen records never mutate; output has no HolyC callback and does not yield.
    unsafe {
        let trace = &raw mut TRACE;
        let ring = &mut *trace;
        if !ring.frozen || ring.dumped {
            return;
        }
        ring.dumped = true;
        crate::log!(
            "dbgkey trace begin count={} overflow={}",
            ring.len,
            ring.overflow
        );
        for i in 0..ring.len {
            let r = ring.records[(ring.start + i) % CAPACITY];
            crate::log!(
                "dbgkey seq={} tsc={} site={:?} task={:X} irq_rip={:X} raw={:X} detail={:X} target={:X} state={:X?}",
                r.seq,
                r.tsc,
                r.site,
                r.task,
                r.irq_rip,
                r.raw,
                r.detail,
                r.target,
                r.state
            );
        }
        crate::log!("dbgkey trace end");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(site: Site, raw: i64) -> Record {
        Record { site, raw, ..EMPTY }
    }

    #[test]
    fn rolling_history_trigger_and_first_character() {
        let mut ring = Ring::new();
        for _ in 0..CAPACITY * 2 {
            ring.push(event(Site::RawIrq, 0x1D));
        }
        assert!(!ring.overflow);
        ring.push(event(Site::Target, 0x20));
        assert_eq!(ring.len, CAPACITY / 2 + 1);
        ring.push(event(Site::KeyReturn, 0));
        assert!(!ring.frozen);
        ring.push(event(Site::KeyReturn, b'd' as i64));
        assert!(ring.frozen);
        let sequence = ring.sequence;
        ring.push(event(Site::RawPoll, 0xA0));
        assert_eq!(ring.sequence, sequence);
        for i in 1..ring.len {
            let a = ring.records[(ring.start + i - 1) % CAPACITY];
            let b = ring.records[(ring.start + i) % CAPACITY];
            assert_eq!(a.seq + 1, b.seq);
        }
    }

    #[test]
    fn overflow_preserves_evidence_and_is_not_success() {
        let mut ring = Ring::new();
        ring.push(event(Site::Target, 0x20));
        for _ in 1..CAPACITY {
            ring.push(event(Site::KeyPoll, 0));
        }
        ring.push(event(Site::KeyPoll, 0));
        assert!(ring.overflow && !ring.frozen);
        ring.push(event(Site::KeyReturn, b'd' as i64));
        assert!(ring.overflow && ring.frozen);
        assert_eq!(ring.len, CAPACITY);
        assert_eq!(ring.records[0].site, Site::Target);
        assert_eq!(ring.records[CAPACITY - 1].site, Site::KeyPoll);
    }

    #[test]
    fn ordinary_input_cannot_freeze_before_ctrl_alt_d() {
        let mut ring = Ring::new();
        ring.push(event(Site::KeyReturn, b'g' as i64));
        assert!(!ring.triggered && !ring.frozen);
        ring.push(event(Site::Target, 0x20));
        ring.push(event(Site::ResetBefore, 0));
        ring.push(event(Site::ResetAfter, 0));
        ring.push(event(Site::KeyReturn, b'g' as i64));
        assert!(ring.frozen && !ring.overflow);
    }
}
