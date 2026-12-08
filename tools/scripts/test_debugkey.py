"""Issue #17: isolated FIFO reference cases and real Ctrl-Alt-D comparison.

py -I tools/scripts/test_debugkey.py --fifo
py -I tools/scripts/test_debugkey.py --irq
py -I tools/scripts/test_debugkey.py --irq --staggered
py -I tools/scripts/test_debugkey.py --irq --ref-only
py -I tools/scripts/test_debugkey.py --self-test

Needs vm/ref-base.img and TOS_TREE (or extracted/TempleOS). Uses the existing
tos_ref and run_kernel APIs without changing their files. Each FIFO case boots
a fresh reference VM. IRQ injection is QEMU HMP `sendkey ctrl-alt-d 100`, then
G8Next; and G2;. --staggered sends individual QMP key-down/up events instead.
Logs, screenshots and metadata are retained under target/g8/.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import tos_ref  # noqa: E402

ROOT = HERE.parent.parent
CASES = {'pending': (0, False, 0), 'modifiers_decoded': (2, False, 1),
         'letter_decoded': (3, False, 0), 'held_repeat': (3, True, 1)}


def write(path, text):
    path.write_text(text, encoding='utf-8', newline='\n')


def facts(text):
    return dict(line[4:].split('=', 1) for line in text.splitlines()
                if line.startswith('ref dbgkey.') and '=' in line)


def checked(text, name):
    got = facts(text)
    prefix = f'dbgkey.{name}.'
    assert got.get(prefix + 'first_d') in ('0', '1'), text[-3000:]
    assert got.get(prefix + 'next_calls') == '1', text[-3000:]
    assert got.get(prefix + 'returned') == '1', text[-3000:]
    return got[prefix + 'first_d']


def source():
    return {key: subprocess.check_output(['git', *args], cwd=ROOT, text=True).strip()
            for key, args in {'head': ['rev-parse', 'HEAD'],
                              'status': ['status', '--porcelain'],
                              'diff': ['diff', 'HEAD', '--binary']}.items()}


def digest(path):
    with open(path, 'rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


class Qmp:
    def __init__(self, port, commands):
        self.sock = socket.create_connection(('127.0.0.1', port), timeout=10)
        self.stream = self.sock.makefile('rwb')
        self.commands = commands
        self.count = 0
        assert 'QMP' in json.loads(self.stream.readline())
        self.call('qmp_capabilities')

    def call(self, execute, arguments=None):
        self.count += 1
        request = {'execute': execute, 'id': self.count}
        if arguments is not None:
            request['arguments'] = arguments
        self.commands.append({'at': time.monotonic(), 'qmp': request})
        self.stream.write((json.dumps(request) + '\n').encode())
        self.stream.flush()
        while True:
            reply = json.loads(self.stream.readline())
            if reply.get('id') == self.count:
                assert 'error' not in reply, reply
                return reply.get('return')

    def close(self):
        self.stream.close()
        self.sock.close()


def qmp_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def chord(qmp):
    def key(name, down):
        qmp.call('input-send-event', {'events': [
            {'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': name}}}]})
    key('ctrl', True)
    time.sleep(0.25)
    key('alt', True)
    time.sleep(0.25)
    key('d', True)
    time.sleep(0.1)
    for name in ('d', 'alt', 'ctrl'):
        key(name, False)


def ref_run(prog, out, irq=False, port=None):
    """Use tos_ref.run; specialize its VM's boot-key call to drive real input."""
    commands = []
    original_vm = tos_ref.Vm
    con = Path(tos_ref.VM) / f'run-{os.getpid()}.con'

    class DrivenVm(original_vm):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            write(out / 'vm.json', json.dumps({'args': self.p.args,
                                              'pid': self.p.pid}, indent=2) + '\n')

        def cmd(self, line):
            commands.append({'at': time.monotonic(), 'command': line})
            super().cmd(line)

        def type(self, text):
            super().type(text)
            if not irq or text != '1':
                return
            try:
                self.wait_marker('g8 ready\n')
                if port is None:
                    self.cmd('sendkey ctrl-alt-d 100')
                else:
                    qmp = Qmp(port, commands)
                    try:
                        chord(qmp)
                    finally:
                        qmp.close()
                time.sleep(0.5)  # Releases all three keys before the next input.
                self.shot('before-next-input')
                super().type('G8Next;\n')
                self.wait_marker('g8 next\n')
                self.shot('after-next-input')
                super().type('G2;\n')
            except BaseException:
                self.quit()
                raise

        def wait_marker(self, marker):
            end = time.monotonic() + 90
            while self.p.poll() is None and time.monotonic() < end:
                if con.exists() and marker in con.read_text(encoding='latin-1'):
                    return
                time.sleep(0.1)
            raise AssertionError(f'reference did not emit {marker!r}')

        def shot(self, name):
            self.cmd(f'screendump {(out / (name + ".ppm")).as_posix()}')
            time.sleep(0.2)
            if con.exists():
                write(out / 'debugcon.log', con.read_text(encoding='latin-1'))

    tos_ref.Vm = DrivenVm
    try:
        log = tos_ref.run(str(prog), 120, str(out))
        write(out / 'reference.log', log)
        return log
    finally:
        tos_ref.Vm = original_vm
        write(out / 'commands.json', json.dumps(commands, indent=2) + '\n')


