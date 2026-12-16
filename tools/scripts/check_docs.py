"""Checks that every document can be found from an index and that the guides name paths that exist.

Usage: py -I tools/scripts/check_docs.py            the working tree
       py -I tools/scripts/check_docs.py --rev REV  a commit, read from git (the merge hook's mode)
       py -I tools/scripts/check_docs.py --test     self-check, no git
       py -I tools/scripts/check_docs.py --rules PATH...  list matching instructions from the root
       py -I tools/scripts/check_docs.py --guides PATH...  include parent guides and linked guides
       py -I tools/scripts/check_docs.py --audit-rules    report HEAD coverage and overlap

It exits 1 and lists each problem when
- a decision or desktop task ID occurs twice, or an indexed AD task is absent;
- a docs/*.md file or a directory of docs/ is not linked from docs/README.md;
- a shared skill lacks a Claude command, either guide omits its skill, or the entry links elsewhere;
- a relative link in a guide or any Markdown file under docs/ leads nowhere;
- a guide names, in backticks, a repository path that does not exist;
- (working tree only) a document, skill or instruction file is not tracked: docs/ is in a local
  exclude list, so a new document needs `git add -f`.

The guides are the files agents are sent to first: every CLAUDE.md, AGENTS.md and SKILL.md, README.md, and
the files of docs/ that GUIDES names. Paths that exist only on the working machine (LOCAL) are not checked.
"""
import os
from pathlib import Path
import posixpath
import re
import subprocess
import sys

LOCAL = ('extracted/', 'vm/', 'target/', 'tools/ree/', '.codegraph/', '.git/', '.codex/config.toml/')
GUIDES = re.compile(r'(^|/)(CLAUDE|AGENTS|SKILL)\.md$|^(?:\.github/)?README\.md$'
                    r'|^docs/(README|Layout|Decision-Index|Coordination-Policy|Distribution)\.md$')
RULES = '.claude/rules/'
INDEX = 'docs/README.md'
LINK = re.compile(r'\]\(([^)\s]+)\)')
TICK = re.compile(r'`([^`\s]+)`')


def rule_patterns(text):
    """The project's YAML subset: quoted paths with optional **/ and a final *.ext."""
    header, end, body = text.partition('\n---\n')
    if not end or not header.startswith('---\npaths:\n') or not body.strip():
        raise ValueError('expected paths frontmatter and instructions')
    patterns = {}
    for line in header.splitlines()[2:]:
        match = re.fullmatch(r'  - "((?:[\w-]+/)*)(\*\*/)?((?:\w[\w-]*|\*(?=\.))(?:\.[\w-]+)*)"', line)
        if not match:
            raise ValueError(f'invalid path: {line}')
        prefix, recursive, leaf = match.groups()
        glob = prefix + (recursive or '') + leaf
        if glob in patterns:
            raise ValueError(f'repeated path: {glob}')
        start = re.escape(prefix) + (r'(?:[^/]+/)*' if recursive else '')
        patterns[glob] = re.compile(start + re.escape(leaf).replace(r'\*', '[^/]*'))
    if not patterns:
        raise ValueError('empty paths')
    return patterns


def audit_rules():
    """Keep the rollover check small by reading only committed rule blobs."""
    files = git('ls-tree', '-r', '--name-only', 'HEAD').splitlines()
    owners = {}
    for path in files:
        if not path.startswith(RULES) or not path.endswith('.md'):
            continue
        patterns = rule_patterns(git('show', 'HEAD:' + path))
        matches = set()
        for glob, rx in patterns.items():
            hits = set(filter(rx.fullmatch, files))
            if not hits:
                print(f'review {path}: no match for {glob}')
            matches.update(hits)
        print(f'{path}: {len(matches)} matches')
        if len(matches) * 20 > len(files):
            print(f'review {path}: covers over 5% of tracked files')
        for name in sorted(matches):
            previous = owners.setdefault(name, path)
            if previous != path:
                print(f'review overlap: {previous} and {path} on {name}')


