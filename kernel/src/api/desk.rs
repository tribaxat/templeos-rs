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

/// The parts of `SysGlblsInit` and `KeyDevInit` (KMain.HC:10,51-54, KeyDev.HC:201) the
/// kernel had no use for before Adam: queue heads and the two built-in key devices.
pub fn desk_init() {
    let (base, end) = mem::image();
    // SAFETY: runs in Adam before any HolyC code.
    unsafe {
        let bin = addr_of_mut!(KERNEL_BIN);
        (*bin).bin_signature = BIN_SIGNATURE_VAL as u32;
        (*bin).org = base as i64;
        (*bin).file_size = (end - base) as i64;
        super::mem_boot_base = (bin as u64 + size_of::<CBinFile>() as u64) as u32;
        // The run levels the kernel has reached once Adam runs (KStart16.HC:88 to
        // KMain.HC:211); a second core (RLf_MP) is phase 6.
        super::sys_run_level |= [
            RLf_16BIT,
            RLf_VGA,
            RLf_32BIT,
            RLf_PATCHED,
            RLf_16MEG_SYS_CODE_BP,
            RLf_64BIT,
            RLf_16MEG_ADAM_HEAP_CTRL,
            RLf_FULL_HEAPS,
            RLf_RAW,
            RLf_INTERRUPTS,
            RLf_BLKDEV,
            RLf_COMPILER,
        ]
        .iter()
        .fold(0, |m, &b| m | 1 << b);
        que_init(addr_of_mut!(sys_macro_head).cast::<CQue>());
        que_init(addr_of_mut!(scrncast.snd_head).cast::<CQue>());
        // KMain.HC:58. PCIRep walks this list until it returns to the head (DevInfo.HC:161).
        que_init(addr_of_mut!(crate::cpu::DEV.pci_head).cast::<CQue>());
        let kd = addr_of_mut!(keydev);
        (*kd).fp_ctrl_alt_cbs = super::ACAlloc(26 * 8) as usize;
        (*kd).ctrl_alt_no_shift_descs = super::ACAlloc(26 * 8).cast();
        (*kd).ctrl_alt_shift_descs = super::ACAlloc(26 * 8).cast();
        que_init(addr_of_mut!((*kd).put_key_head).cast::<CQue>());
    }
    KeyDevAdd(KD_FILTER, KD_FILTER, 0x4000_0000, false);
    KeyDevAdd(KD_RAW, KD_RAW, 0x6000_0000, false);
    // The <CTRL-ALT> keys of KeyDevInit. Their callbacks are Rust, marked by their letter;
    // HolyC code adds its own with `CtrlAltCBSet`.
    for (ch, desc, in_irq) in [
        (b'C', c"Cmd/Break Execution", true),
        (b'D', c"Cmd/Enter Debugger", true),
        (b'F', c"Cmd/Toggle Aux Font", false),
        (b'M', c"Cmd/Toggle Mute", false),
        (b'N', c"Cmd/Next Focus Task", true),
        (b'T', c"Cmd/Terminal Window", false),
        (b'V', c"Cmd/VGA Flush", true),
        (b'X', c"Cmd/Kill Focused Task", true),
    ] {
        CtrlAltCBSet(
            ch,
            ch as usize,
            desc.as_ptr() as *mut u8,
            null_mut(),
            in_irq,
        );
    }
}

/// `sys_ctrl_alt_flags` (KernelB.HH:206): what the scheduler does next (`CTRL_ALT_*`).
pub static mut sys_ctrl_alt_flags: [i64; 1] = [0];

