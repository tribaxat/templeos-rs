# Track C: kernel bring-up, first five steps

Status: all five steps are done; `py -I tools/scripts/test_kernel.py` checks the goal below and `py -I tools/scripts/test_kernel_ref.py` compares the result with the original. The kernel also boots under `-accel whpx`. The "Starting point" section describes the state before the work.

Work plan for steps 3.1 to 3.5 of [Implementation-Plan.md](Implementation-Plan.md). These steps need nothing from the compiler track, so they can run beside track B. Steps 3.6 onwards are not covered here; step 3.10 (tasks) needs `hcbindgen` from track B.

Rules, layout and commands are in [../CLAUDE.md](../CLAUDE.md). Tick the steps in `Implementation-Plan.md` as they finish; this file only gives the order and the detail.

## Starting point

- Rust stable with the `x86_64-unknown-uefi` target is installed.
- QEMU 11.1.0 is installed in `C:\Program Files\qemu`, not on `PATH`. The OVMF firmware is `share/edk2-x86_64-code.fd`, and the variable store template is `share/edk2-i386-vars.fd`.
- The workspace has one member, `holyc`. No kernel code exists. Nothing of ours has been booted.

## Goal

A Rust UEFI application that QEMU boots under OVMF, that leaves boot services with everything it needs in hand, runs on its own GDT, IDT and page tables, and reports a deliberate fault on the serial port.

Done when: `cargo test` still passes, one command builds and boots the kernel in QEMU, and the serial log shows in order: the firmware data collected in C3, "boot services exited", the new page tables active, and a register dump from a test breakpoint or page fault, after which the kernel halts instead of resetting.

## Constraints

- Third-party crates are limited to `uefi` and `x86_64` (decision 2). Ask before adding any other, including a logging or allocator crate.
- `no_std`. Every `unsafe` block carries a `// SAFETY:` comment. No `unwrap` or `expect` on anything read from firmware.
- Hardware access goes through one module per device class: a serial module, a CPU-tables module, a paging module. No port access outside them.
- All testing happens in QEMU against a directory or image file. Never write to a physical disk or the host's EFI partition.
- Read the original of each piece before writing its replacement, even where the replacement differs. The citations below say where.

## Steps

### C1. Kernel crate and run command (plan step 3.1)

Read first: section 5.2 of [RustPort-Plan.md](RustPort-Plan.md), and the start-up order in [reverse-engineering/03-Kernel.md](reverse-engineering/03-Kernel.md).

