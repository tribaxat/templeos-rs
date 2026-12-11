"""Signs AD19 update candidates (U5, #310; docs/AD19-Update.md "Signature and key") with the host's openssl.

Usage:
  py -I tools/scripts/update_sign.py init [--dir DIR]
      Makes the user's P-256 key pair: DIR/update.key (the private key, PEM) and DIR/update.pub (the
      public key as 130 hex digits, an uncompressed point, the form the supervisor compiles in). DIR
      defaults to .templeos-update in the user's profile directory, outside the repository and every
      image. An existing key is never replaced.
  py -I tools/scripts/update_sign.py sign KERNEL IMAGE VERSION OUT [--dir DIR] [--source REV]
      Writes OUT.MAN, the manifest for KERNEL and IMAGE (klib::update's format; source REV, by
      default the repository's HEAD), and OUT.SIG, the DER ECDSA P-256 signature over the exact
      manifest bytes with SHA-256, as tls::verify_p256 checks it.
  py -I tools/scripts/update_sign.py key [--dir DIR]
      Prints the public key's hex.
A DIR inside the repository is refused unless it is under target/ (the tests' throwaway keys).
"""
import argparse
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script directory from sys.path
import check_install   # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
OPENSSL = shutil.which('openssl') or 'openssl'
# The DER prefix of a P-256 SubjectPublicKeyInfo; the 65 bytes after it are the point.
SPKI = bytes.fromhex('3059301306072a8648ce3d020106082a8648ce3d030107034200')
DEFAULT = os.path.join(os.path.expanduser('~'), '.templeos-update')


def openssl(*args, data=None):
    return subprocess.run([OPENSSL, *args], input=data, capture_output=True, check=True).stdout


def under(d, top):
    """Whether real path `d` lies in `top`, in Windows' case-blind sense there; paths on different drives never do."""
    d, top = os.path.normcase(d), os.path.normcase(top)
    try:
        return os.path.commonpath([d, top]) == top
    except ValueError:
        return False


def key_dir(d):
    # Real paths, so a link or junction under target/ into the repository is still refused (#340).
    d, root = os.path.realpath(d), os.path.realpath(ROOT)
    if under(d, root) and not under(d, os.path.join(root, 'target')):
        raise SystemExit(f'refused: {d} is inside the repository and not under target/')
    return d


def public(d):
    spki = openssl('pkey', '-in', os.path.join(d, 'update.key'), '-pubout', '-outform', 'DER')
    if not spki.startswith(SPKI) or len(spki) != len(SPKI) + 65:
        raise SystemExit('the key is not a P-256 key')
    return spki[len(SPKI):].hex()


def init(d):
    path = os.path.join(d, 'update.key')
    if os.path.exists(path):
        raise SystemExit(f'refused: {path} exists')
    os.makedirs(d, exist_ok=True)
    openssl('genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256', '-out', path)
    with open(os.path.join(d, 'update.pub'), 'w', newline='\n') as f:
        f.write(public(d) + '\n')
    print(f'key pair in {d}; public key {public(d)}')


def sign(d, kernel, image, version, out, source):
    with open(kernel, 'rb') as f:
        k = f.read()
    with open(image, 'rb') as f:
        i = f.read()
    v = version.encode()
    if not 1 <= len(v) <= 64 or any(not 0x20 <= c < 0x7F for c in v):
        raise SystemExit('refused: the version must be 1 to 64 printable ASCII bytes')
    if not 1 <= len(k) <= check_install.KERNEL_MAX or not 1 <= len(i) <= check_install.IMAGE_MAX:
        raise SystemExit('refused: the kernel or the image does not fit its region of the slot')
    if source is None:
        source = subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT, capture_output=True, text=True,
                                check=True).stdout.strip()
    if not re.fullmatch('[0-9a-f]{40}', source):
        raise SystemExit('refused: the source revision must be 40 lower-case hex digits')
    m = check_install.manifest(k, i, v, source)
    sig = openssl('dgst', '-sha256', '-sign', os.path.join(d, 'update.key'), data=m)
    if len(m) > check_install.MANIFEST_MAX or len(sig) > check_install.SIG_MAX:
        raise SystemExit('refused: the manifest or the signature is too long')
    for ext, data in (('.MAN', m), ('.SIG', sig)):
        with open(out + ext, 'wb') as f:
            f.write(data)
    print(f'{out}.MAN {len(m)} bytes, {out}.SIG {len(sig)} bytes')


def main():
    p = argparse.ArgumentParser(description='AD19 update keys and signatures')
    p.add_argument('cmd', choices=('init', 'sign', 'key'))
    p.add_argument('args', nargs='*')
    p.add_argument('--dir', default=DEFAULT)
    p.add_argument('--source')
    a = p.parse_args()
    d = key_dir(a.dir)
    if a.cmd == 'init' and not a.args:
        init(d)
    elif a.cmd == 'key' and not a.args:
        print(public(d))
    elif a.cmd == 'sign' and len(a.args) == 4:
        sign(d, *a.args, a.source)
    else:
        p.error('wrong arguments')


if __name__ == '__main__':
    main()
