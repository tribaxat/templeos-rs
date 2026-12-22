"""Build a guest application with the exported host SDK and matching rustc.

From the kit directory, run python -I build.py sdk/Hello.rs Hello.ELF
or python -I build.py sdk/Hello.rs Hello.XFILE --version 1.
Copy sdk/Hello.rs and sdk/tos.rs together to start a project outside the kit.
The references in sdk/SDK.TXT describe the separate guest compiler workflow.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

TARGET = 'x86_64-unknown-none'
FLAGS = ['--edition', '2024', '--target', TARGET, '-C', 'code-model=small',
         '-C', 'relocation-model=pie', '-C', 'panic=abort', '-C', 'link-arg=--entry=_start',
         '-C', 'link-arg=--no-dynamic-linker', '-C', 'link-arg=-pie', '-C', 'strip=symbols']


def build(root, source, output, *, packages=None, cfg=None):
    config = json.loads((root / 'sdk.json').read_text())
    if subprocess.check_output(['rustc', '-vV'], text=True) != config['rustc']:
        raise SystemExit('rustc differs from the SDK compiler. Re-export the SDK.')
    runtime = source.resolve() == (root / 'apps/wasi.rs').resolve()
    cmd = ['rustc', *FLAGS, '-C', 'opt-level=' + ('3' if runtime else 'z')]
    # Panic locations in packaged apps must not embed a random SDK staging directory.
    cmd += ['--remap-path-prefix', f'{root.resolve()}=/sdk']
    for name, path in config['extern'].items():
        cmd += ['--extern', f'{name}={root / "lib" / path}']
    cmd += ['-L', f'dependency={root / "lib"}']
    if runtime:
        cmd += ['--cfg', 'tos_heap']
    if cfg:
        cmd += ['--cfg', cfg]
    env = os.environ.copy()
    if packages:
        cmd += ['--cfg', 'distribution']
        env['TOS_PACKAGES'] = str(packages.resolve())
    subprocess.run([*cmd, source, '-o', output], check=True, env=env)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--version', type=int, help='make a binary .XFILE named for the output stem')
    parser.add_argument('--memory', type=int, default=16, help='package memory grant in MiB')
    parser.add_argument('--runtime', type=int, help='package SOURCE, a WASI module, for this version of wasi or later')
    args = parser.parse_args()
    root = Path(__file__).resolve().parent
    if args.runtime is not None:
        if args.output.suffix != '.XFILE' or args.version is None:
            parser.error('a module needs Name.XFILE --version N')
        sys.path.insert(0, str(root))
        import xfile
        args.output.write_bytes(xfile.binary(args.output.stem, args.version, args.source.read_bytes(),
                                             args.memory, runtime=args.runtime))
    elif args.output.suffix == '.XFILE' and args.version is not None:
        sys.path.insert(0, str(root))
        import xfile
        with tempfile.TemporaryDirectory() as tmp:
            elf = Path(tmp) / 'App.ELF'
            build(root, args.source, elf)
            data = xfile.binary(args.output.stem, args.version, elf.read_bytes(), args.memory)
            args.output.write_bytes(data)
    elif args.output.suffix == '.ELF' and args.version is None and args.memory == 16:
        build(root, args.source, args.output)
    else:
        parser.error('choose App.ELF or Name.XFILE --version N [--memory MiB]')
