"""Final validation admission under the coordinator lock and bounded boot scheduling."""
import json
import os
import threading
import time
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from datetime import datetime, timezone
from pathlib import Path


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


def capacity():
    value = os.environ.get('TOS_KERNEL_JOBS', '1')
    if value not in ('1', '2'):
        raise SystemExit('TOS_KERNEL_JOBS must be 1 or 2')
    # Selector builds have additional shared outputs outside the plain kernel batch.
    return 1 if os.environ.get('KERNEL_NVME') == 'qemu' else int(value)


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
