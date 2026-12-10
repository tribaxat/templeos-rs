//! Compiler services that HolyC code calls while it is compiled: `StreamPrint`,
//! `Option`, the define table functions of Kernel/KDefine.HC, and `Print`, which
//! needs that table for `%S` and `%Z`. They are Rust functions behind thunks that
//! pass a pointer to `Svc`. Defines made while code runs are applied to the symbol
//! table when the statement has run (Track-D-Back-End.md 4.4, D10).
use crate::run::Back;
use crate::sym::{Sym, Syms};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use klib::hc::{CArrayDim, CHashClass, CHashDefineStr, CMemberLst, CMemberLstMeta};

pub struct Svc {
    /// An exception a service raises, when `thrown` is set: the thunk clears `thrown` and
    /// throws it when the service returns. A bare `throw;` raises 0.
    pub throw: i64,
    pub thrown: i64,
    /// Text `StreamPrint` produced, one buffer per enclosing `#exe{}` block, with the
    /// task that compiles it (`Host::task`).
    pub streams: Vec<(u64, Vec<u8>)>,
    /// Compiler options, `OPTf_*` bits (`cc->opts`).
    opts: u64,
    /// `cc->pass_trace` and `cc->saved_pass_trace` (CMisc.HC:50): which passes list their
    /// code, and the last nonzero value, which the listing tests; see `Gen::trace`.
    pub pass_trace: i64,
    pub saved_pass_trace: i64,
    /// The symbol table and the back end, valid while code runs.
    pub syms: *mut Syms,
    pub back: *mut Back,
    /// Copies of define texts handed to HolyC code, by name.
    copies: BTreeMap<Vec<u8>, (Vec<u8>, u64)>,
    /// The newest list made by `DefineLstLoad` per name; other defines count -1.
    lists: BTreeMap<Vec<u8>, Vec<u8>>,
    /// `CHashClass` records handed to HolyC code, by class.
    recs: BTreeMap<usize, u64>,
    /// The classes whose records are in a hash table.
    published: alloc::collections::BTreeSet<usize>,
}

type Fun = extern "win64" fn(*const i64, *mut Svc) -> i64;

/// The services by the name of the kernel function they stand for.
pub const FUNS: &[(&str, Fun)] = &[
    ("StreamPrint", stream_print),
    ("Option", option),
    ("GetOption", get_option),
    ("PassTrace", pass_trace),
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
            thrown: 0,
            streams: Vec::new(),
            opts: 0,
            pass_trace: 0,
            saved_pass_trace: 0,
            syms: core::ptr::null_mut(),
            back: core::ptr::null_mut(),
            copies: BTreeMap::new(),
            lists: BTreeMap::new(),
            recs: BTreeMap::new(),
            published: Default::default(),
        }
    }

    /// `PassTrace` (CMisc.HC:50-56): sets which passes list their code and returns the old
    /// value; `saved_pass_trace` keeps the last nonzero one.
    pub fn pass_trace(&mut self, i: i64) -> i64 {
        if i != 0 {
            self.saved_pass_trace = i;
        }
        core::mem::replace(&mut self.pass_trace, i)
    }

    /// The text of a define.
    fn lookup(&self, name: &[u8]) -> Option<Vec<u8>> {
        match self.table()?.find(name)? {
            Sym::Define(t) => Some(t.clone()),
            _ => None,
        }
    }

    /// A define made by running code (Kernel/KDefine.HC:1-11).
    fn def(&mut self, name: Vec<u8>, text: Vec<u8>) {
        // SAFETY: `syms` is the shared table; no compilation holds a reference into it
        // while code runs.
        if let Some(s) = unsafe { self.syms.as_mut() } {
            s.add(name, Sym::Define(text));
        }
    }

    /// `UndefinedDefine` (Kernel/KDefine.HC:43): reports the name and throws.
    // shortcut: no ST_ERR_ST colour prefix on the message; add it with DolDoc output.
    fn undefined(&mut self, name: &[u8]) {
        let mut m = b"Undefined Define: '".to_vec();
        m.extend_from_slice(name);
        m.extend_from_slice(b"'.\n");
        self.put(&m);
        self.raise(i64::from_le_bytes(*b"UndefDef"));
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

    /// Prints `text`; an exception the output threw is thrown when the service returns.
    fn put(&mut self, text: &[u8]) {
        // SAFETY: `back` is set by `Back::call` and lives while code runs.
        if let Some(ch) = unsafe { self.back.as_ref() }.and_then(|b| b.put(text)) {
            self.raise(ch as i64);
        }
    }

    /// Raises `ch` unless an exception is already raised: the first one is thrown.
    fn raise(&mut self, ch: i64) {
        if self.thrown == 0 {
            self.throw = ch;
            self.thrown = 1;
        }
    }
}