/// Runs the callback of <CTRL-ALT> and letter `i` (`Keyboard.HC:349-355`) if it was
/// registered for this level and has a description for the shift state.
pub fn ctrl_alt_cb(i: usize, sc: i64, in_irq: bool) {
    // SAFETY: the three arrays of 26 entries that `desk_init` allocated.
    let (cb, desc) = unsafe {
        let kd = addr_of_mut!(keydev);
        let cb = *((*kd).fp_ctrl_alt_cbs as *const usize).add(i);
        if cb == 0 || bt(addr_of_mut!((*kd).ctrl_alt_in_irq_flags), i as i64) != in_irq {
            return;
        }
        let descs = if sc & SCF_SHIFT != 0 {
            (*kd).ctrl_alt_shift_descs
        } else {
            (*kd).ctrl_alt_no_shift_descs
        };
        (cb, *descs.add(i))
    };
    if desc.is_null() {
        return;
    }
    let flag = |bit| {
        // SAFETY: a bit of the flags the scheduler reads.
        unsafe { lbts(&raw mut sys_ctrl_alt_flags, bit) };
    };
    match cb as u8 {
        _ if cb > 0xFF => {
            // SAFETY: a HolyC `U0 (*)(I64 sc)` that `CtrlAltCBSet` stored.
            unsafe { task::call(cb as u64, &[sc]) };
        }
        b'C' => flag(CTRL_ALT_C),
        // `CtrlAltD` (KeyDev.HC:138): a breakpoint where the interrupt stopped the task.
        b'D' if !super::IsDbgMode() => {
            let fs = cpu::fs();
            // SAFETY: this core's idle task and the window manager's saved `rip`.
            unsafe {
                if fs == (*cpu::gs()).idle_task {
                    let wm = super::sys_winmgr_task;
                    if !wm.is_null() {
                        #[cfg(dev_debugkey_trace)]
                        crate::debugkey_trace::record(
                            crate::debugkey_trace::Site::Target,
                            sc,
                            (*wm).rip,
                            wm as u64,
                        );
                        super::BptS((*wm).rip as *mut u8, wm, true);
                    }
                } else {
                    #[cfg(dev_debugkey_trace)]
                    crate::debugkey_trace::record(
                        crate::debugkey_trace::Site::Target,
                        sc,
                        cpu::irq_rip() as i64,
                        fs as u64,
                    );
                    super::BptS(cpu::irq_rip() as *mut u8, fs, true);
                }
            }
        }
        b'N' => flag(CTRL_ALT_TAB),
        b'X' => flag(CTRL_ALT_X),
        b'V' => VGAFlush(),
        b'T' => {
            let task = super::User(null_mut(), 0, null_mut());
            // SAFETY: `User` returns the task it just spawned and waited for.
            crate::serial::task_event("ctrlaltt.task", unsafe { (*task).task_num });
        }
        b'M' => {
            // SAFETY: a semaphore bit.
            if unsafe { lbtr(sema(SEMA_MUTE), 0) } {
                return;
            }
            Snd(0);
            // SAFETY: as above.
            unsafe { lbts(sema(SEMA_MUTE), 0) };
        }
        b'F' => {
            // SAFETY: the console's two font pointers.
            unsafe {
                let t = &raw mut console::TEXT;
                let (a, b) = ((*t).font, (*t).aux_font);
                ((*t).font, (*t).aux_font) = (b, a);
            }
        }
        _ => {}
    }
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
                crate::job::post_msg(fs, MSG_KEY_DOWN, ch as i64, sc, 0); // Msg
            }
            true
        }
        KD_RAW if super::IsRaw() => {
            crate::serial::locked(|| text.iter().copied().for_each(console::put_char));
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
        while k != head {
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
        crate::mem::logged(|| klib::hash::hash_lst_add(super::lst((*d).data), r#type, table, hc))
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

fn entry_size2(h: *mut CHashSrcSym) -> i64 {
    // SAFETY: an entry of a kernel hash table, as `HashEntrySize2` (CHash.HC:33) reads it.
    unsafe {
        let t = i64::from((*h).r#type);
        let mut res = super::MSize2(h.cast());
        if t & HTT_DICT_WORD == 0 {
            res += super::MSize2((*h).str);
        }
        if t & HTG_SRC_SYM != 0 {
            res += super::MSize2((*h).src_link)
                + super::MSize2((*h).idx)
                + super::MSize2((*h).import_name);
            if t & (HTT_FUN | HTT_EXPORT_SYS_SYM) != 0 {
                res += super::MSize2((*h).dbg_info.cast());
            }
            if t & HTT_DEFINE_STR != 0 {
                res += super::MSize2((*h.cast::<CHashDefineStr>()).data);
            } else if t & HTT_GLBL_VAR != 0 {
                let g = h.cast::<CHashGlblVar>();
                if (*g).flags & GVF_ALIAS == 0 {
                    res += super::MSize2((*g).data_addr);
                }
            }
        } else if t & (HTT_FILE | HTT_MODULE) != 0 {
            res += super::MSize2((*h.cast::<CHashGeneric>()).user_data0 as *mut u8);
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
        res + super::MSize2((*table).body.cast()) + super::MSize2(table.cast())
    }
}

// The task queue and window values (Sched.HC:287-312, KTask.HC:286, Display.HC)

pub fn TaskQueIns(t: *mut CTask, pred: *mut CTask) {
    task::task_que_ins(t, if pred.is_null() { cpu::fs() } else { pred })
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

pub fn IsSilent() -> bool {
    // SAFETY: the running task's flags.
    unsafe { bt(&raw const (*cpu::fs()).display_flags, DISPLAYf_SILENT) }
}

/// `ScrnCast` (KMisc.HC:206): the window manager saves a GR file per frame while
/// `scrncast.record` is set. The sound log of the original is not kept.
pub fn ScrnCast(val: bool, just_audio: bool, print_fmt: *mut u8) -> bool {
    // SAFETY: `scrncast` is a kernel global; its bit is changed atomically, as in the
    // original, and the other fields are written only by this function.
    unsafe {
        let sc = &raw mut scrncast;
        (*sc).just_audio = just_audio as i8;
        let record = (&raw mut (*sc).record).cast::<u8>();
        let old = if val {
            let old = lbtr(record, 0);
            if !old {
                super::Free((*sc).print_fmt);
                (*sc).print_fmt = super::AStrNew(print_fmt);
                (*sc).t0_now = super::Now();
                (*sc).t0_tS = tS();
                (*sc).snd_head.tS = (*sc).t0_tS;
                (*sc).snd_head.ona = (*sc).ona;
                lbts(record, 0);
            }
            old
        } else {
            lbtr(record, 0)
        };
        Snd(0);
        old
    }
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
    crate::serial::event(
        "diagnostic",
        &["info", "termination.reboot", "reboot requested"],
    );
    // SAFETY: a HolyC-visible global.
    if super::mp_cnt_get() > 1 {
        crate::mp::halt_others(); // KMain.HC:125-126
    }
    crate::acpi::reset()
}

/// The UEFI port's power-off (patches/Kernel/KernelUEFI.HH): the original has none. Returns
/// FALSE, with the reason in the serial log, when ACPI S5 cannot be entered.
pub fn PowerOff() -> bool {
    let Err(why) = crate::acpi::power_off();
    crate::log!("power off failed: {why}");
    false
}

/// The UEFI port's installer (patches/Kernel/KernelUEFI.HH, docs/P7-Install.md). Returns
/// FALSE, with the reason in the serial log, when it cannot install.
pub fn NVMeInstall() -> bool {
    match install_choice() {
        Ok(crate::install::Outcome::Uncertain) => {
            puts(b"Install uncertain. Disk may have changed. Reboot and check before retrying.\n");
            false
        }
        Ok(crate::install::Outcome::Installed) => {
            crate::log!("install: done");
            if crate::install::live() {
                puts(b"Installed. Remove live media and reboot.\n");
            }
            true
        }
        Err(why) => {
            crate::log!("install: refused or failed: {why}");
            if crate::install::live() {
                super::strs::puts_vec(alloc::format!("Install stopped: {why}\n").into_bytes());
            }
            false
        }
    }
}

fn install_choice() -> Result<crate::install::Outcome, &'static str> {
    use super::dsk::locked;
    use crate::{install, nvme};
    // SAFETY: GS is this core's CCPU. Only CPU0 owns the controller state.
    if unsafe { (*cpu::gs()).num } != 0 {
        return Err("the installer runs on core 0 only");
    }
    if !install::live() {
        return locked(|| install::run(0, None));
    }
    // No disk lock or Rust owner crosses a key-device callback.
    for i in 0..9 {
        let Some(row) = locked(|| nvme::describe(i)) else {
            if i == 0 {
                return Err("no NVMe disk");
            }
            break;
        };
        crate::log!("install: {row}");
        let mut line = row.into_bytes();
        line.push(b'\n');
        super::strs::puts_vec(line);
    }
    let key = || {
        u8::try_from(super::GetChar(null_mut(), true, false))
            .unwrap_or(0)
            .to_ascii_lowercase()
    };
    puts(b"Choose a blank NVMe disk (1-9), Esc cancels: ");
    crate::log!("install: choose disk");
    let n = key();
    if !(b'1'..=b'9').contains(&n) {
        return Err("cancelled");
    }
    let index = usize::from(n - b'1');
    locked(|| nvme::blank(index))?;
    puts(b"\nBoot by default: A Adam or E Eve? ");
    crate::log!("install: choose profile");
    let (name, profile) = match key() {
        b'a' => ("Adam", install::ADAM),
        b'e' => ("Eve", install::EVE),
        _ => return Err("cancelled"),
    };
    super::strs::puts_vec(
        alloc::format!("\nInstall {name} on NVMe {}? Y confirms: ", index + 1).into_bytes(),
    );
    crate::log!("install: confirm {name}");
    if key() != b'y' {
        return Err("cancelled");
    }
    locked(|| install::run(index, Some(profile)))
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

unsafe extern "C" {
    /// The idle point of the scheduler (`task.rs`).
    static sys_idle_pt: u8;
}

/// `SYS_RAM_REBOOT` to `SYS_RAM_REBOOT_END` (Kernel/KStart64.HC), the code `BootRAM`
/// copies low and jumps to. A soft reboot into a new kernel file has no UEFI form, so it
/// is `CLI; HLT; JMP $-1`.
// shortcut: BootRAM still copies the file over the kernel's image header first; make it
// refuse instead if a real-disk build (phase 7) needs BootRAM.
static RAM_REBOOT: [u8; 4] = [0xFA, 0xF4, 0xEB, 0xFD];

// `PUT_HEX_U64` to `PUT_STR` (StrA.HC:20-62): output for `asm {}` code, with the number
// in RAX or the string in RSI. They keep every register, as `PUSH_C_REGS` and HolyC's own
// convention do together; the Rust they call may change more of them than HolyC would.
core::arch::global_asm!(
    r#"
.macro hc_put fn, arg1, arg2
    push rax
    push rcx
    push rdx
    push rbx
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    mov rdi, \arg1
    mov rsi, \arg2
    mov rbx, rsp
    and rsp, -16
    cld
    call \fn
    mov rsp, rbx
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbx
    pop rdx
    pop rcx
    pop rax
    ret
.endm
// Global: a local label resolves only inside the object holding this asm, and release
// builds can place `labels()` in another codegen unit (#192).
.global hc_put_hex_u64, hc_put_hex_u32, hc_put_hex_u16, hc_put_hex_u8, hc_put_chars, hc_put_str
hc_put_hex_u64: hc_put {hex}, rax, 16
hc_put_hex_u32: hc_put {hex}, rax, 8
hc_put_hex_u16: hc_put {hex}, rax, 4
hc_put_hex_u8: hc_put {hex}, rax, 2
hc_put_chars: hc_put {chars}, rax, 0
hc_put_str: hc_put {str}, rsi, 0
"#,
    hex = sym put_hex,
    chars = sym put_chars,
    str = sym put_str,
);

unsafe extern "C" {
    static hc_put_hex_u64: u8;
    static hc_put_hex_u32: u8;
    static hc_put_hex_u16: u8;
    static hc_put_hex_u8: u8;
    static hc_put_chars: u8;
    static hc_put_str: u8;
}

/// `PutHex` (StrA.HC:12): `num` as `width` hex digits.
extern "sysv64" fn put_hex(num: i64, width: i64) {
    let width = width.clamp(0, 16) as usize;
    let mut t = alloc::format!("{:016X}", num).into_bytes();
    t.drain(..16 - width);
    super::strs::puts_vec(t);
}

extern "sysv64" fn put_chars(ch: u64) {
    PutChars(ch)
}

extern "sysv64" fn put_str(st: *mut u8) {
    PutS(st)
}

/// The labels by name, for the compiler's symbol table.
pub fn labels() -> [(&'static [u8], u64); 19] {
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
        (b"SYS_IDLE_PT", &raw const sys_idle_pt as u64),
        (b"SYS_RAM_REBOOT", RAM_REBOOT.as_ptr() as u64),
        (b"SYS_RAM_REBOOT_END", RAM_REBOOT.as_ptr() as u64 + 4),
        (b"PUT_HEX_U64", &raw const hc_put_hex_u64 as u64),
        (b"PUT_HEX_U32", &raw const hc_put_hex_u32 as u64),
        (b"PUT_HEX_U16", &raw const hc_put_hex_u16 as u64),
        (b"PUT_HEX_U8", &raw const hc_put_hex_u8 as u64),
        (b"PUT_CHARS", &raw const hc_put_chars as u64),
        (b"PUT_STR", &raw const hc_put_str as u64),
    ]
}

// Keyboard and mouse (SerialDev/Keyboard.HC, Mouse.HC)

pub fn GridInit() {
    crate::ms::grid_init()
}

pub fn MsUpdate(x: i64, y: i64, z: i64, l: bool, r: bool) {
    crate::ms::update(x, y, z, l, r)
}

pub fn MsSet(x: i64, y: i64, z: i64, l: i64, r: i64) {
    crate::ms::set(x, y, z, l, r)
}

pub fn KbdMsHndlr(poll_kbd: bool, poll_ms: bool) {
    crate::kbd::ms_hndlr(poll_kbd, poll_ms)
}

pub fn KbdMsgsQue() -> i64 {
    crate::kbd::msgs_que()
}

pub fn KbdMsEvtTime() -> i64 {
    // SAFETY: plain reads of the two records.
    unsafe {
        let (m, k) = (ms_hard.timestamp, &raw const crate::kbd::KBD.0);
        if m > (*k).timestamp {
            m
        } else {
            (*k).new_key_timestamp
        }
    }
}

pub fn KbdTypeMatic(delay: u8) {
    crate::kbd::type_matic(delay)
}

/// `Char2KeyName` (Keyboard.HC:201) into `out`.
fn key_name(out: &mut alloc::vec::Vec<u8>, ch: i64, include_ctrl: bool) {
    let name: &[u8] = match ch {
        0x0A => b"ENTER",
        0x08 => b"BACKSPACE",
        0x09 => b"TAB",
        0x1B => b"ESC",
        0x1C => b"SHIFT_ESC",
        0 | 29 | 30 => b"",
        0x1F => b"SHIFT_SPACE",
        0x20 => b"SPACE",
        1..=0x1E => {
            // The original leaves its buffer unset without "CTRL"; it is empty here.
            if include_ctrl {
                out.extend_from_slice(b"CTRL");
            }
            out.push((ch - 1) as u8 + b'a');
            return;
        }
        // SAFETY: a bit of a 256-bit map.
        _ if (0..256).contains(&ch)
            && unsafe { bt(&raw const klib::str::CHAR_BMP_PRINTABLE, ch) } =>
        {
            out.push(ch as u8);
            return;
        }
        _ => b"",
    };
    out.extend_from_slice(name);
}

pub fn Char2KeyName(ch: i64, include_ctrl: bool) -> *mut u8 {
    let mut out = alloc::vec::Vec::new();
    key_name(&mut out, ch, include_ctrl);
    super::strs::new_vec(out)
}

pub fn ScanCode2KeyName(sc: i64) -> *mut u8 {
    let mut out = alloc::vec::Vec::new();
    for (flag, name) in [
        (SCF_CTRL, &b"CTRL"[..]),
        (SCF_ALT, b"ALT"),
        (SCF_SHIFT, b"SHIFT"),
    ] {
        if sc & flag != 0 {
            out.extend_from_slice(name);
        }
    }
    let ch = klib::kbd::scan_code2char(sc & 255);
    if ch != 0 {
        key_name(&mut out, i64::from(ch), false);
    } else {
        let name: &[u8] = match sc & 255 {
            SC_BACKSPACE => b"BACK",
            SC_CAPS => b"CAPS",
            SC_NUM => b"NUM",
            SC_SCROLL => b"SCROLL",
            SC_CURSOR_UP => b"UP",
            SC_CURSOR_DOWN => b"DOWN",
            SC_CURSOR_LEFT => b"LEFT",
            SC_CURSOR_RIGHT => b"RIGHT",
            SC_PAGE_UP => b"PAGE_UP",
            SC_PAGE_DOWN => b"PAGE_DOWN",
            SC_HOME => b"HOME",
            SC_END => b"END",
            SC_INS => b"INS",
            SC_DELETE => b"DELETE",
            SC_F1 => b"F1",
            SC_F2 => b"F2",
            SC_F3 => b"F3",
            SC_F4 => b"F4",
            SC_F5 => b"F5",
            SC_F6 => b"F6",
            SC_F7 => b"F7",
            SC_F8 => b"F8",
            SC_F9 => b"F9",
            SC_F10 => b"F10",
            SC_F11 => b"F11",
            SC_F12 => b"F12",
            SC_GUI => b"WINDOWS",
            SC_PRTSCRN1 => b"PRTSCRN1",
            SC_PRTSCRN2 => b"PRTSCRN2",
            _ => b"",
        };
        out.extend_from_slice(name);
    }
    super::strs::new_vec(out)
}

// PCI (PCIBIOS.HC:163-288)

pub fn PCIReadU8(bus: i64, dev: i64, fun: i64, rg: i64) -> u8 {
    crate::pci::read(bus, dev, fun, rg) as u8
}

pub fn PCIReadU16(bus: i64, dev: i64, fun: i64, rg: i64) -> u16 {
    crate::pci::read(bus, dev, fun, rg) as u16
}

pub fn PCIReadU32(bus: i64, dev: i64, fun: i64, rg: i64) -> u32 {
    crate::pci::read(bus, dev, fun, rg)
}

pub fn PCIWriteU8(bus: i64, dev: i64, fun: i64, rg: i64, val: i64) {
    crate::pci::write(bus, dev, fun, rg, val, 1)
}

pub fn PCIWriteU16(bus: i64, dev: i64, fun: i64, rg: i64, val: i64) {
    crate::pci::write(bus, dev, fun, rg, val, 2)
}

pub fn PCIWriteU32(bus: i64, dev: i64, fun: i64, rg: i64, val: i64) {
    crate::pci::write(bus, dev, fun, rg, val, 4)
}

/// The `n`th function whose class code is `class_code`, as `bus<<16+dev<<8+fun`, or -1.
pub fn PCIClassFind(class_code: i64, mut n: i64) -> i64 {
    for bus in 0..256 {
        for dev in 0..32 {
            for fun in 0..8 {
                if PCIReadU16(bus, dev, fun, 0) == 0xFFFF {
                    if fun == 0 {
                        break; // no device in this slot
                    }
                    continue;
                }
                // Functions 1 to 7 exist only behind a multifunction function 0.
                if fun == 0 && PCIReadU8(bus, dev, 0, 0x0E) & 0x80 == 0 {
                    if PCIReadU32(bus, dev, 0, 8) >> 8 == (class_code & 0xFF_FFFF) as u32 {
                        if n == 0 {
                            return bus << 16 | dev << 8;
                        }
                        n -= 1;
                    }
                    break;
                }
                if (PCIReadU32(bus, dev, fun, 8) >> 8) as i64 == class_code & 0xFF_FFFF {
                    if n == 0 {
                        return bus << 16 | dev << 8 | fun;
                    }
                    n -= 1;
                }
            }
        }
    }
    -1
}

// Files and links (BlkDev/DskDirA.HC:160-211, DskDirB.HC:102, DskDrv.HC:331, EdLite.HC,
// Job.HC:474). The texts are the original's, byte for byte, through `Print`.

/// `Print` with a format string of the original and its arguments.
fn pr(fmt: &core::ffi::CStr, args: &[i64]) {
    super::Print(fmt.as_ptr() as *mut u8, args.len() as i64, args.as_ptr());
}

pub fn PutFileLink(filename: *mut u8, full_name: *mut u8, line: i64, plain_text: bool) {
    if filename.is_null() {
        return;
    }
    let f = filename as i64;
    if super::IsRaw() {
        if line != 0 {
            pr(c"%s,%04d", &[f, line]);
        } else {
            pr(c"%s", &[f]);
        }
        return;
    }
    let name = s(filename);
    if name.first() == Some(&b'A') && name.get(2) == Some(&b':') {
        let f3 = f + 3;
        if line != 0 {
            pr(c"$LK,\"%s,%04d\",A=\"AL:%s,%d\"$", &[f3, line, f3, line]);
        } else {
            pr(c"$LK,\"%s\",A=\"AI:%s\"$", &[f3, f3]);
        }
        return;
    }
    let made = if full_name.is_null() {
        super::FileNameAbs(filename, 0)
    } else {
        null_mut()
    };
    let full = if full_name.is_null() { made } else { full_name } as i64;
    match (plain_text, line != 0) {
        (true, true) => pr(c"$LK,\"%s,%04d\",A=\"PL:%s,%d\"$", &[f, line, full, line]),
        (true, false) => pr(c"$LK,\"%s\",A=\"PI:%s\"$", &[f, full]),
        (false, true) => pr(c"$LK,\"%s,%04d\",A=\"FL:%s,%d\"$", &[f, line, full, line]),
        (false, false) => pr(c"$LK,\"%s\",A=\"FI:%s\"$", &[f, full]),
    }
    mem::free(made);
}

/// `PutDirLink` (DskDirA.HC:197).
fn put_dir_link(dirname: *mut u8, full_name: *mut u8) {
    if super::IsRaw() {
        return pr(c"%s", &[dirname as i64]);
    }
    let made = if full_name.is_null() {
        super::DirNameAbs(dirname)
    } else {
        null_mut()
    };
    let full = if full_name.is_null() { made } else { full_name } as i64;
    pr(
        c"$MA,T=\"%s\",LM=\"Cd(\\\"%s\\\");Dir;\n\"$",
        &[dirname as i64, full],
    );
    mem::free(made);
}

pub fn Dir(files_find_mask: *mut u8, full: bool) -> i64 {
    let mut de = super::FilesFind(files_find_mask, 0);
    let mut st = super::DirCur(null_mut(), null_mut());
    let mut res = 0;
    if st.is_null() {
        super::strs::puts(b"Invalid Drive\n"); // PrintErr in the original
        return 0;
    }
    if de.is_null() {
        pr(c"No matching entries\n", &[]);
        mem::free(st);
        return 0;
    }
    // SAFETY: the list `FilesFind` returned, whose entries this function frees.
    unsafe {
        mem::free(st);
        st = super::MAllocIdent((*de).full_name, null_mut());
        super::StrLastRem(st, c"/".as_ptr() as *mut u8, null_mut());
        if *st.add(2) == 0 {
            st.add(2).write(b'/');
            st.add(3).write(0);
        }
        let (mut csize, mut c) = (0xFFFFi64, 0xFFFFi64);
        let mut d = de;
        while !d.is_null() {
            csize = csize.max((*d).size);
            c = c.max((*d).clus);
            d = (*d).next;
        }
        let bsr = |v: i64| 63 - v.leading_zeros() as i64;
        let (csize, c) = (bsr(csize) / 4 + 1, bsr(c) / 4 + 1);
        pr(
            c"$MA,T=\"Directory\",LM=\"PopUpCd;Dir;\n\"$\x1fof\x1f%s\n",
            &[st as i64],
        );
        let (size, blk) = (c"SIZE".as_ptr() as i64, c"BLK".as_ptr() as i64);
        if full {
            pr(
                c"__DATE__\x1f__TIME__\x1f%*ts\x1f%*ts\n",
                &[csize, size, c, blk],
            );
        } else {
            pr(c"DATE_\x1fTIME_\x1f%*ts\n", &[csize, size]);
        }
        while !de.is_null() {
            let next = (*de).next;
            res += 1;
            if full {
                let t = (*de).datetime;
                pr(
                    c"%D\x1f%T\x1f%0*tX\x1f%0*tX ",
                    &[t, t, csize, (*de).size, c, (*de).clus],
                );
            } else {
                let mut ds: CDateStruct = zeroed();
                super::Date2Struct(
                    &mut ds,
                    (*de).datetime + (&raw const super::local_time_offset).read(),
                );
                let f = |v: u8| i64::from(v);
                pr(
                    c"%02d/%02d\x1f%02d:%02d\x1f%0*tX ",
                    &[
                        f(ds.mon),
                        f(ds.day_of_mon),
                        f(ds.hour),
                        f(ds.min),
                        csize,
                        (*de).size,
                    ],
                );
            }
            let name = (&raw mut (*de).name).cast::<u8>();
            if i64::from((*de).attr) & RS_ATTR_DIR != 0 {
                put_dir_link(name, (*de).full_name);
            } else {
                PutFileLink(name, (*de).full_name, 0, false);
            }
            pr(c"\n", &[]);
            super::DirEntryDel(de);
            de = next;
        }
        mem::free(st);
    }
    res
}

pub fn DrvRep() {
    pr(c"\nDefined Drives:\n", &[]);
    // SAFETY: the drive array of the RAM disk and its block devices.
    unsafe {
        let b = &raw const super::blkdev;
        for i in 0..DRVS_NUM as usize {
            let dv = (*b).drvs.add(i);
            if (*b).drvs.is_null() || (*dv).dv_signature != DRV_SIGNATURE_VAL as u32 {
                continue;
            }
            let bd = (*dv).bd;
            let drv_let = super::Drv2Let(dv);
            let attr = i64::from(super::DrvTextAttrGet(drv_let));
            pr(
                c"$FG,%d$$BG,%d$%C %-8Z %-10Z %04X %04X %02X\n",
                &[
                    attr & 15,
                    attr >> 4,
                    i64::from(drv_let),
                    i64::from((*dv).fs_type) & FSG_TYPE_MASK,
                    c"ST_DRV_TYPES".as_ptr() as i64,
                    i64::from((*bd).r#type),
                    c"ST_BLKDEV_TYPES".as_ptr() as i64,
                    i64::from((*bd).base0),
                    i64::from((*bd).base1),
                    i64::from((*bd).unit),
                ],
            );
            if (*bd).r#type as i64 == BDT_ISO_FILE_READ || (*bd).r#type as i64 == BDT_ISO_FILE_WRITE
            {
                pr(c"\x1f\x1f\x1fFile=\"%s\"\n", &[(*bd).file_dsk_name as i64]);
            }
            let off = (*dv).drv_offset;
            pr(
                c"\x1f\x1f\x1f%016X-%016X\n$FG$$BG$",
                &[off, off + (*dv).size - 1],
            );
        }
        pr(c"Home Dir:\"%s\"\n", &[(*b).home_dir as i64]);
    }
}

pub fn ToFileLine(fl_file_line: *mut u8, filename: *mut *mut u8, linenum: *mut i64) {
    let text = s(fl_file_line);
    let rest = text
        .iter()
        .position(|&c| c == b':')
        .map_or(&[][..], |i| &text[i + 1..]);
    let (name, num) = match rest.iter().rposition(|&c| c == b',') {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, &[][..]),
    };
    let n = num
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .fold(0i64, |n, &d| n * 10 + i64::from(d - b'0'));
    // SAFETY: the caller's two variables.
    unsafe {
        *filename = super::strs::new(name);
        *linenum = n;
    }
}

/// `EdLite` (EdLite.HC:58), the raw-screen editor of the debugger.
// shortcut: not ported; it prints the file name and returns FALSE. It runs only in raw
// mode, which the desktop leaves for the debugger of phase 5.
pub fn EdLite(filename: *mut u8, _num: i64, _edf_dof_flags: i64) -> bool {
    pr(c"EdLite: %s\n", &[filename as i64]);
    false
}

pub fn InFile(filename: *mut u8) {
    let name = super::ExtDft(filename, c"IN.Z".as_ptr() as *mut u8);
    let fs = cpu::fs();
    // SAFETY: the running task's drive and directory.
    let (drv, dir) = unsafe {
        (
            i64::from(super::Drv2Let((*fs).cur_dv)),
            (*fs).cur_dir as i64,
        )
    };
    let fmt = c"Cd(\"%C:%s\");;#include \"%s\"";
    super::InStr(fmt.as_ptr() as *mut u8, 3, [drv, dir, name as i64].as_ptr());
    mem::free(name);
}

/// `JobQue` (MultiProc.HC:213): queues a job for core `target_cpu`'s Seth task (Adam on
/// core 0) and wakes that core if the task waits for one.
#[allow(clippy::too_many_arguments)] // the header's arguments
pub fn JobQue(
    fp_addr: usize,
    data: *mut u8,
    target_cpu: i64,
    flags: i64,
    job_code: i64,
    aux_str: *mut u8,
    aux1: i64,
    aux2: i64,
) -> *mut CJob {
    // SAFETY: a read of a variable HolyC code may write.
    if !(0..super::mp_cnt_get()).contains(&target_cpu) {
        task::throw(u64::from_le_bytes(*b"MultCore"));
    }
    let job = super::ACAlloc(size_of::<CJob>() as i64).cast::<CJob>();
    // SAFETY: a fresh job, and the Seth task's job queue, locked as in the original.
    unsafe {
        if !aux_str.is_null() {
            (*job).aux_str = super::AStrNew(aux_str);
        }
        (*job).job_code = job_code;
        (*job).addr = fp_addr;
        (*job).fun_arg = data;
        (*job).flags = flags;
        (*job).aux1 = aux1;
        (*job).aux2 = aux2;
        let seth = (*task::CPU0.add(target_cpu as usize)).seth_task;
        let ctrl = &raw mut (*seth).srv_ctrl;
        (*job).ctrl = ctrl;
        without_interrupts(|| {
            while lbts(&raw mut (*ctrl).flags, JOBCf_LOCKED) {
                task::yield_now();
            }
            if (*ctrl).next_waiting == ctrl.cast()
                && lbtr(&raw mut (*seth).task_flags, TASKf_AWAITING_MSG)
            {
                crate::mp::int(I_WAKE as u8, target_cpu as usize);
            }
            que_ins(job.cast::<CQue>(), (*ctrl).last_waiting.cast::<CQue>());
            lbtr(&raw mut (*ctrl).flags, JOBCf_LOCKED);
        });
    }
    job
}

pub fn ProgressBarsRst(path: *mut u8) {
    crate::job::call_ext_str(b"ProgressBarsRegTf", &[path as i64]);
    // SAFETY: plain data.
    unsafe { (&raw mut super::sys_progresses).write(zeroed()) };
}

/// `Man` (FunSeg.HC:346): edits the source of a symbol, through Adam's `Ed`.
pub fn Man(st: *mut u8, edf_dof_flags: i64) -> bool {
    if super::IsRaw() {
        // SAFETY: the running task's table chain.
        let h = unsafe { klib::hash::hash_find(s(st), (*cpu::fs()).hash_table, HTG_SRC_SYM, 1) };
        // SAFETY: an entry found above.
        if h.is_null() || unsafe { (*h.cast::<CHashSrcSym>()).src_link }.is_null() {
            return false;
        }
        return EdLite(st, 1, edf_dof_flags);
    }
    let link = super::strs::new_vec([b"MN:", s(st)].concat());
    let res = crate::job::call_ext_str(b"Ed", &[link as i64, edf_dof_flags]) as u8 != 0;
    mem::free(link);
    res
}

// The screen of the UEFI port (patches/Kernel/KernelUEFI.HH)

pub fn FBUpdate(planes: *mut u8, flush: bool) {
    const PLANES: usize = 4 * (GR_WIDTH * GR_HEIGHT / 8) as usize;
    if planes.is_null() {
        return;
    }
    // SAFETY: the caller passes `gr.dc1->body` or the zoomed image, four planes long.
    console::gr_update(
        unsafe { core::slice::from_raw_parts(planes, PLANES) },
        flush,
    )
}

/// `GrPaletteColorSet` (GrPalette.HC:31): the DAC keeps the top 6 bits of each colour.
pub fn FBPaletteSet(color_num: i64, bgr48: i64) {
    let c = |shift: i64| ((bgr48 >> shift & 0xFFFF) >> 10) as u8;
    console::palette_set(color_num as usize, [c(32), c(16), c(0)]);
}

/// `GrPaletteColorGet` (GrPalette.HC:47): each 6-bit value scaled as the original does,
/// `0xFFFF<<10*v/0xFC00`, in which `<<` binds first.
pub fn FBPaletteGet(color_num: i64) -> i64 {
    let w = |v: u8| (0xFFFF_i64 << 10) * i64::from(v) / 0xFC00;
    let [r, g, b] = console::palette_get(color_num as usize);
    w(r) << 32 | w(g) << 16 | w(b)
}
