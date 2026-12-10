//! A trainer, as an example VITrainer mod.
//!
//! **F4** opens the trainer menu: *Spawn vehicle* (every vehicle the game has, by name, with a
//! search field: type to filter, Enter to spawn) and *Player* (heal, invincible, infinite ammo,
//! infinite stamina, fast run, bullet/fire/explosion proofs, no fall damage, no ragdoll, and
//! *Character*: play as Jason, Lucia or Mandy, and back; *Money*: add $1,000 to $10,000,000 cash), *Vehicle* (repair, flip upright, boost,
//! invincible vehicle, engine on/off, more power) and *Weapons* (every weapon you can carry, by name) and
//! *World* (teleport to the map waypoint, time of day, freeze time, weather, slow motion, clear the
//! area). Each action shows a short message on screen. Arrows or the numpad move, Enter
//! selects, Backspace or Escape goes back.
//!
//! | Action            | Default   | What it does                                                         |
//! |-------------------|-----------|----------------------------------------------------------------------|
//! | `spawn_vehicle`   | F5        | Spawns a vehicle 5 m ahead of the player and seats them in it.       |
//! | `give_weapons`    | F6        | Gives the configured weapons with ammo and draws the first.          |
//! | `clear_wanted`    | F7        | Clears the wanted level.                                             |
//! | `never_wanted`    | F8        | Toggles "never wanted" (no wanted level, police ignore your crimes). |
//! | `invincible`      | F9        | Toggles invincibility (the player takes no damage).                  |
//! | `spawn_companion` | F10       | Spawns a ped 3 m ahead of the player, facing them.                   |
//! | `spawn_prop`      | F11       | Puts a prop on the ground 2 m ahead of the player.                   |
//! | `inspect`         | F12       | Entity inspector: logs the nearest people, vehicles and objects.     |
//! | `look`            | Shift+F12 | "What am I looking at": what lies straight ahead, shown on screen.   |
//!
//! Settings (`[mod]` in zrox.toml):
//! * `vehicle`: the vehicle to spawn, by the name the game shows (`"Banshee"`, `"Bravado Banshee"`;
//!   the best search match is used) or by 64-bit model hash. Default: the model of the nearest
//!   vehicle, or the first vehicle-cheat model this build knows when no vehicle is near.
//! * `companion` / `prop`: the ped and object models `spawn_companion` and `spawn_prop` use (64-bit
//!   model hashes). Default: the model of the nearest ped (or the player's own) and of the nearest
//!   prop. A model that isn't in memory is requested; the spawn happens once it is.
//! * `weapons`: comma-separated weapons, by name or by 32-bit hash (`0x63701876`); `ammo` (default
//!   250). No default: GTA VI's weapon names differ from earlier games'.
//!
//! A vehicle model that isn't in memory is requested first; the vehicle appears once it has loaded
//! (within `zrox.model_wait_ms`).

#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

use zrox::menu::{Event, Menu, MenuHandler, Page, Row};

mod extras;
mod menyoo_data;
mod names;
mod vmod_names;
mod wd_tables;
use zrox::Vec3;
use zrox::{
    catalog, vehicle, CriminalStatus, DamageType, Entity, Error, Flow, Game, Key, Mod, Model,
    RelationshipLevel, Result, TaskId, VehicleModel, Weapon, WeaponModel,
};

/// How far ahead the vehicle appears when the player spawns it from another vehicle.
const SPAWN_DISTANCE_FROM_VEHICLE_M: f32 = 9.0;
/// How long a spawned vehicle may take to be ready to get into.
const VEHICLE_READY_WAIT_MS: u64 = 5000;
/// How far ahead of the player the vehicle appears.
const SPAWN_DISTANCE_M: f32 = 5.0;
/// How far around the player `inspect` looks, and how many of each kind it lists.
const INSPECT_RADIUS_M: f32 = 50.0;
const INSPECT_EACH: usize = 5;
/// Where companions and props appear, ahead of the player.
const COMPANION_DISTANCE_M: f32 = 3.0;
const PROP_DISTANCE_M: f32 = 2.0;
/// How far to look for a vehicle to copy when no model is configured.
const COPY_RADIUS_M: f32 = 80.0;

zrox::register!(register);

fn register(m: &mut Mod) {
    let configured: Option<Choice> = m.setting("vehicle").map(|v| {
        let v = v.trim();
        let hash = match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
            Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16).ok(),
            None => v.parse::<u64>().ok(),
        };
        match hash {
            Some(h) => Choice::Hash(Model::from_hash(h)),
            None => Choice::Name(v.into()),
        }
    });
    let weapons: Vec<Weapon> = match m.setting("weapons") {
        Some(list) => list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|w| match w.strip_prefix("0x").map(|h| u32::from_str_radix(&h.replace('_', ""), 16)) {
                Some(Ok(hash)) => Weapon::from_hash(hash),
                _ => Weapon::from_name(w),
            })
            .collect(),
        None => Vec::new(),
    };
    let ammo = m.setting_u64("ammo").map_or(250, |a| a.min(9999) as u32);

    m.action("spawn_vehicle", Key::F5, move |g| {
        let me = g.player()?;
        if me.vehicle()?.is_some() {
            return Err(Error::Refused("already in a vehicle"));
        }
        let model = match &configured {
            Some(Choice::Hash(m)) => *m,
            Some(Choice::Name(name)) => match g.find_vehicle_models(name).first() {
                Some(v) => v.model,
                None => return Err(Error::NotFound),
            },
            None => nearest_vehicle_model(g)?,
        };
        spawn(g, model)
    });

    m.menu(Key::F4, TrainerMenu::default());
    // Remembers how Jason, Lucia and Mandy look whenever one is around (or is the player), so a
    // switch to them can dress the new ped: a story character spawned on its own wears nothing.
    // Unloading (the menu's "Unload VITrainer"): put back what the trainer changed; VITrainer itself stops
    // the timers (noclip, No NPCs) and closes the menu.
    m.on_unload(|g| {
        extras::unload(g);
        let cam = DRIFT_CAM_ID.swap(-1, core::sync::atomic::Ordering::Relaxed);
        if cam >= 0 {
            let _ = g.stop_rendering_cameras(0);
            zrox::Camera::from_id(cam).destroy();
        }
        let _ = g.set_traffic_density(None);
        let _ = g.set_parked_vehicle_density(None);
        if g.player_model_changed() {
            let _ = g.restore_player_model();
        }
        if NOCLIP_ON.swap(false, core::sync::atomic::Ordering::Relaxed) {
            if let Ok(me) = g.player() {
                let _ = me.set_invincible(false);
                let _ = me.set_can_ragdoll(true);
                let _ = me.set_velocity(Vec3::new(0.0, 0.0, 0.0));
            }
        }
        Ok(())
    });
    m.on_start(|g| {
        // The saved "Run inside the game's scripts" choice, from the start.
        g.set_run_in_scripts(g.store().get_bool("in_scripts").unwrap_or(true));
        NO_COSMETIC.store(g.store().get_bool("veh_no_cosmetic").unwrap_or(false), core::sync::atomic::Ordering::Relaxed);
        DELETE_PREVIOUS.store(g.store().get_bool("spawn_delete_previous").unwrap_or(true), core::sync::atomic::Ordering::Relaxed);
        watch_cosmetic_damage(g);
        DRIFT_MODE.store(g.store().get_bool("veh_drift").unwrap_or(false), core::sync::atomic::Ordering::Relaxed);
        load_drift_settings(g);
        // The Vignette setting is gone from Graphics: forget a saved "off" so it can't stick.
        let _ = g.store().remove("gfx_vignette");
        extras::load(g);
        watch_drift_camera(g);
        g.every(2000, |g| {
            if NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed) {
                if let Ok(me) = g.player() {
                    if me.wanted_level().unwrap_or(0) > 0 || !me.ignored_by_police().unwrap_or(true) {
                        let _ = me.never_wanted(true);
                    }
                }
            }
            Ok(Flow::Continue)
        });
        let _ = learn_outfits(g);
        g.every(5000, |g| {
            let _ = learn_outfits(g);
            Ok(Flow::Continue)
        });
        Ok(())
    });

    let companion = m.setting("companion").and_then(parse_hash);
    m.action("spawn_companion", Key::F10, move |g| {
        let me = g.player()?;
        let at = me.ahead(COMPANION_DISTANCE_M)?;
        let model = match companion {
            Some(m) => m,
            None => match g.peds_near(at, COPY_RADIUS_M).first() {
                Some(p) => p.model()?,
                None => me.model()?,
            },
        };
        // Facing the player.
        g.spawn_ped(model, at, me.heading()? + core::f32::consts::PI)?;
        g.notify("Companion spawned")
    });

    let prop = m.setting("prop").and_then(parse_hash);
    m.action("spawn_prop", Key::F11, move |g| {
        let me = g.player()?;
        let at = me.ahead(PROP_DISTANCE_M)?;
        let model = match prop {
            Some(m) => m,
            None => {
                let near = g.objects_near(at, COPY_RADIUS_M);
                near.iter().find_map(|o| o.model().ok().filter(|m| m.hash() != 0)).ok_or(Error::NotFound)?
            }
        };
        g.spawn_object_on_ground(model, at, me.heading()?)?;
        g.notify("Prop placed")
    });

    m.action("give_weapons", Key::F6, move |g| {
        if weapons.is_empty() {
            return Err(Error::InvalidArgument("no weapons configured: set `weapons` in zrox.toml"));
        }
        let me = g.player()?;
        // The last weapon given is the one drawn, so give the first one last.
        for w in weapons.iter().rev() {
            me.give_weapon(*w, ammo)?;
        }
        Ok(())
    });

    m.action("clear_wanted", Key::F7, |g| g.player()?.clear_wanted_level());

    m.action("invincible", Key::F9, |g| {
        let me = g.player()?;
        let on = !me.is_invincible()?;
        me.set_invincible(on)?;
        zrox::log!("invincible: {}", if on { "on" } else { "off" });
        Ok(())
    });

    m.action("never_wanted", Key::F8, move |g| {
        let on = !NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed);
        set_never_wanted(g, on)?;
        say(g, if on { "Never wanted: on" } else { "Never wanted: off" });
        Ok(())
    });

    m.action("inspect", Key::F12, inspect);
    m.action("look", zrox::Chord::new(Key::F12).shift(), look);
}

/// "What am I looking at": what lies straight ahead of the player, up to 60 m, shown on screen.
fn look(g: &Game<'_>) -> Result<()> {
    let me = g.player()?;
    let eye = me.position()? + zrox::Vec3::new(0.0, 0.0, 0.6);
    let ahead = me.ahead(60.0)? + zrox::Vec3::new(0.0, 0.0, 0.6);
    let text = match g.raycast(eye, ahead, zrox::query::Hits::EVERYTHING, Some(&me.entity()))? {
        None => alloc::string::String::from("Nothing ahead"),
        Some(hit) => {
            let d = hit.position.distance(eye);
            match hit.entity {
                Some(e) => alloc::format!("{:?} {} at {d:.1} m", e.kind(), e.model()?),
                None => alloc::format!("The world (ground or a building) at {d:.1} m"),
            }
        }
    };
    zrox::log!("look: {text}");
    g.notify(&text)
}

/// Logs what is around the player: pool use, and the nearest people, vehicles and objects with
/// their model, distance, speed and health. Shows the nearest vehicle on screen.
fn inspect(g: &Game<'_>) -> Result<()> {
    for s in g.pool_stats() {
        zrox::log!("inspect: {:?} pool {}/{}", s.kind, s.count, s.capacity);
    }
    let here = g.player()?.position()?;
    let line = |e: &Entity<'_>| -> Result<alloc::string::String> {
        let (hp, max) = e.health().unwrap_or((0.0, 0.0));
        Ok(alloc::format!(
            "{:?} {} at {:.1} m, {:.1} m/s, health {hp:.0}/{max:.0}",
            e.kind(),
            e.model()?,
            e.position()?.distance(here),
            e.speed().unwrap_or(0.0),
        ))
    };
    for p in g.nearby_peds(INSPECT_RADIUS_M)?.iter().take(INSPECT_EACH) {
        zrox::log!("inspect: {}", line(p)?);
    }
    for v in g.nearby_vehicles(INSPECT_RADIUS_M)?.iter().take(INSPECT_EACH) {
        zrox::log!("inspect: {}", line(v)?);
    }
    for o in g.nearby_objects(INSPECT_RADIUS_M)?.iter().take(INSPECT_EACH) {
        zrox::log!("inspect: {}{}", line(o)?, if o.is_pickup()? { " (pickup)" } else { "" });
    }
    match g.closest_vehicle(INSPECT_RADIUS_M) {
        Ok(v) => g.notify(&line(&v)?),
        Err(Error::NotFound) => g.notify("No vehicle nearby"),
        Err(e) => Err(e),
    }
}

/// Spawns `model` ahead of the player and seats them in it. A model that isn't in memory yet makes
/// `spawn_vehicle` request it and return `ModelStreaming`, which makes VITrainer run the action (or
/// timer step) again until the model is in.
fn spawn(g: &Game<'_>, model: Model) -> Result<()> {
    spawn_car(g, model, None)
}

/// A saved vehicle's look: its installed customisation items (paint, mods, variations), tint and
/// whether its tyres are bulletproof.
#[derive(Clone, Debug, Default)]
struct CarLook {
    items: Vec<u32>,
    tint: Option<(u8, u8, u8)>,
    bulletproof: bool,
    /// The configuration the game created it with (`id`, second choice): its livery, body kit,
    /// wheels and paint.
    config: Option<(u32, u32)>,
}

impl CarLook {
    fn of(v: &zrox::Vehicle<'_>) -> Self {
        CarLook {
            items: v.custom_items().unwrap_or_default().into_iter().filter(|i| i.installed).map(|i| i.hash).collect(),
            tint: v.tint().ok(),
            bulletproof: !v.tyres_can_burst().unwrap_or(true),
            config: v.creation_config().ok().flatten(),
        }
    }

    /// `items|r,g,b|bulletproof`, items as hex.
    fn encode(&self) -> String {
        let items = self.items.iter().map(|h| alloc::format!("{h:08x}")).collect::<Vec<_>>().join(",");
        let tint = self.tint.map_or(String::from("-"), |(r, g_, b)| alloc::format!("{r},{g_},{b}"));
        let config = self.config.map_or(String::from("-"), |(c, s)| alloc::format!("{c:08x}:{s:08x}"));
        alloc::format!("{items}|{tint}|{}|{config}", self.bulletproof as u8)
    }

    fn decode(s: &str) -> Self {
        let mut parts = s.split('|');
        let items = parts.next().unwrap_or("").split(',').filter_map(|h| u32::from_str_radix(h, 16).ok()).collect();
        let tint = parts.next().and_then(|t| {
            let mut c = t.split(',').filter_map(|v| v.parse::<u8>().ok());
            Some((c.next()?, c.next()?, c.next()?))
        });
        let bulletproof = parts.next() == Some("1");
        let config = parts.next().and_then(|c| {
            let (a, b) = c.split_once(':')?;
            Some((u32::from_str_radix(a, 16).ok()?, u32::from_str_radix(b, 16).ok()?))
        });
        CarLook { items, tint, bulletproof, config }
    }

    /// Makes `v` look like this: takes off what the game put on that isn't saved, puts on the rest.
    fn apply(&self, v: &zrox::Vehicle<'_>) {
        if let Ok(now) = v.custom_items() {
            for i in now.iter().filter(|i| i.installed && !self.items.contains(&i.hash)) {
                let _ = v.remove_custom_item(i.hash);
            }
        }
        for &h in &self.items {
            let _ = v.add_custom_item(h);
        }
        if let Some((r, g_, b)) = self.tint {
            let _ = v.set_tint(r, g_, b);
        }
        if self.bulletproof {
            let _ = v.set_tyres_can_burst(false);
        }
        zrox::log!("spawn: applied a saved look ({} items)", self.items.len());
    }
}

/// Whether saved vehicles with a configuration spawn through the game's own creator ("Exact look
/// (experimental)" on the Saved vehicles page; off unless switched on). The creator needs a running
/// script: called outside one it crashed the game, so it runs as one of the game's scripts.
fn exact_look_on(g: &Game<'_>) -> bool {
    g.store().get_bool("car_exact").unwrap_or(true)
}

/// How long the game may take to create a vehicle of a saved configuration.
const CONFIGURED_WAIT_MS: u64 = 10_000;

/// Spawns a saved vehicle of a saved configuration through the game's own creator, then seats the
/// player in it as [`spawn_car`] does. If the game doesn't create it in time, spawns it the plain
/// way (the right model, the game's own pick of look).
fn spawn_configured(g: &Game<'_>, model: Model, look: CarLook, (config, second): (u32, u32)) -> Result<()> {
    let me = g.player()?;
    let old = match me.vehicle()? {
        Some(v) => Some(v.handle()?),
        None => None,
    };
    let distance = if old.is_some() { SPAWN_DISTANCE_FROM_VEHICLE_M } else { SPAWN_DISTANCE_M };
    let at = me.ahead(distance)?;
    // The game's queued vehicle creator (the one its vehicle cheats use; no script needed): it
    // streams the configuration's look in, then creates the vehicle.
    match g.spawn_vehicle_configured(model, config, second, at + Vec3::new(0.0, 0.0, 0.5), me.heading()?) {
        Ok(_) => {}
        Err(Error::ModelStreaming) => return Err(Error::ModelStreaming),
        Err(e) => {
            zrox::log!("spawn: the game refused configuration {config:08x} ({e}); spawning it the plain way");
            let mut plain = look.clone();
            plain.config = None;
            return spawn_car(g, model, Some(plain));
        }
    }
    // The new vehicle: near the spot, created with this configuration, not the player's own.
    let find = move |g: &Game<'_>| -> Option<zrox::ScriptHandle> {
        let mine = g.player().ok()?.vehicle().ok()?.and_then(|v| v.handle().ok());
        g.nearby_vehicles(60.0).ok()?.into_iter().find_map(|v| {
            let h = v.handle().ok()?;
            let near = v.position().ok()?.distance(at) < 12.0;
            (near && Some(h) != mine && v.creation_config().ok().flatten().map(|c| c.0) == Some(config)).then_some(h)
        })
    };
    g.when(CONFIGURED_WAIT_MS, move |g| find(g).is_some(), move |g, found| {
        let Some(h) = find(g).filter(|_| found) else {
            zrox::log!("spawn: the game didn't create configuration {config:08x} in time; spawning it the plain way");
            say(g, "Couldn't get that exact look; spawning the model instead");
            let mut plain = look.clone();
            plain.config = None;
            return spawn_car(g, model, Some(plain));
        };
        zrox::log!("spawn: the game created configuration {config:08x}");
        seat_in_new_vehicle(g, h, old, Some(look.clone()))
    });
    Ok(())
}

/// Spawns a vehicle of `model` ahead of the player and seats them in it; with `look`, styled as
/// saved (a saved configuration goes through the game's own creator).
fn spawn_car(g: &Game<'_>, model: Model, look: Option<CarLook>) -> Result<()> {
    if exact_look_on(g) {
        if let Some(cfg) = look.as_ref().and_then(|l| l.config) {
            if let Some(l) = look.clone() {
                return spawn_configured(g, model, l, cfg);
            }
        }
    }
    let me = g.player()?;
    // From a vehicle: the new one goes further ahead, and the old one is removed once the player
    // is in the new one.
    let old = match me.vehicle()? {
        Some(v) => Some(v.handle()?),
        None => None,
    };
    let distance = if old.is_some() { SPAWN_DISTANCE_FROM_VEHICLE_M } else { SPAWN_DISTANCE_M };
    let car = g.spawn_vehicle(model, me.ahead(distance)?, me.heading()?)?;
    let h = car.handle()?;
    // The game's seat command first clears the player's tasks, their control included; seating a
    // vehicle that isn't in the world yet then fails and leaves the player unable to walk. So wait
    // until it is, and give the player their control back if seating fails all the same.
    seat_in_new_vehicle(g, h, old, look)
}

/// Waits until the new vehicle `h` is ready, styles it with `look`, seats the player in it and
/// removes the vehicle they were in (`old`).
fn seat_in_new_vehicle(g: &Game<'_>, h: zrox::ScriptHandle, old: Option<zrox::ScriptHandle>, look: Option<CarLook>) -> Result<()> {
    g.when(
        VEHICLE_READY_WAIT_MS,
        move |g| g.vehicle_from_handle(h).is_some_and(|v| g.vehicle_ready(&v)),
        move |g, ready| {
            let Some(car) = g.vehicle_from_handle(h) else { return Ok(()) };
            let me = g.player()?;
            if let Some(look) = &look {
                look.apply(&car);
            }
            // Spawned vehicles never have a tracker.
            keep_tracker_off(g, h);
            if !ready {
                zrox::log!("spawn: the vehicle never got ready; not seating the player");
                say(g, "The vehicle is there, but not ready to get in yet: walk up to it");
                return Ok(());
            }
            if !can_sit_in(&car) {
                zrox::log!("spawn: not seating the player: no driver's seat, or a remote-controlled vehicle");
                say(g, "Spawned. Not putting you in: it isn't driven from inside (a trailer, a drone or the like)");
                return Ok(());
            }
            if let Err(e) = me.enter(&car) {
                zrox::log!("spawn: couldn't seat the player ({e})");
                // Still in the old vehicle: leave them there. On foot: give them control back.
                if me.vehicle()?.is_none() {
                    let _ = me.clear_tasks();
                }
                say(g, "Couldn't put you in the vehicle: walk up to it");
                return Ok(());
            }
            if let Some(old) = old.filter(|_| DELETE_PREVIOUS.load(core::sync::atomic::Ordering::Relaxed)).and_then(|h| g.vehicle_from_handle(h)) {
                if old.handle().ok() != Some(h) {
                    match old.entity().delete() {
                        Ok(()) => zrox::log!("spawn: removed the vehicle the player was in"),
                        Err(e) => zrox::log!("spawn: couldn't remove the previous vehicle: {e}"),
                    }
                }
            }
            Ok(())
        },
    );
    Ok(())
}

/// Takes the tracker off vehicle `h` now and keeps it off (the game puts it back) for as long as
/// the vehicle exists. Once per vehicle.
fn keep_tracker_off(g: &Game<'_>, h: zrox::ScriptHandle) {
    static WATCHED: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    // The last few vehicles watched (their handles' first words), so one vehicle isn't watched twice.
    let key = h.0[0] ^ h.0[1].rotate_left(17);
    if WATCHED.swap(key, core::sync::atomic::Ordering::Relaxed) == key {
        return;
    }
    if let Some(v) = g.vehicle_from_handle(h) {
        let _ = v.remove_tracker();
    }
    g.every(250, move |g| match g.vehicle_from_handle(h) {
        Some(v) => {
            let _ = v.remove_tracker();
            Ok(Flow::Continue)
        }
        None => Ok(Flow::Stop),
    });
}

