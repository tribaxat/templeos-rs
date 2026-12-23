"""Build the kernel and boot it in QEMU under OVMF (UEFI, no BIOS), recording the run.

Usage:
  py -I tools/scripts/run_kernel.py [timeout-seconds, default 60] [screenshot.ppm]
  py -I tools/scripts/run_kernel.py --replay target/runs/<id>

Prints the serial output. The kernel boots to the desktop. Once the two terminals of HomeSys.HC
log "prompt" and Adam logs "Adam serves", the script opens a third with <CTRL-ALT-T> through the
QEMU monitor and types "Reboot;" there; with QEMU's -no-reboot the reset ends the run. A kernel that faults ends the run
through the isa-debug-exit device. With a screenshot path the device is left out and the reset is
not typed, so the machine keeps running or stays halted; the screen is saved when the timeout
expires. Extra QEMU arguments come from the environment variable TOS_QEMU_ARGS, for example
"-d int,cpu_reset" when the machine resets without a message. The environment variable
TOS_TEST_HC names a HolyC file that the kernel compiles and runs instead of StartOS.HC.
Such a file sees the Kernel and Compiler headers only: Adam is not compiled, so a call to an
Adam function such as Copy fails with 'Invalid lval at "Copy"' (#241).
TOS_PROFILE, when set, is written to Profile.TXT of the boot volume and selects the boot profile:
"compatibility" or "modern". The kernel is built with KERNEL_ADAM=dev unless the environment or
build_env sets it otherwise (build_env None removes it): only that developer test build boots
compatibility (Adam), and there it is also the default without the file; any other kernel boots
Eve without the file and refuses compatibility (#775). Release media from mkrelease.py never have it.
TOS_DISPLAY, when set, is written to Display.TXT of the boot volume: the resolution, as WIDTHxHEIGHT,
that the modern profile asks the firmware for (AD11, docs/AD11-Display.md).
TOS_DEBUGKEY_TRACE=1 adds the development Ctrl-Alt-D trace to the kernel build.
TOS_RELEASE=1 builds and boots the release kernel, which emits no guest events.

Each run gets its own directory target/runs/<id>/ with its own copies of the kernel, the RAM disk
image, Test.HC and the firmware variable store, so a concurrent build or run cannot replace the files
of a running VM. It also holds serial.log, kernel.map, source.diff (the uncommitted changes against
HEAD) and run.json: the source revision, toolchain versions, build settings, the QEMU command line,
the firmware and image hashes, the typed keys and the result, or the stage that failed and why.
An additive guest_events section records bounded structured serial evidence after the VM stops;
it does not classify the run as accepted. Opt-in development kernels emit this format.
--replay boots a recorded run's own kernel and image again with its recorded firmware, QEMU arguments
and keys, without building, into a new run directory; it refuses to start when a boot file or the
firmware no longer has its recorded hash. Of the finished runs, the TOS_RUNS_KEEP (20 if not set) that
ended last are kept; a run that has no result yet is never removed.

The RAM disk image is built from TOS_TREE (default extracted/TempleOS, read only) with patches/ laid
over it, and cached as target/esp/TempleOS.IMG; TOS_IMAGE=new rebuilds the cache.
"""
import datetime
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
from tos_ref import QEMU_DIR, ROOT, screendumps   # noqa: E402
import guest_events   # noqa: E402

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


def readiness(text, stage):
    """(count, prompted, opened): the validated `ready` events of `stage` once a protocol marker appears, else
    text matches (legacy logs), with count -1 when the protocol part is malformed, oversized or over budget, so
    readiness fails closed; the set of task numbers that prompted (`prompt.task`), None when the kernel names
    none; and the task numbers <CTRL-ALT-T> opened (`ctrlaltt.task`), in order."""
    marker = guest_events.PREFIX
    if not (text.startswith(marker) or '\n' + marker in text):
        return text.count(stage), None, []
    decoder = guest_events.Decoder()
    events = decoder.feed(text[:guest_events.MAX_SERIAL_BYTES].encode('latin-1'))
    if decoder.limit or decoder.malformed_lines or decoder.oversized_lines:
        return -1, None, []
    named = [(e['code'], e['message']) for e in events if e['kind'] == 'diagnostic']
    prompted = {task for code, task in named if code == 'prompt.task'}
    return (sum(e['kind'] == 'ready' and e['stage'] == stage for e in events), prompted or None,
            [task for code, task in named if code == 'ctrlaltt.task'])


def ready_for_keys(text, ready):
    # #184: the terminals prompt inside StartUpTasks (HomeSys.HC), which then moves the focus to the first one;
    # typing at terminal prompts waits until Adam has left StartOS.HC, so no later focus change splits the keys.
    # Other stages (AD5 runs no StartOS.HC) have no such window.
    return readiness(text, ready[0])[0] >= ready[1] and (ready[0] != 'prompt' or 'Adam serves' in text)


def new_ready(p, log, stage, before, end):
    """Waits for the terminal <CTRL-ALT-T> opened to prompt. A kernel that names prompting tasks also names the
    task <CTRL-ALT-T> opened (the first `ctrlaltt.task` after `before`), and only that task's prompt counts; a
    kernel that names none needs one more `stage` readiness than `before`'s count. False when QEMU ends or time
    runs out first; both are checked before a readiness is accepted."""
    count, prompted, opened = before
    while p.poll() is None and time.monotonic() < end:
        now, now_prompted, now_opened = readiness(read_log(log), stage)
        if now_prompted is None and prompted is None:
            if now > count >= 0:
                return True
        elif stage == 'prompt' and len(now_opened) > len(opened) and now_opened[len(opened)] in (now_prompted or ()):
            return True
        time.sleep(0.2)
    return False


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


