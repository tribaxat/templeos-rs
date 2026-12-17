"""Classify fleet threads and report quota stops, stalls and orphans once each (FA3 and FA5, issue #721).

py -I tools/scripts/fleet_watch.py [--dry-run] [--stall-minutes N] [--ledger PATH] [--database PATH] [--checkpoints DIR]

Reads T3's state database read-only and the host process list. Each fleet thread (the coordinator, lane
holders, checkpoint writers and the coordinator's children that ran in the last day) is one of:
  ok         running, or idle without a lane or an owed report
  quota      its last run failed on the active provider's usage limit; resetAt says when it returns
  switch     its last run failed on a usage limit of a provider the fleet no longer uses; move it (FA2)
  slow-gate  idle, but a QEMU, Cargo or test process runs in its worktree; never stuck
  stuck      idle longer than the bound while it holds a lane or its last run did not complete
  unknown    the T3 schema or the process list could not be read
Events are new since the last run and are recorded in the ledger's fleetWatch record, so each is printed once;
with --dry-run nothing is recorded. Exit 0 always unless the arguments are bad; act only on "events".
"""
import argparse
import json
import sqlite3
import sys
from contextlib import closing
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import checkpoint
import fleet_profile
import rollover
import verification

STALL = timedelta(minutes=45)  # three missed 15-minute coordinator ticks; gates longer than this show as slow-gate
RECENT = timedelta(days=1)
QUOTA_LOOKBACK = timedelta(days=8)  # a Codex weekly limit resets within seven days


def parse_time(text):
    try:
        when = datetime.fromisoformat(str(text).replace('Z', '+00:00'))
    except ValueError:
        return None
    return when.astimezone(timezone.utc) if when.tzinfo else None


def usage_limit(db, run_id):
    """The usage-limit failure of a run as {'resetAt', 'message'}, or None."""
    for (payload,) in db.execute("SELECT payload_json FROM orchestration_v2_projection_turn_items "
                                 "WHERE run_id=? AND type='error'", (run_id,)):
        failure = json.loads(payload).get('failure') or {}
        if failure.get('class') == 'usage_limit':
            return {'resetAt': failure.get('resetAt'), 'message': failure.get('message')}
    return None


def exhausted(db, now):
    """{providerInstanceId: resetAt} for providers whose latest usage-limit failure has not reset or been followed
    by a completed run on that provider."""
    since = (now - QUOTA_LOOKBACK).strftime('%Y-%m-%dT%H:%M:%S')
    limits = {}
    for run_id, instance, requested in db.execute(
            "SELECT run_id, provider_instance_id, requested_at FROM orchestration_v2_projection_runs "
            "WHERE status='failed' AND requested_at>=? ORDER BY requested_at", (since,)):
        hit = usage_limit(db, run_id)
        if hit:
            limits[instance] = (requested, hit['resetAt'])
    result = {}
    for instance, (requested, reset) in limits.items():
        later = db.execute("SELECT 1 FROM orchestration_v2_projection_runs WHERE provider_instance_id=? "
                           "AND status='completed' AND requested_at>? LIMIT 1", (instance, requested)).fetchone()
        when = parse_time(reset)
        if not later and (when is None or when > now):
            result[instance] = reset
    return result


def fleet(ledger, db, checkpoints, now):
    """{thread: {'role', 'lane', 'checkpoint'}} for the coordinator, lane holders, checkpoint writers and recent
    children of the coordinator."""
    coordinator = ledger['coordinatorThreadId']
    threads = {coordinator: {'role': 'coordinator'}}
    for name, lane in (ledger.get('vmLanes') or {}).items():
        if lane.get('state') == 'granted' and lane.get('threadId'):
            threads.setdefault(lane['threadId'], {'role': 'implementer'})['lane'] = name
    errors = []
    for path in sorted(Path(checkpoints).glob('*.json')) if Path(checkpoints).is_dir() else []:
        try:
            record = checkpoint.load(path)
        except checkpoint.CheckpointError as error:
            errors.append(str(error))
            continue
        entry = threads.setdefault(record['thread'], {})
        entry.update(role=record['role'], checkpoint=record)
    since = (now - RECENT).strftime('%Y-%m-%dT%H:%M:%S')
    for thread, title in db.execute(
            "SELECT t.thread_id, t.title FROM orchestration_v2_projection_threads t WHERE t.deleted_at IS NULL "
            "AND t.archived_at IS NULL AND json_extract(t.payload_json, '$.lineage.parentThreadId')=? AND EXISTS "
            "(SELECT 1 FROM orchestration_v2_projection_runs r WHERE r.thread_id=t.thread_id AND r.requested_at>=?)",
            (coordinator, since)):
        # shortcut: a child without a checkpoint is taken as a reviewer by its title; checkpoints carry the role.
        threads.setdefault(thread, {'role': 'reviewer' if 'review' in (title or '').lower() else 'implementer'})
    return threads, errors