/// Spawn vehicle > Delete previous vehicle: the vehicle you were in goes when you spawn another.
static DELETE_PREVIOUS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// How many vehicles are saved.
fn car_count(g: &Game<'_>) -> usize {
    g.store().get("cars").and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// Saved vehicle `n` (from 1): its name, model and look.
fn saved_car(g: &Game<'_>, n: usize) -> Option<(String, Model, CarLook)> {
    let v = g.store().get(&alloc::format!("car.{n}"))?;
    let (m, look) = v.split_once('|')?;
    let model = Model::from_hash(u64::from_str_radix(m, 16).ok()?);
    let name = g.store().get(&alloc::format!("car.{n}.name")).unwrap_or_else(|| alloc::format!("Vehicle {n}"));
    Some((name, model, CarLook::decode(look)))
}

/// Removes saved vehicle `n`, moving the later ones down.
fn delete_car(g: &Game<'_>, n: usize) -> Result<()> {
    let count = car_count(g);
    for k in n..count {
        for suffix in ["", ".name"] {
            match g.store().get(&alloc::format!("car.{}{suffix}", k + 1)) {
                Some(v) => g.store().set(&alloc::format!("car.{k}{suffix}"), v)?,
                None => {
                    let _ = g.store().remove(&alloc::format!("car.{k}{suffix}"));
                }
            }
        }
    }
    for suffix in ["", ".name"] {
        let _ = g.store().remove(&alloc::format!("car.{count}{suffix}"));
    }
    g.store().set("cars", count.saturating_sub(1))?;
    Ok(())
}

/// Switches "never wanted" on or off (the menu toggle and F8).
fn set_never_wanted(g: &Game<'_>, on: bool) -> Result<()> {
    g.player()?.never_wanted(on)?;
    NEVER_WANTED.store(on, core::sync::atomic::Ordering::Relaxed);
    zrox::log!("never wanted: {}", if on { "on" } else { "off" });
    Ok(())
}

/// Whether the player can sit in `v` and drive it. Not trailers (no driver's seat), nor drones and
/// other remote-controlled vehicles: seated in one, the player becomes it and their character is
/// hidden away. Those have no doors and no passenger seat and aren't bikes; a few tiny one-seaters
/// (forklifts, go-karts) look the same and aren't seated either (walk up and get in).
fn can_sit_in(v: &zrox::Vehicle<'_>) -> bool {
    if !v.is_seat_free(zrox::Seat::Driver).unwrap_or(false) {
        return false;
    }
    let doors = v.door_count().unwrap_or(0);
    let passengers = v.passenger_seats().unwrap_or(0);
    let wheels = v.wheel_count().unwrap_or(0);
    !(doors == 0 && passengers == 0 && wheels != 2)
}

/// How far beside a vehicle "Get unstuck" puts the player.
const UNSTUCK_SIDE_M: f32 = 3.0;

// Menu pages, and the rows of the fixed pages.
const MAIN: u32 = 0;
const SPAWN: u32 = 1;
const PLAYER: u32 = 2;
const VEHICLE: u32 = 3;
const WEAPONS: u32 = 4;
const WORLD: u32 = 5;
const WEATHER: u32 = 6;
/// Spawn vehicle: the categories, then one category's vehicles ([`SPAWN`]).
const SPAWN_CATS: u32 = 33;
/// Weapons: one category's weapons (the Weapons page lists the categories).
const WEAPON_LIST: u32 = 35;

/// The spawner's categories, most wanted first: (name, the game's vehicle classes in it).
const SPAWN_CATEGORIES: [(&str, &[u8]); 26] = [
    ("Super", &[7]),
    ("Sports", &[6]),
    ("Muscle", &[4]),
    ("Sports classics", &[5]),
    ("Coupes", &[3]),
    ("Sedans", &[1]),
    ("Compacts", &[0]),
    ("SUVs", &[2]),
    ("Pickups", &[29]),
    ("Trucks & commercial", &[20]),
    ("Trailers", &[]),
    ("Off-road", &[9]),
    ("Vans", &[12]),
    ("Motorcycles", &[8]),
    ("Emergency", &[18]),
    ("Military", &[19]),
    ("Helicopters", &[15]),
    ("Planes", &[16]),
    ("Boats", &[14]),
    ("Industrial", &[10]),
    ("Utility", &[11]),
    ("Service", &[17]),
    ("Bicycles", &[13]),
    ("Carts", &[23]),
    ("Trains", &[21]),
    ("Other", &[]),
];
const CAT_TRAILERS: usize = 10;
const CAT_OTHER: usize = 25;

/// A vehicle's category in [`SPAWN_CATEGORIES`]: trailers by name, the rest by the game's own
/// vehicle class (see `Game::vehicle_kinds`); anything else is Other.
fn spawn_category(class: u8, name: &str) -> usize {
    let n = name.to_ascii_lowercase();
    if n.contains("trailer") || n.contains("tanker") {
        return CAT_TRAILERS;
    }
    SPAWN_CATEGORIES.iter().position(|(_, cs)| cs.contains(&class)).unwrap_or(CAT_OTHER)
}

/// The Weapons page's categories, most used first (any others go after them).
const WEAPON_CATEGORY_ORDER: [&str; 12] = [
    "Pistols", "SMGs", "Assault rifles", "Shotguns", "Sniper rifles", "Machine guns", "Launchers", "Heavy weapons", "Throwables", "Melee", "Stun guns", "Other",
];

/// A weapon's category: launchers by name (grenade, rocket, homing and other launchers, RPGs),
/// whatever group the game puts them in; the rest by their group.
fn weapon_category(w: &WeaponModel) -> String {
    let n = w.name.to_ascii_lowercase();
    if ["launcher", "rpg", "rocket", "bazooka", "homing", "missile", "glr", "h-at"].iter().any(|k| n.contains(k)) {
        return String::from("Launchers");
    }
    weapon_category_name(&w.group)
}

/// A weapon group's name as a category ("Pistol" -> "Pistols").
fn weapon_category_name(group: &str) -> String {
    let g = group.to_ascii_lowercase();
    let name = if g.is_empty() {
        "Other"
    } else if g.contains("pistol") || g.contains("handgun") || g.contains("revolver") {
        "Pistols"
    } else if g.contains("smg") || g.contains("submachine") || g.contains("sub-machine") {
        "SMGs"
    } else if g.contains("shotgun") {
        "Shotguns"
    } else if g.contains("sniper") {
        "Sniper rifles"
    } else if g.contains("machine gun") || g == "mg" || g.contains("lmg") {
        "Machine guns"
    } else if g.contains("rifle") {
        "Assault rifles"
    } else if g.contains("launcher") {
        "Launchers"
    } else if g.contains("heavy") {
        "Heavy weapons"
    } else if g.contains("throw") || g.contains("explosive") || g.contains("grenade") {
        "Throwables"
    } else if g.contains("melee") || g.contains("unarmed") {
        "Melee"
    } else if g.contains("stun") {
        "Stun guns"
    } else {
        return String::from(group);
    };
    String::from(name)
}
const MAIN_WEAPONS: usize = 2;
const MAIN_WORLD: usize = 4;
const MAIN_CAMERA: usize = 6;
const MAIN_GRAPHICS: usize = 7;
const MAIN_SETTINGS: usize = 8;
const MAIN_UNLOAD: usize = 9;
/// Graphics: the game's own picture effects.
const GRAPHICS: u32 = 31;
const SETTINGS: u32 = 20;
const SETTINGS_PICK: u32 = 21;
/// Menu settings > Theme.
const THEME_PICK: u32 = 32;

/// One look setting of the menu: its style key, its name, its choices `(name, value)` and the
/// default value. Colours are `RRGGBB`.
struct StyleField {
    key: &'static str,
    label: &'static str,
    options: &'static [(&'static str, &'static str)],
    default: &'static str,
}

/// "Highlight color" value meaning "the menu color".
const SAME_AS_MENU: &str = "accent";

const STYLE_FIELDS: [StyleField; 8] = [
    StyleField {
        key: "accent",
        label: "Menu color",
        options: &[
            ("Green", "2FD46B"), ("Blue", "3D8BFF"), ("Red", "E5383B"), ("Purple", "9B5DE5"), ("Pink", "F15BB5"),
            ("Orange", "FF8C1A"), ("Yellow", "F9C80E"), ("Cyan", "00D1D1"), ("White", "F2F2F2"),
        ],
        default: "2FD46B",
    },
    StyleField {
        key: "text",
        label: "Text color",
        options: &[
            ("White", "F2F2F2"), ("Light grey", "C8C8C8"), ("Yellow", "FFE066"), ("Cyan", "7FE7FF"),
            ("Green", "9DFFB0"), ("Pink", "FFB3D9"), ("Orange", "FFC48A"),
        ],
        default: "F2F2F2",
    },
    StyleField {
        key: "highlight",
        label: "Highlight color",
        options: &[("White", "F2F2F2"), ("Same as menu color", SAME_AS_MENU), ("Light grey", "BDBDBD"), ("Yellow", "FFE066")],
        default: "F2F2F2",
    },
    StyleField {
        key: "panel",
        label: "Background color",
        options: &[
            ("Black", "000000"), ("Dark grey", "1A1A1A"), ("Navy", "0B1430"), ("Dark purple", "1E0B2E"),
            ("Dark red", "2A0707"), ("Dark green", "062012"), ("Dark blue", "06223A"),
        ],
        default: "000000",
    },
    StyleField {
        key: "panel_alpha",
        label: "Background opacity",
        options: &[("20%", "0.2"), ("40%", "0.4"), ("60%", "0.6"), ("82% (default)", "0.82"), ("95%", "0.95"), ("100%", "1")],
        default: "0.82",
    },
    StyleField {
        key: "opacity",
        label: "Menu opacity",
        options: &[("40%", "0.4"), ("60%", "0.6"), ("80%", "0.8"), ("100% (default)", "1")],
        default: "1",
    },
    StyleField {
        key: "scale",
        label: "Menu size",
        options: &[("Small", "1"), ("Medium", "1.25"), ("Large (default)", "1.5"), ("Larger", "1.75"), ("Huge", "2")],
        default: "1.5",
    },
    StyleField {
        key: "layout",
        label: "Menu look",
        options: &[("Menyoo (default)", "menyoo"), ("VITrainer", "vitrainer")],
        default: "menyoo",
    },
];

/// One of Menyoo DX12's 16 menu themes (MIT, (c) 2026 joeplenty): the title box, background,
/// title text, option text, highlighted text, counter text and highlight colours.
struct Theme {
    name: &'static str,
    titlebox: &'static str,
    panel: &'static str,
    panel_alpha: &'static str,
    title_text: &'static str,
    text: &'static str,
    text_highlight: &'static str,
    count_text: &'static str,
    highlight: &'static str,
    highlight_alpha: &'static str,
    thin_line: bool,
}

const THEMES: [Theme; 16] = [
    Theme { name: "Menyoo Classic Cyan", titlebox: "00FFFF", panel: "0A0A0A", panel_alpha: "0.78", title_text: "FFFFFF", text: "FFFFFF", text_highlight: "000000", count_text: "FFFFFF", highlight: "FFFFFF", highlight_alpha: "0.83", thin_line: true },
    Theme { name: "GTA Neon Revamp", titlebox: "00E0F5", panel: "0A0A0E", panel_alpha: "0.83", title_text: "FFFFFF", text: "FFFFFF", text_highlight: "000000", count_text: "FFFFFF", highlight: "FFFFFF", highlight_alpha: "0.87", thin_line: true },
    Theme { name: "Coastal City Sunset", titlebox: "EB308C", panel: "0E0814", panel_alpha: "0.83", title_text: "FFFFFF", text: "FFF5FC", text_highlight: "0C0612", count_text: "FFFFFF", highlight: "FFE8F4", highlight_alpha: "0.88", thin_line: true },
    Theme { name: "Midnight Neon", titlebox: "2A1260", panel: "080A12", panel_alpha: "0.85", title_text: "5CF2FF", text: "EEF6FF", text_highlight: "0A0C16", count_text: "5CF2FF", highlight: "58ECFF", highlight_alpha: "0.86", thin_line: true },
    Theme { name: "Black & Green", titlebox: "000000", panel: "000000", panel_alpha: "0.51", title_text: "00FF64", text: "00FF64", text_highlight: "000000", count_text: "00FF64", highlight: "00FF64", highlight_alpha: "0.82", thin_line: false },
    Theme { name: "Black & Teal", titlebox: "000000", panel: "000000", panel_alpha: "0.65", title_text: "00FFFF", text: "00FFFF", text_highlight: "000000", count_text: "00FFFF", highlight: "00FFFF", highlight_alpha: "0.73", thin_line: false },
    Theme { name: "Black & Red", titlebox: "000000", panel: "000000", panel_alpha: "0.71", title_text: "FF2020", text: "FF4040", text_highlight: "FFFFFF", count_text: "FF3030", highlight: "DC1414", highlight_alpha: "0.65", thin_line: false },
    Theme { name: "Black & White", titlebox: "000000", panel: "000000", panel_alpha: "0.55", title_text: "FFFFFF", text: "FFFFFF", text_highlight: "000000", count_text: "FFFFFF", highlight: "FFFFFF", highlight_alpha: "0.75", thin_line: false },
    Theme { name: "Black & Yellow", titlebox: "000000", panel: "000000", panel_alpha: "0.55", title_text: "FFFF64", text: "FFFF64", text_highlight: "000000", count_text: "FFFF64", highlight: "FFFF64", highlight_alpha: "0.75", thin_line: false },
    Theme { name: "White & Green", titlebox: "FFFFFF", panel: "000000", panel_alpha: "0.57", title_text: "00D255", text: "00FF64", text_highlight: "000000", count_text: "00B44B", highlight: "00FF7D", highlight_alpha: "0.73", thin_line: false },
    Theme { name: "White & Teal", titlebox: "FFFFFF", panel: "000000", panel_alpha: "0.57", title_text: "00C3D7", text: "00FFFF", text_highlight: "000000", count_text: "00B9C8", highlight: "00FFFF", highlight_alpha: "0.73", thin_line: false },
    Theme { name: "White & Red", titlebox: "FFFFFF", panel: "000000", panel_alpha: "0.71", title_text: "E11010", text: "FFFFFF", text_highlight: "FFFFFF", count_text: "D21010", highlight: "E11414", highlight_alpha: "0.73", thin_line: false },
    Theme { name: "White & Black", titlebox: "FFFFFF", panel: "000000", panel_alpha: "0.65", title_text: "000000", text: "FFFFFF", text_highlight: "000000", count_text: "000000", highlight: "FFFFFF", highlight_alpha: "0.78", thin_line: false },
    Theme { name: "White & Yellow", titlebox: "FFFFFF", panel: "000000", panel_alpha: "0.57", title_text: "D2AF00", text: "FFFF64", text_highlight: "000000", count_text: "B49600", highlight: "FFFF64", highlight_alpha: "0.73", thin_line: false },
    Theme { name: "Halloween", titlebox: "16A112", panel: "603E94", panel_alpha: "0.73", title_text: "FF3300", text: "FFFFFF", text_highlight: "000000", count_text: "FF3300", highlight: "FF5C18", highlight_alpha: "0.76", thin_line: false },
    Theme { name: "Elegant Purple", titlebox: "6600CC", panel: "0A0A0A", panel_alpha: "0.92", title_text: "FFFFFF", text: "FFFFFF", text_highlight: "000000", count_text: "FFFFFF", highlight: "FFFFFF", highlight_alpha: "0.83", thin_line: true },
];

/// The look keys only a theme sets (on top of [`STYLE_FIELDS`]).
const THEME_KEYS: [&str; 5] = ["title_text", "text_highlight", "count_text", "highlight_alpha", "thin_line"];

/// Puts theme `t` in the store as the menu's look.
fn apply_theme(g: &Game<'_>, t: &Theme) -> Result<()> {
    let s = g.store();
    s.set("style.accent", t.titlebox)?;
    s.set("style.panel", t.panel)?;
    s.set("style.panel_alpha", t.panel_alpha)?;
    s.set("style.text", t.text)?;
    s.set("style.highlight", t.highlight)?;
    s.set("style.title_text", t.title_text)?;
    s.set("style.text_highlight", t.text_highlight)?;
    s.set("style.count_text", t.count_text)?;
    s.set("style.highlight_alpha", t.highlight_alpha)?;
    s.set("style.thin_line", if t.thin_line { "1" } else { "0" })?;
    s.set("style.theme", t.name)?;
    Ok(())
}

/// The value of a look setting: saved, or its default.
fn style_value(g: &Game<'_>, f: &StyleField) -> String {
    g.store().get(&alloc::format!("style.{}", f.key)).unwrap_or_else(|| f.default.into())
}

/// `RRGGBB` with every channel scaled by `pct` percent.
fn shade(hex: &str, pct: u32) -> String {
    let c = u32::from_str_radix(hex, 16).unwrap_or(0);
    let ch = |shift: u32| (((c >> shift) & 0xFF) * pct / 100).min(255);
    alloc::format!("{:02X}{:02X}{:02X}", ch(16), ch(8), ch(0))
}

/// The menu's look as saved, for [`Game::set_menu_style`].
fn style_spec(g: &Game<'_>) -> String {
    let v = |i: usize| style_value(g, &STYLE_FIELDS[i]);
    let accent = v(0);
    let text = v(1);
    let highlight = match v(2) {
        h if h == SAME_AS_MENU => accent.clone(),
        h => h,
    };
    let mut spec = alloc::format!(
        "name=VITrainer 1.0\naccent={accent}\naccent_dark={}\ntext={text}\ntext_dim={}\nhighlight={highlight}\ntext_highlight=0C0C0C",
        shade(&accent, 55),
        shade(&text, 63),
    );
    for i in 3..STYLE_FIELDS.len() {
        spec.push_str(&alloc::format!("\n{}={}", STYLE_FIELDS[i].key, v(i)));
    }
    // A theme's own colours (the title text, the highlighted text, the counter...).
    for k in THEME_KEYS {
        if let Some(val) = g.store().get(&alloc::format!("style.{k}")) {
            spec.push_str(&alloc::format!("\n{k}={val}"));
        }
    }
    spec
}
/// Whether noclip is on (for the unload hook, which can't reach the menu's state).
static NOCLIP_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
// The World page's rows (after the extras module's rows go in). The waypoint teleport is in
// Teleport, the time of day and game speed in Time, weather & physics.
const WORLD_WEATHER: usize = 0;
// Row 1: Time, weather & physics (extras).
const WORLD_FREEZE: usize = 2;
const WORLD_CLEAR: usize = 3;
const WORLD_NO_NPCS: usize = 4;
// Row 5: Chaos (extras).
const WORLD_SKIP_CUTSCENE: usize = 6;
const WORLD_SKIP_MISSION: usize = 7;
const WORLD_SKIP_CHECKPOINT: usize = 8;
/// The radius "Clear area" clears, in metres.
const CLEAR_RADIUS: f32 = 60.0;
/// "No NPCs" clears this far: everything the game has loaded around the player.
const NO_NPCS_RADIUS: f32 = 500.0;
/// Rounds given with a weapon from the menu.
const MENU_AMMO: u32 = 250;
const MAIN_PLAYER: usize = 0;
const MAIN_VEHICLE: usize = 1;
// Vehicle page rows, most used first (rows 6-8 and 14-15 are the extras module's: tools, lights
// & paint, doors; autopilot, stunts).
/// Vehicle > Spawn vehicle (the spawner's categories).
const VEHICLE_SPAWN: usize = 1;
const VEHICLE_REPAIR: usize = 0;
const VEHICLE_FLIP: usize = 2;
const VEHICLE_INVINCIBLE: usize = 3;
const VEHICLE_NO_COSMETIC: usize = 4;
const VEHICLE_CUSTOM: usize = 5;
const VEHICLE_BOOST: usize = 9;
const VEHICLE_ENGINE: usize = 10;
const VEHICLE_POWER: usize = 11;
const VEHICLE_TRACKER: usize = 12;
const VEHICLE_CLONE_KEY: usize = 13;
const VEHICLE_SNAPSHOT: usize = 16;
/// Camera: Drift mode and its settings.
const CAMERA: u32 = 28;
const CAMERA_DRIFT: usize = 0;
const CAMERA_DRIFT_SETTINGS: usize = 1;
const DRIFT_SETTINGS: u32 = 29;
const DRIFT_PICK: u32 = 30;
/// Customization: the part slots of the vehicle you're in, and one slot's parts.
const CUSTOM: u32 = 26;
const CUSTOM_SLOT: u32 = 27;

/// One part slot of the vehicle on the Customization page.
#[derive(Clone, Debug)]
struct CustomSlot {
    slot: u32,
    name: String,
    group: u8,
    /// The parts the vehicle may fit here, in the game's order.
    items: Vec<u32>,
}

/// The group of slots the game's names don't place.
const OTHER_GROUP: u8 = vmod_names::GROUPS.len() as u8;

/// Every known slot hash: `slotid_vmod_<model>_base_<kind>` for each known model and kind, to
/// the kind's index in [`vmod_names::KINDS`].
fn slot_kinds() -> alloc::collections::BTreeMap<u32, u16> {
    let mut map = alloc::collections::BTreeMap::new();
    let mut name = String::new();
    for model in vmod_names::MODELS {
        for (i, (kind, _, _)) in vmod_names::KINDS.iter().enumerate() {
            name.clear();
            name.push_str("slotid_vmod_");
            name.push_str(model);
            name.push_str("_base_");
            name.push_str(kind);
            map.entry(zrox::hash::joaat(&name)).or_insert(i as u16);
        }
    }
    map
}

/// A vehicle part's name: the game's (remembered once seen, since the game loads some of its
/// shop text only in shops), else `None`.
fn part_name(g: &Game<'_>, hash: u32) -> Option<String> {
    let key = alloc::format!("vmodname.{hash:08x}");
    match g.item_display_name(hash) {
        Some(name) if !name.trim().is_empty() => {
            if g.store().get(&key).as_deref() != Some(name.as_str()) {
                let _ = g.store().set(&key, &name);
            }
            Some(name)
        }
        _ => g.store().get(&key),
    }
}
/// Where vehicle snapshots go: the folder of `VITrainer.log`.
const SNAPSHOT_DIR: &str = "G:\\Games\\Grand Theft Auto VI\\AMERICAS\\";
/// How much of the vehicle object a snapshot takes, and of each block it points to.
const SNAPSHOT_LEN: usize = 0x1000;
const SNAPSHOT_FOLLOW: usize = 64;
const SNAPSHOT_FOLLOW_LEN: usize = 0x400;
const CARS: u32 = 22;
const CAR_PICK: u32 = 23;
const SAVED_CHARS: u32 = 24;
const SAVED_CHAR_PICK: u32 = 25;
/// The power change "More power" applies, in percent.
const POWER_PERCENT: f32 = 50.0;
/// The speed "Boost" sends the vehicle forward at, in m/s (about 180 km/h).
const BOOST_SPEED: f32 = 50.0;
// Player page rows, most used first (rows 10-12 are the extras module's: abilities, animations,
// inventory items).
const PLAYER_INVINCIBLE: usize = 0;
const PLAYER_HEAL: usize = 1;
const PLAYER_CHARACTER: usize = 3;
const PLAYER_AMMO: usize = 4;
const PLAYER_STAMINA: usize = 5;
const PLAYER_RUN: usize = 6;
const PLAYER_NOCLIP: usize = 7;
const PLAYER_BULLET: usize = 12;
const PLAYER_FIRE: usize = 13;
const PLAYER_EXPLOSION: usize = 14;
const PLAYER_FALL: usize = 15;
const PLAYER_RAGDOLL: usize = 16;
const PLAYER_RELATIONSHIP: usize = 18;
const PLAYER_CRIMINAL: usize = 19;
/// Noclip speeds, m/s: normal and while sprint is held.
const NOCLIP_SPEED: f32 = 10.0;
const NOCLIP_FAST: f32 = 40.0;
const CHARACTER: u32 = 7;
const RELATIONSHIP: u32 = 8;
const CRIMINAL: u32 = 9;
const CLOTHES: u32 = 10;
const CLOTHES_PART: u32 = 11;
const MONEY: u32 = 12;
const WARDROBE: u32 = 13;
const WARDROBE_ITEM: u32 = 14;
const WARDROBE_LIST: u32 = 15;
const PEOPLE: u32 = 16;
const PEOPLE_SEEN: u32 = 17;
const PEOPLE_ALL: u32 = 18;
const PLAYER_UNSTUCK: usize = 17;
const PLAYER_WANTED: usize = 2;
/// How long "No stars" keeps the police from adding stars again.
const NO_STARS_GRACE_MS: u64 = 60_000;
const WANTED: u32 = 19;
/// Whether "never wanted" (F8) is on; the Wanted level page switches it off to raise the level.
static NEVER_WANTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The Player page's Wanted level row detail: "never wanted", or the stars you have.
fn wanted_detail(g: &Game<'_>) -> String {
    if NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed) {
        return String::from("never wanted");
    }
    match g.player().and_then(|me| me.wanted_level()) {
        Ok(0) | Err(_) => String::new(),
        Ok(n) => alloc::format!("{n} star{}", if n == 1 { "" } else { "s" }),
    }
}

