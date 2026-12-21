"""Show, switch and resolve the coordinator fleet's model set (Codex or Claude).

The sets are the source of Fast path item 19 in docs/Coordination-Policy.md.
The active set is the ledger's `fleetProfile` record, written under the dispatch lock.
"""
import argparse
import json
import os
import sys
import tempfile
import uuid
from datetime import datetime, timezone
from pathlib import Path

LEDGER = Path.home() / '.codex/t3-coordination/templeos-rs/ledger.json'
ROLES = ('coordinator', 'implementer', 'reviewer')
_STANDARD = {'serviceTier': 'default'}  # T3's explicit Standard overrides a local Fast preference.
SETS = {
    'codex': {
        'coordinator': ('codex', 'gpt-6.2-sol', {'reasoningEffort': 'medium', **_STANDARD}),
        'discovery': ('codex', 'gpt-6.1-terra', {'reasoningEffort': 'medium', **_STANDARD}),
        'investigation': ('codex', 'gpt-6.2-sol', {'reasoningEffort': 'high', **_STANDARD}),
        'monitoring': ('codex', 'gpt-6.1-terra', {'reasoningEffort': 'low', **_STANDARD}),
        'implementer': ('codex', 'gpt-6.3-astra', {'reasoningEffort': 'medium', **_STANDARD}),
        'reviewer': ('codex', 'gpt-6.2-sol', {'reasoningEffort': 'high', **_STANDARD}),
    },
    'claude': {
        # Sonnet 5.6 has no fastMode option; Opus keeps it off.
        'coordinator': ('claudeAgent', 'claude-sonnet-5-6', {'effort': 'medium'}),
        'implementer': ('claudeAgent', 'claude-opus-5-6', {'effort': 'medium', 'fastMode': False}),
        'reviewer': ('claudeAgent', 'claude-sonnet-5-6', {'effort': 'high'}),
    },
}
DEFAULT_SET = 'claude'  # item 19 before the first switch
LOCK_OWNER = 'fleet_profile.py'


def resolve(name, role):
    instance, model, options = SETS[name][role]
    return {'providerInstanceId': instance, 'model': model, 'options': dict(options)}


def read(ledger):
    return json.loads(ledger.read_text(encoding='utf-8-sig'))


def active(data):
    record = data.get('fleetProfile') or {}
    name = record.get('set', DEFAULT_SET) if isinstance(record, dict) else None
    if name not in SETS:
        raise SystemExit(f'ledger fleetProfile is invalid: {record!r}; rerun set codex|claude')
    return name, record


def write_locked(ledger, change, name=LOCK_OWNER):
    """Apply change(data) to the ledger under the coordinator's dispatch lock. change returning False writes nothing."""
    lock = ledger.parent / 'dispatch.lock'
    owner = f'{name}:{os.getpid()}:{uuid.uuid4().hex}'
    try:
        stream = lock.open('x', encoding='utf-8')
    except FileExistsError:
        raise SystemExit('BUSY: the dispatch lock is held; retry after the coordinator releases it')
    tmp = None
    try:
        with stream:
            json.dump({'owner': owner, 'created_at': now()}, stream)
        data = read(ledger)
        if change(data) is False:
            return
        fd, tmp = tempfile.mkstemp(dir=ledger.parent, prefix='.ledger-', suffix='.json')
        with os.fdopen(fd, 'w', encoding='utf-8', newline='\n') as out:
            json.dump(data, out, indent=2, ensure_ascii=False)
            out.write('\n')
            out.flush()
            os.fsync(out.fileno())
        os.replace(tmp, ledger)
        tmp = None
    finally:
        if tmp:
            Path(tmp).unlink(missing_ok=True)
        try:
            held = json.loads(lock.read_text(encoding='utf-8')).get('owner')
        except (OSError, ValueError):
            held = owner  # our own lock with a half-written body
        if held == owner:
            lock.unlink(missing_ok=True)


def now():
    return datetime.now(timezone.utc).isoformat()


def set_profile(ledger, name, apply_now):
    def change(data):
        old, record = active(data)
        roles = {role: resolve(name, role) for role in SETS[name]}
        if old == name and not apply_now and record:
            if name != 'codex':
                return False
            record['roles'] = roles  # Refresh settings without resetting pending work.
        else:
            data['fleetProfile'] = {
                'set': name, 'since': now(), 'by': 'user', 'applyNow': apply_now,
                'previous': old, 'pending': ['coordinator', 'owners'], 'roles': roles,
            }
        coordinator = roles['coordinator']
        data['requestedCoordinatorModel'] = {'instanceId': coordinator['providerInstanceId'],
                                             'model': coordinator['model'], 'options': coordinator['options']}
        # modelPolicy held the single item 19 table; leave a pointer so no stale copy is read.
        if 'modelPolicy' in data and data['modelPolicy'].get('see') != 'fleetProfile':
            data['modelPolicy'] = {'see': 'fleetProfile', 'superseded': data['modelPolicy']}
    write_locked(ledger, change)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ledger', type=Path, default=LEDGER)
    parser.add_argument('--self-test', action='store_true')
    sub = parser.add_subparsers(dest='command')
    sub.add_parser('show')
    s = sub.add_parser('set')
    s.add_argument('name', choices=sorted(SETS))
    s.add_argument('--now', action='store_true', help='roll threads over at their next safe boundary')
    r = sub.add_parser('resolve')
    r.add_argument('role', choices=sorted(SETS['codex']))
    r.add_argument('--set', dest='name', choices=sorted(SETS), help='default: the active set')
    args = parser.parse_args(argv)
    if args.self_test:
        return selftest()
    if args.command is None:
        parser.error('choose show, set or resolve')
    if not args.ledger.exists() and not (args.command == 'resolve' and args.name):
        raise SystemExit(f'no ledger at {args.ledger}')
    if args.command == 'set':
        set_profile(args.ledger, args.name, args.now)
    name, record = active(read(args.ledger)) if args.ledger.exists() else (args.name, {})
    if args.command == 'resolve':
        if args.role not in SETS[args.name or name]:
            parser.error(f'{args.role} is only available for codex')
        print(json.dumps(resolve(args.name or name, args.role)))
        return 0
    print(f"active: {name} since {record.get('since', 'item 19 default')}"
          f" by {record.get('by', '-')}; applyNow: {record.get('applyNow', False)};"
          f" pending: {record.get('pending', [])}")
    for role in SETS[name]:
        print(f'  {role}: {json.dumps(resolve(name, role))}')
    return 0


