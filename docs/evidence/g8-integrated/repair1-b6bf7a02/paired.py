"""#13 repair1: GlblVars then FileRead on the Rust kernel, as target/g8-integrated/run.py
GlblVarsFileRead built it (same OSTestSuite selection, guards, timeout formula, QEMU args,
KERNEL_TRACE), without that run's lease helpers. Lane 1, WHPX, one VM."""
from pathlib import Path
import datetime
import hashlib
import json
import os
import re
import subprocess
import sys
ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'target/issue13-repair2/GlblVarsFileRead'
sys.path.insert(0, str(ROOT / 'tools/scripts'))
for key in ('CARGO_TARGET_DIR', 'CARGO_BUILD_TARGET_DIR', 'TOS_TEST_HC', 'TOS_IMAGE', 'KERNEL_FAULT',
            'KERNEL_TRACE', 'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS'):
    os.environ.pop(key, None)
os.environ.update(CARGO_BUILD_JOBS='4', TOS_RUNS_KEEP='1000000', TOS_TREE=str(ROOT / 'extracted/TempleOS'),
                  TOS_QEMU_ARGS='-accel whpx -m 1024 -smp 1')
import mkimage
import run_kernel
import test_kernel_suite as suite
import tos_suite


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


def procs():
    out = subprocess.run(['tasklist'], capture_output=True, text=True).stdout
    return [l.split()[0] for l in out.splitlines() if re.match(r'(?i)(qemu|cargo|rustc)', l)]


def main():
    assert not OUT.exists(), 'Preserve prior attempts'
    (OUT / 'tree/Tmp').mkdir(parents=True)
    source = ROOT / 'extracted/TempleOS/Misc/OSTestSuite.HC'
    lines = source.read_bytes().split(b'\n')
    start = lines.index(b'  ts_i=0;') + 1
    tail = lines.index(b'  task=User;')
    end = next(i for i in range(tail, len(lines)) if lines[i].startswith(b'  DeathWait(&task,TRUE);')) + 1
    selected_start = next(i for i, l in enumerate(lines) if l.startswith(b'  TS("GlblVars")'))
    last = next(i for i, l in enumerate(lines) if l.startswith(b'  TS("FileRead")'))
    selected_end = next(i for i in range(last + 1, tail) if lines[i].startswith(b'  TS('))
    result = []
    for i, line in enumerate(lines):
        if start <= i < tail and not selected_start <= i < selected_end:
            if re.match(rb'  TS\(', line):
                result.append(b'  ts_i++;')
        elif tail <= i < end:
            pass
        else:
            result.append(line)
    names = ['GlblVars', 'FileRead']
    program = suite.kernel_text(b'\n'.join(result))
    path = OUT / 'tree/Tmp/G8Integrated.HC'
    path.write_bytes(program)
    parts = tos_suite.chunks(tree=str(ROOT / 'extracted/TempleOS'))
    k = 4
    timeout = 2 * suite.REF_SECONDS[k] + 120 + 2 * suite.kernel_text(parts[k][2]).count(b'TsShot;')
    image = OUT / 'TempleOS.IMG'
    image.write_bytes(mkimage.build_image([str(ROOT / 'extracted/TempleOS'), str(ROOT / 'patches'), str(OUT / 'tree')], 64))
    os.environ['KERNEL_TRACE'] = '1'
    (OUT / 'shots').mkdir()
    before = set((ROOT / 'target/runs').glob('*/run.json'))
    record = dict(mode='GlblVarsFileRead', names=names, started_utc=now(),
                  source_head=run_kernel.output('git', 'rev-parse', 'HEAD'),
                  source_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),
                  program_sha256=hashlib.sha256(path.read_bytes()).hexdigest(), timeout=timeout,
                  before_processes=procs())
    text = run_kernel.run(timeout, keys='\x14\x01#include "::/Tmp/G8Integrated.HC";\n', shots=str(OUT / 'shots'),
                          shot=str(OUT / 'final.ppm'), image=str(image))
    (OUT / 'serial.log').write_bytes(text.encode('latin-1'))
    created = set((ROOT / 'target/runs').glob('*/run.json')) - before
    assert len(created) == 1
    record.update(run_id=next(iter(created)).parent.name, ended_utc=now(), raw_results=suite.results(names, text),
                  after_processes=procs())
    (OUT / 'results.json').write_text(json.dumps(record, indent=2) + '\n', encoding='utf-8', newline='\n')
    print(json.dumps(record, indent=2), flush=True)


if __name__ == '__main__':
    main()
