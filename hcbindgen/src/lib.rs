//! Turns HolyC class definitions and `#define` constants into Rust: one
//! `#[repr(C, packed)]` struct per class, with compile-time checks of its size and
//! member offsets as the HolyC compiler lays them out (Compiler/PrsVar.HC:660-673).
use holyc::exp::Val;
use holyc::prs::Prs;
use holyc::sym::{ClassId, Link, Member, Sym, Syms, Ty};
use std::fmt::Write;
use std::path::Path;

/// A parser over the extracted ISO tree at `root`, which stores files without `.Z`.
pub fn parser(root: &Path) -> Prs<'static> {
    let root = root.to_path_buf();
    Prs::new(
        Box::new(move |name: &str| {
            let name = name.strip_suffix(".Z").unwrap_or(name);
            std::fs::read(root.join(name.trim_start_matches('/'))).ok()
        }),
        true,
    )
}

/// Rust 2024 keywords, strict and reserved.
const KEYWORDS: [&str; 50] = [
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "static", "struct", "trait", "true", "try", "type", "typeof", "union", "unsafe",
    "unsized", "use", "virtual", "where", "while", "yield",
];

/// A Rust identifier for a HolyC name, or `None` if it has characters Rust does not allow.
fn ident(name: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(name).ok()?;
    let ok = s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && s != "_";
    if !ok {
        None
    } else if matches!(s, "self" | "Self" | "super" | "crate") {
        Some(format!("{s}_"))
    } else if KEYWORDS.contains(&s) {
        Some(format!("r#{s}"))
    } else {
        Some(s.to_string())
    }
}

/// `base`, or `base_1`, `base_2` and so on if `used` has it already; recorded in `used`.
fn unique(used: &mut Vec<String>, base: String) -> String {
    let mut n = base.clone();
    let mut i = 1;
    while used.contains(&n) {
        n = format!("{base}_{i}");
        i += 1;
    }
    used.push(n.clone());
    n
}

/// The members of `c` with its base classes' first, if every offset can be expressed.
fn fields(s: &Syms, c: ClassId) -> Option<Vec<&Member>> {
    let cl = &s.classes[c];
    let mut v = match cl.base {
        Some(b) => fields(s, b)?,
        None => Vec::new(),
    };
    v.extend(cl.members.iter());
    v.iter().all(|m| m.offset >= 0).then_some(v)
}

/// True for a class that becomes a Rust struct.
fn is_emitted(s: &Syms, c: ClassId) -> bool {
    let cl = &s.classes[c];
    cl.raw.is_none()
        && cl.fwd.is_none()
        && !cl.is_extern
        && s.class_of(&cl.name) == Some(c)
        && ident(&cl.name).is_some()
        && fields(s, c).is_some()
}

struct Gen<'a> {
    s: &'a Syms,
    /// `is_emitted` for each class, computed once.
    emit: Vec<bool>,
    out: String,
}

