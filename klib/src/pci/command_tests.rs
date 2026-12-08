use super::*;

const ID: u32 = 0x2922_8086;
const STATUS: u32 = 0xf900_0000;
const UNRELATED: u16 = 0xa9f8;

struct Function {
    id: u32,
    word: u32,
    writable: u16,
    log: Vec<ConfigOp>,
    failures: Vec<usize>,
    after_effect: bool,
    change_id: Option<(usize, u32)>,
    unreadable_command: bool,
    dma_in_flight: bool,
}

impl Function {
    fn new(command: u16) -> Self {
        Self {
            id: ID,
            word: STATUS | u32::from(command),
            writable: u16::MAX,
            log: Vec::new(),
            failures: Vec::new(),
            after_effect: false,
            change_id: None,
            unreadable_command: false,
            dma_in_flight: true,
        }
    }

    fn access(&mut self, op: ConfigOp) -> Result<u32, Error> {
        let index = self.log.len();
        self.log.push(op);
        if let Some((at, id)) = self.change_id
            && at == index
        {
            self.id = id;
        }
        let fail = self.failures.contains(&index);
        if fail && !self.after_effect {
            return Err(Error::Access);
        }
        let result = match op {
            ConfigOp::Read(0) => self.id,
            ConfigOp::Read(4) => {
                if self.unreadable_command {
                    u32::MAX
                } else {
                    self.word
                }
            }
            ConfigOp::Command(value) => {
                // A Command request carries exactly u16; no W1C Status payload.
                let next = (self.word as u16 & !self.writable) | (value & self.writable);
                self.word = self.word & 0xffff_0000 | u32::from(next);
                0
            }
            _ => panic!("not a Command-only request: {op:?}"),
        };
        if fail { Err(Error::Access) } else { Ok(result) }
    }

    fn set(&mut self, mode: CommandMode, offline: &mut bool) -> Result<u16, CommandFailure> {
        set_command(mode, offline, ID, |op| self.access(op))
    }
}

#[test]
fn command_modes_preserve_other_bits_and_status() {
    let mut f = Function::new(UNRELATED | 7);
    let mut offline = false;
    for (mode, bits) in [
        (CommandMode::Memory, 0x402),
        (CommandMode::Active, 0x406),
        (CommandMode::Disabled, 0x400),
    ] {
        let expected = UNRELATED | bits;
        assert_eq!(f.set(mode, &mut offline), Ok(expected));
        assert_eq!(f.word, STATUS | u32::from(expected));
        assert!(!offline);
        assert!(
            f.dma_in_flight,
            "register disable must not invent a DMA-drained fact"
        );
    }
    assert_eq!(f.log.len(), 27);
    assert_eq!(
        &f.log[3..6],
        &[
            ConfigOp::Read(0),
            ConfigOp::Command(UNRELATED | 0x402),
            ConfigOp::Read(0)
        ]
    );
    assert_eq!(
        f.log
            .iter()
            .filter(|op| matches!(op, ConfigOp::Command(_)))
            .count(),
        3
    );
    // Even unusual/reserved input bits must be preserved, not reconstructed.
    for command in 0..=u16::MAX {
        let mut f = Function::new(command);
        let wanted = command & !0x407 | 0x406;
        assert_eq!(f.set(CommandMode::Active, &mut false), Ok(wanted));
        assert_eq!(f.word >> 16, STATUS >> 16);
    }
}

#[test]
fn every_primary_access_failure_contained_without_reenable() {
    for mode in [
        CommandMode::Memory,
        CommandMode::Active,
        CommandMode::Disabled,
    ] {
        for after_effect in [false, true] {
            for failure in 0..9 {
                let mut f = Function::new(UNRELATED | 7);
                f.failures.push(failure);
                f.after_effect = after_effect;
                let mut offline = false;
                let err = f.set(mode, &mut offline).unwrap_err();
                assert_eq!(err.cause, Error::Access);
                assert_eq!(err.containment, Some(Ok(UNRELATED | 0x400)));
                assert!(offline);
                assert!(f.log.len() <= 18);
                assert_eq!(f.word, STATUS | u32::from(UNRELATED | 0x400));
                assert!(f.dma_in_flight);
                let commands: Vec<_> = f
                    .log
                    .iter()
                    .filter_map(|op| match op {
                        ConfigOp::Command(c) => Some(*c),
                        _ => None,
                    })
                    .collect();
                assert!(commands.len() <= 2);
                assert_eq!(commands.last(), Some(&(UNRELATED | 0x400)));
                let count = f.log.len();
                assert_eq!(
                    f.set(CommandMode::Active, &mut offline),
                    Err(CommandFailure {
                        cause: Error::Offline,
                        containment: None
                    })
                );
                assert_eq!(f.log.len(), count, "offline activation must do no I/O");
                assert_eq!(
                    f.set(CommandMode::Memory, &mut offline).unwrap_err().cause,
                    Error::Offline
                );
            }
        }
    }
}

