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
    /// Where it was declared, `FL:file,line` (`HashSrcFileSet`, KHashB.HC:154).
    pub src: Vec<u8>,
}

#[derive(Debug)]
pub struct Glbl {
    pub var: Member,
    pub link: Link,
    pub init: Option<Init>,
    /// As for `Fun::src`.
    pub src: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sym {
    Keyword(u8),
    /// A class or an internal type.
    Class(ClassId),
    Fun(FunId),
    Glbl(GlblId),
    Define(Vec<u8>),
    /// An exported assembler label (`HTT_EXPORT_SYS_SYM`) and its address; 0 when
    /// nothing was placed (no back end, or a symbol of an ahead-of-time module).
    Export(u64),
    /// An opcode, register or assembler keyword from `OpCodes.DD`.
    Asm,
}

/// What a name of `OpCodes.DD` is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AsmSym {
    /// `REGT_*` and the register number.
    Reg(u8, u8),
    /// `AKW_*`
    Kw(u8),
    /// Index into `Syms::opcodes`.
    Op(usize),
    /// A HolyC keyword, which `Syms::new` already knows.
    Keyword,
}

/// One encoding of an opcode (`CInst`, Kernel/KernelA.HH:1754-1764).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inst {
    pub opcode: Vec<u8>,
    /// `IEF_*`
    pub flags: u16,
    /// `/0` to `/7`, or `SV_*`.
    pub slash: u8,
    /// `OM_*`
    pub om: u8,
    /// `ARGT_*`
    pub arg1: u8,
    pub arg2: u8,
}

// Kernel/KernelA.HH:1737-1753.
pub const IEF_OP_SIZE16: u16 = 0x001;
pub const IEF_OP_SIZE32: u16 = 0x002;
pub const IEF_PLUS_OPCODE: u16 = 0x004;
pub const IEF_DONT_SWITCH_MODES: u16 = 0x008;
pub const IEF_DFT: u16 = 0x010;
pub const IEF_NOT_IN_64_BIT: u16 = 0x020;
pub const IEF_48_REX: u16 = 0x040;
pub const IEF_REX_ONLY_R8_R15: u16 = 0x080;
pub const IEF_REX_XOR_LIKE: u16 = 0x100;
pub const IEF_STI_LIKE: u16 = 0x200;
pub const IEF_ENDING_ZERO: u16 = 0x400;
pub const SV_R_REG: u8 = 8;
pub const SV_I_REG: u8 = 9;
pub const SV_NONE: u8 = 11;

/// `ST_ARG_TYPES`, Compiler/CInit.HC:227-234: the index is `ARGT_*`
/// (Kernel/KernelA.HH:1889-1951). Entry 38 is a blank the original never matches.
const ARG_TYPES: [&str; 56] = [
    "NONE", "REL8", "REL16", "REL32", "IMM8", "IMM16", "IMM32", "IMM64", "UIMM8", "UIMM16",
    "UIMM32", "UIMM64", "R8", "R16", "R32", "R64", "RM8", "RM16", "RM32", "RM64", "M8", "M16",
    "M32", "M64", "M1632", "M16N32", "M16N16", "M32N32", "MOFFS8", "MOFFS16", "MOFFS32", "MOFFS64",
    "AL", "AX", "EAX", "RAX", "CL", "DX", " ", "SREG", "SS", "DS", "ES", "FS", "GS", "CS", "ST0",
    "STI", "MM", "MM32", "MM64", "XMM", "XMM32", "XMM64", "XMM128", "XMM0",
];

