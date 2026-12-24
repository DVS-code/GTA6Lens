"""Build src/weapon-mods.bin: the item IDs of weapon attachments, camos and finishes.

Input: itemcatalog.json exported from the engine of After Hours Save Lab, a modified version of
Save Garage by NotHGM (https://github.com/NotHGM/save-garage, GPL-3.0).

    python3 tools/index-weapon-mods.py <folder with itemcatalog.json>

Format: u32 count, then the sorted u32 item IDs.
"""
import json
import struct
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parents[1] / "src" / "weapon-mods.bin"


def main():
    items = json.loads((Path(sys.argv[1]) / "itemcatalog.json").read_text())["ITEMS"]
    ids = sorted({int(e["id"], 16) for e in items if e.get("k") in ("attachment", "camo", "finish")})
    OUT.write_bytes(struct.pack("<I", len(ids)) + b"".join(struct.pack("<I", i) for i in ids))
    print(f"{len(ids)} weapon mods")


if __name__ == "__main__":
    main()
