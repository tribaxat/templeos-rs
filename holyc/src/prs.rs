//! Parser state (`CCmpCtrl`) and the preprocessor part of `Lex`, Compiler/Lex.HC:441-1054.
//! Expressions are in `exp.rs`, statements and declarations in `stmt.rs`.
use crate::ast::{Expr, Stmt};
use crate::lex::{self, LexError, Lexer, Tok};
use crate::source;
use crate::sym::{self, FunId, Sym, Syms};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem::take;

#[derive(Debug, PartialEq)]
pub struct Error {
    pub file: String,
    pub line: usize,
    pub msg: String,
    /// The token the error stopped at, as `LexPutToken` prints it: `"Copy" `. Bytes, as
    /// an identifier or string can hold any byte and infinity prints as 0xEC.
    pub tok: Vec<u8>,
    /// An exception compiler output threw (`Host::put`), which ended the compilation. The
    /// owner of the compilation throws it once its own buffers are dropped.
    pub throw: Option<u64>,
    /// Whether the error is inside an expression, after which `PrsExpression` prints
    /// `Compiler Parse Error at` and the same token (PrsExp.HC:280-289).
    pub parse_error: bool,
}

impl Error {
    /// The error as the kernel prints it, one line per `LexExcept`.
    pub fn text(&self) -> Vec<u8> {
        let second = self.parse_error.then_some("Compiler Parse Error at ");
        let mut t = Vec::new();
        for msg in core::iter::once(&self.msg[..]).chain(second) {
            t.extend_from_slice(format!("{}:{}: {msg}", self.file, self.line).as_bytes());
            t.extend_from_slice(&self.tok);
            t.push(b'\n');
        }
        t
    }
}

pub type R<T> = Result<T, Error>;

/// Reads a file by its absolute TempleOS name, such as `/Kernel/KernelA.HH.Z`.
pub type Reader<'a> = dyn FnMut(&str) -> Option<Vec<u8>> + 'a;

/// State that compilations share: the symbol table and the back end. In the kernel a
/// statement that runs can yield, and another task then compiles with the same state,
/// or the statement itself compiles more text (`ExePrint`). Each compilation has its
/// own `Prs`; none keeps a reference into the shared state across a call into
/// generated code.
pub struct Shared<T>(alloc::rc::Rc<core::cell::UnsafeCell<T>>);

impl<T> Shared<T> {
    pub fn new(v: T) -> Self {
        Shared(alloc::rc::Rc::new(core::cell::UnsafeCell::new(v)))
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}

impl<T> core::ops::Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: one thread of control runs at a time (tasks switch only inside calls
        // into generated code), and no reference outlives such a call.
        unsafe { &*self.0.get() }
    }
}

impl<T> core::ops::DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as for `deref`.
        unsafe { &mut *self.0.get() }
    }
}

pub struct Prs<'a> {
    pub lex: Lexer,
    pub syms: Shared<Syms>,
    /// The current token (`cc->token`).
    pub tok: Tok,
    /// Tokens read ahead and given back.
    peeked: Vec<Tok>,
    read: Box<Reader<'a>>,
    /// `CCF_AOT_COMPILE`: true for `Kernel.PRJ` and `Compiler.PRJ`.
    pub aot: bool,
    pub warnings: Vec<Error>,
    /// `#exe{}` blocks, as tokens. They insert no text; see `Track-B-Front-End.md`.
    pub exe: Vec<Vec<Tok>>,
    /// `CCF_IN_IF`: nested directives come back as `TK_IF` and the like.
    in_if: bool,
    /// `CCF_NO_DEFINES`
    no_defines: bool,
    /// Inside `asm {}` (`CCF_ASM_EXPRESSIONS`): unknown identifiers are labels.
    pub(crate) asm: bool,
    /// The `asm {}` block being assembled (`cc->aotc`).
    pub(crate) aotc: crate::asm::Asm,
    /// Home directory, for `~` in file names (`blkdev.home_dir` without the drive letter).
    pub home: String,
    /// Registry values set by `RegDft`, by path.
    pub(crate) reg: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The function being parsed (`cc->htc.fun`); its members are the local variables.
    pub(crate) fun: Option<FunId>,
    /// `$` inside a class body (`CCF_CLASS_DOL_OFFSET`).
    pub(crate) dol: Option<i64>,
    /// Inside a loop or switch, where `break` has a target (`lb_break`).
    pub(crate) brk: bool,
    /// The last term parsed is a typecast of a value in RAX (`CCF_RAX`), which is no lval.
    pub(crate) rax: bool,
    /// With a back end, each top-level statement is compiled and run before the next
    /// one is parsed (Track-D-Back-End.md 4.4).
    pub back: Option<Shared<crate::run::Back>>,
    /// What the last statement that ran left in RAX (`ExeCmdLine`, KTask.HC:345).
    pub res: i64,
    /// `CCF_JUST_LOAD`: top-level statements are compiled but not called, `#exe{}` blocks
    /// included, which inherit the flag (`ExeCmdLine`, KTask.HC:341; PrsStmt.HC:818).
    pub just_load: bool,
    /// `CCF_PMT`: asked for the next line when the input is used up (`CmdLinePmt`,
    /// Lex.HC:225). `None` from it ends the input.
    pub more: Option<Box<dyn FnMut() -> Option<Vec<u8>> + 'a>>,
    /// The current directory, where the system has one (`Fs->cur_dir`). Without it a
    /// relative name is taken from the directory of the including file.
    pub cwd: Option<fn() -> String>,
}

impl<'a> Prs<'a> {
    pub fn new(read: Box<Reader<'a>>, aot: bool) -> Self {
        Prs {
            lex: Lexer::new(b""),
            syms: Shared::new(Syms::new()),
            tok: Tok::Eof,
            peeked: Vec::new(),
            read,
            aot,
            warnings: Vec::new(),
            exe: Vec::new(),
            in_if: false,
            no_defines: false,
            home: String::from("/Home"),
            reg: BTreeMap::new(),
            asm: false,
            aotc: crate::asm::Asm::default(),
            fun: None,
            dol: None,
            brk: false,
            rax: false,
            back: None,
            res: 0,
            just_load: false,
            more: None,
            cwd: None,
        }
    }

