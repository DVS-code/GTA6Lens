"""Build src/garment-swatches.bin: the game's colour swatch of each wardrobe item (item ID -> RGB).

Input: garmentfamilies.json exported from the engine of After Hours Save Lab, a modified version
of Save Garage by NotHGM (https://github.com/NotHGM/save-garage, GPL-3.0). Its VARIANTS table holds,
per item ID, the style's colour; only colours the game itself defines are taken (the shop's swatch
and preset colours), not those worked out from pictures.

    python3 tools/index-garment-swatches.py <folder with garmentfamilies.json>

Format: u32 count, then per item (sorted by ID) u32 item ID and R, G, B, 0.
"""
import json
import struct
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parents[1] / "src" / "garment-swatches.bin"


def main():
    variants = json.loads((Path(sys.argv[1]) / "garmentfamilies.json").read_text())["VARIANTS"]
    rows = {}
    for item, (_, _, _, colour, source, _) in variants.items():
        if source in ("swatch", "preset") and isinstance(colour, str) and len(colour) == 7 and colour.startswith("#"):
            rows[int(item, 16)] = bytes.fromhex(colour[1:])
    data = struct.pack("<I", len(rows)) + b"".join(struct.pack("<I", k) + rgb + b"\0" for k, rgb in sorted(rows.items()))
    OUT.write_bytes(data)
    print(f"{len(rows)} swatches")


if __name__ == "__main__":
    main()
