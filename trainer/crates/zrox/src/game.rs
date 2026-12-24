//! The game, as actions see it.
//!
//! [`Game`] is a token: actions receive `&Game`, and only the runtime can make one, inside the hook
//! on the game's cheat-input handler, on Z-ROX's home thread (see `runtime`). Every handle ([`Player`], [`Ped`], [`Vehicle`]) borrows from it, so a handle can't
//! be kept past the action that obtained it, and each handle re-checks that its entity still exists
//! before every use.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::marker::PhantomData;
use core::ops::Deref;

use zrox_rt::engine::{self, Pool, VehicleParams};
use zrox_rt::layout::game::{archetype, damage, vehicle_params, SEAT_DRIVER, WANTED_MAX_LEVEL as MAX_WANTED_LEVEL};
use zrox_rt::math::{self, Vec3};

use crate::entity::{Entity, EntityKind};
use crate::{Error, Model, Result, Weapon};

/// How long a newly spawned vehicle waits for its physics instance before giving up.
const VEHICLE_PHYSICS_WAIT_MS: u64 = 5000;
/// How long a given weapon may take to appear in the inventory before the draw is abandoned.
const ARM_TIMEOUT_MS: u64 = 6000;
/// The time between the steps of unloading a movie (the game may still draw it for a frame or two).
const MOVIE_RELEASE_STEP_MS: u64 = 1000;
/// How often invincibility is checked and re-applied if the game changed it.
const INVINCIBLE_CHECK_MS: u64 = 1000;
const NO_DAMAGE: [f32; damage::TYPES] = [0.0; damage::TYPES];

/// Work that outlives one action: params the world still points at, weapons waiting to be drawn.
#[derive(Default)]
pub(crate) struct State {
    vehicle_params: Vec<(Box<VehicleParams>, u64)>,
    pending_vehicle_physics: Vec<PendingVehiclePhysics>,
    arming: Vec<Arming>,
    invincible: Option<Invincible>,
    abilities: Abilities,
    world: World,
    teleport: Option<Teleport>,
    pub(crate) scheduler: crate::schedule::Scheduler,
    /// The command handlers found in the running game, `(hash, rva)` by hash; built on first use.
    pub(crate) command_index: Option<Vec<(u64, u32)>>,
    /// This mod's metadata.
    pub(crate) info: crate::registry::ModInfo,
    pub(crate) models: crate::streaming::Models,
    following: Vec<Follow>,
    /// Movies being unloaded, a step about every second (see `zrox_rt::ui::Release`).
    pub(crate) releasing: Vec<(zrox_rt::ui::Release, u64)>,
    /// Labels whose text a mod replaced, with the room the original text had.
    text_room: Vec<(u32, usize)>,
    /// Player model changes: the player's own ped, and the ped Z-ROX made the player.
    pub(crate) player_swap: crate::player_ped::Swap,
    pub(crate) ped_creation_pending: bool,
    pub(crate) outfit_snapshot: Option<crate::appearance::Outfit>,
    pub(crate) outfits: Vec<u32>,
    pub(crate) storage: crate::storage::Storage,
    pub(crate) profiler: crate::profile::Profiler,
    pub(crate) events: crate::events::EventState,
    /// Runtime texture requests and the image files the game may still read for them.
    pub(crate) textures: Vec<(i32, Vec<u8>)>,
    /// Images on screen: `(id, img:// path, where)`.
    pub(crate) images: Vec<(u32, alloc::string::String, crate::textures::ImageRect)>,
    /// A text prompt asked for ([`Game::ask_text`]), and whether one is on screen.
    pub(crate) prompt_request: Option<crate::prompt::Request>,
    pub(crate) prompt_open: bool,
    pub(crate) prompt_cancel: bool,
    /// Renames for the menu's pages ([`Game::relabel_menu`]): `(old, new)`.
    pub(crate) relabels: Vec<(alloc::string::String, alloc::string::String)>,
    /// The menu's look ([`Game::set_menu_style`]).
    pub(crate) menu_style: alloc::string::String,
    pub(crate) menu_header_images: Option<[alloc::string::String; 2]>,
    /// Whether actions run inside the game's scripts when they can ([`Game::set_run_in_scripts`]).
    pub(crate) run_in_scripts: bool,
}

/// A point blip kept on an entity: moved to it on every hook call.
pub(crate) struct Follow {
    pub(crate) blip: u32,
    pub(crate) ent: usize,
    pub(crate) slot: u32,
    pub(crate) pool: Pool,
}

/// World settings a mod holds: missions and other game systems reset them, so they are re-applied.
#[derive(Default)]
struct World {
    clock_frozen: bool,
    weather: Option<u32>,
    time_scale: Option<f32>,
    checked: u64,
}

/// A teleport waiting for the ground under its destination to load.
struct Teleport {
    return_position: Option<Vec3>,
    /// The player's ped, or the vehicle they were in.
    ped: usize,
    slot: u32,
    vehicle: bool,
    x: f32,
    y: f32,
    /// The height the player waits at.
    high: f32,
    since: u64,
}

/// How long a teleport waits for the ground to load before leaving the player where they are.
const TELEPORT_WAIT_MS: u64 = 5000;

/// Player abilities set by a mod, kept on the player's current ped: the game resets some of them
/// (a new ped after a death, ped events), so they are re-applied.
#[derive(Default)]
struct Abilities {
    infinite_ammo: bool,
    infinite_stamina: bool,
    /// Sprint multiplier, when set.
    run: Option<f32>,
    /// Weapon carry limits lifted ([`Player::set_weapon_slot_limit`]`(false)`).
    carry_lifted: bool,
    /// The ped they were last applied to, and when.
    ped: usize,
    slot: u32,
    checked: u64,
}

impl Abilities {
    fn any(&self) -> bool {
        self.infinite_ammo || self.infinite_stamina || self.run.is_some() || self.carry_lifted
    }

    /// Applies what is on to `ped` (live).
    unsafe fn apply(&self, ped: usize) {
        if self.infinite_ammo {
            engine::set_infinite_ammo(ped, true);
        }
        if self.infinite_stamina && !engine::infinite_stamina(ped) {
            engine::set_infinite_stamina(ped, true);
        }
        if let Some(m) = self.run {
            engine::set_run_multiplier(ped, m);
        }
        if self.carry_lifted && engine::carry_limits_lifted(ped) == Some(false) {
            engine::set_carry_limits_lifted(ped, true);
            crate::log!("weapon slot limit lifted on the player ped");
        }
    }
}

/// Invincibility as set by a mod: kept on the player's current ped.
struct Invincible {
    ped: usize,
    slot: u32,
    /// The ped's multipliers before, restored when it is switched off.
    saved: [f32; damage::TYPES],
    checked: u64,
}

impl Invincible {
    /// Starts it on `ped` (live), saving the ped's own multipliers.
    unsafe fn apply(ped: usize, slot: u32, now: u64) -> Self {
        let saved = engine::damage_multipliers(ped).unwrap_or([1.0; damage::TYPES]);
        // Already all zero (e.g. switched on twice): restoring that would keep it on.
        let saved = if saved == NO_DAMAGE { [1.0; damage::TYPES] } else { saved };
        engine::set_damage_multipliers(ped, &NO_DAMAGE);
        Self {
            ped,
            slot,
            saved,
            checked: now,
        }
    }
}

