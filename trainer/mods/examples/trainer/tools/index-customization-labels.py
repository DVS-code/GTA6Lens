"""Index the in-game display labels from local story catalogs and English text archives."""

import argparse
from collections import defaultdict
from pathlib import Path
import re
import struct
import xml.etree.ElementTree as ET

def parse(p):
    d=p.read_bytes()
    u32=lambda p:struct.unpack_from('<I',d,p)[0]
    u16=lambda p:struct.unpack_from('<H',d,p)[0]
    if d[16:21] not in (b'0DRPz',b'0DRP{'):return {}
    table=u32(0x38)&0xfffffff
    blobs=[(u32(i),u32(i+4),u32(i+8)&0xfffffff) for i in range(table,table+u16(0x4c)*16,16)]
    k={t:(l,off) for t,l,off in blobs}
    if 0x101 not in k or 0xa8478889 not in k:return {}
    sz,off=k[0x101]
    nref,refs=k[0xa8478889]
    out={}
    for i in range(off,off+sz-15,16):
        ident, unused, loc=struct.unpack_from('<IIQ',d,i)
        j=loc>>24
        if not ident or unused or loc&0xffffff!=1 or j>=nref//16:continue
        ptr=struct.unpack_from('<Q',d,refs+j*16+8)[0]
        k=(ptr&0xfffff)-1
        if not 0<=k<len(blobs):continue
        _,size,start=blobs[k]; at=start+(ptr>>20)
        end=d.find(b'\0',at,start+size)
        if end>at: out[ident]=d[at:end].decode('utf-8',errors='replace')
    return out

def key(text):
    return int(text[5:], 16) if text and re.fullmatch(r"hash_[0-9A-Fa-f]{8}", text) else 0


def write_index(path, labels, texts):
    rows = []
    strings = bytearray(b"\0")
    offsets = {}
    for item, label in sorted(labels.items()):
        text = re.sub(r"~(?:case_\w+|[a-z]+)~", "", texts[label]).strip()
        if not text or len(text) > 120 or "\n" in text or "\r" in text or "\t" in text:
            continue
        if text not in offsets:
            offsets[text] = len(strings)
            strings.extend(text.encode("utf-8") + b"\0")
        rows.append(struct.pack("<III", item, label, offsets[text]))
    path.write_bytes(struct.pack("<I", len(rows)) + b"".join(rows) + strings)
    print(f"Indexed {len(rows)} exact in-game labels")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("items", type=Path)
    parser.add_argument("english", type=Path)
    args = parser.parse_args()
    texts = {}
    # Prefer the item-specific table when the same key also exists in other text banks.
    for table in sorted(args.english.iterdir(), key=lambda p: (p.name.startswith("idb_"), p.name)):
        if table.is_file():
            texts.update(parse(table))
    labels = {}
    parts = defaultdict(set)
    for _, entry in ET.iterparse(args.items, events=("end",)):
        if entry.tag != "Value":
            continue
        item = key(entry.findtext("hash_E9806307"))
        if item:
            if item in texts:
                labels.setdefault(item, item)
            part = key(entry.findtext("hash_6C42F444"))
            if part and part != item:
                parts[part].add(item)
            for prop in entry.findall("hash_C9B8217D/Item"):
                if key(prop.findtext("hash_3165B05D")) == 0x73186832:
                    label = key(prop.findtext("hash_33429E55/Item"))
                    if label in texts:
                        labels[item] = label
        entry.clear()

    for part, aliases in parts.items():
        options = {labels[item] for item in aliases if item in labels}
        if len(options) == 1:
            labels.setdefault(part, options.pop())
        elif part in texts:
            labels.setdefault(part, part)
    write_index(Path(__file__).resolve().parent.parent / "src/customization-labels.bin", labels, texts)


if __name__ == "__main__":
    main()

