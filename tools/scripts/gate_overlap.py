"""Tells whether a long gate run (test_kernel.py, the suite) will be, or has become, stale.

Usage: py -I tools/scripts/gate_overlap.py            before starting a long gate
       py -I tools/scripts/gate_overlap.py --gated SHA after rebasing a branch whose gates ran at SHA
       py -I tools/scripts/gate_overlap.py --gates     the gates this branch's changed files need
       py -I tools/scripts/gate_overlap.py --prepare [FILE]   make or copy the inputs those gates (or FILE's
                                                              commands) need but do not build
       py -I tools/scripts/gate_overlap.py --focus [path ...]   development checks, never PR evidence alone
       py -I tools/scripts/gate_overlap.py --sdk [--manifest] [image]   AD17 preflight before the first boot
       py -I tools/scripts/gate_overlap.py --plan [path ...] [-- path ...]...   shared inputs before dispatch
       py -I tools/scripts/gate_overlap.py --test      self-check, no git or network

With --sdk it checks, without a VM, that tools/sdk/Manifest.TXT describes this checkout's copied SDK files
and compiler pins, and that the volume (target/sdk/sdk.img or another image under this checkout's target/) holds exactly
that manifest's files. A missing or stale volume is rebuilt from the compiler cached for the pins (shared by all
worktrees under target/sdk-cache/ of the main checkout, or TOS_SDK_CACHE; the first use of a generation runs
tools/sdk/stage.sh in WSL) and replaces the old one in one step, never while a boot holds it open. With
--manifest it also rewrites tools/sdk/Manifest.TXT for changed files of tools/sdk/. It exits 1 when the pins
differ from this checkout's, which needs a compiler rebuild by hand. It names cached consumer disks older than the volume,
which a resumed stage or --reuse must not boot. --focus and --gates print it first whenever a listed test
boots the volume.

With --plan it prints as JSON the gated inputs of the planned paths, with the generated artifact they feed
(the SDK manifest, the generated bindings). A path that ends in "/" reserves a directory. Without a path it
uses this branch's edits. Each group after "--" is another owner's reservation or edits; a shared input is
listed under "conflicts" with that group's number, and the exit status is 1.

Before a gate it fetches origin/main and lists every open pull request that shares files with this
branch (needs gh). A request that shares gated files must merge first, or be held until this branch
merges: that fixes the merge order before the run instead of after it. It exits 1 when the branch is
behind origin/main or such a request exists.

With --gated it lists what changed between the gated commit and HEAD. When only ungated files changed
the finished run stands; otherwise the short check applies and it exits 1.

Ungated files are the ones no kernel gate reads: docs/, *.md, .github/, .githooks/, .claude/, .codex/ and
tools/prototypes/. The hook files and their settings still select their own tests, which need no VM.

With --gates it prints the commands to run before the pull request; check_docs.py is always the last. Every boot of test_kernel.py compiles
Adam with the holyc crate, so a change to any crate or to patches/ needs all three kernel gates; only the
host tests are left out when holyc, klib and hcbindgen are untouched. Nothing boots for a change to ungated
files, to a crate's tests/ directory, to a script the kernel gates do not import, or to a test script alone; a
changed test script is listed with its importers unless only an audited driver entry point changed.
A change to what a QEMU test builds or boots lists that test: a tools/apps/*.rs or
tools/fixtures/<dir>/ that a test script names lists that script and its importers, and RUNS below adds the
rest; AD17's guest build lists test_ad17_wasi.py, test_ad17_local.py and test_ad18_packages.py.
"""
import ast
import functools
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # mksdk; -I drops the script directory
UNGATED = ('docs/', '.github/', '.githooks/', '.claude/', '.codex/', 'tools/prototypes/')
# The tests of the agent setup, in seconds and without a VM.
SETUP = {('.claude/hooks/', '.claude/settings.json'): 'py -I .claude/hooks/test_guard.py',
         ('.claude/hooks/', '.claude/settings.json', '.codex/', '.githooks/'): 'py -I .codex/hooks/test_guard.py',
         ('tools/scripts/agent_eval.py',): 'py -I tools/scripts/agent_eval.py test',
         ('tools/scripts/doctor.py',): 'py -I tools/scripts/doctor.py --test'}
SHORT = 'kernel build, both clippy lines, one test_kernel_diff.py boot'


NOTICES = 'THIRD-PARTY-LICENSES.txt'   # shipped with every image, read by no kernel gate


def gated(path):
    return not (path.startswith(UNGATED) or path.endswith('.md') or path == NOTICES)


HOST = ('holyc/', 'klib/', 'desktop/', 'hcbindgen/', 'Cargo.')   # what `cargo test` and the host clippy line cover
# What tools/scripts/arch_check.py reads (D37): every workspace crate, the lint configuration, the baseline.
ARCH = HOST + ('kernel/', 'select/', 'tls/', 'wasirt/', 'clippy.toml', 'tools/arch/', 'tools/scripts/arch_check.py')
# What ends up in the booted kernel or its RAM disk, and what the three kernel gates import or run.
BOOTED = HOST + ('kernel/', 'patches/') + tuple('tools/scripts/' + s for s in (
    'run_kernel.py', 'verification.py', 'guest_events.py', 'tos_ref.py', 'mkimage.py', 'redsea_', 'gen.sh', 'probes/', 'test_jobs.HC',
    'test_kernel.py', 'test_kernel_ref.py', 'test_kernel_diff.py'))
# What AD17's guest build runs (docs/AD17-Build.md): a change to any of it runs both of its QEMU tests.
AD17 = ('wasirt/', 'tools/apps/build.rs', 'tools/apps/relay.rs', 'tools/apps/wasi.rs', 'tools/sdk/',
        'tools/fixtures/ad17/')
AD17_TESTS = ['tools/scripts/test_ad17_wasi.py', 'tools/scripts/test_ad17_local.py',
              'tools/scripts/test_ad18_packages.py']
# Paths and the QEMU tests that build or boot them, beyond a script's own test, the tests that
# import it (`importers`) and the tests that name an app or fixture (`users`): test_ad15_ui.py's
# local phase runs `build`, whose relay no test names.
RUNS = {AD17: AD17_TESTS, ('tools/apps/relay.rs',): ['tools/scripts/test_ad15_ui.py'],
        ('tools/scripts/mkrelease.py',): ['tools/scripts/test_release.py'],
        # The preview's boots alone cover the HPET wrap, a halt over the desktop, the menu without Install
        # and a release build that drives USB behind an IOMMU (#808).
        ('tools/scripts/mkrelease.py', 'tools/scripts/mkimage.py', 'tools/scripts/distribution.py',
         'kernel/src/boot.rs', 'kernel/src/cpu.rs', 'kernel/src/display.rs', 'kernel/src/serial.rs',
         'kernel/src/timer.rs', 'klib/src/hpet.rs', 'desktop/src/display.rs', 'kernel/build.rs',
         'kernel/src/usb.rs', 'kernel/src/iommu_probe.rs', 'kernel/src/iommu_probe/', 'kernel/src/acpi.rs',
         'kernel/src/proc/input.rs',
         'tools/drivers/input.rs', 'klib/src/usb/', 'klib/src/amdvi.rs',
         'select/'): ['tools/scripts/test_preview.py'],
        # The driver process of the start-up sound; the AD22 fixture shares its registers.
        ('tools/drivers/sound.rs', 'tools/drivers/hda.rs', 'docs/art/Ascension.wav', 'kernel/src/proc/sound.rs'):
            ['tools/scripts/test_startup_sound.py'],
        ('tools/drivers/hda.rs',): ['tools/scripts/test_ad22_driver.py'],
        ('kernel/src/usb.rs', 'kernel/src/iommu_probe.rs', 'kernel/src/iommu_probe/', 'klib/src/usb/',
         'klib/src/amdvi.rs'): ['tools/scripts/test_usb_iommu.py', 'tools/scripts/test_usb.py',
                                'tools/scripts/test_storage_iommu.py'],
        # The USB input process, and the upcall it shares with the NVMe driver process.
        ('tools/drivers/input.rs', 'klib/src/hidchan.rs', 'klib/src/hid.rs', 'kernel/src/proc/input.rs',
         'kernel/src/proc/service.rs'):
            ['tools/scripts/test_usb_iommu.py', 'tools/scripts/test_gui41_usb.py', 'tools/scripts/test_gui37_input.py'],
        ('tools/drivers/nvme.rs', 'kernel/src/proc/storage.rs', 'kernel/src/proc/service.rs'):
            ['tools/scripts/test_storage_iommu.py'],
        # Host rustc --test builds of apps that include sys.rs by #[path], not all with klib's app (#716).
        ('klib/src/sys.rs',): ['tools/scripts/test_gui27_tasks.py', 'tools/scripts/test_gui36_log.py',
                               'tools/scripts/test_gui31_files.py'],
        ('tools/scripts/guest_sdk.py', 'tools/scripts/app_export.py', 'tools/scripts/xfile.py',
         'tools/scripts/notices.py', 'tools/apps/', 'tools/fonts/', 'tools/sdk/'):
            ['tools/scripts/test_distribution.py']}
