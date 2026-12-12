"""Reads and writes installed NVMe images (docs/P7-Install.md, docs/AD19-Update.md) independently of the Rust code.

Usage:
  py -I tools/scripts/check_install.py check <img> <source-kernel> <TempleOS.IMG> [data-out-dir]
  py -I tools/scripts/check_install.py state <img>
  py -I tools/scripts/check_install.py slots <img>
  py -I tools/scripts/check_install.py record <img>
  py -I tools/scripts/check_install.py write-slot <img> <a|b> <kernel> <image> [manifest signature]
  py -I tools/scripts/check_install.py write-slot <img> <a|b> zero
  py -I tools/scripts/check_install.py flip <img> <a|b> <byte offset in the slot>
  py -I tools/scripts/check_install.py write-record <img> <0|1> zero
  py -I tools/scripts/check_install.py write-record <img> <0|1> [torn=N] [field=value ...]

Pass the source kernel in its original ESP directory. For direct boots use EFI/BOOT/BOOTX64.EFI
with the selector at EFI/TOS/SELECT.EFI. For AD28 live media use EFI/TOS/KERNEL.EFI with the
selector at EFI/BOOT/BOOTX64.EFI.

check verifies the protective MBR, both GPT headers and entry arrays (zlib's CRC32), the six partitions
of AD19 in order with their types and blocks (EFI system, boot state, slots A and B, the project's RedSea
data type, then the AD8 journal type, whose first block must be all zero: no transaction left to replay),
the FAT32 boot sector, reads \\EFI\\BOOT\\BOOTX64.EFI through the FAT, which must be byte-identical to
the selector on the source volume, requires
that the ESP holds no \\TEMPLEOS.IMG, and checks that \\PROFILE.TXT, \\FONTS\\SANS.TTF and \\FONTS\\MONO.TTF
are byte-identical to EFI/TOS/PROFILE.TXT, Fonts/Sans.TTF and Fonts/Mono.TTF of that volume, or absent where
the volume lacks them. It verifies slot A (header, the three SHA-256 digests through hashlib, the manifest
of the installer: version installed, the sizes and digests, source of 40 zeros, no signature), its kernel
byte-identical to the given source kernel and its image the size of the given TempleOS.IMG (the installer
copies drive B as the running system has it); slot B's header block all zero;
record copy 0 valid with sequence number 1, A active and confirmed with A's stamp and no trial, and copy 1
all zero; and the RedSea boot block of the data partition. With data-out-dir the data partition's files are
extracted there (redsea_extract.walk). Exits 1 on the first failed check.

state prints "installed" when LBA 0 has the protective MBR's signature, and "blank" when it has none,
which is what the kernel's NVMe driver treats as a blank disk the installer may write; it also says
which GPT copies are valid. Exit 0 either way.

slots prints each slot's header, whether it verifies and its manifest; record prints both record copies
and which one wins. Signatures are not checked (U5 adds the key).

The writers make slot and record states for the AD19 tests (U4, U6, U7) on a disk with the AD19 layout.
write-slot writes a slot in the order of the design (zero header, body, header) with a random stamp; without
a manifest it writes one with version host and source of 40 zeros. "zero" zeroes the slot's header block.
flip inverts one byte of the slot. write-record writes a record over copy 0 or 1: "zero" zeroes the copy;
otherwise the fields start from the winning record (or the installer's record), the sequence number from
the next one to write, then field=value sets seq, active, trial, tries, confirmed, failed, reason, stamp_a,
stamp_b or failed_stamp (decimal or 0x hex; stamp_a=slot and stamp_b=slot take the slot header's stamp).
torn=N writes only the record's first N bytes over the copy's old content.

Every image path must be a regular file under target/.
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
STATE_TYPE = '796ded8a-b292-4525-b162-04be53b61e77'
SLOT_TYPE = 'a16e0605-937c-4b20-b068-321c9fdb4bbc'
DATA_TYPE = 'e124aedc-6858-4106-96d9-5db68fafdb4c'
JOURNAL_TYPE = '813610ab-182b-41a9-a0ba-9d3018503091'
# AD19 "Disk layout": first blocks; the data partition ends where the journal starts.
ESP_START, STATE_START, SLOT_A, SLOT_B, DATA_START = 2048, 264192, 266240, 528384, 790528
JOURNAL_BLKS = 16384
SLOT_BLKS, STATE_BLKS = 262144, 2048
MANIFEST_AT, SIG_AT, KERNEL_AT, IMAGE_AT = 8, 16, 2048, 32768
MANIFEST_MAX, SIG_MAX = 4096, 72
KERNEL_MAX, IMAGE_MAX = (IMAGE_AT - KERNEL_AT) * BLK, (SLOT_BLKS - IMAGE_AT) * BLK
COPY_AT = (0, 8)
NONE = 0xFF
RECORD_FIELDS = ('seq', 'active', 'trial', 'tries', 'confirmed', 'failed', 'reason',
                 'stamp_a', 'stamp_b', 'failed_stamp')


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


def layout(blocks):
    """The six partitions AD19 requires on a disk of `blocks` blocks: (type, first, last)."""
    js = blocks - 33 - JOURNAL_BLKS
    return [(ESP_TYPE, ESP_START, STATE_START - 1), (STATE_TYPE, STATE_START, SLOT_A - 1),
            (SLOT_TYPE, SLOT_A, SLOT_B - 1), (SLOT_TYPE, SLOT_B, DATA_START - 1),
            (DATA_TYPE, DATA_START, js - 1), (JOURNAL_TYPE, js, js + JOURNAL_BLKS - 1)]


def parts_ok(f, blocks):
    """Both GPT copies valid, equal and exactly the AD19 layout; returns the partitions."""
    _, primary, backup = gpt(f, blocks)
    if not primary or not backup:
        fail(f'GPT copies valid: primary={bool(primary)} backup={bool(backup)}')
    if primary['parts'] != backup['parts']:
        fail('the GPT copies differ')
    if primary['parts'] != layout(blocks):
        fail(f'partitions {primary["parts"]} are not the AD19 layout {layout(blocks)}')
    return primary['parts']


# Slot header and boot-state record (docs/AD19-Update.md), little-endian, CRC-32 of bytes 0 to 507 at 508.
def sealed(b):
    return zlib.crc32(b[:508]) == struct.unpack_from('<I', b, 508)[0]


def seal(b):
    b = bytearray(b[:508])
    return bytes(b + struct.pack('<I', zlib.crc32(b)))


def slot_header(stamp, manifest, sig, kernel, image):
    b = bytearray(BLK)
    struct.pack_into('<8sII Q II QQ', b, 0, b'TOSSLOT1', 1, 0, stamp, len(manifest), len(sig),
                     len(kernel), len(image))
    for at, part in ((48, manifest), (80, kernel), (112, image)):
        b[at:at + 32] = hashlib.sha256(part).digest()
    return seal(b)


def parse_slot_header(b):
    """A dict of the header's fields when the block holds a well-formed header, else None."""
    if len(b) != BLK or b[:8] != b'TOSSLOT1' or not sealed(b) or any(b[144:508]):
        return None
    _, version, zero, stamp, mlen, slen, klen, ilen = struct.unpack_from('<8sII Q II QQ', b)
    if (version, zero) != (1, 0) or stamp == 0 or not 1 <= mlen <= MANIFEST_MAX or slen > SIG_MAX \
            or not 1 <= klen <= KERNEL_MAX or not 1 <= ilen <= IMAGE_MAX:
        return None
    return {'stamp': stamp, 'manifest_len': mlen, 'sig_len': slen, 'kernel_len': klen, 'image_len': ilen,
            'manifest_sha': b[48:80].hex(), 'kernel_sha': b[80:112].hex(), 'image_sha': b[112:144].hex()}


