"""Checks that every document can be found from an index and that the guides name paths that exist.

Usage: py -I tools/scripts/check_docs.py            the working tree
       py -I tools/scripts/check_docs.py --rev REV  a commit, read from git (the merge hook's mode)
       py -I tools/scripts/check_docs.py --test     self-check, no git

It exits 1 and lists each problem when
- a docs/*.md file or a directory of docs/ is not linked from docs/README.md;
- a skill in .claude/skills/ is not linked from CLAUDE.md;
- a relative link in a guide or in a docs/*.md file leads nowhere;
- a guide names, in backticks, a repository path that does not exist;
- (working tree only) a .md file under docs/ or .claude/skills/ is not tracked: docs/ is in a local
  exclude list, so a new document needs `git add -f`.

The guides are the files agents are sent to first: every CLAUDE.md, AGENTS.md and SKILL.md, README.md, and
the files of docs/ that GUIDES names. Paths that exist only on the working machine (LOCAL) are not checked.
"""
import os
import posixpath
import re
import subprocess
import sys

LOCAL = ('extracted/', 'vm/', 'target/', 'tools/ree/', '.codegraph/', '.git/', '.codex/config.toml/')
GUIDES = re.compile(r'(^|/)(CLAUDE|AGENTS|SKILL)\.md$|^README\.md$'
                    r'|^docs/(README|Layout|Decision-Index|Coordination-Policy)\.md$')
INDEX = 'docs/README.md'
LINK = re.compile(r'\]\(([^)\s]+)\)')
TICK = re.compile(r'`([^`\s]+)`')


def refs(path, text, tops):
    """The repository paths that `text` of the file `path` links to, and the ones it names in backticks."""
    here = posixpath.dirname(path)
    links = {posixpath.normpath(posixpath.join(here, t.split('#')[0])) for t in LINK.findall(text)
             if '://' not in t and not t.startswith(('#', '/', 'mailto:')) and t.split('#')[0]}
    cited = set()
    for t in TICK.findall(text):
        t = re.sub(r'(:\d+)?[.,:;]*$', '', t).rstrip('/')   # `kernel/src/cpu.rs:12,` names kernel/src/cpu.rs
        if '/' in t and t.split('/')[0] in tops and not re.search(r'[*<>{}$|=\\]', t):
            cited.add(t)
    return links, cited


def check(files, read, tracked=None):
    """The problems of a tree: `files` is its set of paths and `read` returns the text of one of them."""
    dirs = {p[:i] for p in files for i, c in enumerate(p) if c == '/'}
    tops = {p.split('/')[0] for p in dirs}
    bad, linked = [], {}
    for f in sorted(files):
        guide = bool(GUIDES.search(f))
        if not (guide or re.fullmatch(r'docs/[^/]+\.md', f)) or (f + '/').startswith(LOCAL):
            continue
        links, cited = refs(f, read(f), tops)
        linked[f] = links
        for p in sorted(links | (cited if guide else set())):
            if p not in files and p not in dirs and not (p + '/').startswith(LOCAL):
                bad.append(f'{f}: {p} does not exist')
    index = linked.get(INDEX)
    if index is None:
        return bad + [f'{INDEX} is missing']
    for f in sorted(files):
        if re.fullmatch(r'docs/[^/]+\.md', f) and f != INDEX and f not in index:
            bad.append(f'{f}: not linked from {INDEX}')
        if re.fullmatch(r'\.claude/skills/[^/]+/SKILL\.md', f) and f not in linked.get('CLAUDE.md', ()):
            bad.append(f'{f}: not linked from CLAUDE.md')
        if tracked is not None and f.endswith('.md') and f.startswith(('docs/', '.claude/skills/')) and f not in tracked:
            bad.append(f'{f}: not tracked, stage it with git add -f')
    for d in sorted(dirs):
        if re.fullmatch(r'docs/[^/]+', d) and not any((p + '/').startswith(d + '/') for p in index):
            bad.append(f'{d}/: not linked from {INDEX}')
    return bad


def git(*args):
    return subprocess.run(('git',) + args, capture_output=True, check=True).stdout.decode('utf-8', 'replace')


def test():
    tops = {'docs', 'kernel', 'tools'}
    text = ('[a](AD1.md#x) [b](../README.md) [c](https://x/y.md) [d](#top) `kernel/src/cpu.rs:12`, '
            '`Kernel/KMain.HC:216` `tools/scripts/test_*.py` `docs/screenshots/` `cargo` `target/kernel.map`')
    assert refs('docs/README.md', text, tops) == (
        {'docs/AD1.md', 'README.md'}, {'kernel/src/cpu.rs', 'docs/screenshots'})
    tree = {'CLAUDE.md': '[s](.claude/skills/a/SKILL.md) `kernel/src/cpu.rs` `extracted/TempleOS/`',
            'docs/README.md': '[one](One.md) [shots](screenshots/README.md)', 'docs/One.md': '[r](README.md)',
            'docs/screenshots/README.md': '', '.claude/skills/a/SKILL.md': '`docs/One.md`', 'kernel/src/cpu.rs': ''}
    assert check(set(tree), tree.get, set(tree)) == []
    tree.update({'docs/Two.md': '[gone](Gone.md)', 'docs/art/x.svg': '', '.claude/skills/b/SKILL.md': '`kernel/no.rs`'})
    assert check(set(tree), tree.get, set(tree) - {'docs/Two.md', 'docs/art/x.svg'}) == [
        '.claude/skills/b/SKILL.md: kernel/no.rs does not exist', 'docs/Two.md: docs/Gone.md does not exist',
        '.claude/skills/b/SKILL.md: not linked from CLAUDE.md', 'docs/Two.md: not linked from docs/README.md',
        'docs/Two.md: not tracked, stage it with git add -f', 'docs/art/: not linked from docs/README.md']
    print('ok')
    return 0


def main(args):
    if args == ['--test']:
        return test()
    if len(args) == 2 and args[0] == '--rev':
        files = set(git('ls-tree', '-r', '--name-only', args[1]).splitlines())
        bad = check(files, lambda f: git('show', f'{args[1]}:{f}'))
    elif not args:
        os.chdir(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
        files = set()
        for base, subdirs, names in os.walk('.'):
            base = base.replace(os.sep, '/')[2:]
            subdirs[:] = [d for d in subdirs if not posixpath.join(base, d, '').startswith(LOCAL)]
            files.update(posixpath.join(base, n) for n in names)
        bad = check(files, lambda f: open(f, encoding='utf-8', errors='replace').read(),
                    set(git('ls-files').splitlines()))
    else:
        sys.exit(__doc__)
    print('\n'.join(bad) or 'ok: every document is indexed and every reference exists')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
