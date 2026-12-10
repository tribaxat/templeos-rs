//! The commands `test_ad9_shell.py` installs (AD9, #44): one image, installed under several
//! names, that acts by its first argument, the name it was launched as.
//! - `args`: writes its other arguments as `[a][b]` and a newline to standard output;
//! - `warn`: the same to standard error;
//! - `env`: writes `cwd=<directory>`, then each `NAME=value` of its environment, a line each;
//! - `cat`: copies standard input to standard output;
//! - `status N`: exits with N;
//! - `spin`: writes `spinning` and loops until it is cancelled;
//! - `fault`: writes to address 0;
//! - `launch NAME`: starts the installed application NAME and exits 0 at once, leaving it
//!   running; the kernel ends it with its launcher.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::vec::Vec;
use tos::*;

fn bracketed() -> Vec<u8> {
    let mut out = Vec::new();
    for a in args().skip(1) {
        out.extend_from_slice(&[b"[", a, b"]"].concat());
    }
    out.push(b'\n');
    out
}

fn main() -> u32 {
    let name = args().next().unwrap_or_default();
    match name {
        b"args" => {
            stdout(&bracketed());
        }
        b"warn" => {
            stderr(&bracketed());
        }
        b"env" => {
            stdout(&[b"cwd=", cwd().unwrap_or(b"?"), b"\n"].concat());
            for e in env() {
                stdout(&[e, b"\n"].concat());
            }
        }
        b"cat" => {
            let mut buf = [0u8; CHUNK];
            loop {
                let n = stdin(&mut buf);
                if n < 0 {
                    break;
                }
                stdout(&buf[..n as usize]);
            }
        }
        b"status" => {
            let n = args().nth(1).unwrap_or(b"0");
            return n.iter().fold(0u32, |v, &d| {
                v.wrapping_mul(10).wrapping_add((d - b'0') as u32)
            });
        }
        b"spin" => {
            stdout(b"spinning\n");
            #[allow(clippy::empty_loop)]
            loop {}
        }
        b"launch" => {
            let name = args().nth(1).unwrap_or(b"spin");
            let req = [&1u32.to_le_bytes()[..], name, b"\0/\0"].concat();
            let mut out = [0u64; 4];
            stdout(alloc::format!("launched {}\n", launch(&req, 0, &mut out)).as_bytes());
        }
        b"fault" => {
            // SAFETY: none; the write faults on purpose, and the kernel ends the process.
            unsafe { core::ptr::write_volatile(core::ptr::null_mut::<u8>(), 1) };
        }
        _ => return 99,
    }
    0
}
