"""Build the kernel and boot it in QEMU under OVMF (UEFI, no BIOS), recording the run.

Usage:
  py -I tools/scripts/run_kernel.py [timeout-seconds, default 60] [screenshot.ppm]
  py -I tools/scripts/run_kernel.py --replay target/runs/<id>

Prints the serial output. The kernel boots to the desktop. Once the two terminals of HomeSys.HC
log "prompt", the script opens a third with <CTRL-ALT-T> through the QEMU monitor and types
"Reboot;" there; with QEMU's -no-reboot the reset ends the run. A kernel that faults ends the run
through the isa-debug-exit device. With a screenshot path the device is left out and the reset is
not typed, so the machine keeps running or stays halted; the screen is saved when the timeout
expires. Extra QEMU arguments come from the environment variable TOS_QEMU_ARGS, for example
"-d int,cpu_reset" when the machine resets without a message. The environment variable
TOS_TEST_HC names a HolyC file that the kernel compiles and runs instead of StartOS.HC.

Each run gets its own directory target/runs/<id>/ with its own copies of the kernel, the RAM disk
image, Test.HC and the firmware variable store, so a concurrent build or run cannot replace the files
of a running VM. It also holds serial.log, kernel.map, source.diff (the uncommitted changes against
HEAD) and run.json: the source revision, toolchain versions, build settings, the QEMU command line,
the firmware and image hashes, the typed keys and the result. --replay boots a recorded run's own
kernel and image again with its recorded QEMU arguments and keys, without building, into a new run
directory. The newest TOS_RUNS_KEEP finished runs are kept (20 if not set).

The RAM disk image is built from TOS_TREE (default extracted/TempleOS, read only) with patches/ laid
over it, and cached as target/esp/TempleOS.IMG; TOS_IMAGE=new rebuilds the cache.
"""
import datetime
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
from tos_ref import QEMU_DIR, ROOT, screendumps   # noqa: E402

RUNS = 'target/runs'
IMAGE = os.path.join(ROOT, 'target/esp/TempleOS.IMG')
CODE = os.path.join(QEMU_DIR, 'share/edk2-x86_64-code.fd')
VARS_TEMPLATE = os.path.join(QEMU_DIR, 'share/edk2-i386-vars.fd')


# What the default run types: a new terminal, then a reset that ends QEMU.
REBOOT = '\x14\x01Reboot;\n'
# Monitor key names for the characters that are not their own name.
KEYS = {' ': 'spc', '\n': 'ret', '\b': 'backspace', '-': 'minus', '.': 'dot', ',': 'comma', '!': 'shift-1',
        '"': 'shift-apostrophe', '%': 'shift-5', '*': 'shift-8', ';': 'semicolon', '(': 'shift-9', ')': 'shift-0',
        '=': 'equal', '+': 'shift-equal', '{': 'shift-bracket_left', '}': 'shift-bracket_right', '\\': 'backslash',
        ':': 'shift-semicolon', '/': 'slash', '#': 'shift-3', '_': 'shift-minus', "'": 'apostrophe',
        '&': 'shift-7', '<': 'shift-comma', '>': 'shift-dot', '\x03': 'ctrl-alt-c', '\x04': 'ctrl-alt-d', '\x14': 'ctrl-alt-t'}


def read_log(log):
    with open(log, 'rb') as f:
        return f.read().decode('latin-1')


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for block in iter(lambda: f.read(1 << 20), b''):
            h.update(block)
    return h.hexdigest()


def output(*cmd):
    """A command's output, or its error when it cannot run: a missing tool must not stop the run."""
    try:
        return subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, errors='replace').stdout.rstrip()
    except OSError as e:
        return f'unavailable: {e}'


def cargo():
    return shutil.which('cargo') or os.path.expanduser('~/.cargo/bin/cargo')


def source(run_dir):
    """The source revision, and its uncommitted changes saved as source.diff (untracked files are listed)."""
    diff = output('git', 'diff', 'HEAD', '--binary')
    with open(os.path.join(run_dir, 'source.diff'), 'w', encoding='utf-8', newline='\n') as f:
        f.write(diff + '\n' if diff else '')
    status = output('git', 'status', '--porcelain')
    return {'head': output('git', 'rev-parse', 'HEAD'), 'branch': output('git', 'rev-parse', '--abbrev-ref', 'HEAD'),
            'dirty': bool(status), 'status': status.splitlines(),
            'diff_sha256': hashlib.sha256(diff.encode('utf-8')).hexdigest()}


def toolchain():
    rustc = os.path.join(os.path.dirname(cargo()), 'rustc')
    return {'cargo': output(cargo(), '-V'), 'rustc': output(rustc, '-vV').splitlines(),
            'qemu': output(os.path.join(QEMU_DIR, 'qemu-system-x86_64'), '--version').splitlines()[:1],
            'python': sys.version.split()[0], 'host': platform.platform()}


