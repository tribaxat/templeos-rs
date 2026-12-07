//! What the desktop needs from the kernel beyond phase 3: the globals of `Kernel/KGlbls.HC`
//! that Adam fills, key devices (`Kernel/KeyDev.HC`), hash helpers (`KHashB.HC`,
//! `Compiler/CHash.HC`), window values (`Kernel/Display.HC`), the task queue
//! (`Kernel/Sched.HC`) and the small functions of `Kernel/KMisc.HC`, `KDefine.HC` and
//! `StrB.HC`.
use super::s;
use super::strs::{format, puts};
use crate::{console, cpu, mem, task, timer};
use core::mem::zeroed;
use core::ptr::{addr_of_mut, null_mut};
use klib::hc::*;
use klib::que::{bt, lbtr, lbts, que_init, que_ins, que_rem};
use x86_64::instructions::interrupts::without_interrupts;

// SAFETY of the zeroed globals: all-zero bytes are valid for these plain-data classes, and
// the original starts them zeroed too (KGlbls.HC:1).
pub static mut sys_macro_head: CJob = unsafe { zeroed() };
pub static mut sys_macro_task: *mut CTask = null_mut();
pub static mut sys_clip_doc: *mut CDoc = null_mut();
pub static mut sys_task_being_scrn_updated: *mut CTask = null_mut();
pub static mut sys_os_version: f64 = 5.030;
pub static mut ac: CAutoCompleteGlbls = unsafe { zeroed() };
pub static mut acd: CAutoCompleteDictGlbls = unsafe { zeroed() };
pub static mut dbg: CDbgGlbls = unsafe { zeroed() };
pub static mut keydev: CKeyDevGlbls = unsafe { zeroed() };
pub static mut ms: CMsStateGlbls = unsafe { zeroed() };
pub static mut ms_last: CMsStateGlbls = unsafe { zeroed() };
pub static mut ms_grid: CGridGlbls = unsafe { zeroed() };
pub static mut ms_hard: CMsHardStateGlbls = unsafe { zeroed() };
pub static mut ms_hard_last: CMsHardStateGlbls = unsafe { zeroed() };
pub static mut scrncast: CScrnCastGlbls = unsafe { zeroed() };
/// HolyC function pointers Adam installs.
pub static mut fp_update_ctrls: usize = 0;
pub static mut fp_doc_put: usize = 0;
pub static mut fp_set_std_palette: usize = 0;

/// What `mem_boot_base` points just past: the header of the kernel's binary, which
/// `LoadDocDefines` reads (`Adam/ADefine.HC:5`). It describes the loaded PE image.
// SAFETY: all-zero bytes are a valid header.
static mut KERNEL_BIN: CBinFile = unsafe { zeroed() };

unsafe extern "C" {
    /// The start of the kernel's PE image, defined by the linker.
    static __ImageBase: u8;
}

/// The parts of `SysGlblsInit` and `KeyDevInit` (KMain.HC:10,51-54, KeyDev.HC:201) the
/// kernel had no use for before Adam: queue heads and the two built-in key devices.
pub fn desk_init() {
    // SAFETY: runs in Adam before any HolyC code. The PE header gives the image size
    // (`e_lfanew` at 0x3C, `SizeOfImage` 80 bytes into the NT headers).
    unsafe {
        let base = &raw const __ImageBase;
        let nt = base.add((base.add(0x3C).cast::<u32>().read_unaligned()) as usize);
        let bin = addr_of_mut!(KERNEL_BIN);
        (*bin).bin_signature = BIN_SIGNATURE_VAL as u32;
        (*bin).org = base as i64;
        (*bin).file_size = nt.add(80).cast::<u32>().read_unaligned() as i64;
        super::mem_boot_base = (bin as u64 + size_of::<CBinFile>() as u64) as u32;
        que_init(addr_of_mut!(sys_macro_head).cast::<CQue>());
        que_init(addr_of_mut!(scrncast.snd_head).cast::<CQue>());
        let kd = addr_of_mut!(keydev);
        (*kd).fp_ctrl_alt_cbs = super::ACAlloc(26 * 8) as usize;
        (*kd).ctrl_alt_no_shift_descs = super::ACAlloc(26 * 8).cast();
        (*kd).ctrl_alt_shift_descs = super::ACAlloc(26 * 8).cast();
        que_init(addr_of_mut!((*kd).put_key_head).cast::<CQue>());
    }
    KeyDevAdd(KD_FILTER, KD_FILTER, 0x4000_0000, false);
    KeyDevAdd(KD_RAW, KD_RAW, 0x6000_0000, false);
}

