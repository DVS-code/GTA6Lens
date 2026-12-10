//! Game functions first mapped by Menyoo DX12 (MIT, (c) 2026 joeplenty,
//! <https://github.com/joeplenty/menyoo-dx12>), called with the signatures its source uses.
//!
//! Entities are addresses (`usize`) or script handles (`[u64; 2]`), as in the rest of [`super`].

use zrox_layout::game as g;
use zrox_layout::Site;

use super::{entity_id, plausible, rd, script_handle, wr};
use crate::link::game_addr;

/// The 0x90-byte block `TASK_PLAY_ANIM` reads (layout from Menyoo DX12's `PlayAnimParams`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PlayAnim {
    _pad00: u64,
    pub dict: u32,
    pub clip: u32,
    pub start_phase: f32,
    pub rate: f32,
    pub weight: f32,
    pub filter: u32,
    pub blend_in: f32,
    pub blend_out: f32,
    pub duration_ms: i32,
    _pad2c: [u32; 2],
    pub misc_flags: u32,
    /// 1 looping, 2 hold the last frame.
    pub flags: u64,
    /// 0 whole body, 1 upper body only (the ped can walk).
    pub upper_body: u64,
    pub ai_flags: u64,
    pub blend_out_alt: f32,
    _pad54: u32,
    _pad58: [u64; 7],
}

const _: () = assert!(core::mem::size_of::<PlayAnim>() == 0x90);

impl PlayAnim {
    pub fn new(dict: u32, clip: u32, looped: bool, upper_body: bool, hold_last: bool) -> Self {
        PlayAnim {
            _pad00: 0,
            dict,
            clip,
            start_phase: 0.0,
            rate: 1.0,
            weight: 1.0,
            filter: 0,
            blend_in: 8.0,
            blend_out: 8.0,
            duration_ms: -1,
            _pad2c: [0; 2],
            misc_flags: 0,
            flags: (looped as u64) | ((hold_last as u64) << 1),
            upper_body: upper_body as u64,
            ai_flags: 0,
            blend_out_alt: 8.0,
            _pad54: 0,
            _pad58: [0; 7],
        }
    }
}

/// A 16-byte-aligned vector, as the game's script functions take them.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct V4([f32; 4]);

macro_rules! call {
    ($site:expr, fn($($a:ty),*) $(-> $r:ty)?) => {{
        let s: Site = $site;
        debug_assert!(s.is_known());
        #[allow(unused_unsafe)]
        let f = unsafe { core::mem::transmute::<usize, extern "C" fn($($a),*) $(-> $r)?>(game_addr(s.rva)) };
        f
    }};
}

/// Freezes (or unfreezes) an entity's physics in place.
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn freeze(ent: usize, frozen: bool) {
    if frozen {
        call!(g::MY_PHYS_FREEZE, fn(usize))(ent);
    } else {
        call!(g::MY_PHYS_UNFREEZE, fn(usize))(ent);
    }
}

/// Gives a ped one of the game's own complete looks for its model.
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn random_look(ped: usize) {
    call!(g::MY_SET_PED_RANDOM_VARIATION, fn(usize, u32, u32))(ped, 0, 0);
}

/// Washes blood, dirt and wounds off a ped.
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn clean_ped(ped: usize) {
    call!(g::MY_PED_CLEAN_DAMAGE, fn(u32))(entity_id(ped));
}

/// Sets the player's per-frame reset flags (1 explosive ammo, 2 fire ammo, 4 explosive melee,
/// 8 super jump) for this frame. The game clears them every frame.
///
/// # Safety
/// `ped` must be the live player ped.
pub unsafe fn player_reset_flags(ped: usize, flags: u8) -> bool {
    let info = call!(g::MY_GET_PLAYER_INFO, fn(usize) -> usize)(ped);
    if !plausible(info) {
        return false;
    }
    let a = info + 0x14;
    wr::<u8>(a, rd::<u8>(a) | flags);
    true
}

/// Asks for a clip dictionary; true once it is loaded.
pub fn clip_dict_ready(dict: u32) -> bool {
    if dict == 0 {
        return false;
    }
    if call!(g::MY_IS_CLIP_DICT_LOADED, fn(u32) -> u8)(dict) != 0 {
        return true;
    }
    call!(g::MY_REQUEST_CLIP_DICT, fn(u32, i16))(dict, 0);
    false
}

