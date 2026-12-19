//! AD23 driver workbench (#643, docs/AD23-Workbench.md): an agent's device hypothesis is a
//! protocol description, text that this module parses, checks against the live PCI identity
//! and the grant, and performs itself through a `Bus`, recording every access in a trace. The
//! generator turns a checked description into a Rust candidate that calls only `Attempt`'s
//! mediated operations. `Sim` is the simulated HD Audio controller hypotheses meet first.
//!
//! Self-contained on purpose: driver processes include this file with `#[path]`, so it uses
//! only `core`, allocates nothing and names no other crate item. Everything a device returns is
//! data: it is recorded and compared, never used as an address, a length or an index.
use core::fmt::{self, Write};

pub const TEXT_MAX: usize = 4096;
pub const SOURCES: usize = 8;
pub const REGS: usize = 24;
pub const STEPS: usize = 48;
pub const NAME_MAX: usize = 12;
pub const BUDGET_MAX: u32 = 512;
pub const TRIES_MAX: u32 = 256;
pub const TRACE: usize = 64;
/// Attempts one session may start.
pub const ATTEMPTS: u8 = 4;
/// Steps one correction may insert.
pub const FIX_MAX: usize = 2;

/// A PCI function's identity, as `pci_list` (call 63) reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Id {
    pub vendor: u16,
    pub device: u16,
    pub rev: u8,
    /// Base class, subclass and programming interface.
    pub class: u32,
}

impl Id {
    /// The identity word of `pci_list`: vendor, device << 16, revision << 32, class << 40.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "fields of a packed word, masked"
    )]
    pub fn from_word(w: u64) -> Self {
        Self {
            vendor: (w & 0xffff) as u16,
            device: (w >> 16 & 0xffff) as u16,
            rev: (w >> 32 & 0xff) as u8,
            class: (w >> 40 & 0xff_ffff) as u32,
        }
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04x}:{:04x} rev {:02x} class {:06x}",
            self.vendor, self.device, self.rev, self.class
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// A read without side effects.
    R,
    /// A read with side effects: never automatic.
    Rx,
    W,
    Rw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reg<'a> {
    pub name: &'a str,
    pub off: u16,
    pub width: u8,
    pub access: Access,
    pub wmask: u32,
    pub source: u8,
}

const NO_REG: Reg<'static> = Reg {
    name: "",
    off: 0,
    width: 0,
    access: Access::R,
    wmask: 0,
    source: 0,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Read,
    Expect { mask: u32, want: u32 },
    Write(u32),
    Poll { mask: u32, want: u32, tries: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub op: Op,
    /// Index into the description's registers.
    pub reg: u8,
    pub source: u8,
}

const NO_STEP: Step = Step {
    op: Op::Read,
    reg: 0,
    source: 0,
};

/// Why a description, a correction or an operation was refused before any device access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Syntax,
    Limit,
    Duplicate,
    Missing,
    Unsourced,
    Alignment,
    UnknownRegister,
    NotReadable,
    SideEffect,
    NotWritable,
    OutsideMask,
    OutsideGrant,
    Stale { want: Id, live: Id },
    Attempts,
    Unbounded,
    NotKnownGood,
}

/// `line` is the 1-based description line, 0 when the refusal concerns no line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub line: u16,
    pub why: Why,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.why {
            Why::Syntax => "not a valid line",
            Why::Limit => "beyond a limit",
            Why::Duplicate => "declared twice, or a register overlapping an earlier one",
            Why::Missing => "a required line is missing",
            Why::Unsourced => "names no declared source",
            Why::Alignment => "register not aligned to its width or outside the description's bar",
            Why::UnknownRegister => "unsupported access: the register is not in the description",
            Why::NotReadable => "unsupported access: the register is not readable",
            Why::SideEffect => {
                "the read has side effects and needs the user's approval; not run automatically"
            }
            Why::NotWritable => "unsupported access: the register is not writable",
            Why::OutsideMask => "unsupported access: the value sets bits outside the write mask",
            Why::OutsideGrant => "the description's registers exceed the granted BAR",
            Why::Stale { want, live } => {
                return write!(
                    f,
                    "stale match: the description is for {want}, the device is {live}; stop"
                );
            }
            Why::Attempts => "the session's attempts are exhausted",
            Why::Unbounded => "the correction is not a bounded insertion of sourced steps",
            Why::NotKnownGood => {
                "the evidence is not a successful record for this description and device"
            }
        };
        if self.line == 0 {
            write!(f, "refused: {what}")
        } else {
            write!(f, "refused line {}: {what}", self.line)
        }
    }
}

const fn refuse(line: u16, why: Why) -> Refusal {
    Refusal { line, why }
}

/// A checked protocol description, borrowing its text.
#[derive(Clone, Debug)]
pub struct Desc<'a> {
    pub name: &'a str,
    pub version: u32,
    pub id: Id,
    pub bar: u32,
    pub budget: u32,
    pub sources: [Option<&'a str>; SOURCES],
    regs: [Reg<'a>; REGS],
    nregs: usize,
    steps: [Step; STEPS],
    nsteps: usize,
    /// FNV-1a 64 of the text.
    pub digest: u64,
}

pub fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// The next token of `s`: a word, or a double-quoted string without its quotes.
fn token(s: &str) -> Result<Option<(&str, &str)>, Why> {
    let s = s.trim_start_matches(' ');
    if s.is_empty() || s.starts_with('#') {
        return Ok(None);
    }
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"').ok_or(Why::Syntax)?;
        return Ok(Some((&rest[..end], &rest[end + 1..])));
    }
    let end = s.find(' ').unwrap_or(s.len());
    Ok(Some((&s[..end], &s[end..])))
}

fn number(t: &str) -> Result<u32, Why> {
    let (digits, radix) = match t.strip_prefix("0x") {
        Some(h) => (h, 16),
        None => (t, 10),
    };
    if digits.is_empty() || digits.len() > 10 {
        return Err(Why::Syntax);
    }
    u32::from_str_radix(digits, radix).map_err(|_| Why::Syntax)
}

fn hex(t: &str, digits: usize) -> Result<u32, Why> {
    if t.len() != digits || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Why::Syntax);
    }
    u32::from_str_radix(t, 16).map_err(|_| Why::Syntax)
}

/// The identity of a `device VVVV:DDDD rev RR class CCCCCC` line, as `Id`'s `Display` writes it.
fn id_of(ids: &str, rev: &str, class: &str) -> Result<Id, Why> {
    let (v, dv) = ids.split_once(':').ok_or(Why::Syntax)?;
    Ok(Id {
        vendor: u16::try_from(hex(v, 4)?).map_err(|_| Why::Syntax)?,
        device: u16::try_from(hex(dv, 4)?).map_err(|_| Why::Syntax)?,
        rev: u8::try_from(hex(rev, 2)?).map_err(|_| Why::Syntax)?,
        class: hex(class, 6)?,
    })
}

/// Exactly `N` space-separated words of `line`.
fn words<const N: usize>(line: &str) -> Option<[&str; N]> {
    let mut it = line.split(' ');
    let mut w = [""; N];
    for slot in &mut w {
        *slot = it.next()?;
    }
    it.next().is_none().then_some(w)
}

