"""The AD9 command shell, issue #44 (docs/AD9-Shell-Contract.md), in one modern-profile boot of
the debug kernel under QEMU on an NVMe disk image.

Usage: py -I tools/scripts/test_ad9_shell.py

1. Makes target/ad9shell/disk.img (256 MiB) and installs onto it with a compatibility boot of a
   KERNEL_NVME=qemu kernel, as test_ad7_services.py does.
2. Builds the session tools/fixtures/ad9/sup.rs, the shell tools/apps/shell.rs, the command
   image tools/fixtures/ad9/tool.rs and tools/fixtures/ad9/big.rs (too large to start) with
   rustc for x86_64-unknown-none (D15). Modern/Run.TXT lists them in that order, the session
   with the sizes and CRC-32 of the last two, which it installs as applications.
3. Boots the modern profile under TOS_QEMU_ARGS_BASE (default "-accel whpx -cpu host"). The
   session types its script into the shell, a line per prompt, and logs `[NN] line|out|err`.
   The test compares that log with EXPECT line by line, needs `shell exit 0`, the kernel's
   counts equal at the start and the end with no file, handle, channel or queued byte left,
   and no halt or fault dump.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU and rustc with the x86_64-unknown-none target.
"""
import os
import re
import shutil
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad9shell')
DISK = 'target/ad9shell/disk.img'
IMAGES = [('Ad9Sup.ELF', 'tools/fixtures/ad9/sup.rs'), ('Shell.ELF', 'tools/apps/shell.rs'),
          ('Tool.ELF', 'tools/fixtures/ad9/tool.rs'), ('Big.ELF', 'tools/fixtures/ad9/big.rs')]
# What the shell writes for each line of the session's script, in order: (stream, text).
EXPECT = [
    ("args a 'b c' \"d  e\" f\\ g h''", [('out', '[a][b c][d  e][f g][h]')]),
    ('args $?', [('out', '[0]')]),
    ('args $NOPE', [('err', 'shell: unset variable: $NOPE')]),
    ('args $?', [('out', '[2]')]),
    ('X=1 Y=$X', []),
    ('args $X$Y ${X}z "$Y"', [('out', '[11][1z][1]')]),
    ('Z=9 env', [('out', 'cwd=/'), ('out', 'X=1'), ('out', 'Y=1'), ('out', 'Z=9')]),
    ('unset X', []),
    ('args $X', [('err', 'shell: unset variable: $X')]),
    ('cd w', []),
    ('env', [('out', 'cwd=/w'), ('out', 'Y=1')]),
    ('args *.txt', [('out', '[a.txt][b.txt]')]),
    ("args ?.txt '*.txt' \\*.txt", [('out', '[a.txt][b.txt][*.txt][*.txt]')]),
    ('args *.md', [('err', 'shell: no match for pattern: *.md')]),
    ('args $?', [('out', '[2]')]),
    ('args ../*/ /w/b*', [('out', '[../Pkg/][../w/][/w/b.txt]')]),
    ('args [x]', [('err', 'shell: reserved syntax: [x]')]),
    ('cat <a.txt', [('out', 'alpha')]),
    ('args one two >out.txt', []),
    ('args three >>out.txt', []),
    ('cat <out.txt', [('out', '[one][two]'), ('out', '[three]')]),
    ('x:y >out.txt', [('err', 'shell: x:y: command not found')]),
    ('cat <out.txt', [('out', '[one][two]'), ('out', '[three]')]),
    ('warn oops 2>err.txt', []),
    ('cat <err.txt', [('out', '[oops]')]),
    ('warn both >o2.txt 2>&1', []),
    ('cat <o2.txt', [('out', '[both]')]),
    ('warn early 2>&1 >o3.txt', [('out', '[early]')]),
    ('cat <o3.txt', []),
    ('cat <missing.txt', [('err', 'shell: missing.txt: no such file or directory')]),
    ('args $?', [('out', '[1]')]),
    ('args a b | cat | cat', [('out', '[a][b]')]),
    ('warn x 2>&1 | cat', [('out', '[x]')]),
    ('status 7', []),
    ('args $?', [('out', '[7]')]),
    ('status 300', [('err', 'shell: status: exited with 300')]),
    ('args $?', [('out', '[125]')]),
    ('fault', [('err', 'shell: fault: fault 14')]),
    ('args $?', [('out', '[131]')]),
    ('args x | nosuch', [('err', 'shell: nosuch (stage 2): command not found')]),
    ('args $?', [('out', '[127]')]),
    ('big', [('err', 'shell: big: out of resources')]),
    ('args $?', [('out', '[126]')]),
    ('cd /w | args', [('err', 'shell: built-in in a pipeline (stage 1): cd')]),
    ('launch spin', [('out', 'launched 0')]),
    ('cat', [('out', 'typed')]),
    ('spin', [('err', 'spinning')]),
    ('args $?', [('out', '[130]')]),
    # #45: the sequential pipe buffer's bound, and a cancel in a middle stage.
    ('flood 1048576 | count', [('out', '1048576')]),
    ('flood 1048577 | count', [('err', 'shell: flood (stage 1): output exceeds the 1 MiB pipe buffer')]),
    ('args $?', [('out', '[132]')]),
    ('flood | count | args', [('err', 'shell: flood (stage 1): output exceeds the 1 MiB pipe buffer')]),
    ('args $?', [('out', '[132]')]),
    ('args x | spin | args', [('err', 'spinning')]),
    ('args $?', [('out', '[130]')]),
    ('cd /nope', [('err', 'shell: cd: /nope: not a directory')]),
    ('args $?', [('out', '[1]')]),
    ('>f', [('err', 'shell: missing command')]),
    ('args a ; b', [('err', 'shell: reserved syntax: ;')]),
    ('', []),
    ('args $?', [('out', '[2]')]),
]