/// `PTR_STARS_NUM`: a class is five records, one per pointer depth (PrsLib.HC:40-60).
const DEPTHS: usize = 5;
const HTT_DEFINE_STR: i64 = 0x04;
const HTT_CLASS: i64 = 0x10;
const HTT_INTERNAL_TYPE: i64 = 0x20;

// The symbol table as HolyC sees it: records in the layout of Kernel/KernelA.HH:639-848,
// which `klib::hc` holds, made from the compiler's table.
impl Svc {
    fn table<'a>(&self) -> Option<&'a Syms> {
        // SAFETY: `syms` points to the shared table, which outlives the call.
        unsafe { self.syms.as_ref() }
    }

    /// A zeroed record: its links and unset members are NULL. Null when memory is out.
    fn alloc<T>(&mut self, n: usize) -> *mut T {
        let size = core::mem::size_of::<T>() * n;
        // SAFETY: `back` is set while code is compiled or runs.
        let a = unsafe { self.back.as_mut() }
            .and_then(|b| b.alloc(size.max(1)))
            .unwrap_or(0) as *mut u8;
        if !a.is_null() {
            // SAFETY: `size` bytes were just allocated at `a`.
            unsafe { a.write_bytes(0, size) };
        }
        a.cast()
    }

    fn string(&mut self, s: &[u8]) -> *mut u8 {
        let a: *mut u8 = self.alloc(s.len() + 2);
        if !a.is_null() {
            // SAFETY: the block holds the text and two NULs, so a list ends.
            unsafe { core::ptr::copy_nonoverlapping(s.as_ptr(), a, s.len()) };
        }
        a
    }

    /// The records of a class; the one for `stars` pointer depth is `stars` records on.
    fn class(&mut self, id: usize, stars: u8) -> *mut CHashClass {
        let a = match self.recs.get(&id) {
            Some(&a) => a as *mut CHashClass,
            None => {
                let a: *mut CHashClass = self.alloc(DEPTHS);
                if a.is_null() {
                    return a;
                }
                self.recs.insert(id, a as u64);
                self.class_fill(id, a);
                a
            }
        };
        a.wrapping_add(usize::from(stars.min(4)))
    }

