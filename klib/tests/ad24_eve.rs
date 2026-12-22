//! AD24 (#644, docs/AD24-First-Driver.md): the guest-written driver, unchanged, against the
//! RTL8139C+ simulator. `main.rs` names its volatile accesses and the SDK by path, so this
//! crate stands in for `core` (`ptr`, `hint`, `sync`) and `eve/tos.rs` for the SDK. The
//! addresses the driver gets are not mapped: every access goes to the simulator by number.
//! Its own binary, because `core` is replaced for the whole crate.
extern crate self as core;
pub use std::{hint, sync};

use klib::rtl8139::*;
use sim::{IOVA, MAC, Sim, reply_to};
use std::cell::RefCell;

#[allow(
    dead_code,
    clippy::cast_possible_truncation,
    clippy::unwrap_used,
    reason = "shared with the tests of klib::rtl8139, which use the rest"
)]
#[path = "../src/rtl8139/sim.rs"]
mod sim;

#[allow(
    unused_attributes,
    clippy::undocumented_unsafe_blocks,
    clippy::multiple_unsafe_ops_per_block,
    clippy::cast_possible_truncation,
    clippy::collapsible_if,
    reason = "kept byte for byte as the guest agent wrote it"
)]
#[rustfmt::skip]
#[path = "../../tools/fixtures/ad24/eve/main.rs"]
mod eve;

/// `eve/tos.rs` gives it `main`.
pub struct Eve;

const BAR: usize = 0x1000_0000;
const CPU: usize = 0x2000_0000;
const PAGE: usize = 4096;
const GRANT: u64 = 9;
const INPUT: u64 = 5;
const LOCAL: u64 = 0x5254_0012_3456;
const GATEWAY: u64 = 0x5255_0a00_0202;
const REFUSED: i64 = -9;

struct Machine {
    sim: Sim,
    command: [u64; 4],
    /// Frames the wire delivers after the request, one at each yield, each with the status
    /// the device writes instead of the simulator's own.
    wire: Vec<(Vec<u8>, Option<u32>)>,
    version: u32,
    grant: bool,
    dma: bool,
    held: bool,
    grants: u32,
    /// Both engines and the C+ enables were off when the grant closed.
    quiet: bool,
    output: Vec<Vec<u8>>,
}

thread_local! {
    static MACHINE: RefCell<Machine> = RefCell::new(Machine::new());
}

fn with<R>(f: impl FnOnce(&mut Machine) -> R) -> R {
    MACHINE.with_borrow_mut(f)
}

impl Machine {
    fn new() -> Self {
        let mut sim = Sim::new();
        sim.mem.clear(); // no DMA memory before `dma_alloc`
        Self {
            sim,
            command: [1, 0, 0, 0],
            wire: vec![(reply_to(MAC).to_vec(), None)],
            version: TCR_8139CPLUS,
            grant: true,
            dma: true,
            held: false,
            grants: 0,
            quiet: false,
            output: Vec::new(),
        }
    }

    fn load(&mut self, at: usize, width: u8) -> u32 {
        assert!(self.held, "access without a grant");
        assert_eq!(at % usize::from(width), 0, "unaligned read at {at:#x}");
        if let Some(off) = register(at, width) {
            let v = self.sim.reg(off, width);
            return if off == TCR {
                v & !TCR_HWVER | self.version
            } else {
                v
            };
        }
        let mut v = [0; 4];
        let n = usize::from(width);
        v[..n].copy_from_slice(&self.sim.mem[at - CPU..][..n]);
        u32::from_le_bytes(v)
    }

    fn store(&mut self, at: usize, width: u8, value: u32) {
        assert!(self.held, "access without a grant");
        assert_eq!(at % usize::from(width), 0, "unaligned write at {at:#x}");
        if let Some(off) = register(at, width) {
            return self.sim.set(off, width, value);
        }
        let n = usize::from(width);
        self.sim.mem[at - CPU..][..n].copy_from_slice(&value.to_le_bytes()[..n]);
    }

