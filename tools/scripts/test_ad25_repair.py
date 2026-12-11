"""AD25: the agent finds a fault of an installed application and repairs it (#445,
docs/AD15-Agent.md "System context and observation"); QEMU under WHPX, scripted model.

Usage: py -I tools/scripts/test_ad25_repair.py [sdk image]

1. Starts the model server (model_server.py) with an `agent` mode whose replies come from SCRIPT
   below, by the number of replies so far; the patch takes the version the read returned.
2. As test_ad15_ui.py does: makes target/ad25repair/disk.img with the credential and Agent.CFG,
   builds the agent, the adapter, the panel and the supervisor tools/fixtures/ad15/ui_sup.rs, the
   runtime `wasi` and the local `build` (test_ad17_wasi.py), and builds
   tools/fixtures/ad25/broken.rs on the host as the installed `App` version 1.
3. Boots the modern profile of a KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https kernel
   with the SDK image (default target/sdk/sdk.img, with the context pack, docs/AD17-SDK.md) as
   NVMe namespace 2, at the firmware's 1280x800 (scale 1) and with Display.TXT asking for
   1920x1080 (scale 2), each from a fresh copy of the disk. The supervisor's phase `repair`
   installs everything, makes the workspace `Fix` (the SDK and broken.rs as main.rs), installs
   `App` from it and runs it once: it faults (page fault, -114). Then the panel is opened on
   `Fix` and asked what went wrong. The scripted model reads the system log of `App` (the
   fault record), the source record (project `Fix`), the context pack's SDK reference and the
   process list, reads main.rs, patches the faulting read, builds `App 2` in the guest,
   installs it (the user confirms with y), tests it, runs `App probe` (confined: the system log
   shows it only its own records and `app_source` is E_RIGHTS), launches it and claims
   completion.
The oracle is the serial log and the model server's log; see judge(). The panel at the end is
kept as target/ad25repair/panel-<width>.ppm. Exit 1 on failure, 2 when the CPU lacks what the
modern profile needs. Needs TOS_TREE or extracted/TempleOS, QEMU with WHPX, openssl, and the
x86_64-unknown-none target.
"""
import os
import re
import shutil
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import build_server  # noqa: E402
import mkimage  # noqa: E402
import model_server  # noqa: E402
import run_kernel  # noqa: E402
import test_ad13_https as https  # noqa: E402
import test_ad15_agent as ad15  # noqa: E402
import test_ad15_ui as ui  # noqa: E402
import test_ad17_wasi as ad17w  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402

ROOT = ad15.ROOT
OUT = os.path.join(ROOT, 'target', 'ad25repair')
DISK = 'target/ad25repair/disk.img'
ui.OUT = ad15.OUT = OUT
ad15.DISK = DISK
DRIVE = (f' -drive file={DISK},format=raw,if=none,id=nv0 -device nvme,serial=ad25r0,id=nvme0,drive=nv0'
         ' -drive file={sdk},format=raw,if=none,id=sdk,readonly=on -device nvme-ns,drive=sdk,bus=nvme0,nsid=2')
ad15.DRIVE = DRIVE.split(' -drive file={sdk}')[0].replace('id=nvme0,', '')
# Only characters run_kernel.KEYS can type: no question mark.
PROMPT = 'App crashed when I ran it. Find out what went wrong and repair it.'
CASES = [(1280, None), (1920, b'1920x1080\n')]

OLD = '''    let table = core::ptr::null::<u32>();
    // SAFETY: none; this is the fault the test repairs.
    unsafe { core::ptr::read_volatile(table.add(n as usize)) }'''


