//! Pure data model, preset catalog, and string/TOML parsing for the Criminal Profile Selector.

use alloc::format;
use alloc::string::String;
use zrox::story::{CriminalStatus, RelationshipLevel};

/// Maximum wanted level supported by the game (0..=6).
pub const MAX_WANTED: u32 = 6;

/// Built-in criminal profile presets plus `Custom`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresetId {
    CleanCitizen,
    StreetHustler,
    WantedOutlaw,
    Mastermind,
    UnhingedPsycho,
    Custom,
}

impl PresetId {
    /// All selectable quick presets (excluding `Custom`).
    pub const QUICK: [Self; 5] = [
        Self::CleanCitizen,
        Self::StreetHustler,
        Self::WantedOutlaw,
        Self::Mastermind,
        Self::UnhingedPsycho,
    ];

    /// All preset variants including `Custom`.
    pub const ALL: [Self; 6] = [
        Self::CleanCitizen,
        Self::StreetHustler,
        Self::WantedOutlaw,
        Self::Mastermind,
        Self::UnhingedPsycho,
        Self::Custom,
    ];

    /// Canonical snake_case identifier for TOML, Store, and console commands.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::CleanCitizen => "clean_citizen",
            Self::StreetHustler => "street_hustler",
            Self::WantedOutlaw => "wanted_outlaw",
            Self::Mastermind => "mastermind",
            Self::UnhingedPsycho => "unhinged_psycho",
            Self::Custom => "custom",
        }
    }

    /// Human-readable display name shown in the in-game menu and HUD toasts.
    pub const fn label(self) -> &'static str {
        match self {
            Self::CleanCitizen => "Clean Citizen",
            Self::StreetHustler => "Street Hustler",
            Self::WantedOutlaw => "Wanted Outlaw",
            Self::Mastermind => "Mastermind",
            Self::UnhingedPsycho => "Unhinged Psycho",
            Self::Custom => "Custom",
        }
    }

    /// Short description shown at the bottom of the in-game menu.
    pub const fn description(self) -> &'static str {
        match self {
            Self::CleanCitizen => "Professional (4/4), Hot Together (4/4), 0 stars, police ignore crimes.",
            Self::StreetHustler => "Hardened (3/4), Crazy in Love (3/4), 1 star (max 4), normal police.",
            Self::WantedOutlaw => "Violent (2/4), Not So Hot (2/4), 4-star pursuit (max 6).",
            Self::Mastermind => "Professional (4/4), Crazy in Love (3/4), 0 stars, police ignore crimes.",
            Self::UnhingedPsycho => "Psycho (1/4), Running on Empty (1/4), 5-star chaos (max 6).",
            Self::Custom => "User-customized combination of temperament, relationship, and heat.",
        }
    }

    /// Parses a preset name, slug, number (`1`..=`5`), or short alias.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = normalize_key(raw);
        match s.as_str() {
            "clean_citizen" | "clean" | "citizen" | "1" => Some(Self::CleanCitizen),
            "street_hustler" | "hustler" | "street" | "2" => Some(Self::StreetHustler),
            "wanted_outlaw" | "outlaw" | "wanted" | "3" => Some(Self::WantedOutlaw),
            "mastermind" | "boss" | "pro" | "4" => Some(Self::Mastermind),
            "unhinged_psycho" | "psycho" | "unhinged" | "chaos" | "5" => Some(Self::UnhingedPsycho),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    /// Cycles to the next quick preset.
    pub const fn next_quick(self) -> Self {
        match self {
            Self::CleanCitizen => Self::StreetHustler,
            Self::StreetHustler => Self::WantedOutlaw,
            Self::WantedOutlaw => Self::Mastermind,
            Self::Mastermind => Self::UnhingedPsycho,
            Self::UnhingedPsycho | Self::Custom => Self::CleanCitizen,
        }
    }

    /// The default profile values associated with a quick preset.
    pub const fn values(self) -> ProfileValues {
        match self {
            Self::CleanCitizen => ProfileValues {
                criminal_status: CriminalStatus::Professional,
                relationship_level: RelationshipLevel::HotTogether,
                wanted_level: 0,
                max_wanted_level: 0,
                ignored_by_police: true,
            },
            Self::StreetHustler => ProfileValues {
                criminal_status: CriminalStatus::Hardened,
                relationship_level: RelationshipLevel::CrazyInLove,
                wanted_level: 1,
                max_wanted_level: 4,
                ignored_by_police: false,
            },
            Self::WantedOutlaw => ProfileValues {
                criminal_status: CriminalStatus::Violent,
                relationship_level: RelationshipLevel::NotSoHot,
                wanted_level: 4,
                max_wanted_level: 6,
                ignored_by_police: false,
            },
            Self::Mastermind => ProfileValues {
                criminal_status: CriminalStatus::Professional,
                relationship_level: RelationshipLevel::CrazyInLove,
                wanted_level: 0,
                max_wanted_level: 6,
                ignored_by_police: true,
            },
            Self::UnhingedPsycho => ProfileValues {
                criminal_status: CriminalStatus::Psycho,
                relationship_level: RelationshipLevel::RunningOnEmpty,
                wanted_level: 5,
                max_wanted_level: 6,
                ignored_by_police: false,
            },
            Self::Custom => ProfileValues {
                criminal_status: CriminalStatus::Hardened,
                relationship_level: RelationshipLevel::CrazyInLove,
                wanted_level: 0,
                max_wanted_level: 6,
                ignored_by_police: false,
            },
        }
    }
}

