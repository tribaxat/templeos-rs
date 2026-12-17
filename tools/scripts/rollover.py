"""Plan and verify a fresh-context rollover or fleet switch of one T3 thread (FA2, issue #720).

py -I tools/scripts/rollover.py plan THREAD ROLE [--ledger PATH] [--database PATH] [--checkpoints DIR]
py -I tools/scripts/rollover.py verify THREAD ROLE (--request-id ID | --since ISO) [--ledger PATH] [--database PATH]

plan prints the T3 calls to make, in order, as JSON; it exits 1 when the thread is running or has no checkpoint.
verify reads T3's state database read-only and exits 0 pass, 1 fail, 2 pending, 3 unknown. A fresh session is a
new provider thread that starts at the sent run, carries no T3 context handoff and runs the resolved provider and
model; the sent run must complete. Occupancy is reported but does not decide: a turn's only sample is taken at the
end of its run, so a fresh session that worked long can read above the old one. After a fail (a model-only switch,
carried context, the wrong model or a failed run), run plan again for a new send. Reuse a request id only while
verify reports the send as not recorded.
"""
import argparse
import hashlib
import json
import sqlite3
import sys
from contextlib import closing
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import checkpoint
import fleet_profile
import verification

EXIT = {'pass': 0, 'fail': 1, 'pending': 2, 'unknown': 3}
OPEN_RUNS = {'queued', 'starting', 'preparing', 'running'}
FAILED_RUNS = {'failed', 'cancelled', 'interrupted'}


def connect(database):
    """A read-only connection to T3's state database. Raises sqlite3.Error when it cannot be opened."""
    db = sqlite3.connect(Path(database).resolve().as_uri() + '?mode=ro', uri=True)
    db.execute('PRAGMA query_only=ON')
    return db


def used_tokens(db, provider_thread, last):
    """usedTokens of the first (or last) provider turn of a provider thread that recorded one, or None."""
    order = 'DESC' if last else 'ASC'
    for (payload,) in db.execute('SELECT payload_json FROM orchestration_v2_projection_provider_turns '
                                 f'WHERE provider_thread_id=? ORDER BY ordinal {order}', (provider_thread,)):
        used = (json.loads(payload).get('tokenUsage') or {}).get('usedTokens')
        if type(used) is int and used >= 0:
            return used
    return None


def _send_run(db, thread, request_id, since):
    if request_id is not None:
        suffix = ':thread-send:' + request_id
        rows = db.execute('SELECT run_id FROM orchestration_v2_projection_messages WHERE thread_id=? '
                          'AND substr(message_id, -?) = ? ORDER BY created_at', (thread, len(suffix), suffix)).fetchall()
        if not rows:
            return None, 'the send is not recorded yet'
        if rows[0][0] is None:
            return None, 'the send has no run yet'
        return rows[0][0], None
    row = db.execute('SELECT run_id FROM orchestration_v2_projection_runs WHERE thread_id=? AND requested_at>=? '
                     'ORDER BY ordinal LIMIT 1', (thread, since)).fetchone()
    return (row[0], None) if row else (None, f'no run requested since {since}')


def verify(database, thread, expected, request_id=None, since=None):
    """{'status': pass|fail|pending|unknown, 'reason', ...} for the rollover sent with request_id (or since)."""
    result = {'threadId': thread, 'expected': expected}
    def done(status, reason, **extra):
        return {**result, **extra, 'status': status, 'reason': reason}
    try:
        with closing(connect(database)) as db:
            run_id, why = _send_run(db, thread, request_id, since)
            if run_id is None:
                return done('pending', why)
            row = db.execute('SELECT ordinal, status, provider_thread_id, provider_instance_id, payload_json '
                             'FROM orchestration_v2_projection_runs WHERE run_id=?', (run_id,)).fetchone()
            if row is None:
                return done('pending', 'the run is not projected yet')
            ordinal, status, provider_thread, instance, payload = row
            model = (json.loads(payload).get('modelSelection') or {}).get('model')
            result.update(run=ordinal, runStatus=status, providerInstanceId=instance, model=model)
            if status in FAILED_RUNS:
                return done('fail', f'the sent run {ordinal} ended {status}; run plan again for a new send')
            if not provider_thread:
                return done('pending' if status in OPEN_RUNS else 'fail', f'run {ordinal} {status} without a provider session')
            first = db.execute('SELECT first_run_ordinal FROM orchestration_v2_projection_provider_threads '
                               'WHERE provider_thread_id=?', (provider_thread,)).fetchone()
            if first is None:
                return done('pending', 'the provider session is not projected yet')
            if first[0] != ordinal:
                return done('fail', f'no fresh session: run {ordinal} continued the session that began at run '
                                    f'{first[0]} (a model-only switch); run plan again for a new send')
            handoff = db.execute('SELECT strategy FROM orchestration_v2_projection_context_handoffs '
                                 'WHERE target_run_id=? AND to_provider_thread_id=?', (run_id, provider_thread)).fetchone()
            if handoff:
                return done('fail', f'T3 carried the earlier context into the new session ({handoff[0]}); '
                                    'run plan again for a new send')
            if instance != expected['providerInstanceId'] or model != expected['model']:
                return done('fail', f"the new session runs {instance} {model}, not "
                                    f"{expected['providerInstanceId']} {expected['model']}")
            # Informational only: the most recent earlier session that recorded a sample (failed runs leave
            # one-run sessions without one).
            old = None
            for (earlier,) in db.execute('SELECT provider_thread_id FROM orchestration_v2_projection_provider_threads '
                                         'WHERE thread_id=? AND first_run_ordinal<? ORDER BY first_run_ordinal DESC',
                                         (thread, ordinal)):
                old = used_tokens(db, earlier, last=True)
                if old is not None:
                    break
            result.update(usedTokens=used_tokens(db, provider_thread, last=False), previousUsedTokens=old)
            if status != 'completed':
                return done('pending', f'fresh session at run {ordinal} is still {status}')
            return done('pass', f'fresh session at run {ordinal}')
    except (sqlite3.Error, ValueError, TypeError, AttributeError) as error:
        return done('unknown', f'T3 state unreadable: {error}')


