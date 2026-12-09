"""Demo/MultiCore on the Rust kernel against the original, at several core counts.

Usage: py -I tools/scripts/test_multicore.py [cores ...]      (default: 1 2 4)

For each core count, test_multicore.HC runs on the reference machine (tos_ref.py) and on the Rust
kernel's desktop (run_kernel.py, typed into a third terminal), both with TOS_QEMU_ARGS
"-accel whpx -smp <cores>". It runs each demo in a terminal of its own and prints that terminal's
document between "mc: begin <name>" and "mc: end"; the kernel copies it to the serial log. MPAdd's
document is also captured as MPAddVal at its first PressAKey, before it clears its sums; each
sum must be N*(N+1)/2 on both machines. Both machines must print every demo (Palindrome needs the
Bible file), and at 2 or more cores also the five that need two cores and CPURep.
What depends on timing is left out before the two are compared: times, MPAdd's percentages, the
unlocked count of Lock.HC (only whether the locked count is right stays), CPURep's cycle counts, the
order of Palindrome's lines, which several cores print at once, and of MPPrint only which APs printed
(how many of its jobs ran before it ends, and whether core 0's did, depends on timing). The log must hold
no fault, panic, MP crash or uncaught exception. Logs go to target/multicore/. Needs vm/ref-base.img;
TOS_TREE names a read-only extracted tree, as for run_kernel.py.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import mkimage     # noqa: E402
import run_kernel  # noqa: E402
import tos_ref     # noqa: E402

DRIVER = os.path.join(HERE, 'test_multicore.HC')
OUT = os.path.join(run_kernel.ROOT, 'target/multicore')
TIMEOUT = 900
SORTED = {'MPPrint', 'Palindrome'}
# Sections each machine must print: a missing Bible file or a failed AP start would drop demos silently.
ONE_CORE = {'Lock', 'Primes', 'MPAddVal', 'MPAdd', 'Palindrome'}
TWO_CORES = {'MPRadix', 'MPPrint', 'Interrupts', 'LoadTest', 'CPURep'}


def sections(text):
    """{demo: normalized lines} from the text between the markers."""
    out = {}
    for m in re.finditer(r'^mc: begin (\w+)\n(.*?)^mc: end$', text, re.M | re.S):
        out[m.group(1)] = normalize(m.group(1), m.group(2))
    return out


# Kernel log lines that can fall between the lines of a document in the serial log.
LOG = re.compile(r'(prompt|@TOS-EVENT\t.*|file /.*|Errs:\d+ Warns:.*|throw .* in .*|fun [0-9a-f]+ .*)')


def normalize(name, body):
    # Shifted spaces and the cursor byte, which tos_ref.py already turns into text.
    body = body.replace('\x1f', ' ').replace('\x05', '')
    body = body.replace('$$', '\x00')
    body = re.sub(r'\$[^$\n]*\$', '', body).replace('\x00', '$')
    lines = []
    # The terminal's banner and directory come before the first prompt.
    prompt = re.search(r'^[A-Z]:/\S*>.*$', body, re.M)
    body = body[prompt.end():] if prompt else body
    for line in body.splitlines():
        line = re.sub(r'Time:\s*[-\d.,]+', 'Time:', line).strip()
        line = re.sub(r'^[\d.]+s\b\s*', '', line)   # the command line's time
        if not line or '%' in line or re.match(r'[A-Z]:/\S*>', line) or re.fullmatch(r'[\d.]+s', line):
            continue
        if LOG.fullmatch(line) or name == 'MPRadix' and not re.match(r'QSort|MP Radix|Time:|ans=', line):
            continue   # MPRadix dumps random numbers
        if name == 'MPPrint':   # how many jobs ran by the time it ends depends on timing
            lines += sorted(set(line.split()) - {'CPU0'} - set(lines))
            continue
        if name == 'Lock':
            m = re.match(r'Correct Cnt:(\w+) Actual Cnt:(\w+)', line)
            if m:
                line = f'Correct Cnt:{m.group(1)} ok={m.group(1) == m.group(2)}'
        if name == 'CPURep':
            if 'Cores' not in line:
                continue
            line = re.sub(r'Cores .*', 'Cores', line)
        lines.append(line)
    if name == 'Lock':   # the unlocked count may come out right by chance
        lines = [ln for ln in lines if ln.startswith('Correct')][-1:]
    return sorted(lines) if name in SORTED else lines


def missing(secs, cores):
    """The sections a run at `cores` must have and lacks, sorted."""
    return sorted((ONE_CORE | (TWO_CORES if cores > 1 else set())) - secs.keys())


def mpadd_errors(secs):
    """MPAdd prints Val:<sum of 0..N> before N:<N>, twice per N; [] when all ten are there and right."""
    lines = secs.get('MPAddVal', [])
    pairs = [(a, b) for a, b in zip(lines, lines[1:]) if a.startswith('Val:') and b.startswith('N:')]
    num = [(int(re.sub(r'\D', '', a)), int(re.sub(r'\D', '', b))) for a, b in pairs]
    errors = [f'{v} for N={n}' for v, n in num if v != n * (n + 1) // 2]
    return errors if len(num) == 10 else errors + [f'{len(num)} sums, not 10']


def kernel(cores, image):
    keys = '\x14\x01#include "::/Tmp/MC.HC";Reboot;\n'
    log = run_kernel.run(TIMEOUT, keys=keys, image=image)
    with open(os.path.join(OUT, f'kernel{cores}.log'), 'w', encoding='latin-1') as f:
        f.write(log)
    run = log[log.find('mc: cores'):]   # the boot's own checks fault on purpose
    bad = re.findall(r'^(?:fault 0x.*|.*[Pp]anic.*|MP Crash.*|Except:.*|unbound: .*)$', run, re.M)
    return log.replace('\r', ''), bad


def main():
    counts = [int(a) for a in sys.argv[1:]] or [1, 2, 4]
    tree = os.environ.get('TOS_TREE') or os.path.join(run_kernel.ROOT, 'extracted/TempleOS')
    overlay = os.path.join(OUT, 'tree')
    os.makedirs(os.path.join(overlay, 'Tmp'), exist_ok=True)
    with open(DRIVER, 'rb') as src, open(os.path.join(overlay, 'Tmp/MC.HC'), 'wb') as dst:
        dst.write(src.read())
    image = os.path.join(OUT, 'TempleOS.IMG')
    dirs = [tree, os.path.join(run_kernel.ROOT, 'patches'), overlay]
    with open(image, 'wb') as f:   # LoadTest writes files
        f.write(mkimage.build_image([d for d in dirs if os.path.isdir(d)], 64))
    failed = False
    try:
        for cores in counts:
            os.environ['TOS_QEMU_ARGS'] = f'-accel whpx -smp {cores}'
            ref = tos_ref.run(DRIVER, TIMEOUT).replace('\r', '')
            with open(os.path.join(OUT, f'ref{cores}.txt'), 'w', encoding='latin-1') as f:
                f.write(ref)
            log, bad = kernel(cores, image)
            old, new = sections(ref), sections(log)
            bad += [f'MPAdd {m}' for m in mpadd_errors(new)] + [f'missing {m}' for m in missing(new, cores)]
            bad += [f'reference missing {m}' for m in missing(old, cores)]
            ok = not bad and old == new and 'mc: done' in log and not mpadd_errors(old)
            failed |= not ok
            print(f'{cores} cores: {"same" if ok else "DIFFERENT"}; demos {", ".join(old)}', flush=True)
            for b in bad:
                print(f'  kernel: {b}')
            for name in sorted(old.keys() | new.keys()):
                if old.get(name) != new.get(name):
                    print(f'  {name}: reference {old.get(name)}\n  {name}: kernel    {new.get(name)}')
    finally:
        os.remove(image)
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
