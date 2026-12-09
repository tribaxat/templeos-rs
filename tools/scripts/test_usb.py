"""QEMU-only xHCI enumeration/failure/hotplug evidence; one VM at a time.

Usage: py -I tools/scripts/test_usb.py [normal|faults|refusal]
Requires the owner's VM/cargo leases. No hardware, host USB or physical disks.
"""
import json
import os
from pathlib import Path
import socket
import sys
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import run_kernel

ROOT = HERE.parent.parent
PORT = 18254
DEVICES = ('-device qemu-xhci,id=xhci,p2=4,p3=4,msi=off,msix=off,streams=off '
           '-device usb-kbd,id=usbkbd,bus=xhci.0,port=1,usb_version=2,msos-desc=off '
           '-device usb-mouse,id=usbmouse,bus=xhci.0,port=2,usb_version=2,msos-desc=off')


def need(log, text):
    if text not in log:
        raise AssertionError(f'missing {text!r}; tail={log[-5000:]}')
    print('ok', text, flush=True)


def healthy(log):
    if 'panic:' in log.lower() or 'fault:0x' in log.lower():
        raise AssertionError(f'unexpected kernel fault: {log[-5000:]}')
    return log


def boot(fault=None, admitted=True, hotplug=False):
    os.environ.pop('KERNEL_USB', None)
    os.environ.pop('KERNEL_USB_FAULT', None)
    if admitted:
        os.environ['KERNEL_USB'] = 'qemu'
    if fault:
        os.environ['KERNEL_USB_FAULT'] = fault
    os.environ['TOS_QEMU_ARGS'] = ('-machine q35,usb=off -accel whpx -smp 1 -nic none '
                                  + DEVICES + f' -qmp tcp:127.0.0.1:{PORT},server=on,wait=off')
    old = set((ROOT / 'target/runs').glob('*'))
    outcome = []
    def run():
        try:
            outcome.append(run_kernel.run(timeout=180, keys=None))
        except BaseException as error:
            outcome.append(error)
    worker = threading.Thread(target=run)
    worker.start()
    end = time.monotonic() + 175
    serial = None
    while time.monotonic() < end:
        candidates = [p / 'serial.log' for p in set((ROOT / 'target/runs').glob('*')) - old if p.is_dir()]
        for path in candidates:
            if path.exists() and ('usb: ready port=6' if hotplug else 'prompt') in path.read_text(errors='replace'):
                serial = path
        if serial:
            break
        if outcome:
            break
        time.sleep(0.2)
    if not serial:
        worker.join(190)
        raise AssertionError(f'no USB readiness: {outcome}')
    transcript = serial.parent / 'usb-qmp.jsonl'
    with socket.create_connection(('127.0.0.1', PORT), timeout=5) as sock, transcript.open('w') as trace:
        stream = sock.makefile('rwb')
        events = []
        def recv():
            line = stream.readline()
            if not line:
                raise EOFError('QMP closed')
            trace.write(line.decode())
            trace.flush()
            value = json.loads(line)
            events.append(value)
            return value
        def command(name, args=None):
            request = {'execute': name, 'id': name}
            if args:
                request['arguments'] = args
            trace.write(json.dumps(request) + '\n')
            stream.write((json.dumps(request) + '\n').encode())
            stream.flush()
            for _ in range(128):
                reply = recv()
                if reply.get('id') == name:
                    if 'error' in reply:
                        raise AssertionError(reply)
                    return
            raise AssertionError('QMP response budget')
        if 'QMP' not in recv():
            raise AssertionError('QMP greeting')
        command('qmp_capabilities')
        if not hotplug:
            command('quit')
            worker.join(30)
            if worker.is_alive() or not outcome or isinstance(outcome[0], BaseException):
                raise AssertionError(outcome)
            return healthy(outcome[0])
        command('device_del', {'id': 'usbkbd'})
        for _ in range(128):
            if any(e.get('event') == 'DEVICE_DELETED' and e.get('data', {}).get('device') == 'usbkbd' for e in events):
                break
            recv()
        else:
            raise AssertionError('device removal not acknowledged')
        deadline = time.monotonic() + 10
        while 'usb: removed port=5' not in serial.read_text(errors='replace') and time.monotonic() < deadline:
            time.sleep(0.1)
        need(serial.read_text(errors='replace'), 'usb: removed port=5')
        command('device_add', {'driver': 'usb-kbd', 'id': 'usbkbd2', 'bus': 'xhci.0', 'port': '1', 'usb_version': 2, 'msos-desc': False})
        deadline = time.monotonic() + 15
        while 'generation=3' not in serial.read_text(errors='replace') and time.monotonic() < deadline:
            time.sleep(0.1)
        need(serial.read_text(errors='replace'), 'generation=3')
        deadline = time.monotonic() + 30
        while 'prompt' not in serial.read_text(errors='replace') and time.monotonic() < deadline:
            time.sleep(0.1)
        need(serial.read_text(errors='replace'), 'prompt')
        command('quit')
    worker.join(30)
    if worker.is_alive() or not outcome or isinstance(outcome[0], BaseException):
        raise AssertionError(outcome)
    return healthy(outcome[0])


if __name__ == '__main__':
    os.environ['CARGO_BUILD_JOBS'] = '4'
    which = sys.argv[1] if len(sys.argv) > 1 else 'all'
    if which not in ('all', 'normal', 'faults', 'refusal'):
        raise SystemExit('usage: test_usb.py [normal|faults|refusal]')
    if which in ('all', 'normal'):
        log = boot(hotplug=True)
        for expected in ('usb: controller running', 'usb: ready port=5', 'usb: ready port=6', 'usb: removed port=5', 'generation=3'):
            need(log, expected)
        if 'usb: offline' in log:
            raise AssertionError('normal run went offline')
    if which in ('all', 'faults'):
        for fault, reason in [('descriptor-zero', 'device descriptor rejected'), ('command-timeout', 'timeout'), ('stall', 'transfer completion')]:
            log = boot(fault)
            need(log, reason)
            need(log, 'quarantine')
            need(log, 'prompt')
    if which in ('all', 'refusal'):
        log = boot(admitted=False)
        need(log, 'usb: refused, QEMU development admission required')
        need(log, 'prompt')
    print('usb runs ok')