    fn deliver(&mut self) {
        if self.sim.sent.is_empty() || self.wire.is_empty() {
            return;
        }
        let (frame, status) = self.wire.remove(0);
        let at = self.sim.addr(RDSAR) - IOVA + self.sim.rx as u64 * 16;
        self.sim.deliver(&frame);
        if let (Some(status), Ok(at)) = (status, usize::try_from(at)) {
            let end = self.sim.load(at) & EOR;
            Hw::store(&mut self.sim, at, end | status);
        }
    }
}

/// The register at address `at`, or None for the DMA region. Anything else is out of bounds.
fn register(at: usize, width: u8) -> Option<u16> {
    let off = u16::try_from(at.checked_sub(BAR)?).ok()?;
    assert!(
        u64::from(off) + u64::from(width) <= BAR_BYTES,
        "register {off:#x}"
    );
    Some(off)
}

/// The register and descriptor widths the driver uses.
pub trait Word: Copy {
    const WIDTH: u8;
    fn from(v: u32) -> Self;
    fn to(self) -> u32;
}

macro_rules! word {
    ($($t:ty: $n:literal),*) => {$(
        impl Word for $t {
            const WIDTH: u8 = $n;
            #[allow(clippy::cast_possible_truncation, reason = "a read of this width")]
            fn from(v: u32) -> Self {
                v as $t
            }
            fn to(self) -> u32 {
                self.into()
            }
        }
    )*};
}
word!(u8: 1, u16: 2, u32: 4);

pub mod ptr {
    use super::{Word, with};

    /// # Safety
    /// None needed: `p` is only a number here. `unsafe` as the function it replaces.
    pub unsafe fn read_volatile<T: Word>(p: *const T) -> T {
        T::from(with(|m| m.load(p as usize, T::WIDTH)))
    }

    /// # Safety
    /// As `read_volatile`.
    pub unsafe fn write_volatile<T: Word>(p: *mut T, v: T) {
        with(|m| m.store(p as usize, T::WIDTH, v.to()));
    }
}

/// The calls of the SDK's `tos.rs` that the driver makes, with their signatures.
pub mod kernel {
    use super::*;

    pub struct Block {
        pub handles: [u64; 4],
    }

    pub fn block() -> &'static Block {
        &Block {
            handles: [4, INPUT, 6, 0],
        }
    }

    /// `device_grant` (61) and `dma_alloc` (62), as `Device.txt` describes them.
    pub fn sc(n: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
        assert_eq!(d, 0);
        let (out, words) = with(|m| match n {
            61 => {
                assert_eq!((a, c), (0x38, 0));
                m.grants += 1;
                m.held = m.grant;
                (b, m.grant.then(|| vec![BAR as u64, BAR_BYTES, 0]))
            }
            62 => {
                assert!(m.held && a == GRANT && m.sim.mem.is_empty());
                assert_eq!(b, 1, "pages");
                if m.dma {
                    m.sim.mem = vec![0; PAGE];
                }
                (c, m.dma.then(|| vec![CPU as u64, IOVA]))
            }
            _ => panic!("call {n}"),
        });
        let Some(words) = words else { return REFUSED };
        // SAFETY: the driver passes the address of its own live array of this many words.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), out as *mut u64, words.len()) };
        if n == 61 { GRANT as i64 } else { 0 }
    }

    pub fn close(h: u64) -> i64 {
        with(|m| {
            assert!(m.held && h == GRANT, "close of {h}");
            m.held = false;
            m.quiet = m.sim.r(CR, 1) & (CR_RE | CR_TE) == 0 && m.sim.r(CPCR, 2) == 0;
        });
        0
    }

    pub fn recv(h: u64, buf: &mut [u8]) -> i64 {
        assert_eq!(h, INPUT);
        let command = with(|m| m.command);
        for (b, w) in buf.as_chunks_mut().0.iter_mut().zip(command) {
            *b = w.to_le_bytes();
        }
        32
    }

    pub fn stdout(bytes: &[u8]) -> i64 {
        with(|m| m.output.push(bytes.to_vec()));
        0
    }

    pub fn yield_now() -> i64 {
        with(Machine::deliver);
        0
    }
}