def request_id(thread, last_run):
    """Stable until the thread runs again, so a retried send is deduplicated by T3."""
    return f"rollover-{hashlib.sha256(thread.encode('utf-8')).hexdigest()[:12]}-r{last_run}"


def plan(database, thread, role, expected, checkpoints):
    state = verification.t3_threads(database)(thread)
    if state.get('state') not in ('stopped', 'idle'):
        return {'status': 'refused', 'reason': f"thread {state.get('state')}: {state.get('reason', state.get('outcome'))}; "
                                               'wait until no turn is active'}
    try:
        record = checkpoint.load(checkpoint.path_for(checkpoints, thread))
    except checkpoint.CheckpointError as error:
        return {'status': 'refused', 'reason': f'{error}; the thread must write its checkpoint first'}
    try:
        with closing(connect(database)) as db:
            last = db.execute('SELECT max(ordinal) FROM orchestration_v2_projection_runs WHERE thread_id=?',
                              (thread,)).fetchone()[0]
    except sqlite3.Error as error:
        return {'status': 'refused', 'reason': f'T3 state unreadable: {error}'}
    rid = request_id(thread, last)
    path = checkpoint.path_for(checkpoints, thread)
    message = (f"Fresh {role} session after a rollover. First run `py -I tools/scripts/checkpoint.py read "
               f"\"{thread}\" --verify` (file {path.as_posix()}). Reconcile every MISMATCH line, compare prHead "
               "with `gh pr view`, then continue from its next action under docs/Coordination-Policy.md.")
    selection = {'instanceId': expected['providerInstanceId'], 'model': expected['model'],
                 'options': expected['options']}
    return {'status': 'ready', 'checkpoint': str(path), 'next': record.get('next'), 'calls': [
        {'tool': 't3_thread_configure', 'args': {'threadId': thread, 'modelSelection': selection}},
        {'tool': 't3_thread_send', 'args': {'threadId': thread, 'mode': 'queue', 'freshContext': True,
                                            'clientRequestId': rid, 'message': message}},
        {'command': f'py -I tools/scripts/rollover.py verify "{thread}" {role} --request-id {rid}'},
    ]}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('command', choices=('plan', 'verify'))
    parser.add_argument('thread')
    parser.add_argument('role', choices=fleet_profile.ROLES)
    parser.add_argument('--request-id')
    parser.add_argument('--since', help='ISO time of the send, when the request id is unknown')
    parser.add_argument('--ledger', type=Path, default=fleet_profile.LEDGER)
    parser.add_argument('--database', type=Path, default=verification.DATABASE)
    parser.add_argument('--checkpoints', type=Path, default=checkpoint.DIR)
    args = parser.parse_args(argv)
    expected = fleet_profile.resolve(fleet_profile.active(fleet_profile.read(args.ledger))[0], args.role)
    if args.command == 'plan':
        result = plan(args.database, args.thread, args.role, expected, args.checkpoints)
        print(json.dumps(result, indent=2))
        return 0 if result['status'] == 'ready' else 1
    if (args.request_id is None) == (args.since is None):
        parser.error('verify takes exactly one of --request-id and --since')
    if args.since is not None:
        try:
            when = datetime.fromisoformat(args.since.replace('Z', '+00:00'))
        except ValueError:
            parser.error('--since must be an ISO time')
        if when.tzinfo is None:
            parser.error('--since needs a time zone')
        # T3 stores millisecond UTC times with a Z suffix; compare as text in the same form.
        args.since = when.astimezone(timezone.utc).strftime('%Y-%m-%dT%H:%M:%S.%f')[:-3] + 'Z'
    result = verify(args.database, args.thread, expected, args.request_id, args.since)
    print(json.dumps(result))
    return EXIT[result['status']]


if __name__ == '__main__':
    sys.exit(main())
