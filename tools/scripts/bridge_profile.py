"""Show and switch the AD14 bridge that serves Eve's agent (I82d, docs/AD14-Bridge.md).

Usage:
  py -I tools/scripts/bridge_profile.py show
  py -I tools/scripts/bridge_profile.py use claude|codex
  py -I tools/scripts/bridge_profile.py serve [listener options]
  py -I tools/scripts/bridge_profile.py guest IMAGE

The profile `claude` is claude_bridge.py with claude-sonnet-5-5 on port 47821, the profile `codex`
is codex_bridge.py with gpt-6.3-astra on port 47822. The active profile is one word in STATE, next to
both bridge directories; without the file it is `claude`. `serve` starts the active listener with
its own defaults and passes further options through. test_ad15_ui.py --bridge and
test_ad20_product.py --bridge default to the active profile's model. `guest` stores the active
directory's Bridge.KEY and Bridge.CA and the matching model line of Agent.CFG on the installed drive
C of IMAGE, a stopped QEMU raw disk, with two compatibility boots: one reads Agent.CFG (an image
without it is refused), the other writes the three files and prints each one's size and FNV-1a for comparison, so the token
never reaches the serial log. It
keeps every other line of Agent.CFG.
"""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import claude_bridge  # noqa: E402
import codex_bridge  # noqa: E402

PROFILES = {
    'claude': (claude_bridge, claude_bridge.PINNED, claude_bridge.PORT, Path(claude_bridge.DEFAULT_DIR)),
    'codex': (codex_bridge, codex_bridge.MODEL, codex_bridge.PORT, codex_bridge.DEFAULT),
}
DEFAULT = 'claude'
STATE = Path(claude_bridge.DEFAULT_DIR).with_name('bridge-profile')
CFG = 'C:/Modern/Files/Agent.CFG'


def active():
    try:
        name = STATE.read_text(encoding='ascii').strip()
    except FileNotFoundError:
        return DEFAULT
    if name not in PROFILES:
        raise SystemExit(f'{STATE} names no profile: {name!r}; run use claude|codex')
    return name


def model():
    """The model the active profile serves: the default of the --bridge harnesses."""
    return PROFILES[active()][1]


def use(name):
    if name not in PROFILES:
        raise SystemExit(f'unknown profile {name!r}; use claude or codex')
    STATE.parent.mkdir(parents=True, exist_ok=True)
    tmp = STATE.with_name(STATE.name + '.tmp')
    tmp.write_text(name + '\n', encoding='ascii', newline='\n')
    os.replace(tmp, STATE)


def model_line(name):
    _, m, port, _ = PROFILES[name]
    return f'model 10.0.2.2 {port} {claude_bridge.NAME} {m}'


def splice(cfg, line):
    """Agent.CFG with its model lines replaced by `line`, first; every other line kept as it is."""
    rest = [l for l in cfg.split('\n') if not l.startswith('model ')]
    if rest and rest[-1] == '':
        rest.pop()
    return '\n'.join([line, *rest]) + '\n'


def hexdump(paths):
    """HolyC that prints `<n>hex=<bytes>` for each readable path in `paths` (n its index), or `<n>none`."""
    return 'U8 *s;I64 z,i;\n' + ''.join(
        f'z=0;s=FileRead("{p}",&z);\nif(s){{"{n}hex=";for(i=0;i<z;i++)"%02X",s[i];"\\n";Free(s);}}'
        f'else "{n}none\\n";\n' for n, p in enumerate(paths))


def fnv(data):
    """FNV-1a over `data`, as `sums` computes it in the guest."""
    h = 0xcbf29ce484222325
    for b in data:
        h = ((h ^ b) * 0x100000001b3) & (2**64 - 1)
    return h


def sums(paths):
    """HolyC that prints `<n>sum=<size> <FNV-1a>` for each readable path, so no secret reaches the log."""
    return 'U8 *s;I64 z,i;U64 h;\n' + ''.join(
        f'z=0;s=FileRead("{p}",&z);\nif(s){{h=0xcbf29ce484222325;for(i=0;i<z;i++)h=(h^s[i])*0x100000001b3;'
        f'"{n}sum=%d %X\\n",z,h;Free(s);}}else "{n}none\\n";\n' for n, p in enumerate(paths))


def summed(log, n):
    """(size, FNV-1a) boot `sums` printed for index `n`, or None when it printed none or not once."""
    found = re.findall(rf'^{n}sum=(\d+) ([0-9A-F]+)\r?$', log, re.M)
    return (int(found[0][0]), int(found[0][1], 16)) if len(found) == 1 else None


def dumped(log, n):
    """The bytes boot `hexdump` printed for index `n`, or None when it printed none or not once."""
    found = re.findall(rf'^{n}hex=([0-9A-F]*)\r?$', log, re.M)
    return bytes.fromhex(found[0]) if len(found) == 1 else None


def show():
    name = active()
    _, m, port, d = PROFILES[name]
    ready = 'initialized' if (d / 'guest' / 'Bridge.KEY').is_file() else 'not initialized: run its init'
    print(f'profile {name}: {m} on 127.0.0.1:{port}, directory {d} ({ready})')
    print(f'Agent.CFG: {model_line(name)}')


