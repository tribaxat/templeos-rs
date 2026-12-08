"""Checks that the AD11 prototype's tests catch deliberate mistakes.

Usage: py -I tools/prototypes/ad11/mutants.py [workdir]   (default target/ad11/mutants)

Each mutant is a copy of ad11.rs with one change: swapped channels, a clipping, stride,
allocation-limit or stride-check mistake, mirrored glyph bits, or a shifted presentation.
The script builds each with `rustc --test` and requires its tests to fail. It exits non-zero
when the unmodified file fails or any mutant survives.
"""

import os
import pathlib
import shutil
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
FONT = (HERE / "../../../kernel/src/font.rs").resolve()

MUTANTS = [
    ("bgr-as-rgb", "Order::Bgr => [b, g, r, 0],", "Order::Bgr => [r, g, b, 0],"),
    ("clip-low-edge", "let lo = pos.max(0);", "let lo = pos.max(1);"),
    ("stride-ignored", "(row * self.stride + x0) * 4..(row * self.stride + x1) * 4",
     "(row * self.w + x0) * 4..(row * self.w + x1) * 4"),
    ("no-byte-limit", "if bytes > MAX_BYTES {", "if bytes > usize::MAX - 1 {"),
    ("no-stride-check", "if stride < w {", "if stride < 1 {"),
    ("glyph-mirrored", "bits >> col & 1", "bits >> (7 - col) & 1"),
    ("present-not-centred", "let (left, top) = ((self.w - src.w * scale) / 2,",
     "let (left, top) = ((self.w - src.w * scale) / 2 + 1,"),
]


def rustc():
    found = shutil.which("rustc")
    if found:
        return found
    return str(pathlib.Path.home() / ".cargo/bin/rustc")


def passes(src, work, name):
    rs = work / f"{name}.rs"
    rs.write_text(src, encoding="utf-8", newline="\n")
    exe = work / f"{name}.exe"
    built = subprocess.run([rustc(), "--edition", "2021", "--test", str(rs), "-o", str(exe)],
                           capture_output=True, text=True)
    if built.returncode != 0:
        return None
    return subprocess.run([str(exe)], capture_output=True, text=True, timeout=300).returncode == 0


def main():
    work = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "target/ad11/mutants").resolve()
    work.mkdir(parents=True, exist_ok=True)
    base = (HERE / "ad11.rs").read_text(encoding="utf-8")
    base = base.replace('#[path = "../../../kernel/src/font.rs"]', f'#[path = "{FONT.as_posix()}"]')
    ok = passes(base, work, "original") is True
    print(f"original: {'pass' if ok else 'FAIL'}")
    for name, old, new in MUTANTS:
        if base.count(old) != 1:
            print(f"{name}: pattern not found once")
            ok = False
            continue
        result = passes(base.replace(old, new), work, name)
        caught = result is False
        print(f"{name}: {'caught' if caught else 'build error' if result is None else 'SURVIVED'}")
        ok &= caught
    return 0 if ok else 1


if __name__ == "__main__":
    os.environ.setdefault("RUST_BACKTRACE", "0")
    sys.exit(main())
