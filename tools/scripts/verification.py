"""Final validation admission under the coordinator lock, lane release and reaping, bounded boot scheduling
and the boot pool of scenario tests (boots).

py -I tools/scripts/verification.py release THREAD [--reason TEXT] [--ledger PATH]
py -I tools/scripts/verification.py reap [--ledger PATH] [--database PATH]
"""
import argparse
import json
import os
import re
import sqlite3
import subprocess
import sys
import threading
import time
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from contextlib import closing
from datetime import datetime, timedelta, timezone
from pathlib import Path

LEDGER = Path.home() / '.codex/t3-coordination/templeos-rs/ledger.json'
DATABASE = Path.home() / '.t3/userdata/statev2.sqlite'
RUN_STATES = {'running', 'completed', 'failed', 'cancelled', 'interrupted'}
# A usage limit ends a T3 run as completed or failed; cancelled and interrupted runs keep their lanes.
ENDED = {'completed', 'failed'}
CLOSED_HOLDS = {'done', 'cancelled', 'released', 'queued'}
# A fresh grant to a stopped owner precedes the owner's resumed run; reap leaves it alone this long.
GRACE = timedelta(minutes=30)
TOOLS = {'cargo', 'rustc', 'cargo-clippy', 'clippy-driver', 'link', 'lld', 'lld-link', 'rust-lld'}
SHELLS = {'sh', 'bash', 'cmd', 'powershell', 'pwsh'}


def spare(ledger, primary, request, *, release=False):
    """Mutate only the locked dispatch snapshot. The coordinator persists both grants together."""
    lanes = ledger['vmLanes']
    owner = lanes[primary]
    if (owner.get('secondaryOf') is not None or owner['state'] != 'granted' or not request
            or owner['requestId'] != request or not owner['issue'] or not owner['threadId']):
        raise ValueError('stale primary grant')
    if len(lanes) != ledger['maxVmInstances'] or len(lanes) > 6:
        raise ValueError('invalid VM capacity')
    attached = [n for n, lane in lanes.items() if lane.get('secondaryOf') == primary]
    if len(attached) > 1:
        raise ValueError('duplicate secondary grant')
    identity = ('issue', 'threadId', 'requestId')
    if attached:
        name = attached[0]
        lane = lanes[name]
        if lane['state'] != 'granted' or any(lane.get(k) != owner[k] for k in identity):
            raise ValueError('stale secondary grant')
        if release:
            lanes[name] = dict(state='free', issue=None, threadId=None, requestId=None,
                               releasedAtUtc=datetime.now(timezone.utc).isoformat(),
                               previousOwner={k: v for k, v in lane.items() if k != 'previousOwner'})
            return name
    elif release:
        return None
    for name, lane in lanes.items():
        if name == primary or name in attached:
            continue
        if (lane['state'] not in ('free', 'granted')
                or any(lane.get(k) == owner[k] for k in identity)):
            return None
    if attached:
        return attached[0]
    for name, lane in lanes.items():
        if (lane['state'] == 'free' and lane.get('secondaryOf') is None
                and not any(lane.get(k) for k in identity)):
            lanes[name] = dict(state='granted', issue=owner['issue'], threadId=owner['threadId'],
                               requestId=request, secondaryOf=primary,
                               grantedAtUtc=datetime.now(timezone.utc).isoformat())
            return name
    return None


def _norm(path):
    return path.replace('\\', '/').rstrip('/').lower()


def _free(lane, reason, clock):
    """The old grant, with its own previousOwner chain, becomes the free lane's previousOwner."""
    return dict(state='free', issue=None, threadId=None, requestId=None, releasedAtUtc=clock,
                reason=reason, previousOwner=dict(lane))


def exclusive_holds(ledger):
    """Exclusive (TCG) holds without a release time, result or closed state. A malformed entry counts as held."""
    holds = list(ledger.get('exclusiveVmQueue') or []) + list(ledger.get('tcgHoldHistory') or [])
    return [h for h in holds if not isinstance(h, dict)
            or not (h.get('releasedAtUtc') or h.get('releaseAtUtc') or h.get('result')
                    or h.get('state') in CLOSED_HOLDS or str(h.get('state')).startswith('completed'))]


