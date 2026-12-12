//! GUI24 supervisor that ends (#375), laid in as `/Modern/Session.ELF` by
//! `test_gui24_session.py`. Started without arguments, it starts the installed `Notes`, logs
//! `first` and exits 3. Started again by the kernel with the argument `restart`, it logs
//! `restarted <pid>` and the verdict `test gui24.restarted pass`, which becomes an AD2 `test`
//! event only when the kernel counts it as the supervisor. The verdict also needs GUI26's end
//! right to follow the restart (#469): its own record shows `MAY_END` and parent 0, ending
//! itself is `E_INVAL` and ending pid 999 `E_NOENT`. The first restarted instance ends `Notes`,
//! the first instance's child, once its window is open, and logs `ended notes <pid> parent <parent> <result>`. Then it
//! faults on a write to address 16, which no process may touch. The kernel restarts it 8 times
//! and then gives up (I106).
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../../klib/src/procs.rs"]
#[allow(dead_code)]
mod procs;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::format;
use tos::*;

fn main() -> u32 {
    if !args().next().is_some_and(|a| a == b"restart") {
        let mut out = [0u64; 4];
        let r = app_spawn(b"Notes", 0, &mut out);
        debug(format!("first {r}").as_bytes());
        return 3;
    }
    let me = block().pid;
    debug(format!("restarted {me}").as_bytes());
    let list = || {
        let mut buf = [0u8; procs::LIST_BYTES];
        process_list(&mut buf);
        procs::parse_list(&buf).map(|l| l.0).unwrap_or_default()
    };
    // A live Notes is ended once its window is open, so the test sees the window close.
    let notes = |l: &[procs::Entry]| {
        l.iter()
            .find(|e| e.name() == b"Notes" && e.state != procs::ENDED)
            .copied()
    };
    for _ in 0..1000 {
        if notes(&list()).is_none_or(|n| n.windows > 0) {
            break;
        }
        yield_now();
    }
    let list = list();
    let own = list
        .iter()
        .any(|e| e.pid == me && e.parent == 0 && e.flags == procs::MAY_END);
    let ok = own && process_end(me.into()) == E_INVAL && process_end(999) == E_NOENT;
    if let Some(n) = notes(&list) {
        let r = process_end(n.pid.into());
        debug(format!("ended notes {} parent {} {r}", n.pid, n.parent).as_bytes());
    }
    debug(if ok {
        b"test gui24.restarted pass"
    } else {
        b"test gui24.restarted fail"
    });
    // SAFETY: none: the write faults, which is the point. Address 16, not 0, so the debug
    // build's null check does not turn the fault into a panic.
    unsafe { core::ptr::write_volatile(16 as *mut u8, 1) };
    0
}
