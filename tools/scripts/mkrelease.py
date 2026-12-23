"""Build target/TempleOS.img, a raw GPT boot medium for QEMU (AD27).

Usage: py -I tools/scripts/mkrelease.py [--look-only]

--look-only builds target/TempleOS-look.img instead, the Phase 8 preview (D41): Try Eve without
Install. Its kernel and selector are built without KERNEL_NVME, so they claim no disk controller and
write no disk. Its kernel drives one USB controller of PREVIEW, for keyboards and mice, and only
behind an AMD IOMMU (#808). tools/scripts/test_preview.py checks both in QEMU.
"""
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import tomllib
import uuid

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import check_install
import mksdk
import notices
import run_kernel

ROOT = HERE.parent.parent
TARGET = ROOT / 'target'
OUTPUT = TARGET / 'TempleOS.img'
BLK, START = 512, 2048
SECTORS = 128 * 2048
BLOCKS = START + SECTORS + 2048
RESERVED, FAT = 32, 2048  # Two FATs, each large enough even for SECTORS entries.
DATA = START + RESERVED + 2 * FAT
CLUSTERS = START + SECTORS - DATA
# The preview's USB controllers: the B550 chipset's, and QEMU's so that the same image can be tested.
PREVIEW = {'KERNEL_USB': 'qemu', 'KERNEL_USB_ALLOW': '1022:43ee:00,1b36:000d:01', 'KERNEL_IOMMU': 'qemu',
           'KERNEL_IOMMU_UNIT': 'amd'}


def write_disk(f, tree):
    """Write a fresh disk with one FAT32 ESP. Names are fixed 11-byte short names."""
    entries = bytearray(128 * 128)
    entries[:16] = uuid.UUID(check_install.ESP_TYPE).bytes_le
    entries[16:32] = uuid.UUID('81775e88-7c8b-4b10-bbf2-7a663925e637').bytes_le
    struct.pack_into('<QQ', entries, 32, START, START + SECTORS - 1)
    entries[56:76] = 'EFI system'.encode('utf-16-le')
    disk = uuid.UUID('195d6d9c-5c5c-4fd8-9c4c-09739494b168').bytes_le

    def put(lba, data):
        f.seek(lba * BLK)
        f.write(data)

    f.truncate(BLOCKS * BLK)
    for lba, data in mksdk.gpt_tables(BLOCKS, disk, entries).items():
        put(lba, data)

    fat = bytearray(FAT * BLK)
    struct.pack_into('<II', fat, 0, 0x0ffffff8, 0x0fffffff)
    nxt = 2

    def store(item, parent):
        nonlocal nxt
        directory = isinstance(item, dict)
        count = 1 if directory else (len(item) + BLK - 1) // BLK
        first = nxt
        nxt += count
        if not count or nxt > CLUSTERS + 2:
            raise ValueError('empty file or release ESP full')
        for c in range(first, nxt):
            struct.pack_into('<I', fat, c * 4, c + 1 if c + 1 < nxt else 0x0fffffff)
        if directory:
            data = bytearray()

            def entry(name, cluster, size=0):
                if len(name) != 11 or len(data) >= BLK:
                    raise ValueError('invalid short name or directory full')
                data.extend(struct.pack('<11sB8xH4xHI', name, 0x20 if size else 0x10,
                                        cluster >> 16, cluster & 65535, size))

            if parent:
                entry(b'.          ', first)
                entry(b'..         ', 0 if parent == 2 else parent)
            for name, child in item.items():
                entry(name, store(child, first), 0 if isinstance(child, dict) else len(child))
        else:
            data = item
        put(DATA + first - 2, data)
        return first

    store(tree, 0)
    put(START + RESERVED, fat)
    put(START + RESERVED + FAT, fat)
    boot = bytearray(BLK)
    boot[:11] = b'\xeb\x58\x90MSWIN4.1'
    struct.pack_into('<HBHBHHBHHHIIIHHIHH', boot, 11, BLK, 1, RESERVED, 2, 0, 0, 0xf8,
                     0, 63, 255, START, SECTORS, FAT, 0, 0, 2, 1, 6)
    struct.pack_into('<BxBI11s8s', boot, 64, 0x80, 0x29, 0x544f5331, b'NO NAME    ', b'FAT32   ')
    boot[510:] = b'\x55\xaa'
    info = bytearray(BLK)
    info[:4] = b'RRaA'
    struct.pack_into('<4sII', info, 484, b'rrAa', CLUSTERS + 2 - nxt, 0xffffffff)
    info[510:] = b'\x55\xaa'
    for offset in (0, 6):
        put(START + offset, boot + info)


