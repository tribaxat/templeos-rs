"""Keeps UI screenshots as a record of progress in docs/screenshots/.

Usage: py -I tools/scripts/shots.py add AREA IMAGE... [--date YYYY-MM-DD|mtime] [--note TEXT]
       py -I tools/scripts/shots.py --test      self-check, writes only to a temporary directory

AREA is a short lowercase tag for what the image shows: compat-desktop, compat-apps, ad11-display,
ad11-windows, ad12-shell, ad12-editor, ad12-terminal and so on. IMAGE is a binary PPM as QEMU's
screendump writes it, or a PNG. The source's local modification time supplies YYYY-MM-DD-HHMMSS
in YYYY-MM-DD-HHMMSS-AREA-NAME.png. An explicit date overrides only the day. The gallery lists
the newest timestamps first and skips previously recorded images.
"""
import datetime
import hashlib
import os
import re
import struct
import sys
import tempfile
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DIR = os.path.join(ROOT, 'docs', 'screenshots')
HEAD = ('# Screenshots\n\n'
        'Screenshots appear newest first by local source modification time. Add images with\n'
        '`py -I tools/scripts/shots.py add AREA IMAGE...`.\n\n'
        'For older images without a matching source, “commit” marks the first commit time on the '
        'recorded day. “Date only” uses midnight as a placeholder.\n\n'
        '| Local time | Image | Pixels | Source | Note |\n|---|---|---|---|---|\n')


def ppm(data):
    """Width, height and RGB bytes of a binary PPM with no comments and maxval 255."""
    m = re.match(rb'P6\s+(\d+)\s+(\d+)\s+255\s', data)
    if not m:
        raise ValueError('not a binary PPM with maxval 255')
    w, h = int(m.group(1)), int(m.group(2))
    rgb = data[m.end():m.end() + w * h * 3]
    if len(rgb) != w * h * 3:
        raise ValueError('PPM is truncated')
    return w, h, rgb


def png(w, h, rgb):
    def chunk(kind, body):
        return struct.pack('>I', len(body)) + kind + body + struct.pack('>I', zlib.crc32(kind + body))
    rows = b''.join(b'\0' + rgb[y * w * 3:(y + 1) * w * 3] for y in range(h))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(rows, 9)) + chunk(b'IEND', b''))


def add(area, paths, date, note, out=DIR):
    index = os.path.join(out, 'README.md')
    os.makedirs(out, exist_ok=True)
    rows = []
    if os.path.exists(index):
        with open(index, encoding='utf-8') as f:
            rows = [line for line in f if re.match(r'^\| \d{4}-', line)]
    day = datetime.date.fromisoformat(date) if date and date != 'mtime' else None
    for path in paths:
        data = open(path, 'rb').read()
        if data.startswith(b'P6'):
            w, h, rgb = ppm(data)
            pixels, data = hashlib.sha256(rgb).hexdigest()[:12], png(w, h, rgb)
        elif data.startswith(b'\x89PNG'):
            pixels = hashlib.sha256(data).hexdigest()[:12]   # shortcut: a PNG is hashed by its bytes, not decoded
        else:
            print(f'skip {path}: neither PPM nor PNG')
            continue
        if any(f'| {pixels} |' in row for row in rows):
            print(f'skip {path}: already recorded as {pixels}')
            continue
        stamp = datetime.datetime.fromtimestamp(os.path.getmtime(path))
        if day:
            stamp = datetime.datetime.combine(day, stamp.time())
        stem = re.sub(r'[^A-Za-z0-9.-]+', '-', os.path.splitext(os.path.basename(path))[0])
        base = f'{stamp:%Y-%m-%d-%H%M%S}-{area}-{stem}'
        name, n = f'{base}.png', 2
        while os.path.exists(os.path.join(out, name)):
            name, n = f'{base}-{n}.png', n + 1
        with open(os.path.join(out, name), 'wb') as f:
            f.write(data)
        source = os.path.abspath(path).replace(os.sep, '/')
        source = source[source.find('/target/') + 1:] if '/target/' in source else os.path.basename(path)
        rows.append(f'| {stamp:%Y-%m-%d %H:%M:%S} | [{name}]({name}) | {pixels} | `{source}` | {note} |\n')
        print(f'added {name}')
    with open(index, 'w', encoding='utf-8', newline='\n') as f:
        f.write(HEAD)
        f.writelines(sorted(rows, reverse=True))


def test():
    with tempfile.TemporaryDirectory() as tmp:
        src = os.path.join(tmp, 'a b.ppm')
        with open(src, 'wb') as f:
            f.write(b'P6\n2 1\n255\n' + bytes([255, 0, 0, 0, 0, 255]))
        out = os.path.join(tmp, 'shots')
        when = datetime.datetime(2026, 1, 3, 9, 8, 7).timestamp()
        os.utime(src, (when, when))
        add('t', [src, src], '2026-01-02', 'n', out)
        files = sorted(os.listdir(out))
        assert files == ['2026-01-02-090807-t-a-b.png', 'README.md'], files
        data = open(os.path.join(out, files[0]), 'rb').read()
        assert data.startswith(b'\x89PNG') and zlib.decompress(data[41:-16]) == bytes([0, 255, 0, 0, 0, 0, 255])
        for offset, date in [(0, None), (60, 'mtime'), (-60, None), (0, None)]:
            with open(src, 'wb') as f:
                f.write(b'P6\n1 1\n255\n' + bytes([offset + 60, len(os.listdir(out)), 0]))
            os.utime(src, (when + offset, when + offset))
            add('t', [src], date, '', out)
        with open(os.path.join(out, 'README.md'), encoding='utf-8') as f:
            rows = [line for line in f if line.startswith('| 2026')]
        assert [line[2:21] for line in rows] == [
            '2026-01-03 09:09:07', '2026-01-03 09:08:07', '2026-01-03 09:08:07',
            '2026-01-03 09:07:07', '2026-01-02 09:08:07']
        assert os.path.exists(os.path.join(out, '2026-01-03-090807-t-a-b-2.png'))
        try:
            ppm(b'P6\n2 2\n255\n\0')
            raise AssertionError('truncated PPM accepted')
        except ValueError:
            pass
    print('ok')


def main(args):
    if args == ['--test']:
        return test()
    opts = {}
    for key in ('--date', '--note'):
        if key in args:
            i = args.index(key)
            opts[key] = args[i + 1]
            del args[i:i + 2]
    if len(args) < 3 or args[0] != 'add':
        sys.exit(__doc__)
    add(args[1], args[2:], opts.get('--date'), opts.get('--note', ''))


if __name__ == '__main__':
    main(sys.argv[1:])
