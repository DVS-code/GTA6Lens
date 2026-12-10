//! VITrainer's extra menus: Teleport, Peds & bodyguards, Weapon tools, and the extra
//! rows on the Player, Vehicle, World, Camera and Graphics pages. Features and game functions
//! ported from Menyoo DX12 (MIT, (c) 2026 joeplenty, https://github.com/joeplenty/menyoo-dx12);
//! catalog names from its `names.json`.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use zrox::extra::{Door, PlayAnim, Stance};
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{controls, Camera, CameraView, EntityKind, Error, Flow, Game, Model, Result, Rotation, ScriptHandle, Vec3, Weapon};

use crate::menyoo_data as md;
use crate::say;

// -------------------------------------------------------------------------------------------------
// Page ids (the trainer's own pages are below 100).

const P_TELEPORT: u32 = 100;
const P_PLACE_CATS: u32 = 101;
const P_PLACES: u32 = 102;
const P_BOOKMARKS: u32 = 103;
const P_BOOKMARK: u32 = 104;
const P_PEDS: u32 = 110;
const P_PED_CATS: u32 = 111;
const P_PED_LIST: u32 = 112;
const P_SQUAD_WEAPON: u32 = 114;
const P_WEAPON_TOOLS: u32 = 120;
const P_ABILITIES: u32 = 130;
const P_PED_FLAGS: u32 = 131;
const P_ANIMS: u32 = 132;
const P_ANIM_LIST: u32 = 133;
const P_CLOTHING: u32 = 134;
const P_CLOTHING_LIST: u32 = 135;
/// Character > Clothes, its list of one slot, and its row for the pieces seen on people.
pub const CLOTHING_PAGE: u32 = P_CLOTHING;
pub const CLOTHING_LIST_PAGE: u32 = P_CLOTHING_LIST;
pub const CLOTHING_SEEN_ROW: usize = 1 + md::SLOTS.len();
const P_TATTOOS: u32 = 136;
const P_TATTOO_LIST: u32 = 137;
const P_INVENTORY: u32 = 138;
const P_INV_LIST: u32 = 139;
const P_OUTFITS: u32 = 141;
const P_VEH_TOOLS: u32 = 150;
const P_DOORS: u32 = 151;
const P_LOOKS: u32 = 152;
const P_COLOURS: u32 = 153;
const P_AUTOPILOT: u32 = 155;
const P_STUNTS: u32 = 156;
const P_WORLD_MORE: u32 = 160;
const P_CHAOS: u32 = 168;
const P_FREECAM: u32 = 170;
const P_FILTERS: u32 = 181;
const P_PICK: u32 = 190;

// The trainer's pages this module adds rows to, with how many rows they have of their own.
const MAIN: u32 = 0;
const PLAYER: u32 = 2;
const VEHICLE: u32 = 3;
const WORLD: u32 = 5;
const CAMERA: u32 = 28;
const GRAPHICS: u32 = 31;
// Where this module's rows go on the trainer's pages (the trainer's own rows fill the rest, in
// lib.rs's order), and how many rows the trainer's own build has before they go in.
const PLAYER_OWN: usize = 17;
const PLAYER_AT: [usize; 3] = [9, 10, 11];
const VEHICLE_OWN: usize = 12;
const VEHICLE_AT: [usize; 6] = [6, 7, 8, 14, 15, 17];
const WORLD_OWN: usize = 7;
const WORLD_AT: [usize; 2] = [1, 5];
/// The order the Abilities and Vehicle tools rows show in, most used first: for each row on
/// screen, the row it is in the page's list (and in its handlers).
// (Abilities leaves out its rows 1-3, explosive / fire ammo and explosive melee: they are in
// Weapons > Weapon tools.)
const ABILITIES_ORDER: [usize; 12] = [0, 4, 5, 6, 9, 8, 7, 13, 12, 11, 10, 14];
// (Vehicle tools leaves out its row 0, delete: it is Vehicle > Delete current vehicle.)
const VEH_TOOLS_ORDER: [usize; 13] = [4, 3, 5, 8, 9, 11, 6, 7, 10, 1, 2, 12, 13];

/// `rows` in `order` (see [`ABILITIES_ORDER`]).
fn reorder(rows: Vec<Row>, order: &[usize]) -> Vec<Row> {
    order.iter().filter_map(|&i| rows.get(i).cloned()).collect()
}

/// The Weapons page's first row: Weapon tools.
const WEAPONS: u32 = 4;
const CAMERA_OWN: usize = 2;
const GRAPHICS_OWN: usize = 0;
/// The main page rows this module owns: Teleport, Peds & bodyguards, Weapon tools.
pub const MAIN_TELEPORT: usize = 3;
pub const MAIN_PEDS: usize = 5;

// -------------------------------------------------------------------------------------------------
// Switches.

const T_SUPER_JUMP: usize = 0;
const T_EXPLOSIVE_AMMO: usize = 1;
const T_FIRE_AMMO: usize = 2;
const T_EXPLOSIVE_MELEE: usize = 3;
const T_INVISIBLE: usize = 4;
const T_IGNORED: usize = 5;
const T_SEATBELT: usize = 6;
const T_NO_RELOAD: usize = 7;
const T_ONE_HIT: usize = 8;
const T_AUTO_CLEAN: usize = 9;
const T_VEH_INVISIBLE: usize = 10;
const T_VEH_FREEZE: usize = 11;
const T_AUTO_FLIP: usize = 12;
const T_AUTO_REPAIR: usize = 13;
const T_BULLETPROOF_TYRES: usize = 14;
const T_LOW_GRIP: usize = 15;
const T_INFINITE_FUEL: usize = 16;
const T_RAINBOW_PAINT: usize = 17;
const T_RAINBOW_NEON: usize = 18;
const T_HORN_BOOST: usize = 19;
const T_FLY: usize = 20;
const T_HEADLIGHTS: usize = 21;
const T_HIGH_BEAMS: usize = 22;
const T_SIREN: usize = 23;
const T_NEON: usize = 24;
const T_FUN_GUN: usize = 25;
const T_GRAVITY_GUN: usize = 26;
const T_AUTO_WAYPOINT: usize = 27;
const T_METEORS: usize = 28;
const T_FORCEFIELD: usize = 29;
const T_NIGHT_VISION: usize = 30;
const T_THERMAL: usize = 31;
const T_FREECAM: usize = 32;
const T_DOLLY_LOOP: usize = 33;
const T_GUARDS_INVINCIBLE: usize = 34;
const T_ANIM_UPPER: usize = 35;
const T_ANIM_HOLD: usize = 36;
const T_ANIM_NPC: usize = 37;
const T_FREECAM_SLOW: usize = 38;
const T_CLOTH_ALL: usize = 39;
const T_COUNT: usize = 40;

static ON: [AtomicBool; T_COUNT] = [const { AtomicBool::new(false) }; T_COUNT];

fn on(t: usize) -> bool {
    ON[t].load(Relaxed)
}

fn set_on(t: usize, v: bool) {
    ON[t].store(v, Relaxed);
}

fn yes(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

// -------------------------------------------------------------------------------------------------
// Settings with a list of choices (saved as `mx.<key>`).

struct Setting {
    key: &'static str,
    label: &'static str,
    description: &'static str,
    options: &'static [(&'static str, f32)],
    default: f32,
}

const S_CAM_SPEED: usize = 0;
const S_CAM_FOV: usize = 1;
const S_CAM_ROLL: usize = 2;
const S_DOLLY_SECONDS: usize = 3;
const S_CAM_VIEW: usize = 4;
const S_GRAVITY: usize = 5;
const S_GAME_SPEED: usize = 6;
const S_CLOCK_SPEED: usize = 7;
const S_HOUR: usize = 8;
const S_TRAFFIC: usize = 9;
const S_RAIN: usize = 10;
const S_WATER: usize = 11;
const S_WAVES: usize = 12;
const S_DETAIL: usize = 13;
const S_GRIP: usize = 14;
const S_WINDOW_TINT: usize = 15;
const S_DIRT: usize = 16;
const S_AUTOPILOT_SPEED: usize = 17;
const S_HEIGHT: usize = 18;
const S_GUN: usize = 19;
const S_EXPLOSION: usize = 20;
const S_HOLD_DISTANCE: usize = 21;
const S_LAUNCH_FORCE: usize = 22;
const S_DAMAGE_TAKEN: usize = 23;
const S_QUANTITY: usize = 24;
const S_ROLE: usize = 25;
const S_GENDER: usize = 26;
const S_SNOW: usize = 27;
const S_FILTER: usize = 28;
const S_FILTER_STRENGTH: usize = 29;
const S_EXPOSURE: usize = 30;
const S_SATURATION: usize = 31;
const S_CONTRAST: usize = 32;

/// Screen filters in the spirit of Menyoo DX12's (which are its own GPU shaders): here they are
/// timecycle modifiers, built from the game's own post-effect variables, loaded as game data.
const FILTERS: [(&str, &[(&str, f32)]); 14] = [
    ("None", &[]),
    ("Noir (black & white)", &[("postfx_desaturation", 0.0), ("postfx_local_exposure_dt_contrast", 1.5), ("postfx_vignette_intensity", 0.6)]),
    ("Cinematic", &[("postfx_desaturation", 0.85), ("postfx_local_exposure_dt_contrast", 1.3), ("postfx_vignette_intensity", 0.55)]),
    ("Golden hour", &[("postfx_vibrancy_amount", 0.6), ("postfx_exposure", 0.3), ("postfx_intensity_bloom", 1.5), ("postfx_vignette_intensity", 0.45), ("postfx_vignette_tint_r", 1.0), ("postfx_vignette_tint_g", 0.55), ("postfx_vignette_tint_b", 0.15)]),
    ("Vice 80s neon", &[("postfx_vibrancy_amount", 1.0), ("postfx_intensity_bloom", 2.0), ("chrom_aberration_coeff", 0.6), ("postfx_vignette_intensity", 0.55), ("postfx_vignette_tint_r", 1.0), ("postfx_vignette_tint_g", 0.1), ("postfx_vignette_tint_b", 0.8)]),
    ("Cyberpunk magenta", &[("postfx_vibrancy_amount", 0.8), ("postfx_exposure", -0.3), ("chrom_aberration_coeff", 1.0), ("postfx_vignette_intensity", 0.75), ("postfx_vignette_tint_r", 0.8), ("postfx_vignette_tint_g", 0.0), ("postfx_vignette_tint_b", 1.0)]),
    ("Vintage film", &[("postfx_desaturation", 0.55), ("postfx_noise", 0.6), ("postfx_vignette_intensity", 0.5), ("postfx_exposure", -0.2)]),
    ("Retro VHS", &[("postfx_noise", 1.2), ("postfx_noise_size", 2.0), ("chrom_aberration_coeff", 1.5), ("chrom_aberration_coeff2", 1.0), ("postfx_desaturation", 0.75)]),
    ("Vivid", &[("postfx_vibrancy_amount", 1.0), ("postfx_local_exposure_dt_contrast", 1.15)]),
    ("Dreamy", &[("postfx_intensity_bloom", 3.0), ("postfx_desaturation", 0.85), ("postfx_vignette_intensity", 0.4)]),
    ("Blackout (EMP)", &[("postfx_exposure", -1.6), ("postfx_desaturation", 0.7)]),
    ("Bright day", &[("postfx_exposure", 0.8), ("postfx_intensity_bloom", 1.5)]),
    ("Drunk", &[("lens_dist_coeff", 0.25), ("chrom_aberration_coeff", 2.0), ("postfx_motionblur_strength_scale", 3.0), ("postfx_intensity_bloom", 1.8)]),
    ("Clean view", &[("postfx_vignette_intensity", 0.0), ("postfx_dof_override_fnumber_blend", 1.0), ("postfx_dof_fnumber", 64.0), ("postfx_dof_max_plane_coc", 0.0), ("postfx_dof_max_plane_start_dist", 0.0), ("postfx_dof_max_plane_end_dist", 10000.0), ("postfx_ptfx_dof", 0.0), ("postfx_noise", 0.0), ("chrom_aberration_coeff", 0.0), ("chrom_aberration_coeff2", 0.0)]),
];

const FILTER_CHOICES: [(&str, f32); 14] = [
    ("None", 0.0), ("Noir (black & white)", 1.0), ("Cinematic", 2.0), ("Golden hour", 3.0), ("Vice 80s neon", 4.0), ("Cyberpunk magenta", 5.0),
    ("Vintage film", 6.0), ("Retro VHS", 7.0), ("Vivid", 8.0), ("Dreamy", 9.0), ("Blackout (EMP)", 10.0), ("Bright day", 11.0), ("Drunk", 12.0), ("Clean view", 13.0),
];

const GUNS: &[(&str, f32)] = &[
    ("Explosive impact", 0.0),
    ("Teleport", 1.0),
    ("Fire", 2.0),
    ("Delete", 3.0),
    ("Freeze", 4.0),
    ("Launch it", 5.0),
    ("Vehicle launcher", 6.0),
    ("Heal & revive", 7.0),
    ("Lightning strike", 8.0),
    ("Firework", 9.0),
    ("Water blast", 10.0),
    ("Airstrike", 11.0),
];

