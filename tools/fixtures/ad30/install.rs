//! Live QEMU authority check. Run the same image as supervisor and child.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

fn main() -> u32 {
    if args().next() == Some(b"child") {
        return u32::from(sc(53, 0, 0, 0, 0) != E_RIGHTS || sc(53, 1, 0, 0, 0) != E_RIGHTS);
    }
    let mut row = [0u8; 96];
    let mut h = [0; 4];
    let n = sc(53, 0, 0, row.as_mut_ptr() as u64, row.len() as u64);
    let ok = n > 0
        && row[..n as usize].ends_with(b"not blank")
        && spawn(1, 0, &mut h) == 0
        && wait(h[0]) == 0
        && sc(53, 3, 0, 0, 0) == E_INVAL
        && sc(53, 1, 9, 0, 0) == E_INVAL
        && sc(53, 2, 0, 0, 0) == E_IO
        // The occupied refusal leaves the write attempt available. Lose the
        // final acknowledgement on disk 2, then inspect both disks again.
        && sc(53, 2, 1, 0, 0) == E_RECOVERY
        && listed(1, b"  not blank")
        && listed(2, b"  blank")
        && sc(53, 1, 2, 0, 0) == E_IO;
    debug(if ok {
        b"install rights pass"
    } else {
        b"install rights fail"
    });
    loop {
        yield_now();
    }
}

fn listed(disk: u64, suffix: &[u8]) -> bool {
    let mut row = [0u8; 96];
    let n = sc(53, 0, disk, row.as_mut_ptr() as u64, row.len() as u64);
    n > 0 && row[..n as usize].ends_with(suffix)
}
