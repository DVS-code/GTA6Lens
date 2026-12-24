//! Spawning peds and objects. [`Entity::delete`] removes them again.

use alloc::vec::Vec;

use zrox_rt::engine::{self, Pool};
use zrox_rt::layout::game::archetype;
use zrox_rt::math::Vec3;
use zrox_rt::ped_factory::{PedCreation, Start};
use zrox_rt::sys;

use crate::{Entity, EntityKind, Error, Flow, Game, Model, Object, Ped, Result, ScriptHandle};

/// The peds and objects this mod spawned that may still exist, `(address, slot)`: what
/// [`Entity::delete`] removes without the game's checks for its own population.
static SPAWNED: sys::Mutex<Vec<(usize, u32)>> = sys::Mutex::new(Vec::new());

/// Notes an entity this mod spawned (forgetting the ones that are gone).
fn mark_spawned(ptr: usize, slot: u32) {
    let mut s = SPAWNED.lock();
    s.retain(|&(p, sl)| Pool::Peds.slot_of(p) == Some(sl) || Pool::Objects.slot_of(p) == Some(sl));
    s.push((ptr, slot));
}

/// Whether this mod spawned the entity at `ptr` in `slot`; forgets it if so.
pub(crate) fn take_spawned(ptr: usize, slot: u32) -> bool {
    let mut s = SPAWNED.lock();
    match s.iter().position(|&e| e == (ptr, slot)) {
        Some(i) => {
            s.swap_remove(i);
            true
        }
        None => false,
    }
}