IMPORT = re.compile(r'^\s*(?:import|from) (test_\w+)', re.M)
USES = re.compile(r'(?:tools/(?=apps/)|\b(?=fixtures/))(apps/\w+\.rs|fixtures/\w+)\b')


def flat(text):
    """`text` with os.path.join(ROOT, 'tools', 'apps', 'x.rs') naming tools/apps/x.rs too."""
    return re.sub(r"""['"],\s*['"]""", '/', text)


@functools.cache
def scripts():
    """Each test script of tools/scripts: the tests it imports, and the tools/apps/*.rs and
    tools/fixtures/<dir>/ it names (in a path, a comment or its docstring)."""
    d = os.path.join(ROOT, 'tools', 'scripts')
    out = {}
    for name in sorted(os.listdir(d)):
        if name.startswith('test_') and name.endswith('.py'):
            with open(os.path.join(d, name), encoding='utf-8') as f:
                text = f.read()
            named = {f'tools/{m}' if m.endswith('.rs') else f'tools/{m}/' for m in USES.findall(flat(text))}
            out[f'tools/scripts/{name}'] = (set(IMPORT.findall(text)), named)
    return out


def importers(test, seen=None):
    """Every test script in tools/scripts that imports `test` (a path), directly or through another."""
    seen = set() if seen is None else seen
    for path, (imports, _) in scripts().items():
        if path not in seen and os.path.basename(test)[:-3] in imports:
            seen.add(path)
            importers(path, seen)
    return sorted(seen - {test})


@functools.cache
def fixture_sources(test, key):
    """The sources in a test's literal image list and those it names as fixtures/<dir>/x.rs, with or without
    tools/. Empty, which widens the selection, for the bare directory without a list of its files and for any
    unfamiliar layout."""
    try:
        text = Path(ROOT, test).read_text(encoding='utf-8')
        tables = [n.value for n in ast.parse(text).body if isinstance(n, ast.Assign) and len(n.targets) == 1
                  and isinstance(n.targets[0], ast.Name) and n.targets[0].id in ('IMAGES', 'BUILDS')]
        named = {f'tools/{n}' for n in re.findall(
            r'\b' + re.escape(key[len('tools/'):-1]) + r'\b(?:/\w+\.rs\b)?', flat(text))}
        listed = set()
        if tables:
            table, = tables
            rows = ast.literal_eval(table)
            if not all(isinstance(src, str) and src.endswith('.rs') for _, src in rows):
                return set()
            # A row is a path from the root, from tools/fixtures/ (ad6/peer.rs) or from the directory itself.
            listed = {src if src.startswith('tools/') else f'tools/fixtures/{src}' if '/' in src else key + src
                      for _, src in rows}
        if key[:-1] in named and not any(s.startswith(key) for s in listed):
            return set()
        return listed | named - {key[:-1]}
    except (SyntaxError, OSError, ValueError, TypeError):
        return set()


MODULE = re.compile(r'(desktop|klib|kernel)/src/([a-z_0-9]+)(?:/[a-z_0-9/]+)?\.rs$')
PLAN_ID = re.compile(r'\b(AD|GUI)(\d+)\b')


def header_ids(path):
    """The plan IDs (AD11, GUI56) in the leading //! comment of a source file. Blank lines, plain // comments
    and #![...] attributes before it are skipped; a file that cannot be read gives none."""
    try:
        lines = Path(ROOT, path).read_text(encoding='utf-8', errors='replace').splitlines()
    except OSError:
        return set()
    head = []
    for line in lines:
        s = line.strip()
        if s.startswith('//!'):
            head.append(s)
        elif head or not (s == '' or s.startswith('//') or s.startswith('#![')):
            break
    return {f'{a.lower()}{n}' for a, n in PLAN_ID.findall('\n'.join(head))}


@functools.cache
def path_includes():
    """{repository path: the apps and fixtures that include it by #[path]}."""
    out = {}
    for base in ('tools/apps', 'tools/fixtures', 'tools/sdk'):
        for src in Path(ROOT, base).rglob('*.rs'):
            for target in re.findall(r'#\[path *= *"([^"]+)"', src.read_text(encoding='utf-8', errors='replace')):
                try:
                    rel = (src.parent / target).resolve().relative_to(Path(ROOT).resolve()).as_posix()
                except ValueError:
                    continue
                out.setdefault(rel, set()).add(src.relative_to(ROOT).as_posix())
    return out


@functools.cache
def test_texts():
    d = Path(ROOT, 'tools/scripts')
    return {f'tools/scripts/{p.name}': p.read_text(encoding='utf-8', errors='replace') for p in d.glob('test_*.py')}


def module_parts(path):
    """(crate, module, the module's root files) of a desktop, klib or kernel source path, or None. Test files
    (tests.rs, *_tests.rs) are not modules a scenario exercises."""
    m = MODULE.match(path)
    if not m or Path(path).name == 'tests.rs' or Path(path).name.endswith('_tests.rs'):
        return None
    crate, module = m.groups()
    return crate, module, (f'{crate}/src/{module}.rs', f'{crate}/src/{module}/mod.rs')


def id_route(path):
    """Tests named after a plan ID in the //! header of the file or of its module root (test_gui56_* for GUI56)."""
    crate, module, roots = module_parts(path)
    ids = header_ids(path).union(*(header_ids(r) for r in roots))
    return {t for t in test_texts() if any(Path(t).name.startswith(f'test_{i}_') for i in ids)}


def name_route(path):
    """Tests that name the module: desktop::win, klib/src/sys, kernel/src/proc."""
    crate, module, _ = module_parts(path)
    names = re.compile(rf'\b{crate}(?:::|/src/){module}\b')
    return {t for t, text in test_texts().items() if names.search(text)}


def include_route(path, direct=False):
    """The tests of the apps and fixtures that include the file, or its module root, by #[path]; a root's
    submodule files are compiled with it."""
    _, _, roots = module_parts(path)
    found = set()
    for target in {path, *roots}:
        for src in path_includes().get(target, ()):
            found.update(users(src, direct))
    return found


def module_users(path, direct=False):
    """GT6: the scenario tests that exercise a changed desktop, klib or kernel module, derived from source by the
    three routes above. Selection only grows; the cost is longer gates for widely used modules. --focus does not
    use it, so focused checks stay host-only."""
    if module_parts(path) is None:
        return []
    return sorted(id_route(path) | name_route(path) | include_route(path, direct))


def users(path, direct=False):
    """The tests that name the app or fixture directory `path` belongs to, and their importers."""
    key = '/'.join(path.split('/')[:3]) + '/' if path.startswith('tools/fixtures/') else path
    found = [t for t, (_, named) in scripts().items() if key in named]
    # These directories have independently built Rust entry points. Narrow only when every
    # direct consumer names its sources. Keep the whole directory for shared and unknown files.
    if path.endswith('.rs') and key in ('tools/fixtures/ad6/', 'tools/fixtures/ad12/'):
        tables = {t: fixture_sources(t, key) for t in found}
        exact = [t for t, sources in tables.items() if path in sources]
        if exact and all(any(s.startswith(key) for s in sources) for sources in tables.values()):
            found = exact
    if direct:
        return found
    return [x for t in found for x in [t] + importers(t)]


def shared_code(text):
    """Compare import-time code and helpers, excluding just a plain main() body and module docs."""
    tree = ast.parse(text)
    if ast.get_docstring(tree) is not None:
        tree.body.pop(0)
    for node in tree.body:
        if isinstance(node, ast.FunctionDef) and node.name == 'main' and not node.decorator_list:
            node.body = []
    return ast.dump(tree)


