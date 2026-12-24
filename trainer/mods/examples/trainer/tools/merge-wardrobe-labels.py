"""Merge more name sources into src/wardrobe-labels.bin (item ID -> name and finish name).

Inputs, besides the current table (VISE's wardrobe catalog, see index-wardrobe-labels.py):
a folder of JSON tables exported from the engine of After Hours Save Lab, a modified version of
Save Garage by NotHGM (https://github.com/NotHGM/save-garage, GPL-3.0): gamenames.json (ITEMS),
tattoodata.json (TATTOOS, STYLES), barberdata.json (STYLES, COLOURS, BEARDS, BEARD_COLOURS, NAMES)
garmentfamilies.json (FAMILIES, VARIANTS) and itemcatalog.json (ITEMS: the names of weapons,
weapon kits, attachments, camos and finishes). The current table's names win; the others only
fill in what it lacks. Tattoo records that hold the finish ("Outline", "Shaded", "Colored") as the
name and the design as the finish are turned the right way round.

    python3 tools/merge-wardrobe-labels.py <folder with the JSON tables>
"""
import json
import struct
import sys
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / "src"
FINISHES = {"Outline", "Shaded", "Colored"}


def read_table(path):
    data = path.read_bytes()
    count = struct.unpack_from("<I", data)[0]
    split = 4 + count * 12
    strings = data[split:]

    def text(offset):
        end = strings.find(b"\0", offset)
        return strings[offset:end].decode("utf-8") or None

    rows = {}
    for i in range(count):
        item, name, style = struct.unpack_from("<III", data, 4 + i * 12)
        rows[item] = [text(name), text(style)]
    return rows


def write_table(path, rows):
    data = bytearray()
    strings = bytearray(b"\0")
    offsets = {"": 0, None: 0}

    def offset(label):
        if label not in offsets:
            offsets[label] = len(strings)
            strings.extend(label.encode("utf-8") + b"\0")
        return offsets[label]

    kept = 0
    for item in sorted(rows):
        name, style = rows[item]
        if name or style:
            data.extend(struct.pack("<III", item, offset(name), offset(style)))
            kept += 1
    path.write_bytes(struct.pack("<I", kept) + data + strings)
    return kept


def title(word):
    return " ".join(w[:1].upper() + w[1:] for w in word.replace("_", " ").split())


def main():
    tables = Path(sys.argv[1])
    load = lambda name: json.loads((tables / f"{name}.json").read_text(encoding="utf-8"))
    rows = read_table(SRC / "wardrobe-labels.bin")
    before = sum(1 for n, s in rows.values() if n)
    swapped = 0
    for item, (name, style) in rows.items():
        if name in FINISHES and style and style not in FINISHES:
            rows[item] = [style, name]
            swapped += 1

    def fill(item, name=None, style=None):
        row = rows.setdefault(int(item, 16), [None, None])
        if name and not row[0]:
            row[0] = name
        if style and not row[1] and style != row[0]:
            row[1] = style

    for item, (name, colourway) in load("gamenames")["ITEMS"].items():
        fill(item, name, colourway)
    tattoos = load("tattoodata")
    for item, (_, name, style, _, _) in tattoos["TATTOOS"].items():
        fill(item, name, tattoos["STYLES"][style] if style is not None else None)
    barber = load("barberdata")
    for group in ("STYLES", "COLOURS"):
        for entries in barber[group].values():
            for item, name in entries:
                fill(item, name)
    for group in ("BEARDS", "BEARD_COLOURS"):
        for item, name in barber[group]:
            fill(item, name)
    for item, name in barber["NAMES"].items():
        fill(item, name)
    families = load("garmentfamilies")
    for _, (_, _, _, _, name, _, items) in families["FAMILIES"].items():
        if name:
            for item in items:
                fill(item, name)
    for item, (_, colour, source, _, _, _) in families["VARIANTS"].items():
        if colour and source in ("game", "tag", "derived") and int(item, 16) in rows:
            fill(item, None, title(colour) if source != "game" else colour)
    for entry in load("itemcatalog")["ITEMS"]:
        if entry.get("k") in ("weapon", "weapon_kit", "attachment", "camo", "finish") and entry.get("t"):
            fill(entry["id"], entry["t"])
    kept = write_table(SRC / "wardrobe-labels.bin", rows)
    after = sum(1 for n, s in rows.values() if n)
    print(f"{kept} records ({before} named before, {after} now; {swapped} tattoo records turned round)")


if __name__ == "__main__":
    main()
