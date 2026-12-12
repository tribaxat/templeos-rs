"""Exports an installed application of a disk image as one archive that reproduces it (AD18, #63,
docs/AD18-Packages.md).

Usage: py -I tools/scripts/app_export.py <disk.img> <app> <out.tar>

Reads drive C, the data partition of the AD19 layout, with the independent RedSea reader of
redsea_extract.py, and finds the application under Modern/Apps/<app>/: its source record
Source.TXT names the project and the revision (the checkpoint app_install made), and its build
record Build.REC the sources, the toolchain and the image. Every source of the record must be in
Modern/History/<project>/<revision>/ with the record's size and CRC-32, the checkpoint's Build.REC
and App.ELF must equal the installed ones, and the image must match the record's line. Then it
writes a tar file, the same bytes for the same disk (sorted, mode 0644, time 0), holding:

  Build.REC, Source.TXT, App.TXT, App.ELF    the installed application
  src/<name>                                 the sources of the revision
  history/<n>/<file>                         every checkpoint of the project

Building src/ as the project <project> with the SDK the record names (`build <app> <release>`)
gives App.ELF again; test_ad18_packages.py does that in a blank VM. Exit 1 with the reason when a
check fails.
"""
import io
import os
import re
import struct
import sys
import tarfile
import tempfile
import zlib

# A RedSea name of the file service (klib::app::name): the disk is untrusted, so only such names
# and decimal revisions are joined into host paths.
NAME = re.compile(r'[A-Za-z0-9_\-][A-Za-z0-9_.\-]{0,36}')


def name_ok(n):
    """klib::app::name: 1 to 37 bytes of A-Z a-z 0-9 _ . -, no leading dot, no .Z suffix."""
    return bool(NAME.fullmatch(n)) and not n.lower().endswith('.z')
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install  # noqa: E402
import redsea_extract  # noqa: E402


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
        if not os.path.exists(os.path.join(inst, 'Build.REC')):
            raise SystemExit(f'{app} was installed without a build record (a remote or host build)')
        lines = read(inst, 'Source.TXT').decode('ascii', 'replace').splitlines()[1:]
        src = dict(line.split(' ', 1) for line in lines if ' ' in line)
        project, rev = src.get('project'), src.get('revision')
        rec = read(inst, 'Build.REC')
        name, version, srcs, image = record(rec)
        if not project or not name_ok(project) or not rev or not re.fullmatch('[0-9]+', rev):
            raise SystemExit(f'{app}: its source record names no valid project or revision')
        if any(not name_ok(n) for n in srcs):
            raise SystemExit(f'{app}: its build record names a source outside the name rule')
        elf = read(inst, 'App.ELF')
        if name != app or (len(elf), zlib.crc32(elf)) != image:
            raise SystemExit(f'the installed App.ELF or the record names another application: {name}')
        hist = os.path.join(modern, 'History', project)
        cp = os.path.join(hist, rev)
        members = {n: read(inst, n) for n in ('Build.REC', 'Source.TXT', 'App.TXT', 'App.ELF')}
        for n, (size, crc) in srcs.items():
            data = read(cp, n) if os.path.exists(os.path.join(cp, n)) else None
            if data is None or (len(data), zlib.crc32(data)) != (size, crc):
                raise SystemExit(f'checkpoint {rev} of {project}: {n} is missing or differs from the record')
            members['src/' + n] = data
        for n in ('Build.REC', 'App.ELF'):
            if read(cp, n) != members[n]:
                raise SystemExit(f'checkpoint {rev} of {project}: {n} differs from the installed one')
        for n in sorted((c for c in os.listdir(hist) if re.fullmatch('[0-9]+', c) and os.path.isdir(os.path.join(hist, c))), key=int):
            for f in sorted(os.listdir(os.path.join(hist, n))):
                if os.path.isfile(os.path.join(hist, n, f)):
                    members[f'history/{n}/{f}'] = read(hist, n, f)
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode='w', format=tarfile.USTAR_FORMAT) as t:
        for n in sorted(members):
            info = tarfile.TarInfo(n)
            info.size, info.mode, info.mtime = len(members[n]), 0o644, 0
            t.addfile(info, io.BytesIO(members[n]))
    with open(out, 'wb') as f:
        f.write(buf.getvalue())
    print(f'{app} {version} of project {project}, revision {rev}: {len(srcs)} sources, '
          f'{sum(1 for m in members if m.startswith("history/"))} history files, {len(buf.getvalue())} bytes in {out}')
    return project, name, version


if __name__ == '__main__':
    if len(sys.argv) != 4:
        raise SystemExit(__doc__)
    export(*sys.argv[1:])
