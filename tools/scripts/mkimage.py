"""Build TempleOS.IMG: a plain RedSea file system image, the RAM disk of the Rust kernel.

Usage: py -I tools/scripts/mkimage.py [--free MB] [--session] <out.img> <tree> [overlay ...]

The image holds the files of <tree>; a file of an overlay directory replaces the file
of the same path or is added. Files are stored as given under the names they have, so
a file whose name ends in .Z must already be compressed. The boot block is block 0, as
on a drive that was formatted whole; there is no ISO wrapper and no boot code.
--free is the space left for the system to write files, 16 MB if not given.
--session adds /Modern/Session.ELF, the session supervisor a release modern boot starts
(GUI24, I106), built from tools/apps/session.rs with rustc's x86_64-unknown-none target;
the installer copies the image, and the file with it, into the installed disk's slot.
redsea_extract.py reads the image back.
"""
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import redsea_mkiso     # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
RUSTC = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc' + ('.exe' if os.name == 'nt' else ''))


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


def session_overlay(over, cfg=()):
    """Builds tools/apps/session.rs as `over`/Modern/Session.ELF, a static PIE ELF (D15); each name of
    `cfg` becomes a --cfg (test builds only)."""
    os.makedirs(os.path.join(over, 'Modern'), exist_ok=True)
    cmd = [RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
           '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
           '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
           '-o', os.path.join(over, 'Modern', 'Session.ELF'), 'tools/apps/session.rs']
    # Any cfg passes: only the callers keep a test cfg (session_test) out of image builds. --session
    # below passes none; test_gui24_session.py passes session_test for its own test image only.
    for c in cfg:
        cmd += ['--cfg', c]
    subprocess.run(cmd, check=True, cwd=ROOT)
    return over


if __name__ == '__main__':
    args, free, session = sys.argv[1:], 16, False
    while args[:1] in (['--free'], ['--session']):
        if args[0] == '--free':
            free, args = int(args[1]), args[2:]
        else:
            session, args = True, args[1:]
    if len(args) < 2:
        raise SystemExit(__doc__)
    with tempfile.TemporaryDirectory() as tmp:
        dirs = args[1:] + ([session_overlay(tmp)] if session else [])
        with open(args[0], 'wb') as o:
            o.write(build_image(dirs, free))
