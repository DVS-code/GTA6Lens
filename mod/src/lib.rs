// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 DVS-code
//! GTA6Lens camera mod (`gta6lens_cam.dll`), a Z-ROX mod. GNU GPL v3 or later, like the rest of
//! GTA6Lens and Z-ROX.
//!
//! While the GTA6Lens app on the PC sends camera poses, the game draws the picture from a script
//! camera this mod places every frame; when the poses stop (the app stopped or closed), the game's
//! own camera comes back.
//!
//! How:
//!  - The mod commits one block of memory at a fixed address ([`ADDRESSES`], the first free) and
//!    writes a header ([`MAGIC`], [`VERSION`]). The app finds it there with `VirtualQueryEx` and
//!    talks to the mod with plain reads and writes of the game's memory: nothing is loaded into
//!    the app, and nothing else in the game is changed.
//!  - The app writes poses onto a short timeline ([`RING`] samples, a seqlock around them). The mod
//!    shows the camera a few hundredths of a second in the past, between the two poses around that
//!    moment, so it moves smoothly at any frame rate even when poses arrive unevenly.
//!  - World poses (Freecam) move the camera with the game's own camera commands, passing "no cut"
//!    so motion blur and the upscaler's history carry on from frame to frame.
//!  - Car poses (Car View) ride on the player's vehicle: the camera is attached to it and pointed
//!    along the vehicle (or along its heading on level ground), and later moves change the offsets
//!    in place (Z-ROX's quiet setter), so the game places the camera from the vehicle every frame
//!    and it never lags behind it.
//!  - Every tick the mod also copies what the app needs from the game (the gameplay camera, the
//!    player, the vehicle and where the player sits in it) into the block.
//!  - A cutscene, the pause menu or loading hands the screen back to the game.

#![no_std]

extern crate alloc;

mod scene;

use alloc::rc::Rc;
use core::cell::RefCell;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use zrox::{Camera, Flow, Game, Mod, Result, Rotation, Vec3};
use zrox_rt::command::{self as raw, Args};
use zrox_rt::layout::game as cmd;
use zrox_rt::math::rotation_of;
use zrox_rt::sys;

zrox::register!(register);

/// "G6LCAM01".
pub const MAGIC: u64 = u64::from_le_bytes(*b"G6LCAM01");
/// 2: the camera on screen ([`View`] at [`VIEW_AT`]). 3: the [`scene`].
pub const VERSION: u32 = 3;
/// Where the block may go (the first that is free). Away from Z-ROX's bus and the title's memory.
pub const ADDRESSES: [usize; 4] = [0x0000_4736_4C00_0000, 0x0000_4736_4D00_0000, 0x0000_4736_4E00_0000, 0x0000_4736_4F00_0000];
/// The bytes committed (one allocation granule).
pub const SIZE: usize = 64 * 1024;
/// Poses on the timeline.
pub const RING: usize = 16;

/// `space`: where a pose is.
pub const SPACE_WORLD: u32 = 0;
/// Metres along the vehicle's right / forward / up from its origin, look relative to the vehicle.
pub const SPACE_CAR: u32 = 1;
/// The same position; the look relative to the vehicle's heading on level ground.
pub const SPACE_CAR_LEVEL: u32 = 2;

/// `state`: what the mod is doing.
pub const ST_IDLE: u32 = 0;
pub const ST_SHOWING: u32 = 1;
pub const ST_WAITING: u32 = 2;

/// `reason`: why it isn't showing the app's camera.
pub const R_NONE: u32 = 0;
pub const R_NO_POSES: u32 = 1;
pub const R_STALE: u32 = 2;
pub const R_NOT_IN_GAME: u32 = 3;
pub const R_CUTSCENE: u32 = 4;
pub const R_NO_VEHICLE: u32 = 5;
pub const R_NO_CAMERA: u32 = 6;
pub const R_OTHER_CAMERA: u32 = 7;

/// `flags` from the app.
pub const F_FOCUS: u32 = 1;

/// One pose on the timeline: time (the app's `time.perf_counter()`, the same clock as the mod's),
/// position, and rotation as a quaternion (x, y, z, w) whose matrix columns are right, forward, up.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Sample {
    pub t: f64,
    pub pos: [f64; 3],
    pub q: [f32; 4],
}

