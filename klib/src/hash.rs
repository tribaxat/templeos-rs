//! Hash tables and the Define lists kept in them, ported from Kernel/KHashA.HC,
//! KHashB.HC and KDefine.HC.
//!
//! The original takes the table and the heap from `Fs`; here the callers pass them.
//! It also disables interrupts while it relinks a bucket; the kernel wraps the calls.
//! Left out until the compiler is connected in phase 4: `HashSrcFileSet`, `HashPublic`,
//! and the colour strings of KDefine.HC, which belong to the graphics code.
use crate::cstr;
use crate::hc::*;
use crate::mem::log::{calloc, free, malloc, str_new};
use alloc::vec::Vec;
use core::mem::size_of;
use core::ptr::null_mut;

/// `HashStr` (KHashA.HC:3).
pub fn hash_str(st: &[u8]) -> i64 {
    let mut h = 0u64;
    for &c in st {
        h = (h << 1).wrapping_add(u64::from(c)).wrapping_add(h >> 63);
    }
    h.wrapping_add(h >> 16).wrapping_add(h >> 15 & 1) as i64
}

/// `HashBucketFind` (KHashA.HC:105).
///
/// # Safety
/// `table` is a hash table made by [`hash_table_new`].
pub unsafe fn hash_bucket_find(needle: &[u8], table: *mut CHashTable) -> *mut *mut CHash {
    // SAFETY: the body has `mask + 1` buckets.
    unsafe {
        (*table)
            .body
            .add((hash_str(needle) & (*table).mask) as usize)
    }
}

/// `SYS_HASH_SINGLE_TABLE_FIND` (KHashA.HC:39): the entry and the pointer that links it.
/// `instance` counts down over the matches, across the tables of a chain.
unsafe fn find(
    needle: &[u8],
    table: *mut CHashTable,
    mask: i64,
    instance: &mut i64,
) -> (*mut CHash, *mut *mut CHash) {
    if *instance == 0 {
        return (null_mut(), null_mut());
    }
    // SAFETY: the callers pass a well-formed table; every entry has a string.
    unsafe {
        let mut link = hash_bucket_find(needle, table);
        loop {
            let e = *link;
            if e.is_null() {
                return (e, link);
            }
            if (*e).r#type & mask as u32 != 0 && cstr((*e).str) == needle {
                *instance = instance.wrapping_sub(1);
                if *instance == 0 {
                    (*e).use_cnt = (*e).use_cnt.wrapping_add(1);
                    return (e, link);
                }
            }
            link = &raw mut (*e).next;
        }
    }
}

/// `HashSingleTableFind` (KHashA.HC:140): the `instance`-th entry named `needle` whose
/// type has a bit of `mask`, or null. Finding an entry counts a use.
///
/// # Safety
/// `table` is a well-formed hash table.
pub unsafe fn hash_single_table_find(
    needle: &[u8],
    table: *mut CHashTable,
    mask: i64,
    mut instance: i64,
) -> *mut CHash {
    // SAFETY: guaranteed by the caller.
    unsafe { find(needle, table, mask, &mut instance).0 }
}

/// `HashFind` (KHashA.HC:126): as [`hash_single_table_find`], through the chain of tables.
///
/// # Safety
/// `table` is null or a well-formed hash table, as is every table it links to.
pub unsafe fn hash_find(
    needle: &[u8],
    mut table: *mut CHashTable,
    mask: i64,
    mut instance: i64,
) -> *mut CHash {
    // SAFETY: guaranteed by the caller.
    unsafe {
        while !table.is_null() {
            let e = find(needle, table, mask, &mut instance).0;
            if !e.is_null() {
                return e;
            }
            table = (*table).next;
        }
    }
    null_mut()
}

/// `HashAdd` (KHashA.HC:168): puts the entry first in its bucket.
///
/// # Safety
/// `tmph` is an entry with a string that is in no table; `table` is a hash table.
pub unsafe fn hash_add<T>(tmph: *mut T, table: *mut CHashTable) {
    let tmph = tmph as *mut CHash;
    // SAFETY: guaranteed by the caller.
    unsafe { hash_add_after(tmph, hash_bucket_find(cstr((*tmph).str), table)) }
}