def manifest(kernel, image, version=b'installed', source='0' * 40):
    return (b'templeos-update 1\nversion ' + version + b'\nabi 1\n' +
            f'kernel {len(kernel)} {hashlib.sha256(kernel).hexdigest()}\n'
            f'image {len(image)} {hashlib.sha256(image).hexdigest()}\nsource {source}\n'.encode())


def record_bytes(r):
    b = bytearray(BLK)
    struct.pack_into('<8sQ6B2xQQQ', b, 0, b'TOSBOOT1', r['seq'], r['active'], r['trial'], r['tries'],
                     r['confirmed'], r['failed'], r['reason'], r['stamp_a'], r['stamp_b'], r['failed_stamp'])
    return seal(b)


def installed_record(stamp_a):
    return {'seq': 1, 'active': 0, 'trial': NONE, 'tries': 0, 'confirmed': 1, 'failed': NONE, 'reason': 0,
            'stamp_a': stamp_a, 'stamp_b': 0, 'failed_stamp': 0}


def parse_record(b):
    """The record's fields when the copy is valid by the rules of the format, else None."""
    if len(b) != BLK or b[:8] != b'TOSBOOT1' or not sealed(b) or any(b[22:24]) or any(b[48:508]):
        return None
    r = dict(zip(RECORD_FIELDS[:7], struct.unpack_from('<Q6B', b, 8)))
    r.update(zip(RECORD_FIELDS[7:], struct.unpack_from('<QQQ', b, 24)))
    a, t, f = r['active'], r['trial'], r['failed']
    ok = (r['seq'] >= 1 and a <= 1 and t in (0, 1, NONE) and t != a and r['tries'] <= 2
          and (t != NONE or r['tries'] == 0) and r['confirmed'] <= 3 and r['confirmed'] >> a & 1
          and f in (0, 1, NONE) and r['reason'] <= 2 and (f == NONE) == (r['reason'] == 0))
    return r if ok else None


