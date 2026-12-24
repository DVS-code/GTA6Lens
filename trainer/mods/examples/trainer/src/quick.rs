use alloc::{format, string::String, vec, vec::Vec};

use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Error, Flow, Game, Result, Seat, TaskId, Vec3};

pub const HOME: u32 = 60;
const FIND: u32 = 61;
const FAVORITES: u32 = 62;
const RECENT: u32 = 63;
const DETAIL: u32 = 64;
const MONITOR: u32 = 65;
const HEALTH: u32 = 66;
const OPACITY: u32 = 67;
const POLICE: u32 = 68;
const PROFILES: u32 = 69;
const PROFILE: u32 = 70;
const TURN_SIGNALS: u32 = 72;
const PLAYER_GRAVITY: u32 = 73;
const VEHICLE_GRAVITY: u32 = 74;
const FAVORITES_KEY: &str = "quick.favorites";
const RECENT_KEY: &str = "quick.recent";

#[derive(Clone, Copy)]
enum Action {
    Menu(usize),
    Missions,
    Heal,
    KeepHealth,
    MaxHealth,
    Opacity,
    PlayerGravity,
    VehicleGravity,
    TurnSignals,
    WantedCap,
    ClearWanted,
    RefillHeld,
    RefillAll,
    Coordinates,
    LastVehicle,
    Monitor,
    Profiles,
    HookStatus,
    Export,
}

struct Entry {
    key: &'static str,
    label: &'static str,
    category: &'static str,
    action: Action,
}

impl Entry {
    const fn new(key: &'static str, label: &'static str, category: &'static str, action: Action) -> Self {
        Self { key, label, category, action }
    }
}

const ENTRIES: &[Entry] = &[
    Entry::new("player", "Player", "Menu", Action::Menu(0)),
    Entry::new("vehicle", "Vehicle", "Menu", Action::Menu(1)),
    Entry::new("weapons", "Weapons", "Menu", Action::Menu(crate::MAIN_WEAPONS)),
    Entry::new("teleport", "Teleport", "Menu", Action::Menu(3)),
    Entry::new("world", "World", "Menu", Action::Menu(crate::MAIN_WORLD)),
    Entry::new("peds", "Peds & Bodyguards", "Menu", Action::Menu(5)),
    Entry::new("camera", "Camera", "Menu", Action::Menu(crate::MAIN_CAMERA)),
    Entry::new("graphics", "Graphics", "Menu", Action::Menu(crate::MAIN_GRAPHICS)),
    Entry::new("settings", "Menu Settings", "Menu", Action::Menu(crate::MAIN_SETTINGS)),
    Entry::new("missions", "Missions", "Progression", Action::Missions),
    Entry::new("heal", "Heal", "Player", Action::Heal),
    Entry::new("keep_health", "Keep Health Full", "Player", Action::KeepHealth),
    Entry::new("max_health", "Maximum Health", "Player", Action::MaxHealth),
    Entry::new("opacity", "Player Opacity", "Player", Action::Opacity),
    Entry::new("player_gravity", "Player Gravity", "Player", Action::PlayerGravity),
    Entry::new("vehicle_gravity", "Vehicle Gravity", "Vehicle", Action::VehicleGravity),
    Entry::new("turn_signals", "Turn Signals & Hazards", "Vehicle", Action::TurnSignals),
    Entry::new("wanted_cap", "Maximum Wanted Level", "Police", Action::WantedCap),
    Entry::new("clear_wanted", "Clear Wanted Level", "Police", Action::ClearWanted),
    Entry::new("refill_held", "Refill Held Weapon", "Weapons", Action::RefillHeld),
    Entry::new("refill_all", "Fill All Owned Ammo Types", "Weapons", Action::RefillAll),
    Entry::new("coordinates", "Teleport To Coordinates", "Teleport", Action::Coordinates),
    Entry::new("last_vehicle", "Enter Last Vehicle", "Teleport", Action::LastVehicle),
    Entry::new("monitor", "Live Player Monitor", "Display", Action::Monitor),
    Entry::new("profiles", "Menu Profiles", "Menu Settings", Action::Profiles),
    Entry::new("hook_status", "Script Hook Status", "Tools", Action::HookStatus),
    Entry::new("export", "Export Player Snapshot", "Tools", Action::Export),
];

