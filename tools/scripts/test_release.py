"""AD27 host checks and two boots from the same release medium. Pass --host to skip QEMU."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_install as check
import mkrelease as media
import mksdk
import redsea_mkiso
import run_kernel


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def host():
    tables = mksdk.gpt(8192, [(2048, 4095), (4096, 6143)])
    require(hashlib.sha256(b''.join(tables.values())).hexdigest() ==
            'c912183c14c07948078d41023189d7d6e273d9daeed4793e4352d66df0b257fc', 'SDK GPT changed')
    with patch.dict(os.environ):
        os.environ.pop('SOURCE_DATE_EPOCH', None)
        local = time.localtime()
        with patch.object(time, 'localtime', return_value=local):
            require(redsea_mkiso.now_cdate() == redsea_mkiso.now_cdate(local), 'wrong local date')
        os.environ['SOURCE_DATE_EPOCH'] = '1767225600'
        require(redsea_mkiso.now_cdate() == redsea_mkiso.now_cdate(time.gmtime(1767225600)), 'wrong UTC date')
        media.build()
        digest = run_kernel.sha256(media.OUTPUT)
        media.build()
        require(run_kernel.sha256(media.OUTPUT) == digest, 'release builds differ')
    print('identical release images', digest)
    with media.OUTPUT.open('rb') as f:
        mbr, primary, backup = check.gpt(f, media.BLOCKS)
        require(mbr[510:] == b'\x55\xaa' and mbr[450] == 0xee, 'bad protective MBR')
        for table, alt in [(primary, media.BLOCKS - 1), (backup, 1)]:
            require(table == dict(alt=alt, first=34, last=media.BLOCKS - 34,
                                  parts=[(check.ESP_TYPE, 2048, 264191)]), 'bad GPT')
        find = check.fat_read(f, 2048)
        files = {}
        for path in ('EFI/BOOT/BOOTX64.EFI', 'EFI/TOS/SELECT.EFI', 'EFI/TOS/PROFILE.TXT',
                     'PROFILE.TXT', 'Fonts/Sans.TTF', 'Fonts/Mono.TTF', 'TempleOS.IMG'):
            names = []
            for part in path.upper().split('/'):
                stem, _, ext = part.partition('.')
                names.append(f'{stem:8}{ext:3}'.encode())
            files[path] = find(names)
        release = media.TARGET / 'x86_64-unknown-uefi/release'
        require(files['EFI/BOOT/BOOTX64.EFI'] == (release / 'kernel.efi').read_bytes(), 'wrong kernel')
        require(files['EFI/TOS/SELECT.EFI'] == (release / 'select.efi').read_bytes(), 'wrong selector')
        require(files['PROFILE.TXT'] == b'compatibility\n' and files['EFI/TOS/PROFILE.TXT'] == b'modern\n',
                'wrong profiles')
        for font in ('Sans.TTF', 'Mono.TTF'):
            require(files['Fonts/' + font] == (media.ROOT / 'tools/fonts' / font).read_bytes(), font)
        with tempfile.TemporaryDirectory(dir=media.TARGET) as tmp:
            ram = Path(tmp) / 'session.img'
            tree = os.environ.get('TOS_TREE') or media.ROOT / 'extracted/TempleOS'
            subprocess.run([sys.executable, '-I', media.HERE / 'mkimage.py', '--session', ram, tree,
                            media.ROOT / 'patches'], env=dict(os.environ, SOURCE_DATE_EPOCH='1767225600'),
                           cwd=media.ROOT, check=True)
            require(files['TempleOS.IMG'] == ram.read_bytes(), 'wrong session RAM disk')
        return files


def boots(files, tmp):
    for name, data in files.items():
        path = tmp / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(data)
    ram = tmp / 'TempleOS.IMG'
    disk = tmp / 'nvme.img'
    base = ('-accel whpx -cpu host -nic none -drive file=target/TempleOS.img,format=raw,if=none,id=src,snapshot=on '
            '-device ide-hd,drive=src,bootindex=0')
    os.environ.update(TOS_RELEASE='1', KERNEL_NVME='qemu', KERNEL_USB='qemu', TOS_QEMU_ARGS=base)
    log = run_kernel.run(timeout=150, esp=False, image=str(ram))
    require('boot profile: compatibility (Profile.TXT)' in log and 'Adam serves' in log, log[-2000:])
    print('release medium alone booted Adam')
    with disk.open('xb') as f:
        f.truncate(512 << 20)
    os.environ['TOS_QEMU_ARGS'] = (base + f' -drive file={disk.relative_to(media.ROOT).as_posix()},format=raw,'
                                   'if=none,id=nv0 -device nvme,serial=ad27,drive=nv0')
    keys = '\x14RawPrint(500,"installed=%d\\n",NVMeInstall());\n\x05installed=1\n\x01Reboot;\n'
    log = run_kernel.run(timeout=180, esp=False, image=str(ram), keys=keys)
    require('install: done' in log and 'installed=1' in log, log[-2000:])
    check.check(disk, tmp / 'EFI/BOOT/BOOTX64.EFI', ram)


if __name__ == '__main__':
    if sys.argv[1:] not in ([], ['--host']):
        raise SystemExit(__doc__)
    source = host()
    if len(sys.argv) == 1:
        with tempfile.TemporaryDirectory(dir=media.TARGET) as directory:
            boots(source, Path(directory))
