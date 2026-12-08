"""AD5 prototype: build app.rs twice with the installed toolchain and check the host control.

    py -I tools/prototypes/ad5/run.py

1. Builds `app.rs` (no_std) with `host.rs` into a Windows executable and runs it over the
   cases below, checking its output and exit status. This runs on the development host only.
2. Builds `app.rs` with `uefi.rs` into a PE32+ image for x86_64-unknown-uefi and reports its
   size, sections, imports, relocations and map entry. That image is never run or booted.
Outputs go to target/ad5/. Needs rustc on PATH or in ~/.cargo/bin; dumpbin is optional.
Exits 1 if any build, case, map check or dumpbin run fails; a missing dumpbin is a reported skip.
"""
import glob
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
OUT = os.path.join(ROOT, "target", "ad5")
EXE = ".exe" if os.name == "nt" else ""
RUSTC = shutil.which("rustc") or os.path.expanduser("~/.cargo/bin/rustc" + EXE)

# name, Proto.TXT content (None: no file), stdin, extra args, status, expected text lines
CASES = [
    ("normal", b"Hello AD5\nsecond line\n", b"a", [], 0,
     ["text 0 0: Hello AD5", "text 0 1: press a key", "text 0 2: key 0x0061"]),
    ("missing-file", None, b"a", [], 1, ["text 0 0: no file"]),
    ("no-key", b"Hi\n", b"", [], 3,
     ["text 0 0: Hi", "text 0 1: press a key", "text 0 2: no key"]),
    ("bad-version", b"Hi\n", b"a", ["--version", "2"], 2, []),
    ("long-line", b"x" * 200, b"z", [], 0,
     ["text 0 0: " + "x" * 80, "text 0 1: press a key", "text 0 2: key 0x007a"]),
    ("non-ascii", "caf\u00e9\tok\n".encode("utf-8"), b"\xff", [], 0,
     ["text 0 0: caf???ok", "text 0 1: press a key", "text 0 2: key 0x00ff"]),
    ("over-buffer", b"big\n" + b"y" * 1000, b"q", [], 0,
     ["text 0 0: big", "text 0 1: press a key", "text 0 2: key 0x0071"]),
    ("empty-file", b"", b"\r", [], 0,
     ["text 0 0: ", "text 0 1: press a key", "text 0 2: key 0x000d"]),
]


def build(label, args):
    t = time.perf_counter()
    r = subprocess.run([RUSTC, "--edition", "2024", "-O", "-g"] + args,
                       capture_output=True, text=True)
    ms = (time.perf_counter() - t) * 1000
    print(f"build {label}: exit {r.returncode}, {ms:.0f} ms")
    if r.returncode:
        print(r.stderr)
        sys.exit(1)


def dumpbin():
    pat = "C:/Program Files*/Microsoft Visual Studio/*/*/VC/Tools/MSVC/*/bin/Hostx64/x64/dumpbin.exe"
    found = sorted(glob.glob(pat))
    return found[-1] if found else shutil.which("dumpbin")


def main():
    host, uefi = os.path.join(OUT, "host"), os.path.join(OUT, "uefi")
    for d in (host, uefi):
        os.makedirs(d, exist_ok=True)
    print("rustc:", subprocess.run([RUSTC, "-V"], capture_output=True, text=True).stdout.strip())

    build("app (host)", ["--crate-type", "rlib", "--crate-name", "app", "--out-dir", host,
                         os.path.join(HERE, "app.rs")])
    exe = os.path.join(host, "proto_host" + EXE)
    build("host control", ["--extern", "app=" + os.path.join(host, "libapp.rlib"),
                           "-o", exe, os.path.join(HERE, "host.rs")])
    tgt = ["--target", "x86_64-unknown-uefi"]
    build("app (uefi)", tgt + ["--crate-type", "rlib", "--crate-name", "app", "--out-dir", uefi,
                               os.path.join(HERE, "app.rs")])
    efi = os.path.join(uefi, "proto.efi")
    mapf = os.path.join(uefi, "proto.map")
    build("uefi image", tgt + ["--extern", "app=" + os.path.join(uefi, "libapp.rlib"),
                               "-C", "link-arg=/entry:proto_main", "-C", "link-arg=/MAP:" + mapf,
                               "-o", efi, os.path.join(HERE, "uefi.rs")])

    failed = 0
    for name, content, keys, extra, status, lines in CASES:
        root = os.path.join(OUT, "fs", name)
        shutil.rmtree(root, ignore_errors=True)
        os.makedirs(root)
        if content is not None:
            with open(os.path.join(root, "Proto.TXT"), "wb") as f:
                f.write(content)
        r = subprocess.run([exe, root] + extra, input=keys, capture_output=True, timeout=10)
        got = r.stdout.decode("utf-8", "replace").splitlines()
        ok = r.returncode == status and got == lines
        failed += not ok
        print(f"case {name}: exit {r.returncode} (want {status}) {'ok' if ok else 'FAIL'}")
        if not ok:
            print("  got:", got, "\n  want:", lines)
    r = subprocess.run([exe], capture_output=True, timeout=10)
    err = r.stderr.decode("utf-8", "replace").splitlines()
    ok = r.returncode == 64 and r.stdout == b"" and err == [
        "usage: proto_host <root-dir> [--version N]"]
    failed += not ok
    print(f"case no-args: exit {r.returncode} (want 64) {'ok' if ok else 'FAIL'}")
    if not ok:
        print("  stdout:", r.stdout, "\n  stderr:", err)

    for p in (exe, efi):
        print(f"size {os.path.basename(p)}: {os.path.getsize(p)} bytes")
    with open(mapf, encoding="utf-8", errors="replace") as f:
        found = [ln.strip() for ln in f if "proto_main" in ln or "entry point" in ln.lower()]
    ok = any("proto_main" in ln for ln in found) and any("entry point" in ln for ln in found)
    failed += not ok
    print("map:", found, "ok" if ok else "FAIL")
    db = dumpbin()
    if db:
        for flag in ("/headers", "/imports", "/relocations"):
            r = subprocess.run([db, "/nologo", flag, efi], capture_output=True, text=True)
            out = os.path.join(uefi, "dumpbin" + flag.replace("/", "_") + ".txt")
            with open(out, "w", newline="\n") as f:
                f.write(r.stdout)
            failed += r.returncode != 0
            print(f"dumpbin {flag}: exit {r.returncode}, saved {os.path.relpath(out, ROOT)}"
                  + ("" if r.returncode == 0 else " FAIL"))
            if r.returncode:
                print(r.stdout[-2000:] + r.stderr[-2000:])
    else:
        print("dumpbin: not found, image not inspected (skipped, not a failure)")
    print("failed checks:", failed)
    sys.exit(1 if failed else 0)


main()
