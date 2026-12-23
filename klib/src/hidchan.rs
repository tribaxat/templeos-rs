//! The channel between the kernel and the USB input process (#761): one report of a keyboard or
//! a mouse in, the keys or the motion it means out. The kernel waits for each answer before it
//! sends the next request, so an answer names no source: it is always the asked one's.
//!
//! The kernel trusts nothing the process sends. [`Answer::decode`] takes only an answer of the
//! asked kind and size, whose keys are whole scan codes. What the process has pressed is the
//! kernel's own record (`hid::Held`), so its end leaves no key down. Self-contained but for
//! `hid`, so the driver ELF includes both with `#[path]`.
use crate::hid::{Kind, Typist};
use crate::usb::mouse::{self, Mouse};
use alloc::vec::Vec;

/// Bytes of a request.
pub const REQUEST: usize = LAYOUT + mouse::SIZE + REPORT;
/// Bytes of a report the kernel hands on at most.
pub const REPORT: usize = mouse::REPORT;
/// Where a request holds the mouse's layout; its report follows.
const LAYOUT: usize = 16;
/// Scan code bytes of one answer at most: one report releases and presses at most six keys and
/// eight modifiers.
pub const KEYS: usize = 64;
/// The bytes before an answer's scan codes, and all of a mouse's answer.
const HEAD: usize = 8;
/// Keyboards the process keeps at most; the controller has fewer endpoints.
const KEYBOARDS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Report,
    /// A held key's repeat is due.
    Poll,
    /// The device is gone.
    Detach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub op: Op,
    pub kind: Kind,
    /// Never used again for another device.
    pub source: u32,
    /// The settings' key repeat, a PS/2 typematic byte.
    pub typematic: u8,
    /// Milliseconds of the kernel's clock.
    pub now: i64,
    /// Where a mouse's report holds what; without a meaning for a keyboard.
    pub layout: Mouse,
    pub len: u8,
    pub report: [u8; REPORT],
}

impl Request {
    pub fn encode(&self) -> [u8; REQUEST] {
        let mut m = [0; REQUEST];
        m[0] = match self.op {
            Op::Report => 0,
            Op::Poll => 1,
            Op::Detach => 2,
        };
        m[1] = u8::from(self.kind == Kind::Mouse);
        m[2] = self.len;
        m[3] = self.typematic;
        m[4..8].copy_from_slice(&self.source.to_le_bytes());
        m[8..16].copy_from_slice(&self.now.to_le_bytes());
        m[LAYOUT..LAYOUT + mouse::SIZE].copy_from_slice(&self.layout.encode());
        m[LAYOUT + mouse::SIZE..].copy_from_slice(&self.report);
        m
    }

    pub fn decode(m: &[u8]) -> Option<Request> {
        let m: &[u8; REQUEST] = m.try_into().ok()?;
        Some(Request {
            op: match m[0] {
                0 => Op::Report,
                1 => Op::Poll,
                2 => Op::Detach,
                _ => return None,
            },
            kind: match m[1] {
                0 => Kind::Keyboard,
                1 => Kind::Mouse,
                _ => return None,
            },
            len: Some(m[2]).filter(|&n| usize::from(n) <= REPORT)?,
            typematic: m[3],
            source: u32::from_le_bytes(*m[4..].first_chunk()?),
            now: i64::from_le_bytes(*m[8..].first_chunk()?),
            layout: Mouse::decode(m[LAYOUT..].first_chunk()?)?,
            report: *m[LAYOUT + mouse::SIZE..].first_chunk()?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// PS/2 set 1 bytes, and when the held key repeats next (`i64::MAX` for never).
    Keys { due: i64, bytes: Vec<u8> },
    /// Motion with y downwards, wheel steps, and the left, right and middle buttons' bits.
    Pointer {
        dx: i16,
        dy: i16,
        dz: i16,
        buttons: u8,
    },
}

impl Answer {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Answer::Keys { due, bytes } => [&due.to_le_bytes()[..], bytes].concat(),
            &Answer::Pointer {
                dx,
                dy,
                dz,
                buttons,
            } => [dx, dy, dz, i16::from(buttons)]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
        }
    }

    /// The kernel's side: the answer to a request for a device of `kind`; `None` for anything
    /// a right process never sends, after which the kernel ends it.
    pub fn decode(kind: Kind, m: &[u8]) -> Option<Answer> {
        let (head, bytes) = m.split_first_chunk::<HEAD>()?;
        if kind == Kind::Keyboard {
            let ok = bytes.len() <= KEYS && whole_codes(bytes);
            return ok.then(|| Answer::Keys {
                due: i64::from_le_bytes(*head),
                bytes: bytes.to_vec(),
            });
        }
        let word = |i: usize| i16::from_le_bytes([head[i], head[i + 1]]);
        let (dx, dy, dz) = (word(0), word(2), word(4));
        // The deltas have up to 16 bits; the wheel's are a signed byte with the sign turned.
        let moved = (-127..=128).contains(&dz);
        let buttons = u8::try_from(word(6)).ok().filter(|b| *b < 8)?;
        (bytes.is_empty() && moved).then_some(Answer::Pointer {
            dx,
            dy,
            dz,
            buttons,
        })
    }
}

/// Whether `bytes` are make and break codes a keyboard has, each E0 prefix with its code: a
/// prefix left over would change the meaning of the release codes the kernel sends later.
fn whole_codes(bytes: &[u8]) -> bool {
    let mut prefix = false;
    for &b in bytes {
        if b == 0xE0 && !prefix {
            prefix = true;
        } else if (1..=0x5D).contains(&(b & 0x7F)) {
            prefix = false;
        } else {
            return false;
        }
    }
    !prefix
}

/// The time the kernel gives the process. Nothing else runs while it works, so a process that
/// always answers just in time must not stall the machine: it may use `LIMIT` at once and in
/// the long run half as much as everything else, a third of the time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    used: u64,
    at: u64,
}

