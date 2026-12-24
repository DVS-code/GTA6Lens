//! Names for wardrobe items the game gives no display name.
//!
//! Most of the game's clothing never appears in a shop, so the game's text has no name for it.
//! Every item still has a mesh, and the mesh name says what it is: `hatcapcasual_fr1_006_...` is
//! the seventh casual cap made for the female body, `tshirtcrewneck_mr1_012_...` the thirteenth
//! crew-neck T-shirt for the male body. Items without a mesh (makeup, body shape settings, skin
//! effects) are named by their category. The tables are in `garment_tables.rs`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::garment_tables::{ANCESTRY, CATEGORIES, TYPES};

const ITEM_LABELS: &[u8] = include_bytes!("wardrobe-labels.bin");
const LABEL_RECORD_BYTES: usize = 12;

#[derive(Clone, Copy, Default)]
pub struct CatalogLabel {
    pub name: Option<&'static str>,
    pub style: Option<&'static str>,
}

/// The product and finish names indexed by the game item ID.
pub fn catalog_label(hash: u32) -> CatalogLabel {
    let word = |bytes: &[u8]| u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let split = 4 + word(ITEM_LABELS) as usize * LABEL_RECORD_BYTES;
    let rows = ITEM_LABELS[4..split].as_chunks::<LABEL_RECORD_BYTES>().0;
    let Ok(index) = rows.binary_search_by_key(&hash, |row| word(row)) else {
        return CatalogLabel::default();
    };
    let row = &rows[index];
    let text = |offset: u32| {
        let bytes = ITEM_LABELS.get(split + offset as usize..)?;
        let length = bytes.iter().position(|&b| b == 0)?;
        (length != 0).then(|| core::str::from_utf8(&bytes[..length]).ok()).flatten()
    };
    CatalogLabel { name: text(word(&row[4..])), style: text(word(&row[8..])) }
}

