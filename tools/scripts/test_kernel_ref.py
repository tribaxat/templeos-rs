"""Differential test: the Rust kernel against the original TempleOS on the reference machine.

Usage: py -I tools/scripts/test_kernel_ref.py

probes/CpuState.HC prints the original's control registers, selectors, GDT and IDT entries, page
table entries, clock, CPU count, per-core CCPU/TSS fields and the APIC-ID set as "ref key=value"
lines. The Rust kernel logs the same lines. Use identical TOS_QEMU_ARGS (including -smp) for both. Every key
must be equal, except for the differences listed in EXPECTED. Needs vm/ref-base.img.

Nothing is typed into the Rust kernel: it must still run at the time limit of run_kernel.run, and then only
the facts logged by then decide the result (#832). A kernel that ends earlier, by a fault or a reset, fails.
"""
import datetime
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402
import tos_ref      # noqa: E402

# key: (value in the Rust kernel, reason). The original's value still comes from the reference machine.
EXPECTED = {'cr4': ('6B0', 'OSFXSR and OSXMMEXCPT are set: the Rust kernel uses SSE2, the original x87 only (decision 3)')}
for key in ('adam.stk_size', 'task.stk_size'):
    EXPECTED[key] = ('40FE8', 'stacks page-isolated from JIT code; QEMU TCG self-modifying-code handling, issue #15')
ACCESSED = 1 << 40   # the CPU sets this descriptor bit when a segment is loaded


def facts(text):
    return dict(line[4:].split('=', 1) for line in text.splitlines() if line.startswith('ref '))


def norm(key, value):
    if key.startswith('gdt.') and key != 'gdt.tr.type':
        return f'{int(value, 16) & ~ACCESSED:X}'
    return value


def main():
    old = facts(tos_ref.run(os.path.join(HERE, 'probes', 'CpuState.HC')))
    record = {}
    # Typed keys would fail a boot whose limit falls between two of them.
    new = facts(run_kernel.run(keys=None, record=record))
    with open(os.path.join(run_kernel.ROOT, record['run'], 'run.json'), encoding='utf-8') as f:
        result = json.load(f)['result']
    if result['timed_out'] is not True:
        raise SystemExit(f'FAILED: the kernel ended before the time limit (QEMU exit {result["qemu_exit"]}): {record["run"]}')
    if not old or old.keys() != new.keys():
        raise SystemExit(f'FAILED: key sets differ: {sorted(old.keys() ^ new.keys())}; original printed {len(old)} keys')
    bad = 0
    for key in old:
        if key == 'time':   # both read the same QEMU clock, a few seconds apart
            a, b = (datetime.datetime.strptime(v, '%Y-%m-%d %H:%M:%S') for v in (old[key], new[key]))
            ok, note = abs(a - b) < datetime.timedelta(minutes=10), 'within 10 minutes'
        elif key in EXPECTED:
            ok, note = new[key] == EXPECTED[key][0], 'expected difference: ' + EXPECTED[key][1]
        else:
            ok, note = norm(key, old[key]) == norm(key, new[key]), ''
        bad += not ok
        print(f'{"ok  " if ok else "FAIL"} {key:18} original={old[key]:18} rust={new[key]:18} {note}')
    if bad:
        raise SystemExit(f'FAILED: {bad} of {len(old)} facts differ')
    print(f'kernel matches the original: {len(old)} facts')


if __name__ == '__main__':
    main()
