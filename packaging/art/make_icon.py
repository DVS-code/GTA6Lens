# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 DVS-code
"""Draws GTA6Lens's icon (original art, flat): a lens ring around a striped
sun setting on a horizon line, on a dark tile.

    py -3.12 packaging/art/make_icon.py
writes assets/icon.png (1024), assets/icon_tile.png (256), assets/gta6lens.ico,
web/icon.png, and the iPhone app icon.
"""
from __future__ import annotations

from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
S = 1024
SS = 4                                   # supersampling for clean edges
TILE = (20, 20, 23)
ACCENT = (255, 61, 127)
SUN_TOP = (255, 138, 92)
WHITE = (242, 240, 242)


def draw(size=S, flat_bg=False):
    n = size * SS
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    if flat_bg:
        d.rectangle([0, 0, n, n], fill=TILE + (255,))
    else:
        d.rounded_rectangle([0, 0, n - 1, n - 1], radius=int(n * 0.225), fill=TILE + (255,))
    cx = cy = n / 2
    r = n * 0.30                          # lens ring
    w = n * 0.045
    d.ellipse([cx - r, cy - r, cx + r, cy + r], outline=WHITE + (255,), width=int(w))

    # the sun: a disc cut by the horizon, a gradient from coral to the accent, with gaps
    sr = r * 0.60
    horizon = cy + r * 0.20
    sun = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    sd = ImageDraw.Draw(sun)
    top = horizon - sr * 1.15
    for y in range(int(top), int(horizon)):
        t = (y - top) / (horizon - top)
        col = tuple(int(SUN_TOP[i] + (ACCENT[i] - SUN_TOP[i]) * t) for i in range(3))
        sd.line([(0, y), (n, y)], fill=col + (255,))
    mask = Image.new("L", (n, n), 0)
    md = ImageDraw.Draw(mask)
    sc = horizon - sr * 0.15
    md.ellipse([cx - sr, sc - sr, cx + sr, sc + sr], fill=255)
    md.rectangle([0, horizon, n, n], fill=0)
    for i in range(3):                    # stripes, thicker towards the horizon
        y = sc - sr * 0.48 + i * sr * 0.22
        md.rectangle([0, y, n, y + sr * (0.05 + 0.03 * i)], fill=0)
    img.paste(sun, (0, 0), mask)
    # horizon line across the lens
    import math
    hw = math.sqrt(max(0.0, (r - w / 2) ** 2 - (horizon - cy) ** 2))
    d.rounded_rectangle([cx - hw, horizon - w * 0.3, cx + hw, horizon + w * 0.3],
                        radius=int(w * 0.3), fill=ACCENT + (255,))
    return img.resize((size, size), Image.LANCZOS)


def main():
    big = draw(S)
    assets = ROOT / "assets"
    big.save(assets / "icon.png")
    tile = big.resize((256, 256), Image.LANCZOS)
    tile.save(assets / "icon_tile.png")
    tile.save(ROOT / "web" / "icon.png")
    big.save(assets / "gta6lens.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    for app_icon in (ROOT / "ios").rglob("AppIcon.appiconset"):
        for png in app_icon.glob("*.png"):
            w, h = Image.open(png).size
            draw(S, flat_bg=True).convert("RGB").resize((w, h), Image.LANCZOS).save(png)
    print("icons written")


if __name__ == "__main__":
    main()
