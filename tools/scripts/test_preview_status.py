"""Offline checks for the read-only Eve preview report."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from preview_status import report


def main():
    rows = list(report({'name': 'Phase 12', 'doneWhen': 'recovery'},
                       {485: 'history', 381: 'directories', 65: 'integration'},
                       [{'number': 542, 'title': 'Smoke', 'body': 'Refs #65 and #65'},
                        {'number': 544, 'title': 'Other', 'body': None}],
                       '| Fixture regression | Passed with Run.TXT and debug network |\n'
                       '| Live bridge (Claude) | Recorded on abc123 |\n'))
    assert rows[:2] == ['Ledger milestone: Phase 12', 'Exit condition: recovery']
    assert rows.index('  #381 directories') < rows.index('  #485 history')
    assert '  #542 Smoke (#65)' in rows and '  #544 Other (no issue references)' in rows
    assert '  Fixture regression: Passed with Run.TXT and debug network' in rows
    assert '  Live bridge (Claude): Recorded on abc123' in rows
    assert '  Live bridge (Codex): Pending evidence.' in rows
    assert '  Release qualification: Pending evidence.' in rows
    empty = list(report({}, {}, [], 'On 2026-12-12 the test passed.'))
    assert 'Ledger milestone: unavailable' in empty
    assert '  Release qualification: Pending evidence.' in empty
    assert any('Verify merged evidence' in row for row in empty)
    print('ok')


if __name__ == '__main__':
    main()
