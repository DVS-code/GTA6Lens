// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 DVS-code
//! Takes: the scene around the player, captured for the app and played back.
//!
//! The scene part of the shared block ([`Scene`], at [`SCENE_AT`]) has two halves:
//!
//!  - **Out** (the mod writes, seqlock `out_seq`): every game frame the camera on screen and the
//!    game clock; while the app asks (`watch`), ten times a second, the player, their vehicle and
//!    the peds and vehicles around them ([`Ent`], nearest first, at most [`MAX`]).
//!  - **In** (the app writes, seqlock `in_seq`): a mode and the scene as it should be now, which the
//!    app interpolates from the take it plays.
//!
//! Modes:
//!  - [`SM_OFF`]: nothing; leaving playback removes what the mod made and gives the world back
//!    (traffic, the clock, the player's controls).
//!  - [`SM_HOLD`]: everything is put exactly where the targets say and held there (the start of a
//!    take after Reset, or a paused take). A new `cmd` re-places everything.
//!  - [`SM_PLAY`]: everything is driven toward the targets the way SMMP-VI shows remote players and
//!    shared traffic: vehicles by velocity plus a correction (and a spin toward the target
//!    orientation), people on foot with the game's movement tasks at the recorded pace, a snap
//!    when either is too far off.
//!
//! While a take holds or plays, the game's own traffic and passers-by around the player are turned
//! down and removed, so the scene is the take's alone. Each recorded entity gets a stand-in of the
//! same model (the player keeps being the player; the vehicle they drove is reused when it is the
//! same model).

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use zrox::{Error, Gait, Game, Model, Ped, Rotation, ScriptHandle, Seat, Vec3, Vehicle};
use zrox_rt::math::{basis_of, wrap_angle};

/// Where the scene part starts in the block's allocation (after the camera's [`crate::Block`]).
pub const SCENE_AT: usize = 1024;
/// Entities per direction.
pub const MAX: usize = 128;

/// `Ent::kind`.
pub const K_PLAYER: u8 = 1;
pub const K_PED: u8 = 2;
pub const K_VEHICLE: u8 = 3;

/// `Ent::motion`: how a ped moves (from its speed; the game's own move blend isn't read).
pub const M_STILL: u8 = 0;
pub const M_WALK: u8 = 1;
pub const M_RUN: u8 = 2;
pub const M_SPRINT: u8 = 3;
pub const M_SEATED: u8 = 4;

/// `Ent::flags`.
pub const E_PLAYER_CAR: u8 = 1;
pub const E_DEAD: u8 = 2;

/// `Scene::mode`.
pub const SM_OFF: u32 = 0;
pub const SM_HOLD: u32 = 1;
pub const SM_PLAY: u32 = 2;

/// `Scene::warn` bits: what the mod couldn't do.
pub const W_SPAWN: u32 = 1; // a model couldn't be made
pub const W_SEAT: u32 = 2; // the player couldn't be seated
pub const W_CLOCK: u32 = 4; // the clock couldn't be set

/// One entity: 64 bytes.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Ent {
    pub key: u32,      // 0: unique while it lives (pool slot; vehicles tagged with bit 31)
    pub kind: u8,      // 4: K_*
    pub motion: u8,    // 5: M_*
    pub flags: u8,     // 6: E_*
    pub _pad: u8,      // 7
    pub model: u64,    // 8
    pub driver: u64,   // 16: vehicles: the driver's model (0: none, or the player)
    pub ride: u32,     // 24: peds: the key of the vehicle they sit in (0: on foot)
    pub pos: [f32; 3], // 28: metres, world
    pub rot: [f32; 3], // 40: pitch, roll, yaw (radians; yaw is the heading)
    pub vel: [f32; 3], // 52: m/s, world
}

