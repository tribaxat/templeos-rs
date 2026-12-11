#![no_std]
#![no_main]

#[path = "tos.rs"]
mod tos;

/// The greeting App prints when it runs without arguments.
const GREETING: &[u8] = b"hello from the example app\n";

fn main() -> u32 {
    match tos::args().nth(1) {
        Some(b"test") => {
            let ok = GREETING.ends_with(b"\n");
            tos::stdout(if ok { b"test greeting pass\ntests 1\n" } else { b"test greeting fail\ntests 1\n" });
            if ok { 0 } else { 1 }
        }
        _ => {
            tos::stdout(GREETING);
            0
        }
    }
}
