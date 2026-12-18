"""Runs this branch's gate commands on the VM lanes an owner holds (GT7, docs/Gate-Speed-Plan.md).

Usage: py -I tools/scripts/gate_run.py WORKTREE...       one worktree per granted lane, at this checkout's head
       py -I tools/scripts/gate_run.py --commands FILE WORKTREE...   run FILE's lines instead of --gates
       py -I tools/scripts/gate_run.py --test            self-test with fake commands, no git or VM

It takes the commands of `gate_overlap.py --gates`, prepares each worktree once with `gate_overlap.py
--prepare`, and lets one worker per worktree take the next command from a shared queue, longest first by the
times of earlier runs. Every command runs with stdin closed, so a child that reads stdin (WSL does) cannot
stall it. A command that fails is rerun once, alone, after the queue is empty, and only when no other QEMU is
running (D38): a pass then is recorded as flaky and needs a row in docs/Gate-Flakes.md. Logs and summary.json
go to target/gate_run/<time>/ of this checkout. The runner never grants lanes; it uses the worktrees given.
"""
import datetime
import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script directory from sys.path
ROOT = Path(__file__).resolve().parents[2]
TIMES = ROOT / 'target/gate_run/times.json'
UNKNOWN = 10 ** 6   # never-timed commands go first, as the longest might be among them


def git(cwd, *args):
    return subprocess.run(['git', '-C', str(cwd), *args], capture_output=True, text=True, check=True).stdout.strip()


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


def qemu_count():
    if os.name == 'nt':
        out = subprocess.run(['tasklist', '/FI', 'IMAGENAME eq qemu-system-x86_64.exe'],
                             capture_output=True, text=True).stdout
        return out.count('qemu-system-x86_64.exe')
    return len(subprocess.run(['pgrep', '-f', 'qemu-system'], capture_output=True, text=True).stdout.split())


def stop(proc):
    """Ends a command and every process it started (QEMU, cargo), not only the shell."""
    if proc.poll() is not None:
        return
    if os.name == 'nt':
        subprocess.run(['taskkill', '/T', '/F', '/PID', str(proc.pid)], capture_output=True)
    else:
        os.killpg(proc.pid, 9)


class Runner:
    def __init__(self, trees, commands, out, times=None, others=qemu_count):
        self.trees, self.out, self.others = [Path(t) for t in trees], Path(out), others
        self.times = times or {}
        order = sorted(commands, key=lambda c: -self.times.get(c, UNKNOWN))
        self.todo = queue.Queue()
        for c in order:
            self.todo.put(c)
        self.results, self.running, self.lock = [], set(), threading.Lock()
        self.seq = 0

    def run_one(self, tree, cmd, tag):
        with self.lock:
            self.seq += 1
            log = self.out / f'{self.seq:03d}-{tree.name}.log'
        start = time.monotonic()
        flags = subprocess.CREATE_NEW_PROCESS_GROUP if os.name == 'nt' else 0
        with open(log, 'wb') as f:
            proc = subprocess.Popen(cmd, shell=True, cwd=tree, stdin=subprocess.DEVNULL, stdout=f,
                                    stderr=subprocess.STDOUT, creationflags=flags,
                                    start_new_session=os.name != 'nt')
            with self.lock:
                self.running.add(proc)
            try:
                rc = proc.wait()
            finally:
                with self.lock:
                    self.running.discard(proc)
        result = dict(command=cmd, tree=str(tree), rc=rc, seconds=round(time.monotonic() - start),
                      log=log.name, run=tag)
        with self.lock:
            self.results.append(result)
        print(f'{"ok  " if rc == 0 else "FAIL"} {result["seconds"]:5}s {tree.name:20} {cmd}', flush=True)
        return result

    def worker(self, tree):
        while True:
            try:
                cmd = self.todo.get_nowait()
            except queue.Empty:
                return
            self.run_one(tree, cmd, 'first')

    def run(self):
        threads = [threading.Thread(target=self.worker, args=(t,), daemon=True) for t in self.trees]
        try:
            for t in threads:
                t.start()
            for t in threads:
                while t.is_alive():
                    t.join(0.5)
            for failed in [r for r in self.results if r['rc'] != 0]:
                others = self.others()
                if others:
                    print(f'no rerun of {failed["command"]}: {others} other QEMU running', flush=True)
                    failed['rerun'] = f'skipped: {others} other QEMU'
                    continue
                again = self.run_one(self.trees[0], failed['command'], 'rerun alone')
                failed['rerun'] = 'pass' if again['rc'] == 0 else 'fail'
        except KeyboardInterrupt:
            with self.lock:
                for proc in list(self.running):
                    stop(proc)
            raise
        return self.summary()

    def summary(self):
        first = [r for r in self.results if r['run'] == 'first']
        failed = [r for r in first if r['rc'] != 0 and r.get('rerun') != 'pass']
        flaky = [r for r in first if r['rc'] != 0 and r.get('rerun') == 'pass']
        return dict(commands=len(first), passed=len(first) - len(failed) - len(flaky), flaky=flaky,
                    failed=failed, results=self.results)


