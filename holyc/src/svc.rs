//! Compiler services that HolyC code calls while it is compiled: `StreamPrint`,
//! `Option`, the define table functions of Kernel/KDefine.HC, and `Print`, which
//! needs that table for `%S` and `%Z`. They are Rust functions behind thunks that
//! pass a pointer to `Svc`. Defines made while code runs are applied to the symbol
//! table when the statement has run (Track-D-Back-End.md 4.4, D10).
use crate::run::Back;
use crate::sym::{Sym, Syms};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

pub struct Svc {
    /// An exception a service raises: the thunk throws it when the service returns.
    pub throw: i64,
    /// Text `StreamPrint` produced, one buffer per enclosing `#exe{}` block.
    pub streams: Vec<Vec<u8>>,
    /// Defines made while code ran, oldest first.
    pub defs: Vec<(Vec<u8>, Vec<u8>)>,
    /// Compiler options, `OPTf_*` bits (`cc->opts`).
    opts: u64,
    /// The symbol table and the back end, valid while code runs.
    pub syms: *const Syms,
    pub back: *mut Back,
    /// Copies of define texts handed to HolyC code, by name.
    copies: BTreeMap<Vec<u8>, (Vec<u8>, u64)>,
    /// The newest list made by `DefineLstLoad` per name; other defines count -1.
    lists: BTreeMap<Vec<u8>, Vec<u8>>,
    /// `CHashClass` records handed to HolyC code, by class.
    recs: BTreeMap<usize, u64>,
}

type Fun = extern "win64" fn(*const i64, *mut Svc) -> i64;

/// The services by the name of the kernel function they stand for.
pub const FUNS: &[(&str, Fun)] = &[
    ("StreamPrint", stream_print),
    ("Option", option),
    ("GetOption", get_option),
    ("DefineLoad", define_load),
    ("DefineLstLoad", define_lst_load),
    ("DefinePrint", define_print),
    ("Define", define),
    ("DefineSub", define_sub),
    ("DefineCnt", define_cnt),
    ("DefineMatch", define_match),
    ("Print", print),
    ("HashFind", hash_find),
    ("MemberMetaData", member_meta_data),
    ("MemberMetaFind", member_meta_find),
];

impl Svc {
    pub fn new() -> Self {
        Svc {
            throw: 0,
            streams: Vec::new(),
            defs: Vec::new(),
            opts: 0,
            syms: core::ptr::null(),
            back: core::ptr::null_mut(),
            copies: BTreeMap::new(),
            lists: BTreeMap::new(),
            recs: BTreeMap::new(),
        }
    }

    /// The text of a define: one made by running code, else one of the symbol table.
    fn lookup(&self, name: &[u8]) -> Option<Vec<u8>> {
        if let Some((_, t)) = self.defs.iter().rev().find(|d| d.0 == name) {
            return Some(t.clone());
        }
        // SAFETY: `syms` is set to the parser's table before code runs; the parser
        // only reads it while code runs.
        match unsafe { self.syms.as_ref() }?.find(name)? {
            Sym::Define(t) => Some(t.clone()),
            _ => None,
        }
    }

    /// `UndefinedDefine` (Kernel/KDefine.HC:43): reports the name and throws.
    // shortcut: no ST_ERR_ST colour prefix on the message; add it with DolDoc output.
    fn undefined(&mut self, name: &[u8]) {
        let mut m = b"Undefined Define: '".to_vec();
        m.extend_from_slice(name);
        m.extend_from_slice(b"'.\n");
        self.put(&m);
        self.throw = i64::from_le_bytes(*b"UndefDef");
    }

    /// A define's text in the code heap, with two NULs after it so a list ends.
    fn copy(&mut self, name: &[u8]) -> Option<u64> {
        let t = self.lookup(name)?;
        if let Some((old, a)) = self.copies.get(name)
            && *old == t
        {
            return Some(*a);
        }
        // SAFETY: `back` is set by `Back::call` for the duration of the call.
        let b = unsafe { self.back.as_mut() }?;
        let a = b.alloc(t.len() + 2)?;
        let mut bytes = t.clone();
        bytes.extend([0, 0]);
        b.write(a, &bytes);
        self.copies.insert(name.to_vec(), (t, a));
        Some(a)
    }

