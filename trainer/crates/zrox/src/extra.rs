//! Extra powers: animations, stances, doors, neon, lights, fuel, freezing, world gravity, water,
//! vision modes and more, through game functions Menyoo DX12 mapped (MIT, (c) 2026 joeplenty,
//! <https://github.com/joeplenty/menyoo-dx12>).

use zrox_rt::engine::extra as raw;

use crate::{Entity, Game, Ped, Result, Vehicle};

pub use zrox_rt::engine::extra::PlayAnim;

impl Entity<'_> {
    pub(crate) fn set_model_swap_collision(&self, enabled: bool) -> Result<()> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?).bool(enabled).bool(enabled).bool(false);
        // SAFETY: (Handle, bool, bool, bool), verified against this game's handler.
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_ENTITY_COLLISION, &args, 0) };
        Ok(())
    }

    /// Enables or disables gravity for this entity.
    pub fn set_gravity(&self, enabled: bool) -> Result<()> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?).bool(enabled);
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_ENTITY_HAS_GRAVITY, &args, 0) };
        Ok(())
    }
}

impl Vehicle<'_> {
    /// Sets both turn signals. Both sides on enables the hazards.
    ///
    /// The game takes each side as a separate request, and switching one side off cancels the
    /// signal the vehicle is showing: so the sides going off are sent first and the sides going
    /// on last (Left used to send "left on, right off" and end up with nothing).
    pub fn set_turn_signals(&self, left: bool, right: bool) -> Result<()> {
        let vehicle = self.entity().handle()?;
        let sides = [(true, left), (false, right)];
        for (side, enabled) in sides.iter().filter(|(_, on)| !*on).chain(sides.iter().filter(|(_, on)| *on)) {
            let mut args = zrox_rt::command::Args::new();
            args.handle(vehicle).bool(*side).bool(*enabled);
            // SAFETY: (Handle, bool side, bool on), verified against this game's handler.
            unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_VEHICLE_INDICATOR_LIGHTS, &args, 0) };
        }
        Ok(())
    }

    /// Turns one turn signal on or off (`left`: the left one, else the right), leaving the other
    /// side alone.
    pub fn set_turn_signal(&self, left: bool, on: bool) -> Result<()> {
        let vehicle = self.entity().handle()?;
        let mut args = zrox_rt::command::Args::new();
        args.handle(vehicle).bool(left).bool(on);
        // SAFETY: (Handle, bool side, bool on), verified against this game's handler.
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_VEHICLE_INDICATOR_LIGHTS, &args, 0) };
        Ok(())
    }

    /// Enables or disables gravity for this vehicle.
    pub fn set_gravity(&self, enabled: bool) -> Result<()> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.entity().handle()?).bool(enabled);
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_VEHICLE_GRAVITY, &args, 0) };
        Ok(())
    }
}

/// A vehicle door, as the game numbers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    FrontLeft = 0,
    FrontRight = 1,
    RearLeft = 2,
    RearRight = 3,
    Hood = 4,
    Trunk = 5,
}

impl Door {
    pub const ALL: [Door; 6] = [Door::FrontLeft, Door::FrontRight, Door::RearLeft, Door::RearRight, Door::Hood, Door::Trunk];
}

/// A ped's stance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stance {
    Standing = 0,
    Crouch = 1,
    LowStealth = 2,
    Alert = 3,
    Prone = 4,
}

impl Entity<'_> {
    /// Changes the game's visibility flag for this entity.
    pub fn set_visible(&self, visible: bool) -> Result<()> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?).bool(visible);
        // SAFETY: (Handle, bool), verified against this game's handler.
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_ENTITY_VISIBLE, &args, 0) };
        Ok(())
    }

    /// Freezes the entity where it is (or lets it move again).
    pub fn freeze(&self, frozen: bool) -> Result<()> {
        let e = self.live()?;
        // SAFETY: `live` checked the entity.
        unsafe { raw::freeze(e, frozen) };
        Ok(())
    }
}

