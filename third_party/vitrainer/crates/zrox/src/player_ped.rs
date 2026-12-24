//! Move local control to a fully loaded ped and retain the original for restoration.

use zrox_rt::command::{self as raw, Args};
use zrox_rt::engine;
use zrox_rt::layout::game as cmd;
use zrox_rt::math::Vec3;

use crate::{Error, Flow, Game, Model, Ped, Result, ScriptHandle, Seat, Vehicle};

#[derive(Clone, Copy)]
struct Original {
    handle: ScriptHandle,
    persistent: Option<u32>,
    damage: Option<[f32; cmd::damage::TYPES]>,
    /// The story character's record made to name the played ped: the ped entity id it named
    /// before (the character's own) and the one it names now.
    story: Option<Story>,
}

#[derive(Clone, Copy)]
struct Story {
    own: u32,
    bound: u32,
}

#[derive(Default)]
pub(crate) struct Swap {
    original: Option<Original>,
    current: Option<ScriptHandle>,
    restoring: bool,
}

fn seat_of<'g>(ped: &'g Ped<'_>) -> Result<Option<(Vehicle<'g>, Seat)>> {
    let Some(vehicle) = ped.vehicle()? else { return Ok(None) };
    let seat = vehicle.occupants()?.into_iter().find(|(_, occupant)| occupant.address() == ped.address())
        .map(|(seat, _)| seat).ok_or(Error::Refused("the player is entering or leaving a vehicle"))?;
    Ok(Some((vehicle, seat)))
}

fn place(ped: &Ped<'_>, at: Vec3, heading: f32, seat: Option<(Vehicle<'_>, Seat)>) {
    if let Some((vehicle, seat)) = seat {
        if ped.put_in_vehicle(&vehicle, seat).is_ok() {
            return;
        }
    }
    let _ = ped.teleport(at);
    let _ = ped.set_heading(heading);
}

fn park(ped: &Ped<'_>, parked: bool, damage: Option<[f32; cmd::damage::TYPES]>) {
    let entity = ped.entity();
    let _ = entity.set_visible(!parked);
    let _ = entity.set_model_swap_collision(!parked);
    let _ = entity.freeze(parked);
    if let (Ok(ptr), Some(original)) = (entity.live(), damage) {
        let values = if parked { [0.0; cmd::damage::TYPES] } else { original };
        // SAFETY: the entity was checked live and this is its saved damage configuration.
        unsafe { engine::set_damage_multipliers(ptr, &values) };
    }
}

/// Whether a model played in place of Jason or Lucia is made their ped in the game's story record.
static STORY_IDENTITY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