impl Game<'_> {
    /// Queues the game's full ped factory and waits for its default appearance to render.
    /// The callback receives the new ped's handle. An unsuccessful creation never transfers
    /// ownership to the callback.
    pub fn spawn_ped_async(
        &self,
        model: Model,
        at: Vec3,
        heading: f32,
        done: impl FnOnce(&Game<'_>, Result<ScriptHandle>) -> Result<()> + 'static,
    ) -> Result<()> {
        if !at.is_finite() || !heading.is_finite() {
            return Err(Error::InvalidArgument("position and heading must be finite"));
        }
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_PED {
            return Err(Error::WrongModelKind);
        }
        if self.state().borrow().ped_creation_pending {
            return Err(Error::Refused("a character is already being created"));
        }
        if let Some(request) = engine::request_population_outfit(info.id) {
            self.state().borrow_mut().ped_creation_pending = true;
            let request = alloc::rc::Rc::new(request);
            let loaded = request.clone();
            self.when(8_000, move |_| loaded.ready(), move |g, ready| {
                if ready {
                    if let Some(ped) = Ped::from_ptr(request.create(at, heading)) {
                        mark_spawned(ped.ptr, ped.slot);
                        let handle = match ped.handle() {
                            Ok(handle) => handle,
                            Err(error) => {
                                let _ = ped.entity().delete();
                                g.state().borrow_mut().ped_creation_pending = false;
                                return done(g, Err(error));
                            }
                        };
                        return finish_async_ped(g, ped, handle, g.current_script_id(), move |g, result| {
                            drop(request);
                            g.state().borrow_mut().ped_creation_pending = false;
                            done(g, result)
                        });
                    }
                }
                drop(request);
                g.queue_dressed_ped(model, at, heading, done)
            });
            return Ok(());
        }
        let loaded = self.request_model(model)?;
        self.state().borrow_mut().ped_creation_pending = true;
        if loaded {
            return self.queue_dressed_ped(model, at, heading, done);
        }
        self.when(8_000, move |g| g.is_model_loaded(model).unwrap_or(false), move |g, _| {
            // The factory can still handle models whose request did not report loaded.
            g.queue_dressed_ped(model, at, heading, done)
        });
        Ok(())
    }

    /// Keeps a model's native wardrobe loaded for an appearance edit.
    pub fn hold_population_outfit(&self, model: Model) -> Option<engine::PedOutfitRequest> {
        let info = engine::lookup_model(model.hash())?;
        if info.kind != archetype::TYPE_PED {
            return None;
        }
        engine::request_population_outfit(info.id)
    }

    fn queue_dressed_ped(
        &self,
        model: Model,
        at: Vec3,
        heading: f32,
        done: impl FnOnce(&Game<'_>, Result<ScriptHandle>) -> Result<()> + 'static,
    ) -> Result<()> {
        let in_script = self.inside_script();
        let mut owner = self.current_script_id();
        let start = |owner| {
            // SAFETY: called in a live script context, either directly or through run_as.
            unsafe { PedCreation::start(owner, model.hash(), at, heading) }
        };
        let mut job = if in_script { owner.map(start).unwrap_or(Start::NoContext) } else { Start::NoContext };
        if matches!(job, Start::NoContext | Start::NoTaskType) {
            let mut contexts = usize::from(matches!(job, Start::NoTaskType));
            let mut checked = usize::from(in_script && owner.is_some());
            for script in self.scripts().into_iter().filter(|s| Some(s.id()) != owner) {
                let Some(result) = script.run_as(|| start(script.id())) else { continue };
                checked += 1;
                if matches!(result, Start::NoTaskType) {
                    contexts += 1;
                } else if !matches!(result, Start::NoContext) {
                    owner = Some(script.id());
                    job = result;
                    break;
                }
            }
            if matches!(job, Start::NoContext | Start::NoTaskType) {
                crate::log!("ped factory {model}: checked {checked} script contexts; {contexts} live contexts lacked the ped task type");
            }
        }
        let Start::Pending(mut job) = job else {
            self.state().borrow_mut().ped_creation_pending = false;
            self.release_model(model);
            let reason = if matches!(job, Start::NoContext | Start::NoTaskType) {
                "no running game script can create a ped yet"
            } else {
                "the game declined ped creation"
            };
            return done(self, Err(Error::Refused(reason)));
        };
        let deadline = self.now_ms() + 15_000;
        let mut done = Some(done);
        self.every(80, move |g| {
            let mut poll = || {
                // SAFETY: called from a live script context under the script lock.
                unsafe { job.poll() }
            };
            let result = if g.inside_script() {
                poll()
            } else {
                let scripts = g.scripts();
                scripts.iter().find(|s| Some(s.id()) == owner).or_else(|| scripts.first())
                    .and_then(|script| script.run_as(poll)).flatten()
            };
            let Some(handle) = result else {
                if g.now_ms() >= deadline {
                    if let Some(done) = done.take() {
                        let _ = done(g, Err(Error::Refused("ped creation did not finish in time")));
                    }
                }
                // The game may still finish the task. Keep polling so the root and any late
                // entity get cleaned up instead of abandoning a task in the game heap.
                return Ok(Flow::Continue);
            };
            let ped = g.ped_from_handle(handle).filter(|p| p.model().ok() == Some(model));
            if let Some(ped) = &ped {
                mark_spawned(ped.ptr, ped.slot);
            }
            match (ped, done.take()) {
                (Some(ped), Some(done)) => {
                    finish_async_ped(g, ped, handle, owner, move |g, result| {
                        g.release_model(model);
                        g.state().borrow_mut().ped_creation_pending = false;
                        done(g, result)
                    })?;
                    return Ok(Flow::Stop);
                }
                (Some(ped), None) => { let _ = ped.entity().delete(); }
                (None, Some(done)) => {
                    g.release_model(model);
                    g.state().borrow_mut().ped_creation_pending = false;
                    done(g, Err(Error::Refused("the game did not create the requested ped")))?;
                    return Ok(Flow::Stop);
                }
                (None, None) => {}
            }
            g.release_model(model);
            g.state().borrow_mut().ped_creation_pending = false;
            Ok(Flow::Stop)
        });
        Ok(())
    }

    /// Spawns a ped of a ped model at `at`, facing `heading` (radians), and returns it.
    ///
    /// If the model isn't in memory Z-ROX requests it and returns [`Error::ModelStreaming`];
    /// returned from an action, that makes Z-ROX retry the action until the model is in or
    /// `zrox.model_wait_ms` has passed.
    pub fn spawn_ped(&self, model: Model, at: Vec3, heading: f32) -> Result<Ped<'_>> {
        if !at.is_finite() || !heading.is_finite() {
            return Err(Error::InvalidArgument("position and heading must be finite"));
        }
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_PED {
            return Err(Error::WrongModelKind);
        }
        self.ensure_loaded(model, info)?;
        let ptr = engine::create_ped(info.id, at, heading);
        self.spawned(model);
        let ped = Ped::from_ptr(ptr).ok_or(Error::Refused("ped creation"))?;
        mark_spawned(ptr, ped.slot);
        crate::log!("spawned ped {model} at ({:.1}, {:.1}, {:.1})", at.x, at.y, at.z);
        Ok(ped)
    }
}

