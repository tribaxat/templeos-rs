"""AD17 acceptance, step T8 of docs/Hard-Work-Decomposition.md, issue #325 (docs/AD17-Build.md):
an application edited, built, installed and launched in the guest, in a VM with no network device
at all, which is the proof that no build host took part. That proof is QEMU's "-nic none", which
boot() sets and main() refuses to combine with another network option; the row `ad17.nonet` only
shows that the calls fail, which they also do in this kernel, built without KERNEL_NET.

Usage: py -I tools/scripts/test_ad17_local.py [SDK image]

The SDK image defaults to target/sdk/sdk.img (docs/AD17-SDK.md); without it the test is "not run"
(exit 2).
1. Makes target/ad17local/disk.img (256 MiB) and installs onto it with a compatibility boot, as
   test_ad7_services.py does.
2. Builds the runtime and `build` as test_ad17_wasi.py does, and the shell, the terminal, the
   editor, the stand-in runtime tools/fixtures/ad17/spew.rs and the supervisor
   tools/fixtures/ad17/local_sup.rs.
3. Boots the modern profile of a KERNEL_NVME=qemu kernel twice under TOS_QEMU_ARGS_BASE (default
   "-accel whpx -cpu host") with "-nic none" and the SDK image as NVMe namespace 2, and types into
   the desktop through the QEMU monitor (KEYS_FIRST, each step after the log line it waits for):
   first boot: the launcher starts the terminal; `cd app`; `Edit main.rs:9` opens the editor,
   where the user adds `missing();` at line 9 and saves; `build Fixed 1` fails with rustc's
   diagnostic `main.rs:9:5: error[E0425]: ...`; `Edit main.rs:9:5` opens the diagnostic's line,
   which the user deletes and saves; `build Fixed 1` builds, and the supervisor installs the
   project; the launcher starts `Fixed`; a third `build Fixed 1` is cancelled with Ctrl+C four
   seconds after its start, while rustc runs (the link takes under a second, too short to aim a
   key at); Ctrl+Q ends the terminal. The supervisor then builds tools/fixtures/ad17/float.rs as
   `Float` and runs it (floats across calls and into the sysroot, #459), hard-cancels a build whose runtime is
   spew.rs once spew.rs has written the linker's output Link.TMP (no App.ELF stays), runs a build
   whose runtime grant (64 MiB) rustc.wasm exceeds (it removes the stale Link.TMP), and one whose
   runtime is spew.rs, which floods its output and never ends (the 12 KiB relay bound and the
   120-second bound).
   second boot, the same drive C: the launcher starts `Fixed` again.
The oracle is the serial log (judge()): every row's `test ad17.<row> pass`, the steps in order, the
kernel's counts equal at the start and the end of the first boot (every process ended), no network device found, and no
halt or fault dump. The screen dumps target/ad17local/build-error.ppm and build-built.ppm show the
terminal after the failed and the successful build. It prints the guest build times.
Process numbers are a counter in the kernel, so the waits name them (PIDS): a change to the boot's
launches moves them, and the run then stops at the first wait with its line.
Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX and rustc with the x86_64-unknown-none target.
"""
import os
import re
import shutil
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage  # noqa: E402
import run_kernel  # noqa: E402
import test_ad17_wasi as ad17w  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
from tos_ref import QEMU_DIR, ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad17local')
DISK = 'target/ad17local/disk.img'
# Run.TXT's images after the supervisor, in its argument order.
IMAGES = [('Wasi.ELF', None), ('Build.ELF', None), ('Shell.ELF', 'tools/apps/shell.rs'),
          ('Term.ELF', 'tools/apps/term.rs'), ('Edit.ELF', 'tools/apps/edit.rs'),
          ('Spew.ELF', 'tools/fixtures/ad17/spew.rs')]
ROWS = ['ad17.nonet', 'ad17.cancel', 'ad17.float', 'ad17.link', 'ad17.grant', 'ad17.timeout']
# The kernel's process numbers in the first boot: the supervisor 1, the terminal 2 and its shell
# 3, then each launch from the shell or the launcher in turn (a build launches the runtime next).
PIDS = dict(term=2, edit1=4, build1=5, edit2=7, build2=8, fixed=10, build3=11, wasi3=12)


def mon(cmd):
    return '\x02' + cmd + '\n'


def key(name):
    return mon(f'sendkey {name}')


def wait(text):
    return '\x05' + text + '\n'


def proc(name, text):
    return wait(f'proc {PIDS[name]}: {text}')


def dump(name):
    return mon('screendump ' + os.path.join(OUT, name + '.ppm').replace(os.sep, '/')) + '\x01'