/// `HashAddAfter` (KHashA.HC:189): links the entry in behind `pred`, an entry or a bucket.
///
/// # Safety
/// `tmph` is an entry that is in no table; `pred` is a bucket or the `next` of an entry.
pub unsafe fn hash_add_after(tmph: *mut CHash, pred: *mut *mut CHash) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        (*tmph).next = *pred;
        *pred = tmph;
    }
}

/// `HashRemDel` (KHashA.HC:206): unlinks and frees `tmph` if it is the `instance`-th
/// entry of its name and type in `table`.
///
/// # Safety
/// `tmph` is null or an entry on the heap; `table` is a well-formed hash table.
pub unsafe fn hash_rem_del<T>(tmph: *mut T, table: *mut CHashTable, mut instance: i64) -> bool {
    let tmph = tmph as *mut CHash;
    if tmph.is_null() {
        return false;
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        let mask = i64::from((*tmph).r#type) & !HTG_FLAGS_MASK;
        let (e, link) = find(cstr((*tmph).str), table, mask, &mut instance);
        if e.is_null() || e != tmph {
            return false;
        }
        *link = (*e).next;
        hash_del(e);
    }
    true
}

/// `HashTypeNum` (KHashB.HC:1): the bit number of the entry's type, -1 without one.
///
/// # Safety
/// `tmph` is null or points to an entry.
pub unsafe fn hash_type_num<T>(tmph: *mut T) -> i64 {
    // SAFETY: guaranteed by the caller.
    match unsafe { (tmph as *mut CHash).as_ref() }.map(|h| i64::from(h.r#type) & HTG_TYPE_MASK) {
        Some(t) if t != 0 => i64::from(t.trailing_zeros()),
        _ => -1,
    }
}

/// `HashVal` (KHashB.HC:9): the value most callers want from an entry.
///
/// # Safety
/// `tmph` is null or points to an entry that is as large as its type says.
#[allow(non_upper_case_globals)] // the original's names
pub unsafe fn hash_val(tmph: *mut CHash) -> i64 {
    // SAFETY: the type bit tells which class the entry is.
    unsafe {
        match hash_type_num(tmph) {
            HTt_EXPORT_SYS_SYM => (*(tmph as *mut CHashExport)).val,
            HTt_IMPORT_SYS_SYM => (*(tmph as *mut CHashImport)).module_base as i64,
            HTt_DEFINE_STR | HTt_CLASS | HTt_INTERNAL_TYPE | HTt_WORD | HTt_DICT_WORD
            | HTt_OPCODE | HTt_HELP_FILE => tmph as i64,
            HTt_GLBL_VAR => {
                let g = tmph as *mut CHashGlblVar;
                if (*g).flags & GVF_EXTERN != 0 {
                    &raw mut (*g).data_addr as i64
                } else {
                    (*g).data_addr as i64
                }
            }
            HTt_FUN => {
                let f = tmph as *mut CHashFun;
                if (*f).flags >> Cf_EXTERN & 1 != 0 {
                    tmph as i64
                } else {
                    (*f).exe_addr as i64
                }
            }
            HTt_REG => {
                let r = tmph as *mut CHashReg;
                i64::from((*r).reg_num) | i64::from((*r).reg_type) << 8
            }
            HTt_KEYWORD | HTt_ASM_KEYWORD | HTt_MODULE | HTt_FILE | HTt_FRAME_PTR => {
                (*(tmph as *mut CHashGeneric)).user_data0
            }
            _ => 0,
        }
    }
}

/// `HashTableNew` (KHashB.HC:50): a table of `size` buckets, a power of two. Null when
/// memory is out.
///
/// # Safety
/// `hc` is a live heap control.
pub unsafe fn hash_table_new(size: i64, hc: *mut CHeapCtrl) -> *mut CHashTable {
    if size < 1 {
        return null_mut(); // the original makes a table whose mask reaches outside its body
    }
    // SAFETY: both allocations are checked before use.
    unsafe {
        let table = calloc(size_of::<CHashTable>() as i64, hc) as *mut CHashTable;
        if table.is_null() {
            return table;
        }
        (*table).body = calloc(size << 3, hc).cast();
        if (*table).body.is_null() {
            free(table.cast());
            return null_mut();
        }
        (*table).mask = size - 1;
        table
    }
}

/// `LinkedLstDel` (KDataTypes.HC:1): frees a list linked through each node's first member.
unsafe fn linked_lst_del(mut lst: *mut u8) {
    // SAFETY: the callers pass a list of heap allocations.
    unsafe {
        while !lst.is_null() {
            let next = (lst as *mut *mut u8).read_unaligned();
            free(lst);
            lst = next;
        }
    }
}

/// `HashDel` (KHashB.HC:59): frees an entry and what it owns.
///
/// # Safety
/// `tmph` is null or an unlinked entry on the heap, as large as its type says.
pub unsafe fn hash_del(tmph: *mut CHash) {
    if tmph.is_null() {
        return;
    }
    // SAFETY: the type bits tell which members the entry has.
    unsafe {
        let t = i64::from((*tmph).r#type);
        if t & HTT_DICT_WORD == 0 {
            free((*tmph).str);
        }
        if t & HTG_SRC_SYM != 0 {
            let s = tmph as *mut CHashSrcSym;
            free((*s).src_link);
            free((*s).idx);
            free((*s).import_name);
            linked_lst_del((*s).ie_lst.cast());
            if t & (HTT_FUN | HTT_EXPORT_SYS_SYM) != 0 {
                free((*s).dbg_info.cast());
            }
            if t & (HTT_FUN | HTT_CLASS) != 0 {
                // shortcut: the member list leaks. `ClassMemberLstDel` is the compiler's;
                // connect it in phase 4, when the first function or class entry exists.
            } else if t & HTT_DEFINE_STR != 0 {
                free((*(tmph as *mut CHashDefineStr)).data);
            } else if t & HTT_GLBL_VAR != 0 {
                let g = tmph as *mut CHashGlblVar;
                if (*g).flags & GVF_ALIAS == 0 {
                    free((*g).data_addr);
                }
                linked_lst_del((*g).dim.next.cast());
                let f = (*g).fun_ptr;
                if !f.is_null() {
                    hash_del(f.sub(usize::from((*f).ptr_stars_cnt)).cast());
                }
            }
        } else if t & HTT_FILE != 0 {
            free((*(tmph as *mut CHashGeneric)).user_data0 as *mut u8);
        }
        free(tmph.cast());
    }
}

/// `HashTableDel` (KHashB.HC:91).
///
/// # Safety
/// `table` is null or a hash table on the heap whose entries [`hash_del`] can free.
pub unsafe fn hash_table_del(table: *mut CHashTable) {
    if table.is_null() {
        return;
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        for i in 0..=(*table).mask {
            let mut tmph = *(*table).body.add(i as usize);
            while !tmph.is_null() {
                let next = (*tmph).next;
                hash_del(tmph);
                tmph = next;
            }
        }
        free((*table).body.cast());
        free(table.cast());
    }
}

/// `HashTablePurge` (KHashB.HC:109): deletes the exported symbols that a newer function
/// or variable of the same name replaced. Returns how many.
///
/// # Safety
/// As for [`hash_table_del`].
pub unsafe fn hash_table_purge(table: *mut CHashTable) -> i64 {
    let mut res = 0;
    if table.is_null() {
        return 0;
    }
    // SAFETY: guaranteed by the caller. The entry after `tmph` is read before any
    // deletion, and only entries after `tmph` are deleted.
    unsafe {
        for i in 0..=(*table).mask {
            let mut tmph = *(*table).body.add(i as usize);
            while !tmph.is_null() {
                // The original reads this before the deletion, so the walk steps onto a
                // freed entry when the next one is deleted; reading it afterwards visits
                // the same entries without that.
                if i64::from((*tmph).r#type) & (HTT_FUN | HTT_GLBL_VAR) != 0 {
                    let mut older = (*tmph).next; // older entries come later in the chain
                    while !older.is_null() {
                        let t = i64::from((*older).r#type);
                        let invalid = t & HTG_TYPE_MASK == HTT_INVALID;
                        if (t & HTT_EXPORT_SYS_SYM != 0 || invalid)
                            && cstr((*older).str) == cstr((*tmph).str)
                        {
                            if invalid {
                                (*older).r#type = HTT_KEYWORD as u32; // or it would not be found
                            }
                            hash_rem_del(older, table, 1);
                            res += 1;
                            break;
                        }
                        older = (*older).next;
                    }
                }
                tmph = (*tmph).next;
            }
        }
    }
    res
}

/// `HashGenericAdd` (KHashB.HC:142). Null when memory is out.
///
/// # Safety
/// `table` is a hash table and `hc` a live heap control.
pub unsafe fn hash_generic_add(
    name: &[u8],
    r#type: i64,
    user_data: [i64; 3],
    table: *mut CHashTable,
    hc: *mut CHeapCtrl,
) -> *mut CHashGeneric {
    // SAFETY: both allocations are checked before use.
    unsafe {
        let res = calloc(size_of::<CHashGeneric>() as i64, hc) as *mut CHashGeneric;
        if res.is_null() {
            return res;
        }
        (*res).str = str_new(name, hc);
        if (*res).str.is_null() {
            free(res.cast());
            return null_mut();
        }
        (*res).r#type = r#type as u32;
        [(*res).user_data0, (*res).user_data1, (*res).user_data2] = user_data;
        hash_add(res, table);
        res
    }
}

/// The entries of a list: strings that each end in a zero, up to an empty one.
fn entries(lst: &[u8]) -> impl Iterator<Item = &[u8]> {
    lst.split(|&c| c == 0).take_while(|e| !e.is_empty())
}

/// `HashLstAdd` (KHashB.HC:192): adds each entry of a list with its number as
/// `user_data0`. An entry starting with `@` is another name for the number before it.
/// Returns the count of numbers.
///
/// # Safety
/// As for [`hash_generic_add`].
pub unsafe fn hash_lst_add(
    lst: &[u8],
    r#type: i64,
    table: *mut CHashTable,
    hc: *mut CHeapCtrl,
) -> i64 {
    let mut i = 0;
    for e in entries(lst) {
        let name = e.strip_prefix(b"@").unwrap_or_else(|| {
            i += 1;
            e
        });
        // SAFETY: guaranteed by the caller.
        unsafe { hash_generic_add(name, r#type, [i - 1, 0, 0], table, hc) };
    }
    i
}

/// `FramePtr` (KHashB.HC:222): the value of a named frame pointer, 0 without one.
///
/// # Safety
/// `table` is a task's hash table.
pub unsafe fn frame_ptr(name: &[u8], table: *mut CHashTable) -> i64 {
    // SAFETY: an entry of this type is a `CHashGeneric`.
    unsafe {
        let h = hash_find(name, table, HTT_FRAME_PTR, 1) as *mut CHashGeneric;
        if h.is_null() { 0 } else { (*h).user_data0 }
    }
}

/// `FramePtrSet` (KHashB.HC:237): returns the old value.
///
/// # Safety
/// As for [`frame_ptr`].
pub unsafe fn frame_ptr_set(name: &[u8], val: i64, table: *mut CHashTable) -> i64 {
    // SAFETY: as in `frame_ptr`.
    unsafe {
        let h = hash_find(name, table, HTT_FRAME_PTR, 1) as *mut CHashGeneric;
        if h.is_null() {
            return 0;
        }
        let old = (*h).user_data0;
        (*h).user_data0 = val;
        old
    }
}

/// `FramePtrDel` (KHashB.HC:248): removes the entry and returns its value.
///
/// # Safety
/// As for [`frame_ptr`].
pub unsafe fn frame_ptr_del(name: &[u8], table: *mut CHashTable) -> i64 {
    // SAFETY: as in `frame_ptr`.
    unsafe {
        let h = hash_find(name, table, HTT_FRAME_PTR, 1) as *mut CHashGeneric;
        if h.is_null() {
            return 0;
        }
        let res = (*h).user_data0;
        hash_rem_del(h, table, 1);
        res
    }
}

/// The lists `SysDefinesLoad` loads (KDefine.HC:96). The source writes the unused
/// entries with the shifted space, which the lexer turns into a space.
pub const SYS_DEFINES: [(&[u8], &[u8]); 10] = [
    (b"ST_OFF_ON", b"Off\0On\0"),
    (b"ST_HTT_TYPES", b"ExportSysSym\0ImportSysSym\0DefineStr\0GlbVar\0Class\0IntType\0Funct\0Word\0DictWord\0KeyWord\0AsmKeyWord\0OpCode\0Reg\0File\0Module\0HelpFile\0Frame Ptr\0 \0 \0 \0 \0 \0 \0Private\0Public\0Export\0Import\0Imm\0Goto\0Res\0Unres\0Local\0"),
    (b"ST_DAYS_OF_WEEK", b"Sunday\0Monday\0Tuesday\0Wednesday\0Thursday\0Friday\0Saturday\0"),
    (b"ST_MONTHS", b"January\0February\0March\0April\0May\0June\0July\0August\0September\0October\0November\0December\0"),
    (b"ST_FILE_ATTRS", b"R\0H\0S\0V\0D\0A\0 \0 \0X\0T\0Z\0C\0F\0"),
    (b"ST_FILE_UTIL_FLAGS", b"r\0d\0i\0a\0c\0R\0p\0m\0x\0s\0D\0F\0T\0$\0S\0A\0J\0G\0Z\0O\0P\0f\0l\0lb\0la\0"),
    (b"ST_BLKDEV_TYPES", b"NULL\0RAM\0ATA\0FILE_READ\0FILE_WRITE\0ATAPI\0"),
    (b"ST_DRV_TYPES", b"NULL\0REDSEA\0FAT32\0ISO9660\0NTFS\0UNKNOWN\0"),
    (b"ST_COLORS", b"BLACK\0BLUE\0GREEN\0CYAN\0RED\0PURPLE\0BROWN\0LTGRAY\0DKGRAY\0LTBLUE\0LTGREEN\0LTCYAN\0LTRED\0LTPURPLE\0YELLOW\0WHITE\0"),
    (b"ST_INT_NAMES", b"Divide Error\0SingleStep\0NMI\0Breakpoint\0Overflow\0BOUND Range Exceeded\0Invalid Opcode\0No Math Coprocessor\0Double Fault\0Coprocessor Segment Fault\0Invalid TASK\0Segment Not Present\0Stk Segment Fault\0General Protection\0Page Fault\0 \0Math Fault\0Alignment Check\0Machine Check\0SIMD Exception\0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0 \0MP Crash\0Wake\0Dbg\0"),
];

/// A new define entry named `dname` whose source link is the caller's address. Null when
/// memory is out.
unsafe fn define_new(dname: &[u8], caller: i64, hc: *mut CHeapCtrl) -> *mut CHashDefineStr {
    // SAFETY: the allocations are checked before use; `hash_del` frees a partial entry.
    unsafe {
        let h = calloc(size_of::<CHashDefineStr>() as i64, hc) as *mut CHashDefineStr;
        if h.is_null() {
            return h;
        }
        (*h).r#type = HTT_DEFINE_STR as u32;
        (*h).str = str_new(dname, hc);
        (*h).src_link = str_new(alloc::format!("AD:0x{caller:X}").as_bytes(), hc);
        h
    }
}

/// Adds a finished entry to the table, or frees it and returns null if a part is missing.
unsafe fn define_add(h: *mut CHashDefineStr, table: *mut CHashTable) -> *mut CHashDefineStr {
    // SAFETY: `h` is null or came from `define_new`.
    unsafe {
        if h.is_null() {
            return h;
        }
        if (*h).str.is_null() || (*h).src_link.is_null() || (*h).data.is_null() {
            free((*h).sub_idx.cast());
            hash_del(h.cast());
            return null_mut();
        }
        hash_add(h, table);
        h
    }
}

/// `DefineLoad` (KDefine.HC:1): a define whose value is one string.
///
/// # Safety
/// `table` is a hash table and `hc` a live heap control.
pub unsafe fn define_load(
    dname: &[u8],
    st: &[u8],
    caller: i64,
    table: *mut CHashTable,
    hc: *mut CHeapCtrl,
) -> *mut CHashDefineStr {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let h = define_new(dname, caller, hc);
        if !h.is_null() {
            (*h).data = str_new(st, hc);
            (*h).cnt = -1;
        }
        define_add(h, table)
    }
}

/// `DefineLstLoad` (KDefine.HC:13): a define whose value is a list. The index points
/// into the entry's own copy of the list; the original's points into the caller's.
///
/// # Safety
/// As for [`define_load`].
pub unsafe fn define_lst_load(
    dname: &[u8],
    lst: &[u8],
    caller: i64,
    table: *mut CHashTable,
    hc: *mut CHeapCtrl,
) -> *mut CHashDefineStr {
    let len: usize = entries(lst).map(|e| e.len() + 1).sum();
    let cnt = entries(lst).filter(|e| e[0] != b'@').count();
    // SAFETY: guaranteed by the caller; `data` has `len + 1` bytes and `sub_idx` `cnt` slots.
    unsafe {
        let h = define_new(dname, caller, hc);
        if h.is_null() {
            return h;
        }
        (*h).cnt = cnt as i64;
        let (data, idx) = (
            calloc(len as i64 + 1, hc),
            malloc(cnt as i64 * 8, hc).cast::<*mut u8>(),
        );
        ((*h).data, (*h).sub_idx) = (data, idx);
        if data.is_null() || idx.is_null() {
            free(idx.cast());
            (*h).sub_idx = null_mut();
            free(data);
            (*h).data = null_mut();
            return define_add(h, table);
        }
        data.copy_from_nonoverlapping(lst.as_ptr(), len.min(lst.len()));
        let (mut at, mut n) = (0, 0);
        for e in entries(lst) {
            if e[0] != b'@' {
                idx.add(n).write(data.add(at));
                n += 1;
            }
            at += e.len() + 1;
        }
        define_add(h, table)
    }
}

/// The lists of `CmpLoadDefines` (Compiler/CInit.HC:204), which the compiler loads into
/// Adam's table at boot (CMain.HC:693); `ClassRep` and the debugger print through them.
pub const CMP_DEFINES: [(&[u8], &[u8]); 14] = [
    (b"ST_RAW_TYPES", b"\0\0I0\0U0\0I8\0U8\0I16\0U16\0I32\0U32\0I64\0U64\0F32\0UF32\0F64\0UF64\0\0"),
    (b"ST_NATURAL_TYPES", b"I8\0U8\0I16\0U16\0I32\0U32\0I64\0U64\0F64\0String\0\0"),
    (b"ST_INT_SIZE_TYPES", b"I8\0U8\0I16\0U16\0I32\0U32\0I64\0U64\0\0"),
    (b"ST_TY_TYPES", b"NULL\0STK\0IMM\0REG\0DISP\0SIB\0RIP\0\0"),
    (b"ST_U8_REGS", b"AL\0CL\0DL\0BL\0AH\0CH\0DH\0BH\0R8u8\0R9u8\0R10u8\0R11u8\0R12u8\0R13u8\0R14u8\0R15u8\0\0"),
    (b"ST_U8_REX_REGS", b"AL\0CL\0DL\0BL\0RSPu8\0RBPu8\0RSIu8\0RDIu8\0R8u8\0R9u8\0R10u8\0R11u8\0R12u8\0R13u8\0R14u8\0R15u8\0\0"),
    (b"ST_U16_REGS", b"AX\0CX\0DX\0BX\0SP\0BP\0SI\0DI\0R8u16\0R9u16\0R10u16\0R11u16\0R12u16\0R13u16\0R14u16\0R15u16\0\0"),
    (b"ST_U32_REGS", b"EAX\0ECX\0EDX\0EBX\0ESP\0EBP\0ESI\0EDI\0R8u32\0R9u32\0R10u32\0R11u32\0R12u32\0R13u32\0R14u32\0R15u32\0\0"),
    (b"ST_U64_REGS", b"RAX\0RCX\0RDX\0RBX\0RSP\0RBP\0RSI\0RDI\0R8\0R9\0R10\0R11\0R12\0R13\0R14\0R15\0\0"),
    (b"ST_MM_REGS", b"MM0\0MM1\0MM2\0MM3\0MM4\0MM5\0MM6\0MM7\0\0"),
    (b"ST_XMM_REGS", b"XMM0\0XMM1\0XMM2\0XMM3\0XMM4\0XMM5\0XMM6\0XMM7\0\0"),
    (b"ST_ARG_TYPES", b"NONE\0REL8\0REL16\0REL32\0IMM8\0IMM16\0IMM32\0IMM64\0UIMM8\0UIMM16\0UIMM32\0UIMM64\0R8\0R16\0R32\0R64\0RM8\0RM16\0RM32\0RM64\0M8\0M16\0M32\0M64\0M1632\0M16N32\0M16N16\0M32N32\0MOFFS8\0MOFFS16\0MOFFS32\0MOFFS64\0AL\0AX\0EAX\0RAX\0CL\0DX\0\0SREG\0SS\0DS\0ES\0FS\0GS\0CS\0ST0\0STI\0MM\0MM32\0MM64\0XMM\0XMM32\0XMM64\0XMM128\0XMM0\0\0"),
    (b"ST_SEG_REGS", b"ES\0CS\0SS\0DS\0FS\0GS\0\0"),
    (b"ST_FSTK_REGS", b"ST0\0ST1\0ST2\0ST3\0ST4\0ST5\0ST6\0ST7\0\0"),
];

/// `SysDefinesLoad` (KDefine.HC:96). False when memory is out.
///
/// # Safety
/// As for [`define_load`].
pub unsafe fn sys_defines_load(table: *mut CHashTable, hc: *mut CHeapCtrl) -> bool {
    // SAFETY: guaranteed by the caller.
    SYS_DEFINES
        .iter()
        .chain(CMP_DEFINES.iter())
        .all(|(n, l)| !unsafe { define_lst_load(n, l, 0, table, hc) }.is_null())
}

/// The define named `dname`, searched as `Define` does (KDefine.HC:44), or null. The
/// original throws `'UndefDef'` for a missing define with a name.
///
/// # Safety
/// `table` is null or a well-formed chain of hash tables.
pub unsafe fn define_find(dname: &[u8], table: *mut CHashTable) -> *mut CHashDefineStr {
    // SAFETY: an entry of this type is a `CHashDefineStr`.
    unsafe { hash_find(dname, table, HTT_DEFINE_STR, 1).cast() }
}

/// `DefineSub` (KDefine.HC:54): entry `sub` of a define list, or null.
///
/// # Safety
/// `h` is a define entry.
pub unsafe fn define_sub(sub: i64, h: *mut CHashDefineStr) -> *mut u8 {
    // SAFETY: a list entry has `cnt` slots in `sub_idx`; a string entry has `cnt` -1.
    unsafe {
        if 0 <= sub && sub < (*h).cnt {
            *(*h).sub_idx.add(sub as usize)
        } else {
            null_mut()
        }
    }
}

/// The value of a define as bytes: a list with the zero after each entry, a string
/// without its zero. This is what `%Z` and `LstMatch` read.
///
/// # Safety
/// `h` is a define entry.
pub unsafe fn define_bytes(h: *mut CHashDefineStr) -> Vec<u8> {
    // SAFETY: a list ends in an empty entry; a string ends in a zero.
    unsafe {
        let mut p = (*h).data;
        let mut res = cstr(p).to_vec();
        while (*h).cnt >= 0 && *p != 0 {
            p = p.add(cstr(p).len() + 1);
            res.push(0);
            res.extend(cstr(p));
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::tests::heap;
    use crate::str::lst_match;
    use alloc::format;
    use alloc::string::String;

    /// Recomputes what `tools/scripts/probes/HashRef.HC` printed on the reference machine.
    #[test]
    fn reference() {
        let (_ram, _bp, hc) = heap(4000);
        let strs: [&[u8]; 7] = [
            b"",
            b"a",
            b"ab",
            b"Print",
            b"ST_DAYS_OF_WEEK",
            b"The quick brown fox jumps over the lazy dog, twice over, to fill 64 bits",
            b"\xFF\xFE\x80\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF",
        ];
        let text = include_bytes!("../tests/ref/Hash.txt");
        let mut lines = text.split(|&c| c == b'\n').filter(|l| !l.is_empty());
        let mut want = || String::from_utf8_lossy(lines.next().unwrap()).into_owned();
        for s in strs {
            let line = want();
            assert_eq!(
                line.rsplit_once('=').unwrap().1,
                format!("{}", hash_str(s)),
                "{line}"
            );
        }
        // SAFETY: the heap outlives the table.
        unsafe {
            let table = hash_table_new(256, hc);
            assert!(sys_defines_load(table, hc));
            for (dname, _) in SYS_DEFINES {
                let (h, d) = (define_find(dname, table), String::from_utf8_lossy(dname));
                assert_eq!(want(), format!("DefineCnt(\"{d}\")={}", { (*h).cnt }));
                let cnt = (*h).cnt;
                for i in -1..=cnt {
                    let p = define_sub(i, h);
                    let e = if p.is_null() { b"NULL" } else { cstr(p) };
                    let e = String::from_utf8_lossy(e).replace('$', "$$"); // as `%Q` prints it
                    assert_eq!(want(), format!("DefineSub({i},\"{d}\")={e}"));
                }
            }
            let days = define_bytes(define_find(b"ST_DAYS_OF_WEEK", table));
            let m = |flags| lst_match(b"tuesday", &days, flags);
            assert_eq!(
                want(),
                format!("DefineMatch(\"tuesday\")={},{}", m(0), m(LMF_IGNORE_CASE))
            );
            let h = hash_find(b"ST_COLORS", table, HTT_DEFINE_STR, 1);
            let none = hash_type_num(null_mut::<CHash>());
            assert_eq!(want(), format!("HashTypeNum={},{none}", hash_type_num(h)));
            assert!(lines.next().is_none());
            let used = (*hc).used_u8s;
            hash_table_del(table);
            assert!({ (*hc).used_u8s } < used);
        }
    }

    #[test]
    fn instances_chains_and_removal() {
        let (_ram, _bp, hc) = heap(4000);
        // SAFETY: the heap outlives the tables.
        unsafe {
            let (inner, outer) = (hash_table_new(4, hc), hash_table_new(4, hc));
            (*inner).next = outer;
            let old = calloc(size_of::<CHashExport>() as i64, hc) as *mut CHashExport;
            ((*old).str, (*old).r#type) = (str_new(b"x", hc), HTT_EXPORT_SYS_SYM as u32);
            hash_add(old, inner);
            let new = hash_generic_add(b"x", HTT_FRAME_PTR, [2, 0, 0], inner, hc);
            let far = hash_generic_add(b"x", HTT_FRAME_PTR, [3, 0, 0], outer, hc);
            assert_eq!(hash_find(b"x", inner, HTG_ALL, 1), new.cast()); // the newest first
            assert_eq!(hash_find(b"x", inner, HTG_ALL, 2), old.cast());
            assert_eq!(hash_find(b"x", inner, HTG_ALL, 3), far.cast()); // the count goes on
            assert_eq!(hash_find(b"x", inner, HTT_EXPORT_SYS_SYM, 1), old.cast());
            assert!(hash_single_table_find(b"x", inner, HTG_ALL, 3).is_null());
            assert!(hash_find(b"y", inner, HTG_ALL, 1).is_null());
            assert_eq!({ (*old).use_cnt }, 2);
            assert_eq!(hash_val(far.cast()), 3);

            assert_eq!(frame_ptr(b"x", inner), 2);
            assert_eq!(frame_ptr_set(b"x", 7, inner), 2);
            assert!(!hash_rem_del(far, inner, 1)); // it is in the other table
            assert_eq!(frame_ptr_del(b"x", inner), 7);
            assert_eq!(frame_ptr(b"x", inner), 3);

            // A newer function entry replaces the export of the same name.
            (*hash_generic_add(b"x", HTT_KEYWORD, [0; 3], inner, hc)).r#type = HTT_FUN as u32;
            assert_eq!(hash_table_purge(inner), 1);
            assert!(hash_find(b"x", inner, HTT_EXPORT_SYS_SYM, 1).is_null());

            assert_eq!(
                hash_lst_add(b"zero\0one\0@uno\0two\0", HTT_KEYWORD, outer, hc),
                3
            );
            assert_eq!(hash_val(hash_find(b"uno", outer, HTT_KEYWORD, 1)), 1);
            assert_eq!(hash_val(hash_find(b"two", outer, HTT_KEYWORD, 1)), 2);

            let d = define_load(b"NAME", b"value", 0x1234, outer, hc);
            assert_eq!(cstr((*d).src_link), b"AD:0x1234");
            assert_eq!(define_bytes(d), b"value");
            assert!(define_sub(0, d).is_null());
        }
    }
}
