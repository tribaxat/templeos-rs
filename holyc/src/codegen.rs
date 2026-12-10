//! Code generator: walks the syntax tree of one function or top-level statement and
//! writes x86-64 into an `Enc` (Track-D-Back-End.md 4.1). Every value is produced in
//! RAX; a binary operator pushes its left operand while the right one is computed.
//! F64 values travel as their bits and pass through XMM0 and XMM1.
use crate::ast::{Expr, Init, Stmt};
use crate::enc::{self, CC_E, CC_NE, Enc, R8, RAX, RBP, RCX, RDX, RSP, Rm, To};
use crate::lex;
use crate::prs::{Prs, R};
use crate::run::Back;
use crate::sym::{self, Dft, FunId, Link, Sym, Syms, Ty};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const RT_F64: u8 = 14;
const RT_PTR: u8 = 10;
const F64_ONE: i64 = 0x3FF0_0000_0000_0000;

/// Where an object is: relative to a register, at an absolute address, or relative
/// to the address the last computation left in RAX.
#[derive(Clone, Copy)]
enum Loc {
    M(u8, i32),
    Abs(u64),
    Rax(i32),
    /// A register variable.
    Reg(u8),
}

/// Registers for register variables, in the order they are handed out; the last two
/// only for values that are not pointers (OptPass3.HC:516-531).
const REG_VARS: [u8; 8] = [
    enc::RSI,
    enc::RDI,
    enc::R10,
    enc::R11,
    enc::R14,
    enc::R15,
    enc::R12,
    enc::R13,
];

/// An addressable object: its type, its array dimensions, and where it is.
#[derive(Clone)]
struct Obj {
    ty: Ty,
    dims: Vec<i64>,
    at: Loc,
}

pub struct Gen<'a, 'p> {
    p: &'a Prs<'p>,
    b: &'a mut Back,
    e: Enc,
    fun: Option<FunId>,
    /// Target of `break`.
    brk: Option<usize>,
    gotos: BTreeMap<Vec<u8>, usize>,
    strs: Vec<(usize, Vec<u8>)>,
    /// Switch tables: their label and the case labels.
    tables: Vec<(usize, Vec<usize>)>,
    /// Enclosing `try` levels, which `return` leaves with `SysUntry`.
    trys: usize,
    /// Register variables of the function: member index to register.
    regs: BTreeMap<usize, u8>,
    ret: usize,
    /// The source line of each `Stmt::Line`, the label at its code and whether it is traced.
    lines: Vec<(u32, usize, bool)>,
    /// Inside `lock{}`: increments and decrements take the `LOCK` prefix (`ICf_LOCK`).
    locked: bool,
}

fn ok<T>(p: &Prs, r: Result<T, &str>) -> R<T> {
    r.map_err(|m| p.error(String::from(m)))
}

fn c(b: u8) -> u16 {
    u16::from(b)
}

fn is_cmp(op: u16) -> bool {
    matches!(
        op,
        lex::TK_EQU_EQU | lex::TK_NOT_EQU | lex::TK_LESS_EQU | lex::TK_GREATER_EQU
    ) || op == c(b'<')
        || op == c(b'>')
}

impl<'a, 'p> Gen<'a, 'p> {
    fn new(p: &'a Prs<'p>, b: &'a mut Back, fun: Option<FunId>) -> Self {
        let mut e = Enc::new();
        let ret = e.label();
        Gen {
            p,
            b,
            e,
            fun,
            brk: None,
            gotos: BTreeMap::new(),
            strs: Vec::new(),
            tables: Vec::new(),
            trys: 0,
            regs: BTreeMap::new(),
            ret,
            lines: Vec::new(),
            locked: false,
        }
    }

