"""QEMU-only xHCI enumeration/failure/hotplug evidence; one VM at a time.

Usage: py -I tools/scripts/test_usb.py [normal|isolation|capacity|faults|failures|refusal|hid|hid-fault|compat]
hid boots a USB-only machine (i8042=off) and drives the desktop through QMP input events.
hid-fault injects a transaction error into the first keyboard report and types on the re-enumerated keyboard.
failures runs the #190 fixtures: malformed events, a frozen HPET, a disconnect during a control
transfer and a replacement inside the reconnect window.
Requires the owner's VM/cargo leases. No hardware, host USB or physical disks.
"""
import json
import os
from pathlib import Path
import socket
import runpy
import sys
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import run_kernel

ROOT = HERE.parent.parent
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


def compat():
    """Run the existing compatibility gates with WHPX in every machine setup."""
    import tos_ref
    for name in ('KERNEL_USB', 'KERNEL_USB_FAULT', 'KERNEL_NVME', 'KERNEL_FAULT'):
        os.environ.pop(name, None)
    if os.environ.get('TOS_REF_BASE'):
        tos_ref.BASE = os.environ['TOS_REF_BASE']  # Copies this read-only source.
    (ROOT / 'vm').mkdir(exist_ok=True)
    original = run_kernel.run
    def whpx(*args, **kwargs):
        extra = os.environ.get('TOS_QEMU_ARGS', '')
        os.environ['TOS_QEMU_ARGS'] = extra if '-accel' in extra else extra + ' -accel whpx'
        return original(*args, **kwargs)
    run_kernel.run = whpx
    os.environ['TOS_QEMU_ARGS'] = '-accel whpx'
    sys.argv = [sys.argv[0]]
    for name in ('test_kernel.py', 'test_kernel_ref.py', 'test_kernel_diff.py'):
        runpy.run_path(str(HERE / name), run_name='__main__')


def boot(fault=None, admitted=True, hotplug=False, ready=None, script=None):
    os.environ.pop('KERNEL_USB', None)
    os.environ.pop('KERNEL_USB_FAULT', None)
    if admitted:
        os.environ['KERNEL_USB'] = 'qemu'
    if fault:
        os.environ['KERNEL_USB_FAULT'] = fault
    with socket.socket() as available:
        available.bind(('127.0.0.1', 0))
        port = available.getsockname()[1]
    devices = DEVICES
    if fault == 'isolation':
        devices += ' -device usb-kbd,id=usbbad,bus=xhci.0,port=3,usb_version=2,msos-desc=off'
    if fault == 'capacity':
        devices = devices.replace('p2=4', 'p2=8')
        for number in range(3, 6):
            devices += (f' -device usb-kbd,id=usbkbd{number},bus=xhci.0,port={number},'
                        'usb_version=2,msos-desc=off')
    os.environ['TOS_QEMU_ARGS'] = ('-machine q35,usb=off -accel whpx -smp 1 -nic none '
                                  + devices + f' -qmp tcp:127.0.0.1:{port},server=on,wait=off')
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
    ready = ready or ('usb: retained port=8 responsive' if fault == 'capacity'
             else 'usb: retained port=6 responsive' if fault == 'isolation'
             else 'usb: ready port=6' if hotplug else 'prompt')
    while time.monotonic() < end:
        candidates = [p / 'serial.log' for p in set((ROOT / 'target/runs').glob('*')) - old if p.is_dir()]
        for path in candidates:
            if path.exists() and ready in path.read_text(errors='replace'):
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
    with socket.create_connection(('127.0.0.1', port), timeout=5) as sock, transcript.open('w') as trace:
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
        def log():
            return serial.read_text(errors='replace')
        def wait(text, seconds=15):
            deadline = time.monotonic() + seconds
            while text not in log() and time.monotonic() < deadline:
                time.sleep(0.1)
            need(log(), text)
        def removed(device):
            command('device_del', {'id': device})
            for _ in range(128):
                if any(e.get('event') == 'DEVICE_DELETED' and e.get('data', {}).get('device') == device
                       for e in events):
                    return
                recv()
            raise AssertionError('device removal not acknowledged')
        if 'QMP' not in recv():
            raise AssertionError('QMP greeting')
        command('qmp_capabilities')
        if script:
            script(log, wait, command, removed)
        if not hotplug:
            deadline = time.monotonic() + 30
            while 'prompt' not in serial.read_text(errors='replace') and time.monotonic() < deadline:
                time.sleep(0.1)
            need(serial.read_text(errors='replace'), 'prompt')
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
        generation = 'generation=5' if fault == 'isolation' else 'generation=4'
        deadline = time.monotonic() + 15
        while generation not in serial.read_text(errors='replace') and time.monotonic() < deadline:
            time.sleep(0.1)
        need(serial.read_text(errors='replace'), generation)
        deadline = time.monotonic() + 30
        while 'prompt' not in serial.read_text(errors='replace') and time.monotonic() < deadline:
            time.sleep(0.1)
        need(serial.read_text(errors='replace'), 'prompt')
        command('quit')
    worker.join(30)
    if worker.is_alive() or not outcome or isinstance(outcome[0], BaseException):
        raise AssertionError(outcome)
    return healthy(outcome[0])