/// A decimal count without sign or leading `+`, as `Display` writes it.
fn dec<T: core::str::FromStr>(t: &str) -> Option<T> {
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

fn width_mask(width: u8) -> u32 {
    match width {
        1 => 0xff,
        2 => 0xffff,
        _ => u32::MAX,
    }
}

/// Whether `op` may run on `reg` automatically. Shared by the description check and every
/// mediated operation of a running attempt.
pub fn allow(reg: &Reg<'_>, op: Op) -> Result<(), Why> {
    match op {
        Op::Read | Op::Expect { .. } | Op::Poll { .. } => match reg.access {
            Access::R | Access::Rw => Ok(()),
            Access::Rx => Err(Why::SideEffect),
            Access::W => Err(Why::NotReadable),
        },
        Op::Write(v) => match reg.access {
            Access::W | Access::Rw if v & !reg.wmask == 0 => Ok(()),
            Access::W | Access::Rw => Err(Why::OutsideMask),
            Access::R | Access::Rx => Err(Why::NotWritable),
        },
    }
}

impl<'a> Desc<'a> {
    pub fn regs(&self) -> &[Reg<'a>] {
        &self.regs[..self.nregs]
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps[..self.nsteps]
    }

    fn named(&self, name: &str) -> Option<u8> {
        let i = self.regs().iter().position(|r| r.name == name)?;
        u8::try_from(i).ok()
    }

    /// The register declared at `off` with `width`.
    pub fn find(&self, off: u16, width: u8) -> Option<&Reg<'a>> {
        self.regs()
            .iter()
            .find(|r| r.off == off && r.width == width)
    }

    /// Parses and checks `text`; any doubt refuses the whole description.
    pub fn parse(text: &'a str) -> Result<Self, Refusal> {
        if text.len() > TEXT_MAX {
            return Err(refuse(0, Why::Limit));
        }
        if !text
            .bytes()
            .all(|b| b == b'\n' || (b' '..=b'~').contains(&b))
        {
            return Err(refuse(0, Why::Syntax));
        }
        let mut d = Desc {
            name: "",
            version: 0,
            id: Id::default(),
            bar: 0,
            budget: 0,
            sources: [None; SOURCES],
            regs: [NO_REG; REGS],
            nregs: 0,
            steps: [NO_STEP; STEPS],
            nsteps: 0,
            digest: fnv(text.as_bytes()),
        };
        let (mut seen_device, mut seen_bar, mut seen_budget) = (false, false, false);
        for (i, line) in text.split('\n').enumerate() {
            let n = u16::try_from(i + 1).map_err(|_| refuse(0, Why::Limit))?;
            let mut words = [""; 8];
            let mut count = 0;
            let mut rest = line;
            while let Some((w, r)) = token(rest).map_err(|why| refuse(n, why))? {
                if count == words.len() {
                    return Err(refuse(n, Why::Syntax));
                }
                words[count] = w;
                count += 1;
                rest = r;
            }
            let w = &words[..count];
            if w.is_empty() {
                continue;
            }
            if d.name.is_empty() && w[0] != "desc" {
                return Err(refuse(n, Why::Missing));
            }
            d.line(w, &mut seen_device, &mut seen_bar, &mut seen_budget)
                .map_err(|why| refuse(n, why))?;
        }
        if d.name.is_empty() || !seen_device || !seen_bar || !seen_budget || d.nsteps == 0 {
            return Err(refuse(0, Why::Missing));
        }
        Ok(d)
    }

    fn source(&self, t: &str) -> Result<u8, Why> {
        let s = u8::try_from(number(t)?).map_err(|_| Why::Unsourced)?;
        match self.sources.get(usize::from(s).wrapping_sub(1)) {
            Some(Some(_)) => Ok(s),
            _ => Err(Why::Unsourced),
        }
    }

    fn reg_index(&self, t: &str) -> Result<u8, Why> {
        self.named(t).ok_or(Why::UnknownRegister)
    }

    fn line(
        &mut self,
        w: &[&'a str],
        device: &mut bool,
        bar: &mut bool,
        budget: &mut bool,
    ) -> Result<(), Why> {
        let once = |seen: &mut bool| {
            if core::mem::replace(seen, true) {
                Err(Why::Duplicate)
            } else {
                Ok(())
            }
        };
        let steps_started = self.nsteps > 0;
        match *w {
            ["desc", name, version] => {
                if !self.name.is_empty() {
                    return Err(Why::Duplicate);
                }
                self.name = checked_name(name)?;
                self.version = number(version)?;
            }
            ["device", ids, "rev", rev, "class", class] => {
                once(device)?;
                self.id = id_of(ids, rev, class)?;
            }
            ["bar", bytes] => {
                once(bar)?;
                let b = number(bytes)?;
                if b == 0 || b > 0x1_0000 || self.nregs > 0 {
                    return Err(Why::Limit);
                }
                self.bar = b;
            }
            ["budget", b] => {
                once(budget)?;
                let b = number(b)?;
                if b == 0 || b > BUDGET_MAX {
                    return Err(Why::Limit);
                }
                self.budget = b;
            }
            ["source", s, text] => {
                let s = usize::try_from(number(s)?).map_err(|_| Why::Limit)?;
                let slot = self.sources.get_mut(s.wrapping_sub(1)).ok_or(Why::Limit)?;
                if slot.is_some() {
                    return Err(Why::Duplicate);
                }
                if text.trim().is_empty() {
                    return Err(Why::Syntax);
                }
                *slot = Some(text);
            }
            ["reg", name, off, width, access, ref tail @ ..] if !steps_started => {
                let name = checked_name(name)?;
                if self.named(name).is_some() {
                    return Err(Why::Duplicate);
                }
                if self.bar == 0 {
                    return Err(Why::Missing);
                }
                let width = match number(width)? {
                    1 => 1,
                    2 => 2,
                    4 => 4,
                    _ => return Err(Why::Syntax),
                };
                let off = u16::try_from(number(off)?).map_err(|_| Why::Alignment)?;
                if off % u16::from(width) != 0 || u32::from(off) + u32::from(width) > self.bar {
                    return Err(Why::Alignment);
                }
                // Two names for overlapping bytes would let a step read an `rx` register's
                // bytes through an `r` alias.
                let end = u32::from(off) + u32::from(width);
                if self.regs().iter().any(|r| {
                    u32::from(r.off) < end && u32::from(off) < u32::from(r.off) + u32::from(r.width)
                }) {
                    return Err(Why::Duplicate);
                }
                let access = match access {
                    "r" => Access::R,
                    "rx" => Access::Rx,
                    "w" => Access::W,
                    "rw" => Access::Rw,
                    _ => return Err(Why::Syntax),
                };
                let writes = matches!(access, Access::W | Access::Rw);
                let (wmask, source) = match (writes, tail) {
                    (true, [m, s]) => (number(m)?, *s),
                    (false, [s]) => (0, *s),
                    _ => return Err(Why::Syntax),
                };
                if wmask & !width_mask(width) != 0 {
                    return Err(Why::Limit);
                }
                let source = self.source(source)?;
                let slot = self.regs.get_mut(self.nregs).ok_or(Why::Limit)?;
                *slot = Reg {
                    name,
                    off,
                    width,
                    access,
                    wmask,
                    source,
                };
                self.nregs += 1;
            }
            ["step", kind, reg, ref args @ ..] => {
                let r = self.reg_index(reg)?;
                let wm = width_mask(self.regs[usize::from(r)].width);
                let pattern = |m: &str, v: &str| -> Result<(u32, u32), Why> {
                    let (mask, want) = (number(m)?, number(v)?);
                    if mask & !wm != 0 || want & !mask != 0 {
                        return Err(Why::Limit);
                    }
                    Ok((mask, want))
                };
                let (op, s) = match (kind, args) {
                    ("read", [s]) => (Op::Read, *s),
                    ("expect", [m, v, s]) => {
                        let (mask, want) = pattern(m, v)?;
                        (Op::Expect { mask, want }, *s)
                    }
                    ("write", [v, s]) => (Op::Write(number(v)?), *s),
                    ("poll", [m, v, t, s]) => {
                        let (mask, want) = pattern(m, v)?;
                        let tries = number(t)?;
                        if tries == 0 || tries > TRIES_MAX {
                            return Err(Why::Limit);
                        }
                        (Op::Poll { mask, want, tries }, *s)
                    }
                    _ => return Err(Why::Syntax),
                };
                let source = self.source(s)?;
                allow(&self.regs[usize::from(r)], op)?;
                let slot = self.steps.get_mut(self.nsteps).ok_or(Why::Limit)?;
                *slot = Step { op, reg: r, source };
                self.nsteps += 1;
            }
            _ => return Err(Why::Syntax),
        }
        Ok(())
    }
}

fn checked_name(name: &str) -> Result<&str, Why> {
    let ok = !name.is_empty()
        && name.len() <= NAME_MAX
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok { Ok(name) } else { Err(Why::Syntax) }
}

/// The device as the workbench sees it: register accesses inside the grant's BAR.
pub trait Bus {
    fn read(&mut self, off: u16, width: u8) -> u32;
    fn write(&mut self, off: u16, width: u8, value: u32);
}

/// The caller's stop signal, asked before every access: cancellation or a passed deadline.
pub trait Ctl {
    fn stop(&mut self) -> bool;
}

/// A `Ctl` that never stops, for simulations bounded by their budget.
pub struct Never;

impl Ctl for Never {
    fn stop(&mut self) -> bool {
        false
    }
}

/// One access: `op` is `r`, `w` or `p` (a poll's last read, after `reads` reads).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Entry {
    pub step: u8,
    pub op: u8,
    pub off: u16,
    pub width: u8,
    pub value: u32,
    pub reads: u16,
}

