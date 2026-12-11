//! Expressions, Compiler/PrsExp.HC, and the constant evaluator that stands in for
//! compiling and running an expression at compile time (`LexExpression`).
use crate::ast::Expr;
use crate::lex::{self, Tok};
use crate::prs::{Prs, R};
use crate::sym::{self, FunId, Sym, Ty};
use alloc::boxed::Box;
use alloc::vec::Vec;

const PREC_UNARY_PRE: u8 = 0x0C;
const PREC_EXP: u8 = 0x10;

/// `cmp.binary_ops`, Compiler/CInit.HC:287-329: precedence and right associativity.
/// A lower number binds tighter.
fn binary(op: u16) -> Option<(u8, bool)> {
    let c = |b: u8| u16::from(b);
    Some(match op {
        _ if op == c(b'`') => (PREC_EXP, true),
        lex::TK_SHL | lex::TK_SHR => (PREC_EXP, false),
        _ if op == c(b'*') || op == c(b'/') || op == c(b'%') => (0x14, false),
        _ if op == c(b'&') => (0x18, false),
        _ if op == c(b'^') => (0x1C, false),
        _ if op == c(b'|') => (0x20, false),
        _ if op == c(b'+') || op == c(b'-') => (0x24, false),
        _ if op == c(b'<') || op == c(b'>') => (0x28, false),
        lex::TK_LESS_EQU | lex::TK_GREATER_EQU => (0x28, false),
        lex::TK_EQU_EQU | lex::TK_NOT_EQU => (0x2C, false),
        lex::TK_AND_AND => (0x30, false),
        lex::TK_XOR_XOR => (0x34, false),
        lex::TK_OR_OR => (0x38, false),
        _ if op == c(b'=') => (0x3C, true),
        lex::TK_SHL_EQU..=lex::TK_SUB_EQU | lex::TK_MOD_EQU => (0x3C, true),
        _ => return None,
    })
}

/// Operators of type `IST_CMP` (CInit.HC:75-80).
fn is_cmp(op: u16) -> bool {
    matches!(
        op,
        lex::TK_EQU_EQU | lex::TK_NOT_EQU | lex::TK_LESS_EQU | lex::TK_GREATER_EQU
    ) || op == u16::from(b'<')
        || op == u16::from(b'>')
}

/// An entry of the operator stack (`CPrsStk`).
struct Op {
    op: u16,
    prec: u8,
    unary: bool,
    /// Set on a comparison that follows another one (`ECF_HAS_PUSH_CMP`).
    chain: bool,
}

/// A constant value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Val {
    I(i64),
    F(f64),
}

impl Val {
    pub fn truth(self) -> bool {
        match self {
            Val::I(i) => i != 0,
            Val::F(f) => f != 0.0,
        }
    }

    fn f(self) -> f64 {
        match self {
            Val::I(i) => i as f64,
            Val::F(f) => f,
        }
    }

    /// `ToI64` of a float, or the integer itself.
    pub fn i(self) -> i64 {
        match self {
            Val::I(i) => i,
            Val::F(f) => f as i64,
        }
    }
}

fn apply(vals: &mut Vec<Expr>, o: Op) {
    let b = Box::new(vals.pop().unwrap_or(Expr::Int(0)));
    if o.unary {
        vals.push(Expr::Unary(o.op, b));
        return;
    }
    let a = Box::new(vals.pop().unwrap_or(Expr::Int(0)));
    vals.push(if o.chain {
        Expr::Chain(o.op, a, b)
    } else {
        Expr::Bin(o.op, a, b)
    });
}

/// Whether 5.03 would have left an `IST_DEREF` code for `e`. `x++=3` passes there
/// (reference machine, 2026-12-10, #271), so increments are kept too.
fn lval_shape(e: &Expr) -> bool {
    match e {
        Expr::Var(_) | Expr::Member(..) | Expr::Index(..) | Expr::Post(..) => true,
        Expr::Unary(op, _) => *op == u16::from(b'*') || is_inc(*op),
        Expr::Cast(a, _) => lval_shape(a),
        _ => false,
    }
}

fn is_inc(op: u16) -> bool {
    matches!(op, lex::TK_PLUS_PLUS | lex::TK_MINUS_MINUS)
}

/// 5.03 replaces the code of the last term by a no-op (PrsExp.HC:206), which also drops
/// an increment of it: `x++=3` sets x to 3.
fn no_inc(e: Expr) -> Expr {
    match e {
        Expr::Post(_, a) => *a,
        Expr::Unary(op, a) if is_inc(op) => *a,
        e => e,
    }
}

