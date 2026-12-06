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
];

impl Svc {
    pub fn new() -> Self {
        Svc {
            streams: Vec::new(),
            defs: Vec::new(),
            opts: 0,
            syms: core::ptr::null(),
            back: core::ptr::null_mut(),
            copies: BTreeMap::new(),
            lists: BTreeMap::new(),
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
        unsafe { klib::str_print_join(cstr(fmt), argv, &defs) }.ok()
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
    // SAFETY: a string from HolyC code.
    with(s, a, 1, false, |s, f, _| {
        s.copy(unsafe { cstr(f[0]) }).unwrap_or(0) as i64
    })
}

extern "win64" fn define_sub(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, false, |s, f, _| {
        // SAFETY: a string from HolyC code; the copy ends with two NULs.
        unsafe {
            match s.copy(cstr(f[1])) {
                Some(l) if f[0] >= 0 => klib::lst_sub(f[0], l as *const u8) as i64,
                _ => 0,
            }
        }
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