def image_into(dest, image=None):
    """Puts the RAM disk image of this run at dest and returns where it came from: `image` if given, else the
    cache of the read-only original tree with our patched files laid over it, built when missing."""
    if image:
        shutil.copyfile(image, dest)
        return {'source': image}
    if os.path.exists(IMAGE) and os.environ.get('TOS_IMAGE') != 'new':
        shutil.copyfile(IMAGE, dest)   # the cache is only ever replaced whole, so this is one generation
        return {'source': 'cache'}
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    if not os.path.isdir(tree):
        raise SystemExit(f'{tree} is missing: extract the ISO there, or set TOS_TREE to a read-only copy')
    import mkimage
    data = mkimage.build_image([tree, os.path.join(ROOT, 'patches')])
    with open(dest, 'wb') as f:   # the run boots these bytes whatever happens to the cache
        f.write(data)
    os.makedirs(os.path.dirname(IMAGE), exist_ok=True)
    tmp = f'{IMAGE}.{os.getpid()}'
    with open(tmp, 'wb') as f:
        f.write(data)
    try:
        os.replace(tmp, IMAGE)
    except PermissionError:   # Windows: another run is copying the cache; it stays as it was
        os.remove(tmp)
    return {'source': 'built', 'tree': tree, 'overlay': 'patches'}


if os.name == 'nt':
    import msvcrt

    def lock_file(f, on):
        f.seek(0)
        msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK if on else msvcrt.LK_UNLCK, 1)
else:
    import fcntl

    def lock_file(f, on):
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB if on else fcntl.LOCK_UN)

LOCK_WAIT = 60   # seconds; each holder needs about a second


class Lock:
    """Serialises pruning with the copying of a replay's source between processes. The operating system
    holds the lock on target/runs/.lock and releases it when its process ends, killed or not; the file
    itself stays. Waits at most LOCK_WAIT seconds, then raises."""
    def __enter__(self):
        path = os.path.join(ROOT, RUNS, '.lock')
        os.makedirs(os.path.dirname(path), exist_ok=True)
        self.f = open(path, 'a+b')
        end = time.monotonic() + LOCK_WAIT
        while True:
            try:
                lock_file(self.f, True)
                return self
            except OSError:
                if time.monotonic() > end:
                    self.f.close()
                    raise TimeoutError(f'{path} is still held after {LOCK_WAIT} s')
                time.sleep(0.1)

    def __exit__(self, *exc):
        lock_file(self.f, False)
        self.f.close()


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


def prune(keep, current):
    """Removes the finished runs that ended longest ago beyond `keep`, never `current` (the caller's run).
    A run without a result is still booting, or its process was killed; it is left alone, and so is a
    record whose end time is missing or not an ISO date."""
    runs = os.path.join(ROOT, RUNS)
    with Lock():
        done = []
        for name in os.listdir(runs):
            try:
                with open(os.path.join(runs, name, 'run.json')) as f:
                    ended = datetime.datetime.fromisoformat(json.load(f)['result']['ended'])
                done.append((ended.replace(tzinfo=None), name))
            except (OSError, ValueError, KeyError, TypeError, AttributeError):
                pass
        done.sort()
        old = [name for _, name in done if name != os.path.basename(current)]
        for name in old[:max(0, len(done) - keep)]:
            shutil.rmtree(os.path.join(runs, name), ignore_errors=True)


def write_manifest(run_dir, manifest):
    with open(os.path.join(ROOT, run_dir, 'run.json'), 'w', encoding='utf-8', newline='\n') as f:
        json.dump(manifest, f, indent=1)
        f.write('\n')


def record_guest_events(run_dir, manifest):
    """Read stopped-VM serial evidence incrementally; never replace the runner's result/error."""
    record = {'schema': 1, 'serial_present': None, 'events': [],
              'counters': None, 'limit': None, 'error': None}
    manifest['guest_events'] = record
    decoder = None
    try:
        decoder = guest_events.Decoder()
        try:
            serial = open(os.path.join(ROOT, run_dir, 'serial.log'), 'rb')
        except FileNotFoundError:
            record['serial_present'] = False
        else:
            record['serial_present'] = True
            with serial as stream:
                while not decoder.limit:
                    chunk = stream.read(min(4096, guest_events.MAX_SERIAL_BYTES - decoder.bytes_seen))
                    if not chunk:
                        break
                    record['events'].extend(decoder.feed(chunk))
    except Exception as e:
        record['error'] = f'{type(e).__name__}: {e}'[:512]
    finally:
        if decoder is not None:
            try:
                decoder.finish()
                record['counters'] = {key: getattr(decoder, key) for key in (
                    'bytes_seen', 'lines_seen', 'events_seen', 'ignored_lines',
                    'malformed_lines', 'oversized_lines', 'truncated_lines')}
                record['limit'] = decoder.limit
            except Exception as e:
                record['error'] = record['error'] or f'{type(e).__name__}: {e}'[:512]


