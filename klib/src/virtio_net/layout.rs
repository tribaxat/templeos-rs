//! Pure layout of a proposed contiguous run in the merged DMA reservation.
//! No Pool allocation, owner invention, memory access, or activation authority.
use super::{Error, MAX_PACKET, MAX_QUEUE_SIZE, admission::Admission, features};
use crate::dma;

/// The merged reservation uses 4 KiB pages; klib::dma exposes its page count only.
pub const PAGE_BYTES: usize = 4096;

/// Explicit future runtime policy; the general wire/queue/layout bound stays 256.
pub const RUNTIME_QUEUE_LIMIT: usize = 32;
/// Coordinator-selected future Net share. No corresponding DMA Owner exists yet.
pub const RUNTIME_PAGE_LIMIT: usize = 25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub address: u64,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SplitQueue {
    pub descriptors: Area,
    /// Includes the two-byte used_event tail, even with EVENT_IDX unnegotiated.
    pub available: Area,
    /// Includes the two-byte avail_event tail, even with EVENT_IDX unnegotiated.
    pub used: Area,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub queue_size: u16,
    /// RX first, TX second. Each pool has queue_size slots of MAX_PACKET bytes.
    pub queues: [SplitQueue; 2],
    pub buffers: [Area; 2],
    /// Bytes from run start through the last packet slot, including alignment gaps.
    pub bytes: usize,
    /// Whole pages required, including final page padding.
    pub pages: usize,
}

fn place(cursor: &mut u64, bytes: usize, alignment: u64) -> Result<Area, Error> {
    let address = cursor.checked_add(alignment - 1).ok_or(Error::Invalid)? & !(alignment - 1);
    *cursor = address.checked_add(bytes as u64).ok_or(Error::Invalid)?;
    Ok(Area { address, bytes })
}

fn ring(cursor: &mut u64, size: usize) -> Result<SplitQueue, Error> {
    Ok(SplitQueue {
        descriptors: place(cursor, 16 * size, 16)?,
        available: place(cursor, 6 + 2 * size, 2)?,
        used: place(cursor, 6 + 8 * size, 4)?,
    })
}

/// Calculate a layout for a proposed run [first_page, first_page + run_pages).
/// `reservation_base` follows the merged contract: page aligned, >= 1 MiB, and
/// the entire dma::PAGES reservation ends at/below 4 GiB. `address_limit` is an
/// exclusive device limit; the entire proposed page run must fit it.
///
/// Both admitted queue sizes must be the bounded power-of-two values returned by
/// admission. Choose a common size no larger than either. This uses the existing
/// VERSION_1/optional MAC profile: 12-byte header, no offloads or merged buffers.
///
/// There is no network Owner in the merged DMA API. These scalar run coordinates
/// describe a plan only, never evidence of allocation/ownership. Runtime allocation
/// must wait for an agreed owner/cap; do not charge another existing owner.
pub fn plan(
    reservation_base: u64,
    first_page: usize,
    run_pages: usize,
    address_limit: u64,
    size: usize,
    admitted: [u16; 2],
) -> Result<Layout, Error> {
    if size == 0
        || size > MAX_QUEUE_SIZE
        || !size.is_power_of_two()
        || admitted.iter().any(|&n| {
            n == 0 || n as usize > MAX_QUEUE_SIZE || !n.is_power_of_two() || size > n as usize
        })
    {
        return Err(Error::Invalid);
    }
    if !reservation_base.is_multiple_of(PAGE_BYTES as u64)
        || reservation_base < 1 << 20
        || reservation_base
            .checked_add((dma::PAGES * PAGE_BYTES) as u64)
            .is_none_or(|end| end > 1 << 32)
        || run_pages == 0
        || first_page
            .checked_add(run_pages)
            .is_none_or(|end| end > dma::PAGES)
    {
        return Err(Error::Invalid);
    }
    // All arithmetic below is bounded by the validated reservation.
    let start = reservation_base + (first_page * PAGE_BYTES) as u64;
    let run_end = start + (run_pages * PAGE_BYTES) as u64;
    if run_end > address_limit {
        return Err(Error::Invalid);
    }
    let mut cursor = start;
    let queues = [ring(&mut cursor, size)?, ring(&mut cursor, size)?];
    let buffers = [
        place(&mut cursor, size * MAX_PACKET, 16)?,
        place(&mut cursor, size * MAX_PACKET, 16)?,
    ];
    let bytes = (cursor - start) as usize;
    let pages = bytes.div_ceil(PAGE_BYTES);
    if pages > run_pages {
        return Err(Error::Full);
    }
    Ok(Layout {
        queue_size: size as u16,
        queues,
        buffers,
        bytes,
        pages,
    })
}

/// Admit a host-only runtime candidate under the future 25-page Net policy.
/// Select the largest common supported size at/below 32 from copied admission
/// metadata. Split-queue maxima must be powers of two (Virtio 1.2 4.1.4.3.1), so
/// no rounding of invalid device maxima or requirement for exactly 32 is needed.
///
/// `admitted.features` is the existing VERSION_1/optional MAC subset, not raw
/// offered bits. plan() revalidates the public queue-size metadata and page/run
/// bounds. Insufficient pages fail; this does not retry with a smaller queue.
/// No features, queue sizes or device state are written. The metadata is not DMA
/// ownership, and the future Net cap must be reviewed/merged before allocation.
pub fn runtime_candidate(
    reservation_base: u64,
    first_page: usize,
    run_pages: usize,
    address_limit: u64,
    admitted: &Admission,
) -> Result<Layout, Error> {
    if features(admitted.features)? != admitted.features {
        return Err(Error::Unsupported);
    }
    if run_pages > RUNTIME_PAGE_LIMIT {
        return Err(Error::Full);
    }
    let size = RUNTIME_QUEUE_LIMIT
        .min(admitted.queue_sizes[0] as usize)
        .min(admitted.queue_sizes[1] as usize);
    plan(
        reservation_base,
        first_page,
        run_pages,
        address_limit,
        size,
        admitted.queue_sizes,
    )
}

#[cfg(test)]
mod tests;
