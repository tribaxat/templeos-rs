"""Run Misc/OSTestSuite.HC on the Rust kernel, in the chunks tos_suite.py runs on the reference machine.

Usage: py -I tools/scripts/test_kernel_suite.py [chunk number ...]

Each chunk boots the kernel once. The chunks are laid into the RAM disk as /Tmp/Suite<k>.HC, with a RawPrint
in TS that logs "suite <i>. <name>" to the serial log as each test starts, and "suite end" and Reboot after the
last test. When both terminals prompt, the script opens a third and types #include "::/Tmp/Suite<k>.HC";.
A chunk may take twice its reference time (docs/OSTestSuite-Reference.md) plus two minutes for the boot, plus
two seconds for each screenshot point.
The kernel is built with KERNEL_TRACE set, so the log also names every throw.

Per test it prints "ran" (the next test started), "skipped on one core" (the six tests that need mp_cnt>1, when
the marker logged mp_cnt=1), "skipped: #177" (BattleLines, whose body tos_suite.chunks drops),
"stalled" (the last test started when the time ran out), "fault" or "panic" (the kernel stopped in it),
or "not reached"; then the throws and unbound kernel functions logged during the test. The logs stay in
target/suite/, and target/suite/result.md holds the table. TOS_QEMU_ARGS defaults to "-accel whpx".
target/suite/shots/chunk<k>/ holds a screen per closing point of each test (tos_suite.with_shots), to compare
by eye with the reference run's shots when a phase closes.
TOS_TREE names a read-only extracted tree, as for run_kernel.py. Run one suite at a time per checkout:
target/suite/ (logs, image, shots) is shared, unlike the run directories of run_kernel.py.
TOS_SUITE_JOBS (default 1) boots that many chunks at once, each a QEMU of its own that counts as one VM lane;
the output keeps the order of the chunks.
"""
import os
import re
import shutil
import sys
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script directory from sys.path
import mkimage     # noqa: E402
import run_kernel  # noqa: E402
import tos_suite   # noqa: E402

# Guest seconds each chunk took on the reference machine; Titanium never ended there.
REF_SECONDS = [833, 275, 554, 380, 412, 529, 300]
ONE_CORE_SKIPS = {'MPRadix', 'LoadTest', 'MPPrint', 'Lock', 'Interrupts', 'CPURep'}
SKIPS = {'BattleLines': 'skipped: #177'}   # tos_suite.chunks keeps only its TS marker
PASSED = ('ran', 'skipped on one core', *SKIPS.values())
OUT = os.path.join(run_kernel.ROOT, 'target/suite')


def kernel_text(text):
    """The chunk with a serial marker at the start of each test and at the end, then Reboot to end QEMU."""
    text = tos_suite.with_shots(text, rb'RawPrint(0,"shot %s\n",ts_name);')
    mark = b'  progress4=ts_i++;'
    text = text.replace(mark, b'  RawPrint(0,"suite %d. %s cores=%d\\n",ts_i,desc,mp_cnt);\n' + mark)
    return text + b'\nRawPrint(0,"suite end\\n");\nReboot;\n'


def results(names, log):
    """(name, outcome, notes) for each test of a chunk, from its serial log."""
    starts = [(m.start(), m.group(1), m.group(2)) for m in re.finditer(r'^suite \d+\. (\w+) cores=(\d+)', log, re.M)]
    ended = 'suite end' in log
    rows = []
    for name in names:
        k = next((j for j, (_, n, _) in enumerate(starts) if n == name), None)
        if k is None:
            rows.append((name, 'not reached', ''))
            continue
        last = k == len(starts) - 1
        part = log[starts[k][0]:starts[k + 1][0] if not last else len(log)]
        if name in ONE_CORE_SKIPS and starts[k][2] == '1' and (not last or ended):
            outcome = 'skipped on one core'
        elif name in SKIPS and (not last or ended):
            outcome = SKIPS[name]
        elif not last or ended:
            outcome = 'ran'
        elif re.search(r'^fault 0x', part, re.M):
            outcome = 'fault'
        elif 'panic' in part.lower():
            outcome = 'panic'
        else:
            outcome = 'stalled'
        # A bare `throw;` has no name: the log then reads "throw  in ...".
        notes = re.findall(r'^(?:throw \S* in .*|unbound: .*)$', part, re.M)
        notes = (n.strip().replace('throw  in', 'throw (no name) in') for n in notes)
        rows.append((name, outcome, '; '.join(dict.fromkeys(notes))))
    return rows


