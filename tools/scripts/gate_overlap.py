"""Tells whether a long gate run (test_kernel.py, the suite) will be, or has become, stale.

Usage: py -I tools/scripts/gate_overlap.py            before starting a long gate
       py -I tools/scripts/gate_overlap.py --gated SHA after rebasing a branch whose gates ran at SHA
       py -I tools/scripts/gate_overlap.py --test      self-check, no git or network

Before a gate it fetches origin/main and lists every open pull request that shares files with this
branch (needs gh). A request that shares gated files must merge first, or be held until this branch
merges: that fixes the merge order before the run instead of after it. It exits 1 when the branch is
behind origin/main or such a request exists.

With --gated it lists what changed between the gated commit and HEAD. When only ungated files changed
the finished run stands; otherwise the short check applies and it exits 1.

Ungated files are the ones no kernel gate reads: docs/, *.md, .github/ and tools/prototypes/.
"""
import json
import subprocess
import sys

UNGATED = ('docs/', '.github/', 'tools/prototypes/')
SHORT = 'kernel build, both clippy lines, one test_kernel_diff.py boot'


def gated(path):
    return not (path.startswith(UNGATED) or path.endswith('.md'))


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


def before():
    sh('git', 'fetch', '--quiet', 'origin', 'main')
    behind = int(sh('git', 'rev-list', '--count', 'HEAD..origin/main'))
    base = sh('git', 'merge-base', 'origin/main', 'HEAD')
    mine = set(sh('git', 'diff', '--name-only', base).splitlines())   # commits and uncommitted edits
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
    assert gated('kernel/src/cpu.rs') and gated('Cargo.lock') and gated('tools/scripts/run_kernel.py')
    assert not gated('docs/RustPort-Plan.md') and not gated('CLAUDE.md')
    assert not gated('tools/prototypes/ad5/run.py')
    prs = [{'number': 1, 'title': 'a', 'files': [{'path': 'kernel/src/cpu.rs'}, {'path': 'docs/x.md'}]},
           {'number': 2, 'title': 'b', 'files': [{'path': 'docs/x.md'}]},
           {'number': 3, 'title': 'c', 'files': [{'path': 'klib/src/mem.rs'}]}]
    assert overlaps({'kernel/src/cpu.rs', 'docs/x.md'}, prs) == [
        (1, 'a', ['kernel/src/cpu.rs'], ['docs/x.md']), (2, 'b', [], ['docs/x.md'])]
    print('ok')
    return 0


if __name__ == '__main__':
    args = sys.argv[1:]
    if args == ['--test']:
        sys.exit(test())
    if len(args) == 2 and args[0] == '--gated':
        sys.exit(after(args[1]))
    if args:
        sys.exit(__doc__)
    sys.exit(before())