/// Updates the Wanted level row on the Player page under the Wanted level page.
fn show_wanted_on_player_page(g: &Game<'_>, menu: &mut Menu) {
    let detail = wanted_detail(g);
    if let Some(p) = menu.open_page_mut(PLAYER) {
        if let Some(r) = p.rows.get(PLAYER_WANTED) {
            let mut rows = p.rows.clone();
            rows[PLAYER_WANTED] = r.clone().detail(detail);
            p.set_rows(rows);
        }
    }
}
/// "No cosmetic damage": the vehicle you're in keeps looking new.
static NO_COSMETIC: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// How often "No cosmetic damage" looks for new damage.
const NO_COSMETIC_MS: u64 = 100;
/// How often it smooths out dents and glass whatever it saw: the game keeps no damage number for
/// every vehicle (spawned ones have no parts), so a dent can come without anything to watch.
const NO_COSMETIC_SWEEP_MS: u64 = 300;

/// "Drift mode": a chase camera that swings round to where the vehicle is going, not where it's
/// pointing.
static DRIFT_MODE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// The drift camera's handle while it exists (-1: none), so unloading can hand the view back.
static DRIFT_CAM_ID: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(-1);

/// One Drift mode setting: its store key (`drift.<key>`), name, help and choices.
struct DriftField {
    key: &'static str,
    label: &'static str,
    description: &'static str,
    options: &'static [(&'static str, f32)],
    default: f32,
}

/// The Drift mode settings, in menu order (the indexes are the `DRIFT_*` constants).
const DRIFT_FIELDS: [DriftField; 17] = [
    DriftField {
        key: "mode",
        label: "Camera position",
        description: "Locked, swings with slides: stays behind the car and turns with it, level with the horizon, easing a little to the side in a slide so the car shows its angle and front tires. Locked to the rear: fixed straight behind, tilting with the body. Free: turns to your path on its own, not with the car.",
        options: &[("Locked, swings with slides", 0.0), ("Locked to the rear", 1.0), ("Free, follows your path", 2.0)],
        default: 0.0,
    },
    DriftField {
        key: "swing_amount",
        label: "Swing amount",
        description: "Locked, swings with slides: how much of the slide's angle the camera turns. Less shows more of the car's side and front tires.",
        options: &[("10%", 0.10), ("25%", 0.25), ("40%", 0.40), ("50%", 0.50), ("75%", 0.75), ("100%", 1.0)],
        default: 0.5,
    },
    DriftField {
        key: "angle",
        label: "Max swing angle",
        description: "How far the camera may swing away from the nose to follow your path. Wider shows more of a big slide. (not with Locked to the rear)",
        options: &[("45\u{b0}", 45.0), ("60\u{b0}", 60.0), ("75\u{b0}", 75.0), ("90\u{b0}", 90.0), ("110\u{b0}", 110.0), ("135\u{b0}", 135.0), ("160\u{b0}", 160.0)],
        default: 90.0,
    },
    DriftField {
        key: "feel",
        label: "Swing feel",
        description: "How eagerly it swings to your path: calm smooths out quick flicks, aggressive snaps right onto them. (not with Locked to the rear)",
        options: &[("Very calm", 1.5), ("Calm", 2.2), ("Normal", 3.0), ("Quick", 4.5), ("Aggressive", 6.5), ("Very aggressive", 10.0)],
        default: 4.5,
    },
    DriftField {
        key: "swing_speed",
        label: "Max swing speed",
        description: "The fastest it ever turns, so a spin or a crash can't whip it round. (not with Locked to the rear)",
        options: &[("60\u{b0}/s", 60.0), ("90\u{b0}/s", 90.0), ("120\u{b0}/s", 120.0), ("180\u{b0}/s", 180.0), ("270\u{b0}/s", 270.0), ("No limit", 2000.0)],
        default: 180.0,
    },
    DriftField {
        key: "distance",
        label: "Distance",
        description: "How far behind the vehicle it rides.",
        options: &[("Very close", 3.8), ("Close", 5.0), ("Normal", 6.2), ("Far", 7.5), ("Very far", 9.5)],
        default: 6.2,
    },
    DriftField {
        key: "height",
        label: "Height",
        description: "How high above the vehicle it rides.",
        options: &[("Low", 1.1), ("Normal", 1.9), ("High", 2.7), ("Very high", 3.6)],
        default: 1.9,
    },
    DriftField {
        key: "ahead",
        label: "Look ahead",
        description: "How far down your path it aims: further shows more road, nearer keeps the vehicle centred.",
        options: &[("Near", 2.5), ("Normal", 5.0), ("Far", 8.0), ("Very far", 12.0)],
        default: 2.5,
    },
    DriftField {
        key: "look_height",
        label: "Tilt",
        description: "Where it aims up or down: low looks down at the vehicle, high looks over it at the road.",
        options: &[("Down", 0.0), ("Slightly down", 0.4), ("Normal", 0.8), ("Level", 1.4), ("Up", 2.0)],
        default: 0.8,
    },
    DriftField {
        key: "fov",
        label: "Field of view",
        description: "How wide it sees, in degrees. \"Game's\" keeps the gameplay camera's own.",
        options: &[
            ("Game's", 0.0), ("40", 40.0), ("45", 45.0), ("50", 50.0), ("55", 55.0), ("60", 60.0), ("65", 65.0),
            ("70", 70.0), ("75", 75.0), ("80", 80.0), ("90", 90.0), ("100", 100.0),
        ],
        default: 40.0,
    },
    DriftField {
        key: "fov_speed",
        label: "Widen with speed",
        description: "Widens the view the faster you go (up to 20\u{b0} more), for a sense of speed.",
        options: &[("Off", 0.0), ("Light", 0.15), ("Medium", 0.3), ("Strong", 0.5)],
        default: 0.15,
    },
    DriftField {
        key: "fov_slide",
        label: "Widen in slides",
        description: "Widens the view the further you slide (the most at the max swing angle), to keep the road in sight.",
        options: &[("Off", 0.0), ("Light (+5\u{b0})", 5.0), ("Medium (+10\u{b0})", 10.0), ("Strong (+15\u{b0})", 15.0)],
        default: 0.0,
    },
    DriftField {
        key: "pull_back",
        label: "Pull back with speed",
        description: "On the gas (RT / W), rides further back the faster you go (up to 5 m more); off the gas it pushes back in.",
        options: &[("Off", 0.0), ("Light", 0.03), ("Medium", 0.06), ("Strong", 0.1)],
        default: 0.06,
    },
    DriftField {
        key: "pull_out",
        label: "Pull back speed",
        description: "How quickly it pulls back while you're on the gas.",
        options: &[("Slow", 0.8), ("Normal", 1.5), ("Quick", 3.0), ("Fast", 5.0)],
        default: 3.0,
    },
    DriftField {
        key: "push_in",
        label: "Push forward speed",
        description: "How quickly it pushes back in towards the car when you come off the gas.",
        options: &[("Very slow", 0.3), ("Slow", 0.6), ("Normal", 1.2), ("Quick", 2.5), ("Fast", 4.5), ("Instant", 15.0)],
        default: 1.2,
    },
    DriftField {
        key: "min_speed",
        label: "Swing above",
        description: "Below this speed it stays behind the nose (a near-stopped car has no clear path). (not with Locked to the rear)",
        options: &[("5 km/h", 1.4), ("11 km/h", 3.0), ("20 km/h", 5.5), ("30 km/h", 8.3), ("50 km/h", 13.9)],
        default: 3.0,
    },
    DriftField {
        key: "blend",
        label: "Blend in and out",
        description: "How long it takes to blend from and back to the game's camera.",
        options: &[("Instant", 0.0), ("Quick (0.25 s)", 250.0), ("Normal (0.5 s)", 500.0), ("Slow (1 s)", 1000.0)],
        default: 1000.0,
    },
];
const DRIFT_LOCKED: usize = 0;
const DRIFT_SWING_AMOUNT: usize = 1;
const DRIFT_ANGLE: usize = 2;
const DRIFT_FEEL: usize = 3;
const DRIFT_SWING_SPEED: usize = 4;
const DRIFT_DISTANCE: usize = 5;
const DRIFT_HEIGHT: usize = 6;
const DRIFT_AHEAD: usize = 7;
const DRIFT_LOOK_HEIGHT: usize = 8;
const DRIFT_FOV: usize = 9;
const DRIFT_FOV_SPEED: usize = 10;
const DRIFT_FOV_SLIDE: usize = 11;
const DRIFT_PULL_BACK: usize = 12;
const DRIFT_PULL_OUT: usize = 13;
const DRIFT_PUSH_IN: usize = 14;
const DRIFT_MIN_SPEED: usize = 15;
const DRIFT_BLEND: usize = 16;
/// How far the gas (RT / W, 0 to 1) must be pressed to count as on the gas.
const DRIFT_ON_GAS: f32 = 0.15;
/// The most "Widen with speed" adds (degrees).
const DRIFT_MAX_FOV_SPEED: f32 = 20.0;
/// How quickly the field of view follows speed and slides (per second).
const DRIFT_FOV_FOLLOW: f32 = 3.0;
/// The most "Pull back with speed" adds (m).
const DRIFT_MAX_PULL_BACK: f32 = 5.0;
/// How long the drift camera may be off screen while it should show before it takes the screen
/// back, at once (ms): the game sometimes hands the view to its own camera.
const DRIFT_RECOVER_MS: u64 = 0;
/// How long the game may report no vehicle under you before the drift camera hands the view back
/// (ms): it does for a moment now and then while you drive, and only getting out should end it.
const DRIFT_OUT_MS: u64 = 1500;
/// Locked, swings with slides: how quickly the camera levels out a lean (per second).
const DRIFT_LEVEL_FOLLOW: f32 = 2.5;

/// The current Drift mode settings (f32 bits), loaded from the store at start.
static DRIFT_VALUES: [core::sync::atomic::AtomicU32; 17] = [const { core::sync::atomic::AtomicU32::new(0) }; 17];

fn drift(i: usize) -> f32 {
    f32::from_bits(DRIFT_VALUES[i].load(core::sync::atomic::Ordering::Relaxed))
}

fn set_drift(i: usize, v: f32) {
    DRIFT_VALUES[i].store(v.to_bits(), core::sync::atomic::Ordering::Relaxed);
}

/// Loads the Drift mode settings: the saved choice of each, else its default.
fn load_drift_settings(g: &Game<'_>) {
    for (i, f) in DRIFT_FIELDS.iter().enumerate() {
        let v = g
            .store()
            .get(&alloc::format!("drift.{}", f.key))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(f.default);
        set_drift(i, v);
    }
}

/// A flat (horizontal) unit vector, `None` if `v` is about vertical or zero.
fn flat_unit(v: zrox::Vec3) -> Option<zrox::Vec3> {
    let len = libm::sqrtf(v.x * v.x + v.y * v.y);
    (len > 1e-3).then(|| zrox::Vec3::new(v.x / len, v.y / len, 0.0))
}

/// Turns the flat unit vector `v` by `a` radians (counter-clockwise seen from above).
fn turn(v: zrox::Vec3, a: f32) -> zrox::Vec3 {
    let (s, c) = (libm::sinf(a), libm::cosf(a));
    zrox::Vec3::new(v.x * c - v.y * s, v.x * s + v.y * c, 0.0)
}

/// The signed angle from flat unit vector `a` to `b` (radians, counter-clockwise positive).
fn angle_between(a: zrox::Vec3, b: zrox::Vec3) -> f32 {
    libm::atan2f(a.x * b.y - a.y * b.x, a.x * b.x + a.y * b.y)
}