/// The shared block. Offsets are fixed (the app mirrors them, `gta6lens/camlink.py`).
#[repr(C)]
pub struct Block {
    // ---- header, written by the mod
    pub magic: u64,         // 0
    pub version: u32,       // 8
    pub size: u32,          // 12
    pub generation: u32,    // 16: a new copy of the mod bumps it
    pub _pad0: u32,         // 20
    pub heartbeat: f64,     // 24: the mod's clock, seconds
    pub ticks: u32,         // 32
    pub applied: u32,       // 36: ticks that showed the app's camera
    pub state: u32,         // 40: ST_*
    pub reason: u32,        // 44: R_*
    // ---- the game, written by the mod (seqlock game_seq)
    pub game_seq: u32,      // 48
    pub in_vehicle: u32,    // 52
    pub game_t: f64,        // 56
    pub cam_pos: [f64; 3],  // 64: the gameplay camera (follows the player, also under ours)
    pub cam_rot: [f32; 3],  // 88: pitch, roll, yaw (radians)
    pub cam_fov: f32,       // 100
    pub ped_pos: [f64; 3],  // 104: the player
    pub veh_pos: [f64; 3],  // 128: the player's vehicle (when in_vehicle)
    pub veh_axes: [f32; 9], // 152: its right, forward, up
    pub veh_vel: [f32; 3],  // 188: m/s
    pub veh_addr: u64,      // 200
    pub ped_local: [f32; 3], // 208: the player along the vehicle's right / forward / up from its origin
    pub cutscene: u32,      // 220
    // ---- the app's camera, written by the app (seqlock seq)
    pub seq: u32,           // 224
    pub active: u32,        // 228
    pub space: u32,         // 232
    pub head: u32,          // 236: index of the newest pose
    pub delay: f64,         // 240: how far in the past to show, seconds
    pub fov: f32,           // 248: vertical field of view, degrees
    pub flags: u32,         // 252: F_*
    pub ring: [Sample; RING], // 256
}

const _: () = {
    assert!(core::mem::size_of::<Sample>() == 48);
    assert!(core::mem::offset_of!(Block, seq) == 224);
    assert!(core::mem::offset_of!(Block, ring) == 256);
    assert!(core::mem::size_of::<Block>() == 256 + 48 * RING);
};

/// Where the camera on screen is published, after the [`Block`] (version 2).
pub const VIEW_AT: usize = 1024;

/// The camera on screen, written by the mod every frame (seqlock `seq`).
#[repr(C)]
pub struct View {
    pub seq: u32,       // 0
    pub _pad: u32,      // 4
    pub t: f64,         // 8: the mod's clock (s)
    pub pos: [f64; 3],  // 16: world
    pub rot: [f32; 3],  // 40: pitch, roll, yaw (radians)
    pub fov: f32,       // 52: vertical, degrees
}

const _: () = {
    assert!(core::mem::size_of::<View>() == 56);
    assert!(VIEW_AT >= core::mem::size_of::<Block>() && VIEW_AT + 56 <= SIZE);
};

fn now_s() -> f64 {
    sys::now_us() as f64 / 1_000_000.0
}

/// Commits the block (or takes over one a previous copy of the mod left).
fn open_block() -> Option<*mut Block> {
    for &addr in &ADDRESSES {
        if sys::alloc_at(addr, SIZE) {
            let b = addr as *mut Block;
            // SAFETY: freshly committed, zeroed, ours.
            unsafe { init_header(b, 1) };
            return Some(b);
        }
        let r = sys::query(addr)?;
        if !r.writable() || r.base != addr || r.size < SIZE {
            continue;
        }
        let b = addr as *mut Block;
        // SAFETY: committed read-write memory (checked above).
        unsafe {
            if read_volatile(addr_of!((*b).magic)) == MAGIC {
                let g = read_volatile(addr_of!((*b).generation)).wrapping_add(1);
                init_header(b, g);
                return Some(b);
            }
        }
    }
    None
}

unsafe fn init_header(b: *mut Block, generation: u32) {
    write_volatile(addr_of_mut!((*b).version), VERSION);
    write_volatile(addr_of_mut!((*b).size), core::mem::size_of::<Block>() as u32);
    write_volatile(addr_of_mut!((*b).generation), generation);
    write_volatile(addr_of_mut!((*b).state), ST_IDLE);
    write_volatile(addr_of_mut!((*b).active), 0);
    // what an earlier copy of the mod was asked for is not ours to make
    core::ptr::write_bytes((b as usize + scene::SCENE_AT) as *mut u8, 0, SIZE - scene::SCENE_AT);
    fence(Ordering::Release);
    write_volatile(addr_of_mut!((*b).magic), MAGIC);
}