const HEALTH_LEVELS: [i32; 5] = [200, 500, 1000, 2500, 5000];
const OPACITIES: [(u8, &str); 4] = [(255, "Normal"), (191, "75%"), (128, "50%"), (64, "25%")];

#[derive(Default)]
pub struct Quick {
    detail: usize,
    profile: usize,
    health_task: Option<TaskId>,
    next_read: u64,
}

pub enum Outcome {
    Unhandled,
    Handled,
    OpenMain(usize),
    OpenMissions,
    ProfileLoaded(bool),
}

fn read_entries(g: &Game<'_>, key: &str) -> Vec<usize> {
    g.store().get(key).unwrap_or_default().split(',')
        .filter_map(|name| ENTRIES.iter().position(|e| e.key == name)).collect()
}

fn save_entries(g: &Game<'_>, key: &str, entries: &[usize]) -> Result<()> {
    let names: Vec<&str> = entries.iter().map(|&i| ENTRIES[i].key).collect();
    g.store().set(key, names.join(","))
}

fn matching(query: &str, e: &Entry) -> bool {
    let name = format!("{} {} {}", e.category, e.label, e.key).to_lowercase();
    query.split_whitespace().all(|term| name.contains(term))
}

fn list_ids(g: &Game<'_>, page: u32, search: &str) -> Vec<usize> {
    match page {
        FAVORITES => read_entries(g, FAVORITES_KEY),
        RECENT => read_entries(g, RECENT_KEY),
        _ => ENTRIES.iter().enumerate().filter_map(|(i, e)| matching(search, e).then_some(i)).collect(),
    }
}

fn list_rows(g: &Game<'_>, page: u32, search: &str) -> Vec<Row> {
    let ids = list_ids(g, page, search);
    if ids.is_empty() {
        let (label, hint) = match page {
            FAVORITES => ("No Favorites Yet", "Choose a result in Search and select Add To Favorites."),
            RECENT => ("No Recent Actions Yet", "Open an entry from Quick Access to add it here."),
            _ => ("No Matches", "Try a different search."),
        };
        return vec![Row::action(label).description(hint)];
    }
    ids.into_iter().map(|i| {
        let e = &ENTRIES[i];
        Row::submenu(e.label).detail(e.category)
    }).collect()
}

const ACTIVE_PROFILE: &str = "quick.profile.active";

fn profile_key(slot: usize) -> String {
    format!("quick.profile.{slot}")
}

pub fn profile_page(g: &Game<'_>) -> Page {
    let rows = (1..=3).map(|slot| Row::submenu(format!("Profile {slot}"))
        .detail(if g.store().get_i64(ACTIVE_PROFILE) == Some(slot as i64) { "Active" }
                else if g.store().get(&profile_key(slot)).is_some() { "Saved" } else { "Empty" }))
        .collect();
    Page::new(PROFILES, "Menu Profiles", rows)
}

fn style_keys() -> impl Iterator<Item = &'static str> {
    crate::STYLE_FIELDS.iter().map(|f| f.key)
        .chain(crate::THEME_KEYS)
        .chain(["theme", "position", "header_blur"])
}

fn preference(key: &str) -> bool {
    if crate::extras::is_world_preference(key) {
        return false;
    }
    ["style.", "mx.", "drift.", "jiggle.", "spawn.", "hud.", "pref."].iter()
        .any(|prefix| key.starts_with(prefix))
        || matches!(key, "in_scripts" | "veh_no_cosmetic" | "veh_drift" | "spawn_inside"
            | "spawn_delete_previous" | "car_exact"
            | "wardrobe.fit")
}

fn profile_prefix(slot: usize) -> String {
    format!("quick.saved.{slot}.")
}