    /// `StrPrintJoin` with this table for `%S` and `%Z`; `None` if it fails, which the
    /// original reports with `throw`.
    fn format(&self, fmt: i64, argv: &[i64]) -> Option<Vec<u8>> {
        let defs = |n: &[u8]| self.lookup(n);
        // SAFETY: the pointers come from HolyC code, as for the original.
        // `local_time_offset` is 0, as HomeLocalize.HC:8 sets it.
        unsafe { klib::str_print_join(cstr(fmt), argv, &defs, 0) }.ok()
    }

    fn put(&self, text: &[u8]) {
        // SAFETY: `back` is set by `Back::call`; `PutS` is a kernel function as for
        // `Host::fun`, taking a pointer to its one argument slot.
        unsafe {
            let Some(b) = self.back.as_ref() else {
                return;
            };
            let Some(f) = (b.host.fun)(b"PutS") else {
                return;
            };
            let mut s = text.to_vec();
            s.push(0);
            let slot = [s.as_ptr() as i64];
            let f: extern "win64" fn(*const i64) -> i64 = core::mem::transmute(f as usize);
            f(slot.as_ptr());
        }
    }
}

/// `PTR_STARS_NUM`: a class is five records, one per pointer depth (PrsLib.HC:40-60).
const DEPTHS: u64 = 5;
const HTT_DEFINE_STR: i64 = 0x04;
const HTT_CLASS: i64 = 0x10;
const HTT_INTERNAL_TYPE: i64 = 0x20;

// The symbol table as HolyC sees it: records in the layout of Kernel/KernelA.HH:639-848,
// made from the compiler's table when `HashFind` asks for them.
impl Svc {
    fn table<'a>(&self) -> Option<&'a Syms> {
        // SAFETY: `syms` points to the parser's table, which outlives the call and is
        // only read while code runs.
        unsafe { self.syms.as_ref() }
    }

    /// Offset and size of member `f` of kernel class `c`.
    fn field(&self, c: &[u8], f: &[u8]) -> Option<(u64, usize)> {
        let s = self.table()?;
        let m = s.member(s.class_of(c)?, f)?;
        Some((m.offset as u64, s.size(m.ty).clamp(1, 8) as usize))
    }

    fn size_of(&self, c: &[u8]) -> u64 {
        self.table()
            .and_then(|s| Some(s.classes[s.class_of(c)?].size as u64))
            .unwrap_or(0)
    }

    fn alloc(&mut self, n: u64) -> u64 {
        // SAFETY: `back` is set by `Back::call` for the duration of the call.
        unsafe { self.back.as_mut() }
            .and_then(|b| b.alloc(n as usize))
            .unwrap_or(0)
    }

    /// Writes `v` into field `f` of the `c` record at `a`.
    fn set(&mut self, a: u64, c: &[u8], f: &[u8], v: i64) {
        if let (Some((o, n)), true) = (self.field(c, f), a != 0)
            // SAFETY: as for `alloc`.
            && let Some(b) = unsafe { self.back.as_mut() }
        {
            b.write(a + o, &v.to_le_bytes()[..n]);
        }
    }

    /// Reads field `f` of the `c` record at `a`, which HolyC code passed.
    fn get(&self, a: i64, c: &[u8], f: &[u8]) -> i64 {
        let Some((o, n)) = self.field(c, f) else {
            return 0;
        };
        let mut v = [0u8; 8];
        // SAFETY: `a` points to such a record, as on the original.
        unsafe { core::ptr::copy_nonoverlapping((a as u64 + o) as *const u8, v.as_mut_ptr(), n) };
        i64::from_le_bytes(v)
    }

    fn string(&mut self, s: &[u8]) -> u64 {
        let a = self.alloc(s.len() as u64 + 2);
        // SAFETY: as for `alloc`.
        if let Some(b) = unsafe { self.back.as_mut() } {
            let mut v = s.to_vec();
            v.extend([0, 0]);
            b.write(a, &v);
        }
        a
    }