def rules_for(paths, guides=False):
    """Resolve intended repository paths, including files not yet created."""
    inputs = [p.replace('\\', '/') for p in paths]
    if guides and any('..' in p.split('/') for p in inputs):
        raise ValueError('use direct paths without parent traversal')
    names = [posixpath.normpath(p) for p in inputs]
    if any(p in ('.', '..') or p.startswith(('/', '../')) or ':' in p for p in names):
        raise ValueError('use repository-relative file paths')
    root = Path.cwd()

    def local(path):
        resolved = path.resolve()
        if not resolved.is_relative_to(root):
            raise ValueError(f'outside checkout: {path}')
        if guides and resolved != root / path:
            raise ValueError(f'use the direct checkout path for {path}')
        return path

    if not local(Path(RULES)).is_dir() or not local(Path('AGENTS.md')).is_file():
        raise ValueError('run from the repository root with .claude/rules present')
    routes = {}
    if guides:
        names = sorted(set(names))
        registered = set(LINK.findall(Path('AGENTS.md').read_text(encoding='utf-8')))

        def parents(target, reason):
            for folder in reversed(local(target).parents):
                guide = local(folder / 'AGENTS.md')
                adapter = local(folder / 'CLAUDE.md')
                if guide in routes:
                    continue
                if (folder != Path('.') and guide.as_posix() not in registered
                        and not guide.exists() and not adapter.exists()):
                    continue
                if not guide.is_file() or not adapter.is_file():
                    raise ValueError(f'missing guide pair in {folder}')
                content = adapter.read_text(encoding='utf-8').strip()
                if '@AGENTS.md' not in content.splitlines():
                    raise ValueError(f'missing @AGENTS.md in {adapter}')
                routes[guide] = reason
                routes[adapter] = 'import only' if content == '@AGENTS.md' else 'host instructions'

        for name in names:
            parents(Path(name), name)
    for path in sorted(Path(RULES).rglob('*.md')):
        text = local(path).read_text(encoding='utf-8')
        patterns = rule_patterns(text)
        match = next((name for name in names if any(rx.fullmatch(name) for rx in patterns.values())), None)
        if match is None:
            continue
        routes[path] = match
        if guides:
            for link in LINK.findall(text):
                dest = link.split('#')[0]
                if '://' in dest or Path(dest).name not in ('AGENTS.md', 'CLAUDE.md'):
                    continue
                guide = Path(os.path.normpath(path.parent / dest))
                if guide.anchor or '..' in guide.parts or not local(guide).is_file():
                    raise ValueError(f'invalid guide link in {path}: {dest}')
                parents(guide, path.as_posix())
    return [p.as_posix() + (f'  ({reason})' if guides else '') for p, reason in routes.items()]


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
    targets = files if tracked is None else files & tracked
    for f in sorted(files):
        rule = f.startswith(RULES) and f.endswith('.md')
        guide = rule or bool(GUIDES.search(f))
        if not (guide or (f.startswith('docs/') and f.endswith('.md'))) or (f + '/').startswith(LOCAL):
            continue
        text = read(f)
        if rule:
            try:
                for glob, rx in rule_patterns(text).items():
                    if not any(map(rx.fullmatch, targets)):
                        bad.append(f'{f}: no tracked match for {glob}')
            except ValueError as error:
                bad.append(f'{f}: {error}')
        links, cited = refs(f, text, tops)
        if f.startswith('.agents/skills/') and f.endswith('/SKILL.md'):
            name = posixpath.basename(posixpath.dirname(f))
            shared = '.claude/skills/' + name.removeprefix('templeos-') + '/SKILL.md'
            if shared not in links:
                bad.append(f'{f}: must link to {shared}')
            if not name.startswith('templeos-'):
                canonical = f'.agents/skills/templeos-{name}/SKILL.md'
                if canonical not in links:
                    bad.append(f'{f}: alias must link to {canonical}')
            header, end, _ = text.partition('\n---\n')
            if (not end or not header.startswith('---\n') or f'name: {name}' not in header.splitlines()
                    or not re.search(r'^description: \S', header, re.M)):
                bad.append(f'{f}: expected matching name and description in frontmatter')
        if f.endswith('CLAUDE.md') and 'AGENTS.md' in files and '@AGENTS.md' not in text.splitlines():
            bad.append(f'{f}: missing @AGENTS.md import')
        linked[f] = links
        for p in sorted(links | (cited if guide else set())):
            if p not in files and p not in dirs and not (p + '/').startswith(LOCAL):
                bad.append(f'{f}: {p} does not exist')
    index = linked.get(INDEX)
    if any(f.startswith(RULES) and f.endswith('.md') for f in files):
        for root in ('CLAUDE.md', 'AGENTS.md'):
            if root not in files or 'check_docs.py --rules' not in read(root):
                bad.append(f'{root}: missing path rule lookup')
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
            elif entry not in linked[f]:
                bad.append(f'{f}: must link to {entry}')
        if f.startswith('.agents/skills/') and f.endswith('/SKILL.md') and f not in linked.get('AGENTS.md', ()):
            bad.append(f'{f}: not linked from AGENTS.md')
        if f.endswith('/AGENTS.md'):
            adapter = posixpath.join(posixpath.dirname(f), 'CLAUDE.md')
            if adapter not in files or f not in linked.get('AGENTS.md', ()):
                bad.append(f'{f}: missing Claude import file or root guide link')
        if f.endswith('/CLAUDE.md'):
            local = posixpath.join(posixpath.dirname(f), 'AGENTS.md')
            if f not in linked.get(local, ()) or f not in linked.get('AGENTS.md', ()):
                bad.append(f'{f}: link from both AGENTS.md and {local}')
        if tracked is not None and f.endswith('.md') and (f.startswith(('docs/', RULES)) or GUIDES.search(f)) and f not in tracked:
            bad.append(f'{f}: not tracked, stage it with git add -f')
    for d in sorted(dirs):
        if re.fullmatch(r'docs/[^/]+', d) and not any((p + '/').startswith(d + '/') for p in index):
            bad.append(f'{d}/: not linked from {INDEX}')
    return bad