#[repr(C)]
pub struct Scene {
    // ---- out: written by the mod (seqlock out_seq)
    pub out_seq: u32,         // 0
    pub out_frame: u32,       // 4: bumps with each capture of the entities
    pub out_t: f64,           // 8: the mod's clock when written (s)
    pub shown_pos: [f64; 3],  // 16: the camera on screen (ours or the game's)
    pub shown_rot: [f32; 3],  // 40: pitch, roll, yaw (radians)
    pub shown_fov: f32,       // 52
    pub clock: u32,           // 56: the game clock, seconds into the day
    pub out_n: u32,           // 60
    // ---- the mod's playback report (plain words)
    pub ack: u32,             // 64: the last `cmd` it acted on
    pub puppets: u32,         // 68: entities it drives now
    pub pending: u32,         // 72: targets it has no entity for yet
    pub warn: u32,            // 76: W_* since the last `cmd`
    // ---- in: written by the app (seqlock in_seq)
    pub in_seq: u32,          // 80
    pub mode: u32,            // 84: SM_*
    pub watch: u32,           // 88: 1: capture the entities
    pub cmd: u32,             // 92: bumped on Reset: everything placed afresh
    pub in_t: f64,            // 96: when the targets are for (the same clock as the mod's)
    pub want_clock: u32,      // 104: seconds into the day + 1 (0: leave the clock)
    pub in_n: u32,            // 108
    pub radius: f32,          // 112: capture radius (m)
    pub _pad: [u32; 3],       // 116
    pub out: [Ent; MAX],      // 128
    pub inp: [Ent; MAX],      // 128 + 64 * MAX
}

const _: () = {
    assert!(core::mem::size_of::<Ent>() == 64);
    assert!(core::mem::offset_of!(Scene, in_seq) == 80);
    assert!(core::mem::offset_of!(Scene, out) == 128);
    assert!(core::mem::size_of::<Scene>() == 128 + 2 * 64 * MAX);
    assert!(SCENE_AT >= core::mem::size_of::<crate::Block>());
    assert!(SCENE_AT + core::mem::size_of::<Scene>() <= crate::SIZE);
};

/// The app's words older than this (s) are ignored.
const STALE_S: f64 = 3.0;
/// Capture: this often (ms), and within this radius by default (m).
const CAPTURE_MS: u64 = 100;
const DEFAULT_RADIUS: f32 = 90.0;
/// The game's own traffic and people are removed this far round the player during playback (m).
const CLEAR_R: f32 = 220.0;
const CLEAR_MS: u64 = 250;
const DENSITY_MS: u64 = 2_000;
/// Entities made per tick (spawning is the expensive part); more while holding for a Reset.
const SPAWNS_PLAY: u32 = 2;
const SPAWNS_HOLD: u32 = 4;
/// Driving: too far off and it is put there; else velocity plus this much correction per metre.
const CAR_SNAP_M: f32 = 10.0;
const CAR_GAIN: f32 = 2.5;
const CAR_CORR_MAX: f32 = 10.0;
const CAR_TURN_GAIN: f32 = 4.0;
const CAR_TURN_SNAP: f32 = 0.6; // radians
/// On foot: snap past this (m); a fresh move order at least this often (ms).
const PED_SNAP_M: f32 = 4.0;
const PED_ORDER_MS: u64 = 500;
/// How far ahead of a moving ped its move order aims (s of its velocity).
const PED_LEAD_S: f32 = 0.5;
/// Holding: put back when further than this (m).
const HOLD_M: f32 = 0.25;

