"""Reference outputs for the differential test of the HolyC back end.

Usage:
  py -I tools/scripts/diff_ref.py [Name ...]     run each holyc/tests/diff/Name.HC whose Name.txt
                                                 is missing or older than the program
  py -I tools/scripts/diff_ref.py --all          run every program again

Each program runs on the reference machine (tos_ref.py run), one at a time because the
runs share vm/run.img. What it printed is saved as Name.txt with carriage returns removed;
tos_ref.py already drops the cursor byte, the trailing NUL and the word-wrap command.
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import tos_ref   # noqa: E402

DIFF = os.path.join(os.path.dirname(os.path.dirname(HERE)), 'holyc', 'tests', 'diff')


def stale(name):
    prog, ref = (os.path.join(DIFF, name + ext) for ext in ('.HC', '.txt'))
    return not os.path.exists(ref) or os.path.getmtime(ref) < os.path.getmtime(prog)


def main(args):
    every = sorted(f[:-3] for f in os.listdir(DIFF) if f.endswith('.HC'))
    if args == ['--all']:
        names = every
    elif args:
        names = args
    else:
        names = [n for n in every if stale(n)]
    for name in names:
        print(name, flush=True)
        text = tos_ref.run(os.path.join(DIFF, name + '.HC'), 60)
        with open(os.path.join(DIFF, name + '.txt'), 'wb') as f:
            f.write(text.replace('\r', '').encode('latin-1'))


if __name__ == '__main__':
    main(sys.argv[1:])