struct Arming {
    ped: usize,
    slot: u32,
    weapon: Weapon,
    since: u64,
}

/// A spawned vehicle waiting for the world entity manager to attach its physics instance so Z-ROX
/// can insert it into the world scene and wake its physics body.
struct PendingVehiclePhysics {
    veh: usize,
    slot: u32,
    since: u64,
}

impl State {
    pub(crate) fn with_model_wait(ms: u64) -> Self {
        let mut s = Self::default();
        s.scheduler.model_wait_ms = ms;
        s
    }

    /// Advances pending work. Called by the runtime on every hook call.
    pub(crate) fn service(&mut self, now: u64) {
        self.keep_invincible(now);
        self.keep_abilities(now);
        self.keep_world(now);
        self.finish_teleport(now);
        self.models.service(now);
        self.move_following();
        self.releasing.retain_mut(|(r, next)| {
            if now < *next {
                return true;
            }
            *next = now + MOVIE_RELEASE_STEP_MS;
            !r.step()
        });
        self.storage.service(now);
        while let Some(i) = self
            .vehicle_params
            .iter()
            .position(|(_, t)| now.saturating_sub(*t) >= vehicle_params::KEEP_MS)
        {
            let (p, _) = self.vehicle_params.swap_remove(i);
            p.cleanup();
        }
        self.pending_vehicle_physics.retain(|p| {
            if Pool::Vehicles.slot_of(p.veh) != Some(p.slot) {
                return false;
            }
            // SAFETY: the slot check above proves the vehicle is still the same live vehicle.
            unsafe {
                if engine::add_entity_to_world_and_wake(p.veh) {
                    return false;
                }
            }
            let waiting = now.saturating_sub(p.since) < VEHICLE_PHYSICS_WAIT_MS;
            if !waiting {
                crate::log!("spawned vehicle: its physics never attached (it may not move)");
            }
            waiting
        });
        self.arming.retain(|a| {
            if Pool::Peds.slot_of(a.ped) != Some(a.slot) {
                return false;
            }
            // SAFETY: the slot check above proves the ped is still the same live ped.
            unsafe {
                let inv = engine::inventory(a.ped);
                if inv == 0 {
                    return false;
                }
                let item = engine::find_item(inv, a.weapon.hash());
                if item == 0 {
                    if now.saturating_sub(a.since) > ARM_TIMEOUT_MS {
                        crate::log!("{} never appeared in the inventory; not drawing it", a.weapon);
                        return false;
                    }
                    return true;
                }
                if engine::weapons_enabled(a.ped) == Some(false) {
                    engine::enable_weapons(a.ped);
                }
                let direct = engine::draw_item(a.ped, item);
                crate::log!("drawing {} ({} request)", a.weapon, if direct { "equip" } else { "script" });
            }
            false
        });
    }
}

impl State {
    /// Re-applies the held world settings about once a second.
    fn keep_world(&mut self, now: u64) {
        let w = &mut self.world;
        if (!w.clock_frozen && w.weather.is_none() && w.time_scale.is_none()) || now.saturating_sub(w.checked) < INVINCIBLE_CHECK_MS {
            return;
        }
        w.checked = now;
        if w.clock_frozen && !engine::clock_frozen() {
            engine::set_clock_frozen(true);
        }
        if let Some(h) = w.weather {
            // Compare indexes: the game may hold a type that stands in for the one asked for.
            if engine::weather_index(h).is_some_and(|i| engine::persisting_weather_index() != Some(i)) {
                engine::set_weather(h);
            }
        }
        if let Some(s) = w.time_scale {
            engine::set_time_scale(s);
        }
    }

    /// Moves the blips kept on entities to them; drops those whose blip or entity is gone (a
    /// gone entity's blip stays where it was last seen).
    fn move_following(&mut self) {
        self.following.retain(|f| {
            if f.pool.slot_of(f.ent) != Some(f.slot) {
                return false;
            }
            // SAFETY: the slot check above proves the entity is still the same live entity.
            let at = unsafe { engine::position(f.ent) };
            engine::gameui::move_point_blip(f.blip, at)
        });
    }

    /// Puts a teleported player on the ground once its collision has loaded.
    fn finish_teleport(&mut self, now: u64) {
        let Some(t) = &self.teleport else { return };
        let pool = if t.vehicle { Pool::Vehicles } else { Pool::Peds };
        if pool.slot_of(t.ped) != Some(t.slot) {
            self.teleport = None;
            return;
        }
        let probe = Vec3::new(t.x, t.y, t.high + 50.0);
        // Ask for the collision under the destination while waiting for it.
        engine::request_collision_at(Vec3::new(t.x, t.y, t.high));
        if let Some(z) = engine::ground_z(probe) {
            // SAFETY: the slot check above proved the ped (or vehicle) is live.
            unsafe {
                if t.vehicle {
                    engine::set_entity_position(t.ped, Vec3::new(t.x, t.y, z + 1.5), true);
                    engine::set_velocity(t.ped, Vec3::new(0.0, 0.0, 0.0));
                } else {
                    engine::set_ped_position(t.ped, Vec3::new(t.x, t.y, z + 1.0), true);
                }
            }
            crate::log!("teleport: on the ground at ({:.1}, {:.1}, {:.1})", t.x, t.y, z + 1.0);
            self.teleport = None;
        } else if now.saturating_sub(t.since) > TELEPORT_WAIT_MS {
            if let Some(origin) = t.return_position {
                // The original entity has already passed the pool/slot check above.
                unsafe {
                    if t.vehicle {
                        engine::set_entity_position(t.ped, origin, true);
                        engine::set_velocity(t.ped, Vec3::ZERO);
                    } else {
                        engine::set_ped_position(t.ped, origin, true);
                    }
                }
                crate::log!("teleport: the ground didn't load in time; returned to the starting point");
            } else {
                crate::log!("teleport: the ground didn't load in time; staying at height {:.1}", t.high);
            }
            self.teleport = None;
        }
    }

    /// Re-applies the player abilities about once a second, and at once on a new player ped.
    fn keep_abilities(&mut self, now: u64) {
        let a = &mut self.abilities;
        if !a.any() {
            return;
        }
        let ped = engine::local_ped();
        let Some(slot) = Pool::Peds.slot_of(ped) else { return };
        if (ped, slot) != (a.ped, a.slot) || now.saturating_sub(a.checked) >= INVINCIBLE_CHECK_MS {
            // SAFETY: `slot_of` proved `ped` is a live ped.
            unsafe { a.apply(ped) };
            (a.ped, a.slot, a.checked) = (ped, slot, now);
        }
    }

