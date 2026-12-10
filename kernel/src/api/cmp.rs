//! The compiler as HolyC code drives it: `CmpCtrlNew`, `Lex` and the `Lex*` helpers,
//! `ExeCmdLine`, `ExeFile` (Compiler/Lex.HC, LexLib.HC, PrsExp.HC, PrsLib.HC, CMain.HC,
//! CMisc.HC, OptLib.HC, Kernel/KTask.HC:302).
//!
//! A `CCmpCtrl` that HolyC code holds is a real record of `KernelA.HH`, but the lexing is
//! done by a `holyc::prs::Prs` kept beside it, found by the record's address. After each
//! call the members HolyC code reads are written back: `token`, `cur_str`,
//! `cur_str_len`, `cur_i64`, `cur_f64`, `hash_entry` and `lex_include_stk`. Before each
//! call two are read: `htc.hash_table_lst` (NULL turns off define expansion) and the
//! `CCF_USE_LAST_U16` flag (give the last character again).
use super::strs::new;
use super::{Free, s};
use crate::{cpu, hc, job, mem};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::mem::zeroed;
use core::ptr::null_mut;
use holyc::exp::Val;
use holyc::lex::Tok;
use holyc::prs::Prs;
use klib::hc::*;

// SAFETY: all-zero bytes are a valid `CCmpGlbls`; Adam only reads it.
pub static mut cmp: CCmpGlbls = unsafe { zeroed() };

/// The parser of each `CCmpCtrl`, by the record's address, with the task that made it.
static mut CCS: BTreeMap<usize, (usize, Box<Prs<'static>>)> = BTreeMap::new();

fn ccs() -> &'static mut BTreeMap<usize, (usize, Box<Prs<'static>>)> {
    // SAFETY: every caller holds the compiler lock (`hc::op`), which no task holds while
    // HolyC code runs, and no reference to the map itself is held across such a call. A parser lives in its own box, so a reference to it stays
    // valid while HolyC code adds or removes other entries.
    unsafe { (&raw mut CCS).as_mut().unwrap_unchecked() }
}

/// The parser of `cc`. A record that `CmpCtrlNew` did not make throws.
fn prs<'a>(cc: *mut CCmpCtrl) -> &'a mut Prs<'static> {
    match ccs().get_mut(&(cc as usize)) {
        Some((_, p)) => p,
        None => crate::task::throw(u64::from_le_bytes(*b"Compiler")),
    }
}

pub fn CmpCtrlNew(buf: *mut u8, flags: i64, filename: *mut u8) -> *mut CCmpCtrl {
    let fs = cpu::fs();
    let cc = super::CAlloc(size_of::<CCmpCtrl>() as i64, null_mut()).cast::<CCmpCtrl>();
    let f = super::CAlloc(size_of::<CLexFile>() as i64, null_mut()).cast::<CLexFile>();
    let name = if filename.is_null() {
        new(holyc::lex::TMP.as_bytes()) // not made absolute (`Compiler/Lex.HC:50`)
    } else {
        super::FileNameAbs(filename, 0)
    };
    // SAFETY: fresh, zeroed records; `Fs` is the running task.
    unsafe {
        klib::que::que_init(cc);
        (*cc).flags = flags;
        (*cc).opts = 1 << OPTf_WARN_UNUSED_VAR | 1 << OPTf_WARN_HEADER_MISMATCH;
        let table = (*fs).hash_table;
        (*cc).htc.hash_mask = HTG_TYPE_MASK - HTT_IMPORT_SYS_SYM;
        (*cc).htc.define_hash_table = table;
        (*cc).htc.hash_table_lst = table;
        (*cc).htc.glbl_hash_table = table;
        (*cc).htc.local_hash_table = table;
        (*cc).char_bmp_alpha_numeric = if flags & CCF_KEEP_AT_SIGN != 0 {
            (&raw const klib::str::CHAR_BMP_ALPHA_NUMERIC_NO_AT)
                .cast_mut()
                .cast()
        } else {
            (&raw const klib::str::CHAR_BMP_ALPHA_NUMERIC)
                .cast_mut()
                .cast()
        };
        (*f).depth = -1;
        (*f).full_name = name;
        (*f).buf = buf;
        (*f).buf_ptr = buf;
        (*f).line_start = buf;
        (*f).line_num = 1;
        (*cc).lex_include_stk = f;
        (*cc).cur_buf_ptr = buf;
    }
    let ok = hc::op(|| {
        let Some(mut p) = hc::prs() else {
            return false;
        };
        if p.push_file(
            alloc::string::String::from_utf8_lossy(s(name)).into_owned(),
            s(buf),
        )
        .is_err()
        {
            return false;
        }
        if flags & CCF_PMT != 0 {
            // The prompt runs HolyC code, outside the compiler lock.
            p.more = Some(Box::new(|| Some(hc::unlocked(super::cmd_line_pmt))));
        }
        // A task killed during a compile never calls `CmpCtrlDel`; its record died with its
        // heap, so its parser is dropped here.
        ccs().retain(|_, (t, _)| crate::task::task_validate(*t as *mut CTask));
        ccs().insert(cc as usize, (fs as usize, Box::new(p)));
        true
    });
    if !ok {
        crate::task::throw(u64::from_le_bytes(*b"Compiler"));
    }
    cc
}