def owned(ledger, owner):
    """The owner's granted lanes. A secondary paired with another thread's granted lane is stale."""
    lanes = ledger['vmLanes']
    names = [n for n, lane in lanes.items() if lane.get('state') == 'granted' and lane.get('threadId') == owner]
    for name, lane in lanes.items():
        if lane.get('state') == 'granted' and lane.get('secondaryOf') in names and name not in names:
            raise ValueError(f'stale secondary grant {name}')
        primary = lanes.get(lane.get('secondaryOf')) or {}
        if name in names and primary.get('state') == 'granted' and primary.get('threadId') != owner:
            raise ValueError(f'stale secondary grant {name}')
        if name in names and (lane.get('exclusive') or 'tcg' in str(lane.get('kind', '')).lower()):
            raise ValueError(f'{name} is an exclusive hold')
    if any(not isinstance(h, dict) or h.get('threadId') == owner for h in exclusive_holds(ledger)):
        raise ValueError('exclusive hold active')
    return names


def _paths(ledger, names, worktree=None):
    """The owner's worktree and the lanes' run directories, normalized for command-line matching."""
    lanes, tasks = ledger['vmLanes'], ledger.get('tasks') or {}
    paths = {worktree} | {lanes[n].get(k) for n in names for k in ('runDir', 'worktree')}
    paths |= {(tasks.get(str(lanes[n].get('issue'))) or {}).get('worktreePath') for n in names}
    return {_norm(p) for p in paths if isinstance(p, str) and p.strip()}


def _chain(by_pid, pid):
    """pid and its live ancestors, oldest last, without cycles.

    Windows reuses PIDs: a parent created after its child, or at an unknown time, is not the real parent
    (that one exited), so the chain stops there.
    """
    seen = []
    while pid is not None and pid not in seen and pid in by_pid:
        seen.append(pid)
        parent = by_pid.get(by_pid[pid].get('parentPid'))
        born, parent_born = by_pid[pid].get('created'), (parent or {}).get('created')
        if parent is None or type(born) is not int or type(parent_born) is not int or parent_born > born:
            break
        pid = parent.get('pid')
    return seen


def _busy(procs, paths, unattributed):
    """The first tool process attributed to paths: it or an ancestor names one of them.

    With unattributed (reap), a tool whose chain names no worktree at all also counts. The caller and its
    ancestors (the owner's own shell naming its worktree) never count.
    """
    by_pid = {p.get('pid'): p for p in procs}
    caller = set(_chain(by_pid, os.getpid())) | {os.getpid()}
    roots = {p.rsplit('/', 1)[0] + '/' for p in paths}
    for proc in procs:
        if proc.get('pid') in caller or not _tool(proc, paths):
            continue
        text = ' '.join(_norm(str(by_pid[p].get('commandLine') or '')) for p in _chain(by_pid, proc.get('pid')))
        text = text or _norm(str(proc.get('commandLine') or ''))
        if any(p in text for p in paths):
            return proc
        # shortcut: Windows gives no process working directory here, so reap treats a tool whose chain names
        # no sibling worktree (relative paths) as possibly the owner's; upgrade if a cwd probe becomes available.
        if unattributed and not any(r in text for r in roots):
            return proc
    return None


def release(ledger, owner, reason='owner released', *, processes, worktree=None, clock=None):
    """Free the owner's primary and secondary lanes in the locked snapshot. Returns their names.

    Trusted caller: only the owner (or the coordinator for it) calls this; the thread id is not authenticated.
    Refuses while a tool process attributed to the owner runs: it or an ancestor names the owner's worktree
    or a lane's run directory. Unattributed processes of other owners do not block it.
    """
    if not owner:
        raise ValueError('owner thread required')
    names = owned(ledger, owner)
    if not names:
        return names
    procs = processes()
    if procs is None:
        raise ValueError('process list unavailable')
    busy = _busy(procs, _paths(ledger, names, worktree), unattributed=False)
    if busy:
        raise ValueError(f"process {busy.get('pid')} {busy.get('name')} may use the lane")
    stamp = (clock or datetime.now(timezone.utc)).isoformat()
    for name in names:
        ledger['vmLanes'][name] = _free(ledger['vmLanes'][name], reason, stamp)
    return names


