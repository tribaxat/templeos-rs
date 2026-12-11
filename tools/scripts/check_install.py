"""Reads an installed NVMe image (docs/P7-Install.md) independently of the Rust code that wrote it.

Usage:
  py -I tools/scripts/check_install.py check <img> <BOOTX64.EFI> <TempleOS.IMG> [data-out-dir]
  py -I tools/scripts/check_install.py state <img>

check verifies the protective MBR, both GPT headers and entry arrays (zlib's CRC32), the three
partitions (EFI system type, the project's RedSea data type, then the AD8 journal type, whose
first block must be all zero: no transaction left to replay), the FAT32 boot sector, reads
\\EFI\\BOOT\\BOOTX64.EFI and \\TEMPLEOS.IMG through the FAT and compares them with the given files
(BOOTX64.EFI must be byte-identical; TEMPLEOS.IMG must have the same size and is reported with the
number of 512-byte blocks that differ, since the installer copies drive B as the running system has
it), checks that \\PROFILE.TXT, \\FONTS\\SANS.TTF and \\FONTS\\MONO.TTF are byte-identical to
EFI/TOS/PROFILE.TXT, Fonts/Sans.TTF and Fonts/Mono.TTF of the volume BOOTX64.EFI lies on, or absent
where the volume lacks them, and checks the RedSea boot block of the data partition. With
data-out-dir the data partition's files are extracted there (redsea_extract.walk). Exits 1 on the
first failed check.

state prints "installed" when LBA 0 has the protective MBR's signature, and "blank" when it has none,
which is what the kernel's NVMe driver treats as a blank disk the installer may write; it also says
which GPT copies are valid. Exit 0 either way.

The image path must be a regular file under target/.
"""
import hashlib
import os
import struct
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mknvme_fixture   # noqa: E402
import redsea_extract   # noqa: E402

BLK = 512
ESP_TYPE = 'c12a7328-f81f-11d2-ba4b-00a0c93ec93b'
DATA_TYPE = 'e124aedc-6858-4106-96d9-5db68fafdb4c'
JOURNAL_TYPE = '813610ab-182b-41a9-a0ba-9d3018503091'


def guid(b):
    a, b2, c = struct.unpack_from('<IHH', b)
    return f'{a:08x}-{b2:04x}-{c:04x}-{b[8:10].hex()}-{b[10:16].hex()}'


def fail(msg):
    raise SystemExit(f'check failed: {msg}')


def header(f, lba, last):
    f.seek(lba * BLK)
    h = f.read(BLK)
    if h[:8] != b'EFI PART':
        return None
    size = struct.unpack_from('<I', h, 12)[0]
    crc = struct.unpack_from('<I', h, 16)[0]
    if size != 92 or zlib.crc32(h[:16] + b'\0' * 4 + h[20:92]) != crc:
        return None
    my, alt, first, lastu = struct.unpack_from('<QQQQ', h, 24)
    alba, n, esize, acrc = struct.unpack_from('<QIII', h, 72)
    if my != lba or esize != 128 or n * esize > 1 << 20:
        return None
    f.seek(alba * BLK)
    arr = f.read(n * esize)
    if zlib.crc32(arr) != acrc:
        return None
    parts = []
    for i in range(n):
        e = arr[i * 128:(i + 1) * 128]
        if any(e[:16]):
            parts.append((guid(e[:16]), *struct.unpack_from('<QQ', e, 32)))
    return {'alt': alt, 'first': first, 'last': lastu, 'parts': parts}


def gpt(f, blocks):
    f.seek(0)
    mbr = f.read(BLK)
    return mbr, header(f, 1, blocks - 1), header(f, blocks - 1, blocks - 1)


def fat_read(f, start):
    f.seek(start * BLK)
    bs = f.read(BLK)
    if bs[510:512] != b'\x55\xaa' or bs[82:90] != b'FAT32   ':
        fail('ESP boot sector is not FAT32')
    bps, spc, res, nfat = struct.unpack_from('<HBHB', bs, 11)
    total, fatsz, _, _, root = struct.unpack_from('<IIHHI', bs, 32)
    if bps != BLK or spc != 1 or nfat != 2:
        fail(f'unexpected FAT geometry bps={bps} spc={spc} fats={nfat}')
    data = start + res + nfat * fatsz
    clusters = total - res - nfat * fatsz
    if clusters < 65525:
        fail(f'{clusters} clusters is not FAT32')
    f.seek((start + res) * BLK)
    fat = f.read(fatsz * BLK)
    f.seek((start + res + fatsz) * BLK)
    if f.read(fatsz * BLK) != fat:
        fail('the two FATs differ')

    def chain(c):
        out, seen = bytearray(), set()
        while 2 <= c < 0x0FFFFFF8:
            if c in seen or c >= clusters + 2:
                fail(f'bad cluster chain at {c}')
            seen.add(c)
            f.seek((data + c - 2) * BLK)
            out += f.read(BLK)
            c = struct.unpack_from('<I', fat, c * 4)[0] & 0x0FFFFFFF
        return bytes(out)

    def find(path, optional=False):
        c, size = root, None
        for name in path:
            d = chain(c)
            for i in range(0, len(d), 32):
                e = d[i:i + 32]
                if e[0] == 0:   # an unused entry; a name never found ends in the else below
                    continue
                if e[:11] == name:
                    hi, lo = struct.unpack_from('<H', e, 20)[0], struct.unpack_from('<H', e, 26)[0]
                    c, size = hi << 16 | lo, struct.unpack_from('<I', e, 28)[0]
                    break
            else:
                if optional:
                    return None
                fail(f'{name} not found')
        return chain(c)[:size] if c else b''
    return find


