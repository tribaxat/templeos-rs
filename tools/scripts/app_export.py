"""Exports an installed application of a disk image as one .XFILE package (AD18, #63, D27,
docs/AD18-Packages.md), and reads such a package, independently of the kernel's klib::xfile.

Usage:
  py -I tools/scripts/app_export.py export <disk.img> <app> <out.XFILE>
  py -I tools/scripts/app_export.py check <file.XFILE>

export reads drive C, the data partition of the AD19 layout, with the independent RedSea reader of
redsea_extract.py, and finds the application under Modern/Apps/<app>/. With a build record Build.REC
its source record Source.TXT names the project and the revision (the checkpoint app_install made):
every source of the record must be in Modern/History/<project>/<revision>/ with the record's size and
CRC-32, and the image must match the record's line. It writes the package the guest's app_export
(call 52) writes for the same disk, byte for byte:

  XFILE 1
  member App.TXT <size>, then the bytes; member App.ELF; member Build.REC; member src/<name> ...
  sha256 <hex over everything before this line>

check verifies a package's digest and format and prints its members. Building its sources as the
project its record's flags name, with the SDK its digests name (`build <app> <release>`), gives its
App.ELF and Build.REC again; test_ad18_packages.py does that in a blank VM. Exit 1 with the reason
when a check fails.
"""
import os
import re
import struct
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install  # noqa: E402
import redsea_extract  # noqa: E402
from xfile import name_ok, pack, unpack  # noqa: E402


def extract(disk, out):
    """Every file of drive C into `out`."""
    with open(disk, 'rb') as f:
        ds = check_install.parts_ok(f, os.path.getsize(disk) // check_install.BLK)[4][1]
        f.seek(ds * check_install.BLK)
        root, = struct.unpack_from('<q', f.read(check_install.BLK), 24)
        f.seek(root * check_install.BLK)
        size, = struct.unpack_from('<q', f.read(64), 48)
        stats = {'files': 0, 'bytes': 0, 'failed': []}
        redsea_extract.walk(f, root, size, out, stats)
        if stats['failed']:
            raise SystemExit(f'drive C: files not read: {stats["failed"]}')


def record(text):
    """(app, version, {source: (size, crc)}, (image size, crc)) of a build record, read loosely:
    the kernel checked it at the install, and the checkpoint comparison below catches a change."""
    app = image = None
    srcs = {}
    for line in text.decode('ascii', 'replace').splitlines():
        w = line.split(' ')
        if w[0] == 'app' and len(w) == 3:
            app = (w[1], w[2])
        elif w[0] == 'src' and len(w) == 4:
            srcs[w[1]] = (int(w[2]), int(w[3], 16))
        elif w[0] == 'image' and len(w) == 3:
            image = (int(w[1]), int(w[2], 16))
    if not text.startswith(b'build 1\n') or not app or not srcs or not image:
        raise SystemExit('Build.REC is not a build record of version 1')
    return app[0], app[1], srcs, image


def export(disk, app, out):
    if not name_ok(app):
        raise SystemExit(f'{app!r} is not an application name')
    with tempfile.TemporaryDirectory() as tmp:
        extract(disk, tmp)
        modern = os.path.join(tmp, 'Modern')
        inst = os.path.join(modern, 'Apps', app)
        read = lambda *p: open(os.path.join(*p), 'rb').read()  # noqa: E731
        if not os.path.isdir(inst):
            raise SystemExit(f'{app} is not installed')
        manifest, elf = read(inst, 'App.TXT'), read(inst, 'App.ELF')
        rec, sources, project, rev = None, [], None, None
        if os.path.exists(os.path.join(inst, 'Build.REC')):
            lines = read(inst, 'Source.TXT').decode('ascii', 'replace').splitlines()[1:]
            src = dict(line.split(' ', 1) for line in lines if ' ' in line)
            project, rev = src.get('project'), src.get('revision')
            rec = read(inst, 'Build.REC')
            name, version, srcs, image = record(rec)
            if not project or not name_ok(project) or not rev or not re.fullmatch('[0-9]+', rev):
                raise SystemExit(f'{app}: its source record names no valid project or revision')
            if any(not name_ok(n) for n in srcs):
                raise SystemExit(f'{app}: its build record names a source outside the name rule')
            if name != app or (len(elf), zlib.crc32(elf)) != image:
                raise SystemExit(f'the installed App.ELF or the record names another application: {name}')
            cp = os.path.join(modern, 'History', project, rev)
            for n, (size, crc) in srcs.items():
                data = read(cp, n) if os.path.exists(os.path.join(cp, n)) else None
                if data is None or (len(data), zlib.crc32(data)) != (size, crc):
                    raise SystemExit(f'checkpoint {rev} of {project}: {n} is missing or differs from the record')
                sources.append((n, data))
        icon = None
        if (manifest.endswith(b'\nicon=Icon.RAW\n') and not any(n == 'Icon.RAW' for n, _ in sources)
                and os.path.isfile(os.path.join(inst, 'Icon.RAW'))):
            if os.path.getsize(os.path.join(inst, 'Icon.RAW')) == 5120:
                icon = read(inst, 'Icon.RAW')
    data = pack(manifest, elf, rec, sources, icon=icon)
    with open(out, 'wb') as f:
        f.write(data)
    print(f'{app} of project {project}, revision {rev}: {len(sources)} sources, {len(data)} bytes in {out}')
    return data


if __name__ == '__main__':
    if len(sys.argv) == 5 and sys.argv[1] == 'export':
        export(*sys.argv[2:])
    elif len(sys.argv) == 3 and sys.argv[1] == 'check':
        with open(sys.argv[2], 'rb') as package:
            members = unpack(package.read((4 << 20) + 1))
        for n, d in members:
            print(f'{n} {len(d)} bytes, CRC-32 {zlib.crc32(d):08x}')
    else:
        raise SystemExit(__doc__)
