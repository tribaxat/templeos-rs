//! Hardware-independent USB 2 enumeration and xHCI bookkeeping.
//!
//! These are ordinary Rust values, NOT DMA storage. The kernel must separately
//! validate addresses, publish TRBs with barriers, and prove DMA retirement.
//! No MMIO, callbacks, allocation from device lengths, or HolyC ABI is involved.
//! Limits follow docs/P7-USB-Readiness.md. Unsupported device classes are retained
//! as metadata; only control and interrupt endpoints are supported by this slice.
pub mod descriptor;
pub mod endpoint;
pub mod ring;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    Full,
    Stale,
    Busy,
    Offline,
}
