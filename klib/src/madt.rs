//! Bounded processor identities from a complete MADT, independent of hardware.
//! ACPI 6.6 sections 5.2.12.2 and 5.2.12.12 define the wire records. This does not
//! replace `acpi::madt` or start CPUs. See docs/P6-MADT-Topology.md for the contract.
use crate::acpi;

/// Includes the BSP and online-capable entries, matching TempleOS's CPU budget
/// (`Kernel/KernelA.HH`, `MP_PROCESSORS_NUM`). Overflow fails the whole parse.
pub const MAX_PROCESSORS: usize = crate::hc::MP_PROCESSORS_NUM as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    LocalApic,
    X2Apic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Enabled,
    /// Needs a runtime enabling mechanism; never an initial AP startup candidate.
    OnlineCapable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Processor {
    pub kind: Kind,
    /// Full numeric hardware ID, in one namespace across both record kinds.
    pub apic_id: u32,
    /// ACPI namespace identity; this is not a hardware destination or CPU index.
    pub uid: u32,
    pub state: State,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Topology {
    processors: [Processor; MAX_PROCESSORS],
    len: usize,
    bsp: usize,
}

impl Topology {
    /// Enabled and online-capable processors, in firmware order. Disabled records
    /// are ignored, as ACPI requires; no synthetic BSP is inserted.
    pub fn processors(&self) -> &[Processor] {
        &self.processors[..self.len]
    }

    pub fn bsp(&self) -> &Processor {
        &self.processors[self.bsp]
    }

    /// Enabled processors other than the BSP, in firmware order. Enumeration is
    /// not evidence that these CPUs have started or that their APIC mode works.
    pub fn aps(&self) -> impl Iterator<Item = &Processor> {
        self.processors()
            .iter()
            .filter(|p| p.state == State::Enabled && p.apic_id != self.bsp().apic_id)
    }
}

fn u32_at(t: &[u8], at: usize) -> Result<u32, &'static str> {
    let bytes = t
        .get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .ok_or("MADT processor record is too short")?;
    Ok(u32::from_le_bytes(bytes))
}

