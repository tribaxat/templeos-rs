//! `rtl8139` of a release build: the VT-d fixture is a debug build's, so the NIC is never
//! grantable and `proc::device` serves HD Audio's refusal.
use crate::hda::grant::Info;
use klib::dma::Owner;

type Result<T> = core::result::Result<T, &'static str>;

pub const SID: u16 = 7 << 3;
pub const OWNER: Owner = Owner::Net;
const OFF: &str = "no grantable device in this build";

pub fn enabled() -> bool {
    false
}

pub fn attach(_: &crate::boot::BootInfo, _: u64) {}

pub fn isolation() -> Result<Info> {
    Err(OFF)
}

pub fn open() -> Result<()> {
    Err(OFF)
}

pub fn map(_: u64, _: u64) -> Result<()> {
    Err(OFF)
}

pub fn close(_: &[(u64, u64)]) -> Result<()> {
    Err(OFF)
}