    fn s(&self) -> &'a Syms {
        &self.p.syms
    }

    fn err<T>(&self, msg: &str) -> R<T> {
        Err(self.p.error(String::from(msg)))
    }

    /// Top-level statements: definitions take effect at once, other statements are
    /// compiled, called and dropped (`ExeCmdLine`, Kernel/KTask.HC:302-351).
    /// The value is what the code left in RAX, if any code ran. The host is told the
    /// raw type of the last statement, if it was an expression (`LexStmt2Bin`).
    pub fn top(p: &'a Prs<'p>, b: &'a mut Back, stmts: &[Stmt]) -> R<Option<i64>> {
        let mut g = Gen::new(p, b, None);
        let trace = g.b.svc.pass_trace != 0;
        let mut ty = sym::RT_I0;
        for s in stmts {
            ty = match s {
                Stmt::Expr(e) => {
                    let t = g.value(e)?;
                    g.raw(t)
                }
                _ => {
                    g.stmt(s)?;
                    sym::RT_I0
                }
            };
        }
        if g.e.buf.is_empty() || p.just_load {
            return Ok(None);
        }
        g.e.ret(0);
        let code = g.e.buf.len();
        let addr = g.place()?;
        g.trace(
            addr,
            if trace {
                alloc::vec![(0, code)]
            } else {
                Vec::new()
            },
        )?;
        let v = ok(g.p, g.b.call(addr))?;
        if let Some(answer) = g.b.host.answer {
            answer(v, ty);
        }
        Ok(Some(v))
    }

    /// Compiles and runs one expression at global scope (`LexExpression`,
    /// PrsExp.HC:1168): its value, as bits for an F64.
    pub fn eval(p: &'a Prs<'p>, b: &'a mut Back, e: &Expr) -> R<crate::exp::Val> {
        let mut g = Gen::new(p, b, None);
        let t = g.value(e)?;
        g.e.ret(0);
        let v = g.run()?;
        Ok(if g.is_f(t) {
            crate::exp::Val::F(f64::from_bits(v as u64))
        } else {
            crate::exp::Val::I(v)
        })
    }

    /// Compiles an expression into a block of the task's code heap that returns its value
    /// (`LexExpression2Bin`, PrsExp.HC:1117): the block's address, and whether the value is
    /// an F64. The caller runs it with `Call` and frees it.
    pub fn bin(p: &'a Prs<'p>, b: &'a mut Back, e: &Expr) -> R<(u64, bool)> {
        let mut g = Gen::new(p, b, None);
        let t = g.value(e)?;
        g.e.ret(0);
        Ok((g.place()?, g.is_f(t)))
    }

    /// Shows a definition to HolyC code, where there is a hash table for it.
    fn publish(&mut self, name: &[u8], sym: &Sym, addr: u64) {
        self.b.publish(&self.p.syms, name, sym, addr);
    }

    fn check_gotos(&self) -> R<()> {
        for (n, &l) in &self.gotos {
            if !self.e.is_placed(l) {
                let n = String::from_utf8_lossy(n).into_owned();
                return Err(self.p.error(format!("Undefined goto label {n} ")));
            }
        }
        Ok(())
    }

    /// The line table of function `f`, placed at `addr` (`CDbgInfo`, OptPass789A.HC:26-35,
    /// :1075-1079, :1145-1149): the first line is the header's, the last the closing
    /// brace's; entry `i` is the first code of line `first+i` or 0, entry 0 the start
    /// and the entry after the last line the end of the code. Addresses are 32-bit, as
    /// the code heap is.
    fn dbg_info(&self, f: FunId, addr: u64) -> (u32, u32, Vec<u32>) {
        let src = &self.s().funs[f].src;
        let at = src.iter().rposition(|&c| c == b',').map_or(0, |i| i + 1);
        let first = core::str::from_utf8(&src[at..])
            .ok()
            .and_then(|t| t.parse::<u32>().ok())
            .unwrap_or(0);
        let last = self.lines.last().map_or(first, |l| l.0).max(first);
        let n = (last - first + 1) as usize;
        let mut body = alloc::vec![0u32; n + 1];
        body[0] = addr as u32;
        for &(l, lb, _) in &self.lines {
            if let (Some(i), Some(pos)) = (l.checked_sub(first), self.e.pos(lb))
                && (i as usize) < n
                && body[i as usize] == 0
            {
                body[i as usize] = (addr + pos as u64) as u32;
            }
        }
        body[n] = (addr + self.e.buf.len() as u64) as u32;
        (first, last, body)
    }

    /// The `PassTrace` listing of code just placed at `addr`, whose traced statements span
    /// `traced` (offsets). As 5.03 does, it names the function and its register variables
    /// (OptPass3.HC:555-600) when a statement is traced. The port has no intermediate code,
    /// so passes 0 to 6 list nothing more, and one final pass, so any of bits 7 to 10, the
    /// passes that list machine code, give one listing under pass 10's header
    /// (PrsLib.HC:229-246, OptPass789A.HC:37-40, :1080-1087). Decision I65.
    fn trace(&mut self, addr: u64, traced: Vec<(usize, usize)>) -> R<()> {
        let svc = &mut self.b.svc;
        let bits = core::mem::replace(&mut svc.saved_pass_trace, svc.pass_trace);
        if traced.is_empty() {
            return Ok(());
        }
        let mut t = Vec::new();
        if let (Some(f), false) = (self.fun, self.regs.is_empty()) {
            let fun = &self.s().funs[f];
            t.extend(b"Fun:");
            t.extend(&fun.name);
            t.push(b'\n');
            // In the order the registers were given out, as OptPass3.HC:563-603 prints.
            let mut regs: Vec<_> = self.regs.iter().collect();
            regs.sort_by_key(|r| REG_VARS.iter().position(|x| x == r.1));
            for (&i, &r) in regs {
                let m = &fun.members[i];
                let name = String::from_utf8_lossy(&m.name[..m.name.len().min(15)]);
                let reg = sym::U64_REGS[usize::from(r & 15)];
                let line = format!("Reg {reg} Var \"{name:<15}\" {:016X}[RBP]\n", m.offset);
                t.extend(line.bytes());
            }
        }
        if bits & 0x780 != 0 {
            t.extend(b"$IV,1$Pass 10:$IV,0$\n$BK,1$$FG,12$$IV,1$This code gets merged together and patched.\n$FG$$IV,0$$BK,0$");
            let tables = crate::uasm::Tables::new(self.s());
            for (start, end) in traced.into_iter().filter(|r| r.0 < r.1) {
                t.extend(b"$FG,4$$HL,1$");
                t.extend(tables.listing(&self.e.buf[start..end], addr + start as u64));
                t.extend(b"$HL,0$$FG$");
            }
        }
        if let Some(ch) = self.b.put(&t) {
            let mut e = self.p.error(crate::run::ENDED.into());
            e.throw = Some(ch);
            return Err(e);
        }
        Ok(())
    }

    /// Places the code written so far, with its strings, in the task's code heap.
    fn place(&mut self) -> R<u64> {
        self.check_gotos()?;
        self.strings();
        self.b.enter(&self.p.syms);
        ok(self.p, self.b.place_in(&mut self.e, true))
    }

    /// Places the code written so far and calls it.
    fn run(&mut self) -> R<i64> {
        let addr = self.place()?;
        ok(self.p, self.b.call(addr))
    }

    /// Switch tables and string constants go after the code (OptPass789A.HC:1101-1106).
    fn strings(&mut self) {
        for (l, t) in core::mem::take(&mut self.tables) {
            self.e.place(l);
            let base = self.e.buf.len();
            for c in t {
                self.e.rel_entry(c, base);
            }
        }
        for (l, s) in core::mem::take(&mut self.strs) {
            self.e.place(l);
            self.e.byte(&s);
            self.e.byte(&[0]);
        }
    }

    // ---- types ----

    fn raw(&self, t: Ty) -> u8 {
        let t = self.s().fwd(t);
        if t.stars > 0 {
            RT_PTR
        } else {
            self.s().classes[t.class].raw.unwrap_or(RT_PTR)
        }
    }

    fn is_f(&self, t: Ty) -> bool {
        self.raw(t) == RT_F64
    }

    fn unsigned(&self, t: Ty) -> bool {
        let r = self.raw(t);
        r & 1 == 1
    }

    fn internal(&self, raw: u8) -> Ty {
        self.s().internal(raw)
    }

    fn i64t(&self) -> Ty {
        self.internal(sym::RT_I64)
    }

    fn f64t(&self) -> Ty {
        self.internal(RT_F64)
    }

    fn ptr(t: Ty) -> Ty {
        Ty {
            class: t.class,
            stars: t.stars + 1,
        }
    }

    /// Size of what a pointer of type `t` points to, after following typed unions.
    fn pointee_size(&self, t: Ty) -> i64 {
        let t = self.s().fwd(t);
        self.s().size(Ty {
            class: t.class,
            stars: t.stars.saturating_sub(1),
        })
    }

    fn deref_ty(&self, t: Ty) -> Option<Ty> {
        let t = self.s().fwd(t);
        (t.stars > 0).then(|| Ty {
            class: t.class,
            stars: t.stars - 1,
        })
    }

    /// Bytes and signedness of a load or store of `t` (BackLib.HC:511-575).
    fn width(&self, t: Ty) -> (i64, bool) {
        match self.raw(t) {
            4 => (1, true),
            5 => (1, false),
            6 => (2, true),
            7 => (2, false),
            8 => (4, true),
            9 => (4, false),
            _ => (8, true),
        }
    }

    /// The value of a constant expression, as the original folds it.
    fn konst(&self, e: &Expr) -> Option<i64> {
        match self.p.eval(e)? {
            crate::exp::Val::I(i) => Some(i),
            crate::exp::Val::F(_) => None,
        }
    }

    // ---- conversions ----

    /// Converts the value in RAX from type `from` to `to` (int and F64 only).
    fn convert(&mut self, from: Ty, to: Ty) {
        match (self.is_f(from), self.is_f(to)) {
            (false, true) => {
                self.e.cvtsi2sd(0, RAX);
                self.e.movq_rx(RAX, 0);
            }
            (true, false) => {
                self.e.movq_xr(0, RAX);
                self.e.cvttsd2si(RAX, 0);
            }
            _ => {}
        }
    }

    fn f64_reg(&mut self, r: u8, t: Ty) {
        if !self.is_f(t) {
            self.e.cvtsi2sd(0, r);
            self.e.movq_rx(r, 0);
        }
    }

    // ---- objects ----

    fn rm(at: Loc) -> Rm {
        match at {
            Loc::M(b, d) => Rm::M(b, d),
            Loc::Abs(a) => Rm::Rip(To::Abs(a)),
            Loc::Rax(d) => Rm::M(RAX, d),
            Loc::Reg(r) => Rm::R(r),
        }
    }

    fn shift(at: Loc, off: i64) -> Loc {
        let off = off as i32;
        match at {
            Loc::M(b, d) => Loc::M(b, d.wrapping_add(off)),
            Loc::Abs(a) => Loc::Abs(a.wrapping_add(off as i64 as u64)),
            Loc::Rax(d) => Loc::Rax(d.wrapping_add(off)),
            Loc::Reg(r) => Loc::Reg(r),
        }
    }

    fn local(&self, name: &[u8]) -> Option<usize> {
        let f = &self.s().funs[self.fun?];
        f.members.iter().rposition(|m| m.name == name)
    }

    /// Whether `name` is a global of the kernel, reached through a cell.
    fn far(&self, name: &[u8]) -> bool {
        matches!(self.s().find(name), Some(Sym::Glbl(g)) if self.b.far.contains_key(g))
    }

    /// The address of an exported assembler label that was placed.
    fn export(&self, name: &[u8]) -> Option<u64> {
        match self.s().find(name) {
            Some(Sym::Export(a)) if *a != 0 => Some(*a),
            _ => None,
        }
    }

    /// An `asm {}` block inside a function: its bytes join the function's code
    /// (`IC_ASM`, PrsStmt.HC:944-948), its labels are labels of the function, and its
    /// fields are patched when the function is placed (CMain.HC:174-300).
    fn asm(&mut self, b: &crate::asm::Blk) -> R<()> {
        let base = self.e.buf.len();
        for (name, pos) in &b.labels {
            let l = self.label(name);
            if self.e.is_placed(l) {
                return self.err("Duplicate goto label at ");
            }
            self.e.place_at(l, base + pos);
        }
        self.e.byte(&b.code);
        for f in &b.abss {
            let off = base as i64;
            let val = match f.reloc {
                enc::Reloc::Sub => f.val.wrapping_sub(off),
                _ => f.val.wrapping_add(off),
            };
            let pos = f.pos + base;
            self.e.asm.push(enc::AsmFix { pos, val, ..*f });
        }
        for (pos, size, rel, name) in &b.gotos {
            let l = self.label(name);
            let reloc = if *rel {
                enc::Reloc::Rel(l)
            } else {
                enc::Reloc::Imm(l)
            };
            self.e.asm.push(enc::AsmFix {
                pos: pos + base,
                size: *size,
                val: 0,
                reloc,
            });
        }
        Ok(())
    }

    fn glbl_addr(&mut self, g: usize) -> R<u64> {
        if let Some(&a) = self.b.glbls.get(&g) {
            return Ok(a);
        }
        // A global used before it was allocated: a kernel global from the headers.
        self.define_glbl(g)?;
        Ok(self.b.glbls.get(&g).copied().unwrap_or(0))
    }

    fn static_addr(&mut self, f: FunId, i: usize) -> R<u64> {
        if let Some(&a) = self.b.statics.get(&(f, i)) {
            return Ok(a);
        }
        let m = &self.s().funs[f].members[i];
        let size = self.s().size(m.ty).wrapping_mul(m.count()).max(8) as usize;
        let a = (self.b.host.alloc)(size, true)
            .ok_or_else(|| self.p.error("Out of code heap ".into()))?;
        self.b.statics.insert((f, i), a);
        Ok(a)
    }

    /// The object `e` names, if it is addressable. Code that computes its address is
    /// emitted; nothing is emitted for a value.
    fn obj(&mut self, e: &Expr) -> R<Option<Obj>> {
        Ok(Some(match e {
            Expr::Var(n) => {
                if let (Some(f), Some(i)) = (self.fun, self.local(n)) {
                    let m = &self.s().funs[f].members[i];
                    if m.is_static {
                        let a = self.static_addr(f, i)?;
                        Obj {
                            ty: m.ty,
                            dims: m.dims.clone(),
                            at: Loc::Abs(a),
                        }
                    } else {
                        let at = match self.regs.get(&i) {
                            Some(&r) => Loc::Reg(r),
                            None => Loc::M(RBP, m.offset as i32),
                        };
                        Obj {
                            ty: m.ty,
                            dims: m.dims.clone(),
                            at,
                        }
                    }
                } else {
                    match self.s().find(n) {
                        Some(Sym::Glbl(g)) => {
                            let g = *g;
                            let a = self.glbl_addr(g)?;
                            let v = &self.s().glbls[g].var;
                            // A kernel global can be out of reach of a RIP-relative operand.
                            let at = match self.b.far.get(&g) {
                                Some(&cell) => {
                                    self.e.load(RAX, Rm::Rip(To::Abs(cell)), 8, true);
                                    Loc::Rax(0)
                                }
                                None => Loc::Abs(a),
                            };
                            Obj {
                                ty: v.ty,
                                dims: v.dims.clone(),
                                at,
                            }
                        }
                        _ => {
                            let n = String::from_utf8_lossy(n);
                            return Err(self.p.error(format!("Undefined identifier {n} at ")));
                        }
                    }
                }
            }
            Expr::Member(base, name, arrow) => {
                let (class, at) = if *arrow {
                    let t = self.value(base)?;
                    let Some(t) = self.deref_ty(t) else {
                        return self.err("Must be address, not value ");
                    };
                    (t, Loc::Rax(0))
                } else {
                    let Some(o) = self.obj(base)? else {
                        return self.err("Must be address, not value ");
                    };
                    if !o.dims.is_empty() {
                        return self.err("Must be address, not value ");
                    }
                    (o.ty, o.at)
                };
                if class.stars > 0 {
                    return self.err("Invalid class at ");
                }
                let Some(m) = self.s().member(class.class, name) else {
                    return self.err("Invalid member at ");
                };
                Obj {
                    ty: m.ty,
                    dims: m.dims.clone(),
                    at: Self::shift(at, m.offset),
                }
            }
            Expr::Index(base, i) => {
                let (elem, dims) = match self.obj(base)? {
                    Some(o) if !o.dims.is_empty() => {
                        self.e.lea(RAX, Self::rm(o.at));
                        (o.ty, o.dims[1..].to_vec())
                    }
                    Some(o) => {
                        self.load(&o);
                        match self.deref_ty(o.ty) {
                            Some(t) => (t, Vec::new()),
                            None => return self.err("Not array or ptr "),
                        }
                    }
                    None => {
                        let t = self.value(base)?;
                        match self.deref_ty(t) {
                            Some(t) => (t, Vec::new()),
                            None => return self.err("Not array or ptr "),
                        }
                    }
                };
                let stride = self
                    .s()
                    .size(elem)
                    .wrapping_mul(dims.iter().fold(1i64, |a, &d| a.wrapping_mul(d)));
                self.e.push(RAX);
                let t = self.value(i)?;
                self.convert(t, self.i64t());
                self.scale(RAX, stride);
                self.e.pop(RCX);
                self.e.alu(0, Rm::R(RAX), RCX);
                Obj {
                    ty: elem,
                    dims,
                    at: Loc::Rax(0),
                }
            }
            Expr::Unary(op, a) if *op == c(b'*') => {
                let t = self.value(a)?;
                let Some(t) = self.deref_ty(t) else {
                    return self.err("Not array or ptr ");
                };
                Obj {
                    ty: t,
                    dims: Vec::new(),
                    at: Loc::Rax(0),
                }
            }
            Expr::Cast(a, ty) if self.addressable(a) => {
                let Some(o) = self.obj(a)? else {
                    return Ok(None);
                };
                if !o.dims.is_empty() {
                    // The address of an array is a value; the cast renames it. As an
                    // array of unknown length of the pointee it loads and indexes the
                    // same way.
                    let Some(t) = self.deref_ty(*ty) else {
                        return self.err("Invalid cast at ");
                    };
                    return Ok(Some(Obj {
                        ty: t,
                        dims: alloc::vec![0],
                        at: o.at,
                    }));
                }
                Obj {
                    ty: *ty,
                    dims: Vec::new(),
                    at: o.at,
                }
            }
            _ => return Ok(None),
        }))
    }

    fn addressable(&self, e: &Expr) -> bool {
        match e {
            // An exported assembler label is a value, its address.
            Expr::Var(n) => self.local(n).is_some() || self.export(n).is_none(),
            Expr::Member(..) | Expr::Index(..) => true,
            Expr::Unary(op, _) => *op == c(b'*'),
            Expr::Cast(a, _) => self.addressable(a),
            _ => false,
        }
    }

    /// Loads an object into RAX. An array gives its address.
    fn load(&mut self, o: &Obj) -> Ty {
        if !o.dims.is_empty() {
            self.e.lea(RAX, Self::rm(o.at));
            return Self::ptr(o.ty);
        }
        let (size, signed) = self.width(o.ty);
        self.e.load(RAX, Self::rm(o.at), size, signed);
        o.ty
    }

    /// Multiplies register `r` by a constant.
    fn scale(&mut self, r: u8, by: i64) {
        if by != 1 {
            match i32::try_from(by) {
                Ok(v) => self
                    .e
                    .op(&[], true, false, &[0x69], r, Rm::R(r), &v.to_le_bytes()),
                Err(_) => {
                    self.e.mov_ri(RDX, by);
                    self.e.imul(r, Rm::R(RDX));
                }
            }
        }
    }

    /// The location to use after the value of an assignment was computed: a computed
    /// address was pushed before it and is popped into R8.
    fn after_value(&mut self, at: Loc) -> Loc {
        match at {
            Loc::Rax(d) => {
                self.e.pop(R8);
                Loc::M(R8, d)
            }
            l => l,
        }
    }

    fn lval(&mut self, e: &Expr) -> R<Obj> {
        match self.obj(e)? {
            Some(o) if o.dims.is_empty() => {
                let t = self.s().fwd(o.ty);
                if t.stars == 0 && self.s().classes[t.class].raw.is_none() {
                    return self.err("Invalid lval at ");
                }
                if let Loc::Rax(_) = o.at {
                    self.e.push(RAX);
                }
                Ok(o)
            }
            _ => self.err("Invalid lval at "),
        }
    }

    fn store(&mut self, at: Loc, t: Ty) {
        let (size, _) = self.width(t);
        self.e.store(Self::rm(at), RAX, size);
    }

    // ---- expressions ----

    /// Emits code that leaves the value of `e` in RAX and returns its class.
    pub fn value(&mut self, e: &Expr) -> R<Ty> {
        match e {
            Expr::Int(i) => {
                self.e.mov_ri(RAX, *i);
                Ok(self.internal(if *i < 0 { 11 } else { sym::RT_I64 }))
            }
            Expr::Float(f) => {
                self.e.mov_ri(RAX, f.to_bits() as i64);
                Ok(self.f64t())
            }
            Expr::Str(s) => {
                let l = self.e.label();
                self.strs.push((l, s.clone()));
                self.e.lea(RAX, Rm::Rip(To::Label(l)));
                Ok(Self::ptr(self.internal(sym::RT_U8)))
            }
            Expr::Dollar => {
                let l = self.e.label();
                self.e.place(l);
                self.e.lea(RAX, Rm::Rip(To::Label(l)));
                Ok(self.i64t())
            }
            // `*` of a class variable, not a pointer, is its address as a value
            // (Apps/ToTheFront/TTFFire.HC:218, checked on the reference machine).
            Expr::Unary(op, a) if *op == c(b'*') && self.is_struct(a) => match self.obj(a)? {
                Some(o) => {
                    self.e.lea(RAX, Self::rm(o.at));
                    Ok(Self::ptr(o.ty))
                }
                None => self.err("Not array or ptr "),
            },
            Expr::Unary(op, _) if *op == c(b'*') => match self.obj(e)? {
                Some(o) => Ok(self.load(&o)),
                None => self.err("Not array or ptr "),
            },
            // An exported assembler label is its address (PrsExp.HC:849-858).
            Expr::Var(n) if self.local(n).is_none() && self.export(n).is_some() => {
                self.e.mov_ri(RAX, self.export(n).unwrap_or(0) as i64);
                Ok(self.i64t()) // RT_PTR is RT_I64
            }
            Expr::Var(_) | Expr::Member(..) | Expr::Index(..) => match self.obj(e)? {
                Some(o) => Ok(self.load(&o)),
                None => self.err("Invalid lval at "),
            },
            Expr::FunAddr(n) => {
                let Some(Sym::Fun(f)) = self.s().find(n) else {
                    return self.err("Invalid lval at ");
                };
                match self.b.funs.get(f) {
                    Some(&a) => self.e.mov_ri(RAX, a as i64),
                    None => {
                        let pop = self.pop(*f);
                        let s = ok(self.p, self.b.slot(*f, n, pop))?;
                        self.e.load(RAX, Rm::Rip(To::Abs(s)), 8, true);
                    }
                }
                Ok(self.i64t())
            }
            Expr::Unary(op, a) => self.unary(*op, a),
            Expr::Post(op, a) => self.inc(a, *op == lex::TK_PLUS_PLUS, true),
            Expr::Bin(op, a, b) => self.binary(*op, a, b),
            Expr::Chain(..) => {
                self.chain(e)?;
                self.e.pop(RAX);
                Ok(self.i64t())
            }
            Expr::Call(f, args) => self.call(*f, args),
            Expr::CallPtr(fp, args) => self.call_ptr(fp, args),
            Expr::Cast(a, ty) => {
                if self.addressable(a) {
                    return match self.obj(e)? {
                        Some(o) => Ok(self.load(&o)),
                        None => self.err("Invalid cast at "),
                    };
                }
                self.value(a)?;
                Ok(*ty)
            }
        }
    }

    fn unary(&mut self, op: u16, a: &Expr) -> R<Ty> {
        match op {
            lex::TK_PLUS_PLUS | lex::TK_MINUS_MINUS => self.inc(a, op == lex::TK_PLUS_PLUS, false),
            // `&` of a value that has no address is the value as a pointer (PrsExp.HC:153).
            _ if op == c(b'&') && !self.addressable(a) => Ok(Self::ptr(self.value(a)?)),
            _ if op == c(b'&') => match self.obj(a)? {
                Some(o) => {
                    self.e.lea(RAX, Self::rm(o.at));
                    Ok(Self::ptr(o.ty))
                }
                None => self.err("Invalid lval at "),
            },
            _ if op == c(b'-') => {
                let t = self.value(a)?;
                if self.is_f(t) {
                    self.e.byte(&[0x48, 0x0F, 0xBA, 0xF8, 0x3F]); // BTC RAX,63
                    return Ok(t);
                }
                self.e.grp3(3, Rm::R(RAX));
                // Unary minus on an unsigned type gives the signed type (OptPass012.HC:190).
                let f = self.s().fwd(t);
                let raw = self.raw(t);
                if f.stars == 0 && self.s().classes[f.class].raw.is_some() && raw & 1 == 1 {
                    return Ok(self.internal(raw - 1));
                }
                Ok(t)
            }
            _ if op == c(b'~') => {
                let t = self.value(a)?;
                self.e.grp3(2, Rm::R(RAX));
                Ok(t)
            }
            _ => {
                // `!`
                let t = self.value(a)?;
                if self.is_f(t) {
                    self.e.byte(&[0x48, 0xD1, 0xE0]); // SHL RAX,1: -0.0 is false too
                }
                self.e.test(RAX, RAX);
                self.e.setcc(CC_E);
                Ok(self.i64t())
            }
        }
    }

    /// `++` and `--`, before or after the value is used.
    fn inc(&mut self, a: &Expr, up: bool, post: bool) -> R<Ty> {
        let o = self.lval(a)?;
        let at = self.after_value(o.at);
        let t = o.ty;
        if self.locked && !matches!(at, Loc::Reg(_)) {
            if self.is_f(t) {
                return self.err("lock{} supports only ++ and -- of integers at ");
            }
            return Ok(self.locked_inc(at, t, up, post));
        }
        self.load(&Obj {
            ty: t,
            dims: Vec::new(),
            at,
        });
        if post {
            self.e.push(RAX);
        }
        if self.is_f(t) {
            self.e.mov_ri(RCX, F64_ONE);
            self.e.movq_xr(0, RAX);
            self.e.movq_xr(1, RCX);
            self.e.sd(if up { 0x58 } else { 0x5C }, 0, Rm::R(1));
            self.e.movq_rx(RAX, 0);
        } else {
            let by = if self.s().fwd(t).stars > 0 {
                self.pointee_size(t)
            } else {
                1
            };
            self.e.alu_i(if up { 0 } else { 5 }, Rm::R(RAX), by as i32);
        }
        self.store(at, t);
        if post {
            self.e.pop(RAX);
        }
        Ok(t)
    }

    /// `lock` on `++` or `--` of memory (BackLib.HC:451, OptPass789A `ICf_LOCK`): one
    /// `LOCK XADD` of the step, which also gives the old value.
    fn locked_inc(&mut self, at: Loc, t: Ty, up: bool, post: bool) -> Ty {
        let by = if self.s().fwd(t).stars > 0 {
            self.pointee_size(t)
        } else {
            1
        };
        let (size, signed) = self.width(t);
        let step = if up { by } else { -by };
        self.e.mov_ri(RCX, step);
        let pre: &[u8] = if size == 2 { &[0xF0, 0x66] } else { &[0xF0] };
        let opc = if size == 1 { 0xC0 } else { 0xC1 }; // XADD r/m,r: RCX gets the old value
        self.e.op(
            pre,
            size == 8,
            size == 1,
            &[0x0F, opc],
            RCX,
            Self::rm(at),
            &[],
        );
        if !post {
            self.e.alu_i(0, Rm::R(RCX), step as i32);
        }
        // The value at the variable's width, as a load of it would give (ICPostIncDec).
        self.e.load(RAX, Rm::R(RCX), size, signed);
        t
    }

    /// `lock` on `+=`, `-=`, `&=`, `|=` and `^=` of integer memory (ICAddSubEctImm and
    /// the like with `ICf_LOCK`): one locked instruction with the right side in RCX; the
    /// value of the expression is read back afterwards, outside the atomic step.
    // shortcut: `lock{}` refuses `*=`, `/=`, `%=` and the shifts, which have no locked
    // instruction; the original's programs lock only `++`, `--` and `+=`.
    fn locked_op(&mut self, op: u16, at: Loc, t: Ty, tb: Ty) -> R<Ty> {
        let n = match op {
            lex::TK_ADD_EQU => 0,
            lex::TK_OR_EQU => 1,
            lex::TK_AND_EQU => 4,
            lex::TK_SUB_EQU => 5,
            lex::TK_XOR_EQU => 6,
            _ => return self.err("lock{} supports ++, --, +=, -=, &=, |= and ^= only at "),
        };
        if self.is_f(t) || self.is_f(tb) || matches!(at, Loc::Reg(_)) {
            return self.err("lock{} works on integer variables in memory only at ");
        }
        if matches!(n, 0 | 5) && self.s().fwd(t).stars > 0 {
            self.scale(RCX, self.pointee_size(t));
        }
        let (size, _) = self.width(t);
        let pre: &[u8] = if size == 2 { &[0xF0, 0x66] } else { &[0xF0] };
        let opc = n * 8 + if size == 1 { 0 } else { 1 }; // OP r/m,r
        self.e
            .op(pre, size == 8, size == 1, &[opc], RCX, Self::rm(at), &[]);
        Ok(self.load(&Obj {
            ty: t,
            dims: Vec::new(),
            at,
        }))
    }

    /// The class of a binary result: the operand with the larger raw type, the right
    /// one on a tie (OptLib.HC:96-180).
    fn join(&self, a: Ty, b: Ty) -> Ty {
        if self.raw(self.s().fwd(a)) > self.raw(self.s().fwd(b)) {
            self.s().fwd(a)
        } else {
            self.s().fwd(b)
        }
    }

    fn binary(&mut self, op: u16, a: &Expr, b: &Expr) -> R<Ty> {
        if op == c(b'=') {
            let o = self.lval(a)?;
            let t = self.value(b)?;
            self.convert(t, o.ty);
            let at = self.after_value(o.at);
            self.store(at, o.ty);
            return Ok(o.ty);
        }
        if (lex::TK_SHL_EQU..=lex::TK_SUB_EQU).contains(&op) || op == lex::TK_MOD_EQU {
            return self.op_assign(op, a, b);
        }
        // A constant on the left is loaded after the right operand, so a call there does not
        // run above a pushed constant: the original's frames are that small, and
        // `CallStkGrow` sizes in the demos depend on it (Demo/StkGrow.HC).
        if let (Expr::Int(_), false) = (a, matches!(b, Expr::Int(_))) {
            let tb = self.value(b)?;
            self.e.mov(RCX, RAX);
            let ta = self.value(a)?;
            return self.arith(op, ta, tb, None);
        }
        let ta = self.value(a)?;
        let tb = self.right(b)?;
        let rhs = self.konst(b).filter(|_| self.konst(a).is_none());
        self.arith(op, ta, tb, rhs)
    }

    /// The right operand into RCX, the left one staying in RAX. A constant or a
    /// variable is loaded straight into RCX; anything else goes through the stack.
    fn right(&mut self, b: &Expr) -> R<Ty> {
        match b {
            Expr::Int(i) => {
                self.e.mov_ri(RCX, *i);
                return Ok(self.internal(if *i < 0 { 11 } else { sym::RT_I64 }));
            }
            // A kernel global is reached through RAX (a cell), which holds the left operand.
            Expr::Var(n) if self.local(n).is_some() || self.export(n).is_none() && !self.far(n) => {
                if let Some(o) = self.obj(b)? {
                    if !o.dims.is_empty() {
                        self.e.lea(RCX, Self::rm(o.at));
                        return Ok(Self::ptr(o.ty));
                    }
                    let (size, signed) = self.width(o.ty);
                    self.e.load(RCX, Self::rm(o.at), size, signed);
                    return Ok(o.ty);
                }
            }
            _ => {}
        }
        self.e.push(RAX);
        let tb = self.value(b)?;
        self.e.mov(RCX, RAX);
        self.e.pop(RAX);
        Ok(tb)
    }

    /// RAX op RCX with operand classes `ta` and `tb`. `rhs` is the right operand when
    /// it is a constant and the left one is not, for the rewrites that change results.
    fn arith(&mut self, op: u16, ta: Ty, tb: Ty, rhs: Option<i64>) -> R<Ty> {
        let i64t = self.i64t();
        match op {
            lex::TK_AND_AND | lex::TK_OR_OR | lex::TK_XOR_XOR => {
                // As a value both operands are evaluated (BackB.HC:30-74).
                self.e.test(RAX, RAX);
                self.e.setcc(CC_NE);
                self.e.mov(RDX, RAX);
                self.e.test(RCX, RCX);
                self.e.setcc(CC_NE);
                let n = match op {
                    lex::TK_AND_AND => 4,
                    lex::TK_OR_OR => 1,
                    _ => 6,
                };
                self.e.alu(n, Rm::R(RAX), RDX);
                return Ok(i64t);
            }
            _ if op == c(b'`') => {
                self.f64_reg(RAX, ta);
                self.f64_reg(RCX, tb);
                self.e.call(To::Abs(self.b.pow));
                return Ok(self.f64t());
            }
            _ => {}
        }
        let f = self.is_f(ta) || self.is_f(tb);
        if is_cmp(op) {
            if f {
                self.f64_reg(RAX, ta);
                self.f64_reg(RCX, tb);
            }
            self.compare(op, ta, tb);
            return Ok(i64t);
        }
        let mut t = self.join(ta, tb);
        if f {
            self.f64_reg(RAX, ta);
            self.f64_reg(RCX, tb);
            if let Some(o) = b"+-*/".iter().position(|&x| op == c(x)) {
                self.e.movq_xr(0, RAX);
                self.e.movq_xr(1, RCX);
                self.e.sd([0x58, 0x5C, 0x59, 0x5E][o], 0, Rm::R(1));
                self.e.movq_rx(RAX, 0);
                return Ok(self.f64t());
            }
            if op == c(b'%') {
                self.e.call(To::Abs(self.b.fmod));
                return Ok(self.f64t());
            }
            // Bit operators and shifts work on the bits.
        }
        let (pa, pb) = (self.s().fwd(ta).stars > 0, self.s().fwd(tb).stars > 0);
        if !f && (op == c(b'+') || op == c(b'-')) {
            // Pointer arithmetic (PrsExp.HC:15-60, OptLib.HC:484-506).
            if pa && !pb {
                self.scale(RCX, self.pointee_size(ta));
                t = self.s().fwd(ta);
            } else if pb && !pa {
                self.scale(RAX, self.pointee_size(tb));
                t = self.s().fwd(tb);
            }
        }
        let uns = self.unsigned(t) && !f;
        match op {
            _ if op == c(b'+') => self.e.alu(0, Rm::R(RAX), RCX),
            _ if op == c(b'-') => {
                self.e.alu(5, Rm::R(RAX), RCX);
                if pa && pb {
                    let size = self.pointee_size(ta);
                    if size != 1 {
                        self.e.mov_ri(RCX, size);
                        self.e.cqo();
                        self.e.grp3(7, Rm::R(RCX));
                    }
                    t = i64t;
                }
            }
            _ if op == c(b'&') => self.e.alu(4, Rm::R(RAX), RCX),
            _ if op == c(b'|') => self.e.alu(1, Rm::R(RAX), RCX),
            _ if op == c(b'^') => self.e.alu(6, Rm::R(RAX), RCX),
            _ if op == c(b'*') => self.e.imul(RAX, Rm::R(RCX)),
            _ if op == c(b'/') || op == c(b'%') => {
                let div = op == c(b'/');
                match rhs.filter(|&k| k > 0 && k & (k - 1) == 0) {
                    // Division by a constant power of two shifts, so it rounds toward
                    // minus infinity; `%` by one is an AND only on unsigned values
                    // (OptPass012.HC:403-457).
                    Some(k) if div => {
                        let n = k.trailing_zeros() as u8;
                        if n > 0 {
                            self.e.shift_i(if uns { 5 } else { 7 }, Rm::R(RAX), n);
                        }
                    }
                    Some(_) if uns => self.mask(),
                    _ => self.divide(uns, div),
                }
            }
            lex::TK_SHL => self.e.shift_cl(4, Rm::R(RAX)),
            lex::TK_SHR => self.e.shift_cl(if uns { 5 } else { 7 }, Rm::R(RAX)),
            _ => return self.err("Invalid operator at "),
        }
        Ok(t)
    }

    /// RAX AND (RCX-1): `%` by the power of two in RCX.
    fn mask(&mut self) {
        self.e.alu_i(5, Rm::R(RCX), 1);
        self.e.alu(4, Rm::R(RAX), RCX);
    }

    fn divide(&mut self, uns: bool, quotient: bool) {
        if uns {
            self.e.byte(&[0x31, 0xD2]); // XOR EDX,EDX
            self.e.grp3(6, Rm::R(RCX));
        } else {
            self.e.cqo();
            self.e.grp3(7, Rm::R(RCX));
        }
        if !quotient {
            self.e.mov(RAX, RDX);
        }
    }

    /// The condition code for comparing RAX with RCX.
    fn cc(&self, op: u16, ta: Ty, tb: Ty) -> (bool, u8) {
        let f = self.is_f(ta) || self.is_f(tb);
        let uns = f || self.unsigned(ta) || self.unsigned(tb);
        let cc = match op {
            lex::TK_EQU_EQU => CC_E,
            lex::TK_NOT_EQU => CC_NE,
            lex::TK_LESS_EQU => {
                if uns {
                    enc::CC_BE
                } else {
                    enc::CC_LE
                }
            }
            lex::TK_GREATER_EQU => {
                if uns {
                    enc::CC_AE
                } else {
                    enc::CC_GE
                }
            }
            _ if op == c(b'<') => {
                if uns {
                    enc::CC_B
                } else {
                    enc::CC_L
                }
            }
            _ => {
                if uns {
                    enc::CC_A
                } else {
                    enc::CC_G
                }
            }
        };
        // `==` and `!=` on F64 compare the bits (OptPass789A.HC:567-572).
        (f && cc != CC_E && cc != CC_NE, cc)
    }

    /// Compares RAX with RCX, leaving 0 or 1 in RAX.
    fn compare(&mut self, op: u16, ta: Ty, tb: Ty) {
        let (sse, cc) = self.cc(op, ta, tb);
        if sse {
            self.e.movq_xr(0, RAX);
            self.e.movq_xr(1, RCX);
            self.e.ucomisd(0, 1);
        } else {
            self.e.alu(7, Rm::R(RAX), RCX);
        }
        self.e.setcc(cc);
    }

    /// A comparison or chain of comparisons in value form: pushes the truth and leaves
    /// the last right operand in RAX; returns its class. The middle operand of `a<b<c`
    /// is evaluated once (PrsExp.HC:225-230).
    fn chain(&mut self, e: &Expr) -> R<Ty> {
        let (op, ta, b) = match e {
            Expr::Chain(op, a, b) => (*op, self.chain(a)?, b),
            Expr::Bin(op, a, b) => {
                self.e.push(RAX); // a placeholder truth
                (*op, self.value(a)?, b)
            }
            _ => return self.err("Missing expression at "),
        };
        self.e.push(RAX);
        let tb = self.value(b)?;
        self.e.mov(RCX, RAX);
        self.e.pop(RAX);
        let f = self.is_f(ta) || self.is_f(tb);
        if f {
            self.f64_reg(RAX, ta);
            self.f64_reg(RCX, tb);
        }
        self.compare(op, ta, tb);
        if let Expr::Chain(..) = e {
            self.e.pop(RDX);
            self.e.alu(4, Rm::R(RAX), RDX);
        } else {
            self.e.pop(RDX);
        }
        self.e.push(RAX);
        self.e.mov(RAX, RCX);
        Ok(if f { self.f64t() } else { tb })
    }

    fn op_assign(&mut self, op: u16, a: &Expr, b: &Expr) -> R<Ty> {
        let o = self.lval(a)?;
        let tb = self.value(b)?;
        let rhs = self.konst(b);
        self.e.mov(RCX, RAX);
        let at = self.after_value(o.at);
        if self.locked {
            return self.locked_op(op, at, o.ty, tb);
        }
        let t = self.load(&Obj {
            ty: o.ty,
            dims: Vec::new(),
            at,
        });
        let base = match op {
            lex::TK_SHL_EQU => lex::TK_SHL,
            lex::TK_SHR_EQU => lex::TK_SHR,
            lex::TK_MUL_EQU => c(b'*'),
            lex::TK_DIV_EQU => c(b'/'),
            lex::TK_AND_EQU => c(b'&'),
            lex::TK_OR_EQU => c(b'|'),
            lex::TK_XOR_EQU => c(b'^'),
            lex::TK_ADD_EQU => c(b'+'),
            lex::TK_SUB_EQU => c(b'-'),
            _ => c(b'%'),
        };
        let (ft, fb) = (self.is_f(t), self.is_f(tb));
        let bits = matches!(
            op,
            lex::TK_SHL_EQU | lex::TK_SHR_EQU | lex::TK_AND_EQU | lex::TK_OR_EQU | lex::TK_XOR_EQU
        );
        if bits || (!ft && !fb) {
            // Bit operators take the right side as an integer and work on the bits of
            // an F64 target (OptPass012.HC:888-895).
            if fb {
                self.e.movq_xr(0, RCX);
                self.e.cvttsd2si(RCX, 0);
            }
            let i = self.i64t();
            let (ta, tb) = (if ft { i } else { t }, if fb { i } else { tb });
            match (op, rhs.filter(|&k| k > 0 && k & (k - 1) == 0)) {
                // `%=` by a constant power of two is an AND, also on signed values
                // (OptPass012.HC:847-853); `/=` shifts (839-845).
                (lex::TK_MOD_EQU, Some(_)) => self.mask(),
                (lex::TK_DIV_EQU, Some(k)) => {
                    let n = k.trailing_zeros() as u8;
                    if n > 0 {
                        self.e
                            .shift_i(if self.unsigned(t) { 5 } else { 7 }, Rm::R(RAX), n);
                    }
                }
                (lex::TK_ADD_EQU | lex::TK_SUB_EQU, _) if self.s().fwd(t).stars > 0 => {
                    self.scale(RCX, self.pointee_size(t));
                    self.e
                        .alu(if op == lex::TK_ADD_EQU { 0 } else { 5 }, Rm::R(RAX), RCX);
                }
                _ => {
                    self.arith(base, ta, tb, None)?;
                }
            }
        } else {
            // One side is F64: the operation is done in F64 and converted back.
            self.f64_reg(RAX, t);
            self.f64_reg(RCX, tb);
            let f = self.f64t();
            self.arith(base, f, f, None)?;
            if !ft {
                self.convert(f, t);
            }
        }
        self.store(at, t);
        Ok(t)
    }

    // ---- calls ----

    /// The type of `e` without emitting code for it.
    fn ty_of(&mut self, e: &Expr) -> R<Ty> {
        let enc = core::mem::take(&mut self.e);
        let strs = core::mem::take(&mut self.strs);
        let r = self.value(e);
        self.e = enc;
        self.strs = strs;
        r
    }

    /// The value of default argument `i` of function `f`, computed once
    /// (PrsVar.HC:629-656).
    fn dft(&mut self, f: FunId, i: usize, last: Option<Ty>) -> R<()> {
        let m = &self.s().funs[f].members[i];
        match &m.dft {
            Some(Dft::LastClass) => {
                // The class name of the previous argument (PrsExp.HC:458-466).
                // The base class, after typed unions: `I64 *` gives "I64i".
                let name = match last {
                    Some(t) => {
                        let t = self.s().fwd(Ty { stars: 0, ..t });
                        self.s().classes[t.class].name.clone()
                    }
                    None => Vec::new(),
                };
                self.value(&Expr::Str(name))?;
            }
            Some(Dft::Expr(_)) => {
                let v = self.dft_value(f, i)?;
                self.e.mov_ri(RAX, v);
            }
            None => return self.err("Missing argument at "),
        }
        Ok(())
    }

    /// Computes default argument `i` of `f` by compiling and running it, once.
    fn dft_value(&mut self, f: FunId, i: usize) -> R<i64> {
        if let Some(&v) = self.b.dfts.get(&(f, i)) {
            return Ok(v);
        }
        let m = &self.s().funs[f].members[i];
        let Some(Dft::Expr(e)) = &m.dft else {
            return Ok(0);
        };
        let mut g = Gen::new(self.p, self.b, None);
        let t = g.value(e)?;
        g.convert(t, m.ty);
        g.e.ret(0);
        let v = g.run()?;
        self.b.dfts.insert((f, i), v);
        Ok(v)
    }

    /// Pushes the arguments of a call to `f` right to left, extra arguments of a
    /// variadic function first, then their count (PrsExp.HC:438-554). Returns how many
    /// 8-byte slots were pushed.
    fn args(&mut self, f: FunId, args: &[Option<Expr>]) -> R<usize> {
        let fun = &self.s().funs[f];
        let n = fun.arg_cnt;
        let mut pushed = 0;
        if fun.varargs {
            let extra = args.get(n..).unwrap_or(&[]);
            for a in extra.iter().rev() {
                match a {
                    Some(a) => {
                        self.value(a)?;
                    }
                    None => self.e.mov_ri(RAX, 0),
                }
                self.e.push(RAX);
            }
            self.e.mov_ri(RAX, extra.len() as i64);
            self.e.push(RAX);
            pushed += extra.len() + 1;
        } else if args.len() > n {
            return self.err("Too many args at ");
        }
        // The class of each argument, for `lastclass`.
        let mut last = alloc::vec![None; n + 1];
        if fun.members[..n]
            .iter()
            .any(|m| m.dft == Some(Dft::LastClass))
        {
            for i in 0..n {
                last[i + 1] = match args.get(i) {
                    Some(Some(a)) => Some(self.ty_of(a)?),
                    _ => last[i],
                };
            }
        }
        for i in (0..n).rev() {
            let m = &self.s().funs[f].members[i];
            match args.get(i) {
                Some(Some(a)) => {
                    let t = self.value(a)?;
                    if m.dims.is_empty() {
                        self.convert(t, m.ty);
                    }
                }
                _ => self.dft(f, i, last[i])?,
            }
            self.e.push(RAX);
            pushed += 1;
        }
        Ok(pushed)
    }

    /// Whether the callee removes the arguments, so the caller does not (`Ff_RET1` or
    /// `Ff_ARGPOP` without `Ff_NOARGPOP`, PrsExp.HC:572-583). An `argpop` variadic
    /// function such as `CallStkGrow` removes them itself (decision I35).
    fn callee_pops(&self, f: FunId) -> bool {
        let fun = &self.s().funs[f];
        ((!fun.varargs && fun.arg_cnt > 0) || fun.flags & sym::FSF_ARGPOP != 0)
            && fun.flags & sym::FSF_NOARGPOP == 0
    }

    /// Bytes a function's `RET` removes: its members, which for `...` include `argc` and
    /// `argv` (`arg_cnt<<3`, OptPass789A.HC:409-416, PrsStmt.HC:115).
    fn pop(&self, f: FunId) -> u16 {
        let fun = &self.s().funs[f];
        if self.callee_pops(f) {
            ((fun.arg_cnt + if fun.varargs { 2 } else { 0 }) * 8) as u16
        } else {
            0
        }
    }

    fn call(&mut self, f: FunId, args: &[Option<Expr>]) -> R<Ty> {
        let fun = &self.s().funs[f];
        if let Link::Intern(ic) = fun.link {
            return self.intern(ic, f, args);
        }
        let ret = fun.ret;
        let pushed = self.args(f, args)?;
        match self.b.funs.get(&f) {
            Some(&a) => self.e.call(To::Abs(a)),
            None => {
                let name = self.s().funs[f].name.clone();
                let pop = self.pop(f);
                let s = ok(self.p, self.b.slot(f, &name, pop))?;
                self.e.call_rm(Rm::Rip(To::Abs(s)));
            }
        }
        if !self.callee_pops(f) && pushed > 0 {
            self.e.alu_i(0, Rm::R(RSP), (pushed * 8) as i32);
        }
        Ok(ret)
    }

    /// The signature of a function pointer expression.
    fn sig(&self, e: &Expr) -> Option<FunId> {
        match e {
            Expr::Var(n) => match (self.fun, self.local(n)) {
                (Some(f), Some(i)) => self.s().funs[f].members[i].fun,
                _ => match self.s().find(n) {
                    Some(Sym::Glbl(g)) => self.s().glbls[*g].var.fun,
                    _ => None,
                },
            },
            Expr::Member(..) | Expr::Index(..) => None,
            _ => None,
        }
        .or_else(|| match e {
            Expr::Member(b, name, arrow) => {
                // The class of the base, typed without code.
                let class = self.static_ty(b)?;
                let class = if *arrow {
                    Ty {
                        class: class.class,
                        stars: class.stars.checked_sub(1)?,
                    }
                } else {
                    class
                };
                self.s().member(class.class, name)?.fun
            }
            Expr::Index(b, _) => self.sig(b),
            _ => None,
        })
    }

    /// Whether `e` is a variable or member of a class type that is not a pointer.
    fn is_struct(&self, e: &Expr) -> bool {
        self.static_ty(e).is_some_and(|t| {
            let t = self.s().fwd(t);
            t.stars == 0 && self.s().classes[t.class].raw.is_none()
        })
    }

    /// The declared type of a variable or member chain, for signatures.
    fn static_ty(&self, e: &Expr) -> Option<Ty> {
        match e {
            Expr::Var(n) => match (self.fun, self.local(n)) {
                (Some(f), Some(i)) => Some(self.s().funs[f].members[i].ty),
                _ => match self.s().find(n) {
                    Some(Sym::Glbl(g)) => Some(self.s().glbls[*g].var.ty),
                    _ => None,
                },
            },
            Expr::Member(b, name, arrow) => {
                let t = self.static_ty(b)?;
                let t = if *arrow {
                    Ty {
                        class: t.class,
                        stars: t.stars.checked_sub(1)?,
                    }
                } else {
                    t
                };
                Some(self.s().member(t.class, name)?.ty)
            }
            Expr::Index(b, _) => {
                let t = self.static_ty(b)?;
                Some(t)
            }
            Expr::Unary(op, a) if *op == c(b'*') => {
                let t = self.static_ty(a)?;
                Some(Ty {
                    class: t.class,
                    stars: t.stars.checked_sub(1)?,
                })
            }
            _ => None,
        }
    }

    fn call_ptr(&mut self, mut fp: &Expr, args: &[Option<Expr>]) -> R<Ty> {
        // `(*fp)(x)` calls what `fp` points to, as `fp(x)` does.
        while let Expr::Unary(op, a) = fp
            && *op == c(b'*')
            && self.sig(a).is_some()
        {
            fp = a;
        }
        let Some(f) = self.sig(fp) else {
            return self.err("Not a function pointer at ");
        };
        self.value(fp)?;
        self.e.push(RAX);
        let pushed = self.args(f, args)?;
        self.e.call_rm(Rm::M(RSP, (pushed * 8) as i32));
        let pop = if self.callee_pops(f) { 1 } else { pushed + 1 };
        self.e.alu_i(0, Rm::R(RSP), (pop * 8) as i32);
        Ok(self.s().funs[f].ret)
    }

    /// `_intern` functions: inline code instead of a call (Kernel/KernelB.HH).
    fn intern(&mut self, ic: i64, f: FunId, args: &[Option<Expr>]) -> R<Ty> {
        let ret = self.s().funs[f].ret;
        let n = self.s().funs[f].arg_cnt;
        if n > 2 {
            return self.err("Intern with more than two args ");
        }
        // Arguments right to left, as for a call; the first one ends in RAX and the
        // second in RCX.
        for i in (0..n).rev() {
            match args.get(i) {
                Some(Some(a)) => {
                    let t = self.value(a)?;
                    let m = &self.s().funs[f].members[i];
                    self.convert(t, m.ty);
                }
                _ => self.dft(f, i, None)?,
            }
            if i > 0 {
                self.e.push(RAX);
            }
        }
        if n == 2 {
            self.e.pop(RCX);
        }
        match ic {
            0x15 => {
                // Fs: `MOV RAX,FS:[0]` (OptPass789A.HC:421-428); on the host a pointer
                // from a fixed cell (Track-D 4.7).
                match self.b.host.fs {
                    0 => self.e.byte(&[0x64, 0x48, 0x8B, 0x04, 0x25, 0, 0, 0, 0]),
                    fs => self.e.load(RAX, Rm::Rip(To::Abs(fs)), 8, true),
                }
            }
            // Gs: `MOV RAX,GS:[0]`, the current CCPU (OptPass789A.HC:425).
            0x17 => self.e.byte(&[0x65, 0x48, 0x8B, 0x04, 0x25, 0, 0, 0, 0]),
            0x1B => {
                // ToI64
                self.e.movq_xr(0, RAX);
                self.e.cvttsd2si(RAX, 0);
            }
            0x1C => {
                // ToF64
                self.e.cvtsi2sd(0, RAX);
                self.e.movq_rx(RAX, 0);
            }
            0x1D => {
                // ToBool
                self.e.test(RAX, RAX);
                self.e.setcc(CC_NE);
            }
            0x7E | 0x7F => {
                // Bsf, Bsr: -1 if no bit is set
                self.e.mov_ri(RCX, -1);
                self.e.op(
                    &[],
                    true,
                    false,
                    &[0x0F, if ic == 0x7E { 0xBC } else { 0xBD }],
                    RAX,
                    Rm::R(RAX),
                    &[],
                );
                self.e
                    .op(&[], true, false, &[0x0F, 0x44], RAX, Rm::R(RCX), &[]); // CMOVZ
            }
            0x77..=0x7D => {
                // Bt, Bts, Btr, Btc and the locked forms: bit RCX of the field at RAX
                let (lock, n) = match ic {
                    0x77 => (false, 4),
                    0x78 => (false, 5),
                    0x79 => (false, 6),
                    0x7A => (false, 7),
                    0x7B => (true, 5),
                    0x7C => (true, 6),
                    _ => (true, 7),
                };
                let pre: &[u8] = if lock { &[0xF0] } else { &[] };
                self.e.op(
                    pre,
                    true,
                    false,
                    &[0x0F, 0xA3 | (n - 4) << 3],
                    RCX,
                    Rm::M(RAX, 0),
                    &[],
                );
                self.e.setcc(enc::CC_B);
            }
            0x1E => {
                // ToUpper
                let skip = self.e.label();
                self.e.op(
                    &[],
                    true,
                    false,
                    &[0x8D],
                    RCX,
                    Rm::M(RAX, -(b'a' as i32)),
                    &[],
                );
                self.e.alu_i(7, Rm::R(RCX), 25);
                self.e.jcc(enc::CC_A, To::Label(skip));
                self.e.alu_i(5, Rm::R(RAX), 32);
                self.e.place(skip);
            }
            0x84 => {
                // StrLen
                self.e.mov(RCX, RAX);
                let top = self.e.label();
                self.e.place(top);
                self.e.byte(&[0x80, 0x38, 0x00]); // CMP BYTE [RAX],0
                let end = self.e.label();
                self.e.jcc(CC_E, To::Label(end));
                self.e.alu_i(0, Rm::R(RAX), 1);
                self.e.jmp(To::Label(top));
                self.e.place(end);
                self.e.alu(5, Rm::R(RAX), RCX);
            }
            0xA9 => {
                // AbsI64
                self.e.mov(RCX, RAX);
                self.e.grp3(3, Rm::R(RAX));
                self.e
                    .op(&[], true, false, &[0x0F, 0x4C], RAX, Rm::R(RCX), &[]); // CMOVL
            }
            0xAA => {
                // SignI64
                self.e.mov(RCX, RAX);
                self.e.test(RCX, RCX);
                self.e.setcc(enc::CC_G);
                self.e.shift_i(7, Rm::R(RCX), 63);
                self.e.alu(1, Rm::R(RAX), RCX);
            }
            0xAB..=0xAE => {
                // MinI64, MinU64, MaxI64, MaxU64
                let cc = [0x4F, 0x47, 0x4C, 0x42][(ic - 0xAB) as usize];
                self.e.alu(7, Rm::R(RAX), RCX);
                self.e
                    .op(&[], true, false, &[0x0F, cc], RAX, Rm::R(RCX), &[]);
            }
            0xAF => {
                // ModU64(U64 *q,U64 d): *q/=d, returns the remainder
                self.e.mov(R8, RAX);
                self.e.load(RAX, Rm::M(R8, 0), 8, true);
                self.divide(true, true);
                self.e.store(Rm::M(R8, 0), RAX, 8);
                self.e.mov(RAX, RDX);
            }
            0xB0 | 0xB1 => self.e.imul(RAX, Rm::R(RAX)),
            0xB2 => {
                // Sqr
                self.e.movq_xr(0, RAX);
                self.e.sd(0x59, 0, Rm::R(0));
                self.e.movq_rx(RAX, 0);
            }
            0xB3 => self.e.byte(&[0x48, 0x0F, 0xBA, 0xF0, 0x3F]), // Abs: BTR RAX,63
            0xB4 => {
                self.e.movq_xr(0, RAX);
                self.e.sd(0x51, 0, Rm::R(0));
                self.e.movq_rx(RAX, 0);
            }
            0xB5..=0xB8 => {
                // Sin, Cos, Tan, ATan on the x87 unit
                self.e.push(RAX);
                self.e.byte(&[0xDD, 0x04, 0x24]); // FLD QWORD [RSP]
                match ic {
                    0xB5 => self.e.byte(&[0xD9, 0xFE]),
                    0xB6 => self.e.byte(&[0xD9, 0xFF]),
                    0xB7 => self.e.byte(&[0xD9, 0xF2, 0xDD, 0xD8]), // FPTAN, FSTP ST0
                    _ => self.e.byte(&[0xD9, 0xE8, 0xD9, 0xF3]),    // FLD1, FPATAN
                }
                self.e.byte(&[0xDD, 0x1C, 0x24]);
                self.e.pop(RAX);
            }
            0x80 => {
                // QueInit(head): both links point at the head
                self.e.store(Rm::M(RAX, 0), RAX, 8);
                self.e.store(Rm::M(RAX, 8), RAX, 8);
            }
            0x81 | 0x82 => {
                // QueIns(entry,pred) after pred; QueInsRev(entry,succ) before succ
                let (fwd, back) = if ic == 0x81 { (0, 8) } else { (8, 0) };
                self.e.load(RDX, Rm::M(RCX, fwd), 8, true);
                self.e.store(Rm::M(RAX, fwd), RDX, 8);
                self.e.store(Rm::M(RAX, back), RCX, 8);
                self.e.store(Rm::M(RCX, fwd), RAX, 8);
                self.e.store(Rm::M(RDX, back), RAX, 8);
            }
            0x83 => {
                // QueRem(entry)
                self.e.load(RCX, Rm::M(RAX, 0), 8, true);
                self.e.load(RDX, Rm::M(RAX, 8), 8, true);
                self.e.store(Rm::M(RDX, 0), RCX, 8);
                self.e.store(Rm::M(RCX, 8), RDX, 8);
            }
            0xA5..=0xA8 => {
                // SwapU8, SwapU16, SwapU32, SwapI64
                let size = [1, 2, 4, 8][(ic - 0xA5) as usize];
                self.e.load(RDX, Rm::M(RAX, 0), size, false);
                self.e.load(R8, Rm::M(RCX, 0), size, false);
                self.e.store(Rm::M(RAX, 0), R8, size);
                self.e.store(Rm::M(RCX, 0), RDX, size);
            }
            0x62 => self.e.push(RAX),
            0x63 => self.e.pop(RAX),
            0x6C => self.e.byte(&[0x9C, 0x58]), // PUSHFQ; POP RAX
            0x6D => self.e.setcc(enc::CC_B),    // Carry: CF as the last operation left it
            0x6E => self.e.byte(&[0x50, 0x9D]), // PUSH RAX; POPFQ
            0x6F | 0x70 => {}                   // GetRAX, SetRAX: the value is in RAX
            0x72 => self.e.mov(RBP, RAX),
            0x74 => self.e.mov(RSP, RAX),
            0x64 => self.e.byte(&[0x0F, 0xAE, 0x38]), // CLFLUSH [RAX]
            0x65 => self.e.byte(&[0x0F, 0x01, 0x38]), // INVLPG [RAX]
            0x66..=0x68 => {
                // InU8, InU16, InU32: emitted as the original does; never run on the host
                self.e.mov(RDX, RAX);
                self.e.byte(&[0x31, 0xC0]);
                self.e.byte(match ic {
                    0x66 => &[0xEC],
                    0x67 => &[0x66, 0xED],
                    _ => &[0xED],
                });
            }
            0x69..=0x6B => {
                // OutU8, OutU16, OutU32
                self.e.mov(RDX, RAX);
                self.e.mov(RAX, RCX);
                self.e.byte(match ic {
                    0x69 => &[0xEE],
                    0x6A => &[0x66, 0xEF],
                    _ => &[0xEF],
                });
            }
            0x71 => self.e.mov(RAX, RBP),
            0x73 => self.e.mov(RAX, RSP),
            0x76 => {
                self.e.byte(&[0x0F, 0x31, 0x48, 0xC1, 0xE2, 0x20]); // RDTSC; SHL RDX,32
                self.e.alu(1, Rm::R(RAX), RDX);
            }
            _ => {
                let name = String::from_utf8_lossy(&self.s().funs[f].name).into_owned();
                return Err(self.p.error(format!("Intern {name} not supported yet ")));
            }
        }
        Ok(ret)
    }

    // ---- statements ----

    /// Jumps to `l` when the truth of `e` is `when`. `&&`, `||` and chained
    /// comparisons short-circuit here (OptLib.HC:230-482).
    fn cond(&mut self, e: &Expr, l: usize, when: bool) -> R<()> {
        match e {
            Expr::Bin(op @ (lex::TK_AND_AND | lex::TK_OR_OR), a, b) => {
                let and = *op == lex::TK_AND_AND;
                if and != when {
                    // Either side decides alone.
                    self.cond(a, l, when)?;
                    self.cond(b, l, when)
                } else {
                    let skip = self.e.label();
                    self.cond(a, skip, !when)?;
                    self.cond(b, l, when)?;
                    self.e.place(skip);
                    Ok(())
                }
            }
            Expr::Unary(op, a) if *op == c(b'!') => self.cond(a, l, !when),
            Expr::Bin(op, ..) | Expr::Chain(op, ..) if is_cmp(*op) => {
                if when {
                    let skip = self.e.label();
                    self.cond_chain(e, skip)?;
                    self.e.jmp(To::Label(l));
                    self.e.place(skip);
                } else {
                    self.cond_chain(e, l)?;
                }
                Ok(())
            }
            _ => {
                let t = self.value(e)?;
                if self.is_f(t) {
                    self.e.byte(&[0x48, 0xD1, 0xE0]); // SHL RAX,1
                }
                self.e.test(RAX, RAX);
                self.e.jcc(if when { CC_NE } else { CC_E }, To::Label(l));
                Ok(())
            }
        }
    }

    /// A comparison or chain as a condition: jumps to `fail` as soon as one comparison
    /// is false, so later operands are not evaluated. Leaves the last right operand in
    /// RAX and returns its class.
    fn cond_chain(&mut self, e: &Expr, fail: usize) -> R<Ty> {
        let (op, ta, b) = match e {
            Expr::Chain(op, a, b) => (*op, self.cond_chain(a, fail)?, b),
            Expr::Bin(op, a, b) => (*op, self.value(a)?, b),
            _ => return self.err("Missing expression at "),
        };
        let tb = self.right(b)?;
        self.branch(op, ta, tb, fail, false);
        self.e.mov(RAX, RCX);
        Ok(if self.is_f(ta) || self.is_f(tb) {
            self.f64t()
        } else {
            tb
        })
    }

    fn branch(&mut self, op: u16, ta: Ty, tb: Ty, l: usize, when: bool) {
        let f = self.is_f(ta) || self.is_f(tb);
        if f {
            self.f64_reg(RAX, ta);
            self.f64_reg(RCX, tb);
        }
        let (sse, cc) = self.cc(op, ta, tb);
        if sse {
            self.e.movq_xr(0, RAX);
            self.e.movq_xr(1, RCX);
            self.e.ucomisd(0, 1);
        } else {
            self.e.alu(7, Rm::R(RAX), RCX);
        }
        self.e.jcc(if when { cc } else { cc ^ 1 }, To::Label(l));
    }

    fn label(&mut self, name: &[u8]) -> usize {
        if let Some(&l) = self.gotos.get(name) {
            return l;
        }
        let l = self.e.label();
        self.gotos.insert(name.to_vec(), l);
        l
    }

    fn body(&mut self, s: &Stmt, brk: usize) -> R<()> {
        let old = self.brk.replace(brk);
        let r = self.stmt(s);
        self.brk = old;
        r
    }

    fn stmt(&mut self, s: &Stmt) -> R<()> {
        match s {
            Stmt::Empty | Stmt::NoWarn(_) => {}
            Stmt::Line(l, trace) => {
                if self.fun.is_some() {
                    let lb = self.e.label();
                    self.e.place(lb);
                    self.lines.push((*l, lb, *trace));
                }
            }
            Stmt::Class(c) => {
                self.class_meta(*c)?;
                self.publish(&self.s().classes[*c].name, &Sym::Class(*c), 0);
            }
            Stmt::Expr(e) => {
                self.value(e)?;
            }
            Stmt::Block(v) => {
                for s in v {
                    self.stmt(s)?;
                }
            }
            Stmt::If(e, a, b) => {
                let (els, end) = (self.e.label(), self.e.label());
                self.cond(e, els, false)?;
                self.stmt(a)?;
                if let Some(b) = b {
                    self.e.jmp(To::Label(end));
                    self.e.place(els);
                    self.stmt(b)?;
                } else {
                    self.e.place(els);
                }
                self.e.place(end);
            }
            Stmt::While(e, body) => {
                let (top, end) = (self.e.label(), self.e.label());
                self.e.place(top);
                self.cond(e, end, false)?;
                self.body(body, end)?;
                self.e.jmp(To::Label(top));
                self.e.place(end);
            }
            Stmt::DoWhile(body, e) => {
                let (top, end) = (self.e.label(), self.e.label());
                self.e.place(top);
                self.body(body, end)?;
                self.cond(e, top, true)?;
                self.e.place(end);
            }
            Stmt::For(init, e, step, body) => {
                let (top, end) = (self.e.label(), self.e.label());
                self.stmt(init)?;
                self.e.place(top);
                self.cond(e, end, false)?;
                self.body(body, end)?;
                self.stmt(step)?;
                self.e.jmp(To::Label(top));
                self.e.place(end);
            }
            Stmt::Break => match self.brk {
                Some(l) => self.e.jmp(To::Label(l)),
                None => return self.err("'break' not allowed\n"),
            },
            Stmt::Goto(n) => {
                let l = self.label(n);
                self.e.jmp(To::Label(l));
            }
            Stmt::Label(n) => {
                let l = self.label(n);
                if self.e.is_placed(l) {
                    return self.err("Duplicate goto label at ");
                }
                self.e.place(l);
            }
            Stmt::Return(e) => {
                let Some(f) = self.fun else {
                    return self.err("Not in fun.  Can't return a val ");
                };
                if let Some(e) = e {
                    let t = self.value(e)?;
                    self.convert(t, self.s().funs[f].ret);
                }
                // PrsStmt.HC:1083-1101: once per enclosing try.
                if self.trys > 0 {
                    self.e.push(RAX);
                    for _ in 0..self.trys {
                        self.call_named(b"SysUntry")?;
                    }
                    self.e.pop(RAX);
                }
                self.e.jmp(To::Label(self.ret));
            }
            Stmt::Lock(body) => {
                let outer = core::mem::replace(&mut self.locked, true);
                let r = self.stmt(body);
                self.locked = outer;
                r?;
            }
            Stmt::Local(i, init) => self.local_init(*i, init.as_ref())?,
            Stmt::Fun(f) => {
                self.define_fun(*f)?;
                if let Some(a) = self.b.fun_addr(*f) {
                    self.publish(&self.s().funs[*f].name, &Sym::Fun(*f), a);
                }
                self.b.dbg.remove(f); // a table nobody published is not kept
            }
            Stmt::Glbl(g) => {
                self.define_glbl(*g)?;
                let gl = &self.s().glbls[*g];
                if let (Link::Normal, Some(&a)) = (&gl.link, self.b.glbls.get(g)) {
                    self.publish(&gl.var.name, &Sym::Glbl(*g), a);
                }
            }
            // At global scope the parser placed the block (`Prs::asm_blk`).
            Stmt::Asm(b) => {
                if self.fun.is_some() {
                    self.asm(b)?;
                }
            }
            Stmt::Switch(nobound, e, body) => self.switch(*nobound, e, body)?,
            Stmt::Try(body, catch) => self.try_catch(body, catch)?,
            Stmt::Case(..) | Stmt::Default | Stmt::Start | Stmt::End => {
                return self.err("case outside switch ");
            }
        }
        Ok(())
    }

    /// Calls a kernel function by name, with its arguments already pushed.
    fn call_named(&mut self, name: &[u8]) -> R<()> {
        let Some(Sym::Fun(f)) = self.s().find(name) else {
            return self.err("Missing header for SysTry() and SysUntry() at ");
        };
        let f = *f;
        match self.b.funs.get(&f) {
            Some(&a) => self.e.call(To::Abs(a)),
            None => {
                let pop = self.pop(f);
                let s = ok(self.p, self.b.slot(f, name, pop))?;
                self.e.call_rm(Rm::Rip(To::Abs(s)));
            }
        }
        Ok(())
    }

    /// `try`, PrsStmt.HC:842-902. The catch block runs as a subroutine of `throw`
    /// and ends with `RET`.
    fn try_catch(&mut self, body: &Stmt, catch: &Stmt) -> R<()> {
        let (lcatch, untry, done) = (self.e.label(), self.e.label(), self.e.label());
        self.e.lea(RAX, Rm::Rip(To::Label(untry)));
        self.e.push(RAX);
        self.e.lea(RAX, Rm::Rip(To::Label(lcatch)));
        self.e.push(RAX);
        self.call_named(b"SysTry")?;
        self.trys += 1;
        self.stmt(body)?;
        self.e.place(untry);
        self.call_named(b"SysUntry")?;
        self.e.jmp(To::Label(done));
        self.e.place(lcatch);
        self.stmt(catch)?;
        self.trys -= 1;
        self.e.ret(0);
        self.e.place(done);
        Ok(())
    }

    /// `switch`, PrsStmt.HC:578-789: the value minus the lowest case indexes a table
    /// of 32-bit offsets. `start:` code is a subroutine that every case entered from
    /// the table calls; falling into a case from above skips it.
    fn switch(&mut self, nobound: bool, e: &Expr, body: &[Stmt]) -> R<()> {
        let (end, dft) = (self.e.label(), self.e.label());
        let mut cases = Vec::new();
        let mut has_dft = false;
        for s in body {
            match s {
                Stmt::Case(a, b) => cases.push((*a, *b, self.e.label())),
                Stmt::Default => has_dft = true,
                _ => {}
            }
        }
        let lo = cases.iter().map(|c| c.0).min().unwrap_or(i64::MAX);
        let hi = cases.iter().map(|c| c.1).max().unwrap_or(i64::MIN);
        let lo = if (1..=16).contains(&lo) { 0 } else { lo };
        let range = hi.wrapping_sub(lo).wrapping_add(1);
        if lo > hi || !(1..=0xFFFF).contains(&range) {
            return self.err("switch range error at ");
        }
        let mut table = alloc::vec![dft; range as usize];
        for &(a, b, l) in &cases {
            for k in a..=b {
                let slot = &mut table[(k - lo) as usize];
                if *slot != dft {
                    return self.err("Duplicate case at ");
                }
                *slot = l;
            }
        }
        let jt = self.e.label();
        self.value(e)?;
        self.e.mov_ri(RCX, lo);
        self.e.alu(5, Rm::R(RAX), RCX);
        if !nobound {
            self.e.mov_ri(RCX, range);
            self.e.alu(7, Rm::R(RAX), RCX);
            self.e.jcc(enc::CC_AE, To::Label(dft));
        }
        self.e.lea(RCX, Rm::Rip(To::Label(jt)));
        self.e.shift_i(4, Rm::R(RAX), 2);
        self.e.alu(0, Rm::R(RAX), RCX);
        self.e.load(RAX, Rm::M(RAX, 0), 4, true);
        self.e.alu(0, Rm::R(RAX), RCX);
        self.e.jmp_rm(Rm::R(RAX));
        // (start label, break label, jump over the start code, start code begins at)
        let mut groups: Vec<(Option<usize>, usize, usize, Option<usize>)> = Vec::new();
        let mut case = cases.iter();
        let old = self.brk;
        for s in body {
            let entry = match s {
                Stmt::Case(..) => case.next().map(|c| c.2),
                Stmt::Default => Some(dft),
                _ => None,
            };
            if matches!(s, Stmt::Case(..) | Stmt::Default | Stmt::Start | Stmt::End) {
                // The start code of the innermost group ends here.
                if let Some(g) = groups.last_mut()
                    && let Some(from) = g.3.take()
                {
                    if self.e.buf.len() == from || matches!(s, Stmt::End) {
                        g.0 = None;
                    } else {
                        self.e.ret(0);
                    }
                    self.e.place(g.2);
                    if let Some(l) = g.0 {
                        self.e.call(To::Label(l));
                    }
                }
            }
            match s {
                Stmt::Start => {
                    let (start, brk, fwd) = (self.e.label(), self.e.label(), self.e.label());
                    self.e.jmp(To::Label(fwd));
                    self.e.place(start);
                    groups.push((Some(start), brk, fwd, Some(self.e.buf.len())));
                }
                Stmt::End => {
                    if let Some(g) = groups.pop() {
                        self.e.place(g.1);
                    }
                }
                Stmt::Case(..) | Stmt::Default => {
                    let Some(entry) = entry else {
                        return self.err("case outside switch ");
                    };
                    if groups.is_empty() {
                        self.e.place(entry);
                    } else {
                        let fwd = self.e.label();
                        self.e.jmp(To::Label(fwd));
                        self.e.place(entry);
                        for l in groups.iter().filter_map(|g| g.0) {
                            self.e.call(To::Label(l));
                        }
                        self.e.place(fwd);
                    }
                }
                _ => {
                    self.brk = Some(groups.last().map_or(end, |g| g.1));
                    let r = self.stmt(s);
                    self.brk = old;
                    r?;
                }
            }
        }
        self.e.place(end);
        if !has_dft {
            self.e.place(dft);
        }
        self.tables.push((jt, table));
        Ok(())
    }

    /// Runs the metadata expressions of a class's members (`dft_val 6/2`); a string
    /// gives its address.
    fn class_meta(&mut self, c: usize) -> R<()> {
        for (i, m) in self.s().classes[c].members.iter().enumerate() {
            for (k, (_, v)) in m.meta.iter().enumerate() {
                let Init::Expr(e) = v else { continue };
                let v = match Gen::eval(self.p, self.b, e)? {
                    crate::exp::Val::I(i) => i,
                    crate::exp::Val::F(f) => f.to_bits() as i64,
                };
                self.b.meta.insert((c, i, k), v);
            }
        }
        Ok(())
    }

    fn local_init(&mut self, i: usize, init: Option<&Init>) -> R<()> {
        let Some(f) = self.fun else {
            return Ok(());
        };
        let m = &self.s().funs[f].members[i];
        if m.is_static {
            let a = self.static_addr(f, i)?;
            if let Some(init) = init {
                let (ty, dims) = (m.ty, m.dims.clone());
                // Run once, when the function is compiled (PrsVar.HC:542-586).
                let mut g = Gen::new(self.p, self.b, Some(f));
                g.init(Loc::Abs(a), ty, &dims, init)?;
                g.e.ret(0);
                g.run()?;
            }
            return Ok(());
        }
        if let Some(init) = init {
            let (ty, dims) = (m.ty, m.dims.clone());
            let at = match self.regs.get(&i) {
                Some(&r) => Loc::Reg(r),
                None => Loc::M(RBP, m.offset as i32),
            };
            self.init(at, ty, &dims, init)?;
        }
        Ok(())
    }

    /// Stores an initialiser into the object of type `ty` and dimensions `dims` at `at`.
    fn init(&mut self, at: Loc, ty: Ty, dims: &[i64], init: &Init) -> R<()> {
        match (dims.split_first(), init) {
            (Some((&n, rest)), Init::Expr(Expr::Str(s))) => {
                // A string into a byte array: the bytes and the terminating zero, cut to
                // the first count `n` as PrsVarInit2 copies them (PrsVar.HC:148). 5.03 also
                // copies `n` bytes into a zero-sized `[n][0]`; here nothing is written.
                let n = if rest.contains(&0) { 0 } else { n };
                let n = usize::try_from(n).unwrap_or(0);
                for (k, &byte) in s.iter().chain(&[0]).take(n).enumerate() {
                    self.e.mov_ri(RAX, byte.into());
                    self.e.store(Self::rm(Self::shift(at, k as i64)), RAX, 1);
                }
            }
            (Some((_, rest)), Init::List(v)) => {
                let stride = self
                    .s()
                    .size(ty)
                    .wrapping_mul(rest.iter().fold(1i64, |a, &d| a.wrapping_mul(d)));
                for (k, x) in v.iter().enumerate() {
                    self.init(Self::shift(at, stride.wrapping_mul(k as i64)), ty, rest, x)?;
                }
            }
            (None, Init::List(v)) => {
                let t = self.s().fwd(ty);
                let members: Vec<_> = self.s().classes[t.class]
                    .members
                    .iter()
                    .map(|m| (m.offset, m.ty, m.dims.clone()))
                    .collect();
                for ((off, mt, md), x) in members.into_iter().zip(v) {
                    self.init(Self::shift(at, off), mt, &md, x)?;
                }
            }
            (_, Init::Expr(e)) => {
                if let Loc::Rax(_) = at {
                    return self.err("Invalid initialiser at ");
                }
                let t = self.value(e)?;
                self.convert(t, ty);
                self.store(at, ty);
            }
        }
        Ok(())
    }

    /// Allocates a global variable and runs its initialiser at once
    /// (PrsStmt.HC:370-385).
    fn define_glbl(&mut self, g: usize) -> R<()> {
        let gl = &self.s().glbls[g];
        let a = match &gl.link {
            Link::Normal => None,
            // A kernel in Rust exports its globals by their HolyC names, not by the
            // assembler labels of `_extern` (KernelB.HH:52).
            Link::UExtern(n) | Link::UImport(n) => self
                .export(n)
                .or_else(|| (self.b.host.data)(n))
                .or_else(|| (self.b.host.data)(&gl.var.name)),
            _ => (self.b.host.data)(&gl.var.name),
        };
        let a = match a {
            Some(a) => {
                let cell = self.b.alloc(8);
                let cell = cell.ok_or_else(|| self.p.error("Out of code heap ".into()))?;
                self.b.write(cell, &a.to_le_bytes());
                self.b.far.insert(g, cell);
                a
            }
            None => {
                let size = self.s().size(gl.var.ty).wrapping_mul(gl.var.count());
                let size = usize::try_from(size).unwrap_or(0).max(8);
                (self.b.host.alloc)(size, true)
                    .ok_or_else(|| self.p.error("Out of code heap ".into()))?
            }
        };
        self.b.glbls.insert(g, a);
        if let Some(init) = &gl.init {
            let (ty, dims) = (gl.var.ty, gl.var.dims.clone());
            let mut g2 = Gen::new(self.p, self.b, None);
            g2.init(Loc::Abs(a), ty, &dims, init)?;
            g2.e.ret(0);
            g2.run()?;
        }
        Ok(())
    }

    /// Chooses register variables: 8-byte integer or pointer locals and arguments whose
    /// address is never taken and whose memory is never read another way, most used
    /// first. None in a function with `try` (PrsStmt.HC:852). `noreg` keeps a variable
    /// in memory. Smaller integers stay in memory too, where the original would warn
    /// "Using 64-bit reg var" and widen them.
    fn reg_vars(&self, f: FunId, body: &Stmt) -> BTreeMap<usize, u8> {
        let fun = &self.s().funs[f];
        let mut uses = alloc::vec![0usize; fun.members.len()];
        let mut bad = alloc::vec![false; fun.members.len()];
        let mut tried = false;
        let find = |n: &[u8]| fun.members.iter().rposition(|m| m.name == n);
        walk_stmt(
            body,
            &mut |e| match e {
                Expr::Var(n) => {
                    if let Some(i) = find(n) {
                        uses[i] += 1;
                    }
                }
                Expr::Unary(op, a) if *op == c(b'&') => mark(a, &find, &mut bad),
                Expr::Member(a, _, false) | Expr::Cast(a, _) => mark(a, &find, &mut bad),
                _ => {}
            },
            &mut |s| {
                if let Stmt::Try(..) = s {
                    tried = true;
                }
            },
        );
        let mut out = BTreeMap::new();
        if tried {
            return out;
        }
        let mut order: Vec<usize> = (0..fun.members.len())
            .filter(|&i| {
                let m = &fun.members[i];
                let t = self.s().fwd(m.ty);
                uses[i] > 0
                    && !bad[i]
                    && !m.is_static
                    && !m.dot_dot_dot
                    && m.dims.is_empty()
                    && m.reg != sym::Reg::None
                    && self.s().size(t) == 8
                    && !self.is_f(t)
                    && (t.stars > 0 || self.s().classes[t.class].raw.is_some())
            })
            .collect();
        order.sort_by_key(|&i| core::cmp::Reverse(uses[i]));
        let mut free = REG_VARS.to_vec();
        // `reg R12 w1` takes R12 before any other variable is placed, used or not:
        // assembler statements in the function name the register (Adam/Gr/GrScrn.HC:168,233).
        for (i, m) in fun.members.iter().enumerate() {
            if let sym::Reg::Named(r) = m.reg
                && !m.is_static
                && m.dims.is_empty()
                && free.contains(&r)
            {
                free.retain(|&x| x != r);
                out.insert(i, r);
            }
        }
        order.retain(|i| !out.contains_key(i));
        for i in order {
            let ptr = self.s().fwd(fun.members[i].ty).stars > 0;
            if let Some(k) = free
                .iter()
                .position(|&r| !ptr || !matches!(r, enc::R12 | enc::R13))
            {
                out.insert(i, free.remove(k));
            }
        }
        out
    }

    /// Compiles a function, or binds a declaration to the kernel symbol of its name.
    fn define_fun(&mut self, f: FunId) -> R<()> {
        let fun = &self.s().funs[f];
        for i in 0..fun.arg_cnt {
            self.dft_value(f, i)?;
        }
        let Some(body) = &fun.body else {
            if let Link::Intern(_) = fun.link {
                return Ok(());
            }
            let name = fun.name.clone();
            // `_extern LABEL`: the function is the code at the label (PrsStmt.HC:250-260).
            if let Link::UExtern(n) = &fun.link
                && let Some(a) = self.export(n)
            {
                self.b.funs.insert(f, a);
                return ok(self.p, self.b.bind(f, a));
            }
            if let Some(i) = [&b"SysTry"[..], b"SysUntry", b"throw"]
                .iter()
                .position(|&n| n == name)
            {
                let task = self.s().class_of(b"CTask");
                let off = |m: &[u8]| {
                    task.and_then(|c| self.s().member(c, m))
                        .map(|m| m.offset as i32)
                };
                let (Some(ch), Some(catch)) = (off(b"except_ch"), off(b"catch_except")) else {
                    return self.err("Missing CTask for exceptions ");
                };
                let x = ok(self.p, self.b.except(ch, catch))?;
                let addr = [x.sys_try, x.sys_untry, x.throw][i];
                return ok(self.p, self.b.bind(f, addr));
            }
            // Makes the slot, bound to the kernel function or to the trap.
            let pop = self.pop(f);
            ok(self.p, self.b.slot(f, &name, pop))?;
            return Ok(());
        };
        let irq = fun.flags & sym::FSF_INTERRUPT != 0;
        let mut g = Gen::new(self.p, self.b, Some(f));
        g.regs = g.reg_vars(f, body);
        g.e.push(RBP);
        g.e.mov(RBP, RSP);
        let frame = fun.size.wrapping_neg().wrapping_add(7) & !7;
        if frame > 0 {
            g.e.alu_i(5, Rm::R(RSP), frame as i32);
        }
        // A function keeps the registers its register variables use; arguments in
        // registers are loaded from their slots (OptPass789A.HC:698-718).
        // An interrupt function can stop any code, so it keeps every register
        // (OptPass789A.HC:703); it takes no arguments.
        let saved: Vec<(usize, u8)> = if irq {
            (0..16)
                .filter(|&r| r != RSP && r != RBP)
                .map(|r| (usize::MAX, r))
                .collect()
        } else {
            g.regs.iter().map(|(&i, &r)| (i, r)).collect()
        };
        for &(i, r) in &saved {
            g.e.push(r);
            if i < fun.arg_cnt {
                g.e.load(r, Rm::M(RBP, fun.members[i].offset as i32), 8, true);
            }
        }
        g.stmt(body)?;
        g.e.place(g.ret);
        if !saved.is_empty() {
            g.e.lea(RSP, Rm::M(RBP, -(frame as i32) - 8 * saved.len() as i32));
            for &(_, r) in saved.iter().rev() {
                g.e.pop(r);
            }
        }
        g.e.byte(&[0xC9]); // LEAVE
        if irq {
            if fun.flags & sym::FSF_HASERRCODE != 0 {
                g.e.alu_i(0, Rm::R(RSP), 8); // ADD RSP,8: the error code
            }
            g.e.byte(&[0x48, 0xCF]); // IRETQ (OptPass789A.HC:405-408)
        } else {
            let pop = g.pop(f);
            g.e.ret(pop);
        }
        g.check_gotos()?;
        let code = g.e.buf.len();
        g.strings();
        let addr = ok(g.p, g.b.place_in(&mut g.e, true))?;
        // Each traced statement runs to the next line marker.
        let mut traced = Vec::new();
        for (i, &(_, lb, on)) in g.lines.iter().enumerate() {
            let next = g.lines.get(i + 1).and_then(|l| g.e.pos(l.1));
            if let (true, Some(start)) = (on, g.e.pos(lb)) {
                traced.push((start, next.unwrap_or(code)));
            }
        }
        g.trace(addr, traced)?;
        let dbg = g.dbg_info(f, addr);
        g.b.dbg.insert(f, dbg);
        g.b.funs.insert(f, addr);
        ok(g.p, g.b.bind(f, addr))?;
        Ok(())
    }
}

