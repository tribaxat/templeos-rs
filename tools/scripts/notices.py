"""The licence notices that travel with every image, package set and host SDK: THIRD-PARTY-LICENSES.txt.

Usage: py -I tools/scripts/notices.py          check the file against the libraries that ship; exit 1 when it is stale
       py -I tools/scripts/notices.py --write   write it again, after a dependency or its version changed

It covers the crates linked into the kernel, the boot selector and the guest applications, the parts of the Rust
library linked with them, and the fonts. Build tools and test-only crates do not ship. A crate that offers
Apache-2.0 as a choice is taken under it, so that text stands once. Any other crate brings its own text. A licence
outside KNOWN stops --write: a person decides whether it may ship (AGENTS.md, decision 2).

The AD17 compiler volume is a separate download with its own licenses/ folder (docs/AD17-SDK.md).
"""
import os
from pathlib import Path
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
FILE = ROOT / 'THIRD-PARTY-LICENSES.txt'
SHIPPED = (('x86_64-unknown-uefi', ('kernel', 'select')), ('x86_64-unknown-none', ('klib', 'desktop', 'tls', 'wasirt')))
KNOWN = {'MIT', 'BSD-2-Clause', 'BSD-3-Clause', 'ISC', 'Zlib', 'MPL-2.0', 'CDLA-Permissive-2.0'}
ROW = re.compile(r'^  ([\w-]+) (\d\S*)  (.+)$', re.M)
RULE = '=' * 78 + '\n'
INTRO = '''Third-party licences

The code of this project is released into the public domain (the Unlicense). The original TempleOS by
Terry A. Davis is public domain too. The images and the SDK also contain the libraries and fonts below.
Each stays under its own licence, printed here.

Taken under the Apache License 2.0 (text 1):

{apache}

Under their own licence (texts from 2 on):

{own}

Source code of the libraries: https://crates.io/crates/NAME/VERSION. The MPL-2.0 library is used unchanged, and
its source is available there.

The Rust core, alloc and compiler_builtins libraries, linked into every program here, are used under the Apache
License 2.0 (text 1). Copyright The Rust Project Developers, https://thanks.rust-lang.org. compiler_builtins
contains parts of LLVM's compiler-rt, copyright 2003-2019 University of Illinois at Urbana-Champaign, under the
Apache License 2.0 with the LLVM exception. The Unicode tables of core are copyright 1991-2024 Unicode, Inc.,
under the Unicode License v3. Both texts follow the libraries' own.

The fonts Sans.TTF and Mono.TTF are cut from DejaVu Sans and DejaVu Sans Mono, and the word in the wallpaper
is outlined from DejaVu Sans Bold. Their licence is the last text.
'''


def options(licence):
    """The licences a crate lets its user choose from. An expression with AND is one single choice."""
    return [licence] if ' AND ' in licence else re.split(r' OR |/', licence)


def external(line):
    """(crate, version, licence) of a `cargo tree` line, or None for a crate of this repository."""
    package, licence = line.removesuffix(' (*)').rsplit('|', 1)
    name, version, *rest = package.replace(' (proc-macro)', '').split(' ', 2)
    if rest and not rest[0].lower().startswith(f'({ROOT}{os.sep}'.lower()):
        raise SystemExit(f'{name} comes from {rest[0]}, not from crates.io: decide how to credit it before it ships')
    return None if rest else (name, version.removeprefix('v'), licence)


def shipped(offline=False):
    """{(crate, version): licence expression} of every external crate linked into what we distribute."""
    import run_kernel
    env = dict(os.environ, **({'CARGO_NET_OFFLINE': 'true'} if offline else {}))
    out = {}
    for target, crates in SHIPPED:
        text = subprocess.run([run_kernel.cargo(), 'tree', '--locked', '--target', target, '-e', 'normal,no-proc-macro',
                               '--prefix', 'none', '-f', '{p}|{l}', *[a for c in crates for a in ('-p', c)]],
                              cwd=ROOT, env=env, check=True, capture_output=True, text=True, encoding='utf-8').stdout
        for line in filter(None, text.splitlines()):
            if found := external(line):
                out[found[:2]] = found[2]
    return out


