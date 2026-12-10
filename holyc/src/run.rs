//! The back end as the parser sees it (Track-D-Back-End.md 4.3 to 4.5): the code heap,
//! addresses of functions and global variables, call slots, and the statement loop
//! that compiles one top-level statement and runs it before the next is parsed.
use crate::ast::Stmt;
use crate::codegen::Gen;
use crate::enc::{self, Enc, Rm, To};
use crate::prs::{Prs, R};
use crate::sym::{FunId, GlblId};
use alloc::collections::BTreeMap;

/// What the back end needs from the system it runs on. Filled in by the host test
/// support, and by the kernel in step 4.2.
pub struct Host {
    /// Allocates readable, writable and executable memory in the code heap, aligned to 8.
    /// `task` memory belongs to the task that compiles and dies with it; the rest lives
    /// as long as the system. All of it lies within 2 GB.
    pub alloc: fn(size: usize, task: bool) -> Option<u64>,
    /// A kernel function by name: the address of an `extern "win64" fn(args: *const i64)
    /// -> i64` that gets a pointer to the HolyC argument slots. F64 values are bits.
    pub fun: fn(&[u8]) -> Option<u64>,
    /// A kernel global variable by name. It may lie anywhere; code reaches it through
    /// a cell that holds its address.
    pub data: fn(&[u8]) -> Option<u64>,
    /// Calls code at an address with no arguments and returns RAX, or `None` when the
    /// program was ended by `abort`.
    pub call: fn(u64) -> Option<i64>,
    /// The cell that holds the current task pointer (`Fs`), within 2 GB of the heap.
    /// 0 where the FS segment base is the task, as in the kernel.
    pub fs: u64,
    /// A function as for `fun` that records the name of an unbound function, its argument.
    pub trap: u64,
    /// Code that ends the program: the innermost `call` returns `None`. Within 2 GB
    /// of the heap. 0 where `trap` does not return.
    pub abort: u64,
    /// `SysTry`, `SysUntry` and `throw` with the HolyC convention, where the system has
    /// them. Without them the back end writes its own (`Back::except`).
    pub except: Option<[u64; 3]>,
    /// Called after a top-level statement ran, with its result and raw type
    /// (`Fs->answer`, Kernel/KTask.HC:343-348).
    pub answer: Option<fn(i64, u8)>,
    /// Called with each function record published into the running task's table
    /// (`Fs->last_fun`, which `LastFun` calls).
    pub last_fun: Option<fn(u64)>,
    /// Prints compiler output (`LIST`, the `Print` stand-in). Output can run HolyC code that
    /// throws; the host catches it so that no Rust frame of the compiler is dropped, and
    /// returns the exception, 0 for a bare `throw;`, or `None`.
    pub put: fn(&[u8]) -> Option<u64>,
    /// Called with true before and false after each compiler service that generated code
    /// calls: the system's lock on the compiler state, which tasks on several cores share.
    /// A service that raises an exception returns without the false call; the system's
    /// `throw` gives the lock up.
    pub serve: Option<fn(bool)>,
    /// The running task. A `#exe{}` block's `StreamPrint` text goes to the block of the
    /// task that runs it, when several tasks compile at once (`Fs->last_cc`,
    /// Compiler/CMisc.HC:68-80). 0 where there is one.
    pub task: Option<fn() -> u64>,
}

/// The error of a statement whose program ended in `abort`.
pub const ENDED: &str = "Program ended ";

