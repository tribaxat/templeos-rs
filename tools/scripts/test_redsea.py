"""Round-trip tests for redsea_mkiso.py, mkimage.py and redsea_extract.py.

Usage: py -I tools/scripts/test_redsea.py
"""
import contextlib
import io
import os
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage          # noqa: E402
import redsea_extract   # noqa: E402
import redsea_mkiso     # noqa: E402

ORIGINAL = os.path.join(HERE, '..', '..', 'TempleOS_v5-03.ISO')
FILES = {
    'A.HC': b'"Hello\\n";\n',
    'Empty.DD': b'',
    'Big.BIN': bytes(range(256)) * 9,          # not a multiple of the block size
    'Sub/B.HC': b'x' * 512,
    'Sub/Deep/C.TXT': b'deep',
}


def make_tree(root):
    files = dict(FILES)
    files.update({'Many/F%02d.HC' % i: b'%d' % i for i in range(20)})   # forces a multi-block directory
    for name, data in files.items():
        p = os.path.join(root, *name.split('/'))
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, 'wb') as f:
            f.write(data)
    os.mkdir(os.path.join(root, 'EmptyDir'))
    return files


def read_tree(root):
    out, dirs = {}, set()
    for d, subdirs, names in os.walk(root):
        rel = os.path.relpath(d, root).replace(os.sep, '/')
        dirs.update(f'{rel}/{s}'.removeprefix('./') for s in subdirs)
        for n in names:
            with open(os.path.join(d, n), 'rb') as f:
                out[f'{rel}/{n}'.removeprefix('./')] = f.read()
    return out, dirs


class RedSea(unittest.TestCase):
    def roundtrip(self, image):
        with tempfile.TemporaryDirectory() as tmp:
            src, img, out = (os.path.join(tmp, x) for x in ('src', 'img', 'out'))
            os.mkdir(src)
            files = make_tree(src)
            with open(img, 'wb') as f:
                f.write(image(src))
            with contextlib.redirect_stdout(io.StringIO()):
                redsea_extract.main(img, out)
            got, dirs = read_tree(out)
            self.assertEqual(got, files)
            self.assertIn('EmptyDir', dirs)

    def test_iso(self):
        self.roundtrip(redsea_mkiso.build_iso)

    def test_mbr_disk(self):
        def disk(src):
            vol, _ = redsea_mkiso.build_volume(src, 63)
            mbr = bytearray(512)
            # slot 1, type 0x88, as BlkDevAdd expects (Kernel/BlkDev/DskAddDev.HC:97)
            struct.pack_into('<4xB3xII', mbr, 446 + 16, 0x88, 63, len(vol) // 512)
            mbr[510:] = b'\x55\xaa'
            return bytes(mbr) + bytes(62 * 512) + vol
        self.roundtrip(disk)

    def test_image(self):
        """mkimage.py: overlays replace and add files, the boot block is block 0, free space is free."""
        over = {'A.HC': b'patched', 'Sub/New.HC': b'new', 'Patch/Deep/P.HC': b'p' * 600}
        with tempfile.TemporaryDirectory() as tmp:
            src, top, img, out = (os.path.join(tmp, x) for x in ('src', 'top', 'img', 'out'))
            os.mkdir(src)
            files = make_tree(src)
            for name, data in over.items():
                p = os.path.join(top, *name.split('/'))
                os.makedirs(os.path.dirname(p))
                with open(p, 'wb') as f:
                    f.write(data)
            subprocess.run([sys.executable, '-I', os.path.join(HERE, 'mkimage.py'), '--free', '2', img, src, top],
                           check=True)
            with contextlib.redirect_stdout(io.StringIO()):
                redsea_extract.main(img, out)
            got, dirs = read_tree(out)
            self.assertEqual(got, files | over)
            self.assertIn('EmptyDir', dirs)
            with open(img, 'rb') as f:
                image = f.read()
        self.assertEqual((image[3], image[510:512]), (0x88, bytes([0x55, 0xAA])))
        drv_offset, sects, root, bitmap_sects = struct.unpack_from('<qqqq', image, 8)
        self.assertEqual((drv_offset, sects * 512, root), (0, len(image), bitmap_sects + 1))
        bitmap = int.from_bytes(image[512:512 * (1 + bitmap_sects)], 'little')
        used = bitmap.bit_count()
        self.assertEqual(bitmap, (1 << used) - 1)   # the used blocks come first
        self.assertGreaterEqual(sects - bitmap_sects - used, 2 * 1024 * 1024 // 512)
        self.assertLess(sects - bitmap_sects - used, 2 * 1024 * 1024 // 512 + 8)

    @unittest.skipUnless(os.path.exists(ORIGINAL), 'original ISO not present')
    def test_wrapper_matches_original(self):
        with tempfile.TemporaryDirectory() as src:
            make_tree(src)
            ours = bytearray(redsea_mkiso.build_iso(src))
        with open(ORIGINAL, 'rb') as f:
            theirs = bytearray(f.read(21 * 2048))
        for img in (ours, theirs):
            for s in (16, 18):   # volume size and root block differ per image
                img[s * 2048 + 80:s * 2048 + 88] = bytes(8)
                img[s * 2048 + 152:s * 2048 + 160] = bytes(8)
            img[20 * 2048 + 32] = 0   # the original is bootable, ours is not
        self.assertEqual(ours[:21 * 2048], theirs)
        # boot block fields that do not depend on content
        self.assertEqual(ours[88 * 512:88 * 512 + 16], bytes.fromhex('00000088000000005800000000000000'))


if __name__ == '__main__':
    unittest.main()