/// What the app asked for, copied out under its seqlock.
#[derive(Clone, Copy)]
struct Wanted {
    active: bool,
    space: u32,
    head: usize,
    delay: f64,
    fov: f32,
    flags: u32,
    ring: [Sample; RING],
}

fn read_wanted(b: *mut Block) -> Option<Wanted> {
    for _ in 0..8 {
        // SAFETY: the block is ours for the process's life; the app writes it from outside.
        unsafe {
            let s1 = read_volatile(addr_of!((*b).seq));
            if s1 & 1 != 0 {
                core::hint::spin_loop();
                continue;
            }
            fence(Ordering::Acquire);
            let w = Wanted {
                active: read_volatile(addr_of!((*b).active)) != 0,
                space: read_volatile(addr_of!((*b).space)),
                head: read_volatile(addr_of!((*b).head)) as usize % RING,
                delay: read_volatile(addr_of!((*b).delay)),
                fov: read_volatile(addr_of!((*b).fov)),
                flags: read_volatile(addr_of!((*b).flags)),
                ring: read_volatile(addr_of!((*b).ring)),
            };
            fence(Ordering::Acquire);
            if read_volatile(addr_of!((*b).seq)) == s1 {
                return Some(w);
            }
        }
    }
    None
}

// ------------------------------------------------------------------ maths

/// The columns right, forward, up of a quaternion.
fn q_cols(q: [f32; 4]) -> [Vec3; 3] {
    let [x, y, z, w] = q;
    [
        Vec3::new(1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)),
        Vec3::new(2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)),
        Vec3::new(2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)),
    ]
}

/// The app's camera at `t` on the timeline: position and quaternion, between the two poses around
/// it (past the newest it holds; a jump of over 0.25 s between poses is not blended across).
fn sample_at(w: &Wanted, t: f64) -> ([f64; 3], [f32; 4]) {
    let mut b = w.ring[w.head];
    let mut a = b;
    for n in 1..RING {
        let older = w.ring[(w.head + RING - n) % RING];
        if older.t <= 0.0 || older.t >= b.t || b.t - older.t > 0.25 {
            break;
        }
        a = older;
        if older.t <= t {
            break;
        }
        b = older;
    }
    let span = b.t - a.t;
    let k = if span < 1e-6 { 1.0 } else { ((t - a.t) / span).clamp(0.0, 1.0) };
    let mut pos = [0.0; 3];
    for i in 0..3 {
        pos[i] = a.pos[i] + (b.pos[i] - a.pos[i]) * k;
    }
    let dot: f32 = (0..4).map(|i| a.q[i] * b.q[i]).sum();
    let sgn = if dot < 0.0 { -1.0 } else { 1.0 };
    let mut q = [0.0f32; 4];
    for i in 0..4 {
        q[i] = a.q[i] + (sgn * b.q[i] - a.q[i]) * k as f32;
    }
    let len = libm::sqrtf(q.iter().map(|v| v * v).sum());
    if !(len > 1e-6) {
        return (pos, [0.0, 0.0, 0.0, 1.0]);
    }
    for v in q.iter_mut() {
        *v /= len;
    }
    (pos, q)
}

fn v3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

fn finite3(v: Vec3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}

/// The right, forward, up of a camera's angles (yaw, then pitch, then roll).
fn basis_of(r: Rotation) -> [Vec3; 3] {
    let (sy, cy) = (libm::sinf(r.yaw), libm::cosf(r.yaw));
    let (sp, cp) = (libm::sinf(r.pitch), libm::cosf(r.pitch));
    let (sr, cr) = (libm::sinf(r.roll), libm::cosf(r.roll));
    let f = Vec3::new(-sy * cp, cy * cp, sp);
    let r0 = Vec3::new(cy, sy, 0.0);
    let u0 = Vec3::new(sy * sp, -cy * sp, cp);
    [r0 * cr - u0 * sr, f, r0 * sr + u0 * cr]
}

