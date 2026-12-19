"""AD12 desktop shell, issue #50 (docs/AD12-Shell.md): the panel, the launcher of installed
applications, task switching, focus, the shared widgets, the clipboard and the agent-panel
placeholder, in modern-profile boots of the debug KERNEL_NVME=qemu kernel under QEMU.

Usage: py -I tools/scripts/test_ad12_shell.py

1. Makes target/ad12shell/disk.img and installs onto it with a compatibility boot (as
   test_ad7_services.py does): drive C on QEMU's NVMe disk.
2. Builds tools/fixtures/ad12/shell_sup.rs (the session supervisor) and notes.rs (the application,
   which includes desktop/src/ui.rs and klib/src/font.rs beside the SDK) as static PIE ELF images (D15).
3. Boots the modern profile twice on that disk, at the firmware's 1280x800 (scale 1) and with
   Display.TXT asking for 1920x1080 (scale 2), TOS_QEMU_ARGS_BASE default "-accel whpx -cpu host",
   with no network device. Between boots a compatibility boot seeds C:/Modern/Settings.TXT
   with UTC+13. The supervisor installs notes.rs as Notes, Pad and Gone and reports
   "ready ad12"; the runner then types keys and moves and clicks QEMU's PS/2 mouse through the
   monitor (INPUT below), waiting two seconds where an application starts.
4. The oracle is the serial log and the screen dump (STEPS): the launcher's list, each launch,
   the focus moves of Alt+Tab, Alt+Shift+Tab, the panel's keyboard focus and its task buttons,
   the clipped labels and overflow rows at 16 windows, minimise, restore and middle-click Close,
   copy in Pad and paste in Notes, the clipboard's refusals (a new window, a background window, kernel-half
   buffers, an oversized copy, a kernel-half shell_take buffer), the agent placeholder that takes no key, the focus order inside
   Notes, the task list after Notes ends, a failed launch from the launcher that Super+Space (the
   left Windows key, issue #353) opened, its toast and history alongside an app message and a
   Crasher fault (GUI17), the key list of Super+K (issue #374)
   that takes no key and closes on Esc, and the second boot's
   launcher listing what the first installed; the screen dump has the frame buffer's size and the
   hash of the kernel's last composition and shows the look of docs/AD12-Look.md: the desk's
   gradient at the top left, the panel's colour at the bottom right and anti-aliased text in the
   panel; the kernel's line that the idle desk halts the processor, before the first launch while
   the supervisor blocks in shell_take (#508); no "halted" or "panic" line.
5. Extract drive C after each boot. Compare the saved window and screen against independent
   QEMU dumps, including the physical crop of the focused frame (GUI25).
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, QEMU, qemu-img and rustc with the x86_64-unknown-none target.
"""
import filecmp
import hashlib
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install  # noqa: E402
import mkimage  # noqa: E402
import redsea_extract  # noqa: E402
import run_kernel  # noqa: E402
import test_ad6_memory as ad6  # noqa: E402
import test_ad7_services as ad7  # noqa: E402
import test_sdk  # noqa: E402
from test_display import PANEL, fnv, ppm  # noqa: E402
from tos_ref import ROOT  # noqa: E402

OUT = os.path.join(ROOT, 'target', 'ad12shell')
DISK = 'target/ad12shell/disk.img'
# Keep this table literal so the gate selector can discover each fixture.
BUILDS = [('ShellSup.ELF', 'tools/fixtures/ad12/shell_sup.rs'),
          ('Notes.ELF', 'tools/fixtures/ad12/notes.rs'),
          ('CrasherWithAnApplicationNameOf37Bytes', 'tools/fixtures/ad7/svc_crash.rs')]
CRASHER = BUILDS[-1][0]
CASES = [('1280x800 scale 1', None, (1280, 800), 1), ('1920x1080 scale 2', b'1920x1080\n', (1920, 1080), 2)]
IDLE = 'modern idle: the processor halts until input'
TASK_X, TASK_W = 76, 104   # the first task button's left edge and the step between buttons (desktop::win)
AGENT_W = 64 + 4 + 24   # Agent, a gap and Power (GUI20)
CLOCK_W = 160
STATUS_W = 3 * 34   # the status area's three indicators before the clock (GUI18)
WORKSPACE_W = 4 * 24
DESK_TOP, PANEL_BG = b'\x33\x47\x66', b'\x16\x1a\x22'   # desktop::win's palette
LAUNCHER_BG = b'\x23\x28\x34'   # desktop::ui::BG
DRAWER_TILE, DRAWER_GRID_Y = (96, 84), 60   # desktop::win::drawer TILE_W, TILE_H and GRID_Y


def win_rs():
    """The key list's rows and columns, read from desktop/src/win.rs so the box cannot drift."""
    with open(os.path.join(ROOT, 'desktop/src/win.rs'), encoding='utf-8') as f:
        src = f.read()
    table = re.search(r'pub const GLOBAL_KEYS[^=]*= &\[(.*?)\n\];', src, re.S)
    cols = [re.search(rf'^const {c}: usize = (\d+);', src, re.M) for c in ('KEY_COLS', 'LABEL_COLS')]
    if not table or not all(cols):
        sys.exit('test_ad12_shell.py: GLOBAL_KEYS, KEY_COLS or LABEL_COLS not found in desktop/src/win.rs')
    return table[1].count('\n    ('), int(cols[0][1]) + 1 + int(cols[1][1])


GLOBAL_KEYS, KEY_CELLS = win_rs()


def mon(cmd):
    return '\x02' + cmd + '\n'


def key(name):
    return mon(f'sendkey {name}')


def move(dx, dy):
    """Pointer motion in steps of at most 127 a side (see test_ad11_windows.py)."""
    out = ''
    while dx or dy:
        sx, sy = max(-127, min(127, dx)), max(-127, min(127, dy))
        out += mon(f'mouse_move {sx} {sy}')
        dx, dy = dx - sx, dy - sy
    return out


def click():
    return mon('mouse_button 1') + mon('mouse_button 0')


WAIT = '\x01\x01'   # four seconds: an application starts and opens its window