/// A variable whose memory is used directly: `&x`, `x.u8[0]`, `x(U8)`.
fn mark(e: &Expr, find: &impl Fn(&[u8]) -> Option<usize>, bad: &mut [bool]) {
    match e {
        Expr::Var(n) => {
            if let Some(i) = find(n) {
                bad[i] = true;
            }
        }
        Expr::Member(a, _, false) | Expr::Cast(a, _) | Expr::Index(a, _) => mark(a, find, bad),
        _ => {}
    }
}

fn walk_expr(e: &Expr, f: &mut impl FnMut(&Expr)) {
    f(e);
    match e {
        Expr::Unary(_, a) | Expr::Post(_, a) | Expr::Member(a, _, _) | Expr::Cast(a, _) => {
            walk_expr(a, f)
        }
        Expr::Bin(_, a, b) | Expr::Chain(_, a, b) | Expr::Index(a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        Expr::Call(_, args) => args.iter().flatten().for_each(|a| walk_expr(a, f)),
        Expr::CallPtr(p, args) => {
            walk_expr(p, f);
            args.iter().flatten().for_each(|a| walk_expr(a, f));
        }
        _ => {}
    }
}

fn walk_init(i: &Init, f: &mut impl FnMut(&Expr)) {
    match i {
        Init::Expr(e) => walk_expr(e, f),
        Init::List(v) => v.iter().for_each(|x| walk_init(x, f)),
    }
}

/// Every expression and statement of a function body.
fn walk_stmt(s: &Stmt, f: &mut impl FnMut(&Expr), g: &mut impl FnMut(&Stmt)) {
    g(s);
    match s {
        Stmt::Expr(e) | Stmt::Return(Some(e)) => walk_expr(e, f),
        Stmt::Block(v) => v.iter().for_each(|x| walk_stmt(x, f, g)),
        Stmt::If(e, a, b) => {
            walk_expr(e, f);
            walk_stmt(a, f, g);
            if let Some(b) = b {
                walk_stmt(b, f, g);
            }
        }
        Stmt::While(e, b) | Stmt::DoWhile(b, e) => {
            walk_expr(e, f);
            walk_stmt(b, f, g);
        }
        Stmt::For(i, e, st, b) => {
            walk_stmt(i, f, g);
            walk_expr(e, f);
            walk_stmt(st, f, g);
            walk_stmt(b, f, g);
        }
        Stmt::Switch(_, e, v) => {
            walk_expr(e, f);
            v.iter().for_each(|x| walk_stmt(x, f, g));
        }
        Stmt::Try(a, b) => {
            walk_stmt(a, f, g);
            walk_stmt(b, f, g);
        }
        Stmt::Lock(b) => walk_stmt(b, f, g),
        Stmt::Local(_, Some(i)) => walk_init(i, f),
        _ => {}
    }
}
