//! Symbol table: the chained hash tables of the original (`CHashTable`, `HashFind`,
//! Kernel/KHashA.HC:88-106) as a stack of layers, plus the classes, functions and
//! global variables the parser declares.
use crate::ast::{Expr, Init, Stmt};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

pub type ClassId = usize;
pub type FunId = usize;
pub type GlblId = usize;

/// A class with a pointer depth. The original keeps one `CHashClass` per depth
/// (`PrsLib.HC:40-77`); here the depth is a field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ty {
    pub class: ClassId,
    pub stars: u8,
}

/// Register request of a variable (`reg`, `noreg`), PrsVar.HC:452-519.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reg {
    Undef,
    Alloc,
    None,
    Named(u8),
}

/// Default value of a function argument.
#[derive(Clone, Debug, PartialEq)]
pub enum Dft {
    Expr(Expr),
    /// `lastclass`: the class name of the previous argument (PrsVar.HC:631).
    LastClass,
}

/// A class member, function argument, local or global variable (`CMemberLst`).
#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub name: Vec<u8>,
    pub ty: Ty,
    /// Array dimensions, outermost first; empty if not an array. 0 is `[]`.
    pub dims: Vec<i64>,
    /// Signature, for a function pointer.
    pub fun: Option<FunId>,
    pub offset: i64,
    pub size: i64,
    pub reg: Reg,
    pub dft: Option<Dft>,
    /// Member metadata: a name followed by a string or an expression (PrsVar.HC:675-687).
    pub meta: Vec<(Vec<u8>, Init)>,
    pub is_static: bool,
    /// The `...` arguments `argc` and `argv` (PrsVar.HC:373-406).
    pub dot_dot_dot: bool,
}

impl Member {
    pub fn new(name: Vec<u8>, ty: Ty) -> Self {
        Member {
            name,
            ty,
            dims: Vec::new(),
            fun: None,
            offset: 0,
            size: 0,
            reg: Reg::Undef,
            dft: None,
            meta: Vec::new(),
            is_static: false,
            dot_dot_dot: false,
        }
    }

    /// `dim.total_cnt`: the number of elements. Sizes wrap like the original's I64 math.
    pub fn count(&self) -> i64 {
        self.dims.iter().fold(1, |a: i64, &d| a.wrapping_mul(d))
    }
}

#[derive(Debug)]
pub struct Class {
    pub name: Vec<u8>,
    pub size: i64,
    /// Bytes before offset 0, from a negative `$=` (PrsVar.HC:435).
    pub neg_offset: i64,
    pub members: Vec<Member>,
    pub base: Option<ClassId>,
    /// `RT_*` of an internal type; `None` for a class.
    pub raw: Option<u8>,
    /// The type a typed union stands for as a whole (`I64i union I64`).
    pub fwd: Option<Ty>,
    pub is_extern: bool,
    pub is_union: bool,
}

/// How a function or global variable is bound (PrsStmt.HC:996-1062).
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Normal,
    Extern,
    /// `_extern SYM`: bound to an exported assembler symbol.
    UExtern(Vec<u8>),
    Import,
    /// `_import NAME`
    UImport(Vec<u8>),
    /// `_intern IC`: an intermediate-code operation.
    Intern(i64),
}

#[derive(Debug)]
pub struct Fun {
    pub name: Vec<u8>,
    pub ret: Ty,
    /// Arguments first (`arg_cnt` of them), then `argc` and `argv` for `...`, then locals.
    pub members: Vec<Member>,
    pub arg_cnt: usize,
    pub varargs: bool,
    /// `FSF_*` flags: public, interrupt, haserrcode, argpop, noargpop.
    pub flags: u32,
    pub link: Link,
    pub body: Option<Stmt>,
    /// Running size of the argument area or of the locals while they are declared.
    pub size: i64,
}

