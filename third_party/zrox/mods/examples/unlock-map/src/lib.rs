//! Unlock Map (Leonida Atlas): reveal and explore the entire State of Leonida with toggleable
//! region outlines, color-coded landmark blips, searchable GPS waypoints, fast travel, and custom
//! persistent pins.
//!
//! | Action / Menu   | Default  | What it does                                                     |
//! |-----------------|----------|------------------------------------------------------------------|
//! | `menu`          | F12      | Opens the interactive Leonida Atlas menu.                        |
//! | `toggle_reveal` | Shift+M  | Reveals or hides all enabled Leonida landmark & region blips.    |
//!
//! Note on native pause-map fog-of-war: `crates/zrox` does not yet expose a typed fog-of-war
//! reveal API (`Game::set_map_fog_revealed`, tracked in feature request `fr_mwzo0twb_pj01`).
//! Until that native is wired in, Unlock Map reveals all Leonida regions and landmarks via named
//! map blips, region outlines, region-entry zones, GPS routing, and safe-drop fast travel.

#![cfg_attr(not(test), no_std)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use zrox::menu::{Event, Menu, MenuHandler, Page, Row};
use zrox::{Args, Blip, BlipType, Chord, Error, Game, GameEvent, Key, Mod, Result, Vec3, Zone};

const PIN_PREFIX: &str = "pin.";
const MAX_CUSTOM_PINS: usize = 32;

// Menu page IDs.
const PAGE_MAIN: u32 = 1;
const PAGE_ALL_LANDMARKS: u32 = 2;
const PAGE_REGIONS: u32 = 3;
const PAGE_REGION_DETAIL: u32 = 4;
const PAGE_LANDMARK_DETAIL: u32 = 5;

/// The six canonical regions of the State of Leonida.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum Region {
    ViceCity = 0,
    LeonidaKeys = 1,
    Grassrivers = 2,
    PortGellhorn = 3,
    Ambrosia = 4,
    MountKalaga = 5,
}

impl Region {
    pub const ALL: [Region; 6] = [
        Region::ViceCity,
        Region::LeonidaKeys,
        Region::Grassrivers,
        Region::PortGellhorn,
        Region::Ambrosia,
        Region::MountKalaga,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Region::ViceCity => "vice_city",
            Region::LeonidaKeys => "leonida_keys",
            Region::Grassrivers => "grassrivers",
            Region::PortGellhorn => "port_gellhorn",
            Region::Ambrosia => "ambrosia",
            Region::MountKalaga => "mount_kalaga",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Region::ViceCity => "Vice City",
            Region::LeonidaKeys => "Leonida Keys",
            Region::Grassrivers => "Grassrivers",
            Region::PortGellhorn => "Port Gellhorn",
            Region::Ambrosia => "Ambrosia",
            Region::MountKalaga => "Mount Kalaga",
        }
    }

    pub const fn tagline(self) -> &'static str {
        match self {
            Region::ViceCity => "Neon beachfronts, downtown skyline & VCIA",
            Region::LeonidaKeys => "Tropical archipelago, reefs & causeways",
            Region::Grassrivers => "Untamed wetlands, mangroves & airboat trails",
            Region::PortGellhorn => "Forgotten coast, pawn strips & penitentiary",
            Region::Ambrosia => "Industrial heartland & sugar refineries",
            Region::MountKalaga => "Northern wilderness, overlooks & river trails",
        }
    }

    /// Center point and approximate radius (metres) used for region outline blips & entry zones.
    pub const fn bounds(self) -> (Vec3, f32) {
        match self {
            Region::ViceCity => (Vec3::new(420.0, -1450.0, 15.0), 1350.0),
            Region::LeonidaKeys => (Vec3::new(-1750.0, -3550.0, 8.0), 1150.0),
            Region::Grassrivers => (Vec3::new(-2280.0, -520.0, 8.0), 1200.0),
            Region::PortGellhorn => (Vec3::new(-2720.0, 1880.0, 16.0), 1150.0),
            Region::Ambrosia => (Vec3::new(-320.0, 1880.0, 20.0), 1100.0),
            Region::MountKalaga => (Vec3::new(380.0, 3520.0, 120.0), 1250.0),
        }
    }

    /// Blip colour style layered over landmarks in this region.
    pub const fn blip_style(self) -> BlipType {
        match self {
            Region::ViceCity => BlipType::PINK,
            Region::LeonidaKeys => BlipType::BLUE,
            Region::Grassrivers => BlipType::GREEN,
            Region::PortGellhorn => BlipType::YELLOW,
            Region::Ambrosia => BlipType::RED,
            Region::MountKalaga => BlipType::FRIENDLY,
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        match s.trim() {
            "vice_city" | "vice-city" | "vicecity" => Some(Region::ViceCity),
            "leonida_keys" | "leonida-keys" | "keys" => Some(Region::LeonidaKeys),
            "grassrivers" => Some(Region::Grassrivers),
            "port_gellhorn" | "port-gellhorn" | "gellhorn" => Some(Region::PortGellhorn),
            "ambrosia" => Some(Region::Ambrosia),
            "mount_kalaga" | "mount-kalaga" | "kalaga" => Some(Region::MountKalaga),
            _ => None,
        }
    }
}