const SETTINGS: [Setting; 33] = [
    Setting { key: "cam_speed", label: "Free camera speed", description: "How fast the free camera flies (Sprint: 4x).", options: &[("Slow", 2.0), ("Normal", 6.0), ("Fast", 15.0), ("Very fast", 40.0)], default: 6.0 },
    Setting { key: "cam_fov", label: "Free camera field of view", description: "How wide the free camera sees, in degrees.", options: &[("20 (telephoto)", 20.0), ("35", 35.0), ("50", 50.0), ("60", 60.0), ("75", 75.0), ("90", 90.0), ("115 (ultra wide)", 115.0)], default: 50.0 },
    Setting { key: "cam_roll", label: "Free camera roll", description: "Tilts the free camera's horizon (a Dutch angle).", options: &[("-30\u{b0}", -30.0), ("-15\u{b0}", -15.0), ("Level", 0.0), ("15\u{b0}", 15.0), ("30\u{b0}", 30.0)], default: 0.0 },
    Setting { key: "dolly_s", label: "Dolly: seconds per keyframe", description: "How long the dolly takes from one keyframe to the next.", options: &[("1 s", 1.0), ("2 s", 2.0), ("4 s", 4.0), ("6 s", 6.0), ("10 s", 10.0), ("15 s", 15.0)], default: 4.0 },
    Setting { key: "cam_view", label: "Camera view", description: "Game's: the normal camera. First person: from your eyes, on foot or in a vehicle. Hood / Bumper: from the vehicle you drive. Only with Drift mode off (and not with the free camera).", options: &[("Game's", 0.0), ("First person", 1.0), ("Hood", 2.0), ("Bumper", 3.0)], default: 0.0 },
    Setting { key: "gravity", label: "World gravity", description: "Gravity for everything in the world.", options: &[("Zero-G", 0.0), ("Moon (0.25x)", 0.25), ("Low (0.5x)", 0.5), ("Earth (1x)", 1.0), ("Heavy (1.5x)", 1.5), ("Super heavy (2.5x)", 2.5)], default: 1.0 },
    Setting { key: "game_speed", label: "Game speed", description: "Slows the whole game down (bullet time).", options: &[("0.1x", 0.1), ("0.25x bullet time", 0.25), ("0.5x", 0.5), ("0.75x", 0.75), ("Normal", 1.0)], default: 1.0 },
    Setting { key: "clock_speed", label: "Day cycle speed", description: "How long a game minute lasts.", options: &[("Timelapse (0.15 s/min)", 150.0), ("Fast (1 s/min)", 1000.0), ("Normal", 0.0), ("Slow (15 s/min)", 15000.0), ("Real time (60 s/min)", 60000.0)], default: 0.0 },
    Setting { key: "hour", label: "Set the hour", description: "Sets the world clock to this hour.", options: &[("00:00", 0.0), ("02:00", 2.0), ("04:00", 4.0), ("06:00 dawn", 6.0), ("08:00", 8.0), ("10:00", 10.0), ("12:00 noon", 12.0), ("14:00", 14.0), ("16:00", 16.0), ("18:45 sunset", 18.75), ("20:00", 20.0), ("22:00", 22.0)], default: 12.0 },
    Setting { key: "traffic", label: "Traffic", description: "How much moving traffic there is (the game can only be lowered).", options: &[("None", 0.0), ("A little (15%)", 0.15), ("Half", 0.5), ("Game's", 1.0)], default: 1.0 },
    Setting { key: "rain", label: "Rain", description: "Rain over the weather's own.", options: &[("Game's", -1.0), ("None", 0.0), ("Light", 0.3), ("Heavy", 0.7), ("Downpour", 1.0)], default: -1.0 },
    Setting { key: "water", label: "Sea level", description: "Raises or drains all water. Back to normal with Normal or Unload.", options: &[("Drain (-50 m)", -50.0), ("Normal", 0.0), ("Ankle flood (+3 m)", 3.0), ("Street flood (+8 m)", 8.0), ("Rooftop flood (+25 m)", 25.0), ("Atlantis (+60 m)", 60.0)], default: 0.0 },
    Setting { key: "waves", label: "Waves", description: "How rough the ocean is.", options: &[("Game's", -1.0), ("Calm", 0.0), ("Light", 2.0), ("Choppy", 5.0), ("Storm", 8.0), ("Hurricane", 12.0)], default: -1.0 },
    Setting { key: "detail", label: "Detail distance", description: "How far out the world keeps full detail. Lower is smoother on a slow PC.", options: &[("0.25x performance", 0.25), ("0.5x", 0.5), ("Normal", 1.0), ("1.75x", 1.75), ("2.5x ultra", 2.5)], default: 1.0 },
    Setting { key: "grip", label: "Tyre grip", description: "Grip of the vehicle you're in.", options: &[("Ice (0.25x)", 0.25), ("Drift (0.6x)", 0.6), ("Normal", 1.0), ("Sport (1.5x)", 1.5), ("Race slicks (2.5x)", 2.5)], default: 1.0 },
    Setting { key: "window_tint", label: "Window tint", description: "How dark the windows are.", options: &[("None", 0.0), ("Light smoke", 0.3), ("Dark smoke", 0.55), ("Limo", 0.9), ("Pure black", 1.0)], default: 0.0 },
    Setting { key: "dirt", label: "Dirt", description: "How dirty the vehicle looks.", options: &[("Clean", 0.0), ("Dusty", 0.3), ("Dirty", 0.6), ("Filthy", 1.0)], default: 0.0 },
    Setting { key: "autopilot_speed", label: "Autopilot speed", description: "How fast the autopilot drives.", options: &[("Gentle (45 km/h)", 12.5), ("City (70 km/h)", 19.5), ("Highway (110 km/h)", 30.5), ("Fast (160 km/h)", 44.5), ("Flat out (300 km/h)", 83.0)], default: 19.5 },
    Setting { key: "height", label: "Height", description: "Your character's height.", options: &[("120 cm", 120.0), ("140 cm", 140.0), ("160 cm", 160.0), ("170 cm", 170.0), ("180 cm", 180.0), ("190 cm", 190.0), ("200 cm", 200.0), ("220 cm", 220.0), ("240 cm", 240.0)], default: 175.0 },
    Setting { key: "gun", label: "Fun gun", description: "What the fun gun does where you shoot.", options: GUNS, default: 0.0 },
    Setting { key: "explosion", label: "Explosion type", description: "The explosion the explosive and airstrike guns make.", options: &[("Grenade", 0.0), ("Sticky bomb", 1.0), ("Molotov", 2.0), ("Hi-octane", 4.0), ("Water hydrant", 10.0), ("Smoke", 13.0), ("Gas", 14.0), ("Firework", 21.0), ("Dynamite", 25.0), ("Lightning", 33.0), ("Tanker", 39.0)], default: 0.0 },
    Setting { key: "hold", label: "Gravity gun: hold distance", description: "How far ahead the gravity gun holds what it picked up.", options: &[("4 m", 4.0), ("8 m", 8.0), ("12 m", 12.0), ("18 m", 18.0), ("25 m", 25.0)], default: 8.0 },
    Setting { key: "launch", label: "Launch force", description: "How hard the gravity gun and vehicle launcher throw.", options: &[("25 m/s", 25.0), ("50 m/s", 50.0), ("80 m/s", 80.0), ("120 m/s", 120.0), ("150 m/s", 150.0)], default: 50.0 },
    Setting { key: "damage_taken", label: "Damage you take", description: "How much damage hits do to you.", options: &[("None", 0.0), ("Quarter", 0.25), ("Half", 0.5), ("Normal", 1.0), ("Double", 2.0)], default: 1.0 },
    Setting { key: "qty", label: "How many", description: "How many of an item each pick gives.", options: &[("1", 1.0), ("5", 5.0), ("10", 10.0), ("25", 25.0), ("50", 50.0)], default: 5.0 },
    Setting { key: "role", label: "Spawn as", description: "What a person you spawn does.", options: &[("Bodyguard (fights for you)", 0.0), ("Attacker (hunts you)", 1.0), ("Just a person", 2.0)], default: 0.0 },
    Setting { key: "gender", label: "Show", description: "Which clothes the catalog lists.", options: &[("Everything", 0.0), ("Men's and unisex", 1.0), ("Women's and unisex", 2.0)], default: 0.0 },
    Setting { key: "snow", label: "Snow", description: "Snow over the weather's own.", options: &[("Game's", -1.0), ("None", 0.0), ("Light", 0.3), ("Heavy", 0.8)], default: -1.0 },
    Setting { key: "filter", label: "Filter", description: "A look over the whole screen.", options: &FILTER_CHOICES, default: 0.0 },
    Setting { key: "filter_strength", label: "Filter strength", description: "How strongly the filter (and the adjustments) show.", options: &[("25%", 0.25), ("50%", 0.5), ("75%", 0.75), ("100%", 1.0)], default: 1.0 },
    Setting { key: "exposure", label: "Exposure", description: "Brighter or darker, in stops.", options: &[("-1.0 EV", -1.0), ("-0.5 EV", -0.5), ("Normal", 0.0), ("+0.5 EV", 0.5), ("+1.0 EV", 1.0), ("+1.5 EV", 1.5)], default: 0.0 },
    Setting { key: "saturation", label: "Saturation", description: "How colourful the picture is.", options: &[("Black & white", -1.0), ("Muted", -0.5), ("Normal", 0.0), ("Vivid", 0.6), ("Extra vivid", 1.0)], default: 0.0 },
    Setting { key: "contrast", label: "Contrast", description: "How punchy the picture is.", options: &[("Soft", 0.7), ("Normal", 1.0), ("Punchy", 1.3), ("Hard", 1.7)], default: 1.0 },
];

static VALUES: [AtomicU32; 33] = [const { AtomicU32::new(0) }; 33];

fn val(i: usize) -> f32 {
    f32::from_bits(VALUES[i].load(Relaxed))
}

fn set_val(i: usize, v: f32) {
    VALUES[i].store(v.to_bits(), Relaxed);
}

fn choice_name(i: usize) -> String {
    let v = val(i);
    SETTINGS[i].options.iter().find(|(_, o)| (o - v).abs() < 1e-4).map_or_else(|| format!("{v}"), |(n, _)| String::from(*n))
}

fn setting_row(i: usize) -> Row {
    Row::submenu(SETTINGS[i].label).detail(choice_name(i)).description(SETTINGS[i].description)
}

/// Loads the saved settings (once, at start).
pub fn load(g: &Game<'_>) {
    for (i, s) in SETTINGS.iter().enumerate() {
        let v = g.store().get(&format!("mx.{}", s.key)).and_then(|v| v.parse::<f32>().ok()).unwrap_or(s.default);
        set_val(i, v);
    }
    // Settings the game forgets: give them back, when changed from the game's own.
    let _ = apply_setting(g, S_GRAVITY);
    if val(S_WATER) != 0.0 {
        let _ = apply_setting(g, S_WATER);
    }
    if val(S_WAVES) >= 0.0 {
        let _ = apply_setting(g, S_WAVES);
    }
}

/// Puts back what this module changed in the world (at unload).
pub fn unload(g: &Game<'_>) {
    if FILTER_ON.load(Relaxed) {
        g.clear_timecycle_modifier();
    }
    g.set_world_gravity(1.0);
    g.set_water_offset(0.0);
    g.set_sea_state(None);
    g.set_night_vision(false);
    g.set_thermal_vision(false);
    if let Ok(me) = g.player() {
        if on(T_INVISIBLE) {
            let _ = me.reset_alpha();
        }
        let _ = me.entity().freeze(false);
        if let Ok(Some(v)) = me.vehicle() {
            let _ = v.entity().freeze(false);
        }
    }
    let cam = FREECAM_ID.load(Relaxed);
    if cam != u32::MAX {
        let _ = g.keep_cameras_on_screen(false);
        let _ = g.stop_rendering_cameras(0);
        Camera::from_id(cam as i32).destroy();
    }
}

/// Applies setting `i` now (after a pick).
fn apply_setting(g: &Game<'_>, i: usize) -> Result<()> {
    let v = val(i);
    match i {
        // The views are kept (they show once Drift mode is off); say why nothing changes yet.
        S_CAM_VIEW if v != 0.0 && crate::DRIFT_MODE.load(Relaxed) => {
            return Err(Error::Refused("camera views show once Drift mode is off (Camera > Drift mode)"));
        }
        S_GRAVITY => g.set_world_gravity(v),
        S_GAME_SPEED => g.set_slow_motion(if v >= 0.999 { None } else { Some(v.max(0.05)) })?,
        S_CLOCK_SPEED => {
            if v == 0.0 {
                g.reset_minute_length()
            } else {
                g.set_minute_length(v as u32)?
            }
        }
        S_HOUR => {
            let h = v as u32;
            let m = ((v - h as f32) * 60.0) as u32;
            g.set_clock(h, m)?;
        }
        S_TRAFFIC => g.set_traffic_density(if v >= 0.999 { None } else { Some(v) })?,
        S_RAIN => g.set_rain_level(if v < 0.0 { None } else { Some(v) })?,
        S_SNOW => g.set_snow_level(if v < 0.0 { None } else { Some(v) })?,
        S_WATER => g.set_water_offset(v),
        S_WAVES => g.set_sea_state(if v < 0.0 { None } else { Some(v as i32) }),
        S_GRIP => {
            with_vehicle(g, |v_| v_.set_grip(v).map(|_| ()))?;
        }
        S_WINDOW_TINT => {
            with_vehicle(g, |v_| v_.set_window_tint(v).map(|_| ()))?;
        }
        S_DIRT => with_vehicle(g, |v_| v_.set_dirt(v))?,
        S_HEIGHT => {
            if !g.player()?.set_height_cm(v as u32)? {
                return Err(Error::Refused("the game refused that height"));
            }
        }
        S_DAMAGE_TAKEN => {
            let me = g.player()?;
            for k in [zrox::DamageType::BULLET, zrox::DamageType::MELEE] {
                me.set_damage_multiplier(k, v)?;
            }
        }
        S_CAM_FOV => {
            let id = FREECAM_ID.load(Relaxed);
            if id != u32::MAX {
                let _ = Camera::from_id(id as i32).set_fov(v);
            }
        }
        _ => {}
    }
    Ok(())
}

fn with_vehicle<T>(g: &Game<'_>, f: impl FnOnce(&zrox::Vehicle<'_>) -> Result<T>) -> Result<T> {
    match g.player()?.vehicle()? {
        Some(v) => f(&v),
        None => Err(Error::Refused("get in a vehicle first")),
    }
}

// -------------------------------------------------------------------------------------------------
// State shared with the per-frame watch.

/// Whether a screen filter is shown (for unloading).
static FILTER_ON: AtomicBool = AtomicBool::new(false);

/// The free camera's id while it exists (`u32::MAX`: none).
static FREECAM_ID: AtomicU32 = AtomicU32::new(u32::MAX);

#[derive(Default)]
struct Shared {
    /// Keyframes of the dolly path.
    keyframes: Vec<CameraView>,
    /// The dolly is playing: the segment it is on and when that started.
    dolly: Option<(usize, u64)>,
    /// Teleport the player to the free camera on the next frame.
    to_camera: bool,
    bodyguards: Vec<ScriptHandle>,
    attackers: Vec<ScriptHandle>,
    squad: Option<zrox::TaskId>,
    /// A ped animation waiting for its clips to load: (ped, clips, deadline).
    anim: Option<(ScriptHandle, PlayAnim, u64)>,
    /// The screen filter loaded now, and its name; how many were made (each gets a new name).
    filter: Option<(zrox::DataFile, String)>,
    filter_gen: u32,
    /// The filter needs (re)building.
    filter_dirty: bool,
}

/// The extra menus' state.
pub struct Extras {
    shared: Rc<RefCell<Shared>>,
    started: bool,
    pick: usize,
    pick_parent: u32,
    place_cat: usize,
    places: Vec<usize>,
    bookmark: usize,
    ped_cat: usize,
    peds: Vec<usize>,
    squad_weapons: Vec<Weapon>,
    squad_weapon: Option<Weapon>,
    anim_cat: usize,
    anims: Vec<usize>,
    slot: usize,
    clothes: Vec<usize>,
    zone: usize,
    tattoos: Vec<usize>,
    inv_cat: usize,
    inv: Vec<usize>,
    outfits: Vec<usize>,
}

impl Default for Extras {
    fn default() -> Self {
        Extras {
            shared: Rc::new(RefCell::new(Shared::default())),
            started: false,
            pick: 0,
            pick_parent: 0,
            place_cat: 0,
            places: Vec::new(),
            bookmark: 0,
            ped_cat: 0,
            peds: Vec::new(),
            squad_weapons: Vec::new(),
            squad_weapon: None,
            anim_cat: 0,
            anims: Vec::new(),
            slot: 0,
            clothes: Vec::new(),
            zone: 0,
            tattoos: Vec::new(),
            inv_cat: 0,
            inv: Vec::new(),
            outfits: Vec::new(),
        }
    }
}

// -------------------------------------------------------------------------------------------------
// Rows added to the trainer's own pages.

/// The main page rows this module owns: Teleport (row [`MAIN_TELEPORT`]) and Peds & bodyguards
/// (row [`MAIN_PEDS`]).
pub fn main_rows() -> [Row; 2] {
    [
        Row::submenu("Teleport").description("The waypoint, 152 places across the map, your own saved spots, the nearest vehicle."),
        Row::submenu("Peds & bodyguards").description("Spawn any of 1,000+ people or animals as bodyguards or attackers, give orders, arm or disarm people."),
    ]
}

/// The Weapons page's first row.
pub fn weapon_tools_row() -> Row {
    Row::submenu("Weapon tools").description("Give all weapons, refill, explosive and fire ammo, one-hit kills, fun guns, the gravity gun.")
}

fn player_rows() -> Vec<Row> {
    vec![
        Row::submenu("Abilities").description("Super jump, invisibility, ignored by everyone, seatbelt, body armour, height, and more."),
        Row::submenu("Animations & stances").description("113 animations (dances, emotes, sitting, fitness) and stances (hands up, crouch, prone)."),
        Row::submenu("Inventory items").description("241 items: medical, food, drinks, tools, valuables and more."),
    ]
}

fn vehicle_rows() -> Vec<Row> {
    vec![
        Row::submenu("Vehicle tools").description("Auto-repair, auto-flip, tyres, fuel, steal the nearest car, fly mode, invisible, freeze."),
        Row::submenu("Lights, neon & paint").description("Headlights, high beams, siren, underglow neon, rainbow paint, window tint, wash."),
        Row::submenu("Doors").description("Open, shut or break off any door, the hood and the trunk."),
        Row::submenu("Autopilot").description("Let the car drive you to the waypoint, or just cruise."),
        Row::submenu("Stunts").description("Hop, reverse slam, sky launch, barrel kick, instant stop, horn boost."),
        Row::action("Delete current vehicle").description("Deletes the vehicle you're in (you're put down beside it)."),
    ]
}

fn world_rows() -> Vec<Row> {
    vec![
        Row::submenu("Time, weather & physics").description("Set the hour, day speed, game speed, gravity, traffic, rain, snow, sea level, waves."),
        Row::submenu("Chaos").description("Explode or launch nearby cars, riots, meteor shower, fireworks, orbital strike, force field."),
    ]
}

