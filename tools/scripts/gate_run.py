"""Runs this branch's gate commands on the VM lanes an owner holds (GT7, docs/Gate-Speed-Plan.md).

Usage: py -I tools/scripts/gate_run.py [--detach] [--resume] [--timeout S] [--commands FILE] WORKTREE...
       py -I tools/scripts/gate_run.py --status [DIR]   progress of the newest run (or DIR); exit 3 while it runs,
                                                        4 when its runner is gone without a summary
       py -I tools/scripts/gate_run.py --evidence [DIR] print the finished run as a table for the pull request
       py -I tools/scripts/gate_run.py --stop [DIR]     stop a detached run and every process it started
       py -I tools/scripts/gate_run.py --test   self-test with fake commands, no git or VM

WORKTREE is one worktree per granted lane, at this head. --commands runs FILE's lines instead of --gates.
--detach starts the run as its own process and returns at once, so a caller with a time limit on its own
commands (an agent's two-hour background limit) cannot end it; poll with --status. --resume skips the commands
that already passed at this head in an earlier run of this checkout, so a stopped run continues where it ended.

It takes the commands of `gate_overlap.py --gates` (or FILE), prepares each worktree once with `gate_overlap.py
--prepare`. The quick checks then run first, one after another in the first worktree: every cargo command,
arch_check.py, check_docs.py, the agent setup's tests and, as the boot canary, test_kernel_diff.py. A failure there ends the run before
any long gate starts. Then one worker per worktree takes the next command from a shared queue, longest first
by the times of earlier runs (target/gate_run/times.json of the main checkout, shared by every worktree). Every command runs with stdin closed, so a child that reads stdin (WSL does) cannot
stall it, and is stopped with its whole process tree after --timeout seconds (default 7200).

Commands are trusted input: they run through the shell in the worktree. Each must be `py -I tools/scripts/
<name>.py [args]`, a test in .claude/hooks/ or .codex/hooks/, or `cargo [args]`; anything else is refused
before the run starts.

Failures follow docs/Gate-Flakes.md (D38). A failed gate with a row in that register is rerun once, in the
worktree it failed in, after the queue is empty and only while no QEMU runs; the QEMU list at rerun start and
both runs' directories go into summary.json. A rerun pass is "needs review": the reviewer still matches the
failed log against the row. Any other failure is final. Exit status: 0 all passed, 2 passed only with reruns
that need review, 1 otherwise. Logs, commands.txt, results.jsonl (one line per finished command) and, at the
end, summary.json go to target/gate_run/<time>-<pid>/.

Each lane worktree needs the extracted tree: TOS_TREE is set to the main checkout's extracted/TempleOS when
unset. CARGO_BUILD_JOBS defaults to 4. CARGO_TARGET_DIR must be unset, so each worktree builds in its own target/.
The lanes are not otherwise isolated from each other: six cold builds may start at once. The runner never
grants lanes; it uses the worktrees given.
"""
import datetime
import json
import os
import queue
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
QUICK = re.compile(r'cargo |py -I (tools/scripts/(arch_check|check_docs|test_kernel_diff|agent_eval|doctor)'
                   r'|\.(claude|codex)/hooks/\w+)\.py')
FLAKES = ROOT / 'docs/Gate-Flakes.md'
UNKNOWN = 10 ** 6   # never-timed commands go first, as the longest might be among them
ALLOWED = re.compile(r'(py -I (?:tools/scripts|\.(?:claude|codex)/hooks)/[\w-]+\.py|cargo)( [\w./=:,-]+)*')
RUN_DIR = re.compile(r'run recorded in (target[/\\]runs[/\\][\w-]+)')


def git(cwd, *args):
    return subprocess.run(['git', '-C', str(cwd), *args], capture_output=True, text=True, check=True).stdout.strip()


def check_commands(commands):
    if not commands:
        raise SystemExit('no commands to run')
    bad = [c for c in commands if not ALLOWED.fullmatch(c)]
    if bad:
        raise SystemExit('not a gate command (py -I tools/scripts/<name>.py or cargo): ' + '; '.join(bad))