def journal_header(f, start):
    """The first block of the AD8 journal partition: all zero when no transaction is committed."""
    f.seek(start * BLK)
    return f.read(BLK)


def check(img, efi_path, image_path, out=None):
    blocks = os.path.getsize(img) // BLK
    with open(img, 'rb') as f:
        mbr, primary, backup = gpt(f, blocks)
        if mbr[510:512] != b'\x55\xaa' or mbr[446 + 4] != 0xEE:
            fail('no protective MBR')
        if not primary or not backup:
            fail(f'GPT copies valid: primary={bool(primary)} backup={bool(backup)}')
        if primary['parts'] != backup['parts']:
            fail('the GPT copies differ')
        parts = primary['parts']
        print('gpt ok:', parts)
        if [p[0] for p in parts] != [ESP_TYPE, DATA_TYPE, JOURNAL_TYPE]:
            fail(f'partition types {parts}')
        (_, es, ee), (_, ds, de), (_, js, je) = parts
        if es != 2048 or ds != ee + 1 or js != de + 1 or je > primary['last']:
            fail('partition bounds')
        find = fat_read(f, es)
        for path, want_path in (([b'EFI        ', b'BOOT       ', b'BOOTX64 EFI'], efi_path),
                                ([b'TEMPLEOSIMG'], image_path)):
            got = find(path)
            with open(want_path, 'rb') as w:
                want = w.read()
            name = '/'.join(p.decode().strip() for p in path)
            if len(got) != len(want):
                fail(f'{name}: {len(got)} bytes, {len(want)} expected')
            diff = sum(got[i:i + BLK] != want[i:i + BLK] for i in range(0, len(got), BLK))
            print(f'{name}: {len(got)} bytes sha256={hashlib.sha256(got).hexdigest()} '
                  f'blocks differing from {want_path}: {diff}')
            if path[-1] == b'BOOTX64 EFI' and diff:
                fail('BOOTX64.EFI differs')
        # The source's profile to install and fonts, from the volume BOOTX64.EFI was read from.
        vol = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(efi_path))))
        for path, src in (([b'PROFILE TXT'], 'EFI/TOS/PROFILE.TXT'),
                          ([b'FONTS      ', b'SANS    TTF'], 'Fonts/Sans.TTF'),
                          ([b'FONTS      ', b'MONO    TTF'], 'Fonts/Mono.TTF')):
            got = find(path, optional=True)
            want = None
            if os.path.exists(os.path.join(vol, src)):
                with open(os.path.join(vol, src), 'rb') as w:
                    want = w.read()
            name = '/'.join(p.decode().strip() for p in path)
            if got != want:
                fail(f'{name}: {None if got is None else len(got)} bytes, source {src} '
                     f'{None if want is None else len(want)}')
            print(f'{name}: ' + ('absent, as in the source' if got is None else
                                 f'{len(got)} bytes, identical to the source {src}'))
        f.seek(ds * BLK)
        hdr = f.read(BLK)
        drv_offset, sects, root, bitmap = struct.unpack_from('<qqqq', hdr, 8)
        if hdr[3] != 0x88 or hdr[510:] != b'\x55\xaa' or drv_offset != ds or sects != de - ds + 1:
            fail('data partition has no RedSea boot block at its offset')
        print(f'data RedSea ok: drv_offset={drv_offset} sects={sects} root={root} bitmap={bitmap}')
        if journal_header(f, js) != bytes(BLK):
            fail('the journal holds a transaction: the drive was not recovered')
        print(f'journal ok: blocks {js} to {je}, header clear')
        if out:
            f.seek(root * BLK)
            size = struct.unpack_from('<q', f.read(64), 48)[0]
            stats = {'files': 0, 'bytes': 0, 'failed': []}
            redsea_extract.walk(f, root, size, out, stats)
            print(f"data files: {stats['files']} extracted to {out}")
    print('install check ok')


def state(img):
    blocks = os.path.getsize(img) // BLK
    with open(img, 'rb') as f:
        mbr, primary, backup = gpt(f, blocks)
    print('installed' if mbr[510:512] == b'\x55\xaa' else 'blank',
          f'primary_gpt={bool(primary)} backup_gpt={bool(backup)}')


if __name__ == '__main__':
    a = sys.argv[1:]
    if a[:1] == ['check'] and len(a) in (4, 5):
        check(mknvme_fixture.image_path(a[1]), a[2], a[3], a[4] if len(a) == 5 else None)
    elif a[:1] == ['state'] and len(a) == 2:
        state(mknvme_fixture.image_path(a[1]))
    else:
        raise SystemExit(__doc__)