pub fn CmpCtrlDel(cc: *mut CCmpCtrl) {
    // The parser is dropped here, outside HolyC code, under the compiler lock.
    hc::op(|| drop(ccs().remove(&(cc as usize))));
    // SAFETY: a record made by `CmpCtrlNew`.
    unsafe {
        let f = (*cc).lex_include_stk;
        if !f.is_null() {
            if (*cc).flags & CCF_DONT_FREE_BUF == 0 && (*f).flags & LFSF_DOC == 0 {
                Free((*f).buf);
            }
            Free((*f).full_name);
            Free(f.cast());
        }
        Free((*cc).cur_str);
        Free((*cc).dollar_buf);
        Free(cc.cast());
    }
}

pub fn CmpCtrlSize(cc: *mut CCmpCtrl) -> i64 {
    // SAFETY: a record made by `CmpCtrlNew`.
    unsafe {
        let f = (*cc).lex_include_stk;
        let mut res = super::MSize2((*cc).cur_str) + super::MSize2(cc.cast());
        if !f.is_null() {
            res += super::MSize2((*f).full_name) + super::MSize2(f.cast());
            if (*cc).flags & CCF_DONT_FREE_BUF == 0 {
                res += super::MSize2((*f).buf);
            }
        }
        res
    }
}

/// Prints a lexer or parser error at the position of `p` and throws `'Compiler'`.
/// The text is dropped before the throw, which skips destructors.
fn except(cc: *mut CCmpCtrl, msg: &[u8]) -> ! {
    except_lines(cc, &[msg], None)
}

/// `except` with one `LexExcept` line per message, all at the same position, and at
/// the token, file and line of `at` when given, else at the current token.
fn except_lines(cc: *mut CCmpCtrl, msgs: &[&[u8]], at: Option<(&[u8], &[u8], usize)>) -> ! {
    // The message is put together under the compiler lock, in a buffer on this stack, and
    // printed outside it and caught: printing runs the key devices' HolyC code, which may
    // wait for another task's compile. Nothing owned lives across that call.
    let mut buf = [0u8; 1024];
    let mut n = 0;
    hc::op(|| {
        let mut push = |b: &[u8]| {
            let k = b.len().min(buf.len() - 1 - n);
            buf[n..n + k].copy_from_slice(&b[..k]);
            n += k;
        };
        // SAFETY: a read of the console's flags (`get_out_of_dollar`, `PrintErr`).
        let flags = unsafe { (&raw const crate::console::TEXT.raw_flags).read_unaligned() };
        if super::IsRaw() && flags & RWF_IN_DOLLAR != 0 {
            push(b"$");
        }
        for msg in msgs {
            if let Some(st) = super::strs::define_text(b"ST_ERR_ST") {
                push(&st);
            }
            push(msg);
            let p = prs(cc);
            // `LexPutPos` (`Compiler/CExcept.HC:50`); cut, so a long string leaves room for the position.
            match at {
                Some((t, _, _)) => push(t),
                None => {
                    let t = p.token_text();
                    push(&t[..t.len().min(96)]);
                }
            }
            let (file, line) = p.lex.put_pos();
            let (file, line) = at.map_or((file.as_bytes(), line), |a| (a.1, a.2));
            push(file);
            push(b",");
            let mut digits = [0u8; 20];
            let mut i = digits.len();
            let mut v = line;
            loop {
                i -= 1;
                digits[i] = b'0' + (v % 10) as u8;
                v /= 10;
                if v == 0 {
                    break;
                }
            }
            push(&digits[i..]);
            push(b"\n");
        }
    });
    let ptr = buf.as_mut_ptr();
    let threw = hc::unlocked(|| job::tried(|| super::PutS(ptr)));
    // SAFETY: a record made by `CmpCtrlNew`; `Fs` is the running task.
    unsafe {
        (*cc).error_cnt += msgs.len() as i64;
        if threw {
            crate::task::throw((*cpu::fs()).except_ch as u64);
        }
    }
    job::compile_error_quiet()
}

