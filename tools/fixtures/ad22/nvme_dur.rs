//! The supervisor of test_storage_iommu.py's `durable` case (#767, acceptance 3): reads
//! `Dur.TXT` of the file service, reports its first byte, size and how many bytes equal the
//! first, then replaces it with `SIZE` bytes of the next letter (`A` when there is none). The
//! file is written as one journal transaction when its handle closes; the close's result is
//! reported, so a driver crash during that commit shows as `close=-` and an error. After a
//! failed close it yields, so the scheduler restarts the driver, and reads the file again
//! (`dur again=`), which that restarted instance serves.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::format;

const NAME: &[u8] = b"Dur.TXT";
const SIZE: usize = 256 << 10;

/// Logs what `Dur.TXT` holds after `tag`; its first byte, if any.
fn report(tag: &str) -> Option<u8> {
    match tos::read_file(NAME, SIZE) {
        Ok(d) if !d.is_empty() => {
            let same = d.iter().filter(|&&b| b == d[0]).count();
            let line = format!("{tag}={} size={} same={}", d[0] as char, d.len(), same);
            tos::debug(line.as_bytes());
            Some(d[0])
        }
        r => {
            tos::debug(format!("{tag}=none {:?}", r.err()).as_bytes());
            None
        }
    }
}

fn main() -> u32 {
    let next = report("dur").map_or(b'A', |c| c.wrapping_add(1));
    let close = match tos::open(NAME, tos::OPEN_WRITE) {
        Ok(h) => {
            let w = tos::write(h, &alloc::vec![next; SIZE]);
            let c = tos::close(h);
            tos::debug(format!("dur write={w}").as_bytes());
            c
        }
        Err(e) => e,
    };
    tos::debug(format!("dur new={} close={close}", next as char).as_bytes());
    if close < 0 {
        tos::yield_now();
        report("dur again");
    }
    0
}
