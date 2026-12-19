//! Live QEMU authority check. Run the same image as supervisor and child.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

fn main() -> u32 {
    if args().next() == Some(b"child") {
        return u32::from(
            system_install(0, 0, &mut []) != E_RIGHTS || system_install(1, 0, &mut []) != E_RIGHTS,
        );
    }
    let mut h = [0; 4];
    let ok = SYSTEM_INSTALL == 54
        && listed(0, b"  not blank")
        && spawn(1, 0, &mut h) == 0
        && wait(h[0]) == 0
        && system_install(3, 0, &mut []) == E_INVAL
        && system_install(1, 9, &mut []) == E_INVAL
        && system_install(2, 0, &mut []) == E_IO
        // The occupied refusal leaves the write attempt available. Lose the
        // final acknowledgement on disk 2, then inspect both disks again.
        && system_install(2, 1, &mut []) == E_RECOVERY
        && listed(1, b"  not blank")
        && listed(2, b"  blank")
        // Adam (op 1) is refused before any disk check outside KERNEL_ADAM=dev (#775).
        && system_install(1, 2, &mut []) == E_INVAL
        && system_install(2, 2, &mut []) == E_IO;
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
    let n = system_install(0, disk, &mut row);
    n > 0 && row[..n as usize].ends_with(suffix)
}
