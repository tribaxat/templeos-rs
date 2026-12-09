"""QEMU-only HD Audio tone acceptance (issue #27); WHPX, one VM at a time, no host audio.

Usage: py -I tools/scripts/test_hda.py [case ...]
Cases: square sine silence early nocodec mixeroff ich9 default timeout frozen stop (default: all).
mixeroff (codec 0x1af40021) is refused through the immediate-command registers before any DMA; ich9
(8086:293e) is refused before any claim. QEMU's intel-hda has no subsystem property, so a wrong
subsystem on 8086:2668 cannot be staged.
Each boot builds with KERNEL_HDA=qemu (except default) and KERNEL_HDA_CASE, attaches QEMU's
intel-hda with hda-duplex to a WAV audiodev under target/hda/, boots to the desktop and reboots.
square/sine/silence then check the WAV with hda_wav.py. No hardware, host sound or physical disks.
"""
import os
from pathlib import Path
import struct
import sys
import uuid

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import hda_wav  # noqa: E402
import run_kernel  # noqa: E402

ROOT = HERE.parent.parent
PASS = 'hda: pass case={} freed=48'
CASES = {
    'square': ('tone', [PASS, 'hda: progress bytes=', 'hda: stopped run=0']),
    'sine': ('tone', [PASS, 'hda: progress bytes=']),
    'silence': ('silence', [PASS]),
    'early': (None, [PASS, 'hda: stopped run=0']),
    'nocodec': (None, ['hda: failed case=square result=Err("absent or unsupported codec")', 'quarantined=false']),
    'mixeroff': (None, ['hda: codec 0x1af40021', 'hda: failed case=square result=Err("unsupported codec")',
                        'quarantined=false']),
    'ich9': (None, ['hda: found 8086:293e', 'hda: refused unsupported controller']),
    'default': (None, []),
    'timeout': (None, ['result=Err("timeout")', 'hda: stopped run=0', 'quarantined=false']),
    'frozen': (None, ['result=Err("frozen clock")', 'hda: stopped run=0', 'quarantined=false']),
    'stop': (None, ['stop=Err("timeout")', 'quarantined=true']),
}


def finalized(wav):
    """QEMU's -no-reboot exit skips the WAV backend's teardown, leaving both RIFF lengths zero.

    Only that exact unfinalized 44-byte header is completed, in a copy; anything else is
    passed to hda_wav.py unchanged so it rejects it.
    """
    blob = bytearray(wav.read_bytes())
    if len(blob) < 44 or blob[4:8] != bytes(4) or blob[36:44] != b'data' + bytes(4):
        return wav
    struct.pack_into('<I', blob, 4, len(blob) - 8)
    struct.pack_into('<I', blob, 40, len(blob) - 44)
    fixed = wav.with_name('audio.finalized.wav')
    fixed.write_bytes(blob)
    return fixed


def boot(case):
    oracle, needs = CASES[case]
    out = ROOT / 'target/hda' / f'{case}-{uuid.uuid4().hex[:8]}'
    out.mkdir(parents=True)
    wav = out / 'audio.wav'
    for name in ('KERNEL_HDA', 'KERNEL_HDA_CASE'):
        os.environ.pop(name, None)
    if case != 'default':
        os.environ['KERNEL_HDA'] = 'qemu'
    if case not in ('default', 'nocodec', 'mixeroff', 'ich9'):
        os.environ['KERNEL_HDA_CASE'] = case
    mixer = 'off' if case == 'mixeroff' else 'on'
    codec = '' if case == 'nocodec' else f' -device hda-duplex,id=codec,bus=hda.0,cad=0,audiodev=hda_wav,mixer={mixer}'
    model = 'ich9-intel-hda' if case == 'ich9' else 'intel-hda'
    os.environ['TOS_QEMU_ARGS'] = (
        '-accel whpx -M pc -smp 1 -nic none '
        f'-audiodev wav,id=hda_wav,path={wav.relative_to(ROOT).as_posix()},in.voices=0,out.voices=1,'
        'out.fixed-settings=on,out.frequency=48000,out.channels=2,out.format=s16 '
        f'-device {model},id=hda,bus=pci.0,addr=06.0,msi=off' + codec)
    log = run_kernel.run(timeout=120)
    if 'panic' in log.lower() or 'fault:0x' in log.lower() or 'prompt' not in log:
        raise AssertionError(f'{case}: no healthy desktop; tail={log[-3000:]}')
    for text in needs:
        if text.format(case) not in log:
            raise AssertionError(f'{case}: missing {text.format(case)!r}; tail={log[-3000:]}')
    if case == 'default' and 'hda:' in log:
        raise AssertionError('default build touched HDA')
    if case not in ('default', 'ich9') and 'hda: admitted QEMU 8086:2668' not in log:
        raise AssertionError(f'{case}: not admitted')
    result = hda_wav.analyze_file(finalized(wav), oracle) if oracle else None
    print('ok', case, result or '', flush=True)


if __name__ == '__main__':
    for name in sys.argv[1:] or CASES:
        boot(name)