def check_worktrees(trees, head):
    """Each worktree must exist, be a different directory, sit at `head` and have no tracked changes."""
    seen = set()
    for t in trees:
        key = Path(t).resolve()
        if key in seen:
            raise SystemExit(f'{t}: given twice')
        seen.add(key)
        if git(t, 'rev-parse', 'HEAD') != head:
            raise SystemExit(f'{t}: not at {head[:8]}; run: git -C {t} checkout --detach {head[:8]}')
        if git(t, 'status', '--porcelain', '--untracked-files=no'):
            raise SystemExit(f'{t}: has tracked changes')


def flake_rows(path=FLAKES):
    """The gates with a row in the flake register, from the first column of its table: a script name, or a
    script name with its arguments when the row is only about that command."""
    if not Path(path).exists():
        return set()
    return set(re.findall(r'^\| `(?:tools/scripts/)?([\w-]+\.py(?: [^`|]*)?)` \|', Path(path).read_text(encoding='utf-8'), re.M))


def script(cmd):
    return next((t.rsplit('/', 1)[-1] for t in cmd.split() if t.endswith('.py')), None)


def has_row(cmd, rows):
    """A row names the script, for every command of it, or the script with exactly this command's arguments."""
    return script(cmd) in rows or cmd.split('tools/scripts/', 1)[-1] in rows


def qemu_list():
    """The running QEMU processes, as 'pid name' lines (empty when none)."""
    if os.name == 'nt':
        out = subprocess.run(['tasklist', '/FO', 'CSV', '/NH', '/FI', 'IMAGENAME eq qemu-system-x86_64.exe'],
                             capture_output=True, text=True).stdout
        return [f'{row[1]} {row[0]}' for row in (r.strip('"').split('","') for r in out.splitlines())
                if len(row) > 1 and row[0].startswith('qemu')]
    out = subprocess.run(['pgrep', '-a', 'qemu-system'], capture_output=True, text=True).stdout
    return out.splitlines()


def stop(proc):
    """Ends a command and every process it started (QEMU, cargo), not only the shell, and waits for it."""
    if proc.poll() is None:
        if os.name == 'nt':
            subprocess.run(['taskkill', '/T', '/F', '/PID', str(proc.pid)], capture_output=True)
        else:
            os.killpg(proc.pid, 9)
    proc.wait()


