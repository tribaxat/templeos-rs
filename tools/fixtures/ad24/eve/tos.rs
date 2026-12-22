//! Not Eve's file. The host simulation (`klib/tests/ad24_eve.rs`) builds her unchanged
//! `main.rs`, whose `mod tos;` finds this stand-in for the SDK's `tos.rs`.
pub use crate::kernel::{block, close, recv, sc, stdout, yield_now};

impl crate::Eve {
    /// Her private entry point, which only a child module can reach.
    pub fn main() -> u32 {
        super::main()
    }
}
