//! The back end as the parser sees it (Track-D-Back-End.md 4.3 to 4.5): the code heap,
//! addresses of functions and global variables, call slots, and the statement loop
//! that compiles one top-level statement and runs it before the next is parsed.
use crate::ast::Stmt;
use crate::codegen::Gen;
use crate::enc::{self, Enc, Rm, To};
use crate::prs::{Prs, R};
use crate::sym::{FunId, GlblId};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// What the back end needs from the system it runs on. Filled in by the host test
/// support, and by the kernel in step 4.2.
pub struct Host {
    /// The code heap: readable, writable and executable, owned by the back end.
    pub heap: *mut u8,
    pub heap_len: usize,
    /// A kernel function by name: the address of an `extern "win64" fn(args: *const i64)
    /// -> i64` that gets a pointer to the HolyC argument slots. F64 values are bits.
    pub fun: fn(&[u8]) -> Option<u64>,
    /// A kernel global variable by name.
    pub data: fn(&[u8]) -> Option<u64>,
    /// Calls code at an address with no arguments and returns RAX, or `None` when the
    /// program was ended by `abort`.
    pub call: fn(u64) -> Option<i64>,
    /// The cell that holds the current task pointer (`Fs`). Within 2 GB of the heap.
    pub fs: u64,
    /// A function as for `fun` that records the name of an unbound function, its argument.
    pub trap: u64,
    /// Code that ends the program: the innermost `call` returns `None`. Within 2 GB
    /// of the heap.
    pub abort: u64,
}

/// The error of a statement whose program ended in `abort`.
pub const ENDED: &str = "Program ended ";

pub struct Back {
    pub host: Host,
    used: usize,
    pub funs: BTreeMap<FunId, u64>,
    pub glbls: BTreeMap<GlblId, u64>,
    pub statics: BTreeMap<(FunId, usize), u64>,
    pub dfts: BTreeMap<(FunId, usize), i64>,
    /// Per function name: a cell holding the newest code, for calls compiled before
    /// the function was defined (`CALL [slot]`, OptPass789A.HC:345).
    slots: BTreeMap<Vec<u8>, u64>,
    /// Helper routines: RAX op RCX to RAX, on F64 bits.
    pub pow: u64,
    pub fmod: u64,
}

// x87 sequences on [RSP] and [RSP+8]; SSE2 has no remainder or power.
const FMOD: &[u8] = &[
    0xDD, 0x44, 0x24, 0x08, // FLD QWORD [RSP+8]   divisor
    0xDD, 0x04, 0x24, // FLD QWORD [RSP]           dividend
    0xD9, 0xF8, // FPREM
    0xDF, 0xE0, // FNSTSW AX
    0xF6, 0xC4, 0x04, // TEST AH,4 (C2: not finished)
    0x75, 0xF7, // JNZ FPREM
    0xDD, 0xD9, // FSTP ST1
];
const POW: &[u8] = &[
    0xDD, 0x44, 0x24, 0x08, // FLD QWORD [RSP+8]   power
    0xDD, 0x04, 0x24, // FLD QWORD [RSP]           base, positive
    0xD9, 0xF1, // FYL2X                           power*log2(base)
    0xD9, 0xC0, // FLD ST0
    0xD9, 0xFC, // FRNDINT
    0xDC, 0xE9, // FSUB ST1,ST0
    0xD9, 0xC9, // FXCH
    0xD9, 0xF0, // F2XM1
    0xD9, 0xE8, // FLD1
    0xDE, 0xC1, // FADDP
    0xD9, 0xFD, // FSCALE
    0xDD, 0xD9, // FSTP ST1
];

impl Back {
    pub fn new(host: Host) -> Option<Self> {
        let mut b = Back {
            host,
            used: 0,
            funs: BTreeMap::new(),
            glbls: BTreeMap::new(),
            statics: BTreeMap::new(),
            dfts: BTreeMap::new(),
            slots: BTreeMap::new(),
            pow: 0,
            fmod: 0,
        };
        b.fmod = b.x87(FMOD, false)?;
        b.pow = b.x87(POW, true)?;
        Some(b)
    }

    /// A routine taking RAX and RCX as F64 bits and leaving the result in RAX.
    /// `pow` adds the cases of `SYS_POW` around the x87 core (Kernel/KMathA.HC:461-512).
    fn x87(&mut self, core: &[u8], pow: bool) -> Option<u64> {
        let mut e = Enc::new();
        let done = e.label();
        let (one, neg) = (e.label(), e.label());
        if pow {
            // x`0 is 1, then 0`y is 0, by the bits: -0.0 is not zero here.
            e.mov_ri(enc::RDX, 0x3FF0_0000_0000_0000);
            e.test(enc::RCX, enc::RCX);
            e.jcc(enc::CC_E, To::Label(one));
            e.test(enc::RAX, enc::RAX);
            e.jcc(enc::CC_E, To::Label(done));
            // Negative base: raise its absolute value; negate if the power truncated is odd.
            e.byte(&[0x4D, 0x31, 0xC9]); // XOR R9,R9
            e.test(enc::RAX, enc::RAX);
            e.jcc(0x9, To::Label(neg)); // JNS
            e.byte(&[0x48, 0x0F, 0xBA, 0xF0, 0x3F]); // BTR RAX,63
            e.movq_xr(1, enc::RCX);
            e.cvttsd2si(enc::R9, 1);
            e.alu_i(4, Rm::R(enc::R9), 1); // AND R9,1
            e.place(neg);
        }
        e.push(enc::RCX);
        e.push(enc::RAX);
        e.byte(core);
        e.byte(&[0xDD, 0x1C, 0x24]); // FSTP QWORD [RSP]
        e.pop(enc::RAX);
        e.pop(enc::RCX);
        if pow {
            e.test(enc::R9, enc::R9);
            e.jcc(enc::CC_E, To::Label(done));
            e.byte(&[0x48, 0x0F, 0xBA, 0xF8, 0x3F]); // BTC RAX,63
            e.jmp(To::Label(done));
            e.place(one);
            e.mov(enc::RAX, enc::RDX);
        }
        e.place(done);
        e.ret(0);
        self.place(&mut e).ok()
    }

