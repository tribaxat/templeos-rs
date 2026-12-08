# P6-cores: host-only MADT topology preparation

This preparatory slice references [#19](https://github.com/AMisljenovic/templeos-rs/issues/19). It adds `klib::madt` without a kernel caller. Issue #19, phase 6 and all AP startup acceptance criteria remain incomplete. Prerequisite [#18](https://github.com/AMisljenovic/templeos-rs/issues/18) must integrate before dependent implementation, integrated validation or completion. No AP trampoline, CPU initialization, hardware writes or VM work is included.

## Input and output contract

`madt::topology(table, bsp_apic_id)` consumes exactly one complete MADT byte slice and a full numeric BSP hardware APIC ID supplied by the caller. It reuses `acpi::table_len`, `acpi::HEADER` and `acpi::sum_ok` for ACPI length bounds and checksum validation. The declared length must equal the slice length, include the 44-byte fixed portion and carry the `APIC` signature. It neither discovers nor maps firmware memory. The existing validated table mapping in `kernel/src/acpi.rs::table` remains the appropriate future source of these bytes.

The output owns a fixed array, with private length and BSP index. It allocates no heap memory and uses no unsafe code. `processors()` returns enabled and online-capable identities in firmware order; `bsp()` returns the required enabled matching identity; `aps()` returns enabled identities excluding the BSP. None of these report started CPUs. No BSP is synthesized, and neither an ACPI UID nor the first record nor APIC ID zero substitutes for the observed hardware ID.

The project contract is deliberately strict:

- Type 0 Local APIC and type 9 x2APIC records require exactly 8 and 16 bytes respectively. IDs and ACPI UIDs retain their full wire widths in `u32`; the record kind is retained. Low x2APIC IDs are accepted, as is x2APIC ID 255. Local APIC ID 255 and x2APIC ID `0xFFFFFFFF` are rejected as broadcast destinations. Parsing x2APIC identities does not imply an x2APIC startup implementation or a usable xAPIC destination.
- Flags 0 ignore the unusable identity. Flags 1 retain an enabled candidate; flags 2 retain an online-only identity but exclude it from initial AP candidates. Flags 3 and all other values fail. Active x2APIC records require their reserved field to be zero. Disabled records still require complete framing and exact processor length, but their identity/reserved contents are ignored.
- Every retained identity must have a distinct hardware ID and a distinct numeric ACPI UID across both record types. Identical aliases and conflicting mixed records both fail; there is no deduplication or record-type preference. Disabled identities neither conflict nor consume capacity.
- Capacity is `hc::MP_PROCESSORS_NUM` (128), including the BSP and online-only identities. The 129th retained entry fails the whole parse, even if it would not be an initial AP candidate. No list is silently truncated. Record traversal is bounded by the existing ACPI table length ceiling (less than 16 MiB); duplicate checks compare at most 128 entries.
- All records need a two-byte header, length of at least two and a body wholly inside the table. Unknown or non-processor payloads are skipped after framing checks. This parser does not validate IOAPIC, interrupt override, NMI, SAPIC or other architecture-specific payloads and must not replace those owners. A malformed table, missing BSP or online-only BSP returns an error, with no partial topology exposed.

The wire reference is the authoritative [ACPI 6.6 specification, sections 5.2.12.1, 5.2.12.2 and 5.2.12.12](https://uefi.org/specs/ACPI/6.6/05_ACPI_Software_Programming_Model.html#multiple-apic-description-table-madt). It defines the record layouts, enabled/online-capable distinction, reserved flag bits and firmware ordering guidance. Its compatibility note permits older OS firmware to express IDs below 255 with type 0 and larger IDs with type 9; this parser also supports type 9 for low IDs. The duplicate rejection, capacity and broadcast rejection above are explicit project policies.

## Compatibility and future integration boundary

The original `Kernel/MultiProc.HC` was read in full from the main checkout's extracted read-only tree. `MPAPICInit` records each running core's hardware LAPIC ID (`Kernel/MultiProc.HC:171-193`); `Core0StartMP` broadcasts INIT/SIPI, counts answering CPUs, caps the count and initializes Seth tasks (`Kernel/MultiProc.HC:283-352`). It does not parse MADT. That broadcast/counting behavior is not reproduced by this host slice; the phase 6 plan explicitly calls for MADT enumeration and single-core fallback. No reference-machine equivalence or new original-source finding is claimed.

The current `klib::acpi::madt` counts type 0/9 records whenever flags have either low bit set, including online-only and flags 3. It does not retain identities and tolerates short processor payloads by not counting them. `kernel::acpi::read` consumes this existing result for current boot. Neither file is changed here. Tests explicitly cross-check matching counts for valid flags 0/1/2 and the intentionally stricter rejection of flags 3. Future integration must use enabled identities for startup and a completed handshake for the running count; it must not substitute either parser's enumeration count for successful starts.

After #18 integrates, the owner must update the base and coordinate the ACPI, APIC, boot, CPU, memory, paging and task contracts. That work must validate/reserve trampoline memory, provide per-core resources and hardware-mode capability checks, use targeted startup with bounded handshakes and single-core fallback, and prove exact usable CPU reports in QEMU 1/2/4-core boots. This preparation cannot satisfy those gates or close #19.

## Validation and dependency checkpoint

Seven production-path unit tests construct full checksummed MADTs and call the public parser. They cover mixed/large/low IDs, a nonzero BSP at different positions, BSP exclusion, missing/disabled/online-only BSP, duplicate ID/UID conflicts, disabled aliases, flags, reserved fields, broadcast IDs, exact capacity and overflow, every outer-table truncation, every possible processor length byte, rechecksummed inner-record truncations, unknown-record framing, bad signatures/checksums and impossible table lengths. A bounded, rechecksummed byte-mutation sweep checks the successful output's BSP, candidate and uniqueness invariants and exercises malformed input without a panic catcher.

Validation on 2026-12-08 passed:

- `cargo test -p klib madt::tests`: all seven new tests passed.
- `cargo test`: 181 unit/integration tests passed, including 132 klib unit tests, the two corpus tests, generated bindings/exports checks and all nine disk tests. A worktree junction exposed the existing extracted tree; an ignored hard link exposed the original ISO for read-only tests. The first workspace run lacked the ISO and skipped that fixture's body; the final full run included both fixtures and passed. Its log is `target/p6-cargo-test.log` (untracked).
- `cargo fmt --check` and `git diff origin/main --check` passed after formatting.
- `cargo clippy --all-targets` and `cargo clippy -p kernel --target x86_64-unknown-uefi` passed without warnings.
- `cargo build --target x86_64-unknown-uefi` passed for the workspace default members (klib, holyc and hcbindgen). This is not a kernel boot test.

The coordinator's `C:/Users/AIITACO/.codex/t3-coordination/templeos-rs/tcg-timing.active` marker appeared during preparation with timestamp `2026-12-08T02:11:24.738639+00:00`. Heavy Cargo commands were held until it cleared, and each heavy command checked its absence before launch. The GitHub main-branch protection API returned 404 (branch not protected), and this checkout has no `.github/workflows`; no required CI checks were observed. No dependencies or Cargo files changed.

Direct source review covered bounds/progress, identity namespaces, flags, BSP exclusion, immutable output invariants and panic paths. No medium-or-higher source finding remains identified; this is not independent review. Simplification retained the existing ACPI header/checksum helpers rather than adding another table framework. Independent Opus medium review of the exact final PR head remains coordinator-owned; no subagents were started. Kernel/VM gates were not run because no kernel integration is included. No QEMU or multicore pass is claimed.

This is a **dependency-wait** checkpoint after host preparation: #18 still gates dependent integration and #19 completion. Keep #19 open. The PR references #19 and does not complete its acceptance criteria. The worker does not merge it; the coordinator owns review and the next permitted slice.