KEYS_FIRST = ''.join([
    key('alt-spc'), key('down'), key('ret'),                         # Edit, Term, build...: Term
    proc('term', 'term shell started'), 'cd app\n',
    'Edit main.rs:9\n', proc('edit1', 'open '),
    '    missing();\n', key('ctrl-s'), proc('edit1', 'saved '), key('esc'), proc('edit1', 'bye'),
    'build Fixed 1\n', proc('build1', 'build failed: '), '\x01', dump('build-error'),
    'Edit main.rs:9:5\n', proc('edit2', 'open '),
    key('ctrl-left'), key('shift-down'), key('backspace'), key('ctrl-s'), proc('edit2', 'saved '),
    key('esc'), proc('edit2', 'bye'),
    # The supervisor installs once App.TXT appears, which can be before the build prints (#693).
    'build Fixed 1\n', wait(f'proc {PIDS["build2"]}: build built: \x1fproc 1: sup installed Fixed'), '\x01',
    dump('build-built'),
    key('alt-spc'), key('down'), key('ret'), wait('proc 1: sup Fixed exit'),      # Edit, Fixed, Term...
    'build Fixed 1\n', proc('build3', 'build Build location: '), '\x01\x01', key('ctrl-c'), proc('term', 'term cancel'),
    '\x01', key('ctrl-q'), wait('proc 1: sup Term exit'),
])
KEYS_SECOND = key('alt-spc') + key('down') + key('ret')


def build():
    """Every image; their `size crc` arguments in IMAGES order."""
    ad17w.OUT = OUT
    ad17w.build()   # Wasi.ELF and Build.ELF into OUT
    look = ad6.look_args()   # the terminal and the editor include desktop/src/look.rs
    for elf, src in [('LocalSup.ELF', 'tools/fixtures/ad17/local_sup.rs')] + [i for i in IMAGES if i[1]]:
        subprocess.run([ad6.RUSTC, *ad17w.FLAGS, '-C', 'opt-level=1', '-C', 'strip=debuginfo', *look,
                        '-o', os.path.join(OUT, elf), os.path.join(ROOT, src)], check=True)
    sizes = []
    for elf, _ in IMAGES:
        data = open(os.path.join(OUT, elf), 'rb').read()
        sizes.append(f'{len(data)} {zlib.crc32(data):08x}')
    return sizes


def image(phase, sizes):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    elfs = ['LocalSup.ELF'] + [e for e, _ in IMAGES]
    for elf in elfs:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/LocalSup.ELF {phase} {" ".join(sizes)}\n' + ''.join(f'/Modern/{e}\n' for e in elfs[1:]))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def boot(phase, sizes, base, sdk, keys):
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5', 'KERNEL_NET', 'KERNEL_NET_CASE'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    os.environ['TOS_QEMU_ARGS'] = (
        f'{base} -nic none -drive file={DISK},format=raw,if=none,id=nv0 '
        f'-drive file={sdk},format=raw,if=none,id=sdk,readonly=on '
        '-device nvme,serial=ad17l0,id=nvme0,drive=nv0 -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
    log = run_kernel.run(keys=keys, timeout=1200, image=image(phase, sizes), boot_profile=b'modern',
                         ready=('ad17local', 1))
    with open(os.path.join(OUT, f'{phase}.log'), 'w', newline='\n') as f:
        f.write(log)
    return log


def adds_network(args):
    """The first QEMU option of `args` that adds a network: -netdev, -nic or -net other than none,
    or -device of a model QEMU lists under "Network devices"."""
    out = subprocess.run([os.path.join(QEMU_DIR, 'qemu-system-x86_64'), '-device', 'help'],
                         capture_output=True, text=True).stdout
    nics = set(re.findall(r'^name "([^"]+)"', out.split('Network devices:')[1].split('\n\n')[0], re.M))
    assert 'rtl8139' in nics and 'virtio-net-pci' in nics, 'QEMU lists no network devices'
    for opt, val in zip(args, args[1:] + ['']):
        if opt == '-netdev' or opt in ('-nic', '-net') and val != 'none' or opt == '-device' and val.split(',')[0] in nics:
            return f'{opt} {val}'
    return None


def ordered(fails, lines, wants):
    """Each of `wants` starts a line, in this order; a tuple's texts in any order among themselves."""
    i = 0
    for w in wants:
        ends = []
        for x in w if isinstance(w, tuple) else (w,):
            j = next((j for j in range(i, len(lines)) if lines[j].startswith(x)), None)
            if j is None:
                fails.append(f'missing or out of order: {x}')
                return
            ends.append(j + 1)
        i = max(ends)


def common(log, lines):
    fails = []
    if any(x == 'halted' or x.startswith('fault 0x') for x in lines) or any(x.startswith('panic') for x in lines):
        fails.append('the kernel halted, panicked or dumped a fault')
    if any(re.match(r'(net|virtio-net|e1000)\b', x) for x in lines):
        fails.append('a network device was found')
    if 'draw failed' in log:
        fails.append('the window service refused a draw')
    return fails