def entry_only(test, base):
    """Only audited driver modules whose importers use helpers and never call main()."""
    helpers = {
        'tools/scripts/test_ad11_windows.py': {'test_gui26_procs', 'test_gui41_usb', 'test_install'},
        'tools/scripts/test_ad12_shell.py': {'test_ad12_editor', 'test_ad24_guest', 'test_gui32_open'},
    }
    if not base or test not in helpers:
        return False
    try:
        for path, (imports, _) in scripts().items():
            if Path(test).stem not in imports:
                continue
            if Path(path).stem not in helpers[test]:
                return False
            tree = ast.parse(Path(ROOT, path).read_text(encoding='utf-8'))
            if any(isinstance(n, ast.Attribute) and n.attr == 'main' or
                   isinstance(n, ast.alias) and n.name in ('main', '*') for n in ast.walk(tree)):
                return False
        old = sh('git', 'show', f'{base}:{test}')
        return shared_code(old) == shared_code(Path(ROOT, test).read_text(encoding='utf-8'))
    except (OSError, SyntaxError, subprocess.CalledProcessError):
        return False


def gates(paths, base=None, focus=False):
    """The commands whose result the changed `paths` can alter, in the order to run them."""
    setup = [test for prefixes, test in SETUP.items() if any(p.startswith(prefixes) for p in paths)]
    # The licence notices follow the libraries that ship.
    legal = ['py -I tools/scripts/notices.py'] if any(
        p in (NOTICES, 'Cargo.lock', 'tools/scripts/notices.py') or p.endswith('Cargo.toml') for p in paths) else []
    paths = [p for p in paths if gated(p)]
    # A changed script is checked by its own test: itself, or test_<name>.py beside it when that exists.
    tests = []
    for p in paths:
        stem = os.path.basename(p).rsplit('.', 1)[0]
        test = p if stem.startswith('test_') and p.endswith('.py') else f'tools/scripts/test_{stem.removeprefix("test_")}.py'
        if p.startswith('tools/scripts/') and (test == p or os.path.exists(os.path.join(ROOT, test))):
            tests.append(test)
            if not focus and (p != test or not entry_only(test, base)):
                tests += importers(test)
        tests += [t for prefixes, ts in RUNS.items() if p.startswith(prefixes) for t in ts] + users(p, focus)
        if not focus:
            tests += module_users(p)
    # A crate's tests/ directory is host-only, except the programs test_kernel_diff.py boots; a path this
    # table does not know is taken to boot.
    boots = any((p.startswith(BOOTED) or not p.startswith('tools/'))
                and ('/tests/' not in p or p.startswith('holyc/tests/diff/')) for p in paths)
    # A test script's imports and fixture paths feed the selection, so --gates checks it again.
    selector = setup + [f'py -I tools/scripts/{s}.py --test' for s in ('gate_overlap', 'gate_run')
                if f'tools/scripts/{s}.py' in paths or s == 'gate_overlap' and not focus
                and any(re.fullmatch(r'tools/scripts/test_\w+\.py', p) for p in paths)]
    # D37: the architecture and lint ratchet covers the workspace crates and their configuration.
    arch = []
    if 'tools/scripts/arch_check.py' in paths:
        arch.append('py -I tools/scripts/arch_check.py --test')
    if any(p.startswith(ARCH) for p in paths):
        arch.append('py -I tools/scripts/arch_check.py')
    arch += legal
    if focus:
        out = [f'cargo test -p {crate}' for crate in ('holyc', 'klib', 'desktop', 'hcbindgen', 'tls', 'wasirt')
               if any(p.startswith(crate + '/') for p in paths)]
        if 'tools/scripts/test_kernel.py' in tests:
            tests.remove('tools/scripts/test_kernel.py')
            out.append('py -I tools/scripts/test_kernel.py --smoke')
        elif boots and (any(p.startswith(('kernel/', 'patches/')) for p in paths) or not out and not tests):
            out.append('py -I tools/scripts/test_kernel.py --smoke')
        return list(dict.fromkeys(selector + arch + out + [f'py -I {p}' for p in tests]))
    out = selector + (['cargo fmt'] if any(p.endswith('.rs') for p in paths) else [])
    # wasirt is a default member too, and its tests/relay.rs includes build's relay (not booted).
    if any(p.startswith(HOST + ('wasirt/', 'tools/apps/relay.rs')) for p in paths):
        out += ['cargo clippy --all-targets', 'cargo test']
    out += arch   # seconds once clippy has run; before the long boots
    if boots:
        out += ['cargo clippy -p kernel --target x86_64-unknown-uefi'] + [
            f'py -I tools/scripts/{g}.py' for g in ('test_kernel', 'test_kernel_ref', 'test_kernel_diff')]
    return list(dict.fromkeys(out + [f'py -I {p}' for p in tests]))


SDK_MANIFEST = 'tools/sdk/Manifest.TXT'
SDK_IMAGE = 'target/sdk/sdk.img'
SDK_CHECK = 'py -I tools/scripts/gate_overlap.py --sdk'
# The repository inputs of the AD17 volume (tools/sdk/stage.sh): the files it copies verbatim and
# the compiler pins it hashes. The pins are ungated, yet they change the generation every consumer boots.
SDK_PINS = ('tools/prototypes/ad17/patches/rust/', 'tools/prototypes/ad17/bootstrap.toml')
SDK_THIRD_PARTY = '0001-wasm-run-compiler-and-codegen-on-calling-thread.patch'
# Disks that --from, a stage argument or --reuse boot again instead of rebuilding.
SDK_CACHES = ('target/ad17wasi', 'target/ad20', 'target/ad20release')
# One generated artifact per row: two owners that change its inputs change the same output.
SHARED = {('tools/sdk/',) + SDK_PINS: (SDK_MANIFEST,),
          ('hcbindgen/', 'kernel/exports.txt'): ('klib/src/hc.rs', 'kernel/src/exports.rs')}


# The files stage.sh copies from tools/sdk/; everything else on the volume comes from the compiler build.
SDK_FILES = ('tos.rs', 'doc/Calls.TXT', 'doc/Hello.rs', 'doc/SDK.TXT')


def sdk_sources(root, files=True):
    """The pinned manifest must describe this checkout's copied files (unless `files` is false) and
    compiler pins."""
    rows = Path(root, SDK_MANIFEST).read_text(encoding='ascii').splitlines()

    def stale(name, fix):
        raise SystemExit(f'AD17 SDK mismatch: {name} differs from {SDK_MANIFEST}. {fix}')

    def digest(path):
        return hashlib.sha256(Path(root, path).read_bytes()).hexdigest()

    for name in SDK_FILES if files else ():
        size = Path(root, 'tools/sdk', name).stat().st_size
        if [row for row in rows if row.endswith(' ' + name)] != [f'{digest("tools/sdk/" + name)} {size} {name}']:
            stale(name, f'Run {SDK_CHECK} --manifest to rebuild the volume and rewrite the manifest, then commit it.')
    # stage.sh lists this checkout's patches after the last third-party one, in name order.
    patches = sorted(p.name for p in Path(root, SDK_PINS[0]).glob('*.patch'))
    pinned = [row for row in rows if row.startswith('# rust-patch ')]
    last = [i for i, row in enumerate(pinned) if row.endswith(' ' + SDK_THIRD_PARTY)]
    rebuild = 'The compiler must be rebuilt by hand (docs/AD17-SDK.md), then the volume restaged.'
    if len(last) != 1 or pinned[last[0] + 1:] != [f'# rust-patch {digest(SDK_PINS[0] + p)} {p}' for p in patches]:
        stale(SDK_PINS[0], rebuild)
    if f'# bootstrap.toml {digest(SDK_PINS[1])}' not in rows:
        stale(SDK_PINS[1], rebuild)


def sdk_pins(root):
    """The pins file of the pinned manifest: its comment lines, as stage.sh wrote them."""
    rows = Path(root, SDK_MANIFEST).read_text(encoding='ascii').splitlines()
    return ''.join(row[2:] + '\n' for row in rows if row.startswith('# ')).encode('ascii')


def sdk_cache():
    """Where the compiler part of each stage is kept, shared by every worktree of this repository."""
    if os.environ.get('TOS_SDK_CACHE'):
        return Path(os.environ['TOS_SDK_CACHE'])
    common = sh('git', '-C', ROOT, 'rev-parse', '--path-format=absolute', '--git-common-dir')
    return Path(common).parent / 'target' / 'sdk-cache'