/// `except` for an error of the parser, which it takes and drops before the throw. An
/// error inside an expression gets the second line of `PrsExpression` (PrsExp.HC:286-288).
fn except_err(cc: *mut CCmpCtrl, e: holyc::prs::Error) -> ! {
    // An exception compiler output threw (`Error::throw`) passes on as it is: no message,
    // no error count.
    let e = job::rethrow(e);
    let mut msg = [0u8; 64];
    let n = e.msg.len().min(msg.len());
    msg[..n].copy_from_slice(&e.msg.as_bytes()[..n]);
    // The token, file and line the parser stopped at, which can differ from the current one (`I64 b[]={}`
    // stops at `]`, stmt.rs); cut as in `except`.
    let mut tok = [0u8; 96];
    let k = e.tok.len().min(tok.len());
    tok[..k].copy_from_slice(&e.tok[..k]);
    let mut file = [0u8; 256];
    let f = e.file.len().min(file.len());
    file[..f].copy_from_slice(&e.file.as_bytes()[..f]);
    let (second, line) = (e.parse_error, e.line);
    drop(e);
    let msgs: &[&[u8]] = if second {
        &[&msg[..n], b"Compiler Parse Error at "]
    } else {
        &[&msg[..n]]
    };
    except_lines(cc, msgs, Some((&tok[..k], &file[..f], line)))
}

/// Gives back the last character when HolyC code set `CCF_USE_LAST_U16`, and reads
/// whether defines expand.
fn sync_in(cc: *mut CCmpCtrl) -> &'static mut Prs<'static> {
    let p = prs(cc);
    // SAFETY: a record made by `CmpCtrlNew`.
    unsafe {
        if (*cc).flags & CCF_USE_LAST_U16 != 0 {
            (*cc).flags &= !CCF_USE_LAST_U16;
            p.lex.unget((*cc).last_U16 as u8);
        }
        p.set_defines(!(*cc).htc.hash_table_lst.is_null());
    }
    p
}

/// Writes the current token into the record.
fn sync_out(cc: *mut CCmpCtrl, tok: &Tok) -> i64 {
    // SAFETY: a record made by `CmpCtrlNew`; `Fs` is the running task.
    unsafe {
        let str_tok = |cc: *mut CCmpCtrl, text: &[u8]| {
            Free((*cc).cur_str);
            (*cc).cur_str = new(text);
            (*cc).cur_str_len = text.len() as i64 + 1;
        };
        (*cc).hash_entry = null_mut();
        (*cc).token = match tok {
            Tok::Eof => 0,
            Tok::Ident(n) => {
                str_tok(cc, n);
                let table = (*cc).htc.hash_table_lst;
                if !table.is_null() {
                    let mask = (*cc).htc.hash_mask;
                    (*cc).hash_entry = klib::hash::hash_find(n, table, mask, 1).cast();
                }
                TK_IDENT
            }
            Tok::Str(v) => {
                str_tok(cc, v);
                TK_STR
            }
            Tok::I64(i) => {
                (*cc).cur_i64 = *i;
                TK_I64
            }
            Tok::Char(c) => {
                (*cc).cur_i64 = *c as i64;
                TK_CHAR_CONST
            }
            Tok::F64(f) => {
                (*cc).cur_f64 = *f;
                TK_F64
            }
            Tok::Op(c) => *c as i64,
            Tok::InsBin(n) => {
                (*cc).cur_i64 = *n as i64;
                TK_INS_BIN
            }
            Tok::InsBinSize(n) => {
                (*cc).cur_i64 = *n as i64;
                TK_INS_BIN_SIZE
            }
        };
        (*cc).token
    }
}

pub fn Lex(cc: *mut CCmpCtrl) -> i64 {
    hc::op(|| {
        let p = sync_in(cc);
        if let Err(e) = p.advance() {
            except_err(cc, e);
        }
        sync_out(cc, &p.tok)
    })
}