class Runner:
    def __init__(self, trees, commands, out, times=None, others=qemu_list, rows=frozenset(), timeout=7200,
                 quick=(), done=None):
        """quick: the commands run first, alone, a failure ending the run. done: results of commands that
        passed at this head in an earlier run (--resume); they are not run again."""
        self.trees, self.out, self.others, self.rows = [Path(t) for t in trees], Path(out), others, set(rows)
        self.given, self.timeout, self.times = list(commands), timeout, times or {}
        done = {c: r for c, r in (done or {}).items() if c in self.given}
        self.quick = sorted((c for c in quick if c in self.given and c not in done),
                            key=lambda c: self.times.get(c, 0))   # cheapest first
        self.todo = queue.Queue()
        for c in sorted(self.given, key=lambda c: -self.times.get(c, UNKNOWN)):
            if c not in self.quick and c not in done:
                self.todo.put(c)
        self.results, self.running, self.lock = [], set(), threading.Lock()
        self.unrun = 'did not run'
        for r in done.values():
            self.keep(dict(r, run='resumed'))
        self.stopping = threading.Event()
        self.seq = 0

    def run_one(self, tree, cmd, tag):
        with self.lock:
            self.seq += 1
            log = self.out / f'{self.seq:03d}-{tree.name}.log'
        start, rc, reason, proc = time.monotonic(), None, None, None
        try:
            flags = subprocess.CREATE_NEW_PROCESS_GROUP if os.name == 'nt' else 0
            with open(log, 'wb') as f:
                with self.lock:   # no new process once stopping has begun
                    if self.stopping.is_set():
                        raise RuntimeError('stopped before it started')
                    proc = subprocess.Popen(cmd, shell=True, cwd=tree, stdin=subprocess.DEVNULL, stdout=f,
                                            stderr=subprocess.STDOUT, creationflags=flags,
                                            start_new_session=os.name != 'nt')
                    self.running.add(proc)
                try:
                    rc = proc.wait(timeout=self.timeout)
                except subprocess.TimeoutExpired:
                    stop(proc)
                    rc, reason = -9, f'timeout after {self.timeout} s'
                finally:
                    with self.lock:
                        if not self.stopping.is_set():   # interrupt() stops what is still in running
                            self.running.discard(proc)
        except KeyboardInterrupt:   # in the main thread, during a quick check: run() stops the rest
            if proc:
                stop(proc)
            raise
        except BaseException as e:   # a lost command must not vanish from the summary
            rc, reason = -1, reason or f'{type(e).__name__}: {e}'
        if self.stopping.is_set() and rc != 0 and not reason:
            reason = 'stopped by interrupt'
        text = log.read_text(encoding='utf-8', errors='replace') if log.exists() else ''
        result = dict(command=cmd, tree=str(tree), rc=rc, seconds=round(time.monotonic() - start), log=log.name,
                      run=tag, runs=sorted(set(RUN_DIR.findall(text))))
        if reason:
            result['reason'] = reason
        self.keep(result)
        print(f'{"ok  " if rc == 0 else "FAIL"} {result["seconds"]:5}s {tree.name:20} {cmd}'
              + (f'  ({reason})' if reason else ''), flush=True)
        return result

    def keep(self, result):
        """A finished command goes into results.jsonl at once: a run that is killed still shows what passed."""
        with self.lock:
            self.results.append(result)
            with open(self.out / 'results.jsonl', 'a', encoding='utf-8', newline='\n') as f:
                f.write(json.dumps(result) + '\n')

    def worker(self, tree):
        while not self.stopping.is_set():
            try:
                cmd = self.todo.get_nowait()
            except queue.Empty:
                return
            self.run_one(tree, cmd, 'first')

    def interrupt(self):
        """Stops every running command and drops the queue; called on Ctrl-C."""
        with self.lock:
            self.stopping.set()
            running = list(self.running)
        while True:
            try:
                self.todo.get_nowait()
            except queue.Empty:
                break
        for proc in running:
            stop(proc)
            with self.lock:
                self.running.discard(proc)

    def rerun(self, failed):
        if not has_row(failed['command'], self.rows):
            failed['rerun'] = 'none: no row in docs/Gate-Flakes.md (a real failure, or add a row with an issue)'
            return
        others = self.others()
        if others:
            failed['rerun'] = f'skipped: QEMU running: {others}'
            return
        again = self.run_one(Path(failed['tree']), failed['command'], 'rerun alone')
        failed.update(rerun='pass' if again['rc'] == 0 else 'fail', qemu_at_rerun=others, rerun_runs=again['runs'])

    def run(self):
        threads = [threading.Thread(target=self.worker, args=(t,), daemon=True) for t in self.trees]
        try:
            for cmd in self.quick:
                if self.stopping.is_set():
                    break
                failed = self.run_one(self.trees[0], cmd, 'first')
                if failed['rc'] != 0:
                    self.rerun(failed)
                    if failed.get('rerun') != 'pass':
                        self.unrun = f'did not run: the quick check failed: {cmd}'
                        return self.summary()
            for t in threads:
                t.start()
            for t in threads:
                while t.is_alive():
                    t.join(0.5)
            for failed in [r for r in self.results if r['rc'] != 0 and r['run'] == 'first' and 'rerun' not in r]:
                if self.stopping.is_set():
                    break
                self.rerun(failed)
        except KeyboardInterrupt:
            self.interrupt()
            for t in threads:
                if t.ident:
                    t.join()
            raise
        finally:
            if self.stopping.is_set():
                for t in threads:
                    if t.ident:
                        t.join()
        return self.summary()

    def summary(self):
        first = {r['command']: r for r in self.results if r['run'] in ('first', 'resumed')}
        missing = [dict(command=c, rc=None, reason=self.unrun, run='first') for c in self.given if c not in first]
        rows = list(first.values()) + missing
        assert len(rows) == len(self.given), 'every command is accounted for once'
        review = [r for r in rows if r['rc'] != 0 and r.get('rerun') == 'pass']
        failed = [r for r in rows if r['rc'] != 0 and r.get('rerun') != 'pass']
        return dict(commands=len(rows), passed=len(rows) - len(review) - len(failed), needs_review=review,
                    failed=failed, results=self.results + missing)


