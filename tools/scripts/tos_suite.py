"""Run Misc/OSTestSuite.HC on the reference machine, split into chunks that run in parallel.

Usage: py -I tools/scripts/tos_suite.py <work dir> [chunks, default 6] [timeout seconds per chunk, default 2400]
Set TOS_QEMU_ARGS="-accel whpx -m 1024"; without an accelerator the suite does not finish in useful time.
Test numbers are kept: tests outside a chunk become "ts_i++;". Titanium gets a chunk of its own,
because it stalls under QEMU. The suite has no assertions; a chunk passes when it runs to its end.
test_kernel_suite.py runs the same chunks on the Rust kernel through chunks().
"""
import os
import re
import subprocess
import sys

root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def chunks(count=6):
    """The suite as count chunks and Titanium alone: a list of (label, test names, HolyC text)."""
    lines = open(os.path.join(root, 'extracted/TempleOS/Misc/OSTestSuite.HC'), 'rb').read().split(b'\n')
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


if __name__ == '__main__':
    work, count, timeout = sys.argv[1], int((sys.argv[2:3] or ['6'])[0]), (sys.argv[3:4] or ['2400'])[0]
    os.makedirs(work, exist_ok=True)
    parts = chunks(count)
    print(sum(len(names) for _, names, _ in parts), 'tests')
    procs = []
    for k, (label, names, text) in enumerate(parts):
        path = os.path.join(work, f'chunk{k}.HC')
        open(path, 'wb').write(text)
        cmd = [sys.executable, '-I', os.path.join(root, 'tools/scripts/tos_ref.py'), 'run', path, timeout]
        p = subprocess.Popen(cmd, cwd=root, stdout=open(os.path.join(work, f'chunk{k}.out'), 'wb'),
                             stderr=open(os.path.join(work, f'chunk{k}.err'), 'wb'))
        procs.append((k, label, len(names), p))
    for k, label, n, p in procs:
        rc = p.wait()
        out = open(os.path.join(work, f'chunk{k}.out'), 'rb').read().decode('latin-1').strip()
        err = open(os.path.join(work, f'chunk{k}.err'), 'rb').read().decode('latin-1').strip().splitlines()
        print(f'chunk{k} {label} ({n} tests) rc={rc} | {out[-200:]!r} | {err[-1] if err else ""}')
