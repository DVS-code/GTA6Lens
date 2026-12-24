"""Build the scoped unlock table from local story catalog XML exports."""

import argparse
from pathlib import Path
import re
from struct import iter_unpack, pack, unpack_from
import xml.etree.ElementTree as ET


ITEM_ID = "hash_E9806307"
SUBMENUS = "hash_60744126/Item"
VEHICLE_SHOP = "hash_3CCEB8F5"  # Mod Shop Modifications
WEAPON_SUBMENUS = {
    "hash_2C3710A6", "hash_38A5EA27", "hash_56C450E0", "hash_8DF6E275",
}  # Attachments and Cosmetics in the two Modify menus
WEAPON_VARIANTS = {"hash_E51FE464", "hash_EBA902A9", "hash_0504BDDC"}
PLAYER_SHOPS = {
    "hash_1546FB62", "hash_18A93C8A", "hash_39C5D33F", "hash_3A7DC748",
    "hash_3C360116", "hash_50D3744E", "hash_5552F91C", "hash_584369CB",
    "hash_78A16518", "hash_817A7937", "hash_9D28EA9C", "hash_D1F7F979",
    "hash_E993EC0D", "hash_F5244559",
}
FLAGS = {"hash_02589EF2": 2, "hash_D86924B3": 4, "UF_PURCHASABLE": 8}


def items(node):
    return {
        item.findtext(ITEM_ID)
        for item in node.iter("Item")
        if item.find("itemType") is not None
    }


def shop_items(shops):
    player, vehicle, weapons = set(), set(), set()
    for shop in shops.find("hash_21102E94"):
        kind = shop.findtext("shoptype")
        if kind in PLAYER_SHOPS:
            player.update(items(shop))
        for root in shop.findall(SUBMENUS):
            if root.findtext(ITEM_ID) == VEHICLE_SHOP:
                vehicle.update(items(root))
            if kind == "hash_782D43DB":
                if root.findtext(ITEM_ID) in WEAPON_VARIANTS:
                    weapons.update(items(root))
                for child in root.findall(SUBMENUS):
                    if child.findtext(ITEM_ID) in WEAPON_SUBMENUS:
                        weapons.update(items(child))
    return player, vehicle, weapons


def award_flags(awards):
    flags = {}
    for award in awards.findall("hash_94F14FC3/awards/Value"):
        if award.find("debugonly").get("value") == "true":
            continue
        for item in award.iter("Item"):
            grants = item.findall("flags/Item")
            if not grants:
                continue
            key = item.findtext(ITEM_ID)
            for grant in grants:
                if grant.find("hash_1E720953").get("value") == "true":
                    flags[key] = flags.get(key, 0) | FLAGS.get(grant.findtext(ITEM_ID), 0)
    return flags


def vehicle_item_keys(catalog_items, archive_mods):
    count, = unpack_from("<I", archive_mods)
    parts = {f"hash_{record[0]:08X}" for record in iter_unpack("<III", archive_mods[4:4 + count * 12])}
    for _, entry in ET.iterparse(catalog_items, events=("end",)):
        if entry.tag == "Value":
            if entry.findtext("hash_6C42F444") in parts:
                yield entry.findtext(ITEM_ID)
            entry.clear()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("unlocks", type=Path)
    parser.add_argument("shops", type=Path)
    parser.add_argument("awards", type=Path)
    parser.add_argument("catalog_items", type=Path)
    args = parser.parse_args()
    source = Path(__file__).resolve().parent.parent / "src"
    registered = {entry.text for entry in ET.parse(args.unlocks).iter("Item")}
    player, vehicle, weapons = shop_items(ET.parse(args.shops).getroot())
    # Dynamic mod-shop entries use a store-item key linked to the native vehicle mod ID.
    vehicle.update(vehicle_item_keys(args.catalog_items, (source / "openvi-vehicle-mods.bin").read_bytes()))
    # The wardrobe and tattoo indexes also cover cosmetic rewards outside the shop's default menus.
    catalog = (source / "catalog_data.rs").read_text(encoding="utf-8")
    wardrobe = catalog.split("pub const WARDROBE:", 1)[1].split("];", 1)[0]
    tattoos = catalog.split("pub const TATTOOS:", 1)[1].split("];", 1)[0]
    player.update("hash_" + key for key in re.findall(r"^\s*\(0x([\dA-F]{8}),", wardrobe + tattoos, re.M))
    granted = award_flags(ET.parse(args.awards).getroot())
    combined = {}
    for category, group in enumerate((player, vehicle, weapons), 1):
        verified = {key for key in group & registered if granted.get(key, 0) & 2}
        print(f"{len(verified)} verified {('player', 'vehicle', 'weapon')[category - 1]} item unlocks")
        for key in verified:
            combined[int(key[5:], 16)] = (granted[key], category)
    assert all(key in combined for key in (0x89A8D826, 0xA49ECD22, 0x8B16FF0D, 0xF0F9DC27))
    (source / "cosmetic-unlocks.bin").write_bytes(b"".join(
        pack("<IBB", key, mask, category)
        for key, (mask, category) in sorted(combined.items())
    ))


if __name__ == "__main__":
    main()