def main_tree():
    """The main checkout, the first worktree git lists; it holds extracted/ and vm/."""
    return Path(git(ROOT, 'worktree', 'list', '--porcelain').splitlines()[0][len('worktree '):])


def runs(newest_first=True):
    """This checkout's run directories."""
    return sorted((d for d in (ROOT / 'target/gate_run').glob('*-*') if d.is_dir()), reverse=newest_first)


def lines(path):
    """The complete JSON lines of a results.jsonl; a line cut off by a kill is skipped."""
    out = []
    for line in path.read_text(encoding='utf-8').splitlines() if path.exists() else []:
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


def passed_before(head, commands):
    """For --resume: each command's passing first run at `head`, from the newest run that has one."""
    done = {}
    for d in runs():
        mark = d / 'head.txt'
        if mark.exists() and mark.read_text(encoding='utf-8').strip() == head:
            for r in lines(d / 'results.jsonl'):
                if r.get('rc') == 0 and r.get('run') in ('first', 'resumed') and r['command'] in commands:
                    done.setdefault(r['command'], dict(r, log=r['log'] if '/' in r['log'] else f'{d.name}/{r["log"]}'))
    return done


def alive(pid):
    """Whether process `pid` runs this script: Windows reuses the id of a runner that was killed."""
    if os.name == 'nt':
        out = subprocess.run(['powershell', '-NoProfile', '-Command',
                              f'(Get-CimInstance Win32_Process -Filter "ProcessId={int(pid)}").CommandLine'],
                             capture_output=True, text=True).stdout
    else:
        try:
            out = Path(f'/proc/{int(pid)}/cmdline').read_bytes().decode(errors='replace')
        except OSError:
            out = ''
    return 'gate_run.py' in out


def read_times(path):
    try:
        return json.loads(path.read_text(encoding='utf-8'))
    except (OSError, ValueError):   # missing, or another run is replacing it
        return {}


def pick(args):
    """The run directory --status and --stop mean: the one named, else this checkout's newest."""
    found = [Path(args[0])] if args else runs()[:1]
    if len(args) > 1 or not found or not found[0].is_dir():
        raise SystemExit('no such run directory' if args else 'no run in target/gate_run/')
    return found[0]


def status(out):
    """Prints a run's progress. Exit: its summary's status when finished, 3 while its runner lives, 4 when
    the runner is gone without a summary (killed; continue it with --resume)."""
    results = lines(out / 'results.jsonl')
    listed = out / 'commands.txt'
    total = len(listed.read_text(encoding='utf-8').split('\n')) - 1 if listed.exists() else '?'
    first = [r for r in results if r['run'] in ('first', 'resumed')]
    bad = [r for r in first if r['rc'] != 0]
    print(f'{out}: {len(first) - len(bad)} passed, {len(bad)} failed, of {total}')
    for r in bad:
        print(f'  FAIL {r["command"]}  ({r["log"]}; {r.get("reason", "")})')
    if (out / 'summary.json').exists():
        s = json.loads((out / 'summary.json').read_text(encoding='utf-8'))
        print(f'finished: {len(s["needs_review"])} passed only on a rerun, {len(s["failed"])} failed')
        return 1 if s['failed'] else 2 if s['needs_review'] else 0
    pid = out / 'runner.pid'
    if pid.exists() and alive(int(pid.read_text())):
        print('running')
        return 3
    print('stopped without a summary: the runner was killed or failed to start (see runner.log); '
          'run again with --resume')
    return 4


