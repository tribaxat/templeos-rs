use super::*;
use crate::virtio_net::{MAC, VERSION_1};

const BASE: u64 = 0x1234_0000_0000;

fn put16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

struct Fixture {
    config: [u8; 256],
    probe: [u32; 6],
    queues: [[u8; COMMON_SIZE]; 2],
    offered: u64,
}

impl Fixture {
    fn new() -> Self {
        let mut f = Self {
            config: [0; 256],
            probe: [0; 6],
            queues: [[0; COMMON_SIZE]; 2],
            offered: VERSION_1 | MAC,
        };
        put16(&mut f.config, 0, 0x1af4);
        put16(&mut f.config, 2, 0x1041);
        put16(&mut f.config, 6, 0x10);
        f.config[8] = 1;
        f.config[11] = 2;
        put32(&mut f.config, 0x20, 4); // Memory64 BAR 4, no prefetch.
        put32(&mut f.config, 0x24, (BASE >> 32) as u32);
        f.probe[4] = 0xffff_0004;
        f.probe[5] = u32::MAX;
        f.config[0x34] = 0x40;
        for (at, next, kind, offset, length) in [
            (0x40, 0x50, 1, 0, 56),
            (0x50, 0x64, 2, 0x1000, 0x1000),
            (0x64, 0x74, 3, 0x2000, 1),
            (0x74, 0, 4, 0x3000, 6),
        ] {
            f.config[at..at + 5].copy_from_slice(&[
                9,
                next,
                if kind == 2 { 20 } else { 16 },
                kind,
                4,
            ]);
            put32(&mut f.config, at + 8, offset);
            put32(&mut f.config, at + 12, length);
        }
        put32(&mut f.config, 0x60, 4);
        for (i, q) in f.queues.iter_mut().enumerate() {
            put16(q, 18, 2);
            put16(q, 22, i as u16);
            put16(q, 24, 256);
            put16(q, 30, i as u16);
        }
        f
    }

    fn admit(&self) -> Result<Admission, Error> {
        admit(
            &self.config,
            &self.probe,
            self.offered,
            [&self.queues[0], &self.queues[1]],
        )
    }
}

#[test]
fn golden_modern_resources_and_queue_bounds() {
    let mut f = Fixture::new();
    let a = f.admit().unwrap();
    assert_eq!(a.features, VERSION_1 | MAC);
    assert_eq!(
        a.common,
        Region {
            bar: 4,
            offset: 0,
            length: 56,
            address: BASE
        }
    );
    assert_eq!(
        (
            a.notify.address,
            a.notify.length,
            a.isr.address,
            a.device.length
        ),
        (BASE + 0x1000, 0x1000, BASE + 0x2000, 6)
    );
    assert_eq!(a.notify_multiplier, 4);
    assert_eq!(a.notifications, [BASE + 0x1000, BASE + 0x1004]);
    assert_eq!(a.queue_sizes, [256; 2]);
    for size in [1, 2, 128, 256, 512, 32768] {
        put16(&mut f.queues[0], 24, size);
        assert_eq!(f.admit().unwrap().queue_sizes[0], size.min(256));
    }
    f.offered = u64::MAX;
    assert_eq!(f.admit().unwrap().features, VERSION_1 | MAC);
    f.offered = VERSION_1;
    assert_eq!(f.admit().unwrap().features, VERSION_1);
    f.offered = MAC;
    assert_eq!(f.admit(), Err(Error::Unsupported));
}

#[test]
fn decoded_bars_admit_like_probe_words() {
    let mut f = Fixture::new();
    let original: [u32; 6] = core::array::from_fn(|i| dword(&f.config, 0x10 + i * 4));
    let bars = pci::decode_bars(Layout::Endpoint, &original, &f.probe).unwrap();
    let decoded =
        |f: &Fixture| admit_decoded(&f.config, &bars, f.offered, [&f.queues[0], &f.queues[1]]);
    assert_eq!(decoded(&f), f.admit());
    assert!(decoded(&f).is_ok());
    put16(&mut f.config, 2, 0x1000); // transitional ID: refused on this path too
    assert_eq!(decoded(&f), Err(Error::Unsupported));
    assert_eq!(
        admit_decoded(&[0; 64], &bars, VERSION_1, [&[0; 56]; 2]),
        Err(Error::Invalid)
    );
}