impl Inst {
    /// `AsmPrsInsFlags`, Compiler/AsmInit.HC:1-48. Returns the token after the flags.
    fn flags(
        &mut self,
        l: &mut crate::lex::Lexer,
        mut t: crate::lex::Tok,
    ) -> Result<crate::lex::Tok, crate::lex::LexError> {
        use crate::lex::Tok;
        const OM: [&str; 8] = ["NO", "CB", "CW", "CD", "CP", "IB", "IW", "ID"];
        loop {
            match &t {
                Tok::Ident(n) => match OM.iter().position(|o| o.as_bytes() == &n[..]) {
                    Some(i) => self.om = i as u8,
                    None => return Ok(t),
                },
                Tok::I64(16) => self.flags |= IEF_OP_SIZE16,
                Tok::I64(32) => self.flags |= IEF_OP_SIZE32,
                Tok::Op(c) => {
                    let c = *c;
                    if c == u16::from(b'+') || c == u16::from(b'/') {
                        if c == u16::from(b'+') {
                            self.flags |= IEF_PLUS_OPCODE;
                        }
                        t = l.lex()?;
                        match &t {
                            Tok::I64(v @ 0..8) => self.slash = *v as u8,
                            Tok::Ident(n) if n == b"R" => self.slash = SV_R_REG,
                            Tok::Ident(n) if n == b"I" => self.slash = SV_I_REG,
                            _ => return Ok(t),
                        }
                    } else {
                        self.flags |= match u8::try_from(c).unwrap_or(0) {
                            b'!' => IEF_DONT_SWITCH_MODES,
                            b'&' => IEF_DFT,
                            b'%' => IEF_NOT_IN_64_BIT,
                            b'=' => IEF_48_REX,
                            b'`' => IEF_REX_ONLY_R8_R15,
                            b'^' => IEF_REX_XOR_LIKE,
                            b'*' => IEF_STI_LIKE,
                            b'$' => IEF_ENDING_ZERO,
                            _ => return Ok(t),
                        };
                    }
                }
                _ => return Ok(t),
            }
            t = l.lex()?;
        }
    }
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
pub const RT_I0: u8 = 2;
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
    /// In the kernel: the address of the running task's `CHashTable`. Symbols then live
    /// in `tables`, one layer per task table, and a lookup follows the tables' `next`
    /// links as `HashFind` does (Kernel/KHashA.HC:88-106), ending in layer 0.
    pub scope: Option<fn() -> u64>,
    tables: BTreeMap<u64, BTreeMap<Vec<u8>, Sym>>,
    /// Registers, assembler keywords and opcodes by name (the rest of `cmp.asm_hash`).
    pub asm: BTreeMap<Vec<u8>, AsmSym>,
    /// The encodings of each opcode; aliases share an entry.
    pub opcodes: Vec<Vec<Inst>>,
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
            scope: None,
            tables: BTreeMap::new(),
            asm: BTreeMap::new(),
            opcodes: Vec::new(),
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