fn save_profile(g: &Game<'_>, slot: usize) -> Result<()> {
    let store = g.store();
    let prefix = profile_prefix(slot);
    let current: alloc::collections::BTreeMap<_, _> = store.keys().into_iter()
        .filter(|key| preference(key))
        .filter_map(|key| store.get(&key).map(|value| (key, value))).collect();
    for (key, _) in store.with_prefix(&prefix) {
        if !current.contains_key(&key) && key != "render-profile" {
            store.remove(&format!("{prefix}{key}"));
        }
    }
    for (key, value) in current {
        let key = format!("{prefix}{key}");
        if store.get(&key).as_ref() != Some(&value) {
            store.set(&key, value)?;
        }
    }
    if let Some(render) = crate::render_profile::snapshot(g) {
        let key = format!("{prefix}render-profile");
        if store.get(&key).as_ref() != Some(&render) {
            store.set(&key, render)?;
        }
    }
    if store.get(&profile_key(slot)).as_deref() != Some("settings:2") {
        store.set(&profile_key(slot), "settings:2")?;
    }
    if store.get_i64(ACTIVE_PROFILE) != Some(slot as i64) {
        store.set(ACTIVE_PROFILE, slot as i64)?;
    }
    Ok(())
}

pub fn autosave_profile(g: &Game<'_>) -> Result<()> {
    if let Some(slot) = g.store().get_i64(ACTIVE_PROFILE).filter(|slot| (1..=3).contains(slot)) {
        save_profile(g, slot as usize)?;
    }
    Ok(())
}

fn load_profile(g: &Game<'_>, slot: usize) -> Result<bool> {
    let store = g.store();
    let snapshot = store.get(&profile_key(slot)).ok_or(Error::Refused("this profile is empty"))?;
    let full = snapshot == "settings:2";
    if full {
        let prefix = profile_prefix(slot);
        if let Some(render) = store.get(&format!("{prefix}render-profile")) {
            crate::render_profile::restore(g, &render)?;
        }
        for key in store.keys().into_iter().filter(|key| preference(key)) {
            store.remove(&key);
        }
        for (key, value) in store.with_prefix(&prefix).into_iter().filter(|(key, _)| preference(key)) {
            store.set(&key, value)?;
        }
    } else {
        for field in style_keys() {
            let key = format!("style.{field}");
            if let Some(value) = snapshot.lines().filter_map(|line| line.split_once('='))
                .find_map(|(name, value)| (name == field).then_some(value))
            {
                store.set(&key, value)?;
            } else {
                store.remove(&key);
            }
        }
    }
    store.set(ACTIVE_PROFILE, slot as i64)?;
    g.set_menu_style(&crate::style_spec(g));
    store.save()?;
    Ok(full)
}

fn coordinates(text: &str) -> Option<Vec3> {
    let mut parts = text.split(|c: char| c == ',' || c.is_ascii_whitespace()).filter(|s| !s.is_empty());
    let mut coord = || parts.next()?.parse::<f32>().ok().filter(|n| n.is_finite() && n.abs() <= 100_000.0);
    let at = Vec3::new(coord()?, coord()?, coord()?);
    parts.next().is_none().then_some(at)
}

fn restore_health(g: &Game<'_>) -> Result<()> {
    let me = g.player()?;
    let health = me.health()?;
    let max = me.max_health()?;
    if health > 0 && health < max {
        me.set_health(max)?;
    }
    Ok(())
}

pub fn refill_held(g: &Game<'_>) -> Result<()> {
    let me = g.player()?;
    let weapon = me.weapon_in_hand()?.ok_or(Error::Refused("hold a weapon first"))?;
    if me.ammo_type(weapon)?.is_none() {
        return Err(Error::Refused("this weapon uses no ammunition"));
    }
    let max = me.max_ammo(weapon)?;
    if me.ammo(weapon)? < max {
        me.set_ammo(weapon, max)?;
    }
    me.fill_clip(weapon)?;
    Ok(())
}

pub fn refill_all(g: &Game<'_>) -> Result<usize> {
    let me = g.player()?;
    let mut types = alloc::collections::BTreeMap::new();
    for model in g.weapons() {
        if !me.has_weapon(model.weapon).unwrap_or(false) {
            continue;
        }
        if let (Ok(Some(kind)), Ok(max)) = (me.ammo_type(model.weapon), me.max_ammo(model.weapon)) {
            let current = types.entry(kind).or_insert((model.weapon, max));
            if max > current.1 {
                *current = (model.weapon, max);
            }
        }
    }
    let mut filled = 0;
    for (weapon, max) in types.into_values() {
        if me.ammo(weapon).is_ok_and(|have| have < max) && me.set_ammo(weapon, max).is_ok() {
            filled += 1;
        }
    }
    Ok(filled)
}