#[test]
fn copied_snapshot_and_identity_rejections() {
    let f = Fixture::new();
    for at in [0x40, 0x50, 0x64, 0x74] {
        let mut missing = Fixture::new();
        missing.offered = VERSION_1; // Even without F_MAC the config's MAC field exists.
        missing.config[at + 3] = 0xff;
        assert_eq!(missing.admit(), Err(Error::Unsupported));
    }
    for length in 0..256 {
        assert!(
            admit(
                &f.config[..length],
                &f.probe,
                f.offered,
                [&f.queues[0], &f.queues[1]]
            )
            .is_err()
        );
    }
    for length in 0..COMMON_SIZE {
        for i in 0..2 {
            let mut queues: [&[u8]; 2] = [&f.queues[0], &f.queues[1]];
            queues[i] = &f.queues[i][..length];
            assert!(admit(&f.config, &f.probe, f.offered, queues).is_err());
        }
    }
    for (offset, value) in [
        (0, 0xffff),
        (0, 1),
        (0, 0x8086),
        (2, 0x1000),
        (2, 0x1042),
        (6, 0),
    ] {
        let mut f = Fixture::new();
        put16(&mut f.config, offset, value);
        assert!(f.admit().is_err());
    }
    let mut f = Fixture::new();
    f.config[14] = 1;
    assert_eq!(f.admit(), Err(Error::Unsupported));
    f.config[14] = 0x80; // Multifunction endpoint is still supported.
    assert!(f.admit().is_ok());
    for revision in [0, 1, 255] {
        f.config[8] = revision;
        assert!(f.admit().is_ok()); // Revision/subsystem IDs are not driver selectors.
    }
    assert_eq!(
        admit(
            &f.config,
            &f.probe[..5],
            f.offered,
            [&f.queues[0], &f.queues[1]]
        ),
        Err(Error::Pci(pci::Error::Truncated))
    );
}

#[test]
fn bounded_links_loops_truncation_and_overlap() {
    for pointer in [4, 0x3c, 0x3f] {
        let mut f = Fixture::new();
        f.config[0x34] = pointer;
        assert_eq!(f.admit(), Err(Error::Invalid));
    }
    for (at, next) in [(0x40, 0x43), (0x74, 0x40), (0x64, 0x53), (0x74, 0x3f)] {
        let mut f = Fixture::new();
        f.config[at + 1] = next;
        assert_eq!(f.admit(), Err(Error::Invalid));
    }
    for (at, length) in [
        (0x40, 0),
        (0x40, 3),
        (0x40, 4),
        (0x40, 15),
        (0x40, 17),
        (0x50, 19),
        (0x74, 255),
    ] {
        let mut f = Fixture::new();
        f.config[at + 2] = length;
        assert_eq!(f.admit(), Err(Error::Invalid));
    }
    // Traversal can visit all 48 generic nodes, and terminates without resources.
    let mut f = Fixture::new();
    f.config[0x40..].fill(0);
    for at in (0x40..=0xfc).step_by(4) {
        f.config[at] = 0x11;
        f.config[at + 1] = if at == 0xfc { 0 } else { (at + 4) as u8 };
    }
    assert_eq!(f.admit(), Err(Error::Unsupported));
    f.config[0xfd] = 0x40;
    assert_eq!(f.admit(), Err(Error::Invalid));
    let mut f = Fixture::new();
    let device: [u8; 16] = f.config[0x74..0x84].try_into().unwrap();
    f.config[0xf0..].copy_from_slice(&device); // Last possible 16-byte capability.
    f.config[0x65] = 0xf0;
    assert!(f.admit().is_ok());
}

#[test]
fn capability_pointer_reserved_low_bits_are_ignored() {
    for bits in 0..4 {
        let mut f = Fixture::new();
        f.config[0x34] |= bits;
        for at in [0x40, 0x50, 0x64, 0x74] {
            f.config[at + 1] |= bits; // Includes a masked null at the end.
        }
        assert!(f.admit().is_ok());
        f.config[0x34] = bits;
        assert_eq!(f.admit(), Err(Error::Unsupported));
    }
}