fn camera_rows() -> Vec<Row> {
    vec![
        Row::submenu("Free camera").description("Fly the camera anywhere while you stay put: photo mode, dolly shots, roll and field of view."),
        setting_row(S_CAM_VIEW),
    ]
}

fn graphics_rows() -> Vec<Row> {
    vec![
        Row::submenu("Screen filters").detail(choice_name(S_FILTER)).description("Noir, cinematic, golden hour, Vice 80s neon, cyberpunk, VHS, drunk and more, with exposure, saturation and contrast."),
        Row::toggle("Night vision", on(T_NIGHT_VISION)).description("The game's own night vision."),
        Row::toggle("Thermal vision", on(T_THERMAL)).description("The game's own thermal (heat) vision."),
        setting_row(S_DETAIL),
    ]
}

/// Adds this module's rows to one of the trainer's pages, if it is one and they aren't there yet.
pub fn decorate(page: Option<&mut Page>) {
    let Some(p) = page else { return };
    let (own, at, rows): (usize, &[usize], Vec<Row>) = match p.id {
        PLAYER => (PLAYER_OWN, &PLAYER_AT, player_rows()),
        VEHICLE => (VEHICLE_OWN, &VEHICLE_AT, vehicle_rows()),
        WORLD => (WORLD_OWN, &WORLD_AT, world_rows()),
        CAMERA => (CAMERA_OWN, &[2, 3], camera_rows()),
        GRAPHICS => (GRAPHICS_OWN, &[0, 1, 2, 3], graphics_rows()),
        _ => return,
    };
    if p.rows.len() == own {
        // In ascending order, so each lands where it says.
        let mut all = p.rows.clone();
        for (&i, r) in at.iter().zip(rows) {
            all.insert(i.min(all.len()), r);
        }
        p.set_rows(all);
    }
}

// -------------------------------------------------------------------------------------------------
// Pages.

impl Extras {
    fn teleport_page(g: &Game<'_>) -> Page {
        let n = bookmark_count(g);
        Page::new(
            P_TELEPORT,
            "Teleport",
            vec![
                Row::action("Teleport to waypoint").description("Takes you (and your vehicle) to the waypoint on your map."),
                Row::toggle("Auto-teleport to waypoint", on(T_AUTO_WAYPOINT)).description("Takes you there the moment you place a waypoint."),
                Row::submenu("Places").description("152 places: gyms, chop shops, mod shops, clubs, safehouses, views, airports, islands, gun stores, landmarks."),
                Row::submenu("My saved spots").detail(format!("{n}")).description("Spots you saved, to come back to any time."),
                Row::action("Save this spot").description("Saves where you stand (and the way you face) to My saved spots."),
                Row::action("Into the nearest vehicle").description("Puts you in the driver's seat of the closest vehicle."),
                Row::action("Show my coordinates").description("Shows where you are: X, Y, Z and heading."),
            ],
        )
    }

    fn place_cats_page() -> Page {
        let rows = md::PLACE_CATEGORIES
            .iter()
            .enumerate()
            .map(|(i, c)| Row::submenu(*c).detail(format!("{}", md::PLACES.iter().filter(|p| p.0 as usize == i).count())))
            .collect();
        Page::new(P_PLACE_CATS, "Places", rows)
    }

    fn places_page(&mut self) -> Page {
        self.places = (0..md::PLACES.len()).filter(|&i| md::PLACES[i].0 as usize == self.place_cat).collect();
        let rows = self.places.iter().map(|&i| Row::action(md::PLACES[i].1).description(md::PLACES[i].5)).collect();
        Page::new(P_PLACES, md::PLACE_CATEGORIES[self.place_cat], rows)
    }

    fn bookmarks_page(g: &Game<'_>) -> Page {
        let rows: Vec<Row> = (1..=bookmark_count(g))
            .filter_map(|n| bookmark(g, n))
            .map(|(name, p, _)| Row::submenu(name).detail(format!("{:.0}, {:.0}", p.x, p.y)))
            .collect();
        let mut page = Page::new(P_BOOKMARKS, "My saved spots", rows);
        if page.rows.is_empty() {
            page.rows.push(Row::action("Nothing saved yet").description("Use Save this spot on the Teleport page."));
        }
        page
    }

    fn peds_page(&self) -> Page {
        let (g_, a_) = {
            let s = self.shared.borrow();
            (s.bodyguards.len(), s.attackers.len())
        };
        let weapon = self.squad_weapon.map_or(String::from("Pistol (default)"), |w| md::weapon_name(w.hash()).map_or_else(|| format!("{:#010x}", w.hash()), String::from));
        Page::new(
            P_PEDS,
            "Peds & bodyguards",
            vec![
                Row::submenu("Spawn a person or animal").description("1,000+ named people, story characters and animals."),
                setting_row(S_ROLE),
                Row::submenu("Squad weapon").detail(weapon).description("The weapon bodyguards and attackers get."),
                Row::toggle("Bodyguards are invincible", on(T_GUARDS_INVINCIBLE)).description("New bodyguards take no damage."),
                Row::action("Clone me as a bodyguard").description("A copy of your character who fights for you."),
                Row::action("Bodyguards: attack").detail(format!("{g_} bodyguards")).description("Your bodyguards attack the nearest attacker, or anyone hostile nearby."),
                Row::action("Bodyguards: follow me").description("Your bodyguards fall back in around you."),
                Row::action("Bodyguards: hold here").description("Your bodyguards stay where they are."),
                Row::action("Bodyguards: hands up").description("Your bodyguards put their hands up."),
                Row::action("Arm bodyguards").description("Gives every bodyguard the squad weapon."),
                Row::action("Dismiss bodyguards").description("Removes your bodyguards."),
                Row::action("Dismiss attackers").detail(format!("{a_} attackers")).description("Removes the attackers you spawned."),
                Row::action("Arm the nearest person").description("Gives the closest person the squad weapon."),
                Row::action("Arm everyone nearby").description("Gives everyone within 30 m the squad weapon."),
                Row::action("Disarm the nearest person").description("Takes the closest person's weapons."),
                Row::action("Disarm everyone nearby").description("Takes the weapons of everyone within 30 m."),
                Row::action("Riot").description("Everyone within 45 m starts fighting."),
                Row::action("Everyone nearby: hands up").description("Everyone within 45 m surrenders."),
                Row::action("Freeze everyone nearby").description("Everyone within 60 m stands frozen in place."),
                Row::action("Unfreeze everyone nearby").description("Lets them move again."),
                Row::action("Launch everyone nearby").description("Throws the people around you into the sky."),
                Row::action("Remove everyone nearby").description("Removes the people within 80 m (not your bodyguards)."),
            ],
        )
    }

