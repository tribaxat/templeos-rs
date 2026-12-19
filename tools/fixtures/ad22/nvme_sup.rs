//! The supervisor of test_storage_iommu.py's modern boots (#767): logs the kernel's counts and
//! ends, so the NVMe driver process is the only one left and the kernel ends it.
#![no_std]
#![no_main]

#[path = "../ad6/common.rs"]
mod common;
use common::*;

#[unsafe(no_mangle)]
pub extern "C" fn _start(_: &StartBlock) -> ! {
    write(b"counts sup");
    exit(0)
}