impl Entry {
    /// What two traces compare: the step and read counts may differ.
    fn key(&self) -> (u8, u16, u8, u32) {
        (self.op, self.off, self.width, self.value)
    }

    /// Parses a line `Display` wrote.
    pub fn parse(line: &str) -> Option<Self> {
        let mut w = line.split(' ');
        if w.next()? != "t" {
            return None;
        }
        let step = dec(w.next()?)?;
        let op = match w.next()? {
            "r" => b'r',
            "w" => b'w',
            "p" => b'p',
            _ => return None,
        };
        let off = u16::try_from(hex(w.next()?, 4).ok()?).ok()?;
        let width = match w.next()? {
            "1" => 1,
            "2" => 2,
            "4" => 4,
            _ => return None,
        };
        let value = hex(w.next()?, 8).ok()?;
        let reads = match (op, w.next()) {
            (b'p', Some(n)) => dec(n.strip_prefix("n=")?)?,
            (b'r' | b'w', None) => 1,
            _ => return None,
        };
        w.next().is_none().then_some(Self {
            step,
            op,
            off,
            width,
            value,
            reads,
        })
    }
}

impl fmt::Display for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "t {} {} {:04x} {} {:08x}",
            self.step,
            char::from(self.op),
            self.off,
            self.width,
            self.value
        )?;
        if self.op == b'p' {
            write!(f, " n={}", self.reads)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Trace {
    entries: [Entry; TRACE],
    len: usize,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            entries: [Entry::default(); TRACE],
            len: 0,
        }
    }
}

impl Trace {
    pub fn entries(&self) -> &[Entry] {
        &self.entries[..self.len]
    }

    fn push(&mut self, e: Entry) -> bool {
        match self.entries.get_mut(self.len) {
            Some(slot) => {
                *slot = e;
                self.len += 1;
                true
            }
            None => false,
        }
    }
}

/// The first index where `got` differs from `want`, None when they agree.
pub fn diverge(want: &[Entry], got: &[Entry]) -> Option<usize> {
    let n = want.len().max(got.len());
    (0..n).find(|&i| want.get(i).map(Entry::key) != got.get(i).map(Entry::key))
}

/// Why a running attempt ended early. `step` counts from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Refused { step: u8, why: Why },
    Mismatch { step: u8, got: u32 },
    Timeout { step: u8, last: u32 },
    Budget { step: u8 },
    Cancelled { step: u8 },
    TraceFull { step: u8 },
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Stop::Refused { step, why } => {
                write!(f, "stop refused step {step}: {}", refuse(0, why))
            }
            Stop::Mismatch { step, got } => write!(f, "stop mismatch step {step} got {got:08x}"),
            Stop::Timeout { step, last } => write!(f, "stop timeout step {step} last {last:08x}"),
            Stop::Budget { step } => write!(f, "stop budget step {step}"),
            Stop::Cancelled { step } => write!(f, "stop cancelled step {step}"),
            Stop::TraceFull { step } => write!(f, "stop trace full step {step}"),
        }
    }
}

/// The attempts against one live device. Identity and grant are checked once, before the
/// first attempt.
pub struct Session<'d, 'a> {
    desc: &'d Desc<'a>,
    started: u8,
}

/// Refuses before any access when `live` is not the described device: a stale match.
pub fn identify(desc: &Desc<'_>, live: Id) -> Result<(), Refusal> {
    if desc.id == live {
        Ok(())
    } else {
        Err(refuse(
            0,
            Why::Stale {
                want: desc.id,
                live,
            },
        ))
    }
}

impl<'d, 'a> Session<'d, 'a> {
    /// `grant_bytes` is the BAR the grant mapped.
    pub fn new(desc: &'d Desc<'a>, live: Id, grant_bytes: u64) -> Result<Self, Refusal> {
        identify(desc, live)?;
        if u64::from(desc.bar) > grant_bytes {
            return Err(refuse(0, Why::OutsideGrant));
        }
        Ok(Self { desc, started: 0 })
    }

    pub fn attempt<B: Bus, C: Ctl>(
        &mut self,
        bus: B,
        ctl: C,
    ) -> Result<Attempt<'d, 'a, B, C>, Refusal> {
        if self.started >= ATTEMPTS {
            return Err(refuse(0, Why::Attempts));
        }
        self.started += 1;
        Ok(Attempt {
            desc: self.desc,
            bus,
            ctl,
            trace: Trace::default(),
            used: 0,
            next: 0,
            stopped: None,
        })
    }
}

