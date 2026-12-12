"""AD6 preemption, cancellation and channel limits, issue #39: scenarios S7 to S10 of
docs/AD6-Process-Contract.md, in one modern-profile boot of the debug kernel under QEMU.

Usage: py -I tools/scripts/test_ad6_sched.py

1. Builds the debug kernel (dev-guest-events) and the fixtures of tools/fixtures/ad6 as
   test_ad6_memory.py does, with sched.rs as the supervisor.
2. Boots the modern profile with TOS_QEMU_ARGS, default "-accel whpx -cpu host"; a WHPX value
   without -cpu gets -cpu host (test_ad6_memory.qemu_args, #332).
3. The oracle is the serial log: the supervisor's AD2 test events S7, S8, S9, S10 and peer all
   pass; the kernel's counts at the start and the end match with no handle, channel or queued
   byte left, and its counts after S10's first and last measured cycle match; every process ended; the
   count of calls that used up the slice rose by exactly one across the supervisor's 30 ms
   `busy` (logged before it and before the `busy 0` after it); both CPU counters match the
   ticks spent in each part of a yielding call, with fresh slices on resume; no "halted" line. The
   bounds of the contract: the largest challenge round trip of S7, converted
   with the kernel's logged time stamp counter frequency, is under T_peer (50 ms); every
   cancellation released its process within T_clean (50 ms); the target is off the CPU at the
   request on one core, so T_stop is 0.
A CPU without SMEP, SMAP, NX or syscall is reported as "not run" (exit 2). Exit 1 on failure.
Needs TOS_TREE or extracted/TempleOS, rustc with the x86_64-unknown-none target.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel  # noqa: E402
import test_ad6_memory as mem  # noqa: E402

IMAGES = [('Sched.ELF', 'sched.rs'), ('Peer.ELF', 'peer.rs'), ('Culprit.ELF', 'culprit.rs')]
TESTS = ['S7', 'S8', 'S9', 'S10', 'stray', 'peer']
T_PEER_MS = 50
T_CLEAN_US = 50_000


def judge(log):
    """(failures, not_run, measurements)."""
    lines = log.splitlines()
    if 'refused: CPU lacks' in log:
        return [], next((l for l in lines if l.startswith('modern CPU:')), 'CPU check refused'), []
    events = {}
    for l in lines:
        if l.startswith('@TOS-EVENT\t1\ttest\t'):
            _, _, _, name, verdict = l.split('\t')
            events[name] = verdict
    bad = [f'test {t}: {events.get(t, "missing")}' for t in TESTS if events.get(t) != 'pass']
    counts = {m.group(1): m.group(2) for m in
              (re.match(r'modern counts (\S+): (.*)', l) for l in lines) if m}
    # The heap may differ between the start and the end (tables grown once), never between S10's
    # first and last measured cycle: the supervisor fills the system log's ring before them (#507).
    for k in ('start', 'end'):
        if k in counts:
            counts[k] = re.sub(r' heap \d+', '', counts[k])
    if 'start' not in counts or counts.get('start') != counts.get('end'):
        bad.append(f'counts differ at the start and the end: {counts}')
    elif not counts['end'].endswith('handles 0 channels 0 queued 0'):
        bad.append(f'counts at the end: {counts["end"]}')
    if 'S10.1' not in counts or counts.get('S10.1') != counts.get('S10.100'):
        bad.append(f'counts differ after S10 cycles 1 and 100: {counts}')
    if 'modern: every process has ended' not in lines:
        bad.append('missing: modern: every process has ended')
    if 'modern: stray interrupts 1' not in lines:
        bad.append('the stray self-IPI was not counted exactly once')
    # The supervisor's 30 ms `busy` call takes 30 ticks, which its return charges (#466). Each
    # `busy` logs the count before it; `busy 0` follows `busy 30`, so the two lines differ by
    # exactly the one call that used up the slice (#513).
    used = [int(n) for n in re.findall(r'^busy: calls that used up the slice (\d+)', log, re.M)]
    if len(used) != 2 or used[1] - used[0] != 1:
        bad.append(f'busy 30 did not use up its slice once: counts before and after {used}')
    # With the peer gone, both counters must match delivered ticks exactly, including
    # the second interval after resuming the same call. Each dispatch gets a fresh slice.
    pattern = re.compile(r'cpu yield: ticks ([0-9]+) busy ([0-9]+) process ([0-9]+) slice ([0-9]+)')
    intervals = [m.groups() for line in lines if (m := pattern.fullmatch(line))]
    if len(intervals) != 2 or any(int(t) == 0 or t != b or t != p or s != '10'
                                  for t, b, p, s in intervals):
        bad.append(f'wrong CPU accounting across yields: {intervals}')
    if any(l == 'halted' or l.startswith('fault 0x') for l in lines):
        bad.append('the kernel halted or dumped a fault')
    got = []
    hz = re.search(r'time stamp counter: (\d+) Hz', log)
    peer = re.search(r'S7 peer max tsc ([0-9a-f]{16})', log)
    if not hz or not peer:
        bad.append('missing: the time stamp counter frequency or S7 round trip')
    else:
        ms = int(peer.group(1), 16) * 1000 / int(hz.group(1))
        got.append(f'T_peer max {ms:.2f} ms (bound {T_PEER_MS})')
        if ms >= T_PEER_MS:
            bad.append(f'T_peer {ms:.2f} ms')
    clean = [int(u) for u in re.findall(r'cancel: not running at the request, released in (\d+) us', log)]
    if not clean:
        bad.append('missing: no cancellation was logged')
    else:
        got.append(f'T_stop 0 ms; T_clean max {max(clean)} us over {len(clean)} cancellations '
                   f'(bound {T_CLEAN_US})')
        if max(clean) >= T_CLEAN_US:
            bad.append(f'T_clean {max(clean)} us')
    return bad, None, got


def main():
    mem.qemu_args()
    mem.build_kernel()
    mem.build_fixtures({}, IMAGES)
    log = run_kernel.run(300, keys=None, image=mem.image(IMAGES), boot_profile=b'modern',
                         ready=('modern', 1))
    bad, not_run, got = judge(log)
    if not_run:
        print('not run:', not_run)
        return 2
    for l in log.splitlines():
        if (l.startswith(('modern counts', 'modern CPU:', 'cpu yield:', 'busy: calls')) or 'S8 ' in l or 'S7 ' in l
                or l.startswith('@TOS-EVENT\t1\ttest\t')):
            print(' ', l.replace('\t', ' '))
    for g in got:
        print(' ', g)
    for b in bad:
        print('FAIL', b)
    print('test_ad6_sched:', 'FAIL' if bad else 'ok')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