    /// The records of a class; the one for `stars` pointer depth is `stars` records on.
    fn class(&mut self, id: usize, stars: u8) -> u64 {
        let size = self.size_of(b"CHashClass");
        if let Some(&a) = self.recs.get(&id) {
            return a + u64::from(stars.min(4)) * size;
        }
        let Some(s) = self.table() else {
            return 0;
        };
        let a = self.alloc(size * DEPTHS);
        if a == 0 {
            return 0;
        }
        self.recs.insert(id, a);
        let c = &s.classes[id];
        let name = self.string(&c.name);
        let raw = i64::from(c.raw.unwrap_or(10));
        for d in 0..DEPTHS {
            let r = a + d * size;
            let ty = if c.raw.is_some() {
                HTT_INTERNAL_TYPE
            } else {
                HTT_CLASS
            };
            self.set(r, b"CHashClass", b"type", ty);
            self.set(r, b"CHashClass", b"str", name as i64);
            self.set(r, b"CHashClass", b"ptr_stars_cnt", d as i64);
            self.set(r, b"CHashClass", b"raw_type", if d == 0 { raw } else { 10 });
            self.set(r, b"CHashClass", b"size", if d == 0 { c.size } else { 8 });
        }
        self.set(a, b"CHashClass", b"neg_offset", c.neg_offset);
        self.set(a, b"CHashClass", b"member_cnt", c.members.len() as i64);
        if let Some(b) = c.base {
            let b = self.class(b, 0);
            self.set(a, b"CHashClass", b"base_class", b as i64);
        }
        if let Some(f) = c.fwd {
            let f = self.class(f.class, f.stars);
            self.set(a, b"CHashClass", b"fwd_class", f as i64);
        }
        let mut link = (a, &b"CHashClass"[..], &b"member_lst_and_root"[..]);
        for (i, m) in c.members.iter().enumerate() {
            let r = self.alloc(self.size_of(b"CMemberLst"));
            self.set(link.0, link.1, link.2, r as i64);
            link = (r, b"CMemberLst", b"next");
            let n = self.string(&m.name);
            self.set(r, b"CMemberLst", b"str", n as i64);
            let mc = self.class(m.ty.class, m.ty.stars);
            self.set(r, b"CMemberLst", b"member_class", mc as i64);
            self.set(r, b"CMemberLst", b"offset", m.offset);
            self.set(r, b"CMemberLst", b"size", m.size);
            // `dim` is a CArrayDim inside the record; its chain holds the dimensions.
            let (dim, _) = self.field(b"CMemberLst", b"dim").unwrap_or((0, 0));
            self.set(r + dim, b"CArrayDim", b"total_cnt", m.count());
            let mut prev = r + dim;
            for k in 0..m.dims.len() {
                let d = self.alloc(self.size_of(b"CArrayDim"));
                self.set(prev, b"CArrayDim", b"next", d as i64);
                self.set(d, b"CArrayDim", b"cnt", m.dims[k]);
                let rest = m.dims[k..].iter().fold(1i64, |x, &y| x.wrapping_mul(y));
                self.set(d, b"CArrayDim", b"total_cnt", rest);
                prev = d;
            }
            let mut mlink = (r, &b"CMemberLst"[..], &b"meta"[..]);
            for (k, (key, v)) in m.meta.iter().enumerate() {
                let t = self.alloc(self.size_of(b"CMemberLstMeta"));
                self.set(mlink.0, mlink.1, mlink.2, t as i64);
                mlink = (t, b"CMemberLstMeta", b"next");
                let key = self.string(key);
                self.set(t, b"CMemberLstMeta", b"str", key as i64);
                let is_str = matches!(v, crate::ast::Init::Expr(crate::ast::Expr::Str(_)));
                self.set(t, b"CMemberLstMeta", b"flags", is_str.into());
                // SAFETY: as for `alloc`.
                let val = unsafe { self.back.as_ref() }
                    .and_then(|b| b.meta.get(&(id, i, k)).copied())
                    .unwrap_or(0);
                self.set(t, b"CMemberLstMeta", b"user_data", val);
            }
        }
        a + u64::from(stars.min(4)) * size
    }

    /// `CMemberLstMeta` named `needle` of the member list entry at `ml`.
    fn meta_find(&self, needle: &[u8], ml: i64) -> i64 {
        let mut meta = self.get(ml, b"CMemberLst", b"meta");
        while meta != 0 {
            // SAFETY: a string pointer in a record.
            if unsafe { cstr(self.get(meta, b"CMemberLstMeta", b"str")) } == needle {
                return meta;
            }
            meta = self.get(meta, b"CMemberLstMeta", b"next");
        }
        0
    }
}