def main(args):
    if args == ['--test']:
        return test()
    commands = None
    if args[:1] == ['--commands']:
        commands = [c for c in Path(args[1]).read_text(encoding='utf-8').splitlines() if c.strip()]
        args = args[2:]
    if not args or any(a.startswith('-') for a in args):
        raise SystemExit(__doc__)
    import gate_overlap
    head = git(ROOT, 'rev-parse', 'HEAD')
    check_worktrees(args, head)
    commands = commands or gate_overlap.branch_gates()
    out = ROOT / 'target/gate_run' / datetime.datetime.now().strftime('%Y%m%d-%H%M%S')
    out.mkdir(parents=True)
    listed = out / 'commands.txt'
    listed.write_text('\n'.join(commands) + '\n', encoding='utf-8', newline='\n')
    for t in args:   # once per worktree, one after another: they share the SDK compiler cache
        subprocess.run([sys.executable, '-I', 'tools/scripts/gate_overlap.py', '--prepare', str(listed)], cwd=t,
                       stdin=subprocess.DEVNULL, check=True)
    times = json.loads(TIMES.read_text(encoding='utf-8')) if TIMES.exists() else {}
    print(f'{len(commands)} commands on {len(args)} lanes at {head[:8]}, logs in {out}', flush=True)
    s = Runner(args, commands, out, times).run()
    times.update({r['command']: r['seconds'] for r in s['results'] if r['run'] == 'first' and r['rc'] == 0})
    TIMES.write_text(json.dumps(times, indent=1, sort_keys=True), encoding='utf-8', newline='\n')
    (out / 'summary.json').write_text(json.dumps(dict(head=head, **s), indent=1), encoding='utf-8', newline='\n')
    print(f'{s["passed"]} passed, {len(s["flaky"])} flaky (add rows to docs/Gate-Flakes.md), '
          f'{len(s["failed"])} failed, of {s["commands"]}')
    for r in s['flaky'] + s['failed']:
        print(f'  {"flaky" if r in s["flaky"] else "FAIL "} {r["command"]}  ({r["log"]}, rerun {r.get("rerun")})')
    return 0 if not s['failed'] else 1


def test():
    import tempfile
    py = f'"{sys.executable}" -c'
    with tempfile.TemporaryDirectory() as tmp:
        trees = [Path(tmp, f'lane{i}') for i in (1, 2)]
        for t in trees:
            t.mkdir()
        mark = Path(tmp, 'once').as_posix()
        commands = [
            f'{py} "import time; time.sleep(0.3)"',
            f'{py} "import sys; sys.stdin.read()"',   # must see EOF at once, not the runner's input
            f'{py} "import os, sys; p=\'{mark}\'; e=os.path.exists(p); open(p, \'w\').close(); sys.exit(0 if e else 1)"',
            f'{py} "import sys; sys.exit(3)"',
        ] + [f'{py} "pass" #{i}' for i in range(5)]
        out = Path(tmp, 'out')
        out.mkdir()
        s = Runner(trees, commands, out, {commands[0]: 50}, others=lambda: 0).run()
        firsts = sorted(r['command'] for r in s['results'] if r['run'] == 'first')
        assert firsts == sorted(commands), 'a command was skipped or run twice'
        assert {r['tree'] for r in s['results']} == {str(t) for t in trees}, 'a lane took no work'
        assert [r['command'] for r in s['flaky']] == [commands[2]], s['flaky']
        assert [r['command'] for r in s['failed']] == [commands[3]], s['failed']
        assert s['commands'] == 9 and s['passed'] == 7, s
        # With another QEMU running, a failure is not rerun and stays failed.
        os.remove(mark)
        out2 = Path(tmp, 'out2')
        out2.mkdir()
        s = Runner(trees[:1], [commands[2]], out2, others=lambda: 1).run()
        assert s['failed'] and s['failed'][0]['rerun'].startswith('skipped'), s
    print('gate_run: self-test ok')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