fn v3(a: [f32; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

fn arr(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

fn horiz(v: Vec3) -> f32 {
    libm::sqrtf(v.x * v.x + v.y * v.y)
}

fn motion_of(speed: f32) -> u8 {
    if speed < 0.4 {
        M_STILL
    } else if speed < 2.6 {
        M_WALK
    } else if speed < 5.6 {
        M_RUN
    } else {
        M_SPRINT
    }
}

/// The recorded pace as the game's move blend ratio (0 still .. 3 sprint), from the speed: walking
/// is about 1.5 m/s, running 4, sprinting 7.
fn blend_of(speed: f32) -> f32 {
    if speed < 1.5 {
        speed / 1.5
    } else if speed < 4.0 {
        1.0 + (speed - 1.5) / 2.5
    } else {
        (2.0 + (speed - 4.0) / 3.0).min(3.0)
    }
}

pub fn scene(block: usize) -> *mut Scene {
    (block + SCENE_AT) as *mut Scene
}

fn ped_of<'g>(g: &'g Game<'_>, h: Option<ScriptHandle>) -> Option<Ped<'g>> {
    g.entity_from_handle(h?).ok()?.as_ped()
}

fn veh_of<'g>(g: &'g Game<'_>, h: Option<ScriptHandle>) -> Option<Vehicle<'g>> {
    g.entity_from_handle(h?).ok()?.as_vehicle()
}

/// A stand-in the mod made for one recorded entity.
#[derive(Default)]
struct Puppet {
    kind: u8,
    model: u64,
    driver: u64,
    veh: Option<ScriptHandle>,
    ped: Option<ScriptHandle>,
    /// The player's own vehicle, adopted (never deleted).
    adopted: bool,
    walking: bool,
    standing: bool,
    order_at: u64,
    order_to: Vec3,
    retry_at: u64,
    failed: bool,
    killed: bool,
}

#[derive(Default)]
pub struct Director {
    mode: u32,
    cmd: u32,
    capture_at: u64,
    frame: u32,
    puppets: BTreeMap<u32, Puppet>,
    held: bool,
    density_at: u64,
    clear_at: u64,
    clock_was_frozen: Option<bool>,
    clock_set: u32,
    player_standing: bool,
    player_order_at: u64,
    player_order_to: Vec3,
    warn: u32,
    inbox: Vec<Ent>,
}

/// What the app asked for, copied out under its seqlock.
struct Wanted {
    mode: u32,
    watch: bool,
    cmd: u32,
    t: f64,
    clock: u32,
    radius: f32,
    ents: Vec<Ent>,
}

fn read_in(s: *mut Scene, with_ents: bool) -> Option<Wanted> {
    for _ in 0..8 {
        // SAFETY: our block; the app writes it from outside under in_seq.
        unsafe {
            let s1 = read_volatile(addr_of!((*s).in_seq));
            if s1 & 1 != 0 {
                core::hint::spin_loop();
                continue;
            }
            fence(Ordering::Acquire);
            let mode = read_volatile(addr_of!((*s).mode));
            let n = (read_volatile(addr_of!((*s).in_n)) as usize).min(MAX);
            let mut ents = Vec::new();
            if with_ents && mode != SM_OFF {
                ents.reserve(n);
                for i in 0..n {
                    ents.push(read_volatile(addr_of!((*s).inp[i])));
                }
            }
            let w = Wanted {
                mode,
                watch: read_volatile(addr_of!((*s).watch)) != 0,
                cmd: read_volatile(addr_of!((*s).cmd)),
                t: read_volatile(addr_of!((*s).in_t)),
                clock: read_volatile(addr_of!((*s).want_clock)),
                radius: read_volatile(addr_of!((*s).radius)),
                ents,
            };
            fence(Ordering::Acquire);
            if read_volatile(addr_of!((*s).in_seq)) == s1 {
                return Some(w);
            }
        }
    }
    None
}

impl Director {
    /// One game frame. `shown`: the camera on screen (position, rotation, fov). `in_game`: the
    /// player is in the world (not loading, not a cutscene).
    pub fn tick(&mut self, g: &Game<'_>, block: usize, shown: (Vec3, Rotation, f32), in_game: bool) {
        let s = scene(block);
        let ms = g.now_ms();
        let w = read_in(s, true);
        // The app rewrites its side at least twice a second while it records or plays: words older
        // than this were left by an app that closed or crashed, and are ignored.
        let live = w.as_ref().is_some_and(|w| crate::now_s() - w.t < STALE_S);
        let mut out: Option<Vec<Ent>> = None;
        if let Some(w) = &w {
            if w.watch && live && in_game && ms >= self.capture_at + CAPTURE_MS {
                self.capture_at = ms;
                let r = if w.radius > 5.0 && w.radius < 400.0 { w.radius } else { DEFAULT_RADIUS };
                out = Some(self.capture(g, r));
            }
        }
        self.publish(g, s, shown, out);

        let Some(w) = w else { return };
        let mode = if in_game && live { w.mode } else { SM_OFF };
        if mode == SM_OFF {
            if self.mode != SM_OFF {
                self.release(g);
                zrox::log!("take: playback ended, the world is the game's again");
            }
            self.mode = SM_OFF;
            self.report(s, 0);
            return;
        }
        if self.mode == SM_OFF {
            self.clock_was_frozen = Some(g.is_clock_frozen());
            zrox::log!("take: playback starts");
        }
        let fresh = w.cmd != self.cmd;
        if fresh {
            self.cmd = w.cmd;
            self.warn = 0;
            self.clock_set = 0;
            for p in self.puppets.values_mut() {
                p.failed = false;
                p.retry_at = 0;
                p.killed = false;
            }
        }
        self.mode = mode;
        self.hold_world(g, ms);
        // set on every Reset, then whenever the take's minute changes
        if w.clock != 0 && (fresh || self.clock_set == 0 || (w.clock - 1) / 60 != (self.clock_set - 1) / 60) {
            let secs = w.clock - 1;
            if g.set_clock((secs / 3600) % 24, (secs / 60) % 60).is_err() {
                self.warn |= W_CLOCK;
            }
            g.freeze_clock(true);
            self.clock_set = w.clock;
        }
        let dt = (crate::now_s() - w.t).clamp(0.0, 0.5) as f32;
        self.inbox = w.ents;
        let inbox = core::mem::take(&mut self.inbox);
        self.drive(g, &inbox, mode, dt);
        self.inbox = inbox;
        self.report(s, w.cmd);
    }

    fn report(&self, s: *mut Scene, cmd: u32) {
        let live = self.puppets.values().filter(|p| p.ped.is_some() || p.veh.is_some()).count() as u32;
        let pending = self.puppets.values().filter(|p| !p.failed && p.ped.is_none() && p.veh.is_none()).count() as u32;
        // SAFETY: our block (plain words the app reads).
        unsafe {
            write_volatile(addr_of_mut!((*s).puppets), live);
            write_volatile(addr_of_mut!((*s).pending), pending);
            write_volatile(addr_of_mut!((*s).warn), self.warn);
            write_volatile(addr_of_mut!((*s).ack), cmd);
        }
    }

    // -------------------------------------------------------------- capture

    fn capture(&mut self, g: &Game<'_>, radius: f32) -> Vec<Ent> {
        let mut list: Vec<(f32, Ent)> = Vec::new();
        let Ok(me) = g.player() else { return Vec::new() };
        let Ok(here) = me.position() else { return Vec::new() };
        let me_addr = me.entity().address();
        let my_car = me.vehicle().ok().flatten();
        let my_car_addr = my_car.as_ref().map(|v| v.entity().address());
        let vkey = |slot: u32| slot | 1 << 31;

        let mut pe = Ent { key: me.entity().slot().max(1), kind: K_PLAYER, ..Default::default() };
        if let Ok(m) = me.model() {
            pe.model = m.hash();
        }
        fill(&me.entity(), &mut pe);
        pe.motion = motion_of(horiz(v3(pe.vel)));
        if let Some(v) = &my_car {
            pe.ride = vkey(v.entity().slot());
            pe.motion = M_SEATED;
        }
        list.push((0.0, pe));

        for v in g.nearby_vehicles(radius).unwrap_or_default() {
            let e = v.entity();
            let Ok(p) = e.position() else { continue };
            let Ok(model) = e.model() else { continue };
            let mut en = Ent { key: vkey(e.slot()), kind: K_VEHICLE, model: model.hash(), ..Default::default() };
            fill(&e, &mut en);
            if Some(e.address()) == my_car_addr {
                en.flags |= E_PLAYER_CAR;
            } else if let Some(d) = v.driver().ok().flatten() {
                if d.entity().address() != me_addr {
                    en.driver = d.entity().model().map_or(0, |m| m.hash());
                }
            }
            list.push((if en.flags & E_PLAYER_CAR != 0 { 0.0 } else { p.distance(here) }, en));
        }
        for p in g.nearby_peds(radius).unwrap_or_default() {
            let e = p.entity();
            if e.address() == me_addr || p.vehicle().ok().flatten().is_some() {
                continue; // the player is above; drivers come with their vehicle
            }
            let (Ok(pos), Ok(model)) = (e.position(), e.model()) else { continue };
            let mut en = Ent { key: e.slot().max(1) & !(1 << 31), kind: K_PED, model: model.hash(), ..Default::default() };
            fill(&e, &mut en);
            en.rot = [0.0, 0.0, e.heading().unwrap_or(0.0)];
            en.motion = motion_of(horiz(v3(en.vel)));
            if p.death_state().map(|d| d.is_dead()).unwrap_or(false) {
                en.flags |= E_DEAD;
                en.motion = M_STILL;
            }
            list.push((pos.distance(here), en));
        }
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        list.truncate(MAX);
        list.into_iter().map(|(_, e)| e).collect()
    }

    fn publish(&mut self, g: &Game<'_>, s: *mut Scene, shown: (Vec3, Rotation, f32), ents: Option<Vec<Ent>>) {
        let (h, m, sec) = g.clock_time();
        // SAFETY: our block; the app reads it under out_seq.
        unsafe {
            let q = read_volatile(addr_of!((*s).out_seq)).wrapping_add(1) | 1;
            write_volatile(addr_of_mut!((*s).out_seq), q);
            fence(Ordering::Release);
            write_volatile(addr_of_mut!((*s).out_t), crate::now_s());
            let (p, r, f) = shown;
            write_volatile(addr_of_mut!((*s).shown_pos), [p.x as f64, p.y as f64, p.z as f64]);
            write_volatile(addr_of_mut!((*s).shown_rot), [r.pitch, r.roll, r.yaw]);
            write_volatile(addr_of_mut!((*s).shown_fov), f);
            write_volatile(addr_of_mut!((*s).clock), h * 3600 + m * 60 + sec);
            if let Some(list) = ents {
                for (i, e) in list.iter().enumerate() {
                    write_volatile(addr_of_mut!((*s).out[i]), *e);
                }
                write_volatile(addr_of_mut!((*s).out_n), list.len() as u32);
                self.frame = self.frame.wrapping_add(1);
                write_volatile(addr_of_mut!((*s).out_frame), self.frame);
            }
            fence(Ordering::Release);
            write_volatile(addr_of_mut!((*s).out_seq), q.wrapping_add(1));
        }
    }

    // -------------------------------------------------------------- playback

    /// The game's traffic turned down, and what it still makes near the player removed.
    fn hold_world(&mut self, g: &Game<'_>, ms: u64) {
        if !self.held || ms >= self.density_at + DENSITY_MS {
            let _ = g.set_traffic_density(Some(0.0));
            let _ = g.set_parked_vehicle_density(Some(0.0));
            self.held = true;
            self.density_at = ms;
        }
        if ms < self.clear_at + CLEAR_MS {
            return;
        }
        self.clear_at = ms;
        let mut ours: Vec<usize> = Vec::new();
        for p in self.puppets.values() {
            if let Some(v) = veh_of(g, p.veh) {
                ours.push(v.entity().address());
            }
            if let Some(x) = ped_of(g, p.ped) {
                ours.push(x.entity().address());
            }
        }
        let me = g.player().ok();
        if let Some(me) = &me {
            ours.push(me.entity().address());
            if let Some(v) = me.vehicle().ok().flatten() {
                ours.push(v.entity().address());
            }
        }
        for v in g.nearby_vehicles(CLEAR_R).unwrap_or_default() {
            let e = v.entity();
            if !ours.contains(&e.address()) && e.is_ambient().unwrap_or(false) {
                let _ = e.delete();
            }
        }
        for p in g.nearby_peds(CLEAR_R).unwrap_or_default() {
            let e = p.entity();
            if ours.contains(&e.address()) || p.vehicle().ok().flatten().is_some() {
                continue;
            }
            if e.is_ambient().unwrap_or(false) {
                let _ = e.delete();
            }
        }
    }

    fn drive(&mut self, g: &Game<'_>, ents: &[Ent], mode: u32, dt: f32) {
        let hold = mode == SM_HOLD;
        // Stand-ins no longer in the scene (out of the take's range, or gone in it): removed.
        let stale: Vec<u32> = self
            .puppets
            .keys()
            .copied()
            .filter(|k| !ents.iter().any(|e| e.key == *k && e.kind != K_PLAYER))
            .collect();
        for k in stale {
            if let Some(mut p) = self.puppets.remove(&k) {
                remove(g, &mut p);
            }
        }
        let mut budget = if hold { SPAWNS_HOLD } else { SPAWNS_PLAY };
        let Ok(me) = g.player() else { return };
        let here = me.position().unwrap_or_default();
        // Vehicles first (the player and drivers may sit in them), nearest first for the budget.
        let mut order: Vec<&Ent> = ents.iter().filter(|e| e.kind == K_VEHICLE).collect();
        order.sort_by(|a, b| {
            let pa = a.flags & E_PLAYER_CAR == 0;
            let pb = b.flags & E_PLAYER_CAR == 0;
            pa.cmp(&pb).then(v3(a.pos).distance(here).total_cmp(&v3(b.pos).distance(here)))
        });
        for e in order {
            let target = v3(e.pos) + v3(e.vel) * dt;
            let _ = self.car(g, e, target, hold, &mut budget);
        }
        for e in ents.iter().filter(|e| e.kind == K_PLAYER) {
            let target = v3(e.pos) + v3(e.vel) * dt;
            let _ = self.player(g, e, target, hold);
        }
        let mut peds: Vec<&Ent> = ents.iter().filter(|e| e.kind == K_PED).collect();
        peds.sort_by(|a, b| v3(a.pos).distance(here).total_cmp(&v3(b.pos).distance(here)));
        for e in peds {
            let target = v3(e.pos) + v3(e.vel) * dt;
            let _ = self.walker(g, e, target, hold, &mut budget);
        }
    }

    fn car(&mut self, g: &Game<'_>, e: &Ent, target: Vec3, hold: bool, budget: &mut u32) -> zrox::Result<()> {
        let ms = g.now_ms();
        let p = self.puppets.entry(e.key).or_default();
        if p.kind != e.kind || p.model != e.model {
            remove(g, p);
            *p = Puppet { kind: e.kind, model: e.model, driver: e.driver, ..Default::default() };
        }
        let veh = match veh_of(g, p.veh) {
            Some(v) if v.is_alive() => v,
            _ => {
                p.veh = None;
                if let Some(x) = ped_of(g, p.ped.take()) {
                    let _ = x.entity().delete();
                }
                if p.failed || ms < p.retry_at {
                    return Ok(());
                }
                // The player's vehicle: the one they sit in, if it is that model.
                if e.flags & E_PLAYER_CAR != 0 {
                    if let Some(v) = g.player()?.vehicle()? {
                        if v.entity().model()?.hash() == e.model {
                            p.veh = Some(v.entity().handle()?);
                            p.adopted = true;
                            return Ok(());
                        }
                    }
                }
                if *budget == 0 {
                    return Ok(());
                }
                *budget -= 1;
                match g.spawn_vehicle(Model::from_hash(e.model), target, e.rot[2]) {
                    Ok(v) => {
                        p.veh = Some(v.entity().handle()?);
                        p.adopted = false;
                        v
                    }
                    Err(Error::ModelStreaming) => return Ok(()),
                    Err(err) => {
                        zrox::log!("take: vehicle {:#x} not made: {err:?}", e.model);
                        p.failed = true;
                        self.warn |= W_SPAWN;
                        return Ok(());
                    }
                }
            }
        };
        // Its driver (not for the player's vehicle: the player sits there).
        if e.driver != 0 && p.ped.is_none() && !p.failed && *budget > 0 && g.vehicle_ready(&veh) {
            *budget -= 1;
            match g.spawn_ped(Model::from_hash(e.driver), target + Vec3::new(0.0, 0.0, 3.0), e.rot[2]) {
                Ok(d) => {
                    let _ = d.random_look();
                    let _ = d.clear_tasks();
                    let _ = d.put_in_vehicle(&veh, Seat::Driver);
                    let _ = veh.set_engine_on(true, true, false);
                    p.ped = Some(d.entity().handle()?);
                }
                Err(Error::ModelStreaming) => {}
                Err(_) => p.driver = 0,
            }
        }
        let en = veh.entity();
        let rot = Rotation { pitch: e.rot[0], roll: e.rot[1], yaw: e.rot[2] };
        let cur = en.position()?;
        let err = target - cur;
        if hold {
            if err.length() > HOLD_M {
                en.set_position(target)?;
                let _ = en.set_rotation(rot);
            }
            let _ = en.set_velocity(Vec3::new(0.0, 0.0, 0.0));
            let _ = en.set_angular_velocity(Vec3::new(0.0, 0.0, 0.0));
            return Ok(());
        }
        let vel = v3(e.vel);
        if err.length() > CAR_SNAP_M {
            en.set_position(target)?;
            let _ = en.set_rotation(rot);
            let _ = en.set_velocity(vel);
            return Ok(());
        }
        if horiz(vel) < 0.3 && err.length() < 0.5 {
            return Ok(()); // standing where it should: its physics left be
        }
        let mut corr = err * CAR_GAIN;
        let cl = corr.length();
        if cl > CAR_CORR_MAX {
            corr = corr * (CAR_CORR_MAX / cl);
        }
        let v = vel + corr;
        if v.is_finite() && v.length() < 120.0 {
            let _ = en.set_velocity(v);
        }
        // Turn toward the recorded orientation: a spin about the axis between the two (small
        // angles: half the sum of the axes' cross products), or straight there when far off.
        let now = en.basis()?;
        let want = basis_of(rot);
        let mut w = Vec3::new(0.0, 0.0, 0.0);
        for i in 0..3 {
            w = w + now[i].cross(want[i]) * 0.5;
        }
        if libm::fabsf(wrap_angle(rot.yaw - en.heading()?)) > CAR_TURN_SNAP {
            let _ = en.set_rotation(rot);
        } else if w.is_finite() {
            let _ = en.set_angular_velocity(w * CAR_TURN_GAIN);
        }
        Ok(())
    }

    fn player(&mut self, g: &Game<'_>, e: &Ent, target: Vec3, hold: bool) -> zrox::Result<()> {
        let me = g.player()?;
        let ms = g.now_ms();
        if e.ride != 0 {
            let car = self.puppets.get(&e.ride).and_then(|p| veh_of(g, p.veh));
            let Some(car) = car else { return Ok(()) };
            let inside = me.vehicle()?.map(|v| v.entity().address()) == Some(car.entity().address());
            if !inside && g.vehicle_ready(&car) {
                if me.put_in_vehicle(&car, Seat::Driver).is_err() {
                    self.warn |= W_SEAT;
                }
            }
            return Ok(());
        }
        if me.vehicle()?.is_some() {
            me.teleport(target)?; // out of the vehicle, where the take has them
            me.set_heading(e.rot[2])?;
            self.player_standing = false;
            return Ok(());
        }
        let cur = me.position()?;
        let off = cur.distance(target);
        if hold {
            if off > HOLD_M {
                me.teleport(target)?;
                me.set_heading(e.rot[2])?;
            }
            if !self.player_standing {
                me.stand_still(None)?;
                self.player_standing = true;
            }
            return Ok(());
        }
        if off > PED_SNAP_M || (cur.z - target.z).abs() > 2.5 {
            me.teleport(target)?;
            me.set_heading(e.rot[2])?;
            self.player_standing = false;
            return Ok(());
        }
        let vel = v3(e.vel);
        let speed = horiz(vel);
        if speed < 0.4 {
            if off > 0.8 {
                if self.player_standing || self.player_order_to.distance(target) > 0.6 {
                    me.go_to(target, Gait::Walk)?;
                    self.player_standing = false;
                    self.player_order_to = target;
                }
            } else if !self.player_standing {
                me.stand_still(None)?;
                me.set_heading(e.rot[2])?;
                self.player_standing = true;
            }
            return Ok(());
        }
        let lead = target + vel * PED_LEAD_S;
        if self.player_standing || ms.saturating_sub(self.player_order_at) > PED_ORDER_MS || self.player_order_to.distance(lead) > 1.5 {
            me.go_to(lead, Gait::Blend(blend_of(speed)))?;
            self.player_standing = false;
            self.player_order_at = ms;
            self.player_order_to = lead;
        }
        Ok(())
    }

    fn walker(&mut self, g: &Game<'_>, e: &Ent, target: Vec3, hold: bool, budget: &mut u32) -> zrox::Result<()> {
        let ms = g.now_ms();
        let p = self.puppets.entry(e.key).or_default();
        if p.kind != e.kind || p.model != e.model {
            remove(g, p);
            *p = Puppet { kind: e.kind, model: e.model, ..Default::default() };
        }
        let ped = match ped_of(g, p.ped) {
            Some(x) if x.is_alive() => x,
            _ => {
                p.ped = None;
                if p.failed || ms < p.retry_at || *budget == 0 {
                    return Ok(());
                }
                *budget -= 1;
                match g.spawn_ped(Model::from_hash(e.model), target, e.rot[2]) {
                    Ok(x) => {
                        let _ = x.random_look();
                        p.ped = Some(x.entity().handle()?);
                        p.walking = false;
                        p.standing = false;
                        x
                    }
                    Err(Error::ModelStreaming) => return Ok(()),
                    Err(err) => {
                        zrox::log!("take: ped {:#x} not made: {err:?}", e.model);
                        p.failed = true;
                        self.warn |= W_SPAWN;
                        return Ok(());
                    }
                }
            }
        };
        if e.flags & E_DEAD != 0 {
            if !p.killed {
                if hold {
                    let _ = ped.teleport(target);
                }
                let _ = ped.kill();
                p.killed = true;
            }
            return Ok(());
        }
        if p.killed {
            let _ = ped.resurrect();
            p.killed = false;
        }
        let cur = ped.position()?;
        let off = cur.distance(target);
        if hold {
            if off > HOLD_M {
                ped.teleport(target)?;
                ped.set_heading(e.rot[2])?;
            }
            if !p.standing {
                ped.stand_still(None)?;
                p.standing = true;
                p.walking = false;
            }
            return Ok(());
        }
        if off > PED_SNAP_M || (cur.z - target.z).abs() > 2.5 {
            ped.teleport(target)?;
            ped.set_heading(e.rot[2])?;
            p.walking = false;
            p.standing = false;
            return Ok(());
        }
        let vel = v3(e.vel);
        let speed = horiz(vel);
        if speed < 0.4 {
            if off > 0.8 {
                if !p.walking || p.order_to.distance(target) > 0.6 {
                    ped.go_to(target, Gait::Walk)?;
                    p.walking = true;
                    p.standing = false;
                    p.order_to = target;
                    p.order_at = ms;
                }
            } else if !p.standing {
                ped.stand_still(None)?;
                ped.set_heading(e.rot[2])?;
                p.standing = true;
                p.walking = false;
            }
            return Ok(());
        }
        let lead = target + vel * PED_LEAD_S;
        if !p.walking || ms.saturating_sub(p.order_at) > PED_ORDER_MS || p.order_to.distance(lead) > 1.5 {
            ped.go_to(lead, Gait::Blend(blend_of(speed)))?;
            p.walking = true;
            p.standing = false;
            p.order_to = lead;
            p.order_at = ms;
        }
        Ok(())
    }

    /// Leaves playback: stand-ins removed, traffic and the clock given back, the player's tasks
    /// cleared (their controls are theirs again).
    pub fn release(&mut self, g: &Game<'_>) {
        let mine = g.player().ok().and_then(|me| me.vehicle().ok().flatten().map(|v| v.entity().address()));
        for p in self.puppets.values_mut() {
            // the vehicle the player sits in stays (they'd fall out of the world otherwise)
            if veh_of(g, p.veh).map(|v| v.entity().address()) == mine && mine.is_some() {
                p.veh = None;
            }
            remove(g, p);
        }
        self.puppets.clear();
        if self.held {
            let _ = g.set_traffic_density(None);
            let _ = g.set_parked_vehicle_density(None);
            self.held = false;
        }
        if let Some(was) = self.clock_was_frozen.take() {
            g.freeze_clock(was);
        }
        if let Ok(me) = g.player() {
            let _ = me.clear_tasks();
        }
        self.player_standing = false;
        self.mode = SM_OFF;
    }
}

fn remove(g: &Game<'_>, p: &mut Puppet) {
    if let Some(x) = ped_of(g, p.ped.take()) {
        let _ = x.entity().delete();
    }
    if let Some(v) = veh_of(g, p.veh.take()) {
        if !p.adopted {
            let _ = v.entity().delete();
        }
    }
}

/// Position, rotation and velocity of an entity into `en`.
fn fill(e: &zrox::Entity<'_>, en: &mut Ent) {
    if let Ok(p) = e.position() {
        en.pos = arr(p);
    }
    if let Ok(r) = e.rotation() {
        en.rot = [r.pitch, r.roll, r.yaw];
    }
    if let Ok(v) = e.velocity() {
        en.vel = arr(v);
    }
}