impl Game<'_> {
    /// Turns on or off making a model played in place of Jason or Lucia their ped in the game's
    /// story record (on by default). Takes effect at the next model change.
    pub fn set_story_identity(&self, on: bool) {
        STORY_IDENTITY.store(on, core::sync::atomic::Ordering::Relaxed);
    }

    /// The script handle of story character `hash`'s persistent record.
    fn story_record(&self, hash: u32) -> Option<ScriptHandle> {
        let mut args = Args::new();
        args.u32(hash);
        // SAFETY: (u32 persistent character hash) -> persistent character handle.
        let record = unsafe { raw::call(&cmd::CREATE_PERSISTENT_CHARACTER, &args, 2) }.handle();
        (!record.is_none()).then(|| ScriptHandle(record.0))
    }

    /// Where story character `hash`'s record keeps its ped's entity id, and the id.
    fn story_ped_id(&self, hash: u32) -> Option<(usize, u32)> {
        let record = engine::perschar_record(self.story_record(hash)?.0);
        if record == 0 {
            return None;
        }
        // SAFETY: a record the game returned this frame.
        unsafe { engine::perschar_ped_id(record) }
    }

    /// Makes the game see `ped` as story character `hash` (its record names `ped`), so what the
    /// game ties to the character (phone, contacts, services) goes with the ped the player plays.
    /// Only when the record names `expected` now; reports the change, or why not.
    fn bind_story(&self, hash: u32, expected: u32, ped: &Ped<'_>) -> Option<u32> {
        let (at, id) = self.story_ped_id(hash)?;
        // SAFETY: the new ped was checked live by the caller.
        let new_id = unsafe { engine::ped_pool_handle(ped.address()) }?;
        if id != expected {
            crate::log!("story identity: the {hash:#010x} record names ped {id:#x}, not {expected:#x}; left as it was");
            return None;
        }
        // SAFETY: the record's ped reference, read just now; an entity id the record held before.
        unsafe { engine::wr(at, new_id) };
        if self.story_ped(hash, false).is_some_and(|p| p.address() == ped.address()) {
            crate::log!("story identity: the game sees the played model as the story character ({id:#x} -> {new_id:#x})");
            Some(new_id)
        } else {
            // SAFETY: as above.
            unsafe { engine::wr(at, id) };
            crate::log!("story identity: the record didn't resolve to the played model; put back");
            None
        }
    }

    /// Gives the story character's record its own ped back (if it still names the played one).
    fn unbind_story(&self, hash: u32, story: Story) {
        let Some((at, id)) = self.story_ped_id(hash) else { return };
        if id == story.bound {
            // SAFETY: the record's ped reference, read just now.
            unsafe { engine::wr(at, story.own) };
            crate::log!("story identity: the record names the character's own ped again");
        }
    }

    /// Returns a persistent character's current ped, optionally requesting its normal game spawn.
    pub fn story_ped(&self, hash: u32, spawn: bool) -> Option<Ped<'_>> {
        let mut args = Args::new();
        args.u32(hash);
        // SAFETY: (u32 persistent character hash) -> persistent character handle.
        let record = unsafe { raw::call(&cmd::CREATE_PERSISTENT_CHARACTER, &args, 2) }.handle();
        if record.is_none() {
            return None;
        }
        let mut args = Args::new();
        args.handle(record);
        // SAFETY: (persistent character handle) -> ped handle.
        let ped = unsafe { raw::call(&cmd::GET_PERSCHAR_PED, &args, 2) }.handle();
        if let Some(ped) = self.ped_from_handle(ped) {
            return Some(ped);
        }
        if !spawn {
            return None;
        }
        // SAFETY: (persistent character handle) -> ped handle, which may be empty until spawned.
        let ped = unsafe { raw::call(&cmd::FORCE_SPAWN_PERSCHAR, &args, 2) }.handle();
        self.ped_from_handle(ped)
    }

    /// Moves the camera and local player control to an existing ped.
    pub fn switch_player_to(&self, ped: &Ped<'_>) -> Result<()> {
        let mut args = Args::new();
        args.u32(0).handle(ped.handle()?).bool(true).bool(false).bool(false);
        // SAFETY: (player index, Handle ped, bool, bool, bool) -> bool.
        unsafe { raw::call(&cmd::CHANGE_PLAYER_PED, &args, 1) };
        if engine::local_ped() == ped.address() {
            Ok(())
        } else {
            Err(Error::Refused("the game did not move control to the requested character"))
        }
    }

    /// Asynchronously creates and adopts an unmodified model. To apply an outfit before the
    /// handoff, use the async factory and then call `adopt_player_model`.
    pub fn set_player_model(&self, model: Model) -> Result<()> {
        let me = self.player()?;
        let owner = me.handle()?;
        if me.model()? == model {
            return Ok(());
        }
        self.spawn_ped_async(model, me.position()? + Vec3::new(0.0, 0.0, 0.5), me.heading()?, move |g, result| {
            let ped = g.ped_from_handle(result?).ok_or(Error::EntityGone)?;
            if let Err(error) = g.adopt_player_model(owner, &ped) {
                let _ = ped.entity().delete();
                return Err(error);
            }
            Ok(())
        })
    }

    /// Adopts a newly created, fully rendered ped. Only the ped of `expected_player` can be
    /// replaced, so a queued model cannot take over a character selected by the game meanwhile.
    pub fn adopt_player_model(&self, expected_player: ScriptHandle, new: &Ped<'_>) -> Result<()> {
        let me = self.player()?;
        if me.handle()? != expected_player || me.address() == new.address() {
            return Err(Error::Refused("the active character changed during loading"));
        }
        if !new.ready_to_render()? {
            return Err(Error::Refused("the new character is still loading"));
        }
        let (position, heading, health) = (me.position()?, me.heading()?, me.health()?);
        let seat = seat_of(&me)?;
        let handle = new.handle()?;
        // SAFETY: me was checked live by `player()`.
        let previous_id = unsafe { engine::ped_pool_handle(me.address()) }.unwrap_or(0);
        let original = {
            let state = self.state().borrow();
            if state.player_swap.restoring {
                return Err(Error::Refused("the original character is being restored"));
            }
            state.player_swap.original.filter(|_| state.player_swap.current == Some(expected_player))
        };
        let original = match original {
            Some(original) => original,
            None => {
                let persistent = match me.model()?.hash() {
                    0xFBF1_DAE4_1545_B75D => Some(0x072B_3FF4),
                    0x6B13_B6B4_3F95_9856 => Some(0xD058_819F),
                    _ => None,
                };
                // SAFETY: me was checked live while reading its handle and model above.
                let damage = unsafe { engine::damage_multipliers(me.address()) };
                Original { handle: expected_player, persistent, damage, story: None }
            }
        };
        let mut original = original;
        new.entity().set_visible(true)?;
        new.entity().freeze(false)?;
        self.switch_player_to(new)?;
        if original.handle == expected_player {
            park(&me, true, original.damage);
            let _ = me.teleport(position - Vec3::new(0.0, 0.0, 25.0));
        } else {
            let _ = me.entity().delete();
        }
        place(new, position, heading, seat);
        if health > 0 {
            let _ = new.set_health(new.max_health().unwrap_or(health).max(health));
        }
        // Jason or Lucia with another body: the game keeps treating the player as them.
        if let Some(hash) = original.persistent.filter(|_| STORY_IDENTITY.load(core::sync::atomic::Ordering::Relaxed) || original.story.is_some()) {
            let expected = original.story.map_or(previous_id, |story| story.bound);
            original.story = match self.bind_story(hash, expected, new) {
                Some(bound) => Some(Story { own: original.story.map_or(previous_id, |story| story.own), bound }),
                None => {
                    if let Some(story) = original.story {
                        self.unbind_story(hash, story);
                    }
                    None
                }
            };
        }
        let _ = new.entity().set_visible(true);
        self.state().borrow_mut().player_swap = Swap { original: Some(original), current: Some(handle), restoring: false };
        let until = self.now_ms() + 2_000;
        self.every(200, move |g| {
            let Some(ped) = g.ped_from_handle(handle).filter(|p| p.address() == engine::local_ped()) else {
                return Ok(Flow::Stop);
            };
            let _ = ped.entity().set_visible(true);
            Ok(if g.now_ms() < until { Flow::Continue } else { Flow::Stop })
        });
        crate::log!("player model: now {}", new.model()?);
        Ok(())
    }

    /// Returns to the original character at the current position and seat. If the story system
    /// unloaded that character, asks its persistent record to bring it back.
    pub fn restore_player_model(&self) -> Result<()> {
        let (original, current) = {
            let state = self.state().borrow();
            let swap = &state.player_swap;
            if swap.restoring {
                return Ok(());
            }
            (swap.original.ok_or(Error::NotFound)?, swap.current)
        };
        // The story character's record gets its own ped back first.
        if let (Some(hash), Some(story)) = (original.persistent, original.story) {
            self.unbind_story(hash, story);
        }
        if let Some(ped) = self.ped_from_handle(original.handle) {
            return self.restore_model_to(original, current, &ped);
        }
        let hash = original.persistent.ok_or(Error::EntityGone)?;
        if let Some(ped) = self.story_ped(hash, true) {
            return self.restore_model_to(original, current, &ped);
        }
        self.state().borrow_mut().player_swap.restoring = true;
        self.when(4_000, move |g| g.story_ped(hash, false).is_some(), move |g, _| {
            g.state().borrow_mut().player_swap.restoring = false;
            if let Some(ped) = g.story_ped(hash, false) {
                return g.restore_model_to(original, current, &ped);
            }
            g.notify("The original character could not be loaded")
        });
        Ok(())
    }

    fn restore_model_to(&self, original: Original, current: Option<ScriptHandle>, ped: &Ped<'_>) -> Result<()> {
        let me = self.player()?;
        if me.address() != ped.address() && Some(me.handle()?) == current {
            let (at, heading) = (me.position()?, me.heading()?);
            let seat = seat_of(&me)?;
            self.switch_player_to(ped)?;
            park(ped, false, original.damage);
            let _ = me.entity().delete();
            place(ped, at, heading, seat);
        } else {
            park(ped, false, original.damage);
            if let Some(old) = current.and_then(|h| self.ped_from_handle(h)) {
                let _ = old.entity().delete();
            }
        }
        self.state().borrow_mut().player_swap = Swap::default();
        crate::log!("player model: restored original character");
        Ok(())
    }

    /// Keeps the original available and restores it if the swapped ped dies.
    pub fn maintain_player_model(&self) -> Result<()> {
        let (original, current, restoring) = {
            let state = self.state().borrow();
            let swap = &state.player_swap;
            (swap.original, swap.current, swap.restoring)
        };
        let Some(original) = original.filter(|_| !restoring) else { return Ok(()) };
        let me = self.player()?;
        if Some(me.handle()?) != current || me.health()? <= 0 {
            return self.restore_player_model();
        }
        if let Some(ped) = self.ped_from_handle(original.handle) {
            park(&ped, true, original.damage);
            let _ = ped.teleport(me.position()? - Vec3::new(0.0, 0.0, 25.0));
        }
        Ok(())
    }

    /// Whether the trainer currently retains an original character.
    pub fn player_model_changed(&self) -> bool {
        self.state().borrow().player_swap.original.is_some()
    }

    /// The original ped while it is parked during a model swap.
    pub fn parked_player(&self) -> Option<Ped<'_>> {
        let handle = self.state().borrow().player_swap.original?.handle;
        self.ped_from_handle(handle)
    }

    /// The original model while a full model swap is active.
    pub fn original_player_model(&self) -> Option<Model> {
        let original = self.state().borrow().player_swap.original?;
        if let Some(ped) = self.ped_from_handle(original.handle) {
            return ped.model().ok();
        }
        match original.persistent? {
            0x072B_3FF4 => Some(Model::from_hash(0xFBF1_DAE4_1545_B75D)),
            0xD058_819F => Some(Model::from_hash(0x6B13_B6B4_3F95_9856)),
            _ => None,
        }
    }
}
