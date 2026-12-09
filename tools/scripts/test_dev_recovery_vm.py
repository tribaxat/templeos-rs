"""AD4 real WHPX recovery acceptance, using the existing runner without mocks.

Usage: py -I tools/scripts/test_dev_recovery_vm.py <new-evidence-directory>
       py -I tools/scripts/test_dev_recovery_vm.py --check <recorded-run-directory>

Needs the VM/cargo leases, QEMU/OVMF, Rust and TOS_TREE. Saves complete run copies,
commands, source variants and compiler/acceptance diagnostics. Never edits kernel
sources. A bad RUSTFLAGS option is the controlled real cargo build failure; -S
holds QEMU before its first instruction to exercise boot-timeout recovery.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_kernel  # noqa: E402

ROOT = Path(run_kernel.ROOT)
GOOD = b'Print("ad4 answer %d\\n",6*7);\n'
BAD = b'Print("ad4 answer %d\\n",6*7-1);\n'


def hashes(directory):
    return {p.relative_to(directory).as_posix(): run_kernel.sha256(p)
            for p in sorted(directory.rglob('*')) if p.is_file()}


def accepted(directory):
    manifest = json.loads((directory / 'run.json').read_text())
    evidence = manifest['guest_events']
    result = manifest['result']
    clean = (evidence['error'] is None and evidence['limit'] is None
             and evidence['counters'] is not None
             and all(evidence['counters'][k] == 0 for k in
                     ('malformed_lines', 'oversized_lines', 'truncated_lines')))
    event = {'version': 1, 'kind': 'test', 'name': 'Test', 'outcome': 'pass'}
    lines = (directory / 'serial.log').read_bytes().decode('latin-1').splitlines()
    ok = (clean and event in evidence['events'] and 'ad4 answer 42' in lines
          and not result.get('timed_out', True) and 'failed_stage' not in result)
    return ok, f"accepted={ok}; clean events={clean}; expected line='ad4 answer 42'"


def main():
    status = subprocess.check_output(['git', 'status', '--porcelain'], cwd=ROOT, text=True)
    assert not status, 'run acceptance from a clean committed tree'
    out = Path(sys.argv[1]).resolve()
    out.mkdir(parents=True, exist_ok=False)
    env = os.environ.copy()
    for key in list(env):
        if key.startswith('KERNEL_') or key in ('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'TOS_DEBUGKEY_TRACE',
                                              'TOS_TEST_HC', 'CARGO_TARGET_DIR'):
            del env[key]
    env.update(CARGO_BUILD_JOBS='4', TOS_QEMU_ARGS='-accel whpx', TOS_RUNS_KEEP='100', TOS_IMAGE='')
    sample = out / 'Sample.HC'
    sentinel = out / 'unrelated-work.txt'
    sentinel.write_bytes(b'Unrelated work must survive every candidate and recovery.\n')
    sentinel_hash = run_kernel.sha256(sentinel)
    sample.write_bytes(GOOD)
    (out / 'successful.HC').write_bytes(GOOD)
    (out / 'failed.HC').write_bytes(BAD)
    report = {'source_head': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
              'specification': 'Test emits a clean pass event and exactly the line ad4 answer 42, without timeout.',
              'source_dirty': False, 'runs': {}, 'sentinel_sha256': sentinel_hash}
    baseline = None
    original = None
    shared = {}

    def preserved():
        if baseline is not None:
            assert hashes(original) == baseline, 'original last-good run changed'
            assert hashes(out / 'successful') == baseline, 'archived last-good record changed'
            assert all(run_kernel.sha256(p) == sha for p, sha in shared.items()), 'shared boot inputs changed'

    def attempt(name, args, changes=None, want=0):
        before = set((ROOT / 'target/runs').glob('*'))
        settings = env | (changes or {})
        cmd = [sys.executable, '-I', 'tools/scripts/run_kernel.py', *args]
        started = time.monotonic()
        with (out / (name + '.stdout')).open('wb') as stdout, (out / (name + '.stderr')).open('wb') as stderr:
            with subprocess.Popen(cmd, cwd=ROOT, env=settings, stdout=stdout, stderr=stderr) as process:
                try:
                    returncode = process.wait(timeout=600)
                except subprocess.TimeoutExpired:
                    # WHPX is Windows-only. Kill only this runner's tree, including its own QEMU/cargo.
                    subprocess.run(['taskkill', '/PID', str(process.pid), '/T', '/F'], check=True)
                    process.wait(timeout=30)
                    raise
        created = set((ROOT / 'target/runs').glob('*')) - before
        created = [p for p in created if p.is_dir()]
        assert len(created) == 1, created
        record = created[0]
        saved = out / name
        shutil.copytree(record, saved)
        manifest = json.loads((saved / 'run.json').read_text())
        report['runs'][name] = {'command': cmd, 'environment': {k: settings.get(k) for k in
                               ('TOS_QEMU_ARGS', 'TOS_TEST_HC', 'RUSTFLAGS', 'CARGO_BUILD_JOBS', 'TOS_IMAGE')},
                               'exit': returncode, 'elapsed_seconds': round(time.monotonic() - started, 2),
                               'id': manifest['id'], 'result': manifest['result']}
        (out / 'summary.json').write_text(json.dumps(report, indent=2) + '\n', newline='\n')
        assert returncode == want, (name, returncode, want)
        assert run_kernel.sha256(sentinel) == sentinel_hash
        preserved()
        print(f'{name}: exit {returncode}, run {manifest["id"]}', flush=True)
        return saved, manifest

    def check(name, directory, want):
        cmd = [sys.executable, '-I', __file__, '--check', str(directory)]
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=30)
        (out / (name + '.acceptance.txt')).write_text(result.stdout + result.stderr, newline='\n')
        report['runs'][name]['acceptance'] = {'command': cmd, 'exit': result.returncode, 'output': result.stdout}
        assert result.returncode == want, result.stdout + result.stderr
        return result.stdout.strip()

    good, manifest = attempt('successful', ['120'], {'TOS_TEST_HC': str(sample)})
    check('successful', good, 0)
    baseline = hashes(good)
    original = ROOT / manifest['dir']
    shared = {str(p): run_kernel.sha256(p) for p in
              (ROOT / 'target/x86_64-unknown-uefi/debug/kernel.efi', Path(run_kernel.IMAGE))}
    # Archive exact firmware too: replay checks these installed paths against recorded hashes.
    firmware = out / 'firmware'
    firmware.mkdir()
    for key in ('code', 'vars_template'):
        shutil.copyfile(manifest['firmware'][key], firmware / Path(manifest['firmware'][key]).name)

    failed, build = attempt('build-error', ['120'], {'RUSTFLAGS': '--ad4-deliberate-invalid-option'}, want=1)
    assert build['result']['failed_stage'] == 'build', build
    assert 'cargo build failed' in build['result']['error']
    assert 'ad4-deliberate-invalid-option' in (out / 'build-error.stderr').read_text()
    assert all(run_kernel.sha256(p) == sha for p, sha in shared.items())

    hang, hung = attempt('boot-timeout', ['5'], {'TOS_QEMU_ARGS': '-accel whpx -S'})
    assert hung['result']['timed_out'] and hung['result']['qemu_exit'] == 0
    assert hung['result']['serial_bytes'] == 0, 'CPU unexpectedly ran with -S'
    assert 'no exit after 5 s; QEMU stopped' in (out / 'boot-timeout.stderr').read_text()

    sample.write_bytes(BAD)
    bad, bad_manifest = attempt('acceptance-failure', ['120'], {'TOS_TEST_HC': str(sample)})
    diagnostic = check('acceptance-failure', bad, 1)
    assert {'version': 1, 'kind': 'test', 'name': 'Test', 'outcome': 'pass'} in bad_manifest['guest_events']['events']
    assert 'ad4 answer 41' in (bad / 'serial.log').read_text()
    (out / 'acceptance.txt').write_text(diagnostic + '\n', newline='\n')
    report['acceptance_failure'] = diagnostic
    bad_replay, bad_replayed = attempt('failed-replay', ['--replay', str(bad)])
    check('failed-replay', bad_replay, 1)
    assert bad_replayed['replay_of']['id'] == bad_manifest['id']
    assert 'ad4 answer 41' in (bad_replay / 'serial.log').read_text()
    # Revert only this owned candidate, after verifying nobody else changed its bytes.
    assert sample.read_bytes() == BAD
    sample.write_bytes(GOOD)
    assert run_kernel.sha256(sentinel) == sentinel_hash

    restored, restored_manifest = attempt('restored-source', ['120'], {'TOS_TEST_HC': str(sample)})
    check('restored-source', restored, 0)
    assert 'replay_of' not in restored_manifest, 'restored source must be built and booted afresh'
    assert restored_manifest['test']['sha256'] == manifest['test']['sha256']

    recovered, replay = attempt('recovered', ['--replay', str(good)])
    diagnostic = check('recovered', recovered, 0)
    assert replay['replay_of']['id'] == manifest['id']
    for key in ('build', 'image', 'test', 'firmware'):
        assert replay[key] == manifest[key], key
    for path in ('esp/EFI/BOOT/BOOTX64.EFI', 'esp/TempleOS.IMG', 'esp/Test.HC'):
        assert run_kernel.sha256(recovered / path) == run_kernel.sha256(good / path)
    # Exercise production refusal on a mutated copy, never the retained original.
    mutated = out / 'mutated-candidate'
    shutil.copytree(bad, mutated)
    (mutated / 'esp/Test.HC').write_bytes(b'changed after recording')
    _, refused = attempt('refused', ['--replay', str(mutated)], want=1)
    assert refused['result']['failed_stage'] == 'replay'
    assert 'does not match the recording' in refused['result']['error']
    preserved()
    assert sample.read_bytes() == GOOD
    report.update(accepted=True, baseline_hashes=baseline, final_sentinel_sha256=run_kernel.sha256(sentinel),
                  recovery=diagnostic, firmware_hashes=hashes(firmware),
                  original_run=original.relative_to(ROOT).as_posix(),
                  original_final_hashes=hashes(original),
                  shared_final_hashes={Path(p).relative_to(ROOT).as_posix(): run_kernel.sha256(p) for p in shared})
    (out / 'summary.json').write_text(json.dumps(report, indent=2) + '\n', newline='\n')
    print(f'AD4 recovery accepted; complete records in {out}', flush=True)


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--check':
        ok, diagnostic = accepted(Path(sys.argv[2]))
        print(diagnostic)
        sys.exit(0 if ok else 1)
    elif len(sys.argv) == 2:
        main()
    else:
        raise SystemExit(__doc__)