    /// Keeps invincibility on the player: on a new player ped (after a death or a character change)
    /// at once, and about once a second if something reset the multipliers.
    fn keep_invincible(&mut self, now: u64) {
        let Some(inv) = &mut self.invincible else { return };
        let ped = engine::local_ped();
        let Some(slot) = Pool::Peds.slot_of(ped) else { return };
        // SAFETY: `slot_of` proved `ped` is a live ped.
        unsafe {
            if (ped, slot) != (inv.ped, inv.slot) {
                *inv = Invincible::apply(ped, slot, now);
                crate::log!("invincibility applied to the new player ped");
            } else if now.saturating_sub(inv.checked) >= INVINCIBLE_CHECK_MS {
                inv.checked = now;
                if engine::damage_multipliers(ped) != Some(NO_DAMAGE) {
                    engine::set_damage_multipliers(ped, &NO_DAMAGE);
                    crate::log!("invincibility re-applied (the game had changed it)");
                }
            }
        }
    }
}

/// Proof that code runs inside an action, inside the hook, on Z-ROX's home thread. Not `Send`, not `Sync`, and
/// only the runtime creates one.
pub struct Game<'r> {
    pub(crate) state: &'r RefCell<State>,
    pub(crate) now: u64,
    _main_thread: PhantomData<*const ()>,
}

impl<'r> Game<'r> {
    /// Keeps a point blip on an entity until either is gone.
    pub(crate) fn follow(&self, f: Follow) {
        let mut s = self.state.borrow_mut();
        s.following.retain(|x| x.blip != f.blip);
        s.following.push(f);
    }

    /// The room a replaced label's text had (0 if it wasn't replaced).
    pub(crate) fn text_room(&self, label: u32) -> usize {
        self.state.borrow().text_room.iter().find(|x| x.0 == label).map_or(0, |x| x.1)
    }

    pub(crate) fn set_text_room(&self, label: u32, room: usize) {
        let mut s = self.state.borrow_mut();
        match s.text_room.iter_mut().find(|x| x.0 == label) {
            Some(x) => x.1 = x.1.max(room),
            None => s.text_room.push((label, room)),
        }
    }

    /// Finishes unloading a movie over the next hook calls.
    pub(crate) fn defer_release(&self, r: zrox_rt::ui::Release) {
        self.state.borrow_mut().releasing.push((r, self.now + MOVIE_RELEASE_STEP_MS));
    }

    /// Stops moving a blip.
    pub(crate) fn unfollow(&self, blip: u32) {
        self.state.borrow_mut().following.retain(|x| x.blip != blip);
    }

    pub(crate) fn new(state: &'r RefCell<State>, now: u64) -> Self {
        Self {
            state,
            now,
            _main_thread: PhantomData,
        }
    }

    /// Stops this mod for good once the current hook call is done: its unload hooks run, its menu
    /// closes, its timers stop and the game no longer calls it (a new copy can then be loaded).
    pub fn unload_mod(&self) {
        crate::runtime::request_unload();
    }

    /// The time this call started, in milliseconds (a monotonic clock; the scheduler's clock).
    pub fn now_ms(&self) -> u64 {
        self.now
    }

    /// This mod's metadata ([`Mod::author`](crate::Mod::author) and the rest).
    pub fn mod_info(&self) -> crate::ModInfo {
        self.state.borrow().info.clone()
    }