// Key devices (KeyDev.HC). The two built-in ones are Rust: their entries hold these marks
// instead of HolyC addresses, and the walk below runs them directly.
const KD_FILTER: usize = 1;
const KD_RAW: usize = 2;

/// `KDInputFilterPutKey` and `KDRawPutKey` (KeyDev.HC:94-130).
fn builtin_put(mark: usize, text: &[u8], sc: i64) -> bool {
    let fs = cpu::fs();
    match mark {
        // SAFETY: `Fs` is the running task.
        KD_FILTER if unsafe { bt(&raw const (*fs).task_flags, TASKf_INPUT_FILTER_TASK) } => {
            for &ch in text {
                crate::kbd::task_msg(fs, null_mut(), MSG_KEY_DOWN, ch as i64, sc, 0);
            }
            true
        }
        KD_RAW if super::IsRaw() => {
            text.iter().copied().for_each(console::put_char);
            true
        }
        _ => false,
    }
}

/// Calls a HolyC function that returns `Bool`; NULL gives false.
fn hc_bool(f: usize, args: &[i64]) -> bool {
    // SAFETY: a key device's HolyC function, whose arguments `args` matches.
    f != 0 && unsafe { task::call(f as u64, args) } as u8 != 0
}

/// Walks the key devices from the first; `f` returns true when an entry took the output.
fn key_devs(mut f: impl FnMut(*mut CKeyDevEntry) -> bool) {
    let fs = cpu::fs();
    // SAFETY: the running task and the key device queue, which Adam's code may extend.
    unsafe {
        if bt(&raw const (*fs).display_flags, DISPLAYf_SILENT) {
            return;
        }
        let head = addr_of_mut!(keydev.put_key_head);
        let mut k = (*head).next;
        while !k.is_null() && k != head {
            if f(k) {
                break;
            }
            k = (*k).next;
        }
    }
}

/// `PutKey` (KeyDev.HC:1).
pub fn PutKey(ch: i64, sc: i64) {
    if ch == 0 && sc == 0 {
        return;
    }
    key_devs(|k| {
        // SAFETY: an entry of the queue.
        let (flags, put_key) = unsafe { ((*k).flags, (*k).put_key) };
        if sc & SCF_KEY_DESC != 0 && flags & KDF_HAS_DESCS == 0 {
            return false;
        }
        match put_key {
            KD_FILTER | KD_RAW => builtin_put(put_key, &[ch as u8], sc),
            f => hc_bool(f, &[ch, sc]),
        }
    })
}

/// `PutChars` (KeyDev.HC:20): up to 8 characters in one number.
pub fn PutChars(ch: u64) {
    ch.to_le_bytes()
        .into_iter()
        .take_while(|&c| c != 0)
        .for_each(|c| PutKey(c as i64, 0));
}

/// `PutS` (KeyDev.HC:29).
pub fn PutS(st: *mut u8) {
    if st.is_null() {
        return;
    }
    let text = s(st);
    let mut taken = false;
    key_devs(|k| {
        // SAFETY: an entry of the queue.
        let (put_key, put_s) = unsafe { ((*k).put_key, (*k).put_s) };
        match put_s {
            KD_FILTER | KD_RAW => builtin_put(put_s, text, 0),
            f if f != 0 => hc_bool(f, &[st as i64]),
            _ => {
                for &ch in text {
                    if hc_bool(put_key, &[ch as i64, 0]) {
                        taken = true;
                    }
                }
                taken
            }
        }
    })
}

