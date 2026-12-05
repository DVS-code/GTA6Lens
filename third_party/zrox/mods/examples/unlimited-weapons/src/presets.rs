//! Loadout presets, weapon group filtering, and custom slot serialization.
//!
//! Kept free of game-memory calls so every rule can be unit-tested on the host.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use zrox::weapons::{HANDS, UNARMED};
use zrox::{Weapon, WeaponModel};

/// Number of persistent custom loadout slots stored in `Store`.
pub const CUSTOM_SLOTS: usize = 3;

/// A built-in named loadout preset matched by weapon wheel group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinPreset {
    Street,
    Assault,
    Sniper,
    Heavy,
    All,
}

impl BuiltinPreset {
    pub const ALL: [BuiltinPreset; 5] = [
        BuiltinPreset::Street,
        BuiltinPreset::Assault,
        BuiltinPreset::Sniper,
        BuiltinPreset::Heavy,
        BuiltinPreset::All,
    ];

    /// Short identifier used in console commands and TOML config.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Street => "street",
            Self::Assault => "assault",
            Self::Sniper => "sniper",
            Self::Heavy => "heavy",
            Self::All => "all",
        }
    }

    /// Human-readable label shown in the menu and HUD toasts.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Street => "Street",
            Self::Assault => "Assault",
            Self::Sniper => "Sniper",
            Self::Heavy => "Heavy / Explosives",
            Self::All => "All Weapons",
        }
    }

    /// Short description shown in the menu footer.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Street => "Pistols, revolvers, SMGs, melee, and throwables.",
            Self::Assault => "Rifles, shotguns, sidearms, and throwables.",
            Self::Sniper => "Sniper rifles, sidearms, SMGs, and melee.",
            Self::Heavy => "Heavy weapons, machine guns, shotguns, and throwables.",
            Self::All => "Every carryable weapon in the game catalog with max ammo.",
        }
    }

    /// Weapon wheel group names included in this preset (`None` means every carryable weapon).
    pub const fn groups(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Street => Some(&["Pistol", "Revolver", "SMG", "Melee", "Thrown"]),
            Self::Assault => Some(&["Rifle", "Shotgun", "Pistol", "Thrown"]),
            Self::Sniper => Some(&["Sniper", "Pistol", "SMG", "Melee"]),
            Self::Heavy => Some(&["Heavy", "Machine gun", "Shotgun", "Thrown"]),
            Self::All => None,
        }
    }

    /// Parses a preset name (case-insensitive, accepts common aliases).
    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "street" => Some(Self::Street),
            "assault" | "rifle" => Some(Self::Assault),
            "sniper" | "marksman" => Some(Self::Sniper),
            "heavy" | "explosives" | "heavy/explosives" => Some(Self::Heavy),
            "all" | "all_weapons" | "everything" => Some(Self::All),
            _ => None,
        }
    }
}

/// Identifies either a built-in preset or one of the persistent custom slots (`0..CUSTOM_SLOTS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadoutId {
    Builtin(BuiltinPreset),
    Custom(usize),
}

impl LoadoutId {
    pub fn parse(input: &str) -> Option<Self> {
        let norm = input.trim().to_ascii_lowercase();
        if let Some(p) = BuiltinPreset::parse(&norm) {
            return Some(Self::Builtin(p));
        }
        if let Some(rest) = norm.strip_prefix("custom") {
            let rest = rest.trim_start_matches(['_', '-', ' ']);
            if let Ok(n) = rest.parse::<usize>() {
                if (1..=CUSTOM_SLOTS).contains(&n) {
                    return Some(Self::Custom(n - 1));
                }
            }
        }
        None
    }

    pub fn label(self) -> String {
        match self {
            Self::Builtin(p) => String::from(p.label()),
            Self::Custom(i) => format!("Custom {}", i + 1),
        }
    }
}

/// Store key for custom slot `slot` (`0..CUSTOM_SLOTS`).
pub fn custom_slot_key(slot: usize) -> String {
    format!("loadout.custom_{}", slot + 1)
}

/// Returns whether a weapon from the catalog is an actual carryable weapon (not empty hands).
pub fn is_real_weapon(weapon: Weapon) -> bool {
    weapon != HANDS && weapon != UNARMED && weapon.hash() != 0
}

