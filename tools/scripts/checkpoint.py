"""Write and read per-thread coordination checkpoints (FA1, issue #710).

Each owner, reviewer and the coordinator rewrites checkpoints/<thread>.json next to the
coordinator ledger after each commit, gate result, review result and pull request event.
A rollover gives the fresh session the checkpoint path, so the outgoing session writes nothing.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

DIR = Path.home() / '.codex/t3-coordination/templeos-rs/checkpoints'
SCHEMA = 1
MAX_BYTES = 64 * 1024
ROLES = ('coordinator', 'implementer', 'reviewer')
THREAD = re.compile(r'[A-Za-z0-9][A-Za-z0-9._-]{0,127}')
SHA = re.compile(r'[0-9a-f]{7,64}')
# Optional record fields and their types; the writer sets schema, role, thread and updatedAtUtc.
FIELDS = {'issue': int, 'worktree': str, 'branch': str, 'head': str, 'pr': int, 'prHead': str,
          'gates': list, 'lane': str, 'cargo': str, 'review': str, 'next': str}
GATE = {'command': str, 'inputsHead': str, 'result': str, 'log': str}


class CheckpointError(Exception):
    pass


def path_for(directory, thread):
    if not THREAD.fullmatch(thread):
        raise CheckpointError(f'invalid thread id {thread!r}')
    return directory / f'{thread}.json'


def check_fields(record, spec, where):
    for key, value in record.items():
        if key not in spec:
            raise CheckpointError(f'{where}: unknown field {key!r}')
        kind = spec[key]
        if value is not None and (not isinstance(value, kind) or isinstance(value, bool)):
            raise CheckpointError(f'{where}: {key} must be {kind.__name__} or null')


def validate(record):
    """Check a full record as stored; raise CheckpointError on any problem."""
    if not isinstance(record, dict):
        raise CheckpointError('checkpoint is not a JSON object')
    if record.get('schema') != SCHEMA:
        raise CheckpointError(f"unknown schema version {record.get('schema')!r} (expected {SCHEMA})")
    if record.get('role') not in ROLES:
        raise CheckpointError(f"role must be one of {', '.join(ROLES)}")
    if not isinstance(record.get('thread'), str) or not THREAD.fullmatch(record['thread']):
        raise CheckpointError('thread is missing or invalid')
    if not isinstance(record.get('updatedAtUtc'), str):
        raise CheckpointError('updatedAtUtc is missing')
    body = {k: v for k, v in record.items() if k not in ('schema', 'role', 'thread', 'updatedAtUtc')}
    check_fields(body, FIELDS, 'checkpoint')
    if not body.get('next'):
        raise CheckpointError('next (the next action) is required')
    for key in ('head', 'prHead'):
        if body.get(key) is not None and not SHA.fullmatch(body[key]):
            raise CheckpointError(f'{key} is not a hex commit id')
    for i, gate in enumerate(body.get('gates') or []):
        if not isinstance(gate, dict):
            raise CheckpointError(f'gates[{i}] is not an object')
        check_fields(gate, GATE, f'gates[{i}]')
        if not gate.get('command') or not gate.get('result'):
            raise CheckpointError(f'gates[{i}] needs command and result')
    return record


def write(directory, role, thread, fields):
    """Validate fields and atomically replace the thread's checkpoint; return its path."""
    if not isinstance(fields, dict):
        raise CheckpointError('input is not a JSON object')
    for key in ('role', 'thread'):
        if key in fields and fields[key] != {'role': role, 'thread': thread}[key]:
            raise CheckpointError(f'input {key} {fields[key]!r} differs from the argument')
    record = {k: v for k, v in fields.items() if k not in ('role', 'thread', 'schema', 'updatedAtUtc')}
    record = {'schema': SCHEMA, 'role': role, 'thread': thread, **record,
              'updatedAtUtc': datetime.now(timezone.utc).isoformat()}
    validate(record)
    data = (json.dumps(record, indent=2, ensure_ascii=False) + '\n').encode('utf-8')
    if len(data) > MAX_BYTES:
        raise CheckpointError(f'checkpoint is {len(data)} bytes; the limit is {MAX_BYTES}')
    target = path_for(directory, thread)
    directory.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=directory, prefix=f'.{thread}-', suffix='.tmp')
    try:
        with os.fdopen(fd, 'wb') as out:
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
        os.replace(tmp, target)
        tmp = None
    finally:
        if tmp:
            Path(tmp).unlink(missing_ok=True)
    return target