pub fn teleport_prompt(g: &Game<'_>, menu: &mut Menu) -> Result<()> {
    let p = g.player()?.position()?;
    let initial = format!("{:.1} {:.1} {:.1}", p.x, p.y, p.z);
    g.ask_text("Teleport To X Y Z", &initial, |g, value| {
        if let Some(s) = value {
            let message = match coordinates(&s) {
                Some(at) => match crate::locations::record(g, || crate::extras::warp(g, at, None)) {
                    Ok(()) => String::from("Teleported to coordinates"),
                    Err(e) => format!("{e}"),
                },
                None => String::from("Enter three finite coordinates"),
            };
            crate::say(g, &message);
        }
        Ok(())
    })?;
    menu.close();
    Ok(())
}

pub fn enter_last_vehicle(g: &Game<'_>) -> Result<()> {
    let me = g.player()?;
    let car = g.vehicle_from_handle(zrox::commands::player_vehicle(g)).ok_or(Error::NotFound)?;
    if me.vehicle()?.is_some_and(|current| current.address() == car.address()) {
        return Err(Error::Refused("you are already in your last vehicle"));
    }
    if !car.is_seat_free(Seat::Driver)? {
        return Err(Error::Refused("the driver's seat is occupied"));
    }
    me.put_in_vehicle(&car, Seat::Driver)
}

pub fn indicators_page() -> Page {
    Page::new(TURN_SIGNALS, "Turn Signals & Hazards", ["Off", "Left", "Right", "Hazards"]
        .into_iter().map(Row::action).collect())
}

pub fn wanted_cap_page(g: &Game<'_>) -> Page {
    Page::new(POLICE, "Maximum Wanted Level", (0..=6).map(|n|
        Row::action(format!("{n} Stars")).detail(if n == g.max_wanted_level() { "Current" } else { "" })).collect())
}

fn monitor_rows(g: &Game<'_>) -> Vec<Row> {
    let (h, m) = g.clock();
    let frame = zrox::commands::frame_time(g);
    let fps = if frame.is_finite() && frame > 0.0 { format!("{:.0}", 1.0 / frame) } else { String::from("—") };
    let Ok(me) = g.player() else {
        return vec![Row::action("Load Story Mode").description("The monitor updates when your character is ready.")];
    };
    let health = me.health().ok().zip(me.max_health().ok()).map(|(h, max)| format!("{h} / {max}")).unwrap_or_default();
    let wanted = me.wanted_level().map(|n| format!("{n} / {}", g.max_wanted_level())).unwrap_or_default();
    let pos = me.position().map(|p| format!("{:.1}, {:.1}, {:.1}", p.x, p.y, p.z)).unwrap_or_default();
    let speed = me.vehicle().ok().flatten().and_then(|v| v.entity().speed().ok())
        .or_else(|| me.entity().speed().ok()).map(|v| format!("{:.0} km/h", v * 3.6)).unwrap_or_default();
    vec![
        Row::action("Health").detail(health),
        Row::action("Wanted Level").detail(wanted),
        Row::action("Coordinates").detail(pos),
        Row::action("Speed").detail(speed),
        Row::action("Game Time").detail(format!("{h:02}:{m:02}")),
        Row::action("Game FPS").detail(fps),
    ]
}

impl Quick {
    pub fn page() -> Page {
        Page::new(HOME, "Quick Access", vec![
            Row::submenu("Search").description("Find trainer sections and quick actions by name."),
            Row::submenu("Favorites"),
            Row::submenu("Recent"),
            Row::submenu("Live Player Monitor"),
            Row::submenu("Script Hook Status"),
        ])
    }

    pub fn refresh(&mut self, g: &Game<'_>, menu: &mut Menu) {
        let Some(page) = menu.page_mut() else { return };
        if !matches!(page.id, MONITOR | crate::script_hook::PAGE) || g.now_ms() < self.next_read {
            return;
        }
        self.next_read = g.now_ms().saturating_add(250);
        page.set_rows(if page.id == MONITOR { monitor_rows(g) } else { crate::script_hook::rows(g) });
    }