/// Returns whether a weapon wheel group name belongs to `preset`.
pub fn group_matches_preset(preset: BuiltinPreset, group: &str) -> bool {
    match preset.groups() {
        None => true,
        Some(groups) => groups.iter().any(|g| group.eq_ignore_ascii_case(g)),
    }
}

/// Selects the weapons from `catalog` belonging to `preset`, deduplicated by hash.
pub fn select_preset_weapons(catalog: &[WeaponModel], preset: BuiltinPreset) -> Vec<Weapon> {
    let mut out = Vec::new();
    for entry in catalog {
        if !is_real_weapon(entry.weapon) {
            continue;
        }
        if group_matches_preset(preset, &entry.group) && !out.contains(&entry.weapon) {
            out.push(entry.weapon);
        }
    }
    out
}

/// Serializes a custom loadout (`(weapon, ammo)`) for `zrox::Store`.
pub fn encode_custom_loadout(kit: &[(Weapon, u32)]) -> String {
    let mut out = String::new();
    for (idx, &(w, ammo)) in kit.iter().enumerate() {
        if !is_real_weapon(w) {
            continue;
        }
        if idx > 0 && !out.is_empty() {
            out.push(',');
        }
        out.push_str(&format!("{:#010x}:{}", w.hash(), ammo));
    }
    out
}

/// Parses a custom loadout string previously produced by [`encode_custom_loadout`].
pub fn decode_custom_loadout(raw: &str) -> Vec<(Weapon, u32)> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((hash_str, ammo_str)) = part.split_once(':') else {
            continue;
        };
        let hex = hash_str.trim().strip_prefix("0x").or_else(|| hash_str.trim().strip_prefix("0X"));
        let hash = match hex {
            Some(h) => u32::from_str_radix(h, 16).ok(),
            None => hash_str.trim().parse::<u32>().ok(),
        };
        let ammo = ammo_str.trim().parse::<u32>().ok();
        if let (Some(h), Some(a)) = (hash, ammo) {
            let w = Weapon::from_hash(h);
            if is_real_weapon(w) && !out.iter().any(|&(existing, _)| existing == w) {
                out.push((w, a));
            }
        }
    }
    out
}

/// Computes the next loadout in the quick-cycle order (built-in presets + populated custom slots).
pub fn next_cycle_loadout(current: Option<LoadoutId>, populated_customs: &[bool; CUSTOM_SLOTS]) -> LoadoutId {
    let mut order = Vec::with_capacity(BuiltinPreset::ALL.len() + CUSTOM_SLOTS);
    for preset in BuiltinPreset::ALL {
        order.push(LoadoutId::Builtin(preset));
    }
    for (slot, &has_items) in populated_customs.iter().enumerate() {
        if has_items {
            order.push(LoadoutId::Custom(slot));
        }
    }
    match current.and_then(|c| order.iter().position(|&id| id == c)) {
        Some(idx) => order[(idx + 1) % order.len()],
        None => order[0],
    }
}

