"""AD27 host checks and AD28 live boots from the same release medium. Pass --host to skip QEMU."""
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
import guest_sdk
import mkimage
import mkrelease as media
import mknvme_fixture as fixture
import mksdk
import redsea_mkiso
import run_kernel


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def isolation(target):
    """Simulate an ordinary build replacing shared binaries during session staging."""
    output = target / 'TempleOS.img'
    shared = target / 'x86_64-unknown-uefi/release'
    shared.mkdir(parents=True)
    (target / 'kernel.map').write_bytes(b'ordinary')
    builds = []

    def fake(cmd, *, cwd, env, check):
        private = Path(env['CARGO_TARGET_DIR'])
        require(private.resolve().parent == target and private.is_dir(), 'escaped target')
        for key in ('CARGO_BUILD_BUILD_DIR', 'TEMP', 'TMP', 'TMPDIR'):
            require(Path(env[key]) == private, key)
        if cmd[1] == 'build':
            require(env['KERNEL_PRIVATE_MAP'] == '1' and private not in builds, 'shared build')
            builds.append(private)
            release = private / 'x86_64-unknown-uefi/release'
            release.mkdir(parents=True)
            for name in ('kernel.efi', 'select.efi'):
                (release / name).write_bytes((private.name + name).encode())
        else:
            require(private == builds[-1] and Path(cmd[4]).parent == private, 'shared session')
            for name in ('kernel.efi', 'select.efi'):
                (shared / name).write_bytes(b'ordinary')
            if len(builds) == 3:
                raise subprocess.CalledProcessError(1, cmd)
            Path(cmd[4]).write_bytes(b'session')

    with patch.multiple(media, TARGET=target, OUTPUT=output), patch.object(subprocess, 'run', fake):
        for _ in range(2):
            media.build()
            require(not builds[-1].exists(), 'private build left behind')
            with output.open('rb') as f:
                find = check.fat_read(f, 2048)
                for name, path in [('select.efi', [b'BOOT       ', b'BOOTX64 EFI']),
                                   ('kernel.efi', [b'TOS        ', b'KERNEL  EFI'])]:
                    require(find([b'EFI        '] + path) == (builds[-1].name + name).encode(), name)
        before = run_kernel.sha256(output)
        try:
            media.build()
        except subprocess.CalledProcessError:
            require(not builds[-1].exists() and run_kernel.sha256(output) == before, 'failed publication')
        else:
            raise SystemExit('session failure ignored')
        require((target / 'kernel.map').read_bytes() == b'ordinary', 'shared map changed')
        bundle = target / 'distribution'
        bundle.mkdir()
        (bundle / 'TempleOS.IMG').write_bytes(b'distribution')
        for compatibility in (True, False):
            media.build(bundle=bundle, compatibility=compatibility)
            with (bundle / 'Boot.img').open('rb') as f:
                find = check.fat_read(f, 2048)
                expected = b'compatibility\n' if compatibility else b'modern\n'
                require(find([b'PROFILE TXT']) == b'compatibility\n', 'distribution boot profile')
                for name, path in [('kernel.efi', [b'BOOT       ', b'BOOTX64 EFI']),
                                   ('select.efi', [b'TOS        ', b'SELECT  EFI'])]:
                    require(find([b'EFI        '] + path) == (builds[-1].name + name).encode(), name)
                require(find([b'EFI        ', b'TOS        ', b'PROFILE TXT']) == expected, 'install profile')
                require(find([b'TEMPLEOSIMG']) == b'distribution', 'distribution RAM disk')
        require(run_kernel.sha256(output) == before, 'distribution replaced the default image')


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
        real_run = subprocess.run
        artifacts = {}

        def capture(cmd, **kwargs):
            if cmd[1] == 'build':
                flags = kwargs['env']['CARGO_ENCODED_RUSTFLAGS'].split('\x1f')
                require(flags[-1] == '-Clink-arg=/DEBUG:NONE' and 'sha2_backend="soft"' in flags,
                        'missing release or repository UEFI flags')
                print('release flags', flags)
            result = real_run(cmd, **kwargs)
            if cmd[1] == 'build':
                private = Path(kwargs['env']['CARGO_TARGET_DIR'])
                require(any(private.rglob('kernel.map')), 'missing private linker map')
                release = private / 'x86_64-unknown-uefi/release'
                for name in ('kernel.efi', 'select.efi'):
                    artifacts[name] = (release / name).read_bytes()
            return result

        with patch.object(subprocess, 'run', capture):
            # Each higher-priority source used to suppress the release linker option.
            # Also exercise Cargo's target-specific and build-wide environment settings.
            os.environ.pop('CARGO_ENCODED_RUSTFLAGS', None)
            os.environ.update(CARGO_TARGET_X86_64_UNKNOWN_UEFI_RUSTFLAGS='--invalid-target-flag',
                              CARGO_BUILD_RUSTFLAGS='--invalid-build-flag')
            digests = []
            for key in ('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS'):
                with patch.dict(os.environ, {key: '--invalid-ambient-flag'}):
                    media.build()
                    require(os.environ[key] == '--invalid-ambient-flag', 'changed caller flags')
                digests.append(run_kernel.sha256(media.OUTPUT))
                print(key, 'release image', digests[-1])
        require(digests[0] == digests[1], 'release builds differ')
    with tempfile.TemporaryDirectory(dir=media.TARGET) as tmp:
        isolation(Path(tmp))
    with media.OUTPUT.open('rb') as f:
        mbr, primary, backup = check.gpt(f, media.BLOCKS)
        require(mbr[510:] == b'\x55\xaa' and mbr[450] == 0xee, 'bad protective MBR')
        for table, alt in [(primary, media.BLOCKS - 1), (backup, 1)]:
            require(table == dict(alt=alt, first=34, last=media.BLOCKS - 34,
                                  parts=[(check.ESP_TYPE, 2048, 264191)]), 'bad GPT')
        find = check.fat_read(f, 2048)
        files = {}
        for path in ('EFI/BOOT/BOOTX64.EFI', 'EFI/TOS/KERNEL.EFI', 'EFI/TOS/PROFILE.TXT',
                     'Fonts/Sans.TTF', 'Fonts/Mono.TTF', 'TempleOS.IMG'):
            names = []
            for part in path.upper().split('/'):
                stem, _, ext = part.partition('.')
                names.append(f'{stem:8}{ext:3}'.encode())
            files[path] = find(names)
        require(files['EFI/TOS/KERNEL.EFI'] == artifacts['kernel.efi'], 'wrong kernel')
        require(files['EFI/BOOT/BOOTX64.EFI'] == artifacts['select.efi'], 'wrong selector')
        require(files['EFI/TOS/PROFILE.TXT'] == b'modern\n', 'wrong installed profile')
        for font in ('Sans.TTF', 'Mono.TTF'):
            require(files['Fonts/' + font] == (media.ROOT / 'tools/fonts' / font).read_bytes(), font)
        with tempfile.TemporaryDirectory(dir=media.TARGET) as tmp:
            ram = Path(tmp) / 'session.img'
            tree = os.environ.get('TOS_TREE') or media.ROOT / 'extracted/TempleOS'
            subprocess.run([sys.executable, '-I', media.HERE / 'mkimage.py', '--live', ram, tree,
                            media.ROOT / 'patches'], env=dict(os.environ, SOURCE_DATE_EPOCH='1767225600',
                                                            TMPDIR=tmp, TEMP=tmp, TMP=tmp),
                           cwd=media.ROOT, check=True)
            require(files['TempleOS.IMG'] == ram.read_bytes(), 'wrong session RAM disk')
        return files


