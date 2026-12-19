//! `hda::grant` of a release build: the VT-d fixture is a debug build's, so nothing is
//! grantable and `device_grant` is refused with the reason below.
use super::Result;
use klib::vtd::Fault;

pub const SID: u16 = 6 << 3;

pub struct Info {
    pub bar: u64,
    pub bar_bytes: u64,
    pub sentinel: u64,
}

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

pub fn fault() -> Option<Fault> {
    None
}

pub fn poison(_: &crate::dma::Region) {}

pub fn page_intact(_: u64) -> Result<()> {
    Err(OFF)
}
