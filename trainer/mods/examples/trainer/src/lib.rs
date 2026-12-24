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
//! | `spawn_companion` | Unbound   | Spawns a ped 3 m ahead of the player, facing them.                   |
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
use alloc::rc::Rc;
use core::cell::{Cell, RefCell};

use zrox::menu::{Event, Input, Menu, MenuHandler, Page, Row};

mod city;
mod entity_overlay;
mod jiggle;
mod jiggle_pose;
mod extras;
mod camera_effects;
mod camera_shake_data;
mod prop_browser;
mod shop_capture;
mod telemetry;
mod looks;
mod model_changer;
mod npc_clothes;
mod npc_body;
mod locations;
mod wardrobe;
mod garment_names;
mod garment_tables;
mod presets;
mod quick;
mod script_hook;
mod spawner;
mod showroom;
mod header_brand;
mod garage;
mod carry;
mod showcase;
mod dressing;
mod pictures;
mod weapon_specs;
mod progression;
mod cosmetic_unlocks;
mod customization_labels;

mod render_profile;
mod wind;
mod tattoos;
mod catalog_data;
mod names;
mod openvi_assets;
mod vmod_names;
mod vehicle_assets;
mod wd_tables;
use zrox::Vec3;
use zrox::{
    catalog, vehicle, AccountKind, CriminalStatus, DamageType, Entity, Error, Flow, Game, Key, Mod, Model,
    RelationshipLevel, Result, TaskId, VehicleModel, Weapon, WeaponModel,
};

/// How long a spawned vehicle may take to be ready to get into.
const VEHICLE_READY_WAIT_MS: u64 = 5000;
/// How far around the player `inspect` looks, and how many of each kind it lists.
const INSPECT_RADIUS_M: f32 = 50.0;
const INSPECT_EACH: usize = 5;
/// Where companions and props appear, ahead of the player.
const COMPANION_DISTANCE_M: f32 = 3.0;
const PROP_DISTANCE_M: f32 = 2.0;
/// How far to look for a vehicle to copy when no model is configured.
const COPY_RADIUS_M: f32 = 80.0;