/// A vehicle's heading frame on level ground: right, forward, up.
fn level_frame(axes: &[Vec3; 3]) -> [Vec3; 3] {
    let f = axes[1];
    let n = libm::sqrtf(f.x * f.x + f.y * f.y);
    if n < 0.2 {
        return *axes;
    }
    let fl = Vec3::new(f.x / n, f.y / n, 0.0);
    [Vec3::new(fl.y, -fl.x, 0.0), fl, Vec3::new(0.0, 0.0, 1.0)]
}

fn in_frame(frame: &[Vec3; 3], v: Vec3) -> Vec3 {
    frame[0] * v.x + frame[1] * v.y + frame[2] * v.z
}

// ------------------------------------------------------------------ the camera

/// Moves a script camera with the game's command. `cut`: a new view, not a movement (the game's
/// temporal effects start again instead of smearing one picture into the other).
fn set_coord(cam: Camera, p: Vec3, cut: bool) {
    let mut a = Args::new();
    a.i32(cam.id()).vec3(p).bool(cut);
    // SAFETY: (i32 cam, Vec3, bool cut).
    unsafe { raw::call(&cmd::SET_CAM_COORD, &a, 0) };
}

/// Turns it (radians, the game's rotation order 2).
fn set_rot(cam: Camera, r: Rotation, cut: bool) {
    let mut a = Args::new();
    a.i32(cam.id()).vec3(Vec3::new(r.pitch, r.roll, r.yaw)).u32(2).bool(cut);
    // SAFETY: (i32 cam, Vec3 rotation, i32 order, bool cut) -> bool.
    unsafe { raw::call(&cmd::SET_CAM_ROT, &a, 1) };
}

/// How the camera is attached now.
#[derive(Clone, Copy, PartialEq)]
enum Mount {
    Free,
    /// On a vehicle (its address), in SPACE_CAR or SPACE_CAR_LEVEL.
    Vehicle(usize, u32),
}

struct State {
    block: *mut Block,
    cam: Option<Camera>,
    /// Our camera was handed back and the game is still blending out of it.
    leaving: bool,
    mount: Mount,
    fov: f32,
    kept: bool,
    focus_at: u64,
    focused: bool,
    logged_reason: u32,
    err_at: u64,
    /// The camera on screen when ours shows (world position, rotation, fov).
    shown: Option<(Vec3, Rotation, f32)>,
    /// Where the free camera was a tick ago, and where it looked.
    was: Option<(Vec3, Vec3)>,
}

impl State {
    fn set_state(&mut self, state: u32, reason: u32) {
        // SAFETY: our block.
        unsafe {
            write_volatile(addr_of_mut!((*self.block).state), state);
            write_volatile(addr_of_mut!((*self.block).reason), reason);
        }
        if reason != self.logged_reason {
            self.logged_reason = reason;
            zrox::log!("state {state}, reason {reason}");
        }
    }

    /// Hands the screen back to the game and deletes our camera.
    fn release(&mut self, g: &Game<'_>, blend_ms: u32) {
        if let Some(cam) = self.cam.take() {
            if self.kept {
                let _ = g.keep_cameras_on_screen(false);
                self.kept = false;
            }
            if cam.is_rendering() {
                let _ = g.stop_rendering_cameras(blend_ms);
                self.leaving = true;
            }
            cam.destroy();
            zrox::log!("camera handed back to the game");
        }
        if self.focused {
            let _ = g.set_streaming_focus(None, 0);
            self.focused = false;
        }
        self.mount = Mount::Free;
    }
}