def install_medium(medium, ram, disk, base='-accel whpx'):
    """Install from a snapshot of a GPT medium to a blank disposable NVMe image."""
    source, target = [p.resolve().relative_to(media.TARGET).as_posix() for p in (medium, disk)]
    if not medium.is_file() or not disk.is_file() or any(c.isspace() or c == ',' for c in source + target):
        raise SystemExit('expected local QEMU image paths without commas or spaces')
    os.environ['TOS_QEMU_ARGS'] = (
        f'{base} -cpu host -nic none -drive file=target/{source},format=raw,if=none,id=src,snapshot=on '
        f'-device ide-hd,drive=src,bootindex=0 -drive file=target/{target},format=raw,if=none,id=nv0 '
        '-device nvme,serial=ad27,drive=nv0')
    keys = '\x14RawPrint(500,"installed=%d\\n",NVMeInstall());\n\x05installed=1\n\x01Reboot;\n'
    log = run_kernel.run(timeout=180, esp=False, image=str(ram), keys=keys)
    require('boot profile: compatibility' in log and 'install: done' in log and 'installed=1' in log, log[-2000:])


def try_eve(boot):
    """One release medium, no target. Exercise both launcher entries and the file service."""
    eve = 'e\x05proc 1: ready session\n\x01'
    launcher = '\x02sendkey meta_l-spc\n\x01'
    close = '\x02sendkey alt-f4\n\x01'
    save = '\x02sendkey ctrl-s\n\x01'
    edit = 'Edit live.txt\n\x01'
    # Files comes after Edit. Only the installed system journals Files changes.
    # Term and its shell already run as 2 and 3. Dismiss Edit's Open child first.
    apps = (launcher + '\n\x05proc 1: launch Edit\n\x01' + close + close + '\x05proc 4 exit 0\n'
            + launcher + '\x02sendkey down\n\n\x05proc 1: launch Files\n\x01'
            + 'ntrial\n\x05proc 5: files error -1\n' + close + '\x05proc 5 exit 0\n'
            + launcher + '\x02sendkey down\n' * 5 + '\n\x05proc 1: launch Term\n\x01')
    log = boot(eve + apps + edit + 'hello' + save + close + edit + save, 'eve-file')
    first = log.partition('shell launch Edit')[2].partition('shell launch Term')[0]
    events = iter(first.splitlines())
    for event in ('win 2 title Edit', 'win 3 title Open', 'win focus 3', 'win 3 closed',
                  'win focus 2', 'proc 4: bye', 'proc 4 exit 0', 'win 2 closed'):
        require(event in events, f'missing or out of order: {event}\n{first}')
    listings = [line for line in log.splitlines() if line.startswith('shell launcher:')]
    roster = 'shell launcher: Edit Files Install Logs Settings Term cat cp grep ls mkdir pwd shell'
    require(listings == [roster] * 3, log[-3000:])
    require('proc 5: files error -1' in log.splitlines(), log[-3000:])
    for line in ('modern: live RAM drive C', 'modern: session supervisor /Modern/Live.ELF',
                 'shell launch Edit', 'shell launch Term', 'new /live.txt', 'open /live.txt line 1 col 1'):
        require(line in log, log[-3000:])
    require(log.count('saved /live.txt 5 bytes') == 2, log[-3000:])
    # Alt+P, Left wraps to Agent. Then click the same button from the bottom right.
    # Both open the local placeholder without sending a launch or replacing the notice.
    agent = ('\x02sendkey alt-p\n\x02sendkey left\n\n\x01\x02sendkey esc\n'
             + '\x02mouse_move 127 127\n' * 7 + '\x02mouse_move -32 -14\n'
             + '\x02mouse_button 1\n\x02mouse_button 0\n\x01')
    log = boot(eve + edit + agent, 'eve-agent')
    require('new /live.txt' in log and 'open /live.txt' not in log, log[-3000:])
    require(log.splitlines().count('shell focus agent') == 2 and 'shell launch Agent' not in log
            and 'shell notice' not in log, log[-3000:])


