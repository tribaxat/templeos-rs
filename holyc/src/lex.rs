//! HolyC lexer: a port of the plain-text path of `Lex`, Compiler/Lex.HC:441-1195.
//! Input is a stack of frames (files and `#define` bodies, `CLexFile`). Directives are
//! handled one level up, in `prs.rs`; here `#` comes out as a token.
use alloc::string::String;
use alloc::vec::Vec;

/// The name of text that is not a file, `#define` bodies and `#exe` blocks:
/// `blkdev.tmp_filename` as `LexIncludeStr` copies it, not made absolute (Lex.HC:300).
pub const TMP: &str = "~/Tmp.DD.Z";

// Multi-character tokens use the original codes (Kernel/KernelA.HH:2088-2119).
// A one-character token is its ASCII code.
pub const TK_PLUS_PLUS: u16 = 0x105;
pub const TK_MINUS_MINUS: u16 = 0x106;
pub const TK_DEREFERENCE: u16 = 0x107;
pub const TK_DBL_COLON: u16 = 0x108;
pub const TK_SHL: u16 = 0x109;
pub const TK_SHR: u16 = 0x10A;
pub const TK_EQU_EQU: u16 = 0x10B;
pub const TK_NOT_EQU: u16 = 0x10C;
pub const TK_LESS_EQU: u16 = 0x10D;
pub const TK_GREATER_EQU: u16 = 0x10E;
pub const TK_AND_AND: u16 = 0x10F;
pub const TK_OR_OR: u16 = 0x110;
pub const TK_XOR_XOR: u16 = 0x111;
pub const TK_SHL_EQU: u16 = 0x112;
pub const TK_SHR_EQU: u16 = 0x113;
pub const TK_MUL_EQU: u16 = 0x114;
pub const TK_DIV_EQU: u16 = 0x115;
pub const TK_AND_EQU: u16 = 0x116;
pub const TK_OR_EQU: u16 = 0x117;
pub const TK_XOR_EQU: u16 = 0x118;
pub const TK_ADD_EQU: u16 = 0x119;
pub const TK_SUB_EQU: u16 = 0x11A;
pub const TK_MOD_EQU: u16 = 0x122;
pub const TK_DOT_DOT: u16 = 0x123;
pub const TK_ELLIPSIS: u16 = 0x124;
// Returned for nested directives while an `#if` expression is read (`CCF_IN_IF`).
pub const TK_IF: u16 = 0x11B;
pub const TK_IFDEF: u16 = 0x11C;
pub const TK_IFNDEF: u16 = 0x11D;
pub const TK_IFAOT: u16 = 0x11E;
pub const TK_IFJIT: u16 = 0x11F;
pub const TK_ENDIF: u16 = 0x120;
pub const TK_ELSE: u16 = 0x121;

pub const STR_LEN: usize = 144; // Kernel/KernelA.HH:41

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Eof,
    /// Bytes, because 128-255 are identifier characters.
    Ident(Vec<u8>),
    /// Without the terminating NUL the original stores.
    Str(Vec<u8>),
    I64(i64),
    /// Up to 8 bytes, first character in the low byte.
    Char(u64),
    F64(f64),
    Op(u16),
    /// `$IB,...,BI=n$`: the bytes of binary record n.
    InsBin(u32),
    /// `$IS,...,BI=n$`: the size of binary record n.
    InsBinSize(u32),
}

#[derive(Debug, PartialEq)]
pub struct LexError {
    pub line: usize,
    pub msg: &'static str,
}

/// What a `$` outside a string turned out to be.
enum Doc {
    /// `$$`
    Dollar,
    /// The text ended inside the command.
    End,
    /// `$IB...$` or `$IS...$`
    Tok(Tok),
    /// `$SY,n$`: shifted text, which is part of an identifier.
    Script(u8),
    /// Any other command.
    Skip,
}