pub struct Back {
    pub host: Host,
    pub funs: BTreeMap<FunId, u64>,
    pub glbls: BTreeMap<GlblId, u64>,
    /// Kernel globals: the cell that holds the address of each.
    pub far: BTreeMap<GlblId, u64>,
    pub statics: BTreeMap<(FunId, usize), u64>,
    pub dfts: BTreeMap<(FunId, usize), i64>,
    /// Member metadata values by class, member and entry, computed when the class is
    /// compiled (PrsVar.HC:675-687).
    pub meta: BTreeMap<(crate::sym::ClassId, usize, usize), i64>,
    /// Per function: a cell holding its code, for calls compiled before it was
    /// defined (`CALL [&exe_addr]`, PrsExp.HC:569, OptPass789A.HC:345).
    slots: BTreeMap<FunId, u64>,
    /// Helper routines: RAX op RCX to RAX, on F64 bits.
    pub pow: u64,
    pub fmod: u64,
    except: Option<Except>,
    /// The thunk to `Host::trap`, made once.
    trap_thunk: u64,
    /// The stubs unbound functions run.
    traps: alloc::collections::BTreeSet<u64>,
    /// A cell holding the address of `throw`, for services that raise an exception.
    throw_cell: u64,
    /// Compiler services; boxed so the address the thunks hold stays put.
    pub svc: alloc::boxed::Box<crate::svc::Svc>,
    /// The line table of each function compiled and not yet published:
    /// first line, last line, entries (see `Gen::dbg_info`).
    pub dbg: BTreeMap<FunId, (u32, u32, alloc::vec::Vec<u32>)>,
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
            funs: BTreeMap::new(),
            dbg: BTreeMap::new(),
            glbls: BTreeMap::new(),
            far: BTreeMap::new(),
            statics: BTreeMap::new(),
            dfts: BTreeMap::new(),
            meta: BTreeMap::new(),
            slots: BTreeMap::new(),
            pow: 0,
            fmod: 0,
            except: None,
            trap_thunk: 0,
            traps: Default::default(),
            throw_cell: 0,
            svc: alloc::boxed::Box::default(),
        };
        b.throw_cell = b.alloc(8)?;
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

    /// Allocates `size` bytes of the code heap that live as long as the system.
    pub fn alloc(&mut self, size: usize) -> Option<u64> {
        (self.host.alloc)(size, false)
    }

    /// Copies bytes to an address `Host::alloc` returned.
    pub fn write(&mut self, addr: u64, bytes: &[u8]) {
        if addr != 0 {
            // SAFETY: the callers pass an allocation of at least `bytes.len()` bytes.
            unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len()) }
        }
    }

    /// Places finished code in the heap and returns its address. `task` code belongs
    /// to the compiling task: functions and statements. Thunks and helpers do not.
    pub fn place_in(&mut self, e: &mut Enc, task: bool) -> Result<u64, &'static str> {
        let addr = (self.host.alloc)(e.buf.len(), task).ok_or("Out of code heap ")?;
        let code = e.finish(addr).ok_or("Jump out of range ")?.to_vec();
        self.write(addr, &code);
        Ok(addr)
    }

    pub fn place(&mut self, e: &mut Enc) -> Result<u64, &'static str> {
        self.place_in(e, false)
    }

    /// The call slot of a function name. A new slot holds the kernel's function of
    /// that name, which removes `pop` bytes of arguments, or a trap that reports the name.
    pub fn slot(&mut self, f: FunId, name: &[u8], pop: u16) -> Result<u64, &'static str> {
        if let Some(&s) = self.slots.get(&f) {
            return Ok(s);
        }
        let svc = crate::svc::FUNS.iter().find(|s| s.0.as_bytes() == name);
        // The kernel's own function wins over the compiler's stand-in for it.
        let target = match ((self.host.fun)(name), svc) {
            (Some(f), _) => self.thunk(f, pop, None)?,
            (None, Some(s)) => {
                let ctx = &mut *self.svc as *mut crate::svc::Svc as u64;
                self.thunk(s.1 as usize as u64, pop, Some(ctx))?
            }
            (None, None) => self.trap(name)?,
        };
        let s = self.alloc(8).ok_or("Out of code heap ")?;
        self.write(s, &target.to_le_bytes());
        self.slots.insert(f, s);
        Ok(s)
    }

    /// The code of function `f`: its own, or the kernel function it is bound to. `None`
    /// for a function that is declared and not there.
    pub fn fun_addr(&self, f: FunId) -> Option<u64> {
        if let Some(&a) = self.funs.get(&f) {
            return Some(a);
        }
        let s = *self.slots.get(&f)?;
        // SAFETY: a slot is eight bytes this back end allocated and wrote.
        let a = unsafe { (s as *const u64).read() };
        (!self.traps.contains(&a)).then_some(a)
    }

    /// Gives the services the shared state, which they reach through pointers while
    /// generated code runs.
    pub fn enter(&mut self, syms: &crate::sym::Syms) {
        self.svc.syms = syms as *const _ as *mut _;
        self.svc.back = self as *mut Back;
    }

    /// `Svc::publish` with the state it needs.
    pub fn publish(
        &mut self,
        syms: &crate::sym::Syms,
        name: &[u8],
        sym: &crate::sym::Sym,
        addr: u64,
    ) {
        self.enter(syms);
        let svc: *mut crate::svc::Svc = &mut *self.svc;
        // SAFETY: the services are a heap object of their own; they reach the back end
        // through the pointer `enter` stored, and `self` is not used during the call.
        unsafe { (*svc).publish(name, sym, addr) }
    }

    /// Prints `text` (`Host::put`); the exception the output threw, if it threw.
    pub fn put(&self, text: &[u8]) -> Option<u64> {
        (self.host.put)(text)
    }

    /// Points the slot of function `f` at `addr`.
    pub fn bind(&mut self, f: FunId, addr: u64) -> Result<(), &'static str> {
        let s = match self.slots.get(&f) {
            Some(&s) => s,
            None => {
                let s = self.alloc(8).ok_or("Out of code heap ")?;
                self.slots.insert(f, s);
                s
            }
        };
        self.write(s, &addr.to_le_bytes());
        Ok(())
    }

    /// A HolyC-callable entry to a Rust function (Track-D-Back-End.md 4.6). The callee
    /// may change R10 and R11, which a HolyC callee keeps, and needs RSP aligned to 16
    /// with 32 bytes of shadow space. `ctx`, a `Svc`, is passed as a second argument;
    /// an exception the service left in `Svc::throw` is thrown on return.
    pub fn thunk(&mut self, f: u64, pop: u16, ctx: Option<u64>) -> Result<u64, &'static str> {
        let mut e = Enc::new();
        e.push(enc::RBP);
        e.mov(enc::RBP, enc::RSP);
        e.push(enc::R10);
        e.push(enc::R11);
        e.lea(enc::RCX, Rm::M(enc::RBP, 16));
        if let Some(c) = ctx {
            e.mov_ri(enc::RDX, c as i64);
        }
        e.alu_i(4, Rm::R(enc::RSP), -16);
        // A service also gets three slots above its shadow space: its result and the
        // exception it raised, which are copied there before the host's lock is given up.
        e.alu_i(5, Rm::R(enc::RSP), if ctx.is_some() { 64 } else { 32 });
        e.mov_ri(enc::RAX, f as i64);
        e.call_rm(Rm::R(enc::RAX));
        if let Some(c) = ctx {
            let off = core::mem::offset_of!(crate::svc::Svc, throw) as i32;
            let set = core::mem::offset_of!(crate::svc::Svc, thrown) as i32;
            let (res, flag, ch) = (
                Rm::M(enc::RSP, 32),
                Rm::M(enc::RSP, 40),
                Rm::M(enc::RSP, 48),
            );
            let done = e.label();
            e.store(res, enc::RAX, 8);
            e.mov_ri(enc::RCX, c as i64);
            e.load(enc::RDX, Rm::M(enc::RCX, set), 8, true);
            e.store(flag, enc::RDX, 8);
            e.load(enc::RDX, Rm::M(enc::RCX, off), 8, true);
            e.store(ch, enc::RDX, 8);
            e.byte(&[0x31, 0xC0]); // XOR EAX,EAX
            e.store(Rm::M(enc::RCX, set), enc::RAX, 8);
            // svc::done(_, ctx) gives the lock up that the service took.
            e.mov(enc::RDX, enc::RCX);
            e.mov_ri(enc::RCX, 0);
            e.mov_ri(enc::RAX, crate::svc::done as *const () as usize as i64);
            e.call_rm(Rm::R(enc::RAX));
            e.load(enc::RAX, res, 8, true);
            e.load(enc::RDX, flag, 8, true);
            e.test(enc::RDX, enc::RDX);
            e.jcc(enc::CC_E, To::Label(done));
            e.load(enc::RDX, ch, 8, true);
            e.byte(&[0x31, 0xC0]); // XOR EAX,EAX
            e.push(enc::RAX); // no_log
            e.push(enc::RDX); // ch
            e.call_rm(Rm::Rip(To::Abs(self.throw_cell)));
            e.place(done);
        }
        e.lea(enc::RSP, Rm::M(enc::RBP, -16));
        e.pop(enc::R11);
        e.pop(enc::R10);
        e.pop(enc::RBP);
        e.ret(pop);
        self.place(&mut e)
    }

    /// `PUSH name; CALL Trap; JMP abort`: what an unbound function runs.
    fn trap(&mut self, name: &[u8]) -> Result<u64, &'static str> {
        if self.trap_thunk == 0 {
            self.trap_thunk = self.thunk(self.host.trap, 8, None)?;
        }
        let trap = self.trap_thunk;
        let mut e = Enc::new();
        let l = e.label();
        e.lea(enc::RAX, Rm::Rip(To::Label(l)));
        e.push(enc::RAX);
        e.call(To::Abs(trap));
        match self.host.abort {
            0 => e.byte(&[0xCC]), // the trap threw
            a => e.jmp(To::Abs(a)),
        }
        e.place(l);
        e.byte(name);
        e.byte(&[0]);
        let a = self.place(&mut e)?;
        self.traps.insert(a);
        Ok(a)
    }

    pub fn call(&mut self, addr: u64) -> Result<i64, &'static str> {
        let call = self.host.call;
        match call(addr) {
            Some(v) => Ok(v),
            None => {
                // An ended program leaves its try frames behind.
                if let Some(e) = self.except.filter(|e| e.top != 0) {
                    self.write(e.top, &[0; 8]);
                }
                Err(ENDED)
            }
        }
    }

    /// `SysTry`, `SysUntry` and `throw` (Kernel/KExcept.HC:1-113), written as code
    /// because they move RSP and RBP. A try frame is (catch, untry, RSP after the
    /// call to `SysTry`, RBP, then the registers register variables use); frames are a
    /// stack in the heap. `throw` restores the registers before it runs a catch block,
    /// as `_TEST_EXCEPT` does. `ch` and `catch` are the offsets of `CTask.except_ch`
    /// and `CTask.catch_except`.
    pub fn except(&mut self, ch: i32, catch: i32) -> Result<Except, &'static str> {
        if let Some(e) = self.except {
            return Ok(e);
        }
        if let Some([sys_try, sys_untry, throw]) = self.host.except {
            let x = Except {
                sys_try,
                sys_untry,
                throw,
                top: 0,
            };
            self.except = Some(x);
            self.write(self.throw_cell, &throw.to_le_bytes());
            return Ok(x);
        }
        const FRAMES: usize = 4096;
        const SAVED: [u8; 8] = [
            enc::RSI,
            enc::RDI,
            enc::R10,
            enc::R11,
            enc::R12,
            enc::R13,
            enc::R14,
            enc::R15,
        ];
        let top = self.alloc(8).ok_or("Out of code heap ")?;
        let frames = self.alloc(FRAMES * 128).ok_or("Out of code heap ")?;
        let uncaught = self.trap(b"throw: uncaught exception")?;
        let full = self.trap(b"SysTry: more than 4096 try levels")?;
        let (rax, rcx, rsp, rbp) = (enc::RAX, enc::RCX, enc::RSP, enc::RBP);
        let mut e = Enc::new();
        // SysTry(catch,untry)
        e.load(rax, Rm::Rip(To::Abs(top)), 8, true);
        e.mov_ri(rcx, FRAMES as i64);
        e.alu(7, Rm::R(rax), rcx);
        e.jcc(enc::CC_AE, To::Abs(full));
        e.shift_i(4, Rm::R(rax), 7);
        e.lea(rcx, Rm::Rip(To::Abs(frames)));
        e.alu(0, Rm::R(rax), rcx);
        for (i, from) in [Rm::M(rsp, 8), Rm::M(rsp, 16)].into_iter().enumerate() {
            e.load(rcx, from, 8, true);
            e.store(Rm::M(rax, i as i32 * 8), rcx, 8);
        }
        e.lea(rcx, Rm::M(rsp, 24));
        e.store(Rm::M(rax, 16), rcx, 8);
        e.store(Rm::M(rax, 24), rbp, 8);
        for (i, &r) in SAVED.iter().enumerate() {
            e.store(Rm::M(rax, 32 + 8 * i as i32), r, 8);
        }
        e.op(&[], true, false, &[0xFF], 0, Rm::Rip(To::Abs(top)), &[]); // INC
        e.ret(16);
        let sys_untry = e.buf.len();
        e.op(&[], true, false, &[0xFF], 1, Rm::Rip(To::Abs(top)), &[]); // DEC
        e.ret(0);
        // throw(ch,no_log): runs the catch blocks newest first, each as a subroutine
        // on the frame's RBP, until one sets Fs->catch_except.
        let throw = e.buf.len();
        let (top_l, next) = (e.label(), e.label());
        e.load(rax, Rm::Rip(To::Abs(self.host.fs)), 8, true);
        e.load(rcx, Rm::M(rsp, 8), 8, true);
        e.store(Rm::M(rax, ch), rcx, 8);
        e.op(&[], false, false, &[0xC6], 0, Rm::M(rax, catch), &[0]); // MOV BYTE ...,0
        e.place(top_l);
        e.load(rcx, Rm::Rip(To::Abs(top)), 8, true);
        e.test(rcx, rcx);
        e.jcc(enc::CC_E, To::Abs(uncaught));
        e.alu_i(5, Rm::R(rcx), 1);
        e.shift_i(4, Rm::R(rcx), 7);
        e.lea(rax, Rm::Rip(To::Abs(frames)));
        e.alu(0, Rm::R(rax), rcx);
        e.push(rax);
        e.load(rbp, Rm::M(rax, 24), 8, true);
        for (i, &r) in SAVED.iter().enumerate() {
            e.load(r, Rm::M(rax, 32 + 8 * i as i32), 8, true);
        }
        e.call_rm(Rm::M(rax, 0));
        e.pop(rax);
        e.load(rcx, Rm::Rip(To::Abs(self.host.fs)), 8, true);
        e.op(&[], false, false, &[0x80], 7, Rm::M(rcx, catch), &[0]); // CMP BYTE ...,0
        e.jcc(enc::CC_E, To::Label(next));
        e.load(rsp, Rm::M(rax, 16), 8, true);
        e.jmp_rm(Rm::M(rax, 8));
        e.place(next);
        e.op(&[], true, false, &[0xFF], 1, Rm::Rip(To::Abs(top)), &[]); // DEC
        e.jmp(To::Label(top_l));
        let base = self.place(&mut e)?;
        let x = Except {
            sys_try: base,
            sys_untry: base + sys_untry as u64,
            throw: base + throw as u64,
            top,
        };
        self.except = Some(x);
        self.write(self.throw_cell, &x.throw.to_le_bytes());
        Ok(x)
    }
}