    /// Allocates `size` bytes in the code heap, aligned to 8. The allocator only
    /// moves forward; the kernel's code heap replaces it in phase 4.
    pub fn alloc(&mut self, size: usize) -> Option<u64> {
        let start = self.used.checked_add(7)? & !7;
        let end = start.checked_add(size)?;
        if end > self.host.heap_len {
            return None;
        }
        self.used = end;
        Some(self.host.heap as u64 + start as u64)
    }

    /// Copies bytes into the code heap at an address `alloc` returned.
    pub fn write(&mut self, addr: u64, bytes: &[u8]) {
        let base = self.host.heap as u64;
        let ok =
            addr >= base && (addr - base) as usize + bytes.len() <= self.used && !bytes.is_empty();
        if ok {
            // SAFETY: the range lies inside the part of the heap that `alloc` handed out;
            // the host guarantees the region is writable memory owned by the back end.
            unsafe {
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
            }
        }
    }

    /// Places finished code in the heap and returns its address.
    pub fn place(&mut self, e: &mut Enc) -> Result<u64, &'static str> {
        let addr = self.alloc(e.buf.len()).ok_or("Out of code heap ")?;
        let code = e.finish(addr).ok_or("Jump out of range ")?.to_vec();
        self.write(addr, &code);
        Ok(addr)
    }

    /// The call slot of a function name. A new slot holds the kernel's function of
    /// that name, which removes `pop` bytes of arguments, or a trap that reports the name.
    pub fn slot(&mut self, name: &[u8], pop: u16) -> Result<u64, &'static str> {
        if let Some(&s) = self.slots.get(name) {
            return Ok(s);
        }
        let target = match (self.host.fun)(name) {
            Some(f) => self.thunk(f, pop)?,
            None => self.trap(name)?,
        };
        let s = self.alloc(8).ok_or("Out of code heap ")?;
        self.write(s, &target.to_le_bytes());
        self.slots.insert(name.to_vec(), s);
        Ok(s)
    }

    /// Points the slot of `name` at `addr`.
    pub fn bind(&mut self, name: &[u8], addr: u64) -> Result<(), &'static str> {
        let s = match self.slots.get(name) {
            Some(&s) => s,
            None => {
                let s = self.alloc(8).ok_or("Out of code heap ")?;
                self.slots.insert(name.to_vec(), s);
                s
            }
        };
        self.write(s, &addr.to_le_bytes());
        Ok(())
    }

    /// A HolyC-callable entry to a Rust function (Track-D-Back-End.md 4.6). The callee
    /// may change R10 and R11, which a HolyC callee keeps, and needs RSP aligned to 16
    /// with 32 bytes of shadow space.
    pub fn thunk(&mut self, f: u64, pop: u16) -> Result<u64, &'static str> {
        let mut e = Enc::new();
        e.push(enc::RBP);
        e.mov(enc::RBP, enc::RSP);
        e.push(enc::R10);
        e.push(enc::R11);
        e.lea(enc::RCX, Rm::M(enc::RBP, 16));
        e.alu_i(4, Rm::R(enc::RSP), -16);
        e.alu_i(5, Rm::R(enc::RSP), 32);
        e.mov_ri(enc::RAX, f as i64);
        e.call_rm(Rm::R(enc::RAX));
        e.lea(enc::RSP, Rm::M(enc::RBP, -16));
        e.pop(enc::R11);
        e.pop(enc::R10);
        e.pop(enc::RBP);
        e.ret(pop);
        self.place(&mut e)
    }

    /// `PUSH name; CALL Trap; JMP abort`: what an unbound function runs.
    fn trap(&mut self, name: &[u8]) -> Result<u64, &'static str> {
        let trap = self.thunk(self.host.trap, 8)?;
        let mut e = Enc::new();
        let l = e.label();
        e.lea(enc::RAX, Rm::Rip(To::Label(l)));
        e.push(enc::RAX);
        e.call(To::Abs(trap));
        e.jmp(To::Abs(self.host.abort));
        e.place(l);
        e.byte(name);
        e.byte(&[0]);
        self.place(&mut e)
    }

    pub fn call(&self, addr: u64) -> Result<i64, &'static str> {
        (self.host.call)(addr).ok_or(ENDED)
    }
}

impl Prs<'_> {
    /// Compiles and runs top-level statements that have just been parsed.
    pub(crate) fn exec(&mut self, stmts: &[Stmt]) -> R<()> {
        let Some(mut b) = self.back.take() else {
            return Ok(());
        };
        let r = Gen::top(self, &mut b, stmts);
        self.back = Some(b);
        r
    }
}