    pub(crate) fn state(&self) -> &'r RefCell<State> {
        self.state
    }

    /// Changes how this mod's menu looks: `spec` holds `key=value` lines, the keys the menu movie
    /// knows (`name`, `tag`, `accent`, `panel`, `panel_alpha`, `highlight`, `text`, `text_dim`,
    /// `text_highlight`, `banner_top`, `banner_bottom`, `opacity`, `scale`, `position_x`,
    /// `position_y`; colours as `RRGGBB`, position as a percentage of available space).
    /// Keys left out keep their value; the menu redraws with it at once.
    pub fn set_menu_style(&self, spec: &str) {
        self.state.borrow_mut().menu_style = spec.into();
    }

    /// Places two game textures behind the menu header and at the wordmark position.
    pub fn set_menu_header_images(&self, backdrop: &str, logo: &str) {
        let mut state = self.state.borrow_mut();
        if state.menu_header_images.as_ref().is_none_or(|[bg, mark]| bg != backdrop || mark != logo) {
            state.menu_header_images = Some([backdrop.into(), logo.into()]);
        }
    }

    /// Whether actions run inside the game's scripts (where every script command works) when a
    /// script is ticking them; otherwise from the input handler, outside any script.
    pub fn run_in_scripts(&self) -> bool {
        self.state.borrow().run_in_scripts
    }

    /// Changes [`Game::run_in_scripts`]. Takes effect within half a second.
    pub fn set_run_in_scripts(&self, on: bool) {
        self.state.borrow_mut().run_in_scripts = on;
    }

    /// Whether this action is running inside a game script right now.
    pub fn inside_script(&self) -> bool {
        zrox_rt::script_tick::in_tick()
    }

    /// Shows a short message on screen, the way the game shows its own hints; it stays up for a
    /// time that follows its length.
    pub fn notify(&self, text: &str) -> Result<()> {
        // The game shows its messages under the menu: while the menu is open, above it instead.
        if crate::menu::is_open() {
            crate::menu::post_notice(text);
            return Ok(());
        }
        if engine::show_text(text) {
            Ok(())
        } else {
            Err(Error::NotInGame)
        }
    }

    /// The game clock: (hour, minute).
    pub fn clock(&self) -> (u32, u32) {
        engine::clock()
    }

    /// Sets the time of day.
    pub fn set_clock(&self, hour: u32, minute: u32) -> Result<()> {
        if hour >= 24 || minute >= 60 {
            return Err(Error::InvalidArgument("the time is 0:00 to 23:59"));
        }
        engine::set_clock(hour, minute);
        Ok(())
    }

    /// Stops the clock (`true`) or lets it run again. Held until switched off.
    pub fn freeze_clock(&self, frozen: bool) {
        engine::set_clock_frozen(frozen);
        let mut s = self.state.borrow_mut();
        s.world.clock_frozen = frozen;
        s.world.checked = self.now;
    }

    /// Whether the clock is stopped.
    pub fn is_clock_frozen(&self) -> bool {
        engine::clock_frozen()
    }

    /// The weather types the game has: (name hash, name). The name is empty for types Z-ROX doesn't
    /// know a name for.
    pub fn weather_types(&self) -> Vec<(u32, &'static str)> {
        use zrox_rt::layout::game::WEATHER_NAMES;
        engine::weather_types()
            .into_iter()
            .map(|h| (h, WEATHER_NAMES.iter().find(|&&(n, _)| n == h).map_or("", |&(_, name)| name)))
            .collect()
    }

    /// Changes the weather now (`hash` from [`Game::weather_types`]) and holds it until
    /// [`Game::clear_weather`].
    pub fn set_weather(&self, hash: u32) -> Result<()> {
        if !engine::set_weather(hash) {
            return Err(Error::InvalidArgument("the game has no such weather"));
        }
        let mut s = self.state.borrow_mut();
        s.world.weather = Some(hash);
        s.world.checked = self.now;
        Ok(())
    }

    /// The weather held with [`Game::set_weather`], if any.
    pub fn held_weather(&self) -> Option<u32> {
        self.state.borrow().world.weather
    }

    /// Lets the weather change by itself again.
    pub fn clear_weather(&self) {
        engine::clear_weather();
        self.state.borrow_mut().world.weather = None;
    }

    /// Slow motion: `Some(scale)` slows the game down (0.05 to 1.0; 0.3 is a common choice), `None`
    /// restores normal speed. Held until switched off.
    pub fn set_slow_motion(&self, scale: Option<f32>) -> Result<()> {
        if let Some(s) = scale {
            if !(0.05..=1.0).contains(&s) {
                return Err(Error::InvalidArgument("the slow-motion scale is 0.05 to 1.0"));
            }
        }
        if !engine::set_time_scale(scale.unwrap_or(1.0)) {
            return Err(Error::Refused("the game is controlling time right now"));
        }
        self.state.borrow_mut().world.time_scale = scale;
        Ok(())
    }

    /// The slow-motion scale set with [`Game::set_slow_motion`], if any.
    pub fn slow_motion(&self) -> Option<f32> {
        self.state.borrow().world.time_scale
    }

    /// The player's map waypoint (x, y), if one is set.
    pub fn waypoint(&self) -> Option<(f32, f32)> {
        engine::waypoint()
    }

    /// Removes the ambient vehicles and people within `radius` metres of the player (not the
    /// player's vehicle, nothing a mission owns). Returns how many (vehicles, people) were removed;
    /// people are removed a few at a time, so repeat for a crowded area.
    pub fn clear_area(&self, radius: f32) -> Result<(u32, u32)> {
        self.clear_area_filtered(radius, true, true)
    }

    /// Clears the chosen kinds of ambient entities while retaining the player's current vehicle
    /// and mission entities, with the same limits as [`Game::clear_area`].
    pub fn clear_area_filtered(&self, radius: f32, vehicles: bool, peds: bool) -> Result<(u32, u32)> {
        if !(0.0..=500.0).contains(&radius) {
            return Err(Error::InvalidArgument("the radius is 0 to 500 m"));
        }
        let me = self.player()?;
        let ped = me.live()?;
        let keep = me.vehicle()?.map_or(0, |v| v.ptr);
        // SAFETY: `live` checked the ped; `keep` is the player's live vehicle or 0.
        Ok(unsafe { engine::clear_area(engine::position(ped), radius, ped, keep, vehicles, peds) })
    }

    /// The local player. [`Error::NotInGame`] while there is none.
    pub fn player(&self) -> Result<Player<'_>> {
        let ped = Ped::from_ptr(engine::local_ped()).ok_or(Error::NotInGame)?;
        Ok(Player {
            ped,
            state: self.state,
            now: self.now,
        })
    }

    /// Spawns a vehicle of a loaded vehicle model at `at`, facing `heading` (radians), and returns it.
    ///
    /// If the model isn't in memory Z-ROX requests it and returns [`Error::ModelStreaming`];
    /// returned from an action, that makes Z-ROX retry the action until the model is in or
    /// `zrox.model_wait_ms` has passed.
    pub fn spawn_vehicle(&self, model: Model, at: Vec3, heading: f32) -> Result<Vehicle<'_>> {
        if !at.is_finite() || !heading.is_finite() {
            return Err(Error::InvalidArgument("position and heading must be finite"));
        }
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        self.ensure_loaded(model, info)?;
        let created = engine::create_vehicle(info.id, at, heading);
        self.spawned(model);
        let (ptr, params) = created.ok_or(Error::Refused("vehicle creation"))?;
        if let Some(p) = params {
            self.state.borrow_mut().vehicle_params.push((p, self.now));
        }
        let v = Vehicle::from_ptr(ptr).ok_or(Error::Refused("vehicle creation"))?;
        self.state.borrow_mut().pending_vehicle_physics.push(PendingVehiclePhysics {
            veh: ptr,
            slot: v.slot(),
            since: self.now,
        });
        crate::log!("spawned {model} at ({:.1}, {:.1}, {:.1})", at.x, at.y, at.z);
        Ok(v)
    }

    /// Whether a vehicle can be got into: [`Game::spawn_vehicle`] puts a new vehicle into the world
    /// and wakes its physics over the next moments, and seating someone before that fails.
    pub fn vehicle_ready(&self, vehicle: &Vehicle<'_>) -> bool {
        let pending = self.state.borrow().pending_vehicle_physics.iter().any(|p| p.veh == vehicle.ptr);
        !pending && vehicle.velocity().is_ok()
    }

    /// Spawns through the game's factory so the vehicle gets its normal equipment and controls.
    /// The completion runs on the game thread with the exact created vehicle's handle, if any.
    pub fn spawn_factory_vehicle(
        &self, model: Model, config: Option<(u32, u32)>, at: Vec3, heading: f32,
        done: impl FnOnce(&Game<'_>, Option<crate::ScriptHandle>) -> Result<()> + 'static,
    ) -> Result<()> {
        if !at.is_finite() || !heading.is_finite() {
            return Err(Error::InvalidArgument("position and heading must be finite"));
        }
        self.spawn_factory_vehicle_with_placement(model, config, |_| Ok((at, heading)), done)
    }

    /// Resolves the spawn position after the vehicle model streams in, immediately before
    /// submitting the request to the factory.
    pub fn spawn_factory_vehicle_with_placement(
        &self, model: Model, config: Option<(u32, u32)>,
        place: impl FnOnce(&Game<'_>) -> Result<(Vec3, f32)>,
        done: impl FnOnce(&Game<'_>, Option<crate::ScriptHandle>) -> Result<()> + 'static,
    ) -> Result<()> {
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        self.ensure_loaded(model, info)?;
        let placement = place(self).and_then(|(at, heading)| {
            if !at.is_finite() || !heading.is_finite() {
                return Err(Error::InvalidArgument("position and heading must be finite"));
            }
            Ok((at, heading))
        });
        let (at, heading) = match placement {
            Ok(placement) => placement,
            Err(error) => {
                self.spawned(model);
                return Err(error);
            }
        };
        let request = engine::request_factory_vehicle(info.id, config, at, heading);
        self.spawned(model);
        let request = alloc::rc::Rc::new(request.ok_or(Error::Refused("the vehicle factory refused the request"))?);
        let pending = request.clone();
        self.when(
            10_000,
            move |_| pending.result().is_some_and(|ptr| ptr == 0 || Vehicle::from_ptr(ptr).is_some()),
            move |g, completed| {
                let vehicle = request.result()
                    .filter(|&ptr| completed && ptr != 0)
                    .and_then(Vehicle::from_ptr);
                let handle = vehicle.as_ref().and_then(|v| v.handle().ok());
                if let Some(v) = vehicle {
                    let setup = v.live().is_ok_and(|address| unsafe { engine::vehicle_has_factory_setup(address) });
                    crate::log!("factory spawned {model}; variation data {setup}; configuration {:?}", v.creation_config().ok().flatten());
                }
                done(g, handle)
            },
        );
        Ok(())
    }

    /// Asks the game to create a vehicle of `model` in configuration `config` (second choice
    /// `second`, 0 for none) at `at`, facing `heading` (radians), through the game's queued vehicle
    /// creator, the one the built-in vehicle cheats use (no running script needed): the
    /// configuration's look streams in first and the vehicle appears a moment later (find it with
    /// [`Vehicle::creation_config`]). Returns the game's request id.
    pub fn spawn_vehicle_configured(&self, model: Model, config: u32, second: u32, at: Vec3, heading: f32) -> Result<i32> {
        if config == 0 || !at.is_finite() || !heading.is_finite() {
            return Err(Error::InvalidArgument("a configuration id, and a finite position and heading"));
        }
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        self.ensure_loaded(model, info)?;
        let id = engine::request_vehicle_configured(info.id, config, second, at, heading);
        crate::log!("spawn: asked the game for {model} in configuration {config:08x}/{second:08x} at ({:.1}, {:.1}, {:.1}): request {id}", at.x, at.y, at.z);
        if id == -1 {
            return Err(Error::Refused("the game refused the vehicle request"));
        }
        Ok(id)
    }

    /// The closest vehicle to the player within `max_distance` metres, other than the one the player
    /// is in.
    pub fn nearest_vehicle(&self, max_distance: f32) -> Result<Vehicle<'_>> {
        if max_distance.is_nan() || max_distance < 0.0 {
            return Err(Error::InvalidArgument("max_distance must be >= 0"));
        }
        let me = self.player()?;
        let here = me.position()?;
        let mine = me.vehicle()?.map(|v| v.ptr);
        let mut best: Option<(f32, usize)> = None;
        for v in Pool::Vehicles.live() {
            if Some(v) == mine {
                continue;
            }
            // SAFETY: `live` only lists live pool slots.
            let d = unsafe { engine::position(v) }.distance(here);
            if d <= max_distance && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, v));
            }
        }
        best.and_then(|(_, v)| Vehicle::from_ptr(v)).ok_or(Error::NotFound)
    }

    /// Spawns a vehicle through the game's own vehicle cheat: the game loads the model (even one
    /// that isn't streamed in) and places the vehicle next to the player shortly after this returns.
    ///
    /// Differences from [`Game::spawn_vehicle`]: no handle is returned (the vehicle appears a moment
    /// later), the player is not seated, the previous cheat vehicle is removed, and, like the game's
    /// built-in cheats, it **increments the game's "cheats used" stat**, which may affect
    /// achievements.
    pub fn spawn_vehicle_cheat(&self, model: Model) -> Result<()> {
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        self.player()?;
        engine::cheat_spawn_vehicle(model.hash());
        crate::log!("asked the game's vehicle cheat for {model}");
        Ok(())
    }

    /// The highest wanted level the game currently allows (6 by default).
    pub fn max_wanted_level(&self) -> u32 {
        engine::max_wanted_level()
    }

    /// Sets the highest wanted level (0..=6). 0 means nobody can become wanted. Missions may set
    /// their own maximum, which replaces this.
    pub fn set_max_wanted_level(&self, max: u32) -> Result<()> {
        if max > MAX_WANTED_LEVEL {
            return Err(Error::InvalidArgument("the highest wanted level is 6"));
        }
        engine::set_max_wanted_level(max);
        Ok(())
    }
}

