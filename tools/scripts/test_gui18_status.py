"""GUI18 (#369): the panel's status area at both scales.

Usage: py -I tools/scripts/test_gui18_status.py [--host]

Two boots of the modern profile without a NIC, at 1280x800 (scale 1) and with Display.TXT asking
for 1920x1080 (scale 2). The supervisor is tools/fixtures/gui18/status.rs; image 1 is a stand-in
agent named Agent (tools/fixtures/gui18/agent.rs). Each boot checks:

- the first status line: network off (no device), update unknown (a runner boot has no AD19
  hand-over, so the indicator must say unknown, never current) and agent not running;
- a click on each of the three indicators, and Enter on the agent indicator from the panel's
  keys, each queue Settings (the supervisor logs the entry and starts nothing);
- the agent indicator follows the agent: running, failed after its fault (kept once it ended),
  running again, off once it exits;
- no other indicator: the panel logs only net, update and agent (no volume without GUI42).

Screens go to target/gui18/: status-W.ppm (the area), tip-W.ppm (the network tip under the
pointer) and failed-W.ppm (the agent's fault). Exit 2 when the CPU check refuses, 1 on failure.
"""
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)  # -I drops the script directory from sys.path
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
from test_ad11_windows import mon, move  # noqa: E402
from test_display import ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'gui18')
# Keep this table literal so the gate selector can discover each fixture.
BUILDS = [('Status.ELF', 'tools/fixtures/gui18/status.rs'), ('Agent.ELF', 'tools/fixtures/gui18/agent.rs')]
CASES = [('scale 1', None, (1280, 800), 1), ('scale 2', b'1920x1080\n', (1920, 1080), 2)]
PANEL, AGENT_W, CLOCK_W, STEP = 28, 92, 160, 34   # desktop::win and its status area; AGENT_W holds Power
LAUNCH = 'proc 1: gui18 launch Settings'


def key(k):
    return mon(f'sendkey {k}')


def wait(*lines):
    return '\x05' + '\x1f'.join(lines) + '\n'


def status(net='N-', update='U?', agent='A-'):
    return f'desk status net={net} update={update} agent={agent}'


def dump(name):
    path = os.path.relpath(os.path.join(OUT, name), ROOT).replace(os.sep, '/')
    return f'\x01\x02stop\n\x02screendump {path}\n\x02cont\n'


def inputs(w, h):
    """The pointer and keys on a desk of w by h logical pixels with the clock shown."""
    first = w - 4 - AGENT_W - CLOCK_W - 3 * STEP + 12
    y = h - PANEL // 2
    return ''.join([
        wait('proc 1: gui18 ready'), '\x01\x01', dump(f'status-{w}.ppm'),
        move(-4000, -4000), move(first, y), '\x01', dump(f'tip-{w}.ppm'),
        *(move(STEP * (k > 0), 0) + mon('mouse_button 1') + mon('mouse_button 0') + wait(LAUNCH)
          for k in range(3)),
        # The keys: Left from Apps wraps to Agent, then Power (GUI20), the clock and the agent
        # indicator.
        key('alt-p'), wait('shell focus panel'), key('left'), key('left'), key('left'), key('left'),
        key('ret'),
        wait('shell focus none', LAUNCH),
        key('a'), wait(status(agent='A~')),
        key('f'), wait('proc 1: gui18 agent ended', status(agent='A!')),
        # The pointer off the panel. Its move logs nothing: two seconds more than dump's own wait
        # cover the repaint, and judge() fails on a stale tip or indicator.
        move(0, -300), '\x01', dump(f'failed-{w}.ppm'),
        key('a'), wait(status(agent='A~')),
        key('x'), wait('proc 1: gui18 agent ended 0', status(agent='A-')),
        key('q'),
    ])