/// "Drift mode": while on and you drive, shows a camera riding behind the vehicle that turns
/// smoothly to the vehicle's direction of travel (its velocity) instead of where its nose points,
/// so you see down the road through a slide. The camera rides on the vehicle at an offset in the
/// world's axes: the game moves it with the vehicle every frame, but it never turns, tips or rolls
/// with the body (a slide, a bump or a crash doesn't throw it around); this only re-aims it, a
/// little at a time.
fn watch_drift_camera(g: &Game<'_>) {
    // The camera, the vehicle it is on, and whether it is locked to the rear.
    let mut cam: Option<(zrox::Camera, usize, bool)> = None;
    // The direction it looks (flat unit vector, world axes).
    let mut aim: Option<zrox::Vec3> = None;
    let mut last_ms: u64 = 0;
    let mut warned = false;
    // How often it gets to re-aim (logged once, over its first 5 s on): for tuning.
    let mut rate: Option<(u64, u32)> = None;
    // The gameplay camera's field of view when the drift camera came on, the one it shows now, and
    // how long it has been off screen (ms).
    let mut game_fov: f32 = 55.0;
    let mut shown_fov: f32 = 0.0;
    let mut off_screen_ms: u64 = 0;
    // How long the game has reported no vehicle under the player (ms).
    let mut out_ms: u64 = 0;
    // The camera was lost while it should show: the next one cuts straight in, at the same aim.
    let mut replace: Option<(usize, bool)> = None;
    let mut logged_kept: usize = 0;
    // How far it has pulled back with speed (m).
    let mut pulled: f32 = 0.0;
    // Locked, swings with slides: the camera's angle off the nose (radians, counter-clockwise).
    let mut swing: f32 = 0.0;
    // Locked, swings with slides: which way is up for the camera, in the vehicle's own axes, eased
    // towards the world's up so slow leans (hills, a held slide) are levelled out while quick
    // bumps ride with the body, the way Locked to the rear does.
    let mut level_up = zrox::Vec3::new(0.0, 0.0, 1.0);
    g.every(0, move |g| {
        // Errors (a vehicle gone mid-frame, no free camera) skip a frame; the watch goes on.
        let r: Result<()> = (|| {
            let now = g.now_ms();
            let dt = if last_ms == 0 { 0.0 } else { ((now - last_ms) as f32 / 1000.0).min(0.25) };
            last_ms = now;
            // The free camera has the view while it is on: the drift camera waits (taking the view
            // back every frame left the free camera unable to move), and comes back after.
            if extras::free_camera_on() {
                // Its camera goes entirely (left in place, it kept the view); a new one comes
                // when the free camera is switched off.
                if let Some((c, _, _)) = cam.take() {
                    zrox::Camera::stop_gliding();
                    c.destroy();
                    DRIFT_CAM_ID.store(-1, core::sync::atomic::Ordering::Relaxed);
                    zrox::log!("drift mode: the free camera has the view");
                }
                aim = None;
                last_ms = 0;
                return Ok(());
            }
            // Only two things end it: switching Drift mode off, or getting out of the vehicle.
            let on = DRIFT_MODE.load(core::sync::atomic::Ordering::Relaxed);
            let me = g.player().ok();
            let veh = if on { me.as_ref().and_then(|me| me.vehicle().ok().flatten()) } else { None };
            let Some(v) = veh else {
                if on && cam.is_some() {
                    out_ms += (dt * 1000.0) as u64;
                    if out_ms < DRIFT_OUT_MS {
                        return Ok(());
                    }
                }
                out_ms = 0;
                if let Some((c, _, _)) = cam.take() {
                    zrox::Camera::stop_gliding();
                    let _ = g.keep_cameras_on_screen(false);
                    let _ = g.stop_rendering_cameras(drift(DRIFT_BLEND) as u32);
                    zrox::Camera::stop_gliding();
                    c.destroy();
                    DRIFT_CAM_ID.store(-1, core::sync::atomic::Ordering::Relaxed);
                }
                aim = None;
                return Ok(());
            };
            out_ms = 0;
            let e = v.entity();
            let [right, fwd, up] = e.basis()?;
            let Some(nose) = flat_unit(fwd) else { return Ok(()) };
            let vel = e.velocity().unwrap_or_default();
            let speed = libm::sqrtf(vel.x * vel.x + vel.y * vel.y);
            let max_angle = drift(DRIFT_ANGLE).to_radians();
            // Where the camera wants to look, as an angle from the nose: along the path when moving
            // forwards (or sideways), behind the nose when slow or reversing.
            let target = match flat_unit(vel) {
                Some(path) if speed > drift(DRIFT_MIN_SPEED) && path.dot(nose) > -0.2 => {
                    angle_between(nose, path).clamp(-max_angle, max_angle)
                }
                _ => 0.0,
            };
            // 0: locked, swings with slides; 1: locked to the rear; 2: free (world axes).
            let mode = libm::roundf(drift(DRIFT_LOCKED)) as i32;
            // Locked modes ride in the vehicle's own axes (the game carries the camera round with
            // the body every frame); free rides in the world's.
            let locked = mode != 2;
            // A new vehicle, or a switch between following and locked, sets the camera up afresh.
            let new_vehicle = cam.as_ref().map(|(_, a, l)| (*a, *l)) != Some((e.address(), locked));
            // A replacement for a lost camera on the same vehicle keeps the aim and cuts in.
            let replacing = cam.is_none() && replace == Some((e.address(), locked));
            replace = None;
            // The aim is kept in world axes and eased towards the wanted direction (the nose turned
            // by `target`), never faster than DRIFT_MAX_SWING_SPEED, so the body's own spin doesn't
            // carry the camera round.
            let want = turn(nose, target);
            let dir = match aim {
                _ if locked => nose,
                Some(prev) if !new_vehicle || replacing => {
                    let gap = angle_between(prev, want);
                    let k = 1.0 - libm::expf(-drift(DRIFT_FEEL) * dt);
                    let limit = drift(DRIFT_SWING_SPEED).to_radians() * dt;
                    let step = (gap * k).clamp(-limit, limit);
                    let next = turn(prev, step);
                    // Never further than the max swing angle from the nose.
                    let off = angle_between(nose, next);
                    if off.abs() > max_angle { turn(nose, off.clamp(-max_angle, max_angle)) } else { next }
                }
                _ => want,
            };
            aim = Some(dir);
            let lift = zrox::Vec3::new(0.0, 0.0, 1.0);
            // Pull back with speed: on the gas it eases out to the speed's distance, off the gas it
            // eases back in.
            let on_gas = zrox::controls::value(g, zrox::controls::VEH_ACCELERATE) > DRIFT_ON_GAS;
            let (goal, pull_rate) = if on_gas {
                ((speed * drift(DRIFT_PULL_BACK)).min(DRIFT_MAX_PULL_BACK), drift(DRIFT_PULL_OUT))
            } else {
                (0.0, drift(DRIFT_PUSH_IN))
            };
            if new_vehicle && !replacing {
                pulled = 0.0;
            }
            // Coming off the gas never pulls it further out, and on the gas a drop in speed
            // doesn't push it in (only letting go does).
            let goal = if on_gas { goal.max(pulled) } else { goal };
            pulled += (goal - pulled) * (1.0 - libm::expf(-pull_rate * dt));
            let back = drift(DRIFT_DISTANCE) + pulled;
            // Locked, swings with slides: the camera's angle off the nose, eased towards a share
            // ("Swing amount") of the slide's angle (`target`).
            if mode == 0 {
                let want_swing = target * drift(DRIFT_SWING_AMOUNT);
                if new_vehicle && !replacing {
                    swing = want_swing;
                } else {
                    let k = 1.0 - libm::expf(-drift(DRIFT_FEEL) * dt);
                    let limit = drift(DRIFT_SWING_SPEED).to_radians() * dt;
                    swing += ((want_swing - swing) * k).clamp(-limit, limit);
                }
                swing = swing.clamp(-max_angle, max_angle);
            } else {
                swing = 0.0;
            }
            let cam_off = dir * -back + lift * drift(DRIFT_HEIGHT);
            let look_off = dir * drift(DRIFT_AHEAD) + lift * drift(DRIFT_LOOK_HEIGHT);
            // Locked: the offsets in the vehicle's own axes (x right, y forward, z up), so the game
            // turns the camera with the body every frame.
            let (local_cam, local_look) = if mode == 0 {
                // Swinging: the offsets turned by the swing, in the body's axes tipped towards a
                // smoothed "up". The game carries the camera with the body every frame and the
                // trainer only updates about 24 times a second, so levelling every bump at that
                // rate made the picture hiccup: only the slow lean is levelled now.
                let world_up = zrox::Vec3::new(right.z, fwd.z, up.z);
                if new_vehicle && !replacing {
                    level_up = world_up;
                } else {
                    let k = 1.0 - libm::expf(-DRIFT_LEVEL_FOLLOW * dt);
                    level_up = level_up + (world_up - level_up) * k;
                }
                let n = level_up.length().max(1e-3);
                let up_l = level_up * (1.0 / n);
                let f0 = zrox::Vec3::new(0.0, 1.0, 0.0) - up_l * up_l.y;
                let fwd_l = f0 * (1.0 / f0.length().max(1e-3));
                let right_l = zrox::Vec3::new(
                    fwd_l.y * up_l.z - fwd_l.z * up_l.y,
                    fwd_l.z * up_l.x - fwd_l.x * up_l.z,
                    fwd_l.x * up_l.y - fwd_l.y * up_l.x,
                );
                // Counter-clockwise (to the left) for a positive swing.
                let sdir = fwd_l * libm::cosf(swing) - right_l * libm::sinf(swing);
                (
                    sdir * -back + up_l * drift(DRIFT_HEIGHT),
                    sdir * drift(DRIFT_AHEAD) + up_l * drift(DRIFT_LOOK_HEIGHT),
                )
            } else {
                (zrox::Vec3::new(0.0, -back, drift(DRIFT_HEIGHT)), zrox::Vec3::new(0.0, drift(DRIFT_AHEAD), drift(DRIFT_LOOK_HEIGHT)))
            };
            // In slides the view widens by how far the path is off the nose.
            let path_angle = if speed > drift(DRIFT_MIN_SPEED) { target.abs() } else { 0.0 };
            // Field of view: the chosen (or the game's), widened with speed and with the slide.
            let slide_angle = if mode == 2 { angle_between(nose, dir).abs() } else { path_angle };
            let slide = (slide_angle / max_angle.max(0.01)).min(1.0);
            let fov_for = |base: f32| {
                (base + (speed * drift(DRIFT_FOV_SPEED)).min(DRIFT_MAX_FOV_SPEED) + slide * drift(DRIFT_FOV_SLIDE)).clamp(20.0, 120.0)
            };
            if new_vehicle {
                if let Some((c, _, _)) = cam.take() {
                    zrox::Camera::stop_gliding();
                    c.destroy();
                }
                let at = e.position()?;
                let gf = g.gameplay_camera().fov;
                game_fov = if (20.0..=110.0).contains(&gf) { gf } else { 55.0 };
                let base = if drift(DRIFT_FOV) > 0.0 { drift(DRIFT_FOV) } else { game_fov };
                let fov = fov_for(base);
                shown_fov = fov;
                off_screen_ms = 0;
                let c = g.create_camera(at + cam_off, zrox::look_rotation(at + cam_off, at + look_off), fov)?;
                if locked {
                    c.attach_to(&e, local_cam)?;
                    c.point_at(&e, local_look)?;
                } else {
                    c.attach_at_world_offset(&e, cam_off)?;
                    c.point_at_world_offset(&e, look_off)?;
                }
                // While the drift camera shows, the game's own requests to stop showing script
                // cameras (a script of its own letting go of its camera) are ignored.
                if let Err(err) = g.keep_cameras_on_screen(true) {
                    if !warned {
                        warned = true;
                        zrox::log!("drift mode: {err}");
                    }
                }
                let blend = if replacing { 0 } else { drift(DRIFT_BLEND) as u32 };
                if let Err(err) = g.render_cameras(&c, blend) {
                    zrox::Camera::stop_gliding();
                    c.destroy();
                    return Err(err);
                }
                cam = Some((c, e.address(), locked));
                DRIFT_CAM_ID.store(c.id(), core::sync::atomic::Ordering::Relaxed);
                zrox::log!("drift mode: camera on");
            } else if let Some((c, _, _)) = &cam {
                if !c.exists() {
                    // Something deleted it (the game clears script cameras now and then): set a new
                    // one up right away, cutting straight in at the same aim, so it doesn't blink.
                    replace = cam.take().map(|(_, a, l)| (a, l));
                    DRIFT_CAM_ID.store(-1, core::sync::atomic::Ordering::Relaxed);
                    zrox::log!("drift mode: the camera was removed; setting it up again");
                    return Ok(());
                }
                // Glide the offsets (no camera cut: the picture stays smooth); if the camera lost its
                // ride, set it up again.
                let (ride, look) = if locked { (local_cam, local_look) } else { (cam_off, look_off) };
                // Eased frame by frame by the camera hook: the trainer re-aims about 20 times a
                // second but the game draws more frames than that, and offsets set only at each
                // re-aim moved the camera in steps (worst in the swinging mode, where they change
                // all the time).
                if c.glide_offsets_smooth(ride, look).is_err() {
                    zrox::Camera::stop_gliding();
                    if locked {
                        c.attach_to(&e, local_cam)?;
                        c.point_at(&e, local_look)?;
                    } else {
                        c.attach_at_world_offset(&e, cam_off)?;
                        c.point_at_world_offset(&e, look_off)?;
                    }
                }
                let base = if drift(DRIFT_FOV) > 0.0 { drift(DRIFT_FOV) } else { game_fov };
                let target_fov = fov_for(base);
                let next_fov = shown_fov + (target_fov - shown_fov) * (1.0 - libm::expf(-DRIFT_FOV_FOLLOW * dt));
                if (next_fov - shown_fov).abs() > 0.02 {
                    shown_fov = next_fov;
                    let _ = c.set_fov(shown_fov);
                }
                let kept = g.camera_stops_ignored();
                if kept > logged_kept {
                    if logged_kept == 0 || kept >= logged_kept * 2 {
                        zrox::log!("drift mode: kept the camera on when the game tried to switch it off ({kept} times so far)");
                    }
                    logged_kept = kept;
                }
                // The game sometimes hands the view to a camera of its own: show ours again at
                // once, so Drift mode never switches off.
                if c.is_rendering() {
                    off_screen_ms = 0;
                } else {
                    off_screen_ms += (dt * 1000.0) as u64;
                    if off_screen_ms >= DRIFT_RECOVER_MS {
                        off_screen_ms = 0;
                        if g.render_cameras(c, 0).is_ok() {
                            zrox::log!("drift mode: the game took the view; showing the drift camera again");
                        }
                    }
                }
                match &mut rate {
                    None => rate = Some((now, 0)),
                    Some((from, n)) if *n != u32::MAX => {
                        *n += 1;
                        if now - *from >= 5000 {
                            zrox::log!("drift mode: re-aims {:.0} times a second", *n as f32 * 1000.0 / (now - *from) as f32);
                            *n = u32::MAX;
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        })();
        if let Err(e) = r {
            if !warned {
                warned = true;
                zrox::log!("drift mode: {e}");
            }
        }
        Ok(Flow::Continue)
    });
}

/// "No cosmetic damage": watches the vehicle you're in and, as soon as it takes damage, repairs
/// how it looks (dents, glass, loose parts) without restoring its health.
fn watch_cosmetic_damage(g: &Game<'_>) {
    let mut last: Option<(usize, u64)> = None;
    let mut since_sweep: u64 = 0;
    let mut reported = false;
    g.every(NO_COSMETIC_MS, move |g| {
        if !NO_COSMETIC.load(core::sync::atomic::Ordering::Relaxed) {
            last = None;
            return Ok(Flow::Continue);
        }
        let Ok(me) = g.player() else { return Ok(Flow::Continue) };
        let Some(v) = me.vehicle().ok().flatten() else {
            last = None;
            return Ok(Flow::Continue);
        };
        let addr = v.entity().address();
        let Ok(mark) = v.damage_mark() else { return Ok(Flow::Continue) };
        // A new vehicle gets its old damage cleared once, parts and all; the same one whenever its
        // parts change; dents and glass are smoothed out every sweep.
        since_sweep += NO_COSMETIC_MS;
        let r = if last != Some((addr, mark)) {
            since_sweep = 0;
            Some(v.fix_looks_with(true))
        } else if since_sweep >= NO_COSMETIC_SWEEP_MS {
            since_sweep = 0;
            Some(v.fix_looks_with(false))
        } else {
            None
        };
        if let Some(r) = r {
            if !reported {
                reported = true;
                match r {
                    Ok(()) => zrox::log!("no cosmetic damage: the game's repair systems answered"),
                    Err(e) => zrox::log!("no cosmetic damage: couldn't repair the looks ({e})"),
                }
            }
        }
        last = Some((addr, mark));
        Ok(Flow::Continue)
    });
}
/// The most person models "People seen" keeps.
const PEOPLE_SEEN_MAX: usize = 1500;
/// Wardrobe categories: the game's own wardrobe groups (from each item's category).
const CATEGORIES: [&str; 11] = wd_tables::GROUPS;
/// The order the Clothes page lists the groups in.
const CATEGORY_ORDER: [usize; 11] = [3, 4, 5, 2, 6, 0, 1, 8, 7, 9, 10];
/// Wardrobe "categories" after [`CATEGORIES`]: named items that fit none, pieces with no name, and
/// everything.
const CATEGORY_OTHER: usize = CATEGORIES.len();
const CATEGORY_UNNAMED: usize = CATEGORIES.len() + 1;
const CATEGORY_ALL: usize = CATEGORIES.len() + 2;
/// Wardrobe category: what people of the player's own model were seen wearing.
const CATEGORY_MODEL: usize = CATEGORIES.len() + 3;
/// The most pieces remembered per person model.
const MODEL_ITEMS_MAX: usize = 400;
/// The most items the wardrobe catalog keeps.
const SEEN_MAX: usize = 4000;
const PLAYER_MONEY: usize = 8;
/// The amounts on the Money page, in row order (the game takes at most 10,000,000 at once).
const CASH_AMOUNTS: [u32; 5] = [1_000, 10_000, 100_000, 1_000_000, 10_000_000];
/// Unnamed worn parts known to be clothing (most people's clothes have no item name).
const KNOWN_CLOTHING: [(u32, &str); 2] = [(0x016A_3A89, "Shorts"), (0xD4E2_C10D, "Shirt")];
/// Characters for the Character page: the name shown and the ped model.
const CHARACTERS: [(&str, Model); 3] = [
    ("Jason", Model::from_hash(0xFBF1_DAE4_1545_B75D)),
    ("Lucia", Model::from_hash(0x6B13_B6B4_3F95_9856)),
    ("Mandy", Model::from_hash(0x9546_0BFD_B390_7738)),
];
/// The sprint multiplier of "Fast run".
const FAST_RUN: f32 = 1.5;

/// The trainer menu: a vehicle picker and the player's abilities.
#[derive(Default)]
struct TrainerMenu {
    /// Every vehicle model, read when the picker first opens.
    vehicles: Vec<VehicleModel>,
    /// The models on the picker page, in row order.
    listed: Vec<Model>,
    /// The weapons on the weapons page, in row order.
    weapons: Vec<Weapon>,
    /// The weather types on the weather page after "Natural", in row order.
    weathers: Vec<u32>,
    /// Whether "Skip checkpoint on fail" is enabled.
    skip_checkpoint: bool,
    /// Periodic re-apply task while `skip_checkpoint` is enabled (mission scripts reload on retry).
    skip_task: Option<TaskId>,
    /// Fixed Jason & Lucia relationship level, if pinned.
    fixed_relationship: Option<RelationshipLevel>,
    /// Periodic re-apply task while `fixed_relationship` is set.
    relationship_task: Option<TaskId>,
    /// Fixed criminal profile (temperament) level, if pinned.
    fixed_criminal: Option<CriminalStatus>,
    /// Periodic re-apply task while `fixed_criminal` is set.
    criminal_task: Option<TaskId>,
    /// The noclip mover while noclip is on.
    noclip_task: Option<TaskId>,
    /// Invincible and can-ragdoll as they were before noclip.
    noclip_restore: Option<(bool, bool)>,
    /// What the player wore before clothes were first taken off ("Put clothes back").
    clothes_before: Option<zrox::appearance::Outfit>,
    /// The clothing items on the Clothes page, in row order.
    clothes_listed: Vec<u32>,
    /// How many of `clothes_listed` are clothing (the rest are unnamed parts).
    clothes_named: usize,
    /// The unnamed part whose page is open.
    part_selected: Option<u32>,
    /// The wardrobe items on the Wardrobe list page, in row order.
    wardrobe_listed: Vec<zrox::appearance::Item>,
    /// The categories on the Wardrobe page, in row order.
    wardrobe_cats: Vec<usize>,
    /// The category whose list is open.
    wardrobe_cat: usize,
    /// The look setting whose choices are open.
    settings_field: usize,
    /// The Drift mode setting whose choices are open.
    drift_field: usize,
    /// The saved vehicle whose page is open (from 1).
    car_selected: usize,
    /// The saved character whose page is open (from 1).
    char_selected: usize,
    /// The person models on the "People seen" / "Every person model" page, in row order.
    people_listed: Vec<Model>,
    /// Every ped model, read when "Every person model" first opens.
    ped_models: Vec<Model>,
    /// The wardrobe item whose page is open.
    wardrobe_choice: Option<zrox::appearance::Item>,
    /// The worn items the wardrobe item page offers to replace, in row order after "Wear it".
    wardrobe_replace: Vec<u32>,
    /// Whether "No NPCs" is on.
    no_npcs: bool,
    /// Periodic clearing of the people around the player while `no_npcs` is on.
    no_npcs_task: Option<TaskId>,
    /// Slot hash to kind ([`slot_kinds`]), worked out when Customization first opens.
    slot_kinds: Option<alloc::collections::BTreeMap<u32, u16>>,
    /// The vehicle the Customization pages are for (its address), and its slots in row order.
    custom_vehicle: usize,
    custom_slots: Vec<CustomSlot>,
    /// The slot whose parts are open.
    custom_open: usize,
    /// Teleport, Peds & bodyguards, Weapon tools and the extra rows on the other pages.
    extras: extras::Extras,
    /// Each vehicle model's spawner category (worked out when the spawner first opens).
    vehicle_cat: alloc::collections::BTreeMap<u64, usize>,
    /// The spawner category open (`None`: all vehicles), and the categories on its page in order.
    spawn_filter: Option<usize>,
    spawn_cats: Vec<usize>,
    /// The weapons the player can carry, and their categories in the Weapons page's order.
    weapon_models: Vec<WeaponModel>,
    weapon_groups: Vec<String>,
}

fn outfit_key(model: Model) -> String {
    alloc::format!("outfit.{:016x}", model.hash())
}

fn item_list(items: &[zrox::appearance::Item]) -> String {
    items.iter().map(|i| alloc::format!("{:08x}:{}", i.hash, i.variant)).collect::<Vec<_>>().join(",")
}

/// Saves what `ped` wears as `model`'s outfit, when it wears something and that is new.
fn remember_outfit(g: &Game<'_>, name: &str, model: Model, ped: &zrox::Ped<'_>) -> Result<()> {
    let o = zrox::appearance::Outfit::of(g, ped)?;
    let items = o.items(g);
    o.release(g);
    if items.is_empty() {
        return Ok(());
    }
    let list = item_list(&items);
    let key = outfit_key(model);
    if g.store().get(&key).as_deref() != Some(list.as_str()) {
        g.store().set(&key, &list)?;
        zrox::log!("outfit: remembered {name} ({} items)", items.len());
    }
    Ok(())
}

/// Looks at the player (unless playing as someone else) and the peds around for the story
/// characters, and remembers their outfits. Everything anyone wears also goes into the wardrobe
/// catalog.
fn learn_outfits(g: &Game<'_>) -> Result<()> {
    let mut seen = seen_items(g);
    let before = seen.len();
    let me = g.player()?;
    let worn = collect_seen(g, &me, &mut seen);
    if let Ok(model) = me.model() {
        note_model_items(g, model, &worn);
    }
    if !g.player_model_changed() {
        if let Ok(model) = me.model() {
            if let Some(&(name, _)) = CHARACTERS.iter().find(|(_, m)| *m == model) {
                let _ = remember_outfit(g, name, model, &me);
            }
        }
    }
    let mut people = people_seen(g);
    let people_before = people.len();
    for ped in g.nearby_peds(150.0)? {
        let worn = collect_seen(g, &ped, &mut seen);
        let Ok(model) = ped.model() else { continue };
        note_model_items(g, model, &worn);
        // Every kind of person seen, with the first look seen on them ("Play as anyone").
        if !people.contains(&model) && people.len() < PEOPLE_SEEN_MAX && !CHARACTERS.iter().any(|(_, m)| *m == model) {
            if let Ok(o) = zrox::appearance::Outfit::of(g, &ped) {
                let items = o.items(g);
                o.release(g);
                if !items.is_empty() {
                    g.store().set(&outfit_key(model), item_list(&items))?;
                    people.push(model);
                }
            }
        }
        if let Some(&(name, _)) = CHARACTERS.iter().find(|(_, m)| *m == model) {
            let _ = remember_outfit(g, name, model, &ped);
        }
    }
    if people.len() != people_before {
        zrox::log!("people: {} new kind(s) of person, {} in all", people.len() - people_before, people.len());
        let text = people.iter().map(|m| alloc::format!("{:016x}", m.hash())).collect::<Vec<_>>().join(",");
        g.store().set("people_seen", text)?;
    }
    if seen.len() != before {
        zrox::log!("wardrobe: {} new item(s), {} in all", seen.len() - before, seen.len());
        g.store().set("seen", item_list(&seen))?;
    }
    Ok(())
}

/// The kinds of person seen (models other than the story characters), oldest first.
fn people_seen(g: &Game<'_>) -> Vec<Model> {
    let Some(list) = g.store().get("people_seen") else { return Vec::new() };
    list.split(',').filter_map(|h| u64::from_str_radix(h, 16).ok()).map(Model::from_hash).collect()
}

/// Plays as a ped of `model`, dressed in `look` (an outfit as saved) when there is one. Without
/// one, says so when the model comes with nothing on (it may be invisible).
fn play_as(g: &Game<'_>, model: Model, name: String, look: Option<String>) -> Result<()> {
    g.after(0, move |g| {
        g.set_player_model(model)?;
        say(g, &alloc::format!("Playing as {name}"));
        if look.is_some() {
            return dress(g, &name, look.clone(), true);
        }
        let name = name.clone();
        g.after(1500, move |g| {
            let me = g.player()?;
            let worn = zrox::appearance::Outfit::of(g, &*me).map(|o| {
                let n = o.items(g).len();
                o.release(g);
                n
            });
            if worn.unwrap_or(0) == 0 {
                zrox::log!("character {name}: came with nothing on");
                say(g, &alloc::format!("{name} came with no look and may be invisible: pick Clothes or Yourself"));
            }
            Ok(())
        });
        Ok(())
    });
    Ok(())
}

/// A short hint at a saved look: the names of up to two of its items.
fn look_hint(g: &Game<'_>, list: &str) -> String {
    let names: Vec<String> = list
        .split(',')
        .filter_map(|part| u32::from_str_radix(part.split_once(':')?.0, 16).ok())
        .filter_map(|h| g.item_info(zrox::Item::from_hash(h))?.name)
        .take(2)
        .collect();
    if names.is_empty() {
        String::from("Their look as first seen.")
    } else {
        alloc::format!("Wearing {}.", names.join(", "))
    }
}

/// The wardrobe group of an item (an index into [`CATEGORIES`]), from the game's category for it;
/// [`CATEGORY_OTHER`] when the game gives it none.
fn category_of(g: &Game<'_>, hash: u32) -> usize {
    wd_tables::category(g.item_wardrobe_info(hash).category).map_or(CATEGORY_OTHER, |(_, group)| group as usize)
}

/// The name of an item's category in the game's wardrobe ("Jackets", "Sunglasses"...).
fn subcategory_of(g: &Game<'_>, hash: u32) -> Option<&'static str> {
    wd_tables::category(g.item_wardrobe_info(hash).category).map(|(name, _)| name).filter(|n| !n.starts_with("Category "))
}

/// A variant's name for the label: " (No Sock)", nothing for the default one.
fn variant_label(variant: u32) -> String {
    match (variant, wd_tables::word(variant)) {
        (0, _) | (_, Some("Default")) => String::new(),
        (_, Some(w)) => alloc::format!(" ({w})"),
        (v, None) => alloc::format!(" (style {:04X})", v & 0xFFFF),
    }
}

/// The wardrobe catalog: every item (and variant) seen worn, oldest first.
fn seen_items(g: &Game<'_>) -> Vec<zrox::appearance::Item> {
    let Some(list) = g.store().get("seen") else { return Vec::new() };
    list.split(',')
        .filter_map(|part| {
            let (h, v) = part.split_once(':')?;
            Some(zrox::appearance::Item { hash: u32::from_str_radix(h, 16).ok()?, variant: v.parse().ok()? })
        })
        .collect()
}

/// Adds what `ped` wears to `seen`, except weapons and hair, and returns those pieces.
fn collect_seen(g: &Game<'_>, ped: &zrox::Ped<'_>, seen: &mut Vec<zrox::appearance::Item>) -> Vec<zrox::appearance::Item> {
    let Ok(o) = zrox::appearance::Outfit::of(g, ped) else { return Vec::new() };
    let items = o.items(g);
    o.release(g);
    let mut worn = Vec::new();
    for i in items {
        let info = g.item_info(zrox::Item::from_hash(i.hash));
        if info.as_ref().is_some_and(|info| info.is_weapon || info.kind == ITEM_KIND_HAIR) {
            continue;
        }
        worn.push(i);
        if seen.len() < SEEN_MAX && !seen.contains(&i) {
            seen.push(i);
        }
    }
    worn
}

fn model_items_key(model: Model) -> String {
    alloc::format!("worn.{:016x}", model.hash())
}

/// Every piece seen on people of this model (the clothes that kind of person comes with).
fn model_items(g: &Game<'_>, model: Model) -> Vec<zrox::appearance::Item> {
    let Some(list) = g.store().get(&model_items_key(model)) else { return Vec::new() };
    list.split(',')
        .filter_map(|part| {
            let (h, v) = part.split_once(':')?;
            Some(zrox::appearance::Item { hash: u32::from_str_radix(h, 16).ok()?, variant: v.parse().ok()? })
        })
        .collect()
}

/// Adds `worn` to what people of `model` were seen wearing.
fn note_model_items(g: &Game<'_>, model: Model, worn: &[zrox::appearance::Item]) {
    if worn.is_empty() {
        return;
    }
    let mut list = model_items(g, model);
    let before = list.len();
    for &i in worn {
        if list.len() < MODEL_ITEMS_MAX && !list.contains(&i) {
            list.push(i);
        }
    }
    if list.len() != before {
        let _ = g.store().set(&model_items_key(model), item_list(&list));
    }
}

/// A wardrobe item's name: the game's, a known or remembered clothing name, or its hash.
fn wardrobe_label(g: &Game<'_>, i: zrox::appearance::Item) -> (String, bool) {
    let style = variant_label(i.variant);
    if let Some(name) = wd_tables::item_name(i.hash) {
        return (alloc::format!("{name}{style}"), true);
    }
    if let Some(name) = item_name(g, i.hash) {
        return (alloc::format!("{name}{style}"), true);
    }
    if let Some(name) = menyoo_data::item_name(i.hash) {
        return (alloc::format!("{name}{style}"), true);
    }
    if let Some(&(_, name)) = KNOWN_CLOTHING.iter().find(|(h, _)| *h == i.hash) {
        return (alloc::format!("{name}{style}"), true);
    }
    // The words the game tags the item with ("Tank Top Sports"), as its own wardrobe shows them,
    // else its category; the last digits of its id tell same-named pieces apart.
    let words: Vec<&str> = wd_tables::NAME_TAGS
        .iter()
        .filter_map(|&k| match g.item_tag(i.hash, k) {
            0 => None,
            v => wd_tables::word(v),
        })
        .collect();
    let base = if !words.is_empty() {
        words.join(" ")
    } else if let Some(c) = subcategory_of(g, i.hash) {
        String::from(c)
    } else {
        return (alloc::format!("Piece {:08X}{style}", i.hash), false);
    };
    (alloc::format!("{base} #{:04X}{style}", i.hash & 0xFFFF), true)
}

/// An item's name: the game's when its text is loaded (remembered then, as the game loads some
/// names only in shops and menus), else the one remembered from before.
fn item_name(g: &Game<'_>, hash: u32) -> Option<String> {
    let key = alloc::format!("itemname.{hash:08x}");
    match g.item_info(zrox::Item::from_hash(hash)).and_then(|info| info.name) {
        Some(name) => {
            if g.store().get(&key).as_deref() != Some(name.as_str()) {
                let _ = g.store().set(&key, &name);
            }
            Some(name)
        }
        None => g.store().get(&key),
    }
}

/// Puts `item` on the player: on top of what they wear, or in place of the worn item `replace`.
/// The previous look is kept for "Put clothes back".
fn wear(g: &Game<'_>, item: zrox::appearance::Item, replace: Option<u32>) -> Result<()> {
    let me = g.player()?;
    if let Some(why) = g.prepare_item(item) {
        return Err(Error::Refused(why));
    }
    let o = zrox::appearance::Outfit::of(g, &*me)?;
    let changed = (|| {
        if let Some(h) = replace {
            o.remove(g, h)?;
        }
        if o.items(g).iter().any(|i| i.hash == item.hash) {
            o.set_variant(g, item)
        } else {
            o.add(g, item)
        }
    })();
    if let Err(e) = changed {
        o.release(g);
        return Err(e);
    }
    let r = o.apply(g, &*me, move |g, r| {
        match r {
            Ok(()) => say(g, "Wearing it"),
            Err(e) => say(g, &alloc::format!("Couldn't put it on: {e}")),
        }
        o.release(g);
        Ok(())
    });
    if r.is_err() {
        o.release(g);
    }
    r
}

/// An outfit list as saved (`hash:variant,...`), as a new outfit.
fn outfit_from_list(g: &Game<'_>, list: &str, fill: &[zrox::appearance::Item]) -> (Option<zrox::appearance::Outfit>, usize) {
    if list.is_empty() {
        return (None, 0);
    }
    let Ok(o) = zrox::appearance::Outfit::new(g) else { return (None, 0) };
    // One piece the game won't take (a part of another model, say) must not cost the whole look:
    // skip it and keep the rest.
    let (mut added, mut skipped) = (0, Vec::new());
    let mut covered: Vec<u32> = Vec::new();
    for part in list.split(',') {
        let Some((h, v)) = part.split_once(':') else { continue };
        let (Ok(hash), Ok(variant)) = (u32::from_str_radix(h, 16), v.parse()) else { continue };
        let item = zrox::appearance::Item { hash, variant };
        if let Some(why) = g.prepare_item(item) {
            skipped.push(alloc::format!("{hash:08x}:{variant:08x} ({why})"));
            continue;
        }
        if o.add(g, item).is_ok() {
            added += 1;
            covered.push(g.item_wardrobe_info(hash).category);
        } else if o.items(g).iter().any(|i| *i == item) {
            // Already in (a saved list can repeat a piece): nothing lost.
        } else {
            // Why: the game has no definition for the piece right now (its clothing streams in
            // with the people who wear it), or it refused it for another reason.
            let why = if !g.item_wardrobe_info(hash).exists {
                "not loaded yet"
            } else if g.item_body_tied(item) {
                "refused, tied to a body"
            } else {
                "refused"
            };
            skipped.push(alloc::format!("{hash:08x}:{variant:08x} ({why})"));
        }
    }
    if !skipped.is_empty() {
        zrox::log!("outfit: {} piece(s) the game wouldn't take, skipped: {}", skipped.len(), skipped.join(","));
        // Fill the gaps with the game's own look for the character (its head, face and body
        // among them), slot by slot where no saved piece went on: never a missing head.
        let mut filled = 0;
        for &i in fill {
            let cat = g.item_wardrobe_info(i.hash).category;
            if cat != 0 && covered.contains(&cat) {
                continue;
            }
            if o.items(g).iter().any(|x| x.hash == i.hash) {
                continue;
            }
            if g.prepare_item(i).is_none() && o.add(g, i).is_ok() {
                filled += 1;
            }
        }
        if filled > 0 {
            zrox::log!("outfit: {filled} piece(s) of the game's own look fill the gaps");
        }
    }
    if added == 0 {
        o.release(g);
        return (None, skipped.len());
    }
    zrox::log!("outfit: {added} piece(s) to put on");
    (Some(o), skipped.len())
}

/// How many times, and how far apart, a look missing pieces is put on again: a character's
/// clothing streams in a moment after the character itself, and the game refuses pieces until it
/// has.
const DRESS_RETRIES: u32 = 10;
const DRESS_RETRY_MS: u64 = 700;

/// Dresses a character the player just switched to in the outfit remembered for it. Always: a
/// story character spawned on its own may come with a stray piece or two and no body, and the
/// remembered outfit is its whole look (body included).
fn dress_switched(g: &Game<'_>, name: &'static str, model: Model) -> Result<()> {
    let list = g.store().get(&outfit_key(model));
    dress(g, name, list, true)
}

/// The Character page: the story characters, yourself, clothes, and the people saved with
/// "Save the person nearest me".
fn character_page(g: &Game<'_>) -> Page {
    let mut rows: Vec<Row> = CHARACTERS.iter().map(|&(name, _)| Row::action(name)).collect();
    rows.push(Row::action("Yourself").description("Back to your own character."));
    rows.push(Row::action("Take off all clothes").description("Takes off every piece of clothing; head, hair and body stay."));
    rows.push(Row::action("Put clothes back").description("Wear again what you had on before taking clothes off."));
    rows.push(Row::submenu("Clothes").description("Shirts, pants, shoes, hats, glasses, masks and more: put on anything you've seen someone wear."));
    rows.push(Row::submenu("Worn now").description("Every piece you wear, by name: select one to take it off."));
    rows.push(Row::submenu("Play as anyone").description("The person nearest you, anyone you've seen, or any person model."));
    rows.push(Row::action("Save the person nearest me").description("Copies the closest person (within 15 m): model and full look."));
    rows.push(Row::action("Save my current look").description("Saves the character you are now, with exactly what you wear: play as it again anywhere."));
    let count = g.store().get("people").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    rows.push(Row::submenu("Saved characters").detail(alloc::format!("{count}")).description("Play as a saved character, or delete one."));
    rows.push(Row::submenu("Ready-made outfits").description("The game's own 353 complete outfits, by name: one pick dresses your character head to toe."));
    rows.push(Row::submenu("Tattoo studio").description("All 1,458 named tattoos, by body area."));
    Page::new(CHARACTER, "Character & clothes", rows)
}

/// The name of saved character `n` (from 1).
fn saved_person_name(g: &Game<'_>, n: usize) -> String {
    g.store()
        .get(&alloc::format!("person.{n}.name"))
        .or_else(|| saved_person(g, n).and_then(|(m, _)| person_name(m)))
        .unwrap_or_else(|| alloc::format!("Person {n}"))
}

/// The name of a person model: a main character's, or a known model name.
fn person_name(model: Model) -> Option<String> {
    CHARACTERS
        .iter()
        .find(|(_, m)| *m == model)
        .map(|(n, _)| *n)
        .or_else(|| names::ped_name(model.hash()))
        .or_else(|| menyoo_data::ped_name(model.hash()))
        .map(String::from)
}

/// A person model's name, or its id when unknown.
fn person_label(model: Model) -> String {
    person_name(model).unwrap_or_else(|| alloc::format!("{:016x}", model.hash()))
}

/// Removes saved character `n`, moving the later ones down.
fn delete_saved_person(g: &Game<'_>, n: usize) -> Result<()> {
    let count = g.store().get("people").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    const SUFFIXES: [&str; 3] = ["", ".name", ".mine"];
    for k in n..count {
        for suffix in SUFFIXES {
            match g.store().get(&alloc::format!("person.{}{suffix}", k + 1)) {
                Some(v) => g.store().set(&alloc::format!("person.{k}{suffix}"), v)?,
                None => {
                    let _ = g.store().remove(&alloc::format!("person.{k}{suffix}"));
                }
            }
        }
    }
    for suffix in SUFFIXES {
        let _ = g.store().remove(&alloc::format!("person.{count}{suffix}"));
    }
    g.store().set("people", count.saturating_sub(1))?;
    Ok(())
}

/// Saves the player as they are now (the model they play as and everything they wear) as a new
/// saved look. Returns its name and how many items it holds.
fn save_my_look(g: &Game<'_>) -> Result<(String, usize)> {
    let me = g.player()?;
    let model = me.model()?;
    let o = zrox::appearance::Outfit::of(g, &*me)?;
    let items = o.items(g);
    o.release(g);
    if items.is_empty() {
        return Err(Error::Refused("you wear nothing the game reports, so there is no look to save"));
    }
    let n = g.store().get("people").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) + 1;
    let looks = (1..n).filter(|k| g.store().get(&alloc::format!("person.{k}.mine")).is_some()).count() + 1;
    let who = person_name(model).unwrap_or_else(|| alloc::format!("{:08x}", model.hash() >> 32));
    let name = alloc::format!("My look {looks} ({who})");
    g.store().set(&alloc::format!("person.{n}"), alloc::format!("{:016x}|{}", model.hash(), item_list(&items)))?;
    g.store().set(&alloc::format!("person.{n}.name"), &name)?;
    g.store().set(&alloc::format!("person.{n}.mine"), 1)?;
    g.store().set("people", n)?;
    zrox::log!("person {n}: saved the player's look, model {:016x} with {} items", model.hash(), items.len());
    Ok((name, items.len()))
}

/// Saves the closest person: model and everything they wear. Returns the new entry's name and how
/// many items it holds.
fn save_nearest_person(g: &Game<'_>) -> Result<(String, usize)> {
    let peds = g.nearby_peds(15.0)?;
    let Some(ped) = peds.first() else {
        say(g, "Nobody within 15 m");
        return Err(Error::NotFound);
    };
    let model = ped.model()?;
    let o = zrox::appearance::Outfit::of(g, ped)?;
    let items = o.items(g);
    o.release(g);
    let n = g.store().get("people").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) + 1;
    g.store().set(&alloc::format!("person.{n}"), alloc::format!("{:016x}|{}", model.hash(), item_list(&items)))?;
    let name = person_name(model).unwrap_or_else(|| alloc::format!("Person {n}"));
    g.store().set(&alloc::format!("person.{n}.name"), &name)?;
    g.store().set("people", n)?;
    zrox::log!("person {n}: saved {name}, model {:016x} with {} items", model.hash(), items.len());
    Ok((name, items.len()))
}

/// Saved person `n`: model and outfit list.
fn saved_person(g: &Game<'_>, n: usize) -> Option<(Model, String)> {
    let v = g.store().get(&alloc::format!("person.{n}"))?;
    let (m, list) = v.split_once('|')?;
    Some((Model::from_hash(u64::from_str_radix(m, 16).ok()?), list.into()))
}

/// Dresses the player in `list` (an outfit as saved): when they wear nothing of their own, or
/// always with `force` (a saved person's exact look).
fn dress(g: &Game<'_>, name: &str, list: Option<String>, force: bool) -> Result<()> {
    dress_try(g, name, list, force, 0)
}

/// [`dress`], try `attempt` (from 0): tries again a moment later while pieces are missing.
fn dress_try(g: &Game<'_>, name: &str, list: Option<String>, force: bool, attempt: u32) -> Result<()> {
    dress_step(g, name, list, force, attempt, None, false)
}

/// How long the game gets to put its own look on a character before the saved look goes over it.
const DRESS_OWN_LOOK_MS: u64 = 800;

/// One try at dressing. `fill`: the game's own look for the character, taken on the first try,
/// for the slots whose saved piece won't go on. `own_look_given`: the character had nothing on and
/// was given the game's own look first.
fn dress_step(
    g: &Game<'_>,
    name: &str,
    list: Option<String>,
    force: bool,
    attempt: u32,
    fill: Option<Vec<zrox::appearance::Item>>,
    own_look_given: bool,
) -> Result<()> {
    let name: String = name.into();
    let me = g.player()?;
    let worn: Vec<zrox::appearance::Item> = match zrox::appearance::Outfit::of(g, &*me) {
        Ok(o) => {
            let items = o.items(g);
            o.release(g);
            items
        }
        Err(_) => Vec::new(),
    };
    let own = worn.len();
    if attempt == 0 && !own_look_given {
        zrox::log!("character {name}: wears {own} item(s) of its own");
    }
    if own > 0 && !force {
        return Ok(());
    }
    // A story character put in on its own wears nothing, not even a head: let the game give it a
    // whole look of its own first (that also loads its pieces), then put the saved look on top.
    let fill = match fill {
        Some(f) => f,
        None if own == 0 && !own_look_given && list.is_some() => {
            if me.random_look().is_ok() {
                zrox::log!("character {name}: had nothing on; the game gives it one of its own looks first");
                g.after(DRESS_OWN_LOOK_MS, move |g| dress_step(g, &name, list.clone(), force, attempt, None, true));
                return Ok(());
            }
            Vec::new()
        }
        None => worn,
    };
    let (outfit, missing) = match list.as_deref() {
        Some(l) => outfit_from_list(g, l, &fill),
        None => (None, 0),
    };
    let Some(outfit) = outfit else {
        if missing > 0 && attempt < DRESS_RETRIES {
            zrox::log!("character {name}: none of the {missing} piece(s) loaded yet; trying again");
            let fill = fill.clone();
            g.after(DRESS_RETRY_MS, move |g| dress_step(g, &name, list.clone(), true, attempt + 1, Some(fill.clone()), true));
            return Ok(());
        }
        zrox::log!("character {name}: no usable outfit");
        dress_failed(g, &name);
        return Ok(());
    };
    let who = name.clone();
    let again = list.clone();
    let fill_again = fill.clone();
    let r = outfit.apply(g, &*me, move |g, r| {
        let name = who;
        match &r {
            Ok(()) if missing > 0 && attempt < DRESS_RETRIES => {
                // Some pieces weren't in yet: put the whole look on again in a moment.
                let list = again.clone();
                let n = name.clone();
                let fill = fill_again.clone();
                g.after(DRESS_RETRY_MS, move |g| dress_step(g, &n, list.clone(), true, attempt + 1, Some(fill.clone()), true));
            }
            Ok(()) if missing > 0 => {
                zrox::log!("character {name}: dressed, {missing} piece(s) still refused after {} tries (the game's own pieces fill those slots)", attempt + 1);
                say(g, &alloc::format!("{name}: {missing} saved piece(s) wouldn't load, so the game's own fill in"));
            }
            Ok(()) => zrox::log!("character {name}: dressed in {name}'s outfit{}", if attempt > 0 { alloc::format!(" (every piece, try {})", attempt + 1) } else { String::new() }),
            Err(e) => {
                zrox::log!("character {name}: dressing failed: {e}");
                dress_failed(g, &name);
            }
        }
        outfit.release(g);
        Ok(())
    });
    if let Err(e) = r {
        zrox::log!("character {name}: dressing failed: {e}");
        outfit.release(g);
        dress_failed(g, &name);
    }
    Ok(())
}

/// Says that a switch's look may not have gone on. The player stays the character they chose
/// ("Yourself" on the Character page switches back).
fn dress_failed(g: &Game<'_>, name: &str) {
    say(g, &alloc::format!("{name}'s look may not have fully loaded"));
}

/// One noclip move: the player flies where the gameplay camera looks, by the left stick, through
/// anything, with gravity cancelled.
fn noclip_step(g: &Game<'_>, last: &mut u64) -> Result<()> {
    use zrox::controls;
    let now = g.now_ms();
    let dt = (now.saturating_sub(*last) as f32 / 1000.0).min(0.25);
    *last = now;
    let me = g.player()?;
    let fwd = zrox::look_direction(g.gameplay_camera().rotation);
    let flat = Vec3::new(fwd.x, fwd.y, 0.0).length().max(1e-3);
    let right = Vec3::new(fwd.y / flat, -fwd.x / flat, 0.0);
    let ahead = -controls::value(g, controls::MOVE_UD);
    let side = controls::value(g, controls::MOVE_LR);
    let mut dir = fwd * ahead + right * side;
    if controls::pressed(g, controls::JUMP) {
        dir = dir + Vec3::new(0.0, 0.0, 1.0);
    }
    if controls::pressed(g, controls::DUCK) {
        dir = dir + Vec3::new(0.0, 0.0, -1.0);
    }
    let speed = if controls::pressed(g, controls::SPRINT) { NOCLIP_FAST } else { NOCLIP_SPEED };
    let pos = me.position()?;
    me.set_position(pos + dir * (speed * dt))?;
    let _ = me.set_velocity(Vec3::new(0.0, 0.0, 0.0));
    let _ = me.set_heading(zrox::heading_of(fwd));
    Ok(())
}

/// Unnamed parts the player marked as clothing ("Remember as clothing").
fn learned_clothing(g: &Game<'_>) -> Vec<u32> {
    g.store()
        .get("clothing")
        .map(|v| v.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect())
        .unwrap_or_default()
}

/// The item kind of hairstyles (and the like): an item definition with a name, but not clothing.
const ITEM_KIND_HAIR: u32 = 0xB9B4_0A57;

/// The clothing the ped wears: the worn items the game defines as items (with a name), except
/// hair. Head and body are worn items too but aren't item definitions, so they're left out.
fn worn_clothes(g: &Game<'_>, ped: &zrox::Ped<'_>) -> Result<Vec<(u32, String)>> {
    let o = zrox::appearance::Outfit::of(g, ped)?;
    let items = o.items(g);
    o.release(g);
    let learned = learned_clothing(g);
    Ok(items
        .into_iter()
        .filter_map(|i| {
            if let Some(&(_, name)) = KNOWN_CLOTHING.iter().find(|(h, _)| *h == i.hash) {
                return Some((i.hash, name.into()));
            }
            if learned.contains(&i.hash) {
                return Some((i.hash, alloc::format!("Clothing {:08x}", i.hash)));
            }
            let info = g.item_info(zrox::Item::from_hash(i.hash))?;
            if info.is_weapon || info.kind == ITEM_KIND_HAIR {
                return None;
            }
            Some((i.hash, item_name(g, i.hash).unwrap_or_else(|| alloc::format!("Item {:08x}", i.hash))))
        })
        .collect())
}

/// Every vehicle model, with a name for those the game has no text for, when one is known.
fn vehicle_models(g: &Game<'_>) -> Vec<VehicleModel> {
    let mut list = g.vehicle_models();
    for v in list.iter_mut().filter(|v| v.name.is_empty()) {
        if let Some(n) = names::vehicle_name(v.model.hash()) {
            v.name = String::from(n);
        }
    }
    list
}

/// `$1,234,567`.
fn dollars(amount: u32) -> String {
    let digits = alloc::format!("{amount}");
    let mut out = String::from("$");
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Logs `msg` and shows it on screen.
fn say(g: &Game<'_>, msg: &str) {
    zrox::log!("{msg}");
    let _ = g.notify(msg);
}

impl TrainerMenu {
    /// Fills the picker with the vehicles matching `query`.
    fn list(&mut self, query: &str) -> Vec<Row> {
        let pool: Vec<VehicleModel> = match self.spawn_filter {
            Some(c) => self.vehicles.iter().filter(|v| self.vehicle_cat.get(&v.model.hash()).copied().unwrap_or(CAT_OTHER) == c).cloned().collect(),
            None => self.vehicles.clone(),
        };
        let found = catalog::search(&pool, query);
        self.listed = found.iter().map(|v| v.model).collect();
        found
            .into_iter()
            .map(|v| {
                let name = if v.name.is_empty() { v.label() } else { v.name.clone() };
                Row::action(name).detail(v.make.clone())
            })
            .collect()
    }

    /// The wardrobe catalog with labels and categories.
    fn wardrobe_entries(g: &Game<'_>) -> Vec<(String, usize, zrox::appearance::Item)> {
        seen_items(g)
            .into_iter()
            .map(|i| {
                let (label, _) = wardrobe_label(g, i);
                let cat = category_of(g, i.hash);
                (label, cat, i)
            })
            .collect()
    }

    /// The Clothes (wardrobe) page: a submenu per category that has something in it.
    fn wardrobe_page(&mut self, g: &Game<'_>) -> Page {
        let entries = Self::wardrobe_entries(g);
        zrox::log!(
            "wardrobe: {} pieces, {} without a wardrobe category",
            entries.len(),
            entries.iter().filter(|(_, c, _)| *c == CATEGORY_OTHER).count()
        );
        let count = |c: usize| entries.iter().filter(|(_, cat, _)| *cat == c).count();
        self.wardrobe_cats.clear();
        let mut rows = Vec::new();
        if let Some(model) = g.player().ok().and_then(|me| me.model().ok()) {
            let n = model_items(g, model).len();
            if n > 0 {
                self.wardrobe_cats.push(CATEGORY_MODEL);
                let who = person_name(model).unwrap_or_else(|| String::from("this character"));
                rows.push(
                    Row::submenu(alloc::format!("{who}'s clothes"))
                        .detail(alloc::format!("{n}"))
                        .description("Every piece seen on people who look like you (same character model). Walk past more of them to find more."),
                );
            }
        }
        for c in CATEGORY_ORDER {
            let n = count(c);
            if n > 0 {
                self.wardrobe_cats.push(c);
                let what = match c {
                    9 | 10 => "Body parts and effects: they can leave a character looking wrong. Put clothes back undoes them.",
                    _ => "Select a piece to put it on.",
                };
                rows.push(Row::submenu(CATEGORIES[c]).detail(alloc::format!("{n}")).description(what));
            }
        }
        for (c, name, what) in [(CATEGORY_OTHER, "Other", "Pieces the game gives no wardrobe category.")] {
            let n = count(c);
            if n > 0 {
                self.wardrobe_cats.push(c);
                rows.push(Row::submenu(name).detail(alloc::format!("{n}")).description(what));
            }
        }
        self.wardrobe_cats.push(CATEGORY_ALL);
        rows.push(Row::submenu("Search everything").detail(alloc::format!("{}", entries.len())));
        let mut page = Page::new(WARDROBE, "Clothes", rows);
        if entries.is_empty() {
            page.rows.insert(
                0,
                Row::action("(nothing seen yet)")
                    .description("The wardrobe fills up with what people around you wear: walk around a bit and look again."),
            );
            self.wardrobe_cats.insert(0, usize::MAX);
        }
        page
    }

    /// One category's items (or everything), named first, filtered by `query` (name or hash).
    fn wardrobe_list(&mut self, g: &Game<'_>, category: usize, query: &str) -> Page {
        self.wardrobe_cat = category;
        let q = query.trim().to_ascii_lowercase();
        let entries = if category == CATEGORY_MODEL {
            let model = g.player().ok().and_then(|me| me.model().ok());
            model
                .map(|m| model_items(g, m))
                .unwrap_or_default()
                .into_iter()
                .map(|i| {
                    let (label, _) = wardrobe_label(g, i);
                    let cat = category_of(g, i.hash);
                    (label, cat, i)
                })
                .collect()
        } else {
            Self::wardrobe_entries(g)
        };
        let mut found: Vec<(String, usize, zrox::appearance::Item)> = entries
            .into_iter()
            .filter(|(_, cat, _)| category == CATEGORY_ALL || category == CATEGORY_MODEL || *cat == category)
            .filter(|(label, _, _)| q.is_empty() || label.to_ascii_lowercase().contains(&q))
            .collect();
        // By the game's category, then name.
        let sub = |i: &zrox::appearance::Item| subcategory_of(g, i.hash).unwrap_or("~");
        found.sort_by(|a, b| sub(&a.2).cmp(sub(&b.2)).then_with(|| a.0.cmp(&b.0)));
        self.wardrobe_listed = found.iter().map(|(_, _, i)| *i).collect();
        let mut rows: Vec<Row> = found
            .into_iter()
            .map(|(label, cat, i)| {
                let row = Row::action(label).detail(subcategory_of(g, i.hash).unwrap_or(""));
                row.description(if cat >= 9 && cat <= 10 {
                    "A body part or effect: it can leave a character looking wrong. Put clothes back undoes it."
                } else {
                    "Select to put it on."
                })
            })
            .collect();
        if rows.is_empty() {
            rows.push(Row::action("(no match)"));
        }
        let title = match category {
            c if c < CATEGORIES.len() => CATEGORIES[c],
            CATEGORY_OTHER => "Other",
            CATEGORY_UNNAMED => "Unnamed pieces",
            CATEGORY_MODEL => "Your character's clothes",
            _ => "All clothes",
        };
        Page::new(WARDROBE_LIST, alloc::format!("{title} ({})", self.wardrobe_listed.len()), rows).with_search()
    }

    /// "Play as anyone": the person nearest, the people seen, and every person model.
    fn people_page(&self, g: &Game<'_>) -> Page {
        let seen = people_seen(g).len();
        Page::new(
            PEOPLE,
            "Play as anyone",
            alloc::vec![
                Row::action("The person nearest me").description("Become whoever is closest (within 15 m), wearing what they wear."),
                Row::submenu("People seen").detail(alloc::format!("{seen}")).description("Every kind of person seen around you, with the look they had."),
                Row::submenu("Every person model").description("Everyone the game defines, by model id. Some come with no look and may be invisible."),
            ],
        )
    }

    /// The "People seen" page.
    fn people_seen_page(&mut self, g: &Game<'_>) -> Page {
        self.people_listed = people_seen(g);
        let rows: Vec<Row> = self
            .people_listed
            .iter()
            .enumerate()
            .map(|(n, m)| {
                let hint = g.store().get(&outfit_key(*m)).map(|l| look_hint(g, &l)).unwrap_or_default();
                Row::action(person_name(*m).unwrap_or_else(|| alloc::format!("Person {} ({:08x})", n + 1, m.hash() >> 32))).description(hint)
            })
            .collect();
        let rows = if rows.is_empty() {
            alloc::vec![Row::action("(nobody yet)").description("People are remembered as you pass them: walk around a bit and look again.")]
        } else {
            rows
        };
        Page::new(PEOPLE_SEEN, "People seen", rows)
    }

    /// The "Every person model" page, filtered by `query` (a model id prefix).
    fn people_all_page(&mut self, g: &Game<'_>, query: &str) -> Page {
        if self.ped_models.is_empty() {
            self.ped_models = g.ped_models();
        }
        let q = query.trim().to_ascii_lowercase();
        let id = q.trim_start_matches("0x");
        let mut found: Vec<(String, Model)> = self
            .ped_models
            .iter()
            .map(|&m| (person_label(m), m))
            .filter(|(name, m)| q.is_empty() || name.to_ascii_lowercase().contains(&q) || alloc::format!("{:016x}", m.hash()).starts_with(id))
            .collect();
        // Named people first, by name; then the unnamed ones by id.
        found.sort_by(|a, b| (person_name(a.1).is_none(), a.0.to_ascii_lowercase()).cmp(&(person_name(b.1).is_none(), b.0.to_ascii_lowercase())));
        self.people_listed = found.into_iter().map(|(_, m)| m).collect();
        let rows: Vec<Row> = self
            .people_listed
            .iter()
            .map(|m| {
                let known = g.store().get(&outfit_key(*m)).is_some();
                Row::action(person_label(*m)).detail(if known { "seen" } else { "" })
            })
            .collect();
        Page::new(PEOPLE_ALL, alloc::format!("Every person model ({})", self.people_listed.len()), rows).with_search()
    }

    /// What to do with a wardrobe item: wear it on top, or in place of a piece worn now.
    fn wardrobe_item_page(&mut self, g: &Game<'_>, item: zrox::appearance::Item) -> Result<Page> {
        self.wardrobe_choice = Some(item);
        let (label, _) = wardrobe_label(g, item);
        let me = g.player()?;
        let o = zrox::appearance::Outfit::of(g, &*me)?;
        let worn = o.items(g);
        o.release(g);
        self.wardrobe_replace.clear();
        let mut rows = alloc::vec![Row::action("Wear it").description("On top of what you wear now.")];
        for i in worn {
            if i.hash == item.hash {
                continue;
            }
            if g.item_info(zrox::Item::from_hash(i.hash)).is_some_and(|info| info.kind == ITEM_KIND_HAIR) {
                continue;
            }
            self.wardrobe_replace.push(i.hash);
            let (name, _) = wardrobe_label(g, i);
            rows.push(Row::action(alloc::format!("Instead of {name}")).description("Takes that piece off and puts this one on."));
        }
        Ok(Page::new(WARDROBE_ITEM, label, rows))
    }

    /// The Wanted level page: "Never wanted", then 0 to 6 stars, the current one marked.
    fn wanted_page(g: &Game<'_>) -> Page {
        let now = g.player().and_then(|me| me.wanted_level()).ok();
        let never = Row::toggle("Never wanted", NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed))
            .description("The police ignore your crimes and you never get stars. Also F8.");
        let rows = core::iter::once(never).chain((0..=6u32)
            .map(|n| {
                let label = match n {
                    0 => String::from("No stars"),
                    1 => String::from("1 star"),
                    n => alloc::format!("{n} stars"),
                };
                let row = Row::action(label).detail(if now == Some(n) { "now" } else { "" });
                if n == 0 { row.description("Clears your wanted level and calls off the search; for a minute the police add no stars.") } else { row }
            }))
            .collect();
        Page::new(WANTED, "Wanted level", rows)
    }

    /// The Graphics page.
    fn graphics_page() -> Page {
        // Its rows are all the extras' (screen filters, night and thermal vision, detail).
        Page::new(GRAPHICS, "Graphics", alloc::vec![])
    }

    /// The Camera page.
    fn camera_page() -> Page {
        Page::new(
            CAMERA,
            "Camera",
            alloc::vec![
                Row::toggle("Drift mode", DRIFT_MODE.load(core::sync::atomic::Ordering::Relaxed)).description(
                    "Chase camera that swings to where your vehicle is going, not where it's pointing, so you can see down the road and hold long drifts. Works whenever you drive."
                ),
                Row::submenu("Drift mode settings").description("Swing angle, how calm or aggressive it swings, distance, height, field of view and more."),
            ],
        )
    }

    /// The Drift mode settings page: each setting with its current choice.
    fn drift_settings_page() -> Page {
        let mut rows: Vec<Row> = DRIFT_FIELDS
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let v = drift(i);
                let name = f.options.iter().find(|(_, o)| (*o - v).abs() < 1e-4).map_or("Custom", |(n, _)| *n);
                Row::submenu(f.label).detail(name).description(f.description)
            })
            .collect();
        rows.push(Row::action("Reset to defaults").description("Puts every Drift mode setting back to the defaults (your tuned set from 5 Dec)."));
        Page::new(DRIFT_SETTINGS, "Drift mode settings", rows)
    }

    /// The choices of Drift mode setting `i`.
    fn drift_pick_page(i: usize) -> Page {
        let f = &DRIFT_FIELDS[i];
        let v = drift(i);
        let rows = f
            .options
            .iter()
            .map(|(name, o)| {
                let mut r = Row::action(*name).detail(if (*o - v).abs() < 1e-4 { "now" } else { "" });
                if (*o - f.default).abs() < 1e-4 {
                    r = r.description("The default.");
                }
                r
            })
            .collect();
        Page::new(DRIFT_PICK, f.label, rows)
    }

    /// The Menu settings page: each look setting with its current choice.
    fn settings_page(g: &Game<'_>) -> Page {
        let mut rows: Vec<Row> = STYLE_FIELDS
            .iter()
            .map(|f| {
                let value = style_value(g, f);
                let name = f.options.iter().find(|(_, v)| *v == value).map_or("Custom", |(n, _)| *n);
                Row::submenu(f.label).detail(name)
            })
            .collect();
        rows.push(Row::action("Reset to defaults").description("Puts every menu setting back the way it was."));
        let now = if g.inside_script() { "Running inside a game script now." } else { "Running from the input handler now (no script is ticking the trainer)." };
        rows.push(Row::toggle("Run inside the game's scripts", g.run_in_scripts()).description(alloc::format!(
            "Runs the trainer from inside the game's own scripts, like a script hook, so every game command works. Turn off if something misbehaves. {now}"
        )));
        rows.push(
            Row::submenu("Theme")
                .detail(g.store().get("style.theme").unwrap_or_default())
                .description("Menyoo's 16 themes: Classic Cyan, GTA Neon, Coastal Sunset, Midnight Neon, Black & White, Halloween, Elegant Purple and more."),
        );
        Page::new(SETTINGS, "Menu settings", rows)
    }

    /// The choices of look setting `field`.
    fn settings_pick_page(&mut self, g: &Game<'_>, field: usize) -> Option<Page> {
        let f = STYLE_FIELDS.get(field)?;
        self.settings_field = field;
        let value = style_value(g, f);
        let rows = f.options.iter().map(|(name, v)| Row::action(*name).detail(if *v == value { "now" } else { "" })).collect();
        Some(Page::new(SETTINGS_PICK, f.label, rows))
    }

    /// Drops what "Put clothes back" would put back: it was the previous character's.
    fn forget_clothes(&mut self, g: &Game<'_>) {
        if let Some(o) = self.clothes_before.take() {
            o.release(g);
        }
    }

    /// The player page, showing what is on now.
    fn player_page(&self, g: &Game<'_>) -> Result<Page> {
        let me = g.player()?;
        let rel_desc = match self.fixed_relationship {
            Some(lvl) => alloc::format!("Fixed at {}.", lvl.label()),
            None => alloc::string::String::from("Fix Jason & Lucia's relationship level (1-4)."),
        };
        let crim_desc = match self.fixed_criminal {
            Some(st) => alloc::format!("Fixed at {}.", st.label()),
            None => alloc::string::String::from("Fix Jason & Lucia's criminal profile (1-4)."),
        };
        Ok(Page::new(
            PLAYER,
            "Player",
            // In row order (the extras module puts its rows in at 10-12).
            alloc::vec![
                Row::toggle("Invincible", me.is_invincible()?).description("You take no damage from anything. Also F9."),
                Row::action("Heal").description("Full health; gets you up if you're down."),
                Row::submenu("Wanted level").detail(wanted_detail(g)).description("Never wanted, or set your wanted level from no stars to 6."),
                Row::submenu("Character & clothes").description(if g.player_model_changed() {
                    "Playing as someone else. Characters, clothes, ready-made outfits, tattoos, saved looks."
                } else {
                    "Play as Jason, Lucia, Mandy or anyone; clothes, ready-made outfits, tattoos, saved looks."
                }),
                Row::toggle("Infinite ammo", me.has_infinite_ammo()).description("No reloading, and ammo never runs out."),
                Row::toggle("Infinite stamina", me.has_infinite_stamina()?).description("Sprint and swim without tiring."),
                Row::toggle("Fast run", me.run_speed() > 1.0).description("Sprint half again as fast."),
                Row::toggle("Noclip", self.noclip_task.is_some())
                    .description("Fly through walls where the camera looks. Sprint: faster. Jump: up. Crouch: down."),
                Row::submenu("Money").description(match me.cash() {
                    Ok(cash) => alloc::format!("Add cash to your wallet. You carry {}.", dollars(cash)),
                    Err(_) => String::from("Add cash to your wallet."),
                }),
                Row::toggle("Bulletproof", me.is_proof(DamageType::BULLET)?).description("Guns don't hurt you."),
                Row::toggle("Fireproof", me.is_proof(DamageType::FIRE)?).description("Fire doesn't hurt you."),
                Row::toggle("Explosion-proof", me.is_proof(DamageType::EXPLOSION)?).description("Explosions don't hurt you."),
                Row::toggle("No fall damage", me.is_proof(DamageType::FALL)?).description("Falls don't hurt you."),
                Row::toggle("No ragdoll", !me.can_ragdoll()?).description("You stay on your feet when hit."),
                Row::action("Get unstuck").description("Can't walk or get into cars? Gives you back control of your character."),
                Row::submenu("Relationship status").description(rel_desc),
                Row::submenu("Criminal status").description(crim_desc),
            ],
        ))
    }

    /// The Money page: one row per amount.
    fn money_page(g: &Game<'_>) -> Page {
        let title = match g.player().and_then(|me| me.cash()) {
            Ok(cash) => alloc::format!("Money ({})", dollars(cash)),
            Err(_) => String::from("Money"),
        };
        let rows = CASH_AMOUNTS
            .iter()
            .map(|&amount| Row::action(alloc::format!("Add {}", dollars(amount))).description("Goes straight into your wallet."))
            .collect();
        Page::new(MONEY, title, rows)
    }

    fn relationship_rows(&self) -> Vec<Row> {
        let mut rows = alloc::vec![
            Row::action("Natural")
                .detail(if self.fixed_relationship.is_none() { "active" } else { "" })
                .description("Relationship changes naturally."),
        ];
        for level in RelationshipLevel::ALL {
            rows.push(
                Row::action(level.label())
                    .detail(if self.fixed_relationship == Some(level) { "fixed" } else { "" }),
            );
        }
        rows
    }

    fn criminal_rows(&self) -> Vec<Row> {
        let mut rows = alloc::vec![
            Row::action("Natural")
                .detail(if self.fixed_criminal.is_none() { "active" } else { "" })
                .description("Criminal profile changes naturally."),
        ];
        for status in CriminalStatus::ALL {
            rows.push(
                Row::action(status.label())
                    .detail(if self.fixed_criminal == Some(status) { "fixed" } else { "" }),
            );
        }
        rows
    }
}

/// Runs `f` on the vehicle the player is in.
fn with_vehicle<T>(g: &Game<'_>, f: impl FnOnce(&zrox::Vehicle<'_>) -> Result<T>) -> Result<T> {
    let me = g.player()?;
    let v = me.vehicle()?.ok_or(Error::Refused("you're not in a vehicle"))?;
    f(&v)
}