/// A ped (person) in the world. Derefs to [`Entity`] for what every entity has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ped<'g> {
    pub(crate) ptr: usize,
    pub(crate) slot: u32,
    ent: Entity<'g>,
}

impl<'g> Deref for Ped<'g> {
    type Target = Entity<'g>;
    fn deref(&self) -> &Entity<'g> {
        &self.ent
    }
}

impl<'g> Ped<'g> {
    pub(crate) fn from_ptr(ptr: usize) -> Option<Self> {
        if ptr == 0 {
            return None;
        }
        Pool::Peds
            .slot_of(ptr)
            .map(|slot| Self::from_entity(Entity::known(ptr, slot, EntityKind::Ped)))
    }

    /// A ped from an entity known to be one.
    pub(crate) fn from_entity(ent: Entity<'g>) -> Self {
        Self {
            ptr: ent.address(),
            slot: ent.slot(),
            ent,
        }
    }

    /// The ped as a plain entity.
    pub fn entity(&self) -> Entity<'g> {
        self.ent
    }

    /// Whether the ped still exists.
    pub fn is_alive(&self) -> bool {
        Pool::Peds.slot_of(self.ptr) == Some(self.slot)
    }

    pub(crate) fn live(&self) -> Result<usize> {
        if self.is_alive() {
            Ok(self.ptr)
        } else {
            Err(Error::EntityGone)
        }
    }

    pub fn position(&self) -> Result<Vec3> {
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::position(self.live()?) })
    }

    /// Heading in radians (0 = north, counter-clockwise).
    pub fn heading(&self) -> Result<f32> {
        Ok(unsafe { engine::heading(self.live()?) })
    }

    /// The point `distance` metres in front of the ped, at its height.
    pub fn ahead(&self, distance: f32) -> Result<Vec3> {
        Ok(self.position()? + math::forward(self.heading()?) * distance)
    }

    /// Moves the ped (instantly).
    pub fn teleport(&self, to: Vec3) -> Result<()> {
        if !to.is_finite() {
            return Err(Error::InvalidArgument("position must be finite"));
        }
        unsafe { engine::set_ped_position(self.live()?, to, true) };
        Ok(())
    }

    /// Turns the ped to face `heading` (radians).
    pub fn set_heading(&self, heading: f32) -> Result<()> {
        if !heading.is_finite() {
            return Err(Error::InvalidArgument("heading must be finite"));
        }
        unsafe { engine::set_ped_heading(self.live()?, math::wrap_angle(heading)) };
        Ok(())
    }

    pub fn model(&self) -> Result<Model> {
        Ok(Model::from_hash(unsafe { engine::model_of(self.live()?) }))
    }

    /// The vehicle the ped is in, if any.
    pub fn vehicle(&self) -> Result<Option<Vehicle<'_>>> {
        Ok(unsafe { engine::ped_vehicle(self.live()?) }.and_then(Vehicle::from_ptr))
    }
}

/// The local player: a [`Ped`] plus what only the player has.
#[derive(Clone, Copy)]
pub struct Player<'g> {
    ped: Ped<'g>,
    state: &'g RefCell<State>,
    now: u64,
}

impl<'g> Deref for Player<'g> {
    type Target = Ped<'g>;
    fn deref(&self) -> &Ped<'g> {
        &self.ped
    }
}

impl core::fmt::Debug for Player<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Player").field(&self.ped).finish()
    }
}

impl Game<'_> {
    /// Gives any ped (a companion, a spawned guard) a weapon with `ammo` rounds and has it draw
    /// it, as [`Player::give_weapon`] does for the player.
    pub fn give_weapon(&self, ped: &Ped<'_>, weapon: Weapon, ammo: u32) -> Result<()> {
        if !engine::weapon_exists(weapon.hash()) {
            return Err(Error::UnknownWeapon);
        }
        let p = ped.live()?;
        // SAFETY: `live` checked the ped.
        unsafe {
            let inv = engine::inventory(p);
            if inv == 0 {
                return Err(Error::NoInventory);
            }
            let had = engine::find_item(inv, weapon.hash()) != 0;
            if !engine::add_weapon_item(inv, weapon.hash(), ammo) && !had {
                return Err(Error::Refused("the inventory did not take the weapon"));
            }
        }
        self.state.borrow_mut().arming.push(Arming { ped: p, slot: ped.slot, weapon, since: self.now });
        Ok(())
    }
}

