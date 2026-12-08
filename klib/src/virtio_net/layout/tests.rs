use super::*;

const BASE: u64 = 1 << 20;

fn layout(size: usize, pages: usize) -> Result<Layout, Error> {
    plan(BASE, 0, pages, 1 << 32, size, [256; 2])
}

#[test]
fn measured_32_and_256_entry_footprints() {
    let small = layout(32, 25).unwrap();
    assert_eq!((small.bytes, small.pages), (99360, 25));
    assert_eq!(small.queues[0].available.bytes, 70);
    assert_eq!(small.queues[0].used.bytes, 262);
    assert_eq!(small.buffers[0].bytes, 48832);
    let full = layout(256, 195).unwrap();
    assert_eq!((full.bytes, full.pages), (794656, 195));
    assert_eq!(
        full.queues[0],
        SplitQueue {
            descriptors: Area {
                address: BASE,
                bytes: 4096
            },
            available: Area {
                address: BASE + 4096,
                bytes: 518
            },
            used: Area {
                address: BASE + 4616,
                bytes: 2054
            },
        }
    );
    assert_eq!(full.queues[1].descriptors.address, BASE + 6672);
    assert_eq!(
        full.buffers[0],
        Area {
            address: BASE + 13344,
            bytes: 390656
        }
    );
    assert_eq!(full.buffers[1].address, BASE + 404000);
    assert_eq!(layout(32, 24), Err(Error::Full));
    assert_eq!(layout(256, 194), Err(Error::Full));
    // General planning has no candidate cap; 64 entries exceed even 32 pages.
    assert!(layout(32, 32).is_ok());
    assert_eq!(layout(64, 32), Err(Error::Full));
}

#[test]
fn every_size_has_aligned_disjoint_bounded_areas_and_event_tails() {
    for size in [1, 2, 4, 8, 16, 32, 64, 128, 256] {
        let l = layout(size, dma::PAGES).unwrap();
        let mut end = BASE;
        for q in l.queues {
            for (area, alignment) in [(q.descriptors, 16), (q.available, 2), (q.used, 4)] {
                assert!(area.address.is_multiple_of(alignment));
                assert!(area.address >= end);
                end = area.address + area.bytes as u64;
            }
            assert_eq!(q.descriptors.bytes, size * 16);
            assert_eq!(q.available.bytes, 4 + 2 * size + 2); // used_event tail
            assert_eq!(q.used.bytes, 4 + 8 * size + 2); // avail_event tail
        }
        for area in l.buffers {
            assert!(area.address.is_multiple_of(16));
            assert!(area.address >= end);
            assert_eq!(area.bytes, size * MAX_PACKET);
            for i in 0..size {
                let slot = area.address + (i * MAX_PACKET) as u64;
                assert!(slot + MAX_PACKET as u64 <= area.address + area.bytes as u64);
            }
            end = area.address + area.bytes as u64;
        }
        assert_eq!(end - BASE, l.bytes as u64);
        assert!(end <= BASE + (l.pages * PAGE_BYTES) as u64);
        assert!((l.pages - 1) * PAGE_BYTES < l.bytes);
        assert!(l.pages <= dma::PAGES);
        assert!(layout(size, l.pages).is_ok());
        if l.pages > 1 {
            assert_eq!(layout(size, l.pages - 1), Err(Error::Full));
        }
    }
}

#[test]
fn queue_size_must_fit_both_admitted_queues() {
    for size in [0, 3, 255, 257, 512, usize::MAX] {
        assert_eq!(layout(size, dma::PAGES), Err(Error::Invalid));
    }
    for admitted in [[0, 32], [32, 0], [3, 32], [512, 32], [16, 32], [32, 16]] {
        assert_eq!(
            plan(BASE, 0, 32, 1 << 32, 32, admitted),
            Err(Error::Invalid)
        );
    }
    assert!(plan(BASE, 0, 32, 1 << 32, 16, [32, 16]).is_ok());
}

#[test]
fn reservation_and_page_run_boundaries() {
    for base in [
        0,
        BASE - PAGE_BYTES as u64,
        BASE + 1,
        u64::MAX,
        u64::MAX - 4095,
    ] {
        assert_eq!(
            plan(base, 0, 32, u64::MAX, 32, [32; 2]),
            Err(Error::Invalid)
        );
    }
    for (first, pages) in [
        (0, 0),
        (0, dma::PAGES + 1),
        (dma::PAGES, 1),
        (usize::MAX, 1),
        (1, usize::MAX),
    ] {
        assert_eq!(
            plan(BASE, first, pages, u64::MAX, 1, [1; 2]),
            Err(Error::Invalid)
        );
    }
    let first = dma::PAGES - 25;
    let l = plan(BASE, first, 25, 1 << 32, 32, [256; 2]).unwrap();
    assert_eq!(
        l.queues[0].descriptors.address,
        BASE + (first * PAGE_BYTES) as u64
    );
    let highest_base = (1u64 << 32) - (dma::PAGES * PAGE_BYTES) as u64;
    assert!(plan(highest_base, first, 25, 1 << 32, 32, [32; 2]).is_ok());
    assert_eq!(
        plan(
            highest_base + PAGE_BYTES as u64,
            0,
            25,
            u64::MAX,
            32,
            [32; 2]
        ),
        Err(Error::Invalid)
    );
    assert!(plan(BASE, dma::PAGES - 1, 1, 1 << 32, 1, [1; 2]).is_ok());
}

#[test]
fn address_limit_covers_whole_pages_not_just_payload() {
    let end = BASE + 25 * PAGE_BYTES as u64;
    assert!(plan(BASE, 0, 25, end, 32, [32; 2]).is_ok());
    for limit in [0, BASE, end - 1] {
        assert_eq!(plan(BASE, 0, 25, limit, 32, [32; 2]), Err(Error::Invalid));
    }
    assert_eq!(plan(BASE, 0, 26, end, 32, [32; 2]), Err(Error::Invalid));
}