#[test]
fn first_supported_instance_and_ignored_types() {
    for (kind, bar, length) in [
        (0, 255, 4),
        (255, 255, 4),
        (8, 255, 4),
        (9, 255, 4),
        (5, 255, 4),
        (1, 6, 5),
        (1, 255, 5),
    ] {
        let mut f = Fixture::new();
        f.config[0x34] = 0x90;
        f.config[0x90..0x95].copy_from_slice(&[9, 0x40, length, kind, bar]);
        assert!(f.admit().is_ok());
    }
    // An unsupported I/O notification interface precedes the usable MMIO one.
    let mut f = Fixture::new();
    put32(&mut f.config, 0x10, 0xc001);
    f.probe[0] = 0xffff_ff01;
    let notify: [u8; 20] = f.config[0x50..0x64].try_into().unwrap();
    f.config[0x90..0xa4].copy_from_slice(&notify);
    f.config[0x34] = 0x90;
    f.config[0x91] = 0x40;
    f.config[0x94] = 0;
    assert_eq!(f.admit().unwrap().notify.bar, 4);
    f.config[0x94] = 4;
    put32(&mut f.config, 0x98, 0x4000);
    assert_eq!(f.admit().unwrap().notify.address, BASE + 0x4000);
    // Reserved BAR selectors, absent slots and 64-bit upper slots cannot supply resources.
    for bar in [0, 3, 5, 6, 255] {
        let mut f = Fixture::new();
        f.config[0x44] = bar;
        assert_eq!(f.admit(), Err(Error::Unsupported));
    }
    // Longer cap_len is accepted, including padding. Non-vendor caps are skipped.
    let mut f = Fixture::new();
    f.config[0x76] = 20;
    f.config[0x34] = 0x90;
    f.config[0x90..0x92].copy_from_slice(&[0x11, 0x40]);
    assert!(f.admit().is_ok());
}

#[test]
fn register_minimum_alignment_and_bar_extents() {
    for (at, length) in [(0x40, 55), (0x50, 1), (0x64, 0), (0x74, 5)] {
        let mut f = Fixture::new();
        put32(&mut f.config, at + 12, length);
        assert_eq!(f.admit(), Err(Error::Invalid));
    }
    for at in [0x40, 0x50, 0x74] {
        let mut f = Fixture::new();
        put32(&mut f.config, at + 8, 1);
        assert_eq!(f.admit(), Err(Error::Invalid));
    }
    for offset in [0xffcc, 0xffc8, u32::MAX - 3] {
        let mut f = Fixture::new();
        put32(&mut f.config, 0x48, offset);
        assert_eq!(f.admit().is_ok(), offset == 0xffc8); // Exact end, then one DWORD beyond.
    }
    let mut f = Fixture::new();
    put32(&mut f.config, 0x6c, 0xffff); // ISR's byte need not be aligned.
    assert!(f.admit().is_ok());
    put32(&mut f.config, 0x6c, 0x10000);
    assert_eq!(f.admit(), Err(Error::Invalid));
    put32(&mut f.config, 0x20, 0xffff_0004);
    put32(&mut f.config, 0x24, u32::MAX);
    assert_eq!(f.admit(), Err(Error::Pci(pci::Error::AddressOverflow)));
    // Same capabilities also work on an ordinary 32-bit memory BAR.
    let mut f = Fixture::new();
    put32(&mut f.config, 0x20, 0x8000_0000);
    put32(&mut f.config, 0x24, 0);
    f.probe[4] = 0xffff_0000;
    f.probe[5] = 0;
    assert_eq!(f.admit().unwrap().common.address, 0x8000_0000);
}

