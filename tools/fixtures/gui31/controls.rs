//! GUI31. Run on a copy of the installed disk with the AD7 commit fault.
#![no_std]
#![no_main]
#![allow(dead_code)]
extern crate alloc;
#[path = "../../../klib/src/sys.rs"]
mod sys;
#[path = "../../sdk/tos.rs"]
mod tos;
use sys::{WORKSPACE, WS_COPY, WS_DELETE, WS_LIST, WS_MKDIR, WS_MOVE, WS_STAT};
use tos::*;

fn mkdir(path: &[u8]) -> bool {
    sc(
        WORKSPACE,
        path.as_ptr() as u64,
        path.len() as u64,
        0,
        WS_MKDIR,
    ) == 0
}

fn transfer(src: &[u8], dst: &[u8], op: u64) -> i64 {
    let mut record = [0; 115];
    let call = |buf, request| {
        sc(
            WORKSPACE,
            src.as_ptr() as u64,
            src.len() as u64,
            buf,
            request,
        )
    };
    let r = call(record.as_mut_ptr() as u64, WS_STAT);
    if r != 0 {
        return r;
    }
    record[40..40 + dst.len()].copy_from_slice(dst);
    call(record.as_ptr() as u64, op | ((dst.len() as u64) << 8))
}

fn setup() -> bool {
    let missing = b"Absent/entry";
    let mut record = [0u8; 40];
    let absent = |op| {
        sc(
            WORKSPACE,
            missing.as_ptr() as u64,
            missing.len() as u64,
            record.as_ptr() as u64,
            op,
        )
    };
    if absent(WS_DELETE) != E_NOENT
        || absent(WS_LIST | (40 << 8)) != E_NOENT
        || transfer(b"A/main.rs", missing, WS_COPY) != E_NOENT
    {
        return false;
    }
    let root = b"A";
    if sc(
        WORKSPACE,
        root.as_ptr() as u64,
        1,
        record.as_mut_ptr() as u64,
        WS_LIST | (1 << 8),
    ) != E_LIMIT
    {
        return false;
    }
    debug(b"gui31 missing parents and short listing passed");
    // Five children fill the first block except for the end marker. The
    // sixth insertion must relocate Target and update all five parent links.
    if !mkdir(b"Wide") || !mkdir(b"Target") || !mkdir(b"Large") {
        return false;
    }
    for i in 0..8 {
        let sub = alloc::format!("Wide/d{i}");
        if !mkdir(sub.as_bytes())
            || files_write(&[(alloc::format!("{sub}/note").as_bytes(), &[i])]) != 1
        {
            return false;
        }
        if i < 5 && !mkdir(alloc::format!("Target/t{i}").as_bytes()) {
            return false;
        }
    }
    for i in 0..32 {
        if files_write(&[(alloc::format!("Large/n{i}").as_bytes(), &[i])]) != 1 {
            return false;
        }
    }
    transfer(b"Wide", b"LongerName", WS_MOVE) == 0
        && transfer(b"LongerName", b"Wide", WS_MOVE) == 0
        && transfer(b"Large", b"Target/refused", WS_MOVE) == E_LIMIT
        && transfer(b"Wide", b"Copy", WS_COPY) == 0
}

fn main() -> u32 {
    match args().next() {
        Some(b"prepare-trash") => {
            // The installed scenario left the storage directory empty after purge.
            if transfer(b"B/temp.rs", b"A/src/temp.rs", WS_COPY) != 0 {
                return 6;
            }
            debug(b"gui68 ready");
            return 0;
        }
        Some(dest) if dest.starts_with(b"EveTrash/") => {
            debug(b"gui68 guarded move");
            return match transfer(b"A/src/temp.rs", dest, WS_MOVE) {
                E_IO => {
                    debug(b"gui68 commit refused");
                    0
                }
                _ => 7,
            };
        }
        Some(b"setup") => {
            if !setup() {
                return 4;
            }
            debug(b"gui31 wide copy and limit passed");
            return 0;
        }
        Some(b"replay") => {
            debug(b"gui31 mounted");
            return 0;
        }
        _ => {}
    }
    let source = b"Copy";
    let dest = b"Target/moved";
    let mut record = [0u8; 40 + 75];
    let ptr = record.as_mut_ptr() as u64;
    let call = |op, n: u64, buf| {
        sc(
            WORKSPACE,
            source.as_ptr() as u64,
            source.len() as u64,
            buf,
            op | (n << 8),
        )
    };
    if call(WS_STAT, 1, ptr) != E_INVAL
        || call(WS_COPY, 0, ptr) != E_INVAL
        || call(WS_MOVE, 76, ptr) != E_INVAL
        || call(WS_DELETE, 1, ptr) != E_INVAL
        || call(6, 0, ptr) != E_INVAL
        || call(WS_STAT, 0, 0) != E_FAULT
        || call(WS_STAT, 0, ptr) != 0
        || record[0] != 1
        || call(WS_DELETE, 0, ptr) != E_EXIST
    {
        return 1;
    }
    record[40..40 + dest.len()].copy_from_slice(dest);
    let n = dest.len() as u64;
    record[8] ^= 1;
    if call(WS_MOVE, n, ptr) != E_EXIST {
        return 2;
    }
    record[8] ^= 1;
    debug(b"gui31 requests passed");
    match call(WS_MOVE, n, record.as_mut_ptr() as u64) {
        0 => {
            if !mkdir(b"Target/t0/empty")
                || transfer(b"Target/t0/empty", b"", WS_DELETE) != 0
                || transfer(b"Target/moved/d0/note", b"Target/t0/proof", WS_COPY) != 0
            {
                return 5;
            }
            debug(b"gui31 moved and wrote through relocated parent")
        }
        E_IO => debug(b"gui31 commit refused"),
        _ => return 3,
    };
    0
}