/// Copies what the app needs from the game into the block.
fn publish_game(g: &Game<'_>, b: *mut Block, cutscene: bool) {
    let cam = g.gameplay_camera();
    let me = g.player().ok();
    let ped = me.as_ref().and_then(|p| p.position().ok());
    let veh = me.as_ref().and_then(|p| p.vehicle().ok().flatten());
    let mut vehicle: Option<(Vec3, [Vec3; 3], Vec3, usize)> = None;
    if let Some(v) = veh {
        let e = v.entity();
        if let (Ok(p), Ok(ax)) = (e.position(), e.basis()) {
            vehicle = Some((p, ax, e.velocity().unwrap_or_default(), e.address()));
        }
    }
    // SAFETY: our block; the app reads it under game_seq.
    unsafe {
        let s = read_volatile(addr_of!((*b).game_seq)).wrapping_add(1) | 1;
        write_volatile(addr_of_mut!((*b).game_seq), s);
        fence(Ordering::Release);
        write_volatile(addr_of_mut!((*b).game_t), now_s());
        write_volatile(addr_of_mut!((*b).cam_pos), [cam.position.x as f64, cam.position.y as f64, cam.position.z as f64]);
        write_volatile(addr_of_mut!((*b).cam_rot), [cam.rotation.pitch, cam.rotation.roll, cam.rotation.yaw]);
        write_volatile(addr_of_mut!((*b).cam_fov), cam.fov);
        write_volatile(addr_of_mut!((*b).cutscene), cutscene as u32);
        if let Some(p) = ped {
            write_volatile(addr_of_mut!((*b).ped_pos), [p.x as f64, p.y as f64, p.z as f64]);
        }
        match vehicle {
            Some((p, ax, vel, addr)) => {
                write_volatile(addr_of_mut!((*b).in_vehicle), 1);
                write_volatile(addr_of_mut!((*b).veh_pos), [p.x as f64, p.y as f64, p.z as f64]);
                write_volatile(
                    addr_of_mut!((*b).veh_axes),
                    [ax[0].x, ax[0].y, ax[0].z, ax[1].x, ax[1].y, ax[1].z, ax[2].x, ax[2].y, ax[2].z],
                );
                write_volatile(addr_of_mut!((*b).veh_vel), [vel.x, vel.y, vel.z]);
                write_volatile(addr_of_mut!((*b).veh_addr), addr as u64);
                if let Some(pp) = ped {
                    let d = pp - p;
                    write_volatile(addr_of_mut!((*b).ped_local), [d.dot(ax[0]), d.dot(ax[1]), d.dot(ax[2])]);
                }
            }
            None => {
                write_volatile(addr_of_mut!((*b).in_vehicle), 0);
                write_volatile(addr_of_mut!((*b).veh_addr), 0);
            }
        }
        fence(Ordering::Release);
        write_volatile(addr_of_mut!((*b).game_seq), s.wrapping_add(1));
    }
}

