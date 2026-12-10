# TempleOS

Workspace for TempleOS and HolyC.

The plans and reference notes are versioned here with the code they describe. See [.github/README.md](.github/README.md) for the public project overview.

## Contents

- `TempleOS_v5-03.ISO`: TempleOS 5.03 install image, 17,346,560 bytes, downloaded 2026-12-06 from https://templeos.net/downloads/TempleOS_v5-03.ISO
  - SHA256: `3C68CA395D0B64F779F1FFA330E2685798B17862E3C36AE4E349537FD676B40B`
  - The hash was computed after download. It has not been compared with a published value.
- [docs/HolyC.md](docs/HolyC.md): HolyC language notes, summarised from the TempleOS documentation.
- [docs/reverse-engineering/](docs/reverse-engineering/README.md): findings from taking the ISO apart: file formats, source tree, kernel, compiler, Adam, hardware dependencies.
- [docs/RustPort-Plan.md](docs/RustPort-Plan.md): plan to run TempleOS on UEFI-era x86-64 hardware with the kernel and compiler rewritten in Rust.
- [docs/Implementation-Plan.md](docs/Implementation-Plan.md): the same plan broken into tasks with checkboxes.
- [docs/Agent-Desktop-Plan.md](docs/Agent-Desktop-Plan.md): planned modern desktop and UNIX-style tools, expanded host-assisted workflow, native agent integration, local application builds and recovery. Includes phases 9 to 13 and detailed tasks AD1 to AD21; these features are not yet implemented.
- [docs/AD2-Guest-Events.md](docs/AD2-Guest-Events.md): bounded development serial events, structured readiness and host run-record schema, with linked VM validation evidence. AD2 is complete.
- [docs/AD3-Development-Recipe.md](docs/AD3-Development-Recipe.md): the development loop (branch, diff, build, host tests, disposable boot, acceptance, evidence, keep or revert of owned changes only), with its recorded end-to-end run in `docs/evidence/AD3-2026-12-09.md`.
- [docs/AD4-Recovery.md](docs/AD4-Recovery.md): repeatable host and real-WHPX recovery checks, with saved successful, failed and recovered runs. `tools/scripts/test_dev_recovery_vm.py` exercises the existing runner and archives the inputs and diagnostics.
- [docs/Track-D-Back-End.md](docs/Track-D-Back-End.md): detailed work plan for phase 2, the HolyC back end.
- [docs/Track-F-TempleOS-On-UEFI.md](docs/Track-F-TempleOS-On-UEFI.md): detailed work plan for phase 4, the original desktop under UEFI.
- [docs/Phase-4-Remaining.md](docs/Phase-4-Remaining.md): what is left of phase 4, in the order it should be done.
- [CLAUDE.md](CLAUDE.md): shared project rules for Claude Code and Codex sessions.
- Local agent integrations may provide `AGENTS.md` and `.codex/` with tool equivalents, shell guards and setup helpers. They are not included in this documentation publication; use the tracked project guide for shared rules.
- `extracted/TempleOS/`: the 651 files from the ISO, with `.Z` files expanded. Rebuild with `py -I tools/scripts/redsea_extract.py TempleOS_v5-03.ISO extracted/TempleOS`.
- `tools/scripts/redsea_extract.py`: RedSea file system and `.Z` extractor for the ISO and for MBR disk images. The ISO is a RedSea image, so ordinary ISO tools show it as empty.
- `tools/scripts/redsea_mkiso.py`: builds a RedSea data ISO from a directory. `tools/scripts/test_redsea.py` tests both tools.
- `tools/scripts/tos_suite.py`: runs the original `Misc/OSTestSuite.HC` on the reference machine in parallel chunks. `tools/scripts/test_kernel_suite.py` runs the same chunks on the Rust kernel and tabulates each test; `tools/scripts/test_suite_host.py` checks its parser and `test_multicore.py`'s without a VM.
- `tools/scripts/tos_ref.py`: the reference machine. It installs the original TempleOS into a QEMU disk image under `vm/` and runs a HolyC file there, returning its output.
- `tools/scripts/guest_events.py`: bounded host serial event decoder, recorded by `run_kernel.py`; `tools/scripts/test_guest_events.py` tests its protocol and resource bounds without a VM.
- `kernel/src/usb.rs` and `tools/scripts/test_usb.py`: QEMU-only xHCI enumeration, HID boot keyboards and mice, and their WHPX fixtures; see `docs/P7-USB-Runtime.md` and `docs/P7-HID-Integration.md`.
- `kernel/src/hda.rs` and `tools/scripts/test_hda.py`: a QEMU-only bounded HD Audio tone and its WHPX WAV-capture fixture. `Snd` stays the PC speaker; see `docs/P7-Audio-Runtime.md`.
- `tools/fixtures/ad6/`: the AD6 test programs (the supervisors `sup.rs` and `sched.rs`, peer, culprit), built for `x86_64-unknown-none` by `tools/scripts/test_ad6_memory.py` and `test_ad6_sched.py`, which run them in the modern profile. See `docs/AD6-Process-Contract.md`.
- `tools/prototypes/ad5/`: the experimental AD5 application prototype, built as a Windows host control, a PE32+ UEFI image and the selected static PIE ELF by `run.py`; `tools/scripts/test_ad5.py` runs the ELF in a debug `KERNEL_AD5=qemu` kernel under QEMU. See `docs/AD5-Prototype.md`.
- `Cargo.toml`, `holyc/`: Cargo workspace and the HolyC compiler crate: lexer, preprocessor, parser and an x86-64 back end that compiles and runs HolyC one statement at a time. `holyc/tests/diff/` holds HolyC programs whose output is compared with the original's.
- `klib/`: the kernel library ported from HolyC, everything that needs no hardware: heap, hash tables, strings, `Print` and `StrScan`, dates, sorting, maths, the ACPI parser, scan-code decoding, and the modern profile's display surfaces and text service.
- `kernel/src/install.rs`, `tools/scripts/test_install.py` and `tools/scripts/check_install.py`: the QEMU-only NVMe installer, its WHPX acceptance runs and an independent reader of installed images; see `docs/P7-Install.md`.
- `kernel/src/journal.rs`, `klib/src/journal.rs` and `tools/scripts/test_durable.py`: the AD8 redo journal of drive C, its crash recovery at mount and its QEMU crash runs; see `docs/AD8-Durability.md`.
- `tools/scripts/gate_overlap.py`: lists the open pull requests that share files with a branch before a long gate run, tells after a rebase whether a finished run still stands, and lists the gates a branch's changed files need.
- `.github/workflows/ci.yml`: the host-only checks (format, clippy, `cargo test`, three Python tests) on GitHub for pull requests; the kernel gates stay local.
- `tools/scripts/diff_ref.py`: runs the programs of `holyc/tests/diff/` on the reference machine and saves their output.
- `hcbindgen/`: turns HolyC class definitions into Rust structs and constants. Its layouts are checked against the reference machine.
- `kernel/`: the Rust kernel, a UEFI application. It boots to the original TempleOS desktop: it mounts a RedSea RAM disk, compiles Adam from it at boot with the `holyc` crate, and drives the frame buffer, the PS/2 keyboard and mouse, the PC speaker and PCI configuration space.
- `kernel/exports.txt`: the kernel functions and globals that HolyC code can call; `hcbindgen` generates `kernel/src/exports.rs` from it (`tools/scripts/gen.sh`).
- `patches/`: our copies of the HolyC files that touch hardware, and `Kernel/KernelUEFI.HH`, the header of the kernel functions the port adds; they are laid over the original tree when the RAM disk image is built.
- `tools/scripts/mkimage.py`: builds `TempleOS.IMG`, the RedSea image the kernel mounts as its RAM disk. `tools/scripts/gap.py` lists the kernel symbols the HolyC code still misses. `tools/scripts/test_kernel_diff.py` runs the differential programs inside the kernel.
- `tools/scripts/run_kernel.py`: builds the kernel and boots it in QEMU under OVMF, returning the serial output. Each boot is recorded in its own `target/runs/<id>/` directory and can be replayed with `--replay`; `tools/scripts/test_run_kernel.py` tests those records without booting. `tools/scripts/test_kernel.py` boots several machine set-ups to the desktop, types into a terminal and checks the output, `tools/scripts/test_jobs.HC` checks jobs and `<CTRL-ALT>` keys, and `tools/scripts/test_kernel_ref.py` compares the kernel's CPU and paging state with the original's, read by `tools/scripts/probes/CpuState.HC` on the reference machine. `tools/scripts/test_power.py` checks reset and power-off on QEMU's pc and q35 machines. `tools/scripts/test_profile.py` checks the boot-profile choice of `Profile.TXT` (I54), and `tools/scripts/test_display.py` the modern profile's display (AD11).
- Local `.claude/` integrations may supply shell guards and Rust PATH setup; they are not included in this documentation publication. Preserve LF line endings for text files.
- `tools/ree/`: clone of https://github.com/gryszzz/reverse-engineer-everything (third-party; it does not recognise TempleOS formats).