def _tool(proc, paths):
    name = str(proc.get('name') or '').lower().removesuffix('.exe')
    line = _norm(str(proc.get('commandLine') or ''))
    if name in SHELLS:
        return any(p in line for p in paths)
    # Long-lived host helpers such as the model bridges are not gates.
    return name.startswith('qemu') or name in TOOLS or (name.startswith(('py', 'python')) and any(
        s in line for s in ('test_', 'run_kernel', 'tos_ref')))


def _identity(lane):
    return [lane.get(k) for k in ('state', 'threadId', 'requestId', 'grantedAtUtc', 'secondaryOf')]


def _granted_at(lane):
    try:
        granted = datetime.fromisoformat(lane['grantedAtUtc'].replace('Z', '+00:00'))
    except (KeyError, AttributeError, TypeError, ValueError):
        return None
    return granted.astimezone(timezone.utc) if granted.tzinfo else None


def reap(ledger, threads, processes, *, clock=None, expected=None):
    """Free the lanes of owners that stopped, in the locked snapshot.

    threads(thread_id) returns {'state': 'stopped'|..., 'outcome', 'worktree'}; only 'stopped' (the last
    run ended completed or failed, none running) qualifies, and only without 'awaiting', the background task
    whose end resumes the owner. processes() returns dicts with pid, parentPid,
    name, commandLine and created (FILETIME), or None when unknown. expected maps lane names to _identity() when the probes ran before
    the lock; a lane that changed since is kept. Lanes granted less than GRACE ago, or at an unknown
    time, are kept. Returns {'freed': {lane: reason}, 'kept': {owner or lane: reason}}.
    """
    report = {'freed': {}, 'kept': {}}
    if exclusive_holds(ledger):
        report['kept']['*'] = 'exclusive hold active'
        return report
    procs = processes()
    if procs is None:
        report['kept']['*'] = 'process list unavailable'
        return report
    lanes = ledger['vmLanes']
    owners = []
    for name, lane in lanes.items():
        if lane.get('state') != 'granted':
            continue
        if not lane.get('threadId'):
            report['kept'][name] = 'granted without an owner thread'
        elif lane['threadId'] not in owners:
            owners.append(lane['threadId'])
    clock = clock or datetime.now(timezone.utc)
    stamp = clock.isoformat()
    for owner in owners:
        try:
            names = owned(ledger, owner)
        except ValueError as error:
            report['kept'][owner] = str(error)
            continue
        if expected is not None and any(expected.get(n) != _identity(lanes[n]) for n in names):
            report['kept'][owner] = 'grant changed since the probe'
            continue
        times = [_granted_at(lanes[n]) for n in names]
        if None in times:
            report['kept'][owner] = 'grant time unknown'
            continue
        if clock - max(times) < GRACE:
            report['kept'][owner] = f'granted less than {GRACE} ago'
            continue
        state = threads(owner) or {}
        if state.get('state') != 'stopped':
            report['kept'][owner] = f"owner {state.get('state', 'unknown')}: {state.get('reason', state.get('outcome'))}"
            continue
        if state.get('awaiting'):
            report['kept'][owner] = f"owner waits for background task {state['awaiting']}"
            continue
        paths = _paths(ledger, names, state.get('worktree'))
        if not paths:
            report['kept'][owner] = 'owner worktree unknown'
            continue
        busy = _busy(procs, paths, unattributed=True)
        if busy:
            report['kept'][owner] = f"process {busy.get('pid')} {busy.get('name')} may use the lane"
            continue
        reason = (f"reaped: owner's last run {state.get('outcome')}, no run active, "
                  f"no QEMU, Cargo or test process in {', '.join(sorted(paths))}")
        for name in names:
            lanes[name] = _free(lanes[name], reason, stamp)
            report['freed'][name] = reason
    return report