pub fn LexGetChar(cc: *mut CCmpCtrl) -> i64 {
    let c = hc::op(|| sync_in(cc).lex.getc());
    // SAFETY: a record made by `CmpCtrlNew`.
    unsafe { (*cc).last_U16 = c as i64 };
    c as i64
}

/// `_len` is declared `I64` and used as a pointer.
pub fn LexFirstRem(cc: *mut CCmpCtrl, marker: *mut u8, len: i64) -> *mut u8 {
    let len = len as *mut i64;
    let marker = s(marker);
    // `LexGetChar` can run the prompt, which is HolyC code, and `new` the HeapLog hook.
    job::holding(Vec::new(), |text| {
        loop {
            let c = LexGetChar(cc) as u8;
            if c == 0 || marker.contains(&c) {
                if c != 0 {
                    // SAFETY: a record made by `CmpCtrlNew`.
                    unsafe { (*cc).flags |= CCF_USE_LAST_U16 };
                }
                break;
            }
            text.push(c);
        }
        if !len.is_null() {
            // SAFETY: the caller's variable.
            unsafe { len.write_unaligned(text.len() as i64) };
        }
        new(text)
    })
}

pub fn LexExtStr(cc: *mut CCmpCtrl, size: *mut i64, lex_next: bool) -> *mut u8 {
    // The current string with its length, which may count NUL bytes (`LexLib.HC:248`).
    let piece = |cc: *mut CCmpCtrl| -> &[u8] {
        // SAFETY: a record made by `CmpCtrlNew`; `cur_str` holds `cur_str_len` bytes.
        unsafe {
            let (p, n) = ((*cc).cur_str, (*cc).cur_str_len - 1);
            if p.is_null() || n <= 0 {
                &[]
            } else {
                core::slice::from_raw_parts(p, n as usize)
            }
        }
    };
    // The result lives on the HolyC heap: `Lex` can throw, which skips Rust destructors.
    let (mut st, mut len) = (new(piece(cc)), piece(cc).len());
    // SAFETY: as above; `st` holds `len` bytes and a NUL.
    unsafe {
        while (*cc).token == TK_STR {
            if !lex_next && LexGetChar(cc) != b'\\' as i64 {
                (*cc).flags |= CCF_USE_LAST_U16;
                break;
            }
            if Lex(cc) == TK_STR {
                let joined = [core::slice::from_raw_parts(st, len), piece(cc)].concat();
                Free(st);
                len = joined.len();
                st = super::strs::new_vec(joined);
            }
        }
        if !size.is_null() {
            size.write_unaligned(len as i64 + 1);
        }
    }
    st
}

pub fn LexExcept(cc: *mut CCmpCtrl, msg: *mut u8) {
    hc::op(|| except(cc, s(msg)))
}

pub fn PrsKeyWord(cc: *mut CCmpCtrl) -> i64 {
    hc::op(|| prs(cc).keyword().map_or(-1, i64::from))
}

/// `LexExpression2Bin` and the call: the value and whether it is `F64`.
fn expression(cc: *mut CCmpCtrl) -> Val {
    hc::op(|| {
        let p = sync_in(cc);
        let v = match p.lex_expression() {
            Ok(v) => v,
            Err(e) => except_err(cc, e),
        };
        sync_out(cc, &p.tok);
        v
    })
}

pub fn LexExpression(cc: *mut CCmpCtrl) -> i64 {
    match expression(cc) {
        Val::I(i) => i,
        Val::F(f) => f.to_bits() as i64,
    }
}

/// `PassTrace` (CMisc.HC:50-56): sets which passes the compiler lists, in its
/// `pass_trace`, and returns the old value (decision I65).
pub fn PassTrace(i: i64) -> i64 {
    crate::hc::pass_trace(i)
}

/// `LexExpression2Bin` (PrsExp.HC:1117): the expression compiled into a block of the
/// task's code heap, which the caller runs with `Call` and frees.
pub fn LexExpression2Bin(cc: *mut CCmpCtrl, _type: *mut i64) -> *mut u8 {
    let Some((addr, f)) = hc::op(|| {
        let p = sync_in(cc);
        let r = match p.lex_expression_bin() {
            Ok(r) => r?,
            Err(e) => except_err(cc, e),
        };
        sync_out(cc, &p.tok);
        Some(r)
    }) else {
        return null_mut();
    };
    if !_type.is_null() {
        // SAFETY: the caller's variable.
        unsafe { *_type = if f { RT_F64 } else { RT_I64 } };
    }
    addr as *mut u8
}