def git(*args):
    return subprocess.run(('git',) + args, capture_output=True, check=True).stdout.decode('utf-8', 'replace')


def test_guides(rule):
    import tempfile
    previous = Path.cwd()
    with tempfile.TemporaryDirectory() as tmp:
        try:
            os.chdir(tmp)
            Path(RULES).mkdir(parents=True)
            for folder in map(Path, ('.', 'src', 'src/sub', 'api')):
                folder.mkdir(exist_ok=True)
                (folder / 'AGENTS.md').write_text('[sub](src/sub/AGENTS.md)', encoding='utf-8')
                (folder / 'CLAUDE.md').write_text('@AGENTS.md', encoding='utf-8')
            path = Path(RULES) / 'abi.md'
            path.write_text(rule + ' [api](../../api/AGENTS.md)', encoding='utf-8')
            targets = ['src/sub/new.rs', r'src\sub\new.rs', 'other.py']
            assert rules_for(targets) == [path.as_posix()]
            assert rules_for(['other.py']) == []
            result = rules_for(targets, True)
            assert result == rules_for(targets[::-1], True)
            assert [line.split()[0] for line in result] == [
                'AGENTS.md', 'CLAUDE.md', 'src/AGENTS.md', 'src/CLAUDE.md',
                'src/sub/AGENTS.md', 'src/sub/CLAUDE.md', path.as_posix(),
                'api/AGENTS.md', 'api/CLAUDE.md']

            def invalid(name):
                try:
                    rules_for([name], True)
                except ValueError:
                    return
                raise AssertionError(name)

            for name in ('../outside', '/outside', r'C:\outside'):
                invalid(name)
            invalid('src/alias/../new.rs')
            assert rules_for(['src/sub/../new.rs']) == [path.as_posix()]
            try:
                Path('escape').symlink_to(previous, target_is_directory=True)
            except OSError:  # Windows may require Developer Mode.
                pass
            else:
                invalid('escape/file')
                Path('alias').symlink_to('src/sub', target_is_directory=True)
                invalid('alias/file.rs')
                invalid('escape/../file.rs')
            Path('src/sub/CLAUDE.md').unlink()
            invalid(targets[0])
            Path('src/sub/AGENTS.md').unlink()
            invalid(targets[0])
            path.write_text('broken', encoding='utf-8')
            invalid('other.py')
        finally:
            os.chdir(previous)


