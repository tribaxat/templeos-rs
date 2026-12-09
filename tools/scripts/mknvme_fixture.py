"""The disposable NVMe disk image of the #24 fixture (docs/P7-DMA-Integration.md).

Usage:
  py -I tools/scripts/mknvme_fixture.py make <out.img>
  py -I tools/scripts/mknvme_fixture.py make-corrupt <out.img>
  py -I tools/scripts/mknvme_fixture.py check <img> <text>

make writes a 64 MiB image file: a protective MBR, primary and backup GPT headers and
entry arrays written here with zlib's CRC32, independently of klib::gpt, a non-RedSea
partition 1 at blocks 64-127, and partition 2 at blocks 2048-67583 holding a RedSea file
system formatted in place (redsea_mkiso.build_volume) with Fixture.TXT. It also writes
<out.img>.outside, the SHA-256 of every byte outside partition 2.

make-corrupt writes the same image with the CRCs of both GPT headers broken, so no copy
of the table is valid and nothing may be mounted. (OVMF repairs an image with only one
bad copy from the other before the kernel runs, so a degraded table cannot reach the
kernel through QEMU.)

check exits 0 when every byte outside partition 2 still has that hash and partition 2
holds <text>, which a guest wrote to a file; otherwise it prints what differs and exits 1.
The image path must be a regular file under target/; a device or any other path is refused.
"""
import hashlib
import os
import struct
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import redsea_mkiso     # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
BLK = 512
BLOCKS = 64 * 1024 * 1024 // BLK
P1 = (64, 127)
P2 = (2048, 2048 + 65536 - 1)
FIXTURE = b'P7 NVMe fixture: read from partition 2\n'


def image_path(p):
    """Refuses anything but a file under target/ of this checkout (never a device)."""
    full = os.path.realpath(p)
    target = os.path.realpath(os.path.join(ROOT, 'target'))
    if os.path.commonpath([full, target]) != target or full.startswith('\\\\.\\'):
        raise SystemExit(f'refused: {p} is not under target/')
    if os.path.exists(full) and not os.path.isfile(full):
        raise SystemExit(f'refused: {p} is not a regular file')
    return full


def gpt(disk):
    last = BLOCKS - 1
    arr = bytearray(128 * 128)
    for i, ((s, e), t) in enumerate([(P1, 0x11), (P2, 0x22)]):
        en = memoryview(arr)[i * 128:(i + 1) * 128]
        en[:16] = bytes([t]) * 16                      # type GUID
        en[16:32] = bytes([0x40 + i]) * 16             # unique GUID
        en[32:48] = struct.pack('<QQ', s, e)
    crc = zlib.crc32(arr)
    mbr = bytearray(BLK)
    mbr[446 + 4] = 0xEE
    mbr[446 + 8:446 + 16] = struct.pack('<II', 1, min(last, 0xFFFFFFFF))
    mbr[510:512] = b'\x55\xaa'
    disk[:BLK] = mbr
    for lba, alt, alba in [(1, last, 2), (last, 1, last - 32)]:
        disk[alba * BLK:alba * BLK + len(arr)] = arr
        h = bytearray(BLK)
        h[:8] = b'EFI PART'
        h[8:16] = struct.pack('<II', 0x00010000, 92)
        h[24:56] = struct.pack('<QQQQ', lba, alt, 34, last - 33)
        h[56:72] = bytes([0xD1]) * 16                  # disk GUID
        h[72:92] = struct.pack('<QIII', alba, 128, 128, crc)
        h[16:20] = struct.pack('<I', zlib.crc32(bytes(h[:92])))
        disk[lba * BLK:(lba + 1) * BLK] = h


def outside(disk):
    h = hashlib.sha256()
    h.update(disk[:P2[0] * BLK])
    h.update(disk[(P2[1] + 1) * BLK:])
    return h.hexdigest()


def make(out, corrupt=False):
    disk = bytearray(BLOCKS * BLK)
    gpt(disk)
    if corrupt:
        for lba in (1, BLOCKS - 1):
            disk[lba * BLK + 16] ^= 0xFF   # the header's CRC32
    size = P2[1] - P2[0] + 1
    vol, _ = redsea_mkiso.build_volume([('Fixture.TXT', FIXTURE)], P2[0], size // 2)
    assert len(vol) <= size * BLK
    disk[P2[0] * BLK:P2[0] * BLK + len(vol)] = vol
    with open(out, 'wb') as f:
        f.write(disk)
    with open(out + '.outside', 'w', newline='\n') as f:
        f.write(outside(disk) + '\n')
    print(f'{out}: {BLOCKS} blocks, partition 2 at {P2[0]}-{P2[1]}, outside {outside(disk)}')


def check(img, text):
    with open(img, 'rb') as f:
        disk = f.read()
    with open(img + '.outside') as f:
        want = f.read().strip()
    ok = True
    if outside(disk) != want:
        print('changed outside partition 2')
        ok = False
    if text.encode() not in disk[P2[0] * BLK:(P2[1] + 1) * BLK]:
        print(f'{text!r} not in partition 2')
        ok = False
    print('fixture check ok' if ok else 'fixture check failed')
    return ok


if __name__ == '__main__':
    a = sys.argv[1:]
    if a[:1] == ['make'] and len(a) == 2:
        make(image_path(a[1]))
    elif a[:1] == ['make-corrupt'] and len(a) == 2:
        make(image_path(a[1]), corrupt=True)
    elif a[:1] == ['check'] and len(a) == 3:
        sys.exit(0 if check(image_path(a[1]), a[2]) else 1)
    else:
        raise SystemExit(__doc__)