pub fn LexExpressionI64(cc: *mut CCmpCtrl) -> i64 {
    match expression(cc) {
        Val::I(i) => i,
        Val::F(f) => f as i64,
    }
}

pub fn LexExpressionF64(cc: *mut CCmpCtrl) -> f64 {
    match expression(cc) {
        Val::I(i) => i as f64,
        Val::F(f) => f,
    }
}

fn point(cc: *mut CCmpCtrl, n: usize) -> [i32; 3] {
    let mut v = [0; 3];
    // SAFETY: a record made by `CmpCtrlNew`.
    let tok = || unsafe { (*cc).token };
    if tok() != b'(' as i64 {
        except(cc, b"Expecting '(' at ");
    }
    Lex(cc);
    for (i, x) in v.iter_mut().enumerate().take(n) {
        *x = LexExpressionI64(cc) as i32;
        let (want, msg): (u8, &[u8]) = if i + 1 < n {
            (b',', b"Expecting ',' at ")
        } else {
            (b')', b"Expecting ')' at ")
        };
        if tok() != want as i64 {
            except(cc, msg);
        }
        Lex(cc);
    }
    v
}

pub fn LexD2I32(cc: *mut CCmpCtrl, p: *mut CD2I32) -> *mut CD2I32 {
    let [x, y, _] = point(cc, 2);
    // SAFETY: the caller's point.
    unsafe {
        (*p).x = x;
        (*p).y = y;
    }
    p
}

pub fn LexD3I32(cc: *mut CCmpCtrl, p: *mut CD3I32) -> *mut CD3I32 {
    let [x, y, z] = point(cc, 3);
    // SAFETY: the caller's point.
    unsafe {
        (*p).x = x;
        (*p).y = y;
        (*p).z = z;
    }
    p
}

/// `LexAttachDoc` (Lex.HC:325): lexes the text of a document from here on. The text
/// is what `DocSave` stores, which the lexer reads as it reads a `.HC` file.
// shortcut: `tmpf->cur_entry` does not follow the lexer, so `EdRI` (DocCodeTools.HC) sees
// no entries; it needs the lexer to walk `CDocEntry` lists as the original does.
pub fn LexAttachDoc(
    cc: *mut CCmpCtrl,
    _tmpf: *mut CLexFile,
    doc: *mut CDoc,
    abs_filename: *mut u8,
    _doc_e: *mut CDocEntry,
    _col: i64,
) {
    let mut size = 0i64;
    let buf = if doc.is_null() {
        super::FileRead(abs_filename, &mut size, null_mut())
    } else {
        job::call_ext_str(b"DocSave", &[doc as i64, &raw mut size as i64]) as *mut u8
    };
    let text = if buf.is_null() {
        &[][..]
    } else {
        // SAFETY: `DocSave` and `FileRead` return a block of `size` bytes.
        unsafe { core::slice::from_raw_parts(buf, size.max(0) as usize) }
    };
    // SAFETY: a record made by `CmpCtrlNew`.
    let name = unsafe { s((*(*cc).lex_include_stk).full_name).to_vec() };
    let r = hc::op(|| {
        prs(cc).push_file(
            alloc::string::String::from_utf8_lossy(&name).into_owned(),
            text,
        )
    });
    mem::free(buf);
    drop(name);
    if let Err(e) = r {
        except_err(cc, e);
    }
}

pub fn ExeCmdLine(cc: *mut CCmpCtrl) -> i64 {
    // SAFETY: a record made by `CmpCtrlNew`.
    let exe_blk = unsafe { (*cc).flags } & CCF_EXE_BLK != 0;
    hc::op(|| {
        let p = sync_in(cc);
        match p.exe_cmd_line(exe_blk) {
            Ok(v) => {
                sync_out(cc, &p.tok);
                v
            }
            Err(e) => except_err(cc, e),
        }
    })
}