def classify(db, thread, info, ledger, active_instance, procs, now, stall):
    row = db.execute('SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id=? '
                     'AND deleted_at IS NULL', (thread,)).fetchone()
    if not row:
        return {'class': 'unknown', 'reason': 'no T3 thread'}
    payload = json.loads(row[0])
    parent = (payload.get('lineage') or {}).get('parentThreadId')
    runs = db.execute('SELECT run_id, ordinal, status, provider_instance_id, requested_at, completed_at FROM '
                      'orchestration_v2_projection_runs WHERE thread_id=? ORDER BY ordinal DESC LIMIT 1',
                      (thread,)).fetchall()
    base = {'role': info.get('role'), 'parent': parent, 'lane': info.get('lane')}
    if not runs:
        return {**base, 'class': 'ok', 'reason': 'no runs yet'}
    run_id, ordinal, status, instance, requested, completed = runs[0]
    base.update(run=ordinal, runStatus=status, provider=instance)
    if status in rollover.OPEN_RUNS or db.execute(
            "SELECT 1 FROM orchestration_v2_projection_runs WHERE thread_id=? AND status IN "
            "('queued','starting','preparing','running') LIMIT 1", (thread,)).fetchone():
        return {**base, 'class': 'ok', 'reason': 'running'}
    if status not in verification.RUN_STATES:
        return {**base, 'class': 'unknown', 'reason': f'unrecognized run status {status}'}
    hit = usage_limit(db, run_id) if status == 'failed' else None
    if hit:
        reset = parse_time(hit['resetAt'])
        if instance != active_instance:
            return {**base, 'class': 'switch', 'resetAt': hit['resetAt'],
                    'reason': f'stopped on the {instance} limit; the fleet now runs {active_instance}'}
        if reset is None or reset > now:
            return {**base, 'class': 'quota', 'resetAt': hit['resetAt'], 'reason': hit['message']}
    ended = parse_time(completed or requested)
    owes = info.get('role') == 'coordinator' or info.get('lane') or status != 'completed'
    if ended is None or now - ended < stall or not owes:
        return {**base, 'class': 'ok', 'reason': f'idle after a {status} run'}
    if procs is None:
        return {**base, 'class': 'unknown', 'reason': 'process list unavailable; a slow gate cannot be ruled out'}
    paths = {payload.get('worktreePath'), (info.get('checkpoint') or {}).get('worktree')}
    lane = (ledger.get('vmLanes') or {}).get(info.get('lane')) or {}
    paths |= {lane.get('runDir'), lane.get('worktree')}
    paths = {verification._norm(p) for p in paths if isinstance(p, str) and p.strip()}
    busy = verification._busy(procs, paths, unattributed=False) if paths else None
    if busy:
        return {**base, 'class': 'slow-gate', 'reason': f"process {busy.get('pid')} {busy.get('name')} runs in its worktree"}
    minutes = int((now - ended).total_seconds() // 60)
    return {**base, 'class': 'stuck', 'idleMinutes': minutes,
            'reason': f"idle {minutes} min after a {status} run" + (f", holding {info['lane']}" if info.get('lane') else '')}


def scan(ledger, database, checkpoints, procs, now, stall=STALL):
    """The report without events: {'threads', 'exhausted', 'active', 'errors'} or {'status': 'unknown', ...}."""
    active_set = fleet_profile.active(ledger)[0]
    active_instance = fleet_profile.resolve(active_set, 'coordinator')['providerInstanceId']
    try:
        with closing(rollover.connect(database)) as db:
            threads, errors = fleet(ledger, db, checkpoints, now)
            report = {thread: classify(db, thread, info, ledger, active_instance, procs, now, stall)
                      for thread, info in threads.items()}
            spent = exhausted(db, now)
    except (sqlite3.Error, ValueError, TypeError, AttributeError, KeyError) as error:
        return {'status': 'unknown', 'reason': f'T3 state unreadable: {error}', 'threads': {}, 'events': []}
    return {'status': 'ok', 'active': active_set, 'activeInstance': active_instance, 'exhausted': spent,
            'threads': report, 'errors': errors}


def events(result, ledger, now, stall=STALL):
    """New events against the ledger's open set. Returns (events, open) where open replaces fleetWatch.open."""
    record = ledger.get('fleetWatch') or {}
    old = dict(record.get('open') or {})
    resumed = parse_time(record.get('resumedAtUtc'))
    coordinator = ledger['coordinatorThreadId']
    task = ledger.get('scheduledTaskId')
    threads, spent, active = result['threads'], result['exhausted'], result['active']
    other = next(name for name in fleet_profile.SETS if name != active)
    other_instance = fleet_profile.resolve(other, 'coordinator')['providerInstanceId']
    current, out = {}, []
    me = threads.get(coordinator) or {}
    if me.get('class') == 'quota':
        key = f"quota:{me['provider']}:{me['resetAt']}"
        current[key] = {'kind': 'quota', 'provider': me['provider'], 'resetAt': me['resetAt']}
        if key not in old:
            stopped = sorted(t for t, r in threads.items() if r.get('class') == 'quota')
            if other_instance in spent:
                offer = None
                text = (f"Fleet watchdog: {me['provider']} hit its usage limit (resets {me['resetAt']}) and {other} is "
                        f"exhausted too (resets {spent[other_instance]}). No switch is offered. The coordinator "
                        f"schedule is paused until a reset. Stopped threads: {', '.join(stopped)}.")
            else:
                offer = f'/fleet set {other}'
                text = (f"Fleet watchdog: {me['provider']} hit its usage limit (resets {me['resetAt']}). The coordinator "
                        f"schedule is paused. Stopped threads: {', '.join(stopped)}. To continue on {other} now, run "
                        f"`{offer}`; otherwise the schedule resumes after the reset.")
            out.append({'kind': 'quota', 'key': key, 'pauseSchedule': task, 'offer': offer, 'threads': stopped,
                        'message': text})
    for key, entry in old.items():
        if entry.get('kind') == 'quota' and key not in current:
            out.append({'kind': 'resume', 'key': key, 'resumeSchedule': task,
                        'message': f"Fleet watchdog: the {entry.get('provider')} stop has cleared (reset or fleet "
                                   f"switch); the coordinator schedule is enabled again."})
    resuming = any(e['kind'] == 'resume' for e in out) or (resumed is not None and now - resumed < stall)
    for thread, r in threads.items():
        kind = r.get('class')
        if kind not in ('switch', 'stuck'):
            continue
        if kind == 'stuck' and thread == coordinator and resuming:
            continue  # its paused schedule was just enabled again; give it one stall bound to tick
        key = f"{kind}:{thread}:{r.get('run')}"
        current[key] = {'kind': kind, 'thread': thread}
        if key in old:
            continue
        role = r.get('role') or 'implementer'
        if kind == 'switch':
            out.append({'kind': 'switch', 'key': key, 'thread': thread, 'reason': r['reason'],
                        'command': f'py -I tools/scripts/rollover.py plan "{thread}" {role}'})
        else:
            out.append({'kind': 'stuck', 'key': key, 'thread': thread, 'reason': r['reason'],
                        'message': 'Resume: read your checkpoint with `py -I tools/scripts/checkpoint.py read '
                                   f'"{thread}" --verify`, then report your state or continue its next action.'})
    for thread, r in threads.items():
        if thread == coordinator or r.get('class') == 'unknown' or r.get('parent') == coordinator:
            continue
        key = f"orphan:{thread}:{r.get('parent')}"
        current[key] = {'kind': 'orphan', 'thread': thread}
        if key not in old:
            out.append({'kind': 'orphan', 'key': key, 'thread': thread, 'parent': r.get('parent'),
                        'message': f"{thread} is parented to {r.get('parent')}, not the coordinator; report it and "
                                   'keep it where it is.'})
    return out, current


def main(argv=None, processes=verification.host_processes, clock=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--dry-run', action='store_true', help='print events without recording them')
    parser.add_argument('--stall-minutes', type=int, default=int(STALL.total_seconds() // 60))
    parser.add_argument('--ledger', type=Path, default=fleet_profile.LEDGER)
    parser.add_argument('--database', type=Path, default=verification.DATABASE)
    parser.add_argument('--checkpoints', type=Path, default=checkpoint.DIR)
    args = parser.parse_args(argv)
    if args.stall_minutes < 15:
        parser.error('--stall-minutes must be at least 15, one coordinator tick')
    now = clock or datetime.now(timezone.utc)
    result = scan(fleet_profile.read(args.ledger), args.database, args.checkpoints, processes(), now,
                  timedelta(minutes=args.stall_minutes))
    if result['status'] != 'ok':
        print(json.dumps(result))
        return 0
    found = {}
    stall = timedelta(minutes=args.stall_minutes)

    def change(data):
        new, current = events(result, data, now, stall)
        found['events'] = new
        record = data.get('fleetWatch') or {}
        if args.dry_run or record.get('open') == current and not new:
            return False
        data['fleetWatch'] = {**record, 'open': current, 'updatedAtUtc': now.isoformat()}
        if any(e['kind'] == 'resume' for e in new):
            data['fleetWatch']['resumedAtUtc'] = now.isoformat()

    if args.dry_run:
        change(fleet_profile.read(args.ledger))
    else:
        try:
            fleet_profile.write_locked(args.ledger, change, 'fleet_watch.py')
        except SystemExit as error:  # BUSY: report nothing, so the next run emits the same events once
            result.update(status='busy', reason=str(error), events=[])
            print(json.dumps(result))
            return 0
    result['events'] = found['events']
    print(json.dumps(result))
    return 0


if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf-8')
    sys.exit(main())
