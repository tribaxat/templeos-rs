//! Release builds have no VT-d fixture, so the NVMe controller is not grantable.
use super::Mapping;
use crate::hda::grant::Info;
use klib::dma::Owner;

type Result<T> = core::result::Result<T, &'static str>;
const OFF: &str = "no grantable device in this build";

pub const SID: u16 = 4 << 3;
pub const OWNER: Owner = Owner::Nvme;

pub const fn enabled() -> bool {
    false
}

pub fn admit(_: Mapping) {}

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
