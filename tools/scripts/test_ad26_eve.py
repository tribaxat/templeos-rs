"""Phase 15 exit criteria, issue #839: the four AD26.2 tools and an upgraded module package on a disk that
Eve's own installer wrote, offline and without the compiler volume.

Usage: py -I tools/scripts/test_ad26_eve.py

1. Builds the packages of test_ad26_packages.py, then a developer distribution (distribution.py) whose
   Session.ELF also carries tool 1, lua, js, jq and sql, and its boot medium (mkrelease.py, which enforces
   the slot limits). That Session.ELF has `--cfg session_modules`: the project file Hook/do makes its next
   boot install tool 2 or remove tool, which no shipped command does yet (#572). A second Session.ELF, from
   the exported kit with the image builder's own flags, is the release control.
2. Installs through the live session's Install application onto the blank target/ad26eve/disk.img.
3. Boots that disk alone, with `-nic none`, and types into Term:
   tools     the four workflows by package name, jq's parse error, a cancelled SQLite transaction, tool 1
   control   a copy of the disk with the release control in slot A: Hook/do is present and nothing happens
   upgrade   tool 2 runs, then `previous tool` in the agent panel returns to version 1
   rollback  after the restart tool 1 runs, and the project's files and the SQLite row are intact
   remove    tool is refused by name, provisioning does not bring it back, and the files remain
After each boot the host reads drive C and compares the project with its state after `tools`.
Logs and screenshots are in target/ad26eve/. Exit 1 on failure.
Needs what test_ad26_packages.py needs, without TOS_TREE.
"""
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from contextlib import closing

sys.path.insert(0, str(Path(__file__).resolve().parent))
import app_export
import check_install as ci
import distribution as dist
import mkrelease
import run_kernel
import test_ad26_packages as pkgs
import test_distribution
import test_install
from test_ad12_terminal import key, mon, typed

ROOT = dist.ROOT
OUT = ROOT / 'target/ad26eve'
MEDIUM = OUT / 'medium'
DISK = OUT / 'disk.img'
BASE = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx')
HOOK = b'module hook '
NOTES = b'written by the user\n'
# Every installed module and its version; tool changes with the boots.
MODULES = {'tool': 1, 'lua': 1, 'js': 1, 'jq': 1, 'sql': 1}
SETUP = [
    'mkdir Demo', 'cd Demo', 'echo written by the user >notes',
    '''echo "print('Lua '..(6*7))" >test.lua''',
    '''echo "print('QuickJS '+(7*7))" >test.js''',
    '''echo '{"answer":42}' >data''',
    '''echo "for l in io.lines('data') do print(l) end" >data.lua''',
    'echo data >bad',
    'echo "begin; create table t(x); insert into t values(42); commit;" >init',
    '''echo "select 'saved '||sum(x) from t;" >check''',
    '''echo "begin; insert into t values(100); select 'pending '||sum(x) from t;" >hold''',
    'echo "with recursive n(i) as (values(1) union all select i+1 from n) select sum(i) from n;" >>hold',
]
SAVED = ('sql db <check', 0, ['out saved 42'])
# (command, exit status, the lines it prints), in the order typed.
TOOLS = [
    ('lua test.lua', 0, ['out Lua 42']),
    ('js test.js', 0, ['out QuickJS 49']),
    ('lua data.lua | jq .answer', 0, ['out 42']),
    ('jq . <bad', 5, ['err jq: parse error: Invalid numeric literal at line 2, column 0']),
    ('sql db <init', 0, []),
    SAVED,
    ('sql db <hold', 130, ['out pending 142', 'out ^C']),
    SAVED,
    ('tool one', 0, ['out tool 1 one']),
]
BOOTS = {
    'tools': TOOLS,
    'control': [('tool control', 0, ['out tool 1 control']), ('cat /Hook/do', 0, ['out upgrade'])],
    'upgrade': [('tool two', 0, ['out tool 2 two'])],
    'rollback': [('tool three', 0, ['out tool 1 three']), ('cat notes', 0, ['out written by the user']), SAVED],
    'remove': [('tool four', 127, ['err shell: tool: command not found. Try help or Tab for installed names.']),
               ('cat notes', 0, ['out written by the user']), SAVED],
}


def require(ok, message):
    if not ok:
        raise SystemExit(f'test_ad26_eve: {message}')


def image(stage, session):
    over = OUT / 'overlay'
    shutil.rmtree(over, ignore_errors=True)
    shutil.copytree(MEDIUM / 'overlay', over)
    shutil.copyfile(session, over / 'Modern/Session.ELF')
    (stage / 'TempleOS.IMG').write_bytes(dist.mkimage.build_image([str(ROOT / 'patches'), str(over)]))