def problems(text, crates):
    """What differs between the file's rows and the crates that ship."""
    rows = {(name, version): licence for name, version, licence in ROW.findall(text)}
    return ([f'missing: {n} {v} ({crates[n, v]})' for n, v in sorted(crates.keys() - rows.keys())]
            + [f'no longer ships: {n} {v}' for n, v in sorted(rows.keys() - crates.keys())]
            + [f'licence changed: {n} {v}: {rows[n, v]} -> {crates[n, v]}'
               for n, v in sorted(rows.keys() & crates.keys()) if rows[n, v] != crates[n, v]])


def check(offline=False):
    """Stops a build whose notices do not match its libraries."""
    bad = problems(FILE.read_text(encoding='utf-8') if FILE.exists() else '', shipped(offline))
    if bad:
        raise SystemExit(f'{FILE.name} is stale, run py -I tools/scripts/notices.py --write\n' + '\n'.join(bad))


def read(path):
    text = path.read_text(encoding='utf-8-sig').replace('\r\n', '\n')
    return '\n'.join(line.rstrip() for line in text.strip('\n').split('\n')) + '\n'


def compose(crates, sources, rust, fonts):
    """The file's text. `sources` maps a crate to its unpacked folder, `rust` is the toolchain's licence folder."""
    apache, own, texts = [], [], {}
    for (name, version), licence in sorted(crates.items()):
        folder = sources[name, version]
        row = f'  {name} {version}  {licence}'
        nested = [p for p in sorted((folder / 'licenses').rglob('*')) if p.is_file()]   # code a crate took from others
        found = [p for p in sorted(folder.iterdir()) if p.is_file() and p.name.upper().startswith('NOTICE')]
        if 'Apache-2.0' in options(licence):
            apache.append(row)
        elif licence in KNOWN:
            own.append(row)
            mine = [p for p in sorted(folder.iterdir()) if p.is_file() and p.name.upper().startswith(('LICEN', 'COPYING'))]
            if not mine:
                raise SystemExit(f'{name} {version} ({licence}) has no licence file: find its text first')
            found += mine
        else:
            raise SystemExit(f'{name} {version}: {licence} needs a decision before it ships')
        for path in found + nested:
            text = read(path)
            if 'Apache License' not in text[:400]:   # that text stands once, first
                texts.setdefault(text, []).append(f'{name} {version}')
    parts = [('Apache License 2.0', read(rust / 'Apache-2.0.txt'))]
    parts += [(', '.join(dict.fromkeys(names)), text) for text, names in texts.items()]
    parts += [('LLVM exception to the Apache License 2.0, for compiler_builtins', read(rust / 'LLVM-exception.txt')),
              ('Unicode License v3, for core', read(rust / 'Unicode-3.0.txt')),
              ('DejaVu fonts, for Sans.TTF and Mono.TTF', read(fonts))]
    return INTRO.format(apache='\n'.join(apache), own='\n'.join(own)) + ''.join(
        f'\n{RULE}{i}. {title}\n{RULE}\n{text}' for i, (title, text) in enumerate(parts, 1))


def write():
    import json
    import run_kernel
    crates = shipped()
    meta = json.loads(subprocess.run([run_kernel.cargo(), 'metadata', '--locked', '--format-version', '1'], cwd=ROOT,
                                     check=True, capture_output=True, text=True, encoding='utf-8').stdout)
    sources = {(p['name'], p['version']): Path(p['manifest_path']).parent for p in meta['packages']}
    rustc = Path(run_kernel.cargo()).with_name('rustc')
    sysroot = subprocess.run([str(rustc), '--print', 'sysroot'], check=True, capture_output=True, text=True).stdout.strip()
    text = compose(crates, sources, Path(sysroot, 'share/doc/rust/licenses'), ROOT / 'tools/fonts/LICENSE-DejaVu.txt')
    FILE.write_text(text, encoding='utf-8', newline='\n')
    print(f'{FILE.name}: {len(crates)} crates, {len(text.encode())} bytes')


if __name__ == '__main__':
    sys.path.insert(0, str(HERE))   # -I drops the script's directory
    if sys.argv[1:] == ['--write']:
        write()
    elif sys.argv[1:]:
        raise SystemExit(__doc__)
    check()
    print(f'{FILE.name} matches the libraries that ship')