    fn ped_cats_page() -> Page {
        let rows = md::PED_CATEGORIES
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let name = match *c {
                    "Animal" => "Animals",
                    "Npc" => "People",
                    "Player" => "Story characters",
                    other => other,
                };
                Row::submenu(name).detail(format!("{}", md::PEDS.iter().filter(|p| p.1 as usize == i).count()))
            })
            .collect();
        Page::new(P_PED_CATS, "Spawn a person or animal", rows)
    }

    fn ped_list_rows(&mut self, query: &str) -> Vec<Row> {
        let q = query.to_lowercase();
        self.peds = (0..md::PEDS.len())
            .filter(|&i| md::PEDS[i].1 as usize == self.ped_cat && (q.is_empty() || md::PEDS[i].2.to_lowercase().contains(&q)))
            .collect();
        self.peds.iter().map(|&i| Row::action(md::PEDS[i].2)).collect()
    }

    fn weapon_tools_page() -> Page {
        Page::new(
            P_WEAPON_TOOLS,
            "Weapon tools",
            vec![
                Row::action("Give all weapons").description("Every weapon you can carry, with ammo."),
                Row::action("Refill ammo").description("Fills the clip of the weapon in your hand and tops up its ammo."),
                Row::toggle("Explosive ammo", on(T_EXPLOSIVE_AMMO)).description("Your bullets explode where they hit."),
                Row::toggle("Fire ammo", on(T_FIRE_AMMO)).description("Your bullets set things alight."),
                Row::toggle("One-hit kills", on(T_ONE_HIT)).description("People around you go down from one hit."),
                Row::toggle("Fun gun", on(T_FUN_GUN)).description("Aim and shoot: the fun gun below happens where you hit."),
                setting_row(S_GUN),
                setting_row(S_EXPLOSION),
                Row::toggle("Gravity gun", on(T_GRAVITY_GUN)).description("Aim and shoot to pick up a car, person or prop; it floats ahead while you aim. Shoot again to throw it, stop aiming to drop it."),
                setting_row(S_HOLD_DISTANCE),
                setting_row(S_LAUNCH_FORCE),
                Row::toggle("Explosive melee", on(T_EXPLOSIVE_MELEE)).description("Your punches explode."),
                Row::action("Start a fire where I aim").description("Sets a fire where your crosshair points."),
                Row::action("Put out fires nearby").description("Puts out every fire within 30 m, you included."),
                Row::action("Remove all weapons").description("Takes every weapon off you."),
            ],
        )
    }

    fn abilities_page() -> Page {
        Page::new(
            P_ABILITIES,
            "Abilities",
            reorder(
                vec![
                Row::toggle("Super jump", on(T_SUPER_JUMP)).description("Jump many times higher."),
                Row::toggle("Explosive ammo", on(T_EXPLOSIVE_AMMO)).description("Your bullets explode where they hit."),
                Row::toggle("Fire ammo", on(T_FIRE_AMMO)).description("Your bullets set things alight."),
                Row::toggle("Explosive melee", on(T_EXPLOSIVE_MELEE)).description("Your punches explode."),
                Row::toggle("Invisible", on(T_INVISIBLE)).description("Others can't see your character (you can't either)."),
                Row::toggle("Ignored by everyone", on(T_IGNORED)).description("Police and people don't react to you or your crimes."),
                Row::toggle("Seatbelt", on(T_SEATBELT)).description("You never fly out through the windscreen or get dragged out."),
                Row::toggle("Keep clean", on(T_AUTO_CLEAN)).description("Blood, dirt and wounds keep being washed off."),
                Row::action("Wash off blood & dirt").description("Washes your character now."),
                Row::action("Body armour").description("Puts 5 body armour in your inventory."),
                Row::action("Trip").description("Knocks you over."),
                Row::action("Sky launch").description("Throws you 180 m up for a skydive."),
                setting_row(S_DAMAGE_TAKEN),
                setting_row(S_HEIGHT),
                Row::submenu("Character flags").description("Never lose your hat, no knockouts, keep the engine running, stay armed, and more."),
            ],
                &ABILITIES_ORDER,
            ),
        )
    }

    fn ped_flags_page(g: &Game<'_>) -> Page {
        let me = g.player().ok();
        let rows = PED_FLAGS
            .iter()
            .map(|(label, desc, flag, inverted)| {
                let v = me.as_ref().and_then(|m| m.config_flag(*flag).ok()).unwrap_or(false) != *inverted;
                Row::toggle(*label, v).description(*desc)
            })
            .collect();
        Page::new(P_PED_FLAGS, "Character flags", rows)
    }

    fn anims_page() -> Page {
        let mut rows = vec![
            Row::action("Stop (stand up)").description("Stops any animation or stance at once."),
            Row::toggle("Upper body only", on(T_ANIM_UPPER)).description("Animate the upper body only, so you can walk while animating."),
            Row::toggle("Hold the last pose", on(T_ANIM_HOLD)).description("Freezes on the last frame instead of ending."),
            Row::toggle("On the nearest person", on(T_ANIM_NPC)).description("Animations and stances go to the closest person instead of you."),
            Row::action("Hands up").description("Surrender pose."),
            Row::action("Cower").description("Duck and cover."),
            Row::action("Crouch"),
            Row::action("Low stealth"),
            Row::action("Alert stance"),
            Row::action("Prone"),
            Row::action("Use the nearest bench, wall or ATM").description("Sits, leans or uses whatever is closest."),
        ];
        for (i, c) in md::ANIM_CATEGORIES.iter().enumerate() {
            rows.push(Row::submenu(*c).detail(format!("{}", md::ANIMS.iter().filter(|a| a.0 as usize == i).count())));
        }
        Page::new(P_ANIMS, "Animations & stances", rows)
    }

    fn clothing_page() -> Page {
        let mut rows = vec![setting_row(S_GENDER)];
        for (i, s) in md::SLOTS.iter().enumerate() {
            rows.push(
                Row::submenu(*s)
                    .detail(format!("{}", md::WARDROBE.iter().filter(|w| w.2 as usize == i).count()))
                    .description("Select a piece and you're wearing it (it takes the place of what you wear there)."),
            );
        }
        rows.push(Row::submenu("More pieces seen on people").description("Everything else people around you were seen wearing: face, makeup, body hair and pieces with no name."));
        Page::new(P_CLOTHING, "Clothes", rows)
    }

    /// Ready-made outfits for the character you play (and the ones for anyone), filtered by `query`.
    fn outfit_rows(&mut self, g: &Game<'_>, query: &str) -> Vec<Row> {
        // Jason: men's; Lucia: women's; anyone else: all.
        let model = g.player().ok().and_then(|me| me.model().ok()).map(|m| m.hash());
        let gender = match model {
            Some(0xFBF1_DAE4_1545_B75D) => Some(0u8),
            Some(0x6B13_B6B4_3F95_9856) => Some(1u8),
            _ => None,
        };
        let q = query.to_lowercase();
        self.outfits = (0..md::OUTFITS.len())
            .filter(|&i| {
                let (_, sex, name) = md::OUTFITS[i];
                gender.map_or(true, |s| sex == s || sex == 2) && (q.is_empty() || name.to_lowercase().contains(&q))
            })
            .collect();
        self.outfits.iter().map(|&i| Row::action(md::OUTFITS[i].2).description("Puts this whole outfit on (it takes a moment to load).")).collect()
    }

    /// The clothing piece on row `row` of the open slot list.
    pub fn clothing_item(&self, row: usize) -> Option<zrox::appearance::Item> {
        self.clothes.get(row).map(|&i| zrox::appearance::Item { hash: md::WARDROBE[i].0, variant: 0 })
    }

    fn clothing_rows(&mut self, query: &str) -> Vec<Row> {
        let q = query.to_lowercase();
        let gender = val(S_GENDER) as u8;
        self.clothes = (0..md::WARDROBE.len())
            .filter(|&i| {
                let w = &md::WARDROBE[i];
                w.2 as usize == self.slot
                    && (gender == 0 || w.3 == 2 || w.3 + 1 == gender)
                    && (q.is_empty() || w.4.to_lowercase().contains(&q))
            })
            .collect();
        let _ = on(T_CLOTH_ALL);
        self.clothes
            .iter()
            .map(|&i| {
                let w = &md::WARDROBE[i];
                Row::action(w.4).detail(match w.3 {
                    0 => "M",
                    1 => "F",
                    _ => "",
                })
            })
            .collect()
    }

    fn tattoos_page() -> Page {
        let rows = md::ZONES
            .iter()
            .enumerate()
            .map(|(i, z)| Row::submenu(*z).detail(format!("{}", md::TATTOOS.iter().filter(|t| t.2 as usize == i).count())))
            .collect();
        Page::new(P_TATTOOS, "Tattoo studio", rows)
    }

    fn tattoo_rows(&mut self, query: &str) -> Vec<Row> {
        let q = query.to_lowercase();
        self.tattoos = (0..md::TATTOOS.len())
            .filter(|&i| md::TATTOOS[i].2 as usize == self.zone && (q.is_empty() || md::TATTOOS[i].4.to_lowercase().contains(&q)))
            .collect();
        self.tattoos.iter().map(|&i| Row::action(md::TATTOOS[i].4)).collect()
    }

    fn inventory_page() -> Page {
        let mut rows = vec![setting_row(S_QUANTITY)];
        for (i, c) in md::ITEM_CATEGORIES.iter().enumerate() {
            rows.push(Row::submenu(*c).detail(format!("{}", md::ITEMS.iter().filter(|it| it.1 as usize == i).count())));
        }
        Page::new(P_INVENTORY, "Inventory items", rows)
    }

    fn inv_list_page(&mut self) -> Page {
        self.inv = (0..md::ITEMS.len()).filter(|&i| md::ITEMS[i].1 as usize == self.inv_cat).collect();
        let rows = self.inv.iter().map(|&i| Row::action(md::ITEMS[i].2).description(md::ITEMS[i].3)).collect();
        Page::new(P_INV_LIST, md::ITEM_CATEGORIES[self.inv_cat], rows)
    }

    fn veh_tools_page() -> Page {
        Page::new(
            P_VEH_TOOLS,
            "Vehicle tools",
            reorder(
                vec![
                Row::action("Delete this vehicle").description("Gets you out and removes the vehicle you're in."),
                Row::toggle("Invisible vehicle", on(T_VEH_INVISIBLE)).description("Your vehicle can't be seen."),
                Row::toggle("Freeze vehicle", on(T_VEH_FREEZE)).description("Your vehicle stays exactly where it is."),
                Row::toggle("Auto-flip", on(T_AUTO_FLIP)).description("Puts your vehicle back on its wheels when it rolls over."),
                Row::toggle("Auto-repair", on(T_AUTO_REPAIR)).description("Keeps repairing the vehicle you're in."),
                Row::toggle("Bulletproof tyres", on(T_BULLETPROOF_TYRES)).description("Your tyres never burst."),
                Row::toggle("Drift tyres", on(T_LOW_GRIP)).description("Low-grip tyres for easy powerslides."),
                setting_row(S_GRIP),
                Row::toggle("Infinite fuel", on(T_INFINITE_FUEL)).description("The tank stays full."),
                Row::action("Refuel").description("Fills the tank now."),
                Row::toggle("Fly mode", on(T_FLY)).description("Fly your vehicle where the camera looks: gas to go, sprint for more. Lift off the gas to hover."),
                Row::action("Steal the nearest car").description("Puts you in the driver's seat of the closest car, driver or not."),
                Row::action("Launch the car I aim at").description("Throws the vehicle under your crosshair into the sky."),
                Row::action("Explode the car I aim at").description("Blows up the vehicle under your crosshair."),
            ],
                &VEH_TOOLS_ORDER,
            ),
        )
    }

    fn doors_page() -> Page {
        let mut rows = vec![
            Row::action("Open all"),
            Row::action("Shut all"),
            Row::action("Break off all").description("Breaks every door, the hood and the trunk off."),
        ];
        for d in DOOR_NAMES {
            rows.push(Row::action(format!("Open {d}")));
            rows.push(Row::action(format!("Shut {d}")));
        }
        Page::new(P_DOORS, "Doors", rows)
    }

    fn looks_page() -> Page {
        Page::new(
            P_LOOKS,
            "Lights, neon & paint",
            vec![
                Row::toggle("Headlights", on(T_HEADLIGHTS)),
                Row::toggle("High beams", on(T_HIGH_BEAMS)),
                Row::toggle("Siren & emergency lights", on(T_SIREN)).description("For vehicles that have them."),
                Row::toggle("Underglow neon", on(T_NEON)).description("Neon tubes on all four sides."),
                Row::submenu("Neon color"),
                Row::toggle("Rainbow neon", on(T_RAINBOW_NEON)).description("The neon cycles through every color."),
                Row::submenu("Paint color").description("Tints the whole vehicle."),
                Row::toggle("Rainbow paint", on(T_RAINBOW_PAINT)).description("The paint cycles through every color."),
                setting_row(S_WINDOW_TINT),
                setting_row(S_DIRT),
                Row::action("Wash").description("Washes off dirt, mud and blood."),
            ],
        )
    }

    fn colours_page(neon: bool) -> Page {
        let rows = COLOURS.iter().map(|(n, _)| Row::action(*n)).collect();
        Page::new(P_COLOURS, if neon { "Neon color" } else { "Paint color" }, rows)
    }

    fn autopilot_page() -> Page {
        Page::new(
            P_AUTOPILOT,
            "Autopilot",
            vec![
                Row::action("Drive to the waypoint").description("You take your hands off: the car drives you to the map waypoint."),
                Row::action("Cruise around").description("The car drives around on its own."),
                Row::action("Stop").description("Takes back the wheel."),
                setting_row(S_AUTOPILOT_SPEED),
            ],
        )
    }

    fn stunts_page() -> Page {
        Page::new(
            P_STUNTS,
            "Stunts",
            vec![
                Row::action("Hop").description("A quick jump."),
                Row::action("Reverse slam").description("Slams it backwards."),
                Row::action("Sky launch").description("Throws the vehicle high into the sky."),
                Row::action("Barrel kick").description("Kicks it sideways and up for a roll."),
                Row::action("Instant stop").description("Stops dead."),
                Row::toggle("Horn boost", on(T_HORN_BOOST)).description("Hold the horn for a forward boost."),
            ],
        )
    }

    fn world_more_page() -> Page {
        Page::new(
            P_WORLD_MORE,
            "Time, weather & physics",
            vec![
                setting_row(S_HOUR),
                setting_row(S_CLOCK_SPEED),
                setting_row(S_GAME_SPEED),
                setting_row(S_GRAVITY),
                setting_row(S_TRAFFIC),
                setting_row(S_RAIN),
                setting_row(S_SNOW),
                setting_row(S_WATER),
                setting_row(S_WAVES),
                Row::action("Lightning flash"),
            ],
        )
    }

    fn chaos_page() -> Page {
        Page::new(
            P_CHAOS,
            "Chaos",
            vec![
                Row::action("Explode nearby cars").description("Every car within 65 m except yours."),
                Row::action("Launch nearby cars").description("Throws every car within 60 m into the air."),
                Row::action("Freeze nearby cars").description("Traffic within 60 m stops dead where it is."),
                Row::action("Unfreeze nearby cars"),
                Row::action("Remove nearby cars").description("Clears the cars within 80 m (not yours)."),
                Row::action("Remove nearby props").description("Clears loose props within 50 m."),
                Row::action("Orbital strike where I aim").description("A column of explosions comes down on your crosshair."),
                Row::action("Ground slam").description("A shockwave throws cars and people away from you."),
                Row::action("Fireworks").description("Six fireworks over your head."),
                Row::toggle("Meteor shower", on(T_METEORS)).description("Fireballs keep falling around you (not on you)."),
                Row::toggle("Force field", on(T_FORCEFIELD)).description("Pushes people and cars away from you."),
            ],
        )
    }

    fn freecam_page(&self) -> Page {
        let keys = self.shared.borrow().keyframes.len();
        Page::new(
            P_FREECAM,
            "Free camera",
            vec![
                Row::toggle("Free camera", on(T_FREECAM)).description("Close the menu and fly: left stick (WASD) moves, right stick (mouse) looks, jump up, crouch down, sprint 4x. You stay frozen where you are."),
                setting_row(S_CAM_SPEED),
                setting_row(S_CAM_FOV),
                setting_row(S_CAM_ROLL),
                Row::toggle("Slow the world while flying", on(T_FREECAM_SLOW)).description("The world runs at a tenth of its speed for photos."),
                Row::action("Teleport me here").description("Takes you to the free camera."),
                Row::action("Dolly: add keyframe").detail(format!("{keys}")).description("Records the free camera's view as the next point of a smooth camera path."),
                Row::action("Dolly: play").description("Glides the camera through the keyframes."),
                Row::toggle("Dolly: loop", on(T_DOLLY_LOOP)).description("Keeps going round from the last keyframe to the first."),
                setting_row(S_DOLLY_SECONDS),
                Row::action("Dolly: stop & clear").description("Stops the path and clears its keyframes."),
            ],
        )
    }

    fn filters_page() -> Page {
        Page::new(
            P_FILTERS,
            "Screen filters",
            vec![
                setting_row(S_FILTER),
                setting_row(S_FILTER_STRENGTH),
                setting_row(S_EXPOSURE),
                setting_row(S_SATURATION),
                setting_row(S_CONTRAST),
                Row::action("Filters off").description("Takes the filter and the adjustments off."),
            ],
        )
    }

    fn pick_page(&mut self, i: usize, parent: u32) -> Page {
        self.pick = i;
        self.pick_parent = parent;
        let s = &SETTINGS[i];
        let v = val(i);
        let rows = s.options.iter().map(|(n, o)| Row::action(*n).detail(if (o - v).abs() < 1e-4 { "now" } else { "" })).collect();
        Page::new(P_PICK, s.label, rows)
    }

    /// The page `id` built afresh (for after a change).
    fn rebuild(&mut self, g: &Game<'_>, id: u32) -> Option<Page> {
        Some(match id {
            P_TELEPORT => Self::teleport_page(g),
            P_BOOKMARKS => Self::bookmarks_page(g),
            P_PEDS => self.peds_page(),
            P_WEAPON_TOOLS => Self::weapon_tools_page(),
            P_ABILITIES => Self::abilities_page(),
            P_ANIMS => Self::anims_page(),
            P_CLOTHING => Self::clothing_page(),
            P_INVENTORY => Self::inventory_page(),
            P_VEH_TOOLS => Self::veh_tools_page(),
            P_LOOKS => Self::looks_page(),
            P_AUTOPILOT => Self::autopilot_page(),
            P_STUNTS => Self::stunts_page(),
            P_WORLD_MORE => Self::world_more_page(),
            P_CHAOS => Self::chaos_page(),
            P_FREECAM => self.freecam_page(),
            P_FILTERS => Self::filters_page(),
            _ => return None,
        })
    }

    /// Redraws the top page's rows (after a change), when it is one of this module's or one it
    /// decorates.
    fn refresh(&mut self, g: &Game<'_>, menu: &mut Menu) {
        let Some(id) = menu.page().map(|p| p.id) else { return };
        let rows = match id {
            CAMERA | GRAPHICS => {
                if let Some(p) = menu.page_mut() {
                    let own = if id == CAMERA { CAMERA_OWN } else { GRAPHICS_OWN };
                    let mut rows = p.rows.clone();
                    rows.truncate(own);
                    rows.extend(if id == CAMERA { camera_rows() } else { graphics_rows() });
                    p.set_rows(rows);
                }
                return;
            }
            _ => match self.rebuild(g, id) {
                Some(p) => p.rows,
                None => return,
            },
        };
        if let Some(p) = menu.page_mut() {
            p.set_rows(rows);
        }
    }
}

// -------------------------------------------------------------------------------------------------
// Tables.

/// Character flags: (label, description, flag, shown on when the flag is off).
const PED_FLAGS: [(&str, &str, u32, bool); 10] = [
    ("Keep the engine running when you get out", "Getaway-ready: the engine stays on.", 72, false),
    ("Stay armed", "Your weapon stays out instead of being put away.", 108, false),
    ("No melee knockouts", "You can't be knocked out in a fight.", 242, false),
    ("Never lose your hat or glasses", "Hits and falls don't knock them off.", 310, true),
    ("Stealth walk", "Always move in a stealthy crouch.", 123, false),
    ("Floating ragdoll", "When you ragdoll, you float.", 477, false),
    ("Never drown", "Breathe underwater forever.", 211, true),
    ("Can't be shot in vehicles", "Bullets don't reach you while you're inside a vehicle.", 216, true),
    ("Fast reloads", "No sluggish reloads.", 424, false),
    ("Can't witness crimes", "You don't count as a witness.", 113, false),
];

const DOOR_NAMES: [&str; 6] = ["front left door", "front right door", "rear left door", "rear right door", "hood", "trunk"];

const COLOURS: [(&str, (u8, u8, u8)); 14] = [
    ("Electric cyan", (0, 230, 255)),
    ("Hot pink", (255, 20, 147)),
    ("Sunset orange", (255, 110, 30)),
    ("Engine blue", (20, 70, 255)),
    ("Mint green", (60, 255, 170)),
    ("Lime", (150, 255, 0)),
    ("Golden yellow", (255, 200, 0)),
    ("Crimson red", (220, 10, 30)),
    ("Royal purple", (120, 40, 220)),
    ("Pure white", (255, 255, 255)),
    ("Obsidian black", (8, 8, 10)),
    ("Silver", (175, 180, 185)),
    ("Racing green", (0, 80, 40)),
    ("Midnight blue", (10, 20, 60)),
];

// -------------------------------------------------------------------------------------------------
// Bookmarks (`bm.count`, `bm.<n>` = `name|x|y|z|heading`).

fn bookmark_count(g: &Game<'_>) -> usize {
    g.store().get("bm.count").and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn bookmark(g: &Game<'_>, n: usize) -> Option<(String, Vec3, f32)> {
    let v = g.store().get(&format!("bm.{n}"))?;
    let mut p = v.split('|');
    let name = String::from(p.next()?);
    let mut f = p.filter_map(|x| x.parse::<f32>().ok());
    Some((name, Vec3::new(f.next()?, f.next()?, f.next()?), f.next().unwrap_or(0.0)))
}

fn save_bookmark(g: &Game<'_>) -> Result<String> {
    let me = g.player()?;
    let p = me.position()?;
    let n = bookmark_count(g) + 1;
    let name = format!("Spot {n}");
    g.store().set(&format!("bm.{n}"), format!("{name}|{}|{}|{}|{}", p.x, p.y, p.z, me.heading()?))?;
    g.store().set("bm.count", n)?;
    Ok(name)
}

fn delete_bookmark(g: &Game<'_>, n: usize) -> Result<()> {
    let count = bookmark_count(g);
    for k in n..count {
        match g.store().get(&format!("bm.{}", k + 1)) {
            Some(v) => g.store().set(&format!("bm.{k}"), v)?,
            None => {}
        }
    }
    let _ = g.store().remove(&format!("bm.{count}"));
    g.store().set("bm.count", count.saturating_sub(1))?;
    Ok(())
}

// -------------------------------------------------------------------------------------------------
// Actions.

/// Takes the player (and the vehicle they're in) to `at`.
fn warp(g: &Game<'_>, at: Vec3, heading: Option<f32>) -> Result<()> {
    let _ = g.request_collision_at(at);
    let me = g.player()?;
    match me.vehicle()? {
        Some(v) => {
            v.entity().set_position(at)?;
            if let Some(h) = heading {
                let _ = v.entity().set_heading(h);
            }
            let _ = v.entity().set_velocity(Vec3::new(0.0, 0.0, 0.0));
        }
        None => {
            me.teleport(at)?;
            if let Some(h) = heading {
                let _ = me.set_heading(h);
            }
        }
    }
    Ok(())
}

/// Where the gameplay camera looks: its position and the unit direction.
fn aim(g: &Game<'_>) -> (Vec3, Vec3) {
    let v = g.gameplay_camera();
    (v.position, zrox::look_direction(v.rotation))
}

/// What the crosshair is on: the hit point and entity, up to `range` metres.
fn aimed<'g>(g: &'g Game<'_>, range: f32) -> Result<Option<(Vec3, Option<zrox::Entity<'g>>)>> {
    let me = g.player()?;
    let (from, dir) = aim(g);
    let ignore = me.vehicle()?.map(|v| v.entity()).unwrap_or_else(|| me.entity());
    Ok(g.raycast(from + dir * 1.5, from + dir * range, zrox::query::Hits::EVERYTHING, Some(&ignore))?.map(|h| (h.position, h.entity)))
}

/// Everyone within `radius`, except the player and their bodyguards.
fn others<'g>(g: &'g Game<'_>, radius: f32, keep: &[ScriptHandle]) -> Vec<zrox::Ped<'g>> {
    let Ok(me) = g.player() else { return Vec::new() };
    g.nearby_peds(radius)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.address() != me.address() && !p.handle().is_ok_and(|h| keep.contains(&h)))
        .collect()
}

fn hsv(h: f32) -> (u8, u8, u8) {
    let h = (h - libm::floorf(h)) * 6.0;
    let i = h as i32;
    let f = h - i as f32;
    let (q, t) = (1.0 - f, f);
    let (r, g_, b) = match i {
        0 => (1.0, t, 0.0),
        1 => (q, 1.0, 0.0),
        2 => (0.0, 1.0, t),
        3 => (0.0, q, 1.0),
        4 => (t, 0.0, 1.0),
        _ => (1.0, 0.0, q),
    };
    ((r * 255.0) as u8, (g_ * 255.0) as u8, (b * 255.0) as u8)
}

fn explode(g: &Game<'_>, at: Vec3, kind: u32) {
    let _ = g.add_explosion(at, kind, 1.0, true, false, 1.0);
}

