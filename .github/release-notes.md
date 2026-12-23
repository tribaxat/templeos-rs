The first preview of TempleOS 5.1: the Eve desktop on a kernel written in Rust. It is a homage to Terry A. Davis, whose last version is 5.03. It is an independent continuation, not an official release.

**Try it in QEMU first.** The [project page](https://github.com/tribaxat/templeos-rs#try-it) has the command and the steps for a USB stick.

- The image has no disk driver, so it cannot save to your disks. Everything you save is lost at power-off.
- Runs in QEMU. A local build of the same source has run on one real PC, with a Gigabyte B550 AORUS ELITE V2 board and a Ryzen 7 5700X.
- USB keyboards and mice work only on the AMD B550 chipset's controller, with the IOMMU turned on.
- No network, sound, agent or installer in this image. The original HolyC desktop is not in it either.

Writing the image to a USB stick erases the stick. If your PC uses BitLocker or device encryption, save the recovery key before you change Secure Boot.

`SHA256SUMS.txt` lists the checksums of the image and the archive.