/// Clamps the refill interval (in ms) into a safe runtime window.
pub fn clamp_refill_interval(ms: u64) -> u64 {
    ms.clamp(200, 10_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn group_matching_for_each_preset() {
        assert!(group_matches_preset(BuiltinPreset::Street, "Pistol"));
        assert!(group_matches_preset(BuiltinPreset::Street, "smg"));
        assert!(!group_matches_preset(BuiltinPreset::Street, "Sniper"));

        assert!(group_matches_preset(BuiltinPreset::Assault, "Rifle"));
        assert!(group_matches_preset(BuiltinPreset::Assault, "Shotgun"));
        assert!(!group_matches_preset(BuiltinPreset::Assault, "Heavy"));

        assert!(group_matches_preset(BuiltinPreset::Sniper, "Sniper"));
        assert!(group_matches_preset(BuiltinPreset::Heavy, "Heavy"));
        assert!(group_matches_preset(BuiltinPreset::Heavy, "Machine gun"));
        assert!(group_matches_preset(BuiltinPreset::All, "Anything"));
    }

    #[test]
    fn parse_builtin_and_custom_loadout_ids() {
        assert_eq!(LoadoutId::parse("street"), Some(LoadoutId::Builtin(BuiltinPreset::Street)));
        assert_eq!(LoadoutId::parse("ASSAULT"), Some(LoadoutId::Builtin(BuiltinPreset::Assault)));
        assert_eq!(LoadoutId::parse("marksman"), Some(LoadoutId::Builtin(BuiltinPreset::Sniper)));
        assert_eq!(LoadoutId::parse("explosives"), Some(LoadoutId::Builtin(BuiltinPreset::Heavy)));
        assert_eq!(LoadoutId::parse("all"), Some(LoadoutId::Builtin(BuiltinPreset::All)));
        assert_eq!(LoadoutId::parse("custom1"), Some(LoadoutId::Custom(0)));
        assert_eq!(LoadoutId::parse("custom_2"), Some(LoadoutId::Custom(1)));
        assert_eq!(LoadoutId::parse("custom-3"), Some(LoadoutId::Custom(2)));
        assert_eq!(LoadoutId::parse("custom0"), None);
        assert_eq!(LoadoutId::parse("custom4"), None);
        assert_eq!(LoadoutId::parse("unknown"), None);
    }

    #[test]
    fn real_weapon_filters_unarmed_and_hands() {
        assert!(!is_real_weapon(HANDS));
        assert!(!is_real_weapon(UNARMED));
        assert!(!is_real_weapon(Weapon::from_hash(0)));
        assert!(is_real_weapon(Weapon::from_hash(0x1B06_D571)));
    }

    #[test]
    fn custom_loadout_round_trip_and_sanitization() {
        let w1 = Weapon::from_hash(0x1B06_D571);
        let w2 = Weapon::from_hash(0x0BFE_u32);
        let kit = vec![(w1, 250), (HANDS, 0), (w2, 9999)];
        let encoded = encode_custom_loadout(&kit);
        assert_eq!(encoded, "0x1b06d571:250,0x00000bfe:9999");

        let decoded = decode_custom_loadout(&encoded);
        assert_eq!(decoded, vec![(w1, 250), (w2, 9999)]);

        // Deduplicates and ignores malformed entries.
        let messy = "0x1b06d571:120, bad_entry, 0x1b06d571:999, 0x00000000:50, 0x00000bfe:42";
        assert_eq!(decode_custom_loadout(messy), vec![(w1, 120), (w2, 42)]);
    }

    #[test]
    fn quick_cycle_wraps_through_builtins_and_populated_customs() {
        let none_populated = [false, false, false];
        let mut cur = None;
        let expected = [
            LoadoutId::Builtin(BuiltinPreset::Street),
            LoadoutId::Builtin(BuiltinPreset::Assault),
            LoadoutId::Builtin(BuiltinPreset::Sniper),
            LoadoutId::Builtin(BuiltinPreset::Heavy),
            LoadoutId::Builtin(BuiltinPreset::All),
            LoadoutId::Builtin(BuiltinPreset::Street),
        ];
        for exp in expected {
            let next = next_cycle_loadout(cur, &none_populated);
            assert_eq!(next, exp);
            cur = Some(next);
        }

        let with_custom = [false, true, false];
        let after_all = next_cycle_loadout(Some(LoadoutId::Builtin(BuiltinPreset::All)), &with_custom);
        assert_eq!(after_all, LoadoutId::Custom(1));
        let wrapped = next_cycle_loadout(Some(LoadoutId::Custom(1)), &with_custom);
        assert_eq!(wrapped, LoadoutId::Builtin(BuiltinPreset::Street));
    }

    #[test]
    fn refill_interval_is_clamped() {
        assert_eq!(clamp_refill_interval(0), 200);
        assert_eq!(clamp_refill_interval(1000), 1000);
        assert_eq!(clamp_refill_interval(60_000), 10_000);
    }

    #[test]
    fn preset_groups_are_non_empty_except_all() {
        for preset in BuiltinPreset::ALL {
            match preset {
                BuiltinPreset::All => assert!(preset.groups().is_none()),
                other => assert!(!other.groups().unwrap().is_empty()),
            }
        }
    }
}