def replay_inputs(replay, abs_dir, manifest):
    """Copies a recorded run's boot files into this run and checks them and the firmware against the
    recorded hashes; returns the recorded manifest. The copy runs under the lock, so pruning cannot
    remove the source half way."""
    old_dir = replay if os.path.isabs(replay) else os.path.join(ROOT, replay)
    with Lock():
        with open(os.path.join(old_dir, 'run.json')) as f:
            old = json.load(f)
        shutil.copytree(os.path.join(old_dir, 'esp'), os.path.join(abs_dir, 'esp'), dirs_exist_ok=True)
        if os.path.exists(os.path.join(old_dir, 'kernel.map')):
            shutil.copyfile(os.path.join(old_dir, 'kernel.map'), os.path.join(abs_dir, 'kernel.map'))
    want = {'esp/EFI/BOOT/BOOTX64.EFI': old.get('build', {}).get('kernel_sha256'),
            'esp/TempleOS.IMG': old.get('image', {}).get('sha256'),
            'esp/Test.HC': old.get('test', {}).get('sha256'),
            'esp/Profile.TXT': old.get('profile', {}).get('sha256'),
            'esp/Display.TXT': old.get('display', {}).get('sha256'),
            'esp/EFI/TOS/PROFILE.TXT': old.get('install_profile', {}).get('sha256'),
            'esp/EFI/TOS/SELECT.EFI': old.get('install_selector', {}).get('sha256')}
    want.update({f'esp/Fonts/{n}': sha for n, sha in old.get('fonts', {}).items()})
    fw = old.get('firmware', {})
    want.update({fw.get('code'): fw.get('code_sha256'), fw.get('vars_template'): fw.get('vars_sha256')})
    for path, sha in want.items():
        full = path and os.path.join(abs_dir, path)
        got = sha256(full) if full and os.path.exists(full) else None
        if not path or got != sha:
            raise SystemExit(f'replay: {path} does not match the recording of {old.get("id")}: '
                             f'recorded {sha}, found {got}')
    for key in ('build', 'image', 'test', 'profile', 'display', 'fonts', 'install_profile', 'install_selector',
                'firmware'):   # the recorded provenance, checked above
        if key in old:
            manifest[key] = old[key]
    manifest['replay_of'] = {'id': old['id'], 'source': old['source'], 'toolchain': old['toolchain']}
    return old


# Secrets typed by the 0x06 token, by label: set in this process only, never written to a run record.
# SECRETS_USED holds the labels whose keys were produced for typing.
SECRETS = {}
SECRETS_USED = set()


def secret_keys(label, ps2_flow=False):
    """The sendkey names that type SECRETS[label]. Only ASCII letters, digits, - and _ have one; a
    refusal names neither the label's value nor a position in it."""
    if ps2_flow:
        raise SystemExit('keys: a secret needs plain sendkey typing')
    secret = SECRETS.get(label, '')
    if not re.fullmatch(r'[A-Za-z0-9_-]+', secret):
        raise SystemExit('keys: secret invalid or not set')
    SECRETS_USED.add(label)
    return [KEYS.get(c, 'shift-' + c.lower() if c.isupper() else c) for c in secret]


def key_tokens(keys):
    """The characters of `keys`, except that byte 0x02, 0x05 or 0x06 and the text up to the next line feed make one."""
    i = 0
    while i < len(keys):
        j = keys.find('\n', i) if keys[i] in '\x02\x05\x06' else i
        if j < 0:
            raise SystemExit(f'keys: monitor command or wait {keys[i + 1:]!r} has no line feed')
        yield keys[i:j] if j > i else keys[i]
        i = j + 1


def ps2_drained(path, start, size, final=False):
    """Return the checked byte offset, or None while the chord or a line is incomplete.
    The matrix uses keys whose Linux key numbers equal translated set 1 make bytes.
    Only a keyboard dequeue followed by its matching controller byte consumes an event.
    A read with nothing outstanding cannot pay for a later release."""
    with open(path, 'rb') as f:
        f.seek(start)
        keyboard = None
        down, expected = [], []
        reading = return_read = False
        events = 0
        for line in f:
            if not line.endswith(b'\n'):
                return None
            fields = line.split()
            if final and return_read and fields == [b'pckbd_kbd_write_command', b'0xfe']:
                continue  # the guest's reboot pulse, after consuming Return
            # A keyboard self-test reply (0xaa) aliases left Shift up. Never
            # attribute bytes across a reset or controller/keyboard command.
            if fields and fields[0] in (b'ps2_write_keyboard', b'ps2_kbd_reset', b'ps2_reset_keyboard',
                                        b'pckbd_kbd_write_command', b'pckbd_kbd_write_data'):
                raise SystemExit('keys: command or reset interrupted PS/2 trace chord')
            if fields[:1] == [b'ps2_keyboard_event']:
                if (len(fields) < 6 or fields[2] != b'lnx' or not fields[3].isdigit()
                        or fields[4] != b'down' or fields[5] not in (b'0', b'1')
                        or keyboard not in (None, fields[1])):
                    raise SystemExit('keys: unexpected PS/2 trace event')
                keyboard, code = fields[1], int(fields[3])
                if events < size and fields[5] == b'1':
                    down.append(code)
                    expected.append(code)
                elif events >= size and fields[5] == b'0' and down and down.pop() == code:
                    expected.append(code | 0x80)
                else:
                    raise SystemExit('keys: unexpected PS/2 trace chord')
                events += 1
            elif reading and fields[:1] == [b'pckbd_kbd_read_data']:
                if expected and fields[1:] == [b'0x%02x' % expected[0]]:
                    if expected.pop(0) == 0x1c:
                        return_read = True
            reading = fields == [b'ps2_read_data', keyboard]
        # Reboot can end the VM before the final Return is released.
        drained = return_read if final else events == 2 * size and not expected
        return f.tell() if drained else None


