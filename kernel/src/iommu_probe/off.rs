//! `iommu_probe` of a release build: the q35 VT-d fixture is a debug build's, so no storage
//! driver is confined and no fault is ever drained.
use crate::boot::BootInfo;
use klib::pci::Bdf;

type Result<T> = core::result::Result<T, &'static str>;
const OFF: &str = "no VT-d fixture in this build";

pub const CONFINED: bool = false;
pub const USB_DEVFN: u8 = 9 << 3;
pub const FAULTED: &str = "DMA fault";
pub const COMMAND_PAGES: usize = 33;

pub fn share(_: &BootInfo, _: u64, _: bool) -> Result<()> {
    Err(OFF)
}

pub fn next_fault() -> Option<klib::vtd::Fault> {
    None
}

pub fn take_faults_of(_: u16, _: impl FnMut(klib::vtd::Fault)) -> bool {
    false
}

pub fn poison(_: u64, _: usize) -> Result<()> {
    Err(OFF)
}

pub fn page_intact(_: u64) -> Result<()> {
    Err(OFF)
}

/// Never exists in this build.
pub enum Storage {}

impl Storage {
    pub fn attach(name: &str, _: Bdf) -> Result<Option<Storage>> {
        crate::log!("{name}: DMA unconfined: {OFF}");
        Ok(None)
    }

    pub fn map(&self, _: &[u64]) -> Result<()> {
        match *self {}
    }

    pub fn release(&self, _: &[u64]) -> Result<()> {
        match *self {}
    }

    pub fn faulted(&self) -> bool {
        match *self {}
    }
}
