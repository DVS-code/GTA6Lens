// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 DVS-code
//! The scene: props, people and vehicles the Synthesizer puts into the world, the clock, the
//! weather and slow motion.
//!
//! The app writes what should be there ([`Head`] and [`Want`]s); every tick the mod makes the
//! world match: it spawns what is missing, moves what is there and removes what is no longer
//! listed. It says back what became of each ([`Is`]). When the app stops writing for
//! [`GONE_AFTER`] seconds, everything it spawned goes and time runs normally again.

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use zrox::extra::PlayAnim;
use zrox::query::Hits;
use zrox::scaleform::GameMovie;
use zrox::{Entity, Error, Game, Gait, Model, ScriptHandle, Seat, Vec3, Vehicle};
use zrox_rt::command::{self as raw, Args};
use zrox_rt::engine;
use zrox_rt::layout::game as cmd;

/// Where the scene is in the shared block (after the camera on screen).
pub const SCENE_AT: usize = 4096;
pub const STATE_AT: usize = 16384;
pub const MAX: usize = 64;
/// "Does the game have these models here?" (it knows a prop only near where the map uses it).
pub const ASK_AT: usize = 32768;
pub const ASK_MAX: usize = 2048;
const GONE_AFTER: f64 = 3.0;

pub const PROP: u32 = 1;
pub const PED: u32 = 2;
pub const VEHICLE: u32 = 3;

/// `Want::flags`
pub const W_VISIBLE: u32 = 1;
/// Moves along a path: `vel` is its speed (else it stands where it is put).
pub const W_MOVING: u32 = 2;
pub const W_LOOP: u32 = 4;
pub const W_UPPER: u32 = 8;

/// `Head::flags`
pub const H_FREEZE_CLOCK: u32 = 1;
/// No minimap and the like while our camera shows.
pub const H_HIDE_HUD: u32 = 2;
/// No darkened screen edges and no sun glare band at the top: the views of a 360 picture have to match.
pub const H_EVEN: u32 = 4;

pub const LOADING: u32 = 1;
pub const ALIVE: u32 = 2;
pub const FAILED: u32 = 3;