#[test]
fn notification_multiplier_zero_alignment_and_widened_arithmetic() {
    for multiplier in [1, 3, 6, u32::MAX] {
        let mut f = Fixture::new();
        put32(&mut f.config, 0x60, multiplier);
        assert_eq!(f.admit(), Err(Error::Invalid));
    }
    let mut f = Fixture::new();
    put32(&mut f.config, 0x60, 0);
    put16(&mut f.queues[1], 30, u16::MAX);
    assert_eq!(f.admit().unwrap().notifications, [BASE + 0x1000; 2]);
    let mut f = Fixture::new();
    put32(&mut f.config, 0x5c, 6); // Queue 1's 4+2 bytes exactly fit.
    assert!(f.admit().is_ok());
    put32(&mut f.config, 0x5c, 5);
    assert_eq!(f.admit(), Err(Error::Invalid));
    put32(&mut f.config, 0x5c, 8);
    f.offered |= NOTIFICATION_DATA;
    assert!(f.admit().is_ok());
    put32(&mut f.config, 0x60, 2);
    assert_eq!(f.admit(), Err(Error::Invalid));
    let mut f = Fixture::new();
    put32(&mut f.config, 0x58, 0x1002);
    assert!(f.admit().is_ok());
    f.offered |= NOTIFICATION_DATA;
    assert_eq!(f.admit(), Err(Error::Invalid));
    // 8 GiB BAR: cap.offset + cap.length can exceed u32 without wrapping.
    let mut f = Fixture::new();
    put32(&mut f.config, 0x24, 2);
    f.probe[4] = 4;
    f.probe[5] = 0xffff_fffe;
    put32(&mut f.config, 0x5c, u32::MAX);
    put32(&mut f.config, 0x60, 1 << 31);
    assert_eq!(f.admit().unwrap().notifications[1], 0x2_8000_1000);
    put16(&mut f.queues[1], 30, 2);
    assert_eq!(f.admit(), Err(Error::Invalid)); // Product is 2^32, not zero.
    put16(&mut f.queues[1], 30, u16::MAX);
    assert_eq!(f.admit(), Err(Error::Invalid));
}

#[test]
fn queue_resource_and_snapshot_consistency_checks() {
    for (offset, value) in [(18, 1), (22, 2), (24, 0), (24, 3), (24, 65535)] {
        let mut f = Fixture::new();
        put16(&mut f.queues[0], offset, value);
        assert_eq!(f.admit(), Err(Error::Invalid));
    }
    for (offset, value) in [(28, 1), (28, 2), (20, 4), (20, 64), (20, 128)] {
        let mut f = Fixture::new();
        put16(&mut f.queues[0], offset, value);
        assert_eq!(f.admit(), Err(Error::Busy));
    }
    for offset in [18, 20, 21] {
        let mut f = Fixture::new();
        f.queues[1][offset] = 3;
        assert_eq!(f.admit(), Err(Error::Stale));
    }
}

#[test]
fn deterministic_copied_data_mutations_remain_bounded() {
    let mut x = 0x1234_5678u32;
    for i in 0..4096 {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        let mut f = Fixture::new();
        let at = x as usize % 256;
        match i % 4 {
            0 => f.config[at] ^= (x >> 16) as u8,
            1 => f.probe[at % 6] ^= x,
            2 => f.queues[at % 2][at % COMMON_SIZE] ^= (x >> 16) as u8,
            _ => f.offered ^= u64::from(x) << 32,
        }
        if let Ok(a) = f.admit() {
            assert_eq!(a.features & !(VERSION_1 | MAC), 0);
            for size in a.queue_sizes {
                assert!(size.is_power_of_two() && size <= 256);
            }
            for address in a.notifications {
                assert!(address >= a.notify.address);
                assert!(
                    address.checked_add(2).unwrap()
                        <= a.notify.address.checked_add(a.notify.length).unwrap()
                );
            }
        }
    }
}

#[test]
fn runtime_candidate_uses_copied_maxima_and_measured_page_counts() {
    use crate::virtio_net::layout::runtime_candidate;

    // Expected footprint table is independent of the selection/layout calculation.
    let expected = [
        (1, 3158, 1),
        (2, 6268, 2),
        (4, 12472, 4),
        (8, 24864, 7),
        (16, 49696, 13),
        (32, 99360, 25),
    ];
    for rx in [1u16, 2, 4, 8, 16, 32, 64, 128, 256, 512, 32768] {
        for tx in [1u16, 2, 4, 8, 16, 32, 64, 128, 256, 512, 32768] {
            let mut f = Fixture::new();
            put16(&mut f.queues[0], 24, rx);
            put16(&mut f.queues[1], 24, tx);
            let admitted = f.admit().unwrap();
            let before = admitted;
            let candidate = runtime_candidate(1 << 20, 0, 25, 1 << 32, &admitted).unwrap();
            let selected = if rx < 32 || tx < 32 { rx.min(tx) } else { 32 };
            let (_, bytes, pages) = expected.iter().find(|&&(n, _, _)| n == selected).unwrap();
            assert_eq!(
                (candidate.queue_size, candidate.bytes, candidate.pages),
                (selected, *bytes, *pages)
            );
            assert!(candidate.pages <= 25);
            assert_eq!(admitted, before);
        }
    }
}