/// One bounded attempt. After a stop every operation returns that stop and touches nothing,
/// so no write is ever repeated within it.
pub struct Attempt<'d, 'a, B, C> {
    desc: &'d Desc<'a>,
    bus: B,
    ctl: C,
    pub trace: Trace,
    used: u32,
    next: u8,
    stopped: Option<Stop>,
}

impl<B: Bus, C: Ctl> Attempt<'_, '_, B, C> {
    pub fn stopped(&self) -> Option<Stop> {
        self.stopped
    }

    pub fn read(&mut self, off: u16, width: u8) -> Result<u32, Stop> {
        self.op(off, width, Op::Read)
    }

    pub fn expect(&mut self, off: u16, width: u8, mask: u32, want: u32) -> Result<u32, Stop> {
        self.op(off, width, Op::Expect { mask, want })
    }

    pub fn write(&mut self, off: u16, width: u8, value: u32) -> Result<u32, Stop> {
        self.op(off, width, Op::Write(value))
    }

    pub fn poll(
        &mut self,
        off: u16,
        width: u8,
        mask: u32,
        want: u32,
        tries: u32,
    ) -> Result<u32, Stop> {
        self.op(off, width, Op::Poll { mask, want, tries })
    }

    /// Interprets the description's steps in order.
    pub fn run(&mut self) -> Result<(), Stop> {
        let desc = self.desc;
        for s in desc.steps() {
            let r = desc.regs[usize::from(s.reg)];
            self.op(r.off, r.width, s.op)?;
        }
        Ok(())
    }

    fn op(&mut self, off: u16, width: u8, op: Op) -> Result<u32, Stop> {
        if let Some(s) = self.stopped {
            return Err(s);
        }
        let r = self.go(off, width, op);
        if let Err(s) = r {
            self.stopped = Some(s);
        }
        r
    }

    /// Counts one access against the stop signal and the budget.
    fn access(&mut self, step: u8) -> Result<(), Stop> {
        if self.ctl.stop() {
            return Err(Stop::Cancelled { step });
        }
        if self.used >= self.desc.budget {
            return Err(Stop::Budget { step });
        }
        self.used += 1;
        Ok(())
    }

    fn record(&mut self, step: u8, op: u8, reg: &Reg<'_>, value: u32, reads: u16) {
        // `go` checked the room before the first access of this step.
        self.trace.push(Entry {
            step,
            op,
            off: reg.off,
            width: reg.width,
            value,
            reads,
        });
    }

    fn go(&mut self, off: u16, width: u8, op: Op) -> Result<u32, Stop> {
        self.next = self.next.saturating_add(1);
        let step = self.next;
        let desc = self.desc;
        let reg = *desc.find(off, width).ok_or(Stop::Refused {
            step,
            why: Why::UnknownRegister,
        })?;
        allow(&reg, op).map_err(|why| Stop::Refused { step, why })?;
        if self.trace.len >= TRACE {
            return Err(Stop::TraceFull { step });
        }
        match op {
            Op::Read | Op::Expect { .. } => {
                self.access(step)?;
                let v = self.bus.read(off, width) & width_mask(width);
                self.record(step, b'r', &reg, v, 1);
                match op {
                    Op::Expect { mask, want } if v & mask != want => {
                        Err(Stop::Mismatch { step, got: v })
                    }
                    _ => Ok(v),
                }
            }
            Op::Write(v) => {
                self.access(step)?;
                self.bus.write(off, width, v);
                self.record(step, b'w', &reg, v, 1);
                Ok(v)
            }
            Op::Poll { mask, want, tries } => {
                let (mut last, mut reads) = (0, 0u16);
                for _ in 0..tries.min(TRIES_MAX) {
                    if let Err(s) = self.access(step) {
                        if reads > 0 {
                            self.record(step, b'p', &reg, last, reads);
                        }
                        return Err(s);
                    }
                    last = self.bus.read(off, width) & width_mask(width);
                    reads += 1;
                    if last & mask == want {
                        self.record(step, b'p', &reg, last, reads);
                        return Ok(last);
                    }
                }
                self.record(step, b'p', &reg, last, reads);
                Err(Stop::Timeout { step, last })
            }
        }
    }
}

/// A correction may only insert at most `FIX_MAX` sourced steps, and declare registers they
/// use, into the earlier version of the same description. Returns the steps inserted.
pub fn correct(base: &Desc<'_>, revised: &Desc<'_>) -> Result<usize, Refusal> {
    let unbounded = refuse(0, Why::Unbounded);
    if base.name != revised.name
        || revised.version <= base.version
        || base.id != revised.id
        || base.bar != revised.bar
        || base.budget != revised.budget
    {
        return Err(unbounded);
    }
    for r in base.regs() {
        if revised
            .find(r.off, r.width)
            .map(|x| (x.name, x.access, x.wmask))
            != Some((r.name, r.access, r.wmask))
        {
            return Err(unbounded);
        }
    }
    let same = |a: &Step, b: &Step| {
        let (ra, rb) = (
            base.regs[usize::from(a.reg)],
            revised.regs[usize::from(b.reg)],
        );
        a.op == b.op && (ra.off, ra.width) == (rb.off, rb.width)
    };
    let mut i = 0;
    for s in revised.steps() {
        if base.steps().get(i).is_some_and(|b| same(b, s)) {
            i += 1;
        }
    }
    // A removed step leaves `revised` shorter: no insertion, and no subtraction to overflow.
    match revised.nsteps.checked_sub(base.nsteps) {
        Some(n @ 1..=FIX_MAX) if i == base.nsteps => Ok(n),
        _ => Err(unbounded),
    }
}

/// Writes the evidence record of one attempt.
pub fn evidence(
    out: &mut impl Write,
    desc: &Desc<'_>,
    live: Id,
    result: Result<(), Stop>,
    trace: &[Entry],
) -> fmt::Result {
    writeln!(
        out,
        "evidence {} {} fnv {:016x}",
        desc.name, desc.version, desc.digest
    )?;
    writeln!(out, "device {live}")?;
    match result {
        Ok(()) => writeln!(out, "result ok")?,
        Err(s) => writeln!(out, "result {s}")?,
    }
    for e in trace {
        writeln!(out, "{e}")?;
    }
    writeln!(out, "end")
}

/// The trace of a saved successful evidence record, for comparison with a new attempt of
/// `desc` on `live`. The record must name the same description (any version: a correction's
/// rerun compares with its predecessor's evidence) and exactly the live device. Its digest
/// names the description version that produced it, so it is checked for form only.
pub fn known_good(text: &str, desc: &Desc<'_>, live: Id, out: &mut Trace) -> Result<(), Refusal> {
    let mut lines = text.split('\n');
    let bad = refuse(0, Why::NotKnownGood);
    let named = matches!(lines.next().and_then(words::<5>), Some(["evidence", name, v, "fnv", d])
        if name == desc.name
            && dec::<u32>(v).is_some()
            && d.len() == 16
            && d.bytes().all(|b| b.is_ascii_hexdigit()));
    let device = match lines.next().and_then(words::<6>) {
        Some(["device", ids, "rev", rev, "class", class]) => id_of(ids, rev, class).ok(),
        _ => None,
    };
    if !named || device != Some(live) || lines.next() != Some("result ok") {
        return Err(bad);
    }
    *out = Trace::default();
    for l in lines {
        if l == "end" {
            return Ok(());
        }
        if l.is_empty() {
            break; // cut short
        }
        let e = Entry::parse(l).ok_or(refuse(0, Why::Syntax))?;
        if !out.push(e) {
            return Err(refuse(0, Why::Limit));
        }
    }
    Err(bad)
}

