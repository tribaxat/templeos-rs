//! Bounded processor identities from a complete MADT, independent of hardware.
//! ACPI 6.6 sections 5.2.12.2 and 5.2.12.12 define the wire records. This does not
//! replace `acpi::madt` or start CPUs. See docs/P6-MADT-Topology.md for the contract.
use crate::acpi;
use alloc::vec::Vec;

/// Enabled CPU budget, including the BSP (`Kernel/KernelA.HH`, `MP_PROCESSORS_NUM`).
/// Excess enabled CPUs are reported in `Topology::truncated`.
pub const MAX_PROCESSORS: usize = crate::hc::MP_PROCESSORS_NUM as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    LocalApic,
    X2Apic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Processor {
    pub kind: Kind,
    /// Full numeric hardware ID, in one namespace across both record kinds.
    pub apic_id: u32,
    /// ACPI namespace identity; this is not a hardware destination or CPU index.
    pub uid: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Topology {
    processors: [Processor; MAX_PROCESSORS],
    len: usize,
    bsp: usize,
    /// Online-only identities, counted separately without using enabled slots.
    pub online_capable: usize,
    /// Enabled CPUs omitted from the selected list due to the CPU budget.
    pub truncated: usize,
}

impl Topology {
    /// Selected enabled processors, in firmware order. The BSP is always retained
    /// with the first APs that fit; no synthetic BSP is inserted.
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
            .filter(|p| p.apic_id != self.bsp().apic_id)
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
/// Before MADT revision 5 only flags bit 0 is used; later revisions use bits 0/1
/// and reject their contradictory combination. Other flag bits are ignored.
/// Enabled and online-only identities share ID/UID uniqueness checks, including
/// entries beyond the selected CPU budget. Disabled identities are ignored.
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
    let flag_mask = if t[8] >= 5 { 3 } else { 1 };
    // Each active identity needs at least eight table bytes. This fallible scratch
    // allocation stays below 16 MiB and checks duplicates even outside selection.
    let mut identities = Vec::new();
    identities
        .try_reserve_exact((len - acpi::HEADER - 8) / 8)
        .map_err(|_| "MADT identity allocation failed")?;

    let mut result = Topology {
        processors: [Processor {
            kind: Kind::LocalApic,
            apic_id: 0,
            uid: 0,
        }; MAX_PROCESSORS],
        len: 0,
        bsp: 0,
        online_capable: 0,
        truncated: 0,
    };
    let mut at = acpi::HEADER + 8;
    let mut online_bsp = false;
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
        let enabled = match flags & flag_mask {
            0 => continue,
            1 => true,
            2 => false,
            _ => return Err("MADT processor flags are contradictory"),
        };
        if kind == Kind::X2Apic && r[2..4] != [0, 0] {
            return Err("MADT x2APIC reserved field is nonzero");
        }
        // Never return a broadcast destination as an individual processor.
        if (kind == Kind::LocalApic && apic_id == 0xFF) || apic_id == u32::MAX {
            return Err("MADT processor has a broadcast APIC ID");
        }
        identities.push([apic_id, uid]);
        if !enabled {
            if apic_id == bsp_apic_id {
                online_bsp = true;
            }
            result.online_capable += 1;
            continue;
        }
        let processor = Processor { kind, apic_id, uid };
        if result.len < MAX_PROCESSORS {
            result.processors[result.len] = processor;
            result.len += 1;
        } else {
            result.truncated += 1;
            if apic_id == bsp_apic_id {
                // A late BSP displaces the last selected AP, keeping the first APs.
                result.processors[MAX_PROCESSORS - 1] = processor;
            }
        }
    }
    identities.sort_unstable_by_key(|p| p[0]);
    if identities.windows(2).any(|p| p[0][0] == p[1][0]) {
        return Err("MADT processor APIC ID is duplicated");
    }
    identities.sort_unstable_by_key(|p| p[1]);
    if identities.windows(2).any(|p| p[0][1] == p[1][1]) {
        return Err("MADT processor UID is duplicated");
    }
    if online_bsp {
        return Err("MADT BSP is not enabled");
    }
    result.bsp = result
        .processors()
        .iter()
        .position(|p| p.apic_id == bsp_apic_id)
        .ok_or("MADT does not name the BSP")?;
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
        assert_eq!(m.processors().len(), 4);
        assert_eq!(m.processors()[1].kind, Kind::X2Apic);
        assert_eq!(m.processors()[1].uid, 0x1234);
        assert_eq!(m.online_capable, 1);
        assert_eq!(m.truncated, 0);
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
            for flags in [
                0u32,
                1,
                2,
                3,
                4,
                5,
                6,
                7,
                0x8000_0000,
                0x8000_0001,
                0x8000_0002,
                u32::MAX,
            ] {
                let mut r = record.clone();
                let offset = if r[0] == 0 { 4 } else { 8 };
                r[offset..offset + 4].copy_from_slice(&flags.to_le_bytes());
                let t = table(&[local(0, 0, 1), r].concat());
                let parsed = topology(&t, 0);
                let masked = flags & 3;
                if masked != 3 {
                    let m = parsed.unwrap();
                    assert_eq!(m.processors().len(), 1 + usize::from(masked == 1));
                    assert_eq!(m.aps().count(), usize::from(masked == 1));
                    assert_eq!(m.online_capable, usize::from(masked == 2));
                    assert_eq!(
                        acpi::madt(&t).unwrap().cpus,
                        m.processors().len() + m.online_capable
                    );
                } else {
                    assert_eq!(parsed, Err("MADT processor flags are contradictory"));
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
    fn enabled_capacity_preserves_bsp_and_first_aps_with_reported_truncation() {
        assert_eq!(MAX_PROCESSORS, 128);
        let mut records = Vec::new();
        for i in 0..MAX_PROCESSORS as u32 + 5 {
            records.extend(x2(i + 1000, i + 300, 1));
        }
        for bsp in [300, 427, 428, 432] {
            let m = topology(&table(&records), bsp).unwrap();
            assert_eq!(m.processors().len(), MAX_PROCESSORS);
            assert_eq!(m.truncated, 5);
            assert_eq!(m.online_capable, 0);
            assert_eq!(m.bsp().apic_id, bsp);
            let aps: Vec<_> = (300..433)
                .filter(|&id| id != bsp)
                .take(MAX_PROCESSORS - 1)
                .collect();
            assert_eq!(m.aps().map(|p| p.apic_id).collect::<Vec<_>>(), aps);
            let mut selected = aps;
            selected.push(bsp);
            selected.sort_unstable();
            assert_eq!(
                m.processors().iter().map(|p| p.apic_id).collect::<Vec<_>>(),
                selected
            );
        }
        let exact = table(&records[..MAX_PROCESSORS * 16]);
        assert_eq!(topology(&exact, 427).unwrap().truncated, 0);
        for _ in 0..MAX_PROCESSORS + 1 {
            records.extend(local(0, 0, 0));
        }
        assert_eq!(topology(&table(&records), 427).unwrap().truncated, 5);
    }

    #[test]
    fn repair_revision_rules_ignore_reserved_flag_bits() {
        for revision in [3, 4] {
            for make in [local(2, 2, 0), x2(2, 300, 0)] {
                for flags in [
                    0u32,
                    1,
                    2,
                    3,
                    4,
                    5,
                    6,
                    7,
                    0x8000_0000,
                    0x8000_0001,
                    0x8000_0002,
                    u32::MAX,
                ] {
                    let mut r = make.clone();
                    let offset = if r[0] == 0 { 4 } else { 8 };
                    r[offset..offset + 4].copy_from_slice(&flags.to_le_bytes());
                    let mut t = table(&[local(1, 42, 1), r].concat());
                    t[8] = revision;
                    checksum(&mut t);
                    let m = topology(&t, 42).unwrap();
                    assert_eq!(m.aps().count(), (flags & 1) as usize);
                    assert_eq!(m.online_capable, 0);
                    assert_eq!(m.truncated, 0);
                }
            }
        }
    }

    #[test]
    fn repair_placeholders_do_not_exhaust_enabled_capacity() {
        for enabled in [64, MAX_PROCESSORS as u32, MAX_PROCESSORS as u32 + 1] {
            // Placeholders precede and follow enabled CPUs, including a late BSP.
            let mut records = Vec::new();
            for i in 0..40 {
                records.extend(x2(1000 + i, 1000 + i, 2));
            }
            for i in 0..enabled {
                records.extend(x2(i, 300 + i, 1));
            }
            for i in 40..80 {
                records.extend(x2(1000 + i, 1000 + i, 2));
            }
            let m = topology(&table(&records), 300 + enabled - 1).unwrap();
            assert_eq!(m.aps().count(), (enabled as usize).min(MAX_PROCESSORS) - 1);
            assert_eq!(m.online_capable, 80);
            assert_eq!(
                m.truncated,
                (enabled as usize).saturating_sub(MAX_PROCESSORS)
            );
        }
    }

    #[test]
    fn omitted_identities_still_reject_duplicates_and_malformed_tail() {
        let records: Vec<_> = (0..MAX_PROCESSORS as u32 + 2)
            .flat_map(|i| x2(i, 300 + i, 1))
            .collect();
        for state in [1, 2] {
            // Conflict with an enabled identity outside the selected list.
            let duplicate = table(&[records.clone(), x2(9999, 429, state)].concat());
            assert_eq!(
                topology(&duplicate, 300),
                Err("MADT processor APIC ID is duplicated")
            );
            let duplicate = table(&[records.clone(), x2(129, 9999, state)].concat());
            assert_eq!(
                topology(&duplicate, 300),
                Err("MADT processor UID is duplicated")
            );
        }
        for (a, b) in [
            (x2(1000, 1000, 2), x2(1001, 1000, 2)),
            (x2(1000, 1000, 2), x2(1000, 1001, 1)),
        ] {
            assert!(topology(&table(&[records.clone(), a, b].concat()), 300).is_err());
        }
        for bad in [vec![9, 1], vec![9, 16, 0], x2(1000, 1000, 3)] {
            assert!(topology(&table(&[records.clone(), bad].concat()), 300).is_err());
        }
        assert!(topology(&table(&records), 9999).is_err());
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
                    assert!(m.aps().all(|p| p.apic_id != 42));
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