fn tick(g: &Game<'_>, st: &mut State, scene: &scene::Scene) -> Result<Flow> {
    st.shown = None;
    let b = st.block;
    let now = now_s();
    // SAFETY: our block.
    unsafe {
        write_volatile(addr_of_mut!((*b).heartbeat), now);
        let t = read_volatile(addr_of!((*b).ticks));
        write_volatile(addr_of_mut!((*b).ticks), t.wrapping_add(1));
    }
    let cutscene = g.cutscene_active();
    publish_game(g, b, cutscene);

    let Some(w) = read_wanted(b) else {
        return Ok(Flow::Continue); // the app is mid-write all along: try on the next tick
    };
    if !w.active {
        st.release(g, 300);
        st.set_state(ST_IDLE, R_NO_POSES);
        return Ok(Flow::Continue);
    }
    let newest = w.ring[w.head];
    if newest.t <= 0.0 || now - newest.t > 1.0 {
        st.release(g, 300);
        st.set_state(ST_WAITING, R_STALE);
        return Ok(Flow::Continue);
    }
    let Ok(me) = g.player() else {
        st.release(g, 0);
        st.set_state(ST_WAITING, R_NOT_IN_GAME);
        return Ok(Flow::Continue);
    };
    if cutscene {
        st.release(g, 0);
        st.set_state(ST_WAITING, R_CUTSCENE);
        return Ok(Flow::Continue);
    }
    // Our own way out doesn't count, and it can take for ever: the blend waits for the game's time,
    // which stands still during an export.
    if !g.cameras_rendering() || st.cam.is_some() {
        st.leaving = false;
    }
    if st.cam.is_none() && !st.leaving && g.cameras_rendering() {
        // A mission's or another mod's script camera is on screen: leave it.
        st.set_state(ST_WAITING, R_OTHER_CAMERA);
        return Ok(Flow::Continue);
    }

    let delay = if w.delay > 0.0 && w.delay < 0.15 { w.delay } else { 0.0 };
    let (pos, q) = sample_at(&w, now - delay);
    let cols = q_cols(q);
    let fov = if w.fov.is_finite() { w.fov.clamp(5.0, 120.0) } else { 50.0 };

    // Where the camera goes this frame, in the world (to create it there), and how it is mounted.
    let (world_pos, world_rot, mount, vehicle) = match w.space {
        SPACE_CAR | SPACE_CAR_LEVEL => {
            let ride = match scene.cam_target {
                0 => me.vehicle().ok().flatten(),
                id => scene.vehicle(g, id),
            };
            let Some(v) = ride else {
                st.release(g, 300);
                st.set_state(ST_WAITING, R_NO_VEHICLE);
                return Ok(Flow::Continue);
            };
            let e = v.entity();
            let (vp, ax) = (e.position()?, e.basis()?);
            let local = v3(pos);
            let look = if w.space == SPACE_CAR_LEVEL { level_frame(&ax) } else { ax };
            let fwd = in_frame(&look, cols[1]);
            let rows = [in_frame(&look, cols[0]), fwd, in_frame(&look, cols[2])];
            let wp = vp + in_frame(&ax, local);
            (wp, rotation_of(rows), Mount::Vehicle(e.address(), w.space), Some((v, local, look, ax)))
        }
        _ => {
            let p = v3(pos);
            (p, rotation_of([cols[0], cols[1], cols[2]]), Mount::Free, None)
        }
    };
    if !finite3(world_pos) {
        return Ok(Flow::Continue);
    }

    // The camera: made once, then moved.
    let cam = match st.cam {
        Some(c) if c.exists() => c,
        _ => {
            st.cam = None;
            st.mount = Mount::Free;
            match g.create_camera(world_pos, world_rot, fov) {
                Ok(c) => {
                    st.cam = Some(c);
                    st.fov = fov;
                    zrox::log!("camera {} made at ({:.1}, {:.1}, {:.1})", c.id(), world_pos.x, world_pos.y, world_pos.z);
                    c
                }
                Err(e) => {
                    zrox::log!("no camera: {e:?}");
                    st.set_state(ST_WAITING, R_NO_CAMERA);
                    return Ok(Flow::Continue);
                }
            }
        }
    };

    match (mount, vehicle) {
        (Mount::Vehicle(..), Some((v, local, look, ax))) => {
            // Look 10 m ahead of the camera along the chosen frame.
            let dir = in_frame(&look, cols[1]);
            if st.mount != mount {
                let e = v.entity();
                if st.mount != Mount::Free {
                    let _ = cam.detach();
                    let _ = cam.stop_pointing();
                }
                cam.attach_to(&e, local)?;
                if w.space == SPACE_CAR {
                    // In the vehicle's own axes.
                    let ahead = Vec3::new(dir.dot(ax[0]), dir.dot(ax[1]), dir.dot(ax[2])) * 10.0;
                    cam.point_at(&e, local + ahead)?;
                } else {
                    cam.point_at_world_offset(&e, in_frame(&ax, local) + dir * 10.0)?;
                }
                st.mount = mount;
            } else {
                let look_off = if w.space == SPACE_CAR {
                    local + Vec3::new(dir.dot(ax[0]), dir.dot(ax[1]), dir.dot(ax[2])) * 10.0
                } else {
                    in_frame(&ax, local) + dir * 10.0
                };
                let _ = cam.glide_offsets(local, look_off);
            }
        }
        _ => {
            if st.mount != Mount::Free {
                let _ = cam.detach();
                let _ = cam.stop_pointing();
                st.mount = Mount::Free;
            }
            // Further than a camera moves in a frame: a cut between shots.
            let cut = st.was.is_some_and(|(p, f)| p.distance(world_pos) > 4.0 || f.dot(cols[1]) < 0.9);
            set_coord(cam, world_pos, cut);
            set_rot(cam, world_rot, cut);
            st.was = Some((world_pos, cols[1]));
        }
    }
    if (fov - st.fov).abs() > 0.01 {
        let _ = cam.set_fov(fov);
        st.fov = fov;
    }

    if !cam.is_rendering() {
        g.render_cameras(&cam, 0)?;
        zrox::log!("showing the GTA6Lens camera");
    }
    if !st.kept {
        st.kept = g.keep_cameras_on_screen(true).is_ok();
    }

    // The world streams around the player: keep it loaded around a camera that flew away.
    let far = me.position().map(|p| p.distance(world_pos) > 80.0).unwrap_or(false);
    let ms = g.now_ms();
    if far && w.flags & F_FOCUS != 0 {
        if !st.focused || ms.saturating_sub(st.focus_at) > 2_000 {
            let _ = g.set_streaming_focus(Some(world_pos), 3_000);
            st.focus_at = ms;
            st.focused = true;
        }
    } else if st.focused {
        let _ = g.set_streaming_focus(None, 0);
        st.focused = false;
    }

    // SAFETY: our block.
    unsafe {
        let a = read_volatile(addr_of!((*b).applied));
        write_volatile(addr_of_mut!((*b).applied), a.wrapping_add(1));
    }
    st.shown = Some((world_pos, world_rot, fov));
    st.set_state(ST_SHOWING, R_NONE);
    Ok(Flow::Continue)
}

