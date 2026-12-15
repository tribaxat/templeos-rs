"""Boots the kernel in QEMU in several machine set-ups and checks the serial log of each.

Usage: py -I tools/scripts/test_kernel.py [--smoke | --typing smp4|ram5g|q35|ram256|cpu-max|whpx [count]]

--smoke runs only the WHPX desktop and typing check. The default still runs the full gate.
--typing boots one machine set-up of the gate, unchanged, count times (default 1), and stops at the first
failure, whose run record is the last "recorded in" line. It isolates an intermittent typing failure and
never replaces the full gate.

With TOS_SMP set to a core count, every boot gets "-smp <count>" as well, and the "-smp 4" set-up is left out.

The plain build must show every step of phase 3 in order and boot to the desktop of StartOS.HC. When both
terminals of HomeSys.HC prompt, the test opens a third with <CTRL-ALT-T> and types there: a RawPrint, a function,
a call of it with a typing mistake corrected, and Reboot, which ends the run. Raw output is copied to the serial
log, where the test finds the results. It then runs test_jobs.HC. Six more builds end in a deliberate fault
instead, chosen at build time through the environment variable KERNEL_FAULT, so that the stubs with and without
an error code, the double-fault stack and an exception nobody catches are all exercised. A last boot drives the
debugger on the desktop: Dbg and G, a fault and Exit, a breakpoint, a single step and G2.
"""
import os
import re
import sys
from functools import partial

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402
import guest_events  # noqa: E402
import verification  # noqa: E402

# Steps 3.1 to 3.9, which every build reaches.
BRING_UP = ['TempleOS kernel started', 'serial log ready', 'frame buffer: ', 'memory map: ', 'ACPI root pointer: 0x',
            'time: ', 'low memory page: 0x', 'boot services exited', 'GDT, TSS and IDT loaded', 'page tables active',
            'ref cr0=80000031', 'fault 0x03 ', 'continued after breakpoint', ' checked, 0 bad', 'byte at top of RAM',
            ': true', 'byte in frame buffer', ': true', 'TempleOS kernel', 'heap: code pool ',
            'the freed block is used again: true', 'ACPI: ', 'time stamp counter: ', 'tick started']
# Steps 3.10 to 3.13 and phase 4: tasks, exceptions, messages, the RAM disk, the compiler, the desktop and a
# terminal, which compiles and runs what the test types (Track-F-TempleOS-On-UEFI.md F10).
KEYS = ('\x14\x01RawPrint(500,"%d\\n",6*7);\nI64 F(I64 n) {return n*7;}\n'
        'RawPrint(500,"%d\\n",F(5x\b6));\n\x01Reboot;\n')
TASKS = ['Adam task ready', 'tick: ', 'ababab', 'tasks: two tasks took turns', 'sleep: 50 ms took 5',
         'tasks: dead tasks freed: true', 'except: caught true TestExc', 'except: nested true Outer',
         'except: divide true DivZero', 'msg: code 1 with 1 and 2', 'compiler ready', 'StartOS', 'prompt', 'prompt',
         'prompt', '42', '392']
# KERNEL_FAULT value: start of the expected dump. cs and ss prove that the stub left the frame aligned.
FAULTS = {'pf': 'fault 0x0e err=0x2 ', 'de': 'fault 0x00 err=0x0 ', 'ud': 'fault 0x06 err=0x0 ',
          'gp': 'fault 0x0d err=0x0 ', 'df': 'fault 0x08 err=0x0 '}