/// One input on the include stack (`CLexFile`).
struct Frame {
    text: Vec<u8>,
    pos: usize,
    line: usize,
    /// Absolute name for a file, empty for a `#define` body.
    name: String,
    bins: Vec<(u32, Vec<u8>)>,
    /// Character pushed back when the next frame was pushed (`last_U16`, LexLib.HC:1).
    saved: u8,
}

pub struct Lexer {
    frames: Vec<Frame>,
    /// Files whose text has been read to the end, in order.
    pub done: Vec<String>,
    /// The last file read to its end. 5.03 never pops a compile's own file (Lex.HC:218), so
    /// an error past its end still names it.
    ended: Option<Frame>,
    /// Last character returned, and whether `getc` returns it again (`CCF_USE_LAST_U16`).
    last: u8,
    use_last: bool,
    last_was_dot: bool,
    /// A token found while an identifier was read, returned next.
    pending: Option<Tok>,
}

fn hex(c: u8) -> Option<i64> {
    (c as char).to_digit(16).map(i64::from)
}

fn digit(c: u8) -> Option<i64> {
    c.is_ascii_digit().then(|| i64::from(c - b'0'))
}

/// `i*Pow10I64(n)` (Compiler/Lex.HC:579-600), with the original's x87 powers of ten.
fn scale(i: i64, n: i64) -> f64 {
    i as f64 * klib::pow10_i64(n)
}

/// The record number in the body of a `$IB,"<1>",BI=1$` or `$IS...$` command.
// shortcut: BP="file,num" (a record kept in another file, used once in Demo/Graphics/SpritePutExt.HC)
// is ignored; carry it in the token when the code generator inserts binaries.
fn ins_bin(body: &[u8]) -> Option<Tok> {
    let at = body.windows(3).position(|w| w == b"BI=")? + 3;
    let n = body[at..]
        .iter()
        .map_while(|&c| digit(c))
        .fold(0u32, |n, d| n.wrapping_mul(10).wrapping_add(d as u32));
    match body.get(..2)? {
        b"IB" => Some(Tok::InsBin(n)),
        b"IS" => Some(Tok::InsBinSize(n)),
        _ => None,
    }
}

/// The tag text of a DolDoc command body: its first argument or `T=` when that is a
/// string, read as `PrsDollarCmd` reads it with `LexExtStr` (Adam/DolDoc/DocPlain.HC:310-336).
// shortcut: the "[X] ", "[...]" and "+] " decorations of check boxes, lists and trees are
// left out; none is in a LIST block of the tree.
fn cmd_tag(body: &[u8]) -> Vec<u8> {
    let mut l = Lexer::new(body);
    let (comma, eq) = (Tok::Op(b','.into()), Tok::Op(b'='.into()));
    let (mut prev, mut prev2, mut commas) = (Tok::Eof, Tok::Eof, 0);
    loop {
        match l.lex() {
            Ok(Tok::Str(s)) if commas == 1 && prev == comma => return s,
            Ok(Tok::Str(s)) if prev == eq && prev2 == Tok::Ident(b"T".to_vec()) => return s,
            Ok(Tok::Eof) | Err(_) => return Vec::new(),
            Ok(t) => {
                commas += usize::from(t == comma);
                (prev2, prev) = (prev, t);
            }
        }
    }
}

impl Lexer {
    /// A lexer over plain text with no binary records.
    pub fn new(text: &[u8]) -> Self {
        let mut l = Lexer {
            frames: Vec::new(),
            done: Vec::new(),
            ended: None,
            last: 0,
            use_last: false,
            last_was_dot: false,
            pending: None,
        };
        l.push(String::new(), text.to_vec(), Vec::new());
        l
    }

    /// `LexIncludeStr`: continue with `text`, then return to the current input.
    /// An empty `name` marks a `#define` body.
    pub fn push(&mut self, name: String, text: Vec<u8>, bins: Vec<(u32, Vec<u8>)>) {
        if let Some(f) = self.frames.last_mut() {
            f.saved = if core::mem::take(&mut self.use_last) {
                self.last
            } else {
                0
            };
        }
        self.frames.push(Frame {
            text,
            pos: 0,
            line: 1,
            name,
            bins,
            saved: 0,
        });
    }