KBD2 = {'driver': 'usb-kbd', 'id': 'usbkbd2', 'bus': 'xhci.0', 'port': '1', 'usb_version': 2,
        'msos-desc': False}


def disconnect_script(log, wait, command, removed):
    """Unplug while a control completion is queued but unconsumed; the controller goes
    offline with its DMA quarantined, and a reconnect is never enumerated."""
    removed('usbkbd')
    wait('usb: offline reason=disconnect during transfer; quarantine=')
    command('device_add', KBD2)
    time.sleep(3)
    if 'usb: ready' in log():
        raise AssertionError('offline controller enumerated a device')


def window_script(log, wait, command, removed):
    """PR187-F13: replace the device after CSC was acknowledged and before the sampled
    state is used. The port reset covers the new device, which is admitted, and only once."""
    removed('usbkbd')
    command('device_add', KBD2)
    wait('usb: ready port=5')
    wait('usb: ready port=6')
    time.sleep(1)
    text = log()
    if text.count('usb: ready port=5') != 1 or 'usb: rejected port=5' in text:
        raise AssertionError('the replacement was not admitted exactly once')


def capacity_script(log, wait, command, removed):
    """PR187-F12: a slot freed by a removal lets the refused port try once more."""
    removed('usbkbd')
    wait('usb: removed port=5')
    wait('usb: ready port=9')


