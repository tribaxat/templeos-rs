use super::*;

fn descriptor(direction: Direction) -> Descriptor {
    Descriptor {
        address: 0x1234_5678_9000,
        length: MAX_PACKET as u32,
        flags: if direction == Direction::Receive {
            2
        } else {
            0
        },
        next: 0,
    }
}

fn queue(direction: Direction, size: usize) -> Queue {
    let mut q = Queue::new(42, size, direction).unwrap();
    q.activate(VERSION_1 | MAC).unwrap();
    q
}

fn rx_packet(length: usize) -> Vec<u8> {
    let mut p = vec![0; HEADER_SIZE + length];
    p[10] = 1;
    p[HEADER_SIZE..].fill(0xa5);
    p
}

#[test]
fn feature_subset_and_activation() {
    assert_eq!(features(u64::MAX), Ok(VERSION_1 | MAC));
    assert_eq!(features(0), Err(Error::Unsupported));
    assert_eq!(features(MAC), Err(Error::Unsupported));
    let mut q = Queue::new(7, 256, Direction::Receive).unwrap();
    assert_eq!(q.state(), State::Offline);
    assert_eq!(q.post(descriptor(Direction::Receive)), Err(Error::Offline));
    for f in [0, MAC, VERSION_1 | 1, VERSION_1 | (1 << 34)] {
        assert_eq!(q.activate(f), Err(Error::Unsupported));
        assert_eq!(q.state(), State::Offline);
    }
    q.activate(VERSION_1).unwrap();
    assert_eq!(q.activate(VERSION_1), Err(Error::Busy));
}

#[test]
fn packet_bounds_padding_and_header() {
    for length in [0, 1, MIN_FRAME - 1, MAX_FRAME + 1] {
        assert_eq!(transmit(&vec![0; length]), Err(Error::Invalid));
        assert_eq!(receive(&rx_packet(length)), Err(Error::Invalid));
    }
    for length in [MIN_FRAME, 59, 60, MAX_FRAME] {
        let frame = vec![0x5a; length];
        let p = transmit(&frame).unwrap();
        assert_eq!(p.len(), HEADER_SIZE + length.max(60));
        assert_eq!(p[0..2], [0, 0]);
        assert_eq!(&p[2..4], &(length.max(60) as u16).to_le_bytes());
        assert!(p[4..HEADER_SIZE].iter().all(|&v| v == 0));
        assert_eq!(&p[HEADER_SIZE..HEADER_SIZE + length], &frame);
        assert!(p[HEADER_SIZE + length..].iter().all(|&v| v == 0));
        let rx = rx_packet(length);
        assert_eq!(receive(&rx), Ok(&rx[HEADER_SIZE..]));
    }
    for length in 0..HEADER_SIZE {
        assert_eq!(receive(&[0; HEADER_SIZE][..length]), Err(Error::Invalid));
    }
    let p = rx_packet(MIN_FRAME);
    for (offset, value) in [(0, 1), (0, 2), (1, 1), (1, 0x80), (10, 2), (11, 1)] {
        let mut bad = p.clone();
        bad[offset] = value;
        assert_eq!(receive(&bad), Err(Error::Unsupported));
    }
    let mut p = p;
    p[10] = 0; // QEMU 11.1 leaves num_buffers 0 without MRG_RXBUF.
    assert_eq!(receive(&p), Ok(&p[HEADER_SIZE..]));
    p[0] = 0xf8; // Virtio requires ignoring unknown flag bits.
    p[2..10].fill(0xff); // Unused hints/offsets cannot enable offloads.
    assert!(receive(&p).is_ok());
}

