"""Build TempleOS.IMG: a plain RedSea file system image, the RAM disk of the Rust kernel.

Usage: py -I tools/scripts/mkimage.py [--free MB] [--session|--live|--look] <out.img> <tree> [overlay ...]

The image holds the files of <tree>; a file of an overlay directory replaces the file
of the same path or is added. Files are stored as given under the names they have, so
a file whose name ends in .Z must already be compressed. The boot block is block 0, as
on a drive that was formatted whole; there is no ISO wrapper and no boot code.
--free is the space left for the system to write files, 16 MB if not given.
--session adds /Modern/Session.ELF and its four first-use applications (I106 and I120)
using Cargo and rustc's x86_64-unknown-none target;
the installer copies the image, and the file with it, into the installed disk's slot.
--live also builds the desktop distribution supervisor as /Modern/Live.ELF for Try Eve.
--look is --live without the Install application, for the look-only preview (mkrelease.py).
redsea_extract.py reads the image back.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import redsea_mkiso     # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
RUSTC = shutil.which('rustc') or os.path.expanduser('~/.cargo/bin/rustc' + ('.exe' if os.name == 'nt' else ''))


def merge(base, over):
    """Lay one scan() result over another: directories merge, anything else is replaced."""
    out = dict(base)
    for name, x in over:
        old = out.get(name)
        out[name] = merge(old, x) if isinstance(x, list) and isinstance(old, list) else x
    return sorted(out.items())


def build_image(dirs, free_mb=16):
    """Return the image for a tree and its overlays, with free_mb megabytes unused."""
    tree = []
    for d in dirs:
        tree = merge(tree, redsea_mkiso.scan(d))
    return redsea_mkiso.build_volume(tree, 0, free_mb * 1024 * 1024 // redsea_mkiso.BLK)[0]


def product_apps(directory, flags, test_root, legacy=False, trace=None):
    """Build only the four first-use apps. Keep the small TLS build separate from Wasmi. `trace`
    (default `test_root`) relays the panel's transcript to the log."""
    trace = test_root if trace is None else trace
    import run_kernel
    libs, search = {}, {}
    for crates, settings in [(['tls'], {'CARGO_PROFILE_RELEASE_OPT_LEVEL': 'z',
                                        'CARGO_TARGET_DIR': os.path.join(ROOT, 'target', 'session-tls')}),
                             (['klib', 'desktop', 'wasirt'], {})]:
        cmd = [run_kernel.cargo(), 'build', '--release', '--target', 'x86_64-unknown-none',
               '--message-format=json', *[a for c in crates for a in ('-p', c)]]
        output = subprocess.check_output(cmd, cwd=ROOT, env=dict(os.environ, **settings), text=True)
        dirs = set()
        for line in output.splitlines():
            m = json.loads(line)
            if m['reason'] == 'compiler-artifact':
                for f in m['filenames']:
                    if f.endswith(('.rlib', '.dll', '.so', '.dylib')):
                        libs[m['target']['name']] = f
                        dirs.add(os.path.normpath(os.path.dirname(f)))
        for crate in crates:
            search[crate] = sorted(dirs)
    for name, opt, deps, cfg in [
        ('Agent', 'z', ['tls'], ([] if legacy else ['session_agent']) + (['session_test_ca'] if test_root else [])),
        ('AgentPanel', '1', ['fontdue', 'tiny_skia', 'tls'], ['session_panel'] + (['session_trace'] if trace else [])),
        ('wasi', '3', ['wasirt'], ['tos_heap']),
        ('build', '1', [], []),
    ]:
        dest = os.path.join(directory, name + '.ELF')
        cmd = [*flags, '-C', 'opt-level=' + opt, '-C', 'strip=symbols']
        for dep in deps:
            cmd += ['--extern', dep + '=' + libs[dep]]
        for d in sorted({d for dep in deps for d in search['tls' if dep == 'tls' else 'klib']}):
            cmd += ['-L', 'dependency=' + d]
        for c in cfg:
            cmd += ['--cfg', c]
        subprocess.run([*cmd, '-o', dest, 'tools/apps/' + name.lower() + '.rs'], cwd=ROOT, check=True)
        if os.path.getsize(dest) > 4 << 20:
            raise SystemExit(f'{name} exceeds the 4 MiB install bound')


def session_overlay(over, cfg=(), *, test_root=False, trace=None):
    """Builds tools/apps/session.rs as `over`/Modern/Session.ELF, a static PIE ELF (D15); each name of
    `cfg` becomes a --cfg (test builds only). `trace` as for product_apps."""
    os.makedirs(os.path.join(over, 'Modern'), exist_ok=True)
    cmd = [RUSTC, '--edition', '2024', '--target', 'x86_64-unknown-none', '-C', 'code-model=small',
           '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
           '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie']
    if 'session_plain' not in cfg:
        product_apps(os.path.join(over, 'Modern'), cmd, test_root, 'session_legacy' in cfg, trace)
        cmd += ['--cfg', 'session_product']
    cmd += ['-C', 'strip=debuginfo',
            '-o', os.path.join(over, 'Modern', 'Session.ELF'), 'tools/apps/session.rs']
    # Any cfg passes: only the callers keep a test cfg (session_test) out of image builds. --session
    # below passes none; test_gui24_session.py passes session_test for its own test image only.
    for c in cfg:
        cmd += ['--cfg', c]
    subprocess.run(cmd, check=True, cwd=ROOT)
    return over


if __name__ == '__main__':
    args, free, session = sys.argv[1:], 16, None
    while args[:1] in (['--free'], ['--session'], ['--live'], ['--look']):
        if args[0] == '--free':
            free, args = int(args[1]), args[2:]
        else:
            session, args = args[0], args[1:]
    if len(args) < 2:
        raise SystemExit(__doc__)
    with tempfile.TemporaryDirectory() as tmp:
        dirs = args[1:] + ([session_overlay(tmp)] if session else [])
        if session in ('--live', '--look'):
            import distribution
            with tempfile.TemporaryDirectory() as staging:
                dest = Path(staging)
                kit = dest / 'kit'
                look = session == '--look'
                apps = dict(distribution.DESKTOP, **({} if look else {'install': 'Install'}))
                distribution.export(kit, apps)
                over = distribution.overlay(kit, apps, dest, look=look)
                shutil.copyfile(over / 'Modern/Session.ELF', Path(tmp) / 'Modern/Live.ELF')
        with open(args[0], 'wb') as o:
            o.write(build_image(dirs, free))