impl TrainerMenu {
    /// The vehicle page, showing what is on now.
    fn vehicle_page(g: &Game<'_>) -> Page {
        let invincible = with_vehicle(g, |v| v.is_invincible()).unwrap_or(false);
        let engine = with_vehicle(g, |v| v.is_engine_on()).unwrap_or(false);
        let power = with_vehicle(g, |v| v.power_percent()).unwrap_or(0.0) > 0.0;
        Page::new(
            VEHICLE,
            "Vehicle",
            // In row order (the extras module puts its rows in at 6-8, 14-15 and 17).
            alloc::vec![
                Row::action("Repair & clean").description("Fixes the vehicle you're in."),
                Row::submenu("Spawn vehicle").description("Your saved vehicles, and every vehicle by type: super, sports, muscle, SUVs, pickups, trucks, trailers, motorcycles, military, helicopters, planes, boats and more."),
                Row::action("Flip upright").description("Puts it back on its wheels."),
                Row::toggle("Invincible vehicle", invincible).description("The vehicle you're in takes no damage."),
                Row::toggle("No cosmetic damage", NO_COSMETIC.load(core::sync::atomic::Ordering::Relaxed))
                    .description("Crashes leave no dents, broken glass or hanging parts on the vehicle you're in, inside or out. Its health still drops."),
                Row::submenu("Customization").description("Every part every mod shop offers for the vehicle you're in, by part. Works on any vehicle, stolen ones too."),
                Row::action("Boost").description("Shoots it forward."),
                Row::toggle("Engine", engine).description("Starts or stops the engine; a stopped engine stays off."),
                Row::toggle("More power", power).description("Half again the top speed and pull."),
                Row::action("Remove Tracker")
                    .description("Takes the tracker off the vehicle you're in (or the one right next to you) and stops it pinging the police, so you can sell it at a chop shop or fence."),
                Row::action("Clone Key")
                    .description("Clones the key of the vehicle you're in (or the one right next to you): its doors unlock and it drives off for you, no hotwiring (it also gets repaired). Also gives you the key cloner and lockpick."),
                Row::action("Debug: snapshot vehicle")
                    .description("Saves the vehicle's memory to a numbered file next to VITrainer.log, for finding where the game keeps things."),
            ],
        )
    }