    fn detail_rows(&self, g: &Game<'_>) -> Vec<Row> {
        let e = &ENTRIES[self.detail];
        let pinned = read_entries(g, FAVORITES_KEY).contains(&self.detail);
        let action = if matches!(e.action, Action::KeepHealth) {
            if self.health_task.is_some() { "Turn Off" } else { "Turn On" }
        } else if matches!(e.action, Action::Menu(_) | Action::Missions | Action::MaxHealth | Action::Opacity |
            Action::PlayerGravity | Action::VehicleGravity | Action::TurnSignals | Action::WantedCap |
            Action::Monitor | Action::Profiles | Action::HookStatus)
        {
            "Open"
        } else {
            "Run"
        };
        vec![Row::action(action), Row::action(if pinned { "Remove From Favorites" } else { "Add To Favorites" })]
    }

    fn run(&mut self, g: &Game<'_>, menu: &mut Menu, action: Action) -> Result<Outcome> {
        match action {
            Action::Menu(row) => return Ok(Outcome::OpenMain(row)),
            Action::Missions => return Ok(Outcome::OpenMissions),
            Action::Heal => restore_health(g)?,
            Action::KeepHealth => {
                if let Some(task) = self.health_task.take() {
                    g.cancel(task);
                    crate::say(g, "Keep Health Full off");
                } else {
                    restore_health(g)?;
                    self.health_task = Some(g.every(350, |g| {
                        let _ = restore_health(g);
                        Ok(Flow::Continue)
                    }));
                    crate::say(g, "Keep Health Full on");
                }
                if let Some(page) = menu.page_mut() {
                    page.set_rows(self.detail_rows(g));
                }
            }
            Action::MaxHealth => menu.push(Page::new(HEALTH, "Maximum Health",
                HEALTH_LEVELS.iter().map(|n| Row::action(format!("{n}"))).collect())),
            Action::Opacity => menu.push(Page::new(OPACITY, "Player Opacity",
                OPACITIES.iter().map(|(_, label)| Row::action(*label)).collect())),
            Action::PlayerGravity => menu.push(Page::new(PLAYER_GRAVITY, "Player Gravity",
                vec![Row::action("Normal Gravity"), Row::action("Disable Gravity")])),
            Action::VehicleGravity => menu.push(Page::new(VEHICLE_GRAVITY, "Vehicle Gravity",
                vec![Row::action("Normal Gravity"), Row::action("Disable Gravity")])),
            Action::TurnSignals => menu.push(indicators_page()),
            Action::WantedCap => menu.push(wanted_cap_page(g)),
            Action::ClearWanted => g.player()?.clear_wanted_level()?,
            Action::RefillHeld => {
                refill_held(g)?;
                crate::say(g, "Weapon refilled");
            }
            Action::RefillAll => {
                let n = refill_all(g)?;
                crate::say(g, &format!("{n} ammo types refilled"));
            }
            Action::Coordinates => teleport_prompt(g, menu)?,
            Action::LastVehicle => enter_last_vehicle(g)?,
            Action::Monitor => menu.push(Page::new(MONITOR, "Live Player Monitor", monitor_rows(g))),
            Action::Profiles => menu.push(profile_page(g)),
            Action::HookStatus => menu.push(Page::new(crate::script_hook::PAGE, "Script Hook Status", crate::script_hook::rows(g))),
            Action::Export => {
                let mut text = String::from("VITrainer player snapshot\n");
                for row in monitor_rows(g) {
                    text.push_str(&format!("{} = {}\n", row.label, row.detail));
                }
                g.write_mod_file("player-snapshot.txt", text.as_bytes())?;
                crate::say(g, "Saved player-snapshot.txt");
            }
        }
        Ok(Outcome::Handled)
    }