def evidence(s, here, selected):
    """The Markdown table of a finished run for a pull request: what ran at which head, and what did not."""
    text = [f'Head `{s["head"]}`' + (' (current).' if s['head'] == here else
            f', but this checkout is at `{here}`. Check `gate_overlap.py --gated {s["head"][:8]}`.'), '',
            '| Command | Result | Seconds | Log |', '|---|---|---|---|']
    for r in s['results']:
        if r['run'] == 'rerun alone':   # told in the row of its first run
            continue
        result = ('did not run' if r['rc'] is None else 'passed' if r['rc'] == 0 else
                  'failed, passed the one rerun alone, needs review' if r.get('rerun') == 'pass' else 'FAILED')
        if r['run'] == 'resumed':
            result += ' in an earlier run at this head'
        if r['rc'] != 0 and r.get('rerun') != 'pass' and (why := r.get('reason') or r.get('rerun')):
            result += f' ({why})'.replace('|', '/')
        text.append(f'| `{r["command"]}` | {result} | {r.get("seconds", "-")} | {r.get("log", "-")} |')
    ran = {r['command'] for r in s['results']}
    text += ['', *[f'Not in this run: `{c}`' for c in selected if c not in ran]]
    return '\n'.join(text).rstrip()


def halt(out):
    pid = out / 'runner.pid'
    if not pid.exists() or not alive(int(pid.read_text())):
        print('no runner is alive for this run')
        return 1
    if os.name == 'nt':
        subprocess.run(['taskkill', '/T', '/F', '/PID', pid.read_text()], capture_output=True)
    else:
        os.killpg(int(pid.read_text()), 9)
    print(f'stopped the runner of {out} and its process tree; continue with --resume')
    return 0