/// The gameplay fields controlled by a criminal profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileValues {
    pub criminal_status: CriminalStatus,
    pub relationship_level: RelationshipLevel,
    pub wanted_level: u32,
    pub max_wanted_level: u32,
    pub ignored_by_police: bool,
}

impl ProfileValues {
    /// Clamps wanted levels to `0..=6` and ensures `max_wanted_level >= wanted_level` when wanted > 0.
    pub fn sanitize(mut self) -> Self {
        self.wanted_level = self.wanted_level.min(MAX_WANTED);
        self.max_wanted_level = self.max_wanted_level.min(MAX_WANTED);
        if self.wanted_level > self.max_wanted_level {
            self.max_wanted_level = self.wanted_level;
        }
        self
    }

    /// Whether "Never Wanted" is effectively enabled (`wanted == 0`, `max == 0`, `ignored_by_police`).
    pub const fn is_never_wanted(&self) -> bool {
        self.wanted_level == 0 && self.max_wanted_level == 0 && self.ignored_by_police
    }

    /// Returns the matching quick preset if all fields match one exactly, else `PresetId::Custom`.
    pub fn detect_preset(&self) -> PresetId {
        for preset in PresetId::QUICK {
            if preset.values() == *self {
                return preset;
            }
        }
        PresetId::Custom
    }
}

/// Full mod configuration & selected profile state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileConfig {
    pub preset: PresetId,
    pub values: ProfileValues,
    /// Re-apply on `on_start` (default `false`).
    pub auto_apply: bool,
    /// Periodically re-apply `criminal_status` and `relationship_level` so story/world events
    /// don't drift them.
    pub lock_profile: bool,
}

impl Default for ProfileConfig {
    fn default() -> Self {
        Self::from_preset(PresetId::CleanCitizen)
    }
}

impl ProfileConfig {
    pub const fn from_preset(preset: PresetId) -> Self {
        Self {
            preset,
            values: preset.values(),
            auto_apply: false,
            lock_profile: false,
        }
    }

    /// Applies a quick preset while preserving `auto_apply` and `lock_profile`.
    pub fn select_preset(&mut self, preset: PresetId) {
        self.preset = preset;
        if preset != PresetId::Custom {
            self.values = preset.values();
        }
    }

    /// Recomputes `preset` after an individual field edit.
    pub fn sync_preset_tag(&mut self) {
        self.values = self.values.sanitize();
        self.preset = self.values.detect_preset();
    }

    /// Compact one-line summary for HUD toasts and console output.
    pub fn summary(&self) -> String {
        let police = if self.values.is_never_wanted() {
            "Never Wanted"
        } else if self.values.ignored_by_police {
            "Police Ignored"
        } else {
            "Police Active"
        };
        format!(
            "{} | {} | {} | Wanted {}/{} ({})",
            self.preset.label(),
            self.values.criminal_status.label(),
            self.values.relationship_level.label(),
            self.values.wanted_level,
            self.values.max_wanted_level,
            police
        )
    }
}

/// Canonical snake_case slug for [`CriminalStatus`].
pub const fn criminal_status_slug(status: CriminalStatus) -> &'static str {
    match status {
        CriminalStatus::Psycho => "psycho",
        CriminalStatus::Violent => "violent",
        CriminalStatus::Hardened => "hardened",
        CriminalStatus::Professional => "professional",
    }
}

/// Parses a [`CriminalStatus`] from a slug, display name, or 1-based tier number (`1`..=`4`).
pub fn parse_criminal_status(raw: &str) -> Option<CriminalStatus> {
    let s = normalize_key(raw);
    match s.as_str() {
        "1" | "psycho" | "1_4_psycho" => Some(CriminalStatus::Psycho),
        "2" | "violent" | "2_4_violent" => Some(CriminalStatus::Violent),
        "3" | "hardened" | "3_4_hardened" => Some(CriminalStatus::Hardened),
        "4" | "professional" | "pro" | "4_4_professional" => Some(CriminalStatus::Professional),
        _ => None,
    }
}