/// A built-in Leonida landmark.
#[derive(Clone, Copy, Debug)]
pub struct Landmark {
    pub name: &'static str,
    pub region: Region,
    pub pos: Vec3,
    pub summary: &'static str,
}

/// Built-in State of Leonida landmarks across all 6 regions.
pub const LANDMARKS: &[Landmark] = &[
    // Vice City
    Landmark {
        name: "Vice Beach & Ocean View",
        region: Region::ViceCity,
        pos: Vec3::new(1450.0, -1650.0, 12.0),
        summary: "Iconic neon hotel strip along the eastern shoreline",
    },
    Landmark {
        name: "Vice City Downtown",
        region: Region::ViceCity,
        pos: Vec3::new(350.0, -850.0, 18.0),
        summary: "Financial towers, elevated plazas and metro core",
    },
    Landmark {
        name: "Vice City Intl Airport (VCIA)",
        region: Region::ViceCity,
        pos: Vec3::new(-980.0, -2420.0, 14.0),
        summary: "Main runways, hangars and terminal loop",
    },
    Landmark {
        name: "Starfish Island",
        region: Region::ViceCity,
        pos: Vec3::new(820.0, -1120.0, 10.0),
        summary: "Gated bayfront estates linking Vice Beach to the mainland",
    },
    Landmark {
        name: "Vice Harbor & Little Cuba",
        region: Region::ViceCity,
        pos: Vec3::new(-180.0, -1720.0, 10.0),
        summary: "Container docks, marinas and bustling street markets",
    },
    // Leonida Keys
    Landmark {
        name: "Key Lento Strip",
        region: Region::LeonidaKeys,
        pos: Vec3::new(-1650.0, -3450.0, 8.0),
        summary: "Laid-back island bars, dive shops and palm-lined highway",
    },
    Landmark {
        name: "Gator Keys Marina",
        region: Region::LeonidaKeys,
        pos: Vec3::new(-2580.0, -4050.0, 6.0),
        summary: "Southernmost docks and shallow-water reefs",
    },
    Landmark {
        name: "Seven-Mile Causeway",
        region: Region::LeonidaKeys,
        pos: Vec3::new(-920.0, -3120.0, 14.0),
        summary: "Ocean-spanning bridge connecting the mainland to the Keys",
    },
    // Grassrivers
    Landmark {
        name: "Grassrivers Airboat Outpost",
        region: Region::Grassrivers,
        pos: Vec3::new(-2250.0, -680.0, 6.0),
        summary: "Marshland docks and swamp tour launch",
    },
    Landmark {
        name: "Cypress Bayou Watchtower",
        region: Region::Grassrivers,
        pos: Vec3::new(-2950.0, 320.0, 8.0),
        summary: "Remote ranger tower overlooking the western wetlands",
    },
    Landmark {
        name: "Tamiami Canal Crossing",
        region: Region::Grassrivers,
        pos: Vec3::new(-1680.0, -1150.0, 7.0),
        summary: "Swamp highway bridge bordering Vice City's western edge",
    },
    // Port Gellhorn
    Landmark {
        name: "Port Gellhorn Strip",
        region: Region::PortGellhorn,
        pos: Vec3::new(-3150.0, 1480.0, 14.0),
        summary: "Coastline highway of motels, diners and pawn shops",
    },
    Landmark {
        name: "Gellhorn Pawn & Motel Row",
        region: Region::PortGellhorn,
        pos: Vec3::new(-2780.0, 1820.0, 16.0),
        summary: "Back-alley strip malls and late-night hangouts",
    },
    Landmark {
        name: "Leonida State Penitentiary",
        region: Region::PortGellhorn,
        pos: Vec3::new(-2150.0, 2450.0, 22.0),
        summary: "Maximum-security correctional facility north of Gellhorn",
    },
    // Ambrosia
    Landmark {
        name: "Allied Crystal Sugar Refinery",
        region: Region::Ambrosia,
        pos: Vec3::new(-450.0, 1980.0, 24.0),
        summary: "Massive industrial plant anchoring Ambrosia's skyline",
    },
    Landmark {
        name: "Ambrosia Freight Yard",
        region: Region::Ambrosia,
        pos: Vec3::new(180.0, 2250.0, 20.0),
        summary: "Rail sidings, warehouses and biker club territory",
    },
    Landmark {
        name: "Lake Leonida Causeway",
        region: Region::Ambrosia,
        pos: Vec3::new(-780.0, 1340.0, 15.0),
        summary: "Inland shoreline road skirting the central basin",
    },
    // Mount Kalaga
    Landmark {
        name: "Mount Kalaga Overlook",
        region: Region::MountKalaga,
        pos: Vec3::new(420.0, 3850.0, 185.0),
        summary: "High-altitude vista across northern Leonida",
    },
    Landmark {
        name: "Kalaga River Trailhead",
        region: Region::MountKalaga,
        pos: Vec3::new(-320.0, 3420.0, 65.0),
        summary: "Whitewater canyon, kayaks and backcountry dirt tracks",
    },
    Landmark {
        name: "Pinecrest Ranger Station",
        region: Region::MountKalaga,
        pos: Vec3::new(1120.0, 3280.0, 48.0),
        summary: "National park outpost and northern hunting lodges",
    },
];

