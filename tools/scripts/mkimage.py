"""Build TempleOS.IMG: a plain RedSea file system image, the RAM disk of the Rust kernel.

Usage: py -I tools/scripts/mkimage.py [--free MB] <out.img> <tree> [overlay ...]

The image holds the files of <tree>; a file of an overlay directory replaces the file
of the same path or is added. Files are stored as given under the names they have, so
a file whose name ends in .Z must already be compressed. The boot block is block 0, as
on a drive that was formatted whole; there is no ISO wrapper and no boot code.
--free is the space left for the system to write files, 16 MB if not given.
redsea_extract.py reads the image back.
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import redsea_mkiso     # noqa: E402


def merge(base, over):
    """Lay one scan() result over another: directories merge, anything else is replaced."""
    out = dict(base)
    for name, x in over:
        old = out.get(name)
        out[name] = merge(old, x) if isinstance(x, list) and isinstance(old, list) else x
    return sorted(out.items())


def build_image(dirs, free_mb=16):
    """Return the image for a tree and its overlays, with free_mb megabytes unused."""
    tree = []
    for d in dirs:
        tree = merge(tree, redsea_mkiso.scan(d))
    return redsea_mkiso.build_volume(tree, 0, free_mb * 1024 * 1024 // redsea_mkiso.BLK)[0]


if __name__ == '__main__':
    args, free = sys.argv[1:], 16
    if args[:1] == ['--free']:
        free, args = int(args[1]), args[2:]
    if len(args) < 2:
        raise SystemExit(__doc__)
    with open(args[0], 'wb') as o:
        o.write(build_image(args[1:], free))