def hid(fault=None, iommu=''):
    """USB-only desktop: no i8042, every key and mouse event comes from the USB devices. With the
    QEMU arguments of an IOMMU, the controller sits at the address the confined kernel expects."""
    os.environ.pop('KERNEL_USB_FAULT', None)
    os.environ['KERNEL_USB'] = 'qemu'
    if fault:
        os.environ['KERNEL_USB_FAULT'] = fault
    os.environ.pop('KERNEL_IOMMU', None)
    devices = DEVICES
    if iommu:
        os.environ['KERNEL_IOMMU'] = 'qemu'
        devices = iommu + DEVICES.replace('qemu-xhci,', 'qemu-xhci,addr=09.0,')
    with socket.socket() as available:
        available.bind(('127.0.0.1', 0))
        port = available.getsockname()[1]
    os.environ['TOS_QEMU_ARGS'] = ('-machine q35,usb=off,i8042=off -accel whpx -smp 1 -nic none '
                                  + devices + f' -qmp tcp:127.0.0.1:{port},server=on,wait=off')
    old = set((ROOT / 'target/runs').glob('*'))
    outcome = []
    def run():
        try:
            outcome.append(run_kernel.run(timeout=300, keys=None))
        except BaseException as error:
            outcome.append(error)
    worker = threading.Thread(target=run)
    worker.start()
    serial = None
    end = time.monotonic() + 200
    while time.monotonic() < end and not outcome:
        for path in [p / 'serial.log' for p in set((ROOT / 'target/runs').glob('*')) - old if p.is_dir()]:
            if path.exists() and path.read_text(errors='replace').count('prompt') >= 2:
                serial = path
        if serial:
            break
        time.sleep(0.2)
    if not serial:
        worker.join(310)
        raise AssertionError(f'no desktop: {outcome}')
    def log():
        return serial.read_text(errors='replace')
    def wait(text, count=1, seconds=20):
        deadline = time.monotonic() + seconds
        while log().count(text) < count and time.monotonic() < deadline:
            time.sleep(0.1)
        if log().count(text) < count:
            raise AssertionError(f'missing {text!r} x{count}; tail={log()[-3000:]}')
        print('ok', text, flush=True)
    for text in ('keyboard: no PS/2 controller', 'usb: hid Keyboard port=5', 'usb: hid Mouse port=6',
                 'usb: mouse port=6 own format=true'):
        wait(text)
    with socket.create_connection(('127.0.0.1', port), timeout=5) as sock, \
            (serial.parent / 'usb-qmp.jsonl').open('w') as trace:
        stream = sock.makefile('rwb')
        events = []
        def recv():
            line = stream.readline()
            if not line:
                raise EOFError('QMP closed')
            trace.write(line.decode())
            trace.flush()
            events.append(json.loads(line))
            return events[-1]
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
        def send(*evs):
            command('input-send-event', {'events': list(evs)})
        def key(name, down):
            return {'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': name}}}
        def button(down):
            return {'type': 'btn', 'data': {'down': down, 'button': 'left'}}
        def type_text(text):
            for ch in text:
                if ch == '\x01':
                    time.sleep(2)
                    continue
                extra = {'[': 'bracket_left', ']': 'bracket_right'}
                name = run_kernel.KEYS.get(ch) or extra.get(ch) or ('shift-' + ch.lower() if ch.isupper() else ch)
                parts = name.split('-')
                # QEMU's HID keyboard queues 16 events and drops the rest; a busy guest
                # (autocomplete runs on every key) can leave it unpolled for a while.
                for part in parts:
                    send(key(part, True))
                    time.sleep(0.08)
                for part in reversed(parts):
                    send(key(part, False))
                    time.sleep(0.08)
        def removed(device, port_line):
            command('device_del', {'id': device})
            for _ in range(128):
                if any(e.get('event') == 'DEVICE_DELETED' and e.get('data', {}).get('device') == device
                       for e in events):
                    break
                recv()
            else:
                raise AssertionError('device removal not acknowledged')
            wait(port_line)
        if 'QMP' not in recv():
            raise AssertionError('QMP greeting')
        command('qmp_capabilities')
        try:
            if fault:
                # One shift press is the first keyboard report; it fails, and the port
                # is enumerated again before the normal typing step.
                send(key('shift', True))
                time.sleep(0.1)
                send(key('shift', False))
                for text in ('usb: injected hid-error', 'usb: hid failed port=5 code=4',
                             'usb: hid reset port=5'):
                    wait(text)
                wait('usb: hid Keyboard port=5', 2)
            hid_steps(wait, log, send, key, button, type_text, removed, command, short=bool(fault))
        except AssertionError:
            command('screendump', {'filename': str(serial.parent / 'failure.ppm')})
            time.sleep(1)
            raise
        command('quit')
    worker.join(30)
    if worker.is_alive() or not outcome or isinstance(outcome[0], BaseException):
        raise AssertionError(outcome)
    text = healthy(outcome[0])
    if 'usb: offline' in text or ('usb: hid failed' in text and not fault):
        raise AssertionError('HID run lost the controller or a pipe')
    return text