impl Ped<'_> {
    pub fn is_human(&self) -> Result<bool> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?);
        // SAFETY: (Handle) -> bool.
        Ok(unsafe { zrox_rt::command::call(&zrox_rt::layout::game::IS_PED_HUMAN, &args, 1) }.bool())
    }

    /// Whether the game's ped appearance system has finished building its render components.
    pub fn ready_to_render(&self) -> Result<bool> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?);
        // SAFETY: (Handle) -> bool.
        Ok(unsafe {
            zrox_rt::command::call(&zrox_rt::layout::game::IS_PED_READY_TO_RENDER, &args, 1)
        }.bool())
    }

    /// Plays an animation clip. Its dictionary is requested first: until it has loaded this
    /// returns `Ok(false)`; call again (each frame or so) until it returns `Ok(true)`.
    pub fn play_anim(&self, p: &PlayAnim) -> Result<bool> {
        let ped = self.live()?;
        if !raw::clip_dict_ready(p.dict) {
            return Ok(false);
        }
        // SAFETY: `live` checked the ped.
        Ok(unsafe { raw::play_anim(ped, p) })
    }

    /// Stops everything the ped is doing at once, animations included.
    pub fn stop_now(&self) -> Result<()> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        unsafe { raw::clear_tasks_now(ped) };
        Ok(())
    }

    /// Hands up for `ms` milliseconds (-1: until told otherwise).
    pub fn hands_up(&self, ms: i32) -> Result<bool> {
        let ped = self.live()?;
        Ok(unsafe { raw::hands_up(ped, ms) })
    }

    /// Cowers for `ms` milliseconds.
    pub fn cower(&self, ms: i32) -> Result<bool> {
        let ped = self.live()?;
        Ok(unsafe { raw::cower(ped, ms) })
    }

    pub fn set_stance(&self, stance: Stance) -> Result<()> {
        let ped = self.live()?;
        unsafe { raw::set_stance(ped, stance as u32) };
        Ok(())
    }

    /// Uses the nearest scenario point within `radius` (sit on a bench, lean on a wall, use an ATM).
    pub fn use_nearest_scenario(&self, radius: f32) -> Result<bool> {
        let ped = self.live()?;
        let p = self.position()?;
        Ok(unsafe { raw::use_nearest_scenario(ped, [p.x, p.y, p.z], radius) })
    }

    /// The ped's height in centimetres (120..=240).
    pub fn set_height_cm(&self, cm: u32) -> Result<bool> {
        let ped = self.live()?;
        Ok(unsafe { raw::set_height_cm(ped, cm) })
    }

    /// Gives the ped one of the game's own complete looks for its model (head, body and clothes),
    /// as the game does for the peds it spawns.
    pub fn drawable_ready(&self) -> Result<bool> {
        Ok(unsafe { zrox_rt::engine::entity_drawable_ready(self.entity().live()?) })
    }

    /// Ask the game to assemble a default appearance for this ped.
    pub fn random_look(&self) -> Result<()> {
        let ped = self.live()?;
        unsafe { raw::random_look(ped) };
        Ok(())
    }

    /// Gives the ped the key cloner and lockpick abilities.
    pub fn grant_key_cloner(&self) -> Result<bool> {
        let ped = self.live()?;
        Ok(unsafe { raw::grant_key_cloner(ped) })
    }

    /// Puts one of the game's ready-made outfits on the ped (by its hash). The game streams it in
    /// and dresses the ped a moment later; an outfit made for another character may not go on.
    pub fn wear_outfit(&self, outfit: u32) -> Result<bool> {
        let ped = self.live()?;
        Ok(unsafe { raw::wear_outfit(ped, outfit) })
    }

    /// Washes away blood, dirt and visible damage from the ped and their outfit.
    pub fn clean(&self) -> Result<()> {
        use zrox_rt::command::{call, Args};
        use zrox_rt::layout::game;

        const ALL_DAMAGE_ZONES: i32 = 17;
        let ped = self.handle()?;
        let mut args = Args::new();
        args.handle(ped);
        unsafe {
            call(&game::CLEAR_PED_BLOOD_DAMAGE, &args, 0);
            call(&game::CLEAR_PED_ENV_DIRT, &args, 0);

            let mut dirt = Args::new();
            dirt.handle(ped).f32(0.0);
            call(&game::SET_PED_OUTFIT_DIRT_LEVEL, &dirt, 0);

            // The engine stores surface marks in two separate damage layers.
            args.i32(ALL_DAMAGE_ZONES);
            call(&game::CLEAR_PED_SURFACE_DAMAGE_BY_ZONE, &args, 0);
            call(&game::CLEAR_PED_OVERLAY_DAMAGE_BY_ZONE, &args, 0);
        }
        Ok(())
    }

    /// For the player only: this frame's special flags (1 explosive ammo, 2 fire ammo,
    /// 4 explosive melee, 8 super jump). The game clears them every frame, so set them every frame.
    pub fn set_player_frame_flags(&self, flags: u8) -> Result<bool> {
        let ped = self.live()?;
        Ok(unsafe { raw::player_reset_flags(ped, flags) })
    }
}