impl Player<'_> {
    /// Gives the player a weapon with `ammo` rounds and draws it.
    ///
    /// The weapon goes into the inventory the way a pickup does; the draw follows once the item
    /// appears (usually within a moment). Giving a weapon the player has adds the ammo.
    pub fn give_weapon(&self, weapon: Weapon, ammo: u32) -> Result<()> {
        if !engine::weapon_exists(weapon.hash()) {
            return Err(Error::UnknownWeapon);
        }
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        unsafe {
            let inv = engine::inventory(ped);
            if inv == 0 {
                return Err(Error::NoInventory);
            }
            let had = engine::find_item(inv, weapon.hash()) != 0;
            if !engine::add_weapon_item(inv, weapon.hash(), ammo) && !had {
                return Err(Error::Refused("the inventory did not take the weapon"));
            }
        }
        self.state.borrow_mut().arming.push(Arming {
            ped,
            slot: self.slot,
            weapon,
            since: self.now,
        });
        crate::log!("gave {weapon} with {ammo} rounds");
        Ok(())
    }

    /// Puts the player in the driver's seat of `vehicle`, at once.
    pub fn enter(&self, vehicle: &Vehicle<'_>) -> Result<()> {
        let (ped, veh) = (self.live()?, vehicle.live()?);
        if unsafe { engine::seat_ped(ped, veh, SEAT_DRIVER) } {
            Ok(())
        } else {
            Err(Error::Refused("the player can't be seated"))
        }
    }

    /// Makes the player take no damage at all (`true`) or normal damage again (`false`).
    ///
    /// Every hit the game routes through its damage events (gunfire, melee, explosions, fire,
    /// impacts, falls) is dropped: no health lost, no hit reaction, no death. It stays on across
    /// deaths, character changes and missions that reset it (Z-ROX re-applies it within a second)
    /// until switched off, which restores the player's own damage settings. A few scripted kills
    /// set the player dead directly and still work.
    pub fn set_invincible(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        let mut state = self.state.borrow_mut();
        // SAFETY: `live` checked the ped.
        unsafe {
            match (on, state.invincible.take()) {
                (true, Some(inv)) if (inv.ped, inv.slot) == (ped, self.slot) => state.invincible = Some(inv),
                (true, _) => state.invincible = Some(Invincible::apply(ped, self.slot, self.now)),
                (false, Some(inv)) if (inv.ped, inv.slot) == (ped, self.slot) => engine::set_damage_multipliers(ped, &inv.saved),
                (false, _) => {
                    if engine::damage_multipliers(ped) == Some(NO_DAMAGE) {
                        engine::set_damage_multipliers(ped, &[1.0; damage::TYPES]);
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether the player can take `weapon` now: it can be carried, fits the player's slots, and
    /// the player doesn't have it already.
    pub fn can_take_weapon(&self, weapon: Weapon) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::can_take_weapon(ped, weapon.hash()) })
    }

    /// Teleports the player to the map waypoint, in the vehicle they are in if any: high above it
    /// at once, then onto the ground as soon as the game has loaded it (within a few seconds).
    /// [`Error::NotFound`] without a waypoint.
    pub fn teleport_to_waypoint(&self) -> Result<()> {
        let (x, y) = engine::waypoint().ok_or(Error::NotFound)?;
        self.begin_ground_teleport(x, y, false)
    }

    /// Teleports to an approximate map position, returning to the start if its ground cannot load.
    pub fn teleport_to_ground(&self, x: f32, y: f32) -> Result<()> {
        self.begin_ground_teleport(x, y, true)
    }

    /// Abandons a queued landing before moving the player to another position.
    pub fn cancel_ground_teleport(&self) {
        self.state.borrow_mut().teleport = None;
    }

    fn begin_ground_teleport(&self, x: f32, y: f32, return_on_timeout: bool) -> Result<()> {
        if !x.is_finite() || !y.is_finite() {
            return Err(Error::InvalidArgument("map coordinates must be finite"));
        }
        let ped = self.live()?;
        let high = engine::terrain_height(x, y).map_or(1000.0, |h| h + 10.0);
        if let Some(v) = self.vehicle()? {
            // The vehicle, with whoever is in it.
            let return_position = return_on_timeout.then(|| v.entity().position()).transpose()?;
            v.entity().set_position(Vec3::new(x, y, high))?;
            self.state.borrow_mut().teleport = Some(Teleport {
                return_position,
                ped: v.ptr,
                slot: v.slot,
                vehicle: true,
                x,
                y,
                high,
                since: self.now,
            });
            crate::log!("teleport: to the waypoint at ({x:.1}, {y:.1}) in the vehicle, waiting at height {high:.1}");
            return Ok(());
        }
        let return_position = return_on_timeout.then(|| self.position()).transpose()?;
        // SAFETY: `live` checked the ped.
        unsafe { engine::set_ped_position(ped, Vec3::new(x, y, high), true) };
        self.state.borrow_mut().teleport = Some(Teleport {
            return_position,
            ped,
            slot: self.slot,
            vehicle: false,
            x,
            y,
            high,
            since: self.now,
        });
        crate::log!("teleport: to the waypoint at ({x:.1}, {y:.1}), waiting at height {high:.1}");
        Ok(())
    }

    /// Heals the player to full health, getting them up first if they are down.
    /// [`Error::Refused`] if they are already dying.
    pub fn heal(&self) -> Result<()> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        if unsafe { engine::heal(ped) } {
            Ok(())
        } else {
            Err(Error::Refused("the player is dying"))
        }
    }

    /// Infinite ammo (`true`): shots use no ammo, so weapons never need reloading, and reserve
    /// ammo never runs out. Kept on across deaths and character changes until switched off.
    pub fn set_infinite_ammo(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        if !unsafe { engine::set_infinite_ammo(ped, on) } {
            return Err(Error::NoInventory);
        }
        self.keep(|a| a.infinite_ammo = on);
        Ok(())
    }

    /// Turns the weapon slot limit on (`true`, the game's rule) or off (`false`).
    ///
    /// The game lets the player carry only so many weapons of each carry kind (in the supported
    /// build: one of the first kind and two each of the second and third; pistols are the second
    /// kind); a weapon of a full kind is refused ([`Player::give_weapon`] returns
    /// [`Error::Refused`]). With the limit off the inventory takes every weapon, and any of them
    /// can be drawn with [`Ped::select_weapon`]. Kept on the player's ped across deaths and character changes
    /// until turned back on.
    ///
    /// Turning the limit back on puts the game's limits back but takes no weapon away at once: the
    /// player keeps what they carry and new weapons of a full kind are refused again. The game's
    /// own limit setter (used by scripts and by an inventory reset) drops the weapons beyond the
    /// limit, so the extras can go the next time the game applies a limit itself. While the limit
    /// is off Z-ROX also raises the defaults and maxima that setter uses, so such a reset keeps
    /// every weapon.
    ///
    /// The setting lives in the ped's inventory, not in the mod: a mod that is unloaded or reloaded
    /// leaves the limit off until something turns it back on, and any mod (or a new copy of this
    /// one) can do that. Mods that disagree undo each other.
    ///
    /// ```ignore
    /// g.player()?.set_weapon_slot_limit(false)?; // carry everything
    /// ```
    pub fn set_weapon_slot_limit(&self, enabled: bool) -> Result<()> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        if !unsafe { engine::set_carry_limits_lifted(ped, !enabled) } {
            return Err(Error::NoInventory);
        }
        if enabled {
            // The ped the limit was kept on before, if it isn't this one (a ped set aside by a
            // character change) and still lives.
            let (old, old_slot) = {
                let s = self.state.borrow();
                (s.abilities.ped, s.abilities.slot)
            };
            if old != ped && old != 0 && Pool::Peds.slot_of(old) == Some(old_slot) {
                // SAFETY: the slot check proved `old` is still the same live ped.
                unsafe { engine::set_carry_limits_lifted(old, false) };
            }
        }
        self.keep(|a| a.carry_lifted = !enabled);
        crate::log!("weapon slot limit {}", if enabled { "on" } else { "off" });
        Ok(())
    }

    /// Whether the weapon slot limit applies to the player (`false` when it was turned off with
    /// [`Player::set_weapon_slot_limit`], by this mod or another).
    pub fn weapon_slot_limit(&self) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        unsafe { engine::carry_limits_lifted(ped) }.map(|lifted| !lifted).ok_or(Error::NoInventory)
    }

    /// Whether infinite ammo is on (as set with [`Player::set_infinite_ammo`]).
    pub fn has_infinite_ammo(&self) -> bool {
        self.state.borrow().abilities.infinite_ammo
    }

    /// Infinite stamina (`true`): sprinting, swimming and climbing never tire the player. Kept on
    /// until switched off.
    pub fn set_infinite_stamina(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        unsafe { engine::set_infinite_stamina(ped, on) };
        self.keep(|a| a.infinite_stamina = on);
        Ok(())
    }

    /// Whether the player's stamina never drains.
    pub fn has_infinite_stamina(&self) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::infinite_stamina(ped) })
    }

    /// Sets how fast the player sprints: 1.0 is normal, up to 2.0. Kept until set back to 1.0.
    pub fn set_run_speed(&self, multiplier: f32) -> Result<()> {
        if !(1.0..=2.0).contains(&multiplier) {
            return Err(Error::InvalidArgument("the run speed is 1.0 to 2.0"));
        }
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        if !unsafe { engine::set_run_multiplier(ped, multiplier) } {
            return Err(Error::Refused("the player has no player state"));
        }
        self.keep(|a| a.run = (multiplier != 1.0).then_some(multiplier));
        Ok(())
    }

    /// The run speed set with [`Player::set_run_speed`] (1.0 when not set).
    pub fn run_speed(&self) -> f32 {
        self.state.borrow().abilities.run.unwrap_or(1.0)
    }

    fn keep(&self, f: impl FnOnce(&mut Abilities)) {
        let mut state = self.state.borrow_mut();
        let a = &mut state.abilities;
        f(a);
        (a.ped, a.slot, a.checked) = (self.ptr, self.slot, self.now);
    }

    /// Whether the player takes no damage (set with [`Player::set_invincible`], or by the game).
    pub fn is_invincible(&self) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::damage_multipliers(ped) } == Some(NO_DAMAGE))
    }

    /// The current wanted level (0 = none, up to 6).
    pub fn wanted_level(&self) -> Result<u32> {
        let ped = self.live()?;
        Ok(unsafe { engine::wanted_level(ped) })
    }

    /// Sets the wanted level (0..=6), at once. Raising it above the current maximum raises the
    /// maximum. 0 clears it thoroughly, including the police's tasks on the player. Raising has no
    /// effect while the player is ignored by the police.
    pub fn set_wanted_level(&self, level: u32) -> Result<()> {
        if level > MAX_WANTED_LEVEL {
            return Err(Error::InvalidArgument("the highest wanted level is 6"));
        }
        let ped = self.live()?;
        unsafe { engine::set_wanted_level(ped, level) };
        Ok(())
    }

    /// Clears the wanted level, the way the game's clear-wanted script command does.
    pub fn clear_wanted_level(&self) -> Result<()> {
        let ped = self.live()?;
        unsafe { engine::clear_wanted_level(ped) };
        Ok(())
    }

    /// Whether the police ignore the player's crimes.
    pub fn ignored_by_police(&self) -> Result<bool> {
        let ped = self.live()?;
        unsafe { engine::ignored_by_police(ped) }.ok_or(Error::Refused("the player has no wanted state"))
    }

    /// Makes the police ignore (or stop ignoring) the player's crimes: crimes add no wanted level.
    /// A wanted level the player already has stays.
    pub fn set_ignored_by_police(&self, ignored: bool) -> Result<()> {
        let ped = self.live()?;
        if unsafe { engine::set_ignored_by_police(ped, ignored) } {
            Ok(())
        } else {
            Err(Error::Refused("the player has no wanted state"))
        }
    }

    /// "Never wanted": on, it clears the wanted level, sets the highest wanted level to 0 and makes
    /// the police ignore the player's crimes; off, it restores the maximum (6) and the police's
    /// attention. A mission that sets its own wanted level or maximum overrides it; switch it on
    /// again afterwards.
    pub fn never_wanted(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        unsafe {
            if on {
                engine::clear_wanted_level(ped);
            }
            engine::set_max_wanted_level(if on { 0 } else { MAX_WANTED_LEVEL });
        }
        self.set_ignored_by_police(on)
    }
}

