"""Reset and power-off of the Rust kernel under QEMU (issue #28, decision I37).

Usage: py -I tools/scripts/test_power.py

Boots the kernel once per case with -accel whpx and a Test.HC instead of the desktop:
- Reboot on -M pc (a revision 1 FADT, no reset register: the i8042 resets it) and on -M q35 (the
  FADT's reset register, port 0xCF9);
- PowerOff on both, through ACPI S5;
- PowerOff on q35 after the program clears SCI_EN: it must refuse, and the kernel halts after the
  program.
Each case checks the reset or power-off steps the kernel logs, that nothing panicked, and how QEMU
ended according to the run record: exit code 0 without a timeout for a reset or S5 (QEMU runs with
-no-reboot), the isa-debug-exit code of the kernel's halt otherwise. The unsupported tables (no reset
register, no _S5_, hardware-reduced ACPI) have no QEMU machine; klib's host tests cover them.
"""
import hashlib
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel   # noqa: E402

HALT_EXIT = 1   # cpu::halt writes 0 to isa-debug-exit, which QEMU turns into (0 << 1) | 1

# name, machine, program, log lines in order, lines that must not appear, QEMU exit code
CASES = [
    ('reboot pc', 'pc', 'Reboot;\n',
     ['ACPI: reset Err("FADT is older than ACPI 2.0', 'reset: no ACPI reset register', 'reset: keyboard controller'],
     ['reset: triple fault'], 0),
    ('reboot q35', 'q35', 'Reboot;\n',
     ['ACPI: reset Ok(ResetReg { space: 1, addr: cf9', 'reset: ACPI reset register'],
     ['reset: keyboard controller'], 0),
    ('power off pc', 'pc', '"%d\\n",PowerOff;\n',
     ['S5 Ok((0, 0))', 'power off: S5 through PM1 control 0xb004'], ['power off failed', 'halted'], 0),
    ('power off q35', 'q35', '"%d\\n",PowerOff;\n',
     ['S5 Ok((0, 0))', 'power off: S5 through PM1 control 0x604'], ['power off failed', 'halted'], 0),
    ('power off q35, SCI_EN clear', 'q35', 'OutU16(0x604,InU16(0x604)&~1);\n"PowerOff=%d\\n",PowerOff;\n',
     ['power off failed: ACPI mode is off', 'PowerOff=0', 'halted'], ['power off: S5'], HALT_EXIT),
]


def result(text):
    """The result of the run whose serial log is `text`, from its run.json."""
    digest = hashlib.sha256(text.encode('latin-1')).hexdigest()
    runs = os.path.join(run_kernel.ROOT, 'target/runs')
    for name in sorted(os.listdir(runs), reverse=True):
        try:
            with open(os.path.join(runs, name, 'run.json'), encoding='utf-8') as f:
                res = json.load(f).get('result', {})
        except (OSError, ValueError):
            continue
        if res.get('serial_sha256') == digest:
            return res
    raise SystemExit('no run record matches the serial log')


def main():
    os.environ['KERNEL_FAULT'] = ''
    tmp = os.path.join(run_kernel.ROOT, 'target/tmp/power')
    os.makedirs(tmp, exist_ok=True)
    failed = 0
    for i, (name, machine, program, steps, absent, code) in enumerate(CASES):
        path = os.path.join(tmp, f'case{i}.HC')
        with open(path, 'w', encoding='latin-1', newline='\n') as f:
            f.write(program)
        os.environ['TOS_QEMU_ARGS'] = f'-accel whpx -M {machine}'
        text = run_kernel.run(90, keys=None, test=path)
        res, why, pos = result(text), None, 0
        for step in steps:
            at = text.find(step, pos)
            if at < 0:
                why = f'{step!r} is missing or out of order'
                break
            pos = at + len(step)
        why = why or next((f'{line!r} appeared' for line in absent + ['panic'] if line in text), None)
        if not why and (res.get('timed_out') or res.get('qemu_exit') != code):
            why = f'QEMU ended with {res.get("qemu_exit")}, timed out {res.get("timed_out")}; expected {code}'
        print(f'{"FAILED" if why else "ok  "} {name}' + (f': {why}' if why else ''))
        failed += bool(why)
    if failed:
        raise SystemExit(f'{failed} of {len(CASES)} cases failed')
    print('power ok')


if __name__ == '__main__':
    main()