def detach(out, args):
    """Starts this script again as a process that outlives the caller, with its output in runner.log."""
    cmd = [sys.executable, '-I', str(Path(__file__).resolve()), '--out', str(out), *args]
    with open(out / 'runner.log', 'wb') as log:
        io = dict(cwd=ROOT, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
        if os.name == 'nt':
            flags = subprocess.CREATE_NO_WINDOW | subprocess.CREATE_NEW_PROCESS_GROUP
            try:   # leave the caller's job object when it allows that: a job may end its members with the caller
                child = subprocess.Popen(cmd, creationflags=flags | subprocess.CREATE_BREAKAWAY_FROM_JOB, **io)
            except OSError:
                child = subprocess.Popen(cmd, creationflags=flags, **io)
        else:
            child = subprocess.Popen(cmd, start_new_session=True, **io)
    (out / 'runner.pid').write_text(str(child.pid), encoding='utf-8')   # --status is right from the first moment
    print(f'started detached, logs in {out}\npoll: py -I tools/scripts/gate_run.py --status {out}')
    return 0


def main(args):
    if args == ['--test']:
        return test()
    if args[:1] == ['--status']:
        return status(pick(args[1:]))
    if args[:1] == ['--evidence']:
        out = pick(args[1:])
        if not (out / 'summary.json').exists():
            raise SystemExit(f'{out}: no summary, so nothing is proven yet; see --status')
        selected = subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--gates'], cwd=ROOT,
                                  capture_output=True, text=True, check=True).stdout.splitlines()
        print(evidence(json.loads((out / 'summary.json').read_text(encoding='utf-8')),
                       git(ROOT, 'rev-parse', 'HEAD'), selected))
        return 0
    if args[:1] == ['--stop']:
        return halt(pick(args[1:]))
    timeout, commands, out, detached, resume, forward = 7200, None, None, False, False, []
    while args and args[0].startswith('--'):
        flag, args = args[0], args[1:]
        if flag == '--detach':
            detached = True
        elif flag == '--resume':
            resume = True
            forward += [flag]
        elif flag == '--timeout' and args and args[0].isdigit():
            forward += [flag, args[0]]
            timeout, args = int(args[0]), args[1:]
        elif flag == '--commands' and args:
            commands = [c.strip() for c in Path(args[0]).read_text(encoding='utf-8').splitlines() if c.strip()]
            check_commands(commands)
            forward += [flag, str(Path(args[0]).resolve())]   # the detached process starts in another directory
            args = args[1:]
        elif flag == '--out' and args:   # set by --detach for the process it starts
            out, args = Path(args[0]), args[1:]
        else:
            raise SystemExit(__doc__)
    if not args or any(a.startswith('-') for a in args):
        raise SystemExit(__doc__)
    if os.environ.get('CARGO_TARGET_DIR'):
        raise SystemExit('unset CARGO_TARGET_DIR: each lane worktree must build in its own target/')
    os.environ.setdefault('CARGO_BUILD_JOBS', '4')
    main_checkout = main_tree()
    if 'TOS_TREE' not in os.environ:
        tree = main_checkout / 'extracted/TempleOS'
        if not tree.is_dir():
            raise SystemExit('set TOS_TREE to an extracted TempleOS tree; the main checkout has none')
        os.environ['TOS_TREE'] = str(tree)
    head = git(ROOT, 'rev-parse', 'HEAD')
    check_worktrees(args, head)
    if out is None:
        out = ROOT / 'target/gate_run' / f'{datetime.datetime.now():%Y%m%d-%H%M%S}-{os.getpid()}'
        out.mkdir(parents=True)
        if detached:
            return detach(out, forward + [str(Path(a).resolve()) for a in args])
    (out / 'runner.pid').write_text(str(os.getpid()), encoding='utf-8')
    (out / 'head.txt').write_text(head + '\n', encoding='utf-8', newline='\n')
    if commands is None:
        listing = subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--gates'], cwd=ROOT,
                                 capture_output=True, text=True, check=True).stdout
        commands = [c for c in listing.splitlines() if c.strip()]
        check_commands(commands)
    listed = out / 'commands.txt'
    listed.write_text('\n'.join(commands) + '\n', encoding='utf-8', newline='\n')
    done = passed_before(head, commands) if resume else {}
    for t in args:   # once per worktree, one after another: they share the SDK compiler cache
        subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--prepare', str(listed)], cwd=t,
                       stdin=subprocess.DEVNULL, check=True)
    shared = main_checkout / 'target/gate_run/times.json'   # one file for every worktree: a fresh one has none
    times = read_times(shared)
    print(f'{len(commands)} commands ({len(done)} passed earlier) on {len(args)} lanes at {head[:8]}, logs in {out}',
          flush=True)
    s = Runner(args, commands, out, times, rows=flake_rows(), timeout=timeout,
               quick=[c for c in commands if QUICK.match(c)], done=done).run()
    times = read_times(shared)   # another run may have written
    times.update({r['command']: r['seconds'] for r in s['results'] if r['run'] == 'first' and r['rc'] == 0})
    shared.parent.mkdir(parents=True, exist_ok=True)
    fresh = shared.with_name(f'times.{os.getpid()}.tmp')
    fresh.write_text(json.dumps(times, indent=1, sort_keys=True), encoding='utf-8', newline='\n')
    os.replace(fresh, shared)
    (out / 'summary.json').write_text(json.dumps(dict(head=head, **s), indent=1), encoding='utf-8', newline='\n')
    print(f'{s["passed"]} passed, {len(s["needs_review"])} passed only on a rerun (needs review against '
          f'docs/Gate-Flakes.md), {len(s["failed"])} failed, of {s["commands"]}')
    for r in s['needs_review'] + s['failed']:
        print(f'  {"review" if r in s["needs_review"] else "FAIL  "} {r["command"]}  '
              f'({r.get("log", "-")}; {r.get("reason") or r.get("rerun", "")})')
    return 1 if s['failed'] else 2 if s['needs_review'] else 0