/// A raw memory snapshot for finding where the game keeps something (a debug tool): the bytes at
/// each address, the first record being the object itself.
pub type MemorySnapshot = Vec<(usize, Vec<u8>)>;

/// The bytes at `addr` (up to `len`, readable only), then `follow_len` bytes at each distinct
/// data address (not code) that an aligned 8-byte value in them points to, up to `follow` of them.
pub fn snapshot_memory(addr: usize, len: usize, follow: usize, follow_len: usize) -> MemorySnapshot {
    let main = zrox_rt::sys::read_readable(addr, len);
    let mut targets: Vec<usize> = Vec::new();
    for c in main.chunks_exact(8) {
        let v = u64::from_le_bytes(c.try_into().unwrap_or([0; 8])) as usize;
        if targets.len() >= follow {
            break;
        }
        let inside = v >= addr && v < addr + main.len();
        if v % 8 == 0 && v > 0x1_0000 && v < 0x7FFF_FFFF_0000 && !inside && !targets.contains(&v) && zrox_rt::sys::is_readable_data(v) {
            targets.push(v);
        }
    }
    let mut out = alloc::vec![(addr, main)];
    for t in targets {
        let b = zrox_rt::sys::read_readable(t, follow_len);
        if !b.is_empty() {
            out.push((t, b));
        }
    }
    out
}