- Add crate `kernel` to the workspace: a binary for `x86_64-unknown-uefi`, `no_std`, `no_main`, with the `uefi` crate's entry point. It prints one line through the firmware console and returns.
- Keep `cargo test` working at the workspace root. The kernel crate cannot build for the host, so either exclude it from the default members or gate it; choose the one that keeps both commands short and record the choice.
- Run script `tools/scripts/run_kernel.py`: build, copy the `.efi` file to `target/esp/EFI/BOOT/BOOTX64.EFI`, start QEMU. (AD1 later moved each run's boot files into its own `target/runs/<id>/esp`.) A starting point for the command, not yet run on this machine:

  ```sh
  qemu-system-x86_64 -m 2048 \
    -drive if=pflash,format=raw,readonly=on,file=<qemu>/share/edk2-x86_64-code.fd \
    -drive if=pflash,format=raw,file=target/ovmf-vars.fd \
    -drive format=raw,file=fat:rw:target/esp \
    -serial stdio -display none
  ```

  `target/ovmf-vars.fd` is a copy of `share/edk2-i386-vars.fd`; the script makes it when missing. Reuse the QEMU path lookup from `tools/scripts/tos_ref.py` rather than writing a second one.
- The script takes a timeout and returns the serial output, so later steps can assert on it. Add `-device isa-debug-exit,iobase=0xf4,iosize=0x04` so the kernel can end a run, as the reference harness does.
- Record the command under "Commands" and the crate under "Layout" in `CLAUDE.md`, and in `README.md`.

Check: the firmware console line appears in the serial output.

### C2. Serial log (plan step 3.2)

- A 16550 driver for COM1 at port 0x3F8: initialise, write a byte when the transmit register is empty. It is the only module that touches those ports.
- A `log!`-style macro over it, usable before and after `ExitBootServices`. No allocation in the output path, since it must work inside fault handlers.
- This port is a QEMU debugging aid. Real UEFI machines often have no COM1; that is accepted for phase 3 and noted for phase 8.

Check: a line written through the driver appears in QEMU's serial output.

### C3. Collect firmware data, then leave boot services (plan step 3.3)

Read first: rows 1 to 6 and 15 of [reverse-engineering/06-Hardware-dependencies.md](reverse-engineering/06-Hardware-dependencies.md); `Kernel/KStart16.HC:80-151` for what the original takes from the BIOS; `Kernel/Mem/PageTables.HC:156-196` for how it uses the memory map.

Collect into one boot-information struct, owned by the kernel and validated as it is filled:

- **GOP frame buffer:** base address, width, height, stride, pixel format. Refuse a pixel format that is not 32-bit RGB or BGR, with a logged error.
- **Memory map:** copied into kernel-owned storage, because the firmware's copy is invalid after exit.
- **ACPI root pointer** from the configuration table. Only store it here; the table reader is step 3.8.
- **Current time** from the runtime services.
- **A block of memory below 1 MB**, reserved now for starting other cores in phase 6 (the original uses fixed address 0x97000, `Kernel/MultiProc.HC:283`).

Then call `ExitBootServices`. After this point nothing may call boot services or use the firmware console; all output goes through C2.

Check: the serial log prints the frame-buffer geometry, the number of memory-map entries and the total usable RAM, the ACPI pointer, the time, then "boot services exited".

### C4. GDT, IDT and fault handlers (plan step 3.4)

Read first: `Kernel/KStart16.HC:44-47` and `:186-204` (the original GDT), `Kernel/KInts.HC:129-213` (IDT set-up, the fault stubs and `Fault2`).

- Our own GDT with 64-bit code and data segments and a TSS. The TSS provides a separate stack for double faults, so a stack overflow reports instead of resetting the machine.
- Check in the original whether HolyC code or the files in `Adam/` depend on specific selector values before choosing ours. If the source does not settle it, keep the original's values and say so in [reverse-engineering/03-Kernel.md](reverse-engineering/03-Kernel.md).
- IDT with 256 entries. Vectors 0 to 0x1F get handlers that print the vector, error code, RIP, RSP, CR2 and the general registers to serial, then halt. The other vectors get a handler that only counts, as the original points them at `IntNop`.
- Screen output of the dump waits for step 3.7 (text console). Serial only for now; note that in the plan when ticking 3.4.

Check: a deliberate `int3` prints a dump and execution continues; a deliberate write to an unmapped address prints a page-fault dump with the right CR2 and halts.

### C5. Identity-mapped page tables (plan step 3.5)

Read first: `Kernel/Mem/PageTables.HC` in full (205 lines), `Kernel/Mem/MemPhysical.HC:108-149` for the uncached alias of the low 4 GB, and the "Page tables" part of [reverse-engineering/03-Kernel.md](reverse-engineering/03-Kernel.md).

- Build our own tables: identity map with 2 MB pages over all RAM in the memory map and over the frame buffer. Allocate the tables from memory the map reports as usable, and keep that memory out of what later becomes the heap.
- The original marks every entry present, writable, user-accessible and large (0x87, `PageTables.HC:102`), and code runs from the heap, so no page may be no-execute. Reproduce that; it is required by the JIT.
- The original also maps an uncached alias of the low 4 GB at the top of the address space. Decide here whether Adam needs it: search `Adam/`, `Apps/` and `Demo/` for `Mem64DevAlloc` and `dev.uncached_alias`. If nothing outside the kernel uses it, leave it out and record that in the findings.
- Switch CR3 to the new tables. The firmware's tables are not used again.

Check: after the switch, the kernel reads and writes a byte at the top of RAM and in the frame buffer, and fills the screen with one colour, visible in a QEMU screenshot. The C4 page-fault test still reports correctly for an address outside the map.

## Order and size

C1 and C2 are small and should land together. C3 is the largest of the five because of validation. C4 and C5 can be done in either order; doing C4 first makes C5's mistakes visible as fault dumps instead of resets.

## Risks

- **Triple faults show nothing.** Until C4 works, a mistake resets the machine silently. Run QEMU with `-no-reboot -d int,cpu_reset` while working on C4 and C5, and use the `caveman:investigate-first` skill for any boot hang.
- **WHPX.** The reference machine runs under `-accel whpx`, but OVMF with WHPX is untested here. Develop under the default accelerator and try WHPX only for speed.
- **Memory-map ownership.** Using memory the firmware still owns before exit, or reclaiming boot-services memory too early, corrupts things later. Treat only "conventional" memory as usable in phase 3.
- **Line count.** These five steps should stay small. If the kernel crate passes about 1,000 lines here, check for abstractions that have one user.

## Documentation to update while working

- Tick steps in [Implementation-Plan.md](Implementation-Plan.md).
- "Status", "Layout" and "Commands" in [../CLAUDE.md](../CLAUDE.md), and the contents list in `README.md`, when the crate and the run script exist.
- [reverse-engineering/03-Kernel.md](reverse-engineering/03-Kernel.md) for anything learned about selectors or the uncached alias; remove files from "Files not read in full" in [reverse-engineering/README.md](reverse-engineering/README.md) once read.