def build_image():
    """The cached RAM disk image: the read-only original tree with our patched files laid over it."""
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    if os.path.exists(IMAGE) and os.environ.get('TOS_IMAGE') != 'new':
        return {'cache': IMAGE}
    if not os.path.isdir(tree):
        raise SystemExit(f'{tree} is missing: extract the ISO there, or set TOS_TREE to a read-only copy')
    import mkimage
    os.makedirs(os.path.dirname(IMAGE), exist_ok=True)
    tmp = f'{IMAGE}.{os.getpid()}'
    with open(tmp, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches')]))
    os.replace(tmp, IMAGE)   # a concurrent run copies either the old image or the new one, never half
    return {'cache': IMAGE, 'built_from': [tree, 'patches']}


def new_run_dir():
    stamp = datetime.datetime.now().strftime('%Y%m%d-%H%M%S')
    for n in range(1000):
        rel = f'{RUNS}/{stamp}-{os.getpid()}-{n}'
        try:
            os.makedirs(os.path.join(ROOT, rel, 'esp/EFI/BOOT'))
            return rel
        except FileExistsError:
            continue
    raise SystemExit('no free run directory')


def prune(keep):
    """Removes the oldest finished runs beyond `keep`; a run without a result may still be booting."""
    runs = os.path.join(ROOT, RUNS)
    done = []
    for name in sorted(os.listdir(runs)):
        try:
            with open(os.path.join(runs, name, 'run.json')) as f:
                if 'result' in json.load(f):
                    done.append(name)
        except (OSError, ValueError):
            pass
    for name in done[:max(0, len(done) - keep)]:
        shutil.rmtree(os.path.join(runs, name), ignore_errors=True)


def write_manifest(run_dir, manifest):
    with open(os.path.join(ROOT, run_dir, 'run.json'), 'w', encoding='utf-8', newline='\n') as f:
        json.dump(manifest, f, indent=1)
        f.write('\n')


def run(timeout=60, shot=None, keys=REBOOT, test=None, ready=('prompt', 2), shots=None, image=None, replay=None):
    """Boots the kernel and returns its serial log. `keys` is typed once the log holds the line ready[0]
    ready[1] times; in `keys`, byte 0x14 is <CTRL-ALT-T> and byte 0x01 waits two seconds.
    `test` is a HolyC file the kernel runs instead of StartOS.HC, or several, each behind a byte 1
    and a name line: it becomes Test.HC of the boot volume, and the kernel halts after it.
    With a `shots` directory, each log line "shot <name>" saves the screen there as <seq>-<name>.ppm.
    `image` is a RAM disk image to boot instead of the cached one. `replay` is a recorded run directory
    whose kernel, image, Test.HC, QEMU arguments and keys are used again; the other arguments are ignored."""
    # Paths are relative to the repository root: QEMU's fat: drive mishandles a drive-letter colon.
    started = time.time()
    run_dir = new_run_dir()
    abs_dir = os.path.join(ROOT, run_dir)
    boot_efi = os.path.join(abs_dir, 'esp/EFI/BOOT/BOOTX64.EFI')
    manifest = {'id': os.path.basename(run_dir), 'dir': run_dir, 'argv': sys.argv,
                'started': datetime.datetime.now().isoformat(timespec='seconds'),
                'source': source(abs_dir), 'toolchain': toolchain()}
    if replay:
        old_dir = os.path.join(ROOT, replay) if not os.path.isabs(replay) else replay
        with open(os.path.join(old_dir, 'run.json')) as f:
            old = json.load(f)
        shutil.copytree(os.path.join(old_dir, 'esp'), os.path.join(abs_dir, 'esp'), dirs_exist_ok=True)
        for name in ('kernel.map',):
            if os.path.exists(os.path.join(old_dir, name)):
                shutil.copyfile(os.path.join(old_dir, name), os.path.join(abs_dir, name))
        manifest['replay_of'] = old['id']
        manifest['build'] = old['build']
        timeout, keys, ready, shot = old['timeout'], old['keys'], tuple(old['ready']), None
        extra = old['qemu']['extra']
        debug_exit = old['qemu']['debug_exit']
        manifest['image'] = {'source': f'{replay}/esp/TempleOS.IMG'}
    else:
        env = {k: os.environ.get(k) for k in ('KERNEL_FAULT', 'KERNEL_TRACE')}
        cmd = [cargo(), 'build', '-p', 'kernel', '--target', 'x86_64-unknown-uefi']
        manifest['build'] = {'command': cmd[1:], 'profile': 'debug', 'env': env}
        write_manifest(run_dir, manifest)
        built = subprocess.run(cmd, cwd=ROOT, stdout=sys.stderr)
        if built.returncode:
            manifest['result'] = {'build_failed': built.returncode}
            write_manifest(run_dir, manifest)
            raise SystemExit(f'cargo build failed; run recorded in {run_dir}')
        shutil.copyfile(os.path.join(ROOT, 'target/x86_64-unknown-uefi/debug/kernel.efi'), boot_efi)
        if os.path.exists(os.path.join(ROOT, 'target/kernel.map')):
            shutil.copyfile(os.path.join(ROOT, 'target/kernel.map'), os.path.join(abs_dir, 'kernel.map'))
        manifest['image'] = {'source': image} if image else build_image()
        shutil.copyfile(image or IMAGE, os.path.join(abs_dir, 'esp/TempleOS.IMG'))
        if test:
            with open(test, 'rb') as f:
                text = f.read()
            with open(os.path.join(abs_dir, 'esp/Test.HC'), 'wb') as f:   # one program is a bundle of one
                f.write(text if text[:1] == b'\x01' else b'\x01Test\n' + text)
            manifest['test'] = {'source': test}
        if shot:
            keys = None if keys is REBOOT else keys
        extra = os.environ.get('TOS_QEMU_ARGS', '').split()
        debug_exit = not shot
    test_hc = os.path.join(abs_dir, 'esp/Test.HC')
    if os.path.exists(test_hc):
        manifest.setdefault('test', {})['sha256'] = sha256(test_hc)
    manifest['build']['kernel_sha256'] = sha256(boot_efi)
    manifest['image']['sha256'] = sha256(os.path.join(abs_dir, 'esp/TempleOS.IMG'))
    # A fresh variable store each run: a boot order saved under one machine type sends another to the EFI shell.
    shutil.copyfile(VARS_TEMPLATE, os.path.join(abs_dir, 'ovmf-vars.fd'))
    manifest['firmware'] = {'code': CODE, 'code_sha256': sha256(CODE),
                            'vars_template': VARS_TEMPLATE, 'vars_sha256': sha256(VARS_TEMPLATE)}
    log = os.path.join(abs_dir, 'serial.log')
    args = [os.path.join(QEMU_DIR, 'qemu-system-x86_64'), '-m', '2048', *extra,
            '-drive', f'if=pflash,format=raw,readonly=on,file={CODE}',
            '-drive', f'if=pflash,format=raw,file={run_dir}/ovmf-vars.fd',
            '-drive', f'format=raw,file=fat:rw:{run_dir}/esp',
            '-serial', f'file:{run_dir}/serial.log', '-display', 'none', '-monitor', 'stdio', '-no-reboot']
    if debug_exit:
        args += ['-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04']
    manifest['qemu'] = {'args': args, 'extra': extra, 'debug_exit': debug_exit}
    manifest.update(timeout=timeout, keys=keys, ready=list(ready), shot=shot, shots=shots)
    write_manifest(run_dir, manifest)
    p = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
    end, seen, typed = time.monotonic() + timeout, 0, keys
    while p.poll() is None and time.monotonic() < end:
        time.sleep(0.2)
        if shots and os.path.exists(log):
            seen = screendumps(lambda c: (p.stdin.write(c + '\n'), p.stdin.flush()), read_log(log), shots, seen)
        if typed and os.path.exists(log) and read_log(log).count(ready[0]) >= ready[1]:
            for key in typed:
                if key == '\x01':
                    time.sleep(2)
                    continue
                name = KEYS.get(key, 'shift-' + key.lower() if key.isupper() else key)
                p.stdin.write(f'sendkey {name}\n')
                p.stdin.flush()
                time.sleep(0.15)   # QEMU holds a key down for 100 ms
            typed = None
    timed_out = p.poll() is None
    if timed_out:
        if shot:
            p.stdin.write('screendump ' + os.path.abspath(shot).replace(os.sep, '/') + '\n')
            p.stdin.flush()
            time.sleep(2)
        else:
            print(f'no exit after {timeout} s; QEMU stopped', file=sys.stderr)
        p.stdin.write('quit\n')
        p.stdin.flush()
        p.wait(30)
    result = {'qemu_exit': p.returncode, 'timed_out': timed_out, 'keys_typed': keys is not None and typed is None,
              'seconds': round(time.time() - started, 1)}
    if os.path.exists(log):
        result.update(serial_bytes=os.path.getsize(log), serial_sha256=sha256(log))
    manifest['result'] = result
    write_manifest(run_dir, manifest)
    print(f'run recorded in {run_dir}', file=sys.stderr)
    prune(int(os.environ.get('TOS_RUNS_KEEP') or 20))
    if not os.path.exists(log):
        raise SystemExit('QEMU wrote no serial log: it did not start')
    return read_log(log)


if __name__ == '__main__':
    if sys.argv[1:2] == ['--replay'] and len(sys.argv) == 3:
        sys.stdout.write(run(replay=sys.argv[2]))
    elif len(sys.argv) > 3 or sys.argv[1:2] in (['-h'], ['--help']):
        raise SystemExit(__doc__)
    else:
        sys.stdout.write(run(int(sys.argv[1]) if sys.argv[1:] else 60, *sys.argv[2:3],
                             test=os.environ.get('TOS_TEST_HC')))
