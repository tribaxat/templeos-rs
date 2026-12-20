"""AD18 package codec shared with the standalone SDK. No repository imports."""
import hashlib
import re
import zlib

# A RedSea name of the file service (klib::app::name): the disk is untrusted, so only such names
# and decimal revisions are joined into host paths.
NAME = re.compile(r'[A-Za-z0-9_\-][A-Za-z0-9_.\-]{0,36}')


# Files a build or an install writes, never sources (klib::pkg::is_source).
MADE = {'App.ELF', 'App.TXT', 'Build.REC', 'Build.MAN', 'Build.SIG', 'Link.TMP', 'Deps.TMP'}


def name_ok(n):
    """klib::app::name: 1 to 37 bytes of A-Z a-z 0-9 _ . -, no leading dot, no .Z suffix."""
    return bool(NAME.fullmatch(n)) and not n.lower().endswith('.z')


def pack(manifest, image, record, sources, *, icon=None):
    """The package bytes (klib::xfile::pack): sources [(name, bytes)] in name order."""
    limit = 29 if icon is None else 28
    if len(sources) > limit:
        raise SystemExit(f'{len(sources)} sources, more than a package carries ({limit})')
    if icon is not None and any(n == 'Icon.RAW' for n, _ in sources):
        raise SystemExit('duplicate Icon.RAW in checkpoint')
    out = b'XFILE 1\n'
    members = [('App.TXT', manifest), ('App.ELF', image)]
    if icon is not None:
        if len(icon) != (16**2 + 32**2)*4:
            raise SystemExit('expected 16 and 32 pixel RGBA rasters')
        members.append(('Icon.RAW', icon))
    if record is not None:
        members += [('Build.REC', record)] + [('src/' + n, d) for n, d in sorted(sources)]
    for n, d in members:
        out += f'member {n} {len(d)}\n'.encode() + d
    return out + f'sha256 {hashlib.sha256(out).hexdigest()}\n'.encode()


def unpack(data):
    """[(member name, bytes)] of a package, its digest and format checked; SystemExit otherwise."""
    if len(data) > 4 << 20:
        raise SystemExit('package exceeds 4 MiB')
    stop = len(data) - 72
    if stop < 8 or data[stop:] != f'sha256 {hashlib.sha256(memoryview(data)[:stop]).hexdigest()}\n'.encode():
        raise SystemExit('not an .XFILE: its digest does not match')
    if not data.startswith(b'XFILE 1\n'):
        raise SystemExit('not an .XFILE of version 1')
    pos, out = 8, []
    while pos < stop:
        if len(out) == 32:
            raise SystemExit('more than 32 checkpoint members')
        end = data.find(b'\n', pos, min(stop, pos + 64))
        m = re.fullmatch(rb'member ([!-~]+) (0|[1-9][0-9]*)', data[pos:end]) if end > pos else None
        if not m or end + 1 + int(m[2]) > stop:
            raise SystemExit('a member of the package is malformed')
        pos = end + 1 + int(m[2])
        out.append((m[1].decode(), data[end + 1:pos]))
    names = [n for n, _ in out]
    if names[2:3] == ['Icon.RAW']:
        if 'src/Icon.RAW' in names:
            raise SystemExit('duplicate Icon.RAW in checkpoint')
        names.pop(2)
    srcs = names[3:]
    sizes = dict(out)
    # The bounds of klib::xfile::unpack: 29 sources (with the three other members, the 32 files of a
    # checkpoint), a 256-byte manifest and an 8 KiB record.
    if names[:2] != ['App.TXT', 'App.ELF'] or names[2:3] not in ([], ['Build.REC']) or srcs != sorted(set(srcs)) \
            or len(srcs) > 29 or len(sizes['App.TXT']) > 256 or len(sizes.get('Build.REC', b'')) > 8192 \
            or any(not n.startswith('src/') or not name_ok(n[4:]) or n[4:] in MADE or n.endswith('.XFILE') for n in srcs):
        raise SystemExit(f'the members are not those of the format: {names}')
    return out


def binary(name, version, image, memory=16, *, opens=(), icon=None):
    """Make a binary-only ABI 1 package. The guest loader checks the image at install."""
    if not name_ok(name) or not 1 <= version <= 0xffffffff or not 16 <= memory <= 0xffffffff:
        raise SystemExit('invalid name, version or memory grant')
    grant = f'memory={memory}\n' if memory != 16 else ''
    manifest = (f'name={name}\nabi=1\nversion={version}\nsize={len(image)}\n'
                f'crc={zlib.crc32(image):08x}\n{grant}').encode()
    if (not isinstance(opens, (list, tuple)) or len(opens) > 8
            or not all(isinstance(s, str) and re.fullmatch('[a-z0-9]{1,8}', s) for s in opens)
            or len(set(opens)) != len(opens)):
        raise SystemExit('invalid file endings')
    if opens:
        manifest += ('opens=' + ','.join(opens) + '\n').encode('ascii')
    if icon is not None:
        manifest += b'icon=Icon.RAW\n'
    data = pack(manifest, image, None, [], icon=icon)
    if len(data) > 4 << 20:
        raise SystemExit(f'{name} exceeds the 4 MiB package bound')
    return data
