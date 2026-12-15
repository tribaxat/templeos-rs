//! GUI31. Run on a copy of the installed disk with the AD7 commit fault.
#![no_std]
#![no_main]
#![allow(dead_code)]
extern crate alloc;
#[path = "../../../klib/src/sys.rs"]
mod sys;
#[path = "../../sdk/tos.rs"]
mod tos;
use sys::{WORKSPACE, WS_COPY, WS_DELETE, WS_MOVE, WS_STAT};
use tos::*;

fn main() -> u32 {
    let source = b"B";
    let dest = b"A/rollback";
    let mut record = [0u8; 40 + 75];
    let ptr = record.as_mut_ptr() as u64;
    let call = |op, n: u64, buf| sc(WORKSPACE, source.as_ptr() as u64, 1, buf, op | (n << 8));
    if call(WS_STAT, 1, ptr) != E_INVAL
        || call(WS_COPY, 0, ptr) != E_INVAL
        || call(WS_MOVE, 76, ptr) != E_INVAL
        || call(WS_DELETE, 1, ptr) != E_INVAL
        || call(4, 0, ptr) != E_INVAL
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
    if call(WS_MOVE, n, record.as_mut_ptr() as u64) != E_IO {
        return 3;
    }
    debug(b"gui31 commit refused");
    0
}