    /// The vehicle you're in, if it is the one the Customization pages are for.
    fn with_custom_vehicle<T>(&self, g: &Game<'_>, f: impl FnOnce(&zrox::Vehicle<'_>) -> Result<T>) -> Result<T> {
        let me = g.player()?;
        let v = me.vehicle()?.ok_or(Error::Refused("get in the vehicle first"))?;
        if v.entity().address() != self.custom_vehicle {
            return Err(Error::Refused("that's another vehicle: open Customization again"));
        }
        f(&v)
    }

    /// The parts fitted on the Customization vehicle (empty if you're not in it).
    fn custom_fitted(&self, g: &Game<'_>) -> Vec<u32> {
        self.with_custom_vehicle(g, |v| v.custom_items())
            .map(|l| l.into_iter().filter(|i| i.installed).map(|i| i.hash).collect())
            .unwrap_or_default()
    }

    /// Reads the part slots of the vehicle you're in. Each slot's name comes from the game's slot
    /// names; parts of slots the names don't cover go under "Other".
    fn load_custom(&mut self, g: &Game<'_>) -> Result<()> {
        let me = g.player()?;
        let v = me.vehicle()?.ok_or(Error::Refused("get in a vehicle first"))?;
        let items = v.custom_items()?;
        if items.is_empty() {
            return Err(Error::Refused("this vehicle has no parts to change"));
        }
        let kinds = self.slot_kinds.get_or_insert_with(slot_kinds);
        let mut slots: Vec<CustomSlot> = Vec::new();
        for it in &items {
            match slots.iter_mut().find(|s| s.slot == it.slot) {
                Some(s) => s.items.push(it.hash),
                None => {
                    let (name, group) = match kinds.get(&it.slot) {
                        Some(&k) => {
                            let (_, name, group) = vmod_names::KINDS[k as usize];
                            (String::from(name), group)
                        }
                        None => match g.text(it.slot) {
                            Some(t) if !t.trim().is_empty() => (t, OTHER_GROUP),
                            _ => (alloc::format!("Other parts #{:04X}", it.slot & 0xFFFF), OTHER_GROUP),
                        },
                    };
                    slots.push(CustomSlot { slot: it.slot, name, group, items: alloc::vec![it.hash] });
                }
            }
        }
        // Two slots with one name (a kind the game splits): number them.
        let names: Vec<String> = slots.iter().map(|s| s.name.clone()).collect();
        for (i, s) in slots.iter_mut().enumerate() {
            if names.iter().filter(|n| **n == names[i]).count() > 1 {
                let n = names[..i].iter().filter(|n| **n == names[i]).count() + 1;
                s.name = alloc::format!("{} ({n})", names[i]);
            }
        }
        slots.sort_by(|a, b| a.group.cmp(&b.group).then_with(|| a.name.cmp(&b.name)));
        self.custom_vehicle = v.entity().address();
        self.custom_slots = slots;
        Ok(())
    }

    /// The Customization page: the vehicle's part slots, by group.
    fn custom_page(&self, g: &Game<'_>) -> Page {
        let fitted = self.custom_fitted(g);
        let rows = self
            .custom_slots
            .iter()
            .map(|s| {
                let group = vmod_names::GROUPS.get(s.group as usize).copied().unwrap_or("Other");
                let on = s.items.iter().filter(|h| fitted.contains(h)).count();
                let what = if on > 0 { "a part fitted" } else { "stock" };
                Row::submenu(s.name.clone())
                    .detail(alloc::format!("{}", s.items.len()))
                    .description(alloc::format!("{group}: {} choice(s), {what}.", s.items.len()))
            })
            .collect();
        Page::new(CUSTOM, "Customization", rows)
    }

    /// One slot's page: "Stock", then each part, the fitted ones marked.
    fn custom_slot_page(&self, g: &Game<'_>) -> Page {
        let Some(s) = self.custom_slots.get(self.custom_open) else {
            return Page::new(CUSTOM_SLOT, "Customization", Vec::new());
        };
        let fitted = self.custom_fitted(g);
        let any = s.items.iter().any(|h| fitted.contains(h));
        let mut rows = alloc::vec![Row::action("Stock")
            .detail(if any { "" } else { "Fitted" })
            .description("Takes off the parts fitted here: the vehicle's own look comes back.")];
        for (n, &h) in s.items.iter().enumerate() {
            let (name, known) = match part_name(g, h) {
                Some(name) => (name, true),
                None => (alloc::format!("{} {}", s.name, n + 1), false),
            };
            let note = if known { "" } else { " The game hasn't shown this part's name yet; it appears here once a mod shop has." };
            rows.push(
                Row::action(name)
                    .detail(if fitted.contains(&h) { "Fitted" } else { "" })
                    .description(alloc::format!("Fits it in place of what's in this slot.{note}")),
            );
        }
        Page::new(CUSTOM_SLOT, s.name.clone(), rows)
    }

    /// Fits part `hash` in slot `slot` (taking out what's there first), or only empties the slot.
    fn fit_part(&self, g: &Game<'_>, slot: u32, hash: Option<u32>) -> Result<()> {
        self.with_custom_vehicle(g, |v| {
            for i in v.custom_items()? {
                if i.slot == slot && i.installed && Some(i.hash) != hash {
                    v.remove_custom_item(i.hash)?;
                }
            }
            if let Some(h) = hash {
                if !v.has_custom_item(h)? {
                    v.add_custom_item(h)?;
                }
                if !v.has_custom_item(h)? {
                    return Err(Error::Refused("the game didn't take that part"));
                }
            }
            Ok(())
        })
    }

    /// The Saved characters page: every saved character by name.
    fn saved_chars_page(g: &Game<'_>) -> Page {
        let count = g.store().get("people").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
        let mut rows: Vec<Row> = (1..=count)
            .map(|n| {
                let items = saved_person(g, n).map_or(0, |(_, l)| l.split(',').filter(|p| !p.is_empty()).count());
                Row::submenu(saved_person_name(g, n)).description(alloc::format!("Saved with {items} piece(s) of clothing, hair and body."))
            })
            .collect();
        if rows.is_empty() {
            rows.push(Row::action("(none yet)").description("Use \"Save my current look\" or \"Save the person nearest me\" on the Character page."));
        }
        Page::new(SAVED_CHARS, "Saved characters", rows)
    }

    /// The Saved vehicles page: "Save current vehicle", then the saved ones.
    fn cars_page(g: &Game<'_>) -> Page {
        let mut rows = alloc::vec![
            Row::action("Save current vehicle").description("Saves the vehicle you're in: its model, configuration, paint, parts and tint."),
            Row::toggle("Exact look", exact_look_on(g))
                .description("Spawn saved vehicles with their exact livery, body kit and wheels, through the game's own queued creator (the one its vehicle cheats use)."),
        ];
        for n in 1..=car_count(g) {
            if let Some((name, _, look)) = saved_car(g, n) {
                rows.push(Row::submenu(name).description(alloc::format!("Saved with {} custom item(s).", look.items.len())));
            }
        }
        Page::new(CARS, "Saved vehicles", rows)
    }

    /// The name the game shows for a vehicle model, or its hash.
    fn vehicle_name(&mut self, g: &Game<'_>, model: Model) -> String {
        if self.vehicles.is_empty() {
            self.vehicles = vehicle_models(g);
        }
        self.vehicles.iter().find(|v| v.model == model).map_or_else(|| alloc::format!("{:016x}", model.hash()), |v| v.label())
    }
}

impl TrainerMenu {
    /// What the player wears, piece by piece, by name.
    /// Everything the player wears: named clothing first, then the unnamed parts (most people's
    /// clothes are unnamed, like their head and body), each one selectable to take it off.
    fn clothes_page(&mut self, g: &Game<'_>) -> Result<Page> {
        let me = g.player()?;
        let clothes = worn_clothes(g, &*me)?;
        let o = zrox::appearance::Outfit::of(g, &*me)?;
        let all = o.items(g);
        o.release(g);
        self.clothes_listed = clothes.iter().map(|(h, _)| *h).collect();
        self.clothes_named = clothes.len();
        let mut rows: Vec<Row> = clothes
            .into_iter()
            .map(|(_, name)| Row::action(name).description("Clothing: select to take it off."))
            .collect();
        let mut part = 0;
        for i in all {
            if self.clothes_listed.contains(&i.hash) {
                continue;
            }
            let hair = g.item_info(zrox::Item::from_hash(i.hash)).is_some_and(|info| info.kind == ITEM_KIND_HAIR);
            part += 1;
            self.clothes_listed.push(i.hash);
            let (label, what) = if hair {
                (alloc::format!("Hair {:08x}", i.hash), "Hair.")
            } else {
                (
                    alloc::format!("Part {part} ({:08x})", i.hash),
                    "Unnamed part: clothes, head or body. Take it off to see; Put clothes back undoes it.",
                )
            };
            rows.push(Row::action(label).description(what));
        }
        if rows.is_empty() {
            rows.push(Row::action("(nothing)").description("Nothing worn."));
        }
        Ok(Page::new(CLOTHES, "Worn now", rows))
    }
}