def t3_threads(database):
    """threads(thread_id) for reap, reading T3's state database read-only. Anything unexpected is unknown."""
    def threads(thread_id):
        try:
            with closing(sqlite3.connect(Path(database).resolve().as_uri() + '?mode=ro', uri=True)) as db:
                db.execute('PRAGMA query_only=ON')
                row = db.execute('SELECT payload_json FROM orchestration_v2_projection_threads '
                                 'WHERE thread_id=? AND deleted_at IS NULL', (thread_id,)).fetchone()
                if not row:
                    return {'state': 'unknown', 'reason': 'no T3 thread'}
                runs = [r[0] for r in db.execute('SELECT status FROM orchestration_v2_projection_runs '
                                                 'WHERE thread_id=? ORDER BY ordinal DESC', (thread_id,))]
                turns = {r[0] for r in db.execute('SELECT DISTINCT status FROM '
                                                  'orchestration_v2_projection_provider_turns WHERE thread_id=?',
                                                  (thread_id,))}
                thread = json.loads(row[0])
                worktree = thread.get('worktreePath')
                # Like T3, count only the active provider thread's tasks when the thread names one.
                pending = [json.loads(r[0]).get('pendingBackgroundTasks') for r in db.execute(
                    'SELECT payload_json FROM orchestration_v2_projection_provider_threads '
                    'WHERE thread_id=? AND provider_thread_id=coalesce(?, provider_thread_id)',
                    (thread_id, thread.get('activeProviderThreadId')))]
                if any(tasks is not None and not isinstance(tasks, list) for tasks in pending):
                    raise ValueError('unreadable pendingBackgroundTasks')
                # T3 omits the key for a task the owner did not mark, such as a dev server.
                awaiting = [f"{task.get('taskId')}: {str(task.get('description'))[:80]}"
                            for tasks in pending for task in tasks or [] if task.get('awaited') is True]
        except (sqlite3.Error, ValueError, TypeError, AttributeError) as error:
            return {'state': 'unknown', 'reason': str(error)}
        if not runs or not (set(runs) | turns) <= RUN_STATES:
            return {'state': 'unknown', 'reason': 'no runs or an unrecognized run status'}
        if 'running' in runs or 'running' in turns:
            return {'state': 'active', 'outcome': 'running'}
        if runs[0] not in ENDED:
            return {'state': 'idle', 'outcome': runs[0]}
        state = {'state': 'stopped', 'outcome': runs[0], 'worktree': worktree}
        return dict(state, awaiting=awaiting[0]) if awaiting else state
    return threads


def host_processes():
    """Running processes as dicts with pid, parentPid, name, commandLine and created, or None when unavailable."""
    script = ('[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-CimInstance Win32_Process | '
              'Select-Object ProcessId,ParentProcessId,Name,CommandLine,'
              '@{n="Created";e={if ($_.CreationDate) {$_.CreationDate.ToFileTimeUtc()}}} | ConvertTo-Json -Compress')
    try:
        out = subprocess.run(['powershell', '-NoProfile', '-NonInteractive', '-Command', script],
                             capture_output=True, timeout=120, check=True).stdout
        # Bytes that do not decode can only sit inside names and command lines; a mangled path stays unattributed.
        rows = json.loads(out.decode('utf-8', errors='replace'))
    except (OSError, subprocess.SubprocessError, ValueError):
        return None
    rows = [rows] if isinstance(rows, dict) else rows
    if not isinstance(rows, list) or not rows or not all(isinstance(r, dict) for r in rows):
        return None
    return [dict(pid=r.get('ProcessId'), parentPid=r.get('ParentProcessId'), name=r.get('Name'),
                 commandLine=r.get('CommandLine'), created=r.get('Created')) for r in rows]