impl Gen<'_> {
    fn emitted(&self, c: ClassId) -> bool {
        self.emit[c]
    }

    fn ty(&self, ty: Ty) -> String {
        if ty.stars > 0 {
            let inner = Ty {
                class: ty.class,
                stars: ty.stars - 1,
            };
            let t = self.s.fwd(inner);
            let opaque = t.stars == 0
                && (self.s.classes[t.class].size == 0 && self.s.classes[t.class].raw.is_some()
                    || self.s.classes[t.class].raw.is_none() && !self.emitted(t.class));
            return format!("*mut {}", if opaque { "u8".into() } else { self.ty(inner) });
        }
        let t = self.s.fwd(ty);
        if t.stars > 0 {
            return self.ty(t);
        }
        let cl = &self.s.classes[t.class];
        match cl.raw {
            Some(2 | 3) => "[u8; 0]".into(),
            Some(4) => "i8".into(),
            Some(5) => "u8".into(),
            Some(6) => "i16".into(),
            Some(7) => "u16".into(),
            Some(8) => "i32".into(),
            Some(9) => "u32".into(),
            Some(10) => "i64".into(),
            Some(11) => "u64".into(),
            Some(_) => "f64".into(),
            None if self.emitted(t.class) => ident(&cl.name).unwrap_or_default(),
            None => format!("[u8; {}]", cl.size),
        }
    }

    /// The Rust type of a function argument or result: `Bool` is `bool`, a function
    /// pointer is an address, and only pointers into `klib::hc` keep their class.
    fn arg_ty(&self, m: &Member) -> String {
        if m.fun.is_some() {
            return "usize".into();
        }
        if m.ty.stars == 0 && self.s.classes[m.ty.class].name == b"Bool" {
            return "bool".into();
        }
        self.ty(m.ty)
    }

    /// The Rust type of a member, with its array dimensions.
    fn member_ty(&self, m: &Member) -> String {
        // A function pointer holds the address of a HolyC function.
        let mut t = if m.fun.is_some() {
            "usize".into()
        } else {
            self.ty(m.ty)
        };
        for d in m.dims.iter().rev() {
            t = format!("[{t}; {d}]");
        }
        t
    }

    fn class(&mut self, c: ClassId) {
        let Some(fields) = fields(self.s, c) else {
            return;
        };
        let cl = &self.s.classes[c];
        let name = ident(&cl.name).unwrap_or_default();
        let mut lines: Vec<(String, String, i64)> = Vec::new(); // name, type, offset
        let mut unions = String::new();
        let mut used: Vec<String> = Vec::new();
        let mut field_name =
            |n: &[u8], off: i64| unique(&mut used, ident(n).unwrap_or_else(|| format!("f{off}")));
        let mut at = 0;
        let mut i = 0;
        while i < fields.len() {
            let m = fields[i];
            if m.offset < at {
                i += 1; // a zero-size marker inside a union, or `$=` going back
                continue;
            }
            if m.offset > at {
                lines.push((format!("_pad{at}"), format!("[u8; {}]", m.offset - at), at));
                at = m.offset;
            }
            let group: Vec<&Member> = fields[i..]
                .iter()
                .take_while(|x| x.offset == at && x.size > 0)
                .copied()
                .collect();
            if group.len() > 1 {
                let u = format!("{name}_u{at}");
                writeln!(
                    unions,
                    "#[repr(C, packed)]\n#[derive(Clone, Copy)]\npub union {u} {{"
                )
                .ok();
                let mut un: Vec<String> = Vec::new();
                for g in &group {
                    let base = ident(&g.name).unwrap_or_else(|| format!("f{}", un.len()));
                    let n = unique(&mut un, base);
                    writeln!(unions, "    pub {n}: {},", self.member_ty(g)).ok();
                }
                unions.push_str("}\n");
                lines.push((field_name(format!("u{at}").as_bytes(), at), u, at));
                at += group.iter().map(|g| g.size).max().unwrap_or(0);
                i += group.len();
            } else {
                lines.push((field_name(&m.name, at), self.member_ty(m), at));
                at += m.size;
                i += 1;
            }
        }
        if cl.size > at {
            lines.push((format!("_pad{at}"), format!("[u8; {}]", cl.size - at), at));
        }
        self.out.push_str(&unions);
        writeln!(
            self.out,
            "#[repr(C, packed)]\n#[derive(Clone, Copy)]\npub struct {name} {{"
        )
        .ok();
        for (n, t, _) in &lines {
            writeln!(self.out, "    pub {n}: {t},").ok();
        }
        self.out.push_str("}\n");
        writeln!(
            self.out,
            "const _: () = assert!(core::mem::size_of::<{name}>() == {});",
            cl.size
        )
        .ok();
        for (n, _, off) in &lines {
            writeln!(
                self.out,
                "const _: () = assert!(core::mem::offset_of!({name}, {n}) == {off});"
            )
            .ok();
        }
    }
}