def test():
    rule = '---\npaths:\n  - "src/**/*.rs"\n  - "**/Cargo.toml"\n---\nCheck this.'
    rust, cargo = rule_patterns(rule).values()
    test_guides(rule)
    assert rust.fullmatch('src/a.rs') and rust.fullmatch('src/nested/a.rs')
    assert not rust.fullmatch('other/src/a.rs') and not rust.fullmatch('src/a.rs.txt')
    assert cargo.fullmatch('Cargo.toml') and cargo.fullmatch('lib/Cargo.toml')
    for invalid in ('no header', rule.replace('paths:', 'files:'), rule.replace('src/', '../'),
                    rule.replace('src/**/*.rs', '**/*'), rule.replace('Check this.', '')):
        try:
            rule_patterns(invalid)
        except ValueError:
            continue
        raise AssertionError(invalid)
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
    tree['lib/CLAUDE.md'] = '@AGENTS.md'
    tree['CLAUDE.md'] = '@AGENTS.md\n' + tree['CLAUDE.md']
    tree['AGENTS.md'] += ' [guide](lib/AGENTS.md)'
    tree['.claude/skills/a/SKILL.md'] += f' [shared](../../../{entry})'
    tree['lib/AGENTS.md'] = '[rules](CLAUDE.md)'
    assert check(set(tree), tree.get, set(tree)) == []
    sample = {**tree, RULES + 'test.md': rule, 'src/lib.rs': ''}
    assert check(set(sample), sample.get, set(sample)) == [
        '.claude/rules/test.md: no tracked match for **/Cargo.toml',
        'CLAUDE.md: missing path rule lookup', 'AGENTS.md: missing path rule lookup']
    for path in ('CLAUDE.md', 'lib/CLAUDE.md'):
        missing = {**tree, path: ''}
        assert f'{path}: missing @AGENTS.md import' in check(set(missing), missing.__getitem__)
    alias = '.agents/skills/a/SKILL.md'
    aliases = {**tree, alias: tree[entry].replace('name: templeos-a', 'name: a')}
    error = f'{alias}: alias must link to {entry}'
    assert error in check(set(aliases), aliases.__getitem__)
    aliases[alias] += ' [procedure](../templeos-a/SKILL.md)'
    assert error not in check(set(aliases), aliases.__getitem__)
    broken = {**tree, entry: '', 'lib/AGENTS.md': '', 'AGENTS.md': '',
              'docs/screenshots/README.md': '[missing](missing.png)'}
    assert check(set(broken), broken.get, set(tree) - {entry}) == [
        f'{entry}: must link to .claude/skills/a/SKILL.md',
        f'{entry}: expected matching name and description in frontmatter',
        'docs/screenshots/README.md: docs/screenshots/missing.png does not exist',
        f'{entry}: not linked from AGENTS.md', f'{entry}: not tracked, stage it with git add -f',
        'lib/AGENTS.md: missing Claude import file or root guide link',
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
    if args == ['--audit-rules']:
        audit_rules()
        return 0
    if args[:1] in (['--rules'], ['--guides']) and len(args) > 1:
        try:
            for line in rules_for(args[1:], args[0] == '--guides'):
                print(line)
        except (ValueError, OSError, RuntimeError) as error:
            sys.exit(f'incomplete guide lookup: {error}' if args[0] == '--guides' else str(error))
        return 0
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
