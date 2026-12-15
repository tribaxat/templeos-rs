"""#641. Follow one disposable NVMe from the live selector through installed Eve."""
import datetime
import hashlib
import json
import re
import stat
from contextlib import contextmanager
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_ad20_release as x
from test_ad20_release import (BROKEN, CHECK, P, REFUSE, W, close, confirm, done,
                               key, launch_yes, launcher, new, panel)
from test_release import media, require
import distribution as dist
from test_display import ppm

ad = x.ad
ROOT = x.ROOT
OUT = Path('target/preview')
DISK = OUT / 'disk.img'
RAM = OUT / 'TempleOS.IMG'
SDK = Path(x.SDK)
BASE = '-accel whpx -cpu host -nic none'
SOURCE = f' -drive file={media.OUTPUT.relative_to(ROOT).as_posix()},format=raw,if=none,id=src,snapshot=on -device ide-hd,drive=src,bootindex=0'
NVME = f' -drive file={DISK.as_posix()},format=raw,if=none,id=nv0 -device nvme,serial=prod0,drive=nv0'
WAIT = lambda line: '\x05' + line + '\n'


def capture(name):
    return f'\x01\x02screendump {OUT.as_posix()}/{name}.ppm\n'


STOCK = ['stock-' + s for s in ('live-adam', 'live-eve', 'install', 'default', 'alternate')]
AD20 = ['refusal', 'create', 'reboot', 'update-1', 'update-2', 'fault', 'offline']
SLOT = 'session_test_ca-session_trace'
GUI = ['terminal', 'history', 'edit', 'settings', 'logs', 'tasks', 'reopen', 'read-settings']
TRIAL = ['update-1', 'update-2']
SEEDS = ['seed', 'colour']
WRITES = [SLOT, 'arm-b', 'desktop']
ORDER = STOCK + ['seed', SLOT] + AD20[:3] + ['arm-b'] + AD20[3:] + ['colour', 'desktop'] + GUI
APPS = sorted(set('Agent AgentPanel App Find build wasi Probe Spin'.split() +
                  ' '.join(dist.DESKTOP.values()).split()) - {'Tasks'})
CHAIN = OUT / 'chain.json'
# The accepted #641 recording predates explicit retry. Only its verified
# --check pin and original source revision may replay the earlier sequence.
PRE_GUI58 = ('9031ad28c1ae955f9c81ecdb7599a7afc499b896',
             '2f3a2f5f68b3bf4aaa13175db5895d2be8044449a6c4ad3c214e3611ad28bd31')
RUNS = Path(ad.run_kernel.RUNS)
SIZE = 512 << 20
BLANK = '9acca8e8c22201155389f65abbf6bc9723edc7384ead80503839f49dcc56d767'
STOCK_FILES = ('EFI/BOOT/BOOTX64.EFI', 'EFI/TOS/KERNEL.EFI', 'EFI/TOS/PROFILE.TXT',
               'Fonts/Sans.TTF', 'Fonts/Mono.TTF', 'TempleOS.IMG')
HASH = ad.run_kernel.sha256