#[derive(Debug)]
pub struct Glbl {
    pub var: Member,
    pub link: Link,
    pub init: Option<Init>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sym {
    Keyword(u8),
    /// A class or an internal type.
    Class(ClassId),
    Fun(FunId),
    Glbl(GlblId),
    Define(Vec<u8>),
    /// An exported assembler label (`HTT_EXPORT_SYS_SYM`).
    Export,
    /// An opcode, register or assembler keyword from `OpCodes.DD`.
    Asm,
}

// Function and storage flags. The names follow `FSF_*` (Compiler/CompilerA.HH); the values are our own.
pub const FSF_PUBLIC: u32 = 1 << 0;
pub const FSF_INTERRUPT: u32 = 1 << 1;
pub const FSF_HASERRCODE: u32 = 1 << 2;
pub const FSF_ARGPOP: u32 = 1 << 3;
pub const FSF_NOARGPOP: u32 = 1 << 4;
pub const FSF_STATIC: u32 = 1 << 5;
pub const FSF_ASM: u32 = 1 << 6;

// Keywords, Compiler/OpCodes.DD:140-187.
pub const KW_INCLUDE: u8 = 0;
pub const KW_DEFINE: u8 = 1;
pub const KW_UNION: u8 = 2;
pub const KW_CATCH: u8 = 3;
pub const KW_CLASS: u8 = 4;
pub const KW_TRY: u8 = 5;
pub const KW_IF: u8 = 6;
pub const KW_ELSE: u8 = 7;
pub const KW_FOR: u8 = 8;
pub const KW_WHILE: u8 = 9;
pub const KW_EXTERN: u8 = 10;
pub const KW__EXTERN: u8 = 11;
pub const KW_RETURN: u8 = 12;
pub const KW_SIZEOF: u8 = 13;
pub const KW__INTERN: u8 = 14;
pub const KW_DO: u8 = 15;
pub const KW_ASM: u8 = 16;
pub const KW_GOTO: u8 = 17;
pub const KW_EXE: u8 = 18;
pub const KW_BREAK: u8 = 19;
pub const KW_SWITCH: u8 = 20;
pub const KW_START: u8 = 21;
pub const KW_END: u8 = 22;
pub const KW_CASE: u8 = 23;
pub const KW_DEFAULT: u8 = 24;
pub const KW_PUBLIC: u8 = 25;
pub const KW_OFFSET: u8 = 26;
pub const KW_IMPORT: u8 = 27;
pub const KW__IMPORT: u8 = 28;
pub const KW_IFDEF: u8 = 29;
pub const KW_IFNDEF: u8 = 30;
pub const KW_IFAOT: u8 = 31;
pub const KW_IFJIT: u8 = 32;
pub const KW_ENDIF: u8 = 33;
pub const KW_ASSERT: u8 = 34;
pub const KW_REG: u8 = 35;
pub const KW_NOREG: u8 = 36;
pub const KW_LASTCLASS: u8 = 37;
pub const KW_NO_WARN: u8 = 38;
pub const KW_HELP_INDEX: u8 = 39;
pub const KW_HELP_FILE: u8 = 40;
pub const KW_STATIC: u8 = 41;
pub const KW_LOCK: u8 = 42;
pub const KW_DEFINED: u8 = 43;
pub const KW_INTERRUPT: u8 = 44;
pub const KW_HASERRCODE: u8 = 45;
pub const KW_ARGPOP: u8 = 46;
pub const KW_NOARGPOP: u8 = 47;

const KEYWORDS: [&str; 48] = [
    "include",
    "define",
    "union",
    "catch",
    "class",
    "try",
    "if",
    "else",
    "for",
    "while",
    "extern",
    "_extern",
    "return",
    "sizeof",
    "_intern",
    "do",
    "asm",
    "goto",
    "exe",
    "break",
    "switch",
    "start",
    "end",
    "case",
    "default",
    "public",
    "offset",
    "import",
    "_import",
    "ifdef",
    "ifndef",
    "ifaot",
    "ifjit",
    "endif",
    "assert",
    "reg",
    "noreg",
    "lastclass",
    "no_warn",
    "help_index",
    "help_file",
    "static",
    "lock",
    "defined",
    "interrupt",
    "haserrcode",
    "argpop",
    "noargpop",
];

// Raw types, Kernel/KernelA.HH:1564-1578.
pub const RT_I8: u8 = 4;
pub const RT_U8: u8 = 5;
pub const RT_I64: u8 = 10;
pub const RT_F64: u8 = 14;

/// `internal_types_table`, Compiler/CInit.HC:6-14: raw type, size, name.
const INTERNAL_TYPES: [(u8, i64, &str); 17] = [
    (2, 0, "I0i"),
    (2, 0, "I0"),
    (3, 0, "U0i"),
    (3, 0, "U0"),
    (4, 1, "I8i"),
    (4, 1, "I8"),
    (4, 1, "Bool"),
    (5, 1, "U8i"),
    (5, 1, "U8"),
    (6, 2, "I16i"),
    (7, 2, "U16i"),
    (8, 4, "I32i"),
    (9, 4, "U32i"),
    (10, 8, "I64i"),
    (11, 8, "U64i"),
    (14, 8, "F64i"),
    (14, 8, "F64"),
];

/// `ST_U64_REGS`, Compiler/CInit.HC:222, for `reg RSI` and the like.
pub const U64_REGS: [&str; 16] = [
    "RAX", "RCX", "RDX", "RBX", "RSP", "RBP", "RSI", "RDI", "R8", "R9", "R10", "R11", "R12", "R13",
    "R14", "R15",
];

pub struct Syms {
    pub classes: Vec<Class>,
    pub funs: Vec<Fun>,
    pub glbls: Vec<Glbl>,
    /// Innermost last. Layer 0 holds the keywords and internal types (`cmp.asm_hash`).
    layers: Vec<BTreeMap<Vec<u8>, Sym>>,
}

impl Default for Syms {
    fn default() -> Self {
        Self::new()
    }
}

impl Syms {
    pub fn new() -> Self {
        let mut s = Syms {
            classes: Vec::new(),
            funs: Vec::new(),
            glbls: Vec::new(),
            layers: alloc::vec![BTreeMap::new()],
        };
        for (i, k) in KEYWORDS.iter().enumerate() {
            s.add(k.as_bytes().to_vec(), Sym::Keyword(i as u8));
        }
        for (raw, size, name) in INTERNAL_TYPES {
            let id = s.new_class(name.as_bytes().to_vec());
            s.classes[id].raw = Some(raw);
            s.classes[id].size = size;
            s.add(name.as_bytes().to_vec(), Sym::Class(id));
        }
        s.layers.push(BTreeMap::new());
        s
    }