def winner(copies):
    """(winning copy or None, its record, the copy to write next, the next sequence number)."""
    recs = [parse_record(c) for c in copies]
    if recs[0] and (not recs[1] or recs[1]['seq'] <= recs[0]['seq']):
        return 0, recs[0], 1, recs[0]['seq'] + 1
    if recs[1]:
        return 1, recs[1], 0, recs[1]['seq'] + 1
    seqs = [struct.unpack_from('<Q', c, 8)[0] for c in copies if sealed(c)]
    return None, None, 0, max(seqs, default=0) + 1


def read_blocks(f, lba, n):
    f.seek(lba * BLK)
    return f.read(n * BLK)


def verify_slot(f, start):
    """(header or None, reason): the header must be well formed and the three digests must match."""
    h = parse_slot_header(read_blocks(f, start, 1))
    if not h:
        return None, 'no valid header'
    for at, n, want, what in ((MANIFEST_AT, h['manifest_len'], h['manifest_sha'], 'manifest'),
                              (KERNEL_AT, h['kernel_len'], h['kernel_sha'], 'kernel'),
                              (IMAGE_AT, h['image_len'], h['image_sha'], 'image')):
        f.seek((start + at) * BLK)
        if hashlib.sha256(f.read(n)).hexdigest() != want:
            return None, f'the {what} digest differs'
    return h, 'verifies'


def slot_part(f, start, at, n):
    f.seek((start + at) * BLK)
    return f.read(n)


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


def check_slots(f, efi, image_len):
    """Slot A as the installer writes it, slot B without a header, the installer's record."""
    h, why = verify_slot(f, SLOT_A)
    if not h:
        fail(f'slot A: {why}')
    m = slot_part(f, SLOT_A, MANIFEST_AT, h['manifest_len'])
    kernel = slot_part(f, SLOT_A, KERNEL_AT, h['kernel_len'])
    if kernel != efi:
        fail('slot A: the kernel differs from the source kernel')
    if h['image_len'] != image_len:
        fail(f'slot A: image of {h["image_len"]} bytes, the source\'s TempleOS.IMG has {image_len}')
    image = slot_part(f, SLOT_A, IMAGE_AT, h['image_len'])
    if m != manifest(kernel, image) or h['sig_len'] != 0:
        fail(f'slot A: manifest {m!r} with a signature of {h["sig_len"]} bytes is not the installer\'s')
    print(f'slot A ok: stamp {h["stamp"]:#018x}, kernel {h["kernel_len"]} bytes {h["kernel_sha"]}, '
          f'image {h["image_len"]} bytes {h["image_sha"]}')
    if any(read_blocks(f, SLOT_B, 1)):
        fail('slot B: the header block is not zero')
    print('slot B ok: no header')
    copies = [read_blocks(f, STATE_START + c, 1) for c in COPY_AT]
    if copies[0] != record_bytes(installed_record(h['stamp'])):
        fail(f'record copy 0 is not the installer\'s: {parse_record(copies[0])}')
    if any(copies[1]):
        fail('record copy 1 is not zero')
    print('record ok: copy 0 sequence 1, A active and confirmed with its stamp, no trial; copy 1 zero')


