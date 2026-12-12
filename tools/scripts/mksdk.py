"""Build and check the AD17 SDK volume (docs/AD17-SDK.md).

Usage:
  py -I tools/scripts/mksdk.py build <stage-dir> <out.img> [--pins <file>]
  py -I tools/scripts/mksdk.py check <img> [--expect <manifest>]

build writes a GPT disk image with one partition at block 2048 that holds a RedSea file
system formatted in place: every file of <stage-dir>, and Manifest.TXT at the root, which
lists each of them as `<sha256> <size> <path>` (klib::sdk has the format), after the lines
of the pins file as `# ` comments. Same inputs give the same bytes: the entries are sorted,
every date and the volume's id are DATE, and the GUIDs are fixed. It also writes
<out.img>.manifest, a copy of Manifest.TXT.

check reads the image with code of its own (GPT header, RedSea directories, no klib),
recomputes every file's size and SHA-256, and exits 1 if a file differs from Manifest.TXT,
is missing from it or is listed but absent. With --expect it also compares Manifest.TXT
with <manifest> byte for byte; tools/sdk/Manifest.TXT is the pinned SDK's.

Image paths must be regular files under target/ of this checkout; a device is refused.
"""
import hashlib
import os
import struct
import sys
import time
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import redsea_mkiso     # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
BLK = 512
START = 2048
MANIFEST = 'Manifest.TXT'
MAGIC = 'TempleOS SDK 1'
# The pinned nightly's date, for every directory entry and the volume's id.
DATE = redsea_mkiso.now_cdate(time.strptime('2026-10-19', '%Y-%m-%d'))
# 3E1C6B52-8F0A-4D59-9C77-5D4B2A7E0517, in on-disk byte order; any type that is not the
# journal's or AD19's is mounted as a RedSea drive when its boot block is one.
TYPE = bytes.fromhex('526b1c3e0a8f594d9c775d4b2a7e0517')
DISK_GUID = bytes([0x5D]) * 16
PART_GUID = bytes([0x5E]) * 16


def image_path(p):
    """Refuses anything but a file under target/ of this checkout (never a device)."""
    full = os.path.realpath(p)
    target = os.path.realpath(os.path.join(ROOT, 'target'))
    try:
        inside = os.path.commonpath([full, target]) == target
    except ValueError:   # another drive
        inside = False
    if not inside or full.startswith('\\\\.\\'):
        raise SystemExit(f'refused: {p} is not under target/')
    if os.path.exists(full) and not os.path.isfile(full):
        raise SystemExit(f'refused: {p} is not a regular file')
    return full


def files(tree, prefix=''):
    """(path, content) of every file of a redsea_mkiso.scan tree."""
    for name, x in tree:
        if isinstance(x, list):
            yield from files(x, prefix + name + '/')
        else:
            yield prefix + name, x


def manifest(tree, pins=b''):
    lines = [MAGIC] + ['# ' + p for p in pins.decode('ascii').splitlines() if p.strip()]
    for path, data in sorted(files(tree)):
        lines.append(f'{hashlib.sha256(data).hexdigest()} {len(data)} {path}')
    return ('\n'.join(lines) + '\n').encode('ascii')


def gpt(blocks, parts):
    """Protective MBR and both GPT copies of a disk of `blocks` blocks with the partitions
    `parts`, (first, last) pairs. The SDK has one; test_sdk.py builds a disk with ten."""
    assert len(parts) <= 128   # the entry array's size in the headers
    arr = bytearray(128 * 128)
    for i, (first, last) in enumerate(parts):
        guid = PART_GUID[:15] + bytes([PART_GUID[15] + i])
        arr[i * 128:i * 128 + 48] = TYPE + guid + struct.pack('<QQ', first, last)
        arr[i * 128 + 56:i * 128 + 62] = 'SDK'.encode('utf-16-le')
    return gpt_tables(blocks, DISK_GUID, arr)


def gpt_tables(blocks, disk_guid, arr):
    """Protective MBR and mirrored headers and arrays for 128 GPT entries."""
    if len(disk_guid) != 16 or len(arr) != 128 * 128 or blocks < 68:
        raise ValueError('invalid GPT geometry')
    crc = zlib.crc32(arr)
    mbr = bytearray(BLK)
    mbr[446 + 4] = 0xEE
    mbr[446 + 8:446 + 16] = struct.pack('<II', 1, min(blocks - 1, 0xFFFFFFFF))
    mbr[510:512] = b'\x55\xaa'
    out = {0: bytes(mbr)}
    for lba, alt, alba in [(1, blocks - 1, 2), (blocks - 1, 1, blocks - 33)]:
        h = bytearray(BLK)
        h[:8] = b'EFI PART'
        h[8:16] = struct.pack('<II', 0x00010000, 92)
        h[24:56] = struct.pack('<QQQQ', lba, alt, 34, blocks - 34)
        h[56:72] = disk_guid
        h[72:92] = struct.pack('<QIII', alba, 128, 128, crc)
        h[16:20] = struct.pack('<I', zlib.crc32(bytes(h[:92])))
        out[lba] = bytes(h)
        out[alba] = bytes(arr)
    return out