ORDER = [status(), 'shell launch Settings', 'shell launch Settings', 'shell launch Settings',
         'shell launch Settings', 'proc 1: gui18 agent started', status(agent='A~'), status(agent='A!'),
         status(agent='A~'), status(agent='A-'), 'proc 1: gui18 pass']


def judge(log, size, w):
    fails = []
    lines = re.findall(r'^desk status .*?\r?$', log, re.M)
    if not lines or lines[0].rstrip('\r') != status():
        fails.append(f'first status line {lines[:1]}, expected {status()!r}')
    if any(not re.fullmatch(r'desk status net=N. update=U. agent=A.\r?', s) for s in lines):
        fails.append('a status line with another indicator')
    at = 0
    for line in ORDER:
        m = re.compile(rf'^{re.escape(line)}\r?$', re.M).search(log, at)
        if not m:
            fails.append(f'missing {line!r} after offset {at}')
            break
        at = m.end()
    if log.count(LAUNCH) != 4:
        fails.append(f'{log.count(LAUNCH)} Settings launches, expected 4')
    if re.search(r'^halted|^fault 0x|panic|gui18 fail', log, re.M):
        fails.append('a fault or failure line')
    for name in ('status', 'tip', 'failed'):
        shot = os.path.join(OUT, f'{name}-{w}.ppm')
        if not os.path.isfile(shot) or ppm(shot)[:2] != size:
            fails.append(f'missing screen {name}-{w}.ppm')
            return fails
    # The drawn indicators: only the agent's changed between the first screen and the fault.
    before, after = (indicators(os.path.join(OUT, f'{n}-{w}.ppm'), size[0] // w) for n in ('status', 'failed'))
    if [a != b for a, b in zip(before, after)] != [False, False, True]:
        fails.append('the drawn indicators did not change as the agent alone')
    return fails


def indicators(path, scale):
    """The pixels of each indicator's button in a screen dump."""
    w, h, px = ppm(path)
    x0 = w // scale - 4 - AGENT_W - CLOCK_W - 3 * STEP
    y0 = h // scale - PANEL + 4
    out = []
    for k in range(3):
        x = (x0 + k * STEP) * scale
        out.append(b''.join(px[(row * w + x) * 3:(row * w + x + (STEP - 4) * scale) * 3]
                            for row in range(y0 * scale, (y0 + PANEL - 8) * scale)))
    return out


def main():
    os.makedirs(OUT, exist_ok=True)
    subprocess.run(['cargo', 'test', '-q', '--locked', '-p', 'desktop', '--lib', '--', 'gui18'],
                   cwd=ROOT, check=True)
    if sys.argv[1:] == ['--host']:
        return
    ad6.OUT = OUT
    ad6.build_fixtures({}, [(elf, os.path.join(ROOT, src)) for elf, src in BUILDS])
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    qemu = f'{base} -smp 1 -nic none'
    image = ad6.image([(elf, None) for elf, _ in BUILDS])
    failed = False
    for name, display, size, scale in CASES:
        w, h = size[0] // scale, size[1] // scale
        for kind in ('status', 'tip', 'failed'):
            if os.path.exists(os.path.join(OUT, f'{kind}-{w}.ppm')):
                os.remove(os.path.join(OUT, f'{kind}-{w}.ppm'))
        log = run_kernel.run(timeout=180, shot=os.path.join(OUT, f'end-{w}.ppm'), keys=inputs(w, h),
                             ready=('modern', 1), image=image, boot_profile=b'modern\n',
                             boot_display=display, finish_after='proc 1: gui18 done', qemu_args=qemu)
        with open(os.path.join(OUT, f'{w}.log'), 'w', encoding='utf-8', newline='\n') as f:
            f.write(log)
        if 'refused: CPU lacks' in log:
            sys.exit(2)
        fails = judge(log, size, w)
        if fails:
            failed = True
            sys.stdout.write(log[-3000:])
            print(f'FAILED [{name}]: ' + '; '.join(fails))
            break
        print(f'ok   {name} {size[0]}x{size[1]}')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