    /// Forgets the input and the parse state after an error; symbols stay.
    pub fn reset(&mut self) {
        self.lex.reset();
        self.tok = Tok::Eof;
        self.peeked.clear();
        self.in_if = false;
        self.no_defines = false;
        self.asm = false;
        self.fun = None;
        self.dol = None;
        self.brk = false;
    }

    /// Parses a whole file, as `ExeFile` or `Cmp` would compile it.
    pub fn file(&mut self, abs_name: &str) -> R<Vec<Stmt>> {
        let data = (self.read)(abs_name)
            .ok_or_else(|| self.error(format!("File not found {abs_name}")))?;
        self.push_file(String::from(abs_name), &data)?;
        self.stmts()
    }

    /// Parses `text` as a file called `name`.
    pub fn text(&mut self, name: &str, text: &[u8]) -> R<Vec<Stmt>> {
        // `PassTrace` belongs to the compile, as to 5.03's `cc` (CMain.HC:579,637): this
        // one starts without it, and the one it is nested in gets its own back.
        let old = self.back.as_mut().map(|b| {
            let s = &mut b.svc;
            (take(&mut s.pass_trace), take(&mut s.saved_pass_trace))
        });
        let r = self
            .push_file(String::from(name), text)
            .and_then(|_| self.stmts());
        if let (Some(b), Some(o)) = (self.back.as_mut(), old) {
            (b.svc.pass_trace, b.svc.saved_pass_trace) = o;
        }
        r
    }

    /// Whether identifiers are looked up for defines (`cc->htc.hash_table_lst` not NULL).
    pub fn set_defines(&mut self, on: bool) {
        self.no_defines = !on;
    }

    /// `LexExpression` (PrsExp.HC:1168): the expression at the current token, run.
    pub fn lex_expression(&mut self) -> R<crate::exp::Val> {
        let e = self.expr()?;
        match self.run_expr(&e) {
            Some(v) => v,
            None => self
                .eval(&e)
                .map_or_else(|| self.err("Not a constant at "), Ok),
        }
    }

    /// `ExeCmdLine` (KTask.HC:302): runs statements from the current token until the input
    /// ends, or until a `}` with `exe_blk` (`CCF_EXE_BLK`). Returns the last value.
    pub fn exe_cmd_line(&mut self, exe_blk: bool) -> R<i64> {
        while self.tok != Tok::Eof && !(exe_blk && self.is_op(b'}')) {
            let mut v = Vec::new();
            self.stmt(&mut v, true)?;
            self.exec(&v)?;
        }
        Ok(self.res)
    }

    /// Runs `f` on input `lex` at global scope, with the current parse state set aside
    /// and restored afterwards, as `ExePrint` runs text in the middle of a compile.
    fn nested<T>(&mut self, lex: Lexer, f: impl FnOnce(&mut Self) -> T) -> T {
        let lex = core::mem::replace(&mut self.lex, lex);
        let tok = core::mem::replace(&mut self.tok, Tok::Eof);
        let peeked = core::mem::take(&mut self.peeked);
        let (fun, dol, brk) = (
            self.fun.take(),
            self.dol.take(),
            core::mem::take(&mut self.brk),
        );
        let r = f(self);
        (self.lex, self.tok, self.peeked) = (lex, tok, peeked);
        (self.fun, self.dol, self.brk) = (fun, dol, brk);
        r
    }

    /// Parses `code` in the middle of another parse (used for `RegExe`).
    pub fn exe_text(&mut self, code: &[u8]) -> R<Vec<Stmt>> {
        let name = String::from(self.lex.pos().0);
        self.nested(Lexer::new(b""), |p| p.text(&name, code))
    }

    /// The value of `text` as one constant expression, such as a `#define` body.
    pub fn eval_text(&mut self, text: &[u8]) -> Option<crate::exp::Val> {
        self.nested(Lexer::new(text), |p| {
            let e = p.advance().and_then(|_| p.expr()).ok()?;
            let whole = p.tok == Tok::Eof;
            p.eval(&e).filter(|_| whole)
        })
    }

    fn stmts(&mut self) -> R<Vec<Stmt>> {
        self.advance()?;
        let mut out = Vec::new();
        while self.tok != Tok::Eof {
            let n = out.len();
            self.stmt(&mut out, true)?;
            self.exec(&out[n..])?;
            if self.back.is_some() {
                out.truncate(n); // compiled and run; a long file would keep its whole tree
            }
        }
        Ok(out)
    }

    /// Pushes `data` as the input of the lexer, named `name`; nothing is parsed yet. HolyC
    /// code drives such a lexer after `CmpCtrlNew` (Lex.HC:28).
    pub fn push_file(&mut self, name: String, data: &[u8]) -> R<()> {
        let src = source::split(data).map_err(|m| self.error(format!("{name}: {m}")))?;
        let bins = src.bins.iter().map(|b| (b.num, b.data.to_vec())).collect();
        self.push(name, src.text.to_vec(), bins)
    }

    /// Pushes an input, failing instead of looping when an `#include` cycle or a
    /// self-referring `#define` nests without end (the original runs out of memory).
    fn push(&mut self, name: String, text: Vec<u8>, bins: Vec<(u32, Vec<u8>)>) -> R<()> {
        if self.lex.depth() >= 1024 {
            return self.err("Include or define nested too deeply at ");
        }
        self.lex.push(name, text, bins);
        Ok(())
    }

    /// The current position as a source link, `FL:file,line` (KHashB.HC:160).
    pub fn src_link(&self) -> Vec<u8> {
        let (file, line) = self.lex.pos();
        format!("FL:{file},{}", line.max(1)).into_bytes()
    }