/// Parse exactly one complete table (including its ACPI header and checksum).
/// `bsp_apic_id` must be the full hardware ID observed on the executing CPU, not
/// an ACPI UID, an array index, or an assumed zero. No MMIO/MSR access occurs here.
///
/// Types 0/9 must have exactly 8/16 bytes. Other types are skipped after framing
/// validation; their payloads are the responsibility of `acpi::madt`/other owners.
/// Flags accept only disabled (0), enabled (1), or online-capable (2). Disabled
/// identities are ignored. Both active kinds share ID and UID uniqueness checks;
/// even identical aliases fail instead of silently merging firmware records.
pub fn topology(t: &[u8], bsp_apic_id: u32) -> Result<Topology, &'static str> {
    let len = acpi::table_len(t)?;
    if len != t.len() || len < acpi::HEADER + 8 {
        return Err("MADT length does not match a complete table");
    }
    if t.get(..4) != Some(b"APIC") {
        return Err("MADT has the wrong signature");
    }
    if !acpi::sum_ok(t) {
        return Err("MADT has a bad checksum");
    }

    let mut result = Topology {
        processors: [Processor {
            kind: Kind::LocalApic,
            apic_id: 0,
            uid: 0,
            state: State::Enabled,
        }; MAX_PROCESSORS],
        len: 0,
        bsp: 0,
    };
    let mut at = acpi::HEADER + 8;
    while at < len {
        let header = t.get(at..at + 2).ok_or("MADT record is cut off")?;
        let size = header[1] as usize;
        let r = t
            .get(at..at + size)
            .filter(|_| size >= 2)
            .ok_or("MADT record overruns the table")?;
        at += size;
        let (kind, apic_id, uid, flags) = match header[0] {
            0 => {
                if size != 8 {
                    return Err("MADT Local APIC record has the wrong length");
                }
                (Kind::LocalApic, r[3] as u32, r[2] as u32, u32_at(r, 4)?)
            }
            9 => {
                if size != 16 {
                    return Err("MADT x2APIC record has the wrong length");
                }
                (Kind::X2Apic, u32_at(r, 4)?, u32_at(r, 12)?, u32_at(r, 8)?)
            }
            _ => continue,
        };
        let state = match flags {
            0 => continue,
            1 => State::Enabled,
            2 => State::OnlineCapable,
            _ => return Err("MADT processor flags are reserved or contradictory"),
        };
        if kind == Kind::X2Apic && r[2..4] != [0, 0] {
            return Err("MADT x2APIC reserved field is nonzero");
        }
        // Never return a broadcast destination as an individual processor.
        if (kind == Kind::LocalApic && apic_id == 0xFF) || apic_id == u32::MAX {
            return Err("MADT processor has a broadcast APIC ID");
        }
        if result.processors().iter().any(|p| p.apic_id == apic_id) {
            return Err("MADT processor APIC ID is duplicated");
        }
        if result.processors().iter().any(|p| p.uid == uid) {
            return Err("MADT processor UID is duplicated");
        }
        if result.len == MAX_PROCESSORS {
            return Err("MADT processor capacity exceeded");
        }
        result.processors[result.len] = Processor {
            kind,
            apic_id,
            uid,
            state,
        };
        result.len += 1;
    }
    result.bsp = result
        .processors()
        .iter()
        .position(|p| p.apic_id == bsp_apic_id)
        .ok_or("MADT does not name the BSP")?;
    if result.bsp().state != State::Enabled {
        return Err("MADT BSP is not enabled");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    fn checksum(t: &mut [u8]) {
        t[9] = 0;
        t[9] = 0u8.wrapping_sub(t.iter().fold(0u8, |a, &b| a.wrapping_add(b)));
    }

    fn table(records: &[u8]) -> Vec<u8> {
        let mut t = vec![0; acpi::HEADER + 8];
        t[..4].copy_from_slice(b"APIC");
        t[8] = 5;
        t[36..40].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
        t.extend_from_slice(records);
        let len = t.len() as u32;
        t[4..8].copy_from_slice(&len.to_le_bytes());
        checksum(&mut t);
        t
    }

    fn local(uid: u8, id: u8, flags: u32) -> Vec<u8> {
        let mut r = vec![0, 8, uid, id];
        r.extend(flags.to_le_bytes());
        r
    }

    fn x2(uid: u32, id: u32, flags: u32) -> Vec<u8> {
        let mut r = vec![9, 16, 0, 0];
        r.extend(id.to_le_bytes());
        r.extend(flags.to_le_bytes());
        r.extend(uid.to_le_bytes());
        r
    }

    #[test]
    fn mixed_identities_order_bsp_and_candidates() {
        let t = table(
            &[
                local(7, 3, 1),
                x2(0x1234, 0x1_0000, 1),
                local(9, 42, 1), // BSP is neither first nor zero nor its UID.
                x2(0x4321, 255, 2),
                x2(0xFFFF, 254, 1), // Low x2APIC IDs are also representable.
                vec![0x7F, 3, 0],   // Unknown, but correctly framed.
            ]
            .concat(),
        );
        let m = topology(&t, 42).unwrap();
        assert_eq!(m.bsp().uid, 9);
        assert_eq!(m.processors().len(), 5);
        assert_eq!(m.processors()[1].kind, Kind::X2Apic);
        assert_eq!(m.processors()[1].uid, 0x1234);
        assert_eq!(m.processors()[3].state, State::OnlineCapable);
        assert_eq!(
            m.aps().map(|p| p.apic_id).collect::<Vec<_>>(),
            [3, 0x1_0000, 254]
        );
        assert_eq!(topology(&t, 0x1_0000).unwrap().bsp().apic_id, 0x1_0000);
        assert_eq!(topology(&t, 9), Err("MADT does not name the BSP"));
        assert_eq!(topology(&t, 255), Err("MADT BSP is not enabled"));
        let one = topology(&table(&local(99, 42, 1)), 42).unwrap();
        assert_eq!(one.aps().count(), 0);
    }

    #[test]
    fn flags_disabled_and_current_counter_compatibility() {
        for record in [local(1, 1, 0), x2(1, 1, 0)] {
            for flags in [0u32, 1, 2, 3, 4, 0x8000_0001, u32::MAX] {
                let mut r = record.clone();
                let offset = if r[0] == 0 { 4 } else { 8 };
                r[offset..offset + 4].copy_from_slice(&flags.to_le_bytes());
                let t = table(&[local(0, 0, 1), r].concat());
                let parsed = topology(&t, 0);
                if flags <= 2 {
                    let m = parsed.unwrap();
                    assert_eq!(m.processors().len(), 1 + usize::from(flags != 0));
                    assert_eq!(m.aps().count(), usize::from(flags == 1));
                    assert_eq!(acpi::madt(&t).unwrap().cpus, m.processors().len());
                } else {
                    assert_eq!(
                        parsed,
                        Err("MADT processor flags are reserved or contradictory")
                    );
                }
            }
        }
        // Unusable records' identities (including aliases/broadcasts) are ignored.
        let t = table(&[local(7, 42, 1), local(7, 42, 0), x2(7, u32::MAX, 0)].concat());
        assert_eq!(topology(&t, 42).unwrap().processors().len(), 1);
        assert!(topology(&table(&local(7, 42, 0)), 42).is_err());
        // Existing boot counting includes online-only and even flags=3; no change to it.
        let t = table(&[local(7, 42, 1), x2(8, 256, 2), local(9, 3, 3)].concat());
        assert_eq!(acpi::madt(&t).unwrap().cpus, 3);
        assert!(topology(&t, 42).is_err());
    }

    #[test]
    fn duplicate_identity_and_broadcast_rejection() {
        for (a, b) in [
            (local(1, 3, 1), local(1, 3, 1)),
            (local(1, 3, 1), local(2, 3, 2)),
            (x2(1, 300, 1), x2(2, 300, 1)),
            (local(1, 3, 1), x2(2, 3, 1)),
            (x2(1, 3, 1), local(2, 3, 1)),
        ] {
            assert_eq!(
                topology(&table(&[a, b].concat()), 3),
                Err("MADT processor APIC ID is duplicated")
            );
        }
        for (a, b) in [
            (local(1, 3, 1), local(1, 4, 1)),
            (local(1, 3, 1), x2(1, 300, 2)),
            (x2(1, 300, 1), local(1, 4, 1)),
            (x2(1, 300, 1), x2(1, 301, 2)),
        ] {
            assert_eq!(
                topology(&table(&[a, b].concat()), 3),
                Err("MADT processor UID is duplicated")
            );
        }
        for r in [local(1, 255, 1), x2(1, u32::MAX, 1)] {
            assert_eq!(
                topology(&table(&r), 0),
                Err("MADT processor has a broadcast APIC ID")
            );
        }
        for byte in [2, 3] {
            let mut r = x2(1, 300, 1);
            r[byte] = 1;
            assert_eq!(
                topology(&table(&r), 300),
                Err("MADT x2APIC reserved field is nonzero")
            );
        }
    }

    #[test]
    fn full_table_boundary_and_checksum() {
        let t = table(&[local(1, 42, 1), x2(2, 300, 1)].concat());
        for cut in 0..t.len() {
            assert!(topology(&t[..cut], 42).is_err(), "cut {cut}");
        }
        let mut bad = t.clone();
        bad.push(0);
        assert!(topology(&bad, 42).is_err());
        for len in [
            0u32,
            35,
            36,
            43,
            (t.len() - 1) as u32,
            (t.len() + 1) as u32,
            1 << 24,
            u32::MAX,
        ] {
            let mut bad = t.clone();
            bad[4..8].copy_from_slice(&len.to_le_bytes());
            checksum(&mut bad);
            assert!(topology(&bad, 42).is_err());
        }
        let mut bad = t.clone();
        bad[..4].copy_from_slice(b"HPET");
        checksum(&mut bad);
        assert_eq!(topology(&bad, 42), Err("MADT has the wrong signature"));
        bad = t.clone();
        bad[9] ^= 1;
        assert_eq!(topology(&bad, 42), Err("MADT has a bad checksum"));
        for len in 36..44 {
            let mut bad = t[..len].to_vec();
            bad[4..8].copy_from_slice(&(len as u32).to_le_bytes());
            checksum(&mut bad);
            assert!(topology(&bad, 42).is_err());
        }
        assert_eq!(topology(&table(&[]), 0), Err("MADT does not name the BSP"));
    }

    #[test]
    fn every_record_length_and_rechecksummed_truncation() {
        for r in [local(2, 2, 1), x2(2, 300, 1)] {
            for size in 0..=255u8 {
                let mut changed = r.clone();
                changed.resize(size as usize, 0);
                if changed.len() < 2 {
                    changed.resize(2, 0);
                }
                changed[1] = size;
                let t = table(&[local(1, 42, 1), changed].concat());
                assert_eq!(
                    topology(&t, 42).is_ok(),
                    size as usize == r.len(),
                    "type {} size {size}",
                    r[0]
                );
            }
            for cut in 1..r.len() {
                let t = table(&[local(1, 42, 1), r[..cut].to_vec()].concat());
                assert!(topology(&t, 42).is_err(), "type {} cut {cut}", r[0]);
            }
        }
        for r in [vec![0x7F], vec![0x7F, 0], vec![0x7F, 1], vec![0x7F, 3]] {
            assert!(topology(&table(&[local(1, 42, 1), r].concat()), 42).is_err());
        }
        // Even disabled records must be structurally complete.
        assert!(topology(&table(&[local(1, 42, 1), vec![0, 4, 0, 0]].concat()), 42).is_err());
    }

    #[test]
    fn capacity_is_explicit_and_counts_online_capable() {
        assert_eq!(MAX_PROCESSORS, 128);
        let mut records = Vec::new();
        for i in 0..MAX_PROCESSORS as u32 {
            records.extend(x2(i + 1000, i + 300, if i == 1 { 2 } else { 1 }));
        }
        let m = topology(&table(&records), 427).unwrap(); // Last slot is BSP.
        assert_eq!(m.processors().len(), MAX_PROCESSORS);
        assert_eq!(m.aps().count(), MAX_PROCESSORS - 2);
        for _ in 0..MAX_PROCESSORS + 1 {
            records.extend(local(0, 0, 0));
        }
        assert!(topology(&table(&records), 427).is_ok());
        records.extend(x2(9999, 9999, 2));
        assert_eq!(
            topology(&table(&records), 427),
            Err("MADT processor capacity exceeded")
        );
    }

    #[test]
    fn rechecksummed_byte_mutations_never_panic_or_break_output_invariants() {
        let original = table(&[local(1, 42, 1), x2(2, 300, 1), x2(3, 301, 2)].concat());
        for at in 0..original.len() {
            for value in 0..=255u8 {
                let mut t = original.clone();
                t[at] = value;
                checksum(&mut t);
                if let Ok(m) = topology(&t, 42) {
                    assert!(m.processors().len() <= MAX_PROCESSORS);
                    assert_eq!(m.bsp().apic_id, 42);
                    assert_eq!(m.bsp().state, State::Enabled);
                    assert!(
                        m.aps()
                            .all(|p| p.apic_id != 42 && p.state == State::Enabled)
                    );
                    for (i, p) in m.processors().iter().enumerate() {
                        assert!(
                            m.processors()[..i]
                                .iter()
                                .all(|q| q.apic_id != p.apic_id && q.uid != p.uid)
                        );
                    }
                }
            }
        }
    }
}