    /// Writes the records of class `id` at `a`. Run again when the class is defined,
    /// because a record made for a forward reference has no members yet.
    fn class_fill(&mut self, id: usize, a: *mut CHashClass) {
        let Some(s) = self.table() else {
            return;
        };
        let c = &s.classes[id];
        let name = self.string(&c.name);
        let ty = if c.raw.is_some() {
            HTT_INTERNAL_TYPE
        } else {
            HTT_CLASS
        };
        let base = c.base.map_or(core::ptr::null_mut(), |b| self.class(b, 0));
        let fwd = c
            .fwd
            .map_or(core::ptr::null_mut(), |f| self.class(f.class, f.stars));
        // SAFETY: `a` holds `DEPTHS` records; every record written below is a fresh,
        // zeroed allocation of its class.
        unsafe {
            for d in 0..DEPTHS {
                let r = a.add(d);
                (*r).r#type = ty as u32;
                (*r).str = name;
                (*r).ptr_stars_cnt = d as u8;
                (*r).raw_type = if d == 0 { c.raw.unwrap_or(10) } else { 10 };
                (*r).size = if d == 0 { c.size } else { 8 };
            }
            (*a).neg_offset = c.neg_offset;
            (*a).member_cnt = c.members.len() as u32;
            (*a).base_class = base;
            (*a).fwd_class = fwd;
            let mut link: *mut *mut CMemberLst = &raw mut (*a).member_lst_and_root;
            for (i, m) in c.members.iter().enumerate() {
                let r: *mut CMemberLst = self.alloc(1);
                if r.is_null() {
                    return;
                }
                link.write_unaligned(r);
                link = &raw mut (*r).next;
                (*a).last_in_member_lst = r;
                (*r).str = self.string(&m.name);
                (*r).member_class = self.class(m.ty.class, m.ty.stars);
                (*r).offset = m.offset;
                (*r).size = m.size;
                // `dim` is a CArrayDim inside the record; its chain holds the dimensions.
                (*r).dim.total_cnt = m.count();
                let mut prev: *mut CArrayDim = &raw mut (*r).dim;
                for k in 0..m.dims.len() {
                    let d: *mut CArrayDim = self.alloc(1);
                    if d.is_null() {
                        return;
                    }
                    (*prev).next = d;
                    (*d).cnt = m.dims[k];
                    (*d).total_cnt = m.dims[k..].iter().fold(1i64, |x, &y| x.wrapping_mul(y));
                    prev = d;
                }
                let mut mlink: *mut *mut CMemberLstMeta = &raw mut (*r).meta;
                for (k, (key, v)) in m.meta.iter().enumerate() {
                    let t: *mut CMemberLstMeta = self.alloc(1);
                    if t.is_null() {
                        return;
                    }
                    mlink.write_unaligned(t);
                    mlink = &raw mut (*t).next;
                    (*t).str = self.string(key);
                    let is_str = matches!(v, crate::ast::Init::Expr(crate::ast::Expr::Str(_)));
                    (*t).flags = is_str.into();
                    (*t).user_data = self
                        .back
                        .as_ref()
                        .and_then(|b| b.meta.get(&(id, i, k)).copied())
                        .unwrap_or(0);
                }
            }
        }
    }

    /// In the kernel, the hash table of the running task (`Syms::scope`).
    fn task_table(&self) -> Option<*mut klib::hc::CHashTable> {
        let t = self.table()?.scope?();
        (t != 0).then_some(t as *mut klib::hc::CHashTable)
    }

    /// A zeroed hash entry of `size` bytes named `name`, of the running task's heap,
    /// which `HashDel` can free.
    fn entry<T>(&mut self, name: &[u8], ty: i64) -> *mut T {
        // SAFETY: `back` is set while code is compiled or runs.
        let Some(b) = (unsafe { self.back.as_mut() }) else {
            return core::ptr::null_mut();
        };
        let size = core::mem::size_of::<T>();
        let (Some(e), Some(st)) = (
            (b.host.alloc)(size, true),
            (b.host.alloc)(name.len() + 1, true),
        ) else {
            return core::ptr::null_mut();
        };
        // SAFETY: both blocks were just allocated with these sizes; every hash class
        // starts with the members of `CHash`.
        unsafe {
            (e as *mut u8).write_bytes(0, size);
            core::ptr::copy_nonoverlapping(name.as_ptr(), st as *mut u8, name.len());
            (st as *mut u8).add(name.len()).write(0);
            let h = e as *mut klib::hc::CHash;
            (*h).str = st as *mut u8;
            (*h).r#type = ty as u32;
        }
        e as *mut T
    }

    /// The `CDbgInfo` of function `f`, made from the table the back end kept, or NULL.
    fn dbg_info(&mut self, f: crate::sym::FunId) -> *mut klib::hc::CDbgInfo {
        // SAFETY: `back` is set while code is compiled or runs.
        let Some(b) = (unsafe { self.back.as_mut() }) else {
            return core::ptr::null_mut();
        };
        let Some((first, last, body)) = b.dbg.remove(&f) else {
            return core::ptr::null_mut();
        };
        let mut v = alloc::vec![first, last];
        v.extend(body);
        let Some(p) = (b.host.alloc)(v.len() * 4, true) else {
            return core::ptr::null_mut();
        };
        // SAFETY: the block was just allocated with room for `v`.
        unsafe { core::ptr::copy_nonoverlapping(v.as_ptr(), p as *mut u32, v.len()) };
        p as *mut klib::hc::CDbgInfo
    }