/// Publishes the camera on screen (ours, else the game's) after the camera's own tick: the
/// Synthesizer turns it into a key.
fn publish_view(g: &Game<'_>, st: &State) {
    let (p, r, fov) = st.shown.unwrap_or_else(|| {
        let c = g.gameplay_camera();
        (c.position, c.rotation, c.fov)
    });
    let v = (st.block as usize + VIEW_AT) as *mut View;
    // SAFETY: our block; the app reads it under seq.
    unsafe {
        let q = read_volatile(addr_of!((*v).seq)).wrapping_add(1) | 1;
        write_volatile(addr_of_mut!((*v).seq), q);
        fence(Ordering::Release);
        write_volatile(addr_of_mut!((*v).t), now_s());
        write_volatile(addr_of_mut!((*v).pos), [p.x as f64, p.y as f64, p.z as f64]);
        write_volatile(addr_of_mut!((*v).rot), [r.pitch, r.roll, r.yaw]);
        write_volatile(addr_of_mut!((*v).fov), fov);
        fence(Ordering::Release);
        write_volatile(addr_of_mut!((*v).seq), q.wrapping_add(1));
    }
}

fn register(m: &mut Mod) {
    m.author("GTA6Lens").description("Your phone as a camera in GTA VI");
    let state: Rc<RefCell<Option<State>>> = Rc::new(RefCell::new(None));

    let stage: Rc<RefCell<Option<scene::Scene>>> = Rc::new(RefCell::new(None));
    let stage2 = stage.clone();
    let s = state.clone();
    m.on_start(move |g| {
        let Some(block) = open_block() else {
            zrox::log!("no free address for the shared block: GTA6Lens can't reach the game");
            return Ok(());
        };
        zrox::log!("shared block at {:#x}", block as usize);
        *s.borrow_mut() = Some(State {
            block,
            cam: None,
            leaving: false,
            mount: Mount::Free,
            fov: 0.0,
            kept: false,
            focus_at: 0,
            focused: false,
            logged_reason: u32::MAX,
            err_at: 0,
            shown: None,
            was: None,
        });
        let s2 = s.clone();
        *stage2.borrow_mut() = Some(scene::Scene::new(block as usize));
        let stage3 = stage2.clone();
        g.every(1, move |g| {
            let mut guard = s2.borrow_mut();
            let Some(st) = guard.as_mut() else { return Ok(Flow::Stop) };
            let mut stage = stage3.borrow_mut();
            let Some(scene) = stage.as_mut() else { return Ok(Flow::Continue) };
            // The scene first: the camera then rides on what is there now, not a frame ago.
            let view = st.shown.unwrap_or_else(|| {
                let c = g.gameplay_camera();
                (c.position, c.rotation, c.fov)
            });
            // SAFETY: our block.
            let delay = unsafe { read_volatile(addr_of!((*st.block).delay)) };
            let delay = if delay > 0.0 && delay < 0.15 { delay } else { 0.0 };
            scene.tick(g, now_s(), delay, (view.0, basis_of(view.1)));
            let r = tick(g, st, scene);
            publish_view(g, st);
            scene.hud(g, st.shown.is_some());
            match r {
                Ok(f) => Ok(f),
                Err(e) => {
                    // A vehicle gone mid-frame and the like: skip this frame, carry on (logged at
                    // most once a second).
                    let ms = g.now_ms();
                    if ms.saturating_sub(st.err_at) > 1_000 {
                        st.err_at = ms;
                        zrox::log!("tick: {e:?}");
                    }
                    Ok(Flow::Continue)
                }
            }
        });
        Ok(())
    });

    let s = state.clone();
    m.on_unload(move |g| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.release(g, 0);
            // SAFETY: our block.
            unsafe { write_volatile(addr_of_mut!((*st.block).state), ST_IDLE) };
        }
        if let Some(scene) = stage.borrow_mut().as_mut() {
            scene.hud(g, false);
            scene.clear(g);
        }
        Ok(())
    });
}