def load(path):
    try:
        size = path.stat().st_size
    except FileNotFoundError:
        raise CheckpointError(f'no checkpoint at {path}')
    if size > MAX_BYTES:
        raise CheckpointError(f'{path} is {size} bytes; the limit is {MAX_BYTES}')
    try:
        record = json.loads(path.read_text(encoding='utf-8'))
    except (UnicodeDecodeError, ValueError) as err:
        raise CheckpointError(f'{path} is not valid JSON: {err}')
    return validate(record)


def git(worktree, *args):
    run = subprocess.run(['git', '-C', str(worktree), *args], capture_output=True, text=True)
    return run.stdout.strip() if run.returncode == 0 else None


def verify(record):
    """Compare the record with its worktree; return a list of mismatches (empty when it agrees)."""
    worktree = record.get('worktree')
    if not worktree:
        return ['no worktree recorded']
    if not Path(worktree).is_dir():
        return [f'worktree {worktree} is missing']
    problems = []
    head = git(worktree, 'rev-parse', 'HEAD')
    if head is None:
        problems.append(f'git rev-parse HEAD failed in {worktree}')
    elif record.get('head') is None or not head.startswith(record['head']):
        problems.append(f"head: recorded {record.get('head')}, worktree {head}")
    branch = git(worktree, 'rev-parse', '--abbrev-ref', 'HEAD')
    if record.get('branch') and branch != record['branch']:
        problems.append(f"branch: recorded {record['branch']}, worktree {branch}")
    return problems


def summary(record):
    lines = [f"{record['role']} {record['thread']} (updated {record['updatedAtUtc']})"]
    for key in ('issue', 'worktree', 'branch', 'head', 'pr', 'prHead', 'lane', 'cargo', 'review'):
        if record.get(key) is not None:
            lines.append(f'  {key}: {record[key]}')
    for gate in record.get('gates') or []:
        extra = ''.join(f', {k} {gate[k]}' for k in ('inputsHead', 'log') if gate.get(k))
        lines.append(f"  gate: {gate['command']} -> {gate['result']}{extra}")
    lines.append(f"  next: {record['next']}")
    return '\n'.join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--dir', type=Path, default=DIR, help='checkpoint directory (default: next to the ledger)')
    sub = parser.add_subparsers(dest='command', required=True)
    w = sub.add_parser('write', help='replace a thread checkpoint')
    w.add_argument('role', choices=ROLES)
    w.add_argument('thread')
    w.add_argument('--json', required=True, metavar='FILE|-', help='record fields as a JSON object')
    r = sub.add_parser('read', help='print a checkpoint')
    r.add_argument('thread', help='thread id, or the path of a .json checkpoint')
    r.add_argument('--verify', action='store_true', help='compare head and branch with the worktree')
    r.add_argument('--raw', action='store_true', help='print the stored JSON')
    args = parser.parse_args(argv)
    try:
        if args.command == 'write':
            text = sys.stdin.read() if args.json == '-' else Path(args.json).read_text(encoding='utf-8')
            try:
                fields = json.loads(text)
            except ValueError as err:
                raise CheckpointError(f'input is not valid JSON: {err}')
            print(write(args.dir, args.role, args.thread, fields))
            return 0
        given = Path(args.thread)
        record = load(given if given.suffix == '.json' else path_for(args.dir, args.thread))
        print(json.dumps(record, indent=2, ensure_ascii=False) if args.raw else summary(record))
        if args.verify:
            problems = verify(record)
            for line in problems:
                print('MISMATCH:', line)
            if problems:
                return 1
            print('verified: worktree matches the checkpoint')
        return 0
    except (CheckpointError, OSError) as err:
        print(f'checkpoint: {err}', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
