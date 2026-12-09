"""Run Misc/OSTestSuite.HC on the reference machine, split into chunks that run in parallel.

Usage: py -I tools/scripts/tos_suite.py <work dir> [chunks, default 6] [timeout seconds per chunk, default 2400]
Set TOS_QEMU_ARGS="-accel whpx -m 1024"; without an accelerator the suite does not finish in useful time.
Test numbers are kept: tests outside a chunk become "ts_i++;". Titanium gets a chunk of its own,
because it stalls under QEMU. The suite has no assertions; a chunk passes when it runs to its end.
test_kernel_suite.py runs the same chunks on the Rust kernel through chunks().
Screens for review by eye go to <work dir>/shots/chunk<k>/<seq>-<test>.ppm (see with_shots), about 2 MB each.
"""
import os
import re
import subprocess
import sys

root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def chunks(count=6, tree=None):
    """The suite of `tree` (default extracted/TempleOS) as count chunks and Titanium alone: a list of
    (label, test names, HolyC text)."""
    tree = tree or os.path.join(root, 'extracted/TempleOS')
    lines = open(os.path.join(tree, 'Misc/OSTestSuite.HC'), 'rb').read().split(b'\n')
    # UEFI port (#179): DoXCaliber looks for its pop-up once, 100 ms after the #include. A slower compile
    # opens it later, and the suite then sends the game's keys with the pop-up still open and stalls.
    # Both runners take their text from here, so 5.03 and the port run the same wait: up to 5 s, then the
    # original's step as it was.
    i = lines.index(b'  Sleep(100);', lines.index(b'U0 DoXCaliber()'))
    assert lines[i + 1] == b'  if(TaskValidate(task->popup_task)) {'
    lines[i] = b'  for (i=0;i<500 && !TaskValidate(task->popup_task);i++) Sleep(10);'
    # UEFI port (#177): BattleLines' Exit; intermittently lands in the answer line, on 5.03 too, and stalls its
    # chunk. User decision 2026-12-09: the suite keeps its TS marker but no longer runs the game.
    i = lines.index(b'  TS("BattleLines");\tDoBattleLines;')
    lines[i] = b'  TS("BattleLines");'
    start = lines.index(b'  ts_i=0;') + 1
    tail = lines.index(b'  task=User;')          # Prof ... TaskRep share one task: kept together
    end = next(i for i in range(tail, len(lines)) if lines[i].startswith(b'  DeathWait(&task,TRUE);')) + 1

    tests = []                                   # (name, [line indexes])
    for i in range(start, tail):
        m = re.match(rb'  TS\("(\w+)"\);', lines[i])
        if m:
            tests.append((m.group(1).decode(), [i]))
        elif lines[i].strip():
            tests[-1][1].append(i)               # continuation of the previous test
    tail_names = [m.group(1).decode() for i in range(tail, end) if (m := re.match(rb'  TS\("(\w+)"\)', lines[i]))]

    normal = [t for t in tests if t[0] != 'Titanium']
    size = -(-len(normal) // count)
    groups = [normal[i:i + size] for i in range(0, len(normal), size)] + [[t for t in tests if t[0] == 'Titanium']]
    out_chunks = []
    for k, group in enumerate(groups):
        keep = {i for _, idx in group for i in idx}
        with_tail = k == count - 1
        out = []
        for i, line in enumerate(lines):
            if start <= i < tail and i not in keep:
                if re.match(rb'  TS\(', line):
                    out.append(b'  ts_i++;')
            elif tail <= i < end and not with_tail:
                pass
            else:
                out.append(line)
        names = [n for n, _ in group] + (tail_names if with_tail else [])
        out_chunks.append((names[0] + '..' + names[-1], names, b'\n'.join(out)))
    return out_chunks


def with_shots(text, say):
    """The chunk with screenshot points for review by eye: before each DeathWait, which closes a test's window,
    at the start of each test, where the previous one has ended, and at the end. TsShot runs `say`, which must
    send "shot <test name>" and a line end to the host, then waits a second for the host's screendump."""
    head = b'U8 *ts_name="Start";\nU0 TsShot()\n{\n  ' + say + b'\n  Sleep(1000);\n}\n'
    text = re.sub(rb'^(\s*)DeathWait\(', rb'\1TsShot;DeathWait(', text, flags=re.M)
    mark = b'  progress4=ts_i++;'
    assert text.count(mark) == 1
    return head + text.replace(mark, b'  TsShot;\n  ts_name=desc;\n' + mark) + b'\nTsShot;\n'


# The reference machine has no serial log: TsShot writes to QEMU's debugcon port, which tos_ref.py watches.
REF_SAY = rb'U8 *s=MStrPrint("shot %s\n",ts_name),*p=s; while (*p) OutU8(0xE9,*p++); Free(s);'


if __name__ == '__main__':
    work, count, timeout = sys.argv[1], int((sys.argv[2:3] or ['6'])[0]), (sys.argv[3:4] or ['2400'])[0]
    os.makedirs(work, exist_ok=True)
    parts = chunks(count)
    print(sum(len(names) for _, names, _ in parts), 'tests')
    procs = []
    for k, (label, names, text) in enumerate(parts):
        path = os.path.join(work, f'chunk{k}.HC')
        open(path, 'wb').write(with_shots(text, REF_SAY))
        shots = os.path.join(work, f'shots/chunk{k}')
        os.makedirs(shots, exist_ok=True)
        cmd = [sys.executable, '-I', os.path.join(root, 'tools/scripts/tos_ref.py'), 'run', path, timeout, shots]
        p = subprocess.Popen(cmd, cwd=root, stdout=open(os.path.join(work, f'chunk{k}.out'), 'wb'),
                             stderr=open(os.path.join(work, f'chunk{k}.err'), 'wb'))
        procs.append((k, label, len(names), p))
    for k, label, n, p in procs:
        rc = p.wait()
        out = open(os.path.join(work, f'chunk{k}.out'), 'rb').read().decode('latin-1').strip()
        err = open(os.path.join(work, f'chunk{k}.err'), 'rb').read().decode('latin-1').strip().splitlines()
        print(f'chunk{k} {label} ({n} tests) rc={rc} | {out[-200:]!r} | {err[-1] if err else ""}')