class MatrixMonitor:
    """QMP supplies request-specific HMP replies and the reason for -no-reboot exit."""
    def __init__(self, process, path, end):
        self.process, self.path, self.end = process, path, end
        self.sequence = 0
        self.offset = 0

    def command(self, line=None):
        if time.monotonic() >= self.end:
            raise SystemExit('keys: deadline passed before QMP command')
        self.sequence += 1
        request = {'execute': 'qmp_capabilities', 'id': self.sequence}
        if line is not None:
            request.update(execute='human-monitor-command', arguments={'command-line': line})
        self.process.stdin.write(json.dumps(request) + '\n')
        self.process.stdin.flush()
        with open(self.path, 'rb') as f:
            f.seek(self.offset)
            while time.monotonic() < self.end:
                # Even a stopped QEMU can have a complete reply buffered on disk.
                stopped = self.process.poll() is not None
                pos = f.tell()
                raw = f.readline()
                if not raw.endswith(b'\n'):
                    if stopped:
                        break
                    f.seek(pos)
                    time.sleep(min(0.01, max(0, self.end - time.monotonic())))
                    continue
                reply = json.loads(raw)
                if 'error' in reply:
                    raise SystemExit(f'keys: QMP error: {reply}')
                if reply.get('id') == self.sequence and time.monotonic() < self.end:
                    self.offset = f.tell()
                    return reply['return']
        raise SystemExit('keys: QMP stopped or deadline passed before reply')

    def guest_reset(self):
        with open(self.path, 'rb') as f:
            for raw in f:
                if raw.endswith(b'\n'):
                    message = json.loads(raw)
                    if message.get('event') == 'SHUTDOWN':
                        data = message['data']
                        return data.get('guest') is True and data.get('reason') == 'guest-reset'
        return False


def ps2_wait(monitor, trace, pending, end):
    """Start empty and check for an empty output buffer after the last translated
    release. HMP reads status (port 0x64), never data (0x60), so it consumes no key."""
    try:
        if pending is None:
            monitor.command()
            monitor.command('trace-event pckbd_kbd_* on')
            pending = os.path.getsize(trace), 0
        while monitor.process.poll() is None and time.monotonic() < end:
            start = ps2_drained(trace, *pending)
            if start is not None:
                # Carry the parsed offset across the query. A partial line must be
                # retried from here, even if more bytes arrived after EOF.
                pending = start, 0
                status = monitor.command('i /b 0x64')
                match = re.fullmatch(r'portb\[0x0064\] = 0x([0-9a-f]{2})', status.strip())
                if not match:
                    raise SystemExit(f'keys: unexpected PS/2 status reply: {status!r}')
                if not int(match[1], 16) & 1:
                    checked = ps2_drained(trace, *pending)
                    if checked is not None:
                        return checked
            time.sleep(min(0.01, max(0, end - time.monotonic())))
    except OSError as exc:
        raise SystemExit(f'keys: PS/2 trace unavailable: {exc}') from exc
    raise SystemExit('keys: PS/2 trace did not drain before QEMU stopped or the deadline')


def final_frame(text, marker):
    """Require the scenario's last event and a complete subsequent composition, in that order."""
    _, found, tail = ('\n' + text.replace('\r\n', '\n')).partition('\n' + marker + '\n')
    return bool(found and re.search(r'^win screen hash [0-9a-f]{16}\n', tail, re.M))


def build_kernel(cmd, manifest, boot_efi, batch, environ=None):
    """Keep one immutable EFI/map pair in the calling test process, never across invocations. environ is the
    build's environment, os.environ by default."""
    environ = os.environ if environ is None else environ
    build = manifest['build']
    source_info = manifest['source']
    if batch is not None:
        if not re.fullmatch('[0-9a-f]{40,64}', source_info.get('head', '')) or any(
                s.startswith('??') for s in source_info['status']):
            batch = None  # source.diff does not cover untracked inputs
        key = (cmd, source_info, manifest['toolchain'], {k: v for k, v in environ.items() if k != 'TOS_QEMU_ARGS'})
    dest = Path(boot_efi)
    symbols = Path(ROOT, manifest['dir'], 'kernel.map')
    if batch is not None and batch.get('key') == key:
        dest.write_bytes(batch['efi'])
        if batch['map'] is not None:
            symbols.write_bytes(batch['map'])
        build['reused_from'] = batch['id']
    else:
        built = subprocess.run(cmd, cwd=ROOT, stdout=sys.stderr, env=dict(environ))
        if built.returncode:
            raise SystemExit(f'cargo build failed with {built.returncode}')
        shutil.copyfile(Path(ROOT, 'target/x86_64-unknown-uefi', build['profile'], 'kernel.efi'), dest)
        if os.path.exists(os.path.join(ROOT, 'target/kernel.map')):
            shutil.copyfile(os.path.join(ROOT, 'target/kernel.map'), symbols)
        if batch is not None:
            batch.update(key=key, id=manifest['id'], efi=dest.read_bytes(),
                         map=symbols.read_bytes() if symbols.exists() else None)
    build['kernel_sha256'] = sha256(boot_efi)


_prepare = threading.Lock()  # Cargo, shared batch and PID-named image cache, never the VM
# Set by a boot pool on interrupt: every running boot stops its QEMU, records the stop and raises.
STOP = threading.Event()


def stopped():
    if STOP.is_set():
        raise KeyboardInterrupt('stopped by the boot pool')


def slot_dir():
    """Where the VM slots live: the main checkout's .git, which every worktree of this repository shares.
    None outside a git checkout: there is nothing to share the limit with."""
    git = os.path.join(ROOT, '.git')
    if not os.path.exists(git):
        return None
    if os.path.isfile(git):   # a worktree: .git names its own directory, whose commondir names the shared one
        with open(git, encoding='utf-8') as f:
            own = os.path.join(ROOT, f.read().split('gitdir:', 1)[1].strip())
        with open(os.path.join(own, 'commondir'), encoding='utf-8') as f:
            git = os.path.normpath(os.path.join(own, f.read().strip()))
    return os.path.join(git, 'vm-slots')