    /// Number of open inputs.
    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    /// Drops every input except the outermost, after an error.
    pub fn reset(&mut self) {
        self.frames.truncate(1);
        self.use_last = false;
        self.pending = None;
        self.last_was_dot = false;
    }

    /// The innermost input and its line, for messages (`lex_include_stk`). A `#define`
    /// body is named `TMP`, as `LexIncludeStr` names it (Lex.HC:300).
    pub fn pos(&self) -> (&str, usize) {
        self.file().map_or(("", 0), |f| {
            (if f.name.is_empty() { TMP } else { &f.name }, f.line)
        })
    }

    /// The innermost input, else the last file read to its end, else the outermost input.
    /// The outermost input of `new` is unnamed, and 5.03 has no such frame.
    fn file(&self) -> Option<&Frame> {
        let f = self
            .frames
            .last()
            .filter(|f| self.frames.len() > 1 || !f.name.is_empty());
        f.or(self.ended.as_ref()).or(self.frames.first())
    }

    /// The line of the innermost input that is not a `#define` body, for statement line
    /// markers: `last_line_num` is taken before a body is pushed (Lex.HC:447,
    /// PrsLib.HC:94); a statement that starts with a body's token keeps the file's line
    /// (reference machine, 2026-12-10).
    pub fn stmt_line(&self) -> usize {
        let f = self.frames.iter().rev().find(|f| !f.name.is_empty());
        f.or(self.ended.as_ref())
            .or(self.frames.first())
            .map_or(0, |f| f.line)
    }

    /// The text of the innermost file, as `pos` names it.
    fn file_text(&self) -> &[u8] {
        self.file().map_or(&[][..], |f| &f.text[..])
    }

    /// Byte offset of 1-based `line` in the innermost file, for `line_text`; the end past it.
    pub fn line_offset(&self, line: usize) -> usize {
        let text = self.file_text();
        let mut ends = text.iter().enumerate().filter(|(_, c)| **c == b'\n');
        let start = |n: usize| match n {
            0 => Some(0),
            n => ends.nth(n - 1).map(|(i, _)| i + 1),
        };
        line.checked_sub(1).and_then(start).unwrap_or(text.len())
    }

    /// The line of the innermost file at byte offset `*off`, which moves to the next line,
    /// as `DocPutLine` prints it (Adam/DolDoc/DocPutS.HC:272): each entry's tag text with
    /// `$` doubled, so a `$$` stays `$$$$` and `$LK,"Snd",A="MN:Snd"$` gives `Snd`
    /// (checked on 5.03), without line end or cursor marks. Empty past the end.
    pub fn line_text(&self, off: &mut usize) -> Vec<u8> {
        let rest = self.file_text().get(*off..).unwrap_or(&[]);
        let l = rest.split(|&c| c == b'\n').next();
        *off += rest
            .iter()
            .position(|&c| c == b'\n')
            .map_or(rest.len(), |i| i + 1);
        let mut out = Vec::new();
        let mut put = |c: u8| match c {
            b'$' => out.extend_from_slice(b"$$"),
            b'\r' | 5 => {}
            31 => out.push(b' '),
            c => out.push(c),
        };
        // Even parts are text, odd ones commands; an empty command is a `$$`.
        for (i, part) in l.unwrap_or(&[]).split(|&c| c == b'$').enumerate() {
            if i % 2 == 0 {
                part.iter().for_each(|&c| put(c));
            } else if part.is_empty() {
                put(b'$');
                put(b'$');
            } else {
                cmd_tag(part).into_iter().for_each(&mut put);
            }
        }
        out
    }

    /// The line the original's `line_start` is on, for `LIST`: a newline that ended the
    /// last token and was given back counts as read, as `LexGetChar` moves `line_start`
    /// when it reads one (Lex.HC; checked on 5.03 with a `NOLIST` at a line's end).
    pub fn line_start(&self) -> usize {
        self.pos().1 + usize::from(self.use_last && self.last == b'\n')
    }