def drawer_tile(w, i):
    """The middle of the drawer's tile i on a desk w logical pixels wide (desktop::win::drawer::grid)."""
    cols = max(1, min(8, (w - 32) // DRAWER_TILE[0]))
    left = (w - cols * DRAWER_TILE[0]) // 2
    return (left + (i % cols) * DRAWER_TILE[0] + DRAWER_TILE[0] // 2,
            DRAWER_GRID_Y + (i // cols) * DRAWER_TILE[1] + 30)


def inputs(w, h):
    """The keys and pointer moves on a screen of w by h logical pixels. The drawer lists Gone,
    Notes and Pad; Pad becomes window 1 and Notes window 2."""
    y = h - PANEL // 2
    notes = drawer_tile(w, 2)   # Pad, last launched, comes first: Pad, Gone, Notes
    task2 = TASK_X + TASK_W + 30
    desk1 = w - CLOCK_W - STATUS_W - AGENT_W - 4 - WORKSPACE_W + 10
    agent = w - 4 - AGENT_W // 2
    return ''.join([
        key('alt-spc'), 'pa', key('ret'), WAIT,                            # type, Enter: Pad, window 1
        'hello', key('shift-left'), key('shift-left'), key('ctrl-c'),      # Pad copies "lo"
        key('alt-spc'), move(-4000, -4000), move(*notes), click(), WAIT,   # click: Notes, window 2
        key('ctrl-v'), '!', '\n',                                          # Notes: "text lo!"
        key('meta_l-shift-2'), '\x05shell tasks 1\n', key('alt-tab'),     # only Pad remains
        key('meta_l-2'), '\x05shell tasks 2\n', '\x01',
        mon(f'screendump {workspace_shot(w)}'),
        key('meta_l-shift-1'), '\x05win focus 0\n',                       # empty second desk
        move(-4000, -4000), move(desk1, y), click(), '\x05shell tasks 1 2\n',
        key('alt-tab'),                                                    # Pad restored, raise Notes
        key('alt-tab'), key('alt-shift-tab'),                              # focus 1, then 2
        key('alt-p'), key('right'), key('ret'),                            # the panel, task 1: focus 1
        move(-4000, -4000), move(task2, y), click(),                       # task button 2: focus 2
        move(agent - task2 - 100, 0), click(), move(-120, 0),              # uncover the date
        '\x01', mon(f'screendump {calendar_shot(w)}'),
        move(120, 0), click(), move(100, 0), click(),                      # close month, open Agent
        'x', key('esc'),                                                   # no key reaches a window
        '\n',                                                              # Notes: "text lo!" again
        key('tab'), '\n', key('tab'), 'z', '\n',                           # Clear, Save skipped: "text z"
        key('esc'), '\x01',                                                # Notes ends
        key('meta_l-k'), '\x01', mon(f'screendump {keys_shot(w)}'),        # Super+K, a dump of the key list
        key('alt-print'),                                                  # shell focus: no file
        'x', key('esc'), '\n',                                             # Esc closes it; Pad: "text hello"
        task_inputs(w, h, agent),
        mon(f'screendump {capture_shot(w, "window")}'), key('alt-print'),
        '\x05screenshot saved \n', '\x01',
        mon(f'screendump {capture_shot(w, "screen")}'), key('print'),
        '\x05screenshot saved \n', '\x01',
        mon(f'screendump {capture_shot(w, "saved")}'),
        key('meta_l-spc'), '\x01', mon(f'screendump {launcher_shot(w)}'),  # Super+Space, a dump of the drawer
        'gox', '\x05shell drawer search=gox shown=0 No applications match\n',
        key('esc'), '\x05shell drawer search= shown=\n', key('esc'),     # Esc clears, then closes
        key('meta_l-spc'), 'go', key('ret'),                               # Gone, removed meanwhile
        '\x05shell notice launch Gone failed\n\x05win screen hash\n',
        mon(f'screendump {toast_shot(w)}'),
        key('alt-p'), key('left'), key('left'), key('left'), key('ret'),             # Agent, Power, clock
        '\x05shell focus calendar\n\x05win screen hash\n',
        mon(f'screendump {toast_shot(w, calendar=True)}'), key('esc'), '\x05shell focus none\n',
        # Agent, Power (GUI20), clock, the three status indicators (GUI18), Alerts.
        key('alt-p'), *(key('left') for _ in range(7)), key('ret'),
    ])


def capture_shot(w, kind):
    return os.path.join(OUT, f'capture-{kind}-{w}.ppm').replace(os.sep, '/')


def check_captures(log, size, scale, boot, installed):
    """Read the installed RedSea files independently, after QEMU releases the disk."""
    data = os.path.join(OUT, f'captures-{scale}')
    shutil.rmtree(data, ignore_errors=True)
    check = subprocess.run(ad7.CHECK + ['check', DISK, *installed, data], capture_output=True, text=True)
    if check.returncode:
        return [f'check_install: {check.stdout[-500:]}{check.stderr[-500:]}']
    files = os.path.join(data, 'Modern', 'Files')
    names = [f'Shot{i:04}.PPM' for i in range(1, 2 * boot + 3)]
    if sorted(n for n in os.listdir(files) if n.endswith('.PPM')) != names:
        return [f'expected exactly {names} on drive C']
    for name in names[:-2]:
        previous = os.path.join(OUT, 'captures-1', 'Modern', 'Files', name)
        if not filecmp.cmp(previous, os.path.join(files, name), shallow=False):
            return [f'{name} changed after reboot']
    if re.findall(r'^screenshot saved (\S+)', log, re.M) != names[-2:] or 'screenshot failed' in log:
        return ['unexpected screenshot results']
    before = log.split('screenshot saved', 1)[0]
    focus = re.findall(r'^win focus (\d+)', before, re.M)
    geometry = re.findall(rf'^win {focus[-1]} at (-?\d+),(-?\d+) size (\d+)x(\d+)', before, re.M) if focus else []
    if not geometry:
        return ['missing focused frame geometry']
    x, y, cw, ch = map(int, geometry[-1])
    w, h = size
    # Window logs give the outer origin and content size. Include the 3-pixel
    # borders and 24-pixel title, excluding shadow and off-screen pixels.
    crop = (max(0, x*scale), max(0, y*scale), min(w, (x+cw+6)*scale), min(h, (y+ch+27)*scale))
    for kind, name, (left, top, right, bottom) in [
            ('window', names[-2], crop), ('screen', names[-1], (0, 0, w, h))]:
        ref = capture_shot(w // scale, kind)
        if not os.path.isfile(ref):
            return [f'missing {kind} reference']
        width, height, pixels = ppm(ref)
        if (width, height) != size or len(pixels) != w*h*3:
            return [f'wrong size {kind} reference']
        expected = b''.join(pixels[3*(r*w+left):3*(r*w+right)] for r in range(top, bottom))
        with open(os.path.join(files, name), 'rb') as f:
            if f.read() != f'P6\n{right-left} {bottom-top}\n255\n'.encode() + expected:
                return [f'{name} differs from {kind} reference at scale {scale}']
    return []


def inventory(root):
    """Include directories and every file, even unexpected temporary or hidden names."""
    return {p.relative_to(root).as_posix(): None if p.is_dir() else hashlib.sha256(p.read_bytes()).digest()
            for p in root.rglob('*')}


def live_volume():
    """Raw RedSea paths, attributes and file hashes, without host case folding or .Z expansion."""
    with open(DISK, 'rb') as f:
        _, first, last = check_install.parts_ok(f, os.path.getsize(DISK) // 512)[-2]

        def read(block, size):
            if size < 0 or (size and not first <= block <= last + 1 - (size + 511) // 512):
                sys.exit('RedSea entry outside the data partition')
            if not size:
                return b''
            f.seek(block * 512)
            data = f.read(size)
            if len(data) != size:
                sys.exit('short RedSea entry')
            return data

        root, = struct.unpack_from('<q', read(first, 512), 24)
        length, = struct.unpack_from('<q', read(root, 512), 48)
        todo = [(b'', root, length)]
        seen, entries = set(), {}
        while todo:
            prefix, block, size = todo.pop()
            if block in seen or size < 128 or size % 64:
                sys.exit('invalid or repeated RedSea directory')
            seen.add(block)
            directory = read(block, size)
            for i in range(128, size, 64):
                attr, field, start, n = struct.unpack_from('<H38sqq', directory, i)
                name = field.split(b'\0', 1)[0]
                if not name:
                    break
                if attr & redsea_extract.ATTR_DELETED:
                    continue
                path = prefix + name
                if b'/' in name or path in entries:
                    sys.exit(f'ambiguous RedSea entry {path!r}')
                if attr & redsea_extract.ATTR_DIR:
                    entries[path] = (attr, None)
                    todo.append((path + b'/', start, n))
                else:
                    entries[path] = (attr, hashlib.sha256(read(start, n)).digest())
        return entries


def check_sdk_namespace(journal_start):
    """Present the interrupted drive as L on a writable backend, never as C."""
    test_sdk.DIR = OUT
    scratch = 'target/ad12shell/ns1.img'
    with open(scratch, 'wb') as f:
        f.truncate(16 << 20)

    def boot(image, test, read_only=False):
        before = test_sdk.sdkimg.sha256_file(image)
        log = test_sdk.boot(image, test, c=scratch, timeout=180, read_only=read_only)
        if test_sdk.sdkimg.sha256_file(image) != before or 'panic' in log:
            sys.exit(f'namespace 2 modified or panic: {image}')
        return log

    stage = Path(OUT, 'sdk-stage')
    stage.mkdir(exist_ok=True)
    (stage / 'tos.rs').write_bytes(test_sdk.FILES['tos.rs'])
    fixture = 'target/ad12shell/sdk-fixture.img'
    test_sdk.mksdk('build', str(stage), fixture)
    log = boot(fixture, test_sdk.CHECK)
    test_sdk.need(log, 'nvme: sdk: 1 of 1 partitions mounted read-only', 'sdk=1', '=== end')

    torn = 'target/ad12shell/torn.img'
    shutil.copyfile(DISK, torn)
    with open(torn, 'r+b') as f:
        f.seek(journal_start * 512)
        f.write(b'\0')  # damage the magic but leave the rest of the committed header

    def refused(image, *markers, read_only=False):
        log = boot(image, 'try { "visible=%d\\n",FileFind("L:/Modern/Files/Shot0006.PPM"); }\n'
                          'catch { Fs->catch_except=TRUE; "drive unavailable\\n"; }\n',
                   read_only=read_only)
        test_sdk.need(log, *markers, '=== end')
        if ('visible=1' in log or 'replayed ' in log or 'partitions mounted read-only' in log
                or not {'visible=0', 'drive unavailable'}.intersection(log.splitlines())):
            sys.exit(f'namespace 2 exposed pending data: {image}')

    for image in (DISK, torn):
        refused(image, 'journal: read-only volume needs a cleared header', 'nvme: sdk: no drive mounted')
    print('ok   ordinary SDK readable, pending and torn journals refused, all images unchanged')

    # Use the stopped AD19 disk's actual entries. Slot B precedes the true
    # journal and is unused, so it can masquerade as a second, clear journal.
    blocks = os.path.getsize(DISK) // 512
    with open(DISK, 'rb') as f:
        header = check_install.read_blocks(f, 1, 1)
        array = check_install.read_blocks(f, 2, 32)
        if (struct.unpack_from('<QII', header, 72) != (2, 128, 128)
                or check_install.journal_header(f, check_install.SLOT_B) != bytes(512)):
            sys.exit('unexpected AD19 partition table or nonempty slot B header')
    duplicate = bytearray(array)
    duplicate[3*128:3*128+16] = array[5*128:5*128+16]
    hidden = bytearray(array)
    hidden[5*128:6*128] = bytes(128)

    def layout_image(name, primary, backup):
        image = f'target/ad12shell/{name}.img'
        shutil.copyfile(DISK, image)
        tables = test_sdk.sdkimg.gpt_tables(blocks, header[56:72], primary)
        other = test_sdk.sdkimg.gpt_tables(blocks, header[56:72], backup)
        for lba in (blocks - 33, blocks - 1):
            tables[lba] = other[lba]
        with open(image, 'r+b') as f:
            for lba, data in tables.items():
                f.seek(lba * 512)
                f.write(data)
        return image

    refused(layout_image('two-journals', duplicate, duplicate), 'nvme: sdk: multiple journals refused')
    # Either two independently valid copies disagree, or only the copy
    # concealing the committed journal survives. Neither permits a mount.
    split = layout_image('split-gpt', hidden, array)
    refused(split, 'nvme: sdk: degraded GPT refused')
    single = 'target/ad12shell/single-gpt.img'
    shutil.copyfile(split, single)
    with open(single, 'r+b') as f:
        f.seek((blocks - 1) * 512)
        f.write(bytes(512))
    # OVMF can restore a missing backup before the kernel runs. Preserve
    # the missing copy for this boot, then test the restored layout writable.
    refused(single, 'nvme: sdk: degraded GPT refused', read_only=True)
    refused(layout_image('restored-gpt', hidden, hidden), 'nvme: sdk: installed volume missing journal')
    print('ok   duplicate journals, split GPT, missing and restored backups refused without writes')

    # AD8 before AD19 (dd0fb6a2): ESP, DATA_TYPE immediately after it,
    # then the journal. Rebuild RedSea at its old absolute block offset.
    legacy = bytearray(128 * 128)
    legacy[:128] = array[:128]
    legacy[128:384] = array[4*128:6*128]
    start = check_install.STATE_START
    struct.pack_into('<Q', legacy, 128 + 32, start)
    if check_install.guid(legacy[128:144]) != check_install.DATA_TYPE:
        sys.exit('wrong legacy installer data type')
    shot = 'Shot0006.PPM'
    partial = Path(OUT, 'pending', 'Modern', 'Files', shot).read_bytes()
    tree = [('Modern', [('Files', [(shot, partial)])])]
    volume, _ = test_sdk.redsea_mkiso.build_volume(tree, start)
    for present in (True, False):
        if not present:
            legacy[256:384] = bytes(128)
        image = layout_image('legacy-clean' if present else 'legacy-restored', legacy, legacy)
        with open(image, 'r+b') as f:
            f.seek(start * 512)
            f.write(volume)
            if present:
                f.seek(journal_start * 512)
                f.write(bytes(512))
        if present:
            log = boot(image, f'"visible=%d\\n",FileFind("L:/Modern/Files/{shot}");\n')
            test_sdk.need(log, 'nvme: sdk: 1 of 3 partitions mounted read-only', 'visible=1', '=== end')
        else:
            refused(image, 'nvme: sdk: installed volume missing journal')
    print('ok   legacy AD8 data readable with a cleared journal, refused without its GPT entry')


def fault_boot(img, fault, follow, setup=''):
    """Hold a stable frame until a notice or the next input."""
    before, after = [capture_shot(1280, fault + suffix) for suffix in ('-before', '-after')]
    for path in (before, after):
        Path(path).unlink(missing_ok=True)
    keys = ''.join([setup, '\x01', mon(f'screendump {before}'), key('print'), '\x05screenshot failed\n',
                    '\x01', mon(f'screendump {after}'), follow, mon('quit')])
    os.environ['KERNEL_JOURNAL_FAULT'] = fault
    try:
        log = run_kernel.run(timeout=150, keys=keys, ready=('ad12', 1), image=img, boot_profile=b'modern\n')
    finally:
        os.environ.pop('KERNEL_JOURNAL_FAULT', None)
    if (f'journal: fault {fault}' not in log or log.count('screenshot failed') != 1
            or 'panic' in log or ppm(before) != ppm(after)):
        sys.exit(f'{fault}: expected one failed save without a visible notice\n{log[-1500:]}')
    w, h, pixels = ppm(before)
    if (w, h, len(pixels)) != (1280, 800, 1280*800*3):
        sys.exit(f'{fault}: wrong reference frame')
    return log, b'P6\n1280 800\n255\n' + pixels


def capture_faults(base, img, installed):
    """Fail before staging, then during home writes after the durable commit header."""
    expected = inventory(Path(OUT, 'captures-2', 'Modern', 'Files'))

    def checked_files(stage):
        data = Path(OUT, stage)
        shutil.rmtree(data, ignore_errors=True)
        subprocess.run(ad7.CHECK + ['check', DISK, *installed, str(data)], check=True, stdout=subprocess.DEVNULL)
        return inventory(data / 'Modern' / 'Files')

    # The launcher removed Gone on the previous boot. The supervisor installs
    # it again before accepting input, using the same executable as Notes.
    volume = live_volume()
    gone = b'Modern/Apps/Gone'
    if gone in volume:
        sys.exit('Gone still installed before the failure-only boot')
    volume[gone] = volume[b'Modern/Apps/Notes']
    volume[gone + b'/App.ELF'] = volume[b'Modern/Apps/Notes/App.ELF']
    volume[gone + b'/App.TXT'] = volume[b'Modern/Files/Gone/App.TXT']
    source = hashlib.sha256(b'source 1\nproject Gone\nimage boot 1\n').digest()
    volume[gone + b'/Source.TXT'] = (volume[b'Modern/Apps/Notes/Source.TXT'][0], source)
    log, _ = fault_boot(img, 'shot-read', '')
    actual = live_volume()
    if actual != volume:
        delta = sorted(p for p in actual.keys() | volume.keys() if actual.get(p) != volume.get(p))
        sys.exit(f'failed save changed live RedSea entries: {delta!r}')
    if 'screenshot saved' in log or checked_files('failure-only') != expected:
        sys.exit('empty abort: failed save changed the directory or reported success')
    print('ok   failed save preserved all live raw RedSea names and file bytes')

    retry = Path(capture_shot(1280, 'retry'))
    retry.unlink(missing_ok=True)
    follow = (key('esc') + '\x01' + mon(f'screendump {retry.as_posix()}')
              + key('print') + '\x05screenshot saved Shot0005.PPM\n')
    log, failed = fault_boot(img, 'shot-read', follow, setup=key('meta_l-k'))
    w, h, pixels = ppm(str(retry))
    frame = b'P6\n1280 800\n255\n' + pixels
    if (w, h) != (1280, 800) or len(frame) != len(failed) or frame == failed:
        sys.exit('empty abort: retry needs different pixels at the same size')
    expected['Shot0005.PPM'] = hashlib.sha256(frame).digest()
    if log.count('screenshot saved') != 1 or checked_files('retry') != expected:
        sys.exit('empty abort: expected only the retry to add one complete file')
    print('ok   empty reservation released, immediate retry saved the only new file')

    # Launching Notes reads its manifest through the same drive after the error.
    launch = key('esc') + key('alt-spc') + 'Notes' + key('ret') + '\x05shell notice launch Notes failed\n'
    log, frame = fault_boot(img, 'shot-home', launch, setup=key('meta_l-k'))
    if ('screenshot saved' in log or 'journal: read blocked pending replay' not in log
            or hashlib.sha256(frame).digest() == expected['Shot0005.PPM']):
        sys.exit('late failure: success reported or guest reads still possible')
    # Inspect raw home blocks with QEMU stopped. Prove the fault landed after
    # directory publication and before all the pixels, not merely before commit.
    raw = Path(OUT, 'pending')
    shutil.rmtree(raw, ignore_errors=True)
    with open(DISK, 'rb') as f:
        data, journal = check_install.parts_ok(f, os.path.getsize(DISK) // 512)[-2:]
        if check_install.journal_header(f, journal[1])[:8] != b'TOSJRNL1':
            sys.exit('missing committed redo header')
        root = struct.unpack_from('<q', check_install.read_blocks(f, data[1], 1), 24)[0]
        size = struct.unpack_from('<q', check_install.read_blocks(f, root, 1), 48)[0]
        redsea_extract.walk(f, root, size, str(raw), {'files': 0, 'bytes': 0, 'failed': []})
    files = raw / 'Modern' / 'Files'
    name = 'Shot0006.PPM'
    partial = (files / name).read_bytes()
    snapshot = inventory(files)
    del snapshot[name]
    if snapshot != expected or partial[:512] != frame[:512] or partial == frame:
        sys.exit('wrong directory delta or fault did not interrupt pixel writes')
    check_sdk_namespace(journal[1])
    test = Path(OUT, 'Test.HC')
    with test.open('w', newline='\n') as f:
        f.write('try {\n'
                '  "visible=%d\\n",FileFind("C:/Modern/Files/Shot0006.PPM");\n'
                '} catch { Fs->catch_except=TRUE; "drive unavailable\\n"; }\n')
    log = ad7.boot(base, fault='shot-replay', timeout=180, test=str(test))
    if ('journal: fault shot-replay before home write' not in log
            or 'journal: recovery refused:' not in log or 'nvme: no drive mounted' not in log
            or 'visible=1' in log or 'replayed ' in log
            or not {'visible=0', 'drive unavailable'}.intersection(log.splitlines())):
        sys.exit(f'failed replay exposed the drive or reported recovery\n{log[-1500:]}')
    print('ok   failed replay kept the partial drive unavailable')
    with test.open('w', newline='\n') as f:
        f.write('"recovered=%d\\n",FileFind("C:/Modern/Files/Shot0006.PPM");\n')
        # Exercise the same implicit directory creation as screenshot writes.
        f.write('FileWrite("C:/Block","first",5);\n'
                'FileWrite("C:/Nested/Block","second",6);\n'
                '"first=%d\\n",FileWrite("C:/Block/Files/Shot.PPM","bad",3);\n'
                '"second=%d\\n",FileWrite("C:/Nested/Block/Shot.PPM","bad",3);\n'
                'FileWrite("C:/Absent/Files/Shot.PPM","ok",2);\n')
    log = ad7.boot(base, timeout=180, test=str(test))
    expected[name] = hashlib.sha256(frame).digest()
    if ('recovered=1' not in log.splitlines() or not re.search(r'replayed [1-9]\d* blocks', log)
            or checked_files('recovered') != expected):
        sys.exit('replay did not restore exactly the complete screenshot and prior directory')
    print('ok   partial home data inaccessible, reboot replay restored the exact frame and prior files')
    root = Path(OUT, 'recovered')
    if (not {'first=0', 'second=0'}.issubset(log.splitlines())
            or (root / 'Block').read_bytes() != b'first'
            or (root / 'Nested' / 'Block').read_bytes() != b'second'
            or (root / 'Absent' / 'Files' / 'Shot.PPM').read_bytes() != b'ok'):
        sys.exit('directory creation replaced a regular file or failed on absent components')
    print('ok   both file collisions preserved, absent directories created')


def calendar_shot(w):
    return os.path.join(OUT, f'calendar-{w}.ppm').replace(os.sep, '/')


def calendar_pixels(path, size, scale):
    if not os.path.exists(path):
        return ['missing calendar dump']
    w, h, px = ppm(path)
    if (w, h) != size:
        return ['wrong calendar size']

    def pixel(x, y):
        i = 3 * ((h + y * scale) * w + w + x * scale)
        return px[i:i+3]

    # Noon UTC on leap day becomes Friday 1 March at UTC+13.
    expected = (4, 4) if scale == 1 else (5, 0)
    selected = [(col, row) for row in range(6) for col in range(7)
                if pixel(-244 + 12 + col * 32, -PANEL - 200 + 54 + row * 23).hex() == '5b9bff']
    if selected != [expected]:
        return [f'wrong calendar highlight {selected}, expected {expected}']
    # Fingerprint the foreground masks of the verified GUI16 gallery crops.
    # Sample one pixel per logical point and exclude minutes, which advance during boot.
    for (left, top, right, bottom), control, local in [
        # The clock sits 28 logical pixels further left since the Power button (GUI20).
        ((-252, -22, -235, -6), ('12', 0x560baea9dc2a49b0), ('01', 0xf9d690f3cea20cdf)),
        ((-209, -22, -124, -6), ('2024-02-29', 0xa8b6d0c3896e1b9e), ('2024-03-01', 0x8764484c5c8e1b87)),
        ((-232, -222, -120, -202), ('February 2024', 0x01c879743ec2a21d), ('March 2024', 0x6f2e7c866da166e6)),
    ]:
        label, want = control if scale == 1 else local
        got = fnv(pixel(x, y)[0] > 125 for y in range(top, bottom) for x in range(left, right))
        if got != want:
            return [f'expected {label!r} in calendar dump, got mask {got:016x}']
    return []


def toast_shot(w, calendar=False):
    label = 'calendar-toasts' if calendar else 'toasts'
    return os.path.join(OUT, f'{label}-{w}.ppm').replace(os.sep, '/')


def task_shot(w):
    return os.path.join(OUT, f'tasks-{w}.ppm').replace('\\', '/')


def task_inputs(w, h, agent):
    """Fill the desk, toggle Pad, raise the first overflow row and middle-click Pad."""
    room = w - TASK_X - CLOCK_W - STATUS_W - AGENT_W - 4 - WORKSPACE_W
    buttons = room // 80
    step = room // buttons
    first = TASK_X + 12
    more = first + (buttons - 1) * step
    # More has an eight-row viewport. Extra rows scroll.
    row = h - PANEL - 4 - (28 + 16 * min(8, 17 - buttons)) + 32
    launch = key('alt-spc') + 'notes' + key('ret') + WAIT
    return ''.join([
        key('ctrl-t'), '\x01',
        *(launch + name + key('ctrl-t') + '\x01' for name in ('alpha', 'beta', 'gamma')),
        move(first - agent, 0), click(), click(), click(),
        move(more - first, 0), click(), '\x01', mon(f'screendump {task_shot(w)}'),
        move(0, row - (h - PANEL // 2)), click(),
        move(first - more, h - PANEL // 2 - row), mon('mouse_button 4'), mon('mouse_button 0'), '\x01',
        # Replace Pad's four windows before testing the notice on a full panel.
        launch, 'delta', key('ctrl-t'), '\x01',
    ])


def task_pixels(path, size, scale):
    if not os.path.exists(path):
        return ['missing task dump']
    w, h, px = ppm(path)
    if (w, h) != size:
        return ['wrong task dump size']
    width = w // scale
    room = width - TASK_X - CLOCK_W - STATUS_W - AGENT_W - 4 - WORKSPACE_W
    count = room // 80
    step = room // count

    def colours(x, y, dx, dy):
        return {px[i:i+3] for row in range(y * scale, (y + dy) * scale)
                for i in range((row * w + x * scale) * 3, (row * w + (x + dx) * scale) * 3, 3)}

    y = h // scale - PANEL
    for i in range(count):
        x = TASK_X + i * step
        if len(colours(x + 5, y + 6, step - 14, 16)) < 8 or colours(x + step - 4, y + 6, 4, 16) != {PANEL_BG}:
            return [f'blank task or label outside button {i}']
    for i in range(min(8, 17 - count)):
        if len(colours(width - CLOCK_W - STATUS_W - AGENT_W - 196, y - 23 - 16 * i, 170, 16)) < 8:
            return [f'blank overflow row {i}']
    return []


def workspace_shot(w):
    return os.path.join(OUT, f'workspace-2-{w}.ppm').replace(os.sep, '/')


def workspace_pixels(path, size, scale):
    """Only Notes and the second workspace should be marked after the switch."""
    if not os.path.exists(path):
        return ['missing workspace dump']
    w, h, px = ppm(path)
    if (w, h) != size:
        return ['wrong workspace dump size']
    left = w // scale - CLOCK_W - STATUS_W - AGENT_W - 4 - WORKSPACE_W

    def pixel(x, y):
        i = ((h - (PANEL - y) * scale) * w + x * scale) * 3
        return px[i:i + 3]

    focus = pixel(TASK_X + 12, PANEL - 3)
    if focus == PANEL_BG or [pixel(left + 10 + i * 24, 4) == focus for i in range(4)] != [False, True, False, False]:
        return ['workspace 2 is not the only highlighted button']
    for i in range(4):
        if len({pixel(left + i * 24 + x, y) for x in range(5, 16) for y in range(6, 22)}) < 2:
            return [f'blank workspace button {i + 1}']
    if pixel(TASK_X + TASK_W + 12, 6) != PANEL_BG:
        return ['a second task is visible on workspace 2']
    return []


def launcher_shot(w):
    """The screen dump taken while Super+Space holds the launcher open, for docs/screenshots."""
    return os.path.join(OUT, f'launcher-{w}.ppm').replace('\\', '/')


def keys_shot(w):
    """The screen dump taken while Super+K shows the key list (GUI23, issue #374)."""
    return os.path.join(OUT, f'keys-{w}.ppm').replace('\\', '/')


def keys_open(path, size, scale):
    """Failures of the key list dump: desktop::win's centred box with a row per global key, its
    background at the right of its title and anti-aliased text in it."""
    if not os.path.exists(path):
        return ['no screen dump of the key list opened by Super+K']
    w, h, px = ppm(path)
    if (w, h) != size:
        return [f'key list dump is {w}x{h}']
    rows = min(GLOBAL_KEYS, (h // scale - PANEL - 22 - 6) // 16)
    box_w, box_h = 24 + KEY_CELLS * 8, 22 + 6 + 16 * rows   # desktop::win::keys_box
    left, top = (w // scale - box_w) // 2, (h // scale - PANEL - 4 - box_h) // 2

    def at(x, y):   # logical pixels
        i = (y * scale * w + x * scale) * 3
        return px[i:i + 3]
    if at(left + box_w - 12, top + 4) != LAUNCHER_BG:
        return [f'no key list in its dump: {at(left + box_w - 12, top + 4).hex()} at its title']
    text = {at(x, y) for y in range(top + 22, top + box_h - 6) for x in range(left + 12, left + box_w - 12)}
    if len(text) < 8:
        return [f'the key list has {len(text)} colours: no text']
    # Each row of GLOBAL_KEYS is a band of LINE (16) pixels below HEADER (22): a blank row is one colour.
    blank = [i for i in range(rows)
             if len({at(x, y) for y in range(top + 22 + 16 * i, top + 38 + 16 * i)
                     for x in range(left + 12, left + box_w - 12)}) < 2]
    return [f'key list rows {blank} hold no text'] if blank else []


def launcher_open(path, size, scale):
    """Failures of the drawer dump (GUI19): its background over the whole desk above the panel and
    anti-aliased names in its first row of tiles."""
    if not os.path.exists(path):
        return ['no screen dump of the drawer opened by Super+Space']
    w, h, px = ppm(path)
    if (w, h) != size:
        return [f'drawer dump is {w}x{h}']
    def at(x, y):   # logical pixels
        i = (y * scale * w + x * scale) * 3
        return px[i:i + 3]
    lw, lh = w // scale, h // scale
    for x, y in ((2, 2), (lw - 3, 2), (2, lh - PANEL - 3), (lw - 3, lh - PANEL - 3)):
        if at(x, y) != LAUNCHER_BG:
            return [f'no drawer in its dump: {at(x, y).hex()} at {x},{y}']
    first, last = drawer_tile(lw, 0), drawer_tile(lw, 5)   # six tiles: three apps, three actions
    text = {at(x, y) for y in range(first[1] + 20, first[1] + 50)
            for x in range(first[0] - 48, last[0] + 48)}
    return [] if len(text) >= 8 else [f'the drawer has {len(text)} colours: no names']


# In order, per boot; {p} is Pad's pid and {n} Notes'. The supervisor's `launched` line is not ordered
# against the application's: app_spawn uses up the supervisor's slice (#466), so the application runs first.
STEPS = [
    'shell launcher: Gone Notes Pad', 'shell drawer search=pa shown=1 Pad', 'shell launch Pad', 'win 1 open: proc {p}',
    'proc {p}: clip at start -4', 'proc {p}: copy lo: 0',
    'shell launch Notes', 'win 2 open: proc {n}', 'proc {n}: clip at start -4', 'proc {n}: paste 2', 'proc {n}: text lo!',
    'proc {n}: probe -2 -2 -5 2',   # E_FAULT, E_FAULT, E_LIMIT, and the clipboard kept its 2 bytes
    'shell tasks 1', 'win focus 1', 'shell tasks 2', 'win focus 2',
    'shell tasks\n', 'win focus 0', 'shell tasks 1 2', 'win focus 1', 'win focus 2',
    'win focus 1', 'win focus 2',
    'shell focus panel', 'win focus 0', 'win focus 1', 'win focus 2',
    'shell focus calendar', 'win focus 0', 'shell focus none', 'win focus 2',
    'shell focus agent', 'win focus 0', 'shell focus none', 'win focus 2', 'proc {n}: text lo!',
    'proc {n}: cleared', 'proc {n}: text z', 'proc {n}: bye', 'win 2 closed', 'shell tasks 1',
    'shell focus keys', 'shell focus none', 'proc {p}: text hello',
    'shell tasks 1 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17',
    'win focus 1', 'win minimised 1', 'win focus 17', 'win minimised', 'win focus 1',
    'shell focus more', 'win focus 0', 'shell focus none', 'win focus {hidden}',
    'proc {p}: close requested', 'win 1 closed',
    'shell tasks 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21',
    'shell launcher: Gone Notes Pad', 'shell drawer search= shown=7 Notes',
    'shell drawer search=gox shown=0 No applications match', 'shell drawer search= shown=7 Notes',
    'shell focus none', 'shell focus launcher', 'shell drawer search=go shown=1 Gone',
    'shell launch Gone', 'shell apps: Notes Pad',
    'shell notice launch Gone failed: not installed', 'shell focus calendar', 'shell focus none',
    'shell focus alerts', 'win screen hash',
]


def build():
    os.makedirs(OUT, exist_ok=True)
    look = ad6.look_args()   # the apps include desktop/src/look.rs
    for elf, src in BUILDS:
        cmd = [ad6.RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
               '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
               '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=debuginfo',
               '-o', os.path.join(OUT, elf), src] + look
        subprocess.run(cmd, check=True, cwd=ROOT)
    with open(os.path.join(OUT, 'Notes.ELF'), 'rb') as f:
        return f.read()


def image(notes):
    tree = os.environ.get('TOS_TREE') or os.path.join(ROOT, 'extracted/TempleOS')
    over = os.path.join(OUT, 'overlay')
    shutil.rmtree(over, ignore_errors=True)
    os.makedirs(os.path.join(over, 'Modern'))
    for elf, _ in BUILDS:
        shutil.copyfile(os.path.join(OUT, elf), os.path.join(over, 'Modern', elf))
    with open(os.path.join(over, 'Modern', 'Run.TXT'), 'w', newline='\n') as f:
        f.write(f'/Modern/ShellSup.ELF {len(notes)} {zlib.crc32(notes):08x}\n/Modern/Notes.ELF\n')
        f.write(f'/Modern/{CRASHER} fault\n')
    path = os.path.join(OUT, 'TempleOS.IMG')
    with open(path, 'wb') as f:
        f.write(mkimage.build_image([tree, os.path.join(ROOT, 'patches'), over]))
    return path


def judge(log, shot, size, boot):
    """(failures, not_run)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((line for line in lines if line.startswith('modern CPU:')), 'CPU check refused')
    fails = [f'test {t} did not pass' for t in ('shell.install', 'shell.clock', 'shell.clipboard_guard', 'shell.take_fault',
                                               'shell.notify', 'shell.fault')
             if f'test\t{t}\tpass' not in log]
    for need in ('modern input: PS/2 keyboard and mouse on interrupts', 'nvme: 1 of 6 partitions mounted'):
        if need not in log:
            fails.append(f'missing {need!r}')
    # Until the first launch only the supervisor runs, blocked in shell_take: the idle desk halts (#508).
    ready = re.search(r'\tready\tad12\r?$', log, re.M)
    if not ready or IDLE not in log[ready.end():].split('proc 1: launched', 1)[0]:
        fails.append(f'no {IDLE!r} while the supervisor waited in shell_take')
    if boot == 1 and 'shell apps: Notes Pad' not in log.split('ready\tad12')[0]:
        fails.append('the second boot did not list the installed applications before the installs')
    # The first task under More: 8 visible tasks at scale 1 and 4 at scale 2 beside the status area.
    pids = {'hidden': 10 if boot == 0 else 6}
    if log.count(': fifth window -5') != 5:
        fails.append('the five fifth windows were not refused')
    for name, tag in (('Pad', 'p'), ('Notes', 'n')):
        # Neither lazy gap may pass the next launch: its process and line are not this one's.
        opened = re.search(rf'^shell launch {name}\r?$(?:(?!^shell launch ).)*?^proc (\d+) start: '
                           rf'(?:(?!^shell launch ).)*?^proc 1: launched {name}\r?$', log, re.M | re.S)
        if not opened:
            fails.append(f'{name} was not launched')
            return fails, None
        pids[tag] = opened[1]
    log = log.replace('\r\n', '\n')
    pos = 0
    for step in STEPS:
        s = step.format(**pids)
        if s.startswith(('win focus ', 'win minimised', 'shell tasks ')):
            s += '\n'  # focus 1 must not match 17, nor an empty minimised list match a nonempty one
        at = log.find(s, pos)
        if at < 0:
            fails.append(f'{s!r} missing or out of order')
            break
        pos = at + len(s)
    # Pad, in the background while Notes has the focus (after Alt+Tab and back), gets E_RIGHTS.
    after = log.split(f'proc {pids["n"]}: text lo!', 1)[-1]
    if f'proc {pids["p"]}: clip in background -4' not in after:
        fails.append('Pad in the background did not get E_RIGHTS from the clipboard')
    other = re.search(r'^proc \d+: clip in background (?!-4\r?$)', log, re.M)
    if other:
        fails.append(f'a background window read the clipboard: {other[0]!r}')
    leaked = re.search(rf'^proc {pids["n"]}: text [^\r\n]*x', log, re.M)
    if leaked:
        fails.append(f'a key typed into the agent placeholder reached Notes: {leaked[0]!r}')
    leaked = re.search(rf'^proc {pids["p"]}: text [^\r\n]*x', log, re.M)
    if leaked:
        fails.append(f'a key typed into the key list reached Pad: {leaked[0]!r}')
    for bad in ('halted', 'panic'):
        if bad in log:
            fails.append(f'the log has {bad!r}')
    m = re.findall(r'^win screen hash ([0-9a-f]{16})\r?$', log, re.M)
    if not m:
        fails.append('no screen hash')
    elif not os.path.exists(shot):
        fails.append('no screen dump')
    else:
        w, h, px = ppm(shot)
        if (w, h) != size or f'{fnv(px):016x}' != m[-1]:
            fails.append(f'screen {w}x{h} hash {fnv(px):016x}, logged {size} {m[-1]}')
        at = lambda x, y: px[(y * w + x) * 3:(y * w + x) * 3 + 3]   # noqa: E731
        if at(0, 0) != DESK_TOP or at(w - 1, h - 1) != PANEL_BG:
            fails.append(f'not the look: desk {at(0, 0).hex()}, panel {at(w - 1, h - 1).hex()}')
        panel = {at(x, y) for y in range(h - PANEL * CASES[boot][3], h) for x in range(w)}
        if len(panel) < 8:
            fails.append(f'the panel has {len(panel)} colours: no anti-aliased text')
        scale = CASES[boot][3]
        if 'shell focus alerts' not in log:
            fails.append('Alerts did not take focus')
        path = toast_shot(w // scale)
        if not os.path.exists(path):
            fails.append('missing toast capture')
        else:
            # Compare every card pixel, excluding the two-pixel gaps showing the desktop.
            raised = toast_shot(w // scale, calendar=True)
            if not os.path.exists(raised):
                fails.append('missing calendar toast capture')
            else:
                normal, above = ppm(path)[2], ppm(raised)[2]
                for i in range(3):
                    top = h - (PANEL + 6 + (i + 1) * 56) * scale
                    offset = (196 + 4) * scale * w * 3
                    for row in range(top, top + 54 * scale):
                        start = (row * w + w - 308 * scale) * 3
                        end = start + 302 * scale * 3
                        if normal[start:end] != above[start-offset:end-offset]:
                            fails.append(f'calendar obscured toast {i}')
                            break
            saved = capture_shot(w // scale, 'saved')
            if not os.path.isfile(saved):
                return fails + ['missing screenshot notifications'], None
            for label, pixels, gap, count in [('toast', ppm(path)[2], 6, 3),
                                              ('history', px, 4, 5), ('saved', ppm(saved)[2], 6, 2)]:
                for i in range(count):
                    top = h - (PANEL + gap + (i + 1) * 56) * scale
                    for line, ink in [(0, b'\x5b\x9b\xff'), (1, b'\xe8\xea\xee')]:
                        y = top + (3 + line * 16) * scale
                        if not any(ink in pixels[(r*w+w-298*scale)*3:(r*w+w-20*scale)*3]
                                   for r in range(y, y + 16*scale)):
                            fails.append(f'{label} row {i} missing line {line}')
                if label == 'saved':
                    continue
                # The fault is second newest. History also contains the two captures.
                x = w - 17 * scale
                y = h - (PANEL + gap + (count - 1) * 56 - 3) * scale
                if not any(b > r + 60 and b > g + 30
                           for row in range(y, y + 16 * scale)
                           for col in range(x, x + 8 * scale)
                           for r, g, b in [pixels[(row*w+col)*3:(row*w+col)*3+3]]):
                    fails.append(f'{label} truncated fault name')
    return fails, None


def main():
    os.makedirs(OUT, exist_ok=True)
    base = os.environ.get('TOS_QEMU_ARGS_BASE', '-accel whpx -cpu host')
    ad7.OUT, ad7.DISK = OUT, DISK
    installed = ad7.install(base)
    img = image(build())
    for k in ('KERNEL_AHCI', 'KERNEL_NVME_FAULT', 'KERNEL_INSTALL_FAULT', 'KERNEL_JOURNAL_FAULT', 'KERNEL_USB',
              'KERNEL_AD5'):
        os.environ.pop(k, None)
    os.environ['KERNEL_NVME'] = 'qemu'
    failed = False
    for boot, (name, display, size, scale) in enumerate(CASES):
        if boot:
            # Seed the installed volume between boots, not the read-only boot image.
            test = os.path.join(OUT, 'Test.HC')
            setting = 'utc_offset_minutes=780'
            with open(test, 'w', newline='\n') as f:
                f.write(f'"offset=%d\\n",FileWrite("C:/Modern/Settings.TXT","{setting}",{len(setting)})>0;\n')
            if 'offset=1' not in ad7.boot(base, timeout=180, test=test).splitlines():
                sys.exit('failed to seed C:/Modern/Settings.TXT')
        os.environ['TOS_QEMU_ARGS'] = (f'{base} -rtc base=2024-02-29T12:00:00 -nic none '
                                       f'-drive file={DISK},format=raw,if=none,id=nv0 '
                                       '-device nvme,serial=tosdesk0,drive=nv0')   # no "ad12": see ready below
        shot = os.path.join(OUT, f'{size[0]}x{size[1]}.ppm')
        launcher = launcher_shot(size[0] // scale)
        keylist = keys_shot(size[0] // scale)
        tasks = task_shot(size[0] // scale)
        calendar = calendar_shot(size[0] // scale)
        workspace = workspace_shot(size[0] // scale)
        for old in (shot, launcher, keylist, tasks, workspace, calendar, toast_shot(size[0] // scale),
                    *(capture_shot(size[0] // scale, k) for k in ('window', 'screen', 'saved')),
                    toast_shot(size[0] // scale, calendar=True)):
            if os.path.exists(old):
                os.remove(old)
        keys = inputs(size[0] // scale, size[1] // scale)
        log = run_kernel.run(timeout=150, shot=shot, keys=keys, ready=('ad12', 1), image=img,
                             boot_profile=b'modern\n', boot_display=display, finish_after=STEPS[-2])
        fails, not_run = judge(log, shot, size, boot)
        fails += launcher_open(launcher, size, scale)
        fails += keys_open(keylist, size, scale)
        fails += task_pixels(tasks, size, scale)
        fails += workspace_pixels(workspace, size, scale)
        fails += calendar_pixels(calendar, size, scale)
        fails += check_captures(log, size, scale, boot, installed)
        if not_run:
            print(f'not run: {not_run}')
            sys.exit(2)
        for line in log.splitlines():
            if line.startswith(('shell ', 'win focus', 'proc 1: launch')):
                print(f'  [{name}] {line}')
        if fails:
            failed = True
            sys.stdout.write(log[-4000:])
            print(f'FAILED [{name}]: ' + '; '.join(fails))
        else:
            print(f'ok   {name}')
    if not failed:
        capture_faults(base, img, installed)
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