def hid_steps(wait, log, send, key, button, type_text, removed, command, short=False):
    # A terminal through <CTRL-ALT-T>, then shifted characters and a computation.
    type_text('\x14')
    wait('prompt', 3)
    type_text('RawPrint(500,"hid=%d\\n",6*7);\n')
    wait('hid=42')
    if short:
        return
    # Typematic: x held for two seconds repeats; the release stops it.
    type_text('RawPrint(500,"rep=%s.\\n","')
    send(key('x', True))
    time.sleep(2.0)
    send(key('x', False))
    type_text('");\n')
    wait('rep=')
    repeats = log().split('rep=', 1)[1].split('.', 1)[0]
    # 1 + (2000 - delay) // period: 54 after the boot's KbdTypeMatic(0), 17 for 0x2B.
    if set(repeats) != {'x'} or min(abs(len(repeats) - n) for n in (54, 17)) > 4:
        raise AssertionError(f'typematic gave {repeats!r}')
    print('ok typematic', len(repeats), 'characters', flush=True)
    # <CTRL-ALT-C> breaks a task that never yields: the key enters at interrupt level.
    type_text('while (TRUE) {}\n\x01\x03\x01RawPrint(500,"after=%d\\n",6*7);\n')
    wait('after=42')
    # Shift held through a disconnect is released; the new keyboard types lower case.
    send(key('shift', True))
    time.sleep(0.3)
    removed('usbkbd', 'usb: removed port=5')
    command('device_add', {'driver': 'usb-kbd', 'id': 'usbkbd2', 'bus': 'xhci.0', 'port': '1',
                           'usb_version': 2, 'msos-desc': False})
    wait('usb: hid Keyboard port=5', 2)
    type_text("RawPrint(500,\"low=%d\\n\",'a');\n")
    wait('low=97')
    # Mouse: movement and one press and release, then a button held through a disconnect.
    type_text('I64 x0=ms_hard.prescale.x; while (!ms_hard.bttns[0]) Sleep(10); '
              'RawPrint(500,"held dx=%d\\n",ms_hard.prescale.x-x0); while (ms_hard.bttns[0]) Sleep(10); '
              'RawPrint(500,"released\\n"); while (!ms_hard.bttns[0]) Sleep(10); RawPrint(500,"held2\\n"); '
              'while (ms_hard.bttns[0]) Sleep(10); RawPrint(500,"released2\\n");\n')
    time.sleep(1)
    send({'type': 'rel', 'data': {'axis': 'x', 'value': 20}},
         {'type': 'rel', 'data': {'axis': 'y', 'value': 10}})
    time.sleep(0.5)
    send(button(True))
    wait('held dx=20')
    send(button(False))
    wait('released')
    send(button(True))
    wait('held2')
    removed('usbmouse', 'usb: removed port=6')
    wait('released2')


