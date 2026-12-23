//! Hardware-independent USB 2 enumeration and xHCI bookkeeping.
//!
//! These are ordinary Rust values, NOT DMA storage. The kernel must separately
//! validate addresses, publish TRBs with barriers, and prove DMA retirement.
//! No MMIO, callbacks, allocation from device lengths, or HolyC ABI is involved.
//! Limits follow docs/P7-USB-Readiness.md. Class codes are metadata only. A whole
//! configuration is rejected if any interface has a nonzero alternate setting or
//! a bulk/isochronous endpoint; mixed composite configurations are not yet usable.
//! The lifecycle supports EP0 control and interrupt-IN transfers only.
pub mod admission;
pub mod capability;
pub mod descriptor;
pub mod endpoint;
pub mod extended;
pub mod isolation;
pub mod layout;
pub mod mouse;
pub mod port;
pub mod ring;
pub mod takeover;
pub mod transfer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    Full,
    Stale,
    Busy,
    Offline,
}
