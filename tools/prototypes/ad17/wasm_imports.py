"""Prints the imports of a WebAssembly module, one `module.name kind` line each, and its
memories' initial and maximum sizes in 64 KiB pages. T1 probe, docs/AD17-Route-Probe.md.

Usage: python3 -I wasm_imports.py file.wasm
"""
import sys

KINDS = ['func', 'table', 'memory', 'global', 'tag']


def leb(b, i):
    r = s = 0
    while True:
        x = b[i]
        i += 1
        r |= (x & 0x7f) << s
        s += 7
        if x < 0x80:
            return r, i


def name(b, i):
    n, i = leb(b, i)
    return b[i:i + n].decode(), i + n


def limits(b, i):
    flags, i = leb(b, i)
    lo, i = leb(b, i)
    hi = None
    if flags & 1:
        hi, i = leb(b, i)
    return (lo, hi), i


def main(path):
    b = open(path, 'rb').read()
    assert b[:8] == b'\0asm\1\0\0\0', 'not a wasm module, version 1'
    i = 8
    while i < len(b):
        sid = b[i]
        size, j = leb(b, i + 1)
        end = j + size
        if sid == 2:  # imports
            count, j = leb(b, j)
            for _ in range(count):
                mod, j = name(b, j)
                field, j = name(b, j)
                kind = b[j]
                j += 1
                print(f'{mod}.{field} {KINDS[kind]}')
                if kind == 0:
                    _, j = leb(b, j)
                elif kind == 1:
                    j += 1
                    _, j = limits(b, j)
                elif kind == 2:
                    lim, j = limits(b, j)
                    print(f'  imported memory pages {lim}')
                elif kind == 3:
                    j += 2
                else:
                    j += 1
                    _, j = leb(b, j)
        elif sid == 5:  # memories
            count, j = leb(b, j)
            for _ in range(count):
                lim, j = limits(b, j)
                print(f'memory pages initial {lim[0]} maximum {lim[1]}')
        i = end


if __name__ == '__main__':
    main(sys.argv[1])
