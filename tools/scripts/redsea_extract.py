"""Extract a TempleOS RedSea ISO or MBR disk image to a directory, expanding .Z files.

Usage: py -I redsea_extract.py <iso-or-disk-image> <outdir> [mbr-slot 0-3]

The TempleOS distro ISO is a stub ISO9660/El Torito wrapper around a RedSea
file system (512-byte blocks, 64-byte directory entries, contiguous files).
Files ending in .Z use TempleOS's own LZW variant (Kernel/Compress.HC);
they are written expanded, without the .Z suffix.
"""
import os
import struct
import sys

BLK = 512
ATTR_DIR = 0x10
ATTR_DELETED = 0x100
CT_NONE, CT_7_BIT, CT_8_BIT = 1, 2, 3
MAX_BITS = 12


def expand(data):
    """Port of ArcExpandBuf/ArcGetTableEntry from Kernel/Compress.HC."""
    csize, esize, ctype = struct.unpack_from('<qqB', data, 0)
    body = data[17:csize]
    if ctype == CT_NONE:
        return bytes(body[:esize])
    assert ctype in (CT_7_BIT, CT_8_BIT), f'bad compression type {ctype}'
    min_bits = 7 if ctype == CT_7_BIT else 8
    min_entry = 1 << min_bits
    n = 1 << MAX_BITS
    base = [0] * n      # entry.basecode
    ch = [0] * n        # entry.ch
    nxt = [-1] * n      # entry.next
    head = [-1] * n     # hash[code]: entries whose basecode is code

    src_pos, src_size = 0, len(body) * 8
    st = {'free': min_entry, 'next_bits': min_bits + 1, 'cur': -1, 'next': -1}
    st['limit'] = 1 << st['next_bits']

    def get_entry():
        i = st['free']
        st['cur'] = st['next']
        if st['next_bits'] < MAX_BITS:
            st['next'] = i
            i += 1
            if i == st['limit']:
                st['next_bits'] += 1
                st['limit'] = 1 << st['next_bits']
        else:
            # table full: recycle the next entry that is not a prefix of another
            while True:
                i += 1
                if i == st['limit']:
                    i = min_entry
                if head[i] < 0:
                    break
            st['next'] = i
            b = base[i]
            if head[b] == i:
                head[b] = nxt[i]
            else:
                p = head[b]
                while p >= 0:
                    if nxt[p] == i:
                        nxt[p] = nxt[i]
                        break
                    p = nxt[p]
        st['free'] = i

    def read():
        nonlocal src_pos
        w = st['next_bits']
        byte = src_pos >> 3   # a code spans at most 3 bytes
        v = (int.from_bytes(body[byte:byte + 3], 'little') >> (src_pos & 7)) & ((1 << w) - 1)
        src_pos += w
        return v

    get_entry()
    out = bytearray()
    last = read()
    out.append(last)
    get_entry()
    last_ch = last
    while len(out) < esize and src_pos + st['next_bits'] <= src_size:
        code0 = read()
        stk = []
        if st['cur'] == code0:   # code not in table yet (KwKwK case)
            stk.append(last_ch)
            code = last
        else:
            code = code0
        while code >= min_entry:
            stk.append(ch[code])
            code = base[code]
        stk.append(code)
        last_ch = code
        cur = st['cur']
        base[cur] = last
        ch[cur] = last_ch
        nxt[cur] = head[last]
        head[last] = cur
        get_entry()
        out.extend(reversed(stk))
        last = code0
    assert len(out) >= esize, f'short expand: {len(out)} < {esize}'
    return bytes(out[:esize])


def walk(f, clus, size, out, stats):
    os.makedirs(out, exist_ok=True)
    f.seek(clus * BLK)
    data = f.read(size)
    # entry 0 is the directory itself (named '.' only in the root), entry 1 is '..'
    for i in range(128, len(data), 64):
        e = data[i:i + 64]
        attr = struct.unpack_from('<H', e, 0)[0]
        name = e[2:40].split(b'\0')[0].decode('latin-1')
        if not name:
            break
        if name in ('.', '..') or attr & ATTR_DELETED:
            continue
        # trust boundary: names come from the image
        assert '/' not in name and chr(92) not in name and ':' not in name, name
        c, s = struct.unpack_from('<qq', e, 40)
        if attr & ATTR_DIR:
            walk(f, c, s, os.path.join(out, name), stats)
            continue
        blob = b''
        if s:   # an empty file has clus -1 (FileSysRedSea.HC:526)
            f.seek(c * BLK)
            blob = f.read(s)
        if name.endswith('.Z'):
            try:
                blob, name = expand(blob), name[:-2]
            except Exception as ex:  # keep the raw file, report it
                stats['failed'].append(f'{out}/{name}: {ex}')
        with open(os.path.join(out, name), 'wb') as o:
            o.write(blob)
        stats['files'] += 1
        stats['bytes'] += len(blob)


def find_redsea(f, prt=None):
    """Return the block number of the RedSea boot block in an ISO or disk image.

    Disk images follow BlkDevAdd in Kernel/BlkDev/DskAddDev.HC:80-152: a RedSea
    partition has MBR type 0x88, or a FAT32 type with 0x88 in its boot block.
    prt picks an MBR slot (0-3); the default is the first RedSea partition.
    """
    f.seek(0)
    mbr = f.read(BLK)
    if mbr[510:] == b'\x55\xaa':
        if mbr[3] == 0x88:   # whole drive formatted as RedSea, no partition table
            return 0
        # shortcut: primary partitions only, follow type 5/15 chains if an image ever uses them
        for i in range(4) if prt is None else [prt]:
            ptype, offset = mbr[446 + 16 * i + 4], struct.unpack_from('<I', mbr, 446 + 16 * i + 8)[0]
            f.seek(offset * BLK)
            if ptype == 0x88 or ptype in (0x0B, 0x0C, 0x1B, 0x1C, 0x8B, 0x8C) and f.read(4)[3:] == b'\x88':
                return offset
        raise SystemExit('no RedSea partition in the MBR')
    # El Torito boot record (sector 17) -> boot catalog -> boot image LBA
    f.seek(17 * 2048)
    cat = struct.unpack_from('<I', f.read(2048), 71)[0]
    f.seek(cat * 2048 + 32)
    boot_lba = struct.unpack_from('<I', f.read(32), 8)[0]
    # sector boot_lba holds the CD boot loader; the RedSea boot block follows it
    return (boot_lba + 1) * 4


def main(iso, out, prt=None):
    with open(iso, 'rb') as f:
        f.seek(find_redsea(f, prt) * BLK)
        hdr = f.read(BLK)
        assert hdr[3] == 0x88 and hdr[510:] == b'\x55\xaa', 'no RedSea boot block'
        drv_offset, sects, root, bitmap_sects = struct.unpack_from('<qqqq', hdr, 8)
        print(f'RedSea: drv_offset={drv_offset} sects={sects} root_clus={root} bitmap_sects={bitmap_sects}')
        f.seek(root * BLK)
        root_size = struct.unpack_from('<q', f.read(64), 48)[0]
        stats = {'files': 0, 'bytes': 0, 'failed': []}
        walk(f, root, root_size, out, stats)
        print(f"{stats['files']} files, {stats['bytes']} bytes expanded, {len(stats['failed'])} failed")
        for x in stats['failed']:
            print('FAILED', x)


if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2], int(sys.argv[3]) if len(sys.argv) > 3 else None)