class Slot:
    """One of TOS_VM_SLOTS (default 8, the host's cores; 0 turns the limit off) VM slots shared by every
    checkout on this machine, held from just before QEMU starts until it has ended. A boot waits for a free
    slot before its own timeout starts, so sessions that boot at once queue instead of overloading the host
    (docs/Gate-Speed-Plan.md GT8). The operating system frees a slot when its process ends, killed or not.
    A slot directory that cannot be used is reported and the boot runs without a slot."""
    def __init__(self):
        value = os.environ.get('TOS_VM_SLOTS', '8')
        if not (value.isascii() and value.isdigit()):
            raise SystemExit('TOS_VM_SLOTS must be a number; 0 turns the limit off')
        self.f, self.name, start, told = None, None, time.monotonic(), False
        while int(value) and slot_dir():
            try:
                os.makedirs(slot_dir(), exist_ok=True)
                for n in range(int(value)):
                    f = open(os.path.join(slot_dir(), f'slot{n}.lock'), 'a+b')
                    try:
                        lock_file(f, True)
                    except OSError:
                        f.close()
                        continue
                    self.f, self.name = f, f'slot{n}'
                    break
            except (OSError, IndexError) as e:
                print(f'no VM slot limit: {type(e).__name__}: {e}', file=sys.stderr)
                break
            if self.f:
                break
            if not told:
                told = True
                print(f'waiting for one of {value} VM slots (TOS_VM_SLOTS)', file=sys.stderr)
            time.sleep(0.5)
            stopped()
        self.waited = round(time.monotonic() - start, 1)

    def close(self):
        if self.f:
            lock_file(self.f, False)
            self.f.close()
            self.f = None


