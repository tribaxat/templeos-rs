"""Boots the kernel in QEMU in several machine set-ups and checks the serial log of each.

Usage: py -I tools/scripts/test_kernel.py

Every run must show the bring-up steps in order and end with the dump of one deliberate fault.
The fault is chosen at build time through the environment variable KERNEL_FAULT, so that stubs
with and without an error code and the double-fault stack are all exercised.
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402

STEPS = ['TempleOS kernel started', 'serial log ready', 'frame buffer: ', 'memory map: ', 'ACPI root pointer: 0x',
         'time: ', 'low memory page: 0x', 'boot services exited', 'GDT, TSS and IDT loaded', 'page tables active',
         'ref cr0=80000031', 'fault 0x03 ', 'continued after breakpoint', ' checked, 0 bad', 'byte at top of RAM',
         ': true', 'byte in frame buffer', ': true', 'screen filled']
# KERNEL_FAULT value: start of the expected dump. cs and ss prove that the stub left the frame aligned.
FAULTS = {'': 'fault 0x0e err=0x2 ', 'de': 'fault 0x00 err=0x0 ', 'ud': 'fault 0x06 err=0x0 ',
          'gp': 'fault 0x0d err=0x0 ', 'df': 'fault 0x08 err=0x0 '}
# QEMU arguments, and for a run that must fail, the lines it has to print instead.
MACHINES = [('-m 256', None), ('-m 5120', None), ('-machine q35', None), ('-smp 4', None), ('-cpu max', None),
            ('-vga none', ['boot error: no graphics output protocol', 'halted'])]


def check(name, log, steps):
    pos = 0
    for step in steps:
        at = log.find(step, pos)
        if at < 0:
            sys.stdout.write(log)
            raise SystemExit(f'FAILED [{name}]: {step!r} is missing or out of order')
        pos = at + len(step)
    if 'halted' in log[pos:] or 'panic' in log or 'error: the deliberate' in log:
        sys.stdout.write(log)
        raise SystemExit(f'FAILED [{name}]: the kernel went on after the final halt, or panicked')
    print(f'ok   {name}')


def boot(name, qemu_args, fault, steps=None):
    os.environ['TOS_QEMU_ARGS'], os.environ['KERNEL_FAULT'] = qemu_args, fault
    log = run_kernel.run()
    if steps is None:
        steps = STEPS + [FAULTS[fault], 'cs=0x40 ss=0x60', 'halted']
        if not fault:   # the page fault must report the address the kernel said it would write to
            target = re.search(r'writing to unmapped address 0x([0-9a-f]+)', log)
            steps[-2:-2] = [f'cr2=0x{int(target.group(1), 16):016x}' if target else 'writing to unmapped address']
    check(name, log, steps)
    return log


for fault in sorted(FAULTS, reverse=True):   # the plain build comes last, so target/ ends up holding it
    boot(f'fault {fault or "page fault"}', '', fault)
for args, steps in MACHINES:
    log = boot(args, args, '', steps)
    if args == '-m 5120' and 'writing to unmapped address 0x100000000' in log:
        raise SystemExit('FAILED [-m 5120]: RAM above 4 GB is not in the identity map')
print('kernel boot ok')
