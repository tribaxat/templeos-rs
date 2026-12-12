"""Tells whether a long gate run (test_kernel.py, the suite) will be, or has become, stale.

Usage: py -I tools/scripts/gate_overlap.py            before starting a long gate
       py -I tools/scripts/gate_overlap.py --gated SHA after rebasing a branch whose gates ran at SHA
       py -I tools/scripts/gate_overlap.py --gates     the gates this branch's changed files need
       py -I tools/scripts/gate_overlap.py --focus [path ...]   development checks, never PR evidence alone
       py -I tools/scripts/gate_overlap.py --test      self-check, no git or network

Before a gate it fetches origin/main and lists every open pull request that shares files with this
branch (needs gh). A request that shares gated files must merge first, or be held until this branch
merges: that fixes the merge order before the run instead of after it. It exits 1 when the branch is
behind origin/main or such a request exists.

With --gated it lists what changed between the gated commit and HEAD. When only ungated files changed
the finished run stands; otherwise the short check applies and it exits 1.

Ungated files are the ones no kernel gate reads: docs/, *.md, .github/, .claude/, .codex/ and
tools/prototypes/.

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
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
UNGATED = ('docs/', '.github/', '.claude/', '.codex/', 'tools/prototypes/')
SHORT = 'kernel build, both clippy lines, one test_kernel_diff.py boot'


def gated(path):
    return not (path.startswith(UNGATED) or path.endswith('.md'))


HOST = ('holyc/', 'klib/', 'hcbindgen/', 'Cargo.')   # what `cargo test` and the host clippy line cover
# What ends up in the booted kernel or its RAM disk, and what the three kernel gates import or run.
BOOTED = HOST + ('kernel/', 'patches/') + tuple('tools/scripts/' + s for s in (
    'run_kernel.py', 'guest_events.py', 'tos_ref.py', 'mkimage.py', 'redsea_', 'gen.sh', 'probes/', 'test_jobs.HC',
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
        ('tools/scripts/guest_sdk.py', 'tools/scripts/app_export.py', 'tools/scripts/xfile.py',
         'tools/apps/', 'tools/fonts/', 'tools/sdk/'):
            ['tools/scripts/test_distribution.py']}
IMPORT = re.compile(r'^\s*(?:import|from) (test_\w+)', re.M)
USES = re.compile(r'tools/(apps/\w+\.rs|fixtures/\w+)\b')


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
            # os.path.join(ROOT, 'tools', 'apps', 'x.rs') names tools/apps/x.rs too.
            flat = re.sub(r"""['"],\s*['"]""", '/', text)
            named = {f'tools/{m}' if m.endswith('.rs') else f'tools/{m}/' for m in USES.findall(flat)}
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
    """The literal image lists in the AD6 and AD12 drivers. Fall back on any unfamiliar layout."""
    try:
        tree = ast.parse(Path(ROOT, test).read_text(encoding='utf-8'))
        table, = [n.value for n in tree.body if isinstance(n, ast.Assign) and len(n.targets) == 1
                  and isinstance(n.targets[0], ast.Name) and n.targets[0].id in ('IMAGES', 'BUILDS')]
        rows = ast.literal_eval(table)
        if not all(isinstance(src, str) and src.endswith('.rs') for _, src in rows):
            return set()
        return {src if '/' in src else key + src for _, src in rows}
    except (SyntaxError, OSError, ValueError, TypeError):
        return set()


