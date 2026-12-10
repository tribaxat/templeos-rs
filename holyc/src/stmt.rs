//! Statements (Compiler/PrsStmt.HC), declarations and class layout (Compiler/PrsVar.HC).
use crate::ast::{Expr, Init, Stmt};
use crate::lex::{self, Tok};
use crate::prs::{Prs, R};
use crate::sym::{self, ClassId, Dft, Fun, FunId, Glbl, Link, Member, Reg, Sym, Ty};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// What a member list belongs to and how it is laid out (`PRS1B_*`).
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Class,
    FunArg,
    Local,
    StaticLocal,
}

#[derive(Clone, Copy)]
enum Owner {
    Class(ClassId),
    Fun(FunId),
}

/// A `Print` format with each conversion such as `%08X` replaced by `0` and `%%` by `%`.
fn zero_conversions(fmt: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            out.push(fmt[i]);
        } else if fmt.get(i + 1) == Some(&b'%') {
            out.push(b'%');
            i += 1;
        } else {
            while i + 1 < fmt.len() && !fmt[i + 1].is_ascii_alphabetic() {
                i += 1;
            }
            i += 1; // the conversion letter
            out.push(b'0');
        }
        i += 1;
    }
    out
}

/// A declarator after its base type: `**name[2][3]` or `(*name)(args)`.
pub struct Decl {
    pub name: Option<Vec<u8>>,
    pub ty: Ty,
    pub dims: Vec<i64>,
    pub fun: Option<FunId>,
    /// The size expressions, which a local's initialiser evaluates again; `[]` has none.
    dim_exprs: Vec<Expr>,
    /// For `[]`, the line an error names at its `]`.
    unspecified: Option<usize>,
}