def local(path, directory=False):
    # No manifest-supplied path is used as a filename. Check existing parents
    # too, including dangling links, junctions and hard-linked output files.
    path = Path(path)
    require(not path.is_absolute() and '..' not in path.parts and path.parts[0] == 'target', 'outside target')
    for item in [*reversed(path.parents), path]:
        if item == Path('.'):
            continue
        if os.path.lexists(item):
            st = item.lstat()
            require(not getattr(st, 'st_file_attributes', 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
                    and item.resolve() == ROOT / item and not item.is_symlink(), f'redirected {item}')
            if item != path or directory:
                require(stat.S_ISDIR(st.st_mode), f'not a directory {item}')
            else:
                require(stat.S_ISREG(st.st_mode) and st.st_nlink == 1, f'not a private file {item}')
    return path


def safe_tree():
    local(RUNS, True)
    if not local(OUT, True).exists():
        return
    for base, dirs, files in os.walk(local(OUT, True), onerror=lambda e: sys.exit(str(e))):
        for name in dirs:
            local(Path(base) / name, True)
        for name in files:
            local(Path(base) / name)


@contextmanager
def writer(path=Path('target/preview.lock')):
    with local(path).open('a+b') as lock:
        try:
            if os.name == 'nt':
                import msvcrt
                lock.seek(0)
                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as exc:
            raise SystemExit('preview already running') from exc
        yield


def snapshot(disk=None):
    disk = DISK if disk is None else disk
    with local(disk).open('rb') as f:
        st = os.fstat(f.fileno())
        digest = hashlib.file_digest(f, 'sha256').hexdigest()
        end = os.fstat(f.fileno())
        require(os.path.samestat(end, disk.stat()) and st.st_size == end.st_size
                and st.st_mtime_ns == end.st_mtime_ns, 'disk changed during hash')
        return [st.st_dev, st.st_ino, st.st_size], digest


def check_disk(record, expected):
    require(snapshot() == (record['disk'], expected), 'NVMe continuity lost')


def save(record):
    with tempfile.NamedTemporaryFile('w', dir=local(OUT, True), delete=False, newline='\n') as f:
        json.dump(record, f, indent=2)
        f.write('\n')
        f.flush()
        os.fsync(f.fileno())
    Path(f.name).replace(local(CHAIN))


def run_dir(name):
    require(re.fullmatch(r'[0-9]{8}-[0-9]{6}-[0-9]+-[0-9]+', name), 'invalid run id')
    return local(RUNS / name, True)


def unused(path):
    require(not os.path.lexists(local(path)), f'pre-existing output {path}')


def reserve_run(stamp=None):
    # Reserve the run root, not just its ESP leaf. An existing root can
    # contain redirected source.diff, run.json or serial.log destinations.
    local(RUNS, True).mkdir(exist_ok=True)
    stamp = stamp or datetime.datetime.now().strftime('%Y%m%d-%H%M%S')
    for index in range(1000):
        run = run_dir(f'{stamp}-{os.getpid()}-{index}')
        try:
            run.mkdir()
        except FileExistsError:
            continue
        (run / 'esp/EFI/BOOT').mkdir(parents=True)
        return run
    raise SystemExit('no fresh preview run directory')


def profile(port):
    require(type(port) is int and 0 < port < 65536, 'invalid port')
    return f'model 10.0.2.2 {port} tls.test {ad.ad15.MODEL}\n'


def hashes(paths):
    return {p.as_posix(): HASH(local(p)) for p in paths}


def checkpoint(record):
    require(set(record) == {'revision', 'disk', 'inputs', 'port', 'steps'}, 'unfinished or invalid checkpoint')
    require(len(record['disk']) == 3 and record['disk'][2] == SIZE and record['disk'][1], 'bad disk identity')
    profile(record['port'])
    steps = record['steps']
    require([s['stage'] for s in steps] == ORDER[:len(steps)], 'missing or reordered stage')
    digest = BLANK
    for row in steps:
        require(row['before'] == digest and re.fullmatch('[0-9a-f]{64}', row['after']), 'broken disk chain')
        digest = row['after']
        if row['stage'] in STOCK[:2]:
            require(digest == BLANK, 'live boot wrote target')
    return digest


def source(revision):
    require(re.fullmatch('[0-9a-f]{40}', revision) and revision == ad.git('rev-parse', 'HEAD')
            and not ad.git('status', '--porcelain'), 'expected clean original revision')


def inputs():
    return hashes([media.OUTPUT.relative_to(ROOT), SDK, *(OUT / p for p in STOCK_FILES)])


def check_inputs(record, row):
    require(inputs() == record['inputs'], 'release or SDK changed at handoff')
    if row['stage'] in WRITES:
        require(hashes(slot_files(row['stage'])) == row['files'], 'slot inputs changed at handoff')
    # Later payloads reuse the network kernel built for the first slot.
    if len(record['steps']) > ORDER.index(SLOT):
        kernel = OUT / 'K.efi'
        expected = record['steps'][ORDER.index(SLOT)]['files'][kernel.as_posix()]
        require(HASH(local(kernel)) == expected, 'changed release kernel')


def screens(stage):
    if stage in STOCK + GUI:
        names = [stage] + {'edit': ['edit-files'], 'reopen': ['reopen-files'], 'tasks': ['hung']}.get(stage, [])
    else:
        names = {'create': ['created'], 'fault': ['repaired']}.get(stage, [])
    return [OUT / (name + '.ppm') for name in names]


def boot_args(stage):
    if stage in STOCK:
        return BASE + [SOURCE, SOURCE, SOURCE + NVME, NVME + ',bootindex=0',
                       NVME + ',bootindex=0'][STOCK.index(stage)]
    if stage in AD20:
        return ad.QEMU + ad.DRIVE.format(sdk=x.SDK).replace('drive=nv0', 'drive=nv0,bootindex=0')
    return BASE + NVME + ('' if stage in SEEDS else ',bootindex=0')


def qemu(stage, run):
    rk = ad.run_kernel
    directory = run.as_posix()
    args = [os.path.join(rk.QEMU_DIR, 'qemu-system-x86_64'), '-m', '2048', *boot_args(stage).split(),
            '-drive', f'if=pflash,format=raw,readonly=on,file={rk.CODE}',
            '-drive', f'if=pflash,format=raw,file={directory}/ovmf-vars.fd']
    if stage in SEEDS:
        args += ['-drive', f'format=raw,file=fat:rw:{directory}/esp']
    return args + ['-serial', f'file:{directory}/serial.log', '-display', 'none', '-monitor', 'stdio',
                   '-no-reboot', '-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04']


def keys_for(stage, *, historical_refusal=False):
    if stage in SEEDS + TRIAL:
        return None
    if stage in GUI:
        return '\x01' + gui_keys(stage, APPS) + capture(stage) + x.quit_vm
    if stage in STOCK:
        menu = WAIT('select: waiting for A, E or I')
        eve, adam = WAIT('proc 1: ready session'), WAIT('Adam serves')
        return [menu + 'a' + adam, menu + 'e' + eve + '\x01Edit live.txt\n\x01hello' + key('ctrl-s'),
                menu + 'e' + eve + '\x01' + key('meta_l-spc') + key('down') * 2 + '\n'
                + WAIT('proc 4: Select a blank NVMe disk by number.') + '1e'
                + WAIT('proc 4: Install on disk 1 with Eve as default?') + 'y'
                + WAIT('proc 4: Installed. Remove live media and reboot.'), eve,
                WAIT('select: any key opens the menu') + ' ' + WAIT('select: menu: [r] Restart') + 'c' + adam
                ][STOCK.index(stage)] + capture(stage) + '\x02quit\n'
    retry = '' if historical_refusal else W(P + 'work waiting request refused') + 'retry\n' + W(P + 'request retry')
    stages = {
        'refusal': panel + '\x01' + key('ctrl-i') + W('panel session state') + '\x01'
                   + key('ctrl-i') + W('panel session state') + 'previous Missing\n' + W('panel previous failed')
                   + 'restore Missing\n' + W('panel source restore failed')
                   + 'new Check\n' + W(P + 'work waiting no task yet') + REFUSE + '\n' + W('panel confirm? Check') + '\x01n'
                   + W(P + 'result 1 refused') + retry + W('panel confirm? Check') + key('ctrl-c')
                   + W(P + 'work cancelled') + close,
        'create': new('Find') + ad.CREATE + '\n' + confirm('Find') + launch_yes('Find') + done + '\x01' + ad.shot('created')
                  + close + launcher(2, 'Find') + panel + 'new Find\n' + W('panel Create failed')
                  + 'export Find\n' + W('panel exported Find.XFILE') + close,
        'reboot': launcher(2, 'Find') + ad.RESUME + launcher(2, 'Find') + ad.FAIL + '\n'
                  + confirm('Find') + W(P + 'work waiting')
                  + close + panel + 'previous Find\n' + W('panel version 1 active; restored Find revision 1')
                  + 'Find\n' + W(P + 'resume Find') + CHECK + '\n' + W(P + '| notes.txt:2: the needle is here')
                  + W(P + 'work waiting') + close,
        'fault': new('Fix') + BROKEN + '\n' + confirm('Fix') + W(P + 'work waiting') + close
                 + launcher(2, 'App') + panel + 'Fix\n' + W(P + 'resume Fix') + ad.ad25.PROMPT + '\n'
                 + confirm('Fix') + launch_yes('App') + done + '\x01' + ad.shot('repaired') + close,
        'offline': ad.RESUME + ad.OFFLINE + '\n' + W(P + 'work incomplete model error') + close
                   + launcher(3, 'Find') + ad.RESUME + 'continue\n' + confirm('Find') + launch_yes('Find') + done + close,
    }
    return stages[stage] + x.quit_vm


def gui_keys(stage, apps):
    def launch(name):
        return key('meta_l-spc') + '\x01' + key('down') * apps.index(name) + key('ret') + W('launch ' + name)

    def term(line):
        return WAIT('proc 4: term ' + line)

    if stage in ('terminal', 'history'):
        start = 'Term log\n' + term('shell started')
        if stage == 'history':
            return start + key('up') * 2 + '\n' + term('out persisted')
        return (start + 'echo prompt\n' + term('out / $ echo prompt')
                + 'mkdir A\n\x01mkdir A/src\n\x01cd A/src\n' + "echo 'fn main() {}' >main.rs\n"
                + term('out /A/src $ echo') + 'cat ma' + key('tab') + '\n' + term('out fn main() {}')
                + 'ec' + key('tab') + ' completed\n' + term('out completed')
                + 'clear\n' + term('cleared') + 'ps\n' + term('out PID NAME')
                + 'kill 1\n' + term('err shell: kill: permission denied')
                + 'cat /colour' + key('up') + key('down') + '\n' + term('out GREENREADY plain')
                + 'echo persisted\n' + term('out persisted'))
    if stage in ('edit', 'reopen'):
        browse = (launch('Files') + '\x01' + key('ret') + WAIT('proc 4: files list /A ')
                  + key('ret') + WAIT('proc 4: files list /A/src ') + capture(stage + '-files')
                  + key('ret') + WAIT('proc 5: open /A/src/main.rs line 1 col 1'))
        return browse if stage == 'reopen' else browse + '\x01//' + key('ctrl-s') + WAIT('proc 5: saved /A/src/main.rs 15 bytes')
    if stage in ('settings', 'read-settings'):
        start = launch('Settings')
        if stage == 'read-settings':
            return start + WAIT('proc 4: settings stored Some(330)')
        return (start + WAIT('proc 4: settings stored Some(0)') + key('tab') + '\x01+15:00\n'
                + WAIT('proc 4: settings write -8 stored Some(0)') + key('ctrl-a') + '+5:30\n'
                + WAIT('proc 4: settings write 0 stored Some(330)'))
    if stage == 'logs':
        return (launch('Probe') + WAIT('proc 5: logs page 1 matches 1') + key('esc')
                + WAIT('proc 4 fault 6 ') + launch('Logs') + WAIT('proc 6: logs page 1 matches ')
                + 'fault' + WAIT('proc 6: logs page 1 matches 1'))
    require(stage == 'tasks', 'unknown GUI step')
    return (launch('Spin') + WAIT('proc 4: spin spinning') + key('meta_l-w') + WAIT('win not responding ')
            + key('ctrl-shift-esc') + WAIT('proc 5: tasks sort ') + '\x01' + '1' + key('down') * 2
            + WAIT('proc 5: tasks sort 0+ sel 4 rows 5 end 1 hung 4') + capture('hung')
            + key('ret') + '\x01' + key('ret') + WAIT('proc 5: tasks end 4 cancelled')
            + key('ret') + '\x01' + key('shift-tab') + key('ret') + WAIT('proc 5: tasks end 4 0')
            + WAIT('proc 5: tasks sort 0+ sel 5 rows 4 end 0 hung none'))


def healthy(log):
    return all('panic' not in line.lower() for line in log.splitlines()
               if not line.startswith('proc 1: panel agent agent | '))


def setup_env(stage):
    env = dict(KERNEL_NVME='qemu', TOS_RELEASE='1')
    if stage in STOCK:
        env['KERNEL_USB'] = 'qemu'
    elif stage not in SEEDS:
        env.update(x.NET)
    return env


def seed_tree(run, expected=None):
    # The whole directory is attached as a FAT drive. Check names before
    # descending so no unexpected directory or link is ever traversed.
    esp = run / 'esp'
    identities = []
    for directory, children in (
        (esp, {'EFI', 'TempleOS.IMG', 'Test.HC'}),
        (esp / 'EFI', {'BOOT', 'TOS'}),
        (esp / 'EFI/BOOT', {'BOOTX64.EFI'}),
        (esp / 'EFI/TOS', {'SELECT.EFI'}),
    ):
        local(directory, True)
        require(directory.is_dir() and {p.name for p in directory.iterdir()} == children,
                f'unexpected provisioning ESP contents in {directory}')
        st = directory.stat()
        identities.append((st.st_dev, st.st_ino))
    for name in ('TempleOS.IMG', 'Test.HC', 'EFI/BOOT/BOOTX64.EFI', 'EFI/TOS/SELECT.EFI'):
        identities.append(snapshot(esp / name))
    require(expected is None or identities == expected, 'provisioning ESP changed')
    return identities


def check_prepared(record, stage, run, data, *, historical_refusal=False):
    rk = ad.run_kernel
    tree = seed_tree(run) if stage in SEEDS else None
    src, build = data['source'], data['build']
    diff = local(run / 'source.diff')
    require(src['head'] == record['revision'] and src['dirty'] is False and src['status'] == []
            and diff.stat().st_size == 0 and src['diff_sha256'] == HASH(diff), 'unapproved source')
    require(data['id'] == run.name and data['dir'] == run.as_posix()
            and data['qemu'] == dict(args=qemu(stage, run), extra=boot_args(stage).split(), debug_exit=True)
            and 'profile' not in data and 'selector' not in data, 'contradictory boot')
    require(data['firmware'] == dict(code=rk.CODE, code_sha256=HASH(rk.CODE),
                                    vars_template=rk.VARS_TEMPLATE, vars_sha256=HASH(rk.VARS_TEMPLATE)),
            'wrong firmware')
    env = {k: v for k, v in build['env'].items() if v is not None}
    require(build['profile'] == 'release' and env == setup_env(stage)
            and build['kernel_sha256'] == HASH(local(run / 'esp/EFI/BOOT/BOOTX64.EFI'))
            and data['image']['sha256'] == HASH(local(run / 'esp/TempleOS.IMG')), 'wrong release build')
    if stage in STOCK:
        require(data['image']['sha256'] == record['inputs'][RAM.as_posix()], 'wrong release RAM disk')
    if stage in SEEDS:
        test = OUT / (stage.title() + '.HC')
        script = local(run / 'esp/Test.HC')
        require(data['test'] == dict(source=str(test), sha256=HASH(script))
                and script.read_bytes() == b'\x01Test\n' + local(test).read_bytes(), 'wrong seed')
    else:
        require('test' not in data, 'unexpected test program')
    require(data['keys'] == keys_for(stage, historical_refusal=historical_refusal), 'wrong input sequence')
    ready = ['select', 0] if stage in STOCK else ['prompt', 2] if stage in SEEDS else ['proc 1: ready session', 1]
    timeout = 120 if stage in TRIAL else 450 if stage in AD20 else 180
    require(data['ready'] == ready and data['timeout'] == timeout
            and data['install_selector']['sha256'] == HASH(local(run / 'esp/EFI/TOS/SELECT.EFI')),
            'wrong readiness, timeout or selector')
    return tree


def check_manifest(record, stage, run, data, *, historical_refusal=False):
    check_prepared(record, stage, run, data, historical_refusal=historical_refusal)
    result, keys = data['result'], data['keys']
    serial = local(run / 'serial.log')
    require(result['keys_typed'] is (keys is not None)
            and type(result['qemu_exit']) is int and result['qemu_exit'] == int(keys is None)
            and result['timed_out'] is False and 'failed_stage' not in result and 'error' not in result
            and result['serial_sha256'] == HASH(serial) and result['serial_bytes'] == serial.stat().st_size,
            f'{stage} failed or incomplete')


def host_events(stage, events):
    # A guest's exchange transcript alone does not establish what the TLS
    # fixture actually served. Require its own ordered request identifiers.
    requests = {
        'refusal': [(REFUSE, 2)], 'create': [(ad.CREATE, 10)],
        'reboot': [('fail', 7), (CHECK, 2)], 'fault': [(BROKEN, 4), ('repair', 12)],
        'offline': [('offline', 7)],
    }
    expected = [f'served {prompt} {i}' for prompt, count in requests[stage] for i in range(count)]
    if stage == 'offline':
        expected.insert(0, 'dropped offline 0')
    require(len(events) == len(expected) and all(
        mode == 'agent' and (note == prefix or re.fullmatch(re.escape(prefix) + r' r[0-9]+ [a-z]+ (success|failed)', note))
        for (mode, note), prefix in zip(events, expected)), 'missing host exchanges')


def outcome(record, row, log, *, historical_refusal=False):
    stage = row['stage']
    lines = log.splitlines()
    # Recheck the serial synchronization points even when a manifest says
    # every key completed. QEMU waits for line prefixes in order.
    remaining = '\n' + log
    keys = keys_for(stage, historical_refusal=historical_refusal)
    for token in re.findall(r'\x05([^\n]*)\n', keys or ''):
        _, found, remaining = remaining.partition('\n' + token)
        require(found, f'{stage}: missing wait {token}')
    compat = stage in SEEDS + ['stock-live-adam', 'stock-alternate']
    want = 'compatibility (default)' if stage in SEEDS else 'compatibility (Profile.TXT)' if compat else 'modern'
    require(healthy(log) and [s for s in lines if s.startswith('boot profile:')] == ['boot profile: ' + want],
            'unexpected boot profile or panic')
    if stage in SEEDS + TRIAL:
        require(log.rstrip().endswith('halted'), 'expected halt')
    else:
        require('halted' not in lines, 'unexpected halt')
    if stage in STOCK[:3]:
        require('select: waiting for A, E or I' in lines and 'hand-over: live,' in log
                and 'hand-over: slot' not in log, 'expected live profile')
        if not compat:
            require('modern: live RAM drive C' in lines and 'modern: session supervisor /Modern/Live.ELF' in lines,
                    'wrong live supervisor')
    elif stage not in SEEDS:
        slot = 'B as a trial' if stage in TRIAL else 'A'
        state = row['state']
        stamp = state['stamp_b' if stage in TRIAL else 'stamp_a']
        prefix = f"hand-over: slot {slot}, stamp {stamp:#018x}, record sequence {state['seq']},"
        require("select: the selector's own disk has the layout" in lines
                and 'select: starting slot ' + slot in lines and prefix in log and 'hand-over: live' not in log
                and 'live RAM drive' not in log, 'wrong installed boot')
        if not compat and stage not in TRIAL:
            require('modern: session supervisor /Modern/Session.ELF' in lines and 'proc 1: ready session' in lines,
                    'missing installed desktop')
    if stage in AD20:
        require('nvme: sdk: 1 of 1 partitions mounted read-only' in lines
                and 'location remote' not in log and 'RBuild' not in log and ad.model_server.KEY not in log
                and '@TOS-EVENT' not in log, 'missing local-only release proof')
        if stage in TRIAL:
            require('Session.ELF is missing' in log and 'proc 1: ready session' not in log, 'wrong trial failure')
            return
        first, count = {'refusal': (1, 2), 'create': (1, 10), 'reboot': (11, 9),
                        'fault': (1, 16), 'offline': (20, 8)}[stage]
        guest = [s for s in lines if s.startswith('proc 1: panel agent agent exchange ')]
        require(guest == [f'proc 1: panel agent agent exchange {n} inference remote model {ad.ad15.MODEL} '
                          f'at tls.test:{record["port"]}' for n in range(first, first + count)], 'guest exchanges')
        host_events(stage, row['host'])
        # The release judge reads the rollback record. Replay the verified record
        # from this boot even after the desktop payload replaces slot A.
        with patch.object(ad.ad19, 'state', return_value=(state, None, [True, True])):
            x.judge(stage, log, historical_refusal=historical_refusal)
        if stage != 'refusal':
            require('Build location: Local - rustc.wasm and wild.wasm' in log, 'missing compiler')
        return
    checks = {
        'stock-live-adam': ['Adam serves'],
        'stock-live-eve': ['saved /live.txt 5 bytes'],
        'stock-install': ['512 MiB  blank', 'Install on disk 1 with Eve as default?', 'install: done',
                          'Installed. Remove live media and reboot.'],
        'stock-default': ['shell apps: AgentPanel'],
        'stock-alternate': ['slot A with Adam, this boot only', 'Adam serves'],
        'seed': ['Model.KEY=1', 'Agent.CFG=1'],
        'colour': ['colour=1'],
        'terminal': ['term out / $ echo prompt', 'term out /A/src $ cat main.rs', 'term out fn main() {}',
                     'term out completed', 'term cleared', 'term out PID NAME', 'kill: permission denied',
                     'term out GREENREADY plain', 'term out persisted'],
        'history': ['term out / $ echo persisted', 'term out persisted'],
        'edit': ['files list /A/src ', 'open /A/src/main.rs line 1 col 1', 'saved /A/src/main.rs 15 bytes'],
        'settings': ['launch Settings grant 0', 'write -8 stored Some(0)', 'write 0 stored Some(330)'],
        'logs': ['proc 4 fault 6 ', 'launch Logs', 'proc 6: logs page 1 matches 1\n'],
        'tasks': ['end 1 hung 4', 'tasks end 4 cancelled', 'proc 4 ended by proc 5', 'tasks end 4 0',
                  'rows 4 end 0 hung none'],
        'reopen': ['files list /A/src ', 'open /A/src/main.rs line 1 col 1'],
        'read-settings': ['launch Settings grant 0', 'settings stored Some(330)'],
    }
    if stage in GUI:
        require('shell apps: ' + ' '.join(APPS[:17]) in lines
                and 'shell notice more apps than the launcher lists' in lines, 'unexpected launcher')
    if stage == 'stock-default':
        require('this boot only' not in log, 'not the default choice')
    if stage in ('reopen', 'read-settings'):
        require('settings write ' not in log and 'saved /A/src/' not in log, 'reboot modified state')
    for token in checks[stage]:
        require(token in log, f'{stage}: missing {token}')
        log = log.partition(token)[2]


def slot_files(stage):
    base, image = {SLOT: (SLOT, 'Slot'), 'arm-b': ('Bad', 'Bad'), 'desktop': ('desktop', 'Desktop')}[stage]
    return [OUT / 'K.efi', OUT / (image + '.IMG'), OUT / (base + '.MAN'), OUT / (base + '.SIG')]


def artifacts(stage, run):
    if stage in WRITES:
        return slot_files(stage)
    paths = [run / 'run.json', run / 'serial.log', run / 'source.diff', *screens(stage)]
    if stage in SEEDS:
        paths += [OUT / (stage.title() + '.HC'), run / 'esp/Test.HC']
    if stage == 'create':
        paths.append(OUT / 'Find.XFILE')
    if stage == 'stock-install':
        paths.append(OUT / 'install-check.txt')
    return paths


def readback():
    ci = ad.ci
    with DISK.open('rb') as f:
        state = ci.winner([ci.read_blocks(f, ci.STATE_START + i, 1) for i in ci.COPY_AT])[1]
        slots = {}
        for letter, start in [('a', ci.SLOT_A), ('b', ci.SLOT_B)]:
            header, _ = ci.verify_slot(f, start)
            if header:
                require(state['stamp_' + letter] == header['stamp'], 'unvouched slot')
                sig = ci.slot_part(f, start, ci.SIG_AT, header['sig_len'])
                slots[letter] = [header['kernel_sha'], header['image_sha'], header['manifest_sha'],
                                 hashlib.sha256(sig).hexdigest()]
        return state, slots


def installer_report(text, stamp, slot):
    parts = ad.ci.layout(SIZE // ad.ci.BLK)
    _, ds, de = parts[4]
    _, js, je = parts[5]
    # klib::install::Data reserves one bit per sector, then places the
    # root after the boot sector and all bitmap blocks.
    sectors = de - ds + 1
    bitmap = (sectors + ad.ci.BLK * 8 - 1) // (ad.ci.BLK * 8)
    selector, kernel = OUT / STOCK_FILES[0], OUT / STOCK_FILES[1]
    lines = text.splitlines()
    expected = [
        f'gpt ok: {parts}',
        f"EFI/BOOT/BOOTX64.EFI: {selector.stat().st_size} bytes sha256={HASH(selector)}, "
        "identical to the source's EFI/BOOT/BOOTX64.EFI",
        'TEMPLEOS.IMG: absent',
        *(f'{name}: {(OUT / src).stat().st_size} bytes, identical to the source {src}'
          for name, src in zip(('PROFILE TXT', 'FONTS/SANS    TTF', 'FONTS/MONO    TTF'), STOCK_FILES[2:5])),
        f'slot A ok: stamp {stamp:#018x}, kernel {kernel.stat().st_size} bytes {slot[0]}, '
        f'image {RAM.stat().st_size} bytes {slot[1]}',
        'slot B ok: no header',
        'record ok: copy 0 sequence 1, A active and confirmed with its stamp, no trial; copy 1 zero',
        f'data RedSea ok: drv_offset={ds} sects={sectors} root={ds + 1 + bitmap} bitmap={bitmap}',
        f'journal ok: blocks {js} to {je}, header clear',
        'install check ok',
    ]
    require(lines == expected, 'incomplete or contradictory installer readback')


def check_state(row, previous):
    stage, state, slots = row['stage'], row['state'], row['slots']
    if stage == 'stock-install':
        expected = ad.ci.installed_record(state['stamp_a'])
        kernel, image = OUT / 'EFI/TOS/KERNEL.EFI', RAM
        manifest = ad.ci.manifest(kernel.read_bytes(), image.read_bytes())
        expected_slots = {'a': [HASH(kernel), HASH(image), hashlib.sha256(manifest).hexdigest(),
                                hashlib.sha256(b'').hexdigest()]}
        installer_report(local(OUT / 'install-check.txt').read_text(), state['stamp_a'], expected_slots['a'])
    else:
        expected, expected_slots = previous['state'].copy(), previous['slots'].copy()
        if stage in WRITES:
            require(re.fullmatch('[0-9a-f]{64}', row['written']) and len({
                row['before'], row['written'], row['after']}) == 3, 'missing write boundary')
            letter = 'b' if stage == 'arm-b' else 'a'
            expected_slots[letter] = [row['files'][p.as_posix()] for p in slot_files(stage)]
            expected['stamp_' + letter] = state['stamp_' + letter]
            expected['seq'] += 1
            if stage == 'arm-b':
                expected.update(trial=1, tries=2)
        if stage in TRIAL:
            expected.update(seq=expected['seq'] + 1, tries=expected['tries'] - 1)
        if stage == 'fault':
            expected.update(seq=expected['seq'] + 1, failed=1, reason=2, trial=255, failed_stamp=state['stamp_b'])
    require(state == expected and slots == expected_slots, f'{stage}: incorrect slot or boot state')


def historical_refusal(stage, revision, pinned):
    return stage == 'refusal' and (revision, pinned) == PRE_GUI58


def check_row(record, row, previous, *, pinned=None):
    stage = row['stage']
    fields = {'stage', 'before', 'after', 'files', 'written' if stage in WRITES else 'run'}
    if stage not in STOCK[:2]:
        fields.update(('state', 'slots'))
    if stage not in STOCK:
        fields.add('model')
    if stage in GUI:
        fields.add('bytes')
    if stage in AD20 and stage not in TRIAL:
        fields.add('host')
    require(set(row) == fields, f'{stage}: incomplete or contradictory record')
    run = None if stage in WRITES else run_dir(row['run'])
    require(row['files'] == hashes(artifacts(stage, run)), f'{stage}: incomplete or changed evidence')
    if stage not in STOCK[:2]:
        check_state(row, previous)
    if run:
        data = json.loads((run / 'run.json').read_bytes())
        historical = historical_refusal(stage, record['revision'], pinned)
        check_manifest(record, stage, run, data, historical_refusal=historical)
        log = (run / 'serial.log').read_text(encoding='latin-1')
        outcome(record, row, log, historical_refusal=historical)
        for path in screens(stage):
            w, h, px = ppm(path)
            require((w, h) == (1280, 800) and 'screendump ' + path.as_posix() + '\n' in data['keys'],
                    'unbound capture')
            if stage == 'terminal':
                require(b'\x70\xdb\xa0' in px, 'missing green SGR output')
    if stage not in STOCK:
        require(row['model'] == profile(record['port']), 'missing model-only proof')
    if stage in GUI:
        require(row['bytes'] == expected_bytes(stage), 'wrong persisted bytes')


def verify(record, pinned=None):
    digest = checkpoint(record)
    if pinned is None:
        source(record['revision'])
    else:
        # Only --check accepts an independently recorded digest after rebase.
        # It authorizes no writes or resumption at a different revision.
        require(len(record['steps']) == len(ORDER) and HASH(local(CHAIN)) == pinned
                and json.loads(CHAIN.read_bytes()) == record, 'unapproved historical manifest')
    require(record['inputs'] == inputs(), 'changed release or SDK inputs')
    previous = None
    for row in record['steps']:
        check_row(record, row, previous, pinned=pinned)
        previous = row
    check_disk(record, digest)
    if previous and 'state' in previous:
        require(readback() == (previous['state'], previous['slots']), 'installed payload mismatch')


def fixture():
    with tempfile.TemporaryDirectory() as tmp:
        overlay = ad.mkimage.session_overlay(tmp, test_root=True)
        image = ad.mkimage.build_image([os.environ['TOS_TREE'], str(ROOT / 'patches'), overlay])
        (OUT / 'Slot.IMG').write_bytes(image)
    subprocess.run([ad.run_kernel.cargo(), 'build', '-p', 'kernel', '--release', '--target', 'x86_64-unknown-uefi'],
                   env=dict(os.environ, **x.NET), check=True)
    kernel = OUT / 'K.efi'
    kernel.write_bytes(Path('target/x86_64-unknown-uefi/release/kernel.efi').read_bytes())


def desktop_image():
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        stage = Path(tmp)
        kit = stage / 'kit'
        dist.export(kit, dist.DESKTOP)
        for name, src in [('probe', 'gui36/fault.rs'), ('spin', 'gui27/spin.rs')]:
            shutil.copyfile(ROOT / 'tools/fixtures' / src, kit / 'apps' / (name + '.rs'))
        over = dist.overlay(kit, dict(dist.DESKTOP, probe='Probe', spin='Spin'), stage)
        image = OUT / 'Desktop.IMG'
        image.write_bytes(ad.mkimage.build_image([os.environ['TOS_TREE'], str(ROOT / 'patches'), str(over)]))


def prepare_slot(stage):
    kernel, image, manifest, signature = slot_files(stage)
    if stage == SLOT:
        unused(kernel)
    for path in (image, manifest, signature):
        unused(path)
    if stage == 'arm-b':
        image.write_bytes(ad.mkimage.build_image([os.environ['TOS_TREE'], str(ROOT / 'patches')]))
        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run(ad.SIGN + ['init', '--dir', tmp], check=True, stdout=subprocess.DEVNULL)
            subprocess.run(ad.SIGN + ['sign', kernel, image, 'missing-session', OUT / 'Bad', '--dir', tmp],
                           check=True, stdout=subprocess.DEVNULL)
    else:
        (fixture if stage == SLOT else desktop_image)()
        manifest.write_bytes(ad.ci.manifest(kernel.read_bytes(), image.read_bytes()))
        signature.write_bytes(b'')


def after_write(record):
    identity, digest = snapshot()
    require(identity == record['disk'], 'disk replaced during write')
    return digest


def write_slot(record, row):
    stage = row['stage']
    prepare_slot(stage)
    letter = 'b' if stage == 'arm-b' else 'a'
    args = ['trial=1', 'tries=2'] if letter == 'b' else []
    files = slot_files(stage)
    row['files'] = hashes(files)
    safe_tree()
    check_inputs(record, row)
    check_disk(record, row['before'])
    ad.ci.write_slot(DISK, letter, *files)
    row['written'] = after_write(record)
    save(dict(record, pending=row))
    _, nxt, _ = ad.ad19.state()
    check_inputs(record, row)
    check_disk(record, row['written'])
    ad.ci.write_record(DISK, nxt, args + [f'stamp_{letter}=slot'])
    row['after'] = after_write(record)


def seed_script(stage, port):
    if stage == 'seed':
        cfg = profile(port)
        token = ad.model_server.KEY + '\n'
        seed = OUT / 'Seed.HC'
        seed.write_text(''.join(f'"{name}=%d\\n",FileWrite("C:/Modern/Files/{name}",'
                                f'"{text.strip()}\\n",{len(text)})>0;\n'
                                for name, text in [('Model.KEY', token), ('Agent.CFG', cfg)]), newline='\n')
    else:
        test = OUT / 'Colour.HC'
        test.write_text('U8 *t=StrNew("![32mGREENREADY![0m plain\\n");\n'
                        't[0]=27;t[15]=27;\n'
                        '"colour=%d\\n",FileWrite("C:/Modern/Files/colour",t,StrLen(t))>0;\n', newline='\n')


def expected_bytes(stage):
    return dict(source=('' if stage in ('terminal', 'history') else '//') + 'fn main() {}\n',
                setting=None if stage in ('terminal', 'history', 'edit') else 'settings=1\nutc_offset_minutes=330\n')


def inspect_disk(stage, port):
    with tempfile.TemporaryDirectory() as tmp:
        ad.app_export.extract(DISK, tmp)
        modern = Path(tmp) / 'Modern'
        files = modern / 'Files'
        require((files / 'Agent.CFG').read_bytes() == profile(port).encode()
                and not (modern / 'Apps/RBuild').exists(), 'unexpected build service')
        if stage in GUI:
            saved = modern / 'Settings.TXT'
            actual = dict(source=(files / 'A/src/main.rs').read_bytes().decode('ascii'),
                          setting=saved.read_bytes().decode('ascii') if stage not in ('terminal', 'history', 'edit') else None)
            require(actual == expected_bytes(stage), 'wrong source or setting')
            return actual


def check_launch(record, row, run):
    stage = row['stage']
    for path in [run / 'serial.log', *screens(stage)]:
        unused(path)
    prepared = json.loads(local(run / 'run.json').read_bytes())
    tree = check_prepared(record, stage, run, prepared)
    require(HASH(local(run / 'ovmf-vars.fd')) == prepared['firmware']['vars_sha256'], 'wrong OVMF input')
    check_inputs(record, row)
    check_disk(record, row['before'])
    return tree


def boot(record, row, server):
    stage = row['stage']
    run = reserve_run()
    for path in artifacts(stage, run):
        unused(path)
    local(RUNS / '.lock')
    cache = local(Path(ad.run_kernel.IMAGE).relative_to(ROOT))
    if stage not in STOCK and (not cache.exists() or os.environ.get('TOS_IMAGE') == 'new'):
        unused(Path(f'{cache}.{os.getpid()}'))
    for name in list(os.environ):
        if name.startswith('KERNEL_') or name == 'TOS_DEBUGKEY_TRACE':
            del os.environ[name]
    os.environ.update(setup_env(stage))
    options = dict(timeout=180, keys=keys_for(stage), esp=False, ready=('proc 1: ready session', 1))
    if stage in STOCK:
        options.update(image=str(RAM), ready=('select', 0))
    elif stage in SEEDS:
        seed_script(stage, record['port'])
        options.update(test=str(OUT / (stage.title() + '.HC')), esp=True, ready=('prompt', 2))
        seed_digest = HASH(options['test'])
    elif stage in AD20:
        options.update(timeout=120 if stage in TRIAL else 450)
    # run_kernel builds before spawning. Guard the actual QEMU handoff, after
    # Cargo and ESP preparation, without changing the shared runner.
    info = {}
    popen = subprocess.Popen

    def launch(args, *a, **kw):
        if isinstance(args, list) and args and args[0] == os.path.join(ad.run_kernel.QEMU_DIR, 'qemu-system-x86_64'):
            require(info['run'] == run.as_posix() and args == qemu(stage, run) and 'run' not in row, 'wrong launch')
            row['run'] = run.name
            source(record['revision'])
            safe_tree()
            if stage in SEEDS:
                require(HASH(local(options['test'])) == seed_digest, 'changed seed before launch')
            info['tree'] = check_launch(record, row, run)
        return popen(args, *a, **kw)

    start = len(server.log) if server else 0
    with (patch.object(ad.run_kernel, 'new_run_dir', return_value=run.as_posix()),
          patch.object(subprocess, 'Popen', launch), patch.object(ad.run_kernel, 'retain', lambda run: None)):
        ad.run_kernel.run(record=info, qemu_args=boot_args(stage), **options)
    row['after'] = after_write(record)
    require(row.get('run') == run.name, 'missing guarded QEMU launch')
    check_inputs(record, row)
    if stage in SEEDS:
        seed_tree(run, info['tree'])
        require(HASH(local(options['test'])) == seed_digest, 'changed seed during boot')
    if stage in AD20 and stage not in TRIAL:
        row['host'] = [list(event) for event in server.log[start:]]
    safe_tree()
    if stage == 'stock-install':
        from contextlib import redirect_stdout
        with local(OUT / 'install-check.txt').open('x', newline='\n') as report, redirect_stdout(report):
            ad.ci.check(DISK, OUT / 'EFI/TOS/KERNEL.EFI', RAM)
    if stage == 'create':
        unused(OUT / 'Find.XFILE')
        require(not ad.check_package(x.DISK), 'export mismatch')
    row['files'] = hashes(artifacts(stage, run))
    return info['tree']


def advance(record, stage, server):
    safe_tree()
    before = checkpoint(record)
    source(record['revision'])
    require(inputs() == record['inputs'], 'changed input')
    check_disk(record, before)
    if ORDER.index(stage) > ORDER.index('seed'):
        inspect_disk(None, record['port'])
    row = dict(stage=stage, before=before)
    # A pending journal is never a checkpoint, even if the process died
    # before the first disk write. Retain it and all diagnostics for review.
    save(dict(record, pending=row))
    if stage in WRITES:
        write_slot(record, row)
    else:
        tree = boot(record, row, server)
    safe_tree()
    check_disk(record, row['after'])
    if stage not in STOCK[:2]:
        row['state'], row['slots'] = readback()
    if stage not in STOCK:
        actual = inspect_disk(stage, record['port'])
        row['model'] = profile(record['port'])
        if actual:
            row['bytes'] = actual
    check_row(record, row, record['steps'][-1] if record['steps'] else None)
    check_inputs(record, row)
    check_disk(record, row['after'])
    if stage in SEEDS:
        seed_tree(run_dir(row['run']), tree)
    record['steps'].append(row)
    checkpoint(record)
    save(record)
    print('committed', stage, row.get('run', ''), row['after'], flush=True)


def fresh(revision, port):
    OUT.mkdir()
    attached = hashes([media.OUTPUT.relative_to(ROOT), SDK])
    with local(media.OUTPUT.relative_to(ROOT)).open('rb') as f:
        find = ad.ci.fat_read(f, 2048)
        for path in STOCK_FILES:
            dest = OUT / path
            dest.parent.mkdir(exist_ok=True, parents=True)
            with local(dest).open('xb') as f_out:
                f_out.write(find([f'{p.stem:8}{p.suffix[1:]:3}'.encode()
                                  for p in map(Path, path.upper().split('/'))]))
    with local(DISK).open('xb') as disk:
        disk.truncate(SIZE)
    identity, digest = snapshot()
    require(digest == BLANK, 'nonblank target')
    record = dict(revision=revision, disk=identity, inputs=inputs(), port=port, steps=[])
    require(attached.items() <= record['inputs'].items(), 'changed release or SDK during preparation')
    save(record)
    return record


def reject(fn, *args):
    try:
        fn(*args)
    except SystemExit:
        return
    raise AssertionError(f'{fn.__name__} accepted a negative control')


def seed_tree_controls(root):
    run = root / 'provision'
    esp = run / 'esp'
    for name in ('TempleOS.IMG', 'Test.HC', 'EFI/BOOT/BOOTX64.EFI', 'EFI/TOS/SELECT.EFI'):
        path = esp / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b'known')
    expected = seed_tree(run)
    seed_tree(run, expected)
    extra = esp / 'EFI/BOOT/extra'
    extra.mkdir()
    reject(seed_tree, run)
    extra.rmdir()
    script = esp / 'Test.HC'
    spare = root / 'spare'
    script.rename(spare)
    reject(seed_tree, run)
    spare.rename(script)
    spare.write_bytes(b'known')
    spare.replace(script)
    reject(seed_tree, run, expected)
    expected = seed_tree(run)
    script.write_bytes(b'other')
    reject(seed_tree, run, expected)
    os.link(script, spare)
    reject(seed_tree, run)
    spare.unlink()
    seed_tree(run)
    (esp / 'Profile.TXT').write_bytes(b'modern')
    reject(seed_tree, run)


def refusal_controls():
    counts = 'free frames 10 heap 20 files 0 handles 0 channels 0 queued 0'
    confirm_check = 'panel confirm? Check'
    retry = P + 'request retry'
    second = P + 'exchange 2 inference remote model fixture-model'
    lines = [
        'select: starting slot A', 'modern: session supervisor /Modern/Session.ELF',
        'modern counts session: ' + counts, 'proc 1 start: image 0, 46 frames of 4096', 'shell launch AgentPanel',
        *[f'app install: {name} version 1' for name in ('Agent', 'AgentPanel', 'wasi', 'build')],
        'proc 2 start: image 2, 214 frames of 4096',
        'sup started AgentPanel', 'panel session state 1 ms 10', 'panel session state 1 ms 12',
        'panel previous failed', 'panel source restore failed', 'proc 3 start: an installed app, 20 frames of 4096',
        P + 'exchange 1 inference remote model fixture-model', P + 'tool 1 install location supervisor',
        P + 'install? Check 1 100', confirm_check, 'panel refused Check', P + 'result 1 refused',
        P + 'work waiting request refused', retry, second, P + 'tool 2 install location supervisor',
        P + 'install? Check 2 101', confirm_check, 'panel cancel', P + 'result 2 cancelled',
        P + 'work cancelled', 'sup AgentPanel exit 0', 'modern counts idle: ' + counts,
        'win counts idle: windows 0 pixels 0',
    ]
    log = '\n'.join(lines)
    x.judge('refusal', log)
    # Settings can start from a fixed image without an installed-child event.
    reject(x.judge, 'refusal', log + '\nproc 4 start: image 5, 137 frames of 4096')
    reject(x.judge, 'refusal', log.replace('proc 2 start: image 2', 'proc 2 start: image 5'))
    reject(x.judge, 'refusal', log.replace('proc 3 start:', 'proc 4 start:'))
    reject(x.judge, 'refusal', log.replace('proc 1 start: image 0, 46 frames of 4096\n', ''))
    reordered = lines.copy()
    _, panel_start, agent_start = [i for i, event in enumerate(lines) if event.startswith('proc ')]
    reordered[panel_start], reordered[agent_start] = reordered[agent_start], reordered[panel_start]
    reject(x.judge, 'refusal', '\n'.join(reordered))
    for i, event in enumerate(lines):
        if event == confirm_check:
            wrong = lines.copy()
            wrong[i] = 'proc 1: ' + confirm_check + 'Other'
            reject(x.judge, 'refusal', '\n'.join(wrong))
    for extra in ('app install: Check version 1', 'proc 1: launch Check', 'sup started Check', 'sup launch Check',
                  'proc 4 start: an installed app, 20 frames of 4096', 'shell launch Check', 'app launch: Check'):
        reject(x.judge, 'refusal', log + '\n' + extra)
    # Keep two confirmations but move the first one past the refusal.
    moved = log.replace(confirm_check + '\n', '', 1).replace(retry, confirm_check + '\n' + retry)
    reject(x.judge, 'refusal', moved)
    for extra in (second, retry, confirm_check, P + 'tool 3 install location supervisor',
                  P + 'exchange 3 inference remote model fixture-model'):
        reject(x.judge, 'refusal', log.replace(retry, extra + '\n' + retry))
    reject(x.judge, 'refusal', log.replace(retry + '\n' + second, second + '\n' + retry))
    reject(x.judge, 'refusal', log.replace(P + 'work waiting request refused\n', ''))
    reject(x.judge, 'refusal', log.replace(P + 'result 2 cancelled', P + 'result 2 failed'))
    reject(x.judge, 'refusal', log.replace(confirm_check + '\npanel cancel', 'panel cancel\n' + confirm_check))


def controls():
    refusal_controls()
    revision, pin = PRE_GUI58
    require(historical_refusal('refusal', revision, pin), 'missing historical refusal replay')
    for rev, digest in [(revision, None), (revision, '0' * 64), ('0' * 40, pin)]:
        require(not historical_refusal('refusal', rev, digest), 'unapproved historical refusal')
    retry = W(P + 'work waiting request refused') + 'retry\n' + W(P + 'request retry')
    current = keys_for('refusal')
    require(current.count(retry) == 1 and current.replace(retry, '') == keys_for('refusal', historical_refusal=True),
            'unexpected refusal sequence')
    with tempfile.TemporaryDirectory(dir='target') as tmp:
        root = Path(tmp).relative_to(ROOT) if Path(tmp).is_absolute() else Path(tmp)
        seed_tree_controls(root)
        lock = root / 'runner.lock'
        with writer(lock):
            reject(lambda: writer(lock).__enter__())
        disk = root / 'fixture.img'
        disk.write_bytes(b'blank')
        with patch.dict(globals(), DISK=disk):
            identity, digest = snapshot()
            check_disk(dict(disk=identity), digest)
            disk.write_bytes(b'other')
            reject(check_disk, dict(disk=identity), digest)
            other = root / 'replacement'
            other.write_bytes(b'blank')
            other.replace(disk)
            reject(check_disk, dict(disk=identity), digest)
        alias = root / 'alias'
        os.link(disk, alias)
        reject(local, alias)
        reject(local, root / '..' / 'escape')
        reject(run_dir, '../outside')
        with patch.dict(globals(), RUNS=root / 'runs'):
            stamp = '20000101-000000'
            occupied = RUNS / f'{stamp}-{os.getpid()}-0'
            occupied.mkdir(parents=True)
            os.link(disk, occupied / 'run.json')
            fresh_run = reserve_run(stamp)
            require(fresh_run.name == f'{stamp}-{os.getpid()}-1' and (fresh_run / 'esp/EFI/BOOT').is_dir(),
                    'reused an occupied run directory')
            require(not (occupied / 'esp').exists() and disk.read_bytes() == b'blank', 'touched occupied run')
            unused(fresh_run / 'serial.log')
            (fresh_run / 'serial.log').write_bytes(b'stale')
            reject(unused, fresh_run / 'serial.log')
            reject(unused, occupied / 'run.json')
        medium, sdk = root / 'release.img', root / 'sdk.img'
        with (patch.dict(globals(), SDK=sdk, OUT=root, STOCK_FILES=()),
              patch.object(media, 'OUTPUT', ROOT / medium)):
            medium.write_bytes(b'release')
            sdk.write_bytes(b'sdk')
            record = dict(inputs=inputs(), steps=[])
            for path, stage in [(medium, 'stock-install'), (sdk, 'create')]:
                original = path.read_bytes()
                check_inputs(record, dict(stage=stage))
                path.write_bytes(b'X' * len(original))
                reject(check_inputs, record, dict(stage=stage))
                path.write_bytes(original)
                check_inputs(record, dict(stage=stage))
    for name in ('seed', 'update-1'):
        steps = [dict(stage=s, before=BLANK, after=BLANK) for s in ORDER[:ORDER.index(name) + 1]]
        r = dict(revision='0' * 40, disk=[1, 2, SIZE], inputs={}, steps=steps, port=1)
        require(checkpoint(r) == BLANK and ORDER[len(steps)] == (SLOT if name == 'seed' else 'update-2'),
                'wrong continuation')
        reject(checkpoint, dict(r, pending={'stage': name}))
        reject(checkpoint, dict(r, diagnostics={name: [{}]}))
        reject(checkpoint, dict(r, steps=steps[1:]))
        reject(checkpoint, dict(r, steps=[dict(steps[0], before='changed'), *steps[1:]]))
    require(healthy('proc 1: panel agent agent | the panic handler') and not healthy('kernel panic'), 'panic')
    print('preview controls passed')


def handoff_control(record, row):
    # Replay the prepared installer handoff in a private run directory.
    # The original serial, captures, and writable NVMe are never opened here.
    original = run_dir(row['run'])
    with tempfile.TemporaryDirectory(dir='target') as tmp:
        root = Path(tmp).resolve().relative_to(ROOT)
        run = root / original.name
        run.mkdir()
        for name in ('source.diff', 'esp/EFI/BOOT/BOOTX64.EFI', 'esp/EFI/TOS/SELECT.EFI', 'esp/TempleOS.IMG'):
            dest = run / name
            dest.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(local(original / name), dest)
        shutil.copyfile(ad.run_kernel.VARS_TEMPLATE, run / 'ovmf-vars.fd')
        data = json.loads((original / 'run.json').read_bytes())
        data['dir'] = run.as_posix()
        data['qemu']['args'] = qemu(row['stage'], run)
        data.pop('result')
        (run / 'run.json').write_text(json.dumps(data), newline='\n')
        disk = root / 'fixture.img'
        disk.write_bytes(b'blank')
        screen = root / 'install.ppm'
        with patch.dict(globals(), DISK=disk, screens=lambda stage: [screen]):
            identity, digest = snapshot()
            fixture = dict(record, disk=identity, steps=[])
            step = dict(row, before=digest)
            check_launch(fixture, step, run)
            changed = dict(record['inputs'])
            changed[media.OUTPUT.relative_to(ROOT).as_posix()] = '0' * 64
            reject(check_launch, dict(fixture, inputs=changed), step, run)
            screen.touch()
            reject(check_launch, fixture, step, run)


def evidence_controls(record):
    from copy import deepcopy
    rows = {s['stage']: s for s in record['steps']}
    refusal = (run_dir(rows['refusal']['run']) / 'serial.log').read_text(encoding='latin-1')
    # A pre-GUI58 automatic retry must never satisfy the default release judge.
    automatic = '\n'.join(line for line in refusal.splitlines()
                          if not line.startswith(('proc 1: ' + P + 'work waiting request refused',
                                                  'proc 1: ' + P + 'request retry')))
    reject(x.judge, 'refusal', automatic)
    row = rows['create']
    run = run_dir(row['run'])
    data = json.loads((run / 'run.json').read_bytes())
    for section, field, value in [('result', 'qemu_exit', 2), ('result', 'keys_typed', False),
                                  ('source', 'head', 'a' * 40), ('source', 'diff_sha256', ''),
                                  ('qemu', 'args', data['qemu']['args'] + ['-nic', 'user']),
                                  ('qemu', 'extra', []), ('build', 'profile', 'debug')]:
        bad = deepcopy(data)
        bad[section][field] = value
        reject(check_manifest, record, 'create', run, bad)
    reject(check_row, record, dict(row, files={}), rows['refusal'])
    for name in ('source.diff', 'created.ppm', 'Find.XFILE'):
        missing = {k: v for k, v in row['files'].items() if not k.endswith(name)}
        reject(check_row, record, dict(row, files=missing), rows['refusal'])
    reject(check_row, record, dict(row, run='../outside'), rows['refusal'])
    reject(host_events, 'fault', [['agent', 'served guest serial']] * 16)
    reject(check_row, record, dict(row, host=[]), rows['refusal'])
    reject(check_row, record, dict(row, model=''), rows['refusal'])
    reject(check_row, record, dict(rows[SLOT], slots={}), rows['seed'])
    reject(check_row, record, dict(rows['arm-b'], written=''), rows['reboot'])
    reject(check_row, record, dict(rows['stock-install'], files={}), rows['stock-live-eve'])
    reject(check_row, record, dict(rows['update-1'], state=rows['update-2']['state']), rows['arm-b'])
    saved = rows['read-settings']
    for field in ('source', 'setting'):
        truncated = dict(saved['bytes'])
        truncated[field] = truncated[field][:-1]
        reject(check_row, record, dict(saved, bytes=truncated), rows['reopen'])
    reject(check_row, record, dict(saved, bytes=rows['terminal']['bytes']), rows['reopen'])
    install = rows['stock-install']
    handoff_control(record, install)
    report = (OUT / 'install-check.txt').read_text()
    args = install['state']['stamp_a'], install['slots']['a']
    installer_report(report, *args)
    for field in ('root', 'bitmap'):
        wrong = re.sub(rf'{field}=[0-9]+', f'{field}=1', report)
        reject(installer_report, wrong, *args)
    reject(installer_report, 'install check ok\n', *args)
    for line in report.splitlines(keepends=True):
        reject(installer_report, report.replace(line, ''), *args)
    reject(installer_report, report.replace('header clear', 'header dirty'), *args)
    reject(installer_report, report, args[0] + 1, args[1])
    bad = deepcopy(record)
    bad['inputs'].pop(RAM.as_posix())
    reject(check_inputs, bad, install)
    reject(outcome, record, row, 'boot profile: modern')
    for stage in ('seed', 'update-1'):
        prefix = dict(record, steps=record['steps'][:ORDER.index(stage) + 1])
        require(checkpoint(prefix) == rows[stage]['after'], 'committed checkpoint')
        reject(checkpoint, dict(prefix, pending=rows[stage]))
    print('evidence controls passed')


def main():
    os.chdir(ROOT)
    x.OUT = OUT
    ad.OUT = ad.ad15.OUT = str(OUT)
    ad.ad19.DISK = ad.ad15.DISK = ad.DISK = x.DISK = DISK.as_posix()
    ad.DRIVE = ad.DRIVE.replace('target/ad20/disk.img', x.DISK)
    mode = sys.argv[1:]
    pinned = None
    if len(mode) == 2 and mode[0] == '--check':
        pinned = mode.pop()
        require(re.fullmatch('[0-9a-f]{64}', pinned), 'expected manifest SHA-256')
    require(mode in ([], ['--check'], ['--resume']), 'expected --check or --resume')
    local(Path('target'), True).mkdir(exist_ok=True)
    with writer():
        safe_tree()
        if mode == ['--check'] and pinned is None and not OUT.exists():
            controls()
            return
        server = None
        if mode:
            record = json.loads(local(CHAIN).read_bytes())
            verify(record, pinned)
            if mode == ['--check']:
                require(len(record['steps']) == len(ORDER), 'incomplete chain')
                controls()
                evidence_controls(record)
                inspect_disk('read-settings', record['port'])
                print('test_eve_preview: ok')
                return
        else:
            revision = ad.git('rev-parse', 'HEAD')
            source(revision)
            server = ad.model_server.Server(script=x.script, agent_port=0)
            record = fresh(revision, server.ports['agent'])
        for stage in ORDER[len(record['steps']):]:
            if stage in AD20 and server is None:
                server = ad.model_server.Server(script=x.script, agent_port=record['port'])
            advance(record, stage, server)
        verify(record)
        require(len(record['steps']) == len(ORDER), 'incomplete preview')
        inspect_disk('read-settings', record['port'])
        print('test_eve_preview: ok')


if __name__ == '__main__':
    main()