impl Vehicle<'_> {
    /// Opens a door (`loose`: it swings) or shuts it.
    pub fn door(&self, door: Door, open: bool, loose: bool) -> Result<()> {
        self.set_door_position(door, open, loose, false)
    }

    /// Moves a door using the game's own script commands. Use instant placement for a door held open.
    pub fn set_door_position(&self, door: Door, open: bool, loose: bool, instantly: bool) -> Result<()> {
        use zrox_rt::layout::game as cmd;
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?).i32(door as i32);
        let command = if open {
            args.bool(loose);
            &cmd::SET_VEHICLE_DOOR_OPEN
        } else {
            &cmd::SET_VEHICLE_DOOR_SHUT
        };
        args.bool(instantly);
        unsafe { zrox_rt::command::call(command, &args, 0) };
        Ok(())
    }

    /// Controls the game's own hold-open flag for a vehicle door.
    pub fn keep_door_open(&self, door: Door, hold: bool) -> Result<()> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.entity().handle()?).i32(door as i32).bool(hold);
        // SAFETY: verified native, with (Handle, i32, bool).
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_VEHICLE_DOOR_KEEP_OPEN, &args, 0) };
        Ok(())
    }

    pub fn break_door(&self, door: Door) -> Result<()> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?).i32(door as i32).bool(false);
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_VEHICLE_DOOR_BROKEN, &args, 0) };
        Ok(())
    }

    /// Underglow tubes (left, right, front, back).
    pub fn set_neon(&self, sides: [bool; 4]) -> Result<bool> {
        let v = self.entity().live()?;
        Ok(unsafe { raw::neon(v, sides) })
    }

    /// Current underglow channels, if supported.
    pub fn neon_channels(&self) -> Result<Option<[bool; 4]>> {
        Ok(unsafe { raw::neon_channels(self.live()?) })
    }

    pub fn set_neon_colour(&self, r: u8, g_: u8, b: u8) -> Result<bool> {
        let v = self.entity().live()?;
        Ok(unsafe { raw::neon_colour(v, r, g_, b) })
    }

    pub fn wash(&self) -> Result<bool> {
        let v = self.entity().live()?;
        Ok(unsafe { raw::wash(v) })
    }

    /// Low-grip (drift) tyres.
    pub fn set_low_grip(&self, on: bool) -> Result<bool> {
        let v = self.entity().live()?;
        Ok(unsafe { raw::reduce_grip(v, on) })
    }

    /// Tyre grip multiplier (1 normal).
    pub fn set_grip(&self, mult: f32) -> Result<bool> {
        let v = self.entity().live()?;
        Ok(unsafe { raw::grip(v, mult) })
    }

    /// Window tint, 0 clear to 1 black.
    pub fn set_window_tint(&self, amount: f32) -> Result<bool> {
        let v = self.entity().live()?;
        Ok(unsafe { raw::window_tint(v, amount) })
    }

    pub fn set_headlights(&self, high_beams: bool, on: bool) -> Result<bool> {
        use zrox_rt::layout::game as cmd;
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?);
        let command = if high_beams {
            args.bool(on);
            &cmd::SET_VEHICLE_FULLBEAM
        } else {
            args.i32(if on { 2 } else { 1 });
            &cmd::SET_VEHICLE_LIGHTS
        };
        unsafe { zrox_rt::command::call(command, &args, 0) };
        self.set_headlight_channels(high_beams, on)
    }

    /// Inspects the low- and high-beam channels used for rendering.
    pub fn headlight_channels(&self) -> Result<Option<[bool; 2]>> {
        Ok(unsafe { raw::headlight_channels(self.live()?) })
    }

    /// Updates the render channel without requeuing the script's lighting override.
    pub fn set_headlight_channels(&self, high_beams: bool, on: bool) -> Result<bool> {
        Ok(unsafe { raw::lights(self.live()?, high_beams, on) })
    }

    pub fn siren_requested(&self) -> Result<Option<bool>> {
        Ok(unsafe { raw::siren_requested(self.live()?) })
    }

    /// Emergency lights and siren.
    pub fn set_siren(&self, on: bool) -> Result<bool> {
        let mut args = zrox_rt::command::Args::new();
        args.handle(self.handle()?).bool(on);
        unsafe { zrox_rt::command::call(&zrox_rt::layout::game::SET_VEHICLE_SIREN, &args, 0) };
        Ok(self.siren_requested()? == Some(on))
    }

    /// The tracker part installed on the vehicle, if any.
    pub fn tracker_part(&self) -> Result<Option<u32>> {
        let v = self.entity().live()?;
        Ok(Some(unsafe { raw::tracker_part(v) }).filter(|h| *h != 0))
    }

    /// Takes the tracker part off (so the vehicle can be sold) and blocks any tracker still
    /// counting down. Returns whether there was a part to take off, and whether a tracker was
    /// blocked.
    pub fn remove_tracker(&self) -> Result<(bool, bool)> {
        let v = self.entity().live()?;
        let part = unsafe { raw::tracker_part(v) };
        if part != 0 {
            unsafe { raw::remove_part(v, part) };
            if unsafe { raw::tracker_part(v) } != 0 {
                let _ = self.remove_custom_item(part);
            }
        }
        let jammed = unsafe { raw::jam_tracker(v) };
        let removed = part != 0 && unsafe { raw::tracker_part(v) } == 0;
        Ok((removed, jammed))
    }

    /// Clones the vehicle's key: the doors unlock and it starts without its key. Returns whether
    /// anything changed (false: it was already open and keyless).
    pub fn clone_key(&self) -> Result<bool> {
        let v = self.entity().live()?;
        Ok(unsafe { raw::clone_key(v) })
    }

    /// Fills every fuel tank.
    pub fn refuel(&self) -> Result<bool> {
        let v = self.entity().live()?;
        Ok(unsafe { raw::refuel(v) })
    }
}

