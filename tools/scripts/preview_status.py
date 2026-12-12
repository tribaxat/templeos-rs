"""Read the Eve preview state without dispatching work or changing the ledger."""
import argparse
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[2]
LEDGER = Path.home() / '.codex/t3-coordination/templeos-rs/ledger.json'
GROUPS = {
    '13A product': (65, 543),
    '13B image': (490, 492, 493, 494, 495),
    '13C terminal (D27 order)': (484, 381, 485, 486, 386),
    '13C desktop': (364, 365, 366, 382, 383, 379, 380, 387, 378),
    'Reliability follow-ups': (214, 521, 233),
    'Hardware (separate approval)': (31, 497, 66),
}


def qualification(record):
    """Only explicit qualification rows count. Never infer release status from a passing log."""
    rows = {}
    for line in record.splitlines():
        if line.startswith('| '):
            name, _, result = line.strip('| ').partition(' | ')
            if result and (name in ('Fixture regression', 'Release qualification')
                           or name.startswith('Live bridge (')):
                rows[name] = result
    for name in ('Fixture regression', 'Release qualification', 'Live bridge (Claude)', 'Live bridge (Codex)'):
        rows.setdefault(name, 'Pending evidence.')
    return [f'  {name}: {result}' for name, result in rows.items()]


def report(milestone, issues, prs, record):
    yield 'Ledger milestone: ' + milestone.get('name', 'unavailable')
    yield 'Exit condition: ' + milestone.get('doneWhen', 'unknown')
    yield 'AD20 evidence from docs/AD20-Product.md in this checkout:'
    yield from qualification(record)
    yield 'Open work by checkpoint (issue closure alone does not prove acceptance):'
    for name, numbers in GROUPS.items():
        yield name
        rows = [f'  #{n} {issues[n]}' for n in numbers if n in issues]
        yield from (rows or ['  No listed issues open. Verify merged evidence.'])
    yield 'Open PRs and issue references:'
    for pr in prs:
        refs = sorted(set(re.findall(r'#\d+\b', pr['title'] + ' ' + (pr['body'] or ''))))
        yield f"  #{pr['number']} {pr['title']} ({', '.join(refs) or 'no issue references'})"
    yield 'Check live bridge approvals separately. Hardware validation waits for user authorization.'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ledger', type=Path, default=LEDGER)
    args = parser.parse_args()
    try:
        milestone = (json.loads(args.ledger.read_text(encoding='utf-8-sig'))['milestone']
                     if args.ledger.exists() else {})
        # GitHub's issues endpoint includes PRs. Read all pages in a single snapshot.
        pages = json.loads(subprocess.check_output(
            ['gh', 'api', '--paginate', '--slurp', 'repos/{owner}/{repo}/issues?state=open&per_page=100'],
            cwd=ROOT, encoding='utf-8'))
        items = [row for page in pages for row in page]
        issues = {i['number']: i['title'] for i in items if 'pull_request' not in i}
        prs = [i for i in items if 'pull_request' in i]
        record = (ROOT / 'docs/AD20-Product.md').read_text(encoding='utf-8')
        for line in report(milestone, issues, prs, record):
            print(line)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == '__main__':
    main()