def main(argv=None, threads=None, processes=host_processes):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('command', choices=('release', 'reap'))
    parser.add_argument('thread', nargs='?', help='release: the owner thread id')
    parser.add_argument('--reason', default='owner released its lanes')
    parser.add_argument('--ledger', type=Path, default=LEDGER)
    parser.add_argument('--database', type=Path, default=DATABASE)
    args = parser.parse_args(argv)
    if (args.command == 'release') != bool(args.thread):
        parser.error('release takes the owner thread id; reap takes none')
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from fleet_profile import read, write_locked
    # Probe before taking the lock so the coordinator is not blocked; reap rechecks the grants under it.
    snapshot = read(args.ledger)['vmLanes']
    threads = threads or t3_threads(args.database)
    owners = {args.thread} if args.thread else {lane.get('threadId') for lane in snapshot.values()
                                                if lane.get('state') == 'granted' and lane.get('threadId')}
    states = {owner: threads(owner) for owner in owners}
    procs = processes()
    expected = {name: _identity(lane) for name, lane in snapshot.items()}
    result = {}

    def change(data):
        if args.command == 'release':
            result['freed'] = release(data, args.thread, args.reason, processes=lambda: procs,
                                      worktree=(states[args.thread] or {}).get('worktree'))
            return bool(result['freed'])
        def recheck(owner):  # cheap read-only T3 read under the lock; a changed owner is kept
            return states.get(owner) if threads(owner) == states.get(owner) else dict(
                state='changed', reason='T3 thread state changed since the probe')
        result.update(reap(data, recheck, lambda: procs, expected=expected))
        return bool(result['freed'])

    try:
        write_locked(args.ledger, change, 'verification.py')
    except ValueError as error:
        raise SystemExit(f'unchanged: {error}')
    print(json.dumps(result))


def kernel_jobs():
    value = os.environ.get('TOS_KERNEL_JOBS', '1')
    if value not in ('1', '2'):
        raise SystemExit('TOS_KERNEL_JOBS must be 1 or 2')
    return int(value)


def capacity():
    # Selector builds have additional shared outputs outside the plain kernel batch.
    return 1 if os.environ.get('KERNEL_NVME') == 'qemu' else kernel_jobs()


class _Out:
    """sys.stdout or sys.stderr during boots(): a worker's writes go to its case's buffer, and through at
    once when live. Everything else, such as fileno() for a child process, is the real stream's."""
    def __init__(self, real, local, live):
        self.real, self.local, self.live = real, local, live

    def write(self, text):
        buf = getattr(self.local, 'buf', None)
        if buf is not None:
            buf.append(text)
        if buf is None or self.live:
            self.real.write(text)
            self.real.flush()
        return len(text)

    def flush(self):
        self.real.flush()

    def __getattr__(self, name):
        return getattr(self.real, name)


