"""Runs the differential programs inside the kernel and compares their output.

Usage: py -I tools/scripts/test_kernel_diff.py [Name ...]

Every holyc/tests/diff/Name.HC goes into one Test.HC, each behind a byte 1 and its name.
The kernel runs each program in a task of its own and logs "=== Name" before it; what
the program prints must equal Name.txt, the output of the original on the reference
machine. One boot under WHPX, as coordination policy item 8 requires: about 60 seconds.
TOS_QEMU_ARGS replaces the default "-accel whpx", for example "-accel tcg" for a TCG run
(#233), which takes over 300 seconds for all programs and times out.
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402
import guest_events  # noqa: E402
from tos_ref import ROOT   # noqa: E402

DIFF = os.path.join(ROOT, 'holyc/tests/diff')


def main():
    names = sys.argv[1:] or sorted(f[:-3] for f in os.listdir(DIFF) if f.endswith('.HC'))
    bundle = os.path.join(ROOT, f'target/TestDiff-{os.getpid()}.HC')   # run_kernel copies it into the run
    with open(bundle, 'wb') as out:
        for name in names:
            with open(os.path.join(DIFF, name + '.HC'), 'rb') as f:
                out.write(b'\x01' + name.encode() + b'\n' + f.read().split(b'\0')[0])
    try:
        log = run_kernel.run(timeout=300, test=bundle, keys=None,
                             qemu_args=os.environ.get('TOS_QEMU_ARGS', '-accel whpx'))
    finally:
        os.remove(bundle)
    log = guest_events.legacy_text(log).replace('\r\n', '\n')   # preserve original program bytes
    parts = re.split(r'\n=== (\w+)\n', log)   # the kernel starts a new line for each marker
    got = dict(zip(parts[1::2], parts[2::2]))
    failed = []
    for name in names:
        with open(os.path.join(DIFF, name + '.txt'), 'rb') as f:
            want = f.read().decode('latin-1')
        if got.get(name) != want:
            failed.append(name)
            lines = list(zip((got.get(name) or '<not run>').split('\n'), want.split('\n')))
            bad = next((p for p in lines if p[0] != p[1]), ('<shorter or longer>', ''))
            print(f'FAIL {name}: got {bad[0]!r}, want {bad[1]!r}')
    if 'end' not in got:
        print('the kernel did not reach the end of the programs')
        sys.stdout.write(log[-2000:])
    if failed or 'end' not in got:
        raise SystemExit(f'{len(failed)} of {len(names)} programs differ')
    print(f'kernel differential run ok: {len(names)} programs')


if __name__ == '__main__':
    main()