impl TrainerMenu {
    /// The world page, showing what is on now.
    fn world_page(&self, g: &Game<'_>) -> Page {
        let (h, m) = g.clock();
        // In row order (the extras module puts its rows in at 1 and 5).
        let mut rows = alloc::vec![Row::submenu("Weather").description("Sunny, rain, storms, fog and every other weather.")];
        rows.push(Row::toggle("Freeze time", g.is_clock_frozen()).description(alloc::format!("Now {h}:{m:02}.")));
        rows.push(Row::action("Clear area").description("Removes the traffic and people around you."));
        rows.push(
            Row::toggle("No NPCs", self.no_npcs)
                .description("No traffic, no parked cars, and the people around you keep being removed."),
        );
        rows.push(Row::action("Skip cutscene").description("Skips the current cutscene."));
        rows.push(Row::action("Skip mission").description("Passes and skips the current story mission."));
        rows.push(
            Row::toggle("Skip checkpoint on fail", self.skip_checkpoint)
                .description("Always show Skip Checkpoint (X) on the mission fail screen."),
        );
        Page::new(WORLD, "World", rows)
    }
}

impl MenuHandler for TrainerMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        g.set_menu_style(&style_spec(g));
        g.set_run_in_scripts(g.store().get_bool("in_scripts").unwrap_or(true));
        Ok(Page::new(
            MAIN,
            "VITrainer",
            alloc::vec![
                Row::submenu("Player").description("Invincible, heal, wanted level, character and clothes, ammo, stamina, noclip, money, abilities."),
                Row::submenu("Vehicle").description("Spawn any vehicle by type, repair, invincible, customization, saved vehicles, tools, neon and paint, tracker, key."),
                Row::submenu("Weapons").description("Weapon tools, and every weapon by type: pistols, SMGs, rifles, shotguns, snipers, launchers, heavy, throwables, melee."),
                extras::main_rows()[0].clone(),
                Row::submenu("World").description("Weather, time, game speed, gravity, traffic, clearing, chaos and missions."),
                extras::main_rows()[1].clone(),
                Row::submenu("Camera").description("Drift mode, the free camera and camera views."),
                Row::submenu("Graphics").description("Screen filters, night and thermal vision, detail distance."),
                Row::submenu("Menu settings").description("Menu look, theme, colors, opacity and size."),
                Row::action("Unload VITrainer")
                    .description("Switches everything off and stops the trainer. Run VITrainer.exe again to load a new version."),
            ],
        ))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        if self.extras.event(g, menu, &event)? {
            return Ok(());
        }
        let r = self.event_own(g, menu, event);
        extras::decorate(menu.page_mut());
        r
    }
}