def sdk_compiler(pins):
    """The stage without this checkout's SDK_FILES, for `pins`. The first request for a generation runs
    stage.sh in WSL and keeps its result; a published generation is never changed, so a worktree that
    restages another one cannot alter it."""
    done = sdk_cache() / hashlib.sha256(pins).hexdigest()[:16]
    if done.is_dir():
        return done
    stage, got = Path(ROOT, 'target/sdk/stage'), Path(ROOT, 'target/sdk/pins.txt')
    if not re.match(r'[A-Za-z]:[\\/]', ROOT):
        raise SystemExit(f'{ROOT} is not on a drive letter, so WSL cannot run stage.sh from it.')
    script = '/mnt/' + ROOT[0].lower() + ROOT[2:].replace('\\', '/') + '/tools/sdk/stage.sh'
    print(f'AD17: no cached compiler for these pins; staging it in WSL ({script})')
    if subprocess.run(['wsl', '-d', 'templeos-build', '-u', 'root', '--', 'sh', script]).returncode:
        raise SystemExit('stage.sh failed: build the compiler first (docs/AD17-SDK.md, setup.sh and build.sh).')
    # /work is one build for every worktree; it may hold another generation than this checkout pins.
    if got.read_bytes().replace(b'\r', b'') != pins:
        raise SystemExit(f'The WSL compiler in /work is not the generation of {SDK_MANIFEST} '
                         f'(compare {got} with its comment lines). Rebuild it by hand (docs/AD17-SDK.md).')
    tmp = done.with_name(f'{done.name}.{os.getpid()}.tmp')
    shutil.rmtree(tmp, ignore_errors=True)   # left by a killed run with the same pid
    try:
        shutil.copytree(stage, tmp / 'stage', ignore=lambda d, names: {'tos.rs', 'doc'} if Path(d) == stage else ())
        tmp.rename(done)
    except OSError:
        if not done.is_dir():
            raise
        # another checkout published the same generation first
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return done


def build_sdk(image, pins, expect):
    """Rebuild `image` from the cached compiler and this checkout's SDK_FILES, and return its manifest.
    The new image replaces the old one only if its manifest is `expect` (any when None), and only in
    one step: a running boot that holds the old image open keeps it."""
    import mksdk
    stage = Path(image).with_name(f'stage.{os.getpid()}.tmp')
    tmp = f'{image}.{os.getpid()}.tmp'
    compiler = sdk_compiler(pins) / 'stage'
    shutil.rmtree(stage, ignore_errors=True)   # left by a killed run with the same pid
    try:
        shutil.copytree(compiler, stage, copy_function=link_or_copy)
        for name in SDK_FILES:
            Path(stage, name).parent.mkdir(exist_ok=True)
            shutil.copyfile(Path(ROOT, 'tools/sdk', name), Path(stage, name))
        mksdk.build(str(stage), tmp, pins)
        text = Path(tmp + '.manifest').read_bytes()
        if expect is not None and text != expect:
            raise SystemExit(f'The rebuilt volume is not the generation of {SDK_MANIFEST}; kept {image}.')
        try:
            os.replace(tmp, image)
        except PermissionError:
            raise SystemExit(f'{image} is in use, probably by a running boot; kept it. Rerun after the boot ends.')
        try:   # the copy of the manifest beside the image is informational; the preflight reads the image
            os.replace(tmp + '.manifest', image + '.manifest')
        except OSError as error:
            raise SystemExit(f'Replaced {image}, but not {image}.manifest ({error}); that copy is stale, delete it.')
        return text
    finally:
        shutil.rmtree(stage, ignore_errors=True)
        for leftover in (tmp, tmp + '.manifest'):
            if os.path.exists(leftover):
                os.remove(leftover)


def link_or_copy(src, dst):
    """Hard links keep a rebuild from copying 233 MiB; nothing writes to a stage file in place."""
    try:
        os.link(src, dst)
    except OSError:
        shutil.copy2(src, dst)


def stale_caches(root, image):
    """Cached consumer disks older than the volume: they were built from another generation."""
    built = os.path.getmtime(image)
    return sorted(p.relative_to(root).as_posix() for d in SDK_CACHES for p in Path(root, d).glob('*.img')
                  if p.stat().st_mtime < built)


def sdk_matches(image):
    """mksdk.py rereads every file of the image, so a volume from an older stage fails here."""
    return os.path.isfile(image) and not subprocess.run(
        [sys.executable, '-I', os.path.join(ROOT, 'tools/scripts/mksdk.py'),
         'check', image, '--expect', os.path.join(ROOT, SDK_MANIFEST)]).returncode


def check_sdk(image, manifest=False):
    """Rebuild a missing or stale volume; with `manifest`, also rewrite the pinned manifest for this
    checkout's SDK_FILES. The pins themselves are never rewritten."""
    sdk_sources(ROOT, files=not manifest)
    if not Path(image).resolve().is_relative_to(Path(ROOT, 'target').resolve()):
        raise SystemExit('Copy the AD17 image under target/ in this checkout before checking it.')
    if manifest or not sdk_matches(image):
        print(f'AD17: rebuilding {image}')
        Path(image).parent.mkdir(parents=True, exist_ok=True)
        pinned = Path(ROOT, SDK_MANIFEST)
        text = build_sdk(str(image), sdk_pins(ROOT), None if manifest else pinned.read_bytes())
        if manifest and text != pinned.read_bytes():
            pinned.write_bytes(text)
            print(f'rewrote {SDK_MANIFEST}: commit it with the change to tools/sdk/')
        if not sdk_matches(image):
            raise SystemExit(f'AD17 volume {image} is not the generation of {SDK_MANIFEST} after the rebuild.')
    for path in stale_caches(ROOT, image):
        print(f'stale {path}: older than the volume. Run its test from the start, without --from, a stage or --reuse.')


@functools.cache
def sdk_users():
    """The test scripts that boot the real volume. test_sdk.py does so only with --real."""
    d = Path(ROOT, 'tools/scripts')
    return {p.name for p in d.glob('test_*.py')
            if p.name != 'test_sdk.py' and 'sdk.img' in p.read_text(encoding='utf-8')}


def with_sdk(commands):
    """Put the preflight before the first command when any of them boots the AD17 volume."""
    if any(arg.rsplit('/', 1)[-1] in sdk_users() for cmd in commands for arg in cmd.split() if arg.endswith('.py')):
        return [SDK_CHECK] + commands
    return commands


def plan(paths):
    """The gated inputs of planned or edited `paths`, with each generated artifact they feed."""
    inputs = {p for p in paths if gated(p)}
    for sources, outputs in SHARED.items():
        if any(p.startswith(sources) or p.endswith('/') and s.startswith(p) for p in paths for s in sources):
            inputs.update(outputs)
    return sorted(inputs)


def shared_inputs(mine, theirs):
    """Inputs two plans share. A path that ends in '/' reserves everything below it."""
    def meet(a, b):
        return a == b or a.endswith('/') and b.startswith(a)
    return sorted({a if len(a) >= len(b) else b for a in mine for b in theirs if meet(a, b) or meet(b, a)})


def plan_path(arg):
    """`arg` as git names it: './', '..', a wrong case or a bare directory must not hide a conflict."""
    root = Path(ROOT).resolve()
    full = Path(root, arg).resolve()
    if not full.is_relative_to(root):
        raise SystemExit(f'{arg} is outside this checkout.')
    path = full.relative_to(root).as_posix()
    return path + '/' if full.is_dir() or arg.endswith(('/', os.sep)) else path


def plan_report(groups):
    """The first group is the candidate; every later one is another owner's reservation or edits."""
    mine = plan(groups[0])
    found = [{'reservation': i, 'shared': shared} for i, other in enumerate(groups[1:], 1)
             if (shared := shared_inputs(mine, plan(other)))]
    return {'inputs': mine, 'conflicts': found}


def overlaps(mine, prs):
    """[(number, title, shared gated files, shared ungated files)] for requests sharing any file."""
    out = []
    for pr in prs:
        shared = sorted(mine & {f['path'] for f in pr['files']})
        if shared:
            out.append((pr['number'], pr['title'], [p for p in shared if gated(p)],
                        [p for p in shared if not gated(p)]))
    return out


def sh(*cmd):
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout.strip()


def after(sha):
    changed = [p for p in sh('git', 'diff', '--name-only', sha, 'HEAD').splitlines() if gated(p)]
    if not changed:
        print(f'Only ungated files changed since {sha}: the finished gate run stands.')
        return 0
    print(f'Gated files changed since {sha}:')
    print(''.join(f'  {p}\n' for p in changed), end='')
    print(f'Run the short check: {SHORT}.')
    print('Rerun a long gate only if a conflict was in code it covers, and say why in the PR.')
    return 1


def changed(base=None):
    """The files this branch changes against origin/main, uncommitted edits and new files included."""
    base = base or sh('git', 'merge-base', 'origin/main', 'HEAD')
    new = sh('git', 'ls-files', '--others', '--exclude-standard').splitlines()
    return set(sh('git', 'diff', '--name-only', base).splitlines() + new)


