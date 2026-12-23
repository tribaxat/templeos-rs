//! The USB input process of the modern profile (#761, docs/P7-USB-Runtime.md "Input process").
//! The kernel keeps the xHCI controller, enumeration and every control request. This process
//! gets only the reports of boot keyboards and mice, one at a time on handle 0, and answers on
//! handle 1 with the keys or the motion they mean (`klib::hidchan`). It has no device grant, no
//! DMA memory and no other system calls, so a bad report can cost at most this process.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../sdk/tos.rs"]
mod tos;

#[allow(dead_code, reason = "the driver uses part of the modules")]
#[path = "../../klib/src"]
mod klib {
    pub mod dma;
    pub mod hid;
    pub mod hidchan;
    pub mod pci;
    pub mod usb;
}
// The modules name each other from the crate's root.
use klib::{dma, hid, hidchan, pci, usb};

/// The kernel's development fixtures (`KERNEL_USB_FAULT`), on a key pressed with a modifier
/// held: the modifier is then down on the desk when this process fails.
fn fixture(fault: &[u8], request: &[u8], answers: u64) {
    let pressed = hidchan::Request::decode(request).is_some_and(|r| {
        r.op == hidchan::Op::Report
            && r.kind == hid::Kind::Keyboard
            && r.report[0] != 0
            && r.report[2] != 0
    });
    if !pressed {
        return;
    }
    match fault {
        b"input-crash" | b"input-loop" => {
            // SAFETY: `ud2` raises #UD, which ends this process.
            unsafe { core::arch::asm!("ud2", options(noreturn)) }
        }
        b"input-hang" => loop {
            core::hint::spin_loop();
        },
        // A prefix without its code.
        b"input-bad" => {
            tos::send(answers, &[0, 0, 0, 0, 0, 0, 0, 0, 0xE0]);
        }
        _ => {}
    }
}

/// The `input-reach` fixture: tries every system call this process has no use for.
fn reach() {
    const OWN: [u64; 6] = [0, 1, 5, 6, 10, 11];
    let open = (0..128)
        .filter(|n| !OWN.contains(n) && tos::sc(*n, 0, 0, 0, 0) != tos::E_RIGHTS)
        .count();
    tos::debug(alloc::format!("usb input: {open} foreign calls open").as_bytes());
}

fn main() -> u32 {
    let [requests, answers, ..] = tos::block().handles;
    let fault = tos::args().next().unwrap_or(b"");
    if fault == b"input-reach" {
        reach();
    }
    let mut server = hidchan::Server::default();
    let mut m = [0u8; hidchan::REQUEST + 1];
    loop {
        // The kernel closed the channel: it is shutting this process down.
        let Ok(n) = usize::try_from(tos::recv(requests, &mut m)) else {
            return 0;
        };
        let request = &m[..n.min(m.len())];
        fixture(fault, request, answers);
        // The `input-stick` fixture presses Shift for a keyboard that is gone.
        if fault == b"input-stick"
            && hidchan::Request::decode(request).is_some_and(|r| r.op == hidchan::Op::Detach)
        {
            let (due, bytes) = (i64::MAX, alloc::vec![0x2A]);
            tos::send(answers, &hidchan::Answer::Keys { due, bytes }.encode());
            continue;
        }
        let Some(a) = server.serve(request) else {
            tos::debug(b"usb input: malformed request");
            return 1;
        };
        if tos::send(answers, &a.encode()) < 0 {
            return 0;
        }
    }
}