impl Prs<'_> {
    fn op(&self) -> Option<u16> {
        match self.tok {
            Tok::Op(c) => Some(c),
            _ => None,
        }
    }

    /// `PrsExpression` without a parse stack: an error inside it gets a second line,
    /// `Compiler Parse Error at` (PrsExp.HC:280-289).
    pub fn expr(&mut self) -> R<Expr> {
        self.expr2().map_err(|mut e| {
            e.parse_error = e.throw.is_none();
            e
        })
    }

    /// `PrsExpression2`: the precedence machine of PrsExp.HC:65-262. Nested expressions
    /// share the outer one's parse stack, so their errors get no second line.
    fn expr2(&mut self) -> R<Expr> {
        let mut ops: Vec<Op> = Vec::new();
        let mut vals: Vec<Expr> = Vec::new();
        let mut rax;
        'term: loop {
            let mut inc = None;
            let mut paren = false;
            let e = loop {
                let Some(c) = self.op() else {
                    break self.term(&mut inc)?;
                };
                match c {
                    lex::TK_PLUS_PLUS | lex::TK_MINUS_MINUS => inc = Some(c),
                    _ if c == u16::from(b'+') => {}
                    _ if b"~!-*".contains(&(c as u8)) && c < 0x80 => ops.push(Op {
                        op: c,
                        prec: PREC_UNARY_PRE,
                        unary: true,
                        chain: false,
                    }),
                    _ if c == u16::from(b'&') => {
                        self.advance()?;
                        if let Some(e) = self.fun_addr()? {
                            break self.maybe_mods(e, &mut inc)?;
                        }
                        ops.push(Op {
                            op: c,
                            prec: PREC_UNARY_PRE,
                            unary: true,
                            chain: false,
                        });
                        continue;
                    }
                    _ => {
                        paren = c == u16::from(b'(');
                        break self.term(&mut inc)?;
                    }
                }
                self.advance()?;
            };
            vals.push(e);
            // Only a parenthesised term sets it; nested expressions may have left it.
            rax = core::mem::take(&mut self.rax) && paren;
            let cur = self.op().and_then(|c| Some((c, binary(c)?)));
            while let Some(top) = ops.last().filter(|o| o.unary) {
                if top.op == u16::from(b'-') && cur.is_some_and(|c| c.0 == u16::from(b'`')) {
                    // -a`b is -(a`b): the power goes on top of the minus (PrsExp.HC:139-147).
                    self.advance()?;
                    ops.push(Op {
                        op: u16::from(b'`'),
                        prec: PREC_EXP,
                        unary: false,
                        chain: false,
                    });
                    continue 'term;
                }
                let o = ops.pop().unwrap_or(Op {
                    op: 0,
                    prec: 0,
                    unary: true,
                    chain: false,
                });
                apply(&mut vals, o);
            }
            let Some((op, (prec, right))) = cur else {
                break;
            };
            self.advance()?;
            // An assignment needs its left term to be a load of a pointer or an internal
            // type (PrsExp.HC:200-206). Like 5.03 this checks only the last term, so
            // `x+y=2` passes. A typecast right after a parenthesised value adds no load.
            if prec == 0x3C
                && !vals.last().is_some_and(|e| {
                    lval_shape(e) && !(rax && matches!(e, Expr::Cast(..))) && self.lval_class(e)
                })
            {
                return self.err("Invalid lval at ");
            }
            let mut chain = false;
            while let Some(top) = ops.last() {
                if prec == top.prec {
                    if right {
                        break;
                    }
                } else if prec <= top.prec {
                    break;
                }
                if is_cmp(op) && is_cmp(top.op) && !top.unary {
                    chain = true;
                }
                if let Some(o) = ops.pop() {
                    apply(&mut vals, o);
                }
            }
            if prec == 0x3C {
                // The last term is now an address: `x+y=2` stores 8 bytes at x+&y
                // (reference machine, 2026-12-10, #281, #294; see `addr_last`).
                let l = vals.pop().unwrap_or(Expr::Int(0));
                let i64t = self.syms.internal(sym::RT_I64);
                vals.push(match l {
                    Expr::Bin(..) | Expr::Chain(..) => Expr::Unary(
                        u16::from(b'*'),
                        Box::new(Expr::Cast(
                            Box::new(self.addr_last(l, i64t)),
                            Ty {
                                class: i64t.class,
                                stars: 1,
                            },
                        )),
                    ),
                    l => no_inc(l),
                });
            }
            ops.push(Op {
                op,
                prec,
                unary: false,
                chain,
            });
        }
        while let Some(o) = ops.pop() {
            apply(&mut vals, o);
        }
        self.rax = rax;
        vals.pop()
            .map_or_else(|| self.err("Missing expression at "), Ok)
    }

    /// `&Fun`: the address of a function, which is not a call (PrsExp.HC:621-655).
    fn fun_addr(&mut self) -> R<Option<Expr>> {
        let Tok::Ident(n) = &self.tok else {
            return Ok(None);
        };
        if !matches!(self.sym(n), Some(Sym::Fun(f)) if !matches!(self.syms.funs[f].link, sym::Link::Intern(_)))
        {
            return Ok(None);
        }
        let e = Expr::FunAddr(n.clone());
        self.advance()?;
        Ok(Some(e))
    }

    /// `PrsUnaryTerm` and the modifiers after it.
    fn term(&mut self, inc: &mut Option<u16>) -> R<Expr> {
        let e = match self.tok.clone() {
            Tok::I64(i) => Expr::Int(i),
            Tok::Char(c) => Expr::Int(c as i64),
            Tok::F64(f) => Expr::Float(f),
            Tok::InsBinSize(n) => Expr::Int(self.lex.bin(n).len() as i64),
            Tok::InsBin(n) => Expr::Str(self.lex.bin(n)),
            Tok::Str(_) => {
                let e = self.ext_str()?;
                return self.maybe_mods(e, inc);
            }
            Tok::Op(c) if c == u16::from(b'$') => Expr::Dollar,
            Tok::Op(c) if c == u16::from(b'(') => {
                self.advance()?;
                if let Tok::Ident(n) = &self.tok
                    && matches!(self.sym(n), Some(Sym::Class(_)))
                {
                    return self.err("Use TempleOS postfix typecasting at ");
                }
                let e = self.expr2()?;
                let rax = self.rax;
                self.expect(b')', "Missing ')' at ")?;
                // A parenthesised value is in RAX (PrsExp.HC:746): a typecast straight
                // after it adds no load (PrsExp.HC:1046), and `(x)(I32)=1` fails on 5.03.
                let inner = self.is_op(b'(').then(|| e.clone());
                let r = self.mods(e, inc)?;
                self.rax = match inner {
                    Some(inner) => {
                        let mut t = &r;
                        let mut cast = false;
                        while let Expr::Cast(a, _) = t {
                            cast |= **a == inner;
                            t = a;
                        }
                        cast
                    }
                    None => rax,
                };
                return Ok(r);
            }
            Tok::Ident(n) => {
                if self.asm && (self.aotc.has(&n) || self.local(&n).is_some()) {
                    // A label or import of the block hides other symbols; a local
                    // variable is its frame offset and takes no index (PrsExp.HC:784-793).
                    self.advance()?;
                    return self.maybe_mods(Expr::Var(n), inc);
                }
                if self.local(&n).is_some() {
                    self.advance()?;
                    return self.mods(Expr::Var(n), inc);
                }
                match self.sym(&n) {
                    Some(Sym::Glbl(_)) => {
                        self.advance()?;
                        return self.mods(Expr::Var(n), inc);
                    }
                    Some(Sym::Fun(f)) => {
                        self.advance()?;
                        let e = self.call(f, false, false)?;
                        return self.mods(e, inc);
                    }
                    Some(Sym::Export(_)) => Expr::Var(n),
                    None if self.asm => Expr::Var(n),
                    Some(Sym::Class(c)) => {
                        let e = self.offset_of(sym::Ty { class: c, stars: 0 })?;
                        return self.maybe_mods(e, inc);
                    }
                    Some(Sym::Keyword(k @ (sym::KW_SIZEOF | sym::KW_OFFSET | sym::KW_DEFINED))) => {
                        let e = self.size_kw(k)?;
                        return self.maybe_mods(e, inc);
                    }
                    None => return self.err("Invalid lval at "),
                    _ => return self.err("Missing expression at "),
                }
            }
            _ => return self.err("Missing expression at "),
        };
        self.advance()?;
        self.maybe_mods(e, inc)
    }

    /// After a constant, only a typecast may follow (`PE_MAYBE_MODIFIERS`).
    fn maybe_mods(&mut self, e: Expr, inc: &mut Option<u16>) -> R<Expr> {
        if !self.is_op(b'(') {
            return Ok(e);
        }
        let e = self.paren_mod(e)?;
        self.mods(e, inc)
    }

    /// `PrsUnaryModifier` until it ends, then a pending prefix `++`/`--`.
    fn mods(&mut self, mut e: Expr, inc: &mut Option<u16>) -> R<Expr> {
        loop {
            match self.op() {
                Some(c) if c == u16::from(b'.') || c == lex::TK_DEREFERENCE => {
                    self.advance()?;
                    let Tok::Ident(m) = self.tok.clone() else {
                        return self.err("Invalid member at ");
                    };
                    self.advance()?;
                    e = Expr::Member(Box::new(e), m, c == lex::TK_DEREFERENCE);
                }
                Some(c) if c == u16::from(b'(') => e = self.paren_mod(e)?,
                Some(c) if c == u16::from(b'[') => {
                    self.advance()?;
                    let i = self.expr2()?;
                    self.expect(b']', "Missing ']' at ")?;
                    e = Expr::Index(Box::new(e), Box::new(i));
                }
                Some(c @ (lex::TK_PLUS_PLUS | lex::TK_MINUS_MINUS)) => {
                    self.advance()?;
                    e = Expr::Post(c, Box::new(e));
                    break;
                }
                _ => break,
            }
        }
        if let Some(op) = inc.take() {
            e = Expr::Unary(op, Box::new(e));
        }
        Ok(e)
    }

    /// `(` after a value: a postfix typecast, or a call through a function pointer.
    // shortcut: the original decides by the type of the value (CCF_FUN_EXP, PrsExp.HC:1017);
    // here a class name after `(` means a typecast. Exact for valid code except a call whose
    // first argument starts with a class name, handled by the `.` check below.
    fn paren_mod(&mut self, e: Expr) -> R<Expr> {
        self.advance()?;
        if let Tok::Ident(n) = self.tok.clone()
            && let Some(Sym::Class(c)) = self.sym(&n)
        {
            self.advance()?;
            if !self.is_op(b'.') {
                let d = self.decl_type(c, false, false)?;
                self.expect(b')', "Missing ')' at ")?;
                return Ok(Expr::Cast(Box::new(e), d.ty));
            }
            self.unread(Tok::Ident(n));
        }
        let mut args = Vec::new();
        if self.is_op(b')') {
            self.advance()?;
            return Ok(Expr::CallPtr(Box::new(e), args));
        }
        loop {
            if self.is_op(b',') || self.is_op(b')') {
                args.push(None);
            } else {
                args.push(Some(self.expr2()?));
            }
            if !self.is_op(b',') {
                break;
            }
            self.advance()?;
        }
        self.expect(b')', "Missing ')' at ")?;
        Ok(Expr::CallPtr(Box::new(e), args))
    }

    /// `PrsFunCall` for a named function, after its name. Without parentheses the
    /// declaration decides how many arguments follow. `print` is the string or
    /// character statement form (PrsExp.HC:383-591). `stmt`: called from a statement,
    /// with no parse stack, so an error in an argument gets a second line (PrsStmt.HC:1202).
    pub fn call(&mut self, f: FunId, print: bool, stmt: bool) -> R<Expr> {
        let arg = |p: &mut Self| if stmt { p.expr() } else { p.expr2() };
        let fun = &self.syms.funs[f];
        let dfts: Vec<bool> = fun.members[..fun.arg_cnt]
            .iter()
            .map(|m| m.dft.is_some())
            .collect();
        let varargs = fun.varargs;
        let paren = !print && self.is_op(b'(');
        if paren {
            self.advance()?;
        }
        let mut args = Vec::new();
        for (i, dft) in dfts.iter().enumerate() {
            if i > 0 {
                if print {
                    if self.is_op(b',') {
                        self.advance()?;
                    } else if !self.is_op(b';') {
                        return self.err("Expecting ',' at ");
                    }
                } else if paren {
                    if self.is_op(b',') {
                        self.advance()?;
                    } else if !self.is_op(b')') {
                        return self.err("Expecting ',' at ");
                    }
                }
            }
            if *dft && (self.is_op(b')') || self.is_op(b',') || !paren) {
                args.push(None);
            } else {
                args.push(Some(arg(self)?));
            }
        }
        let end = if print { b';' } else { b')' };
        if varargs && (print || paren) && !self.is_op(end) {
            let mut first = dfts.is_empty();
            loop {
                if !first {
                    self.expect(b',', "Expecting ',' at ")?;
                }
                first = false;
                args.push(Some(arg(self)?));
                if !self.is_op(b',') {
                    break;
                }
            }
        }
        if paren {
            self.expect(b')', "Missing ')' at ")?;
        }
        Ok(Expr::Call(f, args))
    }

    /// `sizeof`, `offset` and `defined`, each with any number of parentheses
    /// (PrsExp.HC:910-953).
    fn size_kw(&mut self, kw: u8) -> R<Expr> {
        let mut parens = 0;
        self.advance()?;
        while self.is_op(b'(') {
            parens += 1;
            self.advance()?;
        }
        let e = match kw {
            sym::KW_SIZEOF => self.size_of()?,
            sym::KW_OFFSET => match &self.tok {
                Tok::Ident(n) => {
                    let ty = self.var_type(n)?;
                    self.offset_of(ty)?
                }
                _ => return self.err("Invalid class at "),
            },
            _ => {
                let known = matches!(&self.tok, Tok::Ident(n) if self.is_known(n));
                self.advance()?;
                Expr::Int(known.into())
            }
        };
        for _ in 0..parens {
            self.expect(b')', "Missing ')' at ")?;
        }
        Ok(e)
    }

    /// The type of a class, or of a local or global variable, named `n`.
    fn var_type(&self, n: &[u8]) -> R<Ty> {
        if let Some(i) = self.local(n) {
            return Ok(self.syms.funs[self.fun.unwrap_or(0)].members[i].ty);
        }
        match self.sym(n) {
            Some(Sym::Class(c)) => Ok(Ty { class: c, stars: 0 }),
            Some(Sym::Glbl(g)) => Ok(self.syms.glbls[g].var.ty),
            _ => self.err("Invalid class at "),
        }
    }

    /// The class check of an assignment's left term (PrsExp.HC:204): a pointer or an
    /// internal type, not a class or an array. A term whose type only code generation
    /// knows passes here and is checked there.
    fn lval_class(&self, e: &Expr) -> bool {
        // An exported label is a constant address (PE_MAYBE_MODIFIERS, PrsExp.HC:861),
        // so `_LBL=1;` and `_LBL(I32)=1;` fail (reference machine, 2026-12-10, #281).
        let mut b = e;
        while let Expr::Cast(a, _) = b {
            b = a;
        }
        if let Expr::Var(n) = b
            && self.local(n).is_none()
            && matches!(self.sym(n), Some(Sym::Export(_)))
        {
            return false;
        }
        self.term_ty(e).is_none_or(|(t, dims)| {
            let t = self.syms.fwd(t);
            dims == 0 && (t.stars > 0 || self.syms.classes[t.class].raw.is_some())
        })
    }

    /// `e` with its last term's address in place of its value. After `+` and a single
    /// term, the address of a variable, member, cast or `*p` keeps its class, so the left
    /// operand is scaled by the size of y: `x+y=v` stores at `&y+8*x` for an I64, F64 or
    /// pointer y, `&y+4*x` for an I32 and `&y+x` for a U8. Any other address is an
    /// integer (reference machine, 2026-12-10, #294).
    fn addr_last(&self, e: Expr, i64t: Ty) -> Expr {
        match e {
            Expr::Bin(op, a, b) => {
                let b = if op == u16::from(b'+') && self.keeps_class(&a, &b) {
                    Expr::Unary(u16::from(b'&'), Box::new(no_inc(*b)))
                } else {
                    self.addr_last(*b, i64t)
                };
                Expr::Bin(op, a, Box::new(b))
            }
            Expr::Chain(op, a, b) => Expr::Chain(op, a, Box::new(self.addr_last(*b, i64t))),
            e => Expr::Cast(
                Box::new(Expr::Unary(u16::from(b'&'), Box::new(no_inc(e)))),
                i64t,
            ),
        }
    }

    /// Whether `a+&y` keeps the class of `&y`. 5.03 scales by the size of y only after a
    /// single term (`x+x+y` is unscaled, even for a pointer y), and a pointer `a` adds a
    /// pointer y as is (an index whose element is a pointer too) but scales any other y by
    /// its own size; after a non-pointer `a`, an index y and an F64 `a` stay integers
    /// (reference machine, 2026-12-11).
    /// shortcut: a parenthesised `(x+x)+y` is scaled on 5.03 but has no node here, and an
    /// `a` of unknown type (a constant or call, scaled on 5.03) counts as a non-pointer,
    /// so `&z+y` or a call returning a pointer is mis-scaled; type `a` fully if one turns up.
    fn keeps_class(&self, a: &Expr, y: &Expr) -> bool {
        let Some((ty, 0)) = self.term_ty(y) else {
            return false;
        };
        let idx = matches!(y, Expr::Index(..));
        match a {
            Expr::Bin(..) | Expr::Chain(..) => false,
            a => match self.term_ty(a) {
                Some((t, d)) if d > 0 || self.syms.fwd(t).stars > 0 => self.syms.fwd(ty).stars > 0,
                Some((t, _)) => {
                    !idx && self.syms.fwd(t).class != self.syms.internal(sym::RT_F64).class
                }
                None => !idx,
            },
        }
    }

    /// The type of a left term and how many array dimensions are left on it.
    fn term_ty(&self, e: &Expr) -> Option<(Ty, usize)> {
        let deref = |(t, dims): (Ty, usize)| match (dims, t.stars) {
            (0, 0) => None,
            (0, s) => Some((Ty { stars: s - 1, ..t }, 0)),
            (d, _) => Some((t, d - 1)),
        };
        match e {
            Expr::Var(n) => {
                if let Some(i) = self.local(n) {
                    let m = &self.syms.funs[self.fun?].members[i];
                    return Some((m.ty, m.dims.len()));
                }
                match self.sym(n)? {
                    Sym::Glbl(g) => {
                        let v = &self.syms.glbls[g].var;
                        Some((v.ty, v.dims.len()))
                    }
                    _ => None,
                }
            }
            Expr::Member(a, m, arrow) => {
                let mut b = self.term_ty(a)?;
                if *arrow {
                    b = deref(b)?;
                }
                let t = self.syms.fwd(b.0);
                if b.1 > 0 || t.stars > 0 {
                    return None;
                }
                let m = self.syms.member(t.class, m)?;
                Some((m.ty, m.dims.len()))
            }
            Expr::Index(a, _) => deref(self.term_ty(a)?),
            Expr::Unary(op, a) if *op == u16::from(b'*') => deref(self.term_ty(a)?),
            Expr::Unary(op, a) if is_inc(*op) => self.term_ty(a),
            Expr::Post(_, a) => self.term_ty(a),
            Expr::Cast(_, t) => Some((*t, 0)),
            _ => None,
        }
    }

    /// The member named by the next token, in `ty`'s class.
    fn next_member(&mut self, ty: Ty) -> R<(Ty, i64, i64)> {
        self.advance()?;
        let Tok::Ident(m) = &self.tok else {
            return self.err("Invalid member at ");
        };
        match self.syms.member(ty.class, m) {
            Some(m) => Ok((m.ty, m.offset, self.syms.size(m.ty).wrapping_mul(m.count()))),
            None => self.err("Invalid member at "),
        }
    }

    /// `PrsOffsetOf` with the class or variable name current, PrsExp.HC:353-381.
    fn offset_of(&mut self, mut ty: Ty) -> R<Expr> {
        self.advance()?;
        if !self.is_op(b'.') {
            return self.err("Expecting '.' at ");
        }
        let mut off = 0;
        while self.is_op(b'.') {
            let (t, o, _) = self.next_member(ty)?;
            off = o.wrapping_add(off);
            ty = t;
            self.advance()?;
        }
        Ok(Expr::Int(off))
    }

    /// `PrsSizeOf`, PrsExp.HC:303-351.
    fn size_of(&mut self) -> R<Expr> {
        let Tok::Ident(n) = self.tok.clone() else {
            return self.err("Invalid class at ");
        };
        let (mut ty, mut size) = if let Some(i) = self.local(&n) {
            let m = &self.syms.funs[self.fun.unwrap_or(0)].members[i];
            (m.ty, self.syms.size(m.ty).wrapping_mul(m.count()))
        } else {
            match self.sym(&n) {
                Some(Sym::Class(c)) => (Ty { class: c, stars: 0 }, self.syms.classes[c].size),
                Some(Sym::Glbl(g)) => {
                    let v = &self.syms.glbls[g].var;
                    (v.ty, self.syms.size(v.ty).wrapping_mul(v.count()))
                }
                Some(Sym::Fun(_)) => return self.err("Size not defined at "),
                _ => return self.err("Invalid class at "),
            }
        };
        self.advance()?;
        while self.is_op(b'.') {
            let (t, _, s) = self.next_member(ty)?;
            ty = t;
            size = s;
            self.advance()?;
        }
        if self.is_op(b'*') {
            while self.is_op(b'*') {
                self.advance()?;
            }
            size = 8;
        }
        Ok(Expr::Int(size))
    }

    /// A constant expression's value, or `None` if it needs the running system.
    pub fn eval(&self, e: &Expr) -> Option<Val> {
        let c = |b: u8| u16::from(b);
        Some(match e {
            Expr::Int(i) => Val::I(*i),
            Expr::Float(f) => Val::F(*f),
            Expr::Dollar => Val::I(self.dol?),
            // In an `asm {}` block only differences of its labels are meaningful.
            Expr::Var(n) if self.asm => Val::I(self.aotc.label_at(n)? as i64),
            Expr::Unary(op, a) => {
                let a = self.eval(a)?;
                match (*op, a) {
                    (o, Val::I(i)) if o == c(b'-') => Val::I(i.wrapping_neg()),
                    (o, Val::F(f)) if o == c(b'-') => Val::F(-f),
                    (o, v) if o == c(b'!') => Val::I((!v.truth()).into()),
                    (o, Val::I(i)) if o == c(b'~') => Val::I(!i),
                    _ => return None,
                }
            }
            Expr::Bin(op, a, b) => self.bin(*op, self.eval(a)?, self.eval(b)?)?,
            Expr::Chain(..) => Val::I(self.chain(e)?.0.into()),
            Expr::Cast(a, ty) => {
                let v = self.eval(a)?;
                let t = self.syms.fwd(*ty);
                let to_f = t.stars == 0 && self.syms.classes[t.class].raw == Some(sym::RT_F64);
                match v {
                    Val::I(i) if to_f => Val::F(f64::from_bits(i as u64)),
                    Val::F(f) if !to_f => Val::I(f.to_bits() as i64),
                    v => v,
                }
            }
            _ => return None,
        })
    }

    /// A comparison or chain: its truth and its right operand's value.
    fn chain(&self, e: &Expr) -> Option<(bool, Val)> {
        match e {
            Expr::Chain(op, a, b) => {
                let (t, mid) = self.chain(a)?;
                let r = self.eval(b)?;
                Some((t && self.bin(*op, mid, r)?.truth(), r))
            }
            Expr::Bin(op, a, b) if is_cmp(*op) => {
                let r = self.eval(b)?;
                Some((self.bin(*op, self.eval(a)?, r)?.truth(), r))
            }
            _ => None,
        }
    }

    pub(crate) fn bin(&self, op: u16, a: Val, b: Val) -> Option<Val> {
        let c = |x: u8| u16::from(x);
        let flag = |t: bool| Some(Val::I(t.into()));
        match op {
            lex::TK_AND_AND => return flag(a.truth() && b.truth()),
            lex::TK_OR_OR => return flag(a.truth() || b.truth()),
            lex::TK_XOR_XOR => return flag(a.truth() != b.truth()),
            _ => {}
        }
        if let (Val::I(x), Val::I(y)) = (a, b) {
            return Some(Val::I(match op {
                _ if op == c(b'+') => x.wrapping_add(y),
                _ if op == c(b'-') => x.wrapping_sub(y),
                _ if op == c(b'*') => x.wrapping_mul(y),
                _ if op == c(b'/') => x.checked_div(y)?,
                _ if op == c(b'%') => x.checked_rem(y)?,
                _ if op == c(b'&') => x & y,
                _ if op == c(b'|') => x | y,
                _ if op == c(b'^') => x ^ y,
                _ if op == c(b'`') => x.wrapping_pow(u32::try_from(y).ok()?),
                lex::TK_SHL => x.wrapping_shl(y as u32),
                lex::TK_SHR => x.wrapping_shr(y as u32),
                _ if op == c(b'<') => (x < y).into(),
                _ if op == c(b'>') => (x > y).into(),
                lex::TK_LESS_EQU => (x <= y).into(),
                lex::TK_GREATER_EQU => (x >= y).into(),
                lex::TK_EQU_EQU => (x == y).into(),
                lex::TK_NOT_EQU => (x != y).into(),
                _ => return None,
            }));
        }
        let (x, y) = (a.f(), b.f());
        Some(match op {
            _ if op == c(b'+') => Val::F(x + y),
            _ if op == c(b'-') => Val::F(x - y),
            _ if op == c(b'*') => Val::F(x * y),
            _ if op == c(b'/') => Val::F(x / y),
            _ if op == c(b'<') => return flag(x < y),
            _ if op == c(b'>') => return flag(x > y),
            lex::TK_LESS_EQU => return flag(x <= y),
            lex::TK_GREATER_EQU => return flag(x >= y),
            lex::TK_EQU_EQU => return flag(x == y),
            lex::TK_NOT_EQU => return flag(x != y),
            _ => return None,
        })
    }

    /// An expression that must be constant: array sizes, `case` values, `$=`.
    pub fn const_i64(&mut self) -> R<i64> {
        let e = self.expr()?;
        match self.eval(&e) {
            Some(v) => Ok(v.i()),
            None => self.err("Expression is not constant at "),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::prs::tests::with;
    use alloc::string::{String, ToString};

    /// Parses `decls`, then `src` as one expression, and prints the tree.
    fn ex(decls: &str, src: &str) -> String {
        let mut p = with(decls);
        p.lex.push(
            "/E.HC".to_string(),
            src.as_bytes().to_vec(),
            alloc::vec::Vec::new(),
        );
        p.advance().unwrap();
        p.expr().map(|e| e.to_string()).unwrap_or_else(|e| e.msg)
    }

    fn val(src: &str) -> Option<super::Val> {
        let mut p = with("");
        p.lex.push(
            "/E.HC".to_string(),
            src.as_bytes().to_vec(),
            alloc::vec::Vec::new(),
        );
        p.advance().unwrap();
        let e = p.expr().unwrap();
        p.eval(&e)
    }

    #[test]
    fn precedence() {
        let d = "I64 a,b,c,d;";
        // Power and shifts bind tighter than * (CInit.HC:288-294); & | ^ tighter than +.
        assert_eq!(ex(d, "a+b*c<<d"), "(+ a (* b (<< c d)))");
        assert_eq!(ex(d, "a+b&c"), "(+ a (& b c))");
        assert_eq!(ex(d, "a&b^c|d"), "(| (^ (& a b) c) d)");
        assert_eq!(ex(d, "a`b`c"), "(` a (` b c))");
        assert_eq!(ex(d, "a-b-c"), "(- (- a b) c)");
        assert_eq!(ex(d, "a=b+=c"), "(= a (+= b c))");
        assert_eq!(ex(d, "a||b^^c&&d"), "(|| a (^^ b (&& c d)))");
        assert_eq!(ex(d, "a==b<c"), "(== a (< b c))");
        assert_eq!(ex(d, "a%b/c"), "(/ (% a b) c)");
    }

    #[test]
    fn unary_and_postfix() {
        let d = "class C {I64 x; C *n;}; C *p; I64 a,*q;";
        assert_eq!(ex(d, "-a`2"), "(- (` a 2))");
        assert_eq!(ex(d, "-a*2"), "(* (- a) 2)");
        assert_eq!(ex(d, "*q++"), "(* (q ++))");
        assert_eq!(ex(d, "!~a"), "(! (~ a))");
        assert_eq!(ex(d, "&p->n->x"), "(& (-> (-> p n) x))");
        assert_eq!(ex(d, "++p[1].x"), "(++ (. ([] p 1) x))");
        assert_eq!(ex(d, "++*q"), "(* (++ q))"); // the original applies ++ to the term
        assert_eq!(ex(d, "(a+1)(U8 *)"), "(cast (+ a 1) #8*)");
        assert_eq!(ex(d, "(F64)a"), "Use TempleOS postfix typecasting at ");
        assert_eq!(ex(d, "zz"), "Invalid lval at ");
    }

    /// An undefined function names itself after the message, as on 5.03 (#241):
    /// `Invalid lval at "Nope" `.
    #[test]
    fn error_names_token() {
        let mut p = with("I64 n;");
        p.lex.push(
            "/E.HC".to_string(),
            b"n+=Nope(\"B:/x\",\"C:/y\")".to_vec(),
            alloc::vec::Vec::new(),
        );
        p.advance().unwrap();
        let e = p.expr().unwrap_err();
        assert_eq!(
            (e.msg.as_str(), &e.tok[..]),
            ("Invalid lval at ", &b"\"Nope\" "[..])
        );
        let mut p = with("");
        p.lex
            .push("/E.HC".to_string(), b"1+;".to_vec(), alloc::vec::Vec::new());
        p.advance().unwrap();
        assert_eq!(p.expr().unwrap_err().tok, b"\";\" ");
    }

    #[test]
    fn chained_comparisons() {
        let d = "I64 a,b,c;";
        assert_eq!(ex(d, "a<b<=c"), "(chain <= (< a b) c)");
        assert_eq!(ex(d, "a<b+1<c"), "(chain < (< a (+ b 1)) c)");
        assert_eq!(ex(d, "(a<b)<c"), "(< (< a b) c)");
        assert_eq!(val("1<2<3"), Some(super::Val::I(1)));
        assert_eq!(val("3==3==4"), Some(super::Val::I(0)));
    }

    /// On 5.03 the last term of `&&`, `||` or a chained comparison on an assignment's
    /// left side is its address, so the store goes to the truth value, address 0 or 1:
    /// `a&&b=3` stores at `a&&&b`, `a<b<c=3` at `a<b&&b<&c` (`Un` on the reference
    /// machine, 2026-12-10, #287).
    #[test]
    fn lval_chains() {
        let d = "I64 a,b,c;";
        assert_eq!(
            ex(d, "a&&b=3"),
            "(= (* (cast (&& a (cast (& b) #13)) #13*)) 3)"
        );
        assert_eq!(
            ex(d, "a||b=3"),
            "(= (* (cast (|| a (cast (& b) #13)) #13*)) 3)"
        );
        assert_eq!(
            ex(d, "a<b<c=3"),
            "(= (* (cast (chain < (< a b) (cast (& c) #13)) #13*)) 3)"
        );
    }

    #[test]
    fn calls() {
        let d = "I64 F(I64 a,I64 b=2,I64 c=3) {return a;} I64 G() {} U0 P(U8 *f,...) {} \
                 U0 (*fp)(I64 x); I64 a;";
        assert_eq!(ex(d, "F(1)"), "(call #0 1 _ _)");
        assert_eq!(ex(d, "F(1,,4)"), "(call #0 1 _ 4)");
        assert_eq!(ex(d, "F 5+1"), "(call #0 (+ 5 1) _ _)");
        assert_eq!(ex(d, "G+1"), "(+ (call #1) 1)");
        assert_eq!(ex(d, "P(\"a\" \"b\",1,a)"), "(call #2 \"ab\" 1 a)");
        assert_eq!(ex(d, "fp(1)"), "(call fp 1)");
        assert_eq!(ex(d, "&F"), "&F");
        assert_eq!(ex(d, "a(F64)"), "(cast a #16)");
    }

    #[test]
    fn sizes_and_offsets() {
        let d = "class A {I64 x; U8 y[3]; U16 z;}; class B:A {A a; U8 *p;}; B b;";
        assert_eq!(ex(d, "sizeof(A)"), "13");
        assert_eq!(ex(d, "sizeof(B)"), "34");
        assert_eq!(ex(d, "sizeof(B.a.y)"), "3");
        assert_eq!(ex(d, "sizeof(A*)"), "8");
        assert_eq!(ex(d, "offset(B.a.z)"), "24");
        assert_eq!(ex(d, "B.p"), "26");
        assert_eq!(ex(d, "sizeof(b)"), "34");
        assert_eq!(ex(d, "defined(b)+defined(zz)"), "(+ 1 0)");
    }

    #[test]
    fn constants() {
        use super::Val::*;
        assert_eq!(val("7/2+7%2+(1<<4)-~0"), Some(I(21)));
        assert_eq!(val("2`10"), Some(I(1024)));
        assert_eq!(val("1.5*2"), Some(F(3.0)));
        assert_eq!(val("0x4000000000000000(F64)"), Some(F(2.0)));
        assert_eq!(val("1/0"), None);
        assert_eq!(val("!0&&1||0"), Some(I(1)));
    }
}