/// A unified entry in the Atlas (either a built-in landmark or a user-saved custom pin).
#[derive(Clone, Debug, PartialEq)]
enum AtlasEntry {
    Builtin(usize),
    Custom { name: String, pos: Vec3 },
}

impl AtlasEntry {
    fn name(&self) -> &str {
        match self {
            AtlasEntry::Builtin(i) => LANDMARKS[*i].name,
            AtlasEntry::Custom { name, .. } => name.as_str(),
        }
    }

    fn region_label(&self) -> &'static str {
        match self {
            AtlasEntry::Builtin(i) => LANDMARKS[*i].region.name(),
            AtlasEntry::Custom { .. } => "Custom Pin",
        }
    }

    fn pos(&self) -> Vec3 {
        match self {
            AtlasEntry::Builtin(i) => LANDMARKS[*i].pos,
            AtlasEntry::Custom { pos, .. } => *pos,
        }
    }

    fn summary(&self) -> &'static str {
        match self {
            AtlasEntry::Builtin(i) => LANDMARKS[*i].summary,
            AtlasEntry::Custom { .. } => "Player-pinned Leonida location",
        }
    }
}

/// Parses `[mod] enabled_regions` (comma-separated slugs, or `"all"` / `"none"`).
pub fn parse_enabled_regions(raw: Option<&str>) -> [bool; 6] {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return [true; 6];
    };
    if text.eq_ignore_ascii_case("all") {
        return [true; 6];
    }
    if text.eq_ignore_ascii_case("none") {
        return [false; 6];
    }
    let mut flags = [false; 6];
    let mut matched = false;
    for part in text.split(',') {
        if let Some(r) = Region::from_slug(part) {
            flags[r.index()] = true;
            matched = true;
        }
    }
    if matched { flags } else { [true; 6] }
}

/// Serializes enabled region flags back into a TOML-friendly string.
pub fn format_enabled_regions(flags: &[bool; 6]) -> String {
    if flags.iter().all(|&b| b) {
        return "all".to_string();
    }
    if flags.iter().all(|&b| !b) {
        return "none".to_string();
    }
    let parts: Vec<&'static str> = Region::ALL
        .iter()
        .filter(|r| flags[r.index()])
        .map(|r| r.slug())
        .collect();
    parts.join(",")
}

/// Case-insensitive substring match without pulling in std.
pub fn matches_query(haystack: &str, query: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    haystack.to_ascii_lowercase().contains(&q.to_ascii_lowercase())
}

/// Formats a distance in metres cleanly (`420 m` or `2.4 km`).
pub fn format_distance(metres: f32) -> String {
    if !metres.is_finite() || metres < 0.0 {
        return String::new();
    }
    if metres >= 1000.0 {
        format!("{:.1} km", metres / 1000.0)
    } else {
        format!("{:.0} m", metres)
    }
}

/// Returns the nearest Leonida region to `pos` (horizontal distance in metres).
pub fn nearest_region(pos: Vec3) -> (Region, f32) {
    let flat_pos = Vec3::new(pos.x, pos.y, 0.0);
    let mut best = (Region::ViceCity, f32::MAX);
    for r in Region::ALL {
        let (center, _) = r.bounds();
        let d = flat_pos.distance(Vec3::new(center.x, center.y, 0.0));
        if d < best.1 {
            best = (r, d);
        }
    }
    best
}

/// Shared runtime state for the Unlock Map mod.
struct AtlasState {
    revealed: bool,
    auto_reveal: bool,
    show_region_rings: bool,
    region_banners: bool,
    enabled_regions: [bool; 6],
    /// Active landmark blips: `(name, blip)`.
    landmark_blips: Vec<(String, Blip)>,
    /// Active region outline blips.
    region_blips: Vec<Blip>,
    /// Currently flashing landmark name, if any.
    focused_name: Option<String>,
}

impl AtlasState {
    fn new(auto_reveal: bool, show_region_rings: bool, region_banners: bool, enabled_regions: [bool; 6]) -> Self {
        Self {
            revealed: false,
            auto_reveal,
            show_region_rings,
            region_banners,
            enabled_regions,
            landmark_blips: Vec::new(),
            region_blips: Vec::new(),
            focused_name: None,
        }
    }

    fn enabled_region_count(&self) -> usize {
        self.enabled_regions.iter().filter(|&&b| b).count()
    }

