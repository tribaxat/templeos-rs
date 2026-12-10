//! The application `test_ad8_install.py` installs (AD8, #43): image 1 of its `/Modern/Run.TXT`.
//! It writes one line to standard output and exits 5.
#![no_std]
#![no_main]

#[path = "../../sdk/tos.rs"]
mod tos;
use tos::*;

fn main() -> u32 {
    stdout(b"hello from an installed app\n");
    5
}