pub const E_UNKNOWN: u32 = 1;
pub const E_LOADING: u32 = 2;
pub const E_REFUSED: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Head {
    pub seq: u32,         // 0
    pub count: u32,       // 4
    pub beat: f64,        // 8: when it was written (the app's clock, the same as ours)
    pub at: f64,          // 16: the moment the positions are for
    pub time_scale: f32,  // 24: below 0: left alone
    pub clock: i32,       // 28: minutes since midnight, -1: left alone
    pub weather: u32,     // 32: 0: left alone
    pub flags: u32,       // 36
    pub cam_target: u32,  // 40: the vehicle a car camera rides on: an id, or 0 for the player's
    pub traffic: f32,     // 44: below 0: left alone
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Want {
    pub id: u32,          // 0: 0 is none
    pub kind: u32,        // 4
    pub model: u64,       // 8
    pub config: u32,      // 16: a vehicle's look (0: the game's pick)
    pub config2: u32,     // 20
    pub flags: u32,       // 24
    pub jump: u32,        // 28: changes when it has to be put there at once
    pub pos: [f32; 3],    // 32
    pub heading: f32,     // 44: radians
    pub vel: [f32; 3],    // 48
    pub anim_dict: u32,   // 60
    pub anim_clip: u32,   // 64
    pub anim_serial: u32, // 68: changes when the animation starts (again)
    pub anim_rate: f32,   // 72
    pub retry: u32,       // 76: changes to try a failed one again
}

#[repr(C)]
pub struct Ask {
    pub asked: u32,                    // 0: the app raises it when the list is complete
    pub answered: u32,                 // 4: the mod sets it to `asked`
    pub count: u32,                    // 8
    pub _pad: u32,                     // 12
    pub yes: [u32; ASK_MAX / 32],      // 16: a bit each
    pub models: [u64; ASK_MAX],        // 272
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StateHead {
    pub seq: u32,           // 0
    pub count: u32,         // 4
    pub t: f64,             // 8
    pub veh_model: u64,     // 16: the player's vehicle
    pub veh_config: u32,    // 24
    pub veh_config2: u32,   // 28
    pub ped_model: u64,     // 32: the player
    pub time_scale: f32,    // 40
    pub clock: u32,         // 44: minutes since midnight
    pub aim_pos: [f32; 3],  // 48: what the camera on screen looks at
    pub aim_hit: u32,       // 60
    pub veh_box: [f32; 6],  // 64: the player's vehicle, from its origin: its lowest corner, its highest
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Is {
    pub id: u32,          // 0
    pub state: u32,       // 4
    pub error: u32,       // 8
    pub drawn: u32,       // 12: its model is in memory
    pub pos: [f32; 3],    // 16
    pub heading: f32,     // 28
    pub axes: [f32; 9],   // 32: right, forward, up
    pub vel: [f32; 3],    // 68
    pub bounds: [f32; 6], // 80: its box, as `veh_box`
}

const _: () = {
    assert!(core::mem::size_of::<Head>() == 48);
    assert!(core::mem::size_of::<Want>() == 80);
    assert!(core::mem::size_of::<StateHead>() == 88);
    assert!(core::mem::size_of::<Is>() == 104);
    assert!(SCENE_AT + 48 + 80 * MAX <= STATE_AT);
    assert!(STATE_AT + 88 + 104 * MAX <= ASK_AT);
    assert!(core::mem::size_of::<Ask>() == 272 + 8 * ASK_MAX);
    assert!(ASK_AT + core::mem::size_of::<Ask>() <= crate::SIZE);
};

enum Life {
    /// Asked for since (ms).
    Loading(u64),
    /// The game is building it: it arrives in `Scene::arrived`.
    Building(u64),
    There(ScriptHandle),
    Failed(u32),
}

struct Actor {
    want: Want,
    life: Life,
    jump: u32,
    anim: u32,
    walk_at: u64,
    fresh: bool,
    visible: bool,
    is: Is,
}

type Arrived = Rc<RefCell<Vec<(u32, Option<ScriptHandle>)>>>;

pub struct Scene {
    base: usize,
    actors: Vec<Actor>,
    arrived: Arrived,
    scale: f32,
    clock: i32,
    frozen: bool,
    weather: u32,
    traffic: f32,
    swept: u64,
    pub cam_target: u32,
    on: bool,
    hide_hud: bool,
    even: bool,
    hidden: Vec<GameMovie>,
}

fn code(e: &Error) -> u32 {
    match e {
        Error::UnknownModel | Error::WrongModelKind => E_UNKNOWN,
        Error::ModelStreaming | Error::ModelNotLoaded => E_LOADING,
        _ => E_REFUSED,
    }
}

fn remove(g: &Game<'_>, h: ScriptHandle) {
    if let Ok(e) = g.entity_from_handle(h) {
        let _ = e.delete();
    }
}

fn size_of(e: &Entity<'_>) -> [f32; 6] {
    #[repr(C, align(16))]
    struct V4([f32; 4]);
    let Ok(m) = e.model() else { return [0.0; 6] };
    let (mut lo, mut hi) = (V4([0.0; 4]), V4([0.0; 4]));
    let mut a = Args::new();
    a.u64(m.hash()).ptr(&mut lo).ptr(&mut hi);
    // SAFETY: (u64 model, Vec3* min, Vec3* max), both 16-aligned.
    unsafe { raw::call(&cmd::GET_MODEL_DIMENSIONS, &a, 0) };
    [lo.0[0], lo.0[1], lo.0[2], hi.0[0], hi.0[1], hi.0[2]]
}

fn a3(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

fn wrap(a: f32) -> f32 {
    let mut a = libm::fmodf(a, core::f32::consts::TAU);
    if a > core::f32::consts::PI {
        a -= core::f32::consts::TAU;
    } else if a < -core::f32::consts::PI {
        a += core::f32::consts::TAU;
    }
    a
}

impl Scene {
    pub fn new(base: usize) -> Self {
        Scene {
            base,
            actors: Vec::new(),
            arrived: Rc::new(RefCell::new(Vec::new())),
            scale: -1.0,
            clock: -1,
            frozen: false,
            weather: 0,
            traffic: -1.0,
            swept: 0,
            cam_target: 0,
            on: false,
            hide_hud: false,
            even: false,
            hidden: Vec::new(),
        }
    }

    /// The vehicle with this id, if it is there.
    pub fn vehicle<'g>(&self, g: &'g Game<'_>, id: u32) -> Option<Vehicle<'g>> {
        self.actors.iter().find(|a| a.want.id == id && a.want.kind == VEHICLE).and_then(|a| match a.life {
            Life::There(h) => g.vehicle_from_handle(h),
            _ => None,
        })
    }

    fn read(&self) -> Option<(Head, Vec<Want>)> {
        let head = (self.base + SCENE_AT) as *const Head;
        let rows = (self.base + SCENE_AT + core::mem::size_of::<Head>()) as *const Want;
        for _ in 0..8 {
            // SAFETY: inside our block; the app writes it from outside, under seq.
            unsafe {
                let s1 = read_volatile(addr_of!((*head).seq));
                if s1 & 1 != 0 {
                    core::hint::spin_loop();
                    continue;
                }
                fence(Ordering::Acquire);
                let h = read_volatile(head);
                let n = (h.count as usize).min(MAX);
                let list: Vec<Want> = (0..n).map(|i| read_volatile(rows.add(i))).filter(|w| w.id != 0).collect();
                fence(Ordering::Acquire);
                if read_volatile(addr_of!((*head).seq)) == s1 {
                    return Some((h, list));
                }
            }
        }
        None
    }

    /// Keeps the game's own overlays off the screen while our camera shows (when the app asks), and
    /// puts them back after. Call it every tick.
    pub fn hud(&mut self, g: &Game<'_>, showing: bool) {
        if self.on && self.hide_hud && showing {
            for m in g.game_movies() {
                g.hide_game_movie(&m);
                if self.hidden.len() < 64 && !self.hidden.contains(&m) {
                    zrox::log!("scene: hides the game's {} ({})", m.name, m.order);
                    self.hidden.push(m);
                }
            }
        } else if !self.hidden.is_empty() {
            for m in self.hidden.drain(..) {
                let _ = g.show_game_movie(&m);
            }
        }
    }

    /// Everything we put into the world goes, and time, clock and weather are the game's again.
    pub fn clear(&mut self, g: &Game<'_>) {
        for a in self.actors.drain(..) {
            if let Life::There(h) = a.life {
                remove(g, h);
            }
            if let Life::Loading(_) = a.life {
                g.release_model(Model::from_hash(a.want.model));
            }
        }
        self.world(g, -1.0, -1, false, 0, -1.0);
        self.edges(g, false);
        self.cam_target = 0;
        if self.on {
            zrox::log!("scene: cleared");
            self.on = false;
        }
    }

    fn edges(&mut self, g: &Game<'_>, even: bool) {
        if even != self.even {
            self.even = even;
            for r in [g.set_vignette(!even), g.set_top_glare(!even)] {
                if let Err(e) = r {
                    zrox::log!("scene: the screen's edges: {e}");
                }
            }
        }
    }

    fn world(&mut self, g: &Game<'_>, scale: f32, clock: i32, freeze: bool, weather: u32, traffic: f32) {
        if scale != self.scale || scale >= 0.0 {
            let ok = engine::set_time_scale_full(if scale < 0.0 { 1.0 } else { scale });
            if scale != self.scale && !ok {
                zrox::log!("scene: the game controls time right now");
            }
            self.scale = scale;
        }
        if freeze != self.frozen {
            g.freeze_clock(freeze);
            self.frozen = freeze;
        }
        if clock != self.clock {
            if clock >= 0 {
                let m = clock as u32 % 1440;
                let _ = g.set_clock(m / 60, m % 60);
            }
            self.clock = clock;
        }
        if weather != self.weather {
            if weather == 0 {
                g.clear_weather();
            } else if let Err(e) = g.set_weather(weather) {
                zrox::log!("scene: weather {weather:08x}: {e}");
            }
            self.weather = weather;
        }
        if traffic != self.traffic {
            let _ = g.set_traffic_density((traffic >= 0.0).then_some(traffic));
            self.traffic = traffic;
        }
        if traffic == 0.0 && g.now_ms().saturating_sub(self.swept) > 300 {
            self.swept = g.now_ms();
            let _ = self.sweep(g);
        }
    }

    /// Empty streets: the game's own drivers with their cars, and its people on foot. Never a parked
    /// car (it may be the player's), what a mission owns, or our own cast. (`Game::clear_area` would
    /// take our vehicles too: the game counts them as its own.)
    fn sweep(&self, g: &Game<'_>) -> zrox::Result<()> {
        if self.actors.iter().any(|a| matches!(a.life, Life::Building(_))) {
            return Ok(()); // somebody of ours is on the way, and we don't know who yet
        }
        let ours = |e: &Entity<'_>| {
            e.handle().is_ok_and(|h| self.actors.iter().any(|a| matches!(a.life, Life::There(o) if o == h)))
        };
        let mine = g.player()?.vehicle()?.and_then(|v| v.entity().handle().ok());
        for v in g.nearby_vehicles(200.0)? {
            let e = v.entity();
            if ours(&e) || !e.is_ambient()? || e.handle().ok() == mine {
                continue;
            }
            let who = v.occupants()?;
            if who.first().is_some_and(|(s, _)| *s == Seat::Driver)
                && who.iter().all(|(_, p)| p.entity().is_ambient().unwrap_or(false))
            {
                let _ = e.delete();
            }
        }
        // People clean up at once when they go: a few at a time.
        let mut left = 10;
        for p in g.nearby_peds(200.0)? {
            let e = p.entity();
            if left > 0 && !ours(&e) && e.is_ambient()? && p.vehicle()?.is_none() && e.delete().is_ok() {
                left -= 1;
            }
        }
        Ok(())
    }

    /// Answers which of the asked models the game has here.
    fn answer(&self) {
        let a = (self.base + ASK_AT) as *mut Ask;
        // SAFETY: inside our block; the app waits for `answered` before it writes again.
        unsafe {
            let asked = read_volatile(addr_of!((*a).asked));
            if asked == read_volatile(addr_of!((*a).answered)) {
                return;
            }
            fence(Ordering::Acquire);
            let n = (read_volatile(addr_of!((*a).count)) as usize).min(ASK_MAX);
            for w in 0..n.div_ceil(32) {
                let mut bits = 0u32;
                for b in 0..32.min(n - w * 32) {
                    let hash = read_volatile(addr_of!((*a).models[w * 32 + b]));
                    bits |= (engine::lookup_model(hash).is_some() as u32) << b;
                }
                write_volatile(addr_of_mut!((*a).yes[w]), bits);
            }
            fence(Ordering::Release);
            write_volatile(addr_of_mut!((*a).answered), asked);
        }
    }

    pub fn tick(&mut self, g: &Game<'_>, now: f64, delay: f64, view: (Vec3, [Vec3; 3])) {
        self.answer();
        let arrivals: Vec<_> = self.arrived.borrow_mut().drain(..).collect();
        for (id, h) in arrivals {
            match (self.actors.iter_mut().find(|a| a.want.id == id && matches!(a.life, Life::Building(_))), h) {
                (Some(a), Some(h)) => {
                    a.life = Life::There(h);
                    a.fresh = true;
                }
                (Some(a), None) => a.life = Life::Failed(E_REFUSED),
                (None, Some(h)) => remove(g, h), // no longer wanted
                (None, None) => {}
            }
        }
        let Some((head, wants)) = self.read() else { return };
        if head.beat <= 0.0 || now - head.beat > GONE_AFTER {
            if self.on {
                self.clear(g);
            }
            self.publish(g, now, view);
            return;
        }
        self.on = true;
        self.cam_target = head.cam_target;
        self.hide_hud = head.flags & H_HIDE_HUD != 0;
        self.edges(g, head.flags & H_EVEN != 0);
        self.world(g, head.time_scale, head.clock, head.flags & H_FREEZE_CLOCK != 0, head.weather, head.traffic);

        // What is no longer listed (or became something else) goes.
        self.actors.retain(|a| {
            let keep = wants.iter().any(|w| {
                w.id == a.want.id && w.kind == a.want.kind && w.model == a.want.model && w.config == a.want.config
            });
            if !keep {
                match a.life {
                    Life::There(h) => remove(g, h),
                    Life::Loading(_) => {
                        g.release_model(Model::from_hash(a.want.model));
                    }
                    _ => {}
                }
            }
            keep
        });
        for w in &wants {
            match self.actors.iter_mut().find(|a| a.want.id == w.id) {
                Some(a) => {
                    if a.want.retry != w.retry && matches!(a.life, Life::Failed(_)) {
                        a.life = Life::Loading(g.now_ms());
                    }
                    a.want = *w;
                }
                None => self.actors.push(Actor {
                    want: *w,
                    life: Life::Loading(g.now_ms()),
                    jump: w.jump,
                    anim: 0,
                    walk_at: 0,
                    fresh: false,
                    visible: true,
                    is: Is::default(),
                }),
            }
        }
        // The camera shows a moment a little in the past: so do the actors.
        let pace = if self.scale < 0.0 { 1.0 } else { self.scale };
        let ahead = ((now - delay) - head.at).clamp(-0.1, 0.1) as f32 * pace;
        let arrived = self.arrived.clone();
        for a in self.actors.iter_mut() {
            step(g, a, ahead, &arrived);
        }
        self.publish(g, now, view);
    }

    fn publish(&mut self, g: &Game<'_>, now: f64, view: (Vec3, [Vec3; 3])) {
        let me = g.player().ok();
        let ped = me.as_ref().and_then(|_| g.ped_from_handle(zrox::commands::player_ped(g)));
        let veh = me.as_ref().and_then(|p| p.vehicle().ok().flatten());
        let (cam, axes) = view;
        // From a little ahead of the camera, past the player and what they drive.
        let from = cam + axes[1] * 0.5;
        let skip = veh.as_ref().map(|v| v.entity()).or_else(|| ped.as_ref().map(|p| p.entity()));
        let aim = g.raycast(from, from + axes[1] * 150.0, Hits::MAP | Hits::OBJECTS, skip.as_ref()).ok().flatten();
        let (cfg, cfg2) = veh.as_ref().and_then(|v| v.creation_config().ok().flatten()).unwrap_or((0, 0));
        let (h, m) = g.clock();
        let head = (self.base + STATE_AT) as *mut StateHead;
        let rows = (self.base + STATE_AT + core::mem::size_of::<StateHead>()) as *mut Is;
        // SAFETY: inside our block; the app reads it under seq.
        unsafe {
            let s = read_volatile(addr_of!((*head).seq)).wrapping_add(1) | 1;
            write_volatile(addr_of_mut!((*head).seq), s);
            fence(Ordering::Release);
            for (i, a) in self.actors.iter_mut().take(MAX).enumerate() {
                a.is.id = a.want.id;
                (a.is.state, a.is.error) = match a.life {
                    Life::Loading(_) | Life::Building(_) => (LOADING, 0),
                    Life::There(_) => (ALIVE, 0),
                    Life::Failed(e) => (FAILED, e),
                };
                write_volatile(rows.add(i), a.is);
            }
            let hd = StateHead {
                seq: s,
                count: self.actors.len().min(MAX) as u32,
                t: now,
                veh_model: veh.as_ref().and_then(|v| v.model().ok()).map_or(0, |m| m.hash()),
                veh_config: cfg,
                veh_config2: cfg2,
                ped_model: ped.as_ref().and_then(|p| p.model().ok()).map_or(0, |m| m.hash()),
                time_scale: if self.scale < 0.0 { 1.0 } else { self.scale },
                clock: h * 60 + m,
                aim_pos: aim.map_or(a3(from + axes[1] * 8.0), |h| a3(h.position)),
                aim_hit: aim.is_some() as u32,
                veh_box: veh.as_ref().map_or([0.0; 6], |v| size_of(&v.entity())),
            };
            write_volatile(head, hd);
            fence(Ordering::Release);
            write_volatile(addr_of_mut!((*head).seq), s.wrapping_add(1));
        }
    }
}

/// One actor, one tick.
fn step(g: &Game<'_>, a: &mut Actor, ahead: f32, arrived: &Arrived) {
    let w = a.want;
    let ms = g.now_ms();
    let model = Model::from_hash(w.model);
    let at = Vec3::new(w.pos[0], w.pos[1], w.pos[2]);
    if !at.is_finite() || !w.heading.is_finite() {
        return;
    }
    match a.life {
        Life::Failed(_) => {}
        Life::Building(since) => {
            if ms.saturating_sub(since) > 25_000 {
                a.life = Life::Failed(E_LOADING);
            }
        }
        Life::Loading(since) => {
            if ms.saturating_sub(since) > 15_000 {
                zrox::log!("scene: {model} did not load");
                g.release_model(model);
                a.life = Life::Failed(E_LOADING);
                return;
            }
            let id = w.id;
            if w.kind == PED {
                // The factory loads the model and its clothes itself, one person at a time.
                let to = arrived.clone();
                match g.spawn_ped_async(model, at, w.heading, move |_, r| {
                    if let Err(e) = &r {
                        zrox::log!("scene: a person did not come: {e}");
                    }
                    to.borrow_mut().push((id, r.ok()));
                    Ok(())
                }) {
                    Ok(()) => a.life = Life::Building(ms),
                    Err(Error::Refused(_)) => {} // another person is being made: next tick
                    Err(Error::ModelStreaming) => {}
                    Err(e) => a.life = Life::Failed(code(&e)),
                }
                return;
            }
            if w.kind == PROP {
                // Props don't load through model requests: the game brings the drawable of an object
                // that is there.
                match g.spawn_object_streaming(model, at, w.heading).and_then(|o| o.handle()) {
                    Ok(h) => {
                        a.life = Life::There(h);
                        a.fresh = true;
                    }
                    Err(e) => {
                        zrox::log!("scene: {model}: {e}");
                        a.life = Life::Failed(code(&e));
                    }
                }
                return;
            }
            match g.request_model(model) {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => {
                    zrox::log!("scene: {model}: {e}");
                    a.life = Life::Failed(code(&e));
                    return;
                }
            }
            let to = arrived.clone();
            let config = (w.config != 0).then_some((w.config, w.config2));
            match g.spawn_factory_vehicle(model, config, at, w.heading, move |_, h| {
                to.borrow_mut().push((id, h));
                Ok(())
            }) {
                Ok(()) => a.life = Life::Building(ms),
                Err(Error::ModelStreaming) => {}
                Err(e) => a.life = Life::Failed(code(&e)),
            }
        }
        Life::There(h) => {
            let Ok(e) = g.entity_from_handle(h) else {
                // Gone (the game removed it, or it was destroyed): made again.
                a.life = Life::Loading(ms);
                return;
            };
            if w.kind == VEHICLE && a.fresh && !g.vehicle_from_handle(h).is_some_and(|v| g.vehicle_ready(&v)) {
                return;
            }
            let _ = place(g, a, &e, at, ahead, ms);
            if let (Ok(p), Ok(ax)) = (e.position(), e.basis()) {
                a.is.pos = a3(p);
                a.is.heading = e.heading().unwrap_or(0.0);
                a.is.axes = [ax[0].x, ax[0].y, ax[0].z, ax[1].x, ax[1].y, ax[1].z, ax[2].x, ax[2].y, ax[2].z];
                a.is.vel = a3(e.velocity().unwrap_or_default());
                if a.is.bounds[4] == 0.0 {
                    a.is.bounds = size_of(&e);
                }
                // SAFETY: `e` is live (its position was just read).
                a.is.drawn = unsafe { engine::entity_drawable_ready(e.address()) } as u32;
            }
        }
    }
}

fn place(g: &Game<'_>, a: &mut Actor, e: &Entity<'_>, at: Vec3, ahead: f32, ms: u64) -> zrox::Result<()> {
    let w = a.want;
    let visible = w.flags & W_VISIBLE != 0;
    if visible != a.visible {
        e.set_visible(visible)?;
        a.visible = visible;
    }
    let vel = Vec3::new(w.vel[0], w.vel[1], w.vel[2]);
    let moving = w.flags & W_MOVING != 0;
    let to = if moving { at + vel * ahead } else { at };
    let here = e.position()?;
    let off = to - here;
    let turn = wrap(w.heading - e.heading()?);
    let jump = a.fresh || a.jump != w.jump;
    a.jump = w.jump;
    let first = a.fresh;
    a.fresh = false;
    match w.kind {
        PROP => {
            if first {
                e.freeze(true)?;
            }
            if jump || off.dot(off) > 1e-6 {
                e.set_position(to)?;
            }
            if jump || turn.abs() > 1e-3 {
                e.set_heading(w.heading)?;
            }
        }
        VEHICLE => {
            let far = off.dot(off) > 9.0;
            if jump || far {
                e.set_position(to)?;
                e.set_heading(w.heading)?;
                e.set_velocity(if moving { vel } else { Vec3::default() })?;
                if let Some(v) = e.as_vehicle() {
                    let _ = v.set_engine_on(moving, true, false);
                }
            } else if moving {
                // Steered by its speed, so its wheels roll and its body leans; gravity is its own.
                let mut v = vel + off * 5.0;
                let now = e.velocity()?;
                if off.z.abs() < 0.5 {
                    v.z = now.z;
                }
                e.activate_physics()?;
                e.set_velocity(v)?;
                if turn.abs() > 0.012 {
                    e.set_heading(w.heading - turn * 0.6)?;
                }
            }
        }
        _ => {
            let Some(p) = e.as_ped() else { return Ok(()) };
            let speed = libm::sqrtf(vel.x * vel.x + vel.y * vel.y);
            let flat = libm::sqrtf(off.x * off.x + off.y * off.y);
            if jump || flat > 4.0 {
                e.set_position(to)?;
                e.set_heading(w.heading)?;
                a.walk_at = 0;
            } else if moving && speed > 0.2 {
                if ms >= a.walk_at {
                    a.walk_at = ms + 400;
                    let lead = Vec3::new(to.x + vel.x * 1.2, to.y + vel.y * 1.2, to.z + vel.z * 1.2);
                    let gait = if speed > 4.5 { Gait::Sprint } else if speed > 2.2 { Gait::Run } else { Gait::Walk };
                    p.go_to(lead, gait)?;
                    a.anim = 0;
                }
            } else {
                if a.walk_at != 0 {
                    a.walk_at = 0;
                    p.clear_tasks()?;
                }
                if turn.abs() > 0.05 {
                    e.set_heading(w.heading)?;
                }
            }
            if w.anim_dict != 0 && w.anim_serial != a.anim && !(moving && speed > 0.2) {
                let mut play = PlayAnim::new(w.anim_dict, w.anim_clip, w.flags & W_LOOP != 0, w.flags & W_UPPER != 0, true);
                if w.anim_rate > 0.01 {
                    play.rate = w.anim_rate;
                }
                if p.play_anim(&play)? {
                    a.anim = w.anim_serial;
                }
            } else if w.anim_dict == 0 && a.anim != 0 {
                a.anim = 0;
                p.stop_now()?;
            }
        }
    }
    let _ = g;
    Ok(())
}
