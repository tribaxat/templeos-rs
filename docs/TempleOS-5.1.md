# TempleOS 5.1

This page tells what TempleOS 5.1 is, how it was made and what has been shown to work. The [project page](../.github/README.md) has the short version and the steps to try it.

## A homage

TempleOS is the work of one person. Terry A. Davis (1969–2018) wrote its kernel, its language HolyC, the compiler, the editor, the graphics library and its programs, and gave all of it to the public domain. Version 5.03 is the last one he made, and it is the source of this project. His files are never changed here. A small set of [patches](../patches/) replaces what depended on old video hardware.

The version number 5.1 is this project's own. The original desktop still calls itself 5.03, because that is what it is.

## What 5.1 is

The system has two parts that share one kernel.

| Part | What it is | Where it runs |
|---|---|---|
| Compatibility desktop | Terry's own HolyC desktop, compiled at every boot by a HolyC compiler written in Rust | QEMU, in a development build |
| Eve | A new desktop with protected applications, a terminal, an editor, files, settings and an AI agent | QEMU, and as a preview on one PC |

The kernel, the drivers and the compiler are written in Rust for this project. Approved libraries supply the UEFI calls, encryption, fonts and drawing. The [decisions](RustPort-Plan.md#10-decisions) say why.

The downloadable preview holds Eve with its basic applications. It has no driver for disks, network or sound.

## How it was made

The first commit is from 6 December 2026. On 23 December the system ran on a real PC with a working keyboard and mouse. By then the project had 502 merged pull requests, about 180,000 lines of Rust, part of them generated, and 105 test scripts.

1. **Take the original apart.** The 5.03 disc was unpacked into its 651 files, and the formats, kernel and compiler were [written down](reverse-engineering/README.md).
2. **Ask the original.** The untouched 5.03 system runs in QEMU as a reference. When the source left a question open, a small program was run there and its output recorded.
3. **Compiler, then kernel.** The HolyC compiler came first, because Terry's desktop compiles itself at each start. The same test programs run on both systems and must print the same bytes.
4. **Drivers.** Several processor cores, NVMe, SATA, USB and sound, each against QEMU's devices.
5. **Eve.** Protected processes, windows, a network stack, the agent, and a compiler that runs inside the system.
6. **Real hardware.** Last, and with the least power over the machine that still shows a desktop.

The [implementation plan](Implementation-Plan.md) has the evidence for every phase, and [screenshots](screenshots/README.md) show the progress by date.

## The AI development setup

The project was also a test of how far coding agents can carry a large system. Claude and Codex agents wrote the code, the tests and most of the documents. A person set the goals, made the decisions, approved risks and did every boot on real hardware. The setup is part of the repository.

| Part | Purpose |
|---|---|
| [Project rules](../AGENTS.md) and nested guides | Every agent starts with the same decisions and limits. Each directory adds only what applies there |
| [Skills](../.agents/skills/) | Fixed procedures for frequent work, such as choosing tests or reviewing a change |
| [Guards](AI-Setup.md#workstation-checks) | Scripts refuse access to private files, dangerous Git commands and writes to physical disks. They reduce mistakes and are no complete barrier |
| [Independent review](../.agents/skills/templeos-review-change/SKILL.md) | High-impact changes are read by an agent that did not write them |
| Local tests | Changes merge after the tests chosen for them pass. Kernel changes also start the system in QEMU |

## The first real PC

| Part | Model |
|---|---|
| Board | Gigabyte B550 AORUS ELITE V2 |
| Processor | AMD Ryzen 7 5700X |
| Graphics | NVIDIA GeForce RTX 3090, through the picture the firmware sets up |
| Input | USB keyboard and mouse on the chipset's controller, `1022:43ee` |
| Disk | One NVMe SSD, installed and not used |

The preview was built to limit what it can do to the machine. It has no disk driver. The USB controller works behind the processor's IOMMU, which limits the memory it can reach. If that protection cannot be set up, USB stays off.

There were three boots on 23 December 2026:

1. **The desktop appeared, and the keyboard and mouse did not work.** The driver refused both ports, probably because it checked them before their reset had ended.
2. **The keyboard, the mouse buttons and the wheel worked, but the pointer stood still.** The mouse reports movement in its own format, which QEMU's mouse does not do.
3. **Everything worked.** The driver now reads from the mouse where its movement is.

| | |
|---|---|
| ![Terminal on the PC](art/phase8-terminal.jpg) | ![USB status on the PC, second boot](art/phase8-usb.jpg) |
| 19:22, the desktop and terminal appear | 20:40, second boot: the keyboard and mouse report in |
| ![Clean desktop on the PC](art/phase8-desktop.jpg) | ![Windows and key list on the PC](art/phase8-windows.jpg) |
| 21:29, third boot: the keyboard and mouse work | 21:31, task manager, system log and key list |

The photos are cropped and straightened to the screen. The [USB record](P7-USB-Runtime.md#the-look-only-preview-808) has the technical details.

## What is not confirmed

- **Any other PC.** One machine is not hardware support. Its result came from the person using it and from photos, without a log.
- **The SSD's contents.** The image has no disk driver, and in QEMU the attached disks stayed identical bit for bit. The disk of the PC itself was not compared before and after.
- **Unplugging devices** with the final image.
- **Installing to a real disk, network, sound and the agent on real hardware.** They run in QEMU only.
- **The original HolyC desktop on real hardware.**

## Download and build

The [release workflow](../.github/workflows/release.yml) builds the preview from the source and the original disc and attaches it to a draft release. The [commands](Commands.md#release-workflow) explain how to start it. The image that ran on the PC has this SHA-256:

```text
529f537736f2a72773d210c638cec3a10ba63b5a4e4ecab9d1cfba91500f7835
```

On the same Windows computer, a fresh copy of `a8028cbc` and a newly downloaded disc give the same bytes.

The [first build on GitHub](https://github.com/tribaxat/templeos-rs/actions/runs/51439885315), from `07eee194`, has other bytes:

```text
13b5ea80112e3b83be7a83ebbf0d10da3b5089c106390cfba7d516d52fd92303
```

The programs contain folder names of the computer that built them, and these differ. That is the likely reason, but it was not shown to explain every difference. The GitHub image passed all five machines of the preview test in QEMU on 23 December 2026. It has not run on a real PC.