def core_warning(log, qemu_args):
    """A warning when the cores the chunk logged are not the -smp asked for (a failed AP start makes mp_cnt 1 and
    turns the six two-core tests into "skipped on one core"), else None."""
    m = re.search(r'-smp\s+(\d+)', qemu_args)
    want = m.group(1) if m else '1'
    got = set(re.findall(r'^suite \d+\. \w+ cores=(\d+)', log, re.M))
    return f'WARNING: -smp {want} but the tests logged cores={",".join(sorted(got))}' if got - {want} else None


def tally(rows):
    """'<n> ran, <m> skipped of <total>' for result rows."""
    ran = sum(r[1] == 'ran' for r in rows)
    skipped = sum(r[1].startswith('skipped') for r in rows)
    return f'{ran} ran, {skipped} skipped of {len(rows)}'


def main():
    tree = os.environ.get('TOS_TREE') or os.path.join(run_kernel.ROOT, 'extracted/TempleOS')
    parts = tos_suite.chunks(tree=tree)
    picked = [int(a) for a in sys.argv[1:]] or range(len(parts))
    overlay = os.path.join(OUT, 'tree')
    os.makedirs(os.path.join(overlay, 'Tmp'), exist_ok=True)
    pauses = []   # each shot point waits a second for the screendump; allow two
    for k, (_, _, text) in enumerate(parts):
        text = kernel_text(text)
        pauses.append(2 * text.count(b'TsShot;'))
        with open(os.path.join(overlay, f'Tmp/Suite{k}.HC'), 'wb') as f:
            f.write(text)
    image = os.path.join(OUT, 'TempleOS.IMG')   # its own image: the shared cache stays the plain one
    dirs = [tree, os.path.join(run_kernel.ROOT, 'patches'), overlay]
    with open(image, 'wb') as f:   # 64 MB free: the disk tests of the suite write files
        f.write(mkimage.build_image([d for d in dirs if os.path.isdir(d)], 64))
    os.environ.setdefault('TOS_QEMU_ARGS', '-accel whpx')
    os.environ['KERNEL_TRACE'] = '1'

    def chunk(k):
        keys = f'\x14\x01#include "::/Tmp/Suite{k}.HC";\n'
        shots = os.path.join(OUT, f'shots/chunk{k}')
        if os.path.isdir(shots):
            shutil.rmtree(shots)   # an earlier run's screens would mix in
        os.makedirs(shots)
        log = run_kernel.run(2 * REF_SECONDS[k] + 120 + pauses[k], keys=keys, shots=shots, image=image)
        with open(os.path.join(OUT, f'chunk{k}.log'), 'w', encoding='latin-1') as f:
            f.write(log)
        return results(parts[k][1], log), core_warning(log, os.environ['TOS_QEMU_ARGS'])

    rows = []
    try:
        # Threads suffice: each run has its own directory and QEMU, and cargo serialises the builds itself.
        with ThreadPoolExecutor(int(os.environ.get('TOS_SUITE_JOBS') or 1)) as pool:
            for k, (chunk_rows, warning) in zip(picked, pool.map(chunk, picked)):
                label, names, _ = parts[k]
                print(f'chunk{k} {label}: {tally(chunk_rows)}', flush=True)
                if warning:
                    print('  ' + warning, flush=True)
                for name, outcome, notes in chunk_rows:
                    if outcome not in PASSED or outcome in SKIPS.values() or notes:
                        print(f'  {name}: {outcome}' + (f' | {notes}' if notes else ''), flush=True)
                rows += chunk_rows
    finally:
        # Also when a chunk fails to boot: the chunks before it keep their rows.
        with open(os.path.join(OUT, 'result.md'), 'w') as f:
            f.write('| Test | Rust kernel | Notes |\n|---|---|---|\n')
            f.writelines(f'| {n} | {o} | {x} |\n' for n, o, x in rows)
        os.remove(image)   # each run keeps its own copy
    print(f'{tally(rows)} tests; {sum(r[1] not in PASSED for r in rows)} did not run to their end')


if __name__ == '__main__':
    main()
