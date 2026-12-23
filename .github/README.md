<p align="center">
  <img src="../docs/art/TempleOS-banner.png" alt="The TempleOS wordmark in gold over a sword and scales, with white birds on a blue sky" width="100%">
</p>

<h1 align="center">TempleOS 5.1</h1>

<p align="center">
  A homage to Terry A. Davis. The TempleOS 5.03 kernel and HolyC compiler, written again in Rust for UEFI PCs,<br>
  with Eve, a new desktop, on top.
</p>

<p align="center">
  <a href="https://github.com/tribaxat/templeos-rs/releases">Download</a> ·
  <a href="#try-it">Try it</a> ·
  <a href="#what-is-confirmed">What is confirmed</a> ·
  <a href="../docs/TempleOS-5.1.md">The full story</a> ·
  <a href="../docs/README.md">Documentation</a>
</p>

![Eve on a real PC with the task manager, the system log and the key list open](../docs/art/phase8-windows.jpg)

*TempleOS 5.1 on a real Ryzen PC, started from a USB stick on 23 December 2026. A photo of the monitor.*

## Homage

Terry A. Davis (1969–2018) wrote TempleOS alone: the kernel, the HolyC compiler, the editor, the graphics library and the programs. He gave it to the public domain. This project exists because of his work and is dedicated to him.

His last version is 5.03. The number 5.1 is this project's own. It is an independent continuation, not an official release.

## What it is

- **A new kernel in Rust.** It boots through UEFI and uses several processor cores.
- **A HolyC compiler in Rust.** It compiles Terry's original desktop at every boot in QEMU, and his programs run on it.
- **Eve.** A desktop with windows, workspaces, a terminal, an editor, a file browser and a task manager. Each application is a separate protected process.
- **An AI agent inside the system.** In QEMU it writes, builds, installs and repairs small applications, within folders the kernel enforces.

**The 5.1 preview image contains Eve only.** The original HolyC desktop runs in a development build for QEMU. The preview has no network driver, so the agent does not work in it.

| Eve on the PC | The original desktop on the new kernel, in QEMU |
|---|---|
| ![The Eve desktop on the PC](../docs/art/phase8-desktop.jpg) | ![The TempleOS 5.03 desktop, compiled at boot by the Rust compiler](../docs/screenshots/2026-12-16-195237-preview-stock-live-adam.png) |

## Try it

Download `TempleOS-preview.zip` from [Releases](https://github.com/tribaxat/templeos-rs/releases) and unpack it. The preview has no disk driver, so it cannot save to your disks. Everything you save is lost at power-off.

### In QEMU (recommended)

You need [QEMU](https://www.qemu.org/download/). The Windows installer includes the UEFI firmware. In PowerShell, in the folder with the image:

```powershell
& "C:\Program Files\qemu\qemu-system-x86_64.exe" -m 2G -smp 2 -cpu max -nic none -drive "if=pflash,format=raw,readonly=on,file=C:\Program Files\qemu\share\edk2-x86_64-code.fd" -drive "format=raw,file=TempleOS-preview.img"
```

On Linux use `qemu-system-x86_64` with the same options and the path of your distribution's OVMF firmware. Only Windows has been tested.

Press <kbd>E</kbd> at the menu. <kbd>Super</kbd>+<kbd>Space</kbd> opens the launcher and <kbd>Super</kbd>+<kbd>K</kbd> lists all keys. QEMU emulates a PS/2 keyboard and mouse, so the note `USB input` `Off` is expected.

### On a real PC

A local build of the same source has run on **one** PC so far. The download itself has run in QEMU only. Treat any other machine as an experiment.

> [!WARNING]
> If Windows on this PC uses BitLocker or device encryption, save the recovery key first. Changing Secure Boot can make Windows ask for it. For extra safety, unplug the internal drives.

1. Write `TempleOS-preview.img` to an empty USB stick, for example with Rufus. **This erases the stick.** Check that you picked the right drive.
2. In the firmware settings, turn Secure Boot off. If there is a setting for the IOMMU (AMD-Vi), turn it on.
3. Start the PC from the stick and press <kbd>E</kbd>.

The image takes USB keyboards and mice from one controller only, the one of the AMD B550 chipset (`1022:43ee`). On other machines the desktop can appear while the keyboard and mouse do not respond. On a B550 board, try the other USB ports, because some belong to the processor. Otherwise hold the power button to leave.

## What is confirmed

| | Real PC | QEMU |
|---|---|---|
| Boots to the Eve desktop | ✅ | ✅ |
| Keyboard and mouse | ✅ USB, one controller | ✅ PS/2 and USB |
| Windows, terminal, task manager, system log | ✅ | ✅ |
| Leaves attached disks unchanged | Not measured. The image has no disk driver | ✅ compared by SHA-256 |
| Original HolyC desktop and programs | Not tried | ✅ development build |
| Install to a disk and start from it | Not tried | ✅ NVMe |
| Network, agent, building applications | Not tried | ✅ |
| Sound | Not tried | ✅ |
| Intel PCs, laptops, other AMD boards | Not tried | |

The PC: Gigabyte B550 AORUS ELITE V2, Ryzen 7 5700X, GeForce RTX 3090. The person at the keyboard reported the result and took the photos. No log was recorded.

## How it was made

The port began on 6 December 2026 and ran on real hardware 17 days later. It was also a test of an AI development setup: Claude and Codex agents wrote the code from Terry's source, a person made the decisions, and tests compared the result with the original system running in QEMU. The setup is part of this repository.

- [The full story of 5.1](../docs/TempleOS-5.1.md): the process, the AI setup and the first boots
- [Implementation plan](../docs/Implementation-Plan.md) with the evidence for each phase
- [Agent setup](../docs/AI-Setup.md) and [coordination rules](../docs/Coordination-Policy.md)
- [Architecture](../docs/Architecture.md), [layout](../docs/Layout.md) and [build commands](../docs/Commands.md)

## Licence

The project's own code is in the public domain, like TempleOS itself. See [LICENSE](../LICENSE). The images also contain libraries and fonts under their own licences, listed in [THIRD-PARTY-LICENSES.txt](../THIRD-PARTY-LICENSES.txt). The banner is a redraw of the header of templeos.org.