def boots(files, tmp):
    for name, data in files.items():
        path = tmp / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(data)
    ram = tmp / 'TempleOS.IMG'
    disk = tmp / 'nvme.img'
    machine = '-accel whpx -cpu host -nic none'

    def medium(path):
        return (machine + f' -drive file={path.relative_to(media.ROOT).as_posix()},format=raw,if=none,id=src,'
                'snapshot=on -device ide-hd,drive=src,bootindex=0')

    base = medium(media.OUTPUT)
    os.environ.update(TOS_RELEASE='1', KERNEL_NVME='qemu', KERNEL_USB='qemu', TOS_QEMU_ARGS=base)
    with disk.open('xb') as f:
        f.truncate(512 << 20)
    menu = '\x05select: waiting for A, E or I\n'
    confirm = 'i\x05select: Confirm with Y\n'
    adam = '\x05Adam serves\n'
    quit_vm = '\x02quit\n'
    source_digest = run_kernel.sha256(media.OUTPUT)

    def boot(keys, shot=None, writes=False):
        before = run_kernel.sha256(disk)
        if shot:
            path = media.TARGET / f'live-{shot}.ppm'
            path.unlink(missing_ok=True)
            keys += f'\x02screendump target/live-{shot}.ppm\n'
        log = run_kernel.run(timeout=180, esp=False, image=str(ram), keys=menu + keys + quit_vm,
                             ready=('select', 0))
        require(all(s in log for s in ('Try Adam', 'Try Eve', 'Install', 'select: waiting for A, E or I'))
                and 'panic' not in log, log[-2000:])
        require(run_kernel.sha256(media.OUTPUT) == source_digest, 'source changed')
        if not writes:
            require(run_kernel.sha256(disk) == before, 'unexpected target write')
        if shot:
            require(path.is_file(), f'missing {shot} screen')
        return log

    log = boot('\x01\x01\x01', 'menu')
    require('starting live' not in log and 'boot profile:' not in log, log[-2000:])
    log = boot('a' + adam, 'adam')
    require('boot profile: compatibility' in log and 'hand-over: live, installer=false' in log
            and 'nvme: skipped for live session' in log, log[-2000:])
    try_eve(boot)
    nvme = (f' -drive file={disk.relative_to(media.ROOT).as_posix()},format=raw,'
            'if=none,id=nv0 -device nvme,serial=ad28,drive=nv0')
    os.environ['TOS_QEMU_ARGS'] = base + nvme
    log = boot(confirm + 'n' + menu)
    require('starting live' not in log, log[-2000:])
    command = (confirm + 'y' + adam + '\x02sendkey ctrl-alt-t\n\x05prompt\n'
               'RawPrint(500,"installed=%d\\n",NVMeInstall());\n\x05install: choose disk\n1')
    with disk.open('r+b') as f:
        f.seek(511)
        f.write(b'X')
    log = boot(command + '\x05installed=0\n')
    require('LBA 0 is not all zero' in log, log[-2000:])
    eve = '\x05proc 1: ready session\n\x01'
    launch = ('e' + eve + '\x02sendkey meta_l-spc\n\x02sendkey down\n\x02sendkey down\n\n'
              '\x05proc 4: Select a blank NVMe disk by number.\n')
    log = boot(launch + '1\x05proc 4: Only a blank disk can be selected.\naey\x01', 'install-refused')
    require('512 MiB  not blank' in log and 'install: done' not in log, log[-2000:])
    with disk.open('r+b') as f:
        f.write(bytes(512))
    command += '\x05install: choose profile\n'
    log = boot(command + 'e\x05install: confirm Eve\nn\x05installed=0\n')
    require('install: refused or failed: cancelled' in log, log[-2000:])
    log = boot(command + 'a\x05install: confirm Adam\ny\x05installed=1\n', 'install-adam', writes=True)
    require('hand-over: live, installer=true' in log and 'install: done' in log, log[-2000:])
    expected = tmp / 'EFI/TOS/PROFILE.TXT'
    expected.write_bytes(b'compatibility\n')
    check.check(disk, tmp / 'EFI/TOS/KERNEL.EFI', ram)
    os.environ['TOS_QEMU_ARGS'] = machine + nvme + ',bootindex=0'
    log = run_kernel.run(timeout=180, esp=False, image=str(ram), keys=adam + quit_vm, ready=('select', 0))
    require('boot profile: compatibility' in log and 'hand-over: slot A,' in log
            and 'Adam serves' in log and 'panic' not in log, log[-2000:])
    # Keep the Adam disk as disk 1. Select disk 2 and verify disk 1 byte for byte.
    other = disk
    digest = run_kernel.sha256(other)
    disk = tmp / 'eve.img'
    with disk.open('xb') as f:
        f.truncate(544 << 20)
    second = (f' -drive file={disk.relative_to(media.ROOT).as_posix()},format=raw,'
              'if=none,id=nv1 -device nvme,serial=ad30,drive=nv1')
    os.environ['TOS_QEMU_ARGS'] = base + nvme + second
    log = boot(launch + '2a\x05proc 4: Install on disk 2 with Adam as default?\n\x02sendkey esc\n\x01')
    require('544 MiB  blank' in log and '512 MiB  not blank' in log, log[-3000:])
    log = boot(launch + '2e\x05proc 4: Install on disk 2 with Eve as default?\n\x01\x02screendump target/live-install-confirm.ppm\n'
               'y\x05proc 4: Installed. Remove live media and reboot.\n\x01', 'install-eve', writes=True)
    require('install: done' in log and run_kernel.sha256(other) == digest, log[-3000:])
    nvme = second
    expected.write_bytes(files['EFI/TOS/PROFILE.TXT'])
    check.check(disk, tmp / 'EFI/TOS/KERNEL.EFI', ram)
    # Boot the installed NVMe alone before disturbing its record for the isolation check.
    os.environ['TOS_QEMU_ARGS'] = machine + nvme + ',bootindex=0'
    installed = media.TARGET / 'installed-eve.ppm'
    installed.unlink(missing_ok=True)
    log = run_kernel.run(timeout=180, esp=False, image=str(ram),
                         keys=eve + '\x02screendump target/installed-eve.ppm\n' + quit_vm, ready=('select', 0))
    require(all(s in log for s in ("the selector's own disk has the layout", 'hand-over: slot A,',
                                   'boot profile: modern', 'nvme: 1 of 6 partitions mounted', 'proc 1: ready session'))
            and 'modern: session supervisor /Modern/Session.ELF' in log and installed.is_file()
            and 'shell apps: AgentPanel' in log.splitlines()
            and 'hand-over: live' not in log and 'live RAM drive' not in log and 'panic' not in log, log[-2000:])
    os.environ['TOS_QEMU_ARGS'] = base + nvme
    # An installed selector would repair this missing record. A live boot must ignore it.
    check.write_record(disk, 0, ['zero'])
    log = boot('e' + eve + 'Edit live.txt\n\x01hello\x02sendkey ctrl-s\n\x01', 'eve')
    require('boot profile: modern' in log and 'hand-over: live, installer=true' in log
            and 'modern: live RAM drive C' in log and 'saved /live.txt 5 bytes' in log
            and 'nvme: 1 of 6 partitions mounted' not in log, log[-2000:])

    # mkrelease strips KERNEL_AHCI. Exercise an explicitly enabled kernel on separate media.
    sata = tmp / 'sata.img'
    fixture.make(fixture.image_path(str(sata)))
    before = run_kernel.sha256(sata)
    dev = tmp / 'dev.img'
    os.environ['KERNEL_AHCI'] = 'qemu'
    arch = 'x86_64-unknown-uefi'
    subprocess.run([run_kernel.cargo(), 'build', '--locked', '--offline', '--release', '--target', arch,
                    '-p', 'kernel', '--features', 'dev-guest-events'], cwd=media.ROOT, check=True)
    with dev.open('xb') as f:
        media.write_disk(f, {
            b'EFI        ': {
                b'BOOT       ': {b'BOOTX64 EFI': files['EFI/BOOT/BOOTX64.EFI']},
                b'TOS        ': {b'KERNEL  EFI': (media.TARGET / arch / 'release/kernel.efi').read_bytes()}},
            b'TEMPLEOSIMG': files['TempleOS.IMG']})
    os.environ['TOS_QEMU_ARGS'] = (
        medium(dev)
        + ' -device ich9-ahci,id=ahci'
        + f' -drive file={sata.relative_to(media.ROOT).as_posix()},format=raw,if=none,id=sata'
        + ' -device ide-hd,drive=sata,bus=ahci.0,serial=ad28sata')
    for keys, installer in [('a', 'false'), (confirm + 'y', 'true')]:
        log = boot(keys + adam)
        require(f'hand-over: live, installer={installer}' in log and 'ahci: skipped for live session' in log
                and 'ahci: admitted' not in log, log[-2000:])
        require(run_kernel.sha256(sata) == before, 'live boot changed the AHCI disk')
        print('live AHCI skipped, installer', installer, 'unchanged SHA-256', before)

    # A debug-only Run.TXT can exercise the raw call as both supervisor and child.
    # Use the same occupied disk. Even a supervisor bypassing the UI cannot write it.
    over = tmp / 'probe/Modern'
    over.mkdir(parents=True)
    subprocess.run([mkimage.RUSTC, *guest_sdk.FLAGS, '-O', '-o', over / 'Probe.ELF',
                    media.ROOT / 'tools/fixtures/ad30/install.rs'], check=True)
    (over / 'Run.TXT').write_bytes(b'/Modern/Probe.ELF\n/Modern/Probe.ELF child\n')
    subprocess.run([run_kernel.cargo(), 'build', '--locked', '--offline', '--target', arch,
                    '-p', 'kernel', '--features', 'dev-guest-events'], cwd=media.ROOT, check=True,
                   env=dict(os.environ, KERNEL_INSTALL_FAULT='flush'))
    probe = tmp / 'probe.img'
    with probe.open('xb') as f:
        media.write_disk(f, {
            b'EFI        ': {
                b'BOOT       ': {b'BOOTX64 EFI': files['EFI/BOOT/BOOTX64.EFI']},
                b'TOS        ': {b'KERNEL  EFI': (media.TARGET / arch / 'debug/kernel.efi').read_bytes()}},
            b'TEMPLEOSIMG': mkimage.build_image([over.parent])})
    # The debug kernel loses the final flush acknowledgement on disk 2.
    # Disk 3 remains readable but the boot-wide latch must prevent another write.
    uncertain, retry = tmp / 'uncertain.img', tmp / 'retry.img'
    devices = medium(probe) + nvme
    for name, path in [('uncertain', uncertain), ('retry', retry)]:
        with path.open('xb') as f:
            f.truncate(512 << 20)
        devices += (f' -drive file={path.relative_to(media.ROOT).as_posix()},format=raw,'
                    f'if=none,id={name} -device nvme,serial={name},drive={name}')
    before = run_kernel.sha256(retry)
    os.environ['TOS_QEMU_ARGS'] = devices
    log = boot('e\x05proc 1: install rights\n')
    require('proc 1: install rights pass' in log and 'LBA 0 is not all zero' in log, log[-3000:])
    require('install: MBR persistence uncertain: simulated lost flush acknowledgement' in log
            and 'install: done' not in log, log[-3000:])
    with uncertain.open('rb') as f:
        require(f.read(512)[510:] == bytes([0x55, 0xaa]), 'missing committed MBR')
    require(run_kernel.sha256(retry) == before, 'second attempt wrote disk 3')
    for line in log.splitlines():
        if line.startswith(('install: MBR persistence uncertain', 'proc 1: install rights')):
            print(line)
    print('protective MBR present, retry refused, disk 3 unchanged SHA-256', before)


if __name__ == '__main__':
    if sys.argv[1:] not in ([], ['--host']):
        raise SystemExit(__doc__)
    source = host()
    if len(sys.argv) == 1:
        with tempfile.TemporaryDirectory(dir=media.TARGET) as directory:
            boots(source, Path(directory))
