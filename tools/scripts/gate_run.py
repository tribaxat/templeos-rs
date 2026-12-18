"""Runs this branch's gate commands on the VM lanes an owner holds (GT7, docs/Gate-Speed-Plan.md).

Usage: py -I tools/scripts/gate_run.py [--timeout S] WORKTREE...   one worktree per granted lane, at this head
       py -I tools/scripts/gate_run.py [--timeout S] --commands FILE WORKTREE...   FILE's lines, not --gates
       py -I tools/scripts/gate_run.py --test   self-test with fake commands, no git or VM

It takes the commands of `gate_overlap.py --gates` (or FILE), prepares each worktree once with `gate_overlap.py
--prepare`, and lets one worker per worktree take the next command from a shared queue, longest first by the
times of earlier runs. Every command runs with stdin closed, so a child that reads stdin (WSL does) cannot
stall it, and is stopped with its whole process tree after --timeout seconds (default 7200).

Commands are trusted input: they run through the shell in the worktree. Each must be `py -I tools/scripts/
<name>.py [args]` or `cargo [args]`; anything else is refused before the run starts.

Failures follow docs/Gate-Flakes.md (D38). A failed gate with a row in that register is rerun once, in the
worktree it failed in, after the queue is empty and only while no QEMU runs; the QEMU list at rerun start and
both runs' directories go into summary.json. A rerun pass is "needs review": the reviewer still matches the
failed log against the row. Any other failure is final. Exit status: 0 all passed, 2 passed only with reruns
that need review, 1 otherwise. Logs, commands.txt and summary.json go to target/gate_run/<time>-<pid>/.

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
TIMES = ROOT / 'target/gate_run/times.json'
FLAKES = ROOT / 'docs/Gate-Flakes.md'
UNKNOWN = 10 ** 6   # never-timed commands go first, as the longest might be among them
ALLOWED = re.compile(r'(py -I tools/scripts/[\w-]+\.py|cargo)( [\w./=:,-]+)*')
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
    """The script names with a row in the flake register, from the first column of its table."""
    if not Path(path).exists():
        return set()
    return set(re.findall(r'^\| `(?:tools/scripts/)?([\w-]+\.py)` \|', Path(path).read_text(encoding='utf-8'), re.M))


def script(cmd):
    return next((t.rsplit('/', 1)[-1] for t in cmd.split() if t.endswith('.py')), None)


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
    def __init__(self, trees, commands, out, times=None, others=qemu_list, rows=frozenset(), timeout=7200):
        self.trees, self.out, self.others, self.rows = [Path(t) for t in trees], Path(out), others, set(rows)
        self.given, self.timeout, self.times = list(commands), timeout, times or {}
        self.todo = queue.Queue()
        for c in sorted(self.given, key=lambda c: -self.times.get(c, UNKNOWN)):
            self.todo.put(c)
        self.results, self.running, self.lock = [], set(), threading.Lock()
        self.stopping = threading.Event()
        self.seq = 0

    def run_one(self, tree, cmd, tag):
        with self.lock:
            self.seq += 1
            log = self.out / f'{self.seq:03d}-{tree.name}.log'
        start, rc, reason = time.monotonic(), None, None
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
        except BaseException as e:   # a lost command must not vanish from the summary
            rc, reason = -1, reason or f'{type(e).__name__}: {e}'
        if self.stopping.is_set() and rc != 0 and not reason:
            reason = 'stopped by interrupt'
        text = log.read_text(encoding='utf-8', errors='replace') if log.exists() else ''
        result = dict(command=cmd, tree=str(tree), rc=rc, seconds=round(time.monotonic() - start), log=log.name,
                      run=tag, runs=sorted(set(RUN_DIR.findall(text))))
        if reason:
            result['reason'] = reason
        with self.lock:
            self.results.append(result)
        print(f'{"ok  " if rc == 0 else "FAIL"} {result["seconds"]:5}s {tree.name:20} {cmd}'
              + (f'  ({reason})' if reason else ''), flush=True)
        return result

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
        name = script(failed['command'])
        if name not in self.rows:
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
            for t in threads:
                t.start()
            for t in threads:
                while t.is_alive():
                    t.join(0.5)
            for failed in [r for r in self.results if r['rc'] != 0 and r['run'] == 'first']:
                if self.stopping.is_set():
                    break
                self.rerun(failed)
        except KeyboardInterrupt:
            self.interrupt()
            for t in threads:
                t.join()
            raise
        finally:
            if self.stopping.is_set():
                for t in threads:
                    t.join()
        return self.summary()

    def summary(self):
        first = {r['command']: r for r in self.results if r['run'] == 'first'}
        missing = [dict(command=c, rc=None, reason='did not run', run='first') for c in self.given if c not in first]
        rows = list(first.values()) + missing
        assert len(rows) == len(self.given), 'every command is accounted for once'
        review = [r for r in rows if r['rc'] != 0 and r.get('rerun') == 'pass']
        failed = [r for r in rows if r['rc'] != 0 and r.get('rerun') != 'pass']
        return dict(commands=len(rows), passed=len(rows) - len(review) - len(failed), needs_review=review,
                    failed=failed, results=self.results + missing)


def main_tree():
    """The main checkout, the first worktree git lists; it holds extracted/ and vm/."""
    return Path(git(ROOT, 'worktree', 'list', '--porcelain').splitlines()[0][len('worktree '):])


def main(args):
    if args == ['--test']:
        return test()
    timeout, commands = 7200, None
    if args[:1] == ['--timeout'] and len(args) > 1 and args[1].isdigit():
        timeout, args = int(args[1]), args[2:]
    if args[:1] == ['--commands']:
        if len(args) < 2:
            raise SystemExit(__doc__)
        commands = [c.strip() for c in Path(args[1]).read_text(encoding='utf-8').splitlines() if c.strip()]
        check_commands(commands)
        args = args[2:]
    if not args or any(a.startswith('-') for a in args):
        raise SystemExit(__doc__)
    if os.environ.get('CARGO_TARGET_DIR'):
        raise SystemExit('unset CARGO_TARGET_DIR: each lane worktree must build in its own target/')
    os.environ.setdefault('CARGO_BUILD_JOBS', '4')
    if 'TOS_TREE' not in os.environ:
        tree = main_tree() / 'extracted/TempleOS'
        if not tree.is_dir():
            raise SystemExit('set TOS_TREE to an extracted TempleOS tree; the main checkout has none')
        os.environ['TOS_TREE'] = str(tree)
    head = git(ROOT, 'rev-parse', 'HEAD')
    check_worktrees(args, head)
    if commands is None:
        out = subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--gates'], cwd=ROOT,
                             capture_output=True, text=True, check=True).stdout
        commands = [c for c in out.splitlines() if c.strip()]
        check_commands(commands)
    out = ROOT / 'target/gate_run' / f'{datetime.datetime.now():%Y%m%d-%H%M%S}-{os.getpid()}'
    out.mkdir(parents=True)
    listed = out / 'commands.txt'
    listed.write_text('\n'.join(commands) + '\n', encoding='utf-8', newline='\n')
    for t in args:   # once per worktree, one after another: they share the SDK compiler cache
        subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--prepare', str(listed)], cwd=t,
                       stdin=subprocess.DEVNULL, check=True)
    times = json.loads(TIMES.read_text(encoding='utf-8')) if TIMES.exists() else {}
    print(f'{len(commands)} commands on {len(args)} lanes at {head[:8]}, logs in {out}', flush=True)
    s = Runner(args, commands, out, times, rows=flake_rows(), timeout=timeout).run()
    times.update({r['command']: r['seconds'] for r in s['results'] if r['run'] == 'first' and r['rc'] == 0})
    TIMES.write_text(json.dumps(times, indent=1, sort_keys=True), encoding='utf-8', newline='\n')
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
    for bad in ([], ['rm -rf /'], ['py -I tools/scripts/x.py; rm x']):
        try:
            check_commands(bad)
            raise AssertionError(f'accepted {bad}')
        except SystemExit:
            pass
    assert script('py -I tools/scripts/test_ad25_repair.py --from x') == 'test_ad25_repair.py'
    assert {'test_kernel_diff.py', 'test_ad8_install.py'} <= flake_rows(), flake_rows()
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
    print('gate_run: self-test ok')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
