"""Boots the kernel in QEMU in several machine set-ups and checks the serial log of each.

Usage: py -I tools/scripts/test_kernel.py

The plain build must show every step of phase 3 in order and boot to the desktop of StartOS.HC. When both
terminals of HomeSys.HC prompt, the test opens a third with <CTRL-ALT-T> and types there: a RawPrint, a function,
a call of it with a typing mistake corrected, and Reboot, which ends the run. Raw output is copied to the serial
log, where the test finds the results. It then runs test_jobs.HC. Six more builds end in a deliberate fault
instead, chosen at build time through the environment variable KERNEL_FAULT, so that the stubs with and without
an error code, the double-fault stack and an exception nobody catches are all exercised.
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402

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
# tools/scripts/test_jobs.HC, run instead of the prompt: Adam(), PopUpPrint, TaskExe, ExePrint, messages, and the
# scheduler's <CTRL-ALT-X> and <CTRL-ALT-C> (step 4.10).
JOBS = ['adam:6', 'popup:42', 'taskexe:7', 'exeprint:5', 'msg:1 7 8', 'ctrlaltx:0', 'caught:Break', 'ctrlaltc:0',
        'break:Break', 'esc:28', 'escalive:0', '=== end', 'halted']
MACHINES = [('-m 256', None), ('-m 5120', None), ('-machine q35', None), ('-smp 4', None), ('-cpu max', None),
            ('-accel whpx', None), ('-vga none', ['boot error: no graphics output protocol', 'halted'])]


def fail(name, log, why):
    sys.stdout.write(log)
    raise SystemExit(f'FAILED [{name}]: {why}')


def check(name, log, steps):
    pos = 0
    for step in steps:
        at = log.find(step, pos)
        if at < 0:
            fail(name, log, f'{step!r} is missing or out of order')
        pos = at + len(step)
    if 'halted' in log[pos:] or 'panic' in log:
        fail(name, log, 'the kernel went on after the final halt, or panicked')


def number(name, log, pattern, lo, hi):
    """The number that `pattern` captures must lie in lo..hi."""
    found = re.search(pattern, log)
    if not found or not lo <= int(found.group(1)) <= hi:
        fail(name, log, f'{pattern!r} must give {lo} to {hi}')


def boot(name, qemu_args, fault, steps=None):
    os.environ['TOS_QEMU_ARGS'], os.environ['KERNEL_FAULT'] = qemu_args, fault
    log = run_kernel.run(150, keys=KEYS)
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
        check(name, log, BRING_UP + TASKS)
        # QEMU's emulated timer loses ticks on a Windows host (28 to 76 of 100 were seen, and 6 right
        # after the firmware read the 55 MB RAM disk image), so only the hardware-assisted machine must
        # count every one. No machine may count too many, and every machine must tick.
        number(name, log, r'tick: (\d+) jiffies in 100 ms', 99 if 'whpx' in qemu_args else 2, 101)
        number(name, log, r'sleep: 50 ms took (\d+) jiffies', 50, 52)
    print(f'ok   {name}')
    return log


for fault in sorted(FAULTS) + ['throw']:
    boot(f'fault {fault}', '', fault)
for args, steps in MACHINES:   # the plain build comes last, so target/ ends up holding it
    log = boot(args, args, '', steps)
    if args == '-m 5120':
        number(args, log, r'data pool (\d+) MB', 2048, 4096)   # the RAM above 4 GB is in the heap
    if args == '-machine q35' and 'PCI Express Some(' not in log:
        fail(args, log, 'q35 has an MCFG table, which the kernel did not find')
os.environ['TOS_QEMU_ARGS'], os.environ['KERNEL_FAULT'] = '', ''
check('jobs', run_kernel.run(120, keys=None, test=os.path.join(run_kernel.HERE, 'test_jobs.HC')), JOBS)
print('ok   jobs')
print('kernel boot ok')
