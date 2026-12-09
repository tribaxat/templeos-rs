"""AD5 prototype: build app.rs twice with the installed toolchain and check the host control.

    py -I tools/prototypes/ad5/run.py

1. Builds `app.rs` (no_std) with `host.rs` into a Windows executable and runs it over the
   cases below, checking its output and exit status. This runs on the development host only.
2. Builds `app.rs` with `uefi.rs` into a PE32+ image for x86_64-unknown-uefi and reports its
   size, sections, imports, relocations and map entry. That image is never run or booted.
3. Builds `app.rs` with `elf.rs` into a static PIE ELF for x86_64-unknown-none (candidate A) and
   checks its header: ET_DYN, x86-64, entry in an executable segment, no PT_INTERP, no
   DT_NEEDED, R_X86_64_RELATIVE relocations only. That image is never run either.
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


def num(d, o, n):
    if o < 0 or o + n > len(d):
        raise ValueError(f"read of {n} bytes at {o:#x} is outside the file")
    return int.from_bytes(d[o:o + n], "little")


def check_elf(d):
    """Applies the candidate A loader rules to image bytes `d`. Returns a summary, raises ValueError.

    Runtime metadata is read through the program headers only (PT_DYNAMIC), as a loader would;
    section headers are ignored. Rejected: anything but ELF64 little-endian x86-64 ET_DYN,
    PT_INTERP, DT_NEEDED, DT_TEXTREL, REL, RELR and PLT relocation tables, and any RELA entry
    that is not R_X86_64_RELATIVE."""
    if d[:4] != b"\x7fELF" or len(d) < 64:
        raise ValueError("not an ELF file")
    if d[4] != 2 or d[5] != 1:
        raise ValueError(f"class {d[4]} data {d[5]}, want ELF64 (2) little-endian (1)")
    etype, mach, entry = num(d, 16, 2), num(d, 18, 2), num(d, 24, 8)
    phoff, shoff, ehsize = num(d, 32, 8), num(d, 40, 8), num(d, 52, 2)
    phent, phnum, shent, shnum = num(d, 54, 2), num(d, 56, 2), num(d, 58, 2), num(d, 60, 2)
    if (etype, mach, ehsize, phent) != (3, 0x3E, 64, 56) or not phnum:
        raise ValueError(f"type {etype} machine {mach:#x} ehsize {ehsize} phentsize {phent} phnum {phnum}")
    if phoff + 56 * phnum > len(d):
        raise ValueError("program header table outside the file")
    if shnum and (shent != 64 or shoff + 64 * shnum > len(d)):
        raise ValueError("section header table malformed or outside the file")
    ph = [(num(d, o, 4), num(d, o + 4, 4), num(d, o + 8, 8), num(d, o + 16, 8),
           num(d, o + 32, 8), num(d, o + 40, 8))
          for o in (phoff + 56 * i for i in range(phnum))]  # type, flags, off, vaddr, filesz, memsz
    for p in ph:
        if p[2] + p[4] > len(d):
            raise ValueError(f"segment type {p[0]} outside the file")
    if any(p[0] == 3 for p in ph):
        raise ValueError("PT_INTERP present")
    load = [p for p in ph if p[0] == 1]
    if not any(p[1] & 1 and p[3] <= entry < p[3] + p[5] for p in load):
        raise ValueError(f"entry {entry:#x} not in an executable segment")

    def file_off(va, size):
        for p in load:
            if p[3] <= va and va + size <= p[3] + p[4]:
                return p[2] + va - p[3]
        raise ValueError(f"address {va:#x}+{size:#x} not backed by a PT_LOAD")

    dyn = {}
    for p in (p for p in ph if p[0] == 2):  # PT_DYNAMIC
        for o in range(p[2], p[2] + p[4] - 15, 16):
            tag = num(d, o, 8)
            if tag == 0:
                break
            dyn.setdefault(tag, num(d, o + 8, 8))
    bad = {1: "DT_NEEDED", 22: "DT_TEXTREL", 17: "DT_REL", 18: "DT_RELSZ", 36: "DT_RELR",
           23: "DT_JMPREL", 2: "DT_PLTRELSZ"}
    found = [name for tag, name in bad.items() if tag in dyn]
    if found:
        raise ValueError("unsupported dynamic entries: " + ", ".join(found))
    relocs = 0
    if 7 in dyn or 8 in dyn:  # DT_RELA, DT_RELASZ
        if dyn.get(9) != 24 or 7 not in dyn or 8 not in dyn or dyn[8] % 24:
            raise ValueError("DT_RELA, DT_RELASZ and DT_RELAENT 24 are required together")
        base = file_off(dyn[7], dyn[8])
        for o in range(base, base + dyn[8], 24):
            if num(d, o + 8, 8) & 0xFFFFFFFF != 8:
                raise ValueError(f"relocation type {num(d, o + 8, 8) & 0xFFFFFFFF} is not RELATIVE")
            relocs += 1
    return (f"entry {entry:#x}, {len(load)} PT_LOAD, {sum(p[4] for p in load)} bytes loaded, "
            f"file {len(d)} bytes, {relocs} RELATIVE relocations")


def bad_images(d):
    """Yields (name, bytes) variants of a good image `d` that check_elf must reject."""
    def put(b, o, n, v):
        return bytes(b[:o]) + v.to_bytes(n, "little") + bytes(b[o + n:])
    phoff, phnum, shoff = num(d, 32, 8), num(d, 56, 2), num(d, 40, 8)
    dyn = next(num(d, o + 8, 8) for o in (phoff + 56 * i for i in range(phnum)) if num(d, o, 4) == 2)
    tags = {num(d, o, 8): o for o in range(dyn, dyn + 16 * 64, 16)}
    rela = next(num(d, o + 8, 8) for o in range(dyn, dyn + 16 * 64, 16) if num(d, o, 8) == 7)
    no_sh = put(put(bytearray(d), 40, 8, 0), 60, 2, 0)
    yield "bad magic", put(bytearray(d), 0, 1, 0)
    yield "ELFCLASS32", put(bytearray(d), 4, 1, 1)
    yield "big-endian", put(bytearray(d), 5, 1, 2)
    yield "truncated section headers", d[:shoff + 10]
    yield "no sections, DT_NEEDED", put(bytearray(no_sh), tags[7], 8, 1)
    yield "no sections, R_X86_64_64", put(bytearray(no_sh), rela + 8, 4, 1)  # vaddr == offset here
    yield "DT_REL table", put(bytearray(d), tags[7], 8, 17)
    yield "PT_INTERP", put(bytearray(d), next(phoff + 56 * i for i in range(phnum)
                                              if num(d, phoff + 56 * i, 4) == 1), 4, 3)


def inspect_elf(path):
    """Checks the built image and the rejection of its bad variants; returns the failure count."""
    with open(path, "rb") as f:
        d = f.read()
    failed = 0
    try:
        print("elf:", check_elf(d), "ok")
    except ValueError as e:
        print("elf: FAIL", e)
        failed += 1
    for name, img in bad_images(d):
        try:
            check_elf(img)
            print(f"elf reject {name}: accepted FAIL")
            failed += 1
        except ValueError as e:
            print(f"elf reject {name}: ok ({e})")
    return failed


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
    elfd = os.path.join(OUT, "elf")
    os.makedirs(elfd, exist_ok=True)
    tgt = ["--target", "x86_64-unknown-none", "-C", "code-model=small", "-C", "relocation-model=pie"]
    build("app (elf)", tgt + ["--crate-type", "rlib", "--crate-name", "app", "--out-dir", elfd,
                              os.path.join(HERE, "app.rs")])
    elf = os.path.join(elfd, "proto.elf")
    build("elf image", tgt + ["--extern", "app=" + os.path.join(elfd, "libapp.rlib"),
                              "-C", "link-arg=--entry=proto_main", "-C", "link-arg=--no-dynamic-linker",
                              "-C", "link-arg=-pie", "-C", "link-arg=-Map=" + os.path.join(elfd, "proto.map"),
                              "-o", elf, os.path.join(HERE, "elf.rs")])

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
    failed += inspect_elf(elf)
    print("failed checks:", failed)
    sys.exit(1 if failed else 0)


main()