#[derive(Clone, Copy)]
pub struct Except {
    pub sys_try: u64,
    pub sys_untry: u64,
    pub throw: u64,
    top: u64,
}

impl Prs<'_> {
    /// Compiles and runs top-level statements that have just been parsed.
    pub(crate) fn exec(&mut self, stmts: &[Stmt]) -> R<()> {
        let Some(mut b) = self.back.clone() else {
            return Ok(());
        };
        if let Some(v) = Gen::top(self, &mut b, stmts)? {
            self.res = v;
        }
        Ok(())
    }

    /// The value of an expression the parser needs, found by running it.
    pub(crate) fn run_expr(&mut self, e: &crate::ast::Expr) -> Option<R<crate::exp::Val>> {
        let mut b = self.back.clone()?;
        Some(Gen::eval(self, &mut b, e))
    }

    /// `LexExpression2Bin` (PrsExp.HC:1117): the expression at the current token, compiled
    /// and not run; see `Gen::bin`. None without a back end.
    pub fn lex_expression_bin(&mut self) -> R<Option<(u64, bool)>> {
        let e = self.expr()?;
        let Some(mut b) = self.back.clone() else {
            return Ok(None);
        };
        Gen::bin(self, &mut b, &e).map(Some)
    }

    /// `#exe{}` with a back end (PrsStmt.HC:805-840): its statements run as they are
    /// parsed, at global scope; the text they pass to `StreamPrint` is read next.
    /// The current token is the `{`.
    pub(crate) fn exe_block(&mut self) -> R<()> {
        let saved = (
            self.fun.take(),
            self.dol.take(),
            core::mem::take(&mut self.brk),
        );
        if let Some(b) = &mut self.back {
            let task = b.host.task.map_or(0, |f| f());
            b.svc.streams.push((task, alloc::vec::Vec::new()));
        }
        let mut r = self.advance();
        while r.is_ok() && self.tok != crate::lex::Tok::Eof && !self.is_op(b'}') {
            let mut v = alloc::vec::Vec::new();
            r = self.stmt(&mut v, true).and_then(|_| self.exec(&v));
        }
        (self.fun, self.dol, self.brk) = saved;
        let text = self.back.as_mut().and_then(|b| {
            let task = b.host.task.map_or(0, |f| f());
            let i = b.svc.streams.iter().rposition(|s| s.0 == task)?;
            Some(b.svc.streams.remove(i).1)
        });
        r?;
        if !self.is_op(b'}') {
            return self.err("Missing '}' at ");
        }
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            self.lex.push(
                alloc::string::String::from(crate::lex::TMP),
                t,
                alloc::vec::Vec::new(),
            );
        }
        self.advance()
    }
}
