#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""The package as a file for Homebrew's Repositories > Install from USB.

  ihu-usb-pack.py package-folder/ out.vbf --version AB

A text header, then blocks: address, length (big-endian), the bytes, CRC-16. The first block lists the files. This is for
Homebrew only, not for the car's own software download: the part type is one that a car does not know."""
import argparse
import binascii
import re
import struct
import zlib
from pathlib import Path

ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
ap.add_argument('folder', type=Path)
ap.add_argument('out', type=Path)
ap.add_argument('--version', default='AA')
o = ap.parse_args()
if not re.fullmatch('[A-Z]{2}', o.version):
    ap.error('the version is two capital letters')
ini = (o.folder / 'ManifestFile.ini').read_bytes().decode('utf-16')
pid = re.search(r'^PackageID *= *(0x[0-9A-F]{8})', ini, re.M)[1]
part = re.search(r'^PartNumber *= *"(\d{8})', ini, re.M)[1]
files = sorted(p for p in o.folder.rglob('*') if p.is_file())
entries, last = [], None
for f in files:
    rel = f.relative_to(o.folder)
    folder = '\\'.join(['', 'HDD3', 'Qt', pid, 'app', *rel.parts[:-1]])
    if folder != last:
        entries.append('P=' + folder)
        last = folder
    entries.append('F=' + rel.name)
if any(c in e for e in entries for c in ',"}'):
    raise SystemExit('a file name with a comma, quote or brace')
listing = 'description = { "' + ','.join(entries) + '" };\r\n'
body = b''
for i, data in enumerate([listing.encode('ascii'), *(f.read_bytes() for f in files)]):
    body += struct.pack('>II', i, len(data)) + data + struct.pack('>H', binascii.crc_hqx(data, 0xFFFF))
head = ('vbf_version = 2.5;\r\nheader {\r\n'
        f'    sw_part_number = "{part}";\r\n    sw_version = "{o.version}";\r\n    sw_part_type = HOMEBREW;\r\n'
        '    data_format_identifier = 0x00;\r\n    ecu_address = 0x1201;\r\n'
        f'    file_checksum = 0x{zlib.crc32(body):08X};\r\n}}')
o.out.write_bytes(head.encode('ascii') + body)
print(f'{o.out}: {pid}, {len(files)} files, {o.out.stat().st_size} bytes')