fn finish_async_ped(
    g: &Game<'_>,
    ped: Ped<'_>,
    handle: ScriptHandle,
    owner: Option<u32>,
    done: impl FnOnce(&Game<'_>, Result<ScriptHandle>) -> Result<()> + 'static,
) -> Result<()> {
    if let Err(error) = ped.entity().set_visible(true) {
        let _ = ped.entity().delete();
        return done(g, Err(error));
    }
    let mut args = zrox_rt::command::Args::new();
    args.handle(handle).bool(true).bool(true);
    let keep = || {
        // SAFETY: (Handle, bool, bool), from a live script context.
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_ENTITY_AS_MISSION_ENTITY, &args, 0) };
    };
    if g.inside_script() {
        keep();
    } else if let Some(script) = g.scripts().into_iter().find(|s| Some(s.id()) == owner) {
        script.run_as(keep);
    }
    g.when(6_000, move |g| {
        g.ped_from_handle(handle).is_none_or(|p| p.ready_to_render().unwrap_or(false))
    }, move |g, ready| {
        let Some(ped) = g.ped_from_handle(handle) else { return done(g, Err(Error::EntityGone)) };
        if !ready {
            let _ = ped.entity().delete();
            return done(g, Err(Error::Refused("the character's appearance did not finish loading")));
        }
        let _ = ped.entity().set_visible(true);
        let _ = ped.entity().reset_alpha();
        done(g, Ok(handle))
    });
    Ok(())
}

impl Game<'_> {
    /// Spawns an object (a prop) of an object model at `at`, facing `heading` (radians).
    ///
    /// The model's data must be in memory: in practice, a prop of the same model is in the world
    /// near the player (see [`Game::objects_near`]); otherwise [`Error::ModelNotLoaded`]. (Props
    /// don't stream through model requests; loading an arbitrary prop model isn't supported yet.)
    pub fn spawn_object(&self, model: Model, at: Vec3, heading: f32) -> Result<Object<'_>> {
        self.object_of(model, at, heading, true)
    }

    /// GTA6Lens: as [`Game::spawn_object`], for a model that isn't in memory: the object is made
    /// and the game's own streaming brings its drawable (see [`Entity::drawable_ready`]).
    pub fn spawn_object_streaming(&self, model: Model, at: Vec3, heading: f32) -> Result<Object<'_>> {
        self.object_of(model, at, heading, false)
    }

    fn object_of(&self, model: Model, at: Vec3, heading: f32, loaded: bool) -> Result<Object<'_>> {
        if !at.is_finite() || !heading.is_finite() {
            return Err(Error::InvalidArgument("position and heading must be finite"));
        }
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind == archetype::TYPE_PED || info.kind == archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        // Props aren't streamed through model requests: their data is in memory when an object of
        // the same model is in the world with its drawable (or, for the few models the model store
        // tracks, when it says so).
        if loaded && !engine::model_loaded(info.id) && engine::object_model_in_use(model.hash()).is_none() {
            return Err(Error::ModelNotLoaded);
        }
        let ptr = engine::create_object(model.hash(), at, heading);
        let obj = Pool::Objects
            .slot_of(ptr)
            .filter(|_| ptr != 0)
            .map(|slot| Object::from_entity(Entity::known(ptr, slot, EntityKind::Object)))
            .ok_or(Error::Refused("object creation"))?;
        mark_spawned(ptr, obj.slot());
        crate::log!("spawned object {model} at ({:.1}, {:.1}, {:.1})", at.x, at.y, at.z);
        Ok(obj)
    }

    /// Like [`Game::spawn_object`], but standing on the ground below (or above) `at`: on loaded
    /// collision if there is some, else on the terrain height map.
    pub fn spawn_object_on_ground(&self, model: Model, at: Vec3, heading: f32) -> Result<Object<'_>> {
        let z = engine::ground_z(Vec3::new(at.x, at.y, at.z + 2.0))
            .or_else(|| engine::terrain_height(at.x, at.y))
            .unwrap_or(at.z);
        self.spawn_object(model, Vec3::new(at.x, at.y, z), heading)
    }

    /// The peds within `radius` metres of `center` other than the player, nearest first (none for
    /// a negative radius). [`Game::entities_near`] does this for any kind.
    pub fn peds_near(&self, center: Vec3, radius: f32) -> Vec<Ped<'_>> {
        let me = engine::local_ped();
        self.entities_near(EntityKind::Ped, center, radius)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.address() != me)
            .filter_map(|e| e.as_ped())
            .collect()
    }

    /// The objects within `radius` metres of `center`, nearest first (none for a negative radius).
    pub fn objects_near(&self, center: Vec3, radius: f32) -> Vec<Object<'_>> {
        self.entities_near(EntityKind::Object, center, radius)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|e| e.as_object())
            .collect()
    }
}
