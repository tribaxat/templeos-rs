"""Regenerates the test PKI of tls/tests/tls.rs with the openssl command (3.4 or later).

Usage: py -I tls/tests/certs/gen.py

Writes, next to this script, DER files only (keys as PKCS#8), all ECDSA P-256:
  ca.der        the trusted test root, valid 2026-01-01 to 2046-01-01
  other_ca.der  a second root the tests never trust
  good.der      leaf for tls.test and www.tls.test, signed by ca, valid 2026-01-01 to 2036-01-01
  expired.der   leaf for tls.test, signed by ca, valid 2025-01-01 to 2026-06-01
  rogue.der     leaf for tls.test, signed by other_ca, valid like good
  *_key.der     the private key of each leaf
The tests pin their clock to fixed times inside or outside these windows, so the files never age.
Regenerating them changes no test outcome; commit the new files together.
"""
import os
import subprocess
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))


def run(*args):
    subprocess.run(['openssl', *args], check=True, capture_output=True)


def key(path):
    run('genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256', '-outform', 'DER', '-out', path)


def ca(tmp, name):
    k = os.path.join(tmp, name + '.key')
    key(k)
    cnf = os.path.join(tmp, name + '.cnf')
    with open(cnf, 'w', newline='\n') as f:
        f.write('[req]\ndistinguished_name=dn\nprompt=no\n[dn]\nCN=TempleOS ' + name + '\n'
                '[ext]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n'
                'subjectKeyIdentifier=hash\n')
    run('req', '-new', '-x509', '-key', k, '-keyform', 'DER', '-config', cnf, '-extensions', 'ext',
        '-not_before', '20260101000000Z', '-not_after', '20460101000000Z', '-outform', 'DER',
        '-out', os.path.join(HERE, name + '.der'))
    return k


def leaf(tmp, name, ca_name, ca_key, start, end):
    k = os.path.join(tmp, name + '.key')
    key(k)  # SEC1; rustls loads PKCS#8
    run('pkcs8', '-topk8', '-nocrypt', '-inform', 'DER', '-in', k, '-outform', 'DER',
        '-out', os.path.join(HERE, name + '_key.der'))
    csr = os.path.join(tmp, name + '.csr')
    run('req', '-new', '-key', k, '-keyform', 'DER', '-subj', '/CN=tls.test', '-out', csr)
    ext = os.path.join(tmp, name + '.ext')
    with open(ext, 'w', newline='\n') as f:
        f.write('basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n'
                'extendedKeyUsage=serverAuth\nsubjectAltName=DNS:tls.test,DNS:www.tls.test\n')
    run('x509', '-req', '-in', csr, '-CA', os.path.join(HERE, ca_name + '.der'), '-CAform', 'DER',
        '-CAkey', ca_key, '-CAkeyform', 'DER', '-extfile', ext, '-not_before', start, '-not_after', end,
        '-set_serial', '0x' + os.urandom(8).hex(), '-outform', 'DER', '-out', os.path.join(HERE, name + '.der'))


def main():
    with tempfile.TemporaryDirectory() as tmp:
        k = ca(tmp, 'ca')
        k2 = ca(tmp, 'other_ca')
        leaf(tmp, 'good', 'ca', k, '20260101000000Z', '20360101000000Z')
        leaf(tmp, 'expired', 'ca', k, '20250101000000Z', '20260601000000Z')
        leaf(tmp, 'rogue', 'other_ca', k2, '20260101000000Z', '20360101000000Z')


if __name__ == '__main__':
    main()