impl Prs<'_> {
    /// The line marker of the next statement; traced when `PassTrace` is on
    /// (`ICAdd`, PrsLib.HC:87-90).
    fn line(&self) -> Stmt {
        let trace = self.back.as_ref().is_some_and(|b| b.svc.pass_trace != 0);
        Stmt::Line(self.lex.stmt_line() as u32, trace)
    }

    fn owner_size(&mut self, o: Owner) -> &mut i64 {
        match o {
            Owner::Class(c) => &mut self.syms.classes[c].size,
            Owner::Fun(f) => &mut self.syms.funs[f].size,
        }
    }

    fn owner_members(&mut self, o: Owner) -> &mut Vec<Member> {
        match o {
            Owner::Class(c) => &mut self.syms.classes[c].members,
            Owner::Fun(f) => &mut self.syms.funs[f].members,
        }
    }

    fn ident(&self) -> Option<Vec<u8>> {
        match &self.tok {
            Tok::Ident(n) => Some(n.clone()),
            _ => None,
        }
    }

    /// One statement as a tree node, for the bodies of `if`, `while` and the like.
    fn stmt1(&mut self, semi: bool) -> R<Stmt> {
        let mut v = Vec::new();
        self.stmt(&mut v, semi)?;
        Ok(match v.len() {
            0 => Stmt::Empty,
            1 => v.pop().unwrap_or(Stmt::Empty),
            _ => Stmt::Block(v),
        })
    }

    /// The body of a statement, where `break` is allowed or not. The original passes
    /// `lb_break` to loop and switch bodies only, and `if` passes on its own (PrsStmt.HC).
    fn body(&mut self, brk: bool) -> R<Stmt> {
        let old = core::mem::replace(&mut self.brk, brk);
        let r = self.stmt1(true);
        self.brk = old;
        r
    }

    /// `PrsStmt`, PrsStmt.HC:904-1222. Statements joined by `,` continue. `semi` is
    /// `CMPF_PRS_SEMICOLON`: whether a closing `;` is consumed.
    pub fn stmt(&mut self, out: &mut Vec<Stmt>, semi: bool) -> R<()> {
        let mut flags = 0u32;
        loop {
            while self.is_op(b',') {
                self.advance()?;
            }
            if self.is_op(b'{') {
                self.advance()?;
                let mut b = Vec::new();
                loop {
                    // shortcut: a line of an #include inside a function body is taken as a
                    // line of the function's file; no code in the tree does that.
                    if self.fun.is_some() {
                        b.push(self.line());
                    }
                    if self.is_op(b'}') || self.tok == Tok::Eof {
                        break;
                    }
                    self.stmt(&mut b, true)?;
                }
                out.push(Stmt::Block(b));
                self.advance()?;
                if !self.is_op(b',') {
                    return Ok(());
                }
                continue;
            }
            if self.is_op(b';') {
                if semi {
                    self.advance()?;
                }
                if !self.is_op(b',') {
                    return Ok(());
                }
                continue;
            }
            match self.tok.clone() {
                Tok::Eof => return Ok(()),
                Tok::Str(_) | Tok::Char(_) => {
                    let e = self.print_stmt()?;
                    out.push(Stmt::Expr(e));
                }
                Tok::Ident(n) => match self.sym(&n) {
                    Some(Sym::Keyword(k)) => match self.keyword_stmt(k, &mut flags, out)? {
                        Some(true) => {}
                        Some(false) => {
                            if !self.is_op(b',') {
                                return Ok(());
                            }
                            continue;
                        }
                        None => continue,
                    },
                    Some(Sym::Class(c)) => {
                        if let Some(f) = self.fun {
                            let mode = if flags & sym::FSF_STATIC != 0 {
                                Mode::StaticLocal
                            } else {
                                Mode::Local
                            };
                            self.var_list(Owner::Fun(f), mode, None, out)?;
                            if self.is_op(b'}') {
                                return Ok(());
                            }
                            // The loop goes on to the next statement (PrsStmt.HC:1163-1164).
                            out.push(self.line());
                        } else {
                            self.advance()?;
                            self.glbl_list(c, Link::Normal, flags, out)?;
                            // The original compiles a function where it parses it; here
                            // the caller does, before a later `asm {}` or array size needs it.
                            return Ok(());
                        }
                        flags &= sym::FSF_ASM;
                        continue;
                    }
                    Some(Sym::Asm) => {
                        // One assembler instruction (PrsStmt.HC:1170-1176).
                        if self.fun.is_none() {
                            return self.err("Use Asm Blk at ");
                        }
                        let b = self.asm_blk(true)?;
                        out.push(Stmt::Asm(b));
                        if !self.is_op(b',') {
                            return Ok(());
                        }
                        continue;
                    }
                    None if self.local(&n).is_none() => {
                        // An unknown name at the start of a statement is a goto label.
                        self.advance()?;
                        if !self.is_op(b':') {
                            return self.err("Undefined identifier at ");
                        }
                        self.advance()?;
                        if self.fun.is_none() {
                            return self.err("No global labels at ");
                        }
                        out.push(Stmt::Label(n));
                        if !self.is_op(b',') {
                            return Ok(());
                        }
                        continue;
                    }
                    _ => {
                        self.expr_stmt(out)?;
                    }
                },
                _ => {
                    self.expr_stmt(out)?;
                }
            }
            // sm_semicolon
            if semi {
                if self.is_op(b';') {
                    self.advance()?;
                } else if !self.is_op(b',') {
                    return self.err("Missing ';' at");
                }
            }
            if !self.is_op(b',') {
                return Ok(());
            }
        }
    }

    /// A statement starting with keyword `k`. `Some(true)`: go on to the closing `;`.
    /// `Some(false)`: done unless `,` follows. `None`: keep parsing in the same statement.
    fn keyword_stmt(&mut self, k: u8, flags: &mut u32, out: &mut Vec<Stmt>) -> R<Option<bool>> {
        match k {
            sym::KW_ASM => {
                self.advance()?;
                let b = self.asm_blk(false)?;
                out.push(Stmt::Asm(b));
                self.advance()?;
                return Ok(Some(false));
            }
            sym::KW_LOCK
            | sym::KW_TRY
            | sym::KW_IF
            | sym::KW_FOR
            | sym::KW_WHILE
            | sym::KW_DO
            | sym::KW_SWITCH => {
                self.advance()?;
                let s = match k {
                    sym::KW_LOCK => Stmt::Lock(Box::new(self.body(false)?)),
                    sym::KW_TRY => {
                        let t = self.body(false)?;
                        if self.keyword() != Some(sym::KW_CATCH) {
                            return self.err("Missing 'catch' at");
                        }
                        self.advance()?;
                        Stmt::Try(Box::new(t), Box::new(self.body(false)?))
                    }
                    sym::KW_IF => {
                        let e = self.paren_expr()?;
                        let s = self.stmt1(true)?;
                        let mut els = None;
                        if self.keyword() == Some(sym::KW_ELSE) {
                            self.advance()?;
                            els = Some(Box::new(self.stmt1(true)?));
                        }
                        Stmt::If(e, Box::new(s), els)
                    }
                    sym::KW_WHILE => {
                        let e = self.paren_expr()?;
                        Stmt::While(e, Box::new(self.body(true)?))
                    }
                    sym::KW_DO => {
                        let s = self.body(true)?;
                        if self.keyword() != Some(sym::KW_WHILE) {
                            return self.err("Missing 'while' at");
                        }
                        self.advance()?;
                        let e = self.paren_expr()?;
                        self.expect(b';', "Missing ';' at")?;
                        Stmt::DoWhile(Box::new(s), e)
                    }
                    sym::KW_FOR => {
                        self.expect(b'(', "Expecting '(' at ")?;
                        let init = self.body(false)?;
                        let cond = self.expr()?;
                        self.expect(b';', "Missing ';' at")?;
                        let step = if self.is_op(b')') {
                            Stmt::Empty
                        } else {
                            self.stmt1(false)?
                        };
                        self.expect(b')', "Missing ')' at ")?;
                        let body = self.body(true)?;
                        Stmt::For(Box::new(init), cond, Box::new(step), Box::new(body))
                    }
                    _ => self.switch()?,
                };
                out.push(s);
                return Ok(Some(false));
            }
            sym::KW__EXTERN
            | sym::KW__IMPORT
            | sym::KW_EXTERN
            | sym::KW_IMPORT
            | sym::KW__INTERN => {
                if self.fun.is_some() {
                    return self.err("Not allowed in fun");
                }
                self.advance()?;
                self.linkage(k, *flags, out)?;
                *flags &= sym::FSF_ASM;
                return Ok(None);
            }
            sym::KW_STATIC
            | sym::KW_INTERRUPT
            | sym::KW_HASERRCODE
            | sym::KW_ARGPOP
            | sym::KW_NOARGPOP
            | sym::KW_PUBLIC => {
                let keep = *flags & (sym::FSF_PUBLIC | sym::FSF_ASM);
                *flags = keep
                    | match k {
                        sym::KW_STATIC => sym::FSF_STATIC,
                        sym::KW_INTERRUPT => sym::FSF_INTERRUPT | sym::FSF_NOARGPOP,
                        sym::KW_HASERRCODE => sym::FSF_HASERRCODE,
                        sym::KW_ARGPOP => sym::FSF_ARGPOP,
                        sym::KW_NOARGPOP => sym::FSF_NOARGPOP,
                        _ => sym::FSF_PUBLIC,
                    };
                self.advance()?;
                return Ok(None);
            }
            sym::KW_RETURN => {
                if self.fun.is_none() {
                    return self.err("Not in fun.  Can't return a val ");
                }
                self.advance()?;
                let e = if self.is_op(b';') {
                    None
                } else {
                    Some(self.expr()?)
                };
                out.push(Stmt::Return(e));
            }
            sym::KW_GOTO => {
                self.advance()?;
                let Some(n) = self.ident() else {
                    return self.err("Expecting identifier at ");
                };
                self.advance()?;
                out.push(Stmt::Goto(n));
            }
            sym::KW_BREAK => {
                if !self.brk {
                    return self.err("'break' not allowed\n");
                }
                self.advance()?;
                out.push(Stmt::Break);
            }
            sym::KW_NO_WARN => {
                self.advance()?;
                let mut names = Vec::new();
                while let Some(n) = self.ident() {
                    if self.local(&n).is_none() {
                        return self.err("Expecting local var at ");
                    }
                    names.push(n);
                    self.advance()?;
                    if self.is_op(b',') {
                        self.advance()?;
                    } else if !self.is_op(b';') {
                        return self.err("Expecting ',' at ");
                    }
                }
                out.push(Stmt::NoWarn(names));
            }
            sym::KW_UNION | sym::KW_CLASS => {
                self.advance()?;
                let c = self.class_def(k, false)?;
                out.push(Stmt::Class(c));
                let more = self.fun.is_none() && !self.is_op(b';');
                if more {
                    self.glbl_list(c, Link::Normal, *flags, out)?;
                }
                *flags &= sym::FSF_ASM;
                return Ok(if more { None } else { Some(true) });
            }
            _ => {
                // A keyword that is not valid here is just a symbol (PrsStmt.HC:941).
                self.expr_stmt(out)?;
            }
        }
        Ok(Some(true))
    }

    /// An expression statement. Code outside a function runs before the next statement
    /// is read, so a `DefineLoad` or `DefinePrint` makes a define the rest of the file uses.
    // shortcut: such a call with a literal name defines the name where it is parsed, also
    // inside a function (BibleInit in Adam/God/GodBible.HC is defined and then called).
    // DefinePrint's text is its format with each conversion printed as 0. Phase 2 runs them.
    fn expr_stmt(&mut self, out: &mut Vec<Stmt>) -> R<()> {
        let e = self.expr()?;
        // With a back end these calls run instead.
        if self.back.is_none()
            && let Expr::Call(f, args) = &e
            && let [Some(Expr::Str(name)), rest @ ..] = &args[..]
        {
            let arg2 = match rest.first() {
                Some(Some(Expr::Str(s))) => Some(s),
                _ => None,
            };
            match (&self.syms.funs[*f].name[..], arg2) {
                (b"DefineLoad", Some(s)) => self.syms.add(name.clone(), Sym::Define(s.clone())),
                (b"DefinePrint", Some(s)) => {
                    let body = zero_conversions(s);
                    self.syms.add(name.clone(), Sym::Define(body));
                }
                // The registry holds code; `RegExe` runs it, which declares variables.
                (b"RegDft", Some(s)) => {
                    self.reg.entry(name.clone()).or_insert_with(|| s.clone());
                }
                (b"RegExe", _) => {
                    // Taken out while it runs, so registry text that runs itself stops.
                    if let Some(code) = self.reg.remove(name) {
                        let r = self.exe_text(&code);
                        self.reg.insert(name.clone(), code);
                        r?;
                    }
                }
                _ => {}
            }
        }
        out.push(Stmt::Expr(e));
        Ok(())
    }

    /// `(expr)` of `if`, `while` and `do`.
    fn paren_expr(&mut self) -> R<crate::ast::Expr> {
        self.expect(b'(', "Expecting '(' at ")?;
        let e = self.expr()?;
        self.expect(b')', "Missing ')' at ")?;
        Ok(e)
    }

    /// A string or character constant as a statement calls `Print` or `PutChars`.
    /// An empty one means the format is the next argument (PrsExp.HC:394-413).
    fn print_stmt(&mut self) -> R<crate::ast::Expr> {
        let putc = matches!(self.tok, Tok::Char(_));
        let name: &[u8] = if putc { b"PutChars" } else { b"Print" };
        let Some(Sym::Fun(f)) = self.syms.find(name).cloned() else {
            return self.err("Missing header for Print() and PutChars() at ");
        };
        if matches!(&self.tok, Tok::Char(0)) || matches!(&self.tok, Tok::Str(s) if s.is_empty()) {
            self.advance()?;
        }
        self.call(f, !putc, true)
    }

    /// `switch`, PrsStmt.HC:578-789. Case values are computed here, as the original
    /// does, because a bare `case:` depends on the previous one.
    fn switch(&mut self) -> R<Stmt> {
        let nobound = self.is_op(b'[');
        if !nobound && !self.is_op(b'(') {
            return self.err("Expecting '(' or '[' at ");
        }
        self.advance()?;
        let e = self.expr()?;
        if nobound {
            self.expect(b']', "Missing ']' at ")?;
        } else {
            self.expect(b')', "Missing ')' at ")?;
        }
        self.expect(b'{', "Expecting '{' at ")?;
        let mut body = Vec::new();
        let mut last: Option<i64> = None;
        let mut depth = 0;
        loop {
            while self.tok != Tok::Eof && !self.is_op(b'}') {
                match self.keyword() {
                    Some(sym::KW_END) => break,
                    Some(sym::KW_START) => {
                        self.advance()?;
                        self.expect(b':', "Expecting ':' at ")?;
                        body.push(Stmt::Start);
                        depth += 1;
                    }
                    Some(sym::KW_CASE) => {
                        self.advance()?;
                        let lo = if self.is_op(b':') {
                            last.map_or(0, |k| k.wrapping_add(1))
                        } else {
                            self.const_i64()?
                        };
                        if self.is_op(b':') {
                            body.push(Stmt::Case(lo, lo));
                            last = Some(lo);
                        } else if self.tok == Tok::Op(lex::TK_ELLIPSIS) {
                            self.advance()?;
                            let hi = self.const_i64()?;
                            if !self.is_op(b':') {
                                return self.err("Expecting ':' at ");
                            }
                            body.push(Stmt::Case(lo.min(hi), lo.max(hi)));
                            last = Some(lo.max(hi));
                        } else {
                            return self.err("Expecting ':' at ");
                        }
                        self.advance()?;
                    }
                    Some(sym::KW_DEFAULT) => {
                        self.advance()?;
                        self.expect(b':', "Expecting ':' at ")?;
                        body.push(Stmt::Default);
                    }
                    // shortcut: break is allowed everywhere in a switch; the original refuses it
                    // between `start:` and the next case (PrsStmt.HC:659). Fine for valid code.
                    _ => {
                        let old = core::mem::replace(&mut self.brk, true);
                        let r = self.stmt(&mut body, true);
                        self.brk = old;
                        r?;
                    }
                }
            }
            if depth == 0 {
                self.expect(b'}', "Missing '}' at ")?;
                return Ok(Stmt::Switch(nobound, e, body));
            }
            depth -= 1;
            if self.keyword() != Some(sym::KW_END) {
                return self.err("Missing 'end' at ");
            }
            self.advance()?;
            self.expect(b':', "Expecting ':' at ")?;
            body.push(Stmt::End);
        }
    }

    /// `_extern`, `_import`, `extern`, `import` and `_intern`, PrsStmt.HC:996-1062.
    fn linkage(&mut self, k: u8, flags: u32, out: &mut Vec<Stmt>) -> R<()> {
        let link = match k {
            sym::KW__EXTERN | sym::KW__IMPORT => {
                let Some(n) = self.ident() else {
                    return self.err("Expecting system sym at ");
                };
                self.advance()?;
                // shortcut: a symbol not exported yet is taken as `_import`, which is what
                // OPTf_EXTERNS_TO_IMPORTS does; that option is set in #exe blocks we do not run.
                if k == sym::KW__EXTERN && matches!(self.sym(&n), Some(Sym::Export(_))) {
                    Link::UExtern(n)
                } else {
                    Link::UImport(n)
                }
            }
            sym::KW__INTERN => Link::Intern(self.const_i64()?),
            sym::KW_EXTERN => {
                if let Some(c @ (sym::KW_CLASS | sym::KW_UNION)) = self.keyword() {
                    self.advance()?;
                    let c = self.class_def(c, true)?;
                    out.push(Stmt::Class(c));
                    return Ok(());
                }
                Link::Extern
            }
            _ => Link::Import,
        };
        let Some(Sym::Class(c)) = self.ident().and_then(|n| self.sym(&n)) else {
            return self.err("Expecting type at ");
        };
        self.advance()?;
        self.glbl_list(c, link, flags, out)
    }

    /// `PrsType` after the base type name, PrsVar.HC:285-371. `named`: a name may
    /// follow; `member`: it may be left out in a member list (`_anon_`).
    pub fn decl_type(&mut self, base: ClassId, named: bool, member: bool) -> R<Decl> {
        let mut class = base;
        let mut stars = 0u8;
        let mut member = member;
        loop {
            while self.is_op(b'*') {
                self.advance()?;
                stars += 1;
            }
            match self.keyword() {
                Some(k @ (sym::KW_UNION | sym::KW_CLASS)) => {
                    // `I64i union I64 {...}`: a typed union (PrsVar.HC:310-319).
                    self.advance()?;
                    let c = self.class_def(k, false)?;
                    self.syms.classes[c].fwd = Some(Ty { class, stars });
                    class = c;
                    stars = 0;
                    member = false;
                }
                _ => break,
            }
        }
        let mut fun_stars = None;
        if self.is_op(b'(') {
            self.advance()?;
            let mut n = 0;
            while self.is_op(b'*') {
                self.advance()?;
                n += 1;
            }
            if n == 0 {
                return self.err("Expecting '*' at ");
            }
            fun_stars = Some(n);
        }
        let mut name = None;
        if named {
            if let Some(n) = self.ident() {
                name = Some(n);
                self.advance()?;
            } else if member {
                if self.is_op(b',') || self.is_op(b';') || self.is_op(b')') {
                    name = Some(b"_anon_".to_vec());
                } else {
                    return self.err("Expecting identifier at ");
                }
            }
        }
        let mut ty = Ty { class, stars };
        let mut fun = None;
        if let Some(n) = fun_stars {
            self.expect(b')', "Missing ')' at ")?;
            if !self.is_op(b'(') {
                return self.err("Expecting '(' at ");
            }
            fun = Some(self.fun_join(ty, None, 0, Link::Normal)?);
            ty = Ty {
                class: self.syms.internal(sym::RT_I64).class,
                stars: n,
            };
        }
        let mut dims = Vec::new();
        let mut dim_exprs = Vec::new();
        let mut unspecified = None;
        while self.is_op(b'[') {
            self.advance()?;
            // `[]` is a count of 0, as `PrsArrayDims` gives it (PrsVar.HC:258-259).
            let n = if self.is_op(b']') && dims.is_empty() {
                unspecified = Some(self.lex.put_pos().1);
                0
            } else {
                let e = self.expr()?;
                let n = match self
                    .eval(&e)
                    .map(Ok)
                    .or_else(|| self.run_expr(&e))
                    .transpose()?
                {
                    Some(v) if v.i() < 0 => return self.err("Invalid array size at "),
                    Some(v) => v.i(),
                    None => {
                        // shortcut: a size that reads a variable (`p_root[mp_cnt]`) needs the
                        // running system; it is taken as 0 until phase 2 evaluates it.
                        self.warn("Array size is not constant; taken as 0 ");
                        0
                    }
                };
                dim_exprs.push(e);
                n
            };
            dims.push(n);
            self.expect(b']', "Missing ']' at ")?;
        }
        Ok(Decl {
            name,
            ty,
            dims,
            fun,
            dim_exprs,
            unspecified,
        })
    }

    /// `PrsClass`, PrsStmt.HC:1-60, with the class name current.
    fn class_def(&mut self, kw: u8, is_extern: bool) -> R<ClassId> {
        let Some(name) = self.ident() else {
            return self.err("Expecting identifier at ");
        };
        if is_extern {
            let c = self.syms.new_class(name.clone());
            self.syms.classes[c].is_extern = true;
            self.syms.add(name, Sym::Class(c));
            self.advance()?;
            return Ok(c);
        }
        let found = if self.aot {
            self.syms.find(&name)
        } else {
            self.syms.find_top(&name)
        };
        let c = match found {
            Some(&Sym::Class(c)) if self.syms.classes[c].is_extern => c,
            _ => {
                let c = self.syms.new_class(name.clone());
                self.syms.add(name, Sym::Class(c));
                c
            }
        };
        self.syms.classes[c].is_extern = false;
        self.syms.classes[c].is_union = kw == sym::KW_UNION;
        self.advance()?;
        if self.is_op(b':') {
            self.advance()?;
            let Some(Sym::Class(b)) = self.ident().and_then(|n| self.sym(&n)) else {
                return self.err("Invalid class at ");
            };
            self.advance()?;
            if self.is_op(b',') {
                return self.err("Only one base class allowed at this time at ");
            }
            self.syms.classes[c].base = Some(b);
            let base = self.syms.classes[b].size;
            let cl = &mut self.syms.classes[c];
            cl.size = cl.size.wrapping_add(base);
        }
        let union = (kw == sym::KW_UNION).then_some(0);
        self.var_list(Owner::Class(c), Mode::Class, union, &mut Vec::new())?;
        let cl = &mut self.syms.classes[c];
        cl.size = cl.size.wrapping_add(cl.neg_offset);
        Ok(c)
    }

    /// `PrsFunJoin`, PrsStmt.HC:62-138: a function or function-pointer signature.
    /// The argument list is current.
    fn fun_join(&mut self, ret: Ty, name: Option<Vec<u8>>, flags: u32, link: Link) -> R<FunId> {
        let fun = Fun {
            name: name.clone().unwrap_or_default(),
            ret,
            members: Vec::new(),
            arg_cnt: 0,
            varargs: false,
            flags,
            link,
            body: None,
            size: 0,
            src: self.src_link(),
        };
        // A function declared without a body in this task's table is filled in, so
        // code compiled against the declaration calls the definition (PrsStmt.HC:70-95).
        let old = name.as_ref().and_then(|n| match self.syms.find_top(n) {
            Some(&Sym::Fun(f)) if self.syms.funs[f].body.is_none() => Some(f),
            _ => None,
        });
        let f = match old {
            Some(f) => {
                self.syms.funs[f] = fun;
                f
            }
            None => {
                self.syms.funs.push(fun);
                let f = self.syms.funs.len() - 1;
                if let Some(n) = name {
                    self.syms.add(n, Sym::Fun(f));
                }
                f
            }
        };
        self.var_list(Owner::Fun(f), Mode::FunArg, None, &mut Vec::new())?;
        let fun = &mut self.syms.funs[f];
        fun.arg_cnt = fun.members.iter().filter(|m| !m.dot_dot_dot).count();
        for m in &mut fun.members {
            m.offset += 16; // RBP and return address
        }
        fun.size = 0;
        Ok(f)
    }

    /// `PrsGlblVarLst`, PrsStmt.HC:209-457, after the base type name.
    fn glbl_list(&mut self, base: ClassId, link: Link, flags: u32, out: &mut Vec<Stmt>) -> R<()> {
        loop {
            let d = self.decl_type(base, true, false)?;
            let Some(name) = d.name else {
                return Ok(());
            };
            // `extern` of a name that is an exported label binds to it (PrsStmt.HC:237-241).
            let link = match self.sym(&name) {
                Some(Sym::Export(_)) if link == Link::Extern => Link::UExtern(name.clone()),
                _ => link.clone(),
            };
            if self.is_op(b'(') {
                let f = self.fun_join(d.ty, Some(name), flags, link.clone())?;
                if link == Link::Normal {
                    // `PrsFun`: the body is one statement, without its closing `;`.
                    let old = self.fun.replace(f);
                    let body = self.stmt1(false);
                    self.fun = old;
                    self.syms.funs[f].body = Some(body?);
                }
                out.push(Stmt::Fun(f));
                return Ok(());
            }
            let mut var = Member::new(name.clone(), d.ty);
            let elem = if d.fun.is_some() {
                8
            } else {
                self.syms.size(d.ty)
            };
            var.dims = d.dims;
            var.fun = d.fun;
            var.size = elem.wrapping_mul(var.count());
            let src = self.src_link();
            self.syms.glbls.push(Glbl {
                var,
                link: link.clone(),
                init: None,
                src,
            });
            let g = self.syms.glbls.len() - 1;
            self.syms.add(name, Sym::Glbl(g));
            if self.is_op(b'=') {
                self.advance()?;
                let v = &self.syms.glbls[g].var;
                let (ty, dims) = (v.ty, v.dims.clone());
                self.syms.glbls[g].init = Some(self.init(ty, &dims)?);
            }
            out.push(Stmt::Glbl(g));
            if self.is_op(b',') {
                self.advance()?;
            } else {
                return self.expect(b';', "Missing ';' at");
            }
        }
    }

    /// The initialiser of a variable of type `ty` with array dimensions `dims`
    /// (`PrsVarInit2` and `PrsVarInit`, PrsVar.HC:1-204). Around an array the braces may
    /// be left out: the dimensions say how many elements follow.
    fn init(&mut self, ty: Ty, dims: &[i64]) -> R<Init> {
        let t = self.syms.fwd(ty);
        let class = &self.syms.classes[t.class];
        if let Some((&n, rest)) = dims.split_first() {
            let bytes = t.stars == 0 && matches!(class.raw, Some(sym::RT_I8 | sym::RT_U8));
            if bytes && matches!(self.tok, Tok::Str(_)) {
                return Ok(Init::Expr(self.ext_str()?));
            }
            if self.is_op(b'{') {
                self.advance()?;
            }
            // A zero count (`[]`, `[0]`, or a size that evaluates to 0) reads no element, as
            // `PrsArrayDims` never gives PrsVarInit2 the negative count that infers a length
            // (PrsVar.HC:247-282, :159-189): only `{}` fits, anything else is "Missing ';'".
            let mut v = Vec::new();
            for _ in 0..n {
                v.push(self.init(ty, rest)?);
                if n > 1 && self.is_op(b',') {
                    self.advance()?;
                }
            }
            if self.is_op(b'}') {
                self.advance()?;
            }
            return Ok(Init::List(v));
        }
        if t.stars > 0 || class.members.is_empty() {
            return Ok(Init::Expr(self.expr()?));
        }
        let members: Vec<(Ty, Vec<i64>)> = class
            .members
            .iter()
            .map(|m| (m.ty, m.dims.clone()))
            .collect();
        self.expect(b'{', "Expecting '{' at ")?;
        let mut v = Vec::new();
        for (mty, mdims) in members {
            v.push(self.init(mty, &mdims)?);
            if self.is_op(b',') {
                self.advance()?;
            }
        }
        self.expect(b'}', "Missing '}' at ")?;
        Ok(Init::List(v))
    }

    /// `reg`, `reg RSI` and `noreg` before a declaration.
    fn reg_prefix(&mut self, reg: &mut Reg) -> R<()> {
        loop {
            match self.keyword() {
                Some(sym::KW_REG) => {
                    *reg = Reg::Alloc;
                    self.advance()?;
                    if let Some(n) = self.ident()
                        && let Some(i) = sym::U64_REGS.iter().position(|r| r.as_bytes() == n)
                    {
                        *reg = Reg::Named(i as u8);
                        self.advance()?;
                    }
                }
                Some(sym::KW_NOREG) => {
                    *reg = Reg::None;
                    self.advance()?;
                }
                _ => return Ok(()),
            }
        }
    }

    /// `PrsVarLst`, PrsVar.HC:408-721: class members, function arguments or local
    /// variables. `union` is the union's base offset inside a union.
    fn var_list(&mut self, o: Owner, mode: Mode, union: Option<i64>, out: &mut Vec<Stmt>) -> R<()> {
        let old_dol = self.dol;
        let r = self.var_list2(o, mode, union, out);
        self.dol = old_dol;
        r
    }

    fn var_list2(
        &mut self,
        o: Owner,
        mode: Mode,
        union: Option<i64>,
        out: &mut Vec<Stmt>,
    ) -> R<()> {
        let local = matches!(mode, Mode::Local | Mode::StaticLocal);
        let mut union_base = union.unwrap_or(0);
        if (!local || union.is_some()) && (self.is_op(b'(') || self.is_op(b'{')) {
            self.advance()?;
        }
        loop {
            if mode == Mode::Class {
                self.dol = Some(if union.is_some() {
                    union_base
                } else {
                    *self.owner_size(o)
                });
            }
            while self.is_op(b';') {
                self.advance()?;
            }
            while self.is_op(b'$') {
                self.advance()?;
                self.expect(b'=', "Expecting '=' at ")?;
                let v = self.const_i64()?;
                self.dol = Some(v);
                if let Owner::Class(c) = o {
                    let cl = &mut self.syms.classes[c];
                    cl.neg_offset = cl.neg_offset.max(v.wrapping_neg());
                }
                if union.is_some() {
                    union_base = v;
                } else {
                    *self.owner_size(o) = v;
                }
                self.expect(b';', "Missing ';' at")?;
            }
            if self.is_op(b')') || self.is_op(b'}') {
                return self.advance();
            }
            let mut reg = Reg::Undef;
            self.reg_prefix(&mut reg)?;
            if mode == Mode::FunArg && self.tok == Tok::Op(lex::TK_ELLIPSIS) {
                return self.dot_dot_dot(o, reg);
            }
            if self.keyword() == Some(sym::KW_UNION) {
                self.advance()?;
                let base = *self.owner_size(o);
                self.var_list(o, mode, Some(base), out)?;
                continue;
            }
            let Some(Sym::Class(base)) = self.ident().and_then(|n| self.sym(&n)) else {
                return self.err("Expecting type at ");
            };
            loop {
                self.advance()?; // the type, or the ',' before the next name
                let mut m_reg = core::mem::replace(&mut reg, Reg::Undef);
                if matches!(mode, Mode::FunArg | Mode::Local) {
                    self.reg_prefix(&mut m_reg)?;
                }
                let d = self.decl_type(base, true, true)?;
                if mode == Mode::FunArg && !d.dims.is_empty() {
                    return self.err("No arrays in fun args at ");
                }
                let name = d.name.unwrap_or_default();
                let dup = match o {
                    Owner::Class(c) => self.syms.member(c, &name).is_some(),
                    Owner::Fun(f) => self.syms.funs[f].members.iter().any(|m| m.name == name),
                };
                if dup && !matches!(&name[..], b"pad" | b"reserved" | b"_anon_") {
                    return self.err("Duplicate member at ");
                }
                let dim_exprs = d.dim_exprs;
                let mut m = Member::new(name, d.ty);
                m.dims = d.dims;
                m.fun = d.fun;
                m.reg = m_reg;
                let mut i = self.syms.size(m.ty).wrapping_mul(m.count());
                let size = self.owner_size(o);
                match (mode, union) {
                    (Mode::Local, _) => {
                        if union.is_some() {
                            i = if union_base - *size < i {
                                union_base - i - *size
                            } else {
                                0
                            };
                        }
                        *size = match i {
                            8.. => size.wrapping_sub(i) & !7,
                            4..8 => size.wrapping_sub(i) & !3,
                            2..4 => size.wrapping_sub(i) & !1,
                            _ => size.wrapping_sub(i),
                        };
                        m.offset = *size;
                    }
                    (Mode::StaticLocal, _) => {
                        m.is_static = true;
                        m.reg = Reg::None;
                    }
                    (Mode::FunArg, Some(_)) => {
                        m.offset = union_base;
                        *size = (*size).max(union_base.wrapping_add(8));
                    }
                    (Mode::FunArg, None) => {
                        m.offset = *size;
                        *size += 8;
                    }
                    (Mode::Class, Some(_)) => {
                        m.offset = union_base;
                        *size = (*size).max(union_base.wrapping_add(i));
                    }
                    (Mode::Class, None) => {
                        m.offset = *size;
                        *size = size.wrapping_add(i);
                    }
                }
                m.size = if mode == Mode::FunArg { 8 } else { i };
                // Added before its initialiser, which can use it (`MemberAdd`, PrsVar.HC:525).
                let members = self.owner_members(o);
                members.push(m);
                let idx = members.len() - 1;
                let mut init = None;
                let mut assign = None;
                match mode {
                    Mode::StaticLocal if self.is_op(b'=') => {
                        self.advance()?;
                        let m = &self.owner_members(o)[idx];
                        let (ty, dims) = (m.ty, m.dims.clone());
                        init = Some(self.init(ty, &dims)?);
                    }
                    Mode::Local if self.is_op(b'=') => {
                        // `PrsVarLst` parses the initialiser again from the name, as the
                        // expression `name[dims]=...` (PrsVar.HC:607-612): an array stores one
                        // element at its count, past its end, and `[]` has no index.
                        if let Some(line) = d.unspecified {
                            // 5.03 stops at the `]` of `name[]`, inside that expression.
                            let mut e = self.error("Missing expression at ".into());
                            (e.line, e.tok, e.parse_error) = (line, b"\"]\" ".to_vec(), true);
                            return Err(e);
                        }
                        self.advance()?;
                        let v = self.expr()?;
                        if !dim_exprs.is_empty() {
                            let name = Expr::Var(self.owner_members(o)[idx].name.clone());
                            let element = dim_exprs
                                .into_iter()
                                .fold(name, |e, i| Expr::Index(Box::new(e), Box::new(i)));
                            let op = u16::from(b'=');
                            assign = Some(Expr::Bin(op, Box::new(element), Box::new(v)));
                        } else {
                            init = Some(Init::Expr(v));
                        }
                    }
                    Mode::FunArg if self.is_op(b'=') => {
                        self.advance()?;
                        let dft = if self.keyword() == Some(sym::KW_LASTCLASS) {
                            self.advance()?;
                            Dft::LastClass
                        } else {
                            Dft::Expr(self.expr()?)
                        };
                        self.owner_members(o)[idx].dft = Some(dft);
                    }
                    Mode::Class => {
                        let end = union.unwrap_or(*self.owner_size(o));
                        self.dol = Some(if union.is_some() { union_base } else { end });
                        let mut meta = Vec::new();
                        while let Some(name) = self.ident() {
                            self.advance()?;
                            let v = if matches!(self.tok, Tok::Str(_)) {
                                self.ext_str()?
                            } else {
                                self.expr()?
                            };
                            meta.push((name, Init::Expr(v)));
                        }
                        self.owner_members(o)[idx].meta = meta;
                    }
                    _ => {}
                }
                if local {
                    out.push(Stmt::Local(idx, init));
                }
                out.extend(assign.map(Stmt::Expr));
                // PrsVar.HC:691-715
                if self.is_op(b',') {
                    if mode == Mode::FunArg && union.is_none() {
                        self.advance()?;
                        break;
                    }
                    continue; // another name of the same type; the loop skips the ','
                }
                if self.is_op(b')') || self.is_op(b'}') {
                    return self.advance();
                }
                self.expect(b';', "Missing ';' at")?;
                if local && union.is_none() {
                    return Ok(());
                }
                break;
            }
        }
    }

    /// `...` in an argument list: the hidden `argc` and `argv` (PrsVar.HC:373-406).
    fn dot_dot_dot(&mut self, o: Owner, reg: Reg) -> R<()> {
        let Owner::Fun(f) = o else {
            return self.err("Expecting type at ");
        };
        let i64t = self.syms.internal(sym::RT_I64);
        let fun = &mut self.syms.funs[f];
        fun.varargs = true;
        for (name, dims) in [(&b"argc"[..], Vec::new()), (b"argv", alloc::vec![127])] {
            let mut m = Member::new(name.to_vec(), i64t);
            m.dims = dims;
            m.reg = reg;
            m.offset = fun.size;
            m.size = 8;
            m.dot_dot_dot = true;
            fun.size += 8;
            fun.members.push(m);
        }
        self.advance()?;
        if self.is_op(b')') {
            self.advance()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prs::tests::with;
    use crate::sym::Syms;
    use alloc::string::{String, ToString};
    use alloc::vec;

    /// Parses `src` after the prelude and returns its statements.
    fn parse(p: &mut Prs, src: &str) -> Vec<Stmt> {
        p.text("/S.HC", src.as_bytes())
            .unwrap_or_else(|e| panic!("{}:{}: {}", e.file, e.line, e.msg))
    }

    fn class<'a>(s: &'a Syms, name: &str) -> &'a crate::sym::Class {
        &s.classes[s.class_of(name.as_bytes()).unwrap()]
    }

    fn layout(s: &Syms, name: &str) -> Vec<(String, i64, i64)> {
        let c = class(s, name);
        c.members
            .iter()
            .map(|m| {
                (
                    String::from_utf8_lossy(&m.name).into_owned(),
                    m.offset,
                    m.size,
                )
            })
            .collect()
    }

    /// A function's statements without the line markers of its line table.
    fn body(p: &Prs, f: usize) -> Vec<Stmt> {
        match p.syms.funs[f].body.clone() {
            Some(Stmt::Block(v)) => v
                .into_iter()
                .filter(|s| !matches!(s, Stmt::Line(..)))
                .collect(),
            b => panic!("{b:?}"),
        }
    }

    #[test]
    fn class_layout() {
        let mut p = with("");
        parse(
            &mut p,
            "class A {U8 a; I64 b; U16 pad,pad;}; \
             class B:A {U0 start; union {I32 u; U8 v[7];}; U8 w; U0 end;}; \
             class N {$$=-8; I64 neg; I64 zero; #assert $$==8\n}; \
             class M {I64 x fmt \"%d\" lo 1+2; U8 *(*fp)(I64 a,...);};",
        );
        let s = &p.syms;
        let o = |n: &str, o, sz| (n.to_string(), o, sz);
        assert_eq!(class(s, "A").size, 13);
        assert_eq!(
            layout(s, "A"),
            [o("a", 0, 1), o("b", 1, 8), o("pad", 9, 2), o("pad", 11, 2)]
        );
        assert_eq!(class(s, "B").size, 13 + 7 + 1);
        assert_eq!(
            layout(s, "B"),
            [
                o("start", 13, 0),
                o("u", 13, 4),
                o("v", 13, 7),
                o("w", 20, 1),
                o("end", 21, 0)
            ]
        );
        assert_eq!(layout(s, "N"), [o("neg", -8, 8), o("zero", 0, 8)]);
        assert_eq!(class(s, "N").size, 16);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        let m = &class(s, "M").members;
        assert_eq!(m[0].meta.len(), 2);
        assert_eq!(m[0].meta[0].1, Init::Expr(Expr::Str(b"%d".to_vec())));
        assert_eq!((m[1].size, m[1].ty.stars), (8, 1));
        let f = &s.funs[m[1].fun.unwrap()];
        assert!(f.varargs && f.arg_cnt == 1 && f.ret.stars == 1);
        let e = with("")
            .text("/E.HC", b"class D {I64 a; U8 a;};")
            .unwrap_err();
        assert_eq!(e.msg, "Duplicate member at ");
    }

    #[test]
    fn typed_union() {
        let p = with("");
        let s = &p.syms;
        let i64c = class(s, "I64");
        assert!(i64c.is_union && i64c.size == 8);
        let f = s.fwd(crate::sym::Ty {
            class: s.class_of(b"I64").unwrap(),
            stars: 0,
        });
        assert_eq!(s.classes[f.class].name, b"I64i");
    }

    #[test]
    fn functions_and_linkage() {
        let mut p = with("");
        p.syms
            .load_opcodes(b"ASM_KEYWORD DU8 77; OPCODE NOP 0x90;")
            .unwrap();
        parse(
            &mut p,
            "asm {EXP_SYM:: DU8 0; @@1: NOP}\n\
             _extern EXP_SYM U8 exp_val; _import IMP_SYM I64 Imp(); _intern 7 I64 Int(I64 a);\n\
             extern I64 Ext(I64 a,I64 b=2); extern class Fwd; class Fwd {I64 x;};\n\
             public interrupt U0 Isr() {} argpop I64 F(reg RSI I64 a, noreg I64 b, U8 *c=lastclass) {\n\
               static I64 s[2]={1,2}; I64 reg r=a, *q; return s[0]+r+*q; }\n\
             I64 Var(...) {return argc+argv[0];}",
        );
        let s = &p.syms;
        let link = |n: &[u8]| match s.find(n) {
            Some(Sym::Fun(f)) => s.funs[*f].link.clone(),
            Some(Sym::Glbl(g)) => s.glbls[*g].link.clone(),
            x => panic!("{x:?}"),
        };
        assert_eq!(link(b"exp_val"), Link::UExtern(b"EXP_SYM".to_vec()));
        assert_eq!(link(b"Imp"), Link::UImport(b"IMP_SYM".to_vec()));
        assert_eq!(link(b"Int"), Link::Intern(7));
        assert_eq!(link(b"Ext"), Link::Extern);
        assert!(!class(s, "Fwd").is_extern && class(s, "Fwd").size == 8);
        let Some(Sym::Fun(f)) = s.find(b"F").cloned() else {
            panic!()
        };
        let fun = &s.funs[f];
        assert_eq!(fun.flags, sym::FSF_ARGPOP);
        assert_eq!(fun.arg_cnt, 3);
        let m = &fun.members;
        assert_eq!((m[0].reg, m[1].reg), (Reg::Named(6), Reg::None));
        assert_eq!((m[0].offset, m[1].offset, m[2].offset), (16, 24, 32));
        assert_eq!(m[2].dft, Some(Dft::LastClass));
        assert!(m[3].is_static && m[3].dims == [2]);
        assert_eq!((m[4].reg, m[4].offset, m[5].offset), (Reg::Alloc, -8, -16));
        let Some(Sym::Fun(isr)) = s.find(b"Isr").cloned() else {
            panic!()
        };
        assert_eq!(
            s.funs[isr].flags,
            sym::FSF_PUBLIC | sym::FSF_INTERRUPT | sym::FSF_NOARGPOP
        );
        let Some(Sym::Fun(v)) = s.find(b"Var").cloned() else {
            panic!()
        };
        assert!(s.funs[v].varargs && s.funs[v].arg_cnt == 0);
        let b = body(&p, f);
        assert!(matches!(&b[0], Stmt::Local(3, Some(Init::List(l))) if l.len() == 2));
        assert!(matches!(
            &b[1],
            Stmt::Local(4, Some(Init::Expr(Expr::Var(_))))
        ));
    }

    #[test]
    fn statements() {
        let mut p = with("U0 Print(U8 *fmt,...) {} U0 PutChars(U64 ch) {}");
        p.syms.load_opcodes(b"OPCODE PUSHFD 0x9C;").unwrap();
        parse(
            &mut p,
            "I64 F(I64 a) {\n\
               I64 i;\n\
               if (a) i=1; else {i=2; goto done;}\n\
               for (i=0;i<3;i++,a++) ;\n\
               do i--; while (i>0);\n\
               while (i) break;\n\
               switch (a) {case 1: case: i=3; case 5...7: break; start: case 10: end: default: }\n\
               switch [a] {case 'a': lock {i++;} }\n\
               try a=0; catch i=0;\n\
               no_warn i;\n\
               \"%d\\n\",i; \"\" \"x\"; 'ab';\n\
               PUSHFD\n\
             done:\n\
               return i;\n\
             }",
        );
        let Some(Sym::Fun(f)) = p.syms.find(b"F").cloned() else {
            panic!()
        };
        let b = body(&p, f);
        let kinds: Vec<&str> = b
            .iter()
            .map(|s| match s {
                Stmt::Local(..) => "local",
                Stmt::If(_, _, Some(_)) => "if-else",
                Stmt::For(..) => "for",
                Stmt::DoWhile(..) => "do",
                Stmt::While(..) => "while",
                Stmt::Switch(false, ..) => "switch",
                Stmt::Switch(true, ..) => "switch[]",
                Stmt::Try(..) => "try",
                Stmt::NoWarn(_) => "no_warn",
                Stmt::Expr(Expr::Call(..)) => "call",
                Stmt::Label(_) => "label",
                Stmt::Return(Some(_)) => "return",
                Stmt::Asm(_) => "asm",
                _ => "?",
            })
            .collect();
        let want = [
            "local", "if-else", "for", "do", "while", "switch", "switch[]", "try", "no_warn",
            "call", "call", "call", "label", "return",
        ];
        // The one-line asm instruction comes before the label.
        let mut want = want.to_vec();
        want.insert(12, "asm");
        assert_eq!(kinds, want);
        let Stmt::Switch(_, _, cases) = &b[5] else {
            panic!()
        };
        let cases: Vec<_> = cases
            .iter()
            .filter(|s| matches!(s, Stmt::Case(..) | Stmt::Start | Stmt::End | Stmt::Default))
            .cloned()
            .collect();
        assert_eq!(
            cases,
            [
                Stmt::Case(1, 1),
                Stmt::Case(2, 2),
                Stmt::Case(5, 7),
                Stmt::Start,
                Stmt::Case(10, 10),
                Stmt::End,
                Stmt::Default
            ]
        );
        assert_eq!(
            b[9].clone(),
            Stmt::Expr(Expr::Call(
                0,
                vec![
                    Some(Expr::Str(b"%d\n".to_vec())),
                    Some(Expr::Var(b"i".to_vec()))
                ]
            ))
        );
        assert_eq!(
            b[10].clone(),
            Stmt::Expr(Expr::Call(0, vec![Some(Expr::Str(b"x".to_vec()))]))
        );
        assert_eq!(
            b[11].clone(),
            Stmt::Expr(Expr::Call(1, vec![Some(Expr::Int(0x6261))]))
        );
    }

    #[test]
    fn break_needs_a_target() {
        let err = |src: &str| with("").text("/B.HC", src.as_bytes()).err().map(|e| e.msg);
        let bad = Some(alloc::string::String::from("'break' not allowed\n"));
        assert_eq!(err("U0 F() {break;}"), bad);
        assert_eq!(err("U0 F() {while (1) lock {break;}}"), bad);
        assert_eq!(err("U0 F() {while (1) if (1) {break;}}"), None);
        assert_eq!(err("U0 F() {switch (1) {case 1: break;}}"), None);
    }

    #[test]
    fn run_time_defines_and_registry() {
        let mut p = with(
            "U0 DefinePrint(U8 *n,U8 *f,...) {} U0 RegDft(U8 *p,U8 *v) {} U0 RegExe(U8 *p) {}",
        );
        parse(
            &mut p,
            "DefinePrint(\"W\",\"%d\",5); I64 a[W+1];\n\
             RegDft(\"G\",\"I64 best=3;\"); RegExe(\"G\"); I64 b=best;\n\
             RegDft(\"L\",\"RegExe(\\\"L\\\");\"); RegExe(\"L\");",
        );
        let Some(Sym::Glbl(g)) = p.syms.find(b"a").cloned() else {
            panic!()
        };
        assert_eq!(p.syms.glbls[g].var.dims, [1]);
        assert!(matches!(p.syms.find(b"best"), Some(Sym::Glbl(_))));
    }
}