def compile(images):
    """Builds each (elf, source) of `images` into OUT with rustc for x86_64-unknown-none (D15)."""
    for elf, src in images:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'opt-level=1',
               '-C', 'link-arg=--entry=_start', '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie',
               '-C', 'strip=debuginfo', '-o', os.path.join(OUT, elf), src]
        subprocess.run(cmd, check=True, cwd=ROOT)


def build():
    """The four images; returns the bytes of the tool and of big."""
    compile(IMAGES)
    return [open(os.path.join(OUT, e), 'rb').read() for e in ('Tool.ELF', 'Big.ELF')]


def image(tool, big):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in IMAGES:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    args = f'{len(tool)} {zlib.crc32(tool):08x} {len(big)} {zlib.crc32(big):08x}'
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/Ad9Sup.ELF {args}\n' + ''.join(f'/Modern/{e}\n' for e, _ in IMAGES[1:]))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def boot(base, img):
    """Boots the modern profile from the image `img` with DISK on QEMU's NVMe model."""
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = f'{base} -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad9sh0,drive=nv0'
    return run_kernel.run(keys=None, timeout=240, image=img, boot_profile=b'modern',
                          ready=('modern', 1))


def transcript(log):
    """The session's log as {step: [(kind, text)]} and the lines it sent."""
    steps, sent = {}, {}
    for l in log.splitlines():
        m = re.match(r'proc 1: \[(\d+)\] (line|out|err) ?(.*)$', l)
        if not m:
            continue
        n, kind, text = int(m.group(1)), m.group(2), m.group(3)
        if kind == 'line':
            sent[n] = text
        else:
            steps.setdefault(n, []).append((kind, text))
    return steps, sent


def judge(log):
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((l for l in lines if l.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'missing: {need}' for need in ('nvme: 1 of 6 partitions mounted', 'proc 1: ad9 setup ok', 'proc 1: ad9 calls ok',
                                             'proc 1: ad9 lost reader ok', 'ends: cancelling what it launched',
                                             'proc 1: shell exit 0', 'modern: every process has ended')
             if not any(need in l for l in lines)]
    steps, sent = transcript(log)
    for i, (line, want) in enumerate(EXPECT, 1):
        # debug_write shows bytes outside 0x20 to 0x7E as `?`.
        if sent.get(i) != line:
            fails.append(f'line {i}: sent {sent.get(i)!r}, expected {line!r}')
        if steps.get(i, []) != want:
            fails.append(f'line {i} {line!r}: got {steps.get(i, [])}, expected {want}')
    extra = {k: v for k, v in steps.items() if k == 0 or k > len(EXPECT)}
    if extra:
        fails.append(f'output outside the script: {extra}')
    return fails + leftovers(lines), None


def leftovers(lines):
    """The kernel's counts equal at the start and the end, nothing left open, no halt or fault."""
    fails = []
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', l) for l in lines) if m}
    if 'start' not in counts or counts['start'] != counts.get('end'):
        fails.append(f'counts start and end differ: {counts}')
    if not counts.get('end', '').endswith('files 0 handles 0 channels 0 queued 0'):
        fails.append(f'counts at the end: {counts.get("end")}')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        fails.append('the kernel halted or dumped a fault')
    return fails


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    tool, big = build()
    log = boot(base, image(tool, big))
    with open(os.path.join(OUT, 'serial.log'), 'w', newline='\n') as f:
        f.write(log)
    fails, not_run = judge(log)
    if not_run:
        print('not run:', not_run)
        return 2
    steps, sent = transcript(log)
    for i in sorted(sent):
        print(f'  $ {sent[i]}')
        for kind, text in steps.get(i, []):
            print(f'    {kind}: {text}')
    for f in fails:
        print('FAIL', f)
    print('test_ad9_shell:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