    /// The position `LexPutPos` names after an error (Compiler/CExcept.HC:50). 5.03's `Lex`
    /// ends by reading the character after the token and giving it back (Lex.HC:1192), and
    /// a newline given back stays counted, so a token at a line's end names the next line
    /// (reference machine, 2026-12-10, #282).
    pub fn put_pos(&self) -> (&str, usize) {
        let (name, line) = self.pos();
        let next = self
            .frames
            .last()
            .filter(|f| self.file().is_some_and(|g| core::ptr::eq(*f, g)))
            .and_then(|f| {
                if self.use_last {
                    Some(self.last)
                } else {
                    f.text.get(f.pos).copied()
                }
            });
        (name, line + usize::from(next == Some(b'\n')))
    }

    /// True while a `#define` body is being read (`LFSF_DEFINE`).
    pub fn in_define(&self) -> bool {
        self.frames.len() > 1 && self.frames.last().is_some_and(|f| f.name.is_empty())
    }

    /// 1-based line of the next character in the innermost input.
    pub fn line(&self) -> usize {
        self.frames.last().map_or(0, |f| f.line)
    }

    /// The data of binary record `n` of the innermost file; empty if there is none,
    /// as `LexGetChar` gives an empty string for a missing record (Lex.HC:164).
    pub fn bin(&self, n: u32) -> Vec<u8> {
        let f = self.frames.iter().rev().find(|f| !f.name.is_empty());
        f.and_then(|f| f.bins.iter().find(|b| b.0 == n))
            .map_or(Vec::new(), |b| b.1.clone())
    }

    /// `LexGetChar`: 0 at the end of the outermost input, and that end is never passed.
    /// The end of an inner input pops it (Lex.HC:217-223).
    pub fn getc(&mut self) -> u8 {
        if core::mem::take(&mut self.use_last) {
            self.count_line(self.last, 1);
            return self.last;
        }
        loop {
            let Some(f) = self.frames.last_mut() else {
                return 0;
            };
            match f.text.get(f.pos).copied().unwrap_or(0) {
                0 => {
                    if self.frames.len() == 1 {
                        self.last = 0;
                        return 0;
                    }
                    if let Some(f) = self.frames.pop().filter(|f| !f.name.is_empty()) {
                        self.done.push(f.name.clone());
                        self.ended = Some(f);
                    }
                    if let Some(c) = self
                        .frames
                        .last_mut()
                        .map(|f| core::mem::take(&mut f.saved))
                        && c != 0
                    {
                        self.last = c;
                        self.count_line(c, 1);
                        return c;
                    }
                }
                5 => f.pos += 1, // CH_CURSOR
                c => {
                    f.pos += 1;
                    if c == b'\n' {
                        f.line += 1;
                    }
                    self.last = if c == 31 { b' ' } else { c }; // CH_SHIFT_SPACE
                    return self.last;
                }
            }
        }
    }

    /// `CCF_USE_LAST_U16`: give back the character `getc` just returned.
    pub fn unget(&mut self, c: u8) {
        if c != 0 {
            self.use_last = true;
            self.count_line(c, -1);
        }
    }

    /// Keeps `line` at the line of the next character across `unget`.
    fn count_line(&mut self, c: u8, d: isize) {
        if c == b'\n'
            && let Some(f) = self.frames.last_mut()
        {
            f.line = f.line.saturating_add_signed(d);
        }
    }

    fn err<T>(&self, msg: &'static str) -> Result<T, LexError> {
        Err(LexError {
            line: self.line(),
            msg,
        })
    }

