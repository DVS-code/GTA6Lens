//! Verified adult head IDs and model-compatible body variants from the game wardrobe data.

use zrox::appearance::Item;

pub const FEMALE_TAG: u64 = 0xE70F_1EC0_5867_9A99;
pub const MALE_TAG: u64 = 0x8595_6AD1_0F8A_D7CE;
pub const OWNERS: [&str; 9] = [
    "ex_discowmls_f_00", "cs_vicki", "a_m_o_aa_nudisthippie_nude_mixed_mid_00",
    "a_f_y_aa_nudistswingersexy_nude_mixed_mid_00", "a_f_o_aa_nudisthippie_nude_mixed_mid_00",
    "a_f_o_aa_nudist_nude_mixed_mid_00", "ie_abufo_f_00", "cs_raina_koleva",
    "a_f_y_aa_nudist_nude_mixed_mid_00",
];

// Three counts, followed by adult head records (8 bytes), child wardrobe item hashes (4 bytes),
// and compatibility records (16 bytes). All fields are little endian. Records are sorted by hash.
const DATA: &[u8] = include_bytes!("npc-body-variants.bin");
const HEAD_END: usize = 12 + count(0) * 8;
const CHILD_END: usize = HEAD_END + count(4) * 4;
const LAYER_END: usize = CHILD_END + count(8) * 16;

const fn count(start: usize) -> usize {
    u32::from_le_bytes([DATA[start], DATA[start + 1], DATA[start + 2], DATA[start + 3]]) as usize
}

fn word(row: &[u8], start: usize) -> u32 {
    u32::from_le_bytes(row[start..start + 4].try_into().unwrap())
}

pub fn adult_class(items: &[Item]) -> Option<u8> {
    let children = DATA[HEAD_END..CHILD_END].as_chunks::<4>().0;
    if items.iter().any(|item| children.binary_search_by_key(&item.hash, |row| word(row, 0)).is_ok()) {
        return None;
    }
    let adults = DATA[12..HEAD_END].as_chunks::<8>().0;
    items.iter().find_map(|item| {
        let index = adults.binary_search_by_key(&item.hash, |row| word(row, 0)).ok()?;
        Some(adults[index][4])
    })
}

#[derive(Clone, Copy)]
pub struct Layer {
    pub item: Item,
    pub owners: u16,
    pub region: usize,
    distance: u16,
}

pub fn layers(class: u8, items: &[Item]) -> [Option<Layer>; 2] {
    let female = class & 1 != 0;
    let regular = (class >> 1) & 3 == 0;
    let rows = DATA[CHILD_END..LAYER_END].as_chunks::<16>().0;
    let mut best: [Option<Layer>; 2] = [None, None];
    for item in items {
        let start = rows.partition_point(|row| word(row, 0) < item.hash);
        for row in rows[start..].iter().take_while(|row| word(*row, 0) == item.hash) {
            let region = match row[8] {
                0 if female => 0, // upper body
                1 if female => 1, // lower body
                2 if !female && regular => 1,
                3 if !female && !regular => 1,
                _ => continue,
            };
            let distance = u16::from_le_bytes([row[12], row[13]]);
            if best[region].is_none_or(|old| old.distance > distance) {
                best[region] = Some(Layer {
                    item: Item { hash: word(row, 4), variant: crate::openvi_assets::DEFAULT_VARIANT },
                    owners: u16::from_le_bytes([row[10], row[11]]),
                    region,
                    distance,
                });
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_native_layers_excludes_unconfirmed_ages_and_wrong_body_groups() {
        assert_eq!(DATA.len(), LAYER_END);
        assert!(adult_class(&[]).is_none());
        let adult = Item { hash: word(&DATA[12..], 0), variant: 0 };
        let child = Item { hash: word(&DATA[HEAD_END..], 0), variant: 0 };
        assert!(adult_class(&[adult]).is_some());
        assert!(adult_class(&[adult, child]).is_none());
        let rows = DATA[CHILD_END..LAYER_END].as_chunks::<16>().0;
        for female in [false, true] {
            let kind = if female { 1 } else { 2 };
            let row = rows.iter().find(|row| row[8] == kind).unwrap();
            let plain = Item { hash: word(row, 0), variant: 0 };
            let picked = layers(u8::from(female), &[plain])[1].unwrap();
            assert_eq!(picked.item.hash, word(row, 4));
            assert_ne!(picked.owners, 0);
            assert_ne!(layers(u8::from(!female), &[plain])[1].map(|l| l.item), Some(picked.item));
        }
    }
}