def build():
    """The test medium in MEDIUM and the release control's RAM disk in OUT/control."""
    for folder in (MEDIUM, OUT / 'control'):
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
    pkgs.OUT.mkdir(parents=True, exist_ok=True)
    made = pkgs.packages()
    upgrade = made / 'tool2.XFILE'
    with tempfile.TemporaryDirectory() as tmp:
        kit = Path(tmp)
        dist.export(kit, dict(dist.DEVELOPER, install='Install'))
        over = dist.overlay(kit, dist.DEVELOPER, MEDIUM, live=True)
        folder = MEDIUM / 'packages'
        rows = []
        for name in MODULES:
            shutil.copyfile(made / f'{name}1.XFILE' if name == 'tool' else made / f'{name}.XFILE',
                            folder / f'{name}.XFILE')
            rows.append(f'(b"{name}", include_bytes!("{name}.XFILE")),\n')
        table = folder / 'modules.rs'
        table.write_text((folder / 'packages.rs').read_text(encoding='ascii').replace('&[\n', '&[\n' + ''.join(rows), 1),
                         encoding='ascii', newline='\n')
        control, hooked = OUT / 'control/Session.ELF', OUT / 'Session.ELF'
        dist.guest_sdk.build(kit, kit / 'apps/session.rs', control, packages=table, cfg='session_product')
    subprocess.run(['rustc', *dist.guest_sdk.FLAGS, '-C', 'opt-level=z', '--cfg', 'distribution',
                    '--cfg', 'session_product', '--cfg', 'session_modules', '-o', hooked,
                    ROOT / 'tools/apps/session.rs'], check=True,
                   env=dict(os.environ, TOS_PACKAGES=str(table), TOS_UPGRADE=str(upgrade)))
    new = upgrade.read_bytes()
    test = hooked.read_bytes()
    require(HOOK in test and new in test, 'the test Session.ELF lacks the hook')
    for name, path in (('control', control), ('builder', over / 'Modern/Session.ELF'), ('live', over / 'Modern/Live.ELF')):
        data = path.read_bytes()
        require(HOOK not in data and b'Hook/do' not in data and new not in data, f'the {name} supervisor holds the hook')
    image(OUT / 'control', control)
    image(MEDIUM, hooked)
    print(f'medium: {(MEDIUM / "TempleOS.IMG").stat().st_size} of {ci.IMAGE_MAX} bytes', flush=True)
    os.environ.setdefault('SOURCE_DATE_EPOCH', '1767225600')
    mkrelease.build(bundle=MEDIUM)


def release_slot(disk):
    """Slot A of `disk` with the medium's kernel and the release control's RAM disk."""
    with (MEDIUM / 'Boot.img').open('rb') as f:
        kernel = ci.fat_read(f, mkrelease.START)([b'EFI        ', b'TOS        ', b'KERNEL  EFI'])
    path = OUT / 'control/K.efi'
    path.write_bytes(kernel)
    ci.write_slot(disk, 'a', path, OUT / 'control/TempleOS.IMG')
    with disk.open('rb') as f:
        copies = [ci.read_blocks(f, ci.STATE_START + c, 1) for c in ci.COPY_AT]
    ci.write_record(disk, ci.winner(copies)[2], ['stamp_a=slot'])


def wait(line):
    return f'\x05{line}\n'


def capture(name):
    return '\x01\x01' + mon(f'screendump {(OUT / name).relative_to(ROOT).as_posix()}.ppm')


def command(line, status=0):
    if status == 130:
        return typed(line) + '\n' + wait('proc 4: term out pending') + key('ctrl-c') + wait('proc 4: term status 130 ')
    return typed(line) + '\n' + wait(f'proc 4: term status {status} ')


def keys_for(name):
    before = SETUP if name == 'tools' else ['cd Demo']
    keys = 'Term log\n' + wait('proc 4: term shell started') + ''.join(map(command, before))
    keys += ''.join(command(line, status) for line, status, _ in BOOTS[name])
    keys += capture(name)
    step = {'tools': 'upgrade', 'rollback': 'remove'}.get(name)
    if step:
        keys += (command('mkdir /Hook') if name == 'tools' else '') + command(f'echo {step} >/Hook/do')
    if name == 'upgrade':
        keys += (key('meta_l-spc') + '\x01AgentPanel\n' + wait('proc 1: sup started AgentPanel')
                 + '\x01\x01previous tool\n' + wait('app previous: tool version 1') + capture('panel')
                 + key('ctrl-q') + wait('proc 1: sup AgentPanel exit 0'))
    return keys + '\x01' + mon('quit')


def transcript(log):
    """The commands of BOOTS as Term printed them: [(command, status, lines)]."""
    rows = []
    for line in log.splitlines():
        if m := re.match(r'proc 4: term out /Demo \$ (.*)', line):
            rows.append([m[1], None, []])
        elif rows and (m := re.match(r'proc 4: term status (\d+) ', line)):
            rows[-1][1] = int(m[1])
        elif rows and (m := re.match(r'proc 4: term ((?:out|err) .*)', line)):
            rows[-1][2].append(m[1])
    return [tuple(r) for r in rows]


