//! Syntax tree. The original emits intermediate code while it parses; this tree holds
//! the same information for `hcbindgen` and for the back end of phase 2.
use crate::lex;
use crate::sym::{ClassId, FunId, GlblId, Ty};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Int(i64),
    Float(f64),
    Str(Vec<u8>),
    /// `$`: the code position, or the current offset inside a class body.
    Dollar,
    /// A local or global variable, or an exported assembler symbol.
    Var(Vec<u8>),
    /// `&Fun`
    FunAddr(Vec<u8>),
    /// Prefix `- ! ~ * &`, and `++`/`--` applied before the value is used.
    Unary(u16, Box<Expr>),
    /// Postfix `++`/`--`.
    Post(u16, Box<Expr>),
    Bin(u16, Box<Expr>, Box<Expr>),
    /// `a<b<c`: the left side is a comparison whose right operand is compared again,
    /// and both results are joined with `&&` (PrsExp.HC:225-230).
    Chain(u16, Box<Expr>, Box<Expr>),
    /// `.member` or `->member`.
    Member(Box<Expr>, Vec<u8>, bool),
    Index(Box<Expr>, Box<Expr>),
    /// A named function; `None` is an argument left to its default.
    Call(FunId, Vec<Option<Expr>>),
    /// A call through a function pointer.
    CallPtr(Box<Expr>, Vec<Option<Expr>>),
    /// Postfix typecast `x(Type)`: reinterprets, never converts.
    Cast(Box<Expr>, Ty),
}

/// A variable initialiser: an expression, or a `{}` list.
#[derive(Clone, Debug, PartialEq)]
pub enum Init {
    Expr(Expr),
    List(Vec<Init>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Empty,
    Expr(Expr),
    Block(Vec<Stmt>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    For(Box<Stmt>, Expr, Box<Stmt>, Box<Stmt>),
    /// `switch [x]` has no bounds check. Cases are statements of the body.
    Switch(bool, Expr, Vec<Stmt>),
    /// `case a:` or `case a...b:`, with the values computed. A bare `case:` is the
    /// previous value plus one (PrsStmt.HC:681-687).
    Case(i64, i64),
    Default,
    /// `start:` and `end:` around a group of cases (PrsStmt.HC:627-662).
    Start,
    End,
    Goto(Vec<u8>),
    Label(Vec<u8>),
    Return(Option<Expr>),
    Break,
    Try(Box<Stmt>, Box<Stmt>),
    Lock(Box<Stmt>),
    NoWarn(Vec<Vec<u8>>),
    /// A local variable: index into the function's members, and its initialiser.
    Local(usize, Option<Init>),
    /// `asm {}`, assembled. At global scope it is already placed.
    Asm(crate::asm::Blk),
    Fun(FunId),
    Glbl(GlblId),
    Class(ClassId),
    /// The source line of the next statement of a block, or of its closing `}`, for the
    /// function's line table (`CDbgInfo`, OptPass789A.HC:1075). Only inside functions.
    /// The flag: `PassTrace` was on when the statement began (`ICF_PASS_TRACE`).
    Line(u32, bool),
}

/// Text of an operator token, for printing.
pub fn op_str(op: u16) -> &'static str {
    const MULTI: [(u16, &str); 25] = [
        (lex::TK_PLUS_PLUS, "++"),
        (lex::TK_MINUS_MINUS, "--"),
        (lex::TK_DEREFERENCE, "->"),
        (lex::TK_DBL_COLON, "::"),
        (lex::TK_SHL, "<<"),
        (lex::TK_SHR, ">>"),
        (lex::TK_EQU_EQU, "=="),
        (lex::TK_NOT_EQU, "!="),
        (lex::TK_LESS_EQU, "<="),
        (lex::TK_GREATER_EQU, ">="),
        (lex::TK_AND_AND, "&&"),
        (lex::TK_OR_OR, "||"),
        (lex::TK_XOR_XOR, "^^"),
        (lex::TK_SHL_EQU, "<<="),
        (lex::TK_SHR_EQU, ">>="),
        (lex::TK_MUL_EQU, "*="),
        (lex::TK_DIV_EQU, "/="),
        (lex::TK_AND_EQU, "&="),
        (lex::TK_OR_EQU, "|="),
        (lex::TK_XOR_EQU, "^="),
        (lex::TK_ADD_EQU, "+="),
        (lex::TK_SUB_EQU, "-="),
        (lex::TK_MOD_EQU, "%="),
        (lex::TK_DOT_DOT, ".."),
        (lex::TK_ELLIPSIS, "..."),
    ];
    const ONE: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
    if let Some(&(_, s)) = MULTI.iter().find(|m| m.0 == op) {
        return s;
    }
    match ONE.bytes().position(|c| u16::from(c) == op) {
        Some(i) => &ONE[i..i + 1],
        None => "?",
    }
}

fn args(f: &mut fmt::Formatter, a: &[Option<Expr>]) -> fmt::Result {
    for x in a {
        match x {
            Some(e) => write!(f, " {e}")?,
            None => write!(f, " _")?,
        }
    }
    write!(f, ")")
}

/// S-expression form, used by the tests.
impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let s = |b: &[u8]| alloc::string::String::from_utf8_lossy(b).into_owned();
        match self {
            Expr::Int(i) => write!(f, "{i}"),
            Expr::Float(x) => write!(f, "{x:?}"),
            Expr::Str(b) => write!(f, "{:?}", s(b)),
            Expr::Dollar => write!(f, "$"),
            Expr::Var(n) => write!(f, "{}", s(n)),
            Expr::FunAddr(n) => write!(f, "&{}", s(n)),
            Expr::Unary(op, e) => write!(f, "({} {e})", op_str(*op)),
            Expr::Post(op, e) => write!(f, "({e} {})", op_str(*op)),
            Expr::Bin(op, a, b) => write!(f, "({} {a} {b})", op_str(*op)),
            Expr::Chain(op, a, b) => write!(f, "(chain {} {a} {b})", op_str(*op)),
            Expr::Member(e, m, arrow) => {
                write!(f, "({} {e} {})", if *arrow { "->" } else { "." }, s(m))
            }
            Expr::Index(a, b) => write!(f, "([] {a} {b})"),
            Expr::Call(id, a) => {
                write!(f, "(call #{id}")?;
                args(f, a)
            }
            Expr::CallPtr(e, a) => {
                write!(f, "(call {e}")?;
                args(f, a)
            }
            Expr::Cast(e, t) => write!(f, "(cast {e} #{}{})", t.class, "*".repeat(t.stars.into())),
        }
    }
}