    pub fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<Outcome> {
        let (page, row) = match event {
            Event::Search { page: FIND, text } => {
                if let Some(p) = menu.page_mut() {
                    p.set_rows(list_rows(g, FIND, &text.to_lowercase()));
                }
                return Ok(Outcome::Handled);
            }
            Event::Selected { page, row } => (*page, *row),
            _ => return Ok(Outcome::Unhandled),
        };
        match page {
            HOME => match row {
                0 => menu.push(Page::new(FIND, "Search", list_rows(g, FIND, "")).with_search()),
                1 => menu.push(Page::new(FAVORITES, "Favorites", list_rows(g, FAVORITES, ""))),
                2 => menu.push(Page::new(RECENT, "Recent", list_rows(g, RECENT, ""))),
                3 => return self.run(g, menu, Action::Monitor),
                4 => return self.run(g, menu, Action::HookStatus),
                _ => {}
            },
            FIND | FAVORITES | RECENT => {
                let text = menu.page().and_then(|p| p.search.as_deref()).unwrap_or("").to_lowercase();
                if let Some(&i) = list_ids(g, page, &text).get(row) {
                    self.detail = i;
                    menu.push(Page::new(DETAIL, ENTRIES[i].label, self.detail_rows(g)));
                }
            }
            DETAIL if row == 0 => {
                let outcome = self.run(g, menu, ENTRIES[self.detail].action)?;
                let mut entries = read_entries(g, RECENT_KEY);
                entries.retain(|&i| i != self.detail);
                entries.insert(0, self.detail);
                entries.truncate(15);
                save_entries(g, RECENT_KEY, &entries)?;
                if let Some(page) = menu.open_page_mut(RECENT) {
                    page.set_rows(list_rows(g, RECENT, ""));
                }
                return Ok(outcome);
            }
            DETAIL if row == 1 => {
                let mut entries = read_entries(g, FAVORITES_KEY);
                if entries.contains(&self.detail) {
                    entries.retain(|&i| i != self.detail);
                } else {
                    entries.push(self.detail);
                }
                save_entries(g, FAVORITES_KEY, &entries)?;
                if let Some(page) = menu.open_page_mut(FAVORITES) {
                    page.set_rows(list_rows(g, FAVORITES, ""));
                }
                if let Some(page) = menu.page_mut() {
                    page.set_rows(self.detail_rows(g));
                }
            }
            HEALTH => {
                if let Some(&value) = HEALTH_LEVELS.get(row) {
                    g.player()?.set_max_health(value)?;
                    restore_health(g)?;
                    crate::say(g, &format!("Maximum health set to {value}"));
                }
            }
            OPACITY => {
                if let Some(&(alpha, _)) = OPACITIES.get(row) {
                    let me = g.player()?;
                    if alpha == 255 { me.entity().reset_alpha()?; } else { me.entity().set_alpha(alpha)?; }
                }
            }
            POLICE if row <= 6 => {
                if crate::NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed) {
                    return Err(Error::Refused("turn off Never Wanted before changing the cap"));
                }
                g.set_max_wanted_level(row as u32)?;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(wanted_cap_page(g).rows);
                }
                if let Some(page) = menu.open_page_mut(crate::WANTED) {
                    if let Some(cap) = page.rows.last_mut() {
                        cap.detail = format!("{row} stars");
                    }
                }
            }
            TURN_SIGNALS if row <= 3 => {
                let me = g.player()?;
                let vehicle = me.vehicle()?.ok_or(Error::Refused("get in a vehicle first"))?;
                let (left, right) = (row & 1 != 0, row & 2 != 0);
                vehicle.set_turn_signals(left, right)?;
                hold_turn_signals(g, vehicle.handle()?, left, right);
            }
            PLAYER_GRAVITY if row <= 1 => g.player()?.entity().set_gravity(row == 0)?,
            VEHICLE_GRAVITY if row <= 1 => {
                let me = g.player()?;
                let vehicle = me.vehicle()?.ok_or(Error::Refused("get in a vehicle first"))?;
                vehicle.set_gravity(row == 0)?;
            }
            PROFILES if row < 3 => {
                self.profile = row + 1;
                menu.push(Page::new(PROFILE, format!("Profile {}", self.profile), vec![
                    Row::action("Save Current Menu Settings"),
                    Row::action("Load Menu Settings"),
                    Row::action("Clear Profile"),
                ]));
            }
            PROFILE => {
                let mut loaded = None;
                let label = match row {
                    0 => { save_profile(g, self.profile)?; "Menu profile saved" }
                    1 => { loaded = Some(load_profile(g, self.profile)?); "Menu profile loaded" }
                    2 => {
                        let store = g.store();
                        let prefix = profile_prefix(self.profile);
                        for (key, _) in store.with_prefix(&prefix) {
                            store.remove(&format!("{prefix}{key}"));
                        }
                        store.remove(&profile_key(self.profile));
                        if store.get_i64(ACTIVE_PROFILE) == Some(self.profile as i64) {
                            store.remove(ACTIVE_PROFILE);
                        }
                        "Menu profile cleared"
                    }
                    _ => return Ok(Outcome::Handled),
                };
                if let Some(page) = menu.open_page_mut(PROFILES) {
                    page.set_rows(profile_page(g).rows);
                }
                if row == 1 {
                    if let Some(page) = menu.open_page_mut(crate::SETTINGS) {
                        crate::refill(page, crate::TrainerMenu::settings_page(g));
                    }
                }
                crate::say(g, label);
                if let Some(full) = loaded {
                    return Ok(Outcome::ProfileLoaded(full));
                }
            }
            MONITOR | crate::script_hook::PAGE => {}
            _ => return Ok(Outcome::Unhandled),
        }
        Ok(Outcome::Handled)
    }
}