def check(img, efi_path, image_path, out=None):
    blocks = os.path.getsize(img) // BLK
    with open(img, 'rb') as f:
        mbr = read_blocks(f, 0, 1)
        if mbr[510:512] != b'\x55\xaa' or mbr[446 + 4] != 0xEE:
            fail('no protective MBR')
        parts = parts_ok(f, blocks)
        print('gpt ok:', parts)
        (_, es, _), _, _, _, (_, ds, de), (_, js, je) = parts
        find = fat_read(f, es)
        # AD28 boots the selector directly. Direct kernel boots keep SELECT.EFI beside it.
        vol = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(efi_path))))
        selector = ('EFI/BOOT/BOOTX64.EFI' if os.path.basename(efi_path).upper() == 'KERNEL.EFI'
                    else 'EFI/TOS/SELECT.EFI')
        with open(os.path.join(vol, selector), 'rb') as w:
            want = w.read()
        got = find([b'EFI        ', b'BOOT       ', b'BOOTX64 EFI'])
        if got != want:
            fail(f'EFI/BOOT/BOOTX64.EFI: {len(got)} bytes, expected {selector} of {len(want)}')
        print(f'EFI/BOOT/BOOTX64.EFI: {len(got)} bytes sha256={hashlib.sha256(got).hexdigest()}, '
              f'identical to the source\'s {selector}')
        if find([b'TEMPLEOSIMG'], optional=True) is not None:
            fail('the ESP holds TEMPLEOS.IMG')
        print('TEMPLEOS.IMG: absent')
        with open(efi_path, 'rb') as w:
            efi = w.read()
        image_len = os.path.getsize(image_path)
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
        check_slots(f, efi, image_len)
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