    /// Removes every blip created by this mod.
    fn clear_blips(&mut self, g: &Game<'_>) -> usize {
        let mut removed = 0usize;
        for (_, b) in self.landmark_blips.drain(..) {
            if g.remove_blip(b).is_ok() {
                removed += 1;
            }
        }
        for b in self.region_blips.drain(..) {
            if g.remove_blip(b).is_ok() {
                removed += 1;
            }
        }
        self.focused_name = None;
        self.revealed = false;
        removed
    }

    /// Rebuilds all blips according to `enabled_regions`, `show_region_rings`, and saved pins.
    fn apply_blips(&mut self, g: &Game<'_>) -> Result<(usize, usize)> {
        self.clear_blips(g);
        let mut placed_landmarks = 0usize;
        let mut placed_rings = 0usize;

        for lm in LANDMARKS {
            if !self.enabled_regions[lm.region.index()] {
                continue;
            }
            if let Ok(blip) = g.add_blip(BlipType::LOCATION, lm.pos) {
                let _ = g.set_blip_style(blip, lm.region.blip_style(), true);
                let _ = g.set_blip_name(blip, lm.name);
                self.landmark_blips.push((lm.name.to_string(), blip));
                placed_landmarks += 1;
            }
        }

        for (name, pos) in custom_pins(g) {
            if let Ok(blip) = g.add_blip(BlipType::OBJECTIVE, pos) {
                let _ = g.set_blip_style(blip, BlipType::YELLOW, true);
                let _ = g.set_blip_name(blip, &name);
                self.landmark_blips.push((name, blip));
                placed_landmarks += 1;
            }
        }

        if self.show_region_rings {
            for r in Region::ALL {
                if !self.enabled_regions[r.index()] {
                    continue;
                }
                let (center, radius) = r.bounds();
                if let Ok(ring) = g.add_radius_blip(BlipType::RADIUS_OUTLINE, center, radius) {
                    let _ = g.set_blip_style(ring, r.blip_style(), true);
                    let _ = g.set_blip_name(ring, r.name());
                    self.region_blips.push(ring);
                    placed_rings += 1;
                }
            }
        }

        self.revealed = true;
        Ok((placed_landmarks, placed_rings))
    }

    fn toggle_focus(&mut self, g: &Game<'_>, name: &str) -> Result<bool> {
        if !self.revealed {
            self.apply_blips(g)?;
        }
        let mut turned_on = false;
        // Turn off previous flash if different.
        if let Some(prev) = self.focused_name.take() {
            if let Some((_, b)) = self.landmark_blips.iter().find(|(n, _)| n == &prev) {
                let _ = g.set_blip_style(*b, BlipType::FLASH, false);
            }
            if prev == name {
                return Ok(false);
            }
        }
        if let Some((_, b)) = self.landmark_blips.iter().find(|(n, _)| n == name) {
            g.set_blip_style(*b, BlipType::FLASH, true)?;
            self.focused_name = Some(name.to_string());
            turned_on = true;
        }
        Ok(turned_on)
    }

    fn persist_settings(&self, g: &Game<'_>) {
        let s = g.settings();
        let b = |v: bool| if v { "true" } else { "false" };
        let _ = s.set("auto_reveal", b(self.auto_reveal));
        let _ = s.set("show_region_rings", b(self.show_region_rings));
        let _ = s.set("region_banners", b(self.region_banners));
        let _ = s.set("enabled_regions", &format_enabled_regions(&self.enabled_regions));
        let _ = s.save();
    }
}

/// Reads user-saved custom pins from `Game::store()`.
fn custom_pins(g: &Game<'_>) -> Vec<(String, Vec3)> {
    g.store()
        .with_prefix(PIN_PREFIX)
        .into_iter()
        .filter_map(|(name, v)| Some((name, zrox::storage::parse_vec3(&v)?)))
        .collect()
}

/// Builds the full list of built-in landmarks plus custom pins.
fn all_entries(g: &Game<'_>) -> Vec<AtlasEntry> {
    let mut out: Vec<AtlasEntry> = (0..LANDMARKS.len()).map(AtlasEntry::Builtin).collect();
    for (name, pos) in custom_pins(g) {
        out.push(AtlasEntry::Custom { name, pos });
    }
    out
}

fn find_entry(g: &Game<'_>, query: &str) -> Option<AtlasEntry> {
    all_entries(g)
        .into_iter()
        .find(|e| matches_query(e.name(), query) || matches_query(e.region_label(), query))
}

fn save_pin_here(g: &Game<'_>, name: Option<&str>) -> Result<(String, Vec3)> {
    let pos = g.player()?.position()?;
    let existing = custom_pins(g);
    if existing.len() >= MAX_CUSTOM_PINS {
        return Err(Error::Refused("custom pin limit reached (max 32)"));
    }
    let name = match name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => n.to_string(),
        None => (1..)
            .map(|i| format!("Pin {i}"))
            .find(|n| !existing.iter().any(|(e, _)| e == n))
            .unwrap_or_else(|| "Pin".to_string()),
    };
    g.store().set_vec3(&format!("{PIN_PREFIX}{name}"), pos)?;
    Ok((name, pos))
}

