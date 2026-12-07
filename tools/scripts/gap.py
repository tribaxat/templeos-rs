"""Symbol gap list (plan step 4.3): which kernel and compiler symbols the HolyC code uses
and the Rust kernel does not export yet.

    py -I tools/scripts/gap.py [-v] [extracted/TempleOS]

Declarations come from Kernel/KernelB.HH, Kernel/KernelC.HH and Compiler/CompilerB.HH.
Exported names come from kernel/exports.txt (one per line, # starts a comment) and from
the compiler services in holyc/src/svc.rs. `_intern` functions are compiled inline and
never missing. The defining file of a name is taken from Kernel.MAP and Compiler.MAP.

Three lists are printed, each grouped by defining file:
  desktop  used by the files compiled at boot (Adam/ without Opt/, the root .HC files)
  apps     used only by Apps/, Adam/Opt/Utils/, Demo/ and Misc/OSTestSuite.HC
  later    names of LATER, left to a later phase on purpose
With -v the names are printed, otherwise counts. The exit status is 1 while the desktop
list is not empty.
"""
import os
import re
import sys

HEADERS = ("Kernel/KernelB.HH", "Kernel/KernelC.HH", "Compiler/CompilerB.HH")
BOOT = ("Adam", "StartOS.HC", "MakeHome.HC", "HomeSys.HC", "HomeWrappers.HC",
        "HomeLocalize.HC", "HomeKeyPlugIns.HC", "Once.HC")
APPS = ("Apps", "Adam/Opt/Utils", "Demo", "Misc/OSTestSuite.HC")
# Left out of phase 4 on purpose (docs/Track-F-TempleOS-On-UEFI.md 4.8): name -> phase.
LATER = {n: p for p, names in {
    5: "B B2 G G2 S BptS BptR BptRAll DbgMode SingleUser Uf Ur "
       "LoadKernel ModuleLoaded CmpLoad",
    6: "MPInt MPIntAll MPNMInt MPHalt Core0StartMP CoreAPSethTask TSSBusy "
       "COREAP_16BIT_INIT COREAP_16BIT_INIT_END",
    7: "ATAWriteBlks ATAReadBlks ATARep ATARepFind ATAPIStartStop ATAProbe ATABlkSel "
       "DVDImageWrite DVDImageRead Fmt BlkDevAdd GetBaseUnit MountIDEAuto "
       "FAT32FreeClus DskPrt ISOInit ISO1FromRedSea RedSeaISO RedSeaISO9660 FarCall32 "
       "c32_eax c32_ebx c32_ecx c32_edx c32_esi c32_edi c32_eflags MEM_E801 MEM_E820 "
       "PCIBIOSFindSC",
}.items() for n in names.split()}


def strip(text):
    """Source text without the binary tail, comments, DolDoc markup and strings."""
    text = text.split("\0")[0]
    text = re.sub(r"/\*.*?\*/", " ", text, flags=re.S)
    text = re.sub(r"//[^\n]*", " ", text)
    text = re.sub(r"\$[^$\n]*\$", " ", text)
    return re.sub(r'"(\\.|[^"\\\n])*"', '""', text)


def read(path):
    with open(path, "rb") as f:
        return f.read().decode("latin1")


def declared(root):
    """name -> 'fun', 'var' or 'intern' for every declaration of the three headers."""
    out = {}
    for h in HEADERS:
        text = re.sub(r"#[^\n]*", " ", strip(read(os.path.join(root, h))))
        for stmt in text.split(";"):
            words = stmt.split()
            if not {"extern", "_extern", "import", "_import", "_intern"} & set(words[:4]):
                continue
            intern = "_intern" in words[:3]
            stmt = re.sub(r"\[[^\]]*\]", "", stmt)
            depth, parts, cur = 0, [], ""
            for c in stmt:
                depth += (c == "(") - (c == ")")
                if c == "," and depth == 0:
                    parts.append(cur)
                    cur = ""
                else:
                    cur += c
            for part in parts + [cur]:
                m = re.match(r"^[^(]*?(\w+)\s*\(", part)  # a function
                fp = re.match(r"^[^(]*\(\s*\*+\s*(\w+)\s*\)", part)  # a function pointer
                if fp:
                    out[fp.group(1)] = "var"
                elif m:
                    out[m.group(1)] = "intern" if intern else "fun"
                else:
                    ids = re.findall(r"[A-Za-z_]\w*", part.split("=")[0])
                    if ids:
                        out[ids[-1]] = "var"
    return out


def used(root, dirs, skip=()):
    names = set()
    for d in dirs:
        p = os.path.join(root, d)
        files = [p] if os.path.isfile(p) else [
            os.path.join(a, f) for a, _, fs in os.walk(p) for f in fs]
        for f in files:
            rel = os.path.relpath(f, root).replace("\\", "/")
            if f.endswith((".HC", ".HH")) and not rel.startswith(skip):
                names |= set(re.findall(r"[A-Za-z_]\w*", strip(read(f))))
    return names


def where(root):
    files = {}
    for m in ("Kernel/Kernel.MAP", "Compiler/Compiler.MAP"):
        for n, f in re.findall(r'\$LK,"([^"]+)",A="FL:::(/[^,"]+),\d+"', read(os.path.join(root, m))):
            files[n] = f.replace(".Z", "")
    return files


def exported(repo):
    names = set()
    with open(os.path.join(repo, "kernel/exports.txt")) as f:
        names |= {l.split("#")[0].split("=")[0].strip() for l in f} - {""}
    svc = read(os.path.join(repo, "holyc/src/svc.rs"))
    names |= set(re.findall(r'^\s*\("(\w+)",', svc, flags=re.M))
    return names


def main():
    args = [a for a in sys.argv[1:] if a != "-v"]
    repo = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
    root = args[0] if args else os.path.join(repo, "extracted", "TempleOS")
    decl, files, have = declared(root), where(root), exported(repo)
    boot = used(root, BOOT, skip=("Adam/Opt/",))
    apps = used(root, APPS) - boot
    lists = {"desktop": [], "apps": [], "later": []}
    for n, kind in sorted(decl.items()):
        if kind == "intern" or n in have or not (n in boot or n in apps):
            continue
        key = "later" if n in LATER else "desktop" if n in boot else "apps"
        lists[key].append(n)
    for key, names in lists.items():
        print(f"{key}: {len(names)} missing")
        by = {}
        for n in names:
            by.setdefault(files.get(n, "?"), []).append(n)
        for f in sorted(by):
            print(f"  {len(by[f]):3} {f}" + ("  " + " ".join(by[f]) if "-v" in sys.argv else ""))
    need = sum(1 for n, k in decl.items() if k != "intern" and (n in boot or n in apps))
    print(f"declared {len(decl)}, used {need}, exported {len(have)}")
    sys.exit(1 if lists["desktop"] else 0)


if __name__ == "__main__":
    main()
