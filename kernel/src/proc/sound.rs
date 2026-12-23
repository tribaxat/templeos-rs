//! The start-up sound (docs/AD22-Driver-Agent.md "Start-up sound"): a debug build that can
//! grant QEMU's HD Audio controller starts the driver process `tools/drivers/sound.rs` once,
//! beside the session. Nothing waits for it, and no other build holds the image.
use super::*;

#[cfg(sound_driver)]
static IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sound.elf"));
#[cfg(not(sound_driver))]
static IMAGE: &[u8] = &[];

/// Starts the process in a free slot, with a pid outside the supervisor's sequence. Without the
/// image, the controller or its isolation Eve stays silent.
pub(super) fn start(k: &mut Kernel) {
    if IMAGE.is_empty() || crate::hda::grant::isolation().is_err() {
        return;
    }
    let Some(slot) = (1..MAX_PROCS).find(|&s| k.procs[s].is_none()) else {
        return;
    };
    let mut img = Img {
        elf: Elf::Mem(IMAGE.to_vec()),
        args: Vec::new(),
        argc: 0,
        name: b"sound".to_vec(),
        module: None,
    };
    let next = core::mem::replace(&mut k.next_pid, handle::TAGS - 1);
    let made = load(k, slot, Some(&mut img), 0, [0; 4], vm::PROC_FRAMES);
    k.next_pid = next;
    match made {
        Ok(mut p) => {
            p.may_drive = true;
            started(&p, "the start-up sound", vm::PROC_FRAMES);
            k.procs[slot] = Some(p);
        }
        Err(e) => log!("start-up sound: not started: {e}"),
    }
}