#[cfg(test)]
mod tests {
    use super::{coordinates, matching, preference, ENTRIES};

    #[test]
    fn profiles_capture_preferences_without_switching_saved_collections() {
        for key in ["jiggle.npc.breast", "style.position", "pref.player.focus", "mx.filter",
            "spawn.limit", "wardrobe.fit", "veh_drift", "hud.speed_units"] {
            assert!(preference(key), "{key}");
        }
        for key in ["car.1", "person.3", "outfit.2", "loadout.1", "quick.saved.1.style.position",
            "progression.reveal_map", "vmodname.11334687", "places.calibrate",
            "mx.gravity", "mx.game_speed", "mx.clock_speed", "mx.hour", "mx.traffic", "mx.rain",
            "mx.snow", "mx.water", "mx.waves", "weather.wind_speed", "world.clear_radius"] {
            assert!(!preference(key), "{key}");
        }
    }

    #[test]
    fn coordinates_accept_both_input_forms_and_reject_invalid_vectors() {
        assert!(coordinates("12.5 -17 42").is_some());
        assert!(coordinates("12.5, -17, 42").is_some());
        for value in ["0 1", "0 1 2 3", "NaN 0 0", "0 inf 0", "100001 0 0"] {
            assert!(coordinates(value).is_none());
        }
    }

    #[test]
    fn search_matches_terms_in_the_section_and_title() {
        let entry = ENTRIES.iter().find(|e| e.key == "wanted_cap").unwrap();
        assert!(matching("police wanted", entry));
        assert!(!matching("vehicle wanted", entry));
    }
}

/// Which turn signals the menu put on, and on which vehicle.
static SIGNALS: zrox::host::Mutex<Option<(zrox::ScriptHandle, bool, bool)>> = zrox::host::Mutex::new(None);

/// Keeps the chosen turn signals on. The game's own driving controls write the signals' state
/// for the player's vehicle all the time, so one request from the menu was undone at once and
/// the signals never showed: the sides that should be on are asked for again every 200 ms (a side
/// already on stays on: the request sets its state, it doesn't restart it), until "Off" is chosen,
/// the player leaves the vehicle or it's gone.
fn hold_turn_signals(g: &Game<'_>, vehicle: zrox::ScriptHandle, left: bool, right: bool) {
    let running = {
        let mut held = SIGNALS.lock();
        let running = held.is_some();
        *held = (left || right).then_some((vehicle, left, right));
        running
    };
    if running || !(left || right) {
        return;
    }
    g.every(200, |g| {
        let Some((handle, left, right)) = *SIGNALS.lock() else { return Ok(Flow::Stop) };
        let inside = g.player().ok()
            .and_then(|p| p.vehicle().ok().flatten().and_then(|v| v.handle().ok()))
            == Some(handle);
        let Some(vehicle) = g.vehicle_from_handle(handle).filter(|_| inside) else {
            // Left the vehicle: let the signals go.
            if let Some(v) = g.vehicle_from_handle(handle) {
                let _ = v.set_turn_signals(false, false);
            }
            *SIGNALS.lock() = None;
            return Ok(Flow::Stop);
        };
        if left {
            vehicle.set_turn_signal(true, true)?;
        }
        if right {
            vehicle.set_turn_signal(false, true)?;
        }
        Ok(Flow::Continue)
    });
}
