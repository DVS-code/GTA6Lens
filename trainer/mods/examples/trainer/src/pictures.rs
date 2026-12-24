//! The game's grid pictures of weapons and clothing, for picture cards like the vehicle
//! spawner's. VITrainer finds them in the local game files when it attaches (zrox-inject's
//! showroom) and lists their names in the preview cache's `pictures.txt`; this matches an item
//! to a picture by name.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use zrox::Game;

use crate::showroom::Picture;

/// The game's colour swatch of each wardrobe item (see tools/index-garment-swatches.py).
static SWATCHES: &[u8] = include_bytes!("garment-swatches.bin");

/// The game's colour swatch of a wardrobe item, if it has one.
pub fn garment_swatch(item: u32) -> Option<[u8; 3]> {
    let count = u32::from_le_bytes(SWATCHES.get(..4)?.try_into().ok()?) as usize;
    let records = SWATCHES.get(4..4 + count * 8)?;
    let id = |n: usize| u32::from_le_bytes(records[n * 8..n * 8 + 4].try_into().unwrap());
    let (mut low, mut high) = (0, count);
    while low < high {
        let mid = (low + high) / 2;
        match id(mid).cmp(&item) {
            core::cmp::Ordering::Less => low = mid + 1,
            core::cmp::Ordering::Greater => high = mid,
            core::cmp::Ordering::Equal => {
                let at = mid * 8 + 4;
                return Some([records[at], records[at + 1], records[at + 2]]);
            }
        }
    }
    None
}

/// How often the list is read again while it isn't there yet (it is built in the background).
const RELOAD_MS: u64 = 5_000;
const LIST_BYTES: usize = 4 << 20;

#[derive(Default)]
pub struct Pictures {
    /// The name after `grid_sml_l_<kind>_`, to its picture.
    names: BTreeMap<String, Picture>,
    loaded: bool,
    next_load: u64,
    logged: bool,
}

/// The names a weapon's picture may have: its spec name and the spec name without the
/// `weaponspec_` prefix and the `_default` variant ("pistol_service").
fn weapon_names(spec: &str) -> Vec<String> {
    let bare = spec.trim_start_matches("weaponspec_");
    let mut names = alloc::vec![String::from(spec), String::from(bare)];
    if let Some(model) = bare.strip_suffix("_default") {
        names.push(String::from(model));
    }
    names
}

/// The names a garment's picture may have: its mesh without the body and fit words
/// ("tshirtcrewneck_mr1_012") and its item ID.
fn garment_names(drawable: &str, item: u32) -> Vec<String> {
    let mut names = alloc::vec![alloc::format!("{item:08x}")];
    if !drawable.is_empty() {
        names.push(String::from(drawable));
        let parts: Vec<&str> = drawable.split('_').collect();
        if parts.len() >= 3 {
            names.push(parts[..3].join("_"));
        }
    }
    names
}

impl Pictures {
    fn ensure(&mut self, g: &Game<'_>) {
        if self.loaded || g.now_ms() < self.next_load {
            return;
        }
        self.next_load = g.now_ms() + RELOAD_MS;
        let cache = g.settings().get("showroom_cache").unwrap_or_default();
        if cache.is_empty() {
            return;
        }
        let Some(list) = zrox::host::read_host_file(&alloc::format!("{cache}\\pictures.txt"), LIST_BYTES) else { return };
        let text = String::from_utf8_lossy(&list);
        for token in text.lines().map(str::trim).filter(|t| t.starts_with("grid_sml_l_")) {
            let rest = &token["grid_sml_l_".len()..];
            let name = rest.split_once('_').map_or(rest, |(_, name)| name);
            let picture = Picture { key: zrox::hash::archive_name(token), ui: true, swatch: None };
            self.names.entry(String::from(name)).or_insert(picture);
            self.names.entry(String::from(rest)).or_insert(picture);
        }
        self.loaded = true;
        if !self.logged {
            self.logged = true;
            zrox::log!("pictures: {} grid pictures besides vehicles", text.lines().count());
        }
    }

    fn find(&mut self, g: &Game<'_>, names: &[String]) -> Option<Picture> {
        self.ensure(g);
        names.iter().find_map(|name| self.names.get(name).copied())
    }

    /// The picture of a weapon, if the game has one.
    pub fn weapon(&mut self, g: &Game<'_>, weapon: u32) -> Option<Picture> {
        let spec = crate::weapon_specs::spec(weapon)?;
        self.find(g, &weapon_names(spec))
    }

    /// The picture of a wardrobe item, if the game has one.
    pub fn garment(&mut self, g: &Game<'_>, drawable: &str, item: u32) -> Option<Picture> {
        self.find(g, &garment_names(drawable, item))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garment_swatches_are_the_games() {
        // Jason's olive bomber jacket and a light blue crew-neck tee (Save Lab's game swatches).
        assert_eq!(garment_swatch(0x0008_a1ae), Some([0x53, 0x56, 0x3c]));
        assert_eq!(garment_swatch(0x0023_3eb5), Some([0x7e, 0x94, 0x97]));
        assert_eq!(garment_swatch(1), None);
    }

    #[test]
    fn weapon_and_garment_picture_names() {
        assert_eq!(weapon_names("weaponspec_pistol_service_default"),
            ["weaponspec_pistol_service_default", "pistol_service_default", "pistol_service"]);
        assert_eq!(garment_names("tshirtcrewneck_mr1_012_regular_cc", 0xc04c_0dec),
            ["c04c0dec", "tshirtcrewneck_mr1_012_regular_cc", "tshirtcrewneck_mr1_012"]);
    }
}