## Running

Boot the ISO in a virtual machine (VirtualBox, VMware or QEMU), 64-bit guest. TempleOS has no networking.

## Modules

Kept here, not in `CLAUDE.md`; update this list when a module is added, moved or removed.

- `kernel/`: The Rust kernel, a `no_std` UEFI application. Modules: `serial` (COM1 log), `boot` (firmware data, `ExitBootServices`), `cpu` (GDT, TSS, IDT, interrupt stubs, fault dumps), `paging`, `mem` (pools, Adam's heap, Rust allocator), `console` (frame buffer in the compatibility profile: raw text and the desktop's 16-colour image), `display` (frame buffer in the modern profile: its status screen, AD11), `acpi`, `apic` (8259 mask, local APIC, IOAPIC), `timer` (HPET, tick), `task` (scheduler, exceptions, `<CTRL-ALT>` events), `kbd` (i8042, keyboard, messages, USB keyboard queues drained by the timer tick), `ms` (PS/2 mouse, USB mouse packets), `pci` (configuration ports), `dma` (the shared DMA reservation), `nvme` (the NVMe driver: QEMU's model in a `KERNEL_NVME=qemu` build, refused otherwise; its disk is drive C through `klib::dsk`'s hardware dispatch), `install` (the NVMe installer, I52), `journal` (drive C's journal: replay at mount, writes held per disk call, commit at its end, I59), `ahci` (the AHCI driver: QEMU's ICH9 model in a `KERNEL_AHCI=qemu` build, one SATA disk, refused otherwise; same dispatch as `nvme`), `usb` (QEMU-only xHCI enumeration in a debug `KERNEL_USB=qemu` build, and the interrupt-IN pipes of HID boot keyboards and mice), `hda` (one bounded HD Audio tone on QEMU's `intel-hda` in a debug `KERNEL_HDA=qemu` build), `snd` (PC speaker), `ad5` (EXPERIMENTAL: in a debug `KERNEL_AD5=qemu` build only, loads `/Proto.ELF` and runs it instead of `StartOS.HC`; not an application ABI), `proc` (the modern profile's protected processes: fixture loading, system calls, fault containment, cancellation, the preemptive scheduler, AD6 #38 and #39), `cpu::ring3` (its flat GDT, IDT, `syscall`, exception and timer entry, and user-copy routine), `paging::user` (its page tables and frame pool), `ramdisk`, `hc` (the compiler in the kernel), `job` (jobs, filters, command lines), `api` (what HolyC code calls; `api/desk.rs`, `cmp.rs`, `dbg.rs` hold the desktop's functions, the lexer for HolyC code and the debugger subset). `build.rs` sets the image base and writes `target/kernel.map`.
- `klib/`: `no_std` + `alloc` kernel library ported from HolyC, everything that needs no hardware: `hc` (the generated structs), `mem` (heap), `que` (queues, FIFOs, bit operations), `hash` (hash tables, `Define` lists), `str`, `scan`, `date`, `qsort`, `math`, `acpi` (table parser), `install` (the installer's GPT, FAT32 ESP and RedSea data layout), `journal` (the AD8 redo journal of drive C and its recovery, I59), `kbd` (scan-code decoding), `elf` (the D15 static PIE ELF checker and relocator, used by the experimental AD5 runner and the AD6 fixture loading), `profile` (the boot-profile choice, I54), `display` (the modern profile's GOP mode rule, bounded surfaces, text and redraw scheduling, I57 and I58), `font` (the 8x8 font of both profiles), `sys`, `uaccess`, `handle` and `chan` (the modern profile's version-1 call numbers and errors, user-range check, handle table and channel queues, AD6), `net` (the in-house IPv4 network stack of AD13: ARP, DHCP, DNS and TCP behind `Stack`, I60; no kernel user yet), and `StrPrintJoin` in `lib.rs`.
