"""Build the kernel and boot it in QEMU under OVMF (UEFI, no BIOS).

Usage:
  py -I tools/scripts/run_kernel.py [timeout-seconds, default 60] [screenshot.ppm]

Prints the serial output. The kernel boots to the desktop. Once the two terminals of HomeSys.HC
log "prompt", the script opens a third with <CTRL-ALT-T> through the QEMU monitor and types
"Reboot;" there; with QEMU's -no-reboot the reset ends the run. A kernel that faults ends the run
through the isa-debug-exit device. With a screenshot path the device is left out and the reset is
not typed, so the machine keeps running or stays halted; the screen is saved when the timeout
expires. Extra QEMU arguments come from the environment variable TOS_QEMU_ARGS, for example
"-d int,cpu_reset" when the machine resets without a message. The environment variable
TOS_TEST_HC names a HolyC file that the kernel compiles and runs instead of StartOS.HC.
"""
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
from tos_ref import QEMU_DIR, ROOT, screendumps   # noqa: E402

VARS = 'target/ovmf-vars.fd'
LOG = 'target/serial.log'
BOOT_DIR = 'target/esp/EFI/BOOT'


# What the default run types: a new terminal, then a reset that ends QEMU.
REBOOT = '\x14\x01Reboot;\n'
# Monitor key names for the characters that are not their own name.
KEYS = {' ': 'spc', '\n': 'ret', '\b': 'backspace', '-': 'minus', '.': 'dot', ',': 'comma', '!': 'shift-1',
        '"': 'shift-apostrophe', '%': 'shift-5', '*': 'shift-8', ';': 'semicolon', '(': 'shift-9', ')': 'shift-0',
        '=': 'equal', '+': 'shift-equal', '{': 'shift-bracket_left', '}': 'shift-bracket_right', '\\': 'backslash',
        ':': 'shift-semicolon', '/': 'slash', '#': 'shift-3', '_': 'shift-minus', "'": 'apostrophe',
        '&': 'shift-7', '<': 'shift-comma', '>': 'shift-dot', '\x03': 'ctrl-alt-c', '\x04': 'ctrl-alt-d', '\x14': 'ctrl-alt-t'}


def read_log(log):
    with open(log, 'rb') as f:
        return f.read().decode('latin-1')


def run(timeout=60, shot=None, keys=REBOOT, test=None, ready=('prompt', 2), shots=None):
    """Boots the kernel and returns its serial log. `keys` is typed once the log holds the line ready[0]
    ready[1] times; in `keys`, byte 0x14 is <CTRL-ALT-T> and byte 0x01 waits two seconds.
    `test` is a HolyC file the kernel runs instead of StartOS.HC, or several, each behind a byte 1
    and a name line: it becomes Test.HC of the boot volume, and the kernel halts after it.
    With a `shots` directory, each log line "shot <name>" saves the screen there as <seq>-<name>.ppm."""
    # Paths are relative to the repository root: QEMU's fat: drive mishandles a drive-letter colon.
    cargo = shutil.which('cargo') or os.path.expanduser('~/.cargo/bin/cargo')
    subprocess.run([cargo, 'build', '-p', 'kernel', '--target', 'x86_64-unknown-uefi'], cwd=ROOT, check=True,
                   stdout=sys.stderr)
    os.makedirs(os.path.join(ROOT, BOOT_DIR), exist_ok=True)
    shutil.copyfile(os.path.join(ROOT, 'target/x86_64-unknown-uefi/debug/kernel.efi'),
                    os.path.join(ROOT, BOOT_DIR, 'BOOTX64.EFI'))
    image = os.path.join(ROOT, 'target/esp/TempleOS.IMG')
    if not os.path.exists(image) or os.environ.get('TOS_IMAGE') == 'new':
        import mkimage   # the RAM disk: the original tree with our patched files laid over it
        with open(image, 'wb') as f:
            dirs = [os.path.join(ROOT, d) for d in ('extracted/TempleOS', 'patches')]
            f.write(mkimage.build_image([d for d in dirs if os.path.isdir(d)]))
    test_hc = os.path.join(ROOT, 'target/esp/Test.HC')
    if test:
        with open(test, 'rb') as f:
            text = f.read()
        with open(test_hc, 'wb') as f:   # one program is a bundle of one
            f.write(text if text[:1] == b'\x01' else b'\x01Test\n' + text)
    elif os.path.exists(test_hc):
        os.remove(test_hc)
    # A fresh variable store each run: a boot order saved under one machine type sends another to the EFI shell.
    shutil.copyfile(os.path.join(QEMU_DIR, 'share/edk2-i386-vars.fd'), os.path.join(ROOT, VARS))
    log = os.path.join(ROOT, LOG)
    if os.path.exists(log):   # a QEMU that fails to start must not leave the previous run's log to be read
        os.remove(log)
    code = os.path.join(QEMU_DIR, 'share/edk2-x86_64-code.fd')
    args = [os.path.join(QEMU_DIR, 'qemu-system-x86_64'), '-m', '2048', *os.environ.get('TOS_QEMU_ARGS', '').split(),
            '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
            '-drive', f'if=pflash,format=raw,file={VARS}',
            '-drive', 'format=raw,file=fat:rw:target/esp',
            '-serial', f'file:{LOG}', '-display', 'none', '-monitor', 'stdio', '-no-reboot']
    if shot:
        keys = None if keys is REBOOT else keys
    else:
        args += ['-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04']
    p = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
    end, seen = time.monotonic() + timeout, 0
    while p.poll() is None and time.monotonic() < end:
        time.sleep(0.2)
        if shots and os.path.exists(log):
            seen = screendumps(lambda c: (p.stdin.write(c + '\n'), p.stdin.flush()), read_log(log), shots, seen)
        if keys and os.path.exists(log) and read_log(log).count(ready[0]) >= ready[1]:
            for key in keys:
                if key == '\x01':
                    time.sleep(2)
                    continue
                name = KEYS.get(key, 'shift-' + key.lower() if key.isupper() else key)
                p.stdin.write(f'sendkey {name}\n')
                p.stdin.flush()
                time.sleep(0.15)   # QEMU holds a key down for 100 ms
            keys = None
    if p.poll() is None:
        if shot:
            p.stdin.write('screendump ' + os.path.abspath(shot).replace(os.sep, '/') + '\n')
            p.stdin.flush()
            time.sleep(2)
        else:
            print(f'no exit after {timeout} s; QEMU stopped', file=sys.stderr)
        p.stdin.write('quit\n')
        p.stdin.flush()
        p.wait(30)
    if not os.path.exists(log):
        raise SystemExit('QEMU wrote no serial log: it did not start')
    return read_log(log)


if __name__ == '__main__':
    if len(sys.argv) > 3 or sys.argv[1:2] in (['-h'], ['--help']):
        raise SystemExit(__doc__)
    sys.stdout.write(run(int(sys.argv[1]) if sys.argv[1:] else 60, *sys.argv[2:3],
                         test=os.environ.get('TOS_TEST_HC')))