    /// Loads `Compiler/OpCodes.DD` as `AsmHashLoad` does (Compiler/AsmInit.HC:50-209):
    /// registers, assembler keywords, and every opcode with all its encodings.
    /// Keywords and internal types keep their meaning.
    pub fn load_opcodes(&mut self, text: &[u8]) -> Result<(), crate::lex::LexError> {
        use crate::lex::{Lexer, Tok};
        const KINDS: [&str; 12] = [
            "NONE",
            "R8",
            "R16",
            "R32",
            "R64",
            "SEG",
            "FSTK",
            "MM",
            "XMM",
            "OPCODE",
            "KEYWORD",
            "ASM_KEYWORD",
        ];
        let mut l = Lexer::new(text);
        let op = |t: &Tok, c: u8| *t == Tok::Op(c.into());
        let mut t = l.lex()?;
        while t != Tok::Eof {
            let bad = |l: &Lexer, msg| crate::lex::LexError {
                line: l.line(),
                msg,
            };
            let Tok::Ident(kind) = &t else {
                return Err(bad(&l, "Expecting identifier at "));
            };
            let kind = KINDS.iter().position(|k| k.as_bytes() == &kind[..]);
            let (Some(kind @ 1..), Tok::Ident(name)) = (kind, l.lex()?) else {
                return Err(bad(&l, "Unknown Stmt"));
            };
            t = l.lex()?;
            let entry = if kind == 9 {
                let mut ins = Vec::new();
                while t != Tok::Eof && !op(&t, b';') && !op(&t, b':') {
                    let mut i = Inst {
                        slash: SV_NONE,
                        ..Inst::default()
                    };
                    while let Tok::I64(b) = t {
                        i.opcode.push(b as u8);
                        t = l.lex()?;
                    }
                    if op(&t, b',') {
                        t = l.lex()?;
                    } else if !op(&t, b';') {
                        return Err(bad(&l, "Expecting ',' at "));
                    }
                    t = i.flags(&mut l, t)?;
                    for arg in [&mut i.arg1, &mut i.arg2] {
                        let Tok::Ident(n) = &t else { break };
                        // `DefineMatch` gives -1 for an unknown name, stored in a U8.
                        *arg = ARG_TYPES
                            .iter()
                            .position(|a| a.as_bytes() == &n[..])
                            .map_or(255, |a| a as u8);
                        t = l.lex()?;
                    }
                    ins.push(i);
                }
                self.opcodes.push(ins);
                let entry = AsmSym::Op(self.opcodes.len() - 1);
                if op(&t, b':') {
                    // Aliases, up to the ';'.
                    loop {
                        t = l.lex()?;
                        let Tok::Ident(n) = &t else { break };
                        self.add_asm(n.clone(), entry);
                    }
                }
                entry
            } else {
                let Tok::I64(v) = t else {
                    return Err(bad(&l, "Expecting int at "));
                };
                t = l.lex()?;
                match kind {
                    10 => AsmSym::Keyword,
                    11 => AsmSym::Kw(v as u8),
                    _ => AsmSym::Reg(kind as u8, v as u8),
                }
            };
            self.add_asm(name, entry);
            if !op(&t, b';') {
                return Err(bad(&l, "Missing ';' at"));
            }
            t = l.lex()?;
        }
        Ok(())
    }

    fn add_asm(&mut self, name: Vec<u8>, entry: AsmSym) {
        self.layers[0].entry(name.clone()).or_insert(Sym::Asm);
        if entry != AsmSym::Keyword {
            self.asm.insert(name, entry);
        }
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
        let Some(scope) = self.scope else {
            return self.layers.iter().rev().find_map(|l| l.get(name));
        };
        let mut t = scope();
        while t != 0 {
            if let Some(s) = self.tables.get(&t).and_then(|l| l.get(name)) {
                return Some(s);
            }
            // SAFETY: a task's table and the tables it is chained to are alive while
            // the task runs.
            t = unsafe { (*(t as *const klib::hc::CHashTable)).next } as u64;
        }
        self.layers[0].get(name)
    }

    /// Looks in the innermost layer only (`HashSingleTableFind`).
    pub fn find_top(&self, name: &[u8]) -> Option<&Sym> {
        match self.scope {
            Some(scope) => self.tables.get(&scope()),
            None => self.layers.last(),
        }
        .and_then(|l| l.get(name))
    }

    /// `HashAdd`: a new entry hides an older one of the same name.
    pub fn add(&mut self, name: Vec<u8>, sym: Sym) {
        let l = match self.scope {
            Some(scope) => Some(self.tables.entry(scope()).or_default()),
            None => self.layers.last_mut(),
        };
        if let Some(l) = l {
            l.insert(name, sym);
        }
    }

    /// Forgets the symbols of a task table that is being deleted.
    pub fn drop_table(&mut self, table: u64) {
        self.tables.remove(&table);
    }

    /// Names an ahead-of-time module exports: its functions, global variables and
    /// exported labels. `Load` adds them to the loading task's table as
    /// `HTT_EXPORT_SYS_SYM` (Kernel/KLoad.HC:181).
    pub fn exports(&self) -> Vec<Vec<u8>> {
        self.globals()
            .filter(|(_, s)| matches!(s, Sym::Export(_) | Sym::Fun(_) | Sym::Glbl(_)))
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