#[cfg(not(test))]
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

    let trainer = TrainerMenu::default();
    let cleanup_model_changer = trainer.model_changer.cleanup();
    let hud = trainer.hud.clone();
    let overlay = trainer.overlay.clone();
    let showroom = trainer.showroom.clone();
    let header_brand = trainer.header_brand.clone();
    let jiggle = trainer.jiggle.clone();
    let saved_jiggle = jiggle.clone();
    let restore_temporary_effects = trainer.extras.restore_temporary_effects();
    let start_camera_effects = trainer.camera_effects.starter();
    let stop_camera_effects = trainer.camera_effects.cleanup();
    let cosmetic_damage = trainer.cosmetic_damage.clone();
    let restore_cosmetic_damage = cosmetic_damage.clone();
    let closed_garage = trainer.garage.clone();
    let closed_showcase = trainer.showcase.clone();
    let closed_busy = trainer.custom_pending.clone();
    let closed_refresh = trainer.custom_refresh.clone();
    let unload_showcase = trainer.showcase.clone();
    let closed_dressing = trainer.dressing.clone();
    let closed_weapons = trainer.weapon_try.clone();
    let closed_outfit = trainer.outfit_edit.clone();
    let closed_prefetch = trainer.prefetch.clone();
    let unload_prefetch = trainer.prefetch.clone();
    let start_carry = trainer.carry.clone();
    let unload_carry = trainer.carry.clone();
    m.menu(Key::F4, trainer);
    // Unloading (the menu's "Unload VITrainer"): put back what the trainer changed; VITrainer itself stops
    // the timers (noclip, No NPCs) and closes the menu.
    m.on_unload(move |g| {
        unload_showcase.borrow_mut().release(g);
        release_prefetch(g, &unload_prefetch);
        hud.stop(g);
        overlay.stop(g);
        showroom.borrow_mut().stop(g);
        header_brand.borrow_mut().stop(g);

        wind::restore();
        jiggle.stop(g);
        city::unload(g);
        prop_browser::unload(g);
        restore_temporary_effects(g);
        stop_camera_effects();
        let _ = g.set_nitrous_tint(true);
        restore_cosmetic_protection(g, &restore_cosmetic_damage);
        extras::unload(g);
        cleanup_model_changer(g);
        let cam = DRIFT_CAM_ID.swap(-1, core::sync::atomic::Ordering::Relaxed);
        if cam >= 0 {
            let _ = g.stop_rendering_cameras(0);
            zrox::Camera::from_id(cam).destroy();
        }
        let _ = g.set_traffic_density(None);
        let _ = g.set_parked_vehicle_density(None);
        // What was earned or spent as another model goes to the story character first.
        unload_carry.borrow_mut().settle(g);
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
    m.on_start(move |g| {
        zrox::catalog::set_weapon_names(|hash| garment_names::catalog_label(hash).name);
        start_camera_effects(g);
        // When the menu closes however it closes (Back, its key, a mission), a part only
        // previewed comes back off and the showcase camera lets go.
        let (garage, showcase, busy, refresh) = (closed_garage.clone(), closed_showcase.clone(), closed_busy.clone(), closed_refresh.clone());
        let (dressing, outfit) = (closed_dressing.clone(), closed_outfit.clone());
        let weapons = closed_weapons.clone();
        let prefetch = closed_prefetch.clone();
        // Playing as another model: it carries the story character's money, weapons and attachments.
        g.set_story_identity(g.store().get_bool(model_changer::STORY_IDENTITY_KEY).unwrap_or(true));
        let carry = start_carry.clone();
        g.every(250, move |g| {
            carry.borrow_mut().tick(g);
            Ok(Flow::Continue)
        });
        g.every(150, move |g| {
            if !zrox::menu::is_open() {
                release_prefetch(g, &prefetch);
                let lent = weapons.borrow_mut().take();
                if let Some(state) = lent {
                    end_weapon_try(g, state);
                }
                if outfit.get().pending {
                    // Let a try-on still streaming in go, so what was kept goes back on sooner.
                    looks::supersede(&outfit);
                } else {
                    let try_on = dressing.borrow_mut().try_on.take();
                    if let Some(t) = try_on {
                        if let Ok(me) = g.player() {
                            let back = me.handle().is_ok_and(|h| h == t.target)
                                && me.worn_items(g).is_ok_and(|worn| !dressing::same_look(&worn, &t.committed));
                            if back {
                                looks::quietly(&outfit);
                                if let Err(error) = looks::restore(g, t.committed, outfit.clone()) {
                                    zrox::log!("try-on: {error}");
                                }
                            }
                        }
                    }
                }
                garage::revert_next(g, &garage, true, busy.clone(), refresh.clone());
                if showcase.borrow().is_active() {
                    showcase.borrow_mut().release(g);
                }
            }
            Ok(Flow::Continue)
        });
        // The saved "Run inside the game's scripts" choice, from the start.
        g.set_run_in_scripts(g.store().get_bool("in_scripts").unwrap_or(true));
        NO_COSMETIC.store(g.store().get_bool("veh_no_cosmetic").unwrap_or(false), core::sync::atomic::Ordering::Relaxed);
        DELETE_PREVIOUS.store(g.store().get_bool("spawn_delete_previous").unwrap_or(true), core::sync::atomic::Ordering::Relaxed);
        load_vehicle_switches(g);
        watch_cosmetic_damage(g, cosmetic_damage.clone());
        watch_vehicle_switches(g);
        DRIFT_MODE.store(g.store().get_bool("veh_drift").unwrap_or(false), core::sync::atomic::Ordering::Relaxed);
        load_drift_settings(g);
        // The Vignette setting is gone from Graphics: forget a saved "off" so it can't stick.
        let _ = g.store().remove("gfx_vignette");
        apply_default_filters(g);
        extras::load(g);
        saved_jiggle.load(g);
        progression::load(g);
        watch_drift_camera(g);
        // The saved player switches (Invincible, Infinite Ammo, Never Wanted...) go on the player
        // as soon as there is one, and again whenever the game gives the player a new character
        // (a story load, a death, a character switch): those come with their own settings.
        let applied_to = Cell::new(0usize);
        g.every(2000, move |g| {
            if let Ok(me) = g.player() {
                let ped = me.entity().address();
                if ped != 0 && ped != applied_to.get() {
                    applied_to.set(ped);
                    restore_player_preferences(g, false);
                }
            }
            if NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed) {
                if let Ok(me) = g.player() {
                    if me.wanted_level().unwrap_or(0) > 0 || !me.ignored_by_police().unwrap_or(true) {
                        let _ = me.never_wanted(true);
                    }
                }
            }
            Ok(Flow::Continue)
        });
        g.every(1000, |g| {
            if let Err(error) = g.maintain_player_model() {
                zrox::log!("model changer maintenance: {error}");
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
    m.unbound_action("spawn_companion", move |g| {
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
        trainer_notice(g, "Companion spawned")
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
        trainer_notice(g, "Prop placed")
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
    m.action("teleport_waypoint", zrox::Chord::new(Key::F6).ctrl(), |g| {
        locations::record(g, || g.player()?.teleport_to_waypoint())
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
    m.action("ammunation_snapshot", zrox::Chord::new(Key::F8).ctrl(), shop_capture::capture);
    m.action("clean_recording", zrox::Chord::new(Key::F8).shift(), |_| {
        if !zrox::menu::is_open() {
            CLEAN_RECORDING.fetch_xor(true, core::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    });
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
    trainer_notice(g, &text)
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
        Ok(v) => trainer_notice(g, &line(&v)?),
        Err(Error::NotFound) => trainer_notice(g, "No vehicle nearby"),
        Err(e) => Err(e),
    }
}

/// Spawns `model` ahead of the player and seats them in it. A model that isn't in memory yet makes
/// `spawn_vehicle` request it and return `ModelStreaming`, which makes VITrainer run the action (or
/// timer step) again until the model is in.
fn spawn(g: &Game<'_>, model: Model) -> Result<()> {
    spawn_car(g, model, None)
}

/// A saved vehicle's installed items, body paint, tint and tyre protection.
#[derive(Clone, Debug, Default)]
struct CarLook {
    items: Vec<u32>,
    tint: Option<(u8, u8, u8)>,
    body_paint: Option<[[f32; 3]; 2]>,
    bulletproof: bool,
    /// The configuration the game created it with (`id`, second choice): its livery, body kit,
    /// wheels and paint.
    config: Option<(u32, u32)>,
    plate: Option<String>,
}

impl CarLook {
    fn of(v: &zrox::Vehicle<'_>) -> Self {
        CarLook {
            items: v.shop_items().unwrap_or_default().into_iter().filter(|i| i.installed).map(|i| i.hash).collect(),
            tint: v.tint().ok(),
            body_paint: v.body_paint().ok(),
            bulletproof: !v.tyres_can_burst().unwrap_or(true),
            config: v.creation_config().ok().flatten(),
            plate: v.license_plate().ok().flatten().filter(|plate| valid_plate(plate)),
        }
    }

    /// New fields are appended so old vehicle saves are still readable.
    fn encode(&self) -> String {
        let items = self.items.iter().map(|h| alloc::format!("{h:08x}")).collect::<Vec<_>>().join(",");
        let tint = self.tint.map_or(String::from("-"), |(r, g_, b)| alloc::format!("{r},{g_},{b}"));
        let config = self.config.map_or(String::from("-"), |(c, s)| alloc::format!("{c:08x}:{s:08x}"));
        let paint = self.body_paint.map_or(String::from("-"), |[[r, g_, b], [r2, g2, b2]]| {
            alloc::format!("{r},{g_},{b},{r2},{g2},{b2}")
        });
        let plate = self.plate.as_deref().unwrap_or("-");
        alloc::format!("{items}|{tint}|{}|{config}|{paint}|{plate}", self.bulletproof as u8)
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
        let body_paint = parts.next().and_then(|paint| {
            let mut channels = paint.split(',');
            let mut colors = [[0.0; 3]; 2];
            for channel in colors.iter_mut().flatten() {
                *channel = channels.next()?.parse().ok()?;
            }
            colors.iter().flatten().all(|channel| (0.0..=1.0).contains(channel)).then_some(colors)
        });
        let plate = parts.next().filter(|text| valid_plate(text)).map(String::from);
        CarLook { items, tint, body_paint, bulletproof, config, plate }
    }

    /// Requests saved parts and cleans up replaced factory parts after their replacements land.
    fn apply(&self, g: &Game<'_>, handle: zrox::ScriptHandle, v: &zrox::Vehicle<'_>) {
        if let Ok(allowed) = v.shop_items() {
            let replacements: Vec<_> = allowed.iter()
                .filter(|item| self.items.contains(&item.hash))
                .map(|item| (item.slot, item.hash))
                .collect();
            for &(slot, hash) in &replacements {
                if !v.has_shop_item(slot, hash).unwrap_or(true) {
                    let _ = v.add_custom_item(hash);
                }
            }
            if !replacements.is_empty() {
                let expected = replacements.clone();
                g.when(2000, move |g| g.vehicle_from_handle(handle).is_some_and(|v| {
                    expected.iter().all(|&(slot, hash)| v.has_shop_item(slot, hash).unwrap_or(false))
                }), move |g, _| {
                    if let Some(v) = g.vehicle_from_handle(handle) {
                        for item in v.custom_items()?.into_iter().filter(|item| item.installed) {
                            if !replacements.contains(&(item.slot, item.hash)) && replacements.iter().any(|&(slot, hash)| {
                                slot == item.slot && v.has_shop_item(slot, hash).unwrap_or(false)
                            }) {
                                let _ = v.remove_custom_item(item.hash);
                            }
                        }
                    }
                    Ok(())
                });
            }
        }
        if let Some((r, g_, b)) = self.tint {
            let _ = v.set_tint(r, g_, b);
        }
        if let Some(colors) = self.body_paint {
            let _ = v.set_body_paint(colors);
        }
        if self.bulletproof {
            let _ = v.set_tyres_can_burst(false);
        }
        zrox::log!("spawn: applied a saved look ({} items)", self.items.len());
    }
}

fn valid_plate(text: &str) -> bool {
    let text = text.trim();
    (1..=8).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b' ')
}

/// Whether to use the saved configuration instead of the model's factory-selected configuration.
fn exact_look_on(g: &Game<'_>) -> bool {
    g.store().get_bool("car_exact").unwrap_or(true)
}

/// Spawns a fully initialized vehicle. The factory resolves the default setup when the saved look
/// supplies none. Waiting for its callback avoids mistaking a nearby traffic vehicle for the spawn.
fn spawn_car(g: &Game<'_>, model: Model, look: Option<CarLook>) -> Result<()> {
    let config = look.as_ref().and_then(|look| look.config).filter(|_| exact_look_on(g));
    spawn_car_with_config(g, model, look, config)
}

/// Spawns factory preset `variant` of `model` (a police, mission or unique version).
///
/// The game keeps a model's preset list in memory only while the model itself is loaded, so the
/// preset can't be looked up from the menu before the model is in: the old check ran first,
/// found nothing for any model not already on the street and refused, leaving only the factory
/// version. The model is loaded first now and the preset looked up after (the exact preset, then
/// its base). A preset the list doesn't name is still asked for by its own name, which is the id
/// world vehicles of that preset carry.
fn spawn_variant(g: &Game<'_>, model: Model, variant: vehicle_assets::Variant) -> Result<()> {
    fn go(g: &Game<'_>, model: Model, variant: vehicle_assets::Variant) -> Result<()> {
        let config = variant.config(model).unwrap_or_else(|| {
            zrox::log!("spawn: {} isn't in {model}'s preset list; asking for it by name", variant.asset);
            zrox::hash::joaat(variant.asset)
        });
        zrox::log!("spawn: {model} preset {} ({config:08x})", variant.asset);
        let result = spawn_car_with_config(g, model, None, Some((config, 0)));
        // Hold the model until the factory has built the vehicle.
        g.after(15_000, move |g| {
            g.release_model(model);
            Ok(())
        });
        result
    }
    if g.request_model(model)? {
        return go(g, model, variant);
    }
    g.when(10_000, move |g| g.is_model_loaded(model).unwrap_or(false), move |g, loaded| {
        if loaded {
            go(g, model, variant)
        } else {
            g.release_model(model);
            say(g, "The vehicle didn't load in time: try again");
            Ok(())
        }
    });
    Ok(())
}

fn spawn_car_with_config(g: &Game<'_>, model: Model, look: Option<CarLook>, config: Option<(u32, u32)>) -> Result<()> {
    let request = spawner::Request::begin()?;
    g.spawn_factory_vehicle_with_placement(model, config, move |g| spawner::placement(g, model), move |g, vehicle| {
        let Some(handle) = vehicle else {
            say(g, "The game could not finish this vehicle's factory setup");
            return Ok(());
        };
        spawner::track(handle);
        if spawner::stays_yours(g) {
            spawner::make_yours(g, handle);
        }
        finish_vehicle_spawn(g, handle, look, request)
    })
}

/// Waits for physics before seating the player or retiring earlier trainer spawns.
fn finish_vehicle_spawn(g: &Game<'_>, h: zrox::ScriptHandle, look: Option<CarLook>, request: spawner::Request) -> Result<()> {
    g.when(
        VEHICLE_READY_WAIT_MS,
        move |g| g.vehicle_from_handle(h).is_some_and(|v| g.vehicle_ready(&v)),
        move |g, ready| {
            let Some(car) = g.vehicle_from_handle(h) else { return Ok(()) };
            if let Some(look) = &look {
                look.apply(g, h, &car);
                if let Some(plate) = look.plate.as_deref().filter(|_| ready) {
                    if let Err(error) = car.set_license_plate(plate) {
                        zrox::log!("saved license plate: {error}");
                    }
                }
            }
            // Spawned vehicles never have a tracker.
            keep_tracker_off(g, h);
            if !spawner::enter_on_spawn(g) {
                spawner::trim(g, Some(h), false)?;
                return Ok(());
            } else if !ready {
                zrox::log!("spawn: the vehicle never got ready; not seating the player");
                say(g, "The vehicle is there, but not ready to get in yet: walk up to it");
            } else if !can_sit_in(&car) {
                zrox::log!("spawn: not seating the player: no driver's seat, or a remote-controlled vehicle");
                say(g, "Spawned. Not putting you in: it isn't driven from inside (a trailer, a drone or the like)");
            } else if let Err(e) = g.player()?.enter(&car) {
                zrox::log!("spawn: couldn't seat the player ({e})");
                say(g, "Couldn't put you in the vehicle: walk up to it");
            } else {
                g.when(
                    1500,
                    move |g| g.player().is_ok_and(|p| p.vehicle().ok().flatten()
                        .is_some_and(|v| v.handle().ok() == Some(h))),
                    move |g, _| {
                        let _request = request;
                        spawner::trim(g, Some(h), false)?;
                        Ok(())
                    },
                );
                return Ok(());
            }
            spawner::trim(g, Some(h), false)?;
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
    g.store().set("pref.player.never_wanted", on)?;
    zrox::log!("never wanted: {}", if on { "on" } else { "off" });
    Ok(())
}

const PLAYER_PREFERENCES: [(usize, &str, &str); 8] = [
    (PLAYER_KEEP_CLEAN, "pref.player.keep_clean", "Keep Clean"),
    (PLAYER_INVINCIBLE, "pref.player.invincible", "Invincible"),
    (PLAYER_AMMO, "pref.player.ammo", "Infinite Ammo"),
    (PLAYER_STAMINA, "pref.player.stamina", "Infinite Stamina"),
    (PLAYER_DEAD_EYE, "pref.player.focus", "Infinite Dead Eye"),
    (PLAYER_RUN, "pref.player.fast_run", "Fast Run"),
    (PLAYER_FALL, "pref.player.no_fall_damage", "No Fall Damage"),
    (PLAYER_RAGDOLL, "pref.player.no_ragdoll", "No Ragdoll"),
];

fn apply_player_preference(g: &Game<'_>, row: usize, on: bool) -> Result<()> {
    let me = g.player()?;
    match row {
        PLAYER_KEEP_CLEAN => {
            if on { me.clean()?; }
            extras::set_keep_clean(on);
        }
        PLAYER_INVINCIBLE => me.set_invincible(on)?,
        PLAYER_AMMO => me.set_infinite_ammo(on)?,
        PLAYER_STAMINA => me.set_infinite_stamina(on)?,
        PLAYER_DEAD_EYE => g.set_infinite_focus(on)?,
        PLAYER_RUN => me.set_run_speed(if on { FAST_RUN } else { 1.0 })?,
        PLAYER_FALL => me.set_proof(DamageType::FALL, on)?,
        PLAYER_RAGDOLL => me.set_can_ragdoll(!on)?,
        _ => return Err(Error::InvalidArgument("unknown player preference")),
    }
    Ok(())
}

fn restore_player_preferences(g: &Game<'_>, reset_missing: bool) {
    let store = g.store();
    for (row, key, label) in PLAYER_PREFERENCES {
        if let Some(on) = store.get_bool(key).or(reset_missing.then_some(false)) {
            if let Err(error) = apply_player_preference(g, row, on) {
                zrox::log!("profile: {label}: {error}");
            }
        }
    }
    if let Some(on) = store.get_bool("pref.player.never_wanted").or(reset_missing.then_some(false)) {
        let _ = set_never_wanted(g, on);
    }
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
const SPAWN_VARIANTS: u32 = 379;
const PLAYER: u32 = 2;
const VEHICLE: u32 = 3;
const WEAPONS: u32 = 4;
const WORLD: u32 = 5;
const WEATHER: u32 = 6;
/// Spawn vehicle: the categories, then one category's vehicles ([`SPAWN`]).
const SPAWN_CATS: u32 = 33;
/// Weapons: one category's weapons (the Weapons page lists the categories).
const WEAPON_LIST: u32 = 35;
const APPEARANCE: u32 = 36;
const APPEARANCE_PART: u32 = 37;
const CLEAR_AREA_OPTIONS: u32 = 349;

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
const MAIN_QUICK: usize = 10;
const MAIN_MORE: usize = 11;
const MAIN_UNLOAD: usize = 12;
/// Graphics: the game's own picture effects.
const GRAPHICS: u32 = 31;
/// Graphics > Default Filters, its row on the Graphics page (after Screen filters and Detail
/// distance), and the saved choices (`true`: switched off).
const DEFAULT_FILTERS: u32 = 387;
const GRAPHICS_DEFAULT_FILTERS: usize = 2;
const GLARE_TOP_OFF_KEY: &str = "gfx_glare_top_off";
const FAST_VIGNETTE_OFF_KEY: &str = "gfx_fast_vignette_off";
const NITROUS_TINT_KEY: &str = "pref.gfx_nitrous_tint";
/// How often a switched-off fast-driving vignette is marked again (the game may load it anew).
const FAST_VIGNETTE_RECHECK_MS: u64 = 5_000;
const SETTINGS: u32 = 20;
const SETTINGS_PICK: u32 = 21;
/// Menu settings > Theme.
const THEME_PICK: u32 = 32;
const MENU_POSITION: u32 = 47;
const MENU_POSITION_CUSTOM: u32 = 48;
const POSITION_KEY: &str = "style.position";
const HEADER_BLUR_KEY: &str = "style.header_blur";
const HEADER_BLUR_ROW: usize = STYLE_FIELDS.len();
const SETTINGS_RESET_ROW: usize = HEADER_BLUR_ROW + 1;
const POSITION_ROW: usize = SETTINGS_RESET_ROW + 3;

fn header_blur(g: &Game<'_>) -> u8 {
    g.store().get_i64(HEADER_BLUR_KEY).unwrap_or(0).clamp(0, 100) as u8
}

fn header_blur_row(blur: u8) -> Row {
    Row::action("Header Background Blur")
        .detail(alloc::format!("{blur}%"))
        .with_slider(blur)
        .description("Use D-pad Left or Right to soften the header artwork. The logo and page title stay sharp.")
}

const MENU_CORNERS: [(&str, &str, (u8, u8)); 4] = [
    ("Top Left", "top_left", (0, 0)),
    ("Top Right", "top_right", (100, 0)),
    ("Bottom Left", "bottom_left", (0, 100)),
    ("Bottom Right", "bottom_right", (100, 100)),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuPosition {
    Corner(usize),
    Custom(u8, u8),
}

impl MenuPosition {
    fn load(g: &Game<'_>) -> Self {
        let raw = g.store().get(POSITION_KEY).unwrap_or_default();
        if let Some(i) = MENU_CORNERS.iter().position(|(_, key, _)| *key == raw) {
            return Self::Corner(i);
        }
        if let Some((x, y)) = raw.split_once(',') {
            if let (Ok(x), Ok(y)) = (x.parse::<u8>(), y.parse::<u8>()) {
                return Self::Custom(x.min(100), y.min(100));
            }
        }
        Self::Corner(0)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Corner(i) => MENU_CORNERS[i].0,
            Self::Custom(..) => "Custom",
        }
    }

    fn coordinates(self) -> (u8, u8) {
        match self {
            Self::Corner(i) => MENU_CORNERS[i].2,
            Self::Custom(x, y) => (x, y),
        }
    }

    fn save(self, g: &Game<'_>) -> Result<()> {
        match self {
            Self::Corner(i) => g.store().set(POSITION_KEY, MENU_CORNERS[i].1),
            Self::Custom(x, y) => g.store().set(POSITION_KEY, alloc::format!("{x},{y}")),
        }
    }

    fn page(self) -> Page {
        let mut rows: Vec<Row> = MENU_CORNERS.iter().enumerate().map(|(i, &(label, _, _))| {
            Row::action(label)
                .detail(if self == Self::Corner(i) { "Selected" } else { "" })
                .description(if i == 0 { "The default menu position." } else { "" })
        }).collect();
        rows.push(Row::submenu("Custom").detail(if matches!(self, Self::Custom(..)) { "Selected" } else { "" }));
        Page::new(MENU_POSITION, "Position", rows)
    }
}

fn custom_position_row((x, y): (u8, u8)) -> Row {
    Row::action("Save Position")
        .detail(alloc::format!("{x}% / {y}%"))
        .with_horizontal_adjustment(true)
        .description("Use the arrow keys or D-pad to move the menu. Enter or A saves. Back cancels.")
}

/// Puts a rebuilt page in place of the same page, keeping where the player is on it.
pub(crate) fn refill(p: &mut Page, fresh: Page) {
    if p.id == fresh.id {
        p.title = fresh.title;
        p.set_rows(fresh.rows);
    } else {
        *p = fresh;
    }
}

fn save_menu_position(g: &Game<'_>, menu: &mut Menu, position: MenuPosition) -> Result<()> {
    position.save(g)?;
    g.set_menu_style(&style_spec_at(g, position.coordinates()));
    if let Some(page) = menu.open_page_mut(MENU_POSITION) {
        page.set_rows(position.page().rows);
    }
    if let Some(page) = menu.open_page_mut(SETTINGS) {
        page.rows[POSITION_ROW].detail = position.label().into();
    }
    Ok(())
}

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

const STYLE_FIELDS: [StyleField; 9] = [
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
        key: "header_background",
        label: "Header Background",
        options: &[
            ("Midnight Coast", "0"), ("Neon Rain", "1"), ("Solar Dusk", "2"),
            ("Emerald Grid", "3"), ("Carbon Graphite", "4"), ("Cobalt Current", "5"),
            ("Rose Arcade", "6"), ("Glacier Fog", "7"), ("Desert Heat", "8"), ("Royal Violet", "9"),
        ],
        default: "0",
    },
    StyleField {
        key: "header_logo",
        label: "Header Logo",
        options: &[
            ("Original Gradient", "original"), ("Theme Accent", "theme"), ("Violet", "C282FF"),
            ("Sky Blue", "5ABFFF"), ("Cyan", "3FE6F0"), ("Emerald", "3EDC94"),
            ("Gold", "FFC65E"), ("Coral", "FF7969"), ("Rose", "FF65B9"), ("Ice White", "F2F2F2"),
        ],
        default: "original",
    },
];

/// One of the 16 menu themes: the title box, background,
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
    Theme { name: "Classic Cyan", titlebox: "00FFFF", panel: "0A0A0A", panel_alpha: "0.78", title_text: "FFFFFF", text: "FFFFFF", text_highlight: "000000", count_text: "FFFFFF", highlight: "FFFFFF", highlight_alpha: "0.83", thin_line: true },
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

fn current_theme(g: &Game<'_>) -> &'static str {
    let saved = g.store().get("style.theme").unwrap_or_default();
    THEMES.iter().find(|theme| theme.name == saved)
        .map(|theme| theme.name)
        .unwrap_or_else(|| if saved.ends_with(" Classic Cyan") { "Classic Cyan" } else { "" })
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
    style_spec_at(g, MenuPosition::load(g).coordinates())
}

fn style_spec_at(g: &Game<'_>, (x, y): (u8, u8)) -> String {
    let v = |i: usize| style_value(g, &STYLE_FIELDS[i]);
    let accent = v(0);
    let text = v(1);
    let highlight = match v(2) {
        h if h == SAME_AS_MENU => accent.clone(),
        h => h,
    };
    let mut spec = alloc::format!(
        "name=VITrainer\nlayout=trainer\naccent={accent}\naccent_dark={}\ntext={text}\ntext_dim={}\nhighlight={highlight}\ntext_highlight=0C0C0C",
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
    spec.push_str(&alloc::format!("\nheader_blur={}\nposition_x={x}\nposition_y={y}", header_blur(g)));
    spec
}
/// Whether noclip is on (for the unload hook, which can't reach the menu's state).
static NOCLIP_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
// The World page's rows after the extras module inserts Time & Physics and Chaos.
const WORLD_WEATHER: usize = 0;
const WORLD_CLEAR: usize = 2;
const WORLD_NO_NPCS: usize = 3;
const WORLD_CITY: usize = 5;
const WORLD_NPC_CLOTHING: usize = 6;
const MISSIONS: u32 = 40;
const PROGRESSION: u32 = 380;
const MAIN_PROGRESSION: usize = 9;
const CUSTOM_GROUP: u32 = 46;
const MISSION_SKIP_CUTSCENE: usize = 0;
const MISSION_SKIP_MISSION: usize = 1;
const MISSION_SKIP_CHECKPOINT: usize = 2;
/// The radius "Clear area" clears, in metres.
/// "No NPCs" clears this far: everything the game has loaded around the player.
const NO_NPCS_RADIUS: f32 = 500.0;
/// Rounds given with a weapon from the menu.
const MENU_AMMO: u32 = 250;
const MAIN_PLAYER: usize = 0;
const MAIN_VEHICLE: usize = 1;
// Vehicle page rows, most used first (rows 5, 7-9 and 15-17 are the extras module's: Keep Vehicle
// Clean; tools, lights & dirt, doors; autopilot, stunts, delete).
/// Vehicle > Spawn vehicle (the spawner's categories).
// Vehicle page rows: the three actions first, then every switch, then the pages, then the other
// actions (the extras module puts its rows in at 5, 9-13 and 18).
const VEHICLE_SPAWN: usize = 1;
const VEHICLE_REPAIR: usize = 0;
const VEHICLE_FLIP: usize = 2;
const VEHICLE_INVINCIBLE: usize = 3;
const VEHICLE_NO_COSMETIC: usize = 4;
const VEHICLE_POWER: usize = 6;
const VEHICLE_INFINITE_BOOST: usize = 7;
const VEHICLE_CUSTOM: usize = 8;
const VEHICLE_UTILITIES: usize = 14;
const VEHICLE_BOOST: usize = 15;
const VEHICLE_TRACKER: usize = 16;
const VEHICLE_CLONE_KEY: usize = 17;
/// Camera: Drift mode and its settings.
const CAMERA: u32 = 28;
const CAMERA_DRIFT: usize = 0;
const CAMERA_DRIFT_SETTINGS: usize = 1;
const CAMERA_EFFECTS: usize = 5;
const CAMERA_SHOWCASE: usize = 6;
/// The customization camera's settings: on or off and how it moves, for characters and vehicles.
const CUSTOMIZE_CAMERA: u32 = 473;

/// A row of the customization camera settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CamRow {
    /// The character (0) or vehicle (1) camera on or off.
    On(usize),
    Slider(usize, CamSlider),
    /// The character (0) or vehicle (1) camera circling what it frames.
    Orbit(usize),
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CamSlider {
    Sway,
    Speed,
    Distance,
    Height,
}

/// The rows of a camera settings page showing the character and/or the vehicle camera: Vehicle
/// Customization shows the vehicle's, Clothes & Customization the character's, the Camera menu both.
fn camera_rows(kinds: [bool; 2]) -> Vec<CamRow> {
    let mut rows = Vec::new();
    for which in 0..2 {
        if !kinds[which] {
            continue;
        }
        rows.push(CamRow::On(which));
        for slider in [CamSlider::Sway, CamSlider::Speed, CamSlider::Distance, CamSlider::Height] {
            rows.push(CamRow::Slider(which, slider));
        }
        rows.push(CamRow::Orbit(which));
    }
    rows.push(CamRow::Reset);
    rows
}
const DRIFT_SETTINGS: u32 = 29;
const DRIFT_PICK: u32 = 30;
/// Customization: the part slots of the vehicle you're in, and one slot's parts.
const CUSTOM: u32 = 26;
const CUSTOM_SLOT: u32 = 27;

struct CustomOption {
    name: String,
    parts: Vec<(u32, String)>,
    /// The style the row shows and fits (D-pad Left / Right changes it).
    chosen: usize,
}

/// The weapon list's live showcase: the highlighted weapon goes into your hands for a look, and
/// weapons you didn't have before go away again unless you take them.
#[derive(Clone, Default)]
struct WeaponTry {
    /// What was in your hands when the list opened.
    original: Option<zrox::Weapon>,
    /// Weapons given only for a look.
    lent: Vec<zrox::Weapon>,
    shown: Option<usize>,
    wanted: usize,
    since: u64,
    moved: bool,
    /// A weapon to put in your hands once the inventory has it.
    select: Option<zrox::Weapon>,
}

/// Takes back the weapons given only for a look and puts back what you held.
/// The most clothing pieces streamed in ahead at once.
const PREFETCH_MAX: usize = 6;

/// Lets go of the clothing streamed in ahead.
fn release_prefetch(g: &Game<'_>, prefetch: &Rc<RefCell<Vec<(zrox::appearance::Item, zrox::appearance::Outfit)>>>) {
    for (_, outfit) in prefetch.borrow_mut().drain(..) {
        outfit.release(g);
    }
}

fn end_weapon_try(g: &Game<'_>, state: WeaponTry) {
    let Ok(me) = g.player() else { return };
    for weapon in state.lent {
        let _ = me.remove_weapon(weapon);
    }
    match state.original {
        Some(weapon) if me.has_weapon(weapon).unwrap_or(false) => {
            let _ = me.select_weapon(weapon);
        }
        _ => {
            let _ = me.holster_weapon();
        }
    }
}
// Customization page rows; the plate rows (if the vehicle has a plate) and the part groups follow.
/// The body paint slots, whose colour the car's paint shader holds (primary, secondary).
const PRIMARY_PAINT: u32 = 0xfdb5_08cb;
const SECONDARY_PAINT: u32 = 0x9685_3611;
const CUSTOM_UNDO: usize = 0;
const CUSTOM_REDO: usize = 1;
const CUSTOM_RESTORE: usize = 2;
const CUSTOM_CAMERA: usize = 3;
const CUSTOM_TINT: usize = 4;
const CUSTOM_NEON: usize = 5;
const CUSTOM_PLATE: usize = 6;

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
    for (i, (kind, _, _)) in vmod_names::KINDS.iter().enumerate() {
        map.entry(zrox::hash::joaat(kind)).or_insert(i as u16);
    }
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
/// A name for a vehicle part the game's text doesn't name: its slot's, numbered (`n`), with the
/// style words the part's item tags hold, if any ("Spoiler 3", "Wheels 12 (Chrome)").
fn numbered_part_name(g: &Game<'_>, slot: &str, hash: u32, n: usize) -> String {
    let mut words: Vec<&str> = Vec::new();
    for key in wd_tables::NAME_TAGS {
        if let Some(word) = wd_tables::word(g.item_tag(hash, key)) {
            if !words.contains(&word) && !slot.to_ascii_lowercase().contains(&word.to_ascii_lowercase()) {
                words.push(word);
            }
        }
    }
    if words.is_empty() {
        alloc::format!("{slot} {n}")
    } else {
        alloc::format!("{slot} {n} ({})", words.join(" "))
    }
}

fn part_name(g: &Game<'_>, hash: u32) -> Option<String> {
    let key = alloc::format!("vmodname.{hash:08x}");
    match g.item_display_name(hash).filter(|text| !text.trim().is_empty()) {
        Some(name) if !name.trim().is_empty() => {
            if g.store().get(&key).as_deref() != Some(name.as_str()) {
                let _ = g.store().set(&key, &name);
            }
            Some(name)
        }
        _ => g.store().get(&key).or_else(|| customization_labels::name(g, hash)),
    }
}
const CARS: u32 = 22;
const CAR_PICK: u32 = 23;
const SAVED_CHARS: u32 = 24;
const SAVED_CHAR_PICK: u32 = 25;
/// The power change "More power" applies, in percent.
const POWER_PERCENT: f32 = 50.0;
/// The speed "Boost" sends the vehicle forward at, in m/s (about 180 km/h).
const BOOST_SPEED: f32 = 50.0;
// Player page indices after the extras rows are inserted.
const PLAYER_CHARACTER: usize = 0;
const PLAYER_HEAL: usize = 1;
const PLAYER_CLEAN: usize = 2;
const PLAYER_KEEP_CLEAN: usize = 3;
const PLAYER_UNSTUCK: usize = 4;
const PLAYER_INVINCIBLE: usize = 5;
const PLAYER_AMMO: usize = 6;
const PLAYER_STAMINA: usize = 7;
const PLAYER_DEAD_EYE: usize = 8;
const PLAYER_RUN: usize = 9;
const PLAYER_NOCLIP: usize = 10;
const PLAYER_FALL: usize = 11;
const PLAYER_RAGDOLL: usize = 12;
const PLAYER_WANTED: usize = 13;
const PLAYER_MONEY: usize = 14;
const PLAYER_RELATIONSHIP: usize = 18;
const PLAYER_CRIMINAL: usize = 19;
/// Noclip speeds, m/s: normal and while sprint is held.
const NOCLIP_SPEED: f32 = 10.0;
const NOCLIP_FAST: f32 = 40.0;
const CHARACTER: u32 = 7;
const RELATIONSHIP: u32 = 8;
const CRIMINAL: u32 = 9;
const CLOTHES: u32 = 10;
const MONEY: u32 = 12;
const WARDROBE: u32 = 13;
const WARDROBE_ITEM: u32 = 14;
const WARDROBE_LIST: u32 = 15;
const PEOPLE: u32 = 16;
const PEOPLE_SEEN: u32 = 17;
const PEOPLE_ALL: u32 = 18;
const NPC_INSPECTOR: u32 = 373;
const NPC_INSPECTOR_ACTIONS: u32 = 374;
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
        Ok(0) => String::from("No Stars"),
        Err(_) => String::from("Unavailable"),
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
/// The saved setting that suppresses collision deformation on the current vehicle.
static NO_COSMETIC: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Vehicle switches kept for every vehicle you drive (saved): Invincible vehicle, More power and
/// Infinite Boost.
static VEH_INVINCIBLE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static VEH_POWER: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static VEH_INFINITE_BOOST: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn load_vehicle_switches(g: &Game<'_>) {
    use core::sync::atomic::Ordering::Relaxed;
    VEH_INVINCIBLE.store(g.store().get_bool("veh_invincible").unwrap_or(false), Relaxed);
    VEH_POWER.store(g.store().get_bool("veh_more_power").unwrap_or(false), Relaxed);
    VEH_INFINITE_BOOST.store(g.store().get_bool("veh_infinite_boost").unwrap_or(false), Relaxed);
}

/// Keeps the saved vehicle switches on the vehicle you're in, whichever it is: a new one (spawned,
/// taken or switched to) gets them at once, and the one you're in gets them again every second, so
/// the game putting its own state back (a spawn's set-up, a mod shop, a mission) doesn't undo them.
/// A spawned vehicle you're standing next to gets Invincible vehicle too.
fn watch_vehicle_switches(g: &Game<'_>) {
    use core::sync::atomic::Ordering::Relaxed;
    let applied: Cell<Option<zrox::ScriptHandle>> = Cell::new(None);
    let next_full = Cell::new(0u64);
    let boost_at = Cell::new(0u64);
    g.every(200, move |g| {
        let Ok(me) = g.player() else { return Ok(Flow::Continue) };
        let Ok(vehicle) = me.vehicle() else { return Ok(Flow::Continue) };
        let Some(v) = vehicle else {
            applied.set(None);
            if VEH_INVINCIBLE.load(Relaxed) && g.now_ms() >= next_full.get() {
                next_full.set(g.now_ms() + 1000);
                if let Some(spawned) = spawner::latest(g) {
                    if !spawned.is_invincible().unwrap_or(true) {
                        let _ = spawned.set_invincible(true);
                    }
                }
            }
            return Ok(Flow::Continue);
        };
        let handle = v.entity().handle().ok();
        let fresh = handle != applied.get();
        let full = fresh || g.now_ms() >= next_full.get();
        if full {
            next_full.set(g.now_ms() + 1000);
            applied.set(handle);
        }
        if VEH_INVINCIBLE.load(Relaxed) && (full || !v.is_invincible().unwrap_or(true)) {
            let _ = v.set_invincible(true);
        }
        if VEH_POWER.load(Relaxed) && (full || v.power_percent().unwrap_or(POWER_PERCENT) < POWER_PERCENT - 0.5) {
            let _ = v.set_power_percent(POWER_PERCENT);
        }
        if VEH_INFINITE_BOOST.load(Relaxed) && g.now_ms() >= boost_at.get() {
            boost_at.set(g.now_ms() + 90);
            if v.has_nitrous().unwrap_or(false)
                && v.driver().ok().flatten().is_some_and(|driver| driver.entity().address() == me.entity().address())
            {
                let _ = v.refill_nitrous();
            }
        }
        Ok(Flow::Continue)
    });
}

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
    // Whether the runtime's chase rig works the camera out every frame (else it is eased between
    // these updates), and the rig's frame count when the rate log started.
    let mut rigged = false;
    let mut rig_frames_from: u64 = 0;
    let mut rig_warned = false;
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
            let slide_angle = if rigged {
                zrox::Camera::chase_rig_slide()
            } else if mode == 2 {
                angle_between(nose, dir).abs()
            } else {
                path_angle
            };
            let slide = (slide_angle / max_angle.max(0.01)).min(1.0);
            let fov_for = |base: f32| {
                (base + (speed * drift(DRIFT_FOV_SPEED)).min(DRIFT_MAX_FOV_SPEED) + slide * drift(DRIFT_FOV_SLIDE)).clamp(20.0, 120.0)
            };
            // The same camera, worked out every frame by the runtime from the vehicle itself (the
            // swing, the aim and the pull-back above only set it up): easing offsets between these
            // updates (about 24 a second, against 50 or more frames) moved it in straight pieces,
            // stopping for a frame whenever an update came late, which stuttered in the swinging
            // and free modes, where the offsets change all the time.
            let rig = zrox::ChaseRig {
                mode: mode.clamp(0, 2) as u32,
                swing_amount: drift(DRIFT_SWING_AMOUNT),
                max_angle,
                feel: drift(DRIFT_FEEL),
                swing_speed: drift(DRIFT_SWING_SPEED).to_radians(),
                distance: drift(DRIFT_DISTANCE),
                height: drift(DRIFT_HEIGHT),
                ahead: drift(DRIFT_AHEAD),
                look_height: drift(DRIFT_LOOK_HEIGHT),
                min_speed: drift(DRIFT_MIN_SPEED),
                level_follow: DRIFT_LEVEL_FOLLOW,
                pull_back: drift(DRIFT_PULL_BACK),
                max_pull_back: DRIFT_MAX_PULL_BACK,
                pull_out: drift(DRIFT_PULL_OUT),
                push_in: drift(DRIFT_PUSH_IN),
                on_gas,
                fov: fov_for(if drift(DRIFT_FOV) > 0.0 { drift(DRIFT_FOV) } else { game_fov }),
                fov_follow: DRIFT_FOV_FOLLOW,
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
                // The rig only drives a camera that rides on this very vehicle.
                let rig = zrox::ChaseRig { fov, ..rig };
                rigged = c.rides_on(&e) && c.drive_chase_rig(rig, !replacing, vel);
                if !rigged && !rig_warned {
                    rig_warned = true;
                    zrox::log!("drift mode: no per-frame camera here; easing it between updates");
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
                if rigged {
                    // The rig carries on with the latest settings; if it stopped because the
                    // camera lost its ride, set the ride up again and hand it back to the rig.
                    if !c.chase_rig_running() && !c.rides_on(&e) {
                        zrox::Camera::stop_gliding();
                        if locked {
                            c.attach_to(&e, local_cam)?;
                            c.point_at(&e, local_look)?;
                        } else {
                            c.attach_at_world_offset(&e, cam_off)?;
                            c.point_at_world_offset(&e, look_off)?;
                        }
                    }
                    rigged = c.rides_on(&e) && c.drive_chase_rig(rig, false, vel);
                }
                // Without the rig: eased frame by frame by the camera hook between these updates.
                if !rigged && c.glide_offsets_smooth(ride, look).is_err() {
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
                // With the rig, the field of view eases every frame there instead.
                if rigged {
                    shown_fov = next_fov;
                } else if (next_fov - shown_fov).abs() > 0.02 {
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
                // While it blends in it isn't "rendering" yet: showing it again then cut the blend.
                if c.is_rendering() || c.is_blending() {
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
                    None => {
                        rate = Some((now, 0));
                        rig_frames_from = zrox::Camera::chase_rig_frames();
                    }
                    Some((from, n)) if *n != u32::MAX => {
                        *n += 1;
                        if now - *from >= 5000 {
                            let secs = (now - *from) as f32 / 1000.0;
                            let frames = zrox::Camera::chase_rig_frames().saturating_sub(rig_frames_from);
                            zrox::log!(
                                "drift mode: re-aims {:.0} times a second; the camera is worked out {:.0} times a second",
                                *n as f32 / secs,
                                frames as f32 / secs,
                            );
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

#[derive(Clone, Copy)]
struct CosmeticProtection {
    vehicle: zrox::ScriptHandle,
    deformation_scale: Option<f32>,
    changed_visible_damage: bool,
    break_override: Option<u8>,
}

fn restore_cosmetic_protection(g: &Game<'_>, previous: &Cell<Option<CosmeticProtection>>) {
    if let Some(previous) = previous.take() {
        if let Some(vehicle) = g.vehicle_from_handle(previous.vehicle) {
            if let Some(flags) = previous.break_override {
                let _ = vehicle.restore_breakage(flags);
            }
            if let Some(scale) = previous.deformation_scale {
                if vehicle.deformation_scale().ok() == Some(0.0) {
                    let _ = vehicle.set_deformation_scale(scale);
                }
            }
            if previous.changed_visible_damage && vehicle.is_invincible() == Ok(false)
                && vehicle.allows_visible_damage() == Ok(false)
            {
                let _ = vehicle.set_visible_damage(true);
            }
        }
    }
}

/// Maintains the game's visible-damage, deformation and breakage overrides on the current vehicle.
fn apply_cosmetic_protection(g: &Game<'_>, previous: &Cell<Option<CosmeticProtection>>) {
    if !NO_COSMETIC.load(core::sync::atomic::Ordering::Relaxed) {
        restore_cosmetic_protection(g, previous);
        return;
    }
    let Ok(player) = g.player() else { return };
    let Ok(vehicle) = player.vehicle() else { return };
    let handle = vehicle.as_ref().and_then(|v| v.entity().handle().ok());
    if previous.get().is_some_and(|protected| Some(protected.vehicle) != handle) {
        restore_cosmetic_protection(g, previous);
    }
    if let (Some(vehicle), Some(handle)) = (vehicle, handle) {
        let mut protection = previous.get().unwrap_or(CosmeticProtection {
            vehicle: handle,
            deformation_scale: None,
            changed_visible_damage: false,
            break_override: None,
        });
        if let Ok(flags) = vehicle.prevent_breakage() {
            protection.break_override.get_or_insert(flags);
        }
        if vehicle.allows_visible_damage() == Ok(true) && vehicle.set_visible_damage(false).is_ok() {
            protection.changed_visible_damage = true;
        }
        if let Ok(scale) = vehicle.deformation_scale() {
            if scale != 0.0 && vehicle.set_deformation_scale(0.0).is_ok() {
                protection.deformation_scale = Some(scale);
            }
        }
        // Scrape decals are managed separately from deformation and breakable parts.
        let _ = vehicle.clear_surface_decals();
        previous.set(Some(protection));
    }
}

fn watch_cosmetic_damage(g: &Game<'_>, previous: Rc<Cell<Option<CosmeticProtection>>>) {
    g.every(100, move |g| {
        apply_cosmetic_protection(g, &previous);
        Ok(Flow::Continue)
    });
}
/// The most person models "People seen" keeps.
const PEOPLE_SEEN_MAX: usize = 1500;
/// The most pieces remembered per person model.
const MODEL_ITEMS_MAX: usize = 400;
/// The most items the wardrobe catalog keeps.
const SEEN_MAX: usize = 4000;
/// The amounts on each bank account's page, in row order (Player > Money > an account).
const BANK_AMOUNTS: [u32; 6] = [1_000, 10_000, 100_000, 1_000_000, 10_000_000, 100_000_000];
/// Cash top-ups (Player > Money > Cash).
const WALLET_AMOUNTS: [u32; 4] = [1_000, 5_000, 10_000, 20_000];
/// The most cash the wallet holds.
const WALLET_LIMIT: u32 = 20_000;
/// Player > Money > Cash.
const WALLET: u32 = 383;
/// Player > Money > Checking Account, Family Savings Account, DacityCoin ($DCTY) Account.
const CHECKING: u32 = 384;
const SAVINGS: u32 = 385;
const DACITYCOIN: u32 = 386;
/// The bank accounts' pages, in Money page order (after Cash).
const ACCOUNT_PAGES: [(u32, AccountKind); 3] =
    [(CHECKING, AccountKind::Checking), (SAVINGS, AccountKind::Savings), (DACITYCOIN, AccountKind::DacityCoin)];
/// How long after paying in the account is read again to say what happened (ms).
const ACCOUNT_CHECK_MS: u64 = 1_000;
/// How often a withdrawal checks whether its last step has landed (ms), and how long it waits for
/// one before giving up.
const ACCOUNT_STEP_MS: u64 = 100;
const ACCOUNT_STEP_WAIT_MS: u32 = 3_000;
/// Vehicle part slots: the combined camber, and front and rear camber.
const CAMBER: u32 = 0x2210_2152;
const FRONT_CAMBER: u32 = 0xF75A_745A;
const REAR_CAMBER: u32 = 0x96C9_2330;

/// What a page says when the game has no account of a kind.
fn no_account(kind: AccountKind) -> String {
    alloc::format!(
        "The game has no {} yet (the story opens it). If you have one, VITrainer.log lists the money it found.",
        kind.name()
    )
}

/// The account's balance now, if the game has the account.
fn balance_of(g: &Game<'_>, kind: AccountKind) -> Option<u64> {
    g.account(kind).ok().map(|a| a.balance)
}

/// Puts back the saved Graphics > Default Filters choices, and keeps a switched-off fast-driving
/// vignette off (the game may load its modifiers anew, e.g. with the world).
fn apply_default_filters(g: &Game<'_>) {
    if g.store().get_bool(GLARE_TOP_OFF_KEY).unwrap_or(false) {
        if let Err(e) = g.set_top_glare(false) {
            zrox::log!("default filters: sun glare: {e}");
        }
    }
    let _ = g.set_nitrous_tint(g.store().get_bool(NITROUS_TINT_KEY).unwrap_or(false));
    let mut logged = false;
    g.every(FAST_VIGNETTE_RECHECK_MS, move |g| {
        if g.store().get_bool(FAST_VIGNETTE_OFF_KEY).unwrap_or(false) {
            match g.set_fast_vignette(false) {
                Ok(()) => logged = false,
                Err(e) if !logged => {
                    logged = true;
                    zrox::log!("default filters: fast-driving vignette: {e}");
                }
                Err(_) => {}
            }
        }
        Ok(Flow::Continue)
    });
}

/// Says what an account holds a moment after a payment in or out of `change` dollars (negative: out)
/// was queued, once the game has applied it.
fn report_account(g: &Game<'_>, kind: AccountKind, before: u64, change: i64) {
    let mut tries = 0;
    g.every(ACCOUNT_CHECK_MS / 2, move |g| {
        tries += 1;
        let Some(now) = balance_of(g, kind) else {
            say(g, &alloc::format!("Your {} is gone", kind.name()));
            return Ok(Flow::Stop);
        };
        let expected = if change >= 0 { before.saturating_add(change as u64) } else { before.saturating_sub(change.unsigned_abs()) };
        if now != expected && tries < 4 {
            return Ok(Flow::Continue);
        }
        let msg = if now == expected && change >= 0 {
            alloc::format!("Paid {} into your {} (now {})", dollars(change as u64), kind.name(), dollars(now))
        } else if now == expected {
            alloc::format!("Took {} out of your {} (now {})", dollars(change.unsigned_abs()), kind.name(), dollars(now))
        } else if now == before {
            alloc::format!("The game didn't change your {}: it's still {}", kind.name(), dollars(now))
        } else {
            alloc::format!("Your {} is now {}", kind.name(), dollars(now))
        };
        say(g, &msg);
        Ok(Flow::Stop)
    });
}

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
    showroom: Rc<RefCell<showroom::Showroom>>,
    header_brand: Rc<RefCell<header_brand::Brand>>,

    nearby_inspection: Vec<zrox::ScriptHandle>,
    inspected_ped: Option<zrox::ScriptHandle>,
    quick: quick::Quick,
    city: city::City,
    props: prop_browser::Browser,
    hud: telemetry::Hud,
    overlay: entity_overlay::Overlay,
    jiggle: jiggle::Jiggle,
    keep_area_clear: Option<TaskId>,
    clear_area_options: Rc<Cell<Option<(usize, usize)>>>,
    cosmetic_damage: Rc<Cell<Option<CosmeticProtection>>>,
    /// Every vehicle model, read when the picker first opens.
    vehicles: Vec<VehicleModel>,
    /// The models on the picker page, in row order.
    listed: Vec<Model>,
    vehicle_assets: alloc::collections::BTreeMap<Model, &'static str>,
    vehicle_variants: alloc::collections::BTreeMap<Model, Vec<vehicle_assets::Variant>>,
    open_variants: Vec<(Model, String, Option<vehicle_assets::Variant>)>,
    /// The weapons on the weapons page, in row order.
    weapons: Vec<WeaponModel>,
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
    clothes_before: Option<(zrox::ScriptHandle, Vec<zrox::appearance::Item>)>,
    wardrobe: wardrobe::Browser,
    outfit_edit: looks::EditState,
    outfit_revision: u32,
    model_changer: model_changer::ModelChanger,
    npc_clothes: npc_clothes::NpcClothes,
    /// The look setting whose choices are open.
    settings_field: usize,
    position_preview: Option<(u8, u8)>,
    /// The Drift mode setting whose choices are open.
    drift_field: usize,
    camera_effects: camera_effects::Effects,
    /// The saved vehicle whose page is open (from 1).
    car_selected: usize,
    /// The saved character whose page is open (from 1).
    char_selected: usize,
    custom_groups: Vec<u8>,
    custom_group_open: u8,
    presets: presets::Browser,
    tattoos: tattoos::Studio,
    /// The person models on the "People seen" / "Every person model" page, in row order.
    people_listed: Vec<Model>,
    inspected_appearance: Option<(Model, Vec<zrox::appearance::Item>)>,
    /// Whether "No NPCs" is on.
    no_npcs: bool,
    /// Periodic clearing of the people around the player while `no_npcs` is on.
    no_npcs_task: Option<TaskId>,
    /// Slot hash to kind ([`slot_kinds`]), worked out when Customization first opens.
    slot_kinds: Option<alloc::collections::BTreeMap<u32, u16>>,
    /// The vehicle the Customization pages are for (its address), and its slots in row order.
    custom_vehicle: usize,
    custom_has_plate: bool,
    custom_slots: Vec<CustomSlot>,
    /// The slot whose parts are open.
    custom_open: usize,
    custom_options: Vec<CustomOption>,
    custom_pending: Rc<Cell<bool>>,
    custom_refresh: Rc<Cell<bool>>,
    /// The vehicle being customized (its script handle).
    custom_handle: Option<zrox::ScriptHandle>,
    /// Live previews, factory parts and the undo history of customized vehicles.
    garage: Rc<RefCell<garage::Garage>>,
    /// The camera that frames what the open page changes.
    showcase: Rc<RefCell<showcase::Showcase>>,
    /// Clothing try-on and the undo history of each character's look.
    dressing: Rc<RefCell<dressing::Dressing>>,
    /// The game's grid pictures of weapons and clothing.
    pictures: pictures::Pictures,
    /// Weapons held for a look while the weapon list is open.
    weapon_try: Rc<RefCell<Option<WeaponTry>>>,
    /// What a played model carries for the story character (its money).
    carry: Rc<RefCell<carry::Carry>>,
    /// The body layers' wardrobes of an undressed played model, held while it is undressed.
    undress_holds: Rc<RefCell<Vec<zrox::__private::rt::engine::PedOutfitRequest>>>,
    /// Clothing streamed in ahead for the rows around the highlight (each in an outfit of its own).
    prefetch: Rc<RefCell<Vec<(zrox::appearance::Item, zrox::appearance::Outfit)>>>,
    /// Which cameras the open camera settings page shows: `[character, vehicle]`.
    camera_kinds: [bool; 2],
    /// The turn-around input (right stick left / right, A or D) was held at the last update.
    turn_held: bool,
    /// Other models' wardrobes kept loaded so their clothes can go on the character you play
    /// (All Clothes): `(model, asked at, hold)`, most recently used last.
    wardrobe_holds: Vec<(u64, u64, zrox::__private::rt::engine::PedOutfitRequest)>,
    /// The page, row and row count the streamed-in pieces were picked for.
    prefetch_at: Option<(u32, String, usize, usize)>,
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
    weapon_group: Option<String>,
}

fn outfit_key(model: Model) -> String {
    alloc::format!("outfit.{:016x}", model.hash())
}

fn parse_item_list(list: &str) -> Vec<zrox::appearance::Item> {
    list.split(',').filter_map(|part| {
        let (hash, variant) = part.split_once(':')?;
        Some(zrox::appearance::Item { hash: u32::from_str_radix(hash, 16).ok()?, variant: variant.parse().ok()? })
    }).collect()
}

fn ward_item_key(item: zrox::appearance::Item) -> (u32, u32) {
    (item.hash, if item.variant == 0 { openvi_assets::DEFAULT_VARIANT } else { item.variant })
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
    if let Some(name) = catalog_data::item_name(i.hash) {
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

/// The Character page: the story characters, yourself, clothes, and the people saved with
/// "Save the person nearest me".
const CHAR_CLOTHES: usize = 0;
const CHAR_SAVED: usize = 1;
const CHAR_NPCS: usize = 2;
const CHAR_UNDRESS: usize = 3;
const CHAR_REDRESS: usize = 4;
const CHAR_READY_MADE: usize = 5;
const CHAR_DETAILS: usize = 6;
const CHAR_JIGGLE: usize = 7;

fn character_page() -> Page {
    Page::new(CHARACTER, "Character & Clothes", alloc::vec![
        Row::submenu("Clothes & Customization"),
        Row::submenu("Saved Characters"),
        Row::submenu("Model Changer"),
        Row::action("Take Off All Clothes").description("Remove clothing while keeping the head, hair and body."),
        Row::action("Put Clothes Back").description("Restore the appearance from before the last clothing edit."),
        Row::submenu("Ready-Made Outfits"),
        Row::submenu("Appearance Details"),
        Row::submenu("Jiggle Physics"),
    ])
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
        .or_else(|| catalog_data::ped_name(model.hash()))
        .or_else(|| openvi_assets::model_name(model))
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
    if !me.ready_to_render()? {
        return Err(Error::Refused("the character is still loading"));
    }
    let items = me.worn_items(g)?;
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

/// Saves over saved character `n`, the way it was saved: your current look over one of yours,
/// the person nearest you over a saved person. A name the trainer gave follows the new model; a
/// name you gave stays. Returns its name and how many items it holds now.
fn overwrite_saved_person(g: &Game<'_>, n: usize) -> Result<(String, usize)> {
    let (old_model, _) = saved_person(g, n).ok_or(Error::NotFound)?;
    let old_name = g.store().get(&alloc::format!("person.{n}.name"));
    let mine = g.store().get(&alloc::format!("person.{n}.mine")).is_some();
    let (model, items) = if mine {
        let me = g.player()?;
        if !me.ready_to_render()? {
            return Err(Error::Refused("the character is still loading"));
        }
        (me.model()?, me.worn_items(g)?)
    } else {
        let peds = g.nearby_peds(15.0)?;
        let Some(ped) = peds.first() else {
            say(g, "Nobody within 15 m");
            return Err(Error::NotFound);
        };
        if !ped.ready_to_render()? {
            return Err(Error::Refused("that person's appearance is still loading"));
        }
        (ped.model()?, ped.worn_items(g)?)
    };
    let who = |m: Model| person_name(m).unwrap_or_else(|| alloc::format!("{:08x}", m.hash() >> 32));
    let name = match old_name {
        // "My look 2 (Lucia)": the character in brackets follows the new look.
        Some(name) if mine && name.starts_with("My look ") && name.ends_with(&alloc::format!("({})", who(old_model))) => {
            let keep = name.len() - who(old_model).len() - 2;
            alloc::format!("{}({})", &name[..keep], who(model))
        }
        Some(name) if !mine && person_name(old_model).as_deref() == Some(name.as_str()) => {
            person_name(model).unwrap_or_else(|| alloc::format!("Person {n}"))
        }
        Some(name) => name,
        None if mine => alloc::format!("My look ({})", who(model)),
        None => person_name(model).unwrap_or_else(|| alloc::format!("Person {n}")),
    };
    g.store().set(&alloc::format!("person.{n}"), alloc::format!("{:016x}|{}", model.hash(), item_list(&items)))?;
    g.store().set(&alloc::format!("person.{n}.name"), &name)?;
    zrox::log!("person {n}: overwritten with model {:016x} and {} items", model.hash(), items.len());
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
    if !ped.ready_to_render()? {
        return Err(Error::Refused("that person's appearance is still loading"));
    }
    let items = ped.worn_items(g)?;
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

/// Every vehicle model, with a name for those the game has no text for, when one is known.
fn vehicle_models(g: &Game<'_>) -> Vec<VehicleModel> {
    let mut list = g.vehicle_models();
    for v in list.iter_mut().filter(|v| v.name.trim().is_empty()) {
        if let Some(n) = fallback_vehicle_name(v.model.hash()) {
            v.name = n;
        }
    }
    let mut seen: alloc::collections::BTreeSet<_> = list.iter().map(|entry| entry.model.hash()).collect();
    for (hash, kind) in zrox::__private::rt::engine::all_models() {
        if kind == zrox::__private::rt::layout::game::archetype::TYPE_VEHICLE && seen.insert(hash) {
            let name = fallback_vehicle_name(hash).unwrap_or_default();
            list.push(VehicleModel { model: Model::from_hash(hash), name, make: String::new() });
        }
    }
    list
}

/// A vehicle's name when the game's text has none: the catalog's full name ("Bravado '19
/// Buffalo"), else the model name made readable ("Buffalo6" becomes "Buffalo 6").
fn fallback_vehicle_name(model: u64) -> Option<String> {
    catalog_data::vehicle_name(model).map(String::from)
        .or_else(|| names::vehicle_name(model).map(readable_model_name))
}

/// `buffalo6` → "Buffalo 6", `bison_900` → "Bison 900".
fn readable_model_name(name: &str) -> String {
    let mut out = String::new();
    let mut previous: Option<char> = None;
    for c in name.chars() {
        let c = if c == '_' { ' ' } else { c };
        let boundary = previous.is_some_and(|p| (p.is_ascii_alphabetic() && c.is_ascii_digit()) || p == ' ');
        if c == ' ' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else {
            if previous.is_some_and(|p| p.is_ascii_alphabetic() && c.is_ascii_digit()) {
                out.push(' ');
            }
            if previous.is_none() || boundary {
                out.push(c.to_ascii_uppercase());
            } else {
                out.push(c);
            }
        }
        previous = Some(c);
    }
    String::from(out.trim())
}

/// `$1,234,567`.
fn dollars(amount: impl Into<u64>) -> String {
    let digits = alloc::format!("{}", amount.into());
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
static CLEAN_RECORDING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn clean_recording() -> bool {
    CLEAN_RECORDING.load(core::sync::atomic::Ordering::Relaxed)
}

fn trainer_notice(g: &Game<'_>, msg: &str) -> Result<()> {
    if clean_recording() {
        return Ok(());
    }
    g.notify(msg)
}

fn say(g: &Game<'_>, msg: &str) {
    zrox::log!("{msg}");
    let _ = trainer_notice(g, msg);
}

impl TrainerMenu {
    fn index_vehicle_variants(&mut self) {
        if !self.vehicle_assets.is_empty() {
            return;
        }
        self.vehicle_assets = vehicle_assets::models().filter_map(|name| Model::from_asset_name(name).map(|model| (model, name))).collect();
        for variant in vehicle_assets::variants() {
            if let Some(model) = Model::from_asset_name(variant.model) {
                self.vehicle_variants.entry(model).or_default().push(variant);
            }
        }
        for entry in &mut self.vehicles {
            if entry.name.is_empty() {
                if let Some(name) = self.vehicle_assets.get(&entry.model) {
                    entry.name = readable_model_name(name);
                }
            }
        }
    }

    fn variants_page(&mut self, model: Model, title: String) -> Page {
        self.open_variants.clear();
        self.open_variants.push((model, String::from("Factory Vehicle"), None));
        if let Some(variants) = self.vehicle_variants.get(&model) {
            self.open_variants.extend(variants.iter().map(|variant| (model, String::from(variant.name), Some(*variant))));
        }
        let rows = self.open_variants.iter().map(|(_, name, _)| Row::action(name.clone())).collect();
        Page::new(SPAWN_VARIANTS, title, rows)
    }

    /// Fills the picker with the vehicles matching `query`.
    fn list(&mut self, query: &str) -> Vec<Row> {
        let pool: Vec<VehicleModel> = match self.spawn_filter {
            Some(c) => self.vehicles.iter().filter(|v| self.vehicle_cat.get(&v.model.hash()).copied().unwrap_or(CAT_OTHER) == c).cloned().collect(),
            None => self.vehicles.clone(),
        };
        let mut found = catalog::search(&pool, query);
        if !query.trim().is_empty() {
            let query = query.trim().to_ascii_lowercase();
            for vehicle in &pool {
                if !found.contains(&vehicle) && self.vehicle_variants.get(&vehicle.model).is_some_and(|variants| {
                    variants.iter().any(|variant| variant.name.to_ascii_lowercase().contains(&query))
                }) {
                    found.push(vehicle);
                }
            }
        }
        self.listed = found.iter().map(|v| v.model).collect();
        found
            .into_iter()
            .map(|v| {
                let name = if v.name.is_empty() { v.label() } else { v.name.clone() };
                if let Some(variants) = self.vehicle_variants.get(&v.model) {
                    Row::submenu(name).detail(alloc::format!("{} Variants", variants.len() + 1))
                } else {
                    Row::action(name).detail(v.make.clone())
                }
            })
            .collect()
    }

    fn nearby_inspector(&mut self, g: &Game<'_>) -> Result<Page> {
        let player = g.player()?.position()?;
        self.nearby_inspection.clear();
        let mut rows = alloc::vec![Row::action("Refresh Nearby List")];
        for ped in g.nearby_peds(60.0)?.into_iter().take(40) {
            let (Ok(handle), Ok(model), Ok(at)) = (ped.handle(), ped.model(), ped.position()) else { continue };
            self.nearby_inspection.push(handle);
            rows.push(Row::submenu(person_label(model)).detail(alloc::format!("{:.0} m", player.distance(at))));
        }
        Ok(Page::new(NPC_INSPECTOR, "Nearby NPC Inspector", rows))
    }

    fn inspected_ped_page(ped: &zrox::Ped<'_>) -> Result<Page> {
        let model = ped.model()?;
        let health = ped.health()?;
        Ok(Page::new(NPC_INSPECTOR_ACTIONS, person_label(model), alloc::vec![
            Row::action("Play As This Person").description("Load this model and its current outfit."),
            Row::submenu("Inspect Worn Assets"),
            Row::action("Teleport Nearby").description("Move to a point beside this character."),
            Row::action("Resume Ambient Activity").description("Unfreezes a nearby ambient NPC and clears its current task."),
            Row::action("NPC Details").detail(alloc::format!("Health {health}"))
                .description(alloc::format!("Model {:016X}", model.hash())),
        ]))
    }

    fn copy_npc_look(&mut self, g: &Game<'_>, ped: &zrox::Ped<'_>) -> Result<()> {
        let model = ped.model()?;
        let items = ped.worn_items(g)?;
        self.model_changer.load(g, model, person_label(model), items, true, self.outfit_edit.clone())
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
                Row::action(person_name(*m).unwrap_or_else(|| alloc::format!("Person {} ({:08x})", n + 1, m.hash() >> 32)))
                    .detail(openvi_assets::model_name(*m).unwrap_or(""))
                    .description(hint)
            })
            .collect();
        let rows = if rows.is_empty() {
            alloc::vec![Row::action("(nobody yet)").description("People are remembered as you pass them: walk around a bit and look again.")]
        } else {
            rows
        };
        Page::new(PEOPLE_SEEN, "People Seen", rows)
    }

    /// The Wanted level page: "Never wanted", then 0 to 6 stars, the current one marked.
    fn wanted_page(g: &Game<'_>) -> Page {
        let now = g.player().and_then(|me| me.wanted_level()).ok();
        let never = Row::toggle("Never wanted", NEVER_WANTED.load(core::sync::atomic::Ordering::Relaxed))
            .description("The police ignore your crimes and you never get stars. Also F8.");
        let mut rows: Vec<Row> = core::iter::once(never).chain((0..=6u32)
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
        rows.push(Row::submenu("Maximum Wanted Level").detail(alloc::format!("{} stars", g.max_wanted_level())));
        Page::new(WANTED, "Wanted level", rows)
    }

    /// The Graphics page.
    fn graphics_page() -> Page {
        extras::with_rows(Page::new(GRAPHICS, "Graphics", alloc::vec![
            Row::submenu("Default Filters")
                .description("Control the game's overhead sun glare, high-speed vignette, and nitrous tint."),
        ]))
    }

    /// Graphics > Default Filters: the game's own screen effects, each on (as the game draws it)
    /// or off.
    fn default_filters_page(g: &Game<'_>) -> Page {
        let shown = |key: &str| !g.store().get_bool(key).unwrap_or(false);
        Page::new(DEFAULT_FILTERS, "Default Filters", alloc::vec![
            Row::toggle("Bright Sun / Overhead Glare Vignette", shown(GLARE_TOP_OFF_KEY)).description(
                "The darkening along the top of the screen in bright sunlight, strongest with the sun overhead (it fades indoors, in cloudy weather and at other times of day). Off removes it."
            ),
            Row::toggle("High-Speed / Fast Driving Vignette", shown(FAST_VIGNETTE_OFF_KEY)).description(
                "The darker edges when you move fast, from the game's fast-movement exposure setting. Off removes it, and the exposure change that comes with it."
            ),
            Row::toggle("Nitrous Blue Tint", g.nitrous_tint_enabled())
                .description("Controls the blue screen effect during nitrous boost. The camera still zooms out while you boost."),
        ])
    }

    /// The Camera page.
    fn camera_page(&self, _g: &Game<'_>) -> Page {
        extras::with_rows(Page::new(
            CAMERA,
            "Camera",
            alloc::vec![
                Row::toggle("Drift mode", DRIFT_MODE.load(core::sync::atomic::Ordering::Relaxed)).description(
                    "Chase camera that swings to where your vehicle is going, not where it's pointing, so you can see down the road and hold long drifts. Works whenever you drive."
                ),
                Row::submenu("Drift mode settings").description("Swing angle, how calm or aggressive it swings, distance, height, field of view and more."),
                Row::submenu("Effects").detail(self.camera_effects.detail())
                    .description("Camera motion presets and their intensity, speed, duration, and Always On setting."),
                Row::submenu("Customization Camera").detail(self.customize_camera_detail(_g))
                    .description("While you browse clothes, weapons or a vehicle's parts, the camera turns to frame what you're changing. Turn it on or off and set how it moves."),
            ],
        ))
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
        rows.push(Row::action("Reset Drift Camera Settings").description("Restores the drift camera's original tuning."));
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
        rows.push(header_blur_row(header_blur(g)));
        rows.push(Row::action("Reset Menu Settings").description("Restores the default menu settings."));
        let now = if g.inside_script() { "Running inside a game script now." } else { "Running from the input handler now (no script is ticking the trainer)." };
        rows.push(Row::toggle("Run inside the game's scripts", g.run_in_scripts()).description(alloc::format!(
            "Runs the trainer from inside the game's own scripts, like a script hook, so every game command works. Turn off if something misbehaves. {now}"
        )));
        rows.push(
            Row::submenu("Theme")
                .detail(current_theme(g))
                .description("Choose from 16 VITrainer themes."),
        );
        rows.push(Row::submenu("Position").detail(MenuPosition::load(g).label()));
        rows.push(Row::submenu("Menu Profiles").description("Save and restore VITrainer preferences. Edits update the active profile."));
        rows.push(Row::action("Start Clean Recording Mode")
            .description("Hides VITrainer's overlays and notifications. Open the menu again or press Shift+F8 to restore them."));
        Page::new(SETTINGS, "Menu Settings", rows)
    }

    /// The choices of look setting `field`.
    fn settings_pick_page(&mut self, g: &Game<'_>, field: usize) -> Option<Page> {
        let f = STYLE_FIELDS.get(field)?;
        self.settings_field = field;
        let value = style_value(g, f);
        let rows = f.options.iter().map(|(name, v)| Row::action(*name).detail(if *v == value { "now" } else { "" })).collect();
        Some(Page::new(SETTINGS_PICK, f.label, rows))
    }

    fn remember_before_clothes(&mut self, g: &Game<'_>) -> Result<()> {
        let me = g.player()?;
        let handle = me.handle()?;
        if self.clothes_before.as_ref().is_none_or(|(h, _)| *h != handle) {
            self.clothes_before = Some((handle, me.worn_items(g)?));
        }
        Ok(())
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
        Ok(extras::with_rows(Page::new(
            PLAYER,
            "Player",
            alloc::vec![
                Row::submenu("Character & Clothes"),
                Row::action("Heal").description("Restore full health."),
                Row::action("Clean").description("Remove blood, mud and visible damage."),
                Row::toggle("Keep Clean", extras::keep_clean()).description("Clean your character automatically."),
                Row::toggle("Get Unstuck", false).description("Clear stuck tasks once and give back control."),
                Row::toggle("Invincible", me.is_invincible()?),
                Row::toggle("Infinite Ammo", me.has_infinite_ammo()),
                Row::toggle("Infinite Stamina", me.has_infinite_stamina()?),
                Row::toggle("Infinite Dead Eye", g.has_infinite_focus()).description("Prevent the Focus meter from draining."),
                Row::toggle("Fast Run", me.run_speed() > 1.0),
                Row::toggle("Noclip", self.noclip_task.is_some()),
                Row::toggle("No Fall Damage", me.is_proof(DamageType::FALL)?),
                Row::toggle("No Ragdoll", !me.can_ragdoll()?),
                Row::submenu("Wanted Level").detail(wanted_detail(g)),
                Row::submenu("Money").description(me.cash().map_or_else(|_| String::from("Your cash and bank accounts."), |cash| alloc::format!("You carry {}. Cash and bank accounts.", dollars(cash)))),
                Row::submenu("Relationship Status").description(rel_desc),
                Row::submenu("Criminal Status").description(crim_desc),
            ],
        )))
    }

    /// The Money page: cash, then each bank account.
    fn money_page(g: &Game<'_>) -> Page {
        let wallet = g.player().and_then(|me| me.cash());
        let mut rows = alloc::vec![Row::submenu("Cash")
            .detail(wallet.as_ref().map_or_else(|_| String::new(), |&cash| alloc::format!("{} / {}", dollars(cash), dollars(WALLET_LIMIT))))
            .description("Cash you carry. You can hold up to $20,000.")];
        let accounts = g.accounts();
        for (_, kind) in ACCOUNT_PAGES {
            let row = match accounts.iter().find(|a| a.kind == kind) {
                Some(account) => Row::submenu(kind.name())
                    .detail(dollars(account.balance))
                    .description(alloc::format!("Pay money into your {}, or take it out.", kind.name())),
                None => Row::submenu(kind.name()).detail("Not open").description(no_account(kind)),
            };
            rows.push(row);
        }
        Page::new(MONEY, "Money", rows)
    }

    fn wallet_page(g: &Game<'_>) -> Page {
        let title = match g.player().and_then(|me| me.cash()) {
            Ok(cash) => alloc::format!("Cash ({} / {})", dollars(cash), dollars(WALLET_LIMIT)),
            Err(_) => String::from("Cash"),
        };
        let rows = WALLET_AMOUNTS
            .iter()
            .map(|&amount| Row::action(alloc::format!("Add {}", dollars(amount)))
                .description("Goes into the cash you carry, up to its $20,000 limit."))
            .collect();
        Page::new(WALLET, title, rows)
    }

    /// A bank account's page: what it holds, payments in, and taking money out.
    fn account_page(g: &Game<'_>, page: u32, kind: AccountKind) -> Page {
        let account = g.account(kind);
        let title = match &account {
            Ok(a) => alloc::format!("{} ({})", kind.name(), dollars(a.balance)),
            Err(_) => String::from(kind.name()),
        };
        let note = match &account {
            Ok(_) => alloc::format!("Paid into your {} only. The game takes as much as the account has room for.", kind.name()),
            Err(_) => no_account(kind),
        };
        let mut rows: Vec<Row> = BANK_AMOUNTS
            .iter()
            .map(|&amount| Row::action(alloc::format!("Add {}", dollars(amount))).description(note.clone()))
            .collect();
        rows.push(Row::action("Add Custom Amount").description(alloc::format!("Enter a whole dollar amount to pay into your {}.", kind.name())));
        rows.push(Row::action("Set Balance").description(alloc::format!("Enter a new balance for your {}.", kind.name())));
        rows.push(Row::action("Withdraw").description(alloc::format!("Enter how much to take out of your {} (it doesn't go anywhere else).", kind.name())));
        Page::new(page, title, rows)
    }

    /// Adds cash to the wallet, up to its limit.
    fn add_cash(g: &Game<'_>, amount: u32) -> Result<()> {
        let me = g.player()?;
        let have = me.cash()?;
        let room = WALLET_LIMIT.saturating_sub(have);
        if room == 0 {
            return Err(Error::Refused("your wallet is full ($20,000)"));
        }
        let add = amount.min(room);
        me.give_cash(add)?;
        if add < amount {
            say(g, &alloc::format!("Added {}: your wallet is full", dollars(add)));
        } else {
            say(g, &alloc::format!("Added {}", dollars(add)));
        }
        Ok(())
    }

    /// Pays `amount` into a bank account (as much of it as the account has room for).
    fn add_to_account(g: &Game<'_>, kind: AccountKind, amount: u64) -> Result<()> {
        let before = g.account(kind).map_err(|_| Error::Refused("the game has no such account yet"))?.balance;
        let paid = g.pay_into(kind, amount)?;
        if paid < amount {
            say(g, &alloc::format!("Your {} only has room for {} more", kind.name(), dollars(paid)));
        }
        report_account(g, kind, before, paid.min(i64::MAX as u64) as i64);
        Ok(())
    }

    /// Takes `amount` out of a bank account (all of it, if it holds less). The game takes a few
    /// stacks of money at a time: each step waits until the last one has landed.
    fn take_from_account(g: &Game<'_>, kind: AccountKind, amount: u64) -> Result<()> {
        let before = g.account(kind).map_err(|_| Error::Refused("the game has no such account yet"))?.balance;
        let target = before.saturating_sub(amount);
        let first = g.take_out_of(kind, before - target)?;
        if first == 0 {
            say(g, &alloc::format!("Your {} is empty", kind.name()));
            return Ok(());
        }
        if before - first > target {
            say(g, &alloc::format!("Taking {} out of your {} a few stacks at a time; it says when it's done", dollars(before - target), kind.name()));
        }
        // The balance the last step leaves once it lands.
        let mut expected = before - first;
        let mut waits = 0u32;
        g.every(ACCOUNT_STEP_MS, move |g| {
            let Some(now) = balance_of(g, kind) else {
                say(g, &alloc::format!("Your {} is gone", kind.name()));
                return Ok(Flow::Stop);
            };
            if now > expected {
                // The last step hasn't landed yet.
                waits += 1;
                if waits * (ACCOUNT_STEP_MS as u32) < ACCOUNT_STEP_WAIT_MS {
                    return Ok(Flow::Continue);
                }
                say(g, &alloc::format!("The game stopped taking money out: your {} holds {}", kind.name(), dollars(now)));
                return Ok(Flow::Stop);
            }
            waits = 0;
            let done = |g: &Game<'_>| {
                say(g, &alloc::format!("Took {} out of your {} (now {})", dollars(before.saturating_sub(now)), kind.name(), dollars(now)));
                Ok(Flow::Stop)
            };
            if now <= target {
                return done(g);
            }
            match g.take_out_of(kind, now - target) {
                Ok(0) => done(g),
                Ok(n) => {
                    expected = now - n;
                    Ok(Flow::Continue)
                }
                Err(error) => {
                    say(g, &alloc::format!("{error} (your {} holds {})", kind.name(), dollars(now)));
                    Ok(Flow::Stop)
                }
            }
        });
        Ok(())
    }

    /// Sets a bank account's balance (paying in or taking out the difference).
    fn set_account_balance(g: &Game<'_>, kind: AccountKind, target: u64) -> Result<()> {
        let balance = g.account(kind).map_err(|_| Error::Refused("the game has no such account yet"))?.balance;
        match target.cmp(&balance) {
            core::cmp::Ordering::Greater => Self::add_to_account(g, kind, target - balance),
            core::cmp::Ordering::Less => Self::take_from_account(g, kind, balance - target),
            core::cmp::Ordering::Equal => {
                say(g, &alloc::format!("Your {} already holds {}", kind.name(), dollars(balance)));
                Ok(())
            }
        }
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
    fn appearance_page(&mut self, g: &Game<'_>, ped: &zrox::Ped<'_>) -> Result<Page> {
        let model = ped.model()?;
        let items = ped.worn_items(g)?;
        let assets = openvi_assets::model(model);
        let mut rows = alloc::vec![
            Row::action("Ped Model").detail(alloc::format!("{:016x}", model.hash()))
                .description(assets.map_or_else(
                    || String::from("Archive name unavailable for this model."),
                    |a| alloc::format!("{} · {} archived outfits", a.name, a.outfits),
                )),
        ];
        rows.extend(items.iter().map(|&item| Row::submenu(wardrobe::Entry::worn(g, model, item).label).detail("Equipped")));
        self.inspected_appearance = Some((model, items));
        Ok(Page::new(APPEARANCE, person_name(model).unwrap_or_else(|| String::from("Appearance details")), rows))
    }

    fn appearance_part_page(&self, row: usize) -> Option<Page> {
        let (model, items) = self.inspected_appearance.as_ref()?;
        let &item = items.get(row.checked_sub(1)?)?;
        let mut rows = alloc::vec![
            Row::action("Wardrobe item").detail(alloc::format!("{:08x}", item.hash)),
            Row::action("Variant").detail(alloc::format!("{:08x}", item.variant)),
        ];
        if let Some(part) = openvi_assets::model(*model).and_then(|a| a.part(item)) {
            if part.slot != 0 {
                let name = wd_tables::category(part.slot).map_or("", |(name, _)| name);
                rows.push(Row::action("Slot").detail(alloc::format!("{:08x}", part.slot)).description(name));
            }
            if part.drawable_id != 0 || !part.drawable.is_empty() {
                rows.push(Row::action("Drawable").detail(alloc::format!("{:016x}", part.drawable_id)).description(part.drawable));
            }
            for (label, id) in [("Albedo texture", part.albedo), ("Normal texture", part.normal)] {
                if id != 0 {
                    rows.push(Row::action(label).detail(alloc::format!("{id:016x}")));
                }
            }
            if part.material != 0 {
                rows.push(Row::action("Material preset").detail(alloc::format!("{:08x}", part.material)));
            }
        }
        Some(Page::new(APPEARANCE_PART, "Worn asset", rows))
    }

    /// The vehicle page, showing what is on now.
    fn vehicle_page(&self, _g: &Game<'_>) -> Page {
        use core::sync::atomic::Ordering::Relaxed;
        extras::with_rows(Page::new(
            VEHICLE,
            "Vehicle",
            // In row order (the extras module puts its rows in at 5, 9–13 and 18).
            alloc::vec![
                Row::action("Repair & clean").description("Fixes the vehicle you're in."),
                Row::submenu("Spawn vehicle").description("Your saved vehicles, and every vehicle by type: super, sports, muscle, SUVs, pickups, trucks, trailers, motorcycles, military, helicopters, planes, boats and more."),
                Row::action("Flip upright").description("Puts it back on its wheels."),
                Row::toggle("Invincible vehicle", VEH_INVINCIBLE.load(Relaxed))
                    .description("Every vehicle you drive takes no damage, spawned ones too, until you turn it off."),
                Row::toggle("No cosmetic damage", NO_COSMETIC.load(Relaxed))
                    .description("Protects the current vehicle from visible damage and clears scrape decals. Use Repair & Clean for existing dents or broken parts."),
                Row::toggle("More power", VEH_POWER.load(Relaxed))
                    .description("Half again the top speed and pull, on every vehicle you drive."),
                Row::toggle("Infinite Boost", VEH_INFINITE_BOOST.load(Relaxed))
                    .description("Keeps the car's fitted nitrous full while you drive. Use the game's normal boost control."),
                Row::submenu("Customization").description("Every part every mod shop offers for the vehicle you're in, by part. Works on any vehicle, stolen ones too."),
                Row::submenu("Vehicle Utilities").description("Remember a vehicle, mark it or clear its stolen status."),
                Row::action("Boost").description("Shoots it forward."),
                Row::action("Remove Tracker")
                    .description("Takes the tracker off the vehicle you're in (or the one right next to you) and stops it pinging the police, so you can sell it at a chop shop or fence."),
                Row::action("Clone Key")
                    .description("Clones the key of the vehicle you're in (or the one right next to you): its doors unlock and it drives off for you, no hotwiring (it also gets repaired). Also gives you the key cloner and lockpick."),
            ],
        ))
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

    /// Reads the part slots of the vehicle you're in. Each slot's name comes from the game's slot
    /// names; parts of slots the names don't cover go under "Other".
    fn load_custom(&mut self, g: &Game<'_>) -> Result<()> {
        let me = g.player()?;
        let v = me.vehicle()?.ok_or(Error::Refused("get in a vehicle first"))?;
        let items = v.shop_items()?;
        let kinds = self.slot_kinds.get_or_insert_with(slot_kinds);
        let mut slots: Vec<CustomSlot> = Vec::new();
        for it in &items {
            match slots.iter_mut().find(|s| s.slot == it.slot) {
                Some(s) => s.items.push(it.hash),
                None => {
                    let (name, group) = match kinds.get(&it.slot).copied().or_else(|| vehicle_assets::slot(it.hash).and_then(|slot| kinds.get(&slot).copied())) {
                        Some(k) => {
                            let (_, name, group) = vmod_names::KINDS[k as usize];
                            (String::from(name), group)
                        }
                        None => match vehicle_assets::shop_slot(it.slot).map(|(label, group)| (String::from(label), group))
                            .or_else(|| vehicle_assets::slot(it.hash).and_then(vehicle_assets::shop_slot).map(|(label, group)| (String::from(label), group)))
                            .or_else(|| g.text(it.slot).map(|text| (text, OTHER_GROUP))) {
                            Some((text, group)) if !text.trim().is_empty() => (text, group),
                            _ => (String::from("Additional Options"), OTHER_GROUP),
                        },
                    };
                    slots.push(CustomSlot { slot: it.slot, name, group, items: alloc::vec![it.hash] });
                }
            }
        }
        for slot in &mut slots {
            let mut seen = alloc::collections::BTreeSet::new();
            slot.items.retain(|hash| seen.insert(*hash));
            if slot.name.starts_with("Window Tint") {
                slot.group = 3;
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
        // Camber: where the game has front and rear camber parts for this vehicle, they replace
        // the combined Camber (which sets both axles together).
        let per_axle = [FRONT_CAMBER, REAR_CAMBER].iter().all(|&axle| slots.iter().any(|s| s.slot == axle && !s.items.is_empty()));
        if per_axle {
            slots.retain(|s| s.slot != CAMBER);
        }
        slots.sort_by(|a, b| a.group.cmp(&b.group).then_with(|| garage::natural_cmp(&a.name, &b.name)));
        self.custom_vehicle = v.entity().address();
        let handle = v.handle()?;
        // The first time this vehicle is customized: its parts now are its factory parts.
        let installed = v.custom_items()?;
        let fit: garage::Fit = slots.iter().map(|s| (s.slot, garage::fitted_in(&v, &installed, s.slot, &s.items))).collect();
        self.garage.borrow_mut().note_vehicle(handle, fit);
        self.custom_handle = Some(handle);
        self.custom_slots = slots;
        Ok(())
    }

    /// The Customization page: undo and history first, then the quick slots, then every part
    /// group, A-Z.
    fn custom_page(&mut self, g: &Game<'_>) -> Page {
        let group_name = |id: u8| vmod_names::GROUPS.get(id as usize).copied().unwrap_or("Additional Parts");
        let mut groups: Vec<u8> = self.custom_slots.iter().map(|s| s.group).collect();
        groups.sort_by(|a, b| garage::natural_cmp(group_name(*a), group_name(*b)));
        groups.dedup();
        self.custom_groups = groups;
        let tint = self.custom_slots.iter().find(|slot| slot.group == 3 && slot.name.starts_with("Window Tint"))
            .map(|slot| self.fitted_part_detail(g, slot)).unwrap_or_else(|| String::from("Unavailable"));
        let ((undo, steps), (redo, undone)) = match self.custom_handle {
            Some(handle) => {
                let garage = self.garage.borrow();
                let steps = garage.steps(handle);
                ((steps.last().map(|change| change.label.clone()), steps.len()),
                    (garage.redo_target(handle).map(|(_, label)| label), garage.redo_count(handle)))
            }
            None => ((None, 0), (None, 0)),
        };
        let mut rows = alloc::vec![
            Row::action("Undo Last Change")
                .detail(undo.map_or_else(|| String::from("Nothing To Undo"), |label| alloc::format!("{label} · {steps} Left")))
                .description("Takes back the last part you chose. Press again to keep going back, as far as you like."),
            Row::action("Redo Last Change")
                .detail(redo.map_or_else(|| String::from("Nothing To Redo"), |label| alloc::format!("{label} · {undone} Left")))
                .description("Fits the last part you undid again. Press again to keep going forward, as far as you went back."),
            Row::action("Restore Factory Parts")
                .description("Puts every slot back to the parts this vehicle had when you first customized it. Undo brings your build back."),
            Row::submenu("Camera Settings")
                .description("Turn the customization camera and its movement on or off, and adjust it."),
            Row::submenu("Window Tint").detail(tint).description("Factory glass tints available for this vehicle."),
            Row::submenu("Underglow Neon").description("Fit or remove the mod shop's side, front, and back underglow."),
        ];
        let plate = self.with_custom_vehicle(g, |vehicle| vehicle.license_plate()).ok().flatten();
        self.custom_has_plate = plate.is_some();
        if let Some(plate) = plate {
            rows.push(Row::action("Edit License Plate").detail(plate)
                .description("Enter up to eight letters, digits, or spaces."));
            rows.push(Row::action("Randomize License Plate").description("Generate a new plate number using the game."));
        }
        rows.extend(self.custom_groups.iter().map(|&id| {
            let count = self.custom_slots.iter().filter(|slot| slot.group == id).count();
            Row::submenu(group_name(id)).detail(alloc::format!("{count}"))
        }));
        let title = g.player().ok().and_then(|p| p.vehicle().ok().flatten().and_then(|v| v.model().ok()))
            .map(|model| self.vehicle_name(g, model))
            .unwrap_or_else(|| String::from("Customization"));
        Page::new(CUSTOM, title, rows)
    }

    fn fitted_part_detail(&self, g: &Game<'_>, slot: &CustomSlot) -> String {
        let fitted = self.with_custom_vehicle(g, |v| {
            let installed = v.custom_items()?;
            Ok(garage::fitted_in(v, &installed, slot.slot, &slot.items))
        });
        match fitted {
            Ok(parts) if parts.is_empty() => "Nothing Fitted".into(),
            Ok(parts) => {
                let factory = self.custom_handle.map(|h| self.garage.borrow().factory(h, slot.slot)).unwrap_or_default();
                if !factory.is_empty() && factory == parts {
                    return "Factory Part".into();
                }
                part_name(g, parts[0]).or_else(|| vehicle_assets::shop_name(parts[0]).map(String::from))
                    .unwrap_or_else(|| String::from("Fitted"))
            }
            Err(_) => "Unavailable".into(),
        }
    }

    fn custom_group_page(&self, g: &Game<'_>, group: u8) -> Page {
        let title = vmod_names::GROUPS.get(group as usize).copied().unwrap_or("Additional Parts");
        let rows = self.custom_slots.iter().filter(|slot| slot.group == group)
            .map(|slot| Row::submenu(slot.name.clone()).detail(self.fitted_part_detail(g, slot)))
            .collect();
        Page::new(CUSTOM_GROUP, title, rows)
    }

    /// Opens one slot's parts, A-Z, on the part fitted now. Moving through the list fits each
    /// part for a look; only the one you choose stays.
    fn open_custom_slot(&mut self, g: &Game<'_>, index: usize) -> Page {
        self.custom_open = index;
        self.custom_options.clear();
        let slot = self.custom_slots[index].clone();
        // The shop separates paint colors from the finish applied to the same channel.
        let color_slot = matches!(slot.slot,
            0xfdb5_08cb | 0x9685_3611 | 0x5a3d_8325 | 0x32a8_7bf6 |
            0x6111_a819 | 0x0ee0_d415 | 0xaf7c_31ec | 0xcabb_242f |
            0xaf7c_4358 | 0x24af_d85f | 0xbab5_c580 |
            0xd0a6_f538 | 0x52b4_92a1 | 0x15ce_b2aa
        );
        // Parts the shop never offers have no text in the game: they're named after their slot,
        // numbered in the order the vehicle lists them ("Spoiler 3"), with any style words their
        // item tags hold.
        let mut unlabelled = 0;
        for &part in &slot.items {
            let label = part_name(g, part).or_else(|| vehicle_assets::shop_name(part).map(String::from)).unwrap_or_else(|| {
                unlabelled += 1;
                numbered_part_name(g, &slot.name, part, unlabelled)
            });
            let name = if color_slot { slot.name.clone() } else { label.clone() };
            if let Some(row) = self.custom_options.iter_mut().find(|row| row.name == name) {
                row.parts.push((part, label));
            } else {
                self.custom_options.push(CustomOption { name, parts: alloc::vec![(part, label)], chosen: 0 });
            }
        }
        self.custom_options.sort_by(|a, b| garage::natural_cmp(&a.name, &b.name));
        for option in &mut self.custom_options {
            option.parts.sort_by(|a, b| garage::natural_cmp(&a.1, &b.1));
        }
        let fitted = self.with_custom_vehicle(g, |v| {
            let installed = v.custom_items()?;
            Ok((v.handle()?, garage::fitted_in(v, &installed, slot.slot, &slot.items)))
        });
        let mut row = 0;
        if let Ok((handle, fitted)) = fitted {
            // What the slot keeps: the vehicle's parts, unless a preview of this slot is still
            // being taken off (then what that page kept).
            self.garage.borrow_mut().begin(garage::Preview {
                handle,
                slot: slot.slot,
                committed: fitted,
                shown: None,
                wanted: 0,
                since: g.now_ms(),
                moved: false,
                choose: None,
                failed: None,
            });
            let kept = self.garage.borrow().preview.as_ref().map(|p| p.committed.clone()).unwrap_or_default();
            for (i, option) in self.custom_options.iter_mut().enumerate() {
                if let Some(at) = option.parts.iter().position(|(hash, _)| kept.contains(hash)) {
                    option.chosen = at;
                    if row == 0 {
                        row = i + 1;
                    }
                }
            }
            if let Some(p) = self.garage.borrow_mut().preview.as_mut() {
                p.wanted = row;
            }
        }
        self.custom_slot_page(g).with_selected(row)
    }

    /// The parts a slot page's row stands for: Remove puts back the vehicle's own part (none if
    /// it had none here), any other row its option in the chosen style.
    fn custom_row_parts(&self, row: usize) -> Option<Vec<u32>> {
        let slot = self.custom_slots.get(self.custom_open)?;
        if row == 0 {
            return Some(self.custom_handle.map(|h| self.garage.borrow().factory(h, slot.slot)).unwrap_or_default());
        }
        let option = self.custom_options.get(row - 1)?;
        Some(alloc::vec![option.parts.get(option.chosen).or(option.parts.first())?.0])
    }

    fn custom_row_label(&self, row: usize) -> String {
        let Some(slot) = self.custom_slots.get(self.custom_open) else { return String::new() };
        match row.checked_sub(1).and_then(|i| self.custom_options.get(i)) {
            Some(option) => {
                let part = &option.parts[option.chosen.min(option.parts.len() - 1)].1;
                if part == &option.name { alloc::format!("{}: {part}", slot.name) } else { alloc::format!("{}: {} ({part})", slot.name, option.name) }
            }
            None => alloc::format!("{}: Removed", slot.name),
        }
    }

    /// One shop category: Remove, then its parts A-Z with the fitted and previewed ones marked.
    fn custom_slot_page(&self, _g: &Game<'_>) -> Page {
        let Some(s) = self.custom_slots.get(self.custom_open) else {
            return Page::new(CUSTOM_SLOT, "Customization", Vec::new());
        };
        let preview = self.garage.borrow().preview.clone().filter(|p| p.slot == s.slot);
        let committed = preview.as_ref().map(|p| p.committed.clone()).unwrap_or_default();
        let shown = preview.as_ref().and_then(|p| p.shown);
        let failed = preview.as_ref().and_then(|p| p.failed);
        let factory = self.custom_handle.map(|h| self.garage.borrow().factory(h, s.slot)).unwrap_or_default();
        let busy = self.custom_pending.get();
        let state = |row: usize, parts: &[u32]| -> &'static str {
            if !parts.is_empty() && parts.iter().all(|p| committed.contains(p)) && committed.len() == parts.len()
                || parts.is_empty() && committed.is_empty() {
                "Fitted"
            } else if shown == Some(row) && failed == Some(row) && !busy {
                "Didn't Load"
            } else if shown == Some(row) {
                if busy { "Loading Preview…" } else { "Previewing" }
            } else {
                ""
            }
        };
        let remove_state = state(0, &factory);
        let mut rows = alloc::vec![Row::action("Remove")
            .detail(match (factory.is_empty(), remove_state) {
                (true, "") => String::from("Take Off"),
                (true, state) => String::from(state),
                (false, "") => String::from("Factory Part"),
                (false, state) => alloc::format!("Factory Part · {state}"),
            })
            .description(if factory.is_empty() {
                "Takes off the part fitted here. Highlight to preview, A to keep."
            } else {
                "Puts back this vehicle's own part, so its body is never left empty. Highlight to preview, A to keep."
            })];
        for (i, option) in self.custom_options.iter().enumerate() {
            let row = i + 1;
            let (part, label) = &option.parts[option.chosen.min(option.parts.len() - 1)];
            let status = state(row, core::slice::from_ref(part));
            let style = if option.parts.len() > 1 {
                if label == &option.name { Some(alloc::format!("{}/{}", option.chosen + 1, option.parts.len())) } else { Some(label.clone()) }
            } else if label != &option.name {
                Some(label.clone())
            } else {
                None
            };
            let detail = match (style, status) {
                (Some(style), "") => style,
                (Some(style), status) => alloc::format!("{style} · {status}"),
                (None, status) => String::from(status),
            };
            let mut entry = Row::action(option.name.clone()).detail(detail);
            entry = if option.parts.len() > 1 {
                entry.with_horizontal_adjustment(!busy)
                    .description("Highlight to preview. D-pad Left / Right: other styles. A keeps it, B goes back without it.")
            } else {
                entry.description("Highlight to preview it on the vehicle. A keeps it, B goes back without it.")
            };
            rows.push(entry);
        }
        Page::new(CUSTOM_SLOT, s.name.clone(), rows).with_verbatim_text()
    }

    /// The slots a change of `slot` to `parts` sets: front or rear camber also takes off the
    /// combined camber, which sets both axles.
    fn custom_want(slot: u32, parts: Vec<u32>) -> garage::Fit {
        let clears_camber = (slot == FRONT_CAMBER || slot == REAR_CAMBER) && !parts.is_empty();
        let mut want = alloc::vec![(slot, parts)];
        if clears_camber {
            want.push((CAMBER, Vec::new()));
        }
        want
    }

    /// Runs the slot page's live preview: fits the highlighted row once it rests, keeps a chosen
    /// row, and puts the kept parts back when you leave the page.
    fn drive_custom_preview(&mut self, g: &Game<'_>, menu: &Menu) {
        let on_page = menu.page().map(|page| page.id) == Some(CUSTOM_SLOT);
        // Pages left with a preview on the vehicle are put back first (and the page itself once
        // you leave it), one change at a time.
        garage::revert_next(g, &self.garage, !on_page, self.custom_pending.clone(), self.custom_refresh.clone());
        let busy = self.custom_pending.get() || self.garage.borrow().reverting();
        let Some(mut preview) = self.garage.borrow().preview.clone() else { return };
        if !on_page {
            return;
        }
        let now = g.now_ms();
        let row = menu.page().map_or(0, Page::selected);
        if row != preview.wanted {
            preview.wanted = row;
            preview.since = now;
            preview.moved = true;
        }
        if !busy {
            if let Some((chosen, label)) = preview.choose.take() {
                if let Some(parts) = self.custom_row_parts(chosen) {
                    self.keep_custom_parts(g, &preview, chosen, parts, label);
                }
            } else if preview.moved && now.saturating_sub(preview.since) >= garage::SETTLE_MS && preview.shown != Some(row) {
                if let Some(parts) = self.custom_row_parts(row) {
                    preview.shown = Some(row);
                    if self.custom_slots.get(self.custom_open).is_some_and(|s| s.group == 2) {
                        self.extras.stop_rainbow_paint();
                    }
                    let refresh = self.custom_refresh.clone();
                    let garage = self.garage.clone();
                    let slot = preview.slot;
                    let result = garage::apply(g, preview.handle, Self::custom_want(preview.slot, parts), self.custom_pending.clone(),
                        alloc::boxed::Box::new(move |g, ok| {
                            refresh.set(true);
                            if let Some(p) = garage.borrow_mut().preview.as_mut().filter(|p| p.slot == slot) {
                                p.failed = if ok { p.failed.filter(|&f| f != row) } else { Some(row) };
                            }
                            if !ok {
                                say(g, "The game didn't load that part");
                            }
                        }));
                    if let Err(error) = result {
                        zrox::log!("customization preview: {error}");
                    }
                    self.custom_refresh.set(true);
                }
            }
        }
        if let Some(stored) = self.garage.borrow_mut().preview.as_mut().filter(|p| p.slot == preview.slot) {
            stored.wanted = preview.wanted;
            stored.since = preview.since;
            stored.moved = preview.moved;
            stored.shown = preview.shown;
            stored.choose = preview.choose.take();
        }
    }

    /// Keeps a slot page's row: fits it (if the preview hasn't already) and records the change.
    fn keep_custom_parts(&self, g: &Game<'_>, preview: &garage::Preview, row: usize, parts: Vec<u32>, label: String) {
        let before = alloc::vec![(preview.slot, preview.committed.clone())];
        let (handle, slot) = (preview.handle, preview.slot);
        let garage = self.garage.clone();
        let refresh = self.custom_refresh.clone();
        let kept = parts.clone();
        let result = garage::apply(g, handle, Self::custom_want(slot, parts), self.custom_pending.clone(),
            alloc::boxed::Box::new(move |g, ok| {
                refresh.set(true);
                if !ok {
                    say(g, "The game didn't load that part");
                    return;
                }
                let mut garage = garage.borrow_mut();
                if before[0].1 != kept {
                    garage.record(handle, garage::Change { label: label.clone(), before });
                }
                if let Some(p) = garage.preview.as_mut().filter(|p| p.slot == slot) {
                    p.committed = kept;
                    p.shown = Some(row);
                    p.failed = None;
                }
                say(g, &label);
            }));
        if let Err(error) = result {
            say(g, &alloc::format!("{error}"));
        }
        self.custom_refresh.set(true);
    }

    /// What trying on a row of a try-on list does, against the kept look.
    fn try_on_action(&self, g: &Game<'_>, page: u32, row: usize, committed: &[zrox::appearance::Item]) -> dressing::Action {
        if page == tattoos::AREA {
            self.tattoos.try_on_action(g, row, committed, false)
        } else {
            self.wardrobe.try_on_action(g, row, committed)
        }
    }

    /// What the open try-on page asks the character to show, and the change that shows it.
    fn try_on_wanted(&self, g: &Game<'_>, page: &Page, t: &dressing::TryOn, model: u64) -> (dressing::Shows, dressing::Action) {
        use dressing::{Action, Shows};
        let kept = (Shows::Kept, Action::Nothing);
        let unfit = |hash: u32| self.dressing.borrow().unfit.contains(&(model, hash));
        let (shows, action) = match page.id {
            WARDROBE_LIST | tattoos::AREA => match self.try_on_action(g, page.id, page.selected(), &t.committed) {
                Action::Wear(entry, dye) => {
                    if unfit(entry.item.hash) {
                        return kept;
                    }
                    let key = ward_item_key(entry.item);
                    (Shows::Wear(key.0, key.1, dye.map(|d| d.hash)), Action::Wear(entry, dye))
                }
                Action::Set(items) => (Shows::set(&items), Action::Set(items)),
                Action::Remove(items) => {
                    // Previewed as the kept look without them; kept with the game's own removal.
                    let look: Vec<_> = t.committed.iter().copied().filter(|k| !items.iter().any(|i| i.hash == k.hash)).collect();
                    (Shows::set(&look), Action::Set(look))
                }
                Action::Details | Action::Nothing => return kept,
            },
            WARDROBE_ITEM => {
                let Some(choice) = self.wardrobe.choice().cloned() else { return kept };
                let key = ward_item_key(choice.item);
                let worn_already = t.committed.iter().any(|&k| ward_item_key(k) == key);
                if worn_already || t.hold == Some(key) || unfit(choice.item.hash) {
                    return kept;
                }
                let dye = if choice.is_hairstyle() { self.wardrobe.hair_color(g).map(|e| e.item) } else { None };
                (Shows::Wear(key.0, key.1, dye.map(|d| d.hash)), Action::Wear(choice, dye))
            }
            tattoos::ITEM => {
                let Some(tattoo) = self.tattoos.chosen() else { return kept };
                if t.committed.iter().any(|k| k.hash == tattoo.hash) || t.hold == Some(ward_item_key(tattoo)) {
                    return kept;
                }
                let mut look = t.committed.clone();
                look.push(tattoo);
                (Shows::set(&look), Action::Set(look))
            }
            _ => return kept,
        };
        if t.failed.contains(&shows) { kept } else { (shows, action) }
    }

    /// Starts a try-on change from the kept look, quietly (only a kept change is announced).
    fn run_try_on(&self, g: &Game<'_>, t: &mut dressing::TryOn, shows: dressing::Shows, action: dressing::Action, keep: bool) {
        let state = self.outfit_edit.clone();
        let revision = state.get().revision;
        looks::quietly(&state);
        let result = match action {
            dressing::Action::Wear(entry, dye) => looks::wear_over(g, entry, true, dye, Some(t.committed.clone()), state.clone()),
            dressing::Action::Set(items) => looks::restore(g, items, state.clone()),
            dressing::Action::Remove(items) => looks::remove(g, items, state.clone()),
            dressing::Action::Details | dressing::Action::Nothing => looks::restore(g, t.committed.clone(), state.clone()),
        };
        match result {
            Ok(()) => t.running = Some(dressing::Running { shows, revision, keep, superseded: false }),
            Err(error) => {
                let mut status = state.get();
                status.quiet = false;
                state.set(status);
                zrox::log!("try-on: {error}");
                if keep || t.keep.is_some() {
                    t.keep = None;
                    say(g, &alloc::format!("{error}"));
                } else {
                    // Not tried again until the page asks for something else.
                    if shows != dressing::Shows::Kept {
                        t.failed.push(shows.clone());
                    }
                    t.shown = Some(shows);
                }
            }
        }
    }

    /// Keeps what the character shows now: it goes into the undo history and becomes the look
    /// that leaving the page puts back.
    fn commit_try_on(&mut self, g: &Game<'_>, t: &mut dressing::TryOn, label: &str) {
        let Ok(me) = g.player() else { return };
        let (Ok(worn), Ok(model)) = (me.worn_items(g), me.model()) else { return };
        if dressing::same_look(&worn, &t.committed) {
            say(g, "The game didn't change anything");
            return;
        }
        self.dressing.borrow_mut().record(model.hash(), dressing::Look { label: String::from(label), before: t.committed.clone() });
        self.clothes_before = Some((t.target, t.committed.clone()));
        t.committed = worn.clone();
        t.shown = Some(dressing::Shows::Kept);
        t.failed.clear();
        self.wardrobe.set_committed(Some(worn.clone()));
        self.tattoos.set_committed(Some(worn));
        self.outfit_revision = self.outfit_revision.wrapping_sub(1);
        say(g, label);
    }

    /// A clothing style's picture card: the game's picture if it has one, else its colour swatch.
    fn garment_picture(&mut self, g: &Game<'_>, entry: &wardrobe::Entry) -> Option<(showroom::Picture, String)> {
        let title = match entry.color() {
            Some(style) => alloc::format!("{} · {style}", entry.label),
            None => entry.label.clone(),
        };
        let item = entry.item.hash;
        self.pictures.garment(g, entry.drawable(), item)
            .or_else(|| pictures::garment_swatch(item).map(showroom::Picture::swatch))
            .map(|picture| (picture, title))
    }

    /// The colour card of a body paint row: the colour the car shows once the row is on it.
    fn paint_picture(&self, g: &Game<'_>, row: usize) -> Option<(showroom::Picture, String)> {
        let slot = self.custom_slots.get(self.custom_open)?;
        let index = match slot.slot {
            PRIMARY_PAINT => 0,
            SECONDARY_PAINT => 1,
            _ => return None,
        };
        let preview = self.garage.borrow().preview.clone().filter(|p| p.slot == slot.slot)?;
        let parts = self.custom_row_parts(row)?;
        let showing = preview.shown == Some(row) || (preview.shown.is_none() && parts == preview.committed);
        if !showing || self.custom_pending.get() {
            return None;
        }
        let [r, g_, b] = self.with_custom_vehicle(g, |v| v.body_paint()).ok()?[index];
        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        Some((showroom::Picture::swatch([byte(r), byte(g_), byte(b)]), self.custom_row_label(row)))
    }

    /// Whether the player plays as a model other than Jason's or Lucia's (a swapped NPC).
    fn playing_other_model(&self, g: &Game<'_>) -> bool {
        g.player_model_changed()
            && g.player().and_then(|p| p.model()).is_ok_and(|model| !CHARACTERS[..2].iter().any(|(_, m)| *m == model))
    }

    /// The Camera page's summary of the customization camera.
    fn customize_camera_detail(&self, g: &Game<'_>) -> &'static str {
        match self.showcase.borrow_mut().styles(g).map(|s| s.on) {
            [true, true] => "On",
            [true, false] => "Character Only",
            [false, true] => "Vehicle Only",
            [false, false] => "Off",
        }
    }

    /// The customization camera's settings: the character's, the vehicle's, or both (Camera menu).
    /// While the page is open the camera shows what the highlighted settings look like.
    fn customize_camera_page(&self, g: &Game<'_>) -> Page {
        let styles = self.showcase.borrow_mut().styles(g);
        let who = ["Character", "Vehicle"];
        let rows = camera_rows(self.camera_kinds).into_iter().map(|row| match row {
            CamRow::On(which) => Row::toggle(alloc::format!("{} Camera", who[which]), styles[which].on)
                .description(if which == 0 {
                    "Frames your character while you change clothes, hair, tattoos or weapons. Shown live here (on foot)."
                } else {
                    "Frames your vehicle while you change its parts, paint or neon. Shown live here (in a vehicle)."
                }),
            CamRow::Slider(which, slider) => {
                let style = styles[which];
                let (name, value, detail, help) = match slider {
                    CamSlider::Sway => ("Sway", style.sway,
                        if style.sway == 0 { String::from("Off") } else { alloc::format!("{}%", u32::from(style.sway) * 2) },
                        "D-pad Left / Right: how far the camera sways from side to side. All the way left holds it still."),
                    CamSlider::Speed => ("Sway Speed", style.speed,
                        match style.speed {
                            0 => String::from("Hold Still"),
                            50 => String::from("Normal"),
                            s => alloc::format!("{}%", u32::from(s) * 2),
                        },
                        "D-pad Left / Right: how fast it sways. The middle is normal speed."),
                    CamSlider::Distance => ("Distance", style.distance,
                        alloc::format!("{}%", 50 + u32::from(style.distance)),
                        "D-pad Left / Right: closer or farther away. The middle is the normal framing."),
                    CamSlider::Height => ("Height", style.height,
                        match i32::from(style.height) - 50 {
                            0 => String::from("Normal"),
                            cm => alloc::format!("{}{} cm", if cm > 0 { "+" } else { "" }, cm),
                        },
                        "D-pad Left / Right: lower or higher. The middle is the normal framing."),
                };
                Row::action(alloc::format!("{} {name}", who[which])).detail(detail).with_slider(value).description(help)
            }
            CamRow::Orbit(0) => Row::toggle("Character Orbit", styles[0].orbit)
                .description("The camera circles the character instead of swaying in front (Sway Speed sets how fast)."),
            CamRow::Orbit(_) => Row::toggle("Vehicle Orbit", styles[1].orbit)
                .description("On the pages that change the whole vehicle, the camera circles it. Off: it sways in front of it."),
            CamRow::Reset => Row::action("Reset To Defaults").description(match self.camera_kinds {
                [true, true] => "Puts both cameras back to how they started.",
                [true, false] => "Puts the character camera back to how it started.",
                _ => "Puts the vehicle camera back to how it started.",
            }),
        }).collect();
        let title = match self.camera_kinds {
            [true, false] => "Character Camera",
            [false, true] => "Vehicle Camera",
            _ => "Customization Camera",
        };
        Page::new(CUSTOMIZE_CAMERA, title, rows)
    }

    /// Which camera the camera settings page shows live for its highlighted row (0: character,
    /// 1: vehicle).
    fn camera_preview_kind(&self, g: &Game<'_>, row: usize) -> usize {
        match camera_rows(self.camera_kinds).get(row) {
            Some(&CamRow::On(which) | &CamRow::Slider(which, _) | &CamRow::Orbit(which)) => which,
            _ => {
                let in_vehicle = g.player().is_ok_and(|p| p.vehicle().is_ok_and(|v| v.is_some()));
                if self.camera_kinds[1] && (in_vehicle || !self.camera_kinds[0]) { 1 } else { 0 }
            }
        }
    }

    /// The look kept before the try-on (what the character wears, without one).
    fn try_on_committed(&self, g: &Game<'_>) -> Vec<zrox::appearance::Item> {
        self.dressing.borrow().try_on.as_ref().map(|t| t.committed.clone())
            .or_else(|| g.player().and_then(|p| p.worn_items(g)).ok())
            .unwrap_or_default()
    }

    /// Asks a try-on page to keep a change (Wear, Remove, Apply...): made once the game is free.
    fn ask_keep(&mut self, g: &Game<'_>, keep: dressing::Keep, hold: Option<(u32, u32)>) {
        let mut dressing = self.dressing.borrow_mut();
        match dressing.try_on.as_mut() {
            Some(t) => {
                t.keep = Some(keep);
                t.hold = hold;
            }
            None => say(g, "Still loading what you wear; try again in a moment"),
        }
    }

    /// Ends the try-on session: puts back what was kept (unless it is already on) and lets go of
    /// the pieces streamed in ahead.
    fn end_try_on(&mut self, g: &Game<'_>, t: dressing::TryOn) {
        self.dressing.borrow_mut().try_on = None;
        self.wardrobe.set_committed(None);
        self.tattoos.set_committed(None);
        release_prefetch(g, &self.prefetch);
        self.prefetch_at = None;
        self.outfit_revision = self.outfit_revision.wrapping_sub(1);
        let Ok(me) = g.player() else { return };
        if me.handle().is_ok_and(|h| h == t.target) && me.worn_items(g).is_ok_and(|worn| !dressing::same_look(&worn, &t.committed)) {
            looks::quietly(&self.outfit_edit);
            if let Err(error) = looks::restore(g, t.committed, self.outfit_edit.clone()) {
                zrox::log!("try-on: {error}");
            }
        }
    }

    /// Runs the clothing and tattoo try-on: what the open list row or item page asks for is put on
    /// as soon as the highlight rests (from the kept look, in one change), a newer request drops
    /// one still streaming in, the rows around the highlight are streamed in ahead so they go on
    /// at once, a kept change is recorded for Undo, and leaving puts back what was kept.
    fn drive_try_on(&mut self, g: &Game<'_>, menu: &mut Menu) {
        use dressing::{Keep, Shows};
        let status = self.outfit_edit.get();
        let busy = status.pending;
        let page_id = menu.page().map(|page| page.id);
        let on = matches!(page_id, Some(WARDROBE_LIST | WARDROBE_ITEM | tattoos::AREA | tattoos::ITEM));
        let Ok(me) = g.player() else { return };
        let Ok(handle) = me.handle() else { return };
        let model = me.model().map(|m| m.hash()).unwrap_or(0);
        let now = g.now_ms();
        let current = self.dressing.borrow().try_on.clone();
        let Some(mut t) = current else {
            if on && !busy {
                if let Ok(worn) = me.worn_items(g) {
                    self.wardrobe.set_committed(Some(worn.clone()));
                    self.tattoos.set_committed(Some(worn.clone()));
                    let unfit = self.dressing.borrow().unfit.iter().filter(|(m, _)| *m == model).map(|&(_, h)| h).collect();
                    self.wardrobe.set_unfit(unfit);
                    self.prefetch_at = None;
                    self.dressing.borrow_mut().try_on = Some(dressing::TryOn {
                        target: handle,
                        committed: worn,
                        shown: Some(Shows::Kept),
                        wanted: Shows::Kept,
                        since: now,
                        running: None,
                        keep: None,
                        hold: None,
                        failed: Vec::new(),
                    });
                }
            }
            return;
        };
        if !on || handle != t.target {
            if busy {
                // Let a try-on still streaming in go, so what was kept goes back on sooner.
                if t.running.as_ref().is_some_and(|run| !run.keep) {
                    looks::supersede(&self.outfit_edit);
                }
                return;
            }
            self.end_try_on(g, t);
            return;
        }
        // A change that finished: what the character shows now, and a kept change to record.
        if let Some(run) = t.running.clone() {
            if !busy && status.revision != run.revision {
                t.running = None;
                let worn = me.worn_items(g).unwrap_or_default();
                let refused = looks::take_refused(&self.outfit_edit);
                if dressing::shows_now(&worn, &run.shows, &t.committed) {
                    t.shown = Some(run.shows.clone());
                } else {
                    t.shown = dressing::same_look(&worn, &t.committed).then_some(Shows::Kept);
                    if let Some(hash) = refused {
                        self.dressing.borrow_mut().unfit.insert((model, hash));
                        let unfit = self.dressing.borrow().unfit.iter().filter(|(m, _)| *m == model).map(|&(_, h)| h).collect();
                        self.wardrobe.set_unfit(unfit);
                        self.outfit_revision = self.outfit_revision.wrapping_sub(1);
                    } else if !run.superseded && run.shows != Shows::Kept {
                        t.failed.push(run.shows.clone());
                    }
                }
                if run.keep {
                    if let Some(keep) = t.keep.take() {
                        let label = match &keep {
                            Keep::Shown(label) | Keep::Wear(_, label) | Keep::Layer(_, label)
                            | Keep::Remove(_, label) | Keep::Look(_, label) => label.clone(),
                        };
                        if refused.is_some() {
                            say(g, "The game won't put that on this character");
                        } else {
                            self.commit_try_on(g, &mut t, &label);
                        }
                    }
                }
            }
        }
        let Some(page) = menu.page() else {
            self.dressing.borrow_mut().try_on = Some(t);
            return;
        };
        let (wanted, action) = self.try_on_wanted(g, page, &t, model);
        if wanted != t.wanted {
            t.wanted = wanted.clone();
            t.since = now;
            if let Some(run) = t.running.as_mut() {
                if !run.keep && run.shows != wanted && !run.superseded {
                    looks::supersede(&self.outfit_edit);
                    run.superseded = true;
                }
            }
        }
        let selected = page.selected();
        if !matches!(page_id, Some(WARDROBE_ITEM | tattoos::ITEM)) {
            t.hold = None;
        }
        let free = !busy && t.running.is_none();
        if free {
            if let Some(keep) = t.keep.clone() {
                match keep {
                    Keep::Shown(label) => {
                        if wanted == Shows::Kept {
                            t.keep = None;
                            if page_id == Some(WARDROBE_ITEM) || page_id == Some(tattoos::ITEM) {
                                say(g, "You already have it on");
                            } else {
                                say(g, "Nothing to change");
                            }
                        } else if t.shown.as_ref() == Some(&wanted) {
                            t.keep = None;
                            self.commit_try_on(g, &mut t, &label);
                        } else {
                            self.run_try_on(g, &mut t, wanted.clone(), action, true);
                        }
                    }
                    Keep::Wear(entry, _) => {
                        if self.wardrobe_ready(g, entry.source, model) {
                            let key = ward_item_key(entry.item);
                            self.run_try_on(g, &mut t, Shows::Wear(key.0, key.1, None), dressing::Action::Wear(entry, None), true);
                        }
                    }
                    Keep::Layer(entry, _) => {
                        let key = ward_item_key(entry.item);
                        let state = self.outfit_edit.clone();
                        let revision = state.get().revision;
                        looks::quietly(&state);
                        match looks::wear_over(g, entry, false, None, Some(t.committed.clone()), state.clone()) {
                            Ok(()) => t.running = Some(dressing::Running {
                                shows: Shows::Wear(key.0, key.1, None), revision, keep: true, superseded: false,
                            }),
                            Err(error) => {
                                let mut status = state.get();
                                status.quiet = false;
                                state.set(status);
                                t.keep = None;
                                say(g, &alloc::format!("{error}"));
                            }
                        }
                    }
                    Keep::Look(items, _) => {
                        self.run_try_on(g, &mut t, Shows::set(&items), dressing::Action::Set(items), true);
                    }
                    Keep::Remove(items, _) => {
                        // The game's removal works on what the character wears: the kept look first.
                        if me.worn_items(g).is_ok_and(|worn| !dressing::same_look(&worn, &t.committed)) {
                            self.run_try_on(g, &mut t, Shows::Kept, dressing::Action::Nothing, false);
                        } else {
                            let look: Vec<_> = t.committed.iter().copied().filter(|k| !items.iter().any(|i| i.hash == k.hash)).collect();
                            self.run_try_on(g, &mut t, Shows::set(&look), dressing::Action::Remove(items), true);
                        }
                    }
                }
            } else if t.shown.as_ref() != Some(&wanted) && now.saturating_sub(t.since) >= dressing::SETTLE_MS {
                let source = match &action {
                    dressing::Action::Wear(entry, _) => entry.source,
                    _ => None,
                };
                if wanted == Shows::Kept && me.worn_items(g).is_ok_and(|worn| dressing::same_look(&worn, &t.committed)) {
                    t.shown = Some(Shows::Kept);
                } else if self.wardrobe_ready(g, source, model) {
                    self.run_try_on(g, &mut t, wanted, action, false);
                }
            }
        }
        if matches!(page_id, Some(WARDROBE_LIST | tattoos::AREA)) {
            let key = (page_id.unwrap_or(0), page.title.clone(), selected, page.rows.len());
            if self.prefetch_at.as_ref() != Some(&key) {
                self.prefetch_at = Some(key);
                self.prefetch_rows(g, page_id.unwrap_or(0), selected, page.rows.len(), &t.committed, model);
            }
        }
        if let Some(stored) = self.dressing.borrow_mut().try_on.as_mut() {
            *stored = t;
        }
    }

    /// Whether the wardrobe an item comes from is loaded, so the item can go on the character you
    /// play (`model`); starts loading it if not. Gives up waiting after a few seconds (the game
    /// then says whether the item fits).
    fn wardrobe_ready(&mut self, g: &Game<'_>, source: Option<Model>, model: u64) -> bool {
        const MAX_HOLDS: usize = 8;
        const WAIT_MS: u64 = 6_000;
        let Some(source) = source.filter(|s| s.hash() != model) else { return true };
        let now = g.now_ms();
        if let Some(at) = self.wardrobe_holds.iter().position(|(m, _, _)| *m == source.hash()) {
            let held = self.wardrobe_holds.remove(at);
            let ready = held.2.ready() || now.saturating_sub(held.1) >= WAIT_MS;
            self.wardrobe_holds.push(held);
            return ready;
        }
        let Some(hold) = g.hold_population_outfit(source) else { return true };
        let ready = hold.ready();
        self.wardrobe_holds.push((source.hash(), now, hold));
        if self.wardrobe_holds.len() > MAX_HOLDS {
            // Let go of the oldest whose clothes the character isn't wearing.
            let worn: Vec<u64> = g.player().ok().and_then(|p| p.worn_items(g).ok()).unwrap_or_default().into_iter()
                .filter_map(|item| openvi_assets::wardrobe_item(item).and_then(|garment| garment.source).map(|m| m.hash()))
                .collect();
            if let Some(at) = self.wardrobe_holds.iter().position(|(m, _, _)| !worn.contains(m)) {
                self.wardrobe_holds.remove(at);
            }
        }
        ready
    }

    /// Streams in the pieces of the rows around the highlight, so they go on as soon as you reach
    /// them; lets go of the ones out of reach.
    fn prefetch_rows(&mut self, g: &Game<'_>, page: u32, selected: usize, rows: usize, committed: &[zrox::appearance::Item], model: u64) {
        use zrox::appearance::Outfit;
        let mut wanted: Vec<zrox::appearance::Item> = Vec::new();
        for offset in [1isize, -1, 2, -2, 3, 4] {
            let Some(row) = selected.checked_add_signed(offset).filter(|&r| r < rows) else { continue };
            match self.try_on_action(g, page, row, committed) {
                dressing::Action::Wear(entry, dye) => {
                    // Start loading the wardrobe it comes from (All Clothes).
                    self.wardrobe_ready(g, entry.source, model);
                    if g.item_wardrobe_info(entry.item.hash).exists && !self.dressing.borrow().unfit.contains(&(model, entry.item.hash)) {
                        wanted.push(entry.item);
                        wanted.extend(dye);
                    }
                }
                dressing::Action::Set(items) => {
                    wanted.extend(items.into_iter().filter(|i| !committed.iter().any(|k| k.hash == i.hash)));
                }
                _ => {}
            }
        }
        wanted.truncate(PREFETCH_MAX);
        let mut held = self.prefetch.borrow_mut();
        held.retain(|(item, outfit)| {
            let keep = wanted.iter().any(|w| ward_item_key(*w) == ward_item_key(*item));
            if !keep {
                outfit.release(g);
            }
            keep
        });
        for item in wanted {
            if held.iter().any(|(have, _)| ward_item_key(*have) == ward_item_key(item)) {
                continue;
            }
            let Ok(outfit) = Outfit::new(g) else { break };
            if looks::add_item(g, outfit, item) && outfit.stream(g) {
                held.push((item, outfit));
            } else {
                outfit.release(g);
            }
        }
    }

    /// Notes a look change made outside a try-on list, to record it once the game finishes it.
    fn expect_look_change(&self, g: &Game<'_>, label: &str) {
        if let Ok(me) = g.player() {
            if let (Ok(model), Ok(worn)) = (me.model(), me.worn_items(g)) {
                let revision = self.outfit_edit.get().revision;
                self.dressing.borrow_mut().expect(model.hash(), String::from(label), worn, revision);
            }
        }
    }

    /// Undoes the newest look change of the character you play (Redo can put it back).
    fn undo_look(&mut self, g: &Game<'_>) -> Result<()> {
        let me = g.player()?;
        let model = me.model()?.hash();
        let (items, label) = self.dressing.borrow().undo_target(model, 1)
            .ok_or(Error::Refused("there is nothing to undo for this character"))?;
        if self.outfit_edit.get().pending {
            return Err(Error::Refused("an appearance change is still loading"));
        }
        let after = self.try_on_committed(g);
        looks::quietly(&self.outfit_edit);
        looks::restore(g, items, self.outfit_edit.clone())?;
        let mut dressing = self.dressing.borrow_mut();
        dressing.undone(model, after);
        dressing.try_on = None;
        drop(dressing);
        self.wardrobe.set_committed(None);
        say(g, &alloc::format!("Undid: {label}"));
        Ok(())
    }

    /// Puts back the newest look change you undid.
    fn redo_look(&mut self, g: &Game<'_>) -> Result<()> {
        let me = g.player()?;
        let model = me.model()?.hash();
        let (items, label) = self.dressing.borrow().redo_target(model)
            .ok_or(Error::Refused("there is nothing to redo for this character"))?;
        if self.outfit_edit.get().pending {
            return Err(Error::Refused("an appearance change is still loading"));
        }
        looks::quietly(&self.outfit_edit);
        looks::restore(g, items, self.outfit_edit.clone())?;
        let mut dressing = self.dressing.borrow_mut();
        dressing.redone(model);
        dressing.try_on = None;
        drop(dressing);
        self.wardrobe.set_committed(None);
        say(g, &alloc::format!("Redid: {label}"));
        Ok(())
    }

    /// Tells the wardrobe what its Undo and Redo rows show, and updates them if open.
    fn update_look_undo(&mut self, g: &Game<'_>, menu: &mut Menu) {
        let model = g.player().and_then(|p| p.model()).map(|m| m.hash()).unwrap_or(0);
        let (last, count, undone, redo) = {
            let dressing = self.dressing.borrow();
            let steps = dressing.steps(model);
            (steps.last().map(|look| look.label.clone()), steps.len(),
                dressing.redo_target(model).map(|(_, label)| label), dressing.redo_count(model))
        };
        self.wardrobe.set_undo(last, count, undone, redo);
        if let Some(page) = menu.open_page_mut(WARDROBE) {
            let [undo, redo] = self.wardrobe.undo_rows();
            if page.rows.len() > 1 && (page.rows[0].detail != undo.detail || page.rows[1].detail != redo.detail) {
                page.rows[0] = undo;
                page.rows[1] = redo;
            }
        }
    }

    /// The weapon list's live showcase: once the highlight rests on a weapon it goes into your
    /// hands (given just for a look if you didn't have it); leaving the list takes back what was
    /// only lent and puts back what you held.
    fn drive_weapon_try(&mut self, g: &Game<'_>, menu: &Menu) {
        let on_list = menu.page().map(|p| p.id) == Some(WEAPON_LIST) && self.showcase.borrow_mut().styles(g)[0].on;
        let Ok(me) = g.player() else { return };
        let now = g.now_ms();
        let row = menu.page().map_or(0, Page::selected);
        let mut slot = self.weapon_try.borrow_mut();
        let Some(state) = slot.as_mut() else {
            if on_list && me.vehicle().is_ok_and(|v| v.is_none()) {
                *slot = Some(WeaponTry { original: me.weapon_in_hand().ok().flatten(), wanted: row, since: now, ..WeaponTry::default() });
            }
            return;
        };
        if !on_list {
            let state = slot.take().unwrap_or_default();
            drop(slot);
            end_weapon_try(g, state);
            return;
        }
        if row != state.wanted {
            state.wanted = row;
            state.since = now;
            state.moved = true;
        }
        if let Some(weapon) = state.select {
            if me.has_weapon(weapon).unwrap_or(false) {
                let _ = me.select_weapon(weapon);
                state.select = None;
            }
        }
        if state.moved && now.saturating_sub(state.since) >= 400 && state.shown != Some(row) {
            state.shown = Some(row);
            if let Some(model) = self.weapons.get(row) {
                let weapon = model.weapon;
                if model.group == "Unarmed" {
                    let _ = me.holster_weapon();
                } else if me.has_weapon(weapon).unwrap_or(false) {
                    let _ = me.select_weapon(weapon);
                } else if me.can_take_weapon(weapon).unwrap_or(true) {
                    let ammo = if model.group == "Throwables" { 1 } else { 0 };
                    if me.give_weapon(weapon, ammo).is_ok() {
                        state.lent.push(weapon);
                        state.select = Some(weapon);
                    }
                }
            }
        }
    }

    /// Points the showcase camera at what the open page changes: the part of the vehicle a slot
    /// sits on, the part of the body a wardrobe section dresses, or the weapon in your hands.
    fn drive_showcase(&mut self, g: &Game<'_>, menu: &Menu) {
        use showcase::{Body, Car, Focus};
        let enabled = !g.cutscene_active()
            && !DRIFT_MODE.load(core::sync::atomic::Ordering::Relaxed);
        let focus = match menu.page().map(|page| page.id) {
            _ if !enabled => Focus::None,
            Some(CUSTOM_SLOT) => self.custom_slots.get(self.custom_open)
                .map_or(Focus::Vehicle(Car::Whole), |slot| Focus::Vehicle(showcase::car_for(&slot.name))),
            Some(CUSTOM | CUSTOM_GROUP) => Focus::Vehicle(Car::Whole),
            // The camera settings show what they set, live.
            Some(CUSTOMIZE_CAMERA) => match self.camera_preview_kind(g, menu.page().map_or(0, Page::selected)) {
                0 => Focus::Player(Body::Full),
                _ => Focus::Vehicle(Car::Whole),
            },
            Some(id) if self.extras.is_underglow_page(id) => Focus::Vehicle(Car::Side),
            Some(id) => match self.wardrobe.showcase_section(id) {
                Some(section) => Focus::Player(showcase::body_for(section)),
                None if id == WEAPON_LIST => Focus::Player(Body::Weapon),
                None if self.tattoos.showcase(id) => Focus::Player(Body::Torso),
                None => Focus::None,
            },
            None => Focus::None,
        };
        let in_vehicle = g.player().is_ok_and(|p| p.vehicle().is_ok_and(|v| v.is_some()));
        let focus = match focus {
            Focus::Vehicle(_) if !in_vehicle => Focus::None,
            Focus::Player(_) if in_vehicle => Focus::None,
            other => other,
        };
        self.showcase.borrow_mut().show(g, focus);
        // Right stick left / right, or A / D, turns the character around in front of the camera.
        // On a page with a search field the letters type into it instead.
        let stick = zrox::controls::value(g, zrox::controls::LOOK_LR).abs() > 0.75;
        let typing = menu.page().is_some_and(|page| page.search.is_some());
        let keys = !typing && {
            use zrox::__private::rt::keys::{read_keyboard, Key, KeyState};
            let table = read_keyboard();
            table.is_down(Key::A) || table.is_down(Key::D)
        };
        let held = stick || keys;
        if held && !self.turn_held {
            self.showcase.borrow_mut().turn_around(g);
        }
        self.turn_held = held;
    }

    /// What the vehicle has fitted now in `slots`.
    fn current_fit(&self, g: &Game<'_>, slots: &[u32]) -> Result<garage::Fit> {
        self.with_custom_vehicle(g, |v| {
            let installed = v.custom_items()?;
            Ok(slots.iter().map(|&slot| {
                let items = self.custom_slots.iter().find(|s| s.slot == slot).map(|s| s.items.clone()).unwrap_or_default();
                (slot, garage::fitted_in(v, &installed, slot, &items))
            }).collect())
        })
    }

    /// Undoes the newest change on the vehicle being customized (Redo can fit it again).
    fn undo_custom(&self, g: &Game<'_>) -> Result<()> {
        let handle = self.custom_handle.ok_or(Error::Refused("open Customization in the vehicle first"))?;
        self.with_custom_vehicle(g, |_| Ok(()))?;
        let (target, label, slots) = {
            let garage = self.garage.borrow();
            let change = garage.steps(handle).last().ok_or(Error::Refused("there is nothing to undo on this vehicle"))?;
            (garage.undo_target(handle, 1), change.label.clone(), change.before.iter().map(|(slot, _)| *slot).collect::<Vec<_>>())
        };
        let after = self.current_fit(g, &slots)?;
        let garage = self.garage.clone();
        let refresh = self.custom_refresh.clone();
        garage::apply(g, handle, target, self.custom_pending.clone(), alloc::boxed::Box::new(move |g, ok| {
            refresh.set(true);
            if ok {
                garage.borrow_mut().undone(handle, after);
                say(g, &alloc::format!("Undid {label}"));
            } else {
                say(g, "The game didn't put every part back");
            }
        }))
    }

    /// Fits the newest change you undid on the vehicle again.
    fn redo_custom(&self, g: &Game<'_>) -> Result<()> {
        let handle = self.custom_handle.ok_or(Error::Refused("open Customization in the vehicle first"))?;
        self.with_custom_vehicle(g, |_| Ok(()))?;
        let (target, label) = self.garage.borrow().redo_target(handle)
            .ok_or(Error::Refused("there is nothing to redo on this vehicle"))?;
        let garage = self.garage.clone();
        let refresh = self.custom_refresh.clone();
        garage::apply(g, handle, target, self.custom_pending.clone(), alloc::boxed::Box::new(move |g, ok| {
            refresh.set(true);
            if ok {
                garage.borrow_mut().redone(handle);
                say(g, &alloc::format!("Redid {label}"));
            } else {
                say(g, "The game didn't fit every part again");
            }
        }))
    }

    /// Puts every slot back to the parts the vehicle had when it was first customized.
    fn restore_factory_parts(&self, g: &Game<'_>) -> Result<()> {
        let handle = self.custom_handle.ok_or(Error::Refused("open Customization in the vehicle first"))?;
        let factory = self.garage.borrow().factory_fit(handle);
        let before: garage::Fit = self.with_custom_vehicle(g, |v| {
            let installed = v.custom_items()?;
            Ok(self.custom_slots.iter().map(|s| (s.slot, garage::fitted_in(v, &installed, s.slot, &s.items)))
                .filter(|(slot, parts)| factory.iter().find(|(s, _)| s == slot).is_some_and(|(_, f)| f != parts))
                .collect())
        })?;
        if before.is_empty() {
            say(g, "This vehicle already has its factory parts");
            return Ok(());
        }
        let target: garage::Fit = factory.into_iter().filter(|(slot, _)| before.iter().any(|(s, _)| s == slot)).collect();
        let garage = self.garage.clone();
        let refresh = self.custom_refresh.clone();
        garage::apply(g, handle, target, self.custom_pending.clone(), alloc::boxed::Box::new(move |g, ok| {
            refresh.set(true);
            if ok {
                garage.borrow_mut().record(handle, garage::Change { label: String::from("Restore Factory Parts"), before });
                say(g, "Factory parts restored");
            } else {
                say(g, "The game didn't put every factory part back");
            }
        }))
    }

    /// The Saved characters page: every saved character by name.
    fn saved_chars_page(g: &Game<'_>) -> Page {
        let count = g.store().get("people").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
        let mut rows = alloc::vec![Row::action("Save My Current Look"), Row::action("Save The Person Nearest Me")];
        rows.extend((1..=count).map(|n| {
            let items = saved_person(g, n).map_or(0, |(_, l)| l.split(',').filter(|p| !p.is_empty()).count());
            Row::submenu(saved_person_name(g, n)).description(alloc::format!("Saved with {items} piece(s) of clothing, hair and body."))
        }));
        Page::new(SAVED_CHARS, "Saved Characters", rows)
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
    const CLEAR_RADII: [f32; 5] = [30.0, 60.0, 150.0, 300.0, 500.0];
    const CLEAR_TARGETS: [&'static str; 3] = ["Vehicles And Peds", "Vehicles Only", "Peds Only"];

    fn clear_area_selection(&self) -> (usize, usize) {
        self.clear_area_options.get().unwrap_or((1, 0))
    }

    fn clear_area_now(g: &Game<'_>, (radius, target): (usize, usize)) -> Result<(u32, u32)> {
        g.clear_area_filtered(Self::CLEAR_RADII[radius], target != 2, target != 1)
    }

    fn clear_area_page(&self) -> Page {
        let (radius, target) = self.clear_area_selection();
        Page::new(CLEAR_AREA_OPTIONS, "Clear Area", alloc::vec![
            Row::action("Clear Now").description("Removes nearby ambient entities. Leaves mission entities and your current vehicle alone."),
            Row::action("Clear Radius").detail(alloc::format!("{} m", Self::CLEAR_RADII[radius])),
            Row::action("Clear What").detail(Self::CLEAR_TARGETS[target]),
            Row::toggle("Keep Area Clear", self.keep_area_clear.is_some()).description("Repeats this cleanup as you move."),
        ])
    }

    /// The world page, showing what is on now.
    fn world_page(&self, g: &Game<'_>) -> Page {
        let held = g.held_weather();
        let weather = if held.is_none() { "Natural" } else {
            g.weather_types().into_iter().find(|&(hash, name)| Some(hash) == held && !name.is_empty())
                .map_or("Held", |(_, name)| name)
        };
        // In row order (the extras module puts its rows in at 1 and 4).
        let mut rows = alloc::vec![Row::submenu("Weather").detail(weather).description("Sunny, rain, storms, fog and every other weather.")];
        rows.push(Row::submenu("Clear Area").description("Choose what to clear, the radius, and whether to repeat."));
        rows.push(
            Row::toggle("Clear Ambient Traffic & Peds", self.no_npcs)
                .description("No traffic, no parked cars, and the people around you keep being removed."),
        );
        rows.push(Row::submenu("City Controls").description("Pedestrian density, date, trains, boats and ambient patrols."));
        rows.push(Row::submenu("NPCs"));
        extras::with_rows(Page::new(WORLD, "World", rows))
    }

    fn missions_page(&self) -> Page {
        Page::new(MISSIONS, "Missions", alloc::vec![
            Row::action("Skip Cutscene"),
            Row::action("Skip Mission"),
            Row::toggle("Skip Checkpoint On Fail", self.skip_checkpoint),
            city::auto_skip_row(),
            Row::action("Check For Active Cutscenes"),
            Row::action("Fail Active Mission")
                .description("Downs your character during a running story mission so the game can show its fail screen."),
        ])
    }
}

impl MenuHandler for TrainerMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        self.position_preview = None;
        CLEAN_RECORDING.store(false, core::sync::atomic::Ordering::Relaxed);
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
                Row::submenu("World").description("Weather, time, game speed, gravity, traffic, city controls and chaos."),
                extras::main_rows()[1].clone(),
                Row::submenu("Camera").description("Drift mode, the free camera and camera views."),
                Row::submenu("Graphics").description("Screen filters, night and thermal vision, detail distance."),
                Row::submenu("Menu Settings").description("Theme, colors, opacity, size, and position."),
                Row::submenu("Progression"),
                Row::submenu("Quick Access").description("Search, favorites, recent actions, profiles, player tools, and Script Hook status."),
                Row::submenu("More Features").description("Props, HUD readouts and the entity overlay."),
                Row::action("Unload VITrainer")
                    .description("Switches everything off and stops the trainer. Run VITrainer.exe again to load a new version."),
            ],
        ))
    }

    fn refresh(&mut self, g: &Game<'_>, menu: &mut Menu) {
        self.header_brand.borrow_mut().refresh(g);

        self.extras.refresh_underglow(g, menu);
        self.extras.refresh_world_values(g, menu);
        self.camera_effects.refresh(menu);
        if let Some(row) = menu.open_page_mut(CAMERA).and_then(|page| page.rows.get_mut(CAMERA_EFFECTS)) {
            let detail = self.camera_effects.detail();
            if row.detail != detail {
                row.detail = detail.into();
            }
        }
        if let Some(page) = menu.open_page_mut(progression::PAGE) {
            let detail = if cosmetic_unlocks::active() { "Applying" } else { "" };
            if page.rows[0].detail != detail {
                page.rows[0].detail = detail.into();
            }
        }
        let showing_vehicle = menu.page().is_some_and(|p| matches!(p.id, SPAWN | SPAWN_VARIANTS));
        let showing_item = menu.page().is_some_and(|p| matches!(p.id, WEAPON_LIST | WARDROBE_LIST | WARDROBE_ITEM | CUSTOM_SLOT)
            || presets::shows_weapons(p.id));
        if showing_vehicle || showing_item || self.showroom.borrow().is_active() {
            // Weapons get the game's picture of them; clothing the game's colour swatch of the
            // style; body paint a chip of the colour the car shows.
            let item_picture = match menu.page() {
                Some(page) if page.id == WEAPON_LIST => self.weapons.get(page.selected()).cloned()
                    .and_then(|w| self.pictures.weapon(g, w.weapon.hash()).map(|p| (p, w.label()))),
                Some(page) if page.id == WARDROBE_LIST => self.wardrobe.row_item(page.selected()).cloned()
                    .and_then(|entry| self.garment_picture(g, &entry)),
                Some(page) if page.id == WARDROBE_ITEM => self.wardrobe.choice().cloned()
                    .and_then(|entry| self.garment_picture(g, &entry)),
                Some(page) if page.id == CUSTOM_SLOT => self.paint_picture(g, page.selected()),
                // Build A Loadout: the weapon highlighted, or in the highlighted slot.
                Some(page) if presets::shows_weapons(page.id) => self.presets.highlighted_weapon(page.id, page.selected()).cloned()
                    .and_then(|w| self.pictures.weapon(g, w.weapon.hash()).map(|p| (p, w.label()))),
                _ => None,
            };
            if let Some(page) = menu.page_mut() {
                let selected = page.selected();
                let selection = if showing_vehicle && g.store().get_bool("spawn.showroom").unwrap_or(true) {
                    if page.id == SPAWN_VARIANTS {
                        self.open_variants.get(selected).map(|(model, name, variant)| {
                            let image = variant.and_then(|variant| Model::from_asset_name(variant.asset)).unwrap_or(*model);
                            (showroom::Picture::vehicle(image), name.as_str())
                        })
                    } else {
                        self.listed.get(selected).zip(page.rows.get(selected))
                            .map(|(&model, row)| (showroom::Picture::vehicle(model), row.label.as_str()))
                    }
                } else {
                    item_picture.as_ref().map(|(picture, label)| (*picture, label.as_str()))
                };
                page.preview = self.showroom.borrow_mut().refresh(g, selection);
            }
        }
        self.quick.refresh(g, menu);
        self.jiggle.refresh(menu);
        self.drive_custom_preview(g, menu);
        self.drive_try_on(g, menu);
        self.drive_weapon_try(g, menu);
        {
            let status = self.outfit_edit.get();
            let worn = || g.player().ok().and_then(|p| p.worn_items(g).ok());
            self.dressing.borrow_mut().settle(status.revision, status.pending, worn);
        }
        self.update_look_undo(g, menu);
        self.drive_showcase(g, menu);
        if self.custom_refresh.replace(false) {
            if let Some(page) = menu.open_page_mut(CUSTOM_SLOT) {
                page.set_rows(self.custom_slot_page(g).rows);
            }
            if !self.custom_pending.get() {
                if let Some(page) = menu.open_page_mut(CUSTOM_GROUP) {
                    page.set_rows(self.custom_group_page(g, self.custom_group_open).rows);
                }
                if let Some(page) = menu.open_page_mut(CUSTOM) {
                    page.set_rows(self.custom_page(g).rows);
                }
            }
        }
        if self.position_preview.is_some() && menu.page().map(|p| p.id) != Some(MENU_POSITION_CUSTOM) {
            self.position_preview = None;
            g.set_menu_style(&style_spec(g));
        }
        let status = self.outfit_edit.get();
        if status.revision != self.outfit_revision {
            self.outfit_revision = status.revision;
            self.wardrobe.refresh(g, menu, status.pending);
            if !status.pending { self.tattoos.refresh(g, menu); }
        }
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        let save = matches!(event, Event::Selected { .. } | Event::Toggled { .. } | Event::Adjust { .. } | Event::Closed);
        let toggle = matches!(event, Event::Toggled { .. });
        let close = matches!(event, Event::Closed);
        self.dispatch_event(g, menu, event)?;
        if toggle {
            extras::save_switches(g)?;
        }
        if save {
            quick::autosave_profile(g)?;
        }
        if close {
            g.store().save()?;
        }
        Ok(())
    }
}

impl TrainerMenu {
    fn dispatch_event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        if self.camera_effects.event(g, menu, &event)? {
            return Ok(());
        }

        if wind::event(g, menu, &event)? {
            return Ok(());
        }
        match self.city.event(g, menu, &event)
            .and_then(|handled| if handled { Ok(true) } else { self.props.event(g, menu, &event) })
            .and_then(|handled| if handled { Ok(true) } else { self.hud.event(g, menu, &event) })
            .and_then(|handled| if handled { Ok(true) } else { self.overlay.event(g, menu, &event) })
            .and_then(|handled| if handled { Ok(true) } else { self.jiggle.event(g, menu, &event) })
        {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => {
                say(g, &alloc::format!("{error}"));
                return Ok(());
            }
        }
        match self.quick.event(g, menu, &event) {
            Ok(quick::Outcome::OpenMain(row)) => return self.dispatch_event(g, menu, Event::Selected { page: MAIN, row }),
            Ok(quick::Outcome::OpenMissions) => {
                menu.push(self.missions_page());
                return Ok(());
            }
            Ok(quick::Outcome::ProfileLoaded(full)) => {
                if full {
                    extras::restore_settings(g);
                    self.jiggle.load(g);
                    self.camera_effects.load(g);
                    let _ = g.set_nitrous_tint(g.store().get_bool(NITROUS_TINT_KEY).unwrap_or(false));
                    g.set_run_in_scripts(g.store().get_bool("in_scripts").unwrap_or(true));
                    use core::sync::atomic::Ordering::Relaxed;
                    NO_COSMETIC.store(g.store().get_bool("veh_no_cosmetic").unwrap_or(false), Relaxed);
                    apply_cosmetic_protection(g, &self.cosmetic_damage);
                    DELETE_PREVIOUS.store(g.store().get_bool("spawn_delete_previous").unwrap_or(true), Relaxed);
                    load_vehicle_switches(g);
                    DRIFT_MODE.store(g.store().get_bool("veh_drift").unwrap_or(false), Relaxed);
                    load_drift_settings(g);
                    restore_player_preferences(g, true);
                }
                return Ok(());
            }
            Ok(quick::Outcome::Handled) => return Ok(()),
            Ok(quick::Outcome::Unhandled) => {}
            Err(error) => {
                say(g, &alloc::format!("{error}"));
                return Ok(());
            }
        }
        if let Event::Adjust { page: WARDROBE_ITEM, right } = event {
            if self.wardrobe.choice().is_some_and(wardrobe::Entry::is_hairstyle) {
                if !self.outfit_edit.get().pending {
                    if let Some(color) = self.wardrobe.cycle_hair_color(g, right) {
                        let label = alloc::format!("Hair color: {}", color.label);
                        self.ask_keep(g, dressing::Keep::Wear(color, label), None);
                    }
                }
                return Ok(());
            }
        }
        if self.presets.event(g, menu, &event, &self.outfit_edit)? {
            return Ok(());
        }
        if matches!(event, Event::Selected { page: tattoos::STUDIO, row: 0 }) {
            self.expect_look_change(g, "Removed all tattoos");
        }
        if self.tattoos.event(g, menu, &event, &self.outfit_edit)? {
            return Ok(());
        }
        if self.wardrobe.event(g, menu, &event, self.outfit_edit.get().pending)? {
            // A style picked on an item page is tried on (and kept with Wear) by the try-on.
            let _ = self.wardrobe.take_preview();
            return Ok(());
        }
        if self.extras.event(g, menu, &event)? {
            return Ok(());
        }
        self.event_own(g, menu, event)
    }
}

impl TrainerMenu {
    fn weapon_rows(&mut self, g: &Game<'_>, query: &str) -> Vec<Row> {
        self.weapons = catalog::search_weapons(&self.weapon_models, query)
            .into_iter()
            .filter(|w| self.weapon_group.as_ref().is_none_or(|group| weapon_category(w) == *group))
            .cloned()
            .collect();
        if self.weapons.is_empty() {
            return alloc::vec![Row::action("No Matching Weapons")];
        }
        let hand = g.player().and_then(|player| player.weapon_in_hand());
        self.weapons.iter().map(|w| {
            let description = match w.group.as_str() {
                "Melee" => "Adds this weapon to your inventory and draws it.",
                "Unarmed" => "Puts your weapon away.",
                _ => "Gives you this weapon with ammo.",
            };
            let detail = match hand {
                Ok(None) if w.group == "Unarmed" => "Active",
                Ok(Some(weapon)) if w.weapon == weapon => "In Hand",
                _ => &w.group,
            };
            Row::action(w.label()).detail(detail).description(description)
        }).collect()
    }

    fn event_own(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        let on_off = |on: bool| if on { "on" } else { "off" };
        match event {
            Event::Selected { page: MAIN, row: MAIN_QUICK } => menu.push(quick::Quick::page()),
            Event::Selected { page: MAIN, row: MAIN_MORE } => menu.push(city::City::tools_page()),
            Event::Selected { page: city::TOOLS, row: 0 } => menu.push(self.props.page(g)),
            Event::Selected { page: city::TOOLS, row: 1 } => menu.push(self.hud.page(g)),
            Event::Selected { page: city::TOOLS, row: 2 } => menu.push(self.overlay.page()),
            Event::Selected { page: shop_capture::PAGE, row } => shop_capture::handle(g, menu, row)?,
            Event::Toggled { page: MISSIONS, row: 3, on } => self.city.set_auto_skip(g, on),
            Event::Selected { page: MISSIONS, row: 4 } => city::playing_cutscenes(g),
            Event::Selected { page: MISSIONS, row: 5 } => {
                if !g.script(0xB63F_E7D7).is_some_and(|script| script.is_running()) {
                    return Err(Error::Refused("no running story mission controller"));
                }
                g.player()?.kill()?;
                say(g, "Waiting For The Game's Mission Fail Screen");
            }
            Event::Selected { page: VEHICLE, row: VEHICLE_SPAWN } => {
                if self.vehicles.is_empty() {
                    self.vehicles = vehicle_models(g);
                }
                self.index_vehicle_variants();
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
                    Row::toggle("Delete Previous Vehicle", DELETE_PREVIOUS.load(core::sync::atomic::Ordering::Relaxed))
                        .description("Keeps only the latest trainer spawn and protects the vehicle you are using."),
                    Row::submenu("Saved vehicles").description("Save the vehicle you're in, with its paint and parts, and spawn it again any time."),
                    Row::submenu("Search all vehicles")
                        .detail(alloc::format!("{}", self.vehicles.len()))
                        .description("Every vehicle, by name: type to search."),
                    Row::submenu("Spawn Options"),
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
            Event::Selected { page: SPAWN_CATS, row: 3 } => menu.push(spawner::page(g)),
            Event::Selected { page: SPAWN_CATS, row } if row >= 2 => {
                self.spawn_filter = if row == 2 { None } else { self.spawn_cats.get(row - 4).copied() };
                let title = self.spawn_filter.map_or("All vehicles", |c| SPAWN_CATEGORIES[c].0);
                let rows = self.list("");
                menu.push(Page::new(SPAWN, title, rows).with_search());
            }
            Event::Toggled { page: spawner::PAGE, row: 0, on } => g.store().set("spawn_inside", on)?,
            Event::Selected { page: spawner::PAGE, row: 1 } => {
                spawner::next_limit(g)?;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(spawner::page(g).rows);
                }
            }
            Event::Selected { page: spawner::PAGE, row: 2 } => {
                let count = spawner::trim(g, None, true)?;
                say(g, &alloc::format!("Removed {count} trainer-spawned vehicles"));
            }
            Event::Selected { page: spawner::PAGE, row: 3 } => {
                g.store().set("spawn.on_road", !spawner::on_road(g))?;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(spawner::page(g).rows);
                }
            }
            Event::Toggled { page: spawner::PAGE, row: 4, on } => g.store().set("spawn.showroom", on)?,
            Event::Toggled { page: spawner::PAGE, row: 5, on } => {
                g.store().set("spawn.yours", on)?;
                say(g, &alloc::format!("Spawned vehicles stay yours: {}", if on { "on" } else { "off" }));
            }
            Event::Selected { page: MAIN, row: MAIN_PLAYER } => menu.push(self.player_page(g)?),
            Event::Selected { page: MAIN, row: MAIN_VEHICLE } => menu.push(self.vehicle_page(g)),
            Event::Selected { page: MAIN, row: MAIN_WEAPONS } => {
                let me = g.player()?;
                self.weapon_models = g
                    .weapons()
                    .into_iter()
                    .filter(|w| me.can_take_weapon(w.weapon).unwrap_or(false) || me.has_weapon(w.weapon).unwrap_or(false))
                    .collect();
                // The categories that have weapons, A-Z (the weapons in each are A-Z too).
                self.weapon_groups.clear();
                for w in &self.weapon_models {
                    let c = weapon_category(w);
                    if !self.weapon_groups.contains(&c) {
                        self.weapon_groups.push(c);
                    }
                }
                self.weapon_groups.sort_by(|a, b| garage::natural_cmp(a, b));
                let mut rows = alloc::vec![extras::weapon_tools_row(), Row::submenu("Saved Weapon Loadouts"), Row::submenu("Attachments")];
                for c in &self.weapon_groups {
                    let n = self.weapon_models.iter().filter(|w| weapon_category(w) == *c).count();
                    rows.push(Row::submenu(c.clone()).detail(alloc::format!("{n}")));
                }
                rows.push(Row::submenu("All weapons").detail(alloc::format!("{}", self.weapon_models.len())));
                menu.push(Page::new(WEAPONS, "Weapons", rows));
            }
            Event::Selected { page: WEAPONS, row: 1 } => menu.push(presets::loadouts_page(g)),
            Event::Selected { page: WEAPONS, row: 2 } => menu.push(self.presets.attachments(g)),
            Event::Selected { page: WEAPONS, row } if row >= 3 => {
                self.weapon_group = self.weapon_groups.get(row - 3).cloned();
                let title = self.weapon_group.clone().unwrap_or_else(|| String::from("All Weapons"));
                menu.push(Page::new(WEAPON_LIST, title, self.weapon_rows(g, "")).with_search());
            }
            Event::Search { page: WEAPON_LIST, text } => {
                if let Some(page) = menu.page_mut() {
                    page.set_rows(self.weapon_rows(g, &text));
                }
            }
            Event::Selected { page: MAIN, row: MAIN_WORLD } => menu.push(self.world_page(g)),
            Event::Selected { page: WORLD, row: WORLD_CITY } => menu.push(city::City::world_page()),
            Event::Selected { page: WORLD, row: WORLD_NPC_CLOTHING } => menu.push(self.npc_clothes.page()),
            Event::Toggled { page: npc_clothes::PAGE, row, on } => {
                self.npc_clothes.toggle(g, row, on, self.outfit_edit.clone());
            }
            Event::Selected { page: VEHICLE, row: VEHICLE_UTILITIES } => menu.push(city::City::vehicles_page()),
            Event::Selected { page: MAIN, row: MAIN_CAMERA } => menu.push(self.camera_page(g)),
            Event::Selected { page: MAIN, row: MAIN_GRAPHICS } => menu.push(Self::graphics_page()),

            Event::Selected { page: GRAPHICS, row: GRAPHICS_DEFAULT_FILTERS } => menu.push(Self::default_filters_page(g)),
            Event::Toggled { page: DEFAULT_FILTERS, row: 0, on } => {
                g.set_top_glare(on)?;
                g.store().set(GLARE_TOP_OFF_KEY, !on)?;
                say(g, &alloc::format!("Bright Sun / Overhead Glare Vignette: {}", on_off(on)));
            }
            Event::Toggled { page: DEFAULT_FILTERS, row: 1, on } => {
                g.set_fast_vignette(on).map_err(|_| Error::Refused("the game has no fast-driving vignette loaded yet"))?;
                g.store().set(FAST_VIGNETTE_OFF_KEY, !on)?;
                say(g, &alloc::format!("High-Speed / Fast Driving Vignette: {}", on_off(on)));
            }
            Event::Toggled { page: DEFAULT_FILTERS, row: 2, on } => {
                if let Err(error) = g.set_nitrous_tint(on) {
                    if let Some(page) = menu.page_mut() {
                        refill(page, Self::default_filters_page(g));
                    }
                    return Err(error);
                }
                g.store().set(NITROUS_TINT_KEY, on)?;
                say(g, &alloc::format!("Nitrous Blue Tint: {}", on_off(on)));
            }
            Event::Selected { page: CAMERA, row: CAMERA_DRIFT_SETTINGS } => menu.push(Self::drift_settings_page()),
            Event::Selected { page: CAMERA, row: CAMERA_EFFECTS } => menu.push(self.camera_effects.page("")),
            Event::Selected { page: CAMERA, row: CAMERA_SHOWCASE } => {
                self.camera_kinds = [true, true];
                menu.push(self.customize_camera_page(g));
            }
            Event::Selected { page: WARDROBE, row: 2 } => {
                self.camera_kinds = [true, false];
                menu.push(self.customize_camera_page(g));
            }
            Event::Selected { page: CUSTOM, row: CUSTOM_CAMERA } => {
                self.camera_kinds = [false, true];
                menu.push(self.customize_camera_page(g));
            }
            Event::Toggled { page: CUSTOMIZE_CAMERA, row, on } => {
                let (which, orbit) = match camera_rows(self.camera_kinds).get(row) {
                    Some(&CamRow::On(which)) => (which, false),
                    Some(&CamRow::Orbit(which)) => (which, true),
                    _ => return Ok(()),
                };
                let mut style = self.showcase.borrow_mut().styles(g)[which];
                if orbit {
                    style.orbit = on;
                } else {
                    style.on = on;
                }
                self.showcase.borrow_mut().set_style(g, which, style);
                if !on && !orbit {
                    self.showcase.borrow_mut().release(g);
                }
                let rows = self.customize_camera_page(g).rows;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
            }
            Event::Adjust { page: CUSTOMIZE_CAMERA, right } => {
                let Some(row) = menu.page().map(Page::selected) else { return Ok(()) };
                let Some(&CamRow::Slider(which, slider)) = camera_rows(self.camera_kinds).get(row) else { return Ok(()) };
                let mut style = self.showcase.borrow_mut().styles(g)[which];
                let field = match slider {
                    CamSlider::Sway => &mut style.sway,
                    CamSlider::Speed => &mut style.speed,
                    CamSlider::Distance => &mut style.distance,
                    CamSlider::Height => &mut style.height,
                };
                *field = if right { field.saturating_add(5).min(100) } else { field.saturating_sub(5) };
                self.showcase.borrow_mut().set_style(g, which, style);
                let rows = self.customize_camera_page(g).rows;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
            }
            Event::Selected { page: CUSTOMIZE_CAMERA, row } if camera_rows(self.camera_kinds).get(row) == Some(&CamRow::Reset) => {
                let kinds = self.camera_kinds;
                let mut showcase = self.showcase.borrow_mut();
                if kinds[0] {
                    showcase.set_style(g, 0, showcase::Style::CHARACTER);
                }
                if kinds[1] {
                    showcase.set_style(g, 1, showcase::Style::VEHICLE);
                }
                drop(showcase);
                let rows = self.customize_camera_page(g).rows;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
                say(g, "Customization camera reset");
            }
            Event::Selected { page: DRIFT_SETTINGS, row } if row == DRIFT_FIELDS.len() => {
                for (i, f) in DRIFT_FIELDS.iter().enumerate() {
                    let _ = g.store().remove(&alloc::format!("drift.{}", f.key));
                    set_drift(i, f.default);
                }
                say(g, "Drift mode settings reset");
                if let Some(p) = menu.page_mut() {
                    refill(p, Self::drift_settings_page());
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
                        refill(p, Self::drift_pick_page(i));
                    }
                }
            }
            Event::Selected { page: MAIN, row: MAIN_UNLOAD } => {
                say(g, "VITrainer unloaded");
                g.unload_mod();
            }
            Event::Selected { page: WORLD, row: WORLD_CLEAR } => menu.push(self.clear_area_page()),
            Event::Selected { page: CLEAR_AREA_OPTIONS, row: 0 } => {
                let (vehicles, people) = Self::clear_area_now(g, self.clear_area_selection())?;
                say(g, &alloc::format!("Cleared {vehicles} vehicles and {people} people"));
            }
            Event::Selected { page: CLEAR_AREA_OPTIONS, row: row @ 1..=2 } => {
                let (radius, target) = self.clear_area_selection();
                let selection = if row == 1 {
                    ((radius + 1) % Self::CLEAR_RADII.len(), target)
                } else {
                    (radius, (target + 1) % Self::CLEAR_TARGETS.len())
                };
                self.clear_area_options.set(Some(selection));
                if let Some(page) = menu.page_mut() {
                    page.set_rows(self.clear_area_page().rows);
                }
            }
            Event::Toggled { page: CLEAR_AREA_OPTIONS, row: 3, on } => {
                if let Some(task) = self.keep_area_clear.take() {
                    g.cancel(task);
                }
                if on {
                    let selection = self.clear_area_options.clone();
                    self.keep_area_clear = Some(g.every(750, move |g| {
                        if g.player().is_ok() {
                            Self::clear_area_now(g, selection.get().unwrap_or((1, 0)))?;
                        }
                        Ok(Flow::Continue)
                    }));
                }
            }
            Event::Toggled { page: WORLD, row: WORLD_NO_NPCS, on } => {
                if let Some(id) = self.no_npcs_task.take() {
                    g.cancel(id);
                }
                self.no_npcs = on;
                let density = if on { Some(0.0) } else { None };
                extras::suppress_ambient_traffic(g, on)?;
                g.set_parked_vehicle_density(density)?;
                if on {
                    let _ = g.clear_area(NO_NPCS_RADIUS);
                    self.no_npcs_task = Some(g.every(250, |g| {
                        let _ = g.set_parked_vehicle_density(Some(0.0));
                        let _ = g.clear_area(NO_NPCS_RADIUS);
                        Ok(Flow::Continue)
                    }));
                }
                say(g, &alloc::format!("Clear ambient traffic & peds {}", on_off(on)));
            }
            Event::Selected { page: MISSIONS, row: MISSION_SKIP_MISSION } => {
                if g.skip_mission()? {
                    say(g, "Skipping mission...");
                } else {
                    say(g, "No active mission to skip");
                }
            }
            Event::Toggled { page: MISSIONS, row: MISSION_SKIP_CHECKPOINT, on } => {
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
            Event::Selected { page: MISSIONS, row: MISSION_SKIP_CUTSCENE } => {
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
                let mut rows = alloc::vec![Row::action("Natural")
                    .detail(if held.is_none() { "Current" } else { "" }).description("The weather changes by itself.")];
                rows.extend(types.iter().map(|&(h, name)| {
                    let label = if name.is_empty() { alloc::format!("{h:#010x}") } else { name.into() };
                    Row::action(label).detail(if held == Some(h) { "Current" } else { "" })
                }));
                menu.push(Page::new(WEATHER, "Weather", rows));
            }
            Event::Selected { page: WEATHER, row: 0 } => {
                g.clear_weather();
                if let Some(page) = menu.page_mut() {
                    for (index, entry) in page.rows.iter_mut().enumerate() {
                        entry.detail = if index == 0 { "Current".into() } else { String::new() };
                    }
                }
                if let Some(page) = menu.open_page_mut(WORLD) {
                    page.rows[WORLD_WEATHER].detail = "Natural".into();
                }
                say(g, "Weather: natural");
            }
            Event::Selected { page: WEATHER, row } => {
                if let Some(&h) = self.weathers.get(row - 1) {
                    g.set_weather(h)?;
                    let name = if let Some(page) = menu.page_mut() {
                        for (index, entry) in page.rows.iter_mut().enumerate() {
                            entry.detail = if index == row { "Current".into() } else { String::new() };
                        }
                        page.rows[row].label.clone()
                    } else { String::new() };
                    if let Some(page) = menu.open_page_mut(WORLD) {
                        page.rows[WORLD_WEATHER].detail = name.clone();
                    }
                    say(g, &alloc::format!("Weather: {name}"));
                }
            }
            Event::Selected { page: WEAPON_LIST, row } => {
                if let Some(w) = self.weapons.get(row) {
                    let me = g.player()?;
                    let name = w.label();
                    let weapon = w.weapon;
                    // Chosen: it stays, and stays in your hands after the list.
                    if let Some(state) = self.weapon_try.borrow_mut().as_mut() {
                        state.lent.retain(|&lent| lent != weapon);
                        state.original = (w.group != "Unarmed").then_some(weapon);
                    }
                    match w.group.as_str() {
                        "Unarmed" => {
                            me.holster_weapon()?;
                            say(g, "Weapon put away");
                        }
                        "Melee" => {
                            let ready = move |g: &Game<'_>| g.player().is_ok_and(|p| p.has_weapon(weapon).unwrap_or(false));
                            if ready(g) {
                                me.select_weapon(weapon)?;
                                say(g, &name);
                            } else {
                                me.give_weapon(weapon, 0).inspect_err(|e| zrox::log!("giving melee weapon {weapon}: {e}"))?;
                                g.when(6000, ready, move |g, added| {
                                    say(g, &if added { alloc::format!("Added {name}") } else { alloc::format!("The inventory didn't add {name}") });
                                    Ok(())
                                });
                            }
                        }
                        _ => {
                            me.give_weapon(weapon, MENU_AMMO)?;
                            say(g, &alloc::format!("{name}: {MENU_AMMO} rounds"));
                        }
                    }
                }
            }
            Event::Selected { page: VEHICLE, row: VEHICLE_CUSTOM } => {
                self.load_custom(g)?;
                menu.push(self.custom_page(g));
            }
            Event::Selected { page: CUSTOM, row: CUSTOM_UNDO } => self.undo_custom(g)?,
            Event::Selected { page: CUSTOM, row: CUSTOM_REDO } => self.redo_custom(g)?,
            Event::Selected { page: CUSTOM, row: CUSTOM_RESTORE } => {
                self.restore_factory_parts(g)?;
            }
            Event::Selected { page: CUSTOM, row: CUSTOM_TINT } => {
                self.with_custom_vehicle(g, |_| Ok(()))?;
                let index = self.custom_slots.iter().position(|slot| slot.group == 3 && slot.name.starts_with("Window Tint"))
                    .ok_or(Error::Refused("this vehicle has no supported window tint options"))?;
                let page = self.open_custom_slot(g, index);
                menu.push(page);
            }
            Event::Selected { page: CUSTOM, row: CUSTOM_NEON } => {
                self.with_custom_vehicle(g, |_| Ok(()))?;
                self.extras.open_underglow(g, menu)?;
            }
            Event::Selected { page: CUSTOM, row: CUSTOM_PLATE } if self.custom_has_plate => {
                let (handle, initial) = self.with_custom_vehicle(g, |vehicle| {
                    Ok((vehicle.handle()?, vehicle.license_plate()?.unwrap_or_default()))
                })?;
                g.ask_text("Edit License Plate", &initial, move |g, value| {
                    if let Some(text) = value {
                        let v = g.vehicle_from_handle(handle).ok_or(Error::Refused("the vehicle is no longer available"))?;
                        match v.set_license_plate(&text) {
                            Ok(()) => say(g, "License plate updated"),
                            Err(error) => say(g, &alloc::format!("License plate: {error}")),
                        }
                    }
                    Ok(())
                })?;
                menu.close();
            }
            Event::Selected { page: CUSTOM, row } if self.custom_has_plate && row == CUSTOM_PLATE + 1 => {
                self.with_custom_vehicle(g, |vehicle| vehicle.randomize_license_plate())?;
                let refreshed = self.custom_page(g);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(refreshed.rows);
                }
            }
            Event::Selected { page: CUSTOM, row } => {
                self.with_custom_vehicle(g, |_| Ok(()))?;
                let first_group = if self.custom_has_plate { CUSTOM_PLATE + 2 } else { CUSTOM_PLATE };
                if let Some(&group) = row.checked_sub(first_group).and_then(|index| self.custom_groups.get(index)) {
                    self.custom_group_open = group;
                    menu.push(self.custom_group_page(g, group));
                }
            }
            Event::Selected { page: CUSTOM_GROUP, row } => {
                self.with_custom_vehicle(g, |_| Ok(()))?;
                if let Some((index, _)) = self.custom_slots.iter().enumerate()
                    .filter(|(_, slot)| slot.group == self.custom_group_open).nth(row)
                {
                    let page = self.open_custom_slot(g, index);
                    menu.push(page);
                }
            }
            Event::Selected { page: CUSTOM_SLOT, row } => {
                self.with_custom_vehicle(g, |_| Ok(()))?;
                let label = self.custom_row_label(row);
                if let Some(preview) = self.garage.borrow_mut().preview.as_mut() {
                    preview.choose = Some((row, label));
                }
                if self.custom_slots.get(self.custom_open).is_some_and(|s| s.group == 2) {
                    self.extras.stop_rainbow_paint();
                }
            }
            Event::Adjust { page: CUSTOM_SLOT, right } => {
                let Some(row) = menu.page().map(Page::selected) else { return Ok(()) };
                let Some(option) = row.checked_sub(1).and_then(|i| self.custom_options.get_mut(i)).filter(|o| o.parts.len() > 1) else {
                    return Ok(());
                };
                let n = option.parts.len();
                option.chosen = (option.chosen + if right { 1 } else { n - 1 }) % n;
                if let Some(preview) = self.garage.borrow_mut().preview.as_mut() {
                    // Show the new style at once.
                    preview.moved = true;
                    preview.since = 0;
                    if preview.shown == Some(row) {
                        preview.shown = None;
                    }
                }
                let rows = self.custom_slot_page(g).rows;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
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
                    refill(p, Self::cars_page(g));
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
                            Row::action("Rename"),
                            Row::action("Overwrite").description("Saves the vehicle you're in over this one: its model, configuration, paint, parts and tint."),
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
                    presets::rename(g, menu, alloc::format!("car.{}.name", self.car_selected), name)?;
                }
            }
            Event::Selected { page: CAR_PICK, row: 2 } => {
                let n = self.car_selected;
                if let Some((old_name, old_model, _)) = saved_car(g, n) {
                    let me = g.player()?;
                    let v = me.vehicle()?.ok_or(Error::Refused("get in the vehicle you want to save over it first"))?;
                    let model = v.model()?;
                    let look = CarLook::of(&v);
                    // A name the trainer gave (the model's, maybe numbered) follows the new vehicle;
                    // a name you gave stays.
                    let old_base = self.vehicle_name(g, old_model);
                    let given = old_name == old_base || (old_name.starts_with(&alloc::format!("{old_base} (")) && old_name.ends_with(')'));
                    let name = if given {
                        let base = self.vehicle_name(g, model);
                        let same = (1..=car_count(g)).filter(|&k| k != n && saved_car(g, k).is_some_and(|(_, m, _)| m == model)).count();
                        if same == 0 { base } else { alloc::format!("{base} ({})", same + 1) }
                    } else {
                        old_name.clone()
                    };
                    g.store().set(&alloc::format!("car.{n}"), alloc::format!("{:016x}|{}", model.hash(), look.encode()))?;
                    g.store().set(&alloc::format!("car.{n}.name"), &name)?;
                    zrox::log!("saved vehicle {n} overwritten: {name}, model {:016x}, {} items", model.hash(), look.items.len());
                    say(g, &alloc::format!("Overwrote {old_name} with {name}"));
                    if let Some(p) = menu.page_mut() {
                        p.title = name;
                    }
                    if let Some(p) = menu.open_page_mut(CARS) {
                        refill(p, Self::cars_page(g));
                    }
                }
            }
            Event::Selected { page: CAR_PICK, row: 3 } => {
                if let Some((name, _, _)) = saved_car(g, self.car_selected) {
                    delete_car(g, self.car_selected)?;
                    say(g, &alloc::format!("Deleted {name}"));
                    menu.pop();
                    if let Some(p) = menu.page_mut() {
                        refill(p, Self::cars_page(g));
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
                        (_, true, true) => "Tracker signal blocked. The mounted tracker is protected.",
                        (_, false, true) => "The game would not remove this mounted tracker",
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
                VEH_POWER.store(on, core::sync::atomic::Ordering::Relaxed);
                g.store().set("veh_more_power", on)?;
                // The watch puts it on every vehicle you drive; off takes it off the one you're in.
                if !on {
                    let _ = with_vehicle(g, |v| v.set_power_percent(0.0));
                }
                say(g, &alloc::format!("More power: {}", on_off(on)));
            }
            Event::Toggled { page: VEHICLE, row: VEHICLE_INFINITE_BOOST, on } => {
                VEH_INFINITE_BOOST.store(on, core::sync::atomic::Ordering::Relaxed);
                g.store().set("veh_infinite_boost", on)?;
                say(g, &alloc::format!("Infinite Boost: {}", on_off(on)));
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
                apply_cosmetic_protection(g, &self.cosmetic_damage);
                g.store().set("veh_no_cosmetic", on)?;
                say(g, &alloc::format!("No cosmetic damage: {}", on_off(on)));
            }
            Event::Toggled { page: VEHICLE, row: VEHICLE_INVINCIBLE, on } => {
                VEH_INVINCIBLE.store(on, core::sync::atomic::Ordering::Relaxed);
                g.store().set("veh_invincible", on)?;
                // The watch keeps it on every vehicle you drive (spawned ones too); off takes it off
                // the one you're in now.
                let _ = with_vehicle(g, |v| v.set_invincible(on));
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
                    if self.vehicle_variants.contains_key(&model) {
                        let title = self.vehicle_name(g, model);
                        menu.push(self.variants_page(model, title));
                    } else {
                        g.after(0, move |g| spawn(g, model));
                    }
                }
            }
            Event::Selected { page: SPAWN_VARIANTS, row } => {
                if let Some((model, _, variant)) = self.open_variants.get(row) {
                    let model = *model;
                    if let Some(variant) = *variant {
                        spawn_variant(g, model, variant)?;
                    } else {
                        g.after(0, move |g| spawn(g, model));
                    }
                }
            }
            Event::Selected { page: PLAYER, row: PLAYER_MONEY } => menu.push(Self::money_page(g)),
            Event::Selected { page: MONEY, row: 0 } => menu.push(Self::wallet_page(g)),
            Event::Selected { page: MONEY, row } if (1..=ACCOUNT_PAGES.len()).contains(&row) => {
                let (page, kind) = ACCOUNT_PAGES[row - 1];
                menu.push(Self::account_page(g, page, kind));
            }
            Event::Selected { page: WALLET, row } => {
                if let Some(&amount) = WALLET_AMOUNTS.get(row) {
                    Self::add_cash(g, amount)?;
                }
            }
            Event::Selected { page, row } if ACCOUNT_PAGES.iter().any(|&(p, _)| p == page) => {
                let Some(&(_, kind)) = ACCOUNT_PAGES.iter().find(|&&(p, _)| p == page) else { return Ok(()) };
                if g.account(kind).is_err() {
                    say(g, &no_account(kind));
                } else if let Some(&amount) = BANK_AMOUNTS.get(row) {
                    Self::add_to_account(g, kind, u64::from(amount))?;
                } else if row < BANK_AMOUNTS.len() + 3 {
                    let action = row - BANK_AMOUNTS.len();
                    let title = match action {
                        0 => alloc::format!("Add To {} (Whole Dollars)", kind.name()),
                        1 => alloc::format!("Set {} Balance", kind.name()),
                        _ => alloc::format!("Withdraw From {} (Whole Dollars)", kind.name()),
                    };
                    g.ask_text(&title, "", move |g, input| {
                        if let Some(text) = input {
                            let result = text.trim().replace(',', "").trim_start_matches('$').parse::<u64>()
                                .map_err(|_| Error::InvalidArgument("enter a whole dollar amount"))
                                .and_then(|value| match action {
                                    0 => Self::add_to_account(g, kind, value),
                                    1 => Self::set_account_balance(g, kind, value),
                                    _ => Self::take_from_account(g, kind, value),
                                });
                            if let Err(error) = result {
                                say(g, &alloc::format!("{error}"));
                            }
                        }
                        Ok(())
                    })?;
                    menu.close();
                }
            }
            Event::Selected { page: PLAYER, row: PLAYER_CHARACTER } => menu.push(character_page()),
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
            Event::Selected { page: CHARACTER, row } if row == CHAR_CLOTHES => {
                menu.push(self.wardrobe.open(g, None));
            }
            Event::Selected { page: CHARACTER, row } if row == CHAR_NPCS => menu.push(self.model_changer.page(g)),
            Event::Selected { page: CHARACTER, row: CHAR_JIGGLE } => menu.push(jiggle::Jiggle::page()),
            Event::Selected { page: CHARACTER, row } if row == CHAR_DETAILS => {
                menu.push(self.appearance_page(g, &*g.player()?)?);
            }
            Event::Selected { page: PEOPLE, row: 0 } => {
                if self.outfit_edit.get().pending {
                    return Err(Error::Refused("wait for character loading to finish"));
                }
                if g.player_model_changed() {
                    g.restore_player_model()?;
                } else {
                    say(g, "Your original character is already active");
                }
            }
            Event::Selected { page: PEOPLE, row: 1 } => menu.push(self.model_changer.open_list(None)),
            Event::Selected { page: PEOPLE, row: 2 } => {
                let peds = g.nearby_peds(15.0)?;
                let ped = peds.first().ok_or(Error::Refused("nobody within 15 m"))?;
                self.copy_npc_look(g, ped)?;
            }
            Event::Selected { page: PEOPLE, row: 3 } => menu.push(self.people_seen_page(g)),
            Event::Selected { page: PEOPLE, row: 4 } => {
                let peds = g.nearby_peds(15.0)?;
                let ped = peds.first().ok_or(Error::Refused("nobody within 15 m"))?;
                menu.push(self.appearance_page(g, ped)?);
            }
            Event::Selected { page: PEOPLE, row: 5 } => menu.push(self.nearby_inspector(g)?),
            Event::Selected { page: PEOPLE, row: 6 } => menu.push(Page::new(
                model_changer::PERSISTENT, "Persistent Story Characters",
                model_changer::STORY.iter().map(|&(name, _)| Row::action(name)).collect(),
            )),
            Event::Toggled { page: PEOPLE, row: 7, on } => {
                self.model_changer.show_unavailable(on);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(self.model_changer.page(g).rows);
                }
            }
            Event::Toggled { page: PEOPLE, row: 8, on } => {
                g.store().set(model_changer::STORY_IDENTITY_KEY, on)?;
                g.set_story_identity(on);
                say(g, &alloc::format!("Stay Jason / Lucia: {}", on_off(on)));
            }
            Event::Selected { page: PEOPLE, row } if row >= model_changer::FIRST_CATEGORY => {
                menu.push(self.model_changer.open_list(Some(row - model_changer::FIRST_CATEGORY)));
            }
            Event::Selected { page: model_changer::PERSISTENT, row } => {
                self.model_changer.play_persistent(g, row, self.outfit_edit.clone())?;
            }
            Event::Selected { page: NPC_INSPECTOR, row: 0 } => {
                let fresh = self.nearby_inspector(g)?;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(fresh.rows);
                }
            }
            Event::Selected { page: NPC_INSPECTOR, row } => {
                if let Some(&handle) = self.nearby_inspection.get(row - 1) {
                    let ped = g.ped_from_handle(handle).ok_or(Error::Refused("this person has left the area"))?;
                    self.inspected_ped = Some(handle);
                    menu.push(Self::inspected_ped_page(&ped)?);
                }
            }
            Event::Selected { page: NPC_INSPECTOR_ACTIONS, row } => {
                let ped = self.inspected_ped.and_then(|handle| g.ped_from_handle(handle))
                    .ok_or(Error::Refused("this person has left the area"))?;
                match row {
                    0 => self.copy_npc_look(g, &ped)?,
                    1 => menu.push(self.appearance_page(g, &ped)?),
                    2 => {
                        let at = ped.position()? + Vec3::new(2.5, 0.0, 0.2);
                        locations::record(g, || extras::warp(g, at, None))?;
                    }
                    3 => {
                        if !ped.entity().is_ambient()? {
                            return Err(Error::Refused("this character is controlled by a game script"));
                        }
                        ped.entity().freeze(false)?;
                        ped.clear_tasks()?;
                        say(g, "Ambient Activity Restored");
                    }
                    _ => {}
                }
            }
            Event::Selected { page: APPEARANCE, row } => {
                if let Some(page) = self.appearance_part_page(row) {
                    menu.push(page);
                }
            }
            Event::Search { page: PEOPLE_ALL, text } => {
                let page = self.model_changer.list_page(&text);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(page.rows);
                }
            }
            Event::Selected { page: PEOPLE_ALL, row } => {
                let model = self.model_changer.selection(row)?;
                // A model the game dresses in several outfits: pick one first.
                if let Some(page) = self.model_changer.outfits_page(g, model) {
                    menu.push(page);
                } else {
                    self.model_changer.load(g, model, person_label(model), Vec::new(), true, self.outfit_edit.clone())?;
                }
            }
            Event::Selected { page: model_changer::OUTFITS, row } => {
                self.model_changer.play_outfit(g, row, self.outfit_edit.clone())?;
            }
            Event::Selected { page: PEOPLE_SEEN, row } => {
                if let Some(&model) = self.people_listed.get(row) {
                    let saved = g.store().get(&outfit_key(model)).map(|l| parse_item_list(&l)).unwrap_or_default();
                    self.model_changer.load(g, model, person_label(model), saved, true, self.outfit_edit.clone())?;
                }
            }
            Event::Selected { page: WARDROBE, row: 0 } => self.undo_look(g)?,
            Event::Selected { page: WARDROBE, row: 1 } => self.redo_look(g)?,
            // A on a clothing or tattoo row: its page (Wear / Remove), still tried on; on Remove,
            // keep taking off what the section's row previews.
            Event::Selected { page: WARDROBE_LIST, row } => {
                if self.wardrobe.row_item(row).is_some() {
                    let pending = self.outfit_edit.get().pending;
                    self.wardrobe.open_row_details(g, menu, row, pending)?;
                } else {
                    let committed = self.try_on_committed(g);
                    match self.wardrobe.try_on_action(g, row, &committed) {
                        dressing::Action::Remove(items) => {
                            let label = self.wardrobe.try_on_label(row);
                            self.ask_keep(g, dressing::Keep::Remove(items, label), None);
                        }
                        _ => say(g, "Nothing worn here"),
                    }
                }
            }
            Event::Selected { page: tattoos::AREA, row: 0 } => {
                let committed = self.try_on_committed(g);
                match self.tattoos.try_on_action(g, 0, &committed, false) {
                    dressing::Action::Set(look) => {
                        let label = self.tattoos.try_on_label(0, &committed);
                        self.ask_keep(g, dressing::Keep::Look(look, label), None);
                    }
                    _ => say(g, "No tattoos here"),
                }
            }
            Event::Selected { page: tattoos::AREA, row } => self.tattoos.open_item(g, menu, row),
            Event::Selected { page: tattoos::ITEM, row } => {
                let Some(tattoo) = self.tattoos.chosen() else { return Ok(()) };
                let name = self.tattoos.chosen_name();
                let committed = self.try_on_committed(g);
                let applied = committed.iter().any(|k| k.hash == tattoo.hash);
                match (row, applied) {
                    (0, true) => say(g, "You already have it"),
                    (0, false) => self.ask_keep(g, dressing::Keep::Shown(alloc::format!("Added {name}")), None),
                    (_, true) => {
                        let look = committed.iter().copied().filter(|k| k.hash != tattoo.hash).collect();
                        self.ask_keep(g, dressing::Keep::Look(look, alloc::format!("Removed {name}")), Some(ward_item_key(tattoo)));
                    }
                    (_, false) => say(g, "You don't have this tattoo. Back puts back what you had."),
                }
            }
            Event::Selected { page: WARDROBE_ITEM, row } => {
                let Some(choice) = self.wardrobe.choice().cloned() else { return Ok(()) };
                let action = menu.page().and_then(|p| p.rows.get(row)).map(|r| r.label.clone()).unwrap_or_default();
                let name = match choice.color() {
                    Some(style) => alloc::format!("{} ({style})", choice.label),
                    None => choice.label.clone(),
                };
                let committed = self.try_on_committed(g);
                let key = ward_item_key(choice.item);
                let has = committed.iter().any(|&k| ward_item_key(k) == key);
                match action.as_str() {
                    "Wear" | "Wear (Replace)" if has => say(g, "You already wear it"),
                    "Wear" | "Wear (Replace)" => self.ask_keep(g, dressing::Keep::Shown(alloc::format!("Wore {name}")), None),
                    "Wear (Add On)" => self.ask_keep(g, dressing::Keep::Layer(choice, alloc::format!("Layered {name}")), None),
                    "Remove Item" if choice.is_body_part() => say(g, "Body parts can't be removed"),
                    "Remove Item" if has => self.ask_keep(g, dressing::Keep::Remove(alloc::vec![choice.item], alloc::format!("Removed {name}")), Some(key)),
                    "Remove Item" => say(g, "You don't have it on. Back puts back what you had."),
                    _ => {}
                }
            }
            Event::Selected { page: CHARACTER, row: CHAR_SAVED } => menu.push(Self::saved_chars_page(g)),
            Event::Selected { page: CHARACTER, row: CHAR_READY_MADE } => {
                let page = extras::outfits_page(&mut self.extras, g);
                menu.push(page);
            }
            Event::Selected { page: SAVED_CHARS, row: 0 | 1 } => {
                let (name, items) = if matches!(event, Event::Selected { row: 0, .. }) {
                    save_my_look(g)?
                } else {
                    save_nearest_person(g)?
                };
                say(g, &alloc::format!("Saved as {name} ({items} items)"));
                if let Some(page) = menu.page_mut() {
                    page.set_rows(Self::saved_chars_page(g).rows);
                }
            }
            Event::Selected { page: SAVED_CHARS, row } => {
                let n = row - 1;
                if saved_person(g, n).is_some() {
                    self.char_selected = n;
                    menu.push(Page::new(
                        SAVED_CHAR_PICK,
                        saved_person_name(g, n),
                        alloc::vec![
                            Row::action("Play As Saved Character").description("Load this model and its saved appearance."),
                            Row::action("Rename"),
                            Row::action("Overwrite").description(if g.store().get(&alloc::format!("person.{n}.mine")).is_some() {
                                "Saves your current look over this one: the model you play as and everything you wear."
                            } else {
                                "Saves the person nearest you over this one: their model and everything they wear."
                            }),
                            Row::action("Delete").description("Removes it from your saved characters."),
                            Row::action("Spawn Saved Character Nearby").description("Create this character and restore the saved appearance."),
                        ],
                    ));
                }
            }
            Event::Selected { page: SAVED_CHAR_PICK, row: 1 } => {
                let n = self.char_selected;
                if saved_person(g, n).is_some() {
                    presets::rename(g, menu, alloc::format!("person.{n}.name"), saved_person_name(g, n))?;
                }
            }
            Event::Selected { page: SAVED_CHAR_PICK, row: 2 } => {
                let n = self.char_selected;
                let old_name = saved_person_name(g, n);
                let (name, items) = overwrite_saved_person(g, n)?;
                say(g, &alloc::format!("Overwrote {old_name} with {name} ({items} items)"));
                if let Some(p) = menu.page_mut() {
                    p.title = name;
                }
                if let Some(p) = menu.open_page_mut(SAVED_CHARS) {
                    p.set_rows(Self::saved_chars_page(g).rows);
                }
            }
            Event::Selected { page: SAVED_CHAR_PICK, row: 3 } => {
                let n = self.char_selected;
                let name = saved_person_name(g, n);
                delete_saved_person(g, n)?;
                say(g, &alloc::format!("Deleted {name}"));
                menu.pop();
                if let Some(p) = menu.page_mut() {
                    refill(p, Self::saved_chars_page(g));
                }
            }
            Event::Selected { page: SAVED_CHAR_PICK, row: row @ (0 | 4) } => {
                let n = self.char_selected;
                let Some((model, list)) = saved_person(g, n) else { return Ok(()) };
                let name = g.store().get(&alloc::format!("person.{n}.name")).unwrap_or_else(|| alloc::format!("Person {n}"));
                self.model_changer.load(g, model, name, parse_item_list(&list), row == 0, self.outfit_edit.clone())?;
            }
            Event::Selected { page: CHARACTER, row } if row == CHAR_UNDRESS && self.playing_other_model(g) => {
                // Another model: its clothes come off and its own body shows, nipples and genitals
                // included (confirmed adults only).
                let me = g.player()?;
                let Some(nude) = npc_clothes::nude_look(g, &me) else {
                    say(g, "Only confirmed adult human characters can be undressed");
                    return Ok(());
                };
                if nude.items.is_empty() {
                    say(g, "No removable clothing equipped");
                    return Ok(());
                }
                self.remember_before_clothes(g)?;
                self.expect_look_change(g, "Undressed");
                // The body layers some models borrow from others' wardrobes: load those first
                // (dressing before they are in fails), then undress.
                *self.undress_holds.borrow_mut() = nude.holds;
                let holds = self.undress_holds.clone();
                let state = self.outfit_edit.clone();
                let (items, tag) = (nude.items, nude.tag);
                g.when(8_000, move |_| holds.borrow().iter().all(|hold| hold.ready()), move |g, _| {
                    if let Err(e) = looks::dress_tagged(g, items, tag, "Undressed", state) {
                        say(g, &alloc::format!("{e}"));
                    }
                    Ok(())
                });
            }
            Event::Selected { page: CHARACTER, row } if row == CHAR_UNDRESS => {
                let me = g.player()?;
                let model = me.model()?;
                let learned = learned_clothing(g);
                let items = me.worn_items(g)?.into_iter().filter(|&item| {
                    let (slot, drawable) = wardrobe::part(g, model, item);
                    !wardrobe::core_slot(slot, drawable)
                        && (wardrobe::is_clothing(slot, drawable) || learned.contains(&item.hash)
                            || KNOWN_CLOTHING.iter().any(|&(hash, _)| hash == item.hash))
                }).collect::<Vec<_>>();
                if items.is_empty() {
                    say(g, "No removable clothing equipped");
                } else {
                    self.remember_before_clothes(g)?;
                    self.expect_look_change(g, "Undressed");
                    if let Err(e) = looks::remove(g, items, self.outfit_edit.clone()) {
                        say(g, &alloc::format!("{e}"));
                    }
                }
            }
            Event::Selected { page: CHARACTER, row } if row == CHAR_REDRESS => {
                let handle = g.player()?.handle()?;
                if let Some((_, items)) = self.clothes_before.as_ref().filter(|(h, _)| *h == handle) {
                    let items = items.clone();
                    self.expect_look_change(g, "Put the previous look back on");
                    looks::restore(g, items, self.outfit_edit.clone())?;
                    self.undress_holds.borrow_mut().clear();
                } else {
                    say(g, "No previous look for this character");
                }
            }
            Event::Selected { page: PLAYER, row: PLAYER_WANTED } => menu.push(Self::wanted_page(g)),
            Event::Selected { page: WANTED, row: 8 } => menu.push(quick::wanted_cap_page(g)),
            Event::Toggled { page: WANTED, row: 0, on } => {
                set_never_wanted(g, on)?;
                say(g, &alloc::format!("Never wanted: {}", on_off(on)));
                if let Some(p) = menu.page_mut() {
                    if p.id == WANTED {
                        refill(p, Self::wanted_page(g));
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
                    refill(p, Self::wanted_page(g));
                }
                show_wanted_on_player_page(g, menu);
            }
            Event::Selected { page: MAIN, row: MAIN_PROGRESSION } => menu.push(Page::new(
                PROGRESSION, "Progression", alloc::vec![Row::submenu("Missions"), Row::submenu("Player Progression")],
            )),
            Event::Selected { page: PROGRESSION, row: 0 } => menu.push(self.missions_page()),
            Event::Selected { page: PROGRESSION, row: 1 } => menu.push(progression::page(g)),
            Event::Selected { page: progression::PAGE, row: 0 } => {
                cosmetic_unlocks::unlock(g)?;
            }
            Event::Selected { page: progression::PAGE, row: 1 } => {
                progression::unlock_map(g)?;
                if let Some(page) = menu.page_mut() {
                    page.set_rows(progression::page(g).rows);
                }
                say(g, "Map revealed and saved in VITrainer");
            }
            Event::Selected { page: MAIN, row: MAIN_SETTINGS } => menu.push(Self::settings_page(g)),
            Event::Adjust { page: SETTINGS, right }
                if menu.page().is_some_and(|page| page.selected() == HEADER_BLUR_ROW) =>
            {
                let current = header_blur(g);
                let blur = if right { current.saturating_add(5).min(100) } else { current.saturating_sub(5) };
                if blur != current {
                    g.store().set(HEADER_BLUR_KEY, blur)?;
                    g.set_menu_style(&style_spec(g));
                    if let Some(page) = menu.page_mut() {
                        page.rows[HEADER_BLUR_ROW] = header_blur_row(blur);
                    }
                }
            }
            Event::Toggled { page: SETTINGS, row, on } if row == SETTINGS_RESET_ROW + 1 => {
                g.store().set("in_scripts", on)?;
                g.set_run_in_scripts(on);
                say(g, &alloc::format!("Run inside the game's scripts: {}", on_off(on)));
            }
            Event::Selected { page: SETTINGS, row } if row == SETTINGS_RESET_ROW + 2 => {
                let now = current_theme(g);
                let rows = THEMES.iter().map(|t| Row::action(t.name).detail(if t.name == now { "now" } else { "" })).collect();
                menu.push(Page::new(THEME_PICK, "Theme", rows));
            }
            Event::Selected { page: SETTINGS, row: POSITION_ROW } => {
                menu.push(MenuPosition::load(g).page());
            }
            Event::Selected { page: SETTINGS, row } if row == POSITION_ROW + 1 => menu.push(quick::profile_page(g)),
            Event::Selected { page: SETTINGS, row } if row == POSITION_ROW + 2 => {
                CLEAN_RECORDING.store(true, core::sync::atomic::Ordering::Relaxed);
                menu.close();
            }
            Event::Selected { page: MENU_POSITION, row } if row < MENU_CORNERS.len() => {
                save_menu_position(g, menu, MenuPosition::Corner(row))?;
            }
            Event::Selected { page: MENU_POSITION, row } if row == MENU_CORNERS.len() => {
                let coordinates = MenuPosition::load(g).coordinates();
                self.position_preview = Some(coordinates);
                menu.push(Page::new(MENU_POSITION_CUSTOM, "Custom Position", alloc::vec![
                    custom_position_row(coordinates),
                ]).with_directional_adjustment());
            }
            Event::Move { page: MENU_POSITION_CUSTOM, direction } => {
                if let Some((x, y)) = self.position_preview {
                    let next = match direction {
                        Input::Up => (x, y.saturating_sub(2)),
                        Input::Down => (x, y.saturating_add(2).min(100)),
                        Input::Left => (x.saturating_sub(2), y),
                        Input::Right => (x.saturating_add(2).min(100), y),
                        _ => (x, y),
                    };
                    if next != (x, y) {
                        self.position_preview = Some(next);
                        g.set_menu_style(&style_spec_at(g, next));
                        if let Some(page) = menu.page_mut() {
                            page.rows[0] = custom_position_row(next);
                        }
                    }
                }
            }
            Event::Selected { page: MENU_POSITION_CUSTOM, row: 0 } => {
                if let Some((x, y)) = self.position_preview {
                    // Saved; the page stays open to keep moving it.
                    save_menu_position(g, menu, MenuPosition::Custom(x, y))?;
                }
            }
            Event::Selected { page: THEME_PICK, row } => {
                if let Some(t) = THEMES.get(row) {
                    apply_theme(g, t)?;
                    g.set_menu_style(&style_spec(g));
                    say(g, &alloc::format!("Theme: {}", t.name));
                    // Stay on the themes (the new one marked now) to try the next one.
                    if let Some(p) = menu.page_mut() {
                        for (k, r) in p.rows.iter_mut().enumerate() {
                            r.detail = if k == row { "now".into() } else { String::new() };
                        }
                    }
                    let settings = Self::settings_page(g).rows;
                    if let Some(p) = menu.open_page_mut(SETTINGS) {
                        p.set_rows(settings);
                    }
                }
            }
            Event::Selected { page: SETTINGS, row } if row == SETTINGS_RESET_ROW => {
                let _ = g.store().remove(POSITION_KEY);
                let _ = g.store().remove(HEADER_BLUR_KEY);
                for f in &STYLE_FIELDS {
                    let _ = g.store().remove(&alloc::format!("style.{}", f.key));
                }
                for k in THEME_KEYS.iter().chain(["theme"].iter()) {
                    let _ = g.store().remove(&alloc::format!("style.{k}"));
                }
                g.set_menu_style(&style_spec(g));
                say(g, "Menu settings reset");
                if let Some(p) = menu.page_mut() {
                    refill(p, Self::settings_page(g));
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
                            refill(p, page);
                        }
                    }
                    if let Some(page) = menu.open_page_mut(SETTINGS) {
                        page.set_rows(Self::settings_page(g).rows);
                    }
                }
            }
            Event::Toggled { page: PLAYER, row: PLAYER_UNSTUCK, .. } => {
                if let Some(p) = menu.page_mut() { p.rows[PLAYER_UNSTUCK].kind = zrox::menu::RowKind::Toggle(false); }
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
            Event::Selected { page: PLAYER, row: PLAYER_CLEAN } => { g.player()?.clean()?; say(g, "Cleaned"); }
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
                let Some((_, key, what)) = PLAYER_PREFERENCES.iter().find(|(index, _, _)| *index == row) else {
                    return Ok(());
                };
                if let Err(error) = apply_player_preference(g, row, on) {
                    if let Some(entry) = menu.page_mut().and_then(|p| p.rows.get_mut(row)) {
                        entry.kind = zrox::menu::RowKind::Toggle(!on);
                    }
                    return Err(error);
                }
                g.store().set(key, on)?;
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

#[cfg(test)]
mod camera_settings_tests {
    use super::{camera_rows, CamRow, CamSlider};

    #[test]
    fn each_menu_shows_its_own_camera_and_the_camera_menu_both() {
        let character = camera_rows([true, false]);
        assert_eq!(character.len(), 7);
        assert_eq!(character[0], CamRow::On(0));
        assert_eq!(character[4], CamRow::Slider(0, CamSlider::Height));
        assert_eq!(character[5], CamRow::Orbit(0));
        assert!(!character.contains(&CamRow::Orbit(1)));
        let vehicle = camera_rows([false, true]);
        assert_eq!(vehicle[0], CamRow::On(1));
        assert_eq!(vehicle[5], CamRow::Orbit(1));
        assert_eq!(vehicle.last(), Some(&CamRow::Reset));
        let both = camera_rows([true, true]);
        assert_eq!(both.len(), 13);
        assert_eq!(both[6], CamRow::On(1));
    }
}
