//! GUI31. Run on a copy of the installed disk with the AD7 commit fault.
#![no_std]
#![no_main]
#![allow(dead_code)]
extern crate alloc;
#[path = "../../../klib/src/sys.rs"]
mod sys;
#[path = "../../sdk/tos.rs"]
mod tos;
use sys::{WORKSPACE, WS_COPY, WS_DELETE, WS_MKDIR, WS_MOVE, WS_STAT};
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
    transfer(b"Large", b"Target/refused", WS_MOVE) == E_LIMIT
        && transfer(b"Wide", b"Copy", WS_COPY) == 0
}

fn main() -> u32 {
    match args().next() {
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
        || call(5, 0, ptr) != E_INVAL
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
        0 => debug(b"gui31 moved"),
        E_IO => debug(b"gui31 commit refused"),
        _ => return 3,
    };
    0
}
