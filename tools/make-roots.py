#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""host/roots.h: the certificate authorities that the app believes, out of a computer's own list (Mozilla's).

  uv run --with cryptography tools/make-roots.py /etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem

Those that Cloudflare, Let's Encrypt and the like use, not all 140. A server with another one is refused (error 62)."""
import re
import sys
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID

WANT = ['GTS Root R1', 'GTS Root R2', 'GTS Root R3', 'GTS Root R4', 'GlobalSign Root CA', 'ISRG Root X1', 'ISRG Root X2',
        'DigiCert Global Root G2', 'DigiCert Global Root G3', 'SSL.com TLS ECC Root CA 2022', 'SSL.com TLS RSA Root CA 2022',
        'SSL.com Root Certification Authority ECC', 'SSL.com Root Certification Authority RSA',
        'USERTrust ECC Certification Authority', 'USERTrust RSA Certification Authority',
        'Sectigo Public Server Authentication Root E46', 'Sectigo Public Server Authentication Root R46']
CURVE = {'secp256r1': 'BR_EC_secp256r1', 'secp384r1': 'BR_EC_secp384r1'}
found = {}
for pem in re.findall(rb'-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----', Path(sys.argv[1]).read_bytes(), re.S):
    c = x509.load_pem_x509_certificate(pem)
    name = (c.subject.get_attributes_for_oid(NameOID.COMMON_NAME) or [None])[0]
    if name and name.value in WANT:
        found[name.value] = c
out = ['/* Made by tools/make-roots.py: do not edit. Public keys of certificate authorities. */', '']
rows = []


def data(label, b):
    out.append(f'static const unsigned char {label}[] = {{')
    out.extend('  ' + ','.join(map(str, b[i:i + 32])) + ',' for i in range(0, len(b), 32))
    out.append('};')


for i, name in enumerate(n for n in WANT if n in found):
    c, k = found[name], found[name].public_key()
    out.append(f'/* {name}, until {c.not_valid_after_utc:%Y-%m-%d} */')
    data(f'dn{i}', c.subject.public_bytes())
    if isinstance(k, ec.EllipticCurvePublicKey):
        p, n = k.public_numbers(), (k.curve.key_size + 7) // 8
        data(f'q{i}', b'\4' + p.x.to_bytes(n, 'big') + p.y.to_bytes(n, 'big'))
        key = f'{{ BR_KEYTYPE_EC, {{ .ec = {{ {CURVE[k.curve.name]}, (unsigned char *)q{i}, sizeof q{i} }} }} }}'
    else:
        p = k.public_numbers()
        data(f'n{i}', p.n.to_bytes((p.n.bit_length() + 7) // 8, 'big'))
        data(f'e{i}', p.e.to_bytes((p.e.bit_length() + 7) // 8, 'big'))
        key = f'{{ BR_KEYTYPE_RSA, {{ .rsa = {{ (unsigned char *)n{i}, sizeof n{i}, (unsigned char *)e{i}, sizeof e{i} }} }} }}'
    rows.append(f'  {{ {{ (unsigned char *)dn{i}, sizeof dn{i} }}, BR_X509_TA_CA, {key} }},')
out += ['static const br_x509_trust_anchor ROOTS[] = {', *rows, '};', f'enum {{ ROOTS_NUM = {len(rows)} }};']
Path('host/roots.h').write_text('\n'.join(out) + '\n')
print(f'{len(rows)} authorities; not in the list: {[n for n in WANT if n not in found]}')