    /// Adds the names declared in `Compiler/OpCodes.DD`, as `AsmHashLoad` does
    /// (Compiler/AsmInit.HC:50-209). Keywords and internal types keep their meaning.
    pub fn load_opcodes(&mut self, text: &[u8]) -> Result<(), crate::lex::LexError> {
        use crate::lex::{Lexer, Tok};
        let mut l = Lexer::new(text);
        let mut names = Vec::new();
        let mut want_name = true;
        loop {
            match l.lex()? {
                Tok::Eof => break,
                Tok::Ident(_) if want_name => {
                    // The statement kind is ignored; the next identifier is the name.
                    if let Tok::Ident(name) = l.lex()? {
                        names.push(name);
                    }
                    want_name = false;
                }
                Tok::Op(c) if c == u16::from(b':') && !want_name => {
                    // Aliases of an opcode, up to the ';'.
                    while let Tok::Ident(n) = l.lex()? {
                        names.push(n);
                    }
                    want_name = true;
                }
                Tok::Op(c) if c == u16::from(b';') => want_name = true,
                _ => {}
            }
        }
        for n in names {
            self.layers[0].entry(n).or_insert(Sym::Asm);
        }
        Ok(())
    }

    /// The class of an internal type by raw type; the last one registered wins,
    /// as with `cmp.internal_types` (AsmInit.HC:206).
    pub fn internal(&self, raw: u8) -> Ty {
        let class = (0..INTERNAL_TYPES.len())
            .rev()
            .find(|&i| self.classes[i].raw == Some(raw))
            .unwrap_or(0);
        Ty { class, stars: 0 }
    }

    pub fn new_class(&mut self, name: Vec<u8>) -> ClassId {
        self.classes.push(Class {
            name,
            size: 0,
            neg_offset: 0,
            members: Vec::new(),
            base: None,
            raw: None,
            fwd: None,
            is_extern: false,
            is_union: false,
        });
        self.classes.len() - 1
    }

    pub fn find(&self, name: &[u8]) -> Option<&Sym> {
        self.layers.iter().rev().find_map(|l| l.get(name))
    }

    /// Looks in the innermost layer only (`HashSingleTableFind`).
    pub fn find_top(&self, name: &[u8]) -> Option<&Sym> {
        self.layers.last().and_then(|l| l.get(name))
    }

    /// `HashAdd`: a new entry hides an older one of the same name.
    pub fn add(&mut self, name: Vec<u8>, sym: Sym) {
        if let Some(l) = self.layers.last_mut() {
            l.insert(name, sym);
        }
    }

    /// Names an ahead-of-time module exports: its functions, global variables and
    /// exported labels. `Load` adds them to the loading task's table as
    /// `HTT_EXPORT_SYS_SYM` (Kernel/KLoad.HC:181).
    pub fn exports(&self) -> Vec<Vec<u8>> {
        self.globals()
            .filter(|(_, s)| matches!(s, Sym::Export | Sym::Fun(_) | Sym::Glbl(_)))
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// The names declared at global scope, in name order.
    pub fn globals(&self) -> impl Iterator<Item = (&Vec<u8>, &Sym)> {
        self.layers[1].iter()
    }

    /// A task's own table on top of its parent's, as for a program run from the command line.
    pub fn push_layer(&mut self) {
        self.layers.push(BTreeMap::new());
    }

    pub fn pop_layer(&mut self) {
        if self.layers.len() > 2 {
            self.layers.pop();
        }
    }

    pub fn class_of(&self, name: &[u8]) -> Option<ClassId> {
        match self.find(name) {
            Some(Sym::Class(c)) => Some(*c),
            _ => None,
        }
    }

    /// `OptClassFwd`: follow typed unions to the type they stand for.
    pub fn fwd(&self, mut ty: Ty) -> Ty {
        while ty.stars == 0 {
            match self.classes[ty.class].fwd {
                Some(f) => ty = f,
                None => break,
            }
        }
        ty
    }

    /// Size of one value of `ty`; every pointer is 8 bytes.
    pub fn size(&self, ty: Ty) -> i64 {
        if ty.stars > 0 {
            8
        } else {
            self.classes[ty.class].size
        }
    }

    /// `MemberFind`: a member of `class` or of one of its base classes.
    pub fn member(&self, mut class: ClassId, name: &[u8]) -> Option<&Member> {
        loop {
            let c = &self.classes[class];
            if let Some(m) = c.members.iter().rev().find(|m| m.name == name) {
                return Some(m);
            }
            class = c.base?;
        }
    }
}
