//! Typed wire construction, xHCI 1.2b sections 6.4.1.2 and 6.4.3.
//! No DMA allocation/publication or context-content validation. All cycle bits
//! start clear; ProducerRing assigns them. Interrupter target and stream ID are 0.
use super::{
    Error,
    ring::{DequeueTarget, Trb},
};

/// Validate a USB endpoint address and return its xHCI DCI. EP0 is DCI 1;
/// interrupt-IN endpoints 1..15 are DCI 3,5,..31. OUT is deliberately unsupported.
pub fn interrupt_dci(address: u8) -> Result<u8, Error> {
    if address & 0xf0 != 0x80 || address & 15 == 0 {
        return Err(Error::Invalid);
    }
    Ok((address & 15) * 2 + 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextSize {
    Bytes32,
    Bytes64,
}

/// Full input context (control + slot + 31 endpoint contexts) in one 4 KiB page.
/// Table 6-1 requires its initial Input Control Context to be 64-byte aligned;
/// the command pointer field's weaker 16-byte description does not suffice.
/// Address extent/alignment only: caller still owns memory and validates contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputContext(u64);
impl InputContext {
    pub fn new(address: u64, size: ContextSize) -> Result<Self, Error> {
        let bytes = 33
            * match size {
                ContextSize::Bytes32 => 32,
                ContextSize::Bytes64 => 64,
            };
        if address == 0
            || address & 63 != 0
            || address.checked_add(bytes).is_none()
            || (address & 4095) + bytes > 4096
        {
            return Err(Error::Invalid);
        }
        Ok(Self(address))
    }
}

/// Supported single-TRB commands. Hardware slot/context state and configured
/// MaxSlots/Context Entries still must be checked by the controller owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    NoOp,
    EnableSlot {
        slot_type: u8,
    },
    DisableSlot {
        slot: u8,
    },
    AddressDevice {
        slot: u8,
        context: InputContext,
        block_set_address: bool,
    },
    ConfigureEndpoint {
        slot: u8,
        context: InputContext,
    },
    EvaluateContext {
        slot: u8,
        context: InputContext,
    },
    /// TSP=0, matching the lifecycle's full pipe reset (never soft retry).
    ResetEndpoint {
        slot: u8,
        dci: u8,
    },
    /// Suspend=0; this command is used for bounded cancellation.
    StopEndpoint {
        slot: u8,
        dci: u8,
    },
    SetDequeue {
        slot: u8,
        dci: u8,
        target: DequeueTarget,
    },
}

impl Command {
    pub fn trb(self) -> Result<Trb, Error> {
        let (kind, slot, dci, parameter, flags) = match self {
            Self::NoOp => {
                return Ok(Trb {
                    control: 23 << 10,
                    ..Trb::default()
                });
            }
            Self::EnableSlot { slot_type } => {
                if slot_type > 31 {
                    return Err(Error::Invalid);
                }
                return Ok(Trb {
                    control: (9 << 10) | (u32::from(slot_type) << 16),
                    ..Trb::default()
                });
            }
            Self::DisableSlot { slot } => (10, slot, 0, 0, 0),
            Self::AddressDevice {
                slot,
                context,
                block_set_address,
            } => (11, slot, 0, context.0, u32::from(block_set_address) << 9),
            Self::ConfigureEndpoint { slot, context } => (12, slot, 0, context.0, 0),
            Self::EvaluateContext { slot, context } => (13, slot, 0, context.0, 0),
            Self::ResetEndpoint { slot, dci } => (14, slot, dci, 0, 0),
            Self::StopEndpoint { slot, dci } => (15, slot, dci, 0, 0),
            Self::SetDequeue { slot, dci, target } => (
                16,
                slot,
                dci,
                target.address() | u64::from(target.cycle()),
                0,
            ),
        };
        if slot == 0 || (kind >= 14 && !(1..=31).contains(&dci)) {
            return Err(Error::Invalid);
        }
        Ok(Trb {
            parameter,
            status: 0,
            control: (kind << 10) | (u32::from(slot) << 24) | (u32::from(dci) << 16) | flags,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Out,
    In,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataBuffer {
    pub address: u64,
    pub length: u16,
    pub direction: Direction,
}

/// A whole control transfer, containing 2 or 3 separate single-TRB stage TDs.
/// No stage is chained into the next stage. Status is the sole IOC; IN Data uses
/// ISP so its residual can be saved until Status. This value does not track events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlTransfer {
    trbs: [Trb; 3],
    count: usize,
}

impl ControlTransfer {
    pub fn new(setup: Setup, data: Option<DataBuffer>) -> Result<Self, Error> {
        if setup.length > 4096 || setup.request_type & 0x60 == 0x60 {
            return Err(Error::Invalid);
        }
        // xHCI Address Device owns SET_ADDRESS; never put it on the transfer ring.
        if setup.request_type & 0x7f == 0 && setup.request == 5 {
            return Err(Error::Unsupported);
        }
        let input = setup.request_type & 0x80 != 0;
        let data_trb = match (setup.length, data) {
            (0, None) => None,
            (length, Some(buffer))
                if length != 0
                    && length == buffer.length
                    && (buffer.direction == Direction::In) == input =>
            {
                if buffer.address == 0 {
                    return Err(Error::Invalid);
                }
                // Data pointers are byte-aligned by the specification. The single
                // Data TRB policy rejects crossings instead of silently splitting.
                Trb::normal(buffer.address, u32::from(length))?;
                Some(Trb {
                    parameter: buffer.address,
                    status: u32::from(length),
                    control: (3 << 10) | (u32::from(input) << 16) | if input { 1 << 2 } else { 0 },
                })
            }
            _ => return Err(Error::Invalid),
        };
        let trt = if setup.length == 0 {
            0
        } else if input {
            3
        } else {
            2
        };
        let setup_trb = Trb {
            parameter: u64::from(setup.request_type)
                | (u64::from(setup.request) << 8)
                | (u64::from(setup.value) << 16)
                | (u64::from(setup.index) << 32)
                | (u64::from(setup.length) << 48),
            status: 8,
            control: (2 << 10) | (1 << 6) | (trt << 16),
        };
        let status = Trb {
            parameter: 0,
            status: 0,
            control: (4 << 10) | (1 << 5) | (u32::from(setup.length == 0 || !input) << 16),
        };
        Ok(match data_trb {
            Some(data) => Self {
                trbs: [setup_trb, data, status],
                count: 3,
            },
            None => Self {
                trbs: [setup_trb, status, Trb::default()],
                count: 2,
            },
        })
    }
    pub fn trbs(&self) -> &[Trb] {
        &self.trbs[..self.count]
    }
}

/// One interrupt-IN buffer, bounded by the validated endpoint's packet size.
/// Endpoint address comes from descriptors; OUT cannot enter this constructor.
pub fn interrupt_in(address: u8, packet_size: u16, buffer: DataBuffer) -> Result<Trb, Error> {
    interrupt_dci(address)?;
    if buffer.direction != Direction::In
        || buffer.address == 0
        || packet_size == 0
        || packet_size > 1024
        || buffer.length == 0
        || buffer.length > packet_size
    {
        return Err(Error::Invalid);
    }
    let mut trb = Trb::normal(buffer.address, u32::from(buffer.length))?;
    trb.control |= 1 << 2; // ISP; IOC from normal().
    Ok(trb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::{
        endpoint::{Action, Endpoint, Outcome, State},
        ring::{ProducerRing, RingKind},
    };

    fn setup(length: u16, input: bool) -> Setup {
        Setup {
            request_type: if input { 0x80 } else { 0 },
            request: 6,
            value: 0x0100,
            index: 0,
            length,
        }
    }
    fn buffer(length: u16, direction: Direction) -> DataBuffer {
        DataBuffer {
            address: 0x20000,
            length,
            direction,
        }
    }

    #[test]
    fn control_golden_wire_bytes() {
        let fields = Setup {
            request_type: 0x40,
            request: 0x12,
            value: 0x3456,
            index: 0x789a,
            length: 0,
        };
        assert_eq!(
            ControlTransfer::new(fields, None).unwrap().trbs()[0].encode(),
            [
                0x40, 0x12, 0x56, 0x34, 0x9a, 0x78, 0, 0, 8, 0, 0, 0, 0x40, 8, 0, 0
            ]
        );
        let input = ControlTransfer::new(setup(18, true), Some(buffer(18, Direction::In))).unwrap();
        assert_eq!(
            input.trbs()[0].encode(),
            [0x80, 6, 0, 1, 0, 0, 18, 0, 8, 0, 0, 0, 0x40, 8, 3, 0]
        );
        assert_eq!(
            input.trbs()[1].encode(),
            [0, 0, 2, 0, 0, 0, 0, 0, 18, 0, 0, 0, 4, 12, 1, 0]
        );
        assert_eq!(
            input.trbs()[2].encode(),
            [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x20, 16, 0, 0]
        );
        let output =
            ControlTransfer::new(setup(8, false), Some(buffer(8, Direction::Out))).unwrap();
        assert_eq!(
            output.trbs()[0].encode(),
            [0, 6, 0, 1, 0, 0, 8, 0, 8, 0, 0, 0, 0x40, 8, 2, 0]
        );
        assert_eq!(
            output.trbs()[1].encode(),
            [0, 0, 2, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 12, 0, 0]
        );
        assert_eq!(
            output.trbs()[2].encode(),
            [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x20, 16, 1, 0]
        );
        for input in [false, true] {
            let empty = ControlTransfer::new(setup(0, input), None).unwrap();
            assert_eq!(empty.trbs().len(), 2);
            assert_eq!(empty.trbs()[0].control, 0x840);
            assert_eq!(empty.trbs()[1].control, 0x11020);
        }
    }

    #[test]
    fn command_golden_wire_bytes() {
        let context = InputContext::new(0x12345000, ContextSize::Bytes64).unwrap();
        let cases = [
            (Command::NoOp, 0, [0, 0x5c, 0, 0]),
            (Command::EnableSlot { slot_type: 3 }, 0, [0, 0x24, 3, 0]),
            (Command::DisableSlot { slot: 7 }, 0, [0, 0x28, 0, 7]),
            (
                Command::AddressDevice {
                    slot: 7,
                    context,
                    block_set_address: false,
                },
                0x12345000,
                [0, 0x2c, 0, 7],
            ),
            (
                Command::AddressDevice {
                    slot: 7,
                    context,
                    block_set_address: true,
                },
                0x12345000,
                [0, 0x2e, 0, 7],
            ),
            (
                Command::ConfigureEndpoint { slot: 7, context },
                0x12345000,
                [0, 0x30, 0, 7],
            ),
            (
                Command::EvaluateContext { slot: 7, context },
                0x12345000,
                [0, 0x34, 0, 7],
            ),
            (
                Command::ResetEndpoint { slot: 7, dci: 3 },
                0,
                [0, 0x38, 3, 7],
            ),
            (
                Command::StopEndpoint { slot: 7, dci: 31 },
                0,
                [0, 0x3c, 31, 7],
            ),
        ];
        for (command, parameter, control) in cases {
            let wire = command.trb().unwrap().encode();
            assert_eq!(&wire[..8], &u64::to_le_bytes(parameter));
            assert_eq!(&wire[8..12], &[0; 4]);
            assert_eq!(&wire[12..], &control);
        }
    }

    #[test]
    fn input_context_requires_structure_alignment_and_one_page() {
        // xHCI 1.2b Table 6-1 aligns the Input Control Context at the base to 64,
        // even though command pointer field descriptions reserve only bits 3:0.
        for size in [ContextSize::Bytes32, ContextSize::Bytes64] {
            for offset in [1, 15, 16, 31, 32, 48, 63] {
                assert_eq!(
                    InputContext::new(0x10000 + offset, size),
                    Err(Error::Invalid)
                );
            }
            assert!(InputContext::new(0x10000 + 64, size).is_ok());
            assert_eq!(InputContext::new(0, size), Err(Error::Invalid));
            assert_eq!(InputContext::new(u64::MAX - 63, size), Err(Error::Invalid));
        }
        // 33 * 32 bytes leaves 32 bytes at the last 64-aligned legal position.
        assert!(InputContext::new(0x10bc0, ContextSize::Bytes32).is_ok());
        assert_eq!(
            InputContext::new(0x10c00, ContextSize::Bytes32),
            Err(Error::Invalid)
        );
        // 33 * 64 bytes exactly reaches the page end at this position.
        assert!(InputContext::new(0x107c0, ContextSize::Bytes64).is_ok());
        assert_eq!(
            InputContext::new(0x10800, ContextSize::Bytes64),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn malformed_builds_and_full_ring_do_not_mutate_state() {
        let mut ring = ProducerRing::new(1, 0x10000, 16, RingKind::Transfer).unwrap();
        let ep = Endpoint::control(1, 1);
        // Maximum supported payload may start at a byte boundary if it fits the window.
        assert!(
            ControlTransfer::new(
                setup(4096, true),
                Some(DataBuffer {
                    address: 0x20001,
                    ..buffer(4096, Direction::In)
                })
            )
            .is_ok()
        );
        for (setup, data) in [
            (setup(8, true), None),
            (setup(0, true), Some(buffer(0, Direction::In))),
            (setup(8, true), Some(buffer(7, Direction::In))),
            (setup(8, true), Some(buffer(8, Direction::Out))),
            (setup(4097, true), Some(buffer(4097, Direction::In))),
            (
                setup(8, true),
                Some(DataBuffer {
                    address: 0xffff,
                    ..buffer(8, Direction::In)
                }),
            ),
            (
                setup(8, true),
                Some(DataBuffer {
                    address: u64::MAX - 3,
                    ..buffer(8, Direction::In)
                }),
            ),
            (
                Setup {
                    request: 5,
                    ..setup(0, false)
                },
                None,
            ),
            (
                Setup {
                    request_type: 0x60,
                    ..setup(0, false)
                },
                None,
            ),
        ] {
            assert!(ControlTransfer::new(setup, data).is_err());
            assert_eq!(ring.used(), 0);
            assert_eq!(ep.state(), State::Idle);
        }
        let context = InputContext::new(0x20000, ContextSize::Bytes32).unwrap();
        for address in [0, 1, 0x20ff0, u64::MAX - 15] {
            assert!(InputContext::new(address, ContextSize::Bytes32).is_err());
            assert!(InputContext::new(address, ContextSize::Bytes64).is_err());
        }
        assert!(Command::EnableSlot { slot_type: 32 }.trb().is_err());
        assert!(
            Command::AddressDevice {
                slot: 0,
                context,
                block_set_address: false
            }
            .trb()
            .is_err()
        );
        assert!(
            Command::ConfigureEndpoint { slot: 0, context }
                .trb()
                .is_err()
        );
        assert!(Command::EvaluateContext { slot: 0, context }.trb().is_err());
        for (slot, dci) in [(0, 1), (1, 0), (1, 32), (1, 255)] {
            assert!(Command::ResetEndpoint { slot, dci }.trb().is_err());
            assert!(Command::StopEndpoint { slot, dci }.trb().is_err());
        }
        let noop = Trb {
            control: 8 << 10,
            ..Trb::default()
        };
        ring.push(&[noop; 13]).unwrap();
        let before = ring.entries().to_vec();
        let control = ControlTransfer::new(setup(0, false), None).unwrap();
        assert_eq!(ring.push(control.trbs()), Err(Error::Full));
        assert_eq!(ring.entries(), before);
        assert_eq!(ring.used(), 13);
        assert_eq!(ep.state(), State::Idle);
    }

    #[test]
    fn dequeue_across_link_couples_to_cancel_recovery() {
        let mut ring = ProducerRing::new(1, 0x10000, 16, RingKind::Transfer).unwrap();
        let mut commands = ProducerRing::new(2, 0x30000, 16, RingKind::Command).unwrap();
        let noop = Trb {
            control: 8 << 10,
            ..Trb::default()
        };
        let prefix = ring.push(&[noop; 13]).unwrap();
        ring.retire(prefix, ring.completion_pointer(prefix).unwrap())
            .unwrap();
        let transfer = ControlTransfer::new(setup(0, false), None).unwrap();
        let ticket = ring.push(transfer.trbs()).unwrap(); // Setup 13, Status 14, Link 15.
        let mut ep = Endpoint::control(1, 1);
        let id = ep.submit(0, Some(1000), 0).unwrap();
        assert_eq!(ep.cancel(id, 1).unwrap().outcome, Outcome::Cancelled);
        let target = ring.dequeue_after(ticket).unwrap();
        assert_eq!(target.address(), 0x10000);
        assert!(!target.cycle());
        assert_eq!(ring.used(), 2); // accessor grants no retirement.
        let stop = Command::StopEndpoint { slot: 1, dci: 1 }.trb().unwrap();
        let command = commands.push(&[stop]).unwrap();
        commands
            .retire(command, commands.completion_pointer(command).unwrap())
            .unwrap();
        ep.acknowledge(Action::StopEndpoint, true, 2).unwrap();
        let set = Command::SetDequeue {
            slot: 1,
            dci: 1,
            target,
        }
        .trb()
        .unwrap();
        assert_eq!(
            set.encode(),
            [0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x40, 1, 1]
        );
        let command = commands.push(&[set]).unwrap();
        commands
            .retire(command, commands.completion_pointer(command).unwrap())
            .unwrap();
        ep.acknowledge(Action::SetDequeue, true, 3).unwrap();
        assert_eq!(ep.state(), State::Recovering(Action::DrainEvents));
        ring.retire(ticket, ring.completion_pointer(ticket).unwrap())
            .unwrap();
        assert_eq!(ring.dequeue_after(ticket), Err(Error::Stale));
        ep.acknowledge(Action::DrainEvents, true, 4).unwrap();
        assert_eq!(ep.state(), State::Idle);
        assert_eq!(ring.used(), 0);
    }

    #[test]
    fn dequeue_rejects_foreign_out_of_order_and_command_tickets() {
        let mut a = ProducerRing::new(1, 0x10000, 16, RingKind::Transfer).unwrap();
        let mut b = ProducerRing::new(2, 0x20000, 16, RingKind::Transfer).unwrap();
        let trb = Trb::normal(0x40000, 8).unwrap();
        let first = a.push(&[trb]).unwrap();
        let second = a.push(&[trb]).unwrap();
        b.push(&[trb]).unwrap();
        assert_eq!(b.dequeue_after(first), Err(Error::Stale));
        assert_eq!(a.dequeue_after(second), Err(Error::Stale));
        let target = a.dequeue_after(first).unwrap();
        for (slot, dci) in [(0, 1), (1, 0), (1, 32)] {
            assert!(Command::SetDequeue { slot, dci, target }.trb().is_err());
        }
        assert_eq!((target.address(), target.cycle()), (0x10010, true));
        let wire = Command::SetDequeue {
            slot: 2,
            dci: 3,
            target,
        }
        .trb()
        .unwrap()
        .encode();
        assert_eq!(wire, [0x11, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x40, 3, 2]);
        let mut commands = ProducerRing::new(3, 0x30000, 16, RingKind::Command).unwrap();
        let t = commands.push(&[Command::NoOp.trb().unwrap()]).unwrap();
        assert_eq!(commands.dequeue_after(t), Err(Error::Invalid));
    }

    #[test]
    fn interrupt_direction_is_enforced_at_both_boundaries() {
        for address in 0..=255 {
            let valid = (0x81..=0x8f).contains(&address);
            assert_eq!(Endpoint::interrupt_in(1, 1, address).is_ok(), valid);
            assert_eq!(
                interrupt_in(address, 8, buffer(8, Direction::In)).is_ok(),
                valid
            );
        }
        assert!(interrupt_in(0x81, 8, buffer(8, Direction::Out)).is_err());
        assert!(interrupt_in(0x81, 8, buffer(9, Direction::In)).is_err());
        let mut ep = Endpoint::interrupt_in(1, 1, 0x81).unwrap();
        let id = ep.submit(8, None, 0).unwrap();
        assert_eq!(ep.service(5000, true), None);
        assert_eq!(
            ep.complete(id, 1, 0, 5001).unwrap().outcome,
            Outcome::Success(8)
        );
        assert_eq!(interrupt_dci(0x81), Ok(3));
        assert_eq!(interrupt_dci(0x8f), Ok(31));
    }
}
