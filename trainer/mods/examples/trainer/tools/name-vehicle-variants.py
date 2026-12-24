"""Give src/vehicle-variants.txt the game's own names for its vehicle presets.

A preset the game names as a standout or a look ("Cousin Carlo's Akane") gets that name, from the
standout tables of After Hours Save Lab, a modified version of Save Garage by NotHGM
(https://github.com/NotHGM/save-garage, GPL-3.0): garagevariants.json (STANDOUTS, CALLED, LOOKS,
MISSION) and standoutdata.json (RECIPES), matched by the preset's hash. Any other preset gets a
readable name from its file name, its run-together words split apart ("gatortrainer" becomes
"Gator Trainer"; needs the wordfreq package).

    python3 tools/name-vehicle-variants.py <folder with the JSON tables>
"""
import json
import sys
from pathlib import Path

from wordfreq import top_n_list, zipf_frequency

SRC = Path(__file__).resolve().parents[1] / "src"
WORDS = {w for w in top_n_list("en", 80000) if w.isalpha() and (len(w) > 2 or w in ("a", "an", "of", "on", "in", "up", "to", "xl", "gt"))}
# Names of the game's places and brands, which no English word list has.
OWN = {"kowaa", "chobee", "keylento", "leonida", "ambrosia", "hamlet", "gellhorn", "millport", "belville", "rialto",
       "tequesta", "jackals", "bugstars", "cellerica", "ahol", "donk", "kortz", "grassrivers", "ozarks"}


def joaat(text):
    h = 0
    for b in text.lower().encode():
        h = (h + b) & 0xFFFFFFFF
        h = (h + (h << 10)) & 0xFFFFFFFF
        h ^= h >> 6
    h = (h + (h << 3)) & 0xFFFFFFFF
    h ^= h >> 11
    return (h + (h << 15)) & 0xFFFFFFFF


def split(token):
    """The cheapest split of a run-together token into common English words."""
    def cost(word):
        if word.isdigit():
            return 2.0
        if word in OWN:
            return 2.5
        return 8.5 - zipf_frequency(word, "en") if word in WORDS else None
    best = [(0.0, [])] + [(float("inf"), None)] * len(token)
    for i in range(1, len(token) + 1):
        for j in range(max(0, i - 18), i):
            c = cost(token[j:i])
            if c is not None and best[j][1] is not None and best[j][0] + c < best[i][0]:
                best[i] = (best[j][0] + c, best[j][1] + [token[j:i]])
    return best[-1][1] or [token]


# Presets whose file names the word split can't read well.
OVERRIDES = {
    "journey_unique_watsonbay_rustyrv_preset1": "Watson Bay Rusty RV",
    "journey_unique_watsonbay_swingerrv_preset1": "Watson Bay Swinger RV",
    "youga2_unique_watsonbay_campowndervan_preset1": "Watson Bay Camp Wonder Van",
    "squalo_char_jason_fish_preset1": "Jason's Fishing Boat",
    "seasparrow_purshase_ma_ssf_04_preset2": "Store Purchase",
    "mobilityscooter_ie_mobilityscooter_race_preset1": "Mobility Scooter Race",
    "shifter_unique_key_lento_shrimpandsave_preset1": "Keylento Shrimp And Save",
    "nimbus_amb_booybang_preset1": "Booy Bang",
}
WORD_NAMES = {"pv": "Personal Vehicle", "exon": "", "ie": ""}


def readable(model, asset):
    if asset in OVERRIDES:
        return OVERRIDES[asset]
    words = asset.lower().removeprefix(model.lower() + "_").split("_")
    words = [w for w in words if w not in ("preset", "unique", "excon", "amb", "front") and not (w.startswith("preset") and w[6:].isdigit())]
    parts = []
    for word in words:
        if word in WORD_NAMES:
            parts.extend(WORD_NAMES[word].split())
        else:
            parts.extend(part.capitalize() for part in split(word))
    return " ".join(parts) or "Variant"


def main():
    tables = Path(sys.argv[1])
    load = lambda name: json.loads((tables / f"{name}.json").read_text(encoding="utf-8"))
    variants = load("garagevariants")
    names = {}
    for table in (variants["STANDOUTS"], variants["CALLED"], variants["LOOKS"], load("standoutdata")["RECIPES"]):
        for key, entry in table.items():
            preset = int(key.strip("()").split(",")[1])
            names.setdefault(preset, entry["name"])
    path = SRC / "vehicle-variants.txt"
    lines = []
    named = 0
    raw = path.read_bytes()
    newline = "\r\n" if b"\r\n" in raw else "\n"
    for line in raw.decode("utf-8").splitlines():
        model, asset, _ = line.split("|", 2)
        name = names.get(joaat(asset))
        named += name is not None
        lines.append(f"{model}|{asset}|{name or readable(model, asset)}")
    path.write_bytes((newline.join(lines) + newline).encode("utf-8"))
    print(f"{len(lines)} presets, {named} with the game's own name")


if __name__ == "__main__":
    main()
