"""Unit test of check_install.py's AD19 readers and writers against fixed bytes, without a VM.

Usage: py -I tools/scripts/test_check_install.py [--write]

The fixed slot (a kernel, an image, the installer's manifest, stamp 0x0123456789abcdef) and the installer's
record for it are computed here with hashlib and zlib and compared with klib/tests/ref/Update.txt, which
klib::update's tests also recompute, so the two implementations agree byte for byte. --write rewrites that
file. Then a sparse 512 MiB image under target/ gets a GPT with the AD19 layout, and the writers make slot and
record states that the readers must classify: a written slot verifies, a flipped byte or a zero header does not,
a higher copy wins, a torn or zeroed copy loses.
"""
import contextlib
import io
import os
import struct
import sys
import unittest
import uuid
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install as ci   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
REF = os.path.join(ROOT, 'klib/tests/ref/Update.txt')
DIR = os.path.join(ROOT, 'target/test_check_install')
STAMP = 0x0123456789ABCDEF


def fixed():
    kernel = bytes((i * 7 + 3) & 0xFF for i in range(70001))
    image = bytes((i >> 5) & 0xFF for i in range(1_000_000))
    return kernel, image


def reference():
    kernel, image = fixed()
    m = ci.manifest(kernel, image)
    return {'kernel_sha256': ci.hashlib.sha256(kernel).hexdigest(),
            'image_sha256': ci.hashlib.sha256(image).hexdigest(),
            'manifest': m.decode().replace('\n', '\\n'),
            'header': ci.slot_header(STAMP, m, b'', kernel, image).hex(),
            'record': ci.record_bytes(ci.installed_record(STAMP)).hex()}


def disk(path, blocks):
    """A sparse image with a protective MBR and both GPT copies of the AD19 layout."""
    with open(path, 'wb') as f:
        f.truncate(blocks * ci.BLK)
        arr = bytearray(128 * 128)
        for i, (t, s, e) in enumerate(ci.layout(blocks)):
            struct.pack_into('<16s16sQQ', arr, i * 128, uuid.UUID(t).bytes_le, uuid.uuid4().bytes_le, s, e)
        for lba, alt, alba in ((1, blocks - 1, 2), (blocks - 1, 1, blocks - 33)):
            h = bytearray(ci.BLK)
            struct.pack_into('<8sIII4xQQQQ16sQIII', h, 0, b'EFI PART', 0x10000, 92, 0, lba, alt, 34,
                             blocks - 34, uuid.uuid4().bytes_le, alba, 128, 128, zlib.crc32(arr))
            struct.pack_into('<I', h, 16, zlib.crc32(h[:92]))
            f.seek(alba * ci.BLK)
            f.write(arr)
            f.seek(lba * ci.BLK)
            f.write(h)
        f.seek(0)
        f.write(bytes(510) + b'\x55\xaa')


def quiet(fn, *a):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        fn(*a)
    return out.getvalue()


class Formats(unittest.TestCase):
    def test_reference(self):
        with open(REF, encoding='ascii') as f:
            want = dict(line.rstrip('\n').split('=', 1) for line in f if '=' in line)
        self.assertEqual(want, reference())

    def test_header_and_record_refusals(self):
        kernel, image = fixed()
        m = ci.manifest(kernel, image)
        h = ci.slot_header(STAMP, m, b'', kernel, image)
        self.assertEqual(ci.parse_slot_header(h)['stamp'], STAMP)
        # The magic, the version, a zero field and the padding changed, and a zero stamp, each sealed.
        for at, v in ((0, b'X'), (8, b'\2'), (12, b'\1'), (200, b'\1'), (16, bytes(8))):
            b = bytearray(h[:508])
            b[at:at + len(v)] = v
            self.assertIsNone(ci.parse_slot_header(ci.seal(b)), at)
        self.assertIsNone(ci.parse_slot_header(h[:508] + bytes(4)))
        r = ci.installed_record(STAMP)
        self.assertEqual(ci.parse_record(ci.record_bytes(r)), r)
        for bad in ({'seq': 0}, {'trial': 0}, {'tries': 1}, {'confirmed': 2}, {'failed': 1}, {'reason': 1}):
            self.assertIsNone(ci.parse_record(ci.record_bytes(dict(r, **bad))), bad)
        good = ci.record_bytes(dict(r, seq=5))
        self.assertEqual(ci.winner([ci.record_bytes(r), good])[:2], (1, dict(r, seq=5)))
        self.assertEqual(ci.winner([good, good])[0], 0)
        self.assertEqual(ci.winner([bytes(512), good[:100] + bytes(412)])[::2], (None, 0))


