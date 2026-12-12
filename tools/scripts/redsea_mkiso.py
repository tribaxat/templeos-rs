"""Build a TempleOS RedSea ISO from a directory.

Usage: py -I redsea_mkiso.py <srcdir> <out.iso>

Files are stored as given, contiguous and uncompressed. A file whose name ends
in .Z must already hold .Z-compressed data, because TempleOS expands by name.
The image is a data disc: it has the ISO9660 wrapper TempleOS looks for
(Kernel/BlkDev/DskCDDVD.HC:1-63) but no boot loader.
Layout follows RedSeaFmt, RedSeaMkDir (Kernel/BlkDev/FileSysRedSea.HC) and
RedSeaISO9660 (Adam/Opt/Boot/DskISORedSea.HC:48-117).
"""
import os
import struct
import sys
import time

BLK = 512
ISO_DRV_OFFSET = 88   # 19<<2 + 3 DVD blocks for the boot record, DskISORedSea.HC:165
ATTR_DIR, ATTR_COMPRESSED, ATTR_CONTIGUOUS = 0x10, 0x400, 0x800
FILENAME_BMP = 0x6FFFFFFF_EFFFFFFF_03FF73FB_00000000   # char_bmp_filename, Kernel/StrA.HC:345


def blks(n):
    return (n + BLK - 1) // BLK


def now_cdate(t=None):
    """CDate: days since year 0 in the high half, fraction of a day in the low (Kernel/KDate.HC:8-28).

    t defaults to SOURCE_DATE_EPOCH in UTC when set, otherwise the local time now.
    """
    if t is None:
        epoch = os.environ.get('SOURCE_DATE_EPOCH')
        try:
            t = time.localtime() if epoch is None else time.gmtime(int(epoch))
        except (ValueError, OverflowError, OSError):
            raise SystemExit('invalid SOURCE_DATE_EPOCH')
    y1 = t.tm_year - 1
    days = t.tm_year * 365 + y1 // 4 - y1 // 100 + y1 // 400 - y1 // 4000 + t.tm_yday - 1
    return days << 32 | ((t.tm_hour * 3600 + t.tm_min * 60 + t.tm_sec) << 32) // 86400


def scan(path):
    """Return a sorted list of (name, content); content is bytes for a file, a list for a directory."""
    out = []
    for name in sorted(os.listdir(path)):
        # FileNameChk, Kernel/BlkDev/DskStrA.HC:249
        if len(name) > 37 or not all(ord(c) < 128 and FILENAME_BMP >> ord(c) & 1 for c in name):
            raise SystemExit(f'not a valid TempleOS file name: {os.path.join(path, name)}')
        p = os.path.join(path, name)
        if os.path.isdir(p):
            out.append((name, scan(p)))
        else:
            with open(p, 'rb') as f:
                out.append((name, f.read()))
    return out


def dir_blks(entries):
    return blks((len(entries) + 3) * 64)   # self, '..' and a terminator


def tree_blks(entries):
    return dir_blks(entries) + sum(tree_blks(x) if isinstance(x, list) else blks(len(x)) for _, x in entries)


def build_volume(src, drv_offset, free=0, date=None):
    """Return a RedSea volume whose boot block sits at block drv_offset of the final image.

    src is a directory or the result of scan(); free is the number of blocks left unused;
    date is the CDate of every entry, by default now.
    """
    tree = scan(src) if isinstance(src, str) else src
    res = tree_blks(tree) + free
    bitmap = 1
    while True:   # the bitmap covers the volume, which contains the bitmap
        sects = (drv_offset + 1 + bitmap + res + 3) // 4 * 4 - drv_offset
        n = (sects + BLK * 8 - 1) // (BLK * 8)
        if n == bitmap:
            break
        bitmap = n
    vol = bytearray(sects * BLK)
    data_area = drv_offset + bitmap   # bit 0 of the bitmap is this block, the last bitmap block
    nxt = data_area + 1
    now = now_cdate() if date is None else date

    def put(blk, data):
        at = (blk - drv_offset) * BLK
        vol[at:at + len(data)] = data

    def entry(attr, name, clus, size):
        return struct.pack('<H38sqqQ', attr, name.encode('ascii'), clus, size, now)

    def place(entries, name, parent):
        nonlocal nxt
        clus, size = nxt, dir_blks(entries) * BLK
        nxt += size // BLK
        d = entry(ATTR_DIR | ATTR_CONTIGUOUS, name, clus, size)
        d += entry(ATTR_DIR | ATTR_CONTIGUOUS, '..', parent or clus, 0)
        for n, x in entries:
            if isinstance(x, list):
                d += entry(ATTR_DIR | ATTR_CONTIGUOUS, n, *place(x, n, clus))
            else:
                c = -1   # INVALID_CLUS for an empty file
                if x:
                    c = nxt
                    nxt += blks(len(x))
                    put(c, x)
                d += entry(ATTR_CONTIGUOUS | (ATTR_COMPRESSED if n.endswith('.Z') else 0), n, c, len(x))
        put(clus, d)
        return clus, size

    root, _ = place(tree, '.', 0)
    assert nxt + free <= drv_offset + sects
    put(drv_offset, struct.pack('<3xB4xqqqqq', 0x88, drv_offset, sects, root, bitmap, now))
    vol[510:512] = b'\x55\xaa'
    used = nxt - data_area
    put(drv_offset + 1, ((1 << used) - 1).to_bytes((used + 7) // 8, 'little'))
    return bytes(vol), root


def both32(n):
    return struct.pack('<I', n) + struct.pack('>I', n)


def both16(n):
    return struct.pack('<H', n) + struct.pack('>H', n)


def build_iso(src):
    vol, root = build_volume(src, ISO_DRV_OFFSET)
    img = bytearray(ISO_DRV_OFFSET * BLK) + vol

    def sector(n, data):
        img[n * 2048:n * 2048 + len(data)] = data

    pri = bytearray(2048)   # CISOPriDesc, Kernel/KernelA.HH:2475
    pri[0:7] = b'\x01CD001\x01'
    pri[80:88] = both32(len(img) // 2048)
    pri[120:132] = both16(1) + both16(1) + both16(2048)
    pri[152:160] = both32(root)
    pri[314:329] = b'TempleOS RedSea'   # ISOInit recognises RedSea by this
    pri[877] = 1
    sector(16, pri)
    sector(17, b'\x00CD001\x01EL TORITO SPECIFICATION'.ljust(71, b'\0') + struct.pack('<I', 20))
    pri[0] = 2
    sector(18, pri)
    sector(19, b'\xffCD001\x01')
    cat = bytearray(struct.pack('<H2x8s', 1, b'TempleOS').ljust(30, b'\0') + b'\x55\xaa')
    cat[28:30] = struct.pack('<H', -sum(struct.unpack('<16H', cat)) & 0xFFFF)
    sector(20, cat + struct.pack('<BBHBBHI', 0, 0, 0, 0, 0, 4, 21))   # not bootable
    return bytes(img)


if __name__ == '__main__':
    with open(sys.argv[2], 'wb') as o:
        o.write(build_iso(sys.argv[1]))