pub fn KeyDescSet(fmt: *mut u8, argc: i64, argv: *const i64) {
    let mut text = format(fmt, argc, argv);
    text.truncate(143);
    text.push(0);
    // SAFETY: `desc` holds 144 bytes.
    unsafe {
        let kd = addr_of_mut!(keydev);
        core::ptr::copy(
            text.as_ptr(),
            addr_of_mut!((*kd).desc).cast::<u8>(),
            text.len(),
        );
        // shortcut: `hndlr` (the caller's address, for `KeyMap`) stays NULL until phase 5's
        // `Caller` can walk HolyC frames.
        (*kd).hndlr = null_mut();
    }
}

pub fn KeyDevAdd(
    put_key: usize,
    put_s: usize,
    priority: i64,
    key_descs: bool,
) -> *mut CKeyDevEntry {
    let new = super::ACAlloc(size_of::<CKeyDevEntry>() as i64).cast::<CKeyDevEntry>();
    // SAFETY: a fresh entry and the key device queue.
    unsafe {
        (*new).put_key = put_key;
        (*new).put_s = put_s;
        (*new).priority = priority;
        if key_descs {
            (*new).flags |= KDF_HAS_DESCS;
        }
        let mut k = addr_of_mut!(keydev.put_key_head).cast::<CKeyDevEntry>();
        k = (*k).last;
        while (*k).priority > priority {
            k = (*k).last;
        }
        without_interrupts(|| que_ins(new.cast::<CQue>(), k.cast::<CQue>()));
        if (*k).priority == priority {
            without_interrupts(|| que_rem(k.cast::<CQue>()));
            mem::free(k.cast());
        }
    }
    new
}

pub fn CtrlAltCBSet(
    ch: u8,
    fp_hndlr: usize,
    no_shift_desc: *mut u8,
    shift_desc: *mut u8,
    in_irq: bool,
) {
    let i = (ch.to_ascii_uppercase()).wrapping_sub(b'A') as usize;
    if i >= 26 {
        return;
    }
    let desc = |p: *mut u8| {
        if p.is_null() {
            null_mut()
        } else {
            super::AStrNew(p)
        }
    };
    // SAFETY: the three arrays of 26 entries that `desk_init` allocated.
    unsafe {
        let kd = addr_of_mut!(keydev);
        *((*kd).fp_ctrl_alt_cbs as *mut usize).add(i) = fp_hndlr;
        let slot = (*kd).ctrl_alt_no_shift_descs.add(i);
        mem::free(*slot);
        *slot = desc(no_shift_desc);
        let slot = (*kd).ctrl_alt_shift_descs.add(i);
        mem::free(*slot);
        *slot = desc(shift_desc);
        if in_irq {
            lbts(addr_of_mut!((*kd).ctrl_alt_in_irq_flags), i as i64);
        } else {
            lbtr(addr_of_mut!((*kd).ctrl_alt_in_irq_flags), i as i64);
        }
    }
}

// Hash helpers (KHashB.HC:170-213, Compiler/CHash.HC)

pub fn HashPublic(st: *mut u8, mask: i64, val: bool) -> *mut CHashGeneric {
    // SAFETY: the running task's table chain.
    unsafe {
        let h = klib::hash::hash_find(s(st), (*cpu::fs()).hash_table, mask, 1);
        if !h.is_null() {
            if val {
                (*h).r#type |= HTF_PUBLIC as u32;
            } else {
                (*h).r#type &= !(HTF_PUBLIC as u32);
            }
        }
        h.cast()
    }
}

