"""GUI28. Refuse journal-free C, then check commit, rollback and replay on installed C."""
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import uuid
import zlib
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_install
import mkimage
import mknvme_fixture as nvme
import mkrelease
import mksdk
import redsea_extract
import redsea_mkiso
import run_kernel
import test_ad6_memory as ad6
import test_ad7_services as ad7
from test_display import fnv, ppm
from tos_ref import ROOT

OUT = Path(ROOT, 'target/gui28')
ELF = 'Settings.ELF'


def image(mode):
    modern = OUT / 'overlay/Modern'
    modern.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(OUT / ELF, modern / ELF)
    data = (modern / ELF).read_bytes()
    (modern / 'Run.TXT').write_text(
        f'/Modern/{ELF} {mode} {len(data)} {zlib.crc32(data):08x}\n/Modern/{ELF} writer\n',
        newline='\n')
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    path = OUT / 'TempleOS.IMG'
    path.write_bytes(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), str(modern.parent)]))
    return str(path)


def check_clock(w, h, pixels, east):
    # Verified GUI28 gallery masks. The two scales rasterize text differently.
    # Scale 1 shows 01 on March 1 at UTC+13. Scale 2 shows 12 on February 29.
    # Skip the minutes, which can advance during boot.
    # The columns end left of the Power (GUI20) and Agent buttons: AGENT_W in desktop/src/win.rs.
    scale = 2 if w == 1920 else 1
    for left, right, utc, local in [
            (-252, -235, 0x9fb6369cf1e7a31a, 0x93d54468448a40ea),
            (-209, -124, 0x28f8ed393fcc6928, 0x6cd3888dc361050b)]:
        mask = fnv(pixels[3 * ((h + y * scale) * w + w + x * scale)] > 125
                   for y in range(-22, -6) for x in range(left, right))
        if mask != (local if east else utc):
            sys.exit(f'wrong panel clock at {left}: {mask:016x}')


def plain_disk():
    """A writable RedSea partition with the GUI16 file but no journal."""
    disk = bytearray(nvme.BLOCKS * 512)
    nvme.gpt(disk)
    tree = [('Modern', [('Settings.TXT', b'other=x\n \tutc_offset_minutes=+780 \r\nmore=y\n')])]
    vol, _ = redsea_mkiso.build_volume(tree, nvme.P2[0], 8192)
    start = nvme.P2[0] * 512
    disk[start:start + len(vol)] = vol
    Path(nvme.image_path(OUT / 'plain.img')).write_bytes(disk)
    return disk


def live_disk(base):
    """Reuse the plain boot's debug kernel and selector on a disposable AD27 medium."""
    esp = Path(ad7.latest_run()) / 'esp'
    ram = image('live')
    tree = {
        b'EFI        ': {
            b'BOOT       ': {b'BOOTX64 EFI': (esp / 'EFI/TOS/SELECT.EFI').read_bytes()},
            b'TOS        ': {b'KERNEL  EFI': (esp / 'EFI/BOOT/BOOTX64.EFI').read_bytes(),
                             b'PROFILE TXT': b'modern\n'},
        },
        b'TEMPLEOSIMG': Path(ram).read_bytes(),
    }
    with open(nvme.image_path(OUT / 'live.img'), 'wb') as f:
        mkrelease.write_disk(f, tree)
    args = (base + ' -drive file=target/gui28/live.img,format=raw,if=none,id=src,snapshot=on'
            ' -device ide-hd,drive=src,bootindex=0')
    with patch.dict(os.environ, TOS_QEMU_ARGS=args, KERNEL_NVME='qemu'):
        log = run_kernel.run(timeout=150, esp=False, image=ram, ready=('select', 0),
                             keys='\x05select: waiting for A, E or I\ne', finish_after='proc 1: gui28 done')
    if not all(s in log for s in ('modern: live RAM drive C', 'write -10 read true changes Some(0)',
                                  'proc 1: gui28 pass')):
        sys.exit(f'live refusal failed\n{log[-1600:]}')
    print('GUI28 live RAM refusal pass')