def before():
    sh('git', 'fetch', '--quiet', 'origin', 'main')
    behind = int(sh('git', 'rev-list', '--count', 'HEAD..origin/main'))
    mine = changed()
    own = (sh('git', 'branch', '--show-current'), sh('git', 'rev-parse', 'HEAD'))
    # shortcut: gh returns at most 100 files of a request, raise through the API if one grows past that
    prs = json.loads(sh('gh', 'pr', 'list', '--state', 'open', '--limit', '100',
                        '--json', 'number,title,headRefName,headRefOid,files'))
    found = overlaps(mine, [pr for pr in prs if pr['headRefName'] != own[0] and pr['headRefOid'] != own[1]])
    if behind:
        print(f'Behind origin/main by {behind} commits: rebase before the gate.')
    for number, title, hot, cold in found:
        print(f'#{number} {title}')
        print(''.join(f'  gated   {p}\n' for p in hot) + ''.join(f'  ungated {p}\n' for p in cold), end='')
    first = [f'#{n}' for n, _, hot, _ in found if hot]
    if first:
        print(f'Merge order: {", ".join(first)} merge first, then rebase and gate; or hold them until '
              'this branch merges.')
    elif not behind:
        print('No open pull request shares gated files: start the gate.')
    return 1 if behind or first else 0