/// `HashFind(needle,table,mask,instance)` over the compiler's table: classes and
/// defines (Kernel/KHashA.HC:88-137).
extern "win64" fn hash_find(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 4, false, |s, f, _| {
        // SAFETY: a string from HolyC code.
        let name = unsafe { cstr(f[0]) };
        let Some(t) = s.table() else {
            return 0;
        };
        match t.find(name) {
            Some(Sym::Class(c)) if f[2] & (HTT_CLASS | HTT_INTERNAL_TYPE) != 0 => {
                s.class(*c, 0) as i64
            }
            Some(Sym::Define(_)) if f[2] & HTT_DEFINE_STR != 0 => {
                let r = s.alloc(s.size_of(b"CHashDefineStr"));
                let n = s.string(name);
                let d = s.copy(name).unwrap_or(0);
                s.set(r, b"CHashDefineStr", b"type", HTT_DEFINE_STR);
                s.set(r, b"CHashDefineStr", b"str", n as i64);
                s.set(r, b"CHashDefineStr", b"data", d as i64);
                s.set(r, b"CHashDefineStr", b"cnt", -1);
                r as i64
            }
            _ => 0,
        }
    })
}

/// Compiler/LexLib.HC:45-65
extern "win64" fn member_meta_data(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, false, |s, f, _| {
        // SAFETY: a string from HolyC code.
        match s.meta_find(unsafe { cstr(f[0]) }, f[1]) {
            0 => 0,
            m => s.get(m, b"CMemberLstMeta", b"user_data"),
        }
    })
}

extern "win64" fn member_meta_find(a: *const i64, s: *mut Svc) -> i64 {
    // SAFETY: a string from HolyC code.
    with(s, a, 2, false, |s, f, _| {
        s.meta_find(unsafe { cstr(f[0]) }, f[1])
    })
}

impl Default for Svc {
    fn default() -> Self {
        Self::new()
    }
}

/// # Safety
/// `p` is null or points to a NUL-terminated string.
unsafe fn cstr<'a>(p: i64) -> &'a [u8] {
    // SAFETY: as for this function.
    unsafe { klib::cstr(p as *const u8) }
}

/// The argument slots of a call: `n` fixed ones, then for a variadic function its
/// count and its extra arguments.
///
/// # Safety
/// `a` points to the slots the caller pushed for the declared function.
unsafe fn args<'a>(a: *const i64, n: usize, varargs: bool) -> (&'a [i64], &'a [i64]) {
    // SAFETY: as for this function.
    unsafe {
        let fixed = core::slice::from_raw_parts(a, n);
        if !varargs {
            return (fixed, &[]);
        }
        let argc = (*a.add(n)).clamp(0, 1 << 16) as usize;
        (fixed, core::slice::from_raw_parts(a.add(n + 1), argc))
    }
}

/// Runs `f` with the service state and the arguments.
fn with(
    s: *mut Svc,
    a: *const i64,
    n: usize,
    varargs: bool,
    f: impl FnOnce(&mut Svc, &[i64], &[i64]) -> i64,
) -> i64 {
    // SAFETY: the thunk passes the `Svc` the back end owns, alive and not otherwise
    // borrowed while code runs, and the caller's argument slots.
    unsafe {
        let Some(s) = s.as_mut() else {
            return 0;
        };
        let (fixed, extra) = args(a, n, varargs);
        f(s, fixed, extra)
    }
}

extern "win64" fn stream_print(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 1, true, |s, f, v| {
        // CMisc.HC:68-80
        let text = s.format(f[0], v).unwrap_or_default();
        match s.streams.last_mut() {
            Some(t) => t.extend(text),
            None => s.put(b"No exe{} blk\n"),
        }
        0
    })
}

extern "win64" fn option(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, false, |s, f, _| {
        let bit = 1u64 << (f[0] & 63);
        let old = s.opts & bit != 0;
        if f[1] as u8 != 0 {
            s.opts |= bit;
        } else {
            s.opts &= !bit;
        }
        old.into()
    })
}

extern "win64" fn get_option(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 1, false, |s, f, _| (s.opts >> (f[0] & 63) & 1) as i64)
}

extern "win64" fn define_load(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, false, |s, f, _| {
        // SAFETY: strings from HolyC code.
        let (name, text) = unsafe { (cstr(f[0]).to_vec(), cstr(f[1]).to_vec()) };
        s.defs.push((name, text));
        0
    })
}