def test():
    import tempfile
    py = f'"{sys.executable}" -c'
    check_commands(['py -I tools/scripts/test_kernel.py --smoke', 'cargo clippy -p kernel --target x86_64-unknown-uefi'])
    setup = ['py -I .claude/hooks/test_guard.py', 'py -I .codex/hooks/test_guard.py',
             'py -I tools/scripts/agent_eval.py test', 'py -I tools/scripts/doctor.py --test']
    check_commands(setup)
    assert all(QUICK.match(c) for c in setup), 'the setup tests run before any long gate'
    for bad in ([], ['rm -rf /'], ['py -I tools/scripts/x.py; rm x'], ['py -I .claude/x.py'], ['py -I .codex/hooks/../x.py']):
        try:
            check_commands(bad)
            raise AssertionError(f'accepted {bad}')
        except SystemExit:
            pass
    assert script('py -I tools/scripts/test_ad25_repair.py --from x') == 'test_ad25_repair.py'
    assert {'test_kernel.py --smoke', 'test_ad8_install.py'} <= flake_rows(), flake_rows()
    smoke = 'py -I tools/scripts/test_kernel.py --smoke'
    assert has_row(smoke, flake_rows()) and not has_row(smoke[:-8], flake_rows()), 'a row with arguments is one command'
    assert has_row('py -I tools/scripts/test_ad8_install.py --from x', flake_rows())
    with tempfile.TemporaryDirectory() as tmp:
        trees = [Path(tmp, f'lane{i}') for i in (1, 2)]
        for t in trees:
            t.mkdir()
        mark = Path(tmp, 'once').as_posix()
        # The trailing argument names the fake gate script, as a real gate command's does.
        flaky = f'{py} "import os, sys; p=\'{mark}\'; e=os.path.exists(p); open(p, \'w\').close(); sys.exit(0 if e else 1)" tools/scripts/flake.py'
        rowless = f'{py} "import sys; sys.exit(3)" tools/scripts/norow.py'
        commands = [f'{py} "import time; time.sleep(0.3)"',
                    f'{py} "import sys; sys.stdin.read()"',   # must see EOF at once, not the runner's input
                    flaky, rowless] + [f'{py} "pass" #{i}' for i in range(4)]
        out = Path(tmp, 'out')
        out.mkdir()
        s = Runner(trees, commands, out, {commands[0]: 50}, others=lambda: [], rows={'flake.py'}).run()
        assert sorted(r['command'] for r in s['results'] if r['run'] == 'first') == sorted(commands)
        assert {r['tree'] for r in s['results']} == {str(t) for t in trees}, 'a lane took no work'
        assert [r['command'] for r in s['needs_review']] == [flaky], s['needs_review']
        review = s['needs_review'][0]
        assert review['qemu_at_rerun'] == [] and [r for r in s['results'] if r['run'] == 'rerun alone'][0]['tree'] \
            == review['tree'], 'the rerun ran in another lane'
        assert [r['command'] for r in s['failed']] == [rowless] and 'no row' in s['failed'][0]['rerun']
        assert s['commands'] == 8 and s['passed'] == 6, s
        # The evidence tells each result apart, names a moved head and every selected command that did not run.
        told = evidence(dict(head='a' * 40, **s), 'b' * 40, [commands[0], 'cargo test'])
        row = {c: next(line for line in told.split('\n') if line.startswith(f'| `{c}`')) for c in commands}
        assert '| passed |' in row[commands[0]] and 'needs review' in row[flaky] and 'FAILED (none: no row' in row[rowless]
        assert '--gated aaaaaaaa' in told and told.endswith('Not in this run: `cargo test`'), told
        assert told.count('\n| `') == 8 and '(current)' in evidence(dict(head='a', **s), 'a', [])
        # A rerun is skipped while another QEMU runs.
        os.remove(mark)
        out2 = Path(tmp, 'out2')
        out2.mkdir()
        s = Runner(trees[:1], [flaky], out2, others=lambda: ['123 qemu'], rows={'flake.py'}).run()
        assert s['failed'] and s['failed'][0]['rerun'].startswith('skipped'), s
        # A command whose start raises is recorded, not dropped.
        out3 = Path(tmp, 'out3')
        out3.mkdir()
        r = Runner(trees[:1], [commands[0], f'{py} "pass" #x'], out3)
        real = subprocess.Popen
        def popen(*a, **k):   # noqa: E306
            if '#x' in a[0]:
                raise OSError('simulated start failure')
            return real(*a, **k)
        subprocess.Popen = popen
        try:
            s = r.run()
        finally:
            subprocess.Popen = real
        assert s['commands'] == 2 and len(s['failed']) == 1 and 'simulated' in s['failed'][0]['reason'], s
        # A hung command is stopped at the timeout with its process tree.
        out4 = Path(tmp, 'out4')
        out4.mkdir()
        s = Runner(trees[:1], [f'{py} "import time; time.sleep(60)"'], out4, timeout=2).run()
        assert s['failed'][0]['reason'] == 'timeout after 2 s' and s['failed'][0]['rc'] == -9, s
        # Interrupt stops the running command, drops the queue and accounts for every command.
        out5 = Path(tmp, 'out5')
        out5.mkdir()
        long = [f'{py} "import time; time.sleep(60)" #{i}' for i in range(3)]
        r = Runner(trees[:1], long, out5)
        timer = threading.Timer(2, r.interrupt)
        timer.start()
        start = time.monotonic()
        s = r.run()
        timer.join()
        assert time.monotonic() - start < 30, 'interrupt did not stop the running command'
        assert s['commands'] == 3 and not r.running, s
        reasons = sorted(f.get('reason') for f in s['failed'])
        assert reasons == ['did not run', 'did not run', 'stopped by interrupt'], reasons
        # The quick checks run first and alone; a failure there leaves every other command unrun.
        out6 = Path(tmp, 'out6')
        out6.mkdir()
        slow, lint = f'{py} "import time; time.sleep(0.2)" #slow', f'{py} "import sys; sys.exit(1)" #lint'
        s = Runner(trees, [slow, lint], out6, quick=[lint], others=lambda: []).run()
        assert [r['command'] for r in s['results'] if r.get('rc') is not None] == [lint], s
        assert 'quick check failed' in [f for f in s['failed'] if f['command'] == slow][0]['reason'], s
        assert [r['command'] for r in lines(out6 / 'results.jsonl')] == [lint]
        # A resumed command is not run again and counts as passed; the others run.
        out7 = Path(tmp, 'out7')
        out7.mkdir()
        earlier = dict(command=lint, rc=0, seconds=5, log='x/001.log', run='first', tree=str(trees[0]), runs=[])
        s = Runner(trees, [slow, lint], out7, quick=[lint], done={lint: earlier, 'gone': earlier}).run()
        assert s['commands'] == 2 and s['passed'] == 2 and not s['failed'], s
        assert sorted(r['run'] for r in s['results']) == ['first', 'resumed'], s
        # --resume reads what passed at this head from an earlier run directory, and nothing from another head.
        global ROOT
        real_root, ROOT = ROOT, Path(tmp)
        try:
            for name, head, rc in (('20260101-000000-1', 'aaa', 0), ('20260101-000001-2', 'bbb', 0),
                                   ('20260101-000002-3', 'aaa', 1)):
                d = Path(tmp, 'target/gate_run', name)
                d.mkdir(parents=True)
                (d / 'head.txt').write_text(head + '\n')
                (d / 'results.jsonl').write_text(json.dumps(dict(earlier, command=name, rc=rc, log='001.log'))
                                                 + '\n{"cut off')
            got = passed_before('aaa', [d.name for d in runs()])
            assert list(got) == ['20260101-000000-1'] and got['20260101-000000-1']['log'] \
                == '20260101-000000-1/001.log', got
            # A finished run reports its summary's status; one without a summary or a live runner is stopped.
            d = runs()[0]
            (d / 'commands.txt').write_text('a\n')
            assert status(d) == 4
            (d / 'runner.pid').write_text(str(os.getpid()))
            assert status(d) == (3 if 'gate_run.py' in ' '.join(sys.argv) else 4)
            (d / 'summary.json').write_text(json.dumps(dict(needs_review=[], failed=[])))
            assert status(d) == 0
        finally:
            ROOT = real_root
    print('gate_run: self-test ok')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
