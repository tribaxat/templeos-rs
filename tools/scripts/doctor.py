"""Checks what a checkout needs before its first build, test or QEMU boot. Installs and changes nothing.

Usage: py -I tools/scripts/doctor.py          one line per item, the fix under each miss; exit 1 if a needed one is missing
       py -I tools/scripts/doctor.py --test   self-test, no toolchain or QEMU needed

"optional" marks what only some gates or conveniences use. Ask before installing a toolchain or system software
(AGENTS.md, "Safety of the working machine").
"""
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TARGETS = ('x86_64-unknown-uefi', 'x86_64-unknown-none')   # the kernel, and guest applications (D15)
PYTHON = (3, 13)   # the oldest the scenario tests accept


def output(*cmd):
    """The first line a command prints, or None when it is missing or fails."""
    try:
        done = subprocess.run(cmd, cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return (done.stdout.strip().split('\n') or [''])[0] if done.returncode == 0 else None


def find(name, folder):
    return shutil.which(name) or shutil.which(str(Path(folder) / name))


def main_checkout():
    listed = output('git', 'worktree', 'list', '--porcelain')
    return Path(listed.removeprefix('worktree ')) if listed else ROOT


def checks():
    """(item, what was found or None, how to fix it, needed) for each requirement."""
    cargo_bin = Path.home() / '.cargo/bin'
    rustc, cargo = find('rustc', cargo_bin), find('cargo', cargo_bin)
    sysroot = output(rustc, '--print', 'sysroot') if rustc else None
    rust = 'install Rust stable from https://rustup.rs'
    yield 'Python', '.'.join(map(str, sys.version_info[:3])) if sys.version_info >= PYTHON else None, \
        f'install Python {PYTHON[0]}.{PYTHON[1]} or later', True
    yield 'py launcher', shutil.which('py'), 'install the Python launcher; hooks and gates call py', True
    yield 'cargo', output(cargo, '-V') if cargo else None, rust, True
    yield 'rustc', output(rustc, '-V') if rustc else None, rust, True
    for tool, component in (('cargo-clippy', 'clippy'), ('rustfmt', 'rustfmt')):
        found = find(tool, cargo_bin)
        yield component, found and output(found, '--version'), f'rustup component add {component}', True
    for target in TARGETS:
        lib = Path(sysroot or '-', 'lib/rustlib', target, 'lib')
        yield f'target {target}', 'installed' if lib.is_dir() else None, f'rustup target add {target}', True

    sys.path.insert(0, str(Path(__file__).parent))   # -I drops the script's directory
    import run_kernel
    qemu = str(Path(run_kernel.QEMU_DIR) / 'qemu-system-x86_64')
    yield 'QEMU', output(qemu, '--version'), 'install QEMU 11.1.0 or put its folder on PATH', True
    yield 'OVMF firmware', run_kernel.CODE if os.path.exists(run_kernel.CODE) else None, \
        'reinstall QEMU with its share folder', True

    main = main_checkout()
    tree = Path(os.environ.get('TOS_TREE') or ROOT / 'extracted/TempleOS')
    shared = main / 'extracted/TempleOS'
    yield 'original tree', str(tree) if (tree / 'Kernel/KMain.HC').is_file() else None, (
        f'set TOS_TREE to {shared.as_posix()}' if (shared / 'Kernel/KMain.HC').is_file() else
        ('' if (ROOT / 'TempleOS_v5-03.ISO').is_file() else 'download TempleOS_v5-03.ISO as README.md says, then ')
        + 'py -I tools/scripts/redsea_extract.py TempleOS_v5-03.ISO extracted/TempleOS'), True
    hooks = output('git', 'config', '--get', 'core.hooksPath')
    yield 'Git hooks', hooks if hooks == '.githooks' else None, \
        'git config --local core.hooksPath .githooks (keep another hook manager, see docs/AI-Setup.md)', True
    reference = ROOT / 'vm/ref-base.img'
    yield 'reference machine', str(reference) if reference.is_file() else None, \
        'only test_kernel_ref.py and tos_ref.py: py -I tools/scripts/gate_overlap.py --prepare', False
    yield 'GitHub CLI', output('gh', '--version'), 'only merge order and pull requests: install gh', False


def report(rows):
    """The lines to print, and whether every needed item was found."""
    text, ok = [], True
    for item, found, fix, needed in rows:
        text.append(f'{"ok      " if found else "MISSING " if needed else "optional"} {item}: {found or "not found"}')
        if not found:
            text.append(f'         fix: {fix}')
            ok = ok and not needed
    return text, ok


def test():
    text, ok = report([('a', '1.0', 'x', True), ('b', None, 'get b', False)])
    assert ok and text == ['ok       a: 1.0', 'optional b: not found', '         fix: get b'], text
    text, ok = report([('a', '', 'get a', True)])
    assert not ok and text == ['MISSING  a: not found', '         fix: get a'], text
    assert output(sys.executable, '-I', '-c', 'print(1); print(2)') == '1'
    assert output(sys.executable, '-I', '-c', 'raise SystemExit(3)') is None and output('no-such-tool-here') is None
    rows = list(checks())   # must report on any machine, also one without the tools
    assert {f'target {t}' for t in TARGETS} < {r[0] for r in rows} and all(r[2] for r in rows), rows
    print('doctor: self-test ok')
    return 0


def main(args):
    if args == ['--test']:
        return test()
    if args:
        raise SystemExit(__doc__)
    text, ok = report(checks())
    print('\n'.join(text))
    print('ready' if ok else 'not ready: fix the MISSING items')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