/// Gives `ped` the squad weapon.
fn arm(g: &Game<'_>, ped: &zrox::Ped<'_>, weapon: Option<Weapon>) -> Result<()> {
    g.give_weapon(ped, weapon.unwrap_or_else(|| Weapon::from_name("Pistol")), 500)
}

impl Extras {
    /// Spawns person `i` of the catalog in the chosen role, once its model has loaded.
    fn spawn_person(&mut self, g: &Game<'_>, i: usize) -> Result<()> {
        let (hash, _, name) = md::PEDS[i];
        let model = Model::from_hash(hash);
        let role = val(S_ROLE) as u32;
        let weapon = self.squad_weapon;
        let shared = self.shared.clone();
        let _ = g.request_model(model);
        g.when(
            10_000,
            move |g| g.is_model_loaded(model).unwrap_or(false),
            move |g, loaded| {
                if !loaded {
                    say(g, "That one didn't load in time; try again");
                    return Ok(());
                }
                spawn_role(g, &shared, model, role, weapon)?;
                say(g, &format!("Spawned {name}"));
                Ok(())
            },
        );
        Ok(())
    }
}

fn spawn_role(g: &Game<'_>, shared: &Rc<RefCell<Shared>>, model: Model, role: u32, weapon: Option<Weapon>) -> Result<()> {
    let me = g.player()?;
    let at = me.ahead(3.0)?;
    let ped = g.spawn_ped(model, at, me.heading()? + core::f32::consts::PI)?;
    let h = ped.handle()?;
    match role {
        0 => {
            let _ = ped.set_relationship_group(zrox::RelationshipGroup::PLAYER);
            let _ = arm(g, &ped, weapon);
            if on(T_GUARDS_INVINCIBLE) {
                for k in zrox::DamageType::all() {
                    let _ = ped.set_damage_multiplier(k, 0.0);
                }
            }
            shared.borrow_mut().bodyguards.push(h);
            restart_squad(g, shared);
        }
        1 => {
            let hates = zrox::RelationshipGroup::from_name("HATES_PLAYER");
            if g.has_relationship_group(hates) {
                let _ = ped.set_relationship_group(hates);
            }
            let _ = arm(g, &ped, weapon);
            let _ = ped.fight(&me);
            shared.borrow_mut().attackers.push(h);
        }
        _ => {}
    }
    Ok(())
}

/// Keeps the bodyguards with the player (a fresh squad with every bodyguard still around).
fn restart_squad(g: &Game<'_>, shared: &Rc<RefCell<Shared>>) {
    let mut s = shared.borrow_mut();
    if let Some(t) = s.squad.take() {
        g.cancel(t);
    }
    s.bodyguards.retain(|h| g.ped_from_handle(*h).is_some());
    let Ok(me) = g.player() else { return };
    let Ok(mut squad) = g.squad(&me) else { return };
    for h in s.bodyguards.iter().take(15) {
        if let Some(p) = g.ped_from_handle(*h) {
            squad = match squad.member(&p) {
                Ok(sq) => sq,
                Err(_) => return,
            };
        }
    }
    s.squad = Some(squad.defend(40.0).start());
}

fn play_on(g: &Game<'_>, shared: &Rc<RefCell<Shared>>, anim: PlayAnim) -> Result<()> {
    let ped = target_ped(g)?;
    let h = ped.handle()?;
    if !ped.play_anim(&anim)? {
        shared.borrow_mut().anim = Some((h, anim, g.now_ms() + 8000));
        say(g, "Loading the animation...");
    }
    Ok(())
}

/// The player, or the nearest person with "On the nearest person" on.
fn target_ped<'g>(g: &'g Game<'_>) -> Result<zrox::Ped<'g>> {
    if on(T_ANIM_NPC) {
        others(g, 25.0, &[]).into_iter().next().ok_or(Error::Refused("nobody within 25 m"))
    } else {
        Ok(*g.player()?)
    }
}

// -------------------------------------------------------------------------------------------------
// Events.