def fifo(out):
    body = (HERE / 'probes/DbgKeyRef.HC').read_text()
    for name, (decoded, repeat, expected) in CASES.items():
        case = out / name
        case.mkdir()
        prog = case / 'Probe.HC'
        write(prog, f'#define DBGKEY_NAME "{name}"\n#define DBGKEY_DECODED {decoded}\n'
              f'#define DBGKEY_REPEAT {"TRUE" if repeat else "FALSE"}\n' + body)
        log = ref_run(prog, case)
        assert checked(log, name) == str(expected), log
        assert facts(log).get('dbgkey.complete') == '1', log
        print(f'ok {name}: first_d={expected}', flush=True)


def irq(out, staggered=False, ref_only=False):
    ref = out / 'reference'
    ref.mkdir()
    prog = HERE / 'probes/DbgKeyIRQ.HC'
    port = qmp_port() if staggered else None
    extra = os.environ['TOS_QEMU_ARGS']
    if port is not None:
        os.environ['TOS_QEMU_ARGS'] = extra + f' -qmp tcp:127.0.0.1:{port},server=on,wait=off'
    try:
        old = checked(ref_run(prog, ref, irq=True, port=port), 'irq')
    finally:
        os.environ['TOS_QEMU_ARGS'] = extra
    if ref_only:
        print(f'ok reference real IRQ: first_d={old}, next_calls=1, returned=1', flush=True)
        return
    tree = out / 'tree/Tmp'
    tree.mkdir(parents=True)
    write(tree / 'DbgKeyIRQ.HC', '#define DBGKEY_PORT\n' + prog.read_text())
    image = out / 'TempleOS.IMG'
    original = os.environ.get('TOS_TREE') or str(ROOT / 'extracted/TempleOS')
    image.write_bytes(mkimage.build_image([original, str(ROOT / 'patches'), str(out / 'tree')], 16))
    keys = ('\x14\x01#include "::/Tmp/DbgKeyIRQ.HC";\n\x01\x04\x01'
            'G8Next;\n\x01G2;\n\x01Reboot;\n')
    if staggered:
        log = staggered_kernel(out, image)
    else:
        # Existing run_kernel maps byte 04 to HMP sendkey ctrl-alt-d (100 ms default).
        log = run_kernel.run(150, keys=keys, image=str(image))
    write(out / 'kernel.log', log)
    new = checked(log, 'irq')
    # Reference FIFO cases prove both outcomes; wall-clock key arrival does not
    # fix the task decoder's position relative to Dbg2's reset (see task doc).
    write(out / 'comparison.json', json.dumps({'reference_first_d': old, 'kernel_first_d': new,
          'same_first_d': old == new, 'rule': 'both must match a measured reference FIFO ordering'},
          indent=2) + '\n')
    assert 'Fault:0x03 Breakpoint' in log and 'Exit Dbg' in log, log[-3000:]
    print(f'ok reference orderings: reference={old}, kernel={new}, same_first_d={old == new}, '
          'next_calls=1, returned=1', flush=True)