impl Budget {
    /// Microseconds. A busy host can stop the machine for a good part of a second.
    pub const LIMIT: u64 = 2_000_000;

    /// What it may use from `now` on; 0 when it has used up its time.
    pub fn left(&mut self, now: u64) -> u64 {
        self.used = self.used.saturating_sub(now.saturating_sub(self.at) / 2);
        self.at = now;
        Self::LIMIT.saturating_sub(self.used)
    }

    /// It has used the time from the last `left` to `now`.
    pub fn spend(&mut self, now: u64) {
        self.used = self.used.saturating_add(now.saturating_sub(self.at));
        self.at = now;
    }
}

/// The process's side: the keyboards' state between reports.
#[derive(Default)]
pub struct Server {
    keyboards: Vec<(u32, Typist)>,
}

impl Server {
    /// The answer to request `m`; `None` when the kernel sent what it never sends.
    pub fn serve(&mut self, m: &[u8]) -> Option<Answer> {
        let r = Request::decode(m)?;
        let report = &r.report[..usize::from(r.len)];
        if r.kind == Kind::Mouse {
            let p = r.layout.packet(report).filter(|_| r.op == Op::Report)?;
            return Some(Answer::Pointer {
                dx: i16::try_from(p.dx).ok()?,
                dy: i16::try_from(p.dy).ok()?,
                dz: i16::try_from(p.dz).ok()?,
                // Left, right and middle, the buttons a PS/2 packet carries.
                buttons: (0..3).fold(0, |a, i| a | u8::from(p.bttns[i] != 0) << i),
            });
        }
        let (mut due, mut bytes) = (i64::MAX, Vec::new());
        let mut at = self.keyboards.iter().position(|k| k.0 == r.source);
        if at.is_none() && r.op == Op::Report {
            if self.keyboards.len() == KEYBOARDS {
                return None;
            }
            at = Some(self.keyboards.len());
            self.keyboards.push((r.source, Typist::new(r.typematic)));
        }
        if let Some(i) = at {
            let t = &mut self.keyboards[i].1;
            let mut emit = |b| bytes.push(b);
            match r.op {
                Op::Report => t
                    .report_with_timing(report, r.now, r.typematic, &mut emit)
                    .ok()?,
                Op::Poll => {
                    t.set_typematic(r.typematic);
                    t.poll(r.now, &mut emit);
                }
                Op::Detach => {}
            }
            due = t.due();
            if r.op == Op::Detach {
                self.keyboards.swap_remove(i);
                due = i64::MAX;
            }
        }
        Some(Answer::Keys { due, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::{self, Held};
    use alloc::vec;

    fn request(op: Op, source: u32, now: i64, start: [u8; 8]) -> Request {
        let mut report = [0; REPORT];
        report[..8].copy_from_slice(&start);
        Request {
            op,
            kind: Kind::Keyboard,
            source,
            typematic: 0x2B,
            now,
            layout: Mouse::BOOT,
            len: 8,
            report,
        }
    }

    /// Serves `r` over the wire formats and decodes the answer as the kernel does.
    fn ask(s: &mut Server, r: Request) -> Answer {
        let a = s.serve(&r.encode()).unwrap();
        assert_eq!(Answer::decode(r.kind, &a.encode()), Some(a.clone()));
        a
    }

    fn keys(a: Answer) -> (i64, Vec<u8>) {
        match a {
            Answer::Keys { due, bytes } => (due, bytes),
            Answer::Pointer { .. } => panic!("a mouse's answer"),
        }
    }

    #[test]
    fn requests_round_trip_and_others_are_refused() {
        let r = request(Op::Poll, 7, -5, [1, 2, 3, 4, 5, 6, 7, 8]);
        let m = r.encode();
        assert_eq!(Request::decode(&m), Some(r));
        for (at, v) in [(0, 3), (1, 2), (2, 33), (LAYOUT + 4, 17)] {
            let mut m = m;
            m[at] = v;
            assert_eq!(Request::decode(&m), None);
        }
        assert_eq!(Request::decode(&m[1..]), None);
        assert_eq!(Request::decode(&[&m[..], &[0]].concat()), None);
    }

    #[test]
    fn keyboards_type_and_repeat_each_for_itself() {
        let mut s = Server::default();
        let (delay, period) = hid::typematic(0x2B);
        let a = [0, 0, 4, 0, 0, 0, 0, 0];
        let shift = [2, 0, 0, 0, 0, 0, 0, 0];
        let report = |s: &mut Server, n, now, r| keys(ask(s, request(Op::Report, n, now, r)));
        let poll = |s: &mut Server, n, now| keys(ask(s, request(Op::Poll, n, now, [0; 8])));
        assert_eq!(report(&mut s, 1, 1000, a), (1000 + delay, vec![0x1E]));
        assert_eq!(report(&mut s, 2, 1000, shift), (i64::MAX, vec![0x2A]));
        assert_eq!(poll(&mut s, 1, 1001), (1000 + delay, vec![]));
        let late = 1000 + delay;
        assert_eq!(poll(&mut s, 1, late), (late + period, vec![0x1E]));
        assert_eq!(report(&mut s, 1, late, [0; 8]), (i64::MAX, vec![0x9E]));
        // A detached keyboard's state is gone; the other keyboard keeps its own.
        let gone = keys(ask(&mut s, request(Op::Detach, 2, 0, [0; 8])));
        assert_eq!(gone, (i64::MAX, vec![]));
        assert_eq!(report(&mut s, 2, 0, [0; 8]), (i64::MAX, vec![]));
        assert_eq!(poll(&mut s, 9, 0), (i64::MAX, vec![]));
    }

    #[test]
    fn a_mouse_moves() {
        let mut s = Server::default();
        let mut r = request(Op::Report, 3, 0, [0b101, 0x80, 0x7F, 0x80, 0, 0, 0, 0]);
        (r.kind, r.len) = (Kind::Mouse, 4);
        let want = Answer::Pointer {
            dx: -128,
            dy: 127,
            dz: 128,
            buttons: 0b101,
        };
        assert_eq!(ask(&mut s, r), want);
        // Sixteen bits for each axis, at the end of the longest report.
        let mut wide = r;
        wide.layout = Mouse::decode(&[0, 0, 5, 224, 16, 240, 16, 24, 8]).unwrap();
        wide.len = 32;
        wide.report[28..].copy_from_slice(&[0, 0x80, 0xFF, 0x7F]);
        let want = Answer::Pointer {
            dx: i16::MIN,
            dy: i16::MAX,
            dz: 128,
            buttons: 0b101,
        };
        assert_eq!(ask(&mut s, wide), want);
        r.op = Op::Poll;
        assert_eq!(s.serve(&r.encode()), None);
        (r.op, r.len) = (Op::Report, 2);
        assert_eq!(s.serve(&r.encode()), None);
    }

    /// The longest answer: every key of a report replaced, with the long codes among them.
    #[test]
    fn the_longest_answer_fits() {
        let mut s = Server::default();
        let mut most = 0;
        // Print Screen, Ins, Home, PgUp, Del, End, then PgDn and the arrows.
        for (from, to) in [(0xFF, 0), (0, 0xFF), (0x0F, 0xF0)] {
            let old = [from, 0, 0x46, 0x49, 0x4A, 0x4B, 0x4C, 0x4D];
            let new = [to, 0, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0x58];
            for r in [old, new, old, [0; 8]] {
                most = most.max(keys(ask(&mut s, request(Op::Report, 1, 0, r))).1.len());
            }
        }
        assert!((30..=KEYS).contains(&most), "{most}");
    }

    #[test]
    fn keyboards_are_bounded() {
        let mut s = Server::default();
        let r = |n| request(Op::Report, n, 0, [0; 8]).encode();
        for n in 0..32 {
            assert!(s.serve(&r(n)).is_some());
        }
        assert!(s.serve(&r(99)).is_none());
        s.serve(&request(Op::Detach, 0, 0, [0; 8]).encode())
            .unwrap();
        assert!(s.serve(&r(99)).is_some());
    }

    #[test]
    fn slow_answers_use_up_the_time() {
        // Asks every `every` microseconds, each answer taking `took`: the requests served.
        let serve = |every: u64, took: u64| {
            let mut b = Budget::default();
            let mut now = 5_000_000;
            for n in 0..100_000 {
                if b.left(now) <= took {
                    return n;
                }
                b.spend(now + took);
                now += took + every;
            }
            100_000
        };
        assert_eq!(serve(1000, 400), 100_000); // a slow machine under a busy mouse
        assert_eq!(serve(1000, 1_900_000), 1); // just in time, again and again
        assert!(serve(1000, 100_000) < 30);
        assert_eq!(serve(10_000_000, 1_900_000), 100_000); // a rare pause of the host
        assert_eq!(serve(0, Budget::LIMIT), 0);
    }

    #[test]
    fn malformed_answers_are_refused() {
        let keyboard = |codes: &[u8]| {
            let m = [&[0; HEAD][..], codes].concat();
            Answer::decode(Kind::Keyboard, &m).is_some()
        };
        for good in [
            &[][..],
            &[0x1E, 0x9E],
            &[0xE0, 0x5D, 0xE0, 0xDD],
            &[1; KEYS],
        ] {
            assert!(keyboard(good), "{good:x?}");
        }
        // No code, a controller's answers, a split or double prefix, too many.
        for bad in [
            &[0][..],
            &[0x80],
            &[0xFF],
            &[0xE1],
            &[0x5E],
            &[0xE0],
            &[0x1E, 0xE0],
            &[0xE0, 0xE0, 0x1D],
            &[1; KEYS + 1],
        ] {
            assert!(!keyboard(bad), "{bad:x?}");
        }
        assert_eq!(Answer::decode(Kind::Keyboard, &[0; HEAD - 1]), None);
        let mouse = |w: [i16; 4]| {
            let m: Vec<u8> = w.iter().flat_map(|v| v.to_le_bytes()).collect();
            Answer::decode(Kind::Mouse, &m).is_some()
        };
        assert!(mouse([i16::MIN, i16::MAX, 128, 7]));
        for bad in [
            [0, 0, 129, 0],
            [0, 0, -128, 0],
            [0, 0, i16::MIN, 0],
            [0, 0, 0, 8],
            [0, 0, 0, -1],
        ] {
            assert!(!mouse(bad), "{bad:?}");
        }
        assert_eq!(Answer::decode(Kind::Mouse, &[0; HEAD + 1]), None);
    }

    /// #761 edge case 7: the process ends with keys down. The kernel's record releases them,
    /// and the next process, which knows nothing, presses only what a later report names.
    #[test]
    fn a_lost_process_leaves_no_key_down() {
        let mut held = Held::default();
        let mut s = Server::default();
        let mut desk = Vec::new();
        for r in [[2, 0, 0, 0, 0, 0, 0, 0], [2, 0, 0x4F, 4, 0, 0, 0, 0]] {
            let (_, bytes) = keys(ask(&mut s, request(Op::Report, 1, 0, r)));
            bytes.iter().for_each(|&b| held.feed(b));
            desk.extend(bytes);
        }
        assert_eq!(desk, [0x2A, 0xE0, 0x4D, 0x1E]);
        assert_eq!(held.release(), [0x9E, 0xE0, 0xCD, 0xAA]);
        assert_eq!(held.release(), []);
        s = Server::default();
        let up = keys(ask(&mut s, request(Op::Report, 1, 0, [0; 8])));
        assert_eq!(up, (i64::MAX, vec![]));
    }
}