impl Game<'_> {
    /// Every vehicle model with its type (0 car, 1 plane, 2 quad, 5 helicopter, 6 blimp, 7 bike,
    /// 8 bicycle, 9 boat, 10 canoe, 11 rowing boat, 12-14 train) and class (the game's order:
    /// 0 compact, 1 sedan, 2 SUV, 3 coupe, 4 muscle, 5 sports classic, 6 sports, 7 super,
    /// 8 motorcycle, 9 off-road, 10 industrial, 11 utility, 12 van, 13 cycle, 14 boat,
    /// 15 helicopter, 16 plane, 17 service, 18 emergency, 19 military, 20 commercial, 21 rail,
    /// 23 cart, 29 pickup; 255 when the class couldn't be found).
    pub fn vehicle_kinds(&self) -> alloc::vec::Vec<(crate::Model, u8, u8)> {
        zrox_rt::engine::vehicle_kinds().1.into_iter().map(|(h, t, c)| (crate::Model::from_hash(h), t, c)).collect()
    }

    /// Gravity for the whole world (1 normal, 0 none).
    pub fn set_world_gravity(&self, scale: f32) {
        raw::set_world_gravity(scale);
    }

    /// Detail distance for this frame (1 normal): call every frame to keep it.
    pub fn set_detail_scale_this_frame(&self, scale: f32) {
        raw::lod_scale_this_frame(scale);
    }

    /// Ocean waves: `None` the game's own, else 0 calm to 12 hurricane.
    pub fn set_sea_state(&self, state: Option<i32>) {
        raw::set_sea_state(state.unwrap_or(-1));
    }

    /// Raises or lowers all water, in metres (0 normal).
    pub fn set_water_offset(&self, metres: f32) {
        raw::set_water_height(metres);
    }

    pub fn set_night_vision(&self, on: bool) {
        raw::night_vision(on);
    }

    pub fn set_thermal_vision(&self, on: bool) {
        raw::thermal_vision(on);
    }
}

impl Game<'_> {
    /// Whether drain is disabled for the active story character's Focus meter.
    pub fn has_infinite_focus(&self) -> bool {
        zrox_rt::focus::enabled()
    }

    /// Stops Focus drain while leaving activation and recharge to the game.
    pub fn set_infinite_focus(&self, enabled: bool) -> Result<()> {
        zrox_rt::focus::set_enabled(enabled).map_err(|error| {
            crate::log!("Focus meter: {error}");
            crate::Error::Unsupported("the verified Focus meter hook is unavailable")
        })
    }
}
