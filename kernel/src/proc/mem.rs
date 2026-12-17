//! Anonymous memory mapping and unmapping.
use super::*;

/// Maps `len` bytes, rounded up to pages, read and write, zero-filled, at the lowest free
/// address of the `ANON` window; all or nothing within the process's bound of frames.
pub(super) fn map_anon(len: u64) -> Result<i64, i64> {
    if len == 0 {
        return Err(E_INVAL);
    }
    let p = cur(state());
    let Some(space) = p.space.as_mut() else {
        return Err(E_INVAL); // a running process has its space
    };
    let pages = len.div_ceil(PAGE);
    let refused = |held: u64| {
        log!(
            "proc {} map_anon {len:#x} refused: {held} frames held",
            p.pid
        );
        Err(E_LIMIT)
    };
    if pages > space.room() {
        return refused(space.frames());
    }
    // First fit between the regions, which are in address order.
    let mut at = ANON;
    let idx = p.anon.iter().position(|&(s, n)| {
        let fits = s - at >= pages * PAGE;
        if !fits {
            at = s + n * PAGE;
        }
        fits
    });
    if ANON_END - at < pages * PAGE {
        return refused(space.frames());
    }
    for i in 0..pages {
        if space.map(at + i * PAGE, true, false).is_err() {
            // The page tables it took count; the bound was reached on the way.
            for j in 0..i {
                space.unmap(at + j * PAGE);
            }
            return refused(space.frames());
        }
    }
    p.anon.insert(idx.unwrap_or(p.anon.len()), (at, pages));
    Ok(at as i64)
}

/// Unmaps `len` bytes, rounded up to pages, from `addr`, which must lie in one `map_anon`
/// region; anything else returns `E_INVAL` and changes nothing.
pub(super) fn unmap(addr: u64, len: u64) -> Result<i64, i64> {
    let end = len
        .div_ceil(PAGE)
        .checked_mul(PAGE)
        .and_then(|n| addr.checked_add(n))
        .filter(|_| len > 0 && addr.is_multiple_of(PAGE))
        .ok_or(E_INVAL)?;
    let p = cur(state());
    let i = p
        .anon
        .iter()
        .position(|&(s, n)| s <= addr && end <= s + n * PAGE)
        .ok_or(E_INVAL)?;
    let Some(space) = p.space.as_mut() else {
        return Err(E_INVAL);
    };
    for va in (addr..end).step_by(PAGE as usize) {
        space.unmap(va);
    }
    let (s, n) = p.anon.remove(i);
    let after = (s + n * PAGE - end) / PAGE;
    if after > 0 {
        p.anon.insert(i, (end, after));
    }
    if addr > s {
        p.anon.insert(i, (s, (addr - s) / PAGE));
    }
    Ok(0)
}