/// Canonical snake_case slug for [`RelationshipLevel`].
pub const fn relationship_level_slug(level: RelationshipLevel) -> &'static str {
    match level {
        RelationshipLevel::RunningOnEmpty => "running_on_empty",
        RelationshipLevel::NotSoHot => "not_so_hot",
        RelationshipLevel::CrazyInLove => "crazy_in_love",
        RelationshipLevel::HotTogether => "hot_together",
    }
}

/// Parses a [`RelationshipLevel`] from a slug, alias, or 1-based tier number (`1`..=`4`).
pub fn parse_relationship_level(raw: &str) -> Option<RelationshipLevel> {
    let s = normalize_key(raw);
    match s.as_str() {
        "1" | "running_on_empty" | "empty" | "running" => Some(RelationshipLevel::RunningOnEmpty),
        "2" | "not_so_hot" | "partners" | "partners_in_crime" => Some(RelationshipLevel::NotSoHot),
        "3" | "crazy_in_love" | "crazy" | "love" => Some(RelationshipLevel::CrazyInLove),
        "4" | "hot_together" | "hot" => Some(RelationshipLevel::HotTogether),
        _ => None,
    }
}

/// Normalizes user input to lowercase ASCII with `-`, `/`, and spaces collapsed into `_`.
fn normalize_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_sep = true;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_sep = false;
        } else if !last_sep {
            out.push('_');
            last_sep = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_slug_round_trip() {
        for preset in PresetId::ALL {
            assert_eq!(PresetId::parse(preset.slug()), Some(preset));
            assert_eq!(PresetId::parse(preset.label()), Some(preset));
        }
        assert_eq!(PresetId::parse("clean"), Some(PresetId::CleanCitizen));
        assert_eq!(PresetId::parse("hustler"), Some(PresetId::StreetHustler));
        assert_eq!(PresetId::parse("outlaw"), Some(PresetId::WantedOutlaw));
        assert_eq!(PresetId::parse("boss"), Some(PresetId::Mastermind));
        assert_eq!(PresetId::parse("psycho"), Some(PresetId::UnhingedPsycho));
        assert_eq!(PresetId::parse("unknown_preset"), None);
    }

    #[test]
    fn quick_presets_detect_themselves() {
        for preset in PresetId::QUICK {
            let values = preset.values().sanitize();
            assert_eq!(values.detect_preset(), preset);
        }
    }

    #[test]
    fn criminal_status_parsing() {
        for status in CriminalStatus::ALL {
            assert_eq!(parse_criminal_status(criminal_status_slug(status)), Some(status));
            assert_eq!(parse_criminal_status(&format!("{}", status.level())), Some(status));
        }
        assert_eq!(parse_criminal_status("PRO"), Some(CriminalStatus::Professional));
        assert_eq!(parse_criminal_status("0"), None);
        assert_eq!(parse_criminal_status("5"), None);
    }

    #[test]
    fn relationship_level_parsing() {
        for level in RelationshipLevel::ALL {
            assert_eq!(parse_relationship_level(relationship_level_slug(level)), Some(level));
            assert_eq!(parse_relationship_level(&format!("{}", level.level())), Some(level));
        }
        assert_eq!(parse_relationship_level("Hot Together"), Some(RelationshipLevel::HotTogether));
        assert_eq!(parse_relationship_level("running-on-empty"), Some(RelationshipLevel::RunningOnEmpty));
        assert_eq!(parse_relationship_level("nope"), None);
    }

    #[test]
    fn sanitize_clamps_wanted_levels() {
        let v = ProfileValues {
            criminal_status: CriminalStatus::Violent,
            relationship_level: RelationshipLevel::NotSoHot,
            wanted_level: 9,
            max_wanted_level: 2,
            ignored_by_police: false,
        }
        .sanitize();
        assert_eq!(v.wanted_level, MAX_WANTED);
        assert_eq!(v.max_wanted_level, MAX_WANTED);
    }

    #[test]
    fn custom_detection_and_cycle() {
        let mut cfg = ProfileConfig::from_preset(PresetId::CleanCitizen);
        assert!(!cfg.auto_apply, "auto_apply must default to false");
        assert!(cfg.values.is_never_wanted());

        cfg.values.wanted_level = 3;
        cfg.sync_preset_tag();
        assert_eq!(cfg.preset, PresetId::Custom);
        assert_eq!(cfg.values.max_wanted_level, 3);

        assert_eq!(PresetId::CleanCitizen.next_quick(), PresetId::StreetHustler);
        assert_eq!(PresetId::UnhingedPsycho.next_quick(), PresetId::CleanCitizen);
        assert_eq!(PresetId::Custom.next_quick(), PresetId::CleanCitizen);
    }
}