def judge_first(log):
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((x for x in lines if x.startswith('modern CPU:')), 'CPU check refused')
    fails = common(log, lines)
    p = {k: f'proc {v}: ' for k, v in PIDS.items()}
    ordered(fails, lines, [
        'proc 1: sup setup ok', 'proc 1: test ad17.nonet pass', 'proc 1: ready ad17local',
        p['term'] + 'term shell started', p['term'] + 'term out / $ cd app', p['term'] + 'term out /app $ Edit main.rs:9',
        p['edit1'] + 'open ', p['edit1'] + 'saved ', p['edit1'] + 'bye',
        p['term'] + 'term out /app $ build Fixed 1',
        p['build1'] + 'build Build location: Local - rustc.wasm and wild.wasm of the SDK drive L, project app, app Fixed 1',
        # The terminal's transcript holds its rows, 78 columns wide.
        p['term'] + 'term out build Build location: Local - ',
        p['term'] + 'term out main.rs:9:5: error[E0425]: cannot find function `missing` in this scope',
        p['term'] + 'term out build failed: rustc: exit 1',
        p['edit2'] + 'open ', p['edit2'] + 'saved ', p['edit2'] + 'bye',
        (p['build2'] + 'build built: app/App.ELF ', 'proc 1: sup installed Fixed 0'),
        'proc 1: sup Fixed said built in the guest', 'proc 1: sup Fixed exit 7',
        # The hard cancel of `build` ends the runtime it launched first.
        p['build3'] + 'build Build location: ', p['term'] + 'term cancel', f'proc {PIDS["wasi3"]} cancelled',
        f'proc {PIDS["build3"]} cancelled', 'proc 1: sup Term exit', 'proc 1: test ad17.cancel pass',
        'proc 1: sup Float exit 0: float ok', 'proc 1: test ad17.float pass',
        'proc 1: sup link cancel: Link.TMP true, status -200', 'proc 1: test ad17.link pass',
        'proc 1: sup build: build failed: ', 'proc 1: test ad17.grant pass',
        'proc 1: sup build: build failed timeout: the build passed 120 seconds', 'proc 1: test ad17.timeout pass',
        'proc 1: sup runtime restored', 'proc 1: sup done', 'modern: every process has ended',
    ])
    if not any(x.startswith(p['term'] + 'term out build built: app/App.ELF ') for x in lines):
        fails.append('the terminal does not show the built line')
    verdicts = dict(m.groups() for m in (re.search(r'proc 1: test (ad17\.\w+) (pass|fail)$', x) for x in lines) if m)
    fails += [f'{row}: {verdicts.get(row, "missing")}' for row in ROWS if verdicts.get(row) != 'pass']
    # The cancel ended the build while rustc ran.
    if any(x.startswith(p['wasi3'] + 'wasirt: ') for x in lines):
        fails.append('the cancelled build reached the end of rustc')
    counts = {m.group(1): re.sub(r' heap \d+', '', m.group(2)) for m in
              (re.match(r'modern counts (\w+): (.*)', x) for x in lines) if m}
    if 'start' not in counts or counts['start'] != counts.get('end'):
        fails.append(f'counts start and end differ: {counts}')
    for name in ('build-error', 'build-built'):
        if not os.path.exists(os.path.join(OUT, name + '.ppm')):
            fails.append(f'no screen dump {name}.ppm')
    return fails, None


def judge_second(log):
    lines = log.splitlines()
    fails = common(log, lines)
    ordered(fails, lines, ['proc 1: ready ad17local', 'proc 1: sup Fixed said built in the guest',
                           'proc 1: sup Fixed exit 7', 'proc 1: sup done'])
    return fails


def main():
    sdk = sys.argv[1] if len(sys.argv) > 1 else os.path.join('target', 'sdk', 'sdk.img')
    if not os.path.isfile(os.path.join(ROOT, sdk)):
        print(f'not run: no SDK image {sdk} (docs/AD17-SDK.md, "Commands")')
        return 2
    os.makedirs(OUT, exist_ok=True)
    for name in ('build-error', 'build-built'):
        if os.path.exists(os.path.join(OUT, name + '.ppm')):
            os.remove(os.path.join(OUT, name + '.ppm'))
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    net = adds_network(base.split())
    if net:
        print(f'not run: TOS_QEMU_ARGS_BASE adds a network ({net}); boot() adds "-nic none" and nothing else may')
        return 2
    ad7.OUT, ad7.DISK = OUT, DISK
    ad7.install(base)
    sizes = build()
    log = boot('first', sizes, base, sdk, KEYS_FIRST)
    fails, not_run = judge_first(log)
    if not_run:
        print('not run:', not_run)
        return 2
    for x in log.splitlines():
        if re.search(r'proc \d+: (test ad17|sup |wasirt: |term out (build|main\.rs))|modern counts', x):
            print(' ', x[:200])
    if not fails:
        log = boot('second', sizes, base, sdk, KEYS_SECOND)
        fails += [f'second boot: {f}' for f in judge_second(log)]
        for x in log.splitlines():
            if x.startswith('proc 1: sup '):
                print(' ', x)
    for f in fails:
        print('FAIL', f)
    print('test_ad17_local:', 'FAIL' if fails else 'ok')
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