def slots(img):
    with open(img, 'rb') as f:
        parts_ok(f, os.path.getsize(img) // BLK)
        for name, start in (('A', SLOT_A), ('B', SLOT_B)):
            h, why = verify_slot(f, start)
            raw = parse_slot_header(read_blocks(f, start, 1))
            print(f'slot {name}: {why}' + (f' header {raw}' if raw else ''))
            if raw:
                m = slot_part(f, start, MANIFEST_AT, raw['manifest_len'])
                print(f'slot {name} manifest: {m.decode("ascii", "replace")!r}')


def record(img):
    with open(img, 'rb') as f:
        parts_ok(f, os.path.getsize(img) // BLK)
        copies = [read_blocks(f, STATE_START + c, 1) for c in COPY_AT]
    for c, b in enumerate(copies):
        r = parse_record(b)
        print(f'copy {c}: ' + (str(r) if r else 'zero' if not any(b) else 'invalid'))
    w, r, nc, ns = winner(copies)
    print(f'winner: {"none" if w is None else f"copy {w}"}; next write copy {nc} sequence {ns}')


def write_at(img, lba, data):
    with open(img, 'r+b') as f:
        f.seek(lba * BLK)
        f.write(data)
        f.flush()
        os.fsync(f.fileno())


def slot_start(img, letter):
    with open(img, 'rb') as f:
        parts_ok(f, os.path.getsize(img) // BLK)
    return {'a': SLOT_A, 'b': SLOT_B}[letter]


def write_slot(img, letter, kernel_path, image_path=None, manifest_path=None, sig_path=None):
    start = slot_start(img, letter)
    write_at(img, start, bytes(BLK))
    if kernel_path == 'zero':
        print(f'slot {letter.upper()}: header zeroed')
        return
    parts = []
    for p in (kernel_path, image_path, manifest_path, sig_path):
        with open(p, 'rb') if p else open(os.devnull, 'rb') as f:
            parts.append(f.read())
    kernel, image, m, sig = parts
    m = m if manifest_path else manifest(kernel, image, b'host')
    if not (1 <= len(kernel) <= KERNEL_MAX and 1 <= len(image) <= IMAGE_MAX and 1 <= len(m) <= MANIFEST_MAX
            and len(sig) <= SIG_MAX):
        raise SystemExit('a part does not fit its region of the slot')
    stamp = 0
    while stamp == 0:
        stamp = int.from_bytes(os.urandom(8), 'little')
    for at, part, region in ((MANIFEST_AT, m, SIG_AT - MANIFEST_AT), (SIG_AT, sig, 1),
                             (KERNEL_AT, kernel, IMAGE_AT - KERNEL_AT), (IMAGE_AT, image, None)):
        pad = len(part) + -len(part) % BLK if region is None else region * BLK
        write_at(img, start + at, part.ljust(pad, b'\0'))
    write_at(img, start, slot_header(stamp, m, sig, kernel, image))
    with open(img, 'rb') as f:
        h, why = verify_slot(f, start)
    if not h:
        raise SystemExit(f'slot {letter.upper()} written but {why}')
    print(f'slot {letter.upper()}: written, stamp {stamp:#018x}')


def flip(img, letter, offset):
    start = slot_start(img, letter)
    if not 0 <= offset < SLOT_BLKS * BLK:
        raise SystemExit('the offset is outside the slot')
    with open(img, 'r+b') as f:
        f.seek(start * BLK + offset)
        b = f.read(1)[0]
        f.seek(start * BLK + offset)
        f.write(bytes([b ^ 0xFF]))
    print(f'slot {letter.upper()}: byte {offset} flipped')


def write_record(img, copy, args):
    with open(img, 'rb') as f:
        parts_ok(f, os.path.getsize(img) // BLK)
        copies = [read_blocks(f, STATE_START + c, 1) for c in COPY_AT]
        stamps = [(parse_slot_header(read_blocks(f, s, 1)) or {}).get('stamp', 0) for s in (SLOT_A, SLOT_B)]
    if args == ['zero']:
        write_at(img, STATE_START + COPY_AT[copy], bytes(BLK))
        print(f'record copy {copy}: zeroed')
        return
    _, r, _, seq = winner(copies)
    r = dict(r or installed_record(stamps[0]), seq=seq)
    torn = None
    for a in args:
        k, _, v = a.partition('=')
        if k == 'torn':
            torn = int(v)
        elif k in RECORD_FIELDS:
            r[k] = stamps[k == 'stamp_b'] if v == 'slot' and k in ('stamp_a', 'stamp_b') else int(v, 0)
        else:
            raise SystemExit(f'unknown field {k}')
    b = record_bytes(r)
    if torn is not None:
        b = b[:torn] + copies[copy][torn:]
    write_at(img, STATE_START + COPY_AT[copy], b)
    print(f'record copy {copy}: {r}' + (f', torn after {torn} bytes' if torn is not None else '') +
          ('' if parse_record(b) else ' (not a valid record)'))


if __name__ == '__main__':
    a = sys.argv[1:]
    if a[:1] == ['check'] and len(a) in (4, 5):
        check(mknvme_fixture.image_path(a[1]), a[2], a[3], a[4] if len(a) == 5 else None)
    elif a[:1] == ['state'] and len(a) == 2:
        state(mknvme_fixture.image_path(a[1]))
    elif a[:1] == ['slots'] and len(a) == 2:
        slots(mknvme_fixture.image_path(a[1]))
    elif a[:1] == ['record'] and len(a) == 2:
        record(mknvme_fixture.image_path(a[1]))
    elif a[:1] == ['write-slot'] and len(a) in (4, 5, 7) and a[2] in ('a', 'b') and (len(a) == 4) == (a[3] == 'zero'):
        write_slot(mknvme_fixture.image_path(a[1]), a[2], *a[3:])
    elif a[:1] == ['flip'] and len(a) == 4 and a[2] in ('a', 'b'):
        flip(mknvme_fixture.image_path(a[1]), a[2], int(a[3], 0))
    elif a[:1] == ['write-record'] and len(a) >= 3 and a[2] in ('0', '1'):
        write_record(mknvme_fixture.image_path(a[1]), int(a[2]), a[3:])
    else:
        raise SystemExit(__doc__)