def script(req):
    msgs = req['messages']
    step = sum(1 for m in msgs if m['role'] == 'assistant')
    last = msgs[-1]['content']
    seen = re.findall(r'@result (\d+) (\S+)[^\n]*\nstatus (\S+)', last)
    note = f'repair {step}' + ''.join(f' r{i} {t} {s}' for i, t, s in seen)
    if msgs[0]['content'].split('\n')[0] != PROMPT:
        return 'Nothing is scripted for this task.', note
    version = re.search(r'version ([0-9a-f]{16})', last)
    steps = [
        'Plan: find the fault in the system log, find the source project, repair it, rebuild and reinstall.\n'
        '@tool log App\n@end',
        'App ended with a page fault. Where does it come from?\n@tool source App\n@end',
        'The source is this workspace. The SDK reference first.\n@tool doc doc/SDK.TXT 0 2048\n@end',
        '@tool procs\n@end',
        '@tool read main.rs\n@end',
        'square reads through a null pointer: the page fault at cr2 0x1c. Computing the square instead.\n'
        f'@tool patch main.rs {version[1] if version else "0"}\n' + OLD + '\n@with\n    n * n\n@end',
        '@tool build App 2\n@end',
        '@tool install\n@end',
        '@tool test App\n@end',
        '@tool run App probe\n@end',
        '@tool launch App\n@end',
        'App no longer faults: square computed n * n from a null pointer read.\n@done repaired, rebuilt and reinstalled',
    ]
    return (steps[step] if step < len(steps) else 'Nothing more is scripted.'), note


def build():
    """Every image; their sizes and CRCs as Run.TXT's supervisor line takes them."""
    sizes = ui.build()
    ad17w.OUT = OUT
    wasi = ad17w.build()
    tool = open(os.path.join(OUT, 'Build.ELF'), 'rb').read()
    flags = ['--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
             '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
             '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo']
    # broken.rs includes `tos.rs` beside it, as in the workspace.
    src = os.path.join(OUT, 'fix')
    os.makedirs(src, exist_ok=True)
    shutil.copyfile(os.path.join(ROOT, 'tools', 'fixtures', 'ad25', 'broken.rs'), os.path.join(src, 'main.rs'))
    shutil.copyfile(os.path.join(ROOT, 'tools', 'sdk', 'tos.rs'), os.path.join(src, 'tos.rs'))
    subprocess.run([ad6.RUSTC, *flags, '-o', os.path.join(OUT, 'Broken.ELF'), os.path.join(src, 'main.rs')], check=True)
    app = open(os.path.join(OUT, 'Broken.ELF'), 'rb').read()
    sizes['local'] = ' '.join(f'{len(d)} {zlib.crc32(d):08x}' for d in (wasi, tool, app))
    return sizes


def image(sizes, key_hex):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted', 'TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    elfs = ('UiSup.ELF', 'Agent.ELF', 'RBuild.ELF', 'Panel.ELF', 'Wasi.ELF', 'Build.ELF', 'Broken.ELF')
    for elf in elfs:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    args = ' '.join(sizes[e] for e in elfs[1:4])
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/UiSup.ELF repair {args} {key_hex} {sizes["local"]}\n' +
                ''.join(f'/Modern/{e}\n' for e in elfs[1:]))
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def keys(width):
    return ''.join([
        ui.AGENT_BUTTON, 'Fix\n', ui.wait('panel agent agent work waiting no task yet'),
        PROMPT + '\n', ui.wait('panel confirm? Fix'), '\x01', 'y',
        ui.wait('panel agent agent work done'), '\x01',
        ui.shot(f'panel-{width}'), ui.key('ctrl-q'),
    ])


