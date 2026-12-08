//! NVMe start-up, up to the admission gate of docs/P7-DMA-Integration.md ("Admission").
//! No route that proves the firmware has stopped a controller is accepted yet, so every
//! controller is refused before any unsafe PCI call: no claim, BAR probe, MMIO or DMA.
use crate::{log, pci};
use klib::pci::Controller;

/// Finds NVMe functions with the read-only scan and refuses each one.
pub fn start() {
    let functions = match pci::scan() {
        Ok(f) => f,
        Err(e) => {
            log!("nvme: PCI scan failed: {e:?}");
            return;
        }
    };
    let mut found = false;
    for f in functions
        .iter()
        .filter(|f| f.header.controller() == Some(Controller::Nvme))
    {
        found = true;
        log!(
            "nvme: refused, firmware quiescence unproven bdf={:?} cmd={:#06x}",
            f.bdf,
            f.header.command
        );
    }
    if !found {
        log!("nvme: none");
    }
}