#[test]
fn descriptor_and_used_golden_bytes() {
    let d = Descriptor {
        length: 0x05f6,
        flags: 2,
        ..descriptor(Direction::Receive)
    };
    let bytes = [
        0, 0x90, 0x78, 0x56, 0x34, 0x12, 0, 0, 0xf6, 5, 0, 0, 2, 0, 0, 0,
    ];
    assert_eq!(d.encode(), bytes);
    assert_eq!(Descriptor::decode(&bytes, Direction::Receive), Ok(d));
    let used = Used {
        id: 0x0403_0201,
        length: 0x0807_0605,
    };
    assert_eq!(used.encode(), [1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(Used::decode(&used.encode()), Ok(used));
    for length in 0..20 {
        let bytes = [0; 20];
        if length != 16 {
            assert!(Descriptor::decode(&bytes[..length], Direction::Receive).is_err());
        }
        if length != 8 {
            assert!(Used::decode(&bytes[..length]).is_err());
        }
    }
}

#[test]
fn malformed_descriptor_is_rejected_without_reservation() {
    for direction in [Direction::Receive, Direction::Transmit] {
        let mut q = queue(direction, 2);
        let good = descriptor(direction);
        for flags in [1, 3, 4, 5, 6, 7, 0x8000] {
            assert!(q.post(Descriptor { flags, ..good }).is_err());
        }
        assert!(
            q.post(Descriptor {
                flags: good.flags ^ 2,
                ..good
            })
            .is_err()
        );
        assert!(q.post(Descriptor { next: 1, ..good }).is_err());
        for length in [
            0,
            1,
            (HEADER_SIZE + 59) as u32,
            MAX_PACKET as u32 + 1,
            u32::MAX,
        ] {
            assert!(q.post(Descriptor { length, ..good }).is_err());
        }
        assert!(
            q.post(Descriptor {
                address: u64::MAX - MAX_PACKET as u64 + 1,
                ..good
            })
            .is_err()
        );
        assert_eq!(q.outstanding(), 0);
        assert_eq!(q.state(), State::Ready);
        let p = q
            .post(Descriptor {
                address: u64::MAX - MAX_PACKET as u64,
                ..good
            })
            .unwrap();
        assert_eq!((p.head, p.avail_slot, p.avail_index), (0, 0, 1));
    }
    let mut q = queue(Direction::Receive, 1);
    assert!(
        q.post(Descriptor {
            length: MAX_PACKET as u32 - 1,
            ..descriptor(Direction::Receive)
        })
        .is_err()
    );
    let mut q = queue(Direction::Transmit, 1);
    assert!(
        q.post(Descriptor {
            length: (HEADER_SIZE + 60) as u32,
            ..descriptor(Direction::Transmit)
        })
        .is_ok()
    );
}

#[test]
fn bounded_queue_and_out_of_order_completion() {
    for size in [0, 3, 255, 257, usize::MAX] {
        assert!(Queue::new(0, size, Direction::Transmit).is_err());
    }
    for size in [1, 2, 128, 256] {
        let mut q = queue(Direction::Transmit, size);
        let epoch = q.epoch();
        for i in 0..size {
            assert_eq!(
                q.post(descriptor(Direction::Transmit)).unwrap(),
                Publication {
                    head: i as u16,
                    avail_slot: i as u16,
                    avail_index: i as u16 + 1,
                }
            );
        }
        assert_eq!(q.post(descriptor(Direction::Transmit)), Err(Error::Full));
        for i in (0..size).rev() {
            let e = Used {
                id: i as u32,
                length: 0,
            }
            .encode();
            let c = q.complete(epoch, size as u16, &e, &[]).unwrap().unwrap();
            assert_eq!(
                c,
                Completion {
                    head: i as u16,
                    frame: None
                }
            );
        }
        assert_eq!(q.outstanding(), 0);
        assert_eq!(q.used_slot(), 0);
        assert_eq!(q.complete(epoch, size as u16, &[], &[]), Ok(None));
        assert_eq!(
            q.post(descriptor(Direction::Transmit)).unwrap().avail_slot,
            0
        );
    }
}

#[test]
fn rx_uses_only_written_bytes() {
    let mut q = queue(Direction::Receive, 2);
    let epoch = q.epoch();
    q.post(descriptor(Direction::Receive)).unwrap();
    let mut p = rx_packet(MIN_FRAME);
    let length = p.len();
    p.resize(MAX_PACKET, 0xff);
    let e = Used {
        id: 0,
        length: length as u32,
    }
    .encode();
    assert_eq!(
        q.complete(epoch, 1, &e, &p).unwrap().unwrap().frame,
        Some(&p[HEADER_SIZE..length])
    );
    assert_eq!(q.outstanding(), 0);
}

#[test]
fn malformed_completions_fail_closed_until_reset() {
    let good = rx_packet(MAX_FRAME);
    for (index, id, length, buffer) in [
        (3, 0, MAX_PACKET as u32, good.as_slice()), // used-index jump
        (u16::MAX, 0, MAX_PACKET as u32, good.as_slice()),
        (1, 2, MAX_PACKET as u32, good.as_slice()), // index outside queue
        (1, u32::MAX, 0, good.as_slice()),
        (1, 1, MAX_PACKET as u32, good.as_slice()), // unposted head
        (1, 0, MAX_PACKET as u32 + 1, good.as_slice()),
        (1, 0, (HEADER_SIZE + MIN_FRAME - 1) as u32, good.as_slice()),
        (1, 0, MAX_PACKET as u32, &good[..MAX_PACKET - 1]),
    ] {
        let mut q = queue(Direction::Receive, 2);
        let epoch = q.epoch();
        q.post(descriptor(Direction::Receive)).unwrap();
        assert!(
            q.complete(epoch, index, &Used { id, length }.encode(), buffer)
                .is_err()
        );
        assert_eq!(
            (q.state(), q.outstanding(), q.used_slot()),
            (State::Failed, 1, 0)
        );
        assert_eq!(
            q.complete(
                epoch,
                1,
                &Used {
                    id: 0,
                    length: MAX_PACKET as u32
                }
                .encode(),
                &good
            ),
            Err(Error::Offline)
        );
        assert_eq!(q.post(descriptor(Direction::Receive)), Err(Error::Offline));
    }
    let mut q = queue(Direction::Transmit, 2);
    let epoch = q.epoch();
    q.post(descriptor(Direction::Transmit)).unwrap();
    q.post(descriptor(Direction::Transmit)).unwrap();
    let e = Used { id: 0, length: 0 }.encode();
    assert!(q.complete(epoch, 2, &e, &[]).is_ok());
    assert_eq!(q.complete(epoch, 2, &e, &[]), Err(Error::Invalid)); // duplicate
    assert_eq!(q.outstanding(), 1);
    for direction in [Direction::Receive, Direction::Transmit] {
        let mut q = queue(direction, 1);
        q.post(descriptor(direction)).unwrap();
        assert!(q.complete(q.epoch(), 1, &[0; 7], &good).is_err());
    }
    let mut q = queue(Direction::Transmit, 1);
    q.post(descriptor(Direction::Transmit)).unwrap();
    assert_eq!(
        q.complete(q.epoch(), 1, &Used { id: 0, length: 1 }.encode(), &[]),
        Err(Error::Invalid)
    );
    let mut q = queue(Direction::Receive, 1);
    q.post(descriptor(Direction::Receive)).unwrap();
    let mut bad = good;
    bad[0] = 1;
    assert_eq!(
        q.complete(
            q.epoch(),
            1,
            &Used {
                id: 0,
                length: MAX_PACKET as u32
            }
            .encode(),
            &bad
        ),
        Err(Error::Unsupported)
    );
    assert_eq!(q.outstanding(), 1);
}

#[test]
fn reset_requires_acknowledgement_and_rejects_old_host_work() {
    let mut q = queue(Direction::Transmit, 2);
    let epoch = q.epoch();
    q.post(descriptor(Direction::Transmit)).unwrap();
    assert_eq!(q.finish_reset(0), Err(Error::Busy));
    q.begin_reset();
    q.begin_reset();
    assert_eq!(q.activate(VERSION_1), Err(Error::Busy));
    assert_eq!(q.post(descriptor(Direction::Transmit)), Err(Error::Offline));
    assert_eq!(q.complete(epoch, 1, &[0; 8], &[]), Err(Error::Offline));
    for status in [1, 4, 64, 128, 255] {
        assert_eq!(q.finish_reset(status), Err(Error::Busy));
        assert_eq!((q.outstanding(), q.epoch()), (1, epoch));
    }
    q.finish_reset(0).unwrap();
    assert_eq!(
        (q.state(), q.outstanding(), q.used_slot()),
        (State::Offline, 0, 0)
    );
    q.activate(VERSION_1).unwrap();
    let p = q.post(descriptor(Direction::Transmit)).unwrap();
    assert_eq!((p.head, p.avail_slot, p.avail_index), (0, 0, 1));
    assert_eq!(q.complete(epoch, 1, &[0; 8], &[]), Err(Error::Stale));
    let mut other = Queue::new(43, 1, Direction::Transmit).unwrap();
    other.activate(VERSION_1).unwrap();
    other.begin_reset();
    other.finish_reset(0).unwrap(); // Same generation, different queue identity.
    assert_eq!(
        q.complete(other.epoch(), 1, &[0; 8], &[]),
        Err(Error::Stale)
    );
    assert_eq!(q.state(), State::Ready);
    assert!(q.complete(q.epoch(), 1, &[0; 8], &[]).is_ok());
    q.epoch.generation = u64::MAX;
    q.post(descriptor(Direction::Transmit)).unwrap();
    q.begin_reset();
    assert_eq!(q.finish_reset(0), Err(Error::Exhausted));
    assert_eq!((q.state(), q.outstanding()), (State::Resetting, 1));
}

#[test]
fn split_ring_indices_wrap_at_u16_boundary() {
    let mut q = queue(Direction::Transmit, 2);
    let epoch = q.epoch();
    for i in 0..=65537u32 {
        let p = q.post(descriptor(Direction::Transmit)).unwrap();
        assert_eq!(p.avail_index, i.wrapping_add(1) as u16);
        assert_eq!(p.avail_slot, (i % 2) as u16);
        assert_eq!(q.used_slot(), (i % 2) as usize);
        assert!(
            q.complete(
                epoch,
                p.avail_index,
                &Used {
                    id: p.head as u32,
                    length: 0
                }
                .encode(),
                &[]
            )
            .unwrap()
            .is_some()
        );
    }
}

#[test]
fn failed_rx_queue_recovers_after_acknowledged_reset() {
    let mut q = queue(Direction::Receive, 1);
    let old = q.epoch();
    q.post(descriptor(Direction::Receive)).unwrap();
    assert!(q.complete(old, 1, &[0; 8], &[]).is_err());
    q.begin_reset();
    q.finish_reset(0).unwrap();
    q.activate(VERSION_1).unwrap();
    q.post(descriptor(Direction::Receive)).unwrap();
    let p = rx_packet(MAX_FRAME);
    let e = Used {
        id: 0,
        length: p.len() as u32,
    }
    .encode();
    assert_eq!(q.complete(old, 1, &e, &p), Err(Error::Stale));
    assert_eq!(
        q.complete(q.epoch(), 1, &e, &p).unwrap().unwrap().frame,
        Some(&p[HEADER_SIZE..])
    );
    assert_eq!((q.state(), q.outstanding()), (State::Ready, 0));
}

#[test]
fn deterministic_mutations_never_panic_or_escape_bounds() {
    let base = descriptor(Direction::Receive).encode();
    let p = rx_packet(MAX_FRAME);
    let mut x = 0x1234_5678u32;
    for _ in 0..4096 {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        let mut bytes = base;
        bytes[x as usize % 16] ^= (x >> 16) as u8;
        for direction in [Direction::Receive, Direction::Transmit] {
            if let Ok(d) = Descriptor::decode(&bytes, direction) {
                assert_eq!(d.encode(), bytes);
                assert!(d.length as usize <= MAX_PACKET);
                assert!(d.address.checked_add(d.length as u64).is_some());
            }
        }
        let mut mutated = p.clone();
        mutated[x as usize % HEADER_SIZE] ^= (x >> 16) as u8;
        let length = x as usize % (MAX_PACKET + 1);
        if let Ok(frame) = receive(&mutated[..length]) {
            assert!((MIN_FRAME..=MAX_FRAME).contains(&frame.len()));
        }
        let mut q = queue(Direction::Receive, 2);
        q.post(descriptor(Direction::Receive)).unwrap();
        let element = Used {
            id: x.rotate_left(7),
            length: x.rotate_left(13),
        }
        .encode();
        let result = q.complete(
            q.epoch(),
            x as u16,
            &element[..x as usize % 9],
            &mutated[..length],
        );
        assert!(q.outstanding() <= 1);
        if result.is_err() {
            assert_eq!(
                (q.state(), q.outstanding(), q.used_slot()),
                (State::Failed, 1, 0)
            );
        }
    }
}
