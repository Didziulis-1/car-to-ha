#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Build the SPAppstore / Homebrew repository from the built package.

    make dist && ./repo.py

Writes spappstore.json and packages/<id>-<version>.zip (the app folder as it installs on the unit).
The index points to the same zip at a GitHub release v<version>, because GitHub counts the downloads of a release only: make
that release, with the zip, before the index is pushed. `./repo.py --here` points to packages/ instead, without a release.
Point Homebrew's "add repository" at this folder's raw base URL. Re-run after a version bump."""
import hashlib
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
RELEASES = 'https://github.com/Didziulis-1/car-to-ha/releases/download'


def conf(key, default=None):
    for ln in (HERE / 'app.conf').read_text().splitlines():
        m = re.match(rf'\s*{key}\s*=\s*([^;]+)', ln)
        if m:
            return m.group(1).strip()
    if default is not None:
        return default
    sys.exit(f'{key} not found in app.conf')


pid = conf('PackageID')
ver = conf('VersionName')
src = HERE / 'dist' / f'car-to-ha-{ver}.zip'
if not src.exists():
    sys.exit(f'{src} is missing — run `make dist` first')

pkgs = HERE / 'packages'
pkgs.mkdir(exist_ok=True)
dst = pkgs / f'{pid}-{ver}.zip'
data = src.read_bytes()
dst.write_bytes(data)

index = {
    'format': 1,
    'name': 'Car to HA',
    'apps': [{
        'id': pid,
        'name': conf('ApplicationName'),
        'version': ver,
        'versionCode': int(conf('Version')),
        'summary': conf('Summary'),
        'author': conf('Author'),
        'url': f'packages/{dst.name}' if '--here' in sys.argv else f'{RELEASES}/v{ver}/{dst.name}',
        'size': len(data),
        'sha256': hashlib.sha256(data).hexdigest(),
        'ihu': conf('IHU').split(),
    }],
}
(HERE / 'spappstore.json').write_text(json.dumps(index, indent=2) + '\n')
print(f'wrote spappstore.json and {dst.relative_to(HERE)} ({len(data)} bytes)')
