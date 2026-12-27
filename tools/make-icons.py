#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""icons/*.png, the same picture as icons/icon.svg. Needs pillow. Sizes and margins as the pictures had before."""
from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parents[1] / 'icons'


def picture(px):
    k = px * 4 / 176
    im = Image.new('RGBA', (px * 4, px * 4))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle((0, 0, px * 4 - 1, px * 4 - 1), 36 * k, fill='#0b5d66')
    for line in ([(36, 88), (88, 42), (140, 88)], [(52, 78), (52, 134), (124, 134), (124, 78)]):
        d.line([(x * k, y * k) for x, y in line], fill='white', width=round(13 * k), joint='curve')
        for x, y in line:
            d.ellipse([(x - 6.5) * k, (y - 6.5) * k, (x + 6.5) * k, (y + 6.5) * k], fill='white')
    d.ellipse([75 * k, 88 * k, 101 * k, 114 * k], fill='#7fe3d4')
    return im.resize((px, px), Image.LANCZOS)


for f in ('app_pane', 'icon', 'mini', 'tile'):
    old = Image.open(HERE / f'{f}.png').convert('RGBA')
    x0, y0, x1, y1 = old.getbbox()
    new = Image.new('RGBA', old.size)
    new.paste(picture(x1 - x0), (x0, y0))
    new.save(HERE / f'{f}.png')
    print(f, old.size, (x0, y0, x1, y1))
