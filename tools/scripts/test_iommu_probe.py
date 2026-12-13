"""#315. Fresh compatibility ESPs only, one VM at a time. No host audio or network."""
import json
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import guest_events  # noqa: E402
import run_kernel  # noqa: E402

STOP = 'hda: stopped run=0 srst=1,0 corb=0 rirb=0 bme=0'
OFF = 'iommu: TE=0 tables pinned until reset'
PASS = ['iommu: TE=1', 'iommu: mapped codec=1af40022 faults=0',
        'iommu: FSTS=0x2 FRCD=0x8000000500000030/', 'iommu: protected page unchanged bytes=4096',
        STOP, OFF, 'iommu: result=Ok(()) cleanup=Ok(())']
CASES = {
    'whpx': PASS,
    'tcg': PASS,
    'absent': ['iommu: claimed 00:06.0 bme=0', 'hda: refused absent DMAR'],
    'unsupported': ['iommu: claimed 00:06.0 bme=0', 'hda: refused unsupported DMAR'],
    'nodevice': ['hda: refused absent controller'],
    'ich9': ['hda: refused unsupported controller'],
    'competing': ['iommu: claimed 00:06.0 bme=0', 'hda: refused competing DMA driver'],
    'extra': ['iommu: claimed 00:06.0 bme=0', 'hda: refused unexpected DMA endpoint'],
    'abort': ['iommu: TE=1', STOP, OFF, 'iommu: result=Err("interrupted after enable") cleanup=Ok(())'],
    'default': [],
}


def boot(case):
    for name in list(os.environ):
        if name.startswith('KERNEL_') or name in ('TOS_RELEASE', 'TOS_SMP'):
            del os.environ[name]
    if case != 'default':
        os.environ.update(KERNEL_HDA='qemu', KERNEL_IOMMU='qemu')
    if case == 'abort':
        os.environ['KERNEL_IOMMU_ABORT'] = 'after-enable'
    if case == 'competing':
        os.environ['KERNEL_USB'] = 'qemu'
    accel = 'tcg' if case == 'tcg' else 'whpx'
    args = f'-accel {accel} -M q35 -smp 1 -nic none'
    if case == 'extra':
        args += ' -device qemu-xhci,bus=pcie.0,addr=07.0'
    if case != 'absent':
        width = 48 if case == 'unsupported' else 39
        args += f' -device intel-iommu,intremap=off,aw-bits={width}'
    if case != 'nodevice':
        model = 'ich9-intel-hda' if case == 'ich9' else 'intel-hda'
        args += (f' -audiodev none,id=silent -device {model},id=hda,bus=pcie.0,addr=06.0,msi=off'
                 ' -device hda-duplex,bus=hda.0,cad=0,audiodev=silent,mixer=on')
    os.environ['TOS_QEMU_ARGS'] = args
    print(case, args, flush=True)
    # A fresh batch identifies this invocation even with concurrent run directories.
    batch = {}
    log = run_kernel.run(timeout=120, batch=batch)
    if 'id' not in batch:
        raise AssertionError('unrecorded build inputs: stage new files before testing')
    directory = Path(run_kernel.ROOT, run_kernel.RUNS, batch['id'])
    manifest = json.loads((directory / 'run.json').read_text(encoding='utf-8'))
    result = manifest['result']
    if result['serial_sha256'] != run_kernel.sha256(directory / 'serial.log'):
        raise AssertionError('serial digest mismatch')
    print(case, batch['id'], manifest['source']['head'], manifest['build']['kernel_sha256'])
    for line in log.splitlines():
        if 'iommu:' in line or 'hda:' in line:
            print(line)
    check(case, log, result)
    print(case, 'PASS', flush=True)


READY = '@TOS-EVENT\t1\tready\tprompt'
REBOOT = '@TOS-EVENT\t1\tdiagnostic\tinfo\ttermination.reboot\treboot requested'


def check(case, log, result):
    if result.get('timed_out') is not False or result.get('qemu_exit') != 0 or not result.get('keys_typed'):
        raise AssertionError(f'{case}: incomplete QEMU exit {result}')
    if 'panic' in log.lower() or 'fault:0x' in log.lower():
        raise AssertionError(f'{case}: unhealthy boot {log[-1500:]}')
    if case == 'default' and ('iommu:' in log or 'hda:' in log):
        raise AssertionError('default touched fixture')
    if case not in ('whpx', 'tcg', 'abort') and 'iommu: TE=1' in log:
        raise AssertionError('unexpected translation')
    if case == 'abort' and 'iommu: mapped' in log:
        raise AssertionError('abort continued')
    raw_lines = log.split('\n')
    lines = [line.removesuffix('\r') for line in raw_lines]
    if REBOOT not in lines[:-1]:
        raise AssertionError(f'{case}: missing reboot event')
    reboot = lines.index(REBOOT)
    # Keep the original CR bytes so the decoder applies its actual serial budget.
    decoder = guest_events.Decoder()
    events = decoder.feed(('\n'.join(raw_lines[:reboot + 1]) + '\n').encode('latin-1'))
    if (decoder.limit or decoder.malformed_lines or decoder.oversized_lines
            or not events or events[-1].get('code') != 'termination.reboot'
            or sum(event.get('stage') == 'prompt' for event in events) < 2
            or 'Adam serves' not in lines[:reboot]):
        raise AssertionError(f'{case}: missing readiness or reboot sequence')
    before_ready = iter(lines[:lines.index(READY)])
    for marker in CASES[case]:
        if not any(line.startswith(marker) for line in before_ready):
            raise AssertionError(f'{case}: missing or out of order {marker}')


def test_oracle():
    ok = dict(timed_out=False, qemu_exit=0, keys_typed=True)
    tail = [READY, READY, 'Adam serves', REBOOT]
    good = PASS + tail
    check('whpx', '\n'.join(good) + '\n', ok)
    check('whpx', '\r\n'.join(good) + '\r\n', ok)
    late = PASS + ['prompt', 'prompt', 'Adam serves', REBOOT, READY, READY]
    invalid = [(good, dict(ok, timed_out=True)), (good, dict(ok, qemu_exit=1)),
               (late, ok), (PASS + [READY, 'Adam serves', REBOOT, READY], ok),
               (PASS + [READY, READY, REBOOT, 'Adam serves', REBOOT], ok),
               (PASS[::-1] + tail, ok), (tail + PASS, ok), (good[:-1], ok)]
    prefix = '\n'.join(good[:-1]) + '\n'
    # The prompts fit inside the budget, but the complete reboot frame does not.
    width = guest_events.MAX_LINE_BYTES
    remaining = guest_events.MAX_SERIAL_BYTES - len(prefix) - 1
    repeats, extra = divmod(remaining - 1, width)
    noise = ('x' * (width - 1) + '\n') * repeats + 'x' * extra + '\n'
    invalid_logs = [('\n'.join(lines) + '\n', result) for lines, result in invalid]
    invalid_logs.extend([(prefix + REBOOT, ok), (prefix + noise + REBOOT + '\n', ok)])
    for log, result in invalid_logs:
        try:
            check('whpx', log, result)
        except AssertionError:
            continue
        raise AssertionError('invalid evidence accepted')
    print('host exit and marker controls PASS')


if __name__ == '__main__':
    test_oracle()
    if sys.argv[1:] == ['--host']:
        sys.exit(0)
    for case in sys.argv[1:] or CASES:
        if case not in CASES:
            raise SystemExit(f'unknown case {case}')
        boot(case)