/// Plays an animation on a ped (its dictionary must be loaded: [`clip_dict_ready`]).
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn play_anim(ped: usize, p: &PlayAnim) -> bool {
    let h = script_handle(ped);
    if h[0] == 0 {
        return false;
    }
    call!(g::MY_TASK_PLAY_ANIM, fn(*const [u64; 2], *const PlayAnim))(&h, p);
    true
}

/// Clears all of a ped's tasks at once, animations included.
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn clear_tasks_now(ped: usize) {
    call!(g::MY_CLEAR_PED_TASKS_BOTH, fn(usize, u8, u8))(ped, 1, 1);
}

/// Hands up for `ms` (-1: until told otherwise).
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn hands_up(ped: usize, ms: i32) -> bool {
    let h = script_handle(ped);
    if h[0] == 0 {
        return false;
    }
    let none = [0u64; 2];
    call!(g::MY_TASK_HANDS_UP, fn(*const [u64; 2], i32, *const [u64; 2], i32, u32))(&h, ms, &none, 0, 0);
    true
}

/// Cowers for `ms`.
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn cower(ped: usize, ms: i32) -> bool {
    let h = script_handle(ped);
    if h[0] == 0 {
        return false;
    }
    let none = [0u64; 2];
    call!(g::MY_TASK_COWER, fn(*const [u64; 2], i32, *const [u64; 2], u32))(&h, ms, &none, 0);
    true
}

/// 0 standing, 1 crouch, 2 low stealth, 3 alert, 4 prone.
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn set_stance(ped: usize, stance: u32) {
    call!(g::MY_SET_PED_STANCE, fn(usize, u32, u8))(ped, stance.min(4), 1);
}

/// Uses the nearest scenario point (sit on a bench, lean on a wall, use an ATM) within `radius`.
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn use_nearest_scenario(ped: usize, at: [f32; 3], radius: f32) -> bool {
    let h = script_handle(ped);
    if h[0] == 0 {
        return false;
    }
    let v = V4([at[0], at[1], at[2], 0.0]);
    call!(g::MY_TASK_NEAREST_SCENARIO, fn(*const [u64; 2], *const V4, f32, i32, u8, u8, u8, u8))(
        &h,
        &v,
        radius.clamp(5.0, 80.0),
        -1,
        1,
        0,
        0,
        0,
    );
    true
}

/// A ped's height in centimetres (120..=240).
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn set_height_cm(ped: usize, cm: u32) -> bool {
    let h = script_handle(ped);
    h[0] != 0 && call!(g::MY_SET_PED_HEIGHT_CM, fn(*const [u64; 2], u32) -> u8)(&h, cm.clamp(120, 240)) != 0
}

/// Opens (`Some(loose)`) or shuts (`None`) a door; `break_off` breaks it off instead.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn door(veh: usize, door: i32, open: Option<bool>, break_off: bool) {
    if break_off {
        call!(g::MY_VEH_DOOR_BREAK, fn(usize, i32, u8))(veh, door, 0);
        return;
    }
    match open {
        Some(loose) => call!(g::MY_VEH_DOOR_OPEN, fn(usize, i32, u8, u8))(veh, door, loose as u8, 0),
        None => call!(g::MY_VEH_DOOR_SHUT, fn(usize, i32, u8))(veh, door, 0),
    }
}

fn with_handle(ent: usize, f: impl FnOnce(&[u64; 2])) -> bool {
    // SAFETY: callers pass live entities.
    let h = unsafe { script_handle(ent) };
    if h[0] == 0 {
        return false;
    }
    f(&h);
    true
}

/// Underglow tubes on or off (left, right, front, back).
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn neon(veh: usize, sides: [bool; 4]) -> bool {
    with_handle(veh, |h| {
        call!(g::MY_VEH_NEON_CHANNELS, fn(*const [u64; 2], u8, u8, u8, u8))(h, sides[0] as u8, sides[1] as u8, sides[2] as u8, sides[3] as u8)
    })
}

/// Underglow colour.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn neon_colour(veh: usize, r: u8, gr: u8, b: u8) -> bool {
    with_handle(veh, |h| call!(g::MY_VEH_NEON_COLOUR, fn(*const [u64; 2], u32, u32, u32))(h, r as u32, gr as u32, b as u32))
}