def staggered_kernel(out, image):
    """Drive QMP beside the existing run API, observing only this boot's serial log."""
    previous = set((ROOT / 'target/runs').glob('*'))
    port = qmp_port()
    extra = os.environ['TOS_QEMU_ARGS']
    os.environ['TOS_QEMU_ARGS'] = extra + f' -qmp tcp:127.0.0.1:{port},server=on,wait=off'
    stop = threading.Event()
    errors, commands = [], []

    def drive():
        qmp = None
        try:
            end = time.monotonic() + 150
            log_path = None

            def wait(marker):
                nonlocal log_path
                while not stop.is_set() and time.monotonic() < end:
                    if log_path is None:
                        candidates = set((ROOT / 'target/runs').glob('*')) - previous
                        assert len(candidates) <= 1, 'another VM run overlapped this fixture'
                        if candidates:
                            log_path = candidates.pop() / 'serial.log'
                    if log_path and log_path.exists() and marker in log_path.read_text(encoding='latin-1'):
                        return
                    time.sleep(0.1)
                raise AssertionError(f'kernel did not emit {marker!r}')

            def cmd(text):
                qmp.call('human-monitor-command', {'command-line': text})

            def type_text(text):
                for key in text:
                    name = run_kernel.KEYS.get(key, 'shift-' + key.lower() if key.isupper() else key)
                    cmd('sendkey ' + name)
                    time.sleep(0.15)

            wait('g8 ready\n')
            qmp = Qmp(port, commands)
            chord(qmp)
            time.sleep(0.5)
            cmd(f'screendump {(out / "kernel-before-next-input.ppm").as_posix()}')
            type_text('G8Next;\n')
            wait('g8 next\n')
            cmd(f'screendump {(out / "kernel-after-next-input.ppm").as_posix()}')
            type_text('G2;\n')
            wait('ref dbgkey.irq.returned=1')
            type_text('Reboot;\n')
        except BaseException as e:
            errors.append(repr(e))
        finally:
            if qmp:
                qmp.close()

    worker = threading.Thread(target=drive)
    worker.start()
    try:
        log = run_kernel.run(150, keys='\x14\x01#include "::/Tmp/DbgKeyIRQ.HC";\n', image=str(image))
    finally:
        stop.set()
        worker.join(15)
        os.environ['TOS_QEMU_ARGS'] = extra
        write(out / 'kernel-commands.json', json.dumps(commands, indent=2) + '\n')
    assert not worker.is_alive(), 'QMP driver did not stop'
    assert not errors, errors
    return log


def self_test():
    text = ''.join(f'ref dbgkey.irq.{key}={value}\n'
                   for key, value in [('first_d', 1), ('next_calls', 1), ('returned', 1)])
    assert checked(text, 'irq') == '1'
    for bad in ['', text.replace('returned=1', 'returned=0'), text.replace('first_d=1', 'first_d=-1')]:
        try:
            checked(bad, 'irq')
        except AssertionError:
            continue
        raise AssertionError('incomplete/invalid result was accepted')
    print('ok result validation rejects absent/invalid fields')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    for name in ('fifo', 'irq', 'self-test'):
        modes.add_argument('--' + name, action='store_true')
    parser.add_argument('--staggered', action='store_true', help='with --irq: Ctrl, 250 ms, Alt, 250 ms, d')
    parser.add_argument('--ref-only', action='store_true', help='with --irq: measure only the reference machine')
    args = parser.parse_args()
    if (args.staggered or args.ref_only) and not args.irq:
        parser.error('--staggered and --ref-only require --irq')
    if args.self_test:
        self_test()
        return
    os.environ.setdefault('TOS_QEMU_ARGS', '-accel whpx')
    os.environ.setdefault('TOS_RUNS_KEEP', '1000')
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime('%Y%m%dT%H%M%S%fZ')
    out = ROOT / 'target/g8' / stamp
    out.mkdir(parents=True)
    meta = {'passed': False, 'source': source(), 'argv': sys.argv, 'qemu_args': os.environ['TOS_QEMU_ARGS'],
            'ref_base_sha256': digest(tos_ref.BASE), 'iso_sha256': digest(tos_ref.ORIGINAL),
            'driver_sha256': digest(Path(__file__)),
            'probes': {str(p.relative_to(ROOT)): digest(p) for p in
                       (HERE / 'probes/DbgKeyRef.HC', HERE / 'probes/DbgKeyIRQ.HC')}}
    print(f'evidence: {out}', flush=True)
    try:
        if args.fifo:
            fifo(out)
        else:
            irq(out, args.staggered, args.ref_only)
        meta['passed'] = True
    finally:
        write(out / 'result.json', json.dumps(meta, indent=2) + '\n')


if __name__ == '__main__':
    main()
