"""Host self-check of the suite and multicore result parsers; no VM, no extracted tree.

Usage: py -I tools/scripts/test_suite_host.py
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script directory from sys.path
import test_kernel_suite as suite  # noqa: E402
import test_multicore as mc        # noqa: E402


def check_suite():
    one = 'suite 1. Lock cores=1\nsuite 2. BattleLines cores=1\nsuite 3. Foo cores=1\nsuite end\n'
    rows = suite.results(['Lock', 'BattleLines', 'Foo'], one)
    assert rows == [('Lock', 'skipped on one core', ''), ('BattleLines', 'skipped: #177', ''), ('Foo', 'ran', '')], rows
    assert suite.tally(rows) == '1 ran, 2 skipped of 3', suite.tally(rows)
    four = one.replace('cores=1', 'cores=4')
    assert suite.results(['Lock'], four)[0][1] == 'ran'
    assert suite.results(['Lock', 'Foo'], 'suite 1. Lock cores=1\n')[0][1] == 'stalled'
    assert suite.core_warning(four, '-accel whpx -m 1024 -smp 4') is None
    assert suite.core_warning(one, '-accel whpx') is None
    assert 'cores=1' in suite.core_warning(one, '-accel whpx -smp 4')


def doc(name, body):
    return f'mc: begin {name}\nC:/Home>x\n{body}\nmc: end\n'


def mpadd(bad=None):
    body = ''
    for n in (1000, 10000, 100000, 1000000, 10000000):
        for _ in range(2):
            v = bad if bad and n == 1000 else n * (n + 1) // 2
            body += f'Val:{v:,}\n$RED$N:{n:12,} Time:0.000123$FG$\n'
    return doc('MPAddVal', body)


def check_multicore():
    assert mc.mpadd_errors(mc.sections(mpadd())) == []
    assert mc.mpadd_errors(mc.sections(mpadd(bad=1))) == ['1 for N=1000'] * 2
    assert mc.mpadd_errors({}) == ['0 sums, not 10']
    one = {n: [] for n in mc.ONE_CORE}
    assert mc.missing(one, 1) == []
    assert mc.missing(one, 2) == sorted(mc.TWO_CORES)
    assert mc.missing({}, 1) == sorted(mc.ONE_CORE)


check_suite()
check_multicore()
print('ok')
