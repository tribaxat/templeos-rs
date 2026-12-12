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
import hashlib
import os
import re
import struct
import sys
import tempfile
import zlib

# A RedSea name of the file service (klib::app::name): the disk is untrusted, so only such names
# and decimal revisions are joined into host paths.
NAME = re.compile(r'[A-Za-z0-9_\-][A-Za-z0-9_.\-]{0,36}')


# Files a build or an install writes, never sources (klib::pkg::is_source).
MADE = {'App.ELF', 'App.TXT', 'Build.REC', 'Build.MAN', 'Build.SIG', 'Link.TMP', 'Deps.TMP'}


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


def pack(manifest, image, record, sources):
    """The package bytes (klib::xfile::pack): sources [(name, bytes)] in name order."""
    if len(sources) > 29:
        raise SystemExit(f'{len(sources)} sources, more than a package carries (29)')
    out = b'XFILE 1\n'
    members = [('App.TXT', manifest), ('App.ELF', image)]
    if record is not None:
        members += [('Build.REC', record)] + [('src/' + n, d) for n, d in sorted(sources)]
    for n, d in members:
        out += f'member {n} {len(d)}\n'.encode() + d
    return out + f'sha256 {hashlib.sha256(out).hexdigest()}\n'.encode()


def unpack(data):
    """[(member name, bytes)] of a package, its digest and format checked; SystemExit otherwise."""
    body, line = data[:-72], data[-72:]
    if len(data) > 4 << 20 or line != f'sha256 {hashlib.sha256(body).hexdigest()}\n'.encode():
        raise SystemExit('not an .XFILE: its digest does not match')
    if not body.startswith(b'XFILE 1\n'):
        raise SystemExit('not an .XFILE of version 1')
    rest, out = body[8:], []
    while rest:
        end = rest.find(b'\n', 0, 64)
        m = re.fullmatch(rb'member (\S+) (0|[1-9][0-9]*)', rest[:end]) if end > 0 else None
        if not m or len(rest) < end + 1 + int(m[2]):
            raise SystemExit('a member of the package is malformed')
        out.append((m[1].decode(), rest[end + 1:end + 1 + int(m[2])]))
        rest = rest[end + 1 + int(m[2]):]
    names = [n for n, _ in out]
    srcs = names[3:]
    sizes = dict(out)
    # The bounds of klib::xfile::unpack: 29 sources (with the three other members, the 32 files of a
    # checkpoint), a 256-byte manifest and an 8 KiB record.
    if names[:2] != ['App.TXT', 'App.ELF'] or names[2:3] not in ([], ['Build.REC']) or srcs != sorted(set(srcs)) \
            or len(srcs) > 29 or len(sizes['App.TXT']) > 256 or len(sizes.get('Build.REC', b'')) > 8192 \
            or any(not n.startswith('src/') or not name_ok(n[4:]) or n[4:] in MADE or n.endswith('.XFILE') for n in srcs):
        raise SystemExit(f'the members are not those of the format: {names}')
    return out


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
    data = pack(manifest, elf, rec, sources)
    with open(out, 'wb') as f:
        f.write(data)
    print(f'{app} of project {project}, revision {rev}: {len(sources)} sources, {len(data)} bytes in {out}')
    return data


if __name__ == '__main__':
    if len(sys.argv) == 5 and sys.argv[1] == 'export':
        export(*sys.argv[2:])
    elif len(sys.argv) == 3 and sys.argv[1] == 'check':
        for n, d in unpack(open(sys.argv[2], 'rb').read()):
            print(f'{n} {len(d)} bytes, CRC-32 {zlib.crc32(d):08x}')
    else:
        raise SystemExit(__doc__)