def test():
    from unittest.mock import patch
    import tempfile

    with patch(__name__ + '.sdk_sources'), patch.object(subprocess, 'run') as run:
        try:
            check_sdk(Path(ROOT, 'other.img'))
        except SystemExit as error:
            assert 'under target/' in str(error)
        else:
            raise AssertionError('accepted image outside target/')
        run.assert_not_called()

    # Planning: generated artifacts are shared even when the edited files differ.
    assert plan(['docs/foo.md', 'tools/sdk/tos.rs']) == [SDK_MANIFEST, 'tools/sdk/tos.rs']
    assert plan([SDK_PINS[1]]) == [SDK_MANIFEST] and plan(['tools/']) == ['tools/', SDK_MANIFEST]
    assert plan(['hcbindgen/src/parser.rs'])[-2:] == ['kernel/src/exports.rs', 'klib/src/hc.rs']
    assert plan(['docs/x.md', 'tools/prototypes/ad5/run.py']) == []
    report = plan_report([['tools/sdk/doc/SDK.TXT', 'klib/src/hid.rs'], ['kernel/src/proc.rs', 'docs/x.md'],
                          [SDK_PINS[0] + 'new.patch'], ['klib/src/']])
    assert report['conflicts'] == [{'reservation': 2, 'shared': [SDK_MANIFEST]},
                                   {'reservation': 3, 'shared': ['klib/src/hid.rs']}]
    assert plan_report([['klib/src/hid.rs'], ['klib/src/hid2.rs'], ['klib/src/hid.rs/']])['conflicts'] == []
    assert shared_inputs(['kernel/'], ['kernel/src/cpu.rs', 'klib/src/app.rs']) == ['kernel/src/cpu.rs']
    # Every spelling of a path is one reservation; the case variant only on a case-blind file system.
    spellings = ['./klib/src/hid.rs', 'klib/src/../src/hid.rs', 'klib/src/hid.rs']
    if Path(ROOT, 'KLIB').exists():
        spellings.append('Klib/src/hid.rs')
    assert {plan_path(p) for p in spellings} == {'klib/src/hid.rs'}
    assert plan_path('klib/src') == plan_path('klib/src/') == 'klib/src/' and plan_path('klib/new/') == 'klib/new/'
    try:
        plan_path('../elsewhere.rs')
    except SystemExit as error:
        assert 'outside' in str(error)
    else:
        raise AssertionError('accepted a path outside the checkout')
    # The preflight leads every selection that boots the volume, and no other.
    assert with_sdk(gates(['tools/sdk/tos.rs']))[0] == SDK_CHECK
    assert with_sdk(gates(['tools/sdk/tos.rs'], focus=True))[0] == SDK_CHECK
    assert with_sdk(['py -I tools/scripts/test_ad25_repair.py'])[0] == SDK_CHECK
    assert with_sdk(['py -I tools/scripts/test_ad25_repair.py --from x'])[0] == SDK_CHECK
    for quiet in (gates(['klib/src/hid.rs']), ['py -I tools/scripts/test_sdk.py'], []):
        assert with_sdk(quiet) == quiet
    with tempfile.TemporaryDirectory() as tmp:
        for part in ('tools/sdk', SDK_PINS[0]):
            shutil.copytree(Path(ROOT, part), Path(tmp, part))
        shutil.copy(Path(ROOT, SDK_PINS[1]), Path(tmp, SDK_PINS[1]))
        sdk_sources(tmp)
        patch_file = sorted(Path(tmp, SDK_PINS[0]).glob('*.patch'))[0]
        for source, named in ((Path(tmp, 'tools/sdk/tos.rs'), 'tos.rs'),
                              (Path(tmp, 'tools/sdk/doc/Hello.rs'), 'doc/Hello.rs'),
                              (patch_file, SDK_PINS[0]), (Path(tmp, SDK_PINS[1]), SDK_PINS[1])):
            data = source.read_bytes()
            source.write_bytes(bytes([data[0] ^ 1]) + data[1:])
            try:
                sdk_sources(tmp)
            except SystemExit as error:
                assert f': {named} differs' in str(error), error
            else:
                raise AssertionError(f'accepted a stale {named}')
            source.write_bytes(data)
        # A removed patch and an added one are both a new generation.
        off = patch_file.with_suffix('.off')
        for change in (lambda: patch_file.rename(off),
                       lambda: (off.rename(patch_file), Path(tmp, SDK_PINS[0], '9999-new.patch').write_bytes(b'x'))):
            change()
            try:
                sdk_sources(tmp)
            except SystemExit as error:
                assert SDK_PINS[0] in str(error)
            else:
                raise AssertionError('accepted a changed patch set')
        # Only a cached disk older than the volume is stale; an equal or newer one is kept.
        image = Path(tmp, 'sdk.img')
        cache = Path(tmp, SDK_CACHES[1])
        cache.mkdir(parents=True)
        for name, age in (('sdk.img', 0), ('after-create.img', -60), ('after-reboot.img', 0), ('disk.img', 60),
                          ('old.log', -60)):
            made = image if name == 'sdk.img' else cache / name
            made.write_bytes(b'')
            os.utime(made, (1000 + age, 1000 + age))
        assert stale_caches(tmp, image) == [SDK_CACHES[1] + '/after-create.img']

    # The rebuild: the pins come back from the manifest as stage.sh wrote them.
    import mksdk
    rows = Path(ROOT, SDK_MANIFEST).read_bytes().splitlines()
    assert mksdk.manifest([], sdk_pins(ROOT)).splitlines() == rows[:1] + [r for r in rows if r[:2] == b'# ']
    with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {'TOS_SDK_CACHE': tmp + '/cache'}):
        pins = b'p 1\n'
        cached = Path(tmp, 'cache', hashlib.sha256(pins).hexdigest()[:16], 'stage')
        cached.mkdir(parents=True)
        Path(cached, 'rustc.wasm').write_bytes(b'x')
        image = os.path.join(tmp, 'sdk.img')
        Path(tmp, f'stage.{os.getpid()}.tmp', 'old').mkdir(parents=True)   # a killed run's stage
        text = build_sdk(image, pins, None)
        assert b'# p 1\n' in text and text.endswith(b' tos.rs\n') and b' doc/SDK.TXT\n' in text, text
        assert sorted(os.listdir(tmp)) == ['cache', 'sdk.img', 'sdk.img.manifest'], os.listdir(tmp)
        assert os.listdir(cached) == ['rustc.wasm'] and Path(cached, 'rustc.wasm').read_bytes() == b'x'
        built = Path(image).read_bytes()
        # Another generation, or an image a boot holds open, leaves the old image and no stray files.
        holds = [False] + ([True] if os.name == 'nt' else [])
        for hold in holds:
            with open(image, 'rb') if hold else open(os.devnull, 'rb'):
                try:
                    build_sdk(image, pins, None if hold else b'other')
                except SystemExit as error:
                    assert ('in use' if hold else 'not the generation') in str(error), error
                else:
                    raise AssertionError('replaced the image')
            assert Path(image).read_bytes() == built
            assert sorted(os.listdir(tmp)) == ['cache', 'sdk.img', 'sdk.img.manifest'], os.listdir(tmp)
        # A failed stage.sh, or a checkout WSL cannot reach, publishes no generation. Fixed roots keep the
        # result the same on the Linux CI runner and on Windows.
        for root, why in (('C:/x', 'stage.sh failed'), ('/home/x', 'not on a drive letter')):
            with patch.object(subprocess, 'run', return_value=subprocess.CompletedProcess([], 1)), \
                    patch(__name__ + '.ROOT', root):
                try:
                    sdk_compiler(b'p 2\n')
                except SystemExit as error:
                    assert why in str(error), error
                else:
                    raise AssertionError('accepted a failed stage')
        assert os.listdir(Path(tmp, 'cache')) == [cached.parent.name]

    sched = 'tools/fixtures/ad6/sched.rs'
    assert gates([sched]) == ['cargo fmt', 'py -I tools/scripts/test_ad6_sched.py']
    assert gates([sched], focus=True) == ['py -I tools/scripts/test_ad6_sched.py']
    assert gates(['kernel/src/cpu.rs'], focus=True) == ['py -I tools/scripts/arch_check.py',
                                                         'py -I tools/scripts/test_kernel.py --smoke',
                                                         'py -I tools/scripts/test_preview.py']
    assert gates(['tools/scripts/test_kernel.py'], focus=True) == ['py -I tools/scripts/test_kernel.py --smoke']
    assert gates(['tools/scripts/gate_overlap.py']) == ['py -I tools/scripts/gate_overlap.py --test']
    assert gates(['tools/scripts/gate_run.py'], focus=True) == ['py -I tools/scripts/gate_run.py --test']
    arch = 'py -I tools/scripts/arch_check.py'
    assert arch in gates(['kernel/src/pci.rs'], focus=True) and arch in gates(['kernel/src/pci.rs'])
    assert gates(['tools/scripts/arch_check.py'], focus=True)[:2] == [arch + ' --test', arch]
    assert arch in gates(['clippy.toml']) and arch not in gates(['tools/apps/term.rs'])
    # --focus stays host-only: GT6 adds nothing to it.
    assert gates(['desktop/src/win.rs'], focus=True) == ['py -I tools/scripts/arch_check.py', 'cargo test -p desktop']
    test_module_users()
    assert gates(['tools/fixtures/ad12/edit_sup.rs']) == [
        'cargo fmt', 'py -I tools/scripts/test_ad12_editor.py', 'py -I tools/scripts/test_ad12_editor_oracle.py']
    assert len(gates(['tools/fixtures/ad6/common.rs'])) > 15
    assert gates(['tools/fixtures/ad6/unknown.rs']) == gates(['tools/fixtures/ad6/common.rs'])
    # A test without an image list narrows by the paths it names (#752's branch: it once widened every one).
    trial = 'tools/scripts/test_ad24_trial.py'
    assert fixture_sources(trial, 'tools/fixtures/ad6/') == {'tools/fixtures/ad6/peer.rs'}
    # A source named outside the image list, or without tools/, still selects its test.
    with tempfile.TemporaryDirectory() as tmp, patch(__name__ + '.ROOT', tmp):
        ad6, both = 'tools/fixtures/ad6/', {'tools/fixtures/ad6/peer.rs', sched}
        full, short = "P = 'tools/fixtures/ad6/peer.rs'", "S = HERE.parent / 'fixtures/ad6/sched.rs'"
        Path(tmp, 'tools/scripts').mkdir(parents=True)
        for i, (text, want) in enumerate((
                ("IMAGES = [('P.ELF', 'peer.rs')]\nS = 'tools/fixtures/ad6/sched.rs'", both),
                (f'{full}\n{short}', both),
                (short, {sched}),
                (f"IMAGES = [('S.ELF', 'ad6/sched.rs')]\n{full}", both),
                (f"{full}\nD = HERE.parent / 'fixtures/ad6'", set()),
                (f"IMAGES = [('A.ELF', 'tools/apps/edit.rs')]\n{full}\nD = 'tools/fixtures/ad6'", set()))):
            name = f'tools/scripts/test_case{i}.py'
            Path(tmp, name).write_text(text, encoding='utf-8')
            assert fixture_sources(name, ad6) == want, (text, fixture_sources(name, ad6))
        scripts.cache_clear()
        try:
            assert users(sched) == [f'tools/scripts/test_case{i}.py' for i in range(6)]   # 4 and 5 widen
            for i in (4, 5):
                Path(tmp, f'tools/scripts/test_case{i}.py').unlink()
            Path(tmp, 'tools/scripts/test_case6.py').write_text(full, encoding='utf-8')
            scripts.cache_clear()
            assert users(sched) == [f'tools/scripts/test_case{i}.py' for i in range(4)]
        finally:
            scripts.cache_clear()
    peer = gates(['tools/fixtures/ad6/peer.rs'])
    assert {f'py -I {trial}', 'py -I tools/scripts/test_ad6_sched.py'} <= set(peer)
    own = 'py -I tools/scripts/gate_overlap.py --test'
    driver = 'def main(): return 1'
    assert shared_code(driver) == shared_code('def main(): return 2')
    assert shared_code(driver) != shared_code('def main(x): return 1')
    assert shared_code(driver) != shared_code('def helper(): return 1')
    shell = 'tools/scripts/test_ad12_shell.py'
    original = Path(ROOT, shell).read_text(encoding='utf-8')
    with patch(__name__ + '.sh', return_value=original.replace('def main():', 'def main():\n    pass')):
        assert gates([shell], 'base') == [own, f'py -I {shell}']
    with patch(__name__ + '.sh', return_value=original + '\nCASES = []'):
        selected = gates([shell], 'base')
        assert 'py -I tools/scripts/test_ad12_editor.py' in selected
        assert 'py -I tools/scripts/test_gui32_open.py' in selected
    with patch(__name__ + '.fixture_sources', return_value=set()):
        assert gates([sched]) == gates(['tools/fixtures/ad6/common.rs'])
    assert gated('kernel/src/cpu.rs') and gated('Cargo.lock') and gated('tools/scripts/run_kernel.py')
    assert not gated('docs/RustPort-Plan.md') and not gated('CLAUDE.md')
    legal = 'py -I tools/scripts/notices.py'
    assert gates([NOTICES]) == [legal] and legal in gates(['Cargo.lock']) and legal in gates(['tls/Cargo.toml'], focus=True)
    assert gates(['tools/scripts/notices.py']) == [legal, 'py -I tools/scripts/test_distribution.py']
    assert not gated('tools/prototypes/ad5/run.py') and not gated('.claude/hooks/guard.py')
    # The setup's own tests follow its files, and no hook edit boots a kernel.
    claude, codex = 'py -I .claude/hooks/test_guard.py', 'py -I .codex/hooks/test_guard.py'
    for focus in (False, True):
        assert gates(['.claude/hooks/guard.py'], focus=focus) == gates(['.claude/settings.json'], focus=focus) == [claude, codex]
        assert gates(['.githooks/staged.py'], focus=focus) == gates(['.codex/hooks.json'], focus=focus) == [codex]
        assert gates(['tools/scripts/agent_eval.py'], focus=focus) == ['py -I tools/scripts/agent_eval.py test']
        assert gates(['tools/scripts/doctor.py'], focus=focus) == ['py -I tools/scripts/doctor.py --test']
    prs = [{'number': 1, 'title': 'a', 'files': [{'path': 'kernel/src/cpu.rs'}, {'path': 'docs/x.md'}]},
           {'number': 2, 'title': 'b', 'files': [{'path': 'docs/x.md'}]},
           {'number': 3, 'title': 'c', 'files': [{'path': 'klib/src/mem.rs'}]}]
    assert overlaps({'kernel/src/cpu.rs', 'docs/x.md'}, prs) == [
        (1, 'a', ['kernel/src/cpu.rs'], ['docs/x.md']), (2, 'b', [], ['docs/x.md'])]
    kernel = [f'py -I tools/scripts/{g}.py' for g in ('test_kernel', 'test_kernel_ref', 'test_kernel_diff')]
    assert gates(['docs/x.md', 'tools/prototypes/ad5/run.py']) == []
    # An import inside a function counts: test_ahci.py imports test_usb.py in main(), and
    # test_storage_iommu.py imports test_ahci.py (#760), so both follow test_usb.py, as does
    # test_usb_iommu.py (#761).
    assert gates(['tools/scripts/test_usb.py']) == [own, 'py -I tools/scripts/test_usb.py',
                                                    'py -I tools/scripts/test_ahci.py',
                                                    'py -I tools/scripts/test_storage_iommu.py',
                                                    'py -I tools/scripts/test_usb_iommu.py']
    assert gates(['kernel/src/cpu.rs']) == ['cargo fmt', 'py -I tools/scripts/arch_check.py',
                                            'cargo clippy -p kernel --target x86_64-unknown-uefi'] + kernel + [
                                                'py -I tools/scripts/test_preview.py']
    sys_tests = {f'py -I tools/scripts/test_{t}.py' for t in ('gui27_tasks', 'gui36_log', 'gui31_files')}
    assert sys_tests <= set(gates(['klib/src/sys.rs'], focus=True)) & set(gates(['klib/src/sys.rs']))
    assert gates(['holyc/src/lex.rs'])[:3] == ['cargo fmt', 'cargo clippy --all-targets', 'cargo test']
    assert gates(['holyc/src/lex.rs'])[-3:] == kernel and gates(['patches/Adam/WinMgr.HC'])[-3:] == kernel
    both = gates(['tools/scripts/run_kernel.py', 'tools/scripts/test_run_kernel.py', 'tools/scripts/test_kernel.py'])
    # Each command once; test_dev_recovery.py imports test_run_kernel.py.
    run = kernel + ['py -I tools/scripts/test_run_kernel.py', 'py -I tools/scripts/test_dev_recovery.py']
    verification = 'py -I tools/scripts/test_verification.py'
    assert both[-6:] == run + [verification]
    assert gates(['tools/scripts/verification.py'])[-4:] == kernel + [verification]
    assert gates(['.gitignore'])[-3:] == kernel
    assert gates(['holyc/tests/diff.rs']) == ['cargo fmt', 'cargo clippy --all-targets', 'cargo test',
                                              'py -I tools/scripts/arch_check.py']
    assert gates(['holyc/tests/diff/New.HC'])[-3:] == kernel
    assert gates(['tools/scripts/test_terminal_stall.HC']) == ['py -I tools/scripts/test_terminal_stall.py']
    assert gates(['tools/scripts/run_kernel.py'])[-5:] == run
    ad17 = [f'py -I {t}' for t in AD17_TESTS]
    # An app or fixture lists the tests that name it and their importers.
    assert 'py -I tools/scripts/test_distribution.py' in gates(['tools/scripts/guest_sdk.py'])
    assert 'py -I tools/scripts/test_release.py' in gates(['tools/scripts/mkrelease.py'])
    built = gates(['tools/apps/build.rs'])
    assert built[:4] == ['cargo fmt'] + ad17 and 'py -I tools/scripts/test_ad15_ui.py' in built
    assert gates(['tools/fixtures/ad18/sup.rs']) == ['cargo fmt', 'py -I tools/scripts/test_ad18_packages.py']
    assert 'py -I tools/scripts/test_ad17_local.py' in gates(['tools/apps/term.rs'])
    agent = gates(['tools/apps/agent.rs'])
    assert {'py -I tools/scripts/test_ad15_agent.py', 'py -I tools/scripts/test_ad15_ui.py'} <= set(agent)
    assert gates(['tools/fixtures/ad15/sup.rs'])[:2] == ['cargo fmt', 'py -I tools/scripts/test_ad15_agent.py']    # A test that other tests import lists them too, also through another test: test_ad15_ui.py
    # imports test_ad17_wasi.py as ad17w, and test_ad17_local.py imports test_ad7_services.py.
    wasi = gates(['tools/scripts/test_ad17_wasi.py'])
    assert wasi[:2] == [own, ad17[0]] and {ad17[1], 'py -I tools/scripts/test_ad15_ui.py'} <= set(wasi)
    assert gates(['wasirt/src/lib.rs'])[-6:] == kernel + ad17
    host = ['cargo fmt', 'cargo clippy --all-targets', 'cargo test']
    assert gates(['wasirt/tests/relay.rs']) == host + ['py -I tools/scripts/arch_check.py'] + ad17
    assert gates(['tools/apps/relay.rs']) == host + ad17 + [
        'py -I tools/scripts/test_ad15_ui.py', 'py -I tools/scripts/test_distribution.py']
    ad7 = gates(['tools/scripts/test_ad7_services.py'])
    assert ad7[:2] == [own, 'py -I tools/scripts/test_ad7_services.py'] and len(ad7) > 15
    assert {'py -I tools/scripts/test_ad17_local.py', 'py -I tools/scripts/test_ad9_shell.py'} <= set(ad7)
    # test_ad14_build.py imports test_ad13_https.py, which imports test_ad13_net.py.
    assert 'tools/scripts/test_ad14_build.py' in importers('tools/scripts/test_ad13_net.py')
    test_prepare(tempfile)
    print('ok')
    return 0