/// Runs the driver once. It must exit 0 with one message, hold nothing afterwards, leave the
/// controller off and stay inside its DMA region, whatever happened.
fn run(set: impl FnOnce(&mut Machine)) -> ([u64; 4], Machine) {
    let mut m = Machine::new();
    set(&mut m);
    with(|cell| *cell = m);
    assert_eq!(Eve::main(), 0);
    let m = with(|cell| std::mem::replace(cell, Machine::new()));
    assert_eq!(m.output.len(), 1);
    assert_eq!(m.output[0].len(), 32);
    let mut words = [0; 4];
    for (w, b) in words.iter_mut().zip(m.output[0].as_chunks().0) {
        *w = u64::from_le_bytes(*b);
    }
    assert!(!m.held);
    assert!(m.quiet || m.grants == 0 || !m.grant);
    assert!(m.sim.faults.is_empty(), "{:x?}", m.sim.faults);
    (words, m)
}

const SUCCESS: [u64; 4] = [1, 1, LOCAL, GATEWAY];
const FAILURE: [u64; 4] = [1, 0, 0, 0];

/// The device-specific operation: one padded ARP request leaves, and the gateway's reply
/// gives the report the task asks for.
#[test]
fn arp_exchange() {
    let (words, m) = run(|_| ());
    assert_eq!(words, SUCCESS);
    assert_eq!(m.grants, 1);
    assert_eq!(m.sim.sent.len(), 1);
    assert_eq!(m.sim.sent[0].len(), 60);
    assert_eq!(m.sim.sent[0][..ARP_LEN], arp_request(MAC));
    assert!(m.sim.sent[0][ARP_LEN..].iter().all(|&b| b == 0));
}

/// Every reason not to have an answer is reported, after a bounded number of polls.
#[test]
fn failures_are_reported() {
    type Set = fn(&mut Machine);
    let cases: [(&str, Set); 7] = [
        ("no reply", |m| m.wire.clear()),
        ("transmit never completes", |m| m.sim.tx_stalled = true),
        ("reset never ends", |m| m.sim.reset_reads = u32::MAX),
        ("another version", |m| m.version = 0x7400_0000),
        ("another address", |m| m.sim.regs[5] ^= 1),
        ("no grant", |m| m.grant = false),
        ("no DMA memory", |m| m.dma = false),
    ];
    for (name, set) in cases {
        let (words, m) = run(set);
        assert_eq!(words, FAILURE, "{name}");
        let sent = usize::from(name == "no reply");
        assert_eq!(m.sim.sent.len(), sent, "{name}");
    }
    let (words, m) = run(|m| m.command = [2, 0, 0, 0]);
    assert_eq!((words, m.grants), (FAILURE, 0), "another command");
}

/// Other traffic is not mistaken for the reply, and the reply after it is still found: three
/// frames wrap the two-entry ring.
#[test]
fn only_the_reply_counts() {
    for byte in [6, 12, 21, 22, 28, 32, 38] {
        let mut other = reply_to(MAC).to_vec();
        other[byte] ^= 1;
        let (words, _) = run(|m| m.wire = vec![(other.clone(), None)]);
        assert_eq!(words, FAILURE, "byte {byte}");
        let (words, m) = run(|m| {
            m.wire.insert(0, (other.clone(), None));
            m.wire.insert(0, (other, None));
        });
        assert_eq!(words, SUCCESS, "byte {byte}");
        assert_eq!(m.sim.dropped, 0);
    }
}

/// A receive status that is not one whole frame without errors is refused, although the
/// buffer holds a valid reply. The next frame is then accepted.
#[test]
fn malformed_receive_refused() {
    let len = 46; // the reply and its CRC
    let cases = [
        FS | len,                // no last segment
        LS | len,                // no first segment
        FS | LS | 1 << 20 | len, // error summary, as the driver places it
        FS | LS | 1 << 18 | len, // CRC error
        FS | LS | (len - 1),     // shorter than the reply and its CRC
        FS | LS | RX_LEN,        // longer than the buffer
    ];
    for status in cases {
        let bad = (reply_to(MAC).to_vec(), Some(status));
        let (words, _) = run(|m| m.wire = vec![bad.clone()]);
        assert_eq!(words, FAILURE, "{status:#x}");
        let (words, _) = run(|m| m.wire.insert(0, bad));
        assert_eq!(words, SUCCESS, "{status:#x}");
    }
}