    /// A NUL-terminated copy of `text` in the task's code heap, or NULL.
    fn cstr(&mut self, text: &[u8]) -> *mut u8 {
        // SAFETY: `back` is set while code is compiled or runs.
        let Some(p) =
            (unsafe { self.back.as_mut() }).and_then(|b| (b.host.alloc)(text.len() + 1, true))
        else {
            return core::ptr::null_mut();
        };
        let p = p as *mut u8;
        // SAFETY: the block was just allocated with room for the text and its NUL.
        unsafe {
            core::ptr::copy_nonoverlapping(text.as_ptr(), p, text.len());
            p.add(text.len()).write(0);
        }
        p
    }

    /// Kernel only: puts a definition into the running task's hash table, where HolyC
    /// code finds it with `HashFind` (Track-F-TempleOS-On-UEFI.md 4.5). `addr` is the
    /// code of a function or the storage of a global.
    pub fn publish(&mut self, name: &[u8], sym: &Sym, addr: u64) {
        use klib::hc::*;
        let Some(table) = self.task_table() else {
            return;
        };
        let Some(s) = self.table() else {
            return;
        };
        // SAFETY: `table` is the running task's table; each entry is fresh, zeroed and
        // of its class's size.
        unsafe {
            match sym {
                Sym::Define(text) => {
                    let h: *mut CHashDefineStr = self.entry(name, HTT_DEFINE_STR | HTF_PUBLIC);
                    let data = self.cstr(text);
                    if h.is_null() || data.is_null() {
                        return;
                    }
                    (*h).data = data;
                    (*h).cnt = -1;
                    klib::hash::hash_add(h, table);
                }
                Sym::Fun(f) => {
                    let fun = &s.funs[*f];
                    let public = if fun.flags & crate::sym::FSF_PUBLIC != 0 {
                        HTF_PUBLIC
                    } else {
                        0
                    };
                    let h: *mut CHashFun = self.entry(name, HTT_FUN | public);
                    if h.is_null() {
                        return;
                    }
                    (*h).exe_addr = addr as *mut u8;
                    (*h).arg_cnt = fun.arg_cnt as u32;
                    // The locals' area below RBP, negative (PrsStmt.HC:170).
                    (*h).size = fun.size & !7;
                    (*h).return_class = self.class(fun.ret.class, fun.ret.stars);
                    (*h).src_link = self.cstr(&fun.src);
                    (*h).dbg_info = self.dbg_info(*f);
                    klib::hash::hash_add(h, table);
                    if let Some(f) = self.back.as_ref().and_then(|b| b.host.last_fun) {
                        f(h as u64);
                    }
                }
                Sym::Glbl(g) => {
                    let v = &s.glbls[*g].var;
                    let h: *mut CHashGlblVar = self.entry(name, HTT_GLBL_VAR | HTF_PUBLIC);
                    if h.is_null() {
                        return;
                    }
                    (*h).data_addr = addr as *mut u8;
                    (*h).src_link = self.cstr(&s.glbls[*g].src);
                    (*h).size = s.size(v.ty).wrapping_mul(v.count());
                    (*h).var_class = self.class(v.ty.class, v.ty.stars);
                    (*h).dim.total_cnt = v.count();
                    // The storage belongs to the code heap of the task, not to the entry.
                    (*h).flags = GVF_ALIAS;
                    klib::hash::hash_add(h, table);
                }
                Sym::Class(c) => {
                    let known = self.recs.contains_key(c);
                    let a = self.class(*c, 0);
                    if a.is_null() {
                        return;
                    }
                    if known {
                        self.class_fill(*c, a);
                    }
                    // A class declared `extern` and defined later is one entry.
                    if self.published.insert(*c) {
                        klib::hash::hash_add(a, table);
                    }
                }
                _ => {}
            }
        }
    }

