"""The fault and cancellation paths of the multicore code (#20), each in a build of its own.

Usage: py -I tools/scripts/test_mp_faults.py [name ...]   (default: all four)

cmp_pause   test_mp_cancel.HC under -smp 4: Kill(task,TRUE) of a task paused inside a compiler
            operation on core 1 waits until the operation ends; a second task, which took the
            compiler on core 2 when the first gave it up, is killed the same way; compiling then
            works on cores 0, 1 and 2.
ap_slow     -smp 2: the AP is held before it takes its Seth task; Adam fences it after 500 ms,
            the AP parks without running it, and the boot goes on with mp_cnt=1.
ap_stuck    -smp 2: the AP takes its Seth task and is held; Adam halts it with an NMI and waits
            for its acknowledgement, and the boot goes on with mp_cnt=1.
ap_noack    as ap_stuck, but the AP withholds the acknowledgement: the kernel stops (fails
            closed) with a panic.
Each boot is built with KERNEL_FAULT=<name> (mp.rs, hc.rs) under -accel whpx and runs a short
TOS_TEST_HC program; the serial log must hold the listed lines in order.
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel  # noqa: E402

OK_HC = os.path.join(run_kernel.ROOT, 'target', 'mp_faults_ok.HC')
CASES = {
    'cmp_pause': ('-smp 4', os.path.join(HERE, 'test_mp_cancel.HC'),
                  ['MP: mp_cnt=4', 'cmp_pause: done in HoldA', 'cancel: a waited 1 gone 1',
                   'cmp_pause: done in HoldB', 'cancel: b waited 1 gone 1', 'cancel: core0 5',
                   'cancel: core1 104 core2 205', 'halted']),
    # The fenced AP logs its park on its own core, before or after Adam's line.
    'ap_slow': ('-smp 2', OK_HC,
                ['Seth task did not start (fenced=true, parked); mp_cnt=1',
                 'MP: mp_cnt=1', 'faults: ok', 'halted']),
    'ap_stuck': ('-smp 2', OK_HC,
                 ['MP: CPU 1 parks', 'Seth task did not start (fenced=false, parked); mp_cnt=1',
                  'MP: mp_cnt=1', 'faults: ok', 'halted']),
    'ap_noack': ('-smp 2', OK_HC,
                 ['MP: CPU 1 parks', 'MP: CPU 1 took its Seth task and did not park',
                  'Panic: MP: an AP did not park']),
}


def check(name, log, steps):
    pos = 0
    for step in steps:
        at = log.find(step, pos)
        if at < 0:
            sys.stdout.write(log[-4000:])
            raise SystemExit(f'FAILED [{name}]: {step!r} is missing or out of order')
        pos = at + len(step)
    if name != 'ap_noack' and 'Panic' in log:
        raise SystemExit(f'FAILED [{name}]: panic')
    if name == 'ap_slow' and 'MP: CPU 1 parks' not in log:
        raise SystemExit(f'FAILED [{name}]: the fenced AP did not park')
    if name == 'ap_slow' and 'Seth Task CPU01' in log[log.find('fenced='):]:
        raise SystemExit(f'FAILED [{name}]: the fenced AP ran its Seth task')


def main():
    os.makedirs(os.path.dirname(OK_HC), exist_ok=True)
    with open(OK_HC, 'w', newline='\n') as f:
        f.write('"faults: ok\\n";\n')
    for name in sys.argv[1:] or CASES:
        smp, test, steps = CASES[name]
        os.environ['TOS_QEMU_ARGS'], os.environ['KERNEL_FAULT'] = f'-accel whpx {smp}', name
        log = run_kernel.run(150, keys=None, test=test)
        check(name, log, steps)
        print(f'ok   {name}', flush=True)
    os.environ['KERNEL_FAULT'] = ''
    print('mp faults ok')


if __name__ == '__main__':
    main()