def boots(cases, jobs=None, stop=None):
    """Run independent cases of a scenario test with at most jobs (TOS_KERNEL_JOBS) at once.

    A case is (name, action) or (name, action, after). action() runs its boots in order on its own disk copy, run
    directories and output paths, never changing os.environ (run_kernel.run takes qemu_args and build_env), and
    returns its result. A case with after starts only once the earlier case of that name passed, for a disk
    another case wrote; a fork copies its disk at the end of the case it follows. The earliest ready case starts
    first, so one job runs them in list order. Results come back in case order. Each case's output, its stdout
    and stderr merged, is printed whole in case order, live with one job, then a line with its time. After a
    failure no further case starts; running ones finish, and every finished case's output is printed. Each
    failed case then gets a line naming it and its failing boot's run directory, and the first failure in case
    order is raised. On an interrupt stop() is called (for example run_kernel.STOP.set) so running boots end, they
    are drained, and the interrupt is raised.
    """
    jobs = kernel_jobs() if jobs is None else jobs
    live = jobs == 1
    local = threading.local()
    real = sys.stdout, sys.stderr
    n = len(cases)
    names = [case[0] for case in cases]
    if len(set(names)) != n:
        raise ValueError('case names must be unique: after refers to a case by name')
    after =[case[2] if len(case) > 2 else None for case in cases]
    for i, name in enumerate(after):
        if name is not None and name not in names[:i]:
            raise ValueError(f'case {names[i]} follows {name}, which is not an earlier case')
    results, errors, texts = [None] * n, [None] * n, [None] * n
    passed = set()

    def one(i):
        name, action = cases[i][:2]
        local.buf = []
        start = time.monotonic()
        try:
            results[i] = action()
        except BaseException as error:   # also SystemExit and an interrupted boot
            errors[i] = error
        finally:
            print(f"{name}: {'failed' if errors[i] is not None else 'done'} in {time.monotonic() - start:.0f} s")
            texts[i], local.buf = ''.join(local.buf), None

    def emit(done):
        while not live and done < n and texts[done] is not None:
            real[0].write(texts[done])
            real[0].flush()
            done += 1
        return done

    shown, pending, todo = 0, {}, list(range(n))
    sys.stdout, sys.stderr = (_Out(r, local, live) for r in real)
    try:
        with ThreadPoolExecutor(max_workers=jobs) as pool:
            try:
                while True:
                    for i in list(todo):
                        if len(pending) == jobs or any(e is not None for e in errors):
                            break
                        if after[i] is None or after[i] in passed:
                            todo.remove(i)
                            pending[pool.submit(one, i)] = i
                    if not pending:
                        break
                    # A timeout keeps the wait interruptible on Windows.
                    done, _ = wait(pending, timeout=1, return_when=FIRST_COMPLETED)
                    for future in done:
                        i = pending.pop(future)
                        if errors[i] is None:
                            passed.add(names[i])
                    shown = emit(shown)
            except BaseException:
                if stop:
                    stop()
                while pending:
                    pending = wait(pending, timeout=1).not_done
                raise
    finally:
        sys.stdout, sys.stderr = real
        # Every finished case, also one after a case that never started.
        for text in texts[shown:] if not live else ():
            if text is not None:
                real[0].write(text)
        real[0].flush()
    failed = [i for i, error in enumerate(errors) if error is not None]
    for i in failed:
        # The failing boot's own directory when run_kernel reported one, else the case's last run.
        runs = (re.findall(r'run failed at .*; recorded in (\S+)', texts[i] or '')
                or re.findall(r'recorded in (\S+)', texts[i] or '')[-1:])
        print(f"FAILED case {names[i]}: {errors[i]}; run directory: {', '.join(runs) or 'none'}",
              file=sys.stderr, flush=True)
    if failed:
        raise errors[failed[0]]
    return results


class Schedule:
    def __init__(self, root):
        self.start = time.monotonic()
        self.path = Path(root, 'target', 'verification', f'kernel-{time.time_ns()}-{os.getpid()}.jsonl')
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.lock = threading.Lock()
        print(f'Kernel timings: {self.path}', flush=True)

    def run(self, name, action):
        start = time.monotonic()
        row = dict(case=name, started=datetime.now(timezone.utc).isoformat(),
                   wait_s=round(start - self.start, 3), result='failed')
        try:
            action(row)
            row['result'] = 'passed'
        finally:
            row['elapsed_s'] = round(time.monotonic() - start, 3)
            with self.lock, self.path.open('a', encoding='utf-8', newline='\n') as f:
                print(json.dumps(row), file=f)

    def independent(self, cases, jobs):
        """Keep at most jobs in flight. On failure drain admitted boots without submitting more."""
        if jobs == 1:
            for name, action in cases:
                self.run(name, action)
            return
        todo = iter(cases)
        with ThreadPoolExecutor(max_workers=jobs) as pool:
            pending = set()
            while True:
                while len(pending) < jobs:
                    case = next(todo, None)
                    if case is None:
                        break
                    pending.add(pool.submit(self.run, *case))
                if not pending:
                    return
                done, pending = wait(pending, return_when=FIRST_COMPLETED)
                for future in done:
                    future.result()


if __name__ == '__main__':
    main()