def build(*, bundle=None, look=False):
    """Use the default session, or the RAM disk of a staged distribution."""
    TARGET.mkdir(exist_ok=True)
    output = bundle / 'Boot.img' if bundle else OUTPUT.with_name('TempleOS-look.img') if look else OUTPUT
    if (TARGET.resolve() != TARGET or not output.resolve().is_relative_to(TARGET)
            or output.is_symlink() or (output.exists() and not output.is_file())):
        raise SystemExit('refused redirected target or non-file output')
    env = {k: v for k, v in os.environ.items() if not k.startswith('KERNEL_')}
    env['KERNEL_PRIVATE_MAP'] = '1'
    env.update(PREVIEW if look else {'KERNEL_NVME': 'qemu', 'KERNEL_USB': 'qemu'})
    env.setdefault('SOURCE_DATE_EPOCH', '1767225600')
    arch = 'x86_64-unknown-uefi'
    fonts = ROOT / 'tools/fonts'
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        # Keep Cargo's final and intermediate files, rustc temps and mkimage's session overlay together.
        env.update(CARGO_TARGET_DIR=tmp, CARGO_BUILD_BUILD_DIR=tmp, TMPDIR=tmp, TEMP=tmp, TMP=tmp)
        # Cargo takes encoded flags before RUSTFLAGS and all target/build configuration.
        # Keep the checked-in UEFI flags and disable path-dependent PDB IDs for both binaries.
        with (ROOT / '.cargo/config.toml').open('rb') as f:
            flags = tomllib.load(f)['target'][arch]['rustflags']
        cargo_env = dict(env, CARGO_ENCODED_RUSTFLAGS='\x1f'.join([*flags, '-Clink-arg=/DEBUG:NONE']))
        subprocess.run([run_kernel.cargo(), 'build', '--locked', '--offline', '--release',
                        '--target', arch, '-p', 'kernel', '-p', 'select'], cwd=ROOT, env=cargo_env, check=True)
        release = Path(tmp) / arch / 'release'
        if bundle is None:
            ram = Path(tmp) / 'TempleOS.IMG'
            tree = env.get('TOS_TREE') or ROOT / 'extracted/TempleOS'
            for key in ('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_BUILD_RUSTFLAGS'):
                env.pop(key, None)
            env['CARGO_NET_OFFLINE'] = 'true'
            subprocess.run([sys.executable, '-I', HERE / 'mkimage.py', '--look' if look else '--live', ram, tree,
                            ROOT / 'patches'], cwd=ROOT, env=env, check=True)
        else:
            ram = bundle / 'TempleOS.IMG'
        kernel = release / 'kernel.efi'
        if kernel.stat().st_size > check_install.KERNEL_MAX or ram.stat().st_size > check_install.IMAGE_MAX:
            raise SystemExit('kernel or RAM disk exceeds AD19 slot limits')
        image = Path(tmp) / 'release.img'
        selector = release / 'select.efi'
        tos = {b'KERNEL  EFI': kernel.read_bytes(), b'PROFILE TXT': b'modern\n'}
        root = {b'EFI        ': {b'BOOT       ': {b'BOOTX64 EFI': selector.read_bytes()}, b'TOS        ': tos}}
        root[b'FONTS      '] = {b'SANS    TTF': (fonts / 'Sans.TTF').read_bytes(),
                               b'MONO    TTF': (fonts / 'Mono.TTF').read_bytes()}
        root[b'LICENSESTXT'] = notices.FILE.read_bytes()   # readable on any PC, unlike the RAM disk's copy
        root[b'TEMPLEOSIMG'] = ram.read_bytes()
        with image.open('xb') as f:
            write_disk(f, root)
        image.replace(output)
    if bundle is None:
        print(output)


if __name__ == '__main__':
    if sys.argv[1:] not in ([], ['--look-only']):
        raise SystemExit(__doc__)
    notices.check(offline=True)
    build(look=len(sys.argv) == 2)
