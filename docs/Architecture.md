# Architecture and Rust safety rules

These rules hold for every Rust change in the workspace. `py -I tools/scripts/arch_check.py` checks them (decision D37 in section 10 of [RustPort-Plan.md](RustPort-Plan.md)). Existing violations are listed in `tools/arch/baseline.json`; a change may remove entries but never add one. The plan that introduced the check is [Architecture-Enforcement-Plan.md](Architecture-Enforcement-Plan.md).

## Crates

| Crate | Role | May depend on |
|---|---|---|
| `klib` | Code ported from HolyC that needs no hardware; host-tested | `sha2` |
| `desktop` | The modern profile's desktop without the hardware (D36) | `klib`, `fontdue`, `tiny-skia` |
| `holyc` | The HolyC compiler | `klib` |
| `hcbindgen` | Generates `klib/src/hc.rs` and `kernel/src/exports.rs` | `holyc` |
| `kernel` | The UEFI kernel, both profiles | `klib`, `desktop`, `holyc`, `uefi`, `x86_64` |
| `select` | The AD19 boot selector | `klib`, `uefi` |
| `tls` | The guest TLS client (D17) | `rustls`, `rustls-rustcrypto`, `webpki-roots`, `chacha20poly1305` |
| `wasirt` | The guest WASI layer (D24, D25) | `wasmi`; `klib` for tests only |

Dependencies point down this table and never form a cycle. `holyc` and `klib` never depend on `desktop`; `tls` and `wasirt` never become kernel dependencies. A new crate, a new edge or a new external package changes this table, the `CRATES` table of `tools/scripts/arch_check.py` and, for an external package, needs the user's approval first (root `AGENTS.md`, decision 2).

## Kernel layers

A kernel module uses only modules of its own layer or a lower one. A higher layer calls down; a lower layer that must reach up takes a function pointer or a callback registered at boot, or the shared state moves down.

| Layer | Modules | Holds |
|---|---|---|
| 0 | `boot`, `cpu`, `paging`, `apic`, `mp`, `ap_startup`, `acpi`, `acpi_span`, `serial`, `serial_events`, `log` | Firmware hand-over, CPU tables, page tables, interrupt controllers, early output |
| 1 | `mem`, `timer`, `task`, `dma`, `iommu_probe` | Heaps, time, the compatibility scheduler, DMA reservations |
| 2 | `pci` | Bus enumeration and configuration space |
| 3 | `kbd`, `ms`, `nvme`, `ahci`, `usb`, `hda`, `snd`, `net`, `rtl8139`, `console`, `display`, `ramdisk`, `debugkey_trace` | One device class each |
| 4 | `journal`, `install`, `update` | Storage and update subsystems over the drivers |
| 5 | `proc` | Protected processes of the modern profile and their system calls |
| 6 | `api`, `hc`, `job`, `ad5`, `exports` | The HolyC boundary: functions and globals HolyC code calls and reads |
| 7 | `main` | Boot order |

A new top-level kernel module gets a row here and in `LAYERS` of `tools/scripts/arch_check.py` in the same change. Most existing upward uses reach `api`, because the HolyC ABI keeps kernel state in HolyC-visible globals there; they stay in the baseline until that state moves below its users.

## Hardware access

I/O ports, the PCI configuration ports `0xCF8` and `0xCFC`, and volatile memory-mapped reads and writes appear only in layers 0, 2 and 3 and in `mem`, `timer`, `dma` and `iommu_probe`. Each device class keeps its register access in its own module (root `AGENTS.md`, "Rust"); other modules call that module.

## Unsafe code

- Put a `// SAFETY:` comment on the line before each `unsafe` block, stating why every operation in it is sound. One comment per block, not one for a group (`clippy::undocumented_unsafe_blocks`).
- Keep one unsafe operation per block (`clippy::multiple_unsafe_ops_per_block`), so the comment states one invariant.
- An `unsafe fn` has a `# Safety` section in its documentation (`clippy::missing_safety_doc`), and its body still wraps each unsafe operation in its own block (`unsafe_op_in_unsafe_fn`, denied).
- Prefer a safe function with the check inside it over an `unsafe fn` that hands the check to every caller.
- Existing group comments stay until their file is changed; a changed or new block follows these rules.

## Panics and conversions

- No `unwrap` or `expect` outside tests (`clippy::unwrap_used`, `clippy::expect_used`); return an error or handle the case. Tests may use both (`clippy.toml`).
- Narrow integers with `try_from` or a checked operation where the value comes from disk, firmware, hardware, the network or HolyC code (`clippy::cast_possible_truncation`). An `as` cast is fine where the range is proven next to it.
- `#[allow(...)]` carries a reason: `#[allow(clippy::cast_possible_truncation, reason = "...")]` (`clippy::allow_attributes_without_reason`).

## Running the check

```sh
py -I tools/scripts/arch_check.py --no-lints   # crates, layers and hardware; seconds
py -I tools/scripts/arch_check.py              # also both clippy lines, per file and lint
py -I tools/scripts/arch_check.py --update     # after removing violations: shrink the baseline
```

`--update` refuses while any count grows. When a file moves or splits, its baseline entries may move to the new files of the same check as long as no total grows; run `--update` in the same change. Generated `klib/src/hc.rs` and `kernel/src/exports.rs` are not checked. Guest applications under `tools/apps/` are built by `rustc` without Cargo and are not linted.