/// Rust for the classes and numeric `#define`s that `p` has read, in the format of a
/// module file.
pub fn generate(p: &mut Prs, source: &str) -> String {
    let mut out = format!(
        "//! Generated by hcbindgen from {source}. Do not edit.\n\
         #![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code)]\n\n"
    );
    let defines: Vec<(Vec<u8>, Vec<u8>)> = p
        .syms
        .globals()
        .filter_map(|(n, s)| match s {
            Sym::Define(b) => Some((n.clone(), b.clone())),
            _ => None,
        })
        .collect();
    for (n, body) in defines {
        let (Some(name), Some(v)) = (ident(&n), p.eval_text(&body)) else {
            continue;
        };
        match v {
            Val::I(i) => writeln!(out, "pub const {name}: i64 = {i};"),
            Val::F(f) => writeln!(
                out,
                "pub const {name}: f64 = f64::from_bits({:#x});",
                f.to_bits()
            ),
        }
        .ok();
    }
    out.push('\n');
    let s = &p.syms;
    let mut g = Gen {
        s,
        emit: (0..s.classes.len()).map(|c| is_emitted(s, c)).collect(),
        out: String::new(),
    };
    for c in 0..g.s.classes.len() {
        if g.emitted(c) {
            g.class(c);
        }
    }
    out + &g.out
}

/// The five headers `StartOS.HC` includes, in its order. The classes of the first are
/// the ones `klib::hc` holds.
pub const HEADERS: [&str; 5] = [
    "/Kernel/KernelA.HH",
    "/Compiler/CompilerA.HH",
    "/Kernel/KernelB.HH",
    "/Kernel/KernelC.HH",
    "/Compiler/CompilerB.HH",
];

/// The header of the kernel functions the UEFI port adds, which the patched `StartOS.HC`
/// includes after the five (docs/RustPort-Plan.md 5.6).
pub const UEFI_HEADER: &str = "/Kernel/KernelUEFI.HH";