def boot(image, test, overlay):
    import test_ad14_model as ad14m
    import mkimage
    tree = os.environ.get('TOS_TREE', str(HERE.parents[1] / 'extracted/TempleOS'))
    boot_img = Path(overlay) / 'boot.img'
    files = Path(overlay) / 'files'
    boot_img.write_bytes(mkimage.build_image([tree, str(HERE.parents[1] / 'patches'), str(files)]))
    hc = Path(overlay) / 'Bridge.HC'
    hc.write_text(test, newline='\n')
    drive = f' -drive file={image},format=raw,if=none,id=nv0 -device nvme,serial=bridge0,drive=nv0'
    return ad14m.boot({'KERNEL_NVME': 'qemu'}, '-accel whpx -cpu host' + drive, timeout=180, test=str(hc),
                      image=str(boot_img))


def guest(image):
    image = Path(image).resolve()
    if not image.is_file():
        raise SystemExit(f'no disk image {image}')
    # shortcut: Windows refuses to rename a file QEMU holds open; elsewhere stop QEMU first yourself.
    try:
        os.replace(image, image)
    except OSError:
        raise SystemExit(f'{image} is in use; stop its QEMU first')
    name = active()
    d = PROFILES[name][3] / 'guest'
    if not (d / 'Bridge.KEY').is_file() or not (d / 'Bridge.CA').is_file():
        raise SystemExit(f'profile {name} has no guest files in {d}; run its init')
    with tempfile.TemporaryDirectory() as tmp:
        (Path(tmp) / 'files').mkdir()
        old = dumped(boot(image, hexdump([CFG]), tmp), 0)
        if old is None:
            raise SystemExit('could not read Agent.CFG from the image; nothing was written')
        want = {'Bridge.KEY': (d / 'Bridge.KEY').read_bytes(), 'Bridge.CA': (d / 'Bridge.CA').read_bytes(),
                'Agent.CFG': splice(old.decode('latin-1'), model_line(name)).encode('latin-1')}
        files = Path(tmp) / 'files'
        for n, data in want.items():
            (files / n).write_bytes(data)
        names = list(want)
        # Copy each file only when its B: read worked, then read all three back from C: in the same boot.
        log = boot(image, 'U8 *b;I64 y;\n' + ''.join(
            f'y=0;b=FileRead("B:/{n}",&y);if(b){{FileWrite("C:/Modern/Files/{n}",b,y);Free(b);}}\n'
            for n in names) + sums([f'C:/Modern/Files/{n}' for n in names]), tmp)
        bad = [n for i, n in enumerate(names) if summed(log, i) != (len(want[n]), fnv(want[n]))]
        if bad:
            raise SystemExit(f'{", ".join(bad)} on the image differ from what was written; check C:/Modern/Files/')
    print(f'{image}: profile {name}, {model_line(name)}')


def selftest():
    cfg = 'model 1.2.3.4 443 api.anthropic.com x\nbuild a b c\nlimits 60 600\n'
    line = model_line('codex')
    assert splice(cfg, line) == f'{line}\nbuild a b c\nlimits 60 600\n'
    assert splice('build a\n', line) == f'{line}\nbuild a\n'
    assert splice('', line) == line + '\n'
    assert splice('limits 1 2\r\n\nmodel a\nmodel b\nbuild x', line) == f'{line}\nlimits 1 2\r\n\nbuild x\n'
    assert dumped('x\n0hex=41FF\r\n0none\n', 0) == b'A\xff' and dumped('0none\r\n', 0) is None
    assert dumped('0hex=41\n0hex=41\n', 0) is None and dumped('1hex=41\n', 0) is None
    assert fnv(b'') == 0xcbf29ce484222325 and fnv(b'a') == 0xaf63dc4c8601ec8c
    assert summed('2sum=5 AF63DC4C8601EC8C\r\n', 2) == (5, fnv(b'a')) and summed('2none\n', 2) is None
    assert model_line('claude') == 'model 10.0.2.2 47821 claude-bridge.internal claude-sonnet-5-5'
    global STATE
    saved = STATE
    with tempfile.TemporaryDirectory() as tmp:
        STATE = Path(tmp) / 'bridge-profile'
        try:
            assert active() == 'claude' and model() == 'claude-sonnet-5-5'
            use('codex')
            assert active() == 'codex' and model() == 'gpt-6.3-astra'
            try:
                use('gemini')
                raise AssertionError('unknown profile accepted')
            except SystemExit:
                pass
            assert active() == 'codex'
            STATE.write_text('bogus\n')
            try:
                active()
                raise AssertionError('corrupt state accepted')
            except SystemExit:
                pass
        finally:
            STATE = saved
    print('bridge_profile selftest ok')


def main():
    if sys.argv[1:] == ['--selftest']:
        return selftest()
    if sys.argv[1:2] == ['serve']:
        mod = PROFILES[active()][0]
        return subprocess.call([sys.executable, '-I', mod.__file__, 'serve', *sys.argv[2:]])
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest='action', required=True)
    sub.add_parser('show')
    sub.add_parser('use').add_argument('name', choices=sorted(PROFILES))
    sub.add_parser('guest').add_argument('image')
    a = ap.parse_args()
    if a.action == 'use':
        use(a.name)
        print(f'active bridge: {a.name}. Restart the listener with serve, and run guest IMAGE for installed disks.')
    elif a.action == 'guest':
        guest(a.image)
    show()


if __name__ == '__main__':
    sys.exit(main())
