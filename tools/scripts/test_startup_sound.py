"""The start-up sound of Eve in QEMU (docs/AD22-Driver-Agent.md "Start-up sound").

Usage: py -I tools/scripts/test_startup_sound.py

Boots the session of a debug kernel (kernel/src/proc/sound.rs) built with KERNEL_HDA=qemu KERNEL_IOMMU=qemu three times on q35
with QEMU's VT-d unit and records what the sound card plays to a WAV file:
  play:     the file holds docs/art/Ascension.wav once, sample for sample on both channels, with
            silence before and after it. The session is ready before the sound ends.
  nocodec:  a controller without a codec: the driver process gives up and Eve runs.
  nodevice: no controller: no driver process starts and Eve runs.
No host audio. Boots use `-accel whpx -cpu host`. Needs TOS_TREE or extracted/TempleOS. The recordings
are kept in target/sound/. Exits 1 on the first failure.
"""
import array
import os
from pathlib import Path
import struct
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_kernel
import test_ad22_driver as ad22
import verification
from tos_ref import ROOT

ROOT = Path(ROOT)
OUT = ROOT / 'target/sound'
SOURCE = ROOT / 'docs/art/Ascension.wav'
MACHINE = '-accel whpx -cpu host -M q35 -smp 1 -nic none -device intel-iommu,intremap=off,aw-bits=39'
HDA = ' -device intel-hda,id=hda,bus=pcie.0,addr=06.0,msi=off'
START = 'start: the start-up sound'


def require(ok, why):
    if not ok:
        raise SystemExit(f'test_startup_sound: {why}')


def samples(path):
    """(channels, rate, samples) of a 16-bit WAV file, whose sizes QEMU may leave unwritten."""
    raw = path.read_bytes()
    channels, rate, _, _, bits = struct.unpack_from('<HIIHH', raw, raw.index(b'fmt ') + 10)
    data = raw[raw.index(b'data') + 8:]
    require(raw[:4] == b'RIFF' and bits == 16, f'{path.name} is not a 16-bit WAV file')
    return channels, rate, array.array('h', data[:len(data) // 2 * 2])


def once(path):
    """The recording at `path` is silence, the source on both channels, and silence."""
    _, _, want = samples(SOURCE)
    channels, rate, got = samples(path)
    require((channels, rate) == (2, 48_000), f'{channels} channels at {rate} Hz')
    left, right = got[0::2], got[1::2]
    require(left == right, 'the channels differ')
    lead = next((i for i, v in enumerate(want) if v), 0)
    first = next((i for i, v in enumerate(left) if v), None)
    require(first is not None, 'silence')
    at = first - lead
    heard = left[max(at, 0):max(at, 0) + len(want)]
    wrong = next((i for i, (a, b) in enumerate(zip(want, heard)) if a != b), None)
    require(at >= 0 and len(heard) == len(want) and wrong is None,
            f'starts at {at}, {len(heard)} of {len(want)} samples, first difference at {wrong}')
    require(not any(left[at + len(want):]), 'more sound after the recording')
    print(f'  {len(want)} samples exact after {at} of silence, then {len(left) - at - len(want)} of silence')


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    image = OUT / 'TempleOS.IMG'
    tree = os.environ.get('TOS_TREE') or str(ROOT / 'extracted/TempleOS')
    subprocess.run([sys.executable, '-I', str(ROOT / 'tools/scripts/mkimage.py'), '--session', str(image),
                    tree, str(ROOT / 'patches')], check=True)

    def boot(devices, until):
        log = run_kernel.run(120, image=str(image), boot_profile=b'modern', ready=('modern', 0),
                             keys=until + '\x01\x02quit\n', qemu_args=MACHINE + devices, build_env=ad22.BUILD)
        lines = [line.rstrip('\r') for line in log.splitlines()]
        require(any(line.endswith(': ready session') for line in lines), log[-3000:])
        require('panic' not in log and 'halted' not in lines and 'iommu: fault' not in log, log[-3000:])
        return lines

    def play():
        path = OUT / 'play.wav'
        path.unlink(missing_ok=True)
        lines = boot(f' -audiodev wav,id=snd,path=target/sound/{path.name},out.frequency=48000' + HDA
                     + ' -device hda-duplex,bus=hda.0,cad=0,audiodev=snd,mixer=on', '\x05hda grant: closed \n')
        at = {what: [i for i, line in enumerate(lines) if what in line]
              for what in (START, ': ready session', ': sound: played', ' device grant released: 32 pages freed')}
        require(all(len(v) == 1 for v in at.values()), f'log lines: {at}')
        require(at[': ready session'] < at[': sound: played'], 'the session waited for the sound')
        once(path)

    def nocodec():
        lines = boot(HDA, '\x05hda grant: closed \x1fmodern idle\n')
        require(sum(line.endswith(': sound: no codec') for line in lines) == 1, 'no word of the missing codec')

    def nodevice():
        lines = boot('', '\x05modern idle\n')
        require(not any(START in line for line in lines), 'a driver process without a controller')

    verification.boots([('play', play), ('nocodec', nocodec), ('nodevice', nodevice)], jobs=1,
                       stop=run_kernel.STOP.set)
    print('test_startup_sound: ok')


if __name__ == '__main__':
    if len(sys.argv) != 1:
        raise SystemExit(__doc__)
    main()