def test_module_users():
    """GT6: each source route selects on its own, a module root's header and an include of its mod.rs reach its
    submodules, test files select nothing, and selection only grows over a fixed path list."""
    global module_users
    t = 'tools/scripts/'
    # Each route, with a test only that route reaches.
    assert f'{t}test_gui55_keys.py' in id_route('desktop/src/keys.rs')
    assert f'{t}test_ad11_windows.py' in id_route('desktop/src/win/panel.rs')   # AD11 is in win.rs, not panel.rs
    assert f'{t}test_ad9_shell.py' in id_route('klib/src/shell/expand.rs')      # the header of shell/mod.rs
    assert f'{t}test_ad6_memory.py' in name_route('desktop/src/look.rs') - id_route('desktop/src/look.rs')
    edit = include_route('desktop/src/edit.rs')
    assert f'{t}test_dev_recovery.py' in edit - id_route('desktop/src/edit.rs') - name_route('desktop/src/edit.rs')
    assert f'{t}test_dev_recovery.py' not in include_route('desktop/src/edit.rs', True), 'importers are --gates only'
    gates_panel = gates(['desktop/src/win/panel.rs'])
    assert {f'py -I {t}test_ad11_windows.py', f'py -I {t}test_ad12_shell.py'} <= set(gates_panel)
    assert f'py -I {t}test_dev_recovery.py' in gates(['desktop/src/edit.rs'])
    assert f'py -I {t}test_ad7_services.py' in gates(['kernel/src/proc/files.rs'])
    assert module_users('desktop/src/win/tests.rs') == [] and module_users('desktop/src/win/gui56_tests.rs') == []
    assert module_users('holyc/src/codegen.rs') == [] and module_users('docs/x.md') == []
    # Selection only grows: without GT6 every path selects a subset of what it selects now.
    sample = ['desktop/src/win/panel.rs', 'desktop/src/ui.rs', 'desktop/src/edit.rs', 'klib/src/sys.rs',
              'klib/src/shell/expand.rs', 'kernel/src/proc/files.rs', 'kernel/src/pci.rs', 'holyc/src/codegen.rs',
              'tools/apps/edit.rs', 'tools/sdk/tos.rs', 'Cargo.toml']
    now = {(p, f): gates([p], focus=f) for p in sample for f in (False, True)}
    real = module_users
    module_users = lambda path, direct=False: []   # noqa: E731
    try:
        for (p, f), selected in now.items():
            missing = set(gates([p], focus=f)) - set(selected)
            assert not missing, f'GT6 dropped {missing} for {p} (focus {f})'
    finally:
        module_users = real