/// Writes the Rust candidate of `desc`: a `run` that performs its steps through the mediated
/// operations of an `Attempt`. The includer brings `Attempt`, `Bus`, `Ctl` and `Stop` into
/// scope; the output holds no attributes, so `include!` accepts it.
pub fn generate(out: &mut impl Write, desc: &Desc<'_>) -> fmt::Result {
    writeln!(
        out,
        "// Generated by klib::workbench::generate from the description {} {} (fnv {:016x})",
        desc.name, desc.version, desc.digest
    )?;
    writeln!(
        out,
        "// for {}. Do not edit: regenerate from the description.",
        desc.id
    )?;
    writeln!(out, "// Sources:")?;
    for (i, s) in desc.sources.iter().enumerate() {
        if let Some(s) = s {
            writeln!(out, "//   [{}] {s}", i + 1)?;
        }
    }
    writeln!(out)?;
    writeln!(
        out,
        "pub fn run<B: Bus, C: Ctl>(m: &mut Attempt<'_, '_, B, C>) -> Result<(), Stop> {{"
    )?;
    for s in desc.steps() {
        let r = desc.regs[usize::from(s.reg)];
        let (o, w) = (r.off, r.width);
        write!(out, "    ")?;
        match s.op {
            Op::Read => write!(out, "m.read({o:#06x}, {w})")?,
            Op::Expect { mask, want } => {
                write!(out, "m.expect({o:#06x}, {w}, {mask:#010x}, {want:#010x})")?
            }
            Op::Write(v) => write!(out, "m.write({o:#06x}, {w}, {v:#010x})")?,
            Op::Poll { mask, want, tries } => write!(
                out,
                "m.poll({o:#06x}, {w}, {mask:#010x}, {want:#010x}, {tries})"
            )?,
        }
        writeln!(out, "?; // {} [{}]", r.name, s.source)?;
    }
    writeln!(out, "    Ok(())")?;
    writeln!(out, "}}")
}

/// The simulated controller: the HD Audio registers bring-up uses, with QEMU's answers. GCTL's
/// reset bit reads 1 only after `delay` reads, the codec announces itself in STATESTS two
/// reads later, and the immediate command interface answers the vendor ID verb.
#[derive(Clone, Debug)]
pub struct Sim {
    pub id: Id,
    pub delay: u8,
    crst: bool,
    wait: u8,
    present: u8,
    ic: u32,
    ir: u32,
    ics: u16,
    pub reads: u32,
    pub writes: u32,
    /// Every write in order, as (offset, value), the first 64.
    pub log: [(u16, u32); 64],
}

/// QEMU's ich6 HD Audio controller.
pub const QEMU_HDA: Id = Id {
    vendor: 0x8086,
    device: 0x2668,
    rev: 1,
    class: 0x04_0300,
};

impl Sim {
    pub fn new(id: Id) -> Self {
        Self {
            id,
            delay: 3,
            crst: false,
            wait: 0,
            present: 0,
            ic: 0,
            ir: 0,
            ics: 0,
            reads: 0,
            writes: 0,
            log: [(0, 0); 64],
        }
    }

    fn up(&self) -> bool {
        self.crst && self.wait == 0
    }
}

impl Bus for &mut Sim {
    fn read(&mut self, off: u16, width: u8) -> u32 {
        self.reads += 1;
        match (off, width) {
            (0x00, 2) => 0x4401,
            (0x02, 1) => 0,
            (0x03, 1) => 1,
            (0x08, 4) => {
                if self.crst && self.wait > 0 {
                    self.wait -= 1;
                    if self.wait == 0 {
                        self.present = 2;
                    }
                    0
                } else {
                    u32::from(self.crst)
                }
            }
            (0x0e, 2) => {
                if !self.up() {
                    0
                } else if self.present > 0 {
                    self.present -= 1;
                    0
                } else {
                    1
                }
            }
            (0x64, 4) => self.ir,
            (0x68, 2) => u32::from(self.ics),
            _ => u32::MAX,
        }
    }

