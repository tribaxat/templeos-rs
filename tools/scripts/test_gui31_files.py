"""GUI31: install a desktop/developer distribution, exercise Files and inspect stopped disks."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import app_export
import check_install as ci
import redsea_mkiso
import run_kernel
import test_ad7_services as services
import test_distribution as images
import verification
from test_display import ppm
from test_gui27_tasks import key, capture
from test_install import need

OUT = images.dist.ROOT / 'target/gui31'
SOURCE = b'fn main() {}\n'
SAVED = b'//' + SOURCE
STORE = 'EveTrash/GUI68'
TOKEN = f'{zlib.crc32(b"A/src/temp.rs"):08x}'
TRASH = f'{STORE}/T{TOKEN}'
INDEX = f'{STORE}/R{TOKEN}/Path'


def keep_run(label, record, log):
    run = images.dist.ROOT / record['run']
    manifest = json.loads((run / 'run.json').read_text(encoding='utf-8'))
    assert manifest['id'] == run.name and manifest['dir'] == record['run']
    serial = run / 'serial.log'
    assert hashlib.sha256(serial.read_bytes()).hexdigest() == manifest['result']['serial_sha256']
    assert run_kernel.read_log(str(serial)) == log
    for name in ('run.json', 'source.diff'):
        if (run / name).exists():
            shutil.copyfile(run / name, OUT / f'{label}-{name}')


def check_trash(disk, payload, source):
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        app_export.extract(disk, tmp)
        root = Path(tmp) / 'Modern/Files'
        assert (root / STORE / 'Format').read_bytes() == b'Eve Files Trash v1'
        assert (root / INDEX).read_bytes() == b'A/src/temp.rs'
        for name, expected in [(TRASH, payload), ('A/src/temp.rs', source)]:
            path = root / name
            if expected is None:
                assert not path.exists(), name
            else:
                assert path.read_bytes() == expected, name


def check_disk(disk, saved):
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        app_export.extract(disk, tmp)
        root = Path(tmp) / 'Modern/Files/A'
        assert (root / 'main.rs').read_bytes() == SOURCE
        assert (root / 'src/main.rs').read_bytes() == (SAVED if saved else SOURCE)
        assert (root / 'src/temp.rs').exists() != saved
        if not saved:
            assert (root / 'src/temp.rs').read_bytes() == SOURCE
        assert not (root / 'src/src').exists()
        assert not (root / 'extra.rs').exists()
        assert not (root / 'renamed.rs').exists()
        assert not (root / 'backup').exists()
        assert not (root / 'stale.rs').exists()
        assert not (root / 'rollback').exists()
        assert (root.parent / 'B/main.rs').read_bytes() == SOURCE
        assert (root.parent / 'B/temp.rs').read_bytes() == SOURCE


def check_tree(disk, moved, continued=False):
    """Read raw RedSea dot slots as well as extracting the independent byte oracle."""
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        app_export.extract(disk, tmp)
        root = Path(tmp) / 'Modern/Files'
        expected = {f'd{i}/note': bytes([i]) for i in range(8)}

        def contents(folder):
            return {p.relative_to(folder).as_posix(): p.read_bytes()
                    for p in folder.rglob('*') if p.is_file()}

        assert contents(root / 'Large') == {f'n{i}': bytes([i]) for i in range(32)}
        assert contents(root / 'Wide') == expected
        assert contents(root / ('Target/moved' if moved else 'Copy')) == expected
        assert not (root / ('Copy' if moved else 'Target/moved')).exists()
        assert not (root / 'Target/refused').exists()
        assert not (root / 'Target/t0/empty').exists()
        assert not (root / 'LongerName').exists()
        assert contents(root / 'Target/t0') == ({'proof': bytes([0])} if continued else {})

    with disk.open('rb') as f:
        start = ci.parts_ok(f, disk.stat().st_size // 512)[4][1]

        def block(clus):
            f.seek(clus * 512)
            return f.read(512)

        def directories(clus, parent=None):
            first = block(clus)
            here, size = struct.unpack_from('<qq', first, 40)
            assert here == clus and 0 < size <= 512 * 512 and size % 512 == 0
            if parent is not None:
                assert first[66:69] == b'..\0'
                assert struct.unpack_from('<q', first, 104)[0] == parent
            f.seek(clus * 512)
            data = f.read(size)
            result = {}
            for pos in range(128, size, 64):
                flags, name, child, extent = struct.unpack_from('<H38sqq', data, pos)
                if not name[0]:
                    break
                if flags & 0x110 == 0x10:
                    name = name.split(b'\0', 1)[0]
                    assert name not in result
                    assert struct.unpack_from('<qq', block(child), 40) == (child, extent)
                    result[name] = child
            return result

        root, = struct.unpack_from('<q', block(start), 24)
        files = directories(directories(root)[b'Modern'])[b'Files']
        projects = directories(files)
        target = projects[b'Target']
        children = directories(target, files)
        assert set(children) == {f't{i}'.encode() for i in range(5)} | ({b'moved'} if moved else set())
        for i in range(5):
            assert not directories(children[f't{i}'.encode()], target)
        for tree, parent in [(projects[b'Wide'], files),
                             (children[b'moved'], target) if moved else (projects[b'Copy'], files)]:
            subs = directories(tree, parent)
            assert len(subs) == 8
            for sub in subs.values():
                assert not directories(sub, tree)
        return target


def rollback(tmp, after):
    """Cut a wide move before or after the durable header on independent copies of scale 2's final disk.

    Returns two pool cases that follow `after`: the trash moves and the wide moves, each on its own disk."""
    services.OUT = tmp
    services.SRC = 'tools/fixtures/gui31/'
    services.IMAGES = [('Controls.ELF', 'controls.rs', '')]
    services.build()
    modes = {}
    for i, mode in enumerate(('prepare-trash', TRASH, 'replay', 'setup', '')):
        modes[mode] = Path(tmp) / f'mode{i}.IMG'
        shutil.copyfile(services.image(mode), modes[mode])

    def boot(disk, label, mode='', fault=None):
        record = {}
        # As services.boot, with this boot's disk and fault, without changing os.environ. Only the development
        # kernel accepts the AD7 fixture's Run.TXT.
        env = dict.fromkeys(('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_USB', 'KERNEL_AD5'))
        env.update(KERNEL_NVME='qemu', KERNEL_JOURNAL_FAULT=fault, TOS_RELEASE='0')
        drive = f' -drive file={disk.as_posix()},format=raw,if=none,id=nv0 -device nvme,serial=ad7svc0,drive=nv0'
        log = run_kernel.run(keys=None, timeout=180, record=record, image=str(modes[mode]),
                             boot_profile=b'modern\n', ready=('modern', 1),
                             qemu_args='-accel whpx -cpu host -nic none' + drive, build_env=env)
        keep_run(label, record, log)
        (OUT / f'{label}.log').write_text(log, encoding='utf-8', newline='\n')
        need(log, 'nvme: 1 of 6 partitions mounted')
        return log

    def trash():
        disk, baseline = OUT / 'rollback-trash.img', Path(tmp) / 'baseline-trash.img'
        shutil.copyfile(OUT / 'files2.img', disk)
        need(boot(disk, 'prepare-trash', 'prepare-trash'), 'gui68 ready', 'proc 1 exit 0')
        check_trash(disk, None, SOURCE)
        shutil.copyfile(disk, baseline)
        # Exhaust the RedSea allocation bitmap on this stopped disposable copy only.
        with disk.open('r+b') as f:
            (_, start, end), (_, journal, _) = ci.parts_ok(f, disk.stat().st_size // 512)[-2:]
            offset, blocks, _, bitmap = struct.unpack_from('<qqqq', ci.read_blocks(f, start, 1), 8)
            assert (offset, blocks) == (start, end - start + 1) and 0 < bitmap < blocks
            assert ci.journal_header(f, journal) == bytes(512)
            f.seek((start + 1) * 512)
            f.write(bytes([255]) * (bitmap * 512))
        need(boot(disk, 'trash-full', TRASH), 'drive C has no run of', 'gui68 commit refused', 'proc 1 exit 0')
        check_trash(disk, None, SOURCE)
        for fault in ('io', 'data', 'commit'):
            shutil.copyfile(baseline, disk)
            log = boot(disk, f'trash-{fault}', TRASH, fault)
            need(log, 'gui68 guarded move')
            if fault == 'io':
                need(log, 'gui68 commit refused', 'drive read-only for this boot', 'proc 1 exit 0')
            else:
                need(log, f'journal: fault {fault} stops the machine')
            replay = boot(disk, f'trash-replay-{fault}', 'replay')
            need(replay, 'gui31 mounted', 'proc 1 exit 0')
            committed = fault == 'commit'
            check_trash(disk, SOURCE if committed else None, None if committed else SOURCE)
            print(f'ok trash {fault}: exactly one copy after restart')

    def moves():
        disk, baseline = OUT / 'rollback.img', Path(tmp) / 'baseline.img'
        shutil.copyfile(OUT / 'files2.img', disk)
        need(boot(disk, 'setup', 'setup'), 'gui31 missing parents and short listing passed',
             'gui31 wide copy and limit passed', 'proc 1 exit 0')
        old = check_tree(disk, False)
        shutil.copyfile(disk, baseline)
        for fault in (None, 'io', 'data', 'commit'):
            shutil.copyfile(baseline, disk)
            log = boot(disk, fault or 'success', fault=fault)
            need(log, 'gui31 requests passed')
            if fault is None:
                need(log, 'gui31 moved and wrote through relocated parent', 'proc 1 exit 0')
            elif fault == 'io':
                need(log, 'journal: fault io fails a write', 'drive read-only for this boot',
                     'gui31 commit refused', 'proc 1 exit 0')
            else:
                need(log, f'journal: fault {fault} stops the machine')
                replay = boot(disk, f'replay-{fault}', 'replay')
                need(replay, 'gui31 mounted', 'proc 1 exit 0')
                counts = re.findall(r'replayed (\d+) blocks', replay)
                assert len(counts) == 1 and (int(counts[0]) > 0) == (fault == 'commit')
            moved = fault in (None, 'commit')
            assert (check_tree(disk, moved, continued=fault is None) != old) == moved
            check_disk(disk, True)
            print(f'ok {fault}: source, destination, parent links and bytes')

    return [('rollback trash', trash, after), ('rollback moves', moves, after)]


def capacity_disk(disk):
    """On a stopped test copy, leave exactly two slots for a record and payload."""
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        app_export.extract(disk, tmp)
        tree = redsea_mkiso.scan(tmp)
    files = dict(dict(tree)['Modern'])['Files']
    dict(files)['A'].append(('next', b'keep'))
    store = dict(dict(files)['EveTrash'])['GUI68']
    assert {name for name, _ in store} == {'Format', 'R' + TOKEN, 'T' + TOKEN}
    store.extend((f'R{i:08x}', b'') for i in range(4091 - len(store)))
    assert redsea_mkiso.dir_blks(store) == 512
    with disk.open('r+b') as f:
        (_, start, end), (_, journal, _) = ci.parts_ok(f, disk.stat().st_size // 512)[-2:]
        assert ci.journal_header(f, journal) == bytes(512)
        blocks = end - start + 1
        # The ISO builder rounds up to four blocks. Leave the last partial
        # group free and retain the original partition's exact sector count.
        bitmap = (blocks + 4095) // 4096
        free = blocks - (end + 1) % 4 - 1 - bitmap - redsea_mkiso.tree_blks(tree)
        assert free > 0
        raw, _ = redsea_mkiso.build_volume(tree, start, free)
        assert len(raw) == (blocks - (end + 1) % 4) * 512
        assert struct.unpack_from('<q', raw, 32)[0] == bitmap
        f.seek(start * 512)
        f.write(raw[:16] + struct.pack('<q', blocks) + raw[24:])


def scenario(directory):
    """The Files boots at both scales as pool cases, in the order they ran one after another. The boots of one
    scale share its disk, so each case follows the one that left the disk it starts from; a fork onto another
    disk copies it at the end of the case it follows."""
    OUT.mkdir(parents=True, exist_ok=True)
    launch = (key('meta_l-spc') + '\x01Files' + key('ret') + '\x05proc 1: launch Files\n\x01' + key('ret') + '\x01')
    base = 'target/install/distribution.img'
    args = os.environ['TOS_QEMU_ARGS']
    cases = []
    for scale, size in [(1, (1280, 800)), (2, (1920, 1080))]:
        cases += scale_cases(scale, size, launch, base, args)
    return cases


def scale_cases(scale, size, launch, base, args):
    disk = OUT / f'files{scale}.img'
    full = OUT / 'capacity.img'
    fork = OUT / f'competitor{scale}.img'
    table = OUT / f'browse{scale}.ppm'
    confirm = OUT / f'confirm{scale}.ppm'
    trash = OUT / f'trash{scale}.ppm'
    purge = OUT / f'purge{scale}.ppm'
    nested = launch + key('down') + key('ret') + '\x01'
    accept = 'd\x01' + key('shift-tab') + key('ret') + '\x01'
    name = f'{size[0]}x{size[1]}'

    def mkdir(path, pid=4):
        # images.boot verifies proof.txt. With file input the shell queues
        # the next command even while it drains mkdir after the child exits.
        return f'mkdir {path} < proof.txt\n\x05proc {pid} exit 0\n'

    def done(line, pid=4):
        # A busy host lets the guest fall many keys behind. Later keys, screenshots and the quit wait for
        # what the Files process logs, so they never reach a screen that is not there yet.
        return f'\x05proc {pid}: files {line}\n'

    def boot(stage, keys, on=disk):
        record = {}
        log = run_kernel.run(timeout=180, esp=False, ready=('proc 1: ready session', 1), record=record,
                             keys='\x01' + keys + '\x01\x02quit\n', qemu_args=args.replace(base, on.as_posix()))
        keep_run(f'{stage}{scale}', record, log)
        (OUT / f'{stage}{scale}.log').write_text(log, encoding='utf-8', newline='\n')
        need(log, 'select: starting slot A', f'scale {scale},', 'proc 1: launch Files',
             'files list /A ')
        assert not any(s in log for s in ('app install:', 'panic', 'halted', ' fault ', 'draw failed'))
        return log

    def first():
        shutil.copyfile(base, disk)
        if scale == 2:
            images.scale_two(disk)
        for shot in (table, confirm):
            shot.unlink(missing_ok=True)
        # The selected new directory cannot be copied or moved inside itself.
        # Cut power with an unsubmitted rename after cancelling deletion.
        log = boot('cancel', mkdir('A') + 'echo old > A/main.rs\n\x01' + launch
                   + key('alt-tab') + "\x01echo 'fn main() {}' > A/main.rs\n\x01"
                   + key('alt-tab') + '\x01rstale.rs\nf'
                   + 'nsrc\ncsrc/src\nmsrc/src\n' + done('m A/src -> A/src/src -8', 5) + key('up')
                   + 'c../escape\ncsrc/main.rs\ncsrc/main.rs\ncextra.rs\nrrenamed.rs\nmsrc/temp.rs\n'
                   + done('m A/renamed.rs -> A/src/temp.rs 0', 5)
                   + key('down') + 'cbackup\nm/B\n' + done('m A/backup -> B 0', 5)
                   + key('down') + key('ret') + done('list /A/src 2', 5) + capture(table)
                   + 'p\x05win 3 at \n' + key('esc') + '\x05win 3 closed\n\x01'
                   + key('down') + 'd\x05win 4 at \n' + capture(confirm)
                   + key('ret') + done('cancel A/src/temp.rs', 5) + '\x01rinterrupted')
        need(log, 'files list /A 1', 'files c A/src -> A/src/src -8', 'files m A/src -> A/src/src -8',
             'files c A/main.rs -> A/../escape -8', 'files c A/main.rs -> A/src/main.rs -11',
             'files r A/extra.rs -> A/renamed.rs 0', 'files m A/renamed.rs -> A/src/temp.rs 0',
             'files properties A/src/main.rs 13 bytes', 'files cancel A/src/temp.rs')
        assert 'files d ' not in log
        assert re.search(r'files properties A/src/main\.rs 13 bytes \d{4}-\d{2}-\d{2}', log)
        assert log.index('files error -11') < log.index('files n A/main.rs')
        need(log, 'files c A/src -> A/backup 0', 'files m A/backup -> B 0')
        for shot in (table, confirm):
            assert ppm(shot)[:2] == size
        check_disk(disk, False)
        for shot in (trash, purge):
            shot.unlink(missing_ok=True)
        log = boot('trash', launch + 'nempty\nd\x01' + key('ret') + done('cancel A/empty') + '\x01' + accept
                   + done('d A/empty ->  0') + key('down') + accept + done('d A/src ->  -11')
                   + 't' + done(f'list /{STORE} 0') + '\x01' + key('backspace') + '\x01'
                   + key('down') + key('ret') + '\x01' + key('down') + accept
                   + done(f'd A/src/temp.rs -> {TRASH} 0') + 't' + done(f'list /{STORE} 1') + capture(trash))
        need(log, 'files cancel A/empty', 'files d A/empty ->  0', 'files d A/src ->  -11',
             f'files list /{STORE} 0', f'files d A/src/temp.rs -> {TRASH} 0', f'files list /{STORE} 1')
        check_trash(disk, SOURCE, None)
        if scale == 1:
            shutil.copyfile(disk, full)
            capacity_disk(full)

    def capacity():
        last = f'{zlib.crc32(b"A/main.rs"):08x}'
        select_old = key('down') if last < TOKEN else ''
        log = boot('capacity', launch + accept + done(f'd A/main.rs -> {STORE}/T{last} 0')
                   + accept + done('error -5') + 't' + done(f'list /{STORE} 2') + '\x01' + select_old
                   + key('ret') + done(f'o {TRASH} -> A/src/temp.rs 0'), on=full)
        need(log, f'files d A/main.rs -> {STORE}/T{last} 0', 'files error -5',
             f'files list /{STORE} 2', f'files o {TRASH} -> A/src/temp.rs 0')
        with tempfile.TemporaryDirectory(dir=OUT) as tmp:
            app_export.extract(full, tmp)
            root = Path(tmp) / 'Modern/Files'
            assert (root / 'A/src/temp.rs').read_bytes() == SOURCE
            assert (root / 'A/next').read_bytes() == b'keep'
            assert (root / STORE / f'T{last}').read_bytes() == SOURCE
            assert not (root / TRASH).exists() and not (root / 'A/main.rs').exists()

    def conflict():
        log = boot('conflict', 'echo occupied > A/src/temp.rs\n\x01' + nested + 't\x01'
                   + key('ret') + done(f'o {TRASH} -> A/src/temp.rs -11') + '\x01d' + capture(purge)
                   + key('ret') + done(f'cancel {TRASH}'))
        need(log, f'files o {TRASH} -> A/src/temp.rs -11', f'files cancel {TRASH}')
        check_trash(disk, SOURCE, b'occupied\n')
        for shot in (trash, purge):
            assert ppm(shot)[:2] == size
        shutil.copyfile(disk, fork)

    def purged():
        log = boot('purge', nested + 't\x01' + accept + done(f'd {TRASH} ->  0'), on=fork)
        need(log, f'files d {TRASH} ->  0')
        check_trash(fork, None, b'occupied\n')

    def rest():
        log = boot('restore', nested + key('down') + 'rkept.rs\nt\x01' + key('ret')
                   + done(f'o {TRASH} -> A/src/temp.rs 0'))
        need(log, f'files o {TRASH} -> A/src/temp.rs 0')
        check_trash(disk, None, SOURCE)
        check_disk(disk, False)
        log = boot('save', nested + key('down') * 2 + accept + 't\x01' + accept
                   + done(f'd {TRASH} ->  0') + key('backspace') + '\x01' + key('down')
                   + '\x01' + key('ret') + '\x01//' + key('ctrl-s'))
        need(log, f'files d {TRASH} ->  0', 'saved /A/src/main.rs 15 bytes')
        check_trash(disk, None, None)
        check_disk(disk, True)
        for result in (log, boot('reopen', nested + key('down') + key('ret'))):
            need(result, 'shell open Edit A/src/main.rs', 'proc 1: launch Edit A/src/main.rs',
                 'open /A/src/main.rs line 1 col 1', 'title /A/src/main.rs - Edit')
        check_disk(disk, True)
        if scale == 1:
            # Exercise a managed root as an ordinary selection and destination.
            with tempfile.TemporaryDirectory(dir=OUT) as tmp:
                app_export.extract(disk, tmp)
                root = Path(tmp) / 'Modern/Files'
                position = sorted(p.name for p in root.iterdir()).index('EveTrash')
            log = boot('guards', launch + 'm/EveTrash/GUI68/intruder\n' + key('backspace')
                       + key('down') * position + 'rdisplaced\nm/moved\n' + key('ret'))
            assert log.count('files error -100') == 4, log[-1600:]
            check_trash(disk, None, None)
            check_disk(disk, True)

            # Restore an exact 75-byte path with two maximum-length components.
            folder, leaf = 'A' * 37, '_' * 37
            long = folder + '/' + leaf
            log = boot('long', mkdir(folder) + f'echo wide > {long}\n\x01' + launch
                       + key('backspace') + key('down') + key('ret') + '\x01'
                       + accept + done(f'd {long} -> {STORE}/T', 5) + 't\x01' + key('ret') + done('o ', 5))
            need(log, f'files d {long} -> {STORE}/T', f' -> {long} 0')
            with tempfile.TemporaryDirectory(dir=OUT) as tmp:
                app_export.extract(disk, tmp)
                assert (Path(tmp) / 'Modern/Files' / long).read_bytes() == b'wide\n'

            # Bad metadata must never authorize a move or a permanent deletion.
            log = boot('malformed', f'echo broken > {INDEX}\n\x01echo keep > {TRASH}\n\x01'
                       + launch + 't\x01' + key('ret') + '\x01d')
            assert log.count('files error -101') == 2, log[-1600:]
            with tempfile.TemporaryDirectory(dir=OUT) as tmp:
                app_export.extract(disk, tmp)
                root = Path(tmp) / 'Modern/Files'
                assert (root / TRASH).read_bytes() == b'keep\n'
                assert not (root / 'A/src/temp.rs').exists()
        else:
            print(f'ok {size}: Files, cancel, delete, registered open, save, reboot and retained bytes')

    def collision():
        other = OUT / 'collision.img'
        shutil.copyfile(base, other)
        with tempfile.TemporaryDirectory(dir=OUT) as tmp:
            app_export.extract(other, tmp)
            names_in_root = [p.name for p in (Path(tmp) / 'Modern/Files').iterdir()]
            position = sorted(names_in_root + ['A', 'EveTrash']).index('EveTrash')
        log = boot('collision', mkdir('A') + 'echo original > A/item\n\x01'
                   + mkdir('EveTrash', 5) + mkdir(STORE, 6) + 'echo private > EveTrash/GUI68/notes.txt\n\x01'
                   + launch + 't\x01' + accept + key('backspace') + key('down') * position
                   + 'rdisplaced\nm/moved\n' + key('ret') + '\x01' + key('ret')
                   + '\x01p' + done(f'properties {STORE}/notes.txt', 7) + '\x05win 4 at \n' + key('esc')
                   + '\x05win 4 closed\n\x01c/A/notes.txt\n' + done(f'c {STORE}/notes.txt -> A/notes.txt 0', 7)
                   + key('ret') + f'\x05shell open Edit {STORE}/notes.txt\n', on=other)
        assert log.count('files error -100') == 4, log[-1600:]
        need(log, 'files list /A 1', f'files properties {STORE}/notes.txt', f'files c {STORE}/notes.txt -> A/notes.txt 0',
             f'shell open Edit {STORE}/notes.txt')
        with tempfile.TemporaryDirectory(dir=OUT) as tmp:
            app_export.extract(other, tmp)
            root = Path(tmp) / 'Modern/Files'
            assert (root / 'A/item').read_bytes() == b'original\n'
            assert (root / STORE / 'notes.txt').read_bytes() == b'private\n'
            assert (root / 'A/notes.txt').read_bytes() == b'private\n'
            assert not (root / STORE / 'Format').exists()
        print(f'ok {size}: Files, cancel, delete, registered open, save, reboot and retained bytes')

    cases = [(f'{name} first', first)]
    if scale == 1:
        cases.append((f'{name} capacity', capacity, f'{name} first'))
    cases += [(f'{name} conflict', conflict, f'{name} first'), (f'{name} purge', purged, f'{name} conflict'),
              (f'{name} rest', rest, f'{name} conflict')]
    if scale == 1:
        cases.append((f'{name} collision', collision))
    return cases


if __name__ == '__main__':
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=images.dist.ROOT / 'target') as tmp:
        host = OUT / 'gui68.exe'
        subprocess.run(['rustc', '--edition=2024', '--test', images.dist.ROOT / 'tools/apps/file_manager.rs',
                        '-o', host], check=True)
        subprocess.run([host, 'trash_paths'], check=True)
        if len(sys.argv) == 1:
            directory = Path(tmp)
            tree = Path(os.environ.get('TOS_TREE') or images.dist.ROOT / 'extracted/TempleOS')
            images.dist.produce('desktop', directory, tree)
        else:
            directory = Path(sys.argv[1]).resolve()
        images.boot(directory)
        with tempfile.TemporaryDirectory(dir=OUT) as fixture:
            cases = scenario(directory)
            verification.boots(cases + rollback(fixture, cases[-1][0]), stop=run_kernel.STOP.set)