pub fn HashDefineLstAdd(dname: *mut u8, r#type: i64, table: *mut CHashTable) -> i64 {
    // SAFETY: the running task's table chain; `table` is the caller's.
    unsafe {
        let d = klib::hash::hash_find(s(dname), (*cpu::fs()).hash_table, HTT_DEFINE_STR, 1)
            .cast::<CHashDefineStr>();
        if d.is_null() {
            return 0;
        }
        let hc = (*cpu::fs()).data_heap;
        without_interrupts(|| klib::hash::hash_lst_add(super::lst((*d).data), r#type, table, hc))
    }
}

pub fn HashEntrySize(h: *mut CHashSrcSym) -> i64 {
    // SAFETY: an entry of a kernel hash table.
    unsafe {
        let g = h.cast::<CHashGeneric>();
        match klib::hash::hash_type_num(h) {
            HTt_DEFINE_STR => mem::msize((*h.cast::<CHashDefineStr>()).data),
            HTt_GLBL_VAR | HTt_CLASS | HTt_INTERNAL_TYPE => (*h.cast::<CHashClass>()).size,
            HTt_FILE | HTt_MODULE => mem::msize((*g).user_data0 as *mut u8),
            HTt_WORD => s((*h).str).len() as i64,
            // A function's size comes from its line table, which phase 5 adds.
            _ => -1,
        }
    }
}

fn msize2(p: *mut u8) -> i64 {
    super::MSize2(p)
}

fn entry_size2(h: *mut CHashSrcSym) -> i64 {
    // SAFETY: an entry of a kernel hash table, as `HashEntrySize2` (CHash.HC:33) reads it.
    unsafe {
        let t = i64::from((*h).r#type);
        let mut res = msize2(h.cast());
        if t & HTT_DICT_WORD == 0 {
            res += msize2((*h).str);
        }
        if t & HTG_SRC_SYM != 0 {
            res += msize2((*h).src_link) + msize2((*h).idx) + msize2((*h).import_name);
            if t & (HTT_FUN | HTT_EXPORT_SYS_SYM) != 0 {
                res += msize2((*h).dbg_info.cast());
            }
            if t & HTT_DEFINE_STR != 0 {
                res += msize2((*h.cast::<CHashDefineStr>()).data);
            } else if t & HTT_GLBL_VAR != 0 {
                let g = h.cast::<CHashGlblVar>();
                if (*g).flags & GVF_ALIAS == 0 {
                    res += msize2((*g).data_addr);
                }
            }
        } else if t & (HTT_FILE | HTT_MODULE) != 0 {
            res += msize2((*h.cast::<CHashGeneric>()).user_data0 as *mut u8);
        }
        res
    }
}

pub fn HashTableSize2(table: *mut CHashTable) -> i64 {
    if table.is_null() {
        return 0;
    }
    // SAFETY: a kernel hash table.
    unsafe {
        let mut res = 0;
        for i in 0..=(*table).mask {
            let mut h = *(*table).body.add(i as usize);
            while !h.is_null() {
                res += entry_size2(h.cast());
                h = (*h).next;
            }
        }
        res + msize2((*table).body.cast()) + msize2(table.cast())
    }
}

// The task queue and window values (Sched.HC:287-312, KTask.HC:286, Display.HC)

pub fn TaskQueIns(t: *mut CTask, pred: *mut CTask) {
    let pred = if pred.is_null() { cpu::fs() } else { pred };
    // SAFETY: live tasks of the scheduler's ring, changed with interrupts off.
    without_interrupts(|| unsafe {
        let last = (*pred).last_task;
        (*last).next_task = t;
        (*pred).last_task = t;
        (*t).last_task = last;
        (*t).next_task = pred;
    })
}

pub fn TaskQueRem(t: *mut CTask) {
    // SAFETY: as in `TaskQueIns`.
    without_interrupts(|| unsafe {
        let (next, last) = ((*t).next_task, (*t).last_task);
        (*last).next_task = next;
        (*next).last_task = last;
    })
}

pub fn WinDerivedValsUpdate(t: *mut CTask) {
    let t = if t.is_null() { cpu::fs() } else { t };
    let (fw, fh) = (FONT_WIDTH, FONT_HEIGHT);
    // SAFETY: a live task.
    without_interrupts(|| unsafe {
        (*t).win_width = (*t).win_right - (*t).win_left + 1;
        (*t).win_height = (*t).win_bottom - (*t).win_top + 1;
        (*t).pix_left = fw * (*t).win_left;
        (*t).pix_right = fw * ((*t).win_right + 1) - 1;
        (*t).pix_width = (*t).pix_right - (*t).pix_left + 1;
        (*t).pix_top = fh * (*t).win_top;
        (*t).pix_bottom = fh * ((*t).win_bottom + 1) - 1;
        (*t).pix_height = (*t).pix_bottom - (*t).pix_top + 1;
    })
}

pub fn TaskDerivedValsUpdate(t: *mut CTask, update_z_buf: bool) {
    let t = if t.is_null() { cpu::fs() } else { t };
    // SAFETY: a live task; the lock bit keeps other updaters out, as in the original.
    unsafe {
        while lbts(&raw mut (*t).task_flags, TASKf_TASK_LOCK) {
            core::hint::spin_loop();
        }
        WinDerivedValsUpdate(t);
        let f = (&raw const fp_update_ctrls).read();
        if f != 0 {
            task::call(f as u64, &[t as i64]);
        }
        if update_z_buf && bt(&raw const (*t).display_flags, DISPLAYf_SHOW) {
            lbts(
                &raw mut crate::task::SYS_SEMAS[SEMA_UPDATE_WIN_Z_BUF as usize],
                0,
            );
        }
        lbtr(&raw mut (*t).task_flags, TASKf_TASK_LOCK);
    }
}

pub fn WinInside(x: i64, y: i64, t: *mut CTask, border: i64) -> bool {
    let t = if t.is_null() { cpu::fs() } else { t };
    if !task::task_validate(t) {
        return false;
    }
    // SAFETY: a valid task.
    unsafe {
        if !bt(&raw const (*t).display_flags, DISPLAYf_SHOW) {
            return false;
        }
        let b = if bt(&raw const (*t).display_flags, DISPLAYf_NO_BORDER) {
            0
        } else {
            border
        };
        (*t).pix_left - b <= x
            && x <= (*t).pix_right + b
            && (*t).pix_top - b <= y
            && y <= (*t).pix_bottom + b
    }
}

pub fn VGAFlush() {
    // SAFETY: a semaphore bit.
    unsafe {
        lbts(
            &raw mut crate::task::SYS_SEMAS[SEMA_FLUSH_VGA_IMAGE as usize],
            0,
        )
    };
}

// KMisc.HC

fn display_bit(bit: i64, val: bool) -> bool {
    // SAFETY: the running task's flags.
    unsafe {
        let f = &raw mut (*cpu::fs()).display_flags;
        if val { lbts(f, bit) } else { lbtr(f, bit) }
    }
}

pub fn Raw(val: bool) -> bool {
    if !val {
        VGAFlush();
    }
    !display_bit(DISPLAYf_NOT_RAW, !val)
}

pub fn Silent(val: bool) -> bool {
    display_bit(DISPLAYf_SILENT, val)
}

pub fn tS() -> f64 {
    // SAFETY: counters written once by `timer::init`.
    let (init, freq) = unsafe {
        (
            (&raw const timer::CNTS.0.HPET_initial).read(),
            (&raw const timer::CNTS.0.HPET_freq).read(),
        )
    };
    (timer::hpet() - init) as f64 / freq as f64
}

pub fn Busy(us: i64) {
    timer::busy(us)
}

/// The time stamp counter was measured against the HPET at boot (`timer::init`).
pub fn TimeCal() -> i64 {
    // SAFETY: written once by `timer::init`.
    unsafe { (&raw const timer::CNTS.0.time_stamp_freq).read() }
}

pub fn EndianI64(d: i64) -> i64 {
    d.swap_bytes()
}

pub fn Blink(hz: f64) -> bool {
    if hz == 0.0 {
        return false;
    }
    (timer::jiffies() as f64 * 2.0 * hz / JIFFY_FREQ as f64) as i64 & 1 != 0
}

pub fn Reboot() {
    crate::kbd::reset()
}

pub fn Ona2Freq(ona: i64) -> f64 {
    if ona == 0 {
        return 0.0;
    }
    440.0 / 32.0 * klib::math::pow(2.0, ona as f64 / 12.0)
}

pub fn Freq2Ona(freq: f64) -> i8 {
    if freq > 0.0 {
        super::ClampI64(
            (12.0 * klib::math::log2(32.0 / 440.0 * freq)) as i64,
            1,
            i8::MAX as i64,
        ) as i8
    } else {
        0
    }
}

fn sema(n: i64) -> *mut i64 {
    // SAFETY: an element of the semaphore array.
    unsafe { (&raw mut crate::task::SYS_SEMAS[n as usize]).cast() }
}

pub fn Snd(ona: i8) {
    // SAFETY: semaphore bits and `scrncast.ona`.
    unsafe {
        if bt(sema(SEMA_MUTE), 0) || lbts(sema(SEMA_SND), 0) {
            return;
        }
        let cur = addr_of_mut!(scrncast.ona);
        if ona == 0 {
            *cur = 0;
            crate::snd::off();
        } else if ona != *cur {
            *cur = ona;
            let period = (SYS_TIMER_FREQ as f64 / Ona2Freq(ona as i64)) as i64;
            crate::snd::on(period.clamp(1, u16::MAX as i64) as u16);
        }
        lbtr(sema(SEMA_SND), 0);
    }
}

pub fn SndRst() {
    // SAFETY: a semaphore bit.
    unsafe {
        if bt(sema(SEMA_SND), 0) {
            task::sleep(1);
            if bt(sema(SEMA_SND), 0) {
                task::sleep(1);
                lbtr(sema(SEMA_SND), 0);
            }
        }
    }
    Snd(0);
}

pub fn Beep(ona: i8, busy: bool) {
    let wait = |us: i64| {
        if busy {
            timer::busy(us)
        } else {
            task::sleep(us / 1000)
        }
    };
    Snd(ona);
    wait(500_000);
    Snd(0);
    wait(200_000);
}

// StrB.HC:87-113

pub fn YorN() -> bool {
    puts(b"(y or n)? ");
    loop {
        match (super::GetChar(null_mut(), false, false) as u8).to_ascii_uppercase() {
            b'Y' => {
                puts(b"$PT$YES$FG$\n");
                return true;
            }
            b'N' => {
                puts(b"$PT$NO$FG$\n");
                return false;
            }
            _ => {}
        }
    }
}

pub fn PressAKey() -> i64 {
    puts(b"$BK,1$PRESS A KEY$BK,0$\n");
    super::GetChar(null_mut(), false, false)
}

pub fn AreYouSure() -> bool {
    puts(b"ARE YOU SURE ");
    YorN()
}

// Colour strings (KDefine.HC:127-218)

fn color_name(out: &mut alloc::vec::Vec<u8>, c: u16) {
    let (color, rop) = (c as u8, (c >> 8) as u8);
    if rop & ROPBF_TWO_SIDED as u8 != 0 {
        out.extend_from_slice(b"TWO|");
    }
    if rop & ROPBF_HALF_RANGE_COLOR as u8 != 0 {
        out.extend_from_slice(b"HALF|");
    }
    if color < 16 {
        out.extend_from_slice(s(super::DefineSub(
            color as i64,
            c"ST_COLORS".as_ptr() as *mut u8,
        )));
    } else if color as i64 == TRANSPARENT {
        out.extend_from_slice(b"TRANSPARENT");
    } else {
        out.extend_from_slice(b"INVALID");
    }
}

pub fn Color2Str(buf: *mut u8, c: u32) -> *mut u8 {
    let mut out = alloc::vec::Vec::new();
    color_name(&mut out, c as u16);
    if c as i64 & ROPF_DITHER != 0 {
        out.push(b'/');
        color_name(&mut out, (c >> 16) as u16);
    }
    super::strs::put(buf, &out);
    buf
}

/// `Str2ColorU16` (KDefine.HC:158); returns the rest of `st`.
fn str2color_u16(mut st: &[u8]) -> (i64, &[u8]) {
    let mut res = COLOR_INVALID;
    loop {
        let Some(&ch) = st.first() else {
            return (res, st);
        };
        if b"/,)}>".contains(&ch) {
            return (res, st);
        }
        if ch.is_ascii_alphabetic() {
            let n = st
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
                .count();
            let word = &st[..n];
            st = &st[n..];
            let mut w = word.to_vec();
            w.push(0);
            if word.eq_ignore_ascii_case(b"TWO") {
                res |= ROPBF_TWO_SIDED << 8;
            } else if word.eq_ignore_ascii_case(b"HALF") {
                res |= ROPBF_HALF_RANGE_COLOR << 8;
            } else if let i @ 0.. = super::DefineMatch(
                w.as_mut_ptr(),
                c"ST_COLORS".as_ptr() as *mut u8,
                LMF_IGNORE_CASE,
            ) {
                res = res & !0xFF | i;
            } else if word.eq_ignore_ascii_case(b"TRANSPARENT") {
                res = res & !0xFF | TRANSPARENT;
            } else {
                return (COLOR_INVALID, st);
            }
        } else if ch == b'+' || ch == b'|' || ch.is_ascii_whitespace() {
            st = &st[1..];
        } else if ch.is_ascii_digit() {
            let n = st.iter().take_while(|c| c.is_ascii_digit()).count();
            let i = core::str::from_utf8(&st[..n])
                .ok()
                .and_then(|t| t.parse::<i64>().ok())
                .unwrap_or(-1);
            if !(0..=0xFF).contains(&i) {
                return (COLOR_INVALID, st);
            }
            res = res & !0xFF | i;
            st = &st[n..];
        } else {
            return (COLOR_INVALID, st);
        }
    }
}

pub fn Str2ColorU32(st: *mut u8) -> u32 {
    if st.is_null() {
        return COLOR_INVALID as u32;
    }
    // `StrFirstRem(st,str2color_lst,st2)`: the first part, then what follows the marker.
    let all = s(st);
    let cut = all.iter().position(|c| b"/,)}>".contains(c));
    let (first, rest) = match cut {
        Some(i) => (&all[..i], &all[i + 1..]),
        None => (all, &all[all.len()..]),
    };
    let c0 = str2color_u16(first).0;
    let mut res = c0 & 0xFFFF;
    let mut c1 = 0;
    if !rest.is_empty() {
        c1 = str2color_u16(rest).0;
        res |= (c1 & 0xFFFF) << 16 | ROPF_DITHER;
    }
    if c0 & 0xFF == COLOR_INVALID & 0xFF || c1 & 0xFF == COLOR_INVALID & 0xFF {
        COLOR_INVALID as u32
    } else {
        res as u32
    }
}

// Kernel assembler labels that Adam reads (KStart16.HC:31, KStart32.HC, MultiProc.HC):
// memory the original fills in real mode and while it builds its page tables.
// shortcut: they read as zero (no E820 entries, no page-table counts); fill them from the
// UEFI memory map and `paging` if `MemBIOSRep` or `MemPageRep` must report real values.
static mut MEM_E801: [u16; 2] = [0; 2];
// SAFETY: all-zero bytes are valid entries; a zero type ends the list.
static mut MEM_E820: [CMemE820; MEM_E820_ENTRIES_NUM as usize + 1] = unsafe { zeroed() };
/// `MEM_PML2`, `MEM_PML3`, `MEM_PML4`, `MEM_2MEG_NUM`, `MEM_1GIG_NUM`, `MEM_512GIG_NUM`,
/// and the two bounds of the code that starts other cores, which has no length here.
static mut MEM_WORDS: [u64; 7] = [0; 7];

/// The labels by name, for the compiler's symbol table.
pub fn labels() -> [(&'static [u8], u64); 10] {
    let w = |i: usize| (&raw const MEM_WORDS) as u64 + 8 * i as u64;
    [
        (b"MEM_E801", (&raw const MEM_E801) as u64),
        (b"MEM_E820", (&raw const MEM_E820) as u64),
        (b"MEM_PML2", w(0)),
        (b"MEM_PML3", w(1)),
        (b"MEM_PML4", w(2)),
        (b"MEM_2MEG_NUM", w(3)),
        (b"MEM_1GIG_NUM", w(4)),
        (b"MEM_512GIG_NUM", w(5)),
        (b"COREAP_16BIT_INIT", w(6)),
        (b"COREAP_16BIT_INIT_END", w(6)),
    ]
}