    /// The part after a backslash. Returns the value and the last character read,
    /// which the character-constant loop tests afterwards (Lex.HC:641-681).
    fn escape(&mut self) -> (u8, u8) {
        let ch = self.getc();
        let v = match ch {
            b'0' => 0,
            b'\'' | b'`' | b'\\' | b'"' => ch,
            b'd' => b'$',
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'x' | b'X' => {
                let (mut v, mut last) = (0, ch);
                for _ in 0..2 {
                    last = self.getc().to_ascii_uppercase();
                    match hex(last) {
                        Some(d) => v = v << 4 | d,
                        None => {
                            self.unget(last);
                            break;
                        }
                    }
                }
                return (v as u8, last);
            }
            _ => {
                self.unget(ch);
                b'\\'
            }
        };
        (v, ch)
    }

    /// `LexInStr`, Lex.HC:367.
    fn string(&mut self) -> Vec<u8> {
        let mut s = Vec::new();
        loop {
            match self.getc() {
                0 | b'"' => return s,
                b'\\' => s.push(self.escape().0),
                b'$' => {
                    s.push(b'$');
                    let mut c = self.getc();
                    if c != b'$' {
                        // A DolDoc command: in document mode it reaches the string whole,
                        // quotes included (LexDollar, Lex.HC:93-105).
                        while c != 0 && c != b'$' {
                            s.push(c);
                            c = self.getc();
                        }
                        if c != 0 {
                            s.push(c);
                        }
                    }
                }
                c => s.push(c),
            }
        }
    }

    /// Lex.HC:634-685.
    fn char_const(&mut self) -> Result<Tok, LexError> {
        let (mut k, mut ch) = (0u64, 0);
        for j in 0..8 {
            ch = self.getc();
            if ch == 0 || ch == b'\'' {
                break;
            }
            let b = match ch {
                b'\\' => {
                    let (v, last) = self.escape();
                    ch = last;
                    v
                }
                b'$' => {
                    ch = self.getc();
                    if ch != b'$' {
                        self.unget(ch);
                    }
                    b'$'
                }
                c => c,
            };
            k |= u64::from(b) << (8 * j);
        }
        if ch != b'\'' {
            ch = self.getc();
            if ch != 0 && ch != b'\'' {
                return self.err("Char const limited to 8 chars");
            }
        }
        Ok(Tok::Char(k))
    }

    /// Lex.HC:517-569. `first` is a decimal digit.
    fn number(&mut self, first: u8) -> Tok {
        let mut i = i64::from(first - b'0');
        let mut ch = self.getc();
        match ch.to_ascii_uppercase() {
            b'X' => loop {
                ch = self.getc();
                match hex(ch) {
                    Some(d) => i = i << 4 | d,
                    None => break,
                }
            },
            b'B' => loop {
                ch = self.getc();
                match ch {
                    b'0' | b'1' => i = i << 1 | i64::from(ch - b'0'),
                    _ => break,
                }
            },
            _ => {
                while let Some(d) = digit(ch) {
                    i = i.wrapping_mul(10).wrapping_add(d);
                    ch = self.getc();
                }
                if ch == b'.' {
                    ch = self.getc();
                    if ch == b'.' {
                        self.last_was_dot = true; // "1..." is an integer and a range
                    } else {
                        return self.float(i, ch);
                    }
                } else if ch == b'e' || ch == b'E' {
                    return self.float(i, ch);
                }
            }
        }
        self.unget(ch);
        Tok::I64(i)
    }

    /// `lex_float_start`, Lex.HC:570-606: digits after the point, then an optional exponent.
    fn float(&mut self, mut i: i64, mut ch: u8) -> Tok {
        let mut k = 0i64;
        while let Some(d) = digit(ch) {
            i = i.wrapping_mul(10).wrapping_add(d);
            k += 1;
            ch = self.getc();
        }
        let mut exp = 0i64;
        if ch == b'e' || ch == b'E' {
            ch = self.getc();
            let neg = ch == b'-';
            if neg {
                ch = self.getc();
            }
            while let Some(d) = digit(ch) {
                exp = exp.wrapping_mul(10).wrapping_add(d);
                ch = self.getc();
            }
            if neg {
                exp = exp.wrapping_neg();
            }
        }
        self.unget(ch);
        Tok::F64(scale(i, exp.wrapping_sub(k)))
    }