def judge(name, log):
    lines = log.splitlines()
    want = BOOTS[name]
    got = [r for r in transcript(log) if r[0] not in SETUP and not r[0].startswith(('echo ', 'mkdir '))]
    require(got == want, f'{name}: transcript {got!r}')
    require('select: starting slot A' in lines and 'boot profile: modern' in lines
            and 'modern: session supervisor /Modern/Session.ELF' in lines, f'{name}: not the installed Eve')
    require(not any(x == 'halted' or x.startswith(('fault 0x', 'panic')) for x in lines) and 'nvme: sdk:' not in log,
            f'{name}: the kernel halted, panicked or saw the compiler volume')
    hooks = [x for x in lines if 'module hook' in x]
    step = {'upgrade': 'upgrade', 'remove': 'remove'}.get(name)
    require(hooks == ([f'proc 1: module hook {step} 0'] if step else []), f'{name}: hook lines {hooks}')
    installs = {m[1]: int(m[2]) for m in (re.fullmatch(r'app install: (\S+) version (\d+)', x) for x in lines) if m}
    first = {n: 1 for names in dist.DEVELOPER.values() for n in names.split()} | {'wasi': 2} | MODULES
    require(installs == {'tools': first, 'upgrade': {'tool': 2}}.get(name, {}), f'{name}: installs {installs}')
    if name == 'remove':
        require('tool missing: move Base-tool aside' in log, 'provisioning did not meet the removed package')


def controls(name, log):
    """judge() must refuse this boot's log with any one result changed."""
    bad = [log.replace(f'term {text}', f'term {text}0') for _, _, out in BOOTS[name] for text in out]
    bad += [log.replace(f'term status {status} ', 'term status 9 ') for _, status, _ in BOOTS[name]]
    bad += [log + '\nproc 1: module hook upgrade 0', log + '\napp install: tool version 3', log + '\npanic']
    for changed in bad:
        require(changed != log, f'{name}: a control changed nothing')
        try:
            judge(name, changed)
        except SystemExit:
            continue
        raise SystemExit(f'test_ad26_eve: {name}: the judge accepted a changed log')


def drive(name, disk):
    """The project Demo and tool's installed version (None when absent), read by the host."""
    with tempfile.TemporaryDirectory() as tmp:
        app_export.extract(disk, tmp)
        modern = Path(tmp) / 'Modern'
        files = {p.name: p.read_bytes() for p in (modern / 'Files/Demo').iterdir()}
        with closing(sqlite3.connect(modern / 'Files/Demo/db')) as db:
            require(db.execute('select x from t').fetchall() == [(42,)], f'{name}: the SQLite row changed')
        tool = modern / 'Apps/tool/App.TXT'
        version = re.search(rb'^version=(\d+)$', tool.read_bytes(), re.M)[1] if tool.exists() else None
    return files, version and int(version)


def boot(name, disk):
    record = {}
    log = run_kernel.run(timeout=240, esp=False, image=str(MEDIUM / 'TempleOS.IMG'), keys=keys_for(name),
                         ready=('proc 1: ready session', 1), record=record,
                         qemu_args=f'{BASE} -cpu host -nic none -drive file={disk.relative_to(ROOT).as_posix()},'
                                   'format=raw,if=none,id=nv0 -device nvme,serial=ad26eve,drive=nv0,bootindex=0')
    (OUT / f'{name}.log').write_text(log, newline='\n')
    judge(name, log)
    controls(name, log)
    return record['run']


def main():
    os.chdir(ROOT)
    OUT.mkdir(parents=True, exist_ok=True)
    build()
    test_install.env()
    os.environ['TOS_RELEASE'] = '1'
    test_install.blank(DISK.relative_to(ROOT), '512M')
    test_distribution.install_bundle(MEDIUM, DISK, BASE)
    print('ok install: Eve installed from the live session onto a blank disk', flush=True)
    project, ran = None, b''
    for name, runs, version in (('tools', b'1 one\n', 1), ('control', b'1 control\n', 1), ('upgrade', b'2 two\n', 1),
                                ('rollback', b'1 three\n', 1), ('remove', b'', None)):
        disk = DISK
        if name == 'control':
            disk = OUT / 'control.img'
            shutil.copyfile(DISK, disk)
            release_slot(disk)
        run = boot(name, disk)
        files, tool = drive(name, disk)
        require(files.pop('log') == ran + runs, f'{name}: wrong run log')
        project = project or files
        require(files == project and files['notes'] == NOTES, f'{name}: project files changed')
        require(tool == version, f'{name}: tool version {tool} on the disk')
        if name != 'control':
            ran += runs
        print(f'ok {name}: {run}', flush=True)
    print('test_ad26_eve: ok')


if __name__ == '__main__':
    main()
