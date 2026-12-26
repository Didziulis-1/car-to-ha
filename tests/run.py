#!/usr/bin/env python3
"""Runs the built package in sim/ihu-tile-sim.py, several scenes at a time.

  run.py package-folder/ output-folder/

This shows that the program works against stand-ins for Qt and the HMI. It does not show that a car
accepts it, nor that it reaches a real Home Assistant (the PC has no Victoria and no car network)."""
import re
import shutil
import struct
import subprocess
import sys
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image

pkg, out = Path(sys.argv[1]), Path(sys.argv[2])
SIM = Path(__file__).resolve().parents[1] / 'sim/ihu-tile-sim.py'
SDK = Path(__file__).resolve().parents[1] / 'sdk'   # vendored OpenIHU SDK (the sim defaults to OpenIHU/sdk)


def record(data: bytes, number: int = 1) -> bytes:
    """Wrap bytes as one of the app's saved records (see src/unit.rs)."""
    head = struct.pack('<II', number, len(data))
    return b'IHU1' + head + struct.pack('<I', zlib.crc32(head + data)) + data


# a saved Home Assistant config with publishing OFF, so the settings screen loads it but no network
# call is attempted.
HA_OFF = record(b'192.168.1.50\n8123\nTESTTOKEN123\nvolvo\n0')
# publishing ON, at a loopback IP (so no DNS); the sim's WS2 loopback answers HTTP 200.
HA_ON = record(b'127.0.0.1\n8123\nTESTTOKEN123\nvolvo\n1')

# name -> (simulator arguments, texts that must be in its output, {record-name: bytes} to pre-seed)
SCENES = {
    'tile': ('--state 0.3,3 --shot 1.5,a.png --tap 2,380,783 --shot 3.5,b.png --state 4,3 --state 4.6,2 --exit-after 5.2',
             ['asking for full screen', 'state 4', 'hidden', "tile text 'Sensus HA'"], None),
    'full': ('--state 0.3,4 --shot 1.5,a.png --exit-after 3', ['first frame', 'state 4'], None),
    'settings': ('--state 0.3,4 --shot 1.5,a.png --exit-after 3', ['settings loaded'], {'ha': HA_OFF}),
    'publish': ('--state 0.3,3 --exit-after 4', ['[ha] published'], {'ha': HA_ON}),
    'a15': ('--cpu a15 --state 0.3,4 --exit-after 2.5', ['first frame'], None),
    'no-hmi': ('--without iviextension.dll --exit-after 3', ['IVIExtension.dll: error', 'first frame'], None),
    'idle': ('--state 0.3,3 --exit-after 11', [], None),
}


def scene(name):
    args, want, seed = SCENES[name]
    d = out / name
    data = d / 'root/HDD3/Qt/0x000000C0/data'
    data.mkdir(parents=True)
    (d / 'root/UH1').mkdir()
    (data / 'view.log').write_bytes('the run before'.encode('utf-16-le'))
    for rec, raw in (seed or {}).items():
        (data / f'{rec}.a').write_bytes(raw)
    args = re.sub(r'(?<=,)(\w+\.png)', lambda m: str(d / m[1]), args)
    # a PC has no Victoria vehicle interface, so QtVictoriaIF.dll never loads here: the app then
    # falls back to its built-in simulated telemetry source (src/telemetry.rs).
    p = subprocess.run([str(SIM), str(pkg / 'sensusha.exe'), '--id', '0x000000C0', '--sdk', str(SDK),
                        '--without', 'qtvictoriaif.dll', '--root', str(d / 'root'), *args.split()],
                       capture_output=True, text=True, timeout=60)
    log = p.stdout + p.stderr
    (d / 'log.txt').write_text(log)
    bad = [ln for ln in log.splitlines() if re.search('PROBLEM|ERROR|NOT |panick', ln)] + [f'exit code {p.returncode}'] * bool(p.returncode)
    bad += [f'no {t!r} in the log' for t in want if t not in log]
    bad += [f'no {s}' for s in re.findall(r'\w+\.png', SCENES[name][0]) if not (d / s).exists()]
    bad += [f'{f} is not on the USB stick' for f in ('SensusHa.log', 'SensusHa-before.log') if not (d / 'root/UH1' / f).exists()]
    if name == 'idle':
        fps = [1000 * int(m[1]) / int(m[2]) for m in re.finditer(r'(\d+) frames in (\d+) ms', log)][1:]
        if fps and max(fps) > 5:
            bad.append(f'the idle tile draws {max(fps):.0f} times a second (telemetry updates at ~2 Hz)')
    return bad


def pictures():
    bad = []
    pic = lambda s: Image.open(out / s).convert('RGB')
    tile = pic('tile/a.png')
    # the banner shows the app's name in light text
    if not any(min(tile.getpixel((x, y))) > 190 for x in range(160, 400) for y in range(410, 460)):
        bad.append('no title in the banner')
    # the app must draw only inside its place on the home screen (8,320 to 756,896)
    bare = tile.getpixel((2, 2))
    tile.paste(bare, (8, 320, 756, 896))
    if len(tile.getcolors(1 << 20)) != 1:
        bad.append('something is drawn outside the tile')
    # the full screen shows live readouts (not a blank card)
    full = pic('full/a.png')
    if not any(min(full.getpixel((x, y))) > 180 for x in range(50, 300) for y in range(170, 230)):
        bad.append('the full screen shows no readouts')
    return bad


shutil.rmtree(out, ignore_errors=True)
with ThreadPoolExecutor(6) as pool:
    results = dict(zip(SCENES, pool.map(scene, SCENES)))
results['pictures'] = pictures() if not any(results.values()) else ['not looked at']
for name, bad in results.items():
    print('PASS' if not bad else 'FAIL', name, *bad, sep='  ')
sys.exit(int(any(results.values())))