    fn dot_dot(&mut self) -> Tok {
        let c = self.getc();
        if c == b'.' {
            return Tok::Op(TK_ELLIPSIS);
        }
        self.unget(c);
        Tok::Op(TK_DOT_DOT)
    }

    /// Skips a nested comment; false if the text ends inside it (Lex.HC:1123-1145).
    fn block_comment(&mut self) -> bool {
        let mut depth = 1;
        while depth > 0 {
            let mut ch = self.getc();
            loop {
                let (second, step) = match ch {
                    b'*' => (b'/', -1),
                    b'/' => (b'*', 1),
                    0 => return false,
                    _ => break,
                };
                ch = self.getc();
                if ch == second {
                    depth += step;
                    break;
                }
            }
        }
        true
    }

    /// DolDoc markup after a `$` outside strings (Lex.HC:1097-1114). In document mode
    /// the commands are entries that `LexGetChar` steps over, except binary records and
    /// shifted text (Lex.HC:158-196).
    fn doldoc(&mut self) -> Doc {
        let mut c = self.getc();
        if c == b'$' {
            return Doc::Dollar;
        }
        let mut body = Vec::new();
        while c != 0 && c != b'$' {
            body.push(c);
            c = self.getc();
        }
        if c == 0 {
            return Doc::End;
        }
        if let Some(t) = ins_bin(&body) {
            return Doc::Tok(t);
        }
        match body.strip_prefix(b"SY,") {
            // TK_SUPERSCRIPT, TK_SUBSCRIPT, TK_NORMALSCRIPT become '>', '<', '='.
            Some([b'-', ..]) => Doc::Script(b'>'),
            Some(n) if n.iter().all(|&d| d == b'0') => Doc::Script(b'='),
            Some(_) => Doc::Script(b'<'),
            None => Doc::Skip,
        }
    }

    /// Lex.HC:471-516: an identifier. Shifted text continues it; other markup inside
    /// it is stepped over.
    fn ident(&mut self, first: u8) -> Result<Tok, LexError> {
        let mut s = alloc::vec![first];
        loop {
            if s.len() >= STR_LEN {
                return self.err("Ident limited to STR_LEN chars");
            }
            let c = self.getc();
            // char_bmp_alpha_numeric, Kernel/StrA.HC:330
            if c.is_ascii_alphanumeric() || c == b'_' || c == b'@' || c >= 128 {
                s.push(c);
            } else if c == b'$' {
                match self.doldoc() {
                    Doc::Script(c) => s.push(c),
                    Doc::Skip => {}
                    Doc::Dollar => {
                        self.pending = Some(Tok::Op(b'$'.into()));
                        return Ok(Tok::Ident(s));
                    }
                    Doc::Tok(t) => {
                        self.pending = Some(t);
                        return Ok(Tok::Ident(s));
                    }
                    Doc::End => return Ok(Tok::Ident(s)),
                }
            } else {
                self.unget(c);
                return Ok(Tok::Ident(s));
            }
        }
    }