def users(path, direct=False):
    """The tests that name the app or fixture directory `path` belongs to, and their importers."""
    key = '/'.join(path.split('/')[:3]) + '/' if path.startswith('tools/fixtures/') else path
    found = [t for t, (_, named) in scripts().items() if key in named]
    # These directories have independently built Rust entry points. Narrow only when every
    # direct consumer is accounted for. Keep the whole directory for shared and unknown files.
    drivers = {
        'tools/fixtures/ad6/': {'test_ad6_memory', 'test_ad6_sched'},
        'tools/fixtures/ad12/': {'test_ad12_shell', 'test_ad12_editor', 'test_ad12_terminal', 'test_gui24_session'},
    }
    if path.endswith('.rs') and key in drivers and {Path(t).stem for t in found} == drivers[key]:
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
        'tools/scripts/test_ad12_shell.py': {'test_ad12_editor'},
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
    # A crate's tests/ directory is host-only, except the programs test_kernel_diff.py boots; a path this
    # table does not know is taken to boot.
    boots = any((p.startswith(BOOTED) or not p.startswith('tools/'))
                and ('/tests/' not in p or p.startswith('holyc/tests/diff/')) for p in paths)
    selector = ['py -I tools/scripts/gate_overlap.py --test'] if 'tools/scripts/gate_overlap.py' in paths else []
    if focus:
        out = [f'cargo test -p {crate}' for crate in ('holyc', 'klib', 'hcbindgen', 'tls', 'wasirt')
               if any(p.startswith(crate + '/') for p in paths)]
        if 'tools/scripts/test_kernel.py' in tests:
            tests.remove('tools/scripts/test_kernel.py')
            out.append('py -I tools/scripts/test_kernel.py --smoke')
        elif boots and (any(p.startswith(('kernel/', 'patches/')) for p in paths) or not out and not tests):
            out.append('py -I tools/scripts/test_kernel.py --smoke')
        return list(dict.fromkeys(selector + out + [f'py -I {p}' for p in tests]))
    out = selector + (['cargo fmt'] if any(p.endswith('.rs') for p in paths) else [])
    # wasirt is a default member too, and its tests/relay.rs includes build's relay (not booted).
    if any(p.startswith(HOST + ('wasirt/', 'tools/apps/relay.rs')) for p in paths):
        out += ['cargo clippy --all-targets', 'cargo test']
    if boots:
        out += ['cargo clippy -p kernel --target x86_64-unknown-uefi'] + [
            f'py -I tools/scripts/{g}.py' for g in ('test_kernel', 'test_kernel_ref', 'test_kernel_diff')]
    return list(dict.fromkeys(out + [f'py -I {p}' for p in tests]))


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

    sched = 'tools/fixtures/ad6/sched.rs'
    assert gates([sched]) == ['cargo fmt', 'py -I tools/scripts/test_ad6_sched.py']
    assert gates([sched], focus=True) == ['py -I tools/scripts/test_ad6_sched.py']
    assert gates(['kernel/src/cpu.rs'], focus=True) == ['py -I tools/scripts/test_kernel.py --smoke']
    assert gates(['tools/scripts/test_kernel.py'], focus=True) == ['py -I tools/scripts/test_kernel.py --smoke']
    assert gates(['tools/scripts/gate_overlap.py']) == ['py -I tools/scripts/gate_overlap.py --test']
    assert gates(['klib/src/win.rs'], focus=True) == ['cargo test -p klib']
    assert gates(['tools/fixtures/ad12/edit_sup.rs']) == ['cargo fmt', 'py -I tools/scripts/test_ad12_editor.py']
    assert len(gates(['tools/fixtures/ad6/common.rs'])) > 15
    assert gates(['tools/fixtures/ad6/unknown.rs']) == gates(['tools/fixtures/ad6/common.rs'])
    assert 'py -I tools/scripts/test_ad6_sched.py' in gates(['tools/fixtures/ad6/peer.rs'])
    driver = 'def main(): return 1'
    assert shared_code(driver) == shared_code('def main(): return 2')
    assert shared_code(driver) != shared_code('def main(x): return 1')
    assert shared_code(driver) != shared_code('def helper(): return 1')
    shell = 'tools/scripts/test_ad12_shell.py'
    original = Path(ROOT, shell).read_text(encoding='utf-8')
    with patch(__name__ + '.sh', return_value=original.replace('def main():', 'def main():\n    pass')):
        assert gates([shell], 'base') == [f'py -I {shell}']
    with patch(__name__ + '.sh', return_value=original + '\nCASES = []'):
        assert 'py -I tools/scripts/test_ad12_editor.py' in gates([shell], 'base')
    with patch(__name__ + '.fixture_sources', return_value=set()):
        assert gates([sched]) == gates(['tools/fixtures/ad6/common.rs'])
    assert gated('kernel/src/cpu.rs') and gated('Cargo.lock') and gated('tools/scripts/run_kernel.py')
    assert not gated('docs/RustPort-Plan.md') and not gated('CLAUDE.md')
    assert not gated('tools/prototypes/ad5/run.py') and not gated('.claude/hooks/guard.py')
    prs = [{'number': 1, 'title': 'a', 'files': [{'path': 'kernel/src/cpu.rs'}, {'path': 'docs/x.md'}]},
           {'number': 2, 'title': 'b', 'files': [{'path': 'docs/x.md'}]},
           {'number': 3, 'title': 'c', 'files': [{'path': 'klib/src/mem.rs'}]}]
    assert overlaps({'kernel/src/cpu.rs', 'docs/x.md'}, prs) == [
        (1, 'a', ['kernel/src/cpu.rs'], ['docs/x.md']), (2, 'b', [], ['docs/x.md'])]
    kernel = [f'py -I tools/scripts/{g}.py' for g in ('test_kernel', 'test_kernel_ref', 'test_kernel_diff')]
    assert gates(['docs/x.md', 'tools/prototypes/ad5/run.py']) == []
    # An import inside a function counts: test_ahci.py imports test_usb.py in main().
    assert gates(['tools/scripts/test_usb.py']) == ['py -I tools/scripts/test_usb.py', 'py -I tools/scripts/test_ahci.py']
    assert gates(['kernel/src/cpu.rs']) == ['cargo fmt', 'cargo clippy -p kernel --target x86_64-unknown-uefi'] + kernel
    assert gates(['holyc/src/lex.rs'])[:3] == ['cargo fmt', 'cargo clippy --all-targets', 'cargo test']
    assert gates(['holyc/src/lex.rs'])[-3:] == kernel and gates(['patches/Adam/WinMgr.HC'])[-3:] == kernel
    both = gates(['tools/scripts/run_kernel.py', 'tools/scripts/test_run_kernel.py', 'tools/scripts/test_kernel.py'])
    # Each command once; test_dev_recovery.py imports test_run_kernel.py.
    run = kernel + ['py -I tools/scripts/test_run_kernel.py', 'py -I tools/scripts/test_dev_recovery.py']
    assert both[-5:] == run
    assert gates(['.gitignore'])[-3:] == kernel
    assert gates(['holyc/tests/diff.rs']) == ['cargo fmt', 'cargo clippy --all-targets', 'cargo test']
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
    assert wasi[0] == ad17[0] and {ad17[1], 'py -I tools/scripts/test_ad15_ui.py'} <= set(wasi)
    assert gates(['wasirt/src/lib.rs'])[-6:] == kernel + ad17
    host = ['cargo fmt', 'cargo clippy --all-targets', 'cargo test']
    assert gates(['wasirt/tests/relay.rs']) == host + ad17
    assert gates(['tools/apps/relay.rs']) == host + ad17 + [
        'py -I tools/scripts/test_ad15_ui.py', 'py -I tools/scripts/test_distribution.py']
    ad7 = gates(['tools/scripts/test_ad7_services.py'])
    assert ad7[0] == 'py -I tools/scripts/test_ad7_services.py' and len(ad7) > 15
    assert {'py -I tools/scripts/test_ad17_local.py', 'py -I tools/scripts/test_ad9_shell.py'} <= set(ad7)
    # test_ad14_build.py imports test_ad13_https.py, which imports test_ad13_net.py.
    assert 'tools/scripts/test_ad14_build.py' in importers('tools/scripts/test_ad13_net.py')
    print('ok')
    return 0


if __name__ == '__main__':
    args = sys.argv[1:]
    if args == ['--test']:
        sys.exit(test())
    if args[:1] == ['--focus']:
        paths = [p.replace(os.sep, '/') for p in args[1:]] or sorted(changed())
        print('\n'.join(gates(paths, focus=True) or ['py -I tools/scripts/check_docs.py']))
        sys.exit(0)
    if args == ['--gates']:
        # The documentation check takes a second and applies to every branch, ungated files included.
        base = sh('git', 'merge-base', 'origin/main', 'HEAD')
        print('\n'.join(gates(sorted(changed(base)), base) + ['py -I tools/scripts/check_docs.py']))
        sys.exit(0)
    if len(args) == 2 and args[0] == '--gated':
        sys.exit(after(args[1]))
    if args:
        sys.exit(__doc__)
    sys.exit(before())
