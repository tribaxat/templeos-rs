"""AD10's text commands, issue #47 (docs/AD10-Text-Contract.md), in one modern-profile boot of
the debug kernel under QEMU on an NVMe disk image.

Usage: py -I tools/scripts/test_ad10_text.py

1. Makes target/ad10text/disk.img (256 MiB) and installs onto it, as test_ad9_shell.py does.
2. Builds the session tools/fixtures/ad10/text_sup.rs, the shell tools/apps/shell.rs, the text
   commands tools/apps/text.rs and the AD9 tool tools/fixtures/ad9/tool.rs. Modern/Run.TXT
   lists them in that order, the session with the sizes and CRC-32 of the last two, which it
   installs as applications.
3. Boots the modern profile. The session types its script into the shell, a line per prompt,
   and logs `[NN] line|out|err`: the reference pipeline `cat | grep | sort | uniq`, errors,
   empty and large input, typed input and a cancel. The test compares each line's standard
   output and standard error with EXPECT (each stream in order; the two may interleave), needs
   `shell exit 0`, the kernel's counts equal at the start and the end with no file, handle,
   channel or queued byte left, and no halt or fault dump.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU and rustc with the x86_64-unknown-none target.
"""
import os
import shutil
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
import test_ad9_shell as ad9  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad10text')
DISK = 'target/ad10text/disk.img'
IMAGES = [('Ad10Text.ELF', 'tools/fixtures/ad10/text_sup.rs'), ('Shell.ELF', 'tools/apps/shell.rs'),
          ('Text.ELF', 'tools/apps/text.rs'), ('Tool.ELF', 'tools/fixtures/ad9/tool.rs')]
# Each line of the session's script, and the lines the shell writes for it on standard output
# and on standard error.
EXPECT = [
    ('cd t', [], []),
    ('cat notes.txt | grep error | sort | uniq', ['error a', 'error z'], []),
    ('args $?', ['[0]'], []),
    ('cat ref.txt | grep error | sort | uniq', ['error a', 'error b'], []),
    ('cat notes.txt | grep error | sort | uniq >out.txt', [], []),
    ('cat out.txt', ['error a', 'error z'], []),
    ('grep -n -i error notes.txt', ['1:error z', '3:error a', '4:error z', '5:ERROR b', '6:error a'], []),
    # /Big.TXT, which test_ad7_services.py's install leaves, is past the service's 64 KiB.
    ('grep -r -n ERROR /', ['/t/notes.txt:5:ERROR b'],
     ['grep: /Big.TXT: io-error: resource-limit', 'grep: /t/bad.txt: io-error: invalid-text']),
    ('args $?', ['[1]'], []),
    ('wc notes.txt', ['5 11 42'], []),
    ('head -n 2 notes.txt', ['error z', 'ok'], []),
    ('tail -n 1 notes.txt', ['error a'], []),
    ('diff notes.txt ref.txt', ['files differ'], []),
    ('args $?', ['[1]'], []),
    ('diff ref.txt ref.txt', [], []),
    ('args $?', ['[0]'], []),
    ('cat missing.txt', [], ['cat: missing.txt: not-found']),
    ('args $?', ['[1]'], []),
    ("cat 'a b'", [], ['cat: a b: not-found']),
    ('cat .x', [], ['cat: .x: invalid-name']),
    ('grep -x a', [], ['grep: -: usage']),
    ('args $?', ['[2]'], []),
    ('grep a /t', [], ['grep: /t: is-a-directory']),
    ('grep ok bad.txt', ['ok'], ['grep: bad.txt: io-error: invalid-text']),
    ('wc empty.txt', ['0 0 0'], []),
    ('sort empty.txt', [], []),
    ('grep x empty.txt', [], []),
    ('args $?', ['[1]'], []),
    ('cat empty.txt | sort | uniq | wc', ['0 0 0'], []),
    ('sort big.txt | head -n 2', ['00000', '00001'], []),
    ('tail -n 1 big.txt', ['00000'], []),
    ('cat big.txt big.txt big.txt | sort | uniq | wc -l', ['10922'], []),
    ('flood 1048576 | wc -c', ['1048576'], []),
    ('flood 1048576 | cat | count', ['1048576'], []),
    ('flood 70000 | grep x', [], ['grep: -: io-error: resource-limit']),
    ('sort', ['a', 'b', 'b'], []),
    ('wc -w', ['3'], []),
    ('grep x', ['x1'], []),
    ('args $?', ['[130]'], []),
]


def image(text, tool):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    args = f'{len(text)} {zlib.crc32(text):08x} {len(tool)} {zlib.crc32(tool):08x}'
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/Ad10Text.ELF {args}\n' + ''.join(f'/Modern/{e}\n' for e, _ in IMAGES[1:]))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log):
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((l for l in lines if l.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing: {need}' for need in ('nvme: 1 of 3 partitions mounted', 'proc 1: ad10 setup ok',
                                             'proc 1: shell exit 0', 'modern: every process has ended')
             if not any(need in l for l in lines)]
    steps, sent = ad9.transcript(log)
    for i, (line, out, err) in enumerate(EXPECT, 1):
        if sent.get(i) != line:
            fails.append(f'line {i}: sent {sent.get(i)!r}, expected {line!r}')
        got = steps.get(i, [])
        for kind, want in (('out', out), ('err', err)):
            have = [t for k, t in got if k == kind]
            if have != want:
                fails.append(f'line {i} {line!r} {kind}: got {have}, expected {want}')
    extra = {k: v for k, v in steps.items() if k == 0 or k > len(EXPECT)}
    if extra:
        fails.append(f'output outside the script: {extra}')
    return fails + ad9.leftovers(lines), None


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad9.OUT, ad9.DISK = OUT, DISK
    ad7.install(base)
    ad9.compile(IMAGES)
    text, tool = (open(os.path.join(OUT, e), 'rb').read() for e in ('Text.ELF', 'Tool.ELF'))
    log = ad9.boot(base, image(text, tool))
    with open(os.path.join(OUT, 'serial.log'), 'w', newline='\n') as f:
        f.write(log)
    fails, not_run = judge(log)
    if not_run:
        print('not run:', not_run)
        return 2
    steps, sent = ad9.transcript(log)
    for i in sorted(sent):
        print(f'  $ {sent[i]}')
        for kind, text in steps.get(i, []):
            print(f'    {kind}: {text}')
    for f in fails:
        print('FAIL', f)
    print('test_ad10_text:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
