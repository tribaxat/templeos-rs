"""G8 terminal stall fixture (issue #14): repeated terminal spawn, text, keys and exit, with deadlines.

Usage:
  py -I tools/scripts/test_terminal_stall.py [cycles, default 40]          on the Rust kernel
  py -I tools/scripts/test_terminal_stall.py --ref [cycles, default 40]    on the reference machine
  py -I tools/scripts/test_terminal_stall.py [--ref] --exe [cycles, default 4]
      hypothesis H2 instead: a TaskExe job queued for a terminal at its prompt, then text behind it
  py -I tools/scripts/test_terminal_stall.py [--ref] --battle-suite [cycles, default 10]
      the suite's DoBattleLines step for step, with the runner's second before each DeathWait,
      repeated; a stall dumps the terminal's document and is killed (issue #177)
  py -I tools/scripts/test_terminal_stall.py [--ref] --battle|--light|--rev
      --battle: the suite's DoBattleLines with deadlines; dumps the terminal's document and cursor
      before and after DeathWait's Exit. --light: DoLightTable with a deadline and a mark per step.
      --rev: the loop of Demo/RevFileDemo/Rev.HC with a cap and the line counts per pass, then the
      suite's DoRevFile with deadlines

test_terminal_stall.HC, followed by TermStall(<cycles>); and on the Rust kernel by Reboot;, is laid into
the RAM disk as /Tmp/TermStall.HC (an image of its own under target/termstall/; the shared cache stays
the plain one). When both terminals of HomeSys.HC prompt, the script opens a third and types
#include "::/Tmp/TermStall.HC";. Each cycle starts a terminal the way one OS test suite helper does
(TSFile, TSFileChar, DoLightTable, TSFileChar with Lines) and every wait has a five-second deadline.
A missed deadline logs "ts stall <stage> cycle=<n>" with the filter ring and the waiting jobs of the
terminal. The run passes when the log holds "ts end cycles=<n> fails=0". The log is kept as
target/termstall/kernel.log or ref.log. TOS_QEMU_ARGS defaults to "-accel whpx" on the Rust kernel.
See docs/G8-Terminal-Stall.md.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage     # noqa: E402
import run_kernel  # noqa: E402
import tos_ref     # noqa: E402

OUT = os.path.join(run_kernel.ROOT, 'target/termstall')


def main():
    args = sys.argv[1:]
    ref = '--ref' in args
    exe = '--exe' in args
    suite = '--battle-suite' in args
    single = {'--battle': 'TermBattle;', '--light': 'TermLight;', '--rev': 'TermRev;'}
    one = [single[a] for a in args if a in single]
    args = [a for a in args if a not in ('--ref', '--exe', '--battle-suite', *single)]
    cycles = 1 if one else int(args[0]) if args else 4 if exe else 10 if suite else 40
    if cycles <= 0:
        sys.exit('cycles must be at least 1')   # no cycle would end in "fails=0" and pass
    timeout = 120 + 30 * cycles if not one else 600   # LightTable posts up to 20 waits
    call = one[0] if one else f'TermBattleSuite({cycles});' if suite else f'TermStall{"Exe" if exe else ""}({cycles});'
    with open(os.path.join(HERE, 'test_terminal_stall.HC'), 'rb') as f:
        text = f.read() + f'{call}\n'.encode()
    os.makedirs(os.path.join(OUT, 'tree/Tmp'), exist_ok=True)
    if ref:
        prog = os.path.join(OUT, 'Ref.HC')
        with open(prog, 'wb') as f:
            f.write(text)
        log, name = tos_ref.run(prog, timeout), 'ref.log'
    else:
        with open(os.path.join(OUT, 'tree/Tmp/TermStall.HC'), 'wb') as f:
            f.write(text + b'Reboot;\n')
        tree = os.environ.get('TOS_TREE') or os.path.join(run_kernel.ROOT, 'extracted/TempleOS')
        dirs = [tree, os.path.join(run_kernel.ROOT, 'patches'), os.path.join(OUT, 'tree')]
        image = os.path.join(OUT, 'TempleOS.IMG')
        with open(image, 'wb') as f:
            f.write(mkimage.build_image([d for d in dirs if os.path.isdir(d)], 16))
        os.environ.setdefault('TOS_QEMU_ARGS', '-accel whpx')
        try:
            log = run_kernel.run(timeout, keys='\x14\x01#include "::/Tmp/TermStall.HC";\n', image=image)
        finally:
            os.remove(image)   # the run keeps its own copy
        name = 'kernel.log'
    with open(os.path.join(OUT, name), 'w', encoding='latin-1') as f:
        f.write(log)
    for line in re.findall(r'^ts .*$', log, re.M):
        print(line)
    if f'ts end cycles={cycles} fails=0' not in log:
        sys.exit(f'FAIL: see target/termstall/{name}')
    print(f'ok   {cycles} cycles')


if __name__ == '__main__':
    main()
