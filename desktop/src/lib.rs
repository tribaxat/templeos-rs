//! The modern profile's desktop without the hardware, moved out of `klib` (D36): the window
//! service, the shell's widgets, text and shapes, the terminal and editor models, the display
//! rules and the settings store. Only the kernel and the guest applications use it; `holyc`
//! never does.
#![no_std]
extern crate alloc;

// The moved files name these `klib` modules as `crate::<module>`; applications that include
// the files by `#[path]` declare the same names at their roots.
#[cfg(test)]
use klib::hid;
use klib::{app, date, font, hc, journal, kbd, sys};
// `display` uses these only in its firmware-side code, built for the kernel and for tests.
#[cfg(any(test, target_os = "uefi"))]
use klib::{install, pci};

pub mod display;
pub mod edit;
pub mod keys;
pub mod look;
pub mod pins;
pub mod settings;
pub mod shell_session;
pub mod term;
pub mod ui;
pub mod win;