# QEMU arguments, and for a run that must fail, the lines it has to print instead.
# tools/scripts/test_jobs.HC, run instead of the prompt: Adam(), PopUpPrint, TaskExe, ExePrint, ExeFile, Cmp,
# messages, the scheduler's <CTRL-ALT-X> and <CTRL-ALT-C> (step 4.10), and the names of step 5.2.
JOBS = ['adam:6', 'popup:42', 'taskexe:7', 'exeprint:5', 'justload:1 15 0', 'execatch:0 0 0 0 3 0 EcFoo Compiler',
        'errname:EnX.HC EnY.HC EnF ~/Tmp.DD.Z ~/Tmp.DD.Z',
        'Missing expression at "T:0" ', 'Compiler Parse Error at "T:0" ', 'excepterr:2 1 2 2 0',
        'Missing expression at "]" ~/Tmp.DD.Z,4', 'Compiler Parse Error at "]" ~/Tmp.DD.Z,4', 'excepterr2:2', 'heaplogthrow:HlTest 0 0', 'msg:1 7 8', 'ctrlaltx:0',
        'caught:Break', 'ctrlaltc:0', 'break:Break', 'esc:28', 'escalive:0', 'cmp:0 1', 'load:0',
        'stackpages:1 0', 'stackbounds:2', 'profiler:1', 'memset:1122334455667788 1122334455667788', 'grow:100000', 'grow0:100000 1', 'grow3:1000',
        'stkabi:1900 1900 12345 1 0 1', 'stkspan:1', 'slow0:0 0','keyout:30000', 'kocmd:10','silent:0 1', 'bin:14 0',
        'binf:3.0 1', 'int:3', 'lines: 0 2 4 6 7 8 10 11', 'ltrange:1 1', 'badaddr:3', '=== end', 'halted']
# Steps 5.5 and 5.6, the debugger, on the desktop under -accel whpx: Dbg; enters it and G; leaves; a fault in
# HolyC code enters it and Exit; ends the task; a breakpoint enters it, S; steps one instruction and G2; removes
# the breakpoint and goes on.
DBG_KEYS = ('\x14\x01Dbg;\n\x01\x01G;\n\x01U0 Bad() {*(0x8000000000000000)(I64*)=1;}\nBad;\n\x01\x01Exit;\n\x01\x01'
            '\x14\x01I64 Sq(I64 x) {return x*x;}\nB(&Sq);\nRawPrint(0,"sq=%d\\n",Sq(3));\n\x01\x01S;\n\x01\x01'
            'G2;\n\x01\x01Call(0x7FFF00000000);\n\x01\x01Exit;\n\x01\x01\x14\x01Reboot;\n')
# The last entry jumps to an unmapped address: rip itself is unmapped, so the debugger leaves out its
# instruction line instead of letting 'BadAddr' escape the fault entry, reaches its prompt, and Exit; ends it.
DBG = ['Fault:0x32 Dbg', 'dbg prompt', 'G;', 'Exit Dbg', 'Fault:0x0D General Protection', '&Bad+', 'dbg prompt',
       'Exit;', 'Exit Dbg', 'Fault:0x03 Breakpoint', '&Sq+0x0000', 'Fault:0x01 SingleStep', '&Sq+0x0001', 'G2;',
       'Exit Dbg', 'sq=9', 'Fault:0x0E Page Fault', 'RIP:7FFF00000000', 'dbg prompt', 'Exit;', 'Exit Dbg']
MACHINES = [('-m 256', None), ('-m 5120', None), ('-machine q35', None), ('-smp 4', None), ('-cpu max', None),
            ('-accel whpx', None), ('-vga none', ['boot error: no graphics output protocol', 'halted'])]


def fail(name, log, why):
    sys.stdout.write(log)
    raise SystemExit(f'FAILED [{name}]: {why}')


def check(name, log, steps):
    view = guest_events.legacy_text(log)
    pos = 0
    for step in steps:
        at = view.find(step, pos)
        if at < 0:
            fail(name, log, f'{step!r} is missing or out of order')
        pos = at + len(step)
    if 'halted' in view[pos:] or 'panic' in view:
        fail(name, log, 'the kernel went on after the final halt, or panicked')
    return view[pos:]


def number(name, log, pattern, lo, hi):
    """The number that `pattern` captures must lie in lo..hi."""
    found = re.search(pattern, log)
    if not found or not lo <= int(found.group(1)) <= hi:
        fail(name, log, f'{pattern!r} must give {lo} to {hi}')


SMP = f' -smp {os.environ["TOS_SMP"]}' if os.environ.get('TOS_SMP') else ''
if SMP:
    MACHINES = [m for m in MACHINES if m[0] != '-smp 4']


