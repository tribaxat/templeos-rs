//! The session supervisor of the modern profile (GUI24, #375, I106): the kernel starts it from
//! `/Modern/Session.ELF` when no `/Modern/Run.TXT` is read, and starts it again, with the one
//! argument `restart`, when it ends. On its first start it starts each installed application
//! the file `Startup.TXT` of the file service names, one name per line (blank lines and lines
//! starting with `#` skipped), and shows a failure in the panel. Then it serves the panel's
//! launcher for good: it starts each name the launcher queues (`shell_take`) with `app_spawn`
//! and shows a failure. A started application's handles are closed at once: it runs on by
//! itself, also when this process ends. `mkimage.py --session` builds it onto a boot volume.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../sdk/tos.rs"]
mod tos;
use tos::*;

/// The start-up list of the file service, `C:/Modern/Files/Startup.TXT`.
const STARTUP: &[u8] = b"Startup.TXT";
/// Bytes of the start-up list read at most.
const STARTUP_MAX: usize = 4096;

fn error_name(e: i64) -> &'static [u8] {
    match e {
        E_NOENT => b"not installed",
        E_INVAL => b"damaged",
        E_LIMIT => b"no room",
        E_RIGHTS => b"not allowed",
        _ => b"error",
    }
}

/// Starts the installed application `name`, or shows why not after `what`.
fn start(what: &[u8], name: &[u8]) {
    let mut out = [0u64; 4];
    let r = app_spawn(name, 0, &mut out);
    if r == 0 {
        for h in &out[..3] {
            close(*h);
        }
        debug(&[what, b" ", name].concat());
    } else {
        let text = [what, b" ", name, b" failed: ", error_name(r)].concat();
        shell_notice(&text);
        debug(&text);
    }
}

/// Distribution images carry binary packages in the supervisor. Only create fresh
/// projects. An existing project or an installed app belongs to the user.
#[cfg(distribution)]
fn provision() {
    const INSTALL_PACKAGE: u64 = 1 << 62; // AD18, klib::sys::INSTALL_PACKAGE
    const PACKAGES: &[(&[u8], &[u8])] = include!(env!("TOS_PACKAGES"));
    for &(name, bytes) in PACKAGES {
        let req = [&1u32.to_le_bytes()[..], name, b"\0/\0"].concat();
        if launch(&req, LAUNCH_CHECK, &mut [0; 4]) != E_NOENT {
            continue;
        }
        let project = [b"Base-", name].concat();
        let path = [&project[..], b"/App.XFILE"].concat();
        let installed = project_create(&project) == 0
            && open(&path, OPEN_WRITE).is_ok_and(|h| {
                let written = write(h, bytes);
                close(h) == 0 && written == bytes.len() as i64
            })
            && app_install(&path, INSTALL_PACKAGE) == 0;
        if !installed {
            shell_notice(&[b"Cannot install ", name].concat());
        }
    }
}

fn main() -> u32 {
    let restarted = args().next().is_some_and(|a| a == b"restart");
    if !restarted {
        #[cfg(distribution)]
        provision();
        // A user list takes precedence over distribution defaults, even if empty.
        let startup = read_file(STARTUP, STARTUP_MAX);
        #[cfg(distribution)]
        if startup == Err(E_NOENT) {
            start(b"start-up", b"Term");
        }
        if let Ok(list) = startup {
            for line in list.split(|&c| c == b'\n') {
                let name = line.trim_ascii();
                if !name.is_empty() && name[0] != b'#' {
                    start(b"start-up", name);
                }
            }
        }
    }
    debug(b"ready session");
    let mut name = [0u8; 64];
    loop {
        let n = shell_take(&mut name);
        if n <= 0 {
            yield_now();
            continue;
        }
        // Test builds only (`--cfg session_test`, never the image builder's): the first session
        // ends at its first launch request, so a test reaches the kernel's restart (#467).
        if cfg!(session_test) && !restarted {
            return 4;
        }
        start(b"launch", &name[..n as usize]);
    }
}