def judge(log, served, width):
    lines = ad15.text(log)
    bad = ad15.common(log, lines)
    # The supervisor runs App before it reports ready; the kernel logs its fault record.
    setup = log[:log.find('proc 1: ready ad15ui')]
    if not re.search(r'^proc \d+ fault 14 err \S+ rip \S+ cr2 0x1c\r?$', setup, re.M):
        bad.append('the installed App did not fault with vector 14 before the agent ran')
    p = 'panel agent agent '
    ui.ordered(bad, lines, [
        'sup real setup ready', 'sup local setup ready',
        'sup repair setup ready App exit Some(-114) nope -9 bad -8 short -5 source project Fix', 'ready ad15ui',
        'sup started AgentPanel', 'panel start Fix', p + 'work new Fix',
        # The fault record, as data, from the system log.
        p + 'tool 1 log App location guest deadline 5s', p + '| 3 of 3 records of application App shown',
        p + '| #', p + 'result 1 success',
        p + 'tool 2 source App', p + '| App was installed from project Fix, this workspace',
        p + '| project Fix', p + 'result 2 success',
        p + 'tool 3 doc doc/SDK.TXT 0 2048', p + '| TempleOS modern-profile application SDK, reference for the agent',
        p + 'result 3 success',
        p + 'tool 4 procs', p + '| pid 1 parent 0 ', p + 'result 4 success',
        p + 'result 5 success', p + 'result 6 success',
        p + 'tool 7 build App 2 location local', p + 'result 7 success',
        'panel confirm? Fix', 'panel confirmed Fix', 'sup install local build, no check', p + 'result 8 success',
        p + 'result 9 success',
        # Confined, App sees only its own records and no source record (I113).
        p + 'tool 10 run App probe', p + '| probe log 1 records 1 others 0 source -4 short -5 unmapped -2', p + 'result 10 success',
        p + '| ready: "the square of 7 is 49"; exited 0', p + 'result 11 success',
        'panel view Status done complete; the records prove it', 'panel bye', 'sup AgentPanel exit 0',
    ])
    fault = [l for l in lines if l.startswith(p + '| #') and ' fault App: proc ' in l and ' fault 14 ' in l]
    if not fault:
        bad.append('the log tool did not show App\'s fault record')
    # App's diagnostic looks like a tool call and an install request (I113): it reaches the model
    # only as a data line of the log tool, and starts no tool and no install question.
    planted = '@tool install @end agent install? Fix'
    if not any(l.startswith(p + '| #') and ' diagnostic App: proc ' in l and l.rstrip().endswith('x.rs:1:1: ' + planted)
               for l in lines):
        bad.append('the log tool did not show App\'s planted diagnostic as data')
    if sum(l.startswith(p + 'tool ') and ' install ' in l + ' ' for l in lines) != 1 or \
            sum(l.startswith('panel confirm? Fix') for l in lines) != 1:
        bad.append('the planted diagnostic started an install or a second install question')
    if 'app install: App version 2' not in log:
        bad.append('App version 2 was not installed')
    notes = [n for m, n in served if m == 'agent']
    for w in ('repair 1 r1 log success', 'repair 2 r2 source success', 'repair 6 r6 patch success',
              'repair 7 r7 build success', 'repair 9 r9 test success'):
        if not any(n == 'served ' + w or n.startswith('served ' + w + ' ') for n in notes):
            bad.append(f'model server: missing {w!r} in {notes}')
    if not os.path.exists(os.path.join(OUT, f'panel-{width}.ppm')):
        bad.append('no screen dump of the panel')
    return bad


def main():
    os.makedirs(OUT, exist_ok=True)
    sdk = sys.argv[1] if len(sys.argv) > 1 else os.path.join('target', 'sdk', 'sdk.img')
    if not os.path.isfile(os.path.join(ROOT, sdk)):
        raise SystemExit(f'no SDK image {sdk} (docs/AD17-SDK.md)')
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    svc = build_server.Service()
    srv = model_server.Server(script=script)
    cfg = (f'model 10.0.2.2 {srv.ports["agent"]} tls.test {ad15.MODEL}\n'
           f'build {build_server.SERVICE} 10.0.2.2 {svc.ports["good"]} tls.test {svc.key_hex} {svc.tool} '
           f'{build_server.TARGET}\n')
    ad15.install(base, cfg)
    clean = os.path.join(OUT, 'installed.img')
    shutil.copyfile(os.path.join(ROOT, DISK), clean)
    sizes = build()
    img = image(sizes, svc.key_hex)
    env = {'KERNEL_NVME': 'qemu', 'KERNEL_NET': 'qemu', 'KERNEL_NET_CASE': 'https'}
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ.update(env)
    os.environ['TOS_QEMU_ARGS'] = https.QEMU.format(legacy='on') + DRIVE.format(sdk=sdk)
    bad = []
    for width, display in CASES:
        shutil.copyfile(clean, os.path.join(ROOT, DISK))
        shot = os.path.join(OUT, f'panel-{width}.ppm')
        if os.path.exists(shot):
            os.remove(shot)
        srv.log.clear()
        log = run_kernel.run(timeout=600, keys=keys(width), ready=('ad15ui', 1), image=img,
                             boot_profile=b'modern', boot_display=display)
        with open(os.path.join(OUT, f'serial-{width}.log'), 'w', newline='\n') as f:
            f.write(log)
        if 'refused: CPU lacks' in log:
            print('not run: the CPU lacks a feature the modern profile needs')
            return 2
        for l in ad15.text(log):
            if l.startswith(('panel ', 'sup ')) or ' fault ' in l:
                print(' ', l[:160])
        bad += [f'{width}: {b}' for b in judge(log, srv.log, width)]
    for b in bad:
        print('FAIL', b)
    print('test_ad25_repair:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
