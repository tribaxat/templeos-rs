"""Architecture and Rust safety ratchet (D37, docs/Architecture.md).

  py -I tools/scripts/arch_check.py              run every check against tools/arch/baseline.json
  py -I tools/scripts/arch_check.py --no-lints   skip the two clippy lines (seconds instead of minutes)
  py -I tools/scripts/arch_check.py --update     rewrite the baseline; refused while any count grows
  py -I tools/scripts/arch_check.py --test       self-test on synthetic trees, no cargo

Checks:
  crates    each workspace crate's dependencies match CRATES; a new edge or package needs this table
            and docs/Architecture.md changed in the same change.
  layers    a kernel file uses `crate::<module>` only of its own layer or a lower one (LAYERS).
  hardware  port and MMIO access only in the modules of HARDWARE.
  lints     per file and lint, the warnings of both clippy lines (`cargo clippy --all-targets` and
            `cargo clippy -p kernel --target x86_64-unknown-uefi`).
Layers, hardware and lints are ratchets: existing violations are listed in the baseline and may only
shrink. When a file is moved or split, the entries of a file that no longer exists may move to new
files of the same check, as long as no total grows.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASELINE = ROOT / 'tools/arch/baseline.json'
GENERATED = {'klib/src/hc.rs', 'kernel/src/exports.rs'}

# Path dependencies (normal, dev or build) and external packages each crate may have. Changing
# a row is an architecture decision: update docs/Architecture.md with it.
CRATES = {
    'klib': ({'sha2'}, set()),
    'desktop': ({'fontdue', 'tiny-skia'}, {'klib'}),
    'holyc': (set(), {'klib'}),
    'hcbindgen': (set(), {'holyc'}),
    'kernel': ({'uefi', 'x86_64'}, {'klib', 'desktop', 'holyc'}),
    'select': ({'uefi'}, {'klib'}),
    'tls': ({'rustls', 'rustls-rustcrypto', 'webpki-roots', 'chacha20poly1305'}, set()),
    'wasirt': ({'wasmi'}, {'klib'}),
}

# Kernel layers: a module may use its own layer and the ones below.
LAYERS = {
    0: 'boot cpu paging apic mp ap_startup acpi acpi_span serial serial_events log',
    1: 'mem timer task dma iommu_probe',
    2: 'pci',
    3: 'kbd ms nvme ahci usb hda snd net rtl8139 console display ramdisk debugkey_trace',
    4: 'journal install update',
    5: 'proc',
    6: 'api hc job ad5 exports',
    7: 'main',
}
LAYER = {m: n for n, ms in LAYERS.items() for m in ms.split()}
# Modules that may touch ports and MMIO: arch, core hardware, buses and device drivers.
HARDWARE = {m for m, n in LAYER.items() if n in (0, 2, 3)} | {'mem', 'timer', 'dma', 'iommu_probe'}
HW_RE = re.compile(r'\bPort(ReadOnly|WriteOnly)?\s*(::|<)|\b(read|write)_volatile\b|\b0x[cC][fF][8cC]\b'
                   r'|"\s*(in|out)\s+(al|ax|eax|dx)\b')


def rel(p, root):
    return Path(p).resolve().relative_to(root.resolve()).as_posix()


def kernel_files(root):
    for p in sorted((root / 'kernel/src').rglob('*.rs')):
        r = rel(p, root)
        if r not in GENERATED:
            yield r, p.read_text(encoding='utf-8', errors='replace')


def top_module(r):
    return r.removeprefix('kernel/src/').split('/')[0].removesuffix('.rs')


def used_modules(text):
    used = set(re.findall(r'\bcrate::([a-z_0-9]+)', text))
    # In `use crate::{a, b::{c, d}, e as f}` the modules are the first name of each top-level item.
    for start in re.finditer(r'\buse\s+crate::\{', text):
        depth, expecting = 0, True
        for tok in re.finditer(r'[A-Za-z_][A-Za-z0-9_]*|[{},]', text[start.end():]):
            t = tok.group(0)
            if t == '{':
                depth += 1
            elif t == '}':
                if depth == 0:
                    break
                depth -= 1
            elif t == ',':
                expecting = expecting or depth == 0
            elif depth == 0 and expecting:
                used.add(t)
                expecting = False
    return used - {'self', 'super', 'crate'}


def check_crates(root):
    errors = []
    cargo = tomllib.loads((root / 'Cargo.toml').read_text(encoding='utf-8'))
    members = cargo['workspace']['members']
    for m in members:
        if m not in CRATES:
            errors.append(f'crates: workspace member {m} is not in CRATES (tools/scripts/arch_check.py)')
            continue
        toml = tomllib.loads((root / m / 'Cargo.toml').read_text(encoding='utf-8'))
        tables = [toml.get(k, {}) for k in ('dependencies', 'dev-dependencies', 'build-dependencies')]
        for t in toml.get('target', {}).values():
            tables += [t.get(k, {}) for k in ('dependencies', 'dev-dependencies', 'build-dependencies')]
        ext, paths = CRATES[m]
        for table in tables:
            for name, spec in table.items():
                if isinstance(spec, dict) and 'path' in spec:
                    if name not in paths:
                        errors.append(f'crates: {m} -> {name} is not an allowed dependency (docs/Architecture.md)')
                elif name not in ext:
                    errors.append(f'crates: {m} uses external package {name}, which CRATES does not list; '
                                  'new dependencies need the user\'s approval (AGENTS.md, decision 2)')
    return errors


def scan_layers(root):
    found, errors = {}, []
    for r, text in kernel_files(root):
        me = top_module(r)
        if me not in LAYER:
            errors.append(f'layers: {r}: module {me} has no layer in LAYERS (docs/Architecture.md)')
            continue
        up = sorted(u for u in used_modules(text) if u in LAYER and LAYER[u] > LAYER[me])
        if up:
            found[r] = up
    return found, errors


def scan_hardware(root):
    found = {}
    for r, text in kernel_files(root):
        if top_module(r) in HARDWARE:
            continue
        n = len(HW_RE.findall(text))
        if n:
            found[r] = n
    return found


def scan_lints(root):
    """{scope: {file: {lint: count}}} from both clippy lines, each diagnostic counted once."""
    env = dict(os.environ)
    lines = {'host': ['cargo', 'clippy', '--all-targets', '--message-format=json'],
             'uefi': ['cargo', 'clippy', '-p', 'kernel', '--target', 'x86_64-unknown-uefi', '--message-format=json']}
    out = {}
    for scope, cmd in lines.items():
        proc = subprocess.run(cmd, cwd=root, env=env, capture_output=True, text=True, encoding='utf-8')
        seen, counts = set(), {}
        for line in proc.stdout.splitlines():
            if not line.startswith('{'):
                continue
            m = json.loads(line)
            if m.get('reason') != 'compiler-message':
                continue
            msg = m['message']
            if msg['level'] == 'error':
                raise SystemExit(f'lints: {scope} line fails to build:\n{msg.get("rendered", msg["message"])}')
            code = (msg.get('code') or {}).get('code')
            span = next((s for s in msg.get('spans', []) if s.get('is_primary')), None)
            if not code or not span:
                continue
            path = Path(span['file_name'])
            path = path if path.is_absolute() else root / path
            try:
                r = rel(path, root)
            except ValueError:
                continue   # a dependency outside the checkout
            key = (r, span['line_start'], span['column_start'], code)
            if r in GENERATED or key in seen:
                continue
            seen.add(key)
            counts.setdefault(r, {}).setdefault(code, 0)
            counts[r][code] += 1
        if proc.returncode != 0:
            raise SystemExit(f'lints: {" ".join(cmd)} exited {proc.returncode}\n{proc.stderr[-2000:]}')
        out[scope] = counts
    return out


def compare_counts(name, base, now, exists):
    """Per-file counts may not rise, except by the counts of baseline files that no longer exist."""
    errors = []
    credit = sum(n for f, n in base.items() if not exists(f))
    excess = []
    for f, n in sorted(now.items()):
        grow = n - base.get(f, 0)
        if grow > 0:
            excess.append((f, grow, n))
    if sum(g for _, g, _ in excess) > credit:
        for f, g, n in excess:
            errors.append(f'{name}: {f}: {n}, baseline {n - g}')
    return errors


def compare_sets(name, base, now, exists):
    """A new (file, item) pair is allowed only to take the place of the same item of a deleted file."""
    errors = []
    credit = {}
    for f, items in base.items():
        if not exists(f):
            for i in items:
                credit[i] = credit.get(i, 0) + 1
    for f, items in sorted(now.items()):
        for i in items:
            if i in base.get(f, []):
                continue
            if credit.get(i, 0) > 0:
                credit[i] -= 1
                continue
            errors.append(f'{name}: {f} uses {i}, a higher layer (L{LAYER.get(top_module(f), "?")} -> L{LAYER[i]})')
    return errors


def compare(base, now, exists):
    errors = compare_sets('layers', base.get('layers', {}), now['layers'], exists)
    errors += compare_counts('hardware', base.get('hardware', {}), now['hardware'], exists)
    for scope, files in now.get('lints', {}).items():
        b = base.get('lints', {}).get(scope, {})
        lints = {code for f in list(files.values()) + list(b.values()) for code in f}
        for code in sorted(lints):
            errors += compare_counts(f'lints {scope} {code}',
                                     {f: c[code] for f, c in b.items() if code in c},
                                     {f: c[code] for f, c in files.items() if code in c}, exists)
    return errors


def scan(root, lints=True):
    layers, errors = scan_layers(root)
    now = {'layers': layers, 'hardware': scan_hardware(root)}
    if lints:
        now['lints'] = scan_lints(root)
    return now, errors + check_crates(root)


def main(args):
    if '--test' in args:
        return test()
    lints = '--no-lints' not in args
    now, errors = scan(ROOT, lints)
    if '--init' in args:
        if BASELINE.exists() or not lints or errors:
            raise SystemExit('--init writes the first baseline only: none may exist, lints must run and the '
                             'crate and layer tables must pass\n' + '\n'.join(errors))
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        BASELINE.write_text(json.dumps(now, indent=1, sort_keys=True) + '\n', encoding='utf-8', newline='\n')
        print(f'arch_check: wrote the first {BASELINE.relative_to(ROOT).as_posix()}')
        return 0
    base = json.loads(BASELINE.read_text(encoding='utf-8')) if BASELINE.exists() else {}
    if not lints:
        base = {k: v for k, v in base.items() if k != 'lints'}
    errors += compare(base, now, lambda f: (ROOT / f).exists())
    if errors:
        print('\n'.join(errors))
        print(f'arch_check: {len(errors)} new violations; fix them or see docs/Architecture.md')
        return 1
    if '--update' in args:
        if not lints:
            raise SystemExit('--update needs the lint scan; drop --no-lints')
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        BASELINE.write_text(json.dumps(now, indent=1, sort_keys=True) + '\n', encoding='utf-8', newline='\n')
        print(f'arch_check: wrote {BASELINE.relative_to(ROOT).as_posix()}')
    print('arch_check: ok')
    return 0


def test():
    def tree(files):
        d = Path(tempfile.mkdtemp())
        members = ', '.join(f'"{m}"' for m in CRATES)
        files = {'Cargo.toml': f'[workspace]\nmembers = [{members}]\n', **files}
        for m, (ext, paths) in CRATES.items():
            deps = ''.join(f'{p} = {{ path = "../{p}" }}\n' for p in sorted(paths))
            deps += ''.join(f'{e} = "1"\n' for e in sorted(ext))
            files.setdefault(f'{m}/Cargo.toml', f'[package]\nname = "{m}"\n\n[dependencies]\n{deps}')
        for name, text in files.items():
            (d / name).parent.mkdir(parents=True, exist_ok=True)
            (d / name).write_text(text, encoding='utf-8')
        return d

    ok = {'kernel/src/task.rs': 'use crate::{mem, cpu::x};\nfn f() { crate::log::w(); }\n',
          'kernel/src/pci.rs': 'fn r() { let p = Port::<u32>::new(0xCF8); }\n',
          'kernel/src/proc.rs': 'use crate::{api, task};\n'}
    d = tree(ok)
    now, errors = scan(d, lints=False)
    assert errors == [], errors
    assert now['layers'] == {'kernel/src/proc.rs': ['api']}, now
    assert now['hardware'] == {}, now
    base = dict(now)
    assert compare(base, now, lambda f: (d / f).exists()) == []

    # A new upward use, hardware outside a driver, an unknown module and a crate edge each fail.
    d = tree({**ok, 'kernel/src/timer.rs': 'use crate::{\n    console,\n    proc::{self, x},\n};\n',
              'kernel/src/job.rs': 'fn f() { unsafe { p.write_volatile(1) } }\n',
              'kernel/src/newmod.rs': '',
              'klib/Cargo.toml': '[package]\nname = "klib"\n\n[dependencies]\ndesktop = { path = "../desktop" }\n'
                                 '\n[target.\'cfg(test)\'.dev-dependencies]\nnewdep = "1"\n'})
    now, errors = scan(d, lints=False)
    errors += compare(base, now, lambda f: (d / f).exists())
    text = '\n'.join(errors)
    for want in ('kernel/src/timer.rs uses console', 'kernel/src/timer.rs uses proc', 'hardware: kernel/src/job.rs',
                 'module newmod has no layer', 'klib -> desktop', 'external package newdep'):
        assert want in text, (want, text)
    assert 'uses x' not in text and 'uses self' not in text, text

    # A moved file carries its entries; growth beyond them fails.
    base = {'layers': {'kernel/src/proc.rs': ['api']}, 'hardware': {'kernel/src/old.rs': 2},
            'lints': {'host': {'klib/src/a.rs': {'L': 3}, 'klib/src/gone.rs': {'L': 2}}}}
    now = {'layers': {'kernel/src/proc/calls.rs': ['api']}, 'hardware': {'kernel/src/job.rs': 2},
           'lints': {'host': {'klib/src/a.rs': {'L': 3}, 'klib/src/b.rs': {'L': 2}}}}
    alive = {'kernel/src/proc/calls.rs', 'kernel/src/job.rs', 'klib/src/a.rs', 'klib/src/b.rs'}
    assert compare(base, now, alive.__contains__) == []
    now['lints']['host']['klib/src/b.rs']['L'] = 3
    now['hardware']['kernel/src/job.rs'] = 3
    errors = compare(base, now, alive.__contains__)
    assert any('lints host L: klib/src/b.rs: 3' in e for e in errors), errors
    assert any('hardware: kernel/src/job.rs: 3, baseline 0' in e for e in errors), errors
    assert compare(base, base, lambda f: True) == []
    print('arch_check: self-test ok')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