def scenario(base, mode, shot):
    # Only the recovery boot uses X4's existing failure on the first home
    # write after the header flush. Reboot with the normal kernel for replay.
    flags = {}
    if mode.endswith('recover'):
        flags['CARGO_TARGET_X86_64_UNKNOWN_UEFI_RUSTFLAGS'] = '--cfg x4_publication_test'
    with patch.dict(os.environ, flags):
        return ad7.boot(base, fault='io' if mode.endswith('fail') else None, timeout=150, image=image(mode), shot=shot,
                        boot_profile=b'modern\n', boot_display=b'1920x1080\n' if mode in ('reboot', 'recover') else None,
                        ready=('modern', 1), finish_after='proc 1: gui28 done')


def check_storage(mode, installed, offset):
    """Verify the stopped disk independently of the session's cached readback."""
    disk = OUT / 'disk.img'
    if mode.endswith('recover'):
        with disk.open('rb') as f:
            journal = check_install.parts_ok(f, disk.stat().st_size // 512)[-1]
            if not check_install.journal_header(f, journal[1]).startswith(b'TOSJRNL1'):
                sys.exit('missing committed journal header before recovery')
        return
    # check_install also verifies the cleared journal and both GPT copies.
    with tempfile.TemporaryDirectory(dir=OUT) as extracted:
        subprocess.run(ad7.CHECK + ['check', str(disk), *installed, extracted],
                       check=True, stdout=subprocess.DEVNULL)
        expected = f'settings=1\nutc_offset_minutes={offset}\n'.encode()
        if Path(extracted, 'Modern/Settings.TXT').read_bytes() != expected:
            sys.exit(f'wrong settings on disk after {mode}')
        inputs = (b'input=1\nkeyboard_layout=uk\nkey_repeat_delay_ms=750\n'
                  b'key_repeat_rate=19\npointer_speed_percent=175\n')
        if mode == 'input-replay':
            inputs = inputs.replace(b'layout=uk', b'layout=de')
        if Path(extracted, 'Modern/Input.TXT').read_bytes() != inputs:
            sys.exit(f'wrong input settings on disk after {mode}')


def capacity_cases(base):
    """Freeing the old run touches at least 24 bitmap blocks before the new data."""
    old = b'x' * (48 << 20)
    tree = [('Modern', [('Files', []), ('Settings.TXT', old)])]
    capacity_pair(base, tree, old, 64)
    # Self, parent and the last free slot complete a 24-block root. Creating
    # Modern must move it to a 25-block run and update the boot block.
    full_root = [(f'Item{i}', b'') for i in range(24 * 8 - 3)]
    capacity_pair(base, full_root, None, 37)


def capacity_pair(base, tree, old, adequate):
    start = mksdk.START
    volume, _ = redsea_mkiso.build_volume(tree, start, 8192)
    journal = start + len(volume) // 512
    ad7.DISK = 'target/gui28/capacity.img'
    disk = Path(nvme.image_path(OUT / 'capacity.img'))
    for mode, length in [('large', adequate), ('small', 22)]:
        # The same RedSea volume with adequate space or just 20 home blocks.
        parts = [(start, journal - 1), (journal, journal + length - 1)]
        entries = bytearray(mksdk.gpt(nvme.BLOCKS, parts)[2])
        entries[128:144] = uuid.UUID(check_install.JOURNAL_TYPE).bytes_le
        with disk.open('wb') as f:
            for block, data in mksdk.gpt_tables(nvme.BLOCKS, mksdk.DISK_GUID, entries).items():
                f.seek(block * 512)
                f.write(data)
            f.seek(start * 512)
            f.write(volume)
        log = scenario(base, mode, None)
        if ('proc 1: gui28 pass' not in log or 'drive read-only' in log
                or f'journal: partition 1 at {journal} ' not in log):
            sys.exit(f'GUI28 {mode} journal failed\n{log[-1600:]}')
        with disk.open('rb') as f, tempfile.TemporaryDirectory(dir=OUT) as out:
            if check_install.journal_header(f, journal) != bytes(512):
                sys.exit(f'uncleared {mode} journal')
            root, = struct.unpack_from('<q', check_install.read_blocks(f, start, 1), 24)
            size, = struct.unpack_from('<q', check_install.read_blocks(f, root, 1), 48)
            redsea_extract.walk(f, root, size, out, dict(files=0, bytes=0, failed=[]))
            expected = old if mode == 'small' else b'settings=1\nutc_offset_minutes=780\n'
            settings = Path(out, 'Modern/Settings.TXT')
            if ((settings.read_bytes() if settings.exists() else None) != expected
                    or Path(out, 'Modern/Files/Probe.TXT').read_bytes() != b'writable'):
                sys.exit(f'wrong files after {mode} journal test')
        if old is None and mode == 'large':
            log = scenario(base, 'replay', None)
            if ('proc 1: gui28 pass' not in log or 'desk utc_offset_minutes=780' not in log
                    or 'desk input keyboard_layout=us ' not in log):
                sys.exit(f'new settings directory lost at reboot\n{log[-1600:]}')
        print(f'GUI28 {mode} journal ({length} blocks, root {size // 512}) pass, settings and follow-up write verified')


def main():
    ad6.OUT = ad7.OUT = str(OUT)
    ad7.DISK = 'target/gui28/plain.img'
    ad6.build_fixtures({}, [(ELF, str(Path(ROOT, 'tools/fixtures/gui28/settings.rs')))])
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host') + ' -nic none -rtc base=2024-02-29T12:00:00'
    original = plain_disk()
    log = scenario(base, 'plain', None)
    if ('nvme: 1 of 2 partitions mounted' not in log or 'proc 1: gui28 pass' not in log
            or 'write -10 read true changes Some(0)' not in log
            or (OUT / 'plain.img').read_bytes() != original):
        sys.exit(f'journal-free refusal failed\n{log[-1600:]}')
    print('GUI28 journal-free refusal pass, disk unchanged')
    live_disk(base)
    capacity_cases(base)
    ad7.DISK = 'target/gui28/disk.img'
    installed = ad7.install(base)
    for mode, offsets, size in [('initial', ['0'] + ['780'] * 5, (1280, 800)),
                                ('fail', ['780'], (1280, 800)),
                                ('reboot', ['780', '0'], (1920, 1080)),
                                ('recover', ['0'], (1920, 1080)),
                                ('replay', ['780'], (1280, 800)),
                                ('input-fail', ['780'], (1280, 800)),
                                ('input-recover', ['780'], (1280, 800)),
                                ('input-replay', ['780'], (1280, 800))]:
        shot = str(OUT / f'{mode}.ppm')
        Path(shot).unlink(missing_ok=True)
        log = scenario(base, mode, shot)
        w, h, pixels = ppm(shot)
        if (re.findall(r'^desk utc_offset_minutes=(-?\d+)', log, re.M) != offsets
                or 'proc 1: gui28 pass' not in log
                or (mode == 'initial' and 'proc 1: confined pass' not in log)
                or (mode.endswith('fail') and 'journal: fault io fails a write' not in log)
                or (mode.endswith('recover') and ('test: install home write failed after header flush' not in log
                                           or 'write -12 read true changes Some(0)' not in log))
                or (mode.endswith('replay') and not re.search(r'replayed [1-9]\d* blocks', log))
                or (mode == 'input-fail' and 'input write -10 read true changes Some(0)' not in log)
                or (mode == 'input-recover' and 'input write -12 read true changes Some(0)' not in log)
                or ('desk input keyboard_layout=de ' if mode == 'input-replay'
                    else 'desk input keyboard_layout=uk ') not in log
                or 'nvme: 1 of 6 partitions mounted' not in log
                or (w, h) != size or f'win screen hash {fnv(pixels):016x}' not in log
                or re.search(r'^halted|^fault 0x|panic|gui28 fail|^proc \d+ fault', log, re.M)):
            sys.exit(f'GUI28 {mode} failed\n{log[-2500:]}')
        check_clock(w, h, pixels, offsets[-1] == '780')
        check_storage(mode, installed, offsets[-1])
        print(f'GUI28 {mode} {w}x{h} pass, offsets {offsets}')


if __name__ == '__main__':
    main()