class Writers(unittest.TestCase):
    def setUp(self):
        os.makedirs(DIR, exist_ok=True)
        self.img = os.path.join(DIR, 'disk.img')
        disk(self.img, 512 * 2048)
        kernel, image = fixed()
        self.files = []
        for name, data in (('k.bin', kernel), ('i.bin', image)):
            self.files.append(os.path.join(DIR, name))
            with open(self.files[-1], 'wb') as f:
                f.write(data)

    def verify(self, start):
        with open(self.img, 'rb') as f:
            return ci.verify_slot(f, start)

    def copies(self):
        with open(self.img, 'rb') as f:
            return [ci.read_blocks(f, ci.STATE_START + c, 1) for c in ci.COPY_AT]

    def test_slots(self):
        self.assertEqual(self.verify(ci.SLOT_B), (None, 'no valid header'))
        quiet(ci.write_slot, self.img, 'b', *self.files)
        h, why = self.verify(ci.SLOT_B)
        self.assertEqual((why, h['kernel_len'], h['sig_len']), ('verifies', 70001, 0))
        with open(self.img, 'rb') as f:
            self.assertEqual(ci.slot_part(f, ci.SLOT_B, ci.MANIFEST_AT, h['manifest_len']),
                             ci.manifest(*fixed(), b'host'))
        self.assertIn('slot B: verifies', quiet(ci.slots, self.img))
        quiet(ci.flip, self.img, 'b', ci.IMAGE_AT * ci.BLK + 999_999)
        self.assertEqual(self.verify(ci.SLOT_B), (None, 'the image digest differs'))
        quiet(ci.flip, self.img, 'b', ci.KERNEL_AT * ci.BLK)
        self.assertEqual(self.verify(ci.SLOT_B), (None, 'the kernel digest differs'))
        quiet(ci.write_slot, self.img, 'b', 'zero')
        self.assertEqual(self.verify(ci.SLOT_B), (None, 'no valid header'))

    def test_records(self):
        quiet(ci.write_slot, self.img, 'a', *self.files)
        with open(self.img, 'rb') as f:
            stamp = ci.parse_slot_header(ci.read_blocks(f, ci.SLOT_A, 1))['stamp']
        quiet(ci.write_record, self.img, 0, [])
        self.assertEqual(self.copies()[0], ci.record_bytes(ci.installed_record(stamp)))
        quiet(ci.write_record, self.img, 1, ['trial=1', 'tries=2', 'stamp_b=0x55'])
        w, r, nc, ns = ci.winner(self.copies())
        self.assertEqual((w, r['seq'], r['trial'], r['tries'], r['stamp_b'], nc, ns), (1, 2, 1, 2, 0x55, 0, 3))
        # Copy 0 torn halfway through a newer record: copy 1 still wins.
        quiet(ci.write_record, self.img, 0, ['torn=256', 'active=1', 'confirmed=3'])
        self.assertEqual(ci.winner(self.copies())[:2], (1, r))
        self.assertIn('winner: copy 1; next write copy 0 sequence 3', quiet(ci.record, self.img))
        quiet(ci.write_record, self.img, 1, ['zero'])
        self.assertEqual(self.copies()[1], bytes(ci.BLK))
        self.assertEqual(ci.winner(self.copies())[::2], (None, 0))

    def test_refuses_outside_target(self):
        with self.assertRaises(SystemExit):
            ci.mknvme_fixture.image_path(os.path.join(ROOT, 'Cargo.toml'))


if __name__ == '__main__':
    if sys.argv[1:] == ['--write']:
        with open(REF, 'w', encoding='ascii', newline='\n') as f:
            f.writelines(f'{k}={v}\n' for k, v in reference().items())
        print(f'wrote {REF}')
    else:
        unittest.main()
