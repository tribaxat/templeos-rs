"""Boot-profile selection (AD6, issue #37, I54, #775): seven boots of the debug kernel under QEMU.

Usage: py -I tools/scripts/test_profile.py

Each case boots with -accel whpx unless TOS_QEMU_ARGS says otherwise:
  default:       no Profile.TXT; the compatibility profile boots to the desktop and "Reboot;" ends it;
  compatibility: Profile.TXT "compatibility" with CR LF; the same;
  modern:        Profile.TXT "modern", with -cpu host added; the modern profile (#38) checks the CPU,
                 builds its own page tables and mounts the RAM disk, finds neither /Modern/Run.TXT nor
                 the session supervisor /Modern/Session.ELF in the original tree and halts without running the compatibility kernel, the compiler or HolyC;
  invalid:       Profile.TXT "Modern"; the kernel refuses it and halts the same way;
  too-large:     Profile.TXT "modern" and 59 spaces, 65 bytes, over the 64-byte limit; refused the same way.
The first five use run_kernel's default KERNEL_ADAM=dev build. The last two build without it, like
release and installed kernels (#775):
  eve-default:   no Profile.TXT; the modern profile is the default and halts as in "modern";
  eve-compatibility: Profile.TXT "compatibility"; refused like an unknown name.
The serial log is the oracle; the guest events profile.modern and profile.invalid are checked in the
two halting cases. Needs TOS_TREE or extracted/TempleOS. Every boot is recorded in target/runs/.
Exits 1 if any case fails.
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import run_kernel  # noqa: E402

COMPAT = ['Adam task ready']
NEVER_RUNS = ['Adam task ready', 'RAM disk mounted', 'page tables active']
MODERN = ['boot profile: modern', 'modern profile refused: /Modern/Session.ELF is missing; nothing runs', 'halted']
# name, Profile.TXT (None: none), keys, lines that must appear, lines that must not, event that must appear,
# and whether the kernel is the KERNEL_ADAM=dev build
CASES = [
    ('default', None, run_kernel.REBOOT, ['boot profile: compatibility (default)', *COMPAT],
     ['boot profile: modern'], None),
    ('compatibility', b'compatibility\r\n', run_kernel.REBOOT,
     ['boot profile: compatibility (Profile.TXT)', *COMPAT], ['boot profile: modern'], None),
    ('modern', b'modern', None, MODERN, ['Adam task ready', 'page tables active:', 'compiler ready'],
     'profile.modern'),
    ('invalid', b'Modern', None,
     ['boot profile refused: Profile.TXT names no known profile (compatibility or modern)', 'halted'],
     NEVER_RUNS + ['boot profile: modern', 'boot profile: compatibility'], 'profile.invalid'),
    ('too-large', b'modern' + b' ' * 59, None, ['boot profile refused: Profile.TXT is too large', 'halted'],
     NEVER_RUNS + ['boot profile: modern', 'boot profile: compatibility'], 'profile.invalid'),
    ('eve-default', None, None, MODERN, ['Adam task ready', 'page tables active:', 'compiler ready',
                                         'boot profile: compatibility'], 'profile.modern', False),
    ('eve-compatibility', b'compatibility\n', None,
     ['boot profile refused: Profile.TXT names compatibility, which only a KERNEL_ADAM=dev kernel boots',
      'halted'], NEVER_RUNS + ['boot profile: modern', 'boot profile: compatibility'], 'profile.invalid', False),
]


def main():
    os.environ.setdefault('TOS_QEMU_ARGS', '-accel whpx')
    base = os.environ['TOS_QEMU_ARGS']
    failed = 0
    for name, profile, keys, want, never, event, *adam in CASES:
        # The modern profile refuses a CPU without SMEP and SMAP before it reads the RAM disk.
        host = name in ('modern', 'eve-default') and 'whpx' in base and '-cpu' not in base
        os.environ['TOS_QEMU_ARGS'] = base + ' -cpu host' if host else base
        build_env = None if adam != [False] else {'KERNEL_ADAM': None}
        log = run_kernel.run(90, keys=keys, boot_profile=profile, build_env=build_env)
        lines = log.splitlines()
        missing = [w for w in want if w not in lines]
        if event and not any(line.startswith('@TOS-EVENT\t1\tdiagnostic\terror\t' + event + '\t')
                             for line in lines):
            missing.append('event ' + event)
        found = [n for n in never if any(line.startswith(n) for line in lines)]
        bad = missing or found
        failed += bool(bad)
        print(f'case {name}: {"FAIL" if bad else "ok"}')
        if bad:
            print('  missing:', missing, 'unexpected:', found)
    print('failed cases:', failed)
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
