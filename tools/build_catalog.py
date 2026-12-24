# SPDX-License-Identifier: GPL-3.0-or-later
"""Builds gta6lens/data/catalog.json.gz (props, people, vehicles, animations,
weather) from VITrainer's source tables.

    py -3.12 tools/build_catalog.py <VITrainer source folder>
"""
import gzip
import json
import re
import sys
from pathlib import Path

ROW = re.compile(r'^\s*\((.*)\),\s*$')


def table(text, name):
    body = text.split(f"pub const {name}:", 1)[1].split("= [", 1)[1].split("\n];", 1)[0]
    for line in body.splitlines():
        m = ROW.match(line)
        if m:
            yield json.loads("[" + re.sub(r"0x([0-9A-Fa-f]+)", lambda h: str(int(h[1], 16)), m[1]) + "]")


def words(text, name):
    return json.loads("[" + text.split(f"pub const {name}:", 1)[1].split("= [", 1)[1].split("];", 1)[0] + "]")


# not offered in the app: nude models and sexual animations
ADULT = re.compile(r"nud(e|ist)|strip|twerk|sexy|pole dance|lap ?dance|topless|naked", re.I)


def main(src: Path):
    trainer = src / "mods/examples/trainer/src"
    data = (trainer / "catalog_data.rs").read_text(encoding="utf-8")
    names = (trainer / "names.rs").read_text(encoding="utf-8")
    kinds = {"Animal": "Animals", "Npc": "People", "Player": "Main characters"}
    cats = [kinds[c] for c in words(data, "PED_CATEGORIES")]
    vehicles = {m: n for m, n in table(names, "VEHICLE_NAMES")}
    vehicles.update({m: n for m, n in table(data, "VEHICLES")})
    acts = words(data, "ANIM_CATEGORIES")
    props = []
    for line in (trainer / "prop-catalog.tsv").read_text(encoding="utf-8").splitlines():
        group, label, model = line.split("\t")
        props.append([model, group, label])
    out = {
        "props": props,
        "peds": [[f"{m:016x}", cats[c], n] for m, c, n in table(data, "PEDS") if not ADULT.search(n)],
        "vehicles": sorted(([f"{m:016x}", "Vehicles", n] for m, n in vehicles.items()), key=lambda v: v[2].lower()),
        "anims": [[acts[c], n, d, clip, loop, upper] for c, n, d, clip, loop, upper in table(data, "ANIMS")
                  if not ADULT.search(n + " " + acts[c])],
    }
    to = Path(__file__).resolve().parent.parent / "gta6lens" / "data" / "catalog.json.gz"
    to.write_bytes(gzip.compress(json.dumps(out, separators=(",", ":"), ensure_ascii=False).encode(), 9, mtime=0))
    print({k: len(v) for k, v in out.items()}, to.stat().st_size, "bytes")


main(Path(sys.argv[1]))