#[test]
fn runtime_candidate_rejects_bad_metadata_or_budget_without_fallback() {
    use crate::virtio_net::layout::runtime_candidate;

    for size in [0, 3, 31, 33, 65535] {
        let mut f = Fixture::new();
        put16(&mut f.queues[0], 24, size);
        assert!(f.admit().is_err()); // Split maxima are not rounded into valid ones.
    }
    let mut admitted = Fixture::new().admit().unwrap();
    for sizes in [[0, 256], [256, 0], [3, 256], [256, 512]] {
        admitted.queue_sizes = sizes; // Public metadata must be revalidated.
        assert_eq!(
            runtime_candidate(1 << 20, 0, 25, 1 << 32, &admitted),
            Err(Error::Invalid)
        );
    }
    admitted = Fixture::new().admit().unwrap();
    for features in [0, MAC, VERSION_1 | 1, VERSION_1 | (1 << 34)] {
        admitted.features = features;
        assert_eq!(
            runtime_candidate(1 << 20, 0, 25, 1 << 32, &admitted),
            Err(Error::Unsupported)
        );
    }
    admitted.features = VERSION_1; // MAC is optional, VERSION_1 is required.
    assert!(runtime_candidate(1 << 20, 0, 25, 1 << 32, &admitted).is_ok());
    for pages in [24, 26, 256, usize::MAX] {
        assert_eq!(
            runtime_candidate(1 << 20, 0, pages, 1 << 32, &admitted),
            Err(Error::Full)
        );
    }
    assert_eq!(
        runtime_candidate(1 << 20, 0, 0, 1 << 32, &admitted),
        Err(Error::Invalid)
    );
    assert_eq!(
        runtime_candidate(1 << 20, 232, 25, 1 << 32, &admitted),
        Err(Error::Invalid)
    );
    let end = (1 << 20) + 25 * 4096;
    assert!(runtime_candidate(1 << 20, 0, 25, end, &admitted).is_ok());
    assert_eq!(
        runtime_candidate(1 << 20, 0, 25, end - 1, &admitted),
        Err(Error::Invalid)
    );
    admitted.queue_sizes = [1, 16];
    assert_eq!(
        runtime_candidate(1 << 20, 255, 1, 1 << 32, &admitted)
            .unwrap()
            .pages,
        1
    );
}

#[test]
fn runtime_policy_preserves_256_entry_general_layout_queue_and_wire_format() {
    use crate::virtio_net::{Descriptor, Direction, MAX_QUEUE_SIZE, Queue, layout};

    let admitted = Fixture::new().admit().unwrap();
    assert_eq!(
        layout::runtime_candidate(1 << 20, 0, 25, 1 << 32, &admitted)
            .unwrap()
            .queue_size,
        32
    );
    let general = layout::plan(1 << 20, 0, 195, 1 << 32, 256, admitted.queue_sizes).unwrap();
    assert_eq!(
        (MAX_QUEUE_SIZE, general.queue_size, general.pages),
        (256, 256, 195)
    );
    let descriptor = Descriptor {
        address: 0x1234_5678_9000,
        length: 1526,
        flags: 2,
        next: 0,
    };
    let golden = [
        0, 0x90, 0x78, 0x56, 0x34, 0x12, 0, 0, 0xf6, 5, 0, 0, 2, 0, 0, 0,
    ];
    assert_eq!(descriptor.encode(), golden);
    assert_eq!(
        Descriptor::decode(&golden, Direction::Receive),
        Ok(descriptor)
    );
    let mut q = Queue::new(987, 256, Direction::Receive).unwrap();
    q.activate(admitted.features).unwrap();
    for i in 0..256 {
        q.post(Descriptor {
            address: descriptor.address + (i * 1526) as u64,
            ..descriptor
        })
        .unwrap();
    }
    assert_eq!(q.outstanding(), 256);
    assert_eq!(q.post(descriptor), Err(Error::Full));
}