/// Washes a vehicle.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn wash(veh: usize) -> bool {
    with_handle(veh, |h| call!(g::MY_VEH_WASH, fn(*const [u64; 2]))(h))
}

/// Low-grip (drift) tyres.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn reduce_grip(veh: usize, on: bool) -> bool {
    with_handle(veh, |h| call!(g::MY_VEH_REDUCE_GRIP, fn(*const [u64; 2], u8))(h, on as u8))
}

/// Tyre grip multiplier (1 normal).
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn grip(veh: usize, mult: f32) -> bool {
    with_handle(veh, |h| call!(g::MY_VEH_GRIP_MULT, fn(*const [u64; 2], f32))(h, mult.clamp(0.1, 5.0)))
}

/// Window tint, 0 clear to 1 black.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn window_tint(veh: usize, amount: f32) -> bool {
    with_handle(veh, |h| call!(g::MY_VEH_WINDOW_TINT, fn(*const [u64; 2], f32))(h, amount.clamp(0.0, 1.0)))
}

/// Headlights (`high` false) or high beams on or off.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn lights(veh: usize, high: bool, on: bool) -> bool {
    let site = if high { g::MY_VEH_HIGHBEAMS } else { g::MY_VEH_HEADLIGHTS };
    with_handle(veh, |h| call!(site, fn(*const [u64; 2], u8))(h, on as u8))
}

/// Emergency lights and siren.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn siren(veh: usize, on: bool) -> bool {
    let comp = call!(g::MY_GET_VEH_ENGINE_COMP, fn(u32) -> usize)(entity_id(veh));
    if !plausible(comp) {
        return false;
    }
    call!(g::MY_VEH_SET_SIREN, fn(usize, u8))(comp, on as u8);
    true
}

/// Fills every fuel tank.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn refuel(veh: usize) -> bool {
    let comp = call!(g::MY_GET_VEH_FUEL_COMP, fn(u32) -> usize)(entity_id(veh));
    if !plausible(comp) {
        return false;
    }
    let count = rd::<u32>(comp + 0xC4);
    let tanks = rd::<usize>(comp + 0xC8);
    if count == 0 || count > 16 || !plausible(tanks) {
        return false;
    }
    call!(g::MY_VEH_SET_ALL_FUEL_TANKS, fn(u32, usize, f32))(count, tanks, 1.0);
    true
}

/// Takes an installed part off a vehicle (the way Menyoo DX12 removes trackers).
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn remove_part(veh: usize, item: u32) {
    let h = script_handle(veh);
    if h[0] != 0 {
        call!(g::MY_VEH_REMOVE_MOD_ITEM, fn(*const [u64; 2], u32))(&h, item);
    }
}

/// The tracker part a vehicle has installed (0 for none).
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn tracker_part(veh: usize) -> u32 {
    let mut out = 0u32;
    call!(g::MY_GET_VEH_MOD_BY_CAT, fn(*mut u32, u32, u32) -> usize)(&mut out, entity_id(veh), g::VEHICLE_TRACKER_CATEGORY);
    out
}

/// Blocks a vehicle's tracker and stops its countdown; true if the vehicle has a tracker
/// component.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn jam_tracker(veh: usize) -> bool {
    let comp = call!(g::MY_GET_VEH_TRACKER_COMP, fn(u32) -> usize)(entity_id(veh));
    if !plausible(comp) {
        return false;
    }
    let flags = comp + 0x168;
    wr::<u8>(flags, (rd::<u8>(flags) | 0x40) & !0x10);
    wr::<u32>(comp + 0x160, 0);
    true
}