/// The names in the text of `kernel/exports.txt`.
pub fn export_names(text: &str) -> Vec<&str> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Rust for the kernel's export table (Track-F-TempleOS-On-UEFI.md 4.2). `names` are
/// functions and global variables the headers declare. Each function gets a wrapper
/// that unpacks the HolyC argument slots and calls `api::<name>` with typed arguments,
/// so a Rust function whose signature differs from the header does not compile. Each
/// global is the static `api::<name>`, or the place a line `name = place` gives; its size
/// is checked.
pub fn exports(root: &Path, names: &[&str]) -> Result<String, String> {
    // The port's own header lies in `patches/`, beside the extracted tree.
    let dirs = [root.to_path_buf(), root.join("../../patches")];
    let mut p = Prs::new(
        Box::new(move |name: &str| {
            let name = name.strip_suffix(".Z").unwrap_or(name);
            dirs.iter()
                .find_map(|d| std::fs::read(d.join(name.trim_start_matches('/'))).ok())
        }),
        false,
    );
    let mut in_klib = 0;
    for h in HEADERS.iter().chain(&[UEFI_HEADER]) {
        p.file(h)
            .map_err(|e| format!("{}:{}: {}", e.file, e.line, e.msg))?;
        if in_klib == 0 {
            in_klib = p.syms.classes.len();
        }
    }
    let s = &p.syms;
    let g = Gen {
        s,
        emit: (0..s.classes.len())
            .map(|c| c < in_klib && is_emitted(s, c))
            .collect(),
        out: String::new(),
    };
    let (mut wrappers, mut funs, mut data, mut checks) =
        (String::new(), String::new(), String::new(), String::new());
    for line in names {
        // `name = place` gives a global that is not a static called `name` in `api`.
        let (name, place) = match line.split_once('=') {
            Some((n, p)) => (n.trim(), p.trim().to_string()),
            None => (*line, format!("api::{line}")),
        };
        match s.find(name.as_bytes()) {
            Some(Sym::Fun(f)) => {
                let f = &s.funs[*f];
                let mut args = Vec::new();
                for (i, m) in f.members[..f.arg_cnt].iter().enumerate() {
                    let t = g.arg_ty(m);
                    args.push(match t.as_str() {
                        // An `_extern` assembler function tests the whole slot (`_BEQU`,
                        // KUtils.HC:95); a HolyC one reads its low byte. Without the
                        // assembler's labels the parser records `_extern` as `UImport`, and
                        // the kernel headers have no `_import` of their own.
                        "bool" if matches!(f.link, Link::UExtern(_) | Link::UImport(_)) => {
                            format!("a({i}) != 0")
                        }
                        "bool" => format!("a({i}) as u8 != 0"),
                        "f64" => format!("f64::from_bits(a({i}) as u64)"),
                        _ if t.starts_with('[') => {
                            return Err(format!("{name}: argument {i} is passed by value"));
                        }
                        _ => format!("a({i}) as {t}"),
                    });
                }
                if f.varargs {
                    args.push(format!("a({})", f.arg_cnt));
                    args.push(format!("p.wrapping_add({})", f.arg_cnt + 1));
                }
                let call = format!("api::{name}({})", args.join(", "));
                let body = match g.arg_ty(&Member::new(Vec::new(), f.ret)).as_str() {
                    "[u8; 0]" => format!("{call};\n    0"),
                    "f64" => format!("{call}.to_bits() as i64"),
                    _ => format!("{call} as i64"),
                };
                writeln!(
                    wrappers,
                    "extern \"C\" fn {name}(p: *const i64) -> i64 {{\n    \
                     crate::api::frame(p);\n    \
                     let a = |i: usize| unsafe {{ *p.add(i) }};\n    {body}\n}}"
                )
                .ok();
                writeln!(funs, "        b\"{name}\" => {name},").ok();
            }
            Some(Sym::Glbl(v)) => {
                let v = &s.glbls[*v].var;
                writeln!(
                    data,
                    "            b\"{name}\" => &raw const {place} as u64,"
                )
                .ok();
                let size = s.size(v.ty).wrapping_mul(v.count());
                if size > 0 {
                    writeln!(
                        checks,
                        "const _: () = assert!(size(unsafe {{ &raw const {place} }}) == {size});"
                    )
                    .ok();
                }
            }
            _ => return Err(format!("{name}: not a function or global of the headers")),
        }
    }
    Ok(format!(
        "//! Generated by hcbindgen from kernel/exports.txt. Do not edit.\n\
         //! Each wrapper reads the argument slots the thunk points it at, one per declared\n\
         //! argument, which is the invariant of every `unsafe` block here.\n\
         #![allow(non_snake_case, unused_imports, unused_variables, unused_unsafe, clippy::all)]\n\
         use crate::api;\nuse klib::hc::*;\n\n\
         pub type Fun = extern \"C\" fn(*const i64) -> i64;\n\n\
         const fn size<T>(_: *const T) -> usize {{\n    core::mem::size_of::<T>()\n}}\n\n\
         {wrappers}\npub fn fun(name: &[u8]) -> Option<Fun> {{\n    Some(match name {{\n{funs}        \
         _ => return None,\n    }})\n}}\n\npub fn data(name: &[u8]) -> Option<u64> {{\n    \
         // SAFETY: only the address of each static is taken.\n    \
         Some(unsafe {{\n        match name {{\n{data}            _ => return None,\n        }}\n    \
         }})\n}}\n\n{checks}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structs_unions_and_constants() {
        let mut p = Prs::new(Box::new(|_| None), true);
        let src = b"#define N 3\n#define F 1.5\n#define S \"x\"\n\
            I64i union I64 {U8i u8[8];};\n\
            class B {I64 type; U8i pad;};\n\
            class K {I64 gen,try,self;};\n\
            class D:B {U8i pad; union {U32i a; U8i b[6];}; I64 (*fp)(I64 x); $$=28; D *next;\
            U0 end;};";
        p.text("/T.HC", src).unwrap();
        let out = generate(&mut p, "/T.HC");
        assert!(out.contains("pub const N: i64 = 3;"));
        assert!(out.contains("pub const F: f64 = f64::from_bits(0x3ff8000000000000);"));
        assert!(!out.contains("const S"));
        let want = "pub struct D {\n    pub r#type: i64,\n    pub pad: u8,\n    pub pad_1: u8,\n    \
            pub u10: D_u10,\n    pub fp: usize,\n    pub _pad24: [u8; 4],\n    pub next: *mut D,\n    \
            pub end: [u8; 0],\n}";
        assert!(out.contains(want), "{out}");
        assert!(out.contains("pub union D_u10 {\n    pub a: u32,\n    pub b: [u8; 6],\n}"));
        assert!(out.contains("size_of::<D>() == 36"));
        assert!(!out.contains("struct I64"));
        assert!(out.contains("pub r#gen: i64,\n    pub r#try: i64,\n    pub self_: i64,"));
    }
}