impl Extras {
    /// Handles `event` if it belongs to this module; true when handled.
    pub fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
        self.start(g);
        let r = self.handle(g, menu, event);
        match r {
            Ok(true) => {
                if !matches!(event, Event::Selected { page: P_PICK, .. }) {
                    self.refresh(g, menu);
                }
                Ok(true)
            }
            Ok(false) => Ok(false),
            Err(e) => {
                self.refresh(g, menu);
                Err(e)
            }
        }
    }

    fn handle(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
        match *event {
            Event::Selected { page: MAIN, row: MAIN_TELEPORT } => menu.push(Self::teleport_page(g)),
            Event::Selected { page: MAIN, row: MAIN_PEDS } => menu.push(self.peds_page()),
            Event::Selected { page: WEAPONS, row: 0 } => menu.push(Self::weapon_tools_page()),
            // Rows on the trainer's own pages.
            Event::Selected { page: PLAYER, row } if PLAYER_AT.contains(&row) => match row {
                9 => menu.push(Self::abilities_page()),
                10 => menu.push(Self::anims_page()),
                _ => menu.push(Self::inventory_page()),
            },
            Event::Selected { page: VEHICLE, row } if VEHICLE_AT.contains(&row) => match row {
                6 => menu.push(Self::veh_tools_page()),
                7 => menu.push(Self::looks_page()),
                8 => menu.push(Self::doors_page()),
                14 => menu.push(Self::autopilot_page()),
                15 => menu.push(Self::stunts_page()),
                // Delete current vehicle: Vehicle tools' delete.
                _ => self.vehicle_action(g, menu, 0)?,
            },
            Event::Selected { page: WORLD, row } if WORLD_AT.contains(&row) => match row {
                1 => menu.push(Self::world_more_page()),
                _ => menu.push(Self::chaos_page()),
            },
            Event::Selected { page: CAMERA, row } if row == CAMERA_OWN => menu.push(self.freecam_page()),
            Event::Selected { page: CAMERA, row } if row == CAMERA_OWN + 1 => menu.push(self.pick_page(S_CAM_VIEW, CAMERA)),
            Event::Selected { page: GRAPHICS, row } if row == GRAPHICS_OWN => menu.push(Self::filters_page()),
            Event::Selected { page: P_FILTERS, row } => match row {
                0..=4 => menu.push(self.pick_page([S_FILTER, S_FILTER_STRENGTH, S_EXPOSURE, S_SATURATION, S_CONTRAST][row], P_FILTERS)),
                _ => {
                    for i in [S_FILTER, S_EXPOSURE, S_SATURATION, S_CONTRAST] {
                        set_val(i, SETTINGS[i].default);
                        let _ = g.store().remove(&format!("mx.{}", SETTINGS[i].key));
                    }
                    self.shared.borrow_mut().filter_dirty = true;
                    say(g, "Screen filters off");
                }
            },
            Event::Toggled { page: GRAPHICS, row, on: v } if row == GRAPHICS_OWN + 1 => {
                set_on(T_NIGHT_VISION, v);
                if v {
                    set_on(T_THERMAL, false);
                    g.set_thermal_vision(false);
                }
                g.set_night_vision(v);
            }
            Event::Toggled { page: GRAPHICS, row, on: v } if row == GRAPHICS_OWN + 2 => {
                set_on(T_THERMAL, v);
                if v {
                    set_on(T_NIGHT_VISION, false);
                    g.set_night_vision(false);
                }
                g.set_thermal_vision(v);
            }
            Event::Selected { page: GRAPHICS, row } if row == GRAPHICS_OWN + 3 => menu.push(self.pick_page(S_DETAIL, GRAPHICS)),

            // Pick pages.
            Event::Selected { page: P_PICK, row } => {
                let i = self.pick;
                let Some(&(name, v)) = SETTINGS[i].options.get(row) else { return Ok(true) };
                set_val(i, v);
                g.store().set(&format!("mx.{}", SETTINGS[i].key), v)?;
                menu.pop();
                self.refresh(g, menu);
                if (S_FILTER..=S_CONTRAST).contains(&i) {
                    self.shared.borrow_mut().filter_dirty = true;
                }
                apply_setting(g, i)?;
                say(g, &format!("{}: {name}", SETTINGS[i].label));
            }

            // Teleport.
            Event::Selected { page: P_TELEPORT, row } => match row {
                0 => g.player()?.teleport_to_waypoint()?,
                2 => menu.push(Self::place_cats_page()),
                3 => menu.push(Self::bookmarks_page(g)),
                4 => {
                    let name = save_bookmark(g)?;
                    say(g, &format!("Saved as {name}"));
                }
                5 => {
                    let me = g.player()?;
                    let v = g
                        .nearby_vehicles(60.0)?
                        .into_iter()
                        .find(|v| v.is_seat_free(zrox::Seat::Driver).unwrap_or(false))
                        .ok_or(Error::Refused("no free vehicle within 60 m"))?;
                    me.put_in_vehicle(&v, zrox::Seat::Driver)?;
                }
                6 => {
                    let me = g.player()?;
                    let p = me.position()?;
                    let h = me.heading()?.to_degrees();
                    zrox::log!("coordinates: {:.2}, {:.2}, {:.2}, heading {h:.1}", p.x, p.y, p.z);
                    say(g, &format!("X {:.1}  Y {:.1}  Z {:.1}  Heading {h:.0}\u{b0}", p.x, p.y, p.z));
                }
                _ => {}
            },
            Event::Toggled { page: P_TELEPORT, row: 1, on: v } => set_on(T_AUTO_WAYPOINT, v),
            Event::Selected { page: P_PLACE_CATS, row } => {
                self.place_cat = row.min(md::PLACE_CATEGORIES.len() - 1);
                let p = self.places_page();
                menu.push(p);
            }
            Event::Selected { page: P_PLACES, row } => {
                if let Some(&i) = self.places.get(row) {
                    let (_, name, x, y, z, _) = md::PLACES[i];
                    warp(g, Vec3::new(x, y, z), None)?;
                    say(g, name);
                }
            }
            Event::Selected { page: P_BOOKMARKS, row } => {
                if bookmark(g, row + 1).is_some() {
                    self.bookmark = row + 1;
                    let (name, _, _) = bookmark(g, row + 1).unwrap_or_default();
                    menu.push(Page::new(P_BOOKMARK, name, vec![Row::action("Go there"), Row::action("Delete")]));
                }
            }
            Event::Selected { page: P_BOOKMARK, row } => {
                if row == 0 {
                    if let Some((_, p, h)) = bookmark(g, self.bookmark) {
                        warp(g, p, Some(h))?;
                    }
                } else {
                    delete_bookmark(g, self.bookmark)?;
                    menu.pop();
                    self.refresh(g, menu);
                    say(g, "Deleted");
                }
            }

            // Peds & bodyguards.
            Event::Selected { page: P_PEDS, row } => self.peds_action(g, menu, row)?,
            Event::Toggled { page: P_PEDS, row: 3, on: v } => set_on(T_GUARDS_INVINCIBLE, v),
            Event::Selected { page: P_PED_CATS, row } => {
                self.ped_cat = row.min(md::PED_CATEGORIES.len() - 1);
                let rows = self.ped_list_rows("");
                menu.push(Page::new(P_PED_LIST, "Spawn", rows).with_search());
            }
            Event::Search { page: P_PED_LIST, ref text } => {
                let rows = self.ped_list_rows(text);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(rows);
                }
            }
            Event::Selected { page: P_PED_LIST, row } => {
                if let Some(&i) = self.peds.get(row) {
                    self.spawn_person(g, i)?;
                }
            }
            Event::Selected { page: P_SQUAD_WEAPON, row } => {
                self.squad_weapon = self.squad_weapons.get(row).copied();
                menu.pop();
                self.refresh(g, menu);
            }

            // Weapons.
            Event::Selected { page: P_WEAPON_TOOLS, row } => match row {
                0 => {
                    let me = g.player()?;
                    let mut n = 0;
                    for w in g.weapons() {
                        if me.can_take_weapon(w.weapon).unwrap_or(false) && me.give_weapon(w.weapon, 250).is_ok() {
                            n += 1;
                        }
                    }
                    say(g, &format!("Gave {n} weapons"));
                }
                14 => {
                    g.player()?.remove_all_weapons()?;
                    say(g, "Weapons removed");
                }
                1 => {
                    let me = g.player()?;
                    match me.weapon_in_hand()? {
                        Some(w) => {
                            let _ = me.give_weapon(w, 250);
                            me.fill_clip(w)?;
                            say(g, "Ammo refilled");
                        }
                        None => return Err(Error::Refused("hold a weapon first")),
                    }
                }
                6 => menu.push(self.pick_page(S_GUN, P_WEAPON_TOOLS)),
                7 => menu.push(self.pick_page(S_EXPLOSION, P_WEAPON_TOOLS)),
                9 => menu.push(self.pick_page(S_HOLD_DISTANCE, P_WEAPON_TOOLS)),
                10 => menu.push(self.pick_page(S_LAUNCH_FORCE, P_WEAPON_TOOLS)),
                12 => match aimed(g, 200.0)? {
                    Some((at, _)) => g.start_fire(at)?,
                    None => return Err(Error::Refused("aim at something")),
                },
                13 => {
                    let me = g.player()?;
                    let n = g.extinguish_fires_in_range(me.position()?, 30.0)?;
                    let _ = me.extinguish();
                    say(g, &format!("Put out {n} fires"));
                }
                _ => {}
            },
            Event::Toggled { page: P_WEAPON_TOOLS, row, on: v } => match row {
                4 => {
                    set_on(T_ONE_HIT, v);
                    if !v {
                        for p in others(g, 120.0, &[]) {
                            let _ = p.set_damage_multiplier(zrox::DamageType::BULLET, 1.0);
                            let _ = p.set_damage_multiplier(zrox::DamageType::MELEE, 1.0);
                        }
                    }
                }
                2 => set_on(T_EXPLOSIVE_AMMO, v),
                3 => set_on(T_FIRE_AMMO, v),
                11 => set_on(T_EXPLOSIVE_MELEE, v),
                5 => set_on(T_FUN_GUN, v),
                8 => set_on(T_GRAVITY_GUN, v),
                _ => {}
            },

            // Player.
            Event::Selected { page: P_ABILITIES, row } => {
                let row = ABILITIES_ORDER.get(row).copied().unwrap_or(usize::MAX);
                let me = g.player()?;
                match row {
                    8 => me.clean()?,
                    9 => {
                        me.give_armour(5)?;
                        say(g, "5 body armour in your inventory");
                    }
                    10 => {
                        let f = zrox::look_direction(g.gameplay_camera().rotation);
                        me.set_velocity(Vec3::new(f.x * 4.0, f.y * 4.0, 3.0))?;
                    }
                    11 => {
                        let p = me.position()?;
                        warp(g, p + Vec3::new(0.0, 0.0, 180.0), None)?;
                        let f = zrox::look_direction(g.gameplay_camera().rotation);
                        let _ = me.set_velocity(Vec3::new(f.x * 10.0, f.y * 10.0, 0.0));
                    }
                    12 => menu.push(self.pick_page(S_DAMAGE_TAKEN, P_ABILITIES)),
                    13 => menu.push(self.pick_page(S_HEIGHT, P_ABILITIES)),
                    14 => menu.push(Self::ped_flags_page(g)),
                    _ => {}
                }
            }
            Event::Toggled { page: P_ABILITIES, row, on: v } => {
                let row = ABILITIES_ORDER.get(row).copied().unwrap_or(usize::MAX);
                let me = g.player()?;
                match row {
                    0 => set_on(T_SUPER_JUMP, v),
                    1 => set_on(T_EXPLOSIVE_AMMO, v),
                    2 => set_on(T_FIRE_AMMO, v),
                    3 => set_on(T_EXPLOSIVE_MELEE, v),
                    4 => {
                        set_on(T_INVISIBLE, v);
                        if v {
                            me.set_alpha(0)?;
                        } else {
                            me.reset_alpha()?;
                        }
                    }
                    5 => {
                        set_on(T_IGNORED, v);
                        let _ = me.set_ignored_by_police(v);
                        for f in [7, 57, 96, 97, 113, 193] {
                            let _ = me.set_config_flag(f, v);
                        }
                    }
                    6 => {
                        set_on(T_SEATBELT, v);
                        for (f, x) in [(3, v), (21, !v), (37, !v), (90, v), (125, v), (32, !v)] {
                            let _ = me.set_config_flag(f, x);
                        }
                    }
                    7 => set_on(T_AUTO_CLEAN, v),
                    _ => {}
                }
            }
            Event::Toggled { page: P_PED_FLAGS, row, on: v } => {
                if let Some(&(_, _, flag, inverted)) = PED_FLAGS.get(row) {
                    g.player()?.set_config_flag(flag, v != inverted)?;
                    if flag == 211 {
                        let _ = g.player()?.set_config_flag(213, v != inverted);
                    }
                }
            }
            Event::Selected { page: P_ANIMS, row } => self.anims_action(g, menu, row)?,
            Event::Toggled { page: P_ANIMS, row, on: v } => match row {
                1 => set_on(T_ANIM_UPPER, v),
                2 => set_on(T_ANIM_HOLD, v),
                3 => set_on(T_ANIM_NPC, v),
                _ => {}
            },
            Event::Selected { page: P_ANIM_LIST, row } => {
                if let Some(&i) = self.anims.get(row) {
                    let (_, _, dict, clip, looped, upper) = md::ANIMS[i];
                    let a = PlayAnim::new(dict, clip, looped, upper || on(T_ANIM_UPPER), on(T_ANIM_HOLD));
                    play_on(g, &self.shared, a)?;
                }
            }
            Event::Selected { page: P_CLOTHING, row: 0 } => menu.push(self.pick_page(S_GENDER, P_CLOTHING)),
            // The trainer's own wardrobe, and putting a piece on, are the trainer's.
            Event::Selected { page: P_CLOTHING, row: CLOTHING_SEEN_ROW } | Event::Selected { page: P_CLOTHING_LIST, .. } => return Ok(false),
            Event::Selected { page: P_CLOTHING, row } => {
                self.slot = (row - 1).min(md::SLOTS.len() - 1);
                let rows = self.clothing_rows("");
                menu.push(Page::new(P_CLOTHING_LIST, md::SLOTS[self.slot], rows).with_search());
            }
            Event::Search { page: P_CLOTHING_LIST, ref text } => {
                let rows = self.clothing_rows(text);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(rows);
                }
            }
            Event::Selected { page: P_TATTOOS, row } => {
                self.zone = row.min(md::ZONES.len() - 1);
                let rows = self.tattoo_rows("");
                menu.push(Page::new(P_TATTOO_LIST, md::ZONES[self.zone], rows).with_search());
            }
            Event::Search { page: P_TATTOO_LIST, ref text } => {
                let rows = self.tattoo_rows(text);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(rows);
                }
            }
            Event::Selected { page: P_TATTOO_LIST, row } => {
                if let Some(&i) = self.tattoos.get(row) {
                    let t = &md::TATTOOS[i];
                    crate::wear(g, zrox::appearance::Item { hash: t.0, variant: 0 }, None)?;
                    say(g, &format!("Tattoo: {}", t.4));
                }
            }
            Event::Search { page: P_OUTFITS, ref text } => {
                let rows = self.outfit_rows(g, text);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(rows);
                }
            }
            Event::Selected { page: P_OUTFITS, row } => {
                if let Some(&i) = self.outfits.get(row) {
                    let (hash, _, name) = md::OUTFITS[i];
                    if !g.player()?.wear_outfit(hash)? {
                        return Err(Error::Refused("the game has no such outfit for this character"));
                    }
                    zrox::log!("outfit: ready-made {hash:08x} ({name})");
                    say(g, &format!("Outfit: {name}"));
                }
            }
            Event::Selected { page: P_INVENTORY, row: 0 } => menu.push(self.pick_page(S_QUANTITY, P_INVENTORY)),
            Event::Selected { page: P_INVENTORY, row } => {
                self.inv_cat = (row - 1).min(md::ITEM_CATEGORIES.len() - 1);
                let p = self.inv_list_page();
                menu.push(p);
            }
            Event::Selected { page: P_INV_LIST, row } => {
                if let Some(&i) = self.inv.get(row) {
                    let (hash, _, name, _, _) = md::ITEMS[i];
                    let n = val(S_QUANTITY) as u32;
                    g.player()?.give_item(zrox::Item::from_hash(hash), n)?;
                    say(g, &format!("Gave {n} x {name}"));
                }
            }

            // Vehicle.
            Event::Selected { page: P_VEH_TOOLS, row } => {
                let row = VEH_TOOLS_ORDER.get(row).copied().unwrap_or(usize::MAX);
                self.vehicle_action(g, menu, row)?
            }
            Event::Toggled { page: P_VEH_TOOLS, row, on: v } => {
                let row = VEH_TOOLS_ORDER.get(row).copied().unwrap_or(usize::MAX);
                let t = [usize::MAX, T_VEH_INVISIBLE, T_VEH_FREEZE, T_AUTO_FLIP, T_AUTO_REPAIR, T_BULLETPROOF_TYRES, T_LOW_GRIP, usize::MAX, T_INFINITE_FUEL, usize::MAX, T_FLY];
                if let Some(&t) = t.get(row).filter(|t| **t != usize::MAX) {
                    set_on(t, v);
                    let me = g.player()?;
                    let veh = me.vehicle()?;
                    if let Some(veh) = veh {
                        match t {
                            T_VEH_INVISIBLE => {
                                if v {
                                    veh.entity().set_alpha(0)?
                                } else {
                                    veh.entity().reset_alpha()?
                                }
                            }
                            T_VEH_FREEZE => veh.entity().freeze(v)?,
                            T_BULLETPROOF_TYRES => veh.set_tyres_can_burst(!v)?,
                            T_LOW_GRIP => {
                                veh.set_low_grip(v)?;
                            }
                            _ => {}
                        }
                    }
                }
            }
            Event::Selected { page: P_DOORS, row } => {
                with_vehicle(g, |v| {
                    match row {
                        0 => Door::ALL.iter().try_for_each(|d| v.door(*d, true, false))?,
                        1 => Door::ALL.iter().try_for_each(|d| v.door(*d, false, false))?,
                        2 => Door::ALL.iter().try_for_each(|d| v.break_door(*d))?,
                        r => {
                            let d = Door::ALL[((r - 3) / 2).min(5)];
                            v.door(d, (r - 3) % 2 == 0, false)?;
                        }
                    }
                    Ok(())
                })?;
            }
            Event::Toggled { page: P_LOOKS, row, on: v } => {
                let t = [T_HEADLIGHTS, T_HIGH_BEAMS, T_SIREN, T_NEON, usize::MAX, T_RAINBOW_NEON, usize::MAX, T_RAINBOW_PAINT];
                if let Some(&t) = t.get(row).filter(|t| **t != usize::MAX) {
                    set_on(t, v);
                    with_vehicle(g, |veh| {
                        match t {
                            T_HEADLIGHTS => {
                                veh.set_headlights(false, v)?;
                            }
                            T_HIGH_BEAMS => {
                                veh.set_headlights(true, v)?;
                            }
                            T_SIREN => {
                                veh.set_siren(v)?;
                            }
                            T_NEON => {
                                veh.set_neon([v; 4])?;
                            }
                            T_RAINBOW_NEON if v => {
                                set_on(T_NEON, true);
                                veh.set_neon([true; 4])?;
                            }
                            _ => {}
                        }
                        Ok(())
                    })?;
                }
            }
            Event::Selected { page: P_LOOKS, row } => match row {
                4 => {
                    self.pick_parent = 1;
                    menu.push(Self::colours_page(true));
                }
                6 => {
                    self.pick_parent = 0;
                    menu.push(Self::colours_page(false));
                }
                8 => menu.push(self.pick_page(S_WINDOW_TINT, P_LOOKS)),
                9 => menu.push(self.pick_page(S_DIRT, P_LOOKS)),
                10 => {
                    with_vehicle(g, |v| v.wash().map(|_| ()))?;
                    say(g, "Washed");
                }
                _ => {}
            },
            Event::Selected { page: P_COLOURS, row } => {
                if let Some(&(name, (r, gr, b))) = COLOURS.get(row) {
                    let neon = self.pick_parent == 1;
                    with_vehicle(g, |v| {
                        if neon {
                            set_on(T_NEON, true);
                            set_on(T_RAINBOW_NEON, false);
                            v.set_neon([true; 4])?;
                            v.set_neon_colour(r, gr, b)?;
                        } else {
                            set_on(T_RAINBOW_PAINT, false);
                            v.set_tint(r, gr, b)?;
                        }
                        Ok(())
                    })?;
                    say(g, name);
                }
            }
            Event::Selected { page: P_AUTOPILOT, row } => {
                let me = g.player()?;
                match row {
                    0 => {
                        let (x, y) = g.waypoint().ok_or(Error::Refused("place a waypoint on the map first"))?;
                        with_vehicle(g, |v| me.drive_to(v, Vec3::new(x, y, me.position()?.z), val(S_AUTOPILOT_SPEED), zrox::DrivingStyle::NORMAL, 10.0))?;
                        say(g, "Autopilot: driving to the waypoint");
                    }
                    1 => {
                        with_vehicle(g, |v| me.cruise(v, val(S_AUTOPILOT_SPEED), zrox::DrivingStyle::NORMAL))?;
                        say(g, "Autopilot: cruising");
                    }
                    2 => {
                        me.clear_tasks()?;
                        say(g, "Autopilot off");
                    }
                    _ => menu.push(self.pick_page(S_AUTOPILOT_SPEED, P_AUTOPILOT)),
                }
            }
            Event::Selected { page: P_STUNTS, row } => {
                with_vehicle(g, |v| {
                    let e = v.entity();
                    let [right, fwd, _] = e.basis()?;
                    let vel = e.velocity().unwrap_or_default();
                    let new = match row {
                        0 => vel + Vec3::new(0.0, 0.0, 10.5),
                        1 => fwd * -26.0,
                        2 => vel + Vec3::new(0.0, 0.0, 22.0),
                        3 => vel + right * 12.0 + Vec3::new(0.0, 0.0, 9.0),
                        4 => Vec3::new(0.0, 0.0, 0.0),
                        _ => return Ok(()),
                    };
                    e.set_velocity(new)
                })?;
            }
            Event::Toggled { page: P_STUNTS, row: 5, on: v } => set_on(T_HORN_BOOST, v),

            // World.
            Event::Selected { page: P_WORLD_MORE, row } => {
                const ORDER: [usize; 9] = [S_HOUR, S_CLOCK_SPEED, S_GAME_SPEED, S_GRAVITY, S_TRAFFIC, S_RAIN, S_SNOW, S_WATER, S_WAVES];
                match ORDER.get(row) {
                    Some(&i) => menu.push(self.pick_page(i, P_WORLD_MORE)),
                    None => g.lightning_flash(),
                }
            }
            Event::Selected { page: P_CHAOS, row } => self.chaos_action(g, row)?,
            Event::Toggled { page: P_CHAOS, row, on: v } => match row {
                9 => set_on(T_METEORS, v),
                10 => set_on(T_FORCEFIELD, v),
                _ => {}
            },

            // Camera.
            // The free camera takes the view from Drift mode while it is on (Drift mode waits).
            Event::Toggled { page: P_FREECAM, row: 0, on: v } => set_on(T_FREECAM, v),
            Event::Toggled { page: P_FREECAM, row: 4, on: v } => {
                set_on(T_FREECAM_SLOW, v);
                if !v {
                    let _ = apply_setting(g, S_GAME_SPEED);
                }
            }
            Event::Toggled { page: P_FREECAM, row: 8, on: v } => set_on(T_DOLLY_LOOP, v),
            Event::Selected { page: P_FREECAM, row } => match row {
                1 => menu.push(self.pick_page(S_CAM_SPEED, P_FREECAM)),
                2 => menu.push(self.pick_page(S_CAM_FOV, P_FREECAM)),
                3 => menu.push(self.pick_page(S_CAM_ROLL, P_FREECAM)),
                5 => {
                    if !on(T_FREECAM) {
                        return Err(Error::Refused("switch the free camera on first"));
                    }
                    self.shared.borrow_mut().to_camera = true;
                }
                6 => {
                    let id = FREECAM_ID.load(Relaxed);
                    if id == u32::MAX {
                        return Err(Error::Refused("switch the free camera on, fly to the spot, then add it"));
                    }
                    let view = Camera::from_id(id as i32).view()?;
                    let n = {
                        let mut s = self.shared.borrow_mut();
                        s.keyframes.push(view);
                        s.keyframes.len()
                    };
                    say(g, &format!("Keyframe {n} added"));
                }
                7 => {
                    if self.shared.borrow().keyframes.len() < 2 {
                        return Err(Error::Refused("add at least 2 keyframes first"));
                    }
                    if !on(T_FREECAM) {
                        return Err(Error::Refused("switch the free camera on first"));
                    }
                    self.shared.borrow_mut().dolly = Some((0, 0));
                    say(g, "Dolly: playing (close the menu to watch)");
                }
                9 => menu.push(self.pick_page(S_DOLLY_SECONDS, P_FREECAM)),
                10 => {
                    let mut s = self.shared.borrow_mut();
                    s.keyframes.clear();
                    s.dolly = None;
                }
                _ => {}
            },
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn peds_action(&mut self, g: &Game<'_>, menu: &mut Menu, row: usize) -> Result<()> {
        let guards: Vec<ScriptHandle> = self.shared.borrow().bodyguards.clone();
        let each_guard = |f: &dyn Fn(&zrox::Ped<'_>)| {
            for h in &guards {
                if let Some(p) = g.ped_from_handle(*h) {
                    f(&p);
                }
            }
        };
        match row {
            0 => menu.push(Self::ped_cats_page()),
            1 => menu.push(self.pick_page(S_ROLE, P_PEDS)),
            2 => {
                let me = g.player()?;
                let ws: Vec<zrox::WeaponModel> =
                    g.weapons().into_iter().filter(|w| me.can_take_weapon(w.weapon).unwrap_or(false) || me.has_weapon(w.weapon).unwrap_or(false)).collect();
                self.squad_weapons = ws.iter().map(|w| w.weapon).collect();
                menu.push(Page::new(P_SQUAD_WEAPON, "Squad weapon", ws.iter().map(|w| Row::action(w.label()).detail(w.group.clone())).collect()));
            }
            4 => {
                let model = g.player()?.model()?;
                spawn_role(g, &self.shared, model, 0, self.squad_weapon)?;
                say(g, "Your clone has your back");
            }
            5 => {
                let attackers: Vec<ScriptHandle> = self.shared.borrow().attackers.clone();
                let target = attackers.iter().find_map(|h| g.ped_from_handle(*h).filter(|p| !p.death_state().map(|d| d.is_dead()).unwrap_or(true)));
                each_guard(&|p| {
                    let _ = match &target {
                        Some(t) => p.fight(t),
                        None => p.fight_nearby(p.position().unwrap_or_default(), 60.0),
                    };
                });
            }
            6 => restart_squad(g, &self.shared),
            7 => {
                if let Some(t) = self.shared.borrow_mut().squad.take() {
                    g.cancel(t);
                }
                each_guard(&|p| {
                    let _ = p.stand_still(None);
                });
            }
            8 => {
                if let Some(t) = self.shared.borrow_mut().squad.take() {
                    g.cancel(t);
                }
                each_guard(&|p| {
                    let _ = p.hands_up(-1);
                });
            }
            9 => {
                let w = self.squad_weapon;
                each_guard(&|p| {
                    let _ = arm(g, p, w);
                });
            }
            10 | 11 => {
                let list = {
                    let mut s = self.shared.borrow_mut();
                    if row == 10 {
                        if let Some(t) = s.squad.take() {
                            g.cancel(t);
                        }
                        core::mem::take(&mut s.bodyguards)
                    } else {
                        core::mem::take(&mut s.attackers)
                    }
                };
                for h in list {
                    if let Some(p) = g.ped_from_handle(h) {
                        if p.entity().delete().is_err() {
                            for k in zrox::DamageType::all() {
                                let _ = p.set_damage_multiplier(k, 1.0);
                            }
                            let _ = p.kill();
                        }
                    }
                }
            }
            12 | 14 => {
                let p = others(g, 40.0, &guards).into_iter().next().ok_or(Error::Refused("nobody within 40 m"))?;
                if row == 12 {
                    arm(g, &p, self.squad_weapon)?;
                } else {
                    p.remove_all_weapons()?;
                }
            }
            13 | 15 => {
                let list = others(g, 30.0, &guards);
                for p in list.iter().take(16) {
                    let _ = if row == 13 { arm(g, p, self.squad_weapon) } else { p.remove_all_weapons().map(|_| ()) };
                }
                say(g, &format!("{} people", list.len().min(16)));
            }
            16 => {
                for p in others(g, 45.0, &guards) {
                    let at = p.position().unwrap_or_default();
                    let _ = p.fight_nearby(at, 30.0);
                }
                say(g, "Riot!");
            }
            17 => {
                for p in others(g, 45.0, &guards) {
                    let _ = p.hands_up(-1);
                }
            }
            18 | 19 => {
                for p in others(g, 60.0, &guards) {
                    let _ = p.entity().freeze(row == 18);
                }
            }
            20 => {
                for p in others(g, 40.0, &guards) {
                    let _ = p.set_velocity(Vec3::new(0.0, 0.0, 14.0));
                }
            }
            21 => {
                let mut n = 0;
                for p in others(g, 80.0, &guards) {
                    if p.entity().delete().is_ok() {
                        n += 1;
                    }
                }
                say(g, &format!("Removed {n} people"));
            }
            _ => {}
        }
        Ok(())
    }

    fn anims_action(&mut self, g: &Game<'_>, menu: &mut Menu, row: usize) -> Result<()> {
        const FIRST_CAT: usize = 11;
        if row >= FIRST_CAT {
            self.anim_cat = (row - FIRST_CAT).min(md::ANIM_CATEGORIES.len() - 1);
            self.anims = (0..md::ANIMS.len()).filter(|&i| md::ANIMS[i].0 as usize == self.anim_cat).collect();
            let rows = self.anims.iter().map(|&i| Row::action(md::ANIMS[i].1).detail(if md::ANIMS[i].4 { "loop" } else { "" })).collect();
            menu.push(Page::new(P_ANIM_LIST, md::ANIM_CATEGORIES[self.anim_cat], rows));
            return Ok(());
        }
        let ped = target_ped(g)?;
        match row {
            0 => {
                self.shared.borrow_mut().anim = None;
                ped.stop_now()?;
                ped.set_stance(Stance::Standing)?;
            }
            4 => {
                ped.hands_up(-1)?;
            }
            5 => {
                ped.cower(10_000)?;
            }
            6 => ped.set_stance(Stance::Crouch)?,
            7 => ped.set_stance(Stance::LowStealth)?,
            8 => ped.set_stance(Stance::Alert)?,
            9 => ped.set_stance(Stance::Prone)?,
            10 => {
                if !ped.use_nearest_scenario(25.0)? {
                    return Err(Error::Refused("nothing to use nearby"));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn vehicle_action(&mut self, g: &Game<'_>, menu: &mut Menu, row: usize) -> Result<()> {
        let me = g.player()?;
        match row {
            0 => {
                let v = me.vehicle()?.ok_or(Error::Refused("get in a vehicle first"))?;
                let e = v.entity();
                let [right, _, _] = e.basis()?;
                let beside = e.position()? + right * -3.0;
                let h = v.handle()?;
                // Out of it first (the game won't delete the vehicle the player sits in): the game's
                // own get-out (its instant warp-out crashed the game); deleted once the player is out.
                me.leave_vehicle(&v)?;
                let inside = move |g: &Game<'_>| g.player().ok().and_then(|me| me.vehicle().ok().flatten().and_then(|v| v.handle().ok())) == Some(h);
                g.when(
                    8000,
                    move |g| !inside(g),
                    move |g, out| {
                        if out {
                            if let Ok(me) = g.player() {
                                let _ = me.teleport(beside);
                            }
                        }
                        if !out {
                            say(g, "Couldn't get you out of the vehicle to delete it");
                            return Ok(());
                        }
                        if let Some(v) = g.vehicle_from_handle(h) {
                            match v.entity().delete() {
                                Ok(()) => say(g, "Vehicle deleted"),
                                Err(e) => {
                                    zrox::log!("delete vehicle: {e}");
                                    say(g, "The game wouldn't delete this vehicle");
                                }
                            }
                        }
                        Ok(())
                    },
                );
            }
            7 => menu.push(self.pick_page(S_GRIP, P_VEH_TOOLS)),
            9 => {
                if !with_vehicle(g, |v| v.refuel())? {
                    return Err(Error::Refused("this vehicle has no fuel tank"));
                }
                say(g, "Tank filled");
            }
            11 => {
                let v = g
                    .nearby_vehicles(80.0)?
                    .into_iter()
                    .find(|v| me.vehicle().ok().flatten().map(|m| m.address()) != Some(v.address()) && v.door_count().unwrap_or(0) > 0)
                    .ok_or(Error::Refused("no car within 80 m"))?;
                if let Ok(Some(d)) = v.driver() {
                    let _ = d.entity().delete().or_else(|_| d.teleport(d.position()? + Vec3::new(0.0, 0.0, 0.0) + Vec3::new(3.0, 3.0, 0.0)));
                }
                me.put_in_vehicle(&v, zrox::Seat::Driver)?;
            }
            12 | 13 => {
                let Some((_, Some(e))) = aimed(g, 250.0)? else { return Err(Error::Refused("aim at a vehicle")) };
                if e.kind() != EntityKind::Vehicle {
                    return Err(Error::Refused("that isn't a vehicle"));
                }
                if row == 12 {
                    e.set_velocity(e.velocity().unwrap_or_default() + Vec3::new(0.0, 0.0, 24.0))?;
                } else {
                    explode(g, e.position()?, 7);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn chaos_action(&mut self, g: &Game<'_>, row: usize) -> Result<()> {
        let me = g.player()?;
        let mine = me.vehicle()?.map(|v| v.address());
        let cars = |r: f32| -> Vec<zrox::Vehicle<'_>> { g.nearby_vehicles(r).unwrap_or_default().into_iter().filter(|v| Some(v.address()) != mine).collect() };
        match row {
            0 => {
                for v in cars(65.0) {
                    if let Ok(p) = v.position() {
                        explode(g, p, 7);
                    }
                }
            }
            1 => {
                for v in cars(60.0) {
                    let _ = v.set_velocity(Vec3::new(0.0, 0.0, 18.0));
                }
            }
            2 | 3 => {
                for v in cars(60.0) {
                    let _ = v.entity().freeze(row == 2);
                }
            }
            4 => {
                let mut n = 0;
                for v in cars(80.0) {
                    if v.entity().delete().is_ok() {
                        n += 1;
                    }
                }
                say(g, &format!("Removed {n} vehicles"));
            }
            5 => {
                let mut n = 0;
                for o in g.nearby_objects(50.0)? {
                    if o.entity().delete().is_ok() {
                        n += 1;
                    }
                }
                say(g, &format!("Removed {n} props"));
            }
            6 => {
                let Some((at, _)) = aimed(g, 400.0)? else { return Err(Error::Refused("aim at the ground")) };
                for i in 0..5u64 {
                    g.after(i * 180, move |g| {
                        explode(g, at + Vec3::new(0.0, 0.0, (4 - i) as f32 * 8.0), if i == 4 { 33 } else { 4 });
                        Ok(())
                    });
                }
            }
            7 => {
                let c = me.position()?;
                for k in 0..8 {
                    let a = k as f32 * core::f32::consts::PI / 4.0;
                    explode(g, c + Vec3::new(libm::cosf(a) * 12.0, libm::sinf(a) * 12.0, 0.0), 13);
                }
                push_away(g, c, 44.0, 25.0, mine);
            }
            8 => {
                let c = me.position()?;
                for i in 0..6u64 {
                    g.after(i * 400, move |g| {
                        explode(g, c + Vec3::new((i as f32 - 2.5) * 6.0, 8.0, 18.0 + i as f32 * 3.0), 21);
                        Ok(())
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// The screen filter's variables now: the chosen filter's, then the adjustments over them.
fn filter_vars() -> Vec<(&'static str, f32)> {
    let mut vars: Vec<(&'static str, f32)> = FILTERS.get(val(S_FILTER) as usize).map(|f| f.1.to_vec()).unwrap_or_default();
    let mut put = |k: &'static str, v: f32| {
        vars.retain(|(n, _)| *n != k);
        vars.push((k, v));
    };
    let exposure = val(S_EXPOSURE);
    if exposure != 0.0 {
        let base = FILTERS.get(val(S_FILTER) as usize).and_then(|f| f.1.iter().find(|(n, _)| *n == "postfx_exposure")).map_or(0.0, |x| x.1);
        put("postfx_exposure", base + exposure);
    }
    let sat = val(S_SATURATION);
    // The game's `postfx_desaturation` is how much colour is kept: 1 full colour, 0 black & white.
    if sat < 0.0 {
        put("postfx_desaturation", 1.0 + sat);
    } else if sat > 0.0 {
        put("postfx_vibrancy_amount", sat);
    }
    let contrast = val(S_CONTRAST);
    if (contrast - 1.0).abs() > 1e-3 {
        put("postfx_local_exposure_dt_contrast", contrast);
    }
    vars
}

/// Builds and loads the screen filter as it is set now, and shows it (or takes it off).
fn apply_filter(g: &Game<'_>, shared: &Rc<RefCell<Shared>>) -> Result<()> {
    let mut s = shared.borrow_mut();
    s.filter_dirty = false;
    let vars = filter_vars();
    if let Some((file, _)) = s.filter.take() {
        g.clear_timecycle_modifier();
        g.unload_data_file(file);
    }
    FILTER_ON.store(false, Relaxed);
    if vars.is_empty() {
        return Ok(());
    }
    s.filter_gen += 1;
    let name = format!("vitrainer_filter_{}", s.filter_gen);
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<timecycle_modifier_data version=\"1.000000\">\n  <modifier name=\"{name}\" description=\"\" groupApplyTag=\"final\" localApplyIndex=\"0\" userFlags=\"0\">\n"
    );
    for (k, v) in &vars {
        xml.push_str(&format!("    <{k}>{v:.6} 0.000000</{k}>\n"));
    }
    xml.push_str("  </modifier>\n</timecycle_modifier_data>\n");
    // The game reads the file in place, so it has to stay: each filter made is kept (a few KB).
    let bytes: &'static [u8] = xml.into_bytes().leak();
    let file = g.load_data_bytes(zrox::DataFileKind::TimecycleModifiers, &format!("{name}.xml"), bytes)?;
    g.set_timecycle_modifier(&name)?;
    let _ = g.set_timecycle_modifier_strength(val(S_FILTER_STRENGTH));
    zrox::log!("filter: {} ({} setting(s))", choice_name(S_FILTER), vars.len());
    s.filter = Some((file, name));
    FILTER_ON.store(true, Relaxed);
    Ok(())
}

/// Throws everything within `radius` of `c` away from it.
fn push_away(g: &Game<'_>, c: Vec3, radius: f32, speed: f32, mine: Option<usize>) {
    let away = |p: Vec3| {
        let d = p - c;
        let l = libm::sqrtf(d.x * d.x + d.y * d.y).max(0.5);
        Vec3::new(d.x / l * speed, d.y / l * speed, speed * 0.5)
    };
    let me = g.player().ok().map(|m| m.address());
    for p in g.nearby_peds(radius).unwrap_or_default() {
        if Some(p.address()) != me {
            if let Ok(pos) = p.position() {
                let _ = p.set_velocity(away(pos));
            }
        }
    }
    for v in g.nearby_vehicles(radius).unwrap_or_default() {
        if Some(v.address()) != mine {
            if let Ok(pos) = v.position() {
                let _ = v.set_velocity(away(pos));
            }
        }
    }
}

// -------------------------------------------------------------------------------------------------
// The per-frame watch: everything that has to happen every frame or every so often.

struct Watch {
    last_ms: u64,
    cam: Option<Camera>,
    yaw: f32,
    pitch: f32,
    pos: Vec3,
    frozen: Vec<ScriptHandle>,
    held: Option<ScriptHandle>,
    last_shot: u64,
    hue: f32,
    every_ms: u64,
    meteor_ms: u64,
    waypoint: Option<(i32, i32)>,
    view_cam: Option<(Camera, usize, u8)>,
    slowed: bool,
    detail: bool,
    one_hit_ms: u64,
    /// Where you were left while the free camera flies.
    anchor: Option<Vec3>,
    filter_ms: u64,
}

impl Extras {
    /// Starts the per-frame watch (once).
    fn start(&mut self, g: &Game<'_>) {
        if self.started {
            return;
        }
        self.started = true;
        let shared = self.shared.clone();
        // A filter saved from before is built on the first tick.
        shared.borrow_mut().filter_dirty = val(S_FILTER) != 0.0 || val(S_EXPOSURE) != 0.0 || val(S_SATURATION) != 0.0 || (val(S_CONTRAST) - 1.0).abs() > 1e-3;
        let mut w = Watch {
            last_ms: 0,
            cam: None,
            yaw: 0.0,
            pitch: 0.0,
            pos: Vec3::new(0.0, 0.0, 0.0),
            frozen: Vec::new(),
            held: None,
            last_shot: 0,
            hue: 0.0,
            every_ms: 0,
            meteor_ms: 0,
            waypoint: None,
            view_cam: None,
            slowed: false,
            detail: false,
            one_hit_ms: 0,
            anchor: None,
            filter_ms: 0,
        };
        let mut warned = false;
        g.every(0, move |g| {
            if let Err(e) = w.step(g, &shared) {
                if !warned {
                    warned = true;
                    zrox::log!("extras: a frame was skipped ({e}); carrying on");
                }
            }
            Ok(Flow::Continue)
        });
    }
}

impl Watch {
    fn step(&mut self, g: &Game<'_>, shared: &Rc<RefCell<Shared>>) -> Result<()> {
        let now = g.now_ms();
        let dt = if self.last_ms == 0 { 0.0 } else { ((now - self.last_ms) as f32 / 1000.0).min(0.25) };
        self.last_ms = now;
        let menu_open = zrox::menu::is_open();
        let me = g.player()?;

        // Player frame flags.
        let mut flags = 0u8;
        for (t, bit) in [(T_EXPLOSIVE_AMMO, 1u8), (T_FIRE_AMMO, 2), (T_EXPLOSIVE_MELEE, 4), (T_SUPER_JUMP, 8)] {
            if on(t) {
                flags |= bit;
            }
        }
        if flags != 0 {
            let _ = me.set_player_frame_flags(flags);
        }
        let detail = val(S_DETAIL);
        if (detail - 1.0).abs() > 1e-3 {
            g.set_detail_scale_this_frame(detail);
            self.detail = true;
        }

        // A waiting animation.
        let pending = shared.borrow().anim;
        if let Some((h, a, deadline)) = pending {
            match g.ped_from_handle(h) {
                Some(p) if now < deadline => {
                    if p.play_anim(&a).unwrap_or(false) {
                        shared.borrow_mut().anim = None;
                    }
                }
                _ => {
                    shared.borrow_mut().anim = None;
                }
            }
        }

        // Weapons.
        if on(T_NO_RELOAD) {
            if let Ok(Some(wp)) = me.weapon_in_hand() {
                let _ = me.fill_clip(wp);
            }
        }
        if !menu_open {
            self.guns(g, &me, now)?;
        }

        // Slower jobs, ten times a second.
        if now >= self.every_ms {
            self.every_ms = now + 100;
            self.tenth(g, &me, now, dt.max(0.1), shared)?;
        }

        // Vehicle flight and boosts.
        if let Ok(Some(v)) = me.vehicle() {
            if !menu_open {
                let e = v.entity();
                if on(T_FLY) {
                    let (_, dir) = aim(g);
                    let gas = controls::value(g, controls::VEH_ACCELERATE);
                    let fast = if controls::pressed(g, controls::SPRINT) { 3.0 } else { 1.0 };
                    let vel = if gas > 0.05 { dir * (40.0 * gas * fast) } else { e.velocity().unwrap_or_default() * 0.9 };
                    let _ = e.set_velocity(Vec3::new(vel.x, vel.y, vel.z.max(if gas > 0.05 { vel.z } else { 0.0 })));
                    let _ = e.set_heading(zrox::heading_of(dir));
                }
                if on(T_HORN_BOOST) && controls::pressed(g, HORN) {
                    if let Ok([_, fwd, _]) = e.basis() {
                        let vel = e.velocity().unwrap_or_default();
                        let _ = e.set_velocity(vel + fwd * (30.0 * dt));
                    }
                }
            }
        }

        self.free_camera(g, &me, dt, menu_open, shared)?;
        self.camera_view(g, &me)?;
        Ok(())
    }

    /// Ten times a second: auto-repair, flips, fuel, rainbow, meteors, the force field, waypoint.
    fn tenth(&mut self, g: &Game<'_>, me: &zrox::Player<'_>, now: u64, dt: f32, shared: &Rc<RefCell<Shared>>) -> Result<()> {
        // The screen filter: build it when it changed (or at the start), and put it back when the
        // game showed one of its own instead (a cutscene, a phone call).
        if shared.borrow().filter_dirty {
            if let Err(e) = apply_filter(g, shared) {
                zrox::log!("filter: couldn't load it ({e})");
            }
        } else if now >= self.filter_ms {
            self.filter_ms = now + 1000;
            let name = shared.borrow().filter.as_ref().map(|(_, n)| n.clone());
            if let Some(name) = name {
                if g.timecycle_modifier_index() != g.timecycle_modifier_index_of(&name) {
                    let _ = g.set_timecycle_modifier(&name);
                    let _ = g.set_timecycle_modifier_strength(val(S_FILTER_STRENGTH));
                }
            }
        }
        if on(T_AUTO_CLEAN) {
            let _ = me.clean();
        }
        if on(T_AUTO_WAYPOINT) {
            let wp = g.waypoint().map(|(x, y)| (x as i32, y as i32));
            if wp.is_some() && wp != self.waypoint && self.waypoint.is_some() {
                let _ = me.teleport_to_waypoint();
            }
            self.waypoint = wp.or(Some((i32::MIN, i32::MIN)));
        } else {
            self.waypoint = None;
        }
        if on(T_ONE_HIT) && now >= self.one_hit_ms {
            self.one_hit_ms = now + 1000;
            for p in others(g, 120.0, &[]) {
                let _ = p.set_damage_multiplier(zrox::DamageType::BULLET, 100.0);
                let _ = p.set_damage_multiplier(zrox::DamageType::MELEE, 100.0);
            }
        }
        if let Ok(Some(v)) = me.vehicle() {
            let e = v.entity();
            if on(T_AUTO_REPAIR) {
                let (hp, max) = e.health().unwrap_or((1.0, 1.0));
                if hp < max {
                    let _ = v.repair();
                }
            }
            if on(T_AUTO_FLIP) {
                if let Ok([_, _, up]) = e.basis() {
                    if up.z < 0.2 && e.speed().unwrap_or(0.0) < 3.0 {
                        let _ = v.flip_upright();
                    }
                }
            }
            if on(T_INFINITE_FUEL) {
                let _ = v.refuel();
            }
            if on(T_RAINBOW_PAINT) || on(T_RAINBOW_NEON) {
                self.hue += dt * 0.25;
                let (r, gr, b) = hsv(self.hue);
                if on(T_RAINBOW_PAINT) {
                    let _ = v.set_tint(r, gr, b);
                }
                if on(T_RAINBOW_NEON) {
                    let _ = v.set_neon_colour(r, gr, b);
                }
            }
            if on(T_VEH_FREEZE) {
                let _ = e.freeze(true);
            }
        }
        if on(T_METEORS) && now >= self.meteor_ms {
            self.meteor_ms = now + 700;
            let c = me.position()?;
            let a = (now % 6283) as f32 / 1000.0;
            let r = 15.0 + (now % 30) as f32;
            explode(g, c + Vec3::new(libm::cosf(a) * r, libm::sinf(a) * r, 0.0), 4);
        }
        if on(T_FORCEFIELD) {
            let mine = me.vehicle()?.map(|v| v.address());
            push_away(g, me.position()?, 8.0, 12.0, mine);
        }
        Ok(())
    }

    /// Fun guns and the gravity gun.
    fn guns(&mut self, g: &Game<'_>, me: &zrox::Player<'_>, now: u64) -> Result<()> {
        let aiming = controls::pressed(g, controls::AIM);
        let fired = controls::pressed(g, controls::ATTACK) && now >= self.last_shot + 300;
        // The gravity gun: one pull of the trigger grabs, the next throws (holding it does nothing more).
        if on(T_GRAVITY_GUN) {
            let fired = controls::just_pressed(g, controls::ATTACK) && now >= self.last_shot + 200;
            if let Some(h) = self.held {
                let e = g.entity_from_handle(h);
                match e {
                    Ok(e) if aiming => {
                        let (from, dir) = aim(g);
                        if fired {
                            self.last_shot = now;
                            let _ = e.set_velocity(dir * val(S_LAUNCH_FORCE));
                            self.held = None;
                        } else {
                            let _ = e.set_position(from + dir * val(S_HOLD_DISTANCE));
                            let _ = e.set_velocity(Vec3::new(0.0, 0.0, 0.0));
                        }
                    }
                    _ => self.held = None,
                }
                return Ok(());
            }
            if aiming && fired {
                self.last_shot = now;
                if let Some((_, Some(e))) = aimed(g, 120.0)? {
                    if e.kind() != EntityKind::Building {
                        self.held = e.handle().ok();
                    }
                }
                return Ok(());
            }
        }
        if !on(T_FUN_GUN) || !aiming || !fired {
            return Ok(());
        }
        self.last_shot = now;
        let gun = val(S_GUN) as u32;
        let kind = val(S_EXPLOSION) as u32;
        let (from, dir) = aim(g);
        if gun == 6 {
            // The vehicle launcher: a copy of the nearest vehicle model, fired nose first.
            let model = crate::nearest_vehicle_model(g)?;
            let at = from + dir * 6.5;
            let force = val(S_LAUNCH_FORCE);
            let _ = g.request_model(model);
            g.when(
                3000,
                move |g| g.is_model_loaded(model).unwrap_or(false),
                move |g, ok| {
                    if ok {
                        let v = g.spawn_vehicle(model, at, zrox::heading_of(dir))?;
                        let _ = v.entity().set_velocity(dir * force);
                    }
                    Ok(())
                },
            );
            return Ok(());
        }
        let Some((at, hit)) = aimed(g, 300.0)? else { return Ok(()) };
        match gun {
            0 => explode(g, at, kind),
            1 => warp(g, at + Vec3::new(0.0, 0.0, 0.5), None)?,
            2 => g.start_fire(at)?,
            3 => {
                if let Some(e) = hit {
                    if e.address() != me.address() {
                        let _ = e.delete();
                    }
                }
            }
            4 => {
                if let Some(e) = hit {
                    let _ = e.freeze(true);
                }
            }
            5 => {
                if let Some(e) = hit {
                    let _ = e.set_velocity(dir * val(S_LAUNCH_FORCE) + Vec3::new(0.0, 0.0, 6.0));
                }
            }
            7 => {
                if let Some(p) = hit.and_then(|e| e.as_ped()) {
                    if p.death_state().map(|d| d.is_dead()).unwrap_or(false) {
                        let _ = p.resurrect();
                    }
                    if let Ok(max) = p.max_health() {
                        let _ = p.set_health(max);
                    }
                }
            }
            8 => explode(g, at, 33),
            9 => explode(g, at, 21),
            10 => explode(g, at, 10),
            11 => {
                for k in 0..5u64 {
                    let off = Vec3::new(((k * 37) % 9) as f32 - 4.0, ((k * 53) % 9) as f32 - 4.0, 0.0);
                    g.after(k * 150, move |g| {
                        explode(g, at + off, kind);
                        Ok(())
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The free camera, and the dolly path.
    fn free_camera(&mut self, g: &Game<'_>, me: &zrox::Player<'_>, dt: f32, menu_open: bool, shared: &Rc<RefCell<Shared>>) -> Result<()> {
        let want = on(T_FREECAM);
        if !want {
            if let Some(c) = self.cam.take() {
                let _ = g.keep_cameras_on_screen(false);
                let _ = g.stop_rendering_cameras(300);
                c.destroy();
                FREECAM_ID.store(u32::MAX, Relaxed);
                for h in self.frozen.drain(..) {
                    if let Ok(e) = g.entity_from_handle(h) {
                        let _ = e.freeze(false);
                    }
                }
                if self.slowed {
                    self.slowed = false;
                    let _ = apply_setting(g, S_GAME_SPEED);
                }
                self.anchor = None;
                shared.borrow_mut().dolly = None;
            }
            return Ok(());
        }
        if self.cam.is_none() {
            let v = g.gameplay_camera();
            let c = g.create_camera(v.position, v.rotation, val(S_CAM_FOV))?;
            let _ = g.keep_cameras_on_screen(true);
            g.render_cameras(&c, 300)?;
            self.cam = Some(c);
            FREECAM_ID.store(c.id() as u32, Relaxed);
            zrox::log!("free camera: on (camera {}, showing: {})", c.id(), c.is_rendering());
            self.pos = v.position;
            self.yaw = v.rotation.yaw;
            self.pitch = v.rotation.pitch;
            // You stay where you are.
            let ent = match me.vehicle()? {
                Some(v) => v.entity(),
                None => me.entity(),
            };
            let _ = ent.freeze(true);
            if let Ok(h) = ent.handle() {
                self.frozen.push(h);
            }
            self.anchor = ent.position().ok();
        }
        // The camera's sticks move you too: keep you where you were left.
        if let Some(a) = self.anchor {
            let ent = match me.vehicle()? {
                Some(v) => v.entity(),
                None => me.entity(),
            };
            if ent.position().map(|p| p.distance(a) > 0.3).unwrap_or(false) {
                let _ = ent.set_position(a);
                let _ = ent.set_velocity(Vec3::new(0.0, 0.0, 0.0));
            }
        }
        let Some(c) = self.cam else { return Ok(()) };
        if on(T_FREECAM_SLOW) && !self.slowed {
            self.slowed = true;
            let _ = g.set_slow_motion(Some(0.1));
        } else if !on(T_FREECAM_SLOW) && self.slowed {
            self.slowed = false;
            let _ = apply_setting(g, S_GAME_SPEED);
        }
        if !c.is_rendering() {
            let _ = g.render_cameras(&c, 0);
        }
        // Teleport to it.
        if core::mem::take(&mut shared.borrow_mut().to_camera) {
            let ent = match me.vehicle()? {
                Some(v) => v.entity(),
                None => me.entity(),
            };
            let _ = ent.freeze(false);
            warp(g, self.pos, Some(self.yaw))?;
            let _ = ent.freeze(true);
            self.anchor = Some(self.pos);
        }
        // The dolly path.
        let dolly = shared.borrow().dolly;
        if let Some((seg, started)) = dolly {
            let keys = shared.borrow().keyframes.clone();
            let now = g.now_ms();
            if seg + 1 >= keys.len() && !(on(T_DOLLY_LOOP) && keys.len() > 1) {
                shared.borrow_mut().dolly = None;
            } else {
                let next = (seg + 1) % keys.len();
                if started == 0 {
                    let _ = c.set_view(keys[seg]);
                    let _ = g.move_camera(&c, keys[next], (val(S_DOLLY_SECONDS) * 1000.0) as u32, zrox::Ease::InOut);
                    shared.borrow_mut().dolly = Some((seg, now));
                } else if now >= started + (val(S_DOLLY_SECONDS) * 1000.0) as u64 {
                    let v = keys[next];
                    self.pos = v.position;
                    self.yaw = v.rotation.yaw;
                    self.pitch = v.rotation.pitch;
                    let after = next;
                    if after + 1 >= keys.len() && !on(T_DOLLY_LOOP) {
                        shared.borrow_mut().dolly = None;
                    } else {
                        shared.borrow_mut().dolly = Some((after, 0));
                    }
                }
            }
            return Ok(());
        }
        if menu_open {
            return Ok(());
        }
        // Fly.
        let look_x = controls::value(g, controls::LOOK_LR);
        let look_y = controls::value(g, controls::LOOK_UD);
        self.yaw -= look_x * 2.2 * dt;
        self.pitch = (self.pitch - look_y * 1.8 * dt).clamp(-1.5, 1.5);
        let rot = Rotation { pitch: self.pitch, roll: val(S_CAM_ROLL).to_radians(), yaw: self.yaw };
        let fwd = zrox::look_direction(rot);
        let flat = libm::sqrtf(fwd.x * fwd.x + fwd.y * fwd.y).max(1e-3);
        let right = Vec3::new(fwd.y / flat, -fwd.x / flat, 0.0);
        let mut dir = fwd * -controls::value(g, controls::MOVE_UD) + right * controls::value(g, controls::MOVE_LR);
        if controls::pressed(g, controls::JUMP) {
            dir = dir + Vec3::new(0.0, 0.0, 1.0);
        }
        if controls::pressed(g, controls::DUCK) {
            dir = dir + Vec3::new(0.0, 0.0, -1.0);
        }
        let speed = val(S_CAM_SPEED) * if controls::pressed(g, controls::SPRINT) { 4.0 } else { 1.0 };
        self.pos = self.pos + dir * (speed * dt);
        let _ = c.set_view(CameraView { position: self.pos, rotation: rot, fov: val(S_CAM_FOV) });
        Ok(())
    }

    /// First person, hood and bumper views.
    fn camera_view(&mut self, g: &Game<'_>, me: &zrox::Player<'_>) -> Result<()> {
        let mode = val(S_CAM_VIEW) as u8;
        let veh = me.vehicle()?;
        let target = match mode {
            // First person: from your eyes, on foot or in a vehicle (you face its way in a seat).
            1 => Some((me.entity(), Vec3::new(0.0, 0.2, 0.68), Vec3::new(0.0, 10.0, 0.6))),
            2 => veh.map(|v| (v.entity(), Vec3::new(0.0, 0.9, 1.05), Vec3::new(0.0, 15.0, 0.8))),
            3 => veh.map(|v| (v.entity(), Vec3::new(0.0, 2.4, 0.45), Vec3::new(0.0, 15.0, 0.45))),
            _ => None,
        };
        // The views only work with Drift mode off (and the free camera off).
        let busy = on(T_FREECAM) || crate::DRIFT_MODE.load(Relaxed);
        match target {
            Some((e, ride, look)) if !busy => {
                let key = (e.address(), mode);
                if self.view_cam.map(|(_, a, m)| (a, m)) != Some(key) {
                    if let Some((c, _, _)) = self.view_cam.take() {
                        c.destroy();
                    }
                    let at = e.position()?;
                    let c = g.create_camera(at, Rotation { pitch: 0.0, roll: 0.0, yaw: e.heading()? }, 70.0)?;
                    c.attach_to(&e, ride)?;
                    c.point_at(&e, look)?;
                    let _ = g.keep_cameras_on_screen(true);
                    g.render_cameras(&c, 0)?;
                    self.view_cam = Some((c, key.0, key.1));
                } else if let Some((c, _, _)) = self.view_cam {
                    if !c.is_rendering() {
                        let _ = g.render_cameras(&c, 0);
                    }
                }
            }
            _ => {
                if let Some((c, _, _)) = self.view_cam.take() {
                    if !busy {
                        let _ = g.keep_cameras_on_screen(false);
                        let _ = g.stop_rendering_cameras(0);
                    }
                    c.destroy();
                }
            }
        }
        Ok(())
    }
}

/// The horn (holding it boosts with Horn boost on).
const HORN: controls::Control = controls::Control::named("INPUT_VEH_HORN");

/// Drift mode came on: the free camera hands over to it.
pub fn drift_started() {
    set_on(T_FREECAM, false);
}

/// Character > Clothes: every named piece by slot, and the pieces seen on people.
pub fn clothing_page() -> Page {
    Extras::clothing_page()
}

/// Character > Ready-made outfits.
pub fn outfits_page(e: &mut Extras, g: &Game<'_>) -> Page {
    let rows = e.outfit_rows(g, "");
    Page::new(P_OUTFITS, "Ready-made outfits", rows).with_search()
}

/// Character > Tattoo studio.
pub fn tattoos_page() -> Page {
    Extras::tattoos_page()
}

/// Whether the free camera is on (the drift camera leaves it the view).
pub fn free_camera_on() -> bool {
    on(T_FREECAM)
}