/// "Clones the key" of a vehicle the way Menyoo DX12 does: sets its ignition's keyless-bypass bit
/// (telling the vehicle, as the game does, which bits changed), clears its immobilizer bits, and
/// unlocks its doors. Returns whether anything changed.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn clone_key(veh: usize) -> bool {
    let id = entity_id(veh);
    let mut changed = false;
    // 1. The ignition (it sits in the fuel component): bit 2 bypassed, bits 12, 13, 19 locks.
    let ign = call!(g::MY_GET_VEH_FUEL_COMP, fn(u32) -> usize)(id);
    if plausible(ign) {
        let at = ign + 0x10;
        let old = rd::<u32>(at);
        let new = (old | 1 << 2) & !(1 << 12 | 1 << 13 | 1 << 19);
        if new != old {
            wr::<u32>(at, new);
            changed = true;
            let (a, b, f) = (rd::<usize>(ign + 0x18), rd::<usize>(ign + 0x28), rd::<usize>(ign + 0x30));
            if (a | b) != 0 && plausible(f) {
                let notify = core::mem::transmute::<usize, extern "C" fn(usize, u32)>(f);
                for bit in [2u32, 12, 13, 19] {
                    if (old ^ new) & (1 << bit) != 0 {
                        notify(ign + 0x18, bit);
                    }
                }
            }
        }
    }
    // 2. The doors.
    let seats = call!(g::MY_GET_VEH_SEAT_MGR, fn(u32) -> usize)(id);
    if plausible(seats) && rd::<u32>(seats + 0xF4C) >= 2 {
        wr::<u32>(seats + 0xF4C, 1);
        changed = true;
    }
    let locks = call!(g::MY_GET_VEH_DOOR_LOCK_COMP, fn(u32) -> usize)(id);
    if plausible(locks) {
        let old = rd::<u32>(locks + 0x60);
        if old & 0x38 != 0 || old & 7 >= 2 {
            wr::<u32>(locks + 0x60, (old & !0x3F) | 1);
            changed = true;
        }
    }
    changed
}

/// Gives a ped the key cloner and lockpick abilities.
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn grant_key_cloner(ped: usize) -> bool {
    let comp = call!(g::MY_GET_PED_CAP_COMP, fn(u32) -> usize)(entity_id(ped));
    if !plausible(comp) {
        return false;
    }
    let at = comp + 0x2F0;
    wr::<u32>(at, rd::<u32>(at) | 1 << 20 | 1 << 8);
    true
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct OutfitHandle {
    outfit: u32,
    key: u32,
    flags: u32,
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct Zero32([u64; 4]);

/// Puts one of the game's ready-made outfits (by hash) on a ped, streaming it in first. Returns
/// false if the ped has no model information.
///
/// # Safety
/// `ped` must be a live ped.
pub unsafe fn wear_outfit(ped: usize, outfit: u32) -> bool {
    let info = rd::<usize>(ped + 0x20);
    if !plausible(info) || outfit == 0 {
        return false;
    }
    let model_id = rd::<u32>(info + 0x5C);
    let mut h = OutfitHandle::default();
    call!(g::MY_LOOKUP_OUTFIT, fn(*mut OutfitHandle, u32, u32) -> usize)(&mut h, model_id, outfit);
    if h.outfit == 0 {
        return false;
    }
    let mut token = [0u32; 4];
    let zero = Zero32::default();
    call!(g::MY_STREAM_AND_APPLY_OUTFIT, fn(*mut [u32; 4], usize, u8, *const OutfitHandle, u8, *const Zero32))(
        &mut token, ped, 2, &h, 0, &zero,
    );
    true
}

/// Gravity for the whole world (1 normal).
pub fn set_world_gravity(scale: f32) {
    call!(g::MY_SET_WORLD_GRAVITY, fn(f32))(scale.clamp(0.0, 3.0));
}

/// Detail distance for this frame (1 normal).
pub fn lod_scale_this_frame(scale: f32) {
    call!(g::MY_OVERRIDE_LODSCALE, fn(f32))(scale.clamp(0.1, 3.0));
}

/// Ocean waves: -1 the game's own, 0 calm to 12 hurricane.
pub fn set_sea_state(state: i32) {
    call!(g::MY_SET_SEA_STATE, fn(i32))(state.clamp(-1, 12));
}

/// Raises or lowers all water, in metres (0 normal).
pub fn set_water_height(offset: f32) {
    call!(g::MY_SET_WATER_HEIGHT, fn(f32))(offset.clamp(-60.0, 150.0));
}

/// The game's night vision.
pub fn night_vision(on: bool) {
    call!(g::MY_NIGHT_VISION, fn(u8))(on as u8);
}

/// The game's thermal vision.
pub fn thermal_vision(on: bool) {
    call!(g::MY_THERMAL_VISION, fn(u8))(on as u8);
}