impl TrainerMenu {
    fn event_own(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        let on_off = |on: bool| if on { "on" } else { "off" };
        match event {
            Event::Selected { page: VEHICLE, row: VEHICLE_SPAWN } => {
                if self.vehicles.is_empty() {
                    self.vehicles = vehicle_models(g);
                }
                if self.vehicle_cat.is_empty() {
                    let classes: alloc::collections::BTreeMap<u64, u8> = g.vehicle_kinds().into_iter().map(|(m, _, class)| (m.hash(), class)).collect();
                    for v in &self.vehicles {
                        let class = classes.get(&v.model.hash()).copied().unwrap_or(255);
                        let name = alloc::format!("{} {}", v.name, v.label());
                        self.vehicle_cat.insert(v.model.hash(), spawn_category(class, &name));
                    }
                }
                let mut counts = [0usize; SPAWN_CATEGORIES.len()];
                for v in &self.vehicles {
                    counts[self.vehicle_cat.get(&v.model.hash()).copied().unwrap_or(CAT_OTHER)] += 1;
                }
                self.spawn_cats = (0..SPAWN_CATEGORIES.len()).filter(|&c| counts[c] > 0).collect();
                let mut rows = alloc::vec![
                    Row::toggle("Delete previous vehicle", DELETE_PREVIOUS.load(core::sync::atomic::Ordering::Relaxed))
                        .description("On: the vehicle you were in is removed when you spawn a new one. Off: it stays where it was."),
                    Row::submenu("Saved vehicles").description("Save the vehicle you're in, with its paint and parts, and spawn it again any time."),
                    Row::submenu("Search all vehicles")
                        .detail(alloc::format!("{}", self.vehicles.len()))
                        .description("Every vehicle, by name: type to search."),
                ];
                rows.extend(self.spawn_cats.iter().map(|&c| Row::submenu(SPAWN_CATEGORIES[c].0).detail(alloc::format!("{}", counts[c]))));
                menu.push(Page::new(SPAWN_CATS, "Spawn vehicle", rows));
            }
            Event::Toggled { page: SPAWN_CATS, row: 0, on } => {
                DELETE_PREVIOUS.store(on, core::sync::atomic::Ordering::Relaxed);
                g.store().set("spawn_delete_previous", on)?;
                say(g, &alloc::format!("Delete previous vehicle: {}", on_off(on)));
            }
            Event::Selected { page: SPAWN_CATS, row: 1 } => menu.push(Self::cars_page(g)),
            Event::Selected { page: SPAWN_CATS, row } if row >= 2 => {
                self.spawn_filter = if row == 2 { None } else { self.spawn_cats.get(row - 3).copied() };
                let title = self.spawn_filter.map_or("All vehicles", |c| SPAWN_CATEGORIES[c].0);
                let rows = self.list("");
                menu.push(Page::new(SPAWN, title, rows).with_search());
            }
            Event::Selected { page: MAIN, row: MAIN_PLAYER } => menu.push(self.player_page(g)?),
            Event::Selected { page: MAIN, row: MAIN_VEHICLE } => menu.push(Self::vehicle_page(g)),
            Event::Selected { page: MAIN, row: MAIN_WEAPONS } => {
                let me = g.player()?;
                self.weapon_models = g
                    .weapons()
                    .into_iter()
                    .filter(|w| me.can_take_weapon(w.weapon).unwrap_or(false) || me.has_weapon(w.weapon).unwrap_or(false))
                    .collect();
                // The categories that have weapons, most used first.
                self.weapon_groups.clear();
                for w in &self.weapon_models {
                    let c = weapon_category(w);
                    if !self.weapon_groups.contains(&c) {
                        self.weapon_groups.push(c);
                    }
                }
                self.weapon_groups.sort_by_key(|c| WEAPON_CATEGORY_ORDER.iter().position(|o| o == c).unwrap_or(WEAPON_CATEGORY_ORDER.len()));
                let mut rows = alloc::vec![extras::weapon_tools_row()];
                for c in &self.weapon_groups {
                    let n = self.weapon_models.iter().filter(|w| weapon_category(w) == *c).count();
                    rows.push(Row::submenu(c.clone()).detail(alloc::format!("{n}")));
                }
                rows.push(Row::submenu("All weapons").detail(alloc::format!("{}", self.weapon_models.len())));
                menu.push(Page::new(WEAPONS, "Weapons", rows));
            }
            Event::Selected { page: WEAPONS, row } if row >= 1 => {
                let group = self.weapon_groups.get(row - 1).cloned();
                let list: Vec<WeaponModel> = self
                    .weapon_models
                    .iter()
                    .filter(|w| group.as_ref().map_or(true, |c| weapon_category(w) == *c))
                    .cloned()
                    .collect();
                self.weapons = list.iter().map(|w| w.weapon).collect();
                let rows = list.iter().map(|w| Row::action(w.label()).detail(w.group.clone()).description("Gives you this weapon with ammo.")).collect();
                menu.push(Page::new(WEAPON_LIST, group.unwrap_or_else(|| String::from("All weapons")), rows));
            }
            Event::Selected { page: MAIN, row: MAIN_WORLD } => menu.push(self.world_page(g)),
            Event::Selected { page: MAIN, row: MAIN_CAMERA } => menu.push(Self::camera_page()),
            Event::Selected { page: MAIN, row: MAIN_GRAPHICS } => menu.push(Self::graphics_page()),
            Event::Selected { page: CAMERA, row: CAMERA_DRIFT_SETTINGS } => menu.push(Self::drift_settings_page()),
            Event::Selected { page: DRIFT_SETTINGS, row } if row == DRIFT_FIELDS.len() => {
                for (i, f) in DRIFT_FIELDS.iter().enumerate() {
                    let _ = g.store().remove(&alloc::format!("drift.{}", f.key));
                    set_drift(i, f.default);
                }
                say(g, "Drift mode settings reset");
                if let Some(p) = menu.page_mut() {
                    *p = Self::drift_settings_page();
                }
            }
            Event::Selected { page: DRIFT_SETTINGS, row } => {
                if row < DRIFT_FIELDS.len() {
                    self.drift_field = row;
                    menu.push(Self::drift_pick_page(row));
                }
            }
            Event::Selected { page: DRIFT_PICK, row } => {
                let i = self.drift_field;
                if let Some(&(name, v)) = DRIFT_FIELDS.get(i).and_then(|f| f.options.get(row)) {
                    g.store().set(&alloc::format!("drift.{}", DRIFT_FIELDS[i].key), v)?;
                    set_drift(i, v);
                    say(g, &alloc::format!("{}: {name}", DRIFT_FIELDS[i].label));
                    if let Some(p) = menu.page_mut() {
                        *p = Self::drift_pick_page(i);
                    }
                }
            }
            Event::Selected { page: MAIN, row: MAIN_UNLOAD } => {
                say(g, "VITrainer unloaded");
                g.unload_mod();
            }
            Event::Toggled { page: WORLD, row: WORLD_FREEZE, on } => {
                g.freeze_clock(on);
                say(g, &alloc::format!("Freeze time: {}", on_off(on)));
            }
            Event::Selected { page: WORLD, row: WORLD_CLEAR } => {
                let (vehicles, people) = g.clear_area(CLEAR_RADIUS)?;
                say(g, &alloc::format!("Cleared {vehicles} vehicles and {people} people"));
            }
            Event::Toggled { page: WORLD, row: WORLD_NO_NPCS, on } => {
                if let Some(id) = self.no_npcs_task.take() {
                    g.cancel(id);
                }
                self.no_npcs = on;
                let density = if on { Some(0.0) } else { None };
                g.set_traffic_density(density)?;
                g.set_parked_vehicle_density(density)?;
                if on {
                    let _ = g.clear_area(NO_NPCS_RADIUS);
                    self.no_npcs_task = Some(g.every(250, |g| {
                        let _ = g.set_traffic_density(Some(0.0));
                        let _ = g.set_parked_vehicle_density(Some(0.0));
                        let _ = g.clear_area(NO_NPCS_RADIUS);
                        Ok(Flow::Continue)
                    }));
                }
                say(g, &alloc::format!("No NPCs: {}", on_off(on)));
            }
            Event::Selected { page: WORLD, row: WORLD_SKIP_MISSION } => {
                if g.skip_mission()? {
                    say(g, "Skipping mission...");
                } else {
                    say(g, "No active mission to skip");
                }
            }
            Event::Toggled { page: WORLD, row: WORLD_SKIP_CHECKPOINT, on } => {
                if let Some(id) = self.skip_task.take() {
                    g.cancel(id);
                }
                let applied = g.set_always_offer_skip_checkpoint(on)?;
                self.skip_checkpoint = on;
                if on {
                    self.skip_task = Some(g.every(2000, |g| {
                        let _ = g.set_always_offer_skip_checkpoint(true);
                        Ok(Flow::Continue)
                    }));
                    if applied {
                        say(g, "Skip checkpoint on fail: on");
                    } else {
                        say(g, "Skip checkpoint on fail: on (waiting for mission)");
                    }
                } else {
                    say(g, "Skip checkpoint on fail: off");
                }
            }
            Event::Selected { page: WORLD, row: WORLD_SKIP_CUTSCENE } => {
                if g.skip_cutscene()? {
                    say(g, "Skipped cutscene");
                } else {
                    say(g, "No skippable cutscene");
                }
            }
            Event::Selected { page: WORLD, row: WORLD_WEATHER } => {
                // The named types: the rest are the game's regional and scripted variants.
                let types: alloc::vec::Vec<_> = g.weather_types().into_iter().filter(|&(_, name)| !name.is_empty()).collect();
                let held = g.held_weather();
                self.weathers = types.iter().map(|&(h, _)| h).collect();
                let mut rows = alloc::vec![Row::action("Natural").description("The weather changes by itself.")];
                rows.extend(types.iter().map(|&(h, name)| {
                    let label = if name.is_empty() { alloc::format!("{h:#010x}") } else { name.into() };
                    Row::action(label).detail(if held == Some(h) { "current" } else { "" })
                }));
                menu.push(Page::new(WEATHER, "Weather", rows));
            }
            Event::Selected { page: WEATHER, row: 0 } => {
                g.clear_weather();
                say(g, "Weather: natural");
            }
            Event::Selected { page: WEATHER, row } => {
                if let Some(&h) = self.weathers.get(row - 1) {
                    g.set_weather(h)?;
                    let name = menu.page().and_then(|p| p.rows.get(row)).map(|r| r.label.clone()).unwrap_or_default();
                    say(g, &alloc::format!("Weather: {name}"));
                }
            }
            Event::Selected { page: WEAPON_LIST, row } => {
                if let Some(&w) = self.weapons.get(row) {
                    g.player()?.give_weapon(w, MENU_AMMO)?;
                    let name = menu.page().and_then(|p| p.rows.get(row)).map(|r| r.label.clone()).unwrap_or_default();
                    say(g, &alloc::format!("{name}: {MENU_AMMO} rounds"));
                }
            }
            Event::Selected { page: VEHICLE, row: VEHICLE_CUSTOM } => {
                self.load_custom(g)?;
                menu.push(self.custom_page(g));
            }
            Event::Selected { page: CUSTOM, row } => {
                if row < self.custom_slots.len() {
                    self.with_custom_vehicle(g, |_| Ok(()))?;
                    self.custom_open = row;
                    menu.push(self.custom_slot_page(g));
                }
            }
            Event::Selected { page: CUSTOM_SLOT, row } => {
                let Some(s) = self.custom_slots.get(self.custom_open).cloned() else { return Ok(()) };
                let part = if row == 0 { None } else { s.items.get(row - 1).copied() };
                if row > 0 && part.is_none() {
                    return Ok(());
                }
                self.fit_part(g, s.slot, part)?;
                let label = match part {
                    None => alloc::format!("{}: stock", s.name),
                    Some(h) => {
                        let name = part_name(g, h).unwrap_or_else(|| alloc::format!("{} {}", s.name, row));
                        alloc::format!("Fitted {name}")
                    }
                };
                say(g, &label);
                let page = self.custom_slot_page(g);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(page.rows);
                }
            }
            Event::Selected { page: VEHICLE, row: VEHICLE_SNAPSHOT } => {
                let me = g.player()?;
                let v = me.vehicle()?.ok_or(Error::Refused("get in the vehicle first"))?;
                let model = v.model()?;
                let addr = v.entity().address();
                // The entity record itself, then each of its components and what they point to.
                let mut parts: Vec<(&str, zrox::MemorySnapshot)> =
                    alloc::vec![("entity", zrox::snapshot_memory(addr, 0x100, 32, SNAPSHOT_FOLLOW_LEN))];
                for (name, at) in v.component_addresses()? {
                    parts.push((name, zrox::snapshot_memory(at, SNAPSHOT_LEN, SNAPSHOT_FOLLOW, SNAPSHOT_FOLLOW_LEN)));
                }
                let snap: Vec<(usize, Vec<u8>)> = parts.iter().flat_map(|(_, s)| s.iter().cloned()).collect();
                let bytes = zrox::encode_labelled(&parts);
                let n = g.store().get("snapshots").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) + 1;
                let file = alloc::format!("{SNAPSHOT_DIR}VITrainer_snapshot_{n:03}.bin");
                if !zrox::host::write_new_file(&file, &bytes) {
                    zrox::log!("snapshot {n}: could not write {file}");
                    return Err(Error::Refused("the snapshot file couldn't be written"));
                }
                g.store().set("snapshots", n)?;
                let name = self.vehicle_name(g, model);
                // The configuration the vehicle was created with (creation-info component).
                if let Some((_, s)) = parts.iter().find(|(p, _)| *p == "creation") {
                    if let Some((_, b)) = s.first() {
                        let u = |o: usize| b.get(o..o + 4).map_or(0, |x| u32::from_le_bytes(x.try_into().unwrap_or([0; 4])));
                        let ids: Vec<String> = (0..7).map(|i| alloc::format!("{:08x}", u(0x108 + 8 * i))).collect();
                        zrox::log!(
                            "snapshot {n}: configuration {:08x} / {:08x}, second {:08x}, ids [{}], last {:08x}, variation flag {}, list count {}",
                            u(0xF8),
                            u(0xFC),
                            u(0x100),
                            ids.join(" "),
                            u(0x140),
                            b.get(0x149).copied().unwrap_or(0xFF),
                            u(0x164),
                        );
                    }
                }
                zrox::log!(
                    "snapshot {n}: {name} (model {:016x}) at {addr:#x}: {} blocks, {} parts ({}); health {:.0}; file {file}",
                    model.hash(),
                    snap.len(),
                    parts.len(),
                    parts.iter().map(|(p, _)| *p).collect::<Vec<_>>().join(", "),
                    v.entity().health().map_or(-1.0, |(h, _)| h),
                );
                say(g, &alloc::format!("Snapshot {n} saved ({name})"));
            }
            Event::Selected { page: CARS, row: 0 } => {
                let me = g.player()?;
                let v = me.vehicle()?.ok_or(Error::Refused("get in the vehicle you want to save first"))?;
                let model = v.model()?;
                let look = CarLook::of(&v);
                let n = car_count(g) + 1;
                let base = self.vehicle_name(g, model);
                let same = (1..n).filter(|k| saved_car(g, *k).is_some_and(|(_, m, _)| m == model)).count();
                let name = if same == 0 { base } else { alloc::format!("{base} ({})", same + 1) };
                g.store().set(&alloc::format!("car.{n}"), alloc::format!("{:016x}|{}", model.hash(), look.encode()))?;
                g.store().set(&alloc::format!("car.{n}.name"), &name)?;
                g.store().set("cars", n)?;
                zrox::log!("saved vehicle {n}: {name}, model {:016x}, {} items", model.hash(), look.items.len());
                say(g, &alloc::format!("Saved {name}"));
                if let Some(p) = menu.page_mut() {
                    *p = Self::cars_page(g);
                }
            }
            Event::Toggled { page: CARS, row: 1, on } => {
                g.store().set("car_exact", on)?;
                say(g, &alloc::format!("Exact look: {}", on_off(on)));
            }
            Event::Selected { page: CARS, row } if row >= 2 => {
                if let Some((name, _, _)) = saved_car(g, row - 1) {
                    self.car_selected = row - 1;
                    menu.push(Page::new(
                        CAR_PICK,
                        name,
                        alloc::vec![
                            Row::action("Spawn it").description("Spawns it ahead of you, looking as saved, and puts you in it."),
                            Row::action("Delete").description("Removes it from your saved vehicles."),
                        ],
                    ));
                }
            }
            Event::Selected { page: CAR_PICK, row: 0 } => {
                if let Some((name, model, look)) = saved_car(g, self.car_selected) {
                    say(g, &alloc::format!("Spawning {name}"));
                    // A timer step: if the model has to stream in first, it runs again until it is.
                    g.after(0, move |g| spawn_car(g, model, Some(look.clone())));
                }
            }
            Event::Selected { page: CAR_PICK, row: 1 } => {
                if let Some((name, _, _)) = saved_car(g, self.car_selected) {
                    delete_car(g, self.car_selected)?;
                    say(g, &alloc::format!("Deleted {name}"));
                    menu.pop();
                    if let Some(p) = menu.page_mut() {
                        *p = Self::cars_page(g);
                    }
                }
            }
            Event::Selected { page: VEHICLE, row: VEHICLE_CLONE_KEY } => {
                let me = g.player()?;
                let v = match me.vehicle()? {
                    Some(v) => v,
                    None => match g.closest_vehicle(14.0) {
                        Ok(v) => v,
                        Err(_) => {
                            say(g, "Get in a vehicle (or stand next to one) first");
                            return Ok(());
                        }
                    },
                };
                let changed = v.clone_key()?;
                let tools = me.grant_key_cloner().unwrap_or(false);
                // Changing the ignition under the game left the vehicle unable to drive until it
                // was repaired: give it the same reset Repair does, and start the engine if you're in it.
                let _ = v.repair();
                let driving = me.vehicle().ok().flatten().map(|m| m.address()) == Some(v.address());
                if driving {
                    let _ = v.set_engine_on(true, true, false);
                }
                zrox::log!("clone key: vehicle changed: {changed}, key cloner given: {tools}, reset and engine on: {driving}");
                say(g, if changed { "Key cloned: the vehicle is unlocked and starts for you" } else { "Key cloned (it was already unlocked and keyless)" });
            }
            Event::Selected { page: VEHICLE, row: VEHICLE_TRACKER } => {
                let me = g.player()?;
                let v = match me.vehicle()? {
                    Some(v) => v,
                    None => match g.closest_vehicle(14.0) {
                        Ok(v) => v,
                        Err(_) => {
                            say(g, "Get in a vehicle (or stand next to one) first");
                            return Ok(());
                        }
                    },
                };
                let (part, jammed) = v.remove_tracker()?;
                let left = v.tracker_part().ok().flatten();
                // The game puts the tracker back: keep taking it off this vehicle while it exists.
                if let Ok(h) = v.handle() {
                    keep_tracker_off(g, h);
                }
                zrox::log!("tracker: part {} (still on: {}), tracker blocked: {jammed}", if part { "taken off" } else { "none" }, left.is_some());
                say(
                    g,
                    match (part, jammed, left.is_some()) {
                        (_, _, true) => "Couldn't take the tracker off this vehicle",
                        (true, _, false) => "Tracker removed",
                        (false, true, false) => "Tracker removed (it was only pinging)",
                        (false, false, false) => "This vehicle has no tracker",
                    },
                );
            }
            Event::Selected { page: VEHICLE, row } => {
                let what = with_vehicle(g, |v| match row {
                    VEHICLE_REPAIR => v.repair().map(|_| "Repaired"),
                    VEHICLE_FLIP => v.flip_upright().map(|_| "Flipped upright"),
                    VEHICLE_BOOST => v.boost(BOOST_SPEED).map(|_| "Boost"),
                    _ => Ok(""),
                })?;
                say(g, what);
            }
            Event::Toggled { page: VEHICLE, row: VEHICLE_POWER, on } => {
                with_vehicle(g, |v| v.set_power_percent(if on { POWER_PERCENT } else { 0.0 }))?;
                say(g, &alloc::format!("More power: {}", on_off(on)));
            }
            Event::Toggled { page: VEHICLE, row: VEHICLE_ENGINE, on } => {
                with_vehicle(g, |v| v.set_engine_on(on, true, !on))?;
                say(g, &alloc::format!("Engine: {}", on_off(on)));
            }
            Event::Toggled { page: CAMERA, row: CAMERA_DRIFT, on } => {
                DRIFT_MODE.store(on, core::sync::atomic::Ordering::Relaxed);
                if on {
                    extras::drift_started();
                }
                g.store().set("veh_drift", on)?;
                say(g, &alloc::format!("Drift mode: {}", on_off(on)));
            }
            Event::Toggled { page: VEHICLE, row: VEHICLE_NO_COSMETIC, on } => {
                NO_COSMETIC.store(on, core::sync::atomic::Ordering::Relaxed);
                g.store().set("veh_no_cosmetic", on)?;
                say(g, &alloc::format!("No cosmetic damage: {}", on_off(on)));
            }
            Event::Toggled { page: VEHICLE, row: VEHICLE_INVINCIBLE, on } => {
                with_vehicle(g, |v| v.set_invincible(on))?;
                say(g, &alloc::format!("Invincible vehicle: {}", on_off(on)));
            }
            Event::Search { page: SPAWN, text } => {
                let rows = self.list(&text);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
            }
            Event::Selected { page: SPAWN, row } => {
                if let Some(&model) = self.listed.get(row) {
                    // A timer step: if the model has to stream in first, it runs again until it is.
                    g.after(0, move |g| spawn(g, model));
                }
            }
            Event::Selected { page: PLAYER, row: PLAYER_MONEY } => menu.push(Self::money_page(g)),
            Event::Selected { page: MONEY, row } => {
                if let Some(&amount) = CASH_AMOUNTS.get(row) {
                    let me = g.player()?;
                    // The wallet's count is 32-bit: refuse an amount that would wrap it.
                    if me.cash()?.checked_add(amount).is_none() {
                        return Err(Error::Refused("your wallet can't hold that much more"));
                    }
                    me.give_cash(amount)?;
                    say(g, &alloc::format!("Added {}", dollars(amount)));
                }
            }
            Event::Selected { page: PLAYER, row: PLAYER_CHARACTER } => menu.push(character_page(g)),
            Event::Selected { page: PLAYER, row: PLAYER_RELATIONSHIP } => {
                menu.push(Page::new(RELATIONSHIP, "Relationship status", self.relationship_rows()));
            }
            Event::Selected { page: PLAYER, row: PLAYER_CRIMINAL } => {
                menu.push(Page::new(CRIMINAL, "Criminal status", self.criminal_rows()));
            }
            Event::Selected { page: RELATIONSHIP, row: 0 } => {
                if let Some(id) = self.relationship_task.take() {
                    g.cancel(id);
                }
                self.fixed_relationship = None;
                let rows = self.relationship_rows();
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
                say(g, "Relationship: natural");
            }
            Event::Selected { page: RELATIONSHIP, row } => {
                if let Some(&level) = RelationshipLevel::ALL.get(row - 1) {
                    if let Some(id) = self.relationship_task.take() {
                        g.cancel(id);
                    }
                    g.set_relationship_level(level)?;
                    self.fixed_relationship = Some(level);
                    self.relationship_task = Some(g.every(2000, move |g| {
                        let _ = g.set_relationship_level(level);
                        Ok(Flow::Continue)
                    }));
                    let rows = self.relationship_rows();
                    if let Some(page) = menu.page_mut() {
                        page.set_rows(rows);
                    }
                    say(g, &alloc::format!("Relationship: {} (fixed)", level.label()));
                }
            }
            Event::Selected { page: CRIMINAL, row: 0 } => {
                if let Some(id) = self.criminal_task.take() {
                    g.cancel(id);
                }
                self.fixed_criminal = None;
                let rows = self.criminal_rows();
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
                say(g, "Criminal status: natural");
            }
            Event::Selected { page: CRIMINAL, row } => {
                if let Some(&status) = CriminalStatus::ALL.get(row - 1) {
                    if let Some(id) = self.criminal_task.take() {
                        g.cancel(id);
                    }
                    g.set_criminal_status(status)?;
                    self.fixed_criminal = Some(status);
                    self.criminal_task = Some(g.every(2000, move |g| {
                        let _ = g.set_criminal_status(status);
                        Ok(Flow::Continue)
                    }));
                    let rows = self.criminal_rows();
                    if let Some(page) = menu.page_mut() {
                        page.set_rows(rows);
                    }
                    say(g, &alloc::format!("Criminal status: {} (fixed)", status.label()));
                }
            }
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 3 => {
                let page = self.wardrobe_page(g);
                menu.push(page);
            }
            Event::Selected { page: WARDROBE, row } => {
                if let Some(&c) = self.wardrobe_cats.get(row).filter(|&&c| c != usize::MAX) {
                    let page = self.wardrobe_list(g, c, "");
                    menu.push(page);
                }
            }
            Event::Search { page: WARDROBE_LIST, text } => {
                let page = self.wardrobe_list(g, self.wardrobe_cat, &text);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(page.rows);
                }
            }
            Event::Selected { page: WARDROBE_LIST, row } => {
                if let Some(&item) = self.wardrobe_listed.get(row) {
                    let page = self.wardrobe_item_page(g, item)?;
                    menu.push(page);
                }
            }
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 5 => menu.push(self.people_page(g)),
            Event::Selected { page: PEOPLE, row: 0 } => {
                let peds = g.nearby_peds(15.0)?;
                let Some(ped) = peds.first() else {
                    say(g, "Nobody within 15 m");
                    return Ok(());
                };
                let model = ped.model()?;
                let o = zrox::appearance::Outfit::of(g, ped)?;
                let items = o.items(g);
                o.release(g);
                self.forget_clothes(g);
                let look = (!items.is_empty()).then(|| item_list(&items));
                play_as(g, model, String::from("the person nearest you"), look)?;
            }
            Event::Selected { page: PEOPLE, row: 1 } => {
                let page = self.people_seen_page(g);
                menu.push(page);
            }
            Event::Selected { page: PEOPLE, row: 2 } => {
                let page = self.people_all_page(g, "");
                menu.push(page);
            }
            Event::Search { page: PEOPLE_ALL, text } => {
                let page = self.people_all_page(g, &text);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(page.rows);
                }
            }
            Event::Selected { page: PEOPLE_SEEN | PEOPLE_ALL, row } => {
                if let Some(&model) = self.people_listed.get(row) {
                    self.forget_clothes(g);
                    let look = g.store().get(&outfit_key(model));
                    play_as(g, model, person_name(model).unwrap_or_else(|| alloc::format!("{:08x}", model.hash() >> 32)), look)?;
                }
            }
            Event::Selected { page: WARDROBE_ITEM, row } => {
                let Some(item) = self.wardrobe_choice else { return Ok(()) };
                let replace = if row == 0 { None } else { self.wardrobe_replace.get(row - 1).copied() };
                if row > 0 && replace.is_none() {
                    return Ok(());
                }
                if self.clothes_before.is_none() {
                    self.clothes_before = zrox::appearance::Outfit::of(g, &*g.player()?).ok();
                }
                wear(g, item, replace)?;
                menu.pop();
            }
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 6 => {
                let (name, items) = save_nearest_person(g)?;
                say(g, &alloc::format!("Saved as {name} ({items} items)"));
                if let Some(p) = menu.page_mut() {
                    *p = character_page(g);
                }
            }
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 7 => {
                let (name, items) = save_my_look(g)?;
                say(g, &alloc::format!("Saved as {name} ({items} items)"));
                if let Some(p) = menu.page_mut() {
                    *p = character_page(g);
                }
            }
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 8 => menu.push(Self::saved_chars_page(g)),
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 10 => menu.push(extras::tattoos_page()),
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 9 => {
                let page = extras::outfits_page(&mut self.extras, g);
                menu.push(page);
            }
            Event::Selected { page: SAVED_CHARS, row } => {
                let n = row + 1;
                if saved_person(g, n).is_some() {
                    self.char_selected = n;
                    menu.push(Page::new(
                        SAVED_CHAR_PICK,
                        saved_person_name(g, n),
                        alloc::vec![
                            Row::action("Play as").description("Become this character, wearing exactly what was saved."),
                            Row::action("Delete").description("Removes it from your saved characters."),
                        ],
                    ));
                }
            }
            Event::Selected { page: SAVED_CHAR_PICK, row: 1 } => {
                let n = self.char_selected;
                let name = saved_person_name(g, n);
                delete_saved_person(g, n)?;
                say(g, &alloc::format!("Deleted {name}"));
                menu.pop();
                if let Some(p) = menu.page_mut() {
                    *p = Self::saved_chars_page(g);
                }
            }
            Event::Selected { page: SAVED_CHAR_PICK, row: 0 } => {
                let n = self.char_selected;
                let Some((model, list)) = saved_person(g, n) else { return Ok(()) };
                let name = g.store().get(&alloc::format!("person.{n}.name")).unwrap_or_else(|| alloc::format!("Person {n}"));
                self.forget_clothes(g);
                g.after(0, move |g| {
                    g.set_player_model(model)?;
                    say(g, &alloc::format!("Playing as {name}"));
                    dress(g, &name, Some(list.clone()), true)
                });
            }
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 1 => {
                let me = g.player()?;
                let clothes = worn_clothes(g, &*me)?;
                if clothes.is_empty() {
                    say(g, "No clothes to take off");
                    return Ok(());
                }
                if self.clothes_before.is_none() {
                    self.clothes_before = zrox::appearance::Outfit::of(g, &*me).ok();
                }
                // One piece at a time: several taken off in the same frame can leave one on (the top
                // stayed). Each step takes off what is still on, until nothing is or 40 steps passed.
                let mut steps = 0;
                let mut tries: Vec<(u32, u32)> = Vec::new();
                g.every(250, move |g| {
                    steps += 1;
                    let me = g.player()?;
                    let left = worn_clothes(g, &*me)?;
                    let tried = |h: u32| tries.iter().find(|(t, _)| *t == h).map_or(0, |(_, n)| *n);
                    let Some((hash, name)) = left.iter().find(|(h, _)| tried(*h) < 3) else {
                        say(g, if left.is_empty() { "Clothes off" } else { "Clothes off (some pieces wouldn't come off)" });
                        return Ok(Flow::Stop);
                    };
                    match tries.iter_mut().find(|(t, _)| t == hash) {
                        Some((_, n)) => *n += 1,
                        None => tries.push((*hash, 1)),
                    }
                    let kind = g.item_info(zrox::Item::from_hash(*hash)).map_or(0, |i| i.kind);
                    zrox::log!("clothes: {name} is kind {kind:08x}");
                    if let Err(e) = me.take_off(*hash) {
                        zrox::log!("clothes: {name}: {e}");
                    } else {
                        zrox::log!("clothes: took off {name}");
                    }
                    Ok(if steps >= 40 { Flow::Stop } else { Flow::Continue })
                });
            }
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 2 => {
                let Some(outfit) = self.clothes_before.take() else {
                    say(g, "Nothing to put back");
                    return Ok(());
                };
                let me = g.player()?;
                let r = outfit.apply(g, &*me, move |g, r| {
                    match &r {
                        Ok(()) => say(g, "Clothes back on"),
                        Err(e) => say(g, &alloc::format!("Couldn't put clothes back: {e}")),
                    }
                    outfit.release(g);
                    Ok(())
                });
                if let Err(e) = r {
                    outfit.release(g);
                    return Err(e);
                }
            }
            Event::Selected { page: CHARACTER, row } if row == CHARACTERS.len() + 4 => {
                let page = self.clothes_page(g)?;
                menu.push(page);
            }
            Event::Selected { page: CLOTHES, row } if row >= self.clothes_named => {
                if let Some(&hash) = self.clothes_listed.get(row) {
                    self.part_selected = Some(hash);
                    menu.push(Page::new(
                        CLOTHES_PART,
                        "Part",
                        alloc::vec![
                            Row::action("Take it off").description("Put clothes back undoes it."),
                            Row::action("Remember as clothing")
                                .description("Take off all clothes takes it off from now on, on everyone wearing it."),
                        ],
                    ));
                }
            }
            Event::Selected { page: CLOTHES_PART, row } => {
                let Some(hash) = self.part_selected else { return Ok(()) };
                let me = g.player()?;
                if row == 0 {
                    if self.clothes_before.is_none() {
                        self.clothes_before = zrox::appearance::Outfit::of(g, &*me).ok();
                    }
                    me.take_off(hash)?;
                    zrox::log!("clothes: took off part {hash:08x} (model {:016x})", me.model().map_or(0, |m| m.hash()));
                } else {
                    let mut list = learned_clothing(g);
                    if !list.contains(&hash) {
                        list.push(hash);
                        let text = list.iter().map(|h| alloc::format!("{h:08x}")).collect::<Vec<_>>().join(",");
                        g.store().set("clothing", text)?;
                    }
                    zrox::log!("clothes: part {hash:08x} remembered as clothing");
                    say(g, "Remembered as clothing");
                }
                menu.pop();
                let page = self.clothes_page(g)?;
                if let Some(p) = menu.page_mut() {
                    *p = page;
                }
            }
            Event::Selected { page: CLOTHES, row } => {
                if let Some(&hash) = self.clothes_listed.get(row) {
                    let me = g.player()?;
                    if self.clothes_before.is_none() {
                        self.clothes_before = zrox::appearance::Outfit::of(g, &*me).ok();
                    }
                    me.take_off(hash)?;
                    zrox::log!("clothes: took off part {hash:08x} (model {:016x})", me.model().map_or(0, |m| m.hash()));
                    let page = self.clothes_page(g)?;
                    if let Some(p) = menu.page_mut() {
                        *p = page;
                    }
                }
            }
            Event::Selected { page: CHARACTER, row } => match CHARACTERS.get(row) {
                Some(&(name, model)) => {
                    // No switching straight between Jason and Lucia.
                    let now = g.player()?.model()?;
                    let (jason, lucia) = (CHARACTERS[0].1, CHARACTERS[1].1);
                    if (model == jason && now == lucia) || (model == lucia && now == jason) {
                        let me = if now == jason { "Jason" } else { "Lucia" };
                        zrox::log!("character: refused a switch from {me} to {name}");
                        say(g, &alloc::format!("You're playing as {me}: you can't switch to {name}"));
                        return Ok(());
                    }
                    // Without a remembered look the new ped would have no body: invisible.
                    let _ = learn_outfits(g);
                    if g.store().get(&outfit_key(model)).is_none() {
                        say(g, &alloc::format!("Can't play as {name} yet: get near {name} once so the trainer can see how they look"));
                        return Ok(());
                    }
                    self.forget_clothes(g);
                    // The model may need to stream in first: retried until it is.
                    g.after(0, move |g| {
                        let _ = learn_outfits(g);
                        g.set_player_model(model)?;
                        say(g, &alloc::format!("Playing as {name}"));
                        dress_switched(g, name, model)
                    });
                }
                None => {
                    self.forget_clothes(g);
                    g.restore_player_model()?;
                    say(g, "Back to yourself");
                }
            },
            Event::Selected { page: PLAYER, row: PLAYER_WANTED } => menu.push(Self::wanted_page(g)),
            Event::Toggled { page: WANTED, row: 0, on } => {
                set_never_wanted(g, on)?;
                say(g, &alloc::format!("Never wanted: {}", on_off(on)));
                if let Some(p) = menu.page_mut() {
                    if p.id == WANTED {
                        *p = Self::wanted_page(g);
                    }
                }
                show_wanted_on_player_page(g, menu);
            }
            Event::Selected { page: WANTED, row } if (1..=7).contains(&row) => {
                let me = g.player()?;
                let level = row as u32 - 1;
                // Raising does nothing while the police ignore the player.
                if level > 0 && NEVER_WANTED.swap(false, core::sync::atomic::Ordering::Relaxed) {
                    me.never_wanted(false)?;
                    zrox::log!("never wanted: off (wanted level set)");
                }
                me.set_wanted_level(level)?;
                if level == 0 {
                    // Called off for good: the clear-wanted command too, and no new stars for a
                    // while, so the search that was on can't put them back at once.
                    me.clear_wanted_level()?;
                    if !NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed) {
                        me.set_ignored_by_police(true)?;
                        g.after(NO_STARS_GRACE_MS, |g| {
                            if !NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed) {
                                g.player()?.set_ignored_by_police(false)?;
                                zrox::log!("wanted: the police notice crimes again");
                            }
                            Ok(())
                        });
                    }
                }
                say(g, &match level {
                    0 => String::from("Wanted level cleared"),
                    1 => String::from("Wanted level: 1 star"),
                    n => alloc::format!("Wanted level: {n} stars"),
                });
                if let Some(p) = menu.page_mut() {
                    *p = Self::wanted_page(g);
                }
                show_wanted_on_player_page(g, menu);
            }
            Event::Selected { page: MAIN, row: MAIN_SETTINGS } => menu.push(Self::settings_page(g)),
            Event::Toggled { page: SETTINGS, row, on } if row == STYLE_FIELDS.len() + 1 => {
                g.store().set("in_scripts", on)?;
                g.set_run_in_scripts(on);
                say(g, &alloc::format!("Run inside the game's scripts: {}", on_off(on)));
            }
            Event::Selected { page: SETTINGS, row } if row == STYLE_FIELDS.len() + 2 => {
                let now = g.store().get("style.theme").unwrap_or_default();
                let rows = THEMES.iter().map(|t| Row::action(t.name).detail(if t.name == now { "now" } else { "" })).collect();
                menu.push(Page::new(THEME_PICK, "Theme", rows));
            }
            Event::Selected { page: THEME_PICK, row } => {
                if let Some(t) = THEMES.get(row) {
                    apply_theme(g, t)?;
                    g.set_menu_style(&style_spec(g));
                    say(g, &alloc::format!("Theme: {}", t.name));
                    menu.pop();
                    if let Some(p) = menu.page_mut() {
                        *p = Self::settings_page(g);
                    }
                }
            }
            Event::Selected { page: SETTINGS, row } if row == STYLE_FIELDS.len() => {
                for f in &STYLE_FIELDS {
                    let _ = g.store().remove(&alloc::format!("style.{}", f.key));
                }
                for k in THEME_KEYS.iter().chain(["theme"].iter()) {
                    let _ = g.store().remove(&alloc::format!("style.{k}"));
                }
                g.set_menu_style(&style_spec(g));
                say(g, "Menu settings reset");
                if let Some(p) = menu.page_mut() {
                    *p = Self::settings_page(g);
                }
            }
            Event::Selected { page: SETTINGS, row } => {
                if let Some(page) = self.settings_pick_page(g, row) {
                    menu.push(page);
                }
            }
            Event::Selected { page: SETTINGS_PICK, row } => {
                let field = self.settings_field;
                if let Some(&(_, value)) = STYLE_FIELDS.get(field).and_then(|f| f.options.get(row)) {
                    g.store().set(&alloc::format!("style.{}", STYLE_FIELDS[field].key), value)?;
                    g.set_menu_style(&style_spec(g));
                    if let Some(page) = self.settings_pick_page(g, field) {
                        if let Some(p) = menu.page_mut() {
                            *p = page;
                        }
                    }
                }
            }
            Event::Selected { page: PLAYER, row: PLAYER_UNSTUCK } => {
                let me = g.player()?;
                // In a vehicle (a drone, a trailer): out of it, on foot beside it.
                let beside = me.vehicle()?.and_then(|v| {
                    let pos = v.position().ok()?;
                    Some(pos + Vec3::new(UNSTUCK_SIDE_M, 0.0, 0.5))
                });
                me.clear_tasks()?;
                if let Some(at) = beside {
                    let _ = me.teleport(at);
                }
                zrox::log!("player: tasks cleared (get unstuck){}", if beside.is_some() { ", out of the vehicle" } else { "" });
                say(g, "You should be able to move again");
            }
            Event::Selected { page: PLAYER, row: PLAYER_HEAL } => {
                g.player()?.heal()?;
                say(g, "Healed");
            }
            Event::Toggled { page: PLAYER, row: PLAYER_NOCLIP, on } => {
                if let Some(id) = self.noclip_task.take() {
                    g.cancel(id);
                }
                let me = g.player()?;
                if on {
                    if self.noclip_restore.is_none() {
                        self.noclip_restore = Some((me.is_invincible()?, me.can_ragdoll()?));
                    }
                    me.set_invincible(true)?;
                    me.set_can_ragdoll(false)?;
                    NOCLIP_ON.store(true, core::sync::atomic::Ordering::Relaxed);
                    let mut last = g.now_ms();
                    self.noclip_task = Some(g.every(1, move |g| {
                        let _ = noclip_step(g, &mut last);
                        Ok(Flow::Continue)
                    }));
                } else {
                    NOCLIP_ON.store(false, core::sync::atomic::Ordering::Relaxed);
                    if let Some((invincible, ragdoll)) = self.noclip_restore.take() {
                        me.set_invincible(invincible)?;
                        me.set_can_ragdoll(ragdoll)?;
                    }
                    let _ = me.set_velocity(Vec3::new(0.0, 0.0, 0.0));
                }
                say(g, &alloc::format!("Noclip: {}", on_off(on)));
            }
            Event::Toggled { page: PLAYER, row, on } => {
                let me = g.player()?;
                let what = match row {
                    PLAYER_INVINCIBLE => me.set_invincible(on).map(|_| "Invincible"),
                    PLAYER_AMMO => me.set_infinite_ammo(on).map(|_| "Infinite ammo"),
                    PLAYER_STAMINA => me.set_infinite_stamina(on).map(|_| "Infinite stamina"),
                    PLAYER_RUN => me.set_run_speed(if on { FAST_RUN } else { 1.0 }).map(|_| "Fast run"),
                    PLAYER_BULLET => me.set_proof(DamageType::BULLET, on).map(|_| "Bulletproof"),
                    PLAYER_FIRE => me.set_proof(DamageType::FIRE, on).map(|_| "Fireproof"),
                    PLAYER_EXPLOSION => me.set_proof(DamageType::EXPLOSION, on).map(|_| "Explosion-proof"),
                    PLAYER_FALL => me.set_proof(DamageType::FALL, on).map(|_| "No fall damage"),
                    PLAYER_RAGDOLL => me.set_can_ragdoll(!on).map(|_| "No ragdoll"),
                    _ => return Ok(()),
                }?;
                say(g, &alloc::format!("{what}: {}", on_off(on)));
            }
            _ => {}
        }
        Ok(())
    }
}

/// The `vehicle` setting.
enum Choice {
    Hash(Model),
    Name(String),
}

/// The model of the nearest vehicle, or the first vehicle-cheat model this build knows when none
/// is near.
/// A 64-bit model hash, as `0x...` or decimal.
fn parse_hash(v: &str) -> Option<Model> {
    let v = v.trim();
    match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16).ok(),
        None => v.parse::<u64>().ok(),
    }
    .map(Model::from_hash)
}

fn nearest_vehicle_model(g: &Game<'_>) -> Result<Model> {
    match g.nearest_vehicle(COPY_RADIUS_M) {
        Ok(v) => v.model(),
        Err(Error::NotFound) => vehicle::CHEAT_TABLE
            .into_iter()
            .find(|&m| g.request_model(m).is_ok())
            .ok_or(Error::NotFound),
        Err(e) => Err(e),
    }
}