def test_prepare(tempfile):
    """--prepare copies a missing reference image and pinned downloads, refuses a wrong hash, builds a missing
    release medium once, and leaves inputs that are already there alone."""
    assert set(ad26_sources(ROOT)) >= {'lua.tar.gz', 'sql.zip'}   # the real table parses
    pins = {'a.tar.gz': hashlib.sha256(b'A').hexdigest(), 'b.zip': hashlib.sha256(b'B').hexdigest()}
    with tempfile.TemporaryDirectory() as tmp:
        root, other = Path(tmp, 'lane'), Path(tmp, 'main')
        (root / 'tools/scripts').mkdir(parents=True)
        table = {n: (f'https://example.invalid/{n}', d) for n, d in pins.items()}
        (root / 'tools/scripts/test_ad26_wasi.py').write_text(f'SOURCES = {table!r}\n', encoding='utf-8')
        (other / 'vm').mkdir(parents=True)
        (other / REF_BASE).write_bytes(b'base')
        # Arguments after the script name must not hide it (test_ad25_repair.py --from x).
        cmds = ['py -I tools/scripts/test_kernel_ref.py --quick', 'py -I tools/scripts/test_ad26_wasi.py',
                'py -I tools/scripts/test_eve_preview.py --check']
        built = []
        run = lambda *a, **k: built.append(a[0][-1]) or (root / RELEASE).write_bytes(b'img')   # noqa: E731
        try:
            prepare(cmds, root, [other], run)
            raise AssertionError('prepare accepted a missing download')
        except SystemExit as e:
            assert 'test_ad26_wasi.py --fetch' in str(e), e
        assert (root / REF_BASE).read_bytes() == b'base'
        # A copy with the wrong hash is not taken; the pinned one is.
        (other / AD26_CACHE).mkdir(parents=True)
        wrong = Path(tmp, 'wrong')
        wrong.mkdir()
        (wrong / AD26_CACHE).mkdir(parents=True)
        for name in pins:
            (wrong / AD26_CACHE / name).write_bytes(b'not it')
        try:
            prepare(cmds, root, [wrong], run)
            raise AssertionError('prepare took a download with the wrong hash')
        except SystemExit:
            pass
        (other / AD26_CACHE / 'a.tar.gz').write_bytes(b'A')
        (other / AD26_CACHE / 'b.zip').write_bytes(b'B')
        done = prepare(cmds, root, [wrong, other], run)
        assert all(sha256(root / AD26_CACHE / n) == d for n, d in pins.items())
        assert built == ['tools/scripts/mkrelease.py'] and any(RELEASE in line for line in done), done
        assert prepare(cmds, root, [], run)[-1] == f'{AD26_CACHE}: pinned downloads present'
        assert built == ['tools/scripts/mkrelease.py'], 'a present release medium was rebuilt'
        assert prepare(['py -I tools/scripts/check_docs.py'], root, [], run) == []
        assert not list(root.rglob('*.part')), 'a temporary copy was left behind'
        try:
            prepare([SDK_CHECK], root, [], run)
            raise AssertionError('the SDK check ran against another checkout')
        except SystemExit:
            pass


def branch_gates():
    """What --gates prints: the commands this branch's changed files need, check_docs.py last."""
    base = sh('git', 'merge-base', 'origin/main', 'HEAD')
    return with_sdk(gates(sorted(changed(base)), base)) + ['py -I tools/scripts/check_docs.py']


# Gate inputs that are not built from the checkout (GT7, docs/Gate-Speed-Plan.md).
REF_BASE = 'vm/ref-base.img'
# shortcut: the scripts that read vm/ref-base.img, listed by hand (grep ref-base tools/scripts/test_*.py); add a
# new user here, or derive the list when a fifth one appears.
REF_USERS = ('test_kernel_ref.py', 'test_debugkey.py', 'test_multicore.py', 'test_terminal_stall.py')
AD26_CACHE = 'target/ad26'
RELEASE = 'target/TempleOS.img'


def ad26_sources(root):
    """{file name: sha256} of the pinned AD26 downloads, read from test_ad26_wasi.py without importing it."""
    tree = ast.parse(Path(root, 'tools/scripts/test_ad26_wasi.py').read_text(encoding='utf-8'))
    for node in tree.body:
        if isinstance(node, ast.Assign) and any(getattr(t, 'id', None) == 'SOURCES' for t in node.targets):
            return {name: digest for name, (_, digest) in ast.literal_eval(node.value).items()}
    raise SystemExit('test_ad26_wasi.py has no SOURCES table')


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def checkouts(root):
    """The other worktrees of this repository, main checkout first, to copy unbuilt inputs from."""
    out = sh('git', '-C', str(root), 'worktree', 'list', '--porcelain')
    return [Path(line[9:]) for line in out.splitlines()
            if line.startswith('worktree ') and Path(line[9:]).resolve() != Path(root).resolve()]


def copy_whole(source, target):
    """Copies under a temporary name and renames, so an interrupted copy never looks like a present file."""
    part = Path(f'{target}.{os.getpid()}.part')
    try:
        shutil.copyfile(source, part)
        os.replace(part, target)
    finally:
        part.unlink(missing_ok=True)


def prepare(commands, root=ROOT, others=None, run=subprocess.run):
    """Creates or checks what the selected gate commands need but the checkout does not build. Returns a
    list of lines that say what was done; raises SystemExit naming the input that cannot be made."""
    root = Path(root)
    others = checkouts(root) if others is None else others
    # The script is the first token ending in .py: commands carry arguments (test_kernel.py --smoke).
    names = {next((t.rsplit('/', 1)[-1] for t in c.split() if t.endswith('.py')), None) for c in commands}
    done = []
    if SDK_CHECK in commands:
        # check_sdk reads this checkout's sources through ROOT; another root is only a self-test's.
        if root.resolve() != Path(ROOT).resolve():
            raise SystemExit('the SDK check prepares only the checkout gate_overlap.py runs from')
        check_sdk(os.path.join(root, SDK_IMAGE), False)
        done.append(f'{SDK_IMAGE}: ok')
    if names & set(REF_USERS):
        target = root / REF_BASE
        if not target.exists():
            source = next((o / REF_BASE for o in others if (o / REF_BASE).exists()), None)
            if source is None:
                raise SystemExit(f'{REF_BASE} is missing everywhere; run: py -I tools/scripts/tos_ref.py make-base')
            target.parent.mkdir(parents=True, exist_ok=True)
            copy_whole(source, target)
            done.append(f'{REF_BASE}: copied from {source.parent.parent}')
        else:
            done.append(f'{REF_BASE}: present')
    if names & {'test_ad26_wasi.py', 'test_ad26_packages.py', 'test_ad26_eve.py'}:
        cache = root / AD26_CACHE
        cache.mkdir(parents=True, exist_ok=True)
        for name, digest in ad26_sources(root).items():
            path = cache / name
            if path.exists() and sha256(path) == digest:
                continue
            source = next((o / AD26_CACHE / name for o in others
                           if (o / AD26_CACHE / name).exists() and sha256(o / AD26_CACHE / name) == digest), None)
            if source is None:
                # Fetching needs the network, which the user grants per run.
                raise SystemExit(f'{AD26_CACHE}/{name} is missing and no checkout has it with the pinned hash; '
                                 'run: py -I tools/scripts/test_ad26_wasi.py --fetch')
            copy_whole(source, path)
            if sha256(path) != digest:
                raise SystemExit(f'{AD26_CACHE}/{name}: the copy from {source} changed while copying')
            done.append(f'{AD26_CACHE}/{name}: copied from {source.parents[2]}')
        done.append(f'{AD26_CACHE}: pinned downloads present')
    if 'test_eve_preview.py' in names and not (root / RELEASE).exists():
        # shortcut: only a missing medium is rebuilt, not a stale one; test_eve_preview.py checks its hashes.
        run([sys.executable, '-I', 'tools/scripts/mkrelease.py'], cwd=root, check=True, stdin=subprocess.DEVNULL)
        done.append(f'{RELEASE}: built by mkrelease.py')
    return done


if __name__ == '__main__':
    args = sys.argv[1:]
    if args == ['--test']:
        sys.exit(test())
    if args[:1] == ['--sdk'] and len(args) <= 3:
        write = '--manifest' in args
        rest = [a for a in args[1:] if a != '--manifest']
        if len(rest) > 1:
            sys.exit(__doc__)
        check_sdk(rest[0] if rest else os.path.join(ROOT, SDK_IMAGE), write)
        print('AD17 preflight ok')
        sys.exit(0)
    if args[:1] == ['--plan']:
        groups = [[]]
        for arg in args[1:]:
            if arg == '--':
                groups.append([])
            else:
                groups[-1].append(plan_path(arg))
        # No candidate path: this branch's actual edits, to compare with what was reserved.
        groups[0] = groups[0] or sorted(changed())
        report = plan_report(groups)
        print(json.dumps(report, indent=1))
        sys.exit(1 if report['conflicts'] else 0)
    if args[:1] == ['--focus']:
        paths = [p.replace(os.sep, '/') for p in args[1:]] or sorted(changed())
        print('\n'.join(with_sdk(gates(paths, focus=True)) or ['py -I tools/scripts/check_docs.py']))
        sys.exit(0)
    if args == ['--gates']:
        # The documentation check takes a second and applies to every branch, ungated files included.
        print('\n'.join(branch_gates()))
        sys.exit(0)
    if args[:1] == ['--prepare'] and len(args) <= 2:
        # A file of commands (gate_run.py --commands) instead of this branch's own gates.
        commands = Path(args[1]).read_text(encoding='utf-8').splitlines() if len(args) == 2 else branch_gates()
        print('\n'.join(prepare([c.strip() for c in commands if c.strip()])) or 'nothing to prepare')
        sys.exit(0)
    if len(args) == 2 and args[0] == '--gated':
        sys.exit(after(args[1]))
    if args:
        sys.exit(__doc__)
    sys.exit(before())
