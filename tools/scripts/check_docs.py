"""Checks that every document can be found from an index and that the guides name paths that exist.

Usage: py -I tools/scripts/check_docs.py            the working tree
       py -I tools/scripts/check_docs.py --rev REV  a commit, read from git (the merge hook's mode)
       py -I tools/scripts/check_docs.py --test     self-check, no git

It exits 1 and lists each problem when
- a decision or desktop task ID occurs twice, or an indexed AD task is absent;
- a docs/*.md file or a directory of docs/ is not linked from docs/README.md;
- a shared skill lacks a Codex entry, either guide omits its skill, or the entry links elsewhere;
- a relative link in a guide or any Markdown file under docs/ leads nowhere;
- a guide names, in backticks, a repository path that does not exist;
- (working tree only) a document, skill or instruction file is not tracked: docs/ is in a local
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
GUIDES = re.compile(r'(^|/)(CLAUDE|AGENTS|SKILL)\.md$|^(?:\.github/)?README\.md$'
                    r'|^docs/(README|Layout|Decision-Index|Coordination-Policy|Distribution)\.md$')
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


def roadmap(files, read):
    """Catch duplicated rows after a union merge and gaps in the indexed task range."""
    bad = []
    for path, pattern in (
        ('docs/RustPort-Plan.md', r'^\|\s*([DI]\d+)\s*\|'),
        ('docs/Agent-Desktop-Plan.md', r'^- \[[ xX]\] \*\*(AD\d+) —'),
    ):
        if path not in files:
            continue
        seen = {}
        for line, row in enumerate(read(path).splitlines(), 1):
            match = re.match(pattern, row)
            if match:
                key = match[1]
                if key in seen:
                    bad.append(f'{path}:{line}: duplicate {key} (first at line {seen[key]})')
                seen.setdefault(key, line)
        if path == 'docs/Agent-Desktop-Plan.md':
            span = re.search(r'^\| \[Agent-Desktop-Plan\.md\].*?AD1 to AD(\d+)\b', read(INDEX), re.M)
            if not span or len(span[1]) > 4 or int(span[1]) == 0:
                bad.append(f'{INDEX}: invalid or missing desktop task range')
            else:
                expected = {f'AD{i}' for i in range(1, int(span[1]) + 1)}
                for key in sorted(expected - seen.keys()):
                    bad.append(f'{path}: missing {key}')
                for key in sorted(seen.keys() - expected):
                    bad.append(f'{INDEX}: range excludes {key}')
    return bad


def check(files, read, tracked=None):
    """The problems of a tree: `files` is its set of paths and `read` returns the text of one of them."""
    dirs = {p[:i] for p in files for i, c in enumerate(p) if c == '/'}
    tops = {p.split('/')[0] for p in dirs}
    bad, linked = [], {}
    for f in sorted(files):
        guide = bool(GUIDES.search(f))
        if not (guide or (f.startswith('docs/') and f.endswith('.md'))) or (f + '/').startswith(LOCAL):
            continue
        text = read(f)
        links, cited = refs(f, text, tops)
        if f.startswith('.agents/skills/') and f.endswith('/SKILL.md'):
            name = posixpath.basename(posixpath.dirname(f))
            shared = '.claude/skills/' + name.removeprefix('templeos-') + '/SKILL.md'
            if shared not in links:
                bad.append(f'{f}: must link to {shared}')
            header, end, _ = text.partition('\n---\n')
            if (not end or not header.startswith('---\n') or f'name: {name}' not in header.splitlines()
                    or not re.search(r'^description: \S', header, re.M)):
                bad.append(f'{f}: expected matching name and description in frontmatter')
        linked[f] = links
        for p in sorted(links | (cited if guide else set())):
            if p not in files and p not in dirs and not (p + '/').startswith(LOCAL):
                bad.append(f'{f}: {p} does not exist')
    index = linked.get(INDEX)
    if index is None:
        return bad + [f'{INDEX} is missing']
    bad.extend(roadmap(files, read))
    for f in sorted(files):
        if re.fullmatch(r'docs/[^/]+\.md', f) and f != INDEX and f not in index:
            bad.append(f'{f}: not linked from {INDEX}')
        skill = re.fullmatch(r'\.claude/skills/([^/]+)/SKILL\.md', f)
        if skill:
            if f not in linked.get('CLAUDE.md', ()):
                bad.append(f'{f}: not linked from CLAUDE.md')
            entry = f'.agents/skills/templeos-{skill[1]}/SKILL.md'
            if entry not in files:
                bad.append(f'{f}: missing {entry}')
        if f.startswith('.agents/skills/') and f.endswith('/SKILL.md') and f not in linked.get('AGENTS.md', ()):
            bad.append(f'{f}: not linked from AGENTS.md')
        if f.endswith('/CLAUDE.md'):
            local = posixpath.join(posixpath.dirname(f), 'AGENTS.md')
            if f not in linked.get(local, ()) or f not in linked.get('AGENTS.md', ()):
                bad.append(f'{f}: link from both AGENTS.md and {local}')
        if tracked is not None and f.endswith('.md') and (f.startswith('docs/') or GUIDES.search(f)) and f not in tracked:
            bad.append(f'{f}: not tracked, stage it with git add -f')
    for d in sorted(dirs):
        if re.fullmatch(r'docs/[^/]+', d) and not any((p + '/').startswith(d + '/') for p in index):
            bad.append(f'{d}/: not linked from {INDEX}')
    return bad


def git(*args):
    return subprocess.run(('git',) + args, capture_output=True, check=True).stdout.decode('utf-8', 'replace')


def test():
    plan = {INDEX: '| [Agent-Desktop-Plan.md](Agent-Desktop-Plan.md) | AD1 to AD2 |',
            'docs/RustPort-Plan.md': '| D1 | a\n| I1 | b\n| I1 | c',
            'docs/Agent-Desktop-Plan.md': '- [x] **AD1 — a\n- [ ] **AD1 probe — b\n- [ ] **AD3 — c'}
    assert roadmap(plan, plan.get) == [
        'docs/RustPort-Plan.md:3: duplicate I1 (first at line 2)',
        'docs/Agent-Desktop-Plan.md: missing AD2', 'docs/README.md: range excludes AD3']
    plan['docs/Agent-Desktop-Plan.md'] += '\n- [ ] **AD1 — duplicate'
    assert 'duplicate AD1' in roadmap(plan, plan.get)[1]
    tops = {'docs', 'kernel', 'tools'}
    text = ('[a](AD1.md#x) [b](../README.md) [c](https://x/y.md) [d](#top) `kernel/src/cpu.rs:12`, '
            '`Kernel/KMain.HC:216` `tools/scripts/test_*.py` `docs/screenshots/` `cargo` `target/kernel.map`')
    assert refs('docs/README.md', text, tops) == (
        {'docs/AD1.md', 'README.md'}, {'kernel/src/cpu.rs', 'docs/screenshots'})
    tree = {'CLAUDE.md': '[s](.claude/skills/a/SKILL.md) `kernel/src/cpu.rs` `extracted/TempleOS/`',
            'docs/README.md': '[one](One.md) [shots](screenshots/README.md)', 'docs/One.md': '[r](README.md)',
            'docs/screenshots/README.md': '', '.claude/skills/a/SKILL.md': '`docs/One.md`', 'kernel/src/cpu.rs': ''}
    entry = '.agents/skills/templeos-a/SKILL.md'
    tree[entry] = '---\nname: templeos-a\ndescription: Test\n---\n[a](../../../.claude/skills/a/SKILL.md)'
    tree['AGENTS.md'] = f'[a]({entry}) [local](lib/CLAUDE.md)'
    tree['lib/CLAUDE.md'] = ''
    tree['lib/AGENTS.md'] = '[rules](CLAUDE.md)'
    assert check(set(tree), tree.get, set(tree)) == []
    broken = {**tree, entry: '', 'lib/AGENTS.md': '', 'AGENTS.md': '',
              'docs/screenshots/README.md': '[missing](missing.png)'}
    assert check(set(broken), broken.get, set(tree) - {entry}) == [
        f'{entry}: must link to .claude/skills/a/SKILL.md',
        f'{entry}: expected matching name and description in frontmatter',
        'docs/screenshots/README.md: docs/screenshots/missing.png does not exist',
        f'{entry}: not linked from AGENTS.md', f'{entry}: not tracked, stage it with git add -f',
        'lib/CLAUDE.md: link from both AGENTS.md and lib/AGENTS.md']
    tree.update({'docs/Two.md': '[gone](Gone.md)', 'docs/art/x.svg': '', '.claude/skills/b/SKILL.md': '`kernel/no.rs`'})
    assert check(set(tree), tree.get, set(tree) - {'docs/Two.md', 'docs/art/x.svg'}) == [
        '.claude/skills/b/SKILL.md: kernel/no.rs does not exist', 'docs/Two.md: docs/Gone.md does not exist',
        '.claude/skills/b/SKILL.md: not linked from CLAUDE.md',
        '.claude/skills/b/SKILL.md: missing .agents/skills/templeos-b/SKILL.md',
        'docs/Two.md: not linked from docs/README.md',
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
    print('\n'.join(bad) or 'ok: documentation index, references and roadmap IDs')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