fn set_gps_to(g: &Game<'_>, name: &str, pos: Vec3) -> Result<()> {
    g.set_waypoint(pos)?;
    let dist = g
        .player()
        .and_then(|p| p.position())
        .map(|here| format!(" ({})", format_distance(here.distance(pos))))
        .unwrap_or_default();
    let _ = g.help_text(&format!("GPS waypoint set: {name}{dist}"), 4500);
    Ok(())
}

fn fast_travel_safe(g: &Game<'_>, name: &str, pos: Vec3) -> Result<()> {
    g.set_waypoint(pos)?;
    match g.player()?.teleport_to_waypoint() {
        Ok(()) => {
            let _ = g.subtitle(&format!("Traveling to {name}..."), 3500);
            Ok(())
        }
        Err(Error::Refused(_)) => {
            let _ = g.help_text(&format!("GPS set to {name}. Exit your vehicle for safe-drop fast travel, or use Direct Teleport."), 5500);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

#[cfg(not(test))]
zrox::register!(register);

#[allow(dead_code)]
fn register(m: &mut Mod) {
    m.author("Z-ROX")
        .description("Reveal and explore the State of Leonida map with landmark blips, region outlines, GPS waypoints, and fast travel.");

    let auto_reveal = m.setting_bool("auto_reveal").unwrap_or(false);
    let show_region_rings = m.setting_bool("show_region_rings").unwrap_or(false);
    let region_banners = m.setting_bool("region_banners").unwrap_or(true);
    let enabled_regions = parse_enabled_regions(m.setting("enabled_regions"));

    let state = Rc::new(RefCell::new(AtlasState::new(
        auto_reveal,
        show_region_rings,
        region_banners,
        enabled_regions,
    )));

    // Register region zones so entering a major Leonida region can display a discovery banner.
    for r in Region::ALL {
        let (center, radius) = r.bounds();
        m.zone(r.slug(), Zone::circle(center.x, center.y, radius));
    }

    // In-game Leonida Atlas menu on F12 (rebindable via [keys] menu = "...").
    m.menu(Key::F12, AtlasMenu::new(state.clone()));

    // Quick-toggle reveal hotkey on Shift+M (rebindable via [keys] toggle_reveal = "...").
    {
        let st = state.clone();
        m.action("toggle_reveal", Chord::new(Key::M).shift(), move |g| {
            let mut s = st.borrow_mut();
            if s.revealed {
                let n = s.clear_blips(g);
                zrox::log!("unlock-map: hid {n} blips");
                let _ = g.notify(&format!("Leonida Atlas hidden ({n} blips removed)"));
            } else {
                let (lm, rings) = s.apply_blips(g)?;
                zrox::log!("unlock-map: revealed {lm} landmarks and {rings} region outlines");
                let _ = g.big_message(
                    "Leonida Map Unlocked",
                    &format!("{lm} landmarks visible across {} regions", s.enabled_region_count()),
                    3.5,
                );
            }
            Ok(())
        });
    }

    // Apply auto-reveal if configured in TOML / launcher UI.
    {
        let st = state.clone();
        m.on_start(move |g| {
            let mut s = st.borrow_mut();
            if s.auto_reveal {
                let (lm, rings) = s.apply_blips(g)?;
                zrox::log!("unlock-map: auto-revealed {lm} landmarks and {rings} region outlines");
                let _ = g.notify(&format!("Leonida Atlas: {lm} landmarks revealed (F12 menu)"));
            } else {
                zrox::log!("unlock-map: ready (press F12 for Leonida Atlas or Shift+M to reveal map blips)");
            }
            Ok(())
        });
    }

    // Show a subtle region banner when crossing into a Leonida region.
    {
        let st = state.clone();
        m.on_game_event(move |g, event| {
            if let GameEvent::ZoneEntered { zone } = event {
                if st.borrow().region_banners {
                    if let Some(region) = Region::from_slug(zone) {
                        let _ = g.subtitle(&format!("{} — {}", region.name(), region.tagline()), 4000);
                    }
                }
            }
            Ok(())
        });
    }

    // Console commands (usable via Z-ROX debug console mod).
    {
        let st = state.clone();
        m.command("map_reveal", "reveal all enabled Leonida landmark & region blips", move |g, _| {
            let (lm, rings) = st.borrow_mut().apply_blips(g)?;
            Ok(Args::new().with(format!("revealed {lm} landmarks, {rings} region outlines")))
        });
    }
    {
        let st = state.clone();
        m.command("map_hide", "remove all Unlock Map blips", move |g, _| {
            let n = st.borrow_mut().clear_blips(g);
            Ok(Args::new().with(format!("removed {n} blips")))
        });
    }
    m.command("map_goto", "<landmark>: set GPS waypoint to a Leonida landmark", |g, a| {
        let q = a.str(0).ok_or(Error::InvalidArgument("usage: map_goto <name>"))?;
        let entry = find_entry(g, q).ok_or(Error::NotFound)?;
        set_gps_to(g, entry.name(), entry.pos())?;
        Ok(Args::new().with(format!("waypoint set to {}", entry.name())))
    });
    m.command("map_tp", "<landmark>: fast travel to a Leonida landmark", |g, a| {
        let q = a.str(0).ok_or(Error::InvalidArgument("usage: map_tp <name>"))?;
        let entry = find_entry(g, q).ok_or(Error::NotFound)?;
        fast_travel_safe(g, entry.name(), entry.pos())?;
        Ok(Args::new().with(format!("traveling to {}", entry.name())))
    });
    {
        let st = state.clone();
        m.command("map_pin", "[name]: pin current position to the Leonida Atlas", move |g, a| {
            let (name, pos) = save_pin_here(g, a.str(0))?;
            if st.borrow().revealed {
                let _ = st.borrow_mut().apply_blips(g);
            }
            Ok(Args::new().with(format!("pinned {name} at ({:.0}, {:.0}, {:.0})", pos.x, pos.y, pos.z)))
        });
    }
    {
        let st = state.clone();
        m.command("map_status", "show Leonida Atlas status and nearest region", move |g, _| {
            let s = st.borrow();
            let here = g.player().and_then(|p| p.position()).ok();
            let near = here
                .map(|p| {
                    let (r, d) = nearest_region(p);
                    format!("nearest: {} ({})", r.name(), format_distance(d))
                })
                .unwrap_or_else(|| "position unavailable".to_string());
            let pool = g
                .blip_count()
                .map(|(used, cap)| format!("blips {used}/{cap}"))
                .unwrap_or_else(|| "blip pool n/a".to_string());
            Ok(Args::new().with(format!(
                "revealed={}, atlas_blips={}, {pool}, {near}",
                s.revealed,
                s.landmark_blips.len() + s.region_blips.len()
            )))
        });
    }
}

/// Interactive in-game menu for the Leonida Atlas.
struct AtlasMenu {
    state: Rc<RefCell<AtlasState>>,
    search_results: Vec<AtlasEntry>,
    active_region: Region,
    active_entry: Option<AtlasEntry>,
}

impl AtlasMenu {
    fn new(state: Rc<RefCell<AtlasState>>) -> Self {
        Self {
            state,
            search_results: Vec::new(),
            active_region: Region::ViceCity,
            active_entry: None,
        }
    }

    fn main_page(&self, g: &Game<'_>) -> Page {
        let s = self.state.borrow();
        let active_count = s.landmark_blips.len();
        let custom_count = custom_pins(g).len();
        let rows = vec![
            Row::toggle("Reveal All Landmarks", s.revealed)
                .detail(if s.revealed { format!("{active_count} active") } else { "OFF".to_string() })
                .description("Place color-coded blips for all enabled Leonida regions & custom pins (Shift+M)."),
            Row::toggle("Show Region Outlines", s.show_region_rings)
                .detail(if s.show_region_rings { "6 regions" } else { "OFF" })
                .description("Draw circular boundary outlines around Leonida's 6 major regions on the map."),
            Row::toggle("Region Entry Banners", s.region_banners)
                .description("Show a region banner when you travel into a new part of Leonida."),
            Row::toggle("Auto-Reveal on Start", s.auto_reveal)
                .description("Automatically reveal Leonida blips whenever you load into the world."),
            Row::submenu("Browse All Landmarks")
                .detail(format!("{}", LANDMARKS.len() + custom_count))
                .description("Search every Leonida landmark and custom pin, set GPS waypoints, or fast travel."),
            Row::submenu("Regions of Leonida")
                .detail(format!("{}/6 on", s.enabled_region_count()))
                .description("Toggle individual regions on the map or browse landmarks by region."),
            Row::action("Pin Current Location")
                .detail(format!("{custom_count}/{MAX_CUSTOM_PINS}"))
                .description("Save where you stand as a custom Leonida Atlas landmark & blip."),
            Row::action("Clear Map Waypoint")
                .description("Remove your active GPS route and waypoint."),
        ];
        Page::new(PAGE_MAIN, "Leonida Atlas", rows)
    }

    fn all_landmarks_page(&mut self, g: &Game<'_>, filter: &str) -> Page {
        let here = g.player().and_then(|p| p.position()).ok();
        let entries: Vec<AtlasEntry> = all_entries(g)
            .into_iter()
            .filter(|e| matches_query(e.name(), filter) || matches_query(e.region_label(), filter))
            .collect();
        let rows = entries
            .iter()
            .map(|e| {
                let detail = here.map_or_else(|| e.region_label().to_string(), |h| format_distance(h.distance(e.pos())));
                Row::submenu(e.name())
                    .detail(detail)
                    .description(format!("{} — {}", e.region_label(), e.summary()))
            })
            .collect();
        self.search_results = entries;
        Page::new(PAGE_ALL_LANDMARKS, "All Leonida Landmarks", rows).with_search()
    }

    fn regions_page(&self) -> Page {
        let s = self.state.borrow();
        let rows: Vec<Row> = Region::ALL
            .iter()
            .map(|r| {
                let count = LANDMARKS.iter().filter(|l| l.region == *r).count();
                let status = if s.enabled_regions[r.index()] { "ON" } else { "OFF" };
                Row::submenu(r.name())
                    .detail(format!("{status} · {count}"))
                    .description(r.tagline())
            })
            .collect();
        Page::new(PAGE_REGIONS, "Regions of Leonida", rows)
    }

    fn region_detail_page(&self, g: &Game<'_>, region: Region) -> Page {
        let s = self.state.borrow();
        let here = g.player().and_then(|p| p.position()).ok();
        let enabled = s.enabled_regions[region.index()];
        let mut rows = vec![
            Row::toggle("Show Region on Map", enabled)
                .description("Include this region's landmarks and outline when the Atlas is revealed."),
        ];
        for lm in LANDMARKS.iter().filter(|l| l.region == region) {
            let dist = here.map_or_else(String::new, |h| format_distance(h.distance(lm.pos)));
            rows.push(Row::submenu(lm.name).detail(dist).description(lm.summary));
        }
        Page::new(PAGE_REGION_DETAIL, region.name(), rows)
    }

    fn landmark_detail_page(&self, g: &Game<'_>, entry: &AtlasEntry) -> Page {
        let pos = entry.pos();
        let dist = g
            .player()
            .and_then(|p| p.position())
            .map(|h| format_distance(h.distance(pos)))
            .unwrap_or_default();
        let flashing = self.state.borrow().focused_name.as_deref() == Some(entry.name());
        let mut rows = vec![
            Row::action("Set GPS Waypoint")
                .detail(dist)
                .description("Mark this landmark on your map and draw a GPS route."),
            Row::action("Fast Travel (Safe Drop)")
                .description("Teleport on foot above the landmark and land safely once ground loads."),
            Row::action("Fast Travel (Direct)")
                .description(format!("Teleport directly to ({:.0}, {:.0}, {:.0}).", pos.x, pos.y, pos.z)),
            Row::toggle("Highlight Blip (Flash)", flashing)
                .description("Flash this landmark's blip on the pause map so it stands out."),
        ];
        if matches!(entry, AtlasEntry::Custom { .. }) {
            rows.push(Row::action("Delete Custom Pin").description("Remove this saved custom pin from your Atlas."));
        }
        Page::new(PAGE_LANDMARK_DETAIL, entry.name(), rows)
    }
}

impl MenuHandler for AtlasMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        Ok(self.main_page(g))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Toggled { page: PAGE_MAIN, row, on } => {
                let mut s = self.state.borrow_mut();
                match row {
                    0 => {
                        if on {
                            let (lm, rings) = s.apply_blips(g)?;
                            let _ = g.notify(&format!("Leonida Atlas revealed ({lm} landmarks, {rings} outlines)"));
                        } else {
                            let n = s.clear_blips(g);
                            let _ = g.notify(&format!("Leonida Atlas hidden ({n} blips removed)"));
                        }
                    }
                    1 => {
                        s.show_region_rings = on;
                        if s.revealed {
                            let _ = s.apply_blips(g);
                        }
                        s.persist_settings(g);
                    }
                    2 => {
                        s.region_banners = on;
                        s.persist_settings(g);
                    }
                    3 => {
                        s.auto_reveal = on;
                        s.persist_settings(g);
                    }
                    _ => {}
                }
            }
            Event::Selected { page: PAGE_MAIN, row } => match row {
                4 => {
                    let page = self.all_landmarks_page(g, "");
                    menu.push(page);
                }
                5 => {
                    menu.push(self.regions_page());
                }
                6 => {
                    menu.close();
                    let st = self.state.clone();
                    let suggested = format!("Pin {}", custom_pins(g).len() + 1);
                    return g.ask_text("Name this Leonida pin", &suggested, move |g, answer| {
                        let Some(raw) = answer.map(|a| a.trim().to_string()).filter(|a| !a.is_empty()) else {
                            return Ok(());
                        };
                        let (name, _) = save_pin_here(g, Some(&raw))?;
                        if st.borrow().revealed {
                            let _ = st.borrow_mut().apply_blips(g);
                        }
                        g.notify(&format!("Pinned '{name}' to Leonida Atlas"))
                    });
                }
                7 => {
                    g.clear_waypoint()?;
                    let _ = g.notify("Map waypoint cleared");
                }
                _ => {}
            },
            Event::Search { page: PAGE_ALL_LANDMARKS, text } => {
                let here = g.player().and_then(|p| p.position()).ok();
                let entries: Vec<AtlasEntry> = all_entries(g)
                    .into_iter()
                    .filter(|e| matches_query(e.name(), &text) || matches_query(e.region_label(), &text))
                    .collect();
                let rows = entries
                    .iter()
                    .map(|e| {
                        let detail = here.map_or_else(|| e.region_label().to_string(), |h| format_distance(h.distance(e.pos())));
                        Row::submenu(e.name())
                            .detail(detail)
                            .description(format!("{} — {}", e.region_label(), e.summary()))
                    })
                    .collect();
                self.search_results = entries;
                if let Some(p) = menu.page_mut() {
                    p.set_rows(rows);
                }
            }
            Event::Selected { page: PAGE_ALL_LANDMARKS, row } => {
                if let Some(entry) = self.search_results.get(row).cloned() {
                    let detail = self.landmark_detail_page(g, &entry);
                    self.active_entry = Some(entry);
                    menu.push(detail);
                }
            }
            Event::Selected { page: PAGE_REGIONS, row } => {
                if let Some(&region) = Region::ALL.get(row) {
                    self.active_region = region;
                    menu.push(self.region_detail_page(g, region));
                }
            }
            Event::Toggled { page: PAGE_REGION_DETAIL, row: 0, on } => {
                let mut s = self.state.borrow_mut();
                s.enabled_regions[self.active_region.index()] = on;
                if s.revealed {
                    let _ = s.apply_blips(g);
                }
                s.persist_settings(g);
            }
            Event::Selected { page: PAGE_REGION_DETAIL, row } if row > 0 => {
                let idx = LANDMARKS
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.region == self.active_region)
                    .nth(row - 1)
                    .map(|(i, _)| i);
                if let Some(i) = idx {
                    let entry = AtlasEntry::Builtin(i);
                    let detail = self.landmark_detail_page(g, &entry);
                    self.active_entry = Some(entry);
                    menu.push(detail);
                }
            }
            Event::Toggled { page: PAGE_LANDMARK_DETAIL, row: 3, .. } => {
                if let Some(entry) = self.active_entry.as_ref() {
                    let on = self.state.borrow_mut().toggle_focus(g, entry.name())?;
                    let _ = g.notify(if on { "Landmark blip flashing on map" } else { "Blip highlight off" });
                }
            }
            Event::Selected { page: PAGE_LANDMARK_DETAIL, row } => {
                let Some(entry) = self.active_entry.clone() else { return Ok(()) };
                match row {
                    0 => {
                        set_gps_to(g, entry.name(), entry.pos())?;
                        menu.close();
                    }
                    1 => {
                        fast_travel_safe(g, entry.name(), entry.pos())?;
                        menu.close();
                    }
                    2 => {
                        g.player()?.teleport(entry.pos())?;
                        let _ = g.subtitle(&format!("Arrived at {}", entry.name()), 3000);
                        menu.close();
                    }
                    4 => {
                        if let AtlasEntry::Custom { name, .. } = &entry {
                            g.store().remove(&format!("{PIN_PREFIX}{name}"));
                            if self.state.borrow().revealed {
                                let _ = self.state.borrow_mut().apply_blips(g);
                            }
                            let _ = g.notify(&format!("Removed pin '{name}'"));
                            menu.close();
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_six_regions_have_landmarks_and_valid_bounds() {
        for r in Region::ALL {
            let count = LANDMARKS.iter().filter(|l| l.region == r).count();
            assert!(count >= 3, "region {:?} should have at least 3 landmarks", r);
            let (center, radius) = r.bounds();
            assert!(center.x.is_finite() && center.y.is_finite() && center.z.is_finite());
            assert!(radius > 0.0);
            assert_eq!(Region::from_slug(r.slug()), Some(r));
        }
    }

    #[test]
    fn enabled_regions_parse_and_round_trip() {
        assert_eq!(parse_enabled_regions(None), [true; 6]);
        assert_eq!(parse_enabled_regions(Some("all")), [true; 6]);
        assert_eq!(parse_enabled_regions(Some("none")), [false; 6]);
        assert_eq!(format_enabled_regions(&[true; 6]), "all");
        assert_eq!(format_enabled_regions(&[false; 6]), "none");

        let subset = parse_enabled_regions(Some("vice_city, mount_kalaga"));
        assert!(subset[Region::ViceCity.index()]);
        assert!(subset[Region::MountKalaga.index()]);
        assert!(!subset[Region::Grassrivers.index()]);
        assert_eq!(format_enabled_regions(&subset), "vice_city,mount_kalaga");
    }

    #[test]
    fn query_matching_is_case_insensitive() {
        assert!(matches_query("Vice City Intl Airport (VCIA)", "vcia"));
        assert!(matches_query("Mount Kalaga Overlook", "KALAGA"));
        assert!(matches_query("Grassrivers", ""));
        assert!(!matches_query("Ambrosia", "gellhorn"));
    }

    #[test]
    fn distance_formatting_and_nearest_region() {
        assert_eq!(format_distance(420.4), "420 m");
        assert_eq!(format_distance(2450.0), "2.5 km");
        assert_eq!(format_distance(f32::NAN), "");

        let (region, dist) = nearest_region(Vec3::new(1450.0, -1650.0, 12.0));
        assert_eq!(region, Region::ViceCity);
        assert!(dist < 1500.0);

        let (north, _) = nearest_region(Vec3::new(420.0, 3850.0, 185.0));
        assert_eq!(north, Region::MountKalaga);
    }
}