def run(timeout=60, shot=None, keys=REBOOT, test=None, ready=('prompt', 2), shots=None, image=None, replay=None,
        esp=True, boot_profile=None, boot_display=None, boot_fonts=None, install_profile=None, selector=False,
        finish_after=None, batch=None, ps2_flow=False, qemu_args=None, record=None, build_env=None):
    """Boots the kernel and returns its serial log. `keys` is typed once the log holds the line ready[0]
    ready[1] times and, for the stage "prompt", the line "Adam serves" (StartOS.HC has finished); in
    `keys`, byte 0x14 is <CTRL-ALT-T>, after which typing waits for one more ready[0], the new
    terminal's prompt, byte 0x01 waits two seconds, byte 0x02 starts a QEMU monitor command that
    runs to the next line feed, such as "sendkey alt-tab" or "mouse_move 10 -5", and byte 0x05 waits
    until a line of the log starts with the text up to the next line feed, after the line the previous
    0x05 found; texts joined by byte 0x1F must each start such a line, in any order, and the next 0x05
    searches after the last of them. Byte 0x06 types SECRETS[label], the label running to the next line
    feed: run.json keeps only the label, and a failure names neither the secret nor its keys. ps2_flow waits for the previous sendkey's PS/2 reads before sending another
    key. Only for the compatibility matrix's single-byte scan codes.
    `test` is a HolyC file the kernel runs instead of StartOS.HC, or several, each behind a byte 1
    and a name line: it becomes Test.HC of the boot volume, and the kernel halts after it.
    With a `shots` directory, each log line "shot <name>" saves the screen there as <seq>-<name>.ppm.
    `image` is a RAM disk image to boot instead of the cached one. `boot_profile`, bytes, becomes Profile.TXT of
    the boot volume, which selects the boot profile (I54); None leaves it out. `boot_display`, bytes, becomes
    Display.TXT, the modern profile's requested resolution (AD11); None leaves it out. With a `boot_profile`, the
    modern desktop's fonts (AD12-Look) go to Fonts/ of the boot volume: `boot_fonts`, a dict of file name to
    bytes, or by default tools/fonts/Sans.TTF and Mono.TTF. `install_profile`, bytes, becomes EFI/TOS/PROFILE.TXT,
    the profile NVMeInstall writes to the installed disk (docs/P7-Install.md); None leaves it out. `replay` is a
    recorded run directory whose kernel, image, Test.HC, firmware, QEMU arguments and keys are used again; the other arguments
    are ignored. With `esp` False the run's own ESP is not attached, so the machine boots only from
    the disks TOS_QEMU_ARGS names (an installed image); the kernel built for the run is still recorded.
    With `selector` the AD19 boot selector is built with the same KERNEL_NVME and becomes EFI/BOOT/BOOTX64.EFI
    of the run's ESP, whose drive gets bootindex=0 (the caller's NVMe disk gets none), with no startup.nsh; the
    run's kernel is kept as kernel.efi beside the ESP, and the ESP still holds TempleOS.IMG and Test.HC; the
    kernel the selector starts takes its image from the slot (the hand-over) and Test.HC from the ESP.
    Every KERNEL_NVME=qemu build also gets that selector as EFI/TOS/SELECT.EFI, which NVMeInstall writes as
    the installed disk's EFI/BOOT/BOOTX64.EFI; run.json records it as install_selector, also for runs with
    esp False, so a test can compare it with an installed disk.
    With finish_after, take the last shot after all input and the screen hash following that exact log
    line. A missing frame fails at the deadline. A batch holds one built kernel for a fixed test matrix.
    qemu_args overrides TOS_QEMU_ARGS for one boot. record receives the run directory. build_env overrides
    variables of the build environment, such as KERNEL_JOURNAL_FAULT, for one boot; a value None removes one.
    Concurrent boots in one process pass both instead of changing os.environ (verification.boots).
    Rule: when the QEMU arguments hold the literal `-M q35`, the run's ESP is port 0 of q35's own SATA
    (bus ide.0, 00:1f.2) with bootindex 0, because that controller enumerates after any added disk controller
    and OVMF would boot an installed disk first (#760). OVMF then connects only controllers in the boot order,
    so an added disk the kernel must find set up needs its own bootindex. `-machine q35` is not matched.
    A failure at any stage is recorded in run.json before it is raised."""
    # Paths are relative to the repository root: QEMU's fat: drive mishandles a drive-letter colon.
    started = time.time()
    run_dir = new_run_dir()
    abs_dir = os.path.join(ROOT, run_dir)
    boot_efi = os.path.join(abs_dir, 'esp/EFI/BOOT/BOOTX64.EFI')
    manifest = {'id': os.path.basename(run_dir), 'dir': run_dir, 'argv': sys.argv,
                'started': datetime.datetime.now().isoformat(timespec='seconds')}
    p, slot, stage = None, None, 'record'
    try:
        if record is not None:
            record['run'] = run_dir
        with _prepare:
            manifest.update(source=source(abs_dir), toolchain=toolchain())
        if replay:
            stage = 'replay'
            old = replay_inputs(replay, abs_dir, manifest)
            # shortcut: no replay of selector runs; their ESP holds the selector, not the recorded kernel.
            if 'selector' in old:
                raise SystemExit('replay: a run with the boot selector cannot be replayed')
            code, template = old['firmware']['code'], old['firmware']['vars_template']
            timeout, keys, ready, shot = old['timeout'], old['keys'], tuple(old['ready']), None
            finish_after = old.get('finish_after')
            ps2_flow = old.get('ps2_flow', False)
            extra, debug_exit = old['qemu']['extra'], old['qemu']['debug_exit']
        else:
            stage = 'build'
            # The Adam developer test build is the default; build_env {'KERNEL_ADAM': None} builds an Eve-only kernel.
            environ = {k: v for k, v in {'KERNEL_ADAM': 'dev', **os.environ, **(build_env or {})}.items() if v is not None}
            env = {k: environ.get(k) for k in ('KERNEL_ADAM', 'KERNEL_FAULT', 'KERNEL_HPET', 'KERNEL_TRACE', 'KERNEL_NVME', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_UPDATE_FAULT', 'KERNEL_AHCI', 'KERNEL_AHCI_FAULT', 'KERNEL_USB', 'KERNEL_USB_ALLOW', 'KERNEL_USB_FAULT', 'KERNEL_HDA', 'KERNEL_HDA_CASE', 'KERNEL_IOMMU', 'KERNEL_IOMMU_UNIT', 'KERNEL_IOMMU_ABORT', 'KERNEL_IOMMU_EDU', 'KERNEL_IOMMU_QI', 'KERNEL_GRANT_FAULT', 'KERNEL_NET', 'KERNEL_NET_CASE', 'KERNEL_AD5', 'TOS_DEBUGKEY_TRACE', 'TOS_RELEASE')}
            features = 'dev-guest-events'
            if env['TOS_DEBUGKEY_TRACE'] == '1':
                features += ',dev-debugkey-trace'
            cmd = [cargo(), 'build', '-p', 'kernel', '--target', 'x86_64-unknown-uefi',
                   '--features', features]
            # Release compiles the dev features out; readiness falls back to the "prompt" text.
            profile = 'release' if env['TOS_RELEASE'] == '1' else 'debug'
            if profile == 'release':
                cmd.append('--release')
            manifest['build'] = {'command': cmd[1:], 'profile': profile, 'env': env}
            write_manifest(run_dir, manifest)
            with _prepare:
                build_kernel(cmd, manifest, boot_efi, batch, environ)
            stage = 'inputs'
            if selector or env['KERNEL_NVME'] == 'qemu':
                stage = 'build'
                cmd = [cargo(), 'build', '-p', 'select', '--target', 'x86_64-unknown-uefi']
                if profile == 'release':
                    cmd.append('--release')
                # The build and its copy hold the kernel's lock, so a concurrent boot cannot replace it between them.
                with _prepare:
                    if subprocess.run(cmd, cwd=ROOT, stdout=sys.stderr, env=environ).returncode:
                        raise SystemExit('cargo build of the selector failed')
                    built_select = os.path.join(abs_dir, 'select.efi')
                    shutil.copyfile(os.path.join(ROOT, f'target/x86_64-unknown-uefi/{profile}/select.efi'),
                                    built_select)
                stage = 'inputs'
            if env['KERNEL_NVME'] == 'qemu':
                # What NVMeInstall writes as the installed disk's BOOTX64.EFI (docs/AD19-Update.md).
                path = os.path.join(abs_dir, 'esp/EFI/TOS/SELECT.EFI')
                os.makedirs(os.path.dirname(path), exist_ok=True)
                shutil.copyfile(built_select, path)
                manifest['install_selector'] = {'command': cmd[1:], 'sha256': sha256(path)}
            if selector:
                shutil.copyfile(boot_efi, os.path.join(abs_dir, 'kernel.efi'))
                shutil.copyfile(built_select, boot_efi)
                manifest['selector'] = {'command': cmd[1:], 'sha256': sha256(boot_efi)}
            with _prepare:
                manifest['image'] = image_into(os.path.join(abs_dir, 'esp/TempleOS.IMG'), image)
            manifest['image']['sha256'] = sha256(os.path.join(abs_dir, 'esp/TempleOS.IMG'))
            if test:
                with open(test, 'rb') as f:
                    text = f.read()
                test_hc = os.path.join(abs_dir, 'esp/Test.HC')
                with open(test_hc, 'wb') as f:   # one program is a bundle of one
                    f.write(text if text[:1] == b'\x01' else b'\x01Test\n' + text)
                manifest['test'] = {'source': test, 'sha256': sha256(test_hc)}
            if boot_profile is not None:
                with open(os.path.join(abs_dir, 'esp/Profile.TXT'), 'wb') as f:
                    f.write(boot_profile)
                manifest['profile'] = {'text': boot_profile.decode('ascii', 'replace'),
                                       'sha256': sha256(os.path.join(abs_dir, 'esp/Profile.TXT'))}
            if boot_display is not None:
                with open(os.path.join(abs_dir, 'esp/Display.TXT'), 'wb') as f:
                    f.write(boot_display)
                manifest['display'] = {'text': boot_display.decode('ascii', 'replace'),
                                       'sha256': sha256(os.path.join(abs_dir, 'esp/Display.TXT'))}
            if install_profile is not None:
                path = os.path.join(abs_dir, 'esp/EFI/TOS/PROFILE.TXT')
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, 'wb') as f:
                    f.write(install_profile)
                manifest['install_profile'] = {'text': install_profile.decode('ascii', 'replace'),
                                               'sha256': sha256(path)}
            if boot_profile is not None:
                if boot_fonts is None:
                    boot_fonts = {}
                    for name in ('Sans.TTF', 'Mono.TTF'):
                        with open(os.path.join(ROOT, 'tools/fonts', name), 'rb') as f:
                            boot_fonts[name] = f.read()
                os.makedirs(os.path.join(abs_dir, 'esp/Fonts'), exist_ok=True)
                manifest['fonts'] = {}
                for name, data in boot_fonts.items():
                    path = os.path.join(abs_dir, 'esp/Fonts', name)
                    with open(path, 'wb') as f:
                        f.write(data)
                    manifest['fonts'][name] = sha256(path)
            if shot:
                keys = None if keys is REBOOT else keys
            code, template = CODE, VARS_TEMPLATE
            extra = (os.environ.get('TOS_QEMU_ARGS', '') if qemu_args is None else qemu_args).split()
            debug_exit = not shot
            manifest['firmware'] = {'code': code, 'code_sha256': sha256(code),
                                    'vars_template': template, 'vars_sha256': sha256(template)}
        # A fresh variable store each run: a boot order saved under one machine type sends another to the EFI shell.
        shutil.copyfile(template, os.path.join(abs_dir, 'ovmf-vars.fd'))
        log = os.path.join(abs_dir, 'serial.log')
        args = [os.path.join(QEMU_DIR, 'qemu-system-x86_64'), '-m', '2048', *extra,
                '-drive', f'if=pflash,format=raw,readonly=on,file={code}',
                '-drive', f'if=pflash,format=raw,file={run_dir}/ovmf-vars.fd',
                *(['-drive', f'if=none,id=esp,format=raw,file=fat:rw:{run_dir}/esp',
                   '-device', 'ide-hd,drive=esp,bootindex=0'] if esp and selector else
                  # q35's own SATA (00:1f.2, bus ide.0, where the plain form puts the ESP too) enumerates
                  # after any added disk controller, so OVMF would boot an installed disk's ESP first.
                  ['-drive', f'if=none,id=esp,format=raw,file=fat:rw:{run_dir}/esp',
                   '-device', 'ide-hd,drive=esp,bus=ide.0,bootindex=0'] if esp and '-M q35' in ' '.join(extra) else
                  ['-drive', f'format=raw,file=fat:rw:{run_dir}/esp'] if esp else []),
                '-serial', f'file:{run_dir}/serial.log', '-display', 'none']
        if ps2_flow:
            args += ['-chardev', f'stdio,id=matrix,logfile={run_dir}/qmp.log', '-qmp', 'chardev:matrix']
        else:
            args += ['-monitor', 'stdio']
        args.append('-no-reboot')
        if debug_exit:
            args += ['-device', 'isa-debug-exit,iobase=0xf4,iosize=0x04']
        if ps2_flow:
            manifest['ps2_flow'] = True
            args += ['-trace', f'enable=ps2_*,file={run_dir}/ps2.trace']
            trace = os.path.join(abs_dir, 'ps2.trace')
        manifest['qemu'] = {'args': args, 'extra': extra, 'debug_exit': debug_exit}
        manifest.update(timeout=timeout, keys=keys, ready=list(ready), shot=shot, shots=shots, finish_after=finish_after)
        write_manifest(run_dir, manifest)
        stage = 'slot'
        slot = Slot()
        manifest['vm_slot'] = {'name': slot.name, 'waited': slot.waited}
        stage = 'launch'
        p = subprocess.Popen(args, cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True)
        stage = 'run'
        end, seen, typed, found = time.monotonic() + timeout, 0, keys, 0
        if ps2_flow:
            monitor = MatrixMonitor(p, os.path.join(abs_dir, 'qmp.log'), end)
        pending = None
        complete = False
        while p.poll() is None and time.monotonic() < end:
            time.sleep(0.2)
            stopped()
            if finish_after and typed is None and os.path.exists(log) and final_frame(read_log(log), finish_after):
                complete = True
                break
            if shots and os.path.exists(log):
                seen = screendumps(lambda c: (p.stdin.write(c + '\n'), p.stdin.flush()), read_log(log), shots, seen)
            if typed and os.path.exists(log) and ready_for_keys(read_log(log), ready):
                for key in key_tokens(typed):
                    if key == '\x01':
                        time.sleep(2)
                        continue
                    if key[0] == '\x05':
                        # Texts joined by 0x1F: every one after the previous wait's line, in any order (#693).
                        ends = []
                        for want in key[1:].split('\x1f'):
                            while (at := ('\n' + read_log(log)).find('\n' + want, found)) < 0:
                                if p.poll() is not None or time.monotonic() >= end:
                                    stage = 'keys'
                                    raise SystemExit(f'keys: QEMU ended or the deadline passed before {want!r} was seen')
                                time.sleep(0.2)
                                stopped()
                            ends.append(at + 1 + len(want))
                        found = max(ends)
                        continue
                    if key[0] == '\x06':
                        stage = 'keys'
                        for name in secret_keys(key[1:], ps2_flow):
                            p.stdin.write(f'sendkey {name}\n')
                            p.stdin.flush()
                            time.sleep(0.15)
                        stage = 'run'
                        continue
                    # #214: a busy guest can fall behind QEMU's finite PS/2 queue.
                    # Gate the next chord, not the final Return that reboots.
                    if ps2_flow and key[0] != '\x02':
                        stage = 'keys'
                        start = ps2_wait(monitor, trace, pending, end)
                        stage = 'run'
                    if p.poll() is not None or time.monotonic() >= end:
                        stage = 'keys'
                        raise SystemExit(f'keys: QEMU ended or the deadline passed before {key!r} was typed')
                    before = readiness(read_log(log), ready[0]) if key == '\x14' else None
                    name = KEYS.get(key, 'shift-' + key.lower() if key.isupper() else key)
                    if ps2_flow and key[0] != '\x02':
                        pending = start, len(name.split('-'))
                    command = key[1:] if key[0] == '\x02' else f'sendkey {name}'
                    if ps2_flow:
                        stage = 'keys'
                        monitor.command(command)
                        stage = 'run'
                    else:
                        p.stdin.write(command + '\n')
                        p.stdin.flush()
                    # QEMU holds a key down for 100 ms. A stopped VM needs no pacing.
                    if not ps2_flow:
                        time.sleep(0.15)
                    elif p.poll() is None:
                        time.sleep(min(0.15, max(0, end - time.monotonic())))
                    # #184: keys typed before the new terminal prompts can be lost or garbled. A typing that
                    # stops half way fails the run, so a caller cannot take it for a typed one.
                    if key == '\x14' and not new_ready(p, log, ready[0], before, end):
                        stage = 'keys'
                        raise SystemExit(f'keys: no prompt from the terminal <CTRL-ALT-T> opened; '
                                         f'the rest of the keys was not typed')
                typed = None
                if ps2_flow:
                    while p.poll() is None and time.monotonic() < end:
                        time.sleep(min(0.01, max(0, end - time.monotonic())))
                    break
        if ps2_flow and not os.path.isfile(trace):
            stage = 'keys'
            raise SystemExit('keys: QEMU did not create the PS/2 trace')
        timed_out = not complete and p.poll() is None
        if ps2_flow:
            stage = 'result'
            timed_out = timed_out or time.monotonic() >= end
            if timed_out or complete or p.returncode != 0 or typed is not None or not monitor.guest_reset():
                raise SystemExit(f'matrix: no clean QEMU guest reset (timeout={timed_out}, exit={p.returncode})')
            stage = 'keys'
            try:
                if not pending or ps2_drained(trace, *pending, final=True) is None:
                    raise SystemExit('keys: incomplete final PS/2 trace')
            except OSError as exc:
                raise SystemExit(f'keys: PS/2 trace unavailable: {exc}') from exc
        if timed_out or complete:
            if shot:
                p.stdin.write('screendump ' + os.path.abspath(shot).replace(os.sep, '/') + '\n')
                p.stdin.flush()
                time.sleep(2)
            elif timed_out:
                print(f'no exit after {timeout} s; QEMU stopped', file=sys.stderr)
            p.stdin.write('quit\n')
            p.stdin.flush()
            p.wait(30)
        slot.close()   # QEMU has ended
        stage = 'result'
        if not os.path.exists(log):
            raise SystemExit('QEMU wrote no serial log: it did not start')
        text = read_log(log)
        if finish_after and not complete and 'refused: CPU lacks' not in text:
            raise SystemExit(f'no final frame after {finish_after!r}')
    except BaseException as e:   # also Ctrl-C: no run is left without a result, no QEMU left running
        if p and p.poll() is None:
            p.kill()
            p.wait(30)
        if slot:
            slot.close()
        manifest['result'] = {'failed_stage': stage, 'error': f'{type(e).__name__}: {e}',
                              'ended': datetime.datetime.now().isoformat(timespec='microseconds'),
                              'seconds': round(time.time() - started, 1)}
        try:
            record_guest_events(run_dir, manifest)
        finally:
            write_manifest(run_dir, manifest)
        print(f'run failed at {stage}; recorded in {run_dir}', file=sys.stderr)
        retain(run_dir)
        raise
    manifest['result'] = {'qemu_exit': p.returncode, 'timed_out': timed_out,
                          'keys_typed': keys is not None and typed is None,
                          'ended': datetime.datetime.now().isoformat(timespec='microseconds'),
                          'seconds': round(time.time() - started, 1),
                          'serial_bytes': os.path.getsize(log), 'serial_sha256': sha256(log)}
    try:
        record_guest_events(run_dir, manifest)
    finally:
        write_manifest(run_dir, manifest)
    print(f'run recorded in {run_dir}', file=sys.stderr)
    retain(run_dir)
    return text


def retain(run_dir):
    """Prunes after a run, failed or not; a problem here is reported but never hides the run's own outcome."""
    try:
        prune(int(os.environ.get('TOS_RUNS_KEEP') or 20), run_dir)
    except Exception as e:
        print(f'pruning target/runs failed: {type(e).__name__}: {e}', file=sys.stderr)


if __name__ == '__main__':
    if sys.argv[1:2] == ['--replay'] and len(sys.argv) == 3:
        sys.stdout.write(run(replay=sys.argv[2]))
    elif len(sys.argv) > 3 or sys.argv[1:2] in (['-h'], ['--help']):
        raise SystemExit(__doc__)
    else:
        sys.stdout.write(run(int(sys.argv[1]) if sys.argv[1:] else 60, *sys.argv[2:3],
                             test=os.environ.get('TOS_TEST_HC'),
                             boot_profile=os.environ['TOS_PROFILE'].encode() if 'TOS_PROFILE' in os.environ else None,
                             boot_display=os.environ['TOS_DISPLAY'].encode() if 'TOS_DISPLAY' in os.environ else None))