    /// The next token.
    pub fn lex(&mut self) -> Result<Tok, LexError> {
        if let Some(t) = self.pending.take() {
            return Ok(t);
        }
        loop {
            let ch = self.getc();
            match ch {
                0 => return Ok(Tok::Eof),
                b'@' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | 128..=255 => return self.ident(ch),
                b'0'..=b'9' => return Ok(self.number(ch)),
                b'"' => return Ok(Tok::Str(self.string())),
                b'\'' => return self.char_const(),
                b'.' => {
                    if core::mem::take(&mut self.last_was_dot) {
                        return Ok(self.dot_dot());
                    }
                    let c = self.getc();
                    if c.is_ascii_digit() {
                        return Ok(self.float(0, c));
                    } else if c == b'.' {
                        return Ok(self.dot_dot());
                    }
                    self.unget(c);
                    return Ok(Tok::Op(b'.'.into()));
                }
                b'$' => match self.doldoc() {
                    Doc::Dollar => return Ok(Tok::Op(b'$'.into())),
                    Doc::End => return Ok(Tok::Eof),
                    Doc::Tok(t) => return Ok(t),
                    Doc::Script(c) => return self.ident(c),
                    Doc::Skip => {}
                },
                b'#'
                | b'!'
                | b'%'..=b'-'
                | b'/'
                | b':'..=b'?'
                | b'['
                | b']'
                | b'^'
                | b'{'..=b'~'
                | b'`' => {
                    let n = self.getc();
                    // dual_U16_tokens1 to 3, Compiler/CInit.HC:258-285
                    let two = match (ch, n) {
                        (b'/', b'*') => {
                            if !self.block_comment() {
                                return Ok(Tok::Eof);
                            }
                            continue;
                        }
                        (b'/', b'/') => {
                            while !matches!(self.getc(), 0 | b'\n' | b'\r') {}
                            continue;
                        }
                        (b'!', b'=') => TK_NOT_EQU,
                        (b'&', b'&') => TK_AND_AND,
                        (b'*', b'=') => TK_MUL_EQU,
                        (b'+', b'+') => TK_PLUS_PLUS,
                        (b'-', b'>') => TK_DEREFERENCE,
                        (b':', b':') => TK_DBL_COLON,
                        (b'<', b'=') => TK_LESS_EQU,
                        (b'=', b'=') => TK_EQU_EQU,
                        (b'>', b'=') => TK_GREATER_EQU,
                        (b'^', b'=') => TK_XOR_EQU,
                        (b'|', b'|') => TK_OR_OR,
                        (b'%', b'=') => TK_MOD_EQU,
                        (b'&', b'=') => TK_AND_EQU,
                        (b'+', b'=') => TK_ADD_EQU,
                        (b'-', b'-') => TK_MINUS_MINUS,
                        (b'^', b'^') => TK_XOR_XOR,
                        (b'|', b'=') => TK_OR_EQU,
                        (b'-', b'=') => TK_SUB_EQU,
                        (b'/', b'=') => TK_DIV_EQU,
                        (b'<', b'<') | (b'>', b'>') => {
                            let (op, assign) = if ch == b'<' {
                                (TK_SHL, TK_SHL_EQU)
                            } else {
                                (TK_SHR, TK_SHR_EQU)
                            };
                            let c = self.getc();
                            if c == b'=' {
                                assign
                            } else {
                                self.unget(c);
                                op
                            }
                        }
                        _ => {
                            self.unget(n);
                            ch.into()
                        }
                    };
                    return Ok(Tok::Op(two));
                }
                _ => {} // white space and characters the original also skips, such as '\\'
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn lex(src: &str) -> Vec<Tok> {
        let mut l = Lexer::new(src.as_bytes());
        let mut out = Vec::new();
        loop {
            match l.lex().unwrap() {
                Tok::Eof => return out,
                t => out.push(t),
            }
        }
    }

    fn op(c: char) -> Tok {
        Tok::Op(c as u16)
    }

    /// Inside a `#define` body, errors name the body from line 1 but statement line
    /// markers keep the file's line (#266, reference machine, 2026-12-10).
    #[test]
    fn define_pos_and_stmt_line() {
        let mut l = Lexer::new(b"");
        l.push(String::from("/T.HC"), b"\n\nx y".to_vec(), Vec::new());
        assert_eq!(l.lex().unwrap(), Tok::Ident(b"x".to_vec()));
        l.push(String::new(), b"a b".to_vec(), Vec::new());
        assert_eq!(l.lex().unwrap(), Tok::Ident(b"a".to_vec()));
        assert_eq!((l.pos(), l.stmt_line()), ((TMP, 1), 3));
    }

    #[test]
    fn numbers() {
        assert_eq!(
            lex("0 42 0x1F 0XfF 0b101 1x10"),
            [0, 42, 31, 255, 5, 0x110].map(Tok::I64)
        );
        // The original's x87 powers of ten are not exact: .25 and 2e3 are an ulp off.
        assert_eq!(
            lex("1.5 .25 2e3 5e-1 1.25e1 3."),
            [1.5, 0.25000000000000006, 1999.9999999999998, 0.5, 12.5, 3.0].map(Tok::F64)
        );
        assert_eq!(lex("0xFFFFFFFFFFFFFFFF"), [Tok::I64(-1)]);
    }

    #[test]
    fn ranges() {
        assert_eq!(
            lex("1...5"),
            [Tok::I64(1), Tok::Op(TK_ELLIPSIS), Tok::I64(5)]
        );
        assert_eq!(lex("1..5"), [Tok::I64(1), Tok::Op(TK_DOT_DOT), Tok::I64(5)]);
        assert_eq!(
            lex("a.b ..."),
            [
                Tok::Ident(b"a".to_vec()),
                op('.'),
                Tok::Ident(b"b".to_vec()),
                Tok::Op(TK_ELLIPSIS)
            ]
        );
    }

    #[test]
    fn operators() {
        let want = [
            TK_SHL_EQU,
            TK_SHR,
            TK_SUB_EQU,
            TK_DEREFERENCE,
            TK_MINUS_MINUS,
            TK_XOR_XOR,
            TK_DIV_EQU,
        ];
        assert_eq!(lex("<<= >> -= -> -- ^^ /="), want.map(Tok::Op));
        assert_eq!(
            lex("a<-1;`"),
            [
                Tok::Ident(b"a".to_vec()),
                op('<'),
                op('-'),
                Tok::I64(1),
                op(';'),
                op('`')
            ]
        );
        assert_eq!(lex("# \\ ,"), [op('#'), op(',')]);
    }

    #[test]
    fn comments() {
        assert_eq!(
            lex("1 /* a /* b */ c **/ 2 // 3\n4"),
            [1, 2, 4].map(Tok::I64)
        );
        assert_eq!(lex("1 /* open"), [Tok::I64(1)]);
    }

    #[test]
    fn strings_and_chars() {
        assert_eq!(lex(r#""a\n\x41\q\d""#), [Tok::Str(b"a\nA\\q$".to_vec())]);
        assert_eq!(lex(r#""$$5 $FG,2$x""#), [Tok::Str(b"$5 $FG,2$x".to_vec())]);
        assert_eq!(
            lex(r"'A' 'ab' '\n' '' '$$'"),
            [0x41, 0x6261, 10, 0, 0x24].map(Tok::Char)
        );
        assert_eq!(
            lex("'ABCDEFGH'"),
            [Tok::Char(u64::from_le_bytes(*b"ABCDEFGH"))]
        );
        assert!(Lexer::new(b"'ABCDEFGHI'").lex().is_err());
    }

    #[test]
    fn doldoc() {
        let src = r#"a $LK,"x",A="MN:y"$ $$ $IB,"<1>",BI=12$ $IS,"<1>",BI=3$ b"#;
        let want = [
            Tok::Ident(b"a".to_vec()),
            op('$'),
            Tok::InsBin(12),
            Tok::InsBinSize(3),
            Tok::Ident(b"b".to_vec()),
        ];
        assert_eq!(lex(src), want);
        // Shifted text joins an identifier; other markup inside one is stepped over.
        let id = |s: &str| Tok::Ident(s.as_bytes().to_vec());
        assert_eq!(
            lex("a$SY,3$n$SY,0$ $SY,-1$x b$FG,2$c d$$"),
            [id("a<n="), id(">x"), id("bc"), id("d"), op('$')]
        );
    }

    #[test]
    fn identifiers() {
        assert_eq!(
            lex("_a1@ \u{80}"),
            [
                Tok::Ident(b"_a1@".to_vec()),
                Tok::Ident("\u{80}".as_bytes().to_vec())
            ]
        );
        let long = "a".repeat(STR_LEN);
        assert_eq!(
            Lexer::new(long.as_bytes()).lex(),
            Err(LexError {
                line: 1,
                msg: "Ident limited to STR_LEN chars"
            })
        );
        assert_eq!(lex(&long[1..]).len(), 1);
    }
}