    /// `CMemberLstMeta` named `needle` of the member list entry `ml`, which HolyC code
    /// passed.
    fn meta_find(&self, needle: &[u8], ml: i64) -> *mut CMemberLstMeta {
        // SAFETY: `ml` points to such a record, as on the original.
        unsafe {
            let mut meta = (*(ml as *mut CMemberLst)).meta;
            while !meta.is_null() && cstr((*meta).str as i64) != needle {
                meta = (*meta).next;
            }
            meta
        }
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
                let r: *mut CHashDefineStr = s.alloc(1);
                if r.is_null() {
                    return 0;
                }
                let (n, d) = (s.string(name), s.copy(name).unwrap_or(0));
                // SAFETY: a fresh record of this class.
                unsafe {
                    (*r).r#type = HTT_DEFINE_STR as u32;
                    (*r).str = n;
                    (*r).data = d as *mut u8;
                    (*r).cnt = -1;
                }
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
        let m = s.meta_find(unsafe { cstr(f[0]) }, f[1]);
        // SAFETY: null or a record of the member's list.
        unsafe { m.as_ref() }.map_or(0, |m| m.user_data)
    })
}

extern "win64" fn member_meta_find(a: *const i64, s: *mut Svc) -> i64 {
    // SAFETY: a string from HolyC code.
    with(s, a, 2, false, |s, f, _| {
        s.meta_find(unsafe { cstr(f[0]) }, f[1]) as i64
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
    // SAFETY: the thunk passes the `Svc` the back end owns, alive while code runs, and
    // the caller's argument slots. `back` is set before code runs and lives as long. Under
    // the host's lock no other task borrows the services.
    unsafe {
        if s.is_null() {
            return 0;
        }
        // The thunk copies the result and the raised exception into its own frame and
        // then calls `done`, so another task's service cannot take them in between.
        if let Some(lock) = (*s).back.as_ref().and_then(|b| b.host.serve) {
            lock(true);
        }
        let s = &mut *s;
        let (fixed, extra) = args(a, n, varargs);
        f(s, fixed, extra)
    }
}

/// What a service thunk calls once it has read the service's result: the end of the
/// host's lock that `with` took.
pub(crate) extern "win64" fn done(_: *const i64, s: *mut Svc) -> i64 {
    // SAFETY: the thunk passes the services the back end owns; `back` lives while code runs.
    if let Some(lock) =
        unsafe { s.as_ref().and_then(|s| s.back.as_ref()) }.and_then(|b| b.host.serve)
    {
        lock(false);
    }
    0
}

extern "win64" fn stream_print(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 1, true, |s, f, v| {
        // CMisc.HC:68-80
        let text = s.format(f[0], v).unwrap_or_default();
        // SAFETY: as in `with`.
        let task = unsafe { s.back.as_ref() }
            .and_then(|b| b.host.task)
            .map_or(0, |f| f());
        match s.streams.iter_mut().rev().find(|t| t.0 == task) {
            Some(t) => t.1.extend(text),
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

/// `PassTrace`, where the system has no function of that name.
extern "win64" fn pass_trace(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 1, false, |s, f, _| s.pass_trace(f[0]))
}

extern "win64" fn define_load(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, false, |s, f, _| {
        // SAFETY: strings from HolyC code.
        let (name, text) = unsafe { (cstr(f[0]).to_vec(), cstr(f[1]).to_vec()) };
        s.def(name, text);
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
        s.def(name, text);
        0
    })
}

extern "win64" fn define_print(a: *const i64, s: *mut Svc) -> i64 {
    with(s, a, 2, true, |s, f, v| {
        let text = s.format(f[1], v).unwrap_or_default();
        // SAFETY: a string from HolyC code.
        s.def(unsafe { cstr(f[0]) }.to_vec(), text);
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
