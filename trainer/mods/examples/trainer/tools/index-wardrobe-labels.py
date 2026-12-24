"""Index the supplied wardrobe's exact item IDs, names, and finish names."""

import argparse
import json
from pathlib import Path
import re
import struct


def source_rows(path):
    source = path.read_text(encoding="utf-8-sig")
    cats = re.search(r"\bCATS\[\d+\]\s*=\s*\{(.*?)\};", source, re.S)[1]
    strings = re.search(r"\bSTR\[\d+\]\s*=\s*\{(.*?)\};", source, re.S)[1]
    pieces = re.search(r"\bPIECES\s*\[(\d+)\]\s*=\s*\{(.*?)\};", source, re.S)
    if pieces is None:
        raise ValueError("The source wardrobe has no piece table")

    def values(block):
        return [json.loads(word) for word in re.findall(r'"(?:[^"\\]|\\.)*"', block)]

    categories = values(cats)
    labels = values(strings)
    rows = []
    seen = set()
    for ident, group, name, style, sex in re.findall(
        r"\{0x([0-9A-F]+)U,\s*(\d+),\s*(\d+),\s*(\d+),\s*(\d+)\}",
        pieces[2],
        re.I,
    ):
        item = int(ident, 16)
        if item in seen:
            raise ValueError(f"Duplicate wardrobe ID {ident}")
        seen.add(item)
        rows.append((item, categories[int(group)], labels[int(name)], labels[int(style)], int(sex)))
    expected = int(pieces[1])
    if len(rows) != expected:
        raise ValueError(f"Parsed {len(rows)} records, expected {expected}")
    return sorted(rows)


def write_table(path, rows):
    data = bytearray()
    strings = bytearray(b"\0")
    offsets = {"": 0}

    def offset(label):
        if label not in offsets:
            offsets[label] = len(strings)
            strings.extend(label.encode("utf-8") + b"\0")
        return offsets[label]

    for item, _, name, style, _ in rows:
        if name or style:
            data.extend(struct.pack("<III", item, offset(name), offset(style)))
    path.write_bytes(struct.pack("<I", len(data) // 12) + data + strings)
    print(f"Indexed {len(data) // 12} named wardrobe IDs from {len(rows)} pieces")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("wardrobe", type=Path)
    args = parser.parse_args()
    output = Path(__file__).resolve().parents[1] / "src" / "wardrobe-labels.bin"
    write_table(output, source_rows(args.wardrobe))