if __name__ == '__main__':
    os.environ['CARGO_BUILD_JOBS'] = '4'
    which = sys.argv[1] if len(sys.argv) > 1 else 'all'
    if which not in ('all', 'normal', 'isolation', 'capacity', 'faults', 'failures', 'refusal', 'hid', 'hid-fault',
                     'compat'):
        raise SystemExit('usage: test_usb.py [normal|isolation|capacity|faults|failures|refusal|hid|hid-fault|compat]')
    if which == 'compat':
        compat()
        raise SystemExit(0)
    if which in ('all', 'normal'):
        log = boot(hotplug=True)
        for expected in ('usb: controller running', 'usb: ready port=5', 'usb: ready port=6', 'usb: removed port=5', 'generation=4'):
            need(log, expected)
        if 'usb: offline' in log:
            raise AssertionError('normal run went offline')
    if which in ('all', 'faults'):
        for fault, reason in [('descriptor-zero', 'device descriptor rejected'), ('command-timeout', 'timeout'), ('stall', 'transfer completion')]:
            log = boot(fault)
            need(log, 'reason=' + reason)
            if fault == 'command-timeout':
                need(log, 'quarantine')
            else:
                need(log, 'usb: rejected port=5')
                need(log, 'usb: ready port=6')
                if 'usb: offline' in log:
                    raise AssertionError('device refusal took controller offline')
            need(log, 'prompt')
        for fault, refusals, outcome in [('transfer-once', 1, 'usb: ready port=5'),
                                         ('transfer-always', 3, 'usb: ready port=6')]:
            log = boot(fault)
            need(log, outcome)
            need(log, 'usb: ready port=6')
            need(log, 'prompt')
            if log.count('usb: rejected port=5 reason=transfer completion') != refusals or 'usb: offline' in log:
                raise AssertionError(f'{fault}: not {refusals} refusals of port 5')
            if log.count('usb: trying again port=') != log.count('usb: trying again port=5') or \
                    log.count('usb: trying again port=5') != min(refusals, 2):
                raise AssertionError(f'{fault}: wrong attempts')
        log = boot('mouse-stall')
        for expected in ('usb: mouse port=6 own format=false', 'usb: ready port=5', 'usb: ready port=6', 'prompt'):
            need(log, expected)
        for once in ('usb: injected mouse-stall', 'usb: rejected port=', 'usb: trying again port=6'):
            if log.count(once) != 1:
                raise AssertionError(f'mouse-stall: not one {once!r}')
        if 'usb: offline' in log:
            raise AssertionError('mouse-stall took the controller offline')
    if which in ('all', 'isolation'):
        log = boot('isolation', hotplug=True)
        for expected in ('usb: rejected port=7 reason=transfer completion',
                         'usb: retained port=5 responsive', 'usb: retained port=6 responsive',
                         'usb: removed port=5', 'generation=5', 'prompt'):
            need(log, expected)
        if 'usb: offline' in log or 'quarantine' in log:
            raise AssertionError('bad device affected the controller')
    if which in ('all', 'refusal'):
        log = boot(admitted=False)
        need(log, 'usb: refused, this build has no USB driver')
        need(log, 'prompt')
    if which in ('all', 'capacity'):
        log = boot('capacity', script=capacity_script)
        need(log, 'usb: rejected port=9 reason=slot limit')
        for port in range(5, 9):
            need(log, f'usb: retained port={port} responsive')
        need(log, 'usb: ready port=9')
        need(log, 'prompt')
        if log.count('usb: rejected port=9') != 1:
            raise AssertionError('slot-limit refusal was not retried exactly once')
        if 'usb: offline' in log or 'quarantine' in log:
            raise AssertionError('slot exhaustion affected accepted devices')
    if which in ('all', 'failures'):
        # Malformed events and a frozen clock: each takes the controller offline with an
        # exact reason, keeps its DMA quarantined and leaves the desktop running.
        for fault, reason in [('event-pointer', 'unexpected transfer event'),
                              ('event-slot', 'unexpected transfer event'),
                              ('event-dci', 'unexpected transfer event'),
                              ('event-type', 'event type'),
                              ('event-residual', 'transfer completion'),
                              ('event-duplicate', 'unexpected command event'),
                              ('hpet-frozen', 'frozen clock')]:
            log = boot(fault)
            for expected in ('usb: injected ' + fault, f'usb: offline reason={reason}; quarantine=',
                             'prompt'):
                need(log, expected)
            if 'usb: ready' in log or 'usb: rejected' in log:
                raise AssertionError(f'{fault} admitted or refused a device instead of failing closed')
        log = boot('disconnect', ready='usb: holding control transfer port=5', script=disconnect_script)
        need(log, 'prompt')
        log = boot('reconnect-window', ready='usb: holding after CSC port=5', script=window_script)
        for expected in ('usb: ready port=6', 'prompt'):
            need(log, expected)
        if 'usb: offline' in log:
            raise AssertionError('reconnect window took the controller offline')
    if which in ('all', 'hid'):
        hid()
    if which in ('all', 'hid-fault'):
        hid('hid-error')
    print('usb runs ok')