/// `DefineLstLoad`: the entries up to the empty one, joined by NULs.
extern "win64" fn define_lst_load(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, false, |s, f, _| {
        // SAFETY: strings from HolyC code; a list ends with an empty entry.
        let (name, mut text) = unsafe { (cstr(f[0]).to_vec(), Vec::new()) };
        let mut p = f[1];
        loop {
            // SAFETY: as above.
            let e = unsafe { cstr(p) };
            if e.is_empty() && !text.is_empty() {
                break;
            }
            if !text.is_empty() {
                text.push(0);
            }
            text.extend_from_slice(e);
            if e.is_empty() {
                break;
            }
            p += e.len() as i64 + 1;
        }
        s.lists.insert(name.clone(), text.clone());
        s.defs.push((name, text));
        0
    })
}

extern "win64" fn define_print(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, true, |s, f, v| {
        let text = s.format(f[1], v).unwrap_or_default();
        // SAFETY: a string from HolyC code.
        s.defs.push((unsafe { cstr(f[0]) }.to_vec(), text));
        0
    })
}

extern "win64" fn define(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 1, false, |s, f, _| {
        // SAFETY: a string from HolyC code.
        let name = unsafe { cstr(f[0]) };
        match s.copy(name) {
            Some(a) => a as i64,
            None if f[0] != 0 => {
                s.undefined(name);
                0
            }
            None => 0,
        }
    })
}

/// Entry `sub` of a list made by `DefineLstLoad`, not counting `@` aliases; NULL out
/// of range or for a define that is not a list (`sub_idx`, KDefine.HC:13-41,60-72).
extern "win64" fn define_sub(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, false, |s, f, _| {
        // SAFETY: a string from HolyC code.
        let name = unsafe { cstr(f[1]) };
        let Some(text) = s.lookup(name) else {
            if f[1] != 0 {
                s.undefined(name);
            }
            return 0;
        };
        if s.lists.get(name) != Some(&text) || f[0] < 0 {
            return 0;
        }
        let (mut at, mut k) = (0, 0);
        for e in text.split(|&c| c == 0) {
            if e.first() != Some(&b'@') {
                if k == f[0] {
                    return s.copy(name).map_or(0, |b| (b + at) as i64);
                }
                k += 1;
            }
            at += e.len() as u64 + 1;
        }
        0
    })
}

extern "win64" fn define_cnt(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 1, false, |s, f, _| {
        // SAFETY: a string from HolyC code.
        let name = unsafe { cstr(f[0]) };
        match s.lookup(name) {
            Some(t) if s.lists.get(name) == Some(&t) => t
                .split(|&c| c == 0)
                .filter(|e| e.first() != Some(&b'@'))
                .count() as i64,
            _ => -1,
        }
    })
}

/// `DefineMatch` with `LstMatch` (Kernel/StrA.HC): the entry `needle` names, -1 if
/// none, -2 if ambiguous.
extern "win64" fn define_match(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 3, false, |s, f, _| {
        // SAFETY: a string from HolyC code.
        let needle = unsafe { cstr(f[0]) };
        let Some(lst) = s.lookup(unsafe { cstr(f[1]) }) else {
            return -1;
        };
        let (fold, exact) = (f[2] & 1 != 0, f[2] & 2 != 0);
        let eq = |x: u8, y: u8| {
            if fold {
                x.eq_ignore_ascii_case(&y)
            } else {
                x == y
            }
        };
        let (mut sub, mut res, exact_match) = (0i64, -1i64, false);
        for e in lst.split(|&c| c == 0) {
            let e = match e.strip_prefix(b"@") {
                Some(r) => {
                    sub -= 1;
                    r
                }
                None => e,
            };
            let k = needle
                .iter()
                .zip(e)
                .take_while(|(x, y)| eq(**x, **y))
                .count();
            if k == needle.len() {
                if k == e.len() {
                    return sub;
                }
                if res != -1 {
                    if !exact_match {
                        res = -2;
                    }
                } else if !exact {
                    res = sub;
                }
            }
            sub += 1;
        }
        res
    })
}

extern "win64" fn print(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 1, true, |s, f, v| {
        match s.format(f[0], v) {
            Some(t) => s.put(&t),
            None => s.put(b"Print: bad format\n"),
        }
        0
    })
}