    pub fn error(&self, msg: String) -> Error {
        let (file, line) = self.lex.put_pos();
        Error {
            file: String::from(file),
            line,
            msg,
            tok: self.token_text(),
            throw: None,
            parse_error: false,
        }
    }

    /// The current token as `LexPutToken` prints it after an error (`Compiler/CExcept.HC:1`).
    pub fn token_text(&self) -> Vec<u8> {
        let t = match &self.tok {
            Tok::Ident(s) | Tok::Str(s) => s.clone(),
            Tok::I64(i) => format!("INT:{i:X}").into_bytes(),
            Tok::Char(c) => format!("U8:{c:X}").into_bytes(),
            Tok::F64(f) => {
                // SAFETY: `%e` reads no string argument.
                let e = unsafe { klib::str_print_join(b"%e", &[f.to_bits() as i64], &|_| None, 0) };
                [&b"FLOAT:"[..], &e.unwrap_or_default()].concat()
            }
            Tok::Op(10) => b"<NEW_LINE>".to_vec(),
            Tok::Op(c) => match u8::try_from(*c) {
                Ok(b)
                    if klib::str::CHAR_BMP_DISPLAYABLE[usize::from(b >> 5)] >> (b & 31) & 1
                        != 0 =>
                {
                    alloc::vec![b]
                }
                _ => format!("T:{c:X}").into_bytes(),
            },
            Tok::Eof => b"T:0".to_vec(),
            Tok::InsBin(_) => b"T:125".to_vec(),
            Tok::InsBinSize(_) => b"T:126".to_vec(),
        };
        [&b"\""[..], &t, b"\" "].concat()
    }

    pub fn err<T>(&self, msg: &str) -> R<T> {
        Err(self.error(String::from(msg)))
    }

    pub fn warn(&mut self, msg: &str) {
        let w = self.error(String::from(msg));
        self.warnings.push(w);
    }

    /// A lexer error is raised inside its token, before any read-ahead: the line is the
    /// lexer's own (reference machine, 2026-12-10).
    fn lex_err(&self, e: LexError) -> Error {
        let mut r = self.error(String::from(e.msg));
        r.line = self.lex.pos().1;
        r
    }

    pub fn is_op(&self, c: u8) -> bool {
        self.tok == Tok::Op(c.into())
    }

    pub fn expect(&mut self, c: u8, msg: &str) -> R<()> {
        if !self.is_op(c) {
            return self.err(msg);
        }
        self.advance()
    }

    /// Gives back `t` so that the next `advance()` returns it, and makes `cur` current.
    pub fn unread(&mut self, cur: Tok) {
        let t = core::mem::replace(&mut self.tok, cur);
        self.peeked.push(t);
    }

    /// Index of a local variable or argument of the current function (`MemberFind`).
    pub fn local(&self, name: &[u8]) -> Option<usize> {
        let f = &self.syms.funs[self.fun?];
        f.members.iter().rposition(|m| m.name == name)
    }

    /// What an identifier means here: `None` for a local variable or an unknown name,
    /// as `cc->hash_entry` is (Lex.HC:493-503).
    pub fn sym(&self, name: &[u8]) -> Option<Sym> {
        if self.local(name).is_some() {
            return None;
        }
        self.syms.find(name).cloned()
    }

    /// `PrsKeyWord`: the keyword the current token is, if any.
    pub fn keyword(&self) -> Option<u8> {
        match &self.tok {
            Tok::Ident(n) => match self.sym(n) {
                Some(Sym::Keyword(k)) => Some(k),
                _ => None,
            },
            _ => None,
        }
    }

    /// `Lex`: the next token, after `#define` expansion and directives.
    pub fn advance(&mut self) -> R<()> {
        if let Some(t) = self.peeked.pop() {
            self.tok = t;
            return Ok(());
        }
        // A define body ends before the next name expands, so a cycle such as
        // `#define A B` with `#define B A` does not deepen the input stack. Count instead.
        let mut expansions = 0;
        loop {
            let t = self.lex.lex().map_err(|e| self.lex_err(e))?;
            match &t {
                Tok::Ident(n) if !self.no_defines => {
                    if let Some(Sym::Define(body)) = self.sym(n) {
                        expansions += 1;
                        if expansions > 1024 {
                            return self.err("Include or define nested too deeply at ");
                        }
                        let body = self.builtin(n).unwrap_or(body);
                        self.push(String::new(), body, Vec::new())?;
                        continue;
                    }
                }
                Tok::Op(c) if *c == u16::from(b'#') => {
                    if self.directive()? {
                        return Ok(());
                    }
                    continue;
                }
                Tok::Eof => {
                    if let Some(mut more) = self.more.take() {
                        let line = more();
                        self.more = Some(more);
                        if let Some(line) = line {
                            self.lex.push(String::from("CmdLine"), line, Vec::new());
                            continue;
                        }
                    }
                }
                _ => {}
            }
            self.tok = t;
            return Ok(());
        }
    }

    /// The six defines of Kernel/KernelA.HH:2035-2043 are `#exe{}` blocks that print
    /// text. They are computed here instead.
    fn builtin(&self, name: &[u8]) -> Option<Vec<u8>> {
        if !name.starts_with(b"__") {
            return None; // most expansions; skip the position lookup
        }
        let (file, line) = self.lex.pos();
        let dir = file
            .rfind('/')
            .map_or("/", |i| if i == 0 { "/" } else { &file[..i] });
        let text = match name {
            b"__FILE__" => format!("\"{file}\""),
            b"__DIR__" => format!("\"{dir}\""),
            b"__LINE__" => format!("{line}"),
            // shortcut: true, as for a file run from the command line; a real value needs the include depth.
            b"__CMD_LINE__" => String::from("1"),
            // shortcut: a fixed date and time; phase 2 reads the clock.
            b"__DATE__" => String::from("\"12/06/26\""),
            b"__TIME__" => String::from("\"00:00:00\""),
            _ => return None,
        };
        Some(text.into_bytes())
    }

