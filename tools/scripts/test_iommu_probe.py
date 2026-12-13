"""#315. Fresh compatibility ESPs only, one VM at a time. No host audio or network."""
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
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
    accel = 'tcg' if case == 'tcg' else 'whpx'
    args = f'-accel {accel} -M q35 -smp 1 -nic none'
    if case != 'absent':
        width = 48 if case == 'unsupported' else 39
        args += f' -device intel-iommu,intremap=off,aw-bits={width}'
    if case != 'nodevice':
        model = 'ich9-intel-hda' if case == 'ich9' else 'intel-hda'
        args += (f' -audiodev none,id=silent -device {model},id=hda,bus=pcie.0,addr=06.0,msi=off'
                 ' -device hda-duplex,bus=hda.0,cad=0,audiodev=silent,mixer=on')
    os.environ['TOS_QEMU_ARGS'] = args
    print(case, args, flush=True)
    log = run_kernel.run(timeout=120)
    for line in log.splitlines():
        if 'iommu:' in line or 'hda:' in line:
            print(line)
    if 'panic' in log.lower() or 'fault:0x' in log.lower() or 'prompt' not in log:
        raise AssertionError(f'{case}: unhealthy boot {log[-1500:]}')
    if case == 'default' and ('iommu:' in log or 'hda:' in log):
        raise AssertionError('default touched fixture')
    if case not in ('whpx', 'tcg', 'abort') and 'iommu: TE=1' in log:
        raise AssertionError('unexpected translation')
    if case == 'abort' and 'iommu: mapped' in log:
        raise AssertionError('abort continued')
    for marker in CASES[case]:
        if marker not in log:
            raise AssertionError(f'{case}: missing {marker}')
    print(case, 'PASS', flush=True)


if __name__ == '__main__':
    for case in sys.argv[1:] or CASES:
        if case not in CASES:
            raise SystemExit(f'unknown case {case}')
        boot(case)