    fn write(&mut self, off: u16, width: u8, value: u32) {
        if let Some(slot) = usize::try_from(self.writes)
            .ok()
            .and_then(|i| self.log.get_mut(i))
        {
            *slot = (off, value);
        }
        self.writes += 1;
        match (off, width) {
            (0x08, 4) => {
                let on = value & 1 == 1;
                if on && !self.crst {
                    self.wait = self.delay;
                }
                self.crst = on;
            }
            (0x60, 4) => self.ic = value,
            (0x68, 2) => {
                if value & 2 != 0 {
                    self.ics &= !2;
                }
                if value & 1 != 0 {
                    if self.up() && self.present == 0 {
                        self.ir = if self.ic == 0x000f_0000 {
                            0x1af4_0022
                        } else {
                            0
                        };
                        self.ics = (self.ics & !1) | 2;
                    } else {
                        self.ics |= 1; // no codec: busy forever
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::{String, ToString};

    mod candidate {
        use super::super::*;
        include!("../../tools/fixtures/ad23/candidate.rs");
    }

    const GOOD: &str = include_str!("../../tools/fixtures/ad23/good.txt");
    const INCOMPLETE: &str = include_str!("../../tools/fixtures/ad23/incomplete.txt");
    const STALE: &str = include_str!("../../tools/fixtures/ad23/stale.txt");
    const EVIDENCE: &str = include_str!("../../tools/fixtures/ad23/good.evidence");

    fn good() -> Desc<'static> {
        Desc::parse(GOOD).unwrap()
    }

    fn run_on(desc: &Desc<'_>, sim: &mut Sim) -> (Result<(), Stop>, Trace) {
        let mut s = Session::new(desc, sim.id, 16384).unwrap();
        let mut a = s.attempt(sim, Never).unwrap();
        let r = a.run();
        (r, a.trace)
    }

    fn text(trace: &Trace) -> String {
        let mut s = String::new();
        for e in trace.entries() {
            writeln!(s, "{e}").unwrap();
        }
        s
    }

    /// Acceptance 1: the incomplete description stops, bounded, and diverges from the
    /// known-good trace where the missing step belongs; the documented correction inserts two
    /// sourced steps, reruns to the known-good trace and its evidence reads back.
    #[test]
    fn incomplete_corrected_to_known_good() {
        let (good, inc) = (good(), Desc::parse(INCOMPLETE).unwrap());
        let mut known = Trace::default();
        known_good(EVIDENCE, &inc, QEMU_HDA, &mut known).unwrap();

        let mut sim = Sim::new(QEMU_HDA);
        let (r, t) = run_on(&inc, &mut sim);
        assert_eq!(r, Err(Stop::Timeout { step: 9, last: 0 }));
        let at = diverge(known.entries(), t.entries()).unwrap();
        assert_eq!(at, 8);
        assert_eq!(known.entries()[at].to_string(), "t 9 w 0060 4 000f0000");
        assert_eq!(t.entries()[at].to_string(), "t 9 p 0068 2 00000000 n=64");
        // Bounded: each write once, the poll's 64 reads, the budget never reached.
        assert_eq!(sim.writes, 2);
        assert_eq!(&sim.log[..2], &[(0x08, 0), (0x08, 1)]);
        assert_eq!(sim.reads, 3 + 1 + 4 + 3 + 64);

        assert_eq!(correct(&inc, &good), Ok(2));
        let mut sim = Sim::new(QEMU_HDA);
        let (r, t) = run_on(&good, &mut sim);
        assert_eq!(r, Ok(()));
        assert_eq!(diverge(known.entries(), t.entries()), None);
        assert_eq!(sim.writes, 5);

        let mut ev = String::new();
        evidence(&mut ev, &good, QEMU_HDA, r, t.entries()).unwrap();
        let mut back = Trace::default();
        known_good(&ev, &good, QEMU_HDA, &mut back).unwrap();
        assert_eq!(back.entries(), t.entries());
        assert!(ev.starts_with(&std::format!(
            "evidence hda-bringup 2 fnv {:016x}\ndevice 8086:2668 rev 01 class 040300\nresult ok\n",
            fnv(GOOD.as_bytes())
        )));
        // The saved evidence is this simulation's (the poll counts may differ in QEMU).
        assert_eq!(diverge(known.entries(), back.entries()), None);
    }

    #[test]
    fn known_good_needs_success() {
        let (d, mut t) = (good(), Trace::default());
        let kg = |text: &str, t: &mut Trace| known_good(text, &d, QEMU_HDA, t).map_err(|e| e.why);
        assert_eq!(kg(EVIDENCE, &mut t), Ok(()));
        assert_eq!(t.entries().len(), 13);
        let failed = EVIDENCE.replacen("result ok", "result stop budget step 3", 1);
        assert_eq!(kg(&failed, &mut t), Err(Why::NotKnownGood));
        let cut = EVIDENCE.replace("end\n", "");
        assert_eq!(kg(&cut, &mut t), Err(Why::NotKnownGood));
        let bad = EVIDENCE.replacen("t 1 r", "t 1 x", 1);
        assert_eq!(kg(&bad, &mut t), Err(Why::Syntax));
    }

    /// Saved evidence is reused only for the same description on the same live device.
    #[test]
    fn known_good_tied_to_device_and_description() {
        let (d, mut t) = (good(), Trace::default());
        let kg =
            |text: &str, live: Id, t: &mut Trace| known_good(text, &d, live, t).map_err(|e| e.why);
        // Control: the fixture on its device, and the same record read for an earlier version.
        assert_eq!(kg(EVIDENCE, QEMU_HDA, &mut t), Ok(()));
        let inc = Desc::parse(INCOMPLETE).unwrap();
        assert_eq!(known_good(EVIDENCE, &inc, QEMU_HDA, &mut t), Ok(()));
        let other = EVIDENCE.replacen(
            "8086:2668 rev 01 class 040300",
            "10de:0001 rev 09 class 030000",
            1,
        );
        assert_eq!(kg(&other, QEMU_HDA, &mut t), Err(Why::NotKnownGood));
        let rev2 = Id { rev: 2, ..QEMU_HDA };
        assert_eq!(kg(EVIDENCE, rev2, &mut t), Err(Why::NotKnownGood));
        let named = EVIDENCE.replacen("evidence hda-bringup", "evidence other", 1);
        assert_eq!(kg(&named, QEMU_HDA, &mut t), Err(Why::NotKnownGood));
        let short = EVIDENCE.replacen(" fnv ", " ", 1);
        assert_eq!(kg(&short, QEMU_HDA, &mut t), Err(Why::NotKnownGood));
        // Trace lines are read only in the form `Display` writes.
        for (from, to) in [
            ("t 1 r 0000 2", "t 1 r 0000 3"),
            ("t 1 r", "t +1 r"),
            ("t 1 r 0000", "t 1 r +000"),
        ] {
            let e = EVIDENCE.replacen(from, to, 1);
            assert_eq!(kg(&e, QEMU_HDA, &mut t), Err(Why::Syntax), "{to}");
        }
    }

    #[test]
    fn unbounded_corrections_refused() {
        let (good, inc) = (good(), Desc::parse(INCOMPLETE).unwrap());
        assert_eq!(correct(&good, &inc).unwrap_err().why, Why::Unbounded);
        assert_eq!(correct(&inc, &inc).unwrap_err().why, Why::Unbounded);
        let three = GOOD.replacen("step write IC", "step read VMIN 1\nstep write IC", 1);
        let three = Desc::parse(&three).unwrap();
        assert_eq!(correct(&inc, &three).unwrap_err().why, Why::Unbounded);
        let changed = GOOD.replacen("step write ICS 2 2", "step write ICS 3 2", 1);
        let changed = Desc::parse(&changed).unwrap();
        assert_eq!(correct(&inc, &changed).unwrap_err().why, Why::Unbounded);
        // A newer version that removes a step is refused, not an overflow; one inserted step
        // is the control.
        let removed = GOOD
            .replacen("desc hda-bringup 2", "desc hda-bringup 3", 1)
            .replacen("step write ICS 2 2", "", 1);
        let removed = Desc::parse(&removed).unwrap();
        assert_eq!(removed.steps().len() + 1, good.steps().len());
        assert_eq!(correct(&good, &removed).unwrap_err().why, Why::Unbounded);
        let one = GOOD
            .replacen("desc hda-bringup 2", "desc hda-bringup 3", 1)
            .replacen("step write IC", "step read VMIN 1\nstep write IC", 1);
        assert_eq!(correct(&good, &Desc::parse(&one).unwrap()), Ok(1));
        let other = GOOD.replacen("rev 01", "rev 02", 1);
        assert_eq!(
            correct(&inc, &Desc::parse(&other).unwrap())
                .unwrap_err()
                .why,
            Why::Unbounded
        );
    }

    /// Acceptance 2: a stale match is refused before any access.
    #[test]
    fn stale_match_refused() {
        let stale = Desc::parse(STALE).unwrap();
        let sim = Sim::new(QEMU_HDA);
        let e = Session::new(&stale, sim.id, 16384).err().unwrap();
        assert!(matches!(e.why, Why::Stale { .. }));
        assert_eq!(
            e.to_string(),
            "stale match: the description is for 8086:2668 rev 02 class 040300, the device is \
             8086:2668 rev 01 class 040300; stop"
        );
        let other = Id {
            device: 0x293e,
            ..QEMU_HDA
        };
        assert!(Session::new(&good(), other, 16384).is_err());
        assert_eq!(
            Session::new(&good(), QEMU_HDA, 4096).err().unwrap().why,
            Why::OutsideGrant
        );
    }

    /// Acceptance 2: a side-effecting read is refused, in a description and in a running
    /// candidate, with no access.
    #[test]
    fn side_effect_read_refused() {
        let fx = GOOD.replacen(
            "reg ICS",
            "reg FIFO 0x20 4 rx 1\nstep read FIFO 1\nreg ICS",
            1,
        );
        // A step before a later register declaration is a syntax error; declare it first.
        assert!(Desc::parse(&fx).is_err());
        let fx = GOOD.replacen("reg ICS", "reg FIFO 0x20 4 rx 1\nreg ICS", 1);
        let fx = fx.replacen(
            "step write ICS 2 2",
            "step write ICS 2 2\nstep read FIFO 1",
            1,
        );
        let e = Desc::parse(&fx).unwrap_err();
        assert_eq!(e.why, Why::SideEffect);
        assert!(e.to_string().contains("needs the user's approval"));

        let declared = GOOD.replacen("reg ICS", "reg FIFO 0x20 4 rx 1\nreg ICS", 1);
        let d = Desc::parse(&declared).unwrap();
        let mut sim = Sim::new(QEMU_HDA);
        let mut s = Session::new(&d, QEMU_HDA, 16384).unwrap();
        let mut a = s.attempt(&mut sim, Never).unwrap();
        assert_eq!(a.read(0x00, 2), Ok(0x4401));
        assert_eq!(
            a.read(0x20, 4),
            Err(Stop::Refused {
                step: 2,
                why: Why::SideEffect
            })
        );
        // Stopped: later operations touch nothing.
        assert_eq!(
            a.read(0x00, 2),
            Err(Stop::Refused {
                step: 2,
                why: Why::SideEffect
            })
        );
        assert_eq!((sim.reads, sim.writes), (1, 0));
    }

    /// Unknown operations stop and explain without touching the device.
    #[test]
    fn unsupported_access_refused() {
        let d = good();
        let mut sim = Sim::new(QEMU_HDA);
        let mut s = Session::new(&d, QEMU_HDA, 16384).unwrap();
        for (op, why) in [
            (0, Why::UnknownRegister),
            (1, Why::NotWritable),
            (2, Why::OutsideMask),
            (3, Why::NotReadable),
        ] {
            let mut a = s.attempt(&mut sim, Never).unwrap();
            let r = match op {
                0 => a.read(0x08, 2),
                1 => a.write(0x00, 2, 0),
                2 => a.write(0x08, 4, 0x100),
                _ => a.read(0x60, 4),
            };
            assert_eq!(r, Err(Stop::Refused { step: 1, why }));
        }
        assert_eq!((sim.reads, sim.writes), (0, 0));
        // Four attempts per session: the fifth is refused.
        assert_eq!(s.attempt(&mut sim, Never).err().unwrap().why, Why::Attempts);
    }

    /// Acceptance 2: an exhausted budget stops the attempt with every write made once; the
    /// session's attempt budget then refuses more attempts.
    #[test]
    fn exhausted_budgets_stop_without_repeated_writes() {
        let tight = GOOD.replacen("budget 128", "budget 12", 1);
        let d = Desc::parse(&tight).unwrap();
        let mut sim = Sim::new(QEMU_HDA);
        let mut s = Session::new(&d, QEMU_HDA, 16384).unwrap();
        for n in 0..ATTEMPTS {
            let mut a = s.attempt(&mut sim, Never).unwrap();
            let r = a.run();
            assert!(matches!(r, Err(Stop::Budget { .. })), "{r:?}");
            assert_eq!(a.run(), r);
            assert_eq!(a.write(0x08, 4, 1).map(|_| ()), r);
            // Attempt n made each of its writes exactly once: two GCTL writes per attempt.
            let writes = usize::try_from(sim.writes).unwrap();
            assert_eq!(writes, 2 * (usize::from(n) + 1));
            assert_eq!(&sim.log[writes - 2..writes], &[(0x08, 0), (0x08, 1)]);
        }
        assert_eq!(s.attempt(&mut sim, Never).err().unwrap().why, Why::Attempts);
        assert_eq!(sim.writes, 2 * u32::from(ATTEMPTS));
        assert_eq!(sim.reads, (12 - 2) * u32::from(ATTEMPTS));
    }

    struct After(u32);
    impl Ctl for After {
        fn stop(&mut self) -> bool {
            self.0 = self.0.saturating_sub(1);
            self.0 == 0
        }
    }

    #[test]
    fn cancellation_ends_the_attempt() {
        let d = good();
        let mut sim = Sim::new(QEMU_HDA);
        let mut s = Session::new(&d, QEMU_HDA, 16384).unwrap();
        let mut a = s.attempt(&mut sim, After(5)).unwrap();
        assert_eq!(a.run(), Err(Stop::Cancelled { step: 5 }));
        // The four accesses before the poll are traced; the poll never read.
        assert_eq!(a.trace.entries().len(), 4);
        assert_eq!(a.trace.entries()[3].to_string(), "t 4 w 0008 4 00000000");
        assert_eq!((sim.reads, sim.writes), (3, 1));
        let mut a = s.attempt(&mut sim, After(1)).unwrap();
        assert_eq!(a.run(), Err(Stop::Cancelled { step: 1 }));
        assert!(a.trace.entries().is_empty());
    }

    #[test]
    fn trace_is_bounded() {
        let d = good();
        let mut sim = Sim::new(QEMU_HDA);
        let mut s = Session::new(&d, QEMU_HDA, 16384).unwrap();
        let mut a = s.attempt(&mut sim, Never).unwrap();
        for _ in 0..TRACE {
            a.read(0x00, 2).unwrap();
        }
        assert_eq!(a.read(0x00, 2), Err(Stop::TraceFull { step: 65 }));
        assert_eq!(sim.reads, 64);
    }

    /// The candidate checked in is the generator's output for the good description, and
    /// performs exactly the interpreted trace.
    #[test]
    fn candidate_is_generated_and_mediated() {
        let d = good();
        let mut src = String::new();
        generate(&mut src, &d).unwrap();
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tools/fixtures/ad23/candidate.rs"
        );
        if std::env::var_os("AD23_REGEN").is_some() {
            std::fs::write(path, &src).unwrap();
            let (r, t) = run_on(&d, &mut Sim::new(QEMU_HDA));
            let mut ev = String::new();
            evidence(&mut ev, &d, QEMU_HDA, r, t.entries()).unwrap();
            let ev_path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../tools/fixtures/ad23/good.evidence"
            );
            std::fs::write(ev_path, ev).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(path).unwrap().replace("\r\n", "\n"),
            src,
            "regenerate with AD23_REGEN=1 cargo test -p klib workbench"
        );
        let (r, want) = run_on(&d, &mut Sim::new(QEMU_HDA));
        assert_eq!(r, Ok(()));
        let mut sim = Sim::new(QEMU_HDA);
        let mut s = Session::new(&d, QEMU_HDA, 16384).unwrap();
        let mut a = s.attempt(&mut sim, Never).unwrap();
        assert_eq!(candidate::run(&mut a), Ok(()));
        assert_eq!(text(&a.trace), text(&want));
        // Mediation holds inside the candidate: a description without GCTL refuses its writes.
        let narrowed = GOOD.replacen("reg GCTL 0x08 4 rw 0x00000001 1", "reg GCTL 0x08 4 r 1", 1);
        let narrowed = narrowed.replacen("step write GCTL 0 1\n", "", 1).replacen(
            "step write GCTL 1 1\n",
            "",
            1,
        );
        let n = Desc::parse(&narrowed).unwrap();
        let mut sim = Sim::new(QEMU_HDA);
        let mut s = Session::new(&n, QEMU_HDA, 16384).unwrap();
        let mut a = s.attempt(&mut sim, Never).unwrap();
        assert_eq!(
            candidate::run(&mut a),
            Err(Stop::Refused {
                step: 4,
                why: Why::NotWritable
            })
        );
        assert_eq!(sim.writes, 0);
    }

    /// An `r` alias over an `rx` register's bytes would expose a side-effecting read.
    #[test]
    fn overlapping_registers_refused() {
        let alias = "reg FIFO 0x20 4 rx 1\nreg FIFOB 0x20 1 r 1\nreg ICS";
        let e = Desc::parse(&GOOD.replacen("reg ICS", alias, 1)).unwrap_err();
        assert_eq!((e.line, e.why), (17, Why::Duplicate));
        let inner = "reg FIFO 0x20 4 rx 1\nreg FIFOB 0x23 1 r 1\nreg ICS";
        assert_eq!(
            Desc::parse(&GOOD.replacen("reg ICS", inner, 1))
                .unwrap_err()
                .why,
            Why::Duplicate
        );
        let wide = "reg FIFOB 0x22 1 r 1\nreg FIFO 0x20 4 rx 1\nreg ICS";
        assert_eq!(
            Desc::parse(&GOOD.replacen("reg ICS", wide, 1))
                .unwrap_err()
                .why,
            Why::Duplicate
        );
        // Control: adjacent registers do not overlap.
        let next = "reg FIFO 0x20 4 rx 1\nreg FIFOB 0x24 1 r 1\nreg ICS";
        let next = GOOD.replacen("reg ICS", next, 1);
        assert!(Desc::parse(&next).unwrap().find(0x24, 1).is_some());
    }

    #[test]
    fn descriptions_are_checked() {
        assert!(Desc::parse(GOOD).is_ok());
        let cases: &[(&str, &str, Why)] = &[
            (
                "desc hda-bringup 2",
                "device 8086:2668 rev 01 class 040300",
                Why::Missing,
            ),
            ("budget 128", "budget 513", Why::Limit),
            ("budget 128", "budget 128\nbudget 1", Why::Duplicate),
            ("reg GCAP 0x00 2 r 1", "reg GCAP 0x01 2 r 1", Why::Alignment),
            (
                "reg GCAP 0x00 2 r 1",
                "reg GCAP 0x4000 2 r 1",
                Why::Alignment,
            ),
            ("reg GCAP 0x00 2 r 1", "reg GCAP 0x00 3 r 1", Why::Syntax),
            ("reg GCAP 0x00 2 r 1", "reg GCAP 0x00 2 r 9", Why::Unsourced),
            ("reg GCAP 0x00 2 r 1", "reg GCAP 0x00 2 r", Why::Syntax),
            ("reg GCAP 0x00 2 r 1", "reg GCAP 0x00 2 q 1", Why::Syntax),
            (
                "reg VMIN 0x02 1 r 1",
                "reg VMIN 0x02 1 r 1\nreg VMIN 0x02 1 r 1",
                Why::Duplicate,
            ),
            (
                "reg ICS 0x68 2 rw 0x0003 2",
                "reg ICS 0x68 2 rw 0x10003 2",
                Why::Limit,
            ),
            ("step read VMIN 1", "step read VMAX 1", Why::UnknownRegister),
            ("step read VMIN 1", "step read VMIN 0", Why::Unsourced),
            ("step read VMIN 1", "step peek VMIN 1", Why::Syntax),
            ("step read VMIN 1", "step write VMIN 0 1", Why::NotWritable),
            ("step write ICS 2 2", "step write ICS 4 2", Why::OutsideMask),
            (
                "step write IC 0x000f0000 3",
                "step read IC 3",
                Why::NotReadable,
            ),
            (
                "step expect VMAJ 0xff 0x01 1",
                "step expect VMAJ 0x1ff 0x01 1",
                Why::Limit,
            ),
            (
                "step expect VMAJ 0xff 0x01 1",
                "step expect VMAJ 0x0f 0x10 1",
                Why::Limit,
            ),
            (
                "step poll STATESTS 1 1 64 1",
                "step poll STATESTS 1 1 257 1",
                Why::Limit,
            ),
            (
                "step poll STATESTS 1 1 64 1",
                "step poll STATESTS 1 1 0 1",
                Why::Limit,
            ),
            (
                "step read VMIN 1",
                "step read VMIN 1 # ok\nstep read VMIN 99999999999",
                Why::Syntax,
            ),
            ("source 1 \"", "source 1 \"x\"\nsource 1 \"", Why::Duplicate),
            ("source 1 \"", "source 9 \"x\"\nsource 1 \"", Why::Limit),
            ("desc hda-bringup 2", "desc hda bringup 2", Why::Syntax),
            (
                "desc hda-bringup 2",
                "desc hda-bringup-too-long 2",
                Why::Syntax,
            ),
        ];
        for &(from, to, why) in cases {
            assert!(GOOD.contains(from), "{from}");
            let t = GOOD.replacen(from, to, 1);
            assert_eq!(Desc::parse(&t).map(|_| ()).unwrap_err().why, why, "{to}");
        }
        assert_eq!(Desc::parse("desc a 1\tx").unwrap_err().why, Why::Syntax);
        assert_eq!(Desc::parse("bar 4").unwrap_err().why, Why::Missing);
        let long = std::format!("{GOOD}{}", "#".repeat(TEXT_MAX));
        assert_eq!(Desc::parse(&long).unwrap_err().why, Why::Limit);
        let many: String = (0..STEPS).map(|_| "step read VMIN 1\n").collect();
        assert_eq!(
            Desc::parse(&std::format!("{GOOD}{many}")).unwrap_err().why,
            Why::Limit
        );
        // A register after the first step is refused: every step's register is declared first.
        let late = std::format!("{GOOD}reg LATE 0x70 4 r 1\n");
        assert_eq!(Desc::parse(&late).unwrap_err().why, Why::Syntax);
    }

    #[test]
    fn entries_round_trip() {
        for line in [
            "t 1 r 0000 2 00004401",
            "t 12 p 0068 2 00000002 n=3",
            "t 9 w 0060 4 000f0000",
        ] {
            assert_eq!(Entry::parse(line).unwrap().to_string(), line);
        }
        for bad in [
            "t 1 r 0000 2 00004401 n=1",
            "t 1 p 0000 2 0",
            "x 1 r 0 2 0",
            "t 1 r 0000 2",
        ] {
            assert_eq!(Entry::parse(bad), None, "{bad}");
        }
        assert_eq!(Id::from_word(0x0403_0001_2668_8086), QEMU_HDA);
        // The kernel's encoding of the same function at 00:06.0.
        let f = crate::pci::Function {
            bdf: crate::pci::Bdf::new(0, 6, 0).unwrap(),
            header: crate::pci::Header {
                vendor: 0x8086,
                device: 0x2668,
                command: 0,
                revision: 1,
                class: [4, 3, 0],
                layout: crate::pci::Layout::Endpoint,
                multifunction: false,
            },
        };
        assert_eq!(f.words(), [6 << 3, 0x0403_0001_2668_8086]);
        assert_eq!(Id::from_word(f.words()[1]), QEMU_HDA);
    }
}