fn lookup(table: &[(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table.binary_search_by(|(k, _)| (*k).cmp(key)).ok().map(|i| table[i].1)
}

/// A category the wardrobe tables leave unnamed: the name its items share, its group and section.
pub fn category(hash: u32) -> Option<(&'static str, u8, &'static str)> {
    CATEGORIES.binary_search_by_key(&hash, |e| e.0).ok().map(|i| (CATEGORIES[i].1, CATEGORIES[i].2, CATEGORIES[i].3))
}

/// `fr1`, `mr1`, `mb1`, `fsk1`, ...: the body a mesh is made for.
fn is_body(token: &str) -> bool {
    let b = token.as_bytes();
    (2..=4).contains(&b.len())
        && matches!(b[0], b'f' | b'm')
        && b[b.len() - 1].is_ascii_digit()
        && b[1..b.len() - 1].iter().all(u8::is_ascii_lowercase)
}

/// `006` → 6.
fn model_index(token: &str) -> Option<u32> {
    (token.len() == 3 && token.bytes().all(|b| b.is_ascii_digit())).then(|| token.parse().ok()).flatten()
}

fn title_case(word: &str) -> String {
    let mut chars = word.chars();
    let mut out = String::new();
    if let Some(first) = chars.next() {
        out.push(first.to_ascii_uppercase());
        out.push_str(chars.as_str());
    }
    out
}

/// The character a mesh was made for, from its prefix (`cs_jason_...`, `u_m_m_clint_...`); none
/// for the shared wardrobe and the player characters' own copies.
fn owner(prefix: &[&str]) -> Option<String> {
    let first = *prefix.first()?;
    if first == "player" {
        return None;
    }
    let mut words: Vec<&str> = prefix.iter().copied().filter(|w| !w.bytes().any(|b| b.is_ascii_digit())).collect();
    if words.first() == Some(&"u") {
        // u_<sex>_<age>_<name>
        words.drain(..words.len().min(3));
    }
    words.retain(|w| !matches!(*w, "cs" | "hc" | "sc"));
    (!words.is_empty()).then(|| words.iter().map(|w| title_case(w)).collect::<Vec<_>>().join(" "))
}

/// A readable name from a mesh name: "Casual Cap 7", "Latin Eyes 60", "Caesar Cut 1 (Jason)".
pub fn mesh_label(mesh: &str) -> Option<String> {
    let parts: Vec<&str> = mesh.split('_').collect();
    // The body token, then the model number (heads and eyes have an ancestry code in between).
    let (at, ancestry, n) = (1..parts.len()).find_map(|i| {
        if !is_body(parts[i]) {
            return None;
        }
        if let Some(n) = parts.get(i + 1).and_then(|t| model_index(t)) {
            return Some((i, None, n));
        }
        let code = *parts.get(i + 1)?;
        let n = parts.get(i + 2).and_then(|t| model_index(t))?;
        (code.len() <= 4 && code.bytes().all(|b| b.is_ascii_lowercase())).then(|| (i, lookup(&ANCESTRY, code), n))
    })?;
    let head = parts[at - 1];
    let mut name = lookup(&TYPES, head).filter(|name| !name.is_empty())?;
    if head == "head" && parts[at..].contains(&"eyes") {
        name = "Eyes";
    }
    // Hair meshes name their texture after the model number ("hairbun_fr1_004_wavy_l06").
    let texture = (head.starts_with("hair") || head.starts_with("beard"))
        .then(|| parts.get(at + 2).copied())
        .flatten()
        .filter(|word| matches!(*word, "straight" | "wavy" | "curly" | "coily" | "braided" | "kinky" | "twisted" | "spiky" | "slick" | "textured"))
        .filter(|word| !name.to_ascii_lowercase().contains(&word[..word.len().min(5)]));
    let mut label = match (ancestry, texture) {
        (Some(ancestry), _) => format!("{ancestry} {name} {}", n + 1),
        (None, Some(texture)) => format!("{} {name} {}", title_case(texture), n + 1),
        (None, None) => format!("{name} {}", n + 1),
    };
    if let Some(owner) = owner(&parts[..at - 1]) {
        label = format!("{label} ({owner})");
    }
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_keeps_product_and_finish_names_separate() {
        let shirt = catalog_label(0xc04c_0dec);
        assert_eq!(shirt.name, Some("247 Big Chug T-Shirt"));
        assert_eq!(shirt.style, Some("Light Pink"));
        let hair = catalog_label(0x1f08_05bf);
        assert_eq!(hair.name, Some("Ash Blonde"));
        assert_eq!(hair.style, None);
        let pants = catalog_label(0x51a9_c1be);
        assert_eq!(pants.name, None);
        assert_eq!(pants.style, Some("Black"));
        let unnamed = catalog_label(0);
        assert!(unnamed.name.is_none() && unnamed.style.is_none());
    }

    #[test]
    fn names_garments_from_their_meshes() {
        assert_eq!(mesh_label("hatcapcasual_fr1_006_regular_ws01_full").as_deref(), Some("Casual Cap 7"));
        assert_eq!(mesh_label("tshirtcrewneck_mr1_012_regular_cc_tu_short_alt_02").as_deref(), Some("Crew-Neck T-Shirt 13"));
        assert_eq!(mesh_label("pantsleggings_fr1_001_slim_mw_mid_full").as_deref(), Some("Leggings 2"));
        assert_eq!(mesh_label("player_story000_00_sweatshirtcrewneck_fr1_000_loose_cc_un_long_full").as_deref(), Some("Crew-Neck Sweatshirt 1"));
        assert_eq!(mesh_label("cs_jason_haircaesar_mr1_000_straight_l02_non_sf_n_full").as_deref(), Some("Straight Caesar Cut 1 (Jason)"));
        assert_eq!(mesh_label("hairbun_fr1_004_wavy_l06_non_non_m_full").as_deref(), Some("Wavy Bun 5"));
        assert_eq!(mesh_label("hairboxbraid_fr1_002_braided_l08_non_sb_m_full").as_deref(), Some("Box Braids 3"));
        assert_eq!(mesh_label("u_m_m_farm_monster_man_bootslogger_mr1_000_mid_fh_full").as_deref(), Some("Logger Boots 1 (Farm Monster Man)"));
        assert_eq!(mesh_label("head_fr1_lat_059_o_eyes_full").as_deref(), Some("Latin Eyes 60"));
        assert_eq!(mesh_label("s01_watchnovak_mr1_000_regular_ws00_full").as_deref(), Some("Novak Watch 1"));
        assert_eq!(mesh_label("scextrahiddenpoly_fr1_001_regular_ws00_full"), None);
        assert_eq!(mesh_label(""), None);
        assert_eq!(category(0x2b7f_9bc8).map(|c| c.0), Some("Skin Tone"));
    }

    #[test]
    fn every_archived_mesh_type_is_named() {
        let mut unnamed = alloc::collections::BTreeSet::new();
        for garment in crate::openvi_assets::wardrobe() {
            let parts: Vec<&str> = garment.drawable.split('_').collect();
            if let Some(i) = (1..parts.len()).find(|&i| is_body(parts[i])) {
                if lookup(&TYPES, parts[i - 1]).is_none() {
                    unnamed.insert(parts[i - 1]);
                }
            }
        }
        assert!(unnamed.is_empty(), "mesh types without a name: {unnamed:?}");
    }
}