/// Labelled snapshots as a file: `VITSNAP2`, then per record a `u8` label length, the label, a
/// little-endian `u64` address, `u32` length and the bytes. A part's first record is labelled with
/// the part's name, the blocks it points to with `name>`.
pub fn encode_labelled(parts: &[(&str, MemorySnapshot)]) -> Vec<u8> {
    let mut out = Vec::from(&b"VITSNAP2"[..]);
    for (name, snap) in parts {
        for (i, (a, b)) in snap.iter().enumerate() {
            let label = if i == 0 { alloc::format!("{name}") } else { alloc::format!("{name}>") };
            out.push(label.len().min(255) as u8);
            out.extend_from_slice(&label.as_bytes()[..label.len().min(255)]);
            out.extend_from_slice(&(*a as u64).to_le_bytes());
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
    }
    out
}

/// A snapshot as a file: `VITSNAP1`, then per record a little-endian `u64` address, `u32` length
/// and the bytes.
pub fn encode_snapshot(s: &MemorySnapshot) -> Vec<u8> {
    let mut out = Vec::from(&b"VITSNAP1"[..]);
    for (a, b) in s {
        out.extend_from_slice(&(*a as u64).to_le_bytes());
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(b);
    }
    out
}

/// A vehicle in the world. Derefs to [`Entity`] for what every entity has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vehicle<'g> {
    ptr: usize,
    pub(crate) slot: u32,
    ent: Entity<'g>,
}

impl<'g> Deref for Vehicle<'g> {
    type Target = Entity<'g>;
    fn deref(&self) -> &Entity<'g> {
        &self.ent
    }
}

impl<'g> Vehicle<'g> {
    /// The configuration the vehicle was created with, `(configuration id, second choice)`, when the
    /// game created it with one (not for vehicles Z-ROX created directly).
    pub fn creation_config(&self) -> Result<Option<(u32, u32)>> {
        let v = self.ent.live()?;
        // SAFETY: `live` checked the vehicle.
        Ok(unsafe { engine::vehicle_creation_config(v) })
    }

    /// The vehicle's components by name, with their addresses (debugging: memory snapshots).
    pub fn component_addresses(&self) -> Result<Vec<(&'static str, usize)>> {
        let v = self.ent.live()?;
        // SAFETY: `live` checked the vehicle.
        Ok(unsafe { engine::vehicle_components(v) }.into_iter().filter(|(_, a)| *a != 0).collect())
    }

    pub(crate) fn from_ptr(ptr: usize) -> Option<Self> {
        if ptr == 0 {
            return None;
        }
        Pool::Vehicles
            .slot_of(ptr)
            .map(|slot| Self::from_entity(Entity::known(ptr, slot, EntityKind::Vehicle)))
    }

    /// A vehicle from an entity known to be one.
    pub(crate) fn from_entity(ent: Entity<'g>) -> Self {
        Self {
            ptr: ent.address(),
            slot: ent.slot(),
            ent,
        }
    }

    /// The vehicle as a plain entity.
    pub fn entity(&self) -> Entity<'g> {
        self.ent
    }

    /// Whether the vehicle still exists.
    pub fn is_alive(&self) -> bool {
        Pool::Vehicles.slot_of(self.ptr) == Some(self.slot)
    }

    pub(crate) fn live(&self) -> Result<usize> {
        if self.is_alive() {
            Ok(self.ptr)
        } else {
            Err(Error::EntityGone)
        }
    }

    pub fn position(&self) -> Result<Vec3> {
        Ok(unsafe { engine::position(self.live()?) })
    }

    pub fn heading(&self) -> Result<f32> {
        Ok(unsafe { engine::heading(self.live()?) })
    }

    pub fn model(&self) -> Result<Model> {
        Ok(Model::from_hash(unsafe { engine::model_of(self.live()?) }))
    }

    /// Repairs how the vehicle looks (dents, glass, loose parts) without restoring its health. The
    /// repair shows on the next frame.
    pub fn fix_looks(&self) -> Result<()> {
        self.fix_looks_with(true)
    }

    /// [`Vehicle::fix_looks`]; `parts`: also restore its parts (doors, bumpers, ...).
    pub fn fix_looks_with(&self, parts: bool) -> Result<()> {
        // SAFETY: `live` checked the vehicle.
        if unsafe { engine::fix_vehicle_looks_with(self.live()?, parts) } {
            Ok(())
        } else {
            Err(Error::Refused("the game's repair systems aren't ready"))
        }
    }

    /// A number that changes whenever the vehicle takes damage (compare two readings).
    pub fn damage_mark(&self) -> Result<u64> {
        // SAFETY: `live` checked the vehicle.
        Ok(unsafe { engine::vehicle_damage_mark(self.live()?) })
    }

    /// Repairs the vehicle fully and cleans it, the way the game's own repair does. The repair
    /// shows on the next frame.
    pub fn repair(&self) -> Result<()> {
        // SAFETY: `live` checked the vehicle.
        unsafe { engine::repair_vehicle(self.live()?) };
        Ok(())
    }

    /// Puts the vehicle back on its wheels on the ground, keeping its heading.
    pub fn flip_upright(&self) -> Result<()> {
        // SAFETY: `live` checked the vehicle.
        if unsafe { engine::flip_upright(self.live()?) } {
            Ok(())
        } else {
            Err(Error::Refused("this kind of vehicle can't be flipped"))
        }
    }

    /// Sends the vehicle forward at `speed` metres per second (e.g. 40.0 for about 145 km/h).
    pub fn boost(&self, speed: f32) -> Result<()> {
        if !speed.is_finite() || !(0.0..=150.0).contains(&speed) {
            return Err(Error::InvalidArgument("the speed is 0 to 150 m/s"));
        }
        // SAFETY: `live` checked the vehicle.
        if unsafe { engine::set_forward_speed(self.live()?, speed) } {
            Ok(())
        } else {
            Err(Error::Refused("the vehicle has no physics"))
        }
    }

    /// Makes the vehicle take no damage (`true`) or normal damage again (`false`). The game keeps
    /// the setting for as long as the vehicle exists.
    pub fn set_invincible(&self, on: bool) -> Result<()> {
        let bits = if on { zrox_rt::layout::game::VEH_DAMAGE_PROOF_ALL } else { 0 };
        // SAFETY: `live` checked the vehicle.
        let proofed = unsafe { engine::set_vehicle_damage_proof(self.live()?, bits) };
        // The game's own switches too: the entity's invincibility, and no visible damage while on.
        let handle = self.handle()?;
        let mut args = zrox_rt::command::Args::new();
        args.handle(handle).bool(on);
        // SAFETY: verified natives, with (Handle, bool).
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_ENTITY_INVINCIBLE, &args, 0) };
        let mut args = zrox_rt::command::Args::new();
        args.handle(handle).bool(!on);
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED, &args, 0) };
        if proofed {
            Ok(())
        } else {
            Err(Error::Refused("the vehicle has no damage state"))
        }
    }

    /// Whether the vehicle takes no damage.
    pub fn is_invincible(&self) -> Result<bool> {
        // SAFETY: `live` checked the vehicle.
        Ok(unsafe { engine::vehicle_damage_proof(self.live()?) } == Some(zrox_rt::layout::game::VEH_DAMAGE_PROOF_ALL))
    }
}