    /// Handles the directive after a `#`. True if `self.tok` is the next token to return.
    fn directive(&mut self) -> R<bool> {
        self.advance()?;
        let Some(kw) = self.keyword() else {
            return Ok(true); // `#foo` is the token `foo` (Lex.HC:691-696)
        };
        let nested = |tk| if self.in_if { Some(tk) } else { None };
        let in_if = match kw {
            sym::KW_IF => nested(lex::TK_IF),
            sym::KW_IFDEF => nested(lex::TK_IFDEF),
            sym::KW_IFNDEF => nested(lex::TK_IFNDEF),
            sym::KW_IFAOT => nested(lex::TK_IFAOT),
            // Lex.HC:992 returns TK_IFAOT here. No corpus file nests #ifjit in an #if.
            sym::KW_IFJIT => nested(lex::TK_IFJIT),
            sym::KW_ELSE => nested(lex::TK_ELSE),
            sym::KW_ENDIF => nested(lex::TK_ENDIF),
            _ => None,
        };
        if let Some(tk) = in_if {
            self.tok = Tok::Op(tk);
            return Ok(true);
        }
        match kw {
            sym::KW_INCLUDE => {
                self.advance()?;
                let Tok::Str(name) = &self.tok else {
                    return Ok(true);
                };
                let name = String::from_utf8_lossy(name).into_owned();
                self.include(&name)?;
                Ok(false)
            }
            sym::KW_DEFINE => {
                self.define()?;
                Ok(false)
            }
            sym::KW_IF => self.cond(lex::TK_IF),
            sym::KW_IFDEF => self.cond(lex::TK_IFDEF),
            sym::KW_IFNDEF => self.cond(lex::TK_IFNDEF),
            sym::KW_IFAOT => self.cond(lex::TK_IFAOT),
            sym::KW_IFJIT => self.cond(lex::TK_IFJIT),
            sym::KW_ELSE => self.cond(lex::TK_ELSE),
            sym::KW_ASSERT => {
                self.advance()?;
                if self.tok == Tok::Eof {
                    return Ok(true);
                }
                let e = self.expr()?;
                match self
                    .eval(&e)
                    .map(Ok)
                    .or_else(|| self.run_expr(&e))
                    .transpose()?
                {
                    Some(v) if !v.truth() => self.warn("Assert Failed "),
                    // Labels and functions need the running system.
                    None => self.warn("Assert not checked "),
                    _ => {}
                }
                Ok(true)
            }
            sym::KW_EXE => {
                self.advance()?;
                if !self.is_op(b'{') {
                    return self.err("Missing '}' at ");
                }
                if self.back.is_some() {
                    self.exe_block()?;
                    return Ok(true);
                }
                let body = self.block_tokens()?;
                self.exe.push(body);
                self.advance()?;
                Ok(true)
            }
            sym::KW_HELP_INDEX | sym::KW_HELP_FILE => {
                self.advance()?;
                // `LexExtStr(cc,,FALSE)`: a `\` right after the string joins the next one.
                while kw == sym::KW_HELP_INDEX && matches!(self.tok, Tok::Str(_)) {
                    let c = self.lex.getc();
                    if c != b'\\' {
                        self.lex.unget(c);
                        return Ok(false);
                    }
                    self.advance()?;
                }
                Ok(!matches!(self.tok, Tok::Str(_)))
            }
            _ => Ok(false),
        }
    }