// shortcut: of the flags only `CCF_JUST_LOAD` is honoured; `CCF_CMD_LINE`
// (DocTerm.HC:126) is ignored until a caller needs it.
pub fn ExeFile(name: *mut u8, ccf_flags: i64) -> i64 {
    // The text includes `name` with `.HC.Z` by default, and errors in it name `name`
    // as given (`Compiler/CMain.HC:617`).
    let name2 = super::ExtDft(name, c"HC.Z".as_ptr() as *mut u8);
    let mut text = b"#include \"".to_vec();
    text.extend_from_slice(s(name2));
    text.extend_from_slice(b"\";");
    // `ExePutS` gives 0 for `'Compiler'` and `'Break'` (`Compiler/CMain.HC:590`). Another
    // exception is thrown once `text` is dropped.
    let r = job::exe_catch(&text, Some(s(name)), ccf_flags & CCF_JUST_LOAD != 0);
    drop(text);
    Free(name2); // 5.03 leaks it on an exception it passes on (CMain.HC:618-621)
    r.unwrap_or_else(|ch| crate::task::throw(ch))
}

/// `Cmp` (`Compiler/CMain.HC:419`) as a compile check: it compiles the file ahead of time
/// and returns the error count, but writes no `.BIN` file and no map (RustPort-Plan
/// section 10, I30). The only caller on the desktop is the editor's compile check
/// (`Adam/DolDoc/DocCodeTools.HC:441`).
pub fn Cmp(filename: *mut u8, _map_name: *mut u8, _out_name: *mut u8, _drv_let: u8) -> i64 {
    let name = super::ExtDft(filename, c"PRJ.Z".as_ptr() as *mut u8);
    let mut text = b"#include \"".to_vec();
    text.extend_from_slice(s(name));
    text.extend_from_slice(b"\";");
    Free(name);
    let r = hc::cmp(&text);
    drop(text);
    let errs = match r {
        Ok(()) => 0,
        Err(e) => {
            job::print_error(job::rethrow(e));
            1 // the compiler stops at its first error
        }
    };
    crate::print!("Errs:{errs} Warns:0 Code:0 Size:0\n");
    errs
}

/// `Load` (`Kernel/KLoad.HC:181`): with `LDF_JUST_LOAD`, the second half of the editor's
/// compile check, it returns NULL and reads nothing, since `Cmp` wrote no module. A
/// `.BIN` module cannot be loaded (I30).
pub fn Load(_filename: *mut u8, ld_flags: i64, _bfh_addr: *mut CBinFile) -> *mut u8 {
    if ld_flags & LDF_JUST_LOAD == 0 {
        hc::unbound("Load");
    }
    null_mut()
}

/// `LastFun` (CMisc.HC:12): calls the function the running task defined last.
pub fn LastFun(argc: i64, argv: *mut i64) -> i64 {
    // SAFETY: `Fs` is the running task; `last_fun` is a record the compiler published.
    let f = unsafe { (*cpu::fs()).last_fun };
    // SAFETY: as above.
    if f.is_null() || unsafe { (*f).exe_addr }.is_null() {
        return 0;
    }
    // SAFETY: the caller passes `argc` arguments for the function.
    unsafe {
        let args = core::slice::from_raw_parts(argv, argc.max(0) as usize);
        crate::task::call((*f).exe_addr as u64, args)
    }
}

pub fn RunFile(name: *mut u8, ccf_flags: i64, argc: i64, argv: *const i64) -> i64 {
    ExeFile(name, ccf_flags);
    LastFun(argc, argv.cast_mut())
}

/// The compiler published a function record into the running task's table.
pub fn last_fun(h: u64) {
    // SAFETY: `Fs` is the running task.
    unsafe { (*cpu::fs()).last_fun = h as *mut CHashFun };
    // Built with KERNEL_TRACE set, the log names each function's address, so that an
    // address in a fault dump can be found in HolyC code.
    if option_env!("KERNEL_TRACE").is_some() {
        // SAFETY: a record the compiler just published.
        let (addr, name) = unsafe {
            (
                (*(h as *mut CHashFun)).exe_addr,
                s((*(h as *mut CHashFun)).str),
            )
        };
        crate::log!(
            "fun {:x} {}",
            addr as u64,
            alloc::string::String::from_utf8_lossy(name)
        );
    }
}

pub fn OptClassFwd(mut c: *mut CHashClass) -> *mut CHashClass {
    // SAFETY: a class record and its forward chain.
    unsafe {
        while !(*c).fwd_class.is_null() {
            c = (*c).fwd_class;
        }
    }
    c
}