def selftest():
    bad = []
    with tempfile.TemporaryDirectory(prefix='tos-fleet-') as tmp:
        ledger = Path(tmp) / 'ledger.json'
        ledger.write_bytes(b'\xef\xbb\xbf' + json.dumps({'tasks': {}, 'modelPolicy': {'x': 1}}).encode())
        if active(read(ledger))[0] != 'claude':
            bad.append('a ledger without fleetProfile is not the claude default')
        set_profile(ledger, 'codex', True)
        data = read(ledger)
        if data['fleetProfile']['set'] != 'codex' or not data['fleetProfile']['pending']:
            bad.append('set codex --now is not recorded with pending threads')
        if data['modelPolicy'] != {'see': 'fleetProfile', 'superseded': {'x': 1}} or data['tasks'] != {}:
            bad.append('other ledger fields changed')
        if resolve('codex', 'coordinator') != {'providerInstanceId': 'codex', 'model': 'gpt-6.2-sol',
                                               'options': {'reasoningEffort': 'medium', 'serviceTier': 'default'}}:
            bad.append('codex coordinator resolves wrongly')
        if resolve('claude', 'reviewer') != {'providerInstanceId': 'claudeAgent', 'model': 'claude-sonnet-5-6',
                                             'options': {'effort': 'high'}}:
            bad.append('claude reviewer resolves wrongly')
        for role, model, effort in [('discovery', 'gpt-6.1-terra', 'medium'),
                                    ('monitoring', 'gpt-6.1-terra', 'low'),
                                    ('investigation', 'gpt-6.2-sol', 'high'),
                                    ('reviewer', 'gpt-6.2-sol', 'high'),
                                    ('implementer', 'gpt-6.3-astra', 'medium')]:
            if SETS['codex'][role] != ('codex', model, {'reasoningEffort': effort, 'serviceTier': 'default'}):
                bad.append(f'wrong codex selection for {role}')
        data['fleetProfile']['roles'] = {}
        data['fleetProfile']['pending'] = ['owners']
        data['requestedCoordinatorModel'] = {}
        ledger.write_text(json.dumps(data), encoding='utf-8')
        set_profile(ledger, 'codex', False)
        refreshed = read(ledger)
        if (refreshed['fleetProfile']['pending'] != ['owners']
                or refreshed['fleetProfile']['roles'] != {r: resolve('codex', r) for r in SETS['codex']}
                or refreshed['requestedCoordinatorModel']['options'] != resolve('codex', 'coordinator')['options']):
            bad.append('stale codex profile did not refresh in place')
        if not read(ledger)['fleetProfile']['applyNow']:
            bad.append('re-setting the active set drops a pending --now switch')
        if read(ledger)['requestedCoordinatorModel']['model'] != 'gpt-6.2-sol':
            bad.append('requestedCoordinatorModel does not follow the set')
        try:
            write_locked(ledger, lambda data: 1 / 0)
            bad.append('a failing change is swallowed')
        except ZeroDivisionError:
            pass
        if (Path(tmp) / 'dispatch.lock').exists() or list(Path(tmp).glob('.ledger-*')):
            bad.append('the dispatch lock or a temporary ledger is left behind')
        try:
            active({'fleetProfile': {'set': 'gemini'}})
            bad.append('an invalid fleetProfile is accepted')
        except SystemExit:
            pass
        set_profile(ledger, 'claude', False)
        if read(ledger)['fleetProfile']['roles'] != {r: resolve('claude', r) for r in ROLES}:
            bad.append('codex assignments leaked into claude')
        (Path(tmp) / 'dispatch.lock').write_text('{}')
        try:
            set_profile(ledger, 'codex', False)
            bad.append('a held dispatch lock is ignored')
        except SystemExit:
            pass
        if read(ledger)['fleetProfile']['set'] != 'claude':
            bad.append('a refused set changed the ledger')
        for argv in (['set', 'gemini'], ['resolve', 'owner'], ['resolve', 'discovery', '--set', 'claude']):
            try:
                main(['--ledger', str(ledger), *argv])
                bad.append(f'{argv} is accepted')
            except SystemExit:
                pass
        try:
            main(['--ledger', str(Path(tmp) / 'missing.json'), 'show'])
            bad.append('a missing ledger is accepted')
        except SystemExit:
            pass
    for line in bad:
        print('FAIL:', line)
    print('fleet_profile self-test:', 'failed' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