    /// The tokens up to the `}` matching the current `{`, which is left current.
    pub fn block_tokens(&mut self) -> R<Vec<Tok>> {
        let mut out = Vec::new();
        let mut depth = 1;
        loop {
            self.advance()?;
            match self.tok {
                Tok::Eof => return self.err("Missing '}' at "),
                Tok::Op(c) if c == u16::from(b'{') => depth += 1,
                Tok::Op(c) if c == u16::from(b'}') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                }
                _ => {}
            }
            out.push(self.tok.clone());
        }
    }

    /// `#if` and the directives it hands on to, Lex.HC:807-1018.
    fn cond(&mut self, mut tk: u16) -> R<bool> {
        loop {
            match tk {
                lex::TK_IF => {
                    self.in_if = true;
                    let r = self.advance().and_then(|_| {
                        if self.tok == Tok::Eof {
                            return Ok(None);
                        }
                        self.expr().map(Some)
                    });
                    self.in_if = false;
                    let Some(e) = r? else {
                        return Ok(true);
                    };
                    let v = match self.eval(&e).map(Ok).or_else(|| self.run_expr(&e)) {
                        Some(v) => v?.truth(),
                        None => {
                            // The original runs the expression; it can read variables.
                            self.warn("#if expression is not constant; taken as false ");
                            false
                        }
                    };
                    let next = match self.tok {
                        Tok::Op(t) if (lex::TK_IF..=lex::TK_ELSE).contains(&t) => t,
                        _ => 0,
                    };
                    if v {
                        match next {
                            0 => return Ok(true),
                            lex::TK_ENDIF => return Ok(false),
                            t => tk = t,
                        }
                    } else {
                        return match next {
                            lex::TK_ENDIF | lex::TK_ELSE => Ok(false),
                            0 => self.skip(1, true),
                            _ => self.skip(2, true),
                        };
                    }
                }
                lex::TK_IFDEF | lex::TK_IFNDEF => {
                    self.no_defines = true;
                    let r = self.advance();
                    self.no_defines = false;
                    r?;
                    let Tok::Ident(n) = &self.tok else {
                        return Ok(true);
                    };
                    if self.sym(n).is_some() == (tk == lex::TK_IFDEF) {
                        return Ok(false);
                    }
                    return self.skip(1, true);
                }
                lex::TK_IFAOT | lex::TK_IFJIT => {
                    if self.aot == (tk == lex::TK_IFAOT) {
                        return Ok(false);
                    }
                    return self.skip(1, true);
                }
                _ => return self.skip(1, false), // #else after a true branch
            }
        }
    }

    /// Skips text up to the `#endif` that closes `depth` levels, or to an `#else` at
    /// the first level if `at_else`. Directives are found by their `#` alone.
    fn skip(&mut self, mut depth: usize, at_else: bool) -> R<bool> {
        while depth > 0 {
            match self.lex.getc() {
                0 => {
                    self.tok = Tok::Eof;
                    return Ok(true);
                }
                b'#' => {
                    let t = self.lex.lex().map_err(|e| self.lex_err(e))?;
                    let kw = match &t {
                        Tok::Eof => {
                            self.tok = Tok::Eof;
                            return Ok(true);
                        }
                        Tok::Ident(n) => match self.syms.find(n) {
                            Some(Sym::Keyword(k)) => *k,
                            _ => continue,
                        },
                        _ => continue,
                    };
                    match kw {
                        sym::KW_IF
                        | sym::KW_IFDEF
                        | sym::KW_IFNDEF
                        | sym::KW_IFAOT
                        | sym::KW_IFJIT => depth += 1,
                        sym::KW_ENDIF => depth -= 1,
                        sym::KW_ELSE if at_else && depth == 1 => return Ok(false),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    }

    /// `#define`: the rest of the line, with `\` continuing it and `//` ending it
    /// outside quotes (Lex.HC:710-806).
    fn define(&mut self) -> R<()> {
        self.no_defines = true;
        let r = self.advance();
        self.no_defines = false;
        r?;
        let Tok::Ident(name) = self.tok.clone() else {
            return Ok(());
        };
        let l = &mut self.lex;
        let mut ch = l.getc();
        while matches!(ch, b'\t' | b' ' | 31) {
            ch = l.getc();
        }
        let non_eol = |c: u8| !matches!(c, 0 | b'\n' | b'\r');
        let mut buf = Vec::new();
        let mut in_str = false;
        if ch != 0 {
            loop {
                if ch == b'\\' {
                    ch = l.getc();
                    if ch == 0 {
                        buf.push(b'\\');
                        break;
                    } else if ch != b'\r' && ch != b'\n' {
                        buf.extend([b'\\', ch]);
                    } else if ch == b'\r' {
                        let c = l.getc();
                        if c != b'\n' {
                            l.unget(c);
                        }
                    }
                } else if ch != b'\n' {
                    if ch == b'"' {
                        in_str = !in_str;
                    }
                    buf.push(ch);
                } else {
                    break;
                }
                loop {
                    ch = l.getc();
                    if ch == 0 {
                        break;
                    }
                    if ch == b'/' {
                        ch = l.getc();
                        if ch == b'/' && !in_str {
                            while non_eol(l.getc()) {}
                            break;
                        }
                        buf.push(b'/');
                        l.unget(ch);
                    } else if ch == b'\\' {
                        ch = l.getc();
                        if ch == b'"' {
                            buf.extend([b'\\', ch]);
                        } else if ch != 0 {
                            l.unget(ch);
                            ch = b'\\';
                            break;
                        }
                    } else if non_eol(ch) {
                        if ch == b'"' {
                            in_str = !in_str;
                        }
                        buf.push(ch);
                    } else {
                        break;
                    }
                }
                if ch != b'\\' {
                    break;
                }
            }
        }
        if let Some(b) = &mut self.back {
            b.publish(&self.syms, &name, &Sym::Define(buf.clone()), 0);
        }
        self.syms.add(name, Sym::Define(buf));
        Ok(())
    }

    /// `#include "name"`: default extension `.HC.Z`, then `FileNameAbs`.
    fn include(&mut self, name: &str) -> R<()> {
        let name = name.trim();
        let last = name.rsplit('/').next().unwrap_or(name);
        let name = if last.contains('.') {
            String::from(name)
        } else {
            format!("{name}.HC.Z")
        };
        let mut abs = self.abs_name(&name);
        let mut data = (self.read)(&abs);
        // "If these are not present in /Home, it uses the version in the root dir." (MakeHome.HC:3)
        let home = format!("{}/", self.home);
        if data.is_none()
            && let Some(rest) = abs.strip_prefix(&home)
        {
            abs = format!("/{rest}");
            data = (self.read)(&abs);
        }
        let data = data.ok_or_else(|| self.error(format!("File not found {abs}")))?;
        self.push_file(abs, &data)
    }

    /// `FileNameAbs` and `DirNameAbs`, Kernel/BlkDev/DskStrA.HC:108-201, with the
    /// directory of the including file as the current directory. There is one drive,
    /// so drive letters are dropped.
    pub fn abs_name(&self, name: &str) -> String {
        let (cur, _) = self.lex.pos();
        let cur = cur
            .rfind('/')
            .map_or("/", |i| if i == 0 { "/" } else { &cur[..i] });
        let mut rest = name;
        let mut dir = self.cwd.map_or_else(|| String::from(cur), |f| f());
        if rest.as_bytes().get(1) == Some(&b':') {
            dir = String::from("/");
            rest = &rest[2..];
        }
        if let Some(r) = rest.strip_prefix('/') {
            dir = String::from("/");
            rest = r;
        }
        let mut parts = rest.split('/').peekable();
        while let Some(p) = parts.next() {
            if parts.peek().is_none() {
                if !dir.ends_with('/') {
                    dir.push('/');
                }
                dir.push_str(p);
                break;
            }
            match p {
                "" => dir = String::from("/"),
                "." => {}
                ".." => {
                    let i = dir.rfind('/').unwrap_or(0);
                    dir.truncate(i.max(1));
                }
                "~" => dir = self.home.clone(),
                p => {
                    if !dir.ends_with('/') {
                        dir.push('/');
                    }
                    dir.push_str(p);
                }
            }
        }
        dir
    }

    /// Value of `defined(name)`-style lookups and `#ifdef`.
    pub fn is_known(&self, name: &[u8]) -> bool {
        self.local(name).is_some() || self.syms.find(name).is_some()
    }

    /// A string token joined with the string tokens that follow it (`LexExtStr`).
    pub fn ext_str(&mut self) -> R<Expr> {
        let mut s = Vec::new();
        while let Tok::Str(b) = &self.tok {
            s.extend_from_slice(b);
            self.advance()?;
        }
        Ok(Expr::Str(s))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::string::ToString;

    /// The integer classes of Kernel/KernelA.HH:67-113, which most tests need.
    pub const PRELUDE: &str = "U16i union U16 {U8i u8[2];}; I16i union I16 {U8i u8[2];};\
        U32i union U32 {U8i u8[4];}; I32i union I32 {U8i u8[4];};\
        U64i union U64 {U8i u8[8];}; I64i union I64 {U8i u8[8];};";

    /// A parser that has read `PRELUDE` and then `decls`.
    pub fn with(decls: &str) -> Prs<'static> {
        let mut p = prs(&[]);
        p.text("/Prelude.HC", PRELUDE.as_bytes()).unwrap();
        p.text("/D.HC", decls.as_bytes()).unwrap();
        p
    }

    /// A parser over in-memory files.
    pub fn prs(files: &[(&str, &str)]) -> Prs<'static> {
        let map: BTreeMap<String, Vec<u8>> = files
            .iter()
            .map(|(n, t)| (n.to_string(), t.as_bytes().to_vec()))
            .collect();
        Prs::new(Box::new(move |n| map.get(n).cloned()), false)
    }

    /// The tokens of `src` after preprocessing.
    pub fn toks(p: &mut Prs, src: &str) -> Vec<Tok> {
        p.push_file("/T.HC".to_string(), src.as_bytes()).unwrap();
        let mut out = Vec::new();
        loop {
            p.advance().unwrap();
            if p.tok == Tok::Eof {
                return out;
            }
            out.push(p.tok.clone());
        }
    }

    fn id(s: &str) -> Tok {
        Tok::Ident(s.as_bytes().to_vec())
    }

    #[test]
    fn defines() {
        let mut p = prs(&[]);
        let t = toks(&mut p, "#define A B+1 // c\n#define B 2\\\n*3\nA;");
        let want = [Tok::I64(2), Tok::Op(b'*'.into()), Tok::I64(3)];
        assert_eq!(t[..3], want);
        assert_eq!(
            t[3..],
            [Tok::Op(b'+'.into()), Tok::I64(1), Tok::Op(b';'.into())]
        );
        let t = toks(&mut prs(&[]), "#define S \"a//b\" // x\nS");
        assert_eq!(t, [Tok::Str(b"a//b".to_vec())]);
        let mut p = prs(&[]);
        p.push_file("/T.HC".to_string(), b"#define A B\n#define B A\nA")
            .unwrap();
        let e = (0..3).find_map(|_| p.advance().err()).unwrap();
        assert_eq!(e.msg, "Include or define nested too deeply at ");
    }

    #[test]
    fn conditionals() {
        let src = "#define X 1\n#if X==1\na\n#if 0\nb\n#else\nc\n#endif\n#else\nd\n#endif\n\
                   #ifdef Y\ne\n#else\nf\n#endif\n#ifndef X\ng\n#endif\n#ifjit\nh\n#endif\n\
                   #ifaot\ni\n#endif\nj";
        let t = toks(&mut prs(&[]), src);
        assert_eq!(t, ["a", "c", "f", "h", "j"].map(id));
        let t = toks(
            &mut prs(&[]),
            "#if 1\n#if 0\nx\n#endif\ny\n#else\nz\n#endif\nw",
        );
        assert_eq!(t, ["y", "w"].map(id));
    }

    #[test]
    fn includes() {
        let mut p = prs(&[
            ("/Dir/A.HC.Z", "a #include \"../B\" c"),
            ("/B.HC.Z", "b"),
            ("/MakeHome.HC.Z", "h"),
        ]);
        let t = toks(&mut p, "#include \"/Dir/A\" #include \"~/MakeHome\" d");
        assert_eq!(t, ["a", "b", "c", "h", "d"].map(id));
        assert_eq!(
            p.lex.done,
            ["/B.HC.Z", "/Dir/A.HC.Z", "/MakeHome.HC.Z", "/T.HC"]
        );
        let mut p = prs(&[]);
        p.push_file("/T.HC".to_string(), b"#include \"Nope\"")
            .unwrap();
        assert_eq!(p.advance().unwrap_err().msg, "File not found /Nope.HC.Z");
    }

    /// Error text as 5.03 prints it for `ExePutS("1 <float>;")` and `ExePutS("1+")`
    /// (reference machine, 2026-12-10): `LexPutToken`'s `%e` (CExcept.HC:1), and the
    /// file's name past its end.
    #[test]
    fn error_text() {
        let mut p = prs(&[]);
        let src = "2.5 3.0 0.0 0.0025 1e10 1e100 1e-300 123456789.0 9.999999999 0.1";
        p.push_file("/T.HC".to_string(), src.as_bytes()).unwrap();
        for want in [
            "2.50000000e0",
            "3.00000000e0",
            "0.00000000e0",
            "2.5000000e-3",
            "1.0000000e10",
            "1.000000e100",
            "1.00000e-300",
            "1.23456789e8",
            "1.00000000e1",
            "1.0000000e-1",
        ] {
            p.advance().unwrap();
            let want = format!("\"FLOAT:{want}\" ");
            assert_eq!(p.token_text(), want.as_bytes());
        }
        let e = prs(&[]).text("/T.HC", b"1+").unwrap_err();
        assert_eq!(
            (&e.file[..], e.line, &e.tok[..]),
            ("/T.HC", 1, &b"\"T:0\" "[..])
        );
        // A file the outer one included has ended: the outer file is still named.
        let mut p = prs(&[("/B.HC.Z", "1;")]);
        let e = p.text("/T.HC", b"#include \"/B\"\n1+;").unwrap_err();
        assert_eq!((&e.file[..], e.line), ("/T.HC", 2));
    }

    /// The line an error names counts a newline right after the token (#282). Each case
    /// was run on 5.03 through `ExePutS` (reference machine, 2026-12-10).
    #[test]
    fn error_line_after_token() {
        for (src, line, tok) in [
            ("#if 1+\n#endif\n", 3, "\"T:120\" "),
            ("#if 1+\n\n#endif\n", 4, "\"T:120\" "),
            ("#if 1+\n#else\n#endif\n", 3, "\"T:121\" "),
            ("#if (1\n#endif\n", 3, "\"T:120\" "),
            ("#if 1+\n#ifdef X\n#endif\n#endif\n", 2, "\"T:11C\" "),
            ("#if\n#endif\n", 3, "\"T:120\" "),
            ("#if 1+", 1, "\"T:0\" "),
            ("#if 1+\nendif\n", 3, "\"endif\" "),
            ("#ifdef 1\n#endif\n", 3, "\"T:0\" "),
            ("#if 1+2 3\n#endif\n", 3, "\"T:0\" "),
            ("I64 x=y\n;", 2, "\"y\" "),
            ("I64 x=1+\n)\n;", 3, "\")\" "),
            ("I64 x=1+z\n)\n;", 2, "\"z\" "),
            ("I64 x=1+2\n)\n;", 3, "\")\" "),
        ] {
            let e = with("").text("/T.HC", src.as_bytes()).unwrap_err();
            assert_eq!((e.line, &e.tok[..]), (line, tok.as_bytes()), "{src:?}");
        }
        assert!(with("").text("/T.HC", b"#ifdef\n#endif\n").is_ok());
        // Errors inside a token name its own line (Lex.HC:476, :682).
        let long = format!("{}\n;\n", "a".repeat(144));
        for src in ["I64 x='abcdefghi\n;\n", &long] {
            let e = with("").text("/T.HC", src.as_bytes()).unwrap_err();
            assert_eq!(e.line, 1, "{src:?}");
        }
        // A local `name[]=` error counts the newline after its `]`, as at any token.
        let e = with("").text("/T.HC", b"U0 F() {\nI64 b[]\n={};\n}\n");
        assert_eq!(e.unwrap_err().line, 3);
    }

    /// The name and line of an error in a `#define` body (reference machine, 2026-12-10,
    /// #266): the body's own, `~/Tmp.DD.Z` from line 1, while it is read; the enclosing
    /// file's once the look-ahead after its last token has popped it. `__FILE__` and
    /// `__LINE__` read in a body answer the same way. Every case below, the
    /// backslash-continued bodies and `__LINE__` included, was run on 5.03 through
    /// `ExePutS`; `probes/ErrName.HC` keeps the `__FILE__` ones.
    #[test]
    fn define_error_name() {
        let e = |src: &str| {
            let e = with("").text("/D.HC", src.as_bytes()).unwrap_err();
            (
                e.file,
                e.line,
                format!("{}{}", e.msg, String::from_utf8(e.tok).unwrap()),
            )
        };
        let at = |f: &str, l, t: &str| (f.to_string(), l, t.to_string());
        let at_paren = |f, l| at(f, l, "Missing expression at \")\" ");
        assert_eq!(e("#define BAD 1+)\nI64 x=BAD;"), at_paren("/D.HC", 2));
        assert_eq!(e("#define BAD 1+\\\n2+)\nI64 x=BAD;"), at_paren("/D.HC", 3));
        assert_eq!(
            e("#define BAD 1+) 2\nI64 x=BAD;"),
            at_paren("~/Tmp.DD.Z", 1)
        );
        assert_eq!(e("#define BAD 1+\\\n2 ) 3\nI64 x=BAD;").0, "~/Tmp.DD.Z");
        let mut p = prs(&[]);
        // As KernelA.HH:2037-2042 defines them, the body aside.
        let src = "#define __FILE__ 0\n#define __LINE__ 0\n\
            #define FD __FILE__ \n#define FF __FILE__\n#define LL __LINE__ \nFD FF LL __LINE__";
        let t = toks(&mut p, src);
        let want = [
            Tok::Str(b"~/Tmp.DD.Z".to_vec()),
            Tok::Str(b"/T.HC".to_vec()),
            Tok::I64(1),
            Tok::I64(6),
        ];
        assert_eq!(t, want);
    }

    /// Whole error text as 5.03 prints it (reference machine, 2026-12-10, #263): tokens
    /// keep their bytes (infinity is 11 spaces and 0xEC), and an error inside an
    /// expression gets one `Compiler Parse Error` line, however deep it is nested.
    #[test]
    fn error_lines() {
        let text = |src: &[u8]| {
            let mut p = with("U8i ToUpper(U8i ch); U0 Print(U8 *fmt,...);");
            // An exported assembler label, as `asm {_LV:: ...}` leaves it.
            p.syms.add(b"_LV".to_vec(), crate::sym::Sym::Export(0x1000));
            p.text("/T.HC", src).unwrap_err().text()
        };
        let one =
            |msg: &str, tok: &[u8]| [format!("/T.HC:1: {msg}").as_bytes(), tok, b"\n"].concat();
        let two =
            |msg: &str, tok: &[u8]| [one(msg, tok), one("Compiler Parse Error at ", tok)].concat();
        let inf = [&b"\"FLOAT:"[..], &[b' '; 11], b"\xEC\" "].concat();
        assert_eq!(text(b"1 1.5e400;"), one("Missing ';' at", &inf));
        assert_eq!(
            text(b"1 \"A\xE9B\";"),
            one("Missing ';' at", b"\"A\xE9B\" ")
        );
        assert_eq!(text(b"1 \xE9x;"), one("Missing ';' at", b"\"\xE9x\" "));
        assert_eq!(text(b"1 2;"), one("Missing ';' at", b"\"INT:2\" "));
        for (src, msg, tok) in [
            (&b"1+;"[..], "Missing expression at ", &b"\";\" "[..]),
            (b"1+", "Missing expression at ", b"\"T:0\" "),
            (b"I64 x=1+;", "Missing expression at ", b"\";\" "),
            (b"if (1+) 2;", "Missing expression at ", b"\")\" "),
            (b"(1+2;", "Missing ')' at ", b"\";\" "),
            (b"U0 F() { 1+; }", "Missing expression at ", b"\";\" "),
            (b"ToUpper(1+);", "Missing expression at ", b"\")\" "),
            (b"1+Nope;", "Invalid lval at ", b"\"Nope\" "),
            // An assignment's left term is checked at the operator (#271).
            (b"1=2;", "Invalid lval at ", b"\"INT:2\" "),
            (b"1=2", "Invalid lval at ", b"\"INT:2\" "),
            (b"1+=2;", "Invalid lval at ", b"\"INT:2\" "),
            (b"(1)=2;", "Invalid lval at ", b"\"INT:2\" "),
            (b"I64 x;x+1=2;", "Invalid lval at ", b"\"INT:2\" "),
            (b"I64 x;-x=3;", "Invalid lval at ", b"\"INT:3\" "),
            (b"I64 x;&x=3;", "Invalid lval at ", b"\"INT:3\" "),
            (b"I64 x;x=1=2;", "Invalid lval at ", b"\"INT:2\" "),
            (b"I64 *p;*p+1=4;", "Invalid lval at ", b"\"INT:4\" "),
            // The class check, typecasts of a value in RAX and nested cases (#281).
            (
                b"class S{I64 m;}; S s,t;s=t;",
                "Invalid lval at ",
                b"\"t\" ",
            ),
            (b"I64 a[4];a=1;", "Invalid lval at ", b"\"INT:1\" "),
            (b"I64 a[4];a+=1;", "Invalid lval at ", b"\"INT:1\" "),
            (b"I64 x;(x)(I32)=1;", "Invalid lval at ", b"\"INT:1\" "),
            (b"5(I32)=1;", "Invalid lval at ", b"\"INT:1\" "),
            (b"_LV=1;", "Invalid lval at ", b"\"INT:1\" "),
            (b"_LV(I32)=1;", "Invalid lval at ", b"\"INT:1\" "),
            (b"\"a\"=2;", "Invalid lval at ", b"\"INT:2\" "),
            (b"ToUpper(1=2);", "Invalid lval at ", b"\"INT:2\" "),
            (b"I64 a[4];a[1=2];", "Invalid lval at ", b"\"INT:2\" "),
            (b"1+(2+);", "Missing expression at ", b"\")\" "),
            (b"I64 x=(1+(2+));", "Missing expression at ", b"\")\" "),
            (
                b"U0 F() { I64 b[]={}; }",
                "Missing expression at ",
                b"\"]\" ",
            ),
            (
                b"U0 G() { I64 l[0]={1,2}; }",
                "Missing expression at ",
                b"\"{\" ",
            ),
            (
                b"U0 H() { I64 c[]=5; }",
                "Missing expression at ",
                b"\"]\" ",
            ),
        ] {
            assert_eq!(text(src), two(msg, tok), "{}", String::from_utf8_lossy(src));
        }
        // Left terms that still parse; `x++=3` and `x+x=2` also compile on 5.03.
        let decls = "class S {I64 m;}; I64 x,y,*p,a[4]; S s,*q;";
        for src in [
            "x=1;",
            "x+=1;",
            "*p=1;",
            "a[1]=2;",
            "s.m=3;",
            "q->m=3;",
            "(x)=1;",
            "x(I32)=1;",
            "x=y=1;",
            "x++=3;",
            "x+x=2;",
            "++x=3;",
            "x++ +=3;",
            "a[1]+a[2]=3;",
            "(p)(I32 *)[1]=1;",
            "p[(x)(I32)](I32)=1;",
        ] {
            let mut p = with(decls);
            assert!(p.text("/T.HC", src.as_bytes()).is_ok(), "{src}");
        }
        // With `]` and `=` on lines of their own, 5.03 names the `=` line (#274).
        let e = with("").text("/T.HC", b"U0 F() {\nI64 b[\n]\n=\n{};\n}\n");
        let e = e.unwrap_err();
        assert_eq!(
            (e.line, &e.tok[..], e.parse_error),
            (4, &b"\"]\" "[..], true)
        );
    }

    #[test]
    fn abs_names() {
        let mut p = prs(&[]);
        p.push_file("/Kernel/Mem/X.HC".to_string(), b"").unwrap();
        assert_eq!(p.abs_name("Y.HC"), "/Kernel/Mem/Y.HC");
        assert_eq!(p.abs_name("../KStart.HC"), "/Kernel/KStart.HC");
        assert_eq!(p.abs_name("::/Adam/God/GodExt.HC"), "/Adam/God/GodExt.HC");
        assert_eq!(p.abs_name("~/HomeSys.HC"), "/Home/HomeSys.HC");
        assert_eq!(p.abs_name("/A.HC"), "/A.HC");
    }

    #[test]
    fn exe_assert_and_builtins() {
        let mut p = prs(&[]);
        let src = "#define __LINE__ #exe{StreamPrint(\"%d\",1);}\n\
                   a #exe {Cd(\"..\");}; #assert 1==2\nb __LINE__ #help_index \"x\" c";
        let t = toks(&mut p, src);
        assert_eq!(
            t,
            [id("a"), Tok::Op(b';'.into()), id("b"), Tok::I64(3), id("c")]
        );
        assert_eq!(p.exe.len(), 1);
        assert_eq!(p.warnings.len(), 1);
        assert_eq!(p.warnings[0].msg, "Assert Failed ");
    }
}