#[test]
fn every_cleanup_failure_is_explicit_and_bounded() {
    // Primary Command write is request 4. Cleanup begins at request 5 when
    // that write reports failure, whether or not it reached the function.
    for after_effect in [false, true] {
        for second_failure in 5..14 {
            let mut f = Function::new(UNRELATED | 7);
            f.failures = alloc::vec![4, second_failure];
            f.after_effect = after_effect;
            let mut offline = false;
            let err = f.set(CommandMode::Active, &mut offline).unwrap_err();
            assert_eq!(
                err,
                CommandFailure {
                    cause: Error::Access,
                    containment: Some(Err(Error::Access))
                }
            );
            assert!(offline);
            assert!(f.log.len() <= 18);
            assert_eq!(f.word >> 16, STATUS >> 16);
            assert!(f.dma_in_flight);
            let commands: Vec<_> = f
                .log
                .iter()
                .filter_map(|op| match op {
                    ConfigOp::Command(c) => Some(*c),
                    _ => None,
                })
                .collect();
            assert_eq!(commands[0], UNRELATED | 0x406);
            assert!(commands[1..].iter().all(|c| *c == UNRELATED | 0x400));
        }
    }
}

#[test]
fn unsupported_required_bits_and_stuck_disable_are_errors() {
    for (mode, stuck, initial) in [
        (CommandMode::Memory, 2, 0),
        (CommandMode::Active, 4, 0),
        (CommandMode::Active, 0x400, 0),
        (CommandMode::Disabled, 1, 1),
        (CommandMode::Disabled, 2, 2),
        (CommandMode::Disabled, 4, 4),
        (CommandMode::Disabled, 0x400, 0),
    ] {
        let mut f = Function::new(UNRELATED | initial);
        f.writable &= !stuck;
        let mut offline = false;
        let err = f.set(mode, &mut offline).unwrap_err();
        assert!(matches!(err.cause, Error::CommandMismatch { .. }));
        assert!(offline);
        assert!(f.log.len() <= 18);
        assert_eq!(f.word as u16 & !0x407, UNRELATED);
        assert_eq!(f.word >> 16, STATUS >> 16);
        if stuck == 2 && initial == 0 || stuck == 4 && initial == 0 {
            assert_eq!(err.containment, Some(Ok(UNRELATED | 0x400)));
        } else {
            assert!(matches!(
                err.containment,
                Some(Err(Error::CommandMismatch { .. }))
            ));
        }
    }
}

#[test]
fn missing_replaced_invalid_and_offline_functions_cannot_be_activated() {
    for id in [u32::MAX, 0x1234_0001, 0x9999_8086] {
        let mut f = Function::new(UNRELATED);
        f.id = id;
        let mut offline = false;
        let err = f.set(CommandMode::Active, &mut offline).unwrap_err();
        assert_eq!(err.cause, Error::Access);
        assert_eq!(err.containment, Some(Err(Error::Access)));
        assert!(offline);
        assert!(!f.log.iter().any(|op| matches!(op, ConfigOp::Command(_))));
    }
    for identity in [0x1234_0000, 0x1234_0001, u32::MAX] {
        let mut f = Function::new(UNRELATED);
        assert!(set_command(CommandMode::Active, &mut false, identity, |op| f.access(op)).is_err());
        assert!(f.log.is_empty());
    }
    for at in [2, 3, 5, 8] {
        let mut f = Function::new(UNRELATED);
        f.change_id = Some((at, 0x9999_8086));
        let mut offline = false;
        let err = f.set(CommandMode::Active, &mut offline).unwrap_err();
        assert_eq!(err.cause, Error::Access);
        assert_eq!(err.containment, Some(Err(Error::Access)));
        assert!(offline);
        assert!(f.log.len() <= 18);
        assert_eq!(
            f.log
                .iter()
                .filter(|op| matches!(op, ConfigOp::Command(_)))
                .count(),
            usize::from(at >= 5)
        );
    }
    let mut f = Function::new(UNRELATED);
    f.unreadable_command = true;
    assert!(f.set(CommandMode::Active, &mut false).is_err());
    assert!(!f.log.iter().any(|op| matches!(op, ConfigOp::Command(_))));
    let mut f = Function::new(UNRELATED | 7);
    let mut offline = true;
    assert_eq!(
        f.set(CommandMode::Disabled, &mut offline),
        Ok(UNRELATED | 0x400)
    );
    assert!(
        offline,
        "successful offline disable cannot restore activation authority"
    );
    assert!(f.dma_in_flight);
}

#[test]
fn shared_presence_guard_covers_bar_requests_too() {
    for op in [
        ConfigOp::Read(0x10),
        ConfigOp::Write(0x10, 0x8000),
        ConfigOp::Command(0x400),
    ] {
        for wrong_at in [None, Some(0), Some(2)] {
            let mut log = Vec::new();
            let result = checked_access(ID, op, |request| {
                let index = log.len();
                log.push(request);
                Ok(if request == ConfigOp::Read(0) {
                    if wrong_at == Some(index) {
                        0x9999_8086
                    } else {
                        ID
                    }
                } else {
                    42
                })
            });
            assert_eq!(
                result,
                if wrong_at.is_some() {
                    Err(Error::Access)
                } else {
                    Ok(42)
                }
            );
            if wrong_at == Some(0) {
                assert_eq!(log, [ConfigOp::Read(0)]);
            } else {
                assert_eq!(log, [ConfigOp::Read(0), op, ConfigOp::Read(0)]);
            }
        }
    }
}