def build(stage, out, pins=b''):
    tree = redsea_mkiso.scan(stage)
    if any(name == MANIFEST for name, _ in tree):
        raise SystemExit(f'{stage} already holds {MANIFEST}')
    text = manifest(tree, pins)
    tree = sorted(tree + [(MANIFEST, text)], key=lambda e: e[0])
    vol, _ = redsea_mkiso.build_volume(tree, START, date=DATE)
    last = START + len(vol) // BLK - 1
    blocks = (last + 1 + 33 + 2047) // 2048 * 2048   # the backup GPT, whole MiB
    with open(out, 'wb') as f:
        f.truncate(blocks * BLK)
        for lba, data in sorted(gpt(blocks, [(START, last)]).items()):
            f.seek(lba * BLK)
            f.write(data)
        f.seek(START * BLK)
        f.write(vol)
    with open(out + '.manifest', 'wb') as f:
        f.write(text)
    print(f'{out}: {blocks * BLK} bytes, {len(list(files(tree))) - 1} files, '
          f'volume {len(vol)} bytes, sha256 {sha256_file(out)}')


def sha256_file(p):
    h = hashlib.sha256()
    with open(p, 'rb') as f:
        for b in iter(lambda: f.read(1 << 20), b''):
            h.update(b)
    return h.hexdigest()


def read_volume(f):
    """{path: (first block, size)} of every file of the first partition's RedSea volume."""
    f.seek(BLK)
    h = f.read(BLK)
    assert h[:8] == b'EFI PART', 'no GPT header'
    entries, = struct.unpack_from('<Q', h, 72)
    f.seek(entries * BLK)
    first, = struct.unpack_from('<Q', f.read(128), 32)
    f.seek(first * BLK)
    boot = f.read(BLK)
    assert boot[3] == 0x88 and boot[510:] == b'\x55\xaa', 'no RedSea boot block'
    root, = struct.unpack_from('<q', boot, 24)
    f.seek(root * BLK)
    root_size, = struct.unpack_from('<q', f.read(64), 48)
    out = {}

    def walk(clus, size, prefix, depth):
        assert depth < 16, 'directories nested too deep'
        f.seek(clus * BLK)
        d = f.read(size)
        for i in range(128, len(d), 64):   # entries 0 and 1 are '.' and '..'
            attr, = struct.unpack_from('<H', d, i)
            name = d[i + 2:i + 40].split(b'\0')[0].decode('latin-1')
            if not name:
                break
            c, s = struct.unpack_from('<qq', d, i + 40)
            if attr & redsea_mkiso.ATTR_DIR:
                walk(c, s, prefix + name + '/', depth + 1)
            else:
                out[prefix + name] = (c, s)

    walk(root, root_size, '', 0)
    return out


def check(img, expect=None):
    ok = True
    with open(img, 'rb') as f:
        vol = read_volume(f)
        if MANIFEST not in vol:
            print(f'no {MANIFEST}')
            return False
        c, s = vol.pop(MANIFEST)
        f.seek(c * BLK)
        text = f.read(s)
        lines = text.decode('ascii').split('\n')
        assert lines[0] == MAGIC and lines[-1] == '', 'bad manifest'
        listed = [ln.split(' ', 2) for ln in lines[1:-1] if not ln.startswith('#')]
        for sha, size, path in listed:
            if path not in vol:
                print(f'{path}: missing')
                ok = False
                continue
            c, s = vol.pop(path)
            h = hashlib.sha256()
            left = s
            if s:   # an empty file has no block (clus -1)
                f.seek(c * BLK)
            while left:
                b = f.read(min(left, 1 << 20))
                assert b, 'image ends inside a file'
                h.update(b)
                left -= len(b)
            if s != int(size) or h.hexdigest() != sha:
                print(f'{path}: size {s} sha256 {h.hexdigest()}, manifest {size} {sha}')
                ok = False
        for path in sorted(vol):
            print(f'{path}: not in the manifest')
            ok = False
    if expect is not None:
        with open(expect, 'rb') as f:
            if f.read() != text:
                print(f'{MANIFEST} differs from {expect}')
                ok = False
    print(f'{img}: {len(listed)} files, ' + ('check ok' if ok else 'check failed'))
    return ok


def opt(a, name):
    if name in a:
        i = a.index(name)
        v = a[i + 1]
        del a[i:i + 2]
        return v
    return None


if __name__ == '__main__':
    a = sys.argv[1:]
    if a[:1] == ['build']:
        pins = opt(a, '--pins')
        if len(a) != 3:
            raise SystemExit(__doc__)
        p = b''
        if pins:
            with open(pins, 'rb') as f:
                p = f.read()
        build(a[1], image_path(a[2]), p)
    elif a[:1] == ['check']:
        expect = opt(a, '--expect')
        if len(a) != 2:
            raise SystemExit(__doc__)
        sys.exit(0 if check(image_path(a[1]), expect) else 1)
    else:
        raise SystemExit(__doc__)