def boot(name, qemu_args, fault, steps=None, record=None):
    log = run_kernel.run(150, keys=KEYS, batch=None if fault else plain, ps2_flow=not fault and steps is None,
                         qemu_args=(qemu_args + SMP).strip(), record=record)
    if steps is not None:
        check(name, log, steps)
    elif fault == 'throw':
        check(name, log, BRING_UP + TASKS[:9] + ['Except:Uncaught:', 'Panic: Unhandled Exception', 'halted'])
    elif fault:
        steps = BRING_UP + [FAULTS[fault], 'cs=0x40 ss=0x60', 'halted']
        if fault == 'pf':   # the page fault must report the address the kernel said it would write to
            target = re.search(r'writing to unmapped address 0x([0-9a-f]+)', log)
            steps[-2:-2] = [f'cr2=0x{int(target.group(1), 16):016x}' if target else 'writing to unmapped address']
        check(name, log, steps)
    else:
        tail = check(name, log, BRING_UP + TASKS[:-2])
        for pattern in (r'42', r'392', r'reset: (?:ACPI reset register|keyboard controller|triple fault)'):
            match = re.search(r'\n' + pattern + r'(?=\r?\n)', tail)
            if not match:
                fail(name, log, f'missing or incomplete line: {pattern}')
            tail = tail[match.end():]
        # QEMU's emulated timer loses ticks on a Windows host (28 to 76 of 100 were seen, and 6 right
        # after the firmware read the 55 MB RAM disk image), so only the hardware-assisted machine must
        # count every one. No machine may count too many, and every machine must tick.
        number(name, log, r'tick: (\d+) jiffies in 100 ms', 99 if 'whpx' in qemu_args else 2, 101)
        number(name, log, r'sleep: 50 ms took (\d+) jiffies', 50, 52)
    print(f'ok   {name}')
    return log


plain = {}


def machine(args, steps, record=None):
    log = boot(args, args, '', steps, record)
    if args == '-m 5120':
        number(args, log, r'data pool (\d+) MB', 2048, 4096)   # the RAM above 4 GB is in the heap
    if args == '-machine q35' and 'PCI Express Some(' not in log:
        fail(args, log, 'q35 has an MCFG table, which the kernel did not find')


def jobs(record):
    check('jobs', run_kernel.run(120, keys=None, test=os.path.join(run_kernel.HERE, 'test_jobs.HC'),
                                 batch=plain, qemu_args=SMP.strip(), record=record), JOBS)
    print('ok   jobs')


def debugger(record):
    log = run_kernel.run(150, keys=DBG_KEYS, batch=plain, qemu_args='-accel whpx' + SMP, record=record)
    pos = 0
    for step in DBG:
        at = log.find(step, pos)
        if at < 0:
            fail('debugger', log, f'{step!r} is missing or out of order')
        pos = at + len(step)
    print('ok   debugger')


def full(schedule):
    lanes = verification.capacity()
    try:
        for fault in sorted(FAULTS) + ['throw']:
            os.environ['KERNEL_FAULT'] = fault
            name = f'fault {fault}'
            schedule.run(name, partial(boot, name, '', fault, None))
    finally:
        os.environ['KERNEL_FAULT'] = ''
    cases = [(args, partial(machine, args, steps)) for args, steps in MACHINES]
    schedule.independent(cases + [('jobs', jobs), ('debugger', debugger)], lanes)
    print('kernel boot ok')


if __name__ == '__main__':
    os.environ['KERNEL_FAULT'] = ''
    if sys.argv[1:] == ['--smoke']:
        boot('WHPX smoke', '-accel whpx', '')
        sys.exit(0)
    if sys.argv[1:2] == ['--typing']:
        variants = {'smp4': '-smp 4', 'ram5g': '-m 5120', 'q35': '-machine q35',
                    'ram256': '-m 256', 'cpu-max': '-cpu max', 'whpx': '-accel whpx'}
        args = variants.get(sys.argv[2]) if len(sys.argv) in (3, 4) else None
        count = sys.argv[3] if len(sys.argv) == 4 else '1'
        # TOS_SMP changes every set-up, so a run under it would not be the gate's configuration.
        if SMP or (args, None) not in MACHINES or not (count.isascii() and count.isdigit() and 0 < int(count) <= 50):
            sys.exit('Choose one typing configuration, a count of 1 to 50, and unset TOS_SMP.\n' + __doc__)
        for i in range(int(count)):
            machine(args, None)
            print(f'typing {sys.argv[2]}: {i + 1} of {count} passed', flush=True)
        sys.exit(0)
    if sys.argv[1:]:
        sys.exit(__doc__)

    full(verification.Schedule(run_kernel.ROOT))
