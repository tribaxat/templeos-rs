# Hardware and firmware dependencies

TempleOS 5.03 is an x86-64 long-mode system that needs a BIOS-era PC around the CPU. This is the full list of assumptions that fail on a UEFI-only machine (no CSM, no PS/2, no IDE, no VGA BIOS), with the replacement chosen in [../RustPort-Plan.md](../RustPort-Plan.md).

## Firmware

| # | Assumption | Citation | Replacement |
|---|---|---|---|
| 1 | BIOS interrupts 10h, 13h, 15h, 16h and 1Ah are callable in real mode | `Kernel/KStart16.HC:84-151`, `Adam/Opt/Boot/*` | UEFI boot services, used before `ExitBootServices` |
| 2 | Boot is from an MBR or El Torito in BIOS mode; no GPT or EFI partition | `Doc/Boot.DD:3` | UEFI application on the EFI system partition |
| 3 | The kernel loads at 0x7C00, fits under 640 KB and starts in real mode | `Kernel/KernelA.HH:3835` | Firmware loads the kernel anywhere, already in long mode |
| 4 | Memory map from INT 15h E801/E820; RAM starts below 16 MB | `KStart16.HC:92-116`, `Kernel/Mem/PageTables.HC:156-196` | UEFI memory map |
| 5 | BIOS32 directory at 0xE0000-0xFFFFF provides PCI access | `Kernel/PCIBIOS.HC:7-35` | ECAM from the ACPI MCFG table; port 0xCF8 as fallback |
| 6 | No ACPI tables are read | whole kernel | Parse MADT, MCFG, HPET, FADT |

## Display

| # | Assumption | Citation | Replacement |
|---|---|---|---|
| 7 | VGA mode 12h set through the video BIOS | `KStart16.HC:80-88` | GOP mode set by firmware |
| 8 | Planar frame buffer at 0xA0000; text buffer at 0xB8000 | `Kernel/KMain.HC:65-87`, `Adam/Gr/GrScrn.HC:327-395` | Linear GOP frame buffer; 640x480 16-colour image mapped through the palette and integer-scaled |
| 9 | VGA ports 0x3C0-0x3DA for plane select and palette | `KernelA.HH:3667-3679`, `Adam/Gr/GrPalette.HC:13-59`, `GrInitB.HC:74-75` | Palette kept in software |

## Interrupts, timers, cores

| # | Assumption | Citation | Replacement |
|---|---|---|---|
| 10 | 8259 PIC delivers interrupts; EOI to ports 0x20/0xA0 | `Kernel/KInts.HC:129-147`, `Kernel/KMisc.HC:58` | Local APIC and IOAPIC, routed from the MADT |
| 11 | PIT channel 0 is the 1,000 Hz system tick | `KMain.HC:94-96` | Local APIC timer |
| 12 | HPET at fixed 0xFED00000, enabled through an Intel LPC register | `KMain.HC:98-119` | HPET address from ACPI; TSC frequency from CPUID where available |
| 13 | Local APIC at fixed 0xFEE00000 in xAPIC mode | `KernelA.HH:497` | Address from MADT; x2APIC when present |
| 14 | Cores found by broadcasting INIT/SIPI and counting replies | `Kernel/MultiProc.HC:283-352` | Enumerate from MADT |
| 15 | Trampoline for other cores at fixed 0x97000 | `MultiProc.HC:283` | Reserve low memory from firmware before exit |
| 16 | Short delays timed by reading port 0x21 | `KMisc.HC:1-5` | TSC |

## Input, sound, clock, reset

| # | Assumption | Citation | Replacement |
|---|---|---|---|
| 17 | i8042 PS/2 controller at ports 0x60/0x64 for keyboard and mouse. `KbdInit` never writes the controller's configuration byte: the interrupt enable and the translation to scan code set 1 are what the BIOS left | `Kernel/SerialDev/Keyboard.HC:372-387`, `Mouse.HC:294-311` | xHCI with USB HID; PS/2 kept as fallback. The Rust kernel writes the configuration byte itself and takes IRQ 1 through the IOAPIC |
| 18 | PC speaker on PIT channel 2 and port 0x61 | `KMisc.HC:61-78`, `:179-204` | Square wave through Intel HD Audio |
| 19 | CMOS clock at ports 0x70/0x71 | `Kernel/KDate.HC:145-170` | CMOS, with time read from UEFI as fallback |
| 20 | Reset through port 0x92 and the CMOS shutdown byte | `KMain.HC:122-133` | ACPI reset register, then the i8042 reset command, then a triple fault; power-off through ACPI S5 (decision I38) |

`Snd(I8 ona)` takes a piano-key number, not Hz; zero is a rest. It converts through `Ona2Freq`, clamps the PIT divisor and leaves the gate enabled until another call stops or changes the tone (`Kernel/KMisc.HC:179-204`). The [P7-audio host helpers](../P7-Audio-Host.md) accept converted Hz and generate bounded PCM (decision I39); they do not yet replace this behavior in the kernel.

## Storage

| # | Assumption | Citation | Replacement |
|---|---|---|---|
| 21 | Disks are IDE: legacy ports or PCI class 0x0101, polled PIO | `Kernel/BlkDev/DskATA.HC`, `DskATAId.HC:134-189` | AHCI and NVMe drivers behind the same `CBlkDev` interface |
| 22 | Optical drives are ATAPI on the same ports | `DskATA.HC:361,473` | Not needed; boot image comes from the EFI partition |
| 23 | MBR partition tables only | `Kernel/BlkDev/DskAddDev.HC:80-152` | Add GPT |
| 24 | The user may have to type ATA port numbers | `Adam/ABlkDev/Mount.HC:56-72` | Automatic discovery |
| 25 | Installers write boot sectors with raw ATA calls | `Adam/Opt/Boot/BootHDIns.HC:38-50`, `BootMHDIns.HC:99-145` | UEFI installer: copy the kernel to the EFI partition |

## Compiler and memory

| # | Assumption | Citation | Replacement |
|---|---|---|---|
| 26 | Code and its data live below 2 GB of physical memory | `Doc/MemOverview.DD:5`, `Kernel/Mem/BlkPool.HC:42`; see [04-Compiler.md](04-Compiler.md) | A compiler that is 64-bit clean, with one contiguous code region |
| 27 | Floating point through x87 only | `Compiler/BackFA.HC`, `BackFB.HC`, `Templates.HC` | SSE2 |

## HolyC source that touches hardware directly

These files cannot run unchanged on the new platform.

| File | Reason |
|---|---|
| `Adam/Gr/GrScrn.HC`, `GrPalette.HC`, `GrInitB.HC` | VGA ports and memory |
| `Adam/Opt/Boot/*` | BIOS boot loaders and installers |
| `Adam/ABlkDev/Mount.HC` | ATA port prompts |
| `Adam/DevInfo.HC` | BIOS memory report, PCI reads |
| `Misc/OSInstall.HC` | Drives the BIOS installers |
| `Demo/Graphics/Balloon.HC`, `Demo/Lectures/MiniGrLib.HC`, `ScrnMemory.HC`, `GraphicsCPULoad.HC` | Write VGA ports |

## What does not need to change

- CPU mode: already 64-bit long mode.
- Ring 0, single identity-mapped address space, cooperative scheduling.
- RedSea and FAT32 file system code, the disk cache and the `.Z` codec.
- FS and GS base MSR use for the current task and core.
- FXSAVE-based context switch.
