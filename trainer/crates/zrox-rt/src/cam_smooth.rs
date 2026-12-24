//! Frame-smooth camera offsets.
//!
//! Mods update their cameras from the hook, which runs fewer times a second than the game draws
//! frames (about 20 against 30 here), so a camera whose offsets change at every update moves in
//! steps: some frames it moves, some it doesn't. [`glide`] hands the new offsets to a hook on the
//! game's camera update (it runs once a frame, right after the cameras are worked out; Menyoo DX12
//! hooks the same call): each frame it eases the camera from where it was towards the new offsets,
//! over the time between two updates, so it moves a little every frame.
//!
//! The hook redirects one `call` in the frame's camera step ([`g::CAM_FRAME_CALL`] to
//! [`g::CAM_FRAME_UPDATE`]) through a relay to [`hooked`], which calls the game's function first.
//! [`uninstall`] puts the game's own call back; a later copy of the runtime does the same before
//! hooking it again.
//!
//! The same hook runs the chase rig ([`rig`]): a following camera worked out every frame from the
//! vehicle it rides on, rather than eased between a mod's updates.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};

use crate::math::Vec3;

#[allow(unused_imports)]
use zrox_layout::game as g;

/// The camera being eased (-1: none).
static HANDLE: AtomicI32 = AtomicI32::new(-1);
/// Its offsets (attach x, y, z, look x, y, z) when the latest update came, and the new ones.
static FROM: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
static TO: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];
/// When the latest update came (µs), and the usual time between updates (µs).
static SET_US: AtomicU64 = AtomicU64::new(0);
static INTERVAL_US: AtomicU64 = AtomicU64::new(45_000);
/// Whether the hook is in.
static INSTALLED: AtomicBool = AtomicBool::new(false);
/// The hook could not go in: offsets are set at once instead.
static FAILED: AtomicBool = AtomicBool::new(false);
/// Frames the hook eased a camera on (for the log).
static FRAMES: AtomicU64 = AtomicU64::new(0);

fn load(a: &[AtomicU32; 6]) -> [f32; 6] {
    core::array::from_fn(|i| f32::from_bits(a[i].load(Ordering::Relaxed)))
}

fn store(a: &[AtomicU32; 6], v: [f32; 6]) {
    for (i, x) in v.iter().enumerate() {
        a[i].store(x.to_bits(), Ordering::Relaxed);
    }
}

/// Where the eased camera is at time `now` (µs).
fn at(now: u64) -> [f32; 6] {
    let (from, to) = (load(&FROM), load(&TO));
    let span = INTERVAL_US.load(Ordering::Relaxed).max(1) as f32;
    let t = ((now.saturating_sub(SET_US.load(Ordering::Relaxed))) as f32 / span).clamp(0.0, 1.0);
    core::array::from_fn(|i| from[i] + (to[i] - from[i]) * t)
}

/// Puts the frame hook in, once. Whether it is in.
fn ensure_installed() -> bool {
    if !INSTALLED.load(Ordering::Acquire) && !FAILED.load(Ordering::Relaxed) {
        // SAFETY: called from the runtime's hook in a verified game.
        match unsafe { imp::install() } {
            Ok(()) => {
                INSTALLED.store(true, Ordering::Release);
                crate::log!("camera: eased frame by frame (frame hook in)");
            }
            Err(e) => {
                FAILED.store(true, Ordering::Relaxed);
                crate::log!("camera: no frame hook ({e}); offsets change at each update");
            }
        }
    }
    INSTALLED.load(Ordering::Acquire)
}

/// The game camera's field of view times this (`f32` bits; 1.0: the game's own), and frames it was
/// applied on (for the log).
static FOV_SCALE: AtomicU32 = AtomicU32::new(0x3F80_0000);
static FOV_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Widens (or narrows) the game's own camera by `scale` (1.0: as the game has it), every frame,
/// in the frame the picture is drawn from. This scales the gameplay director's final view,
/// including its aiming and vehicle camera modes. The game
/// works the frame out afresh every frame, so 1.0 puts its own back at once. `false` if the frame
/// hook can't go in.
pub fn set_fov_scale(scale: f32) -> bool {
    let scale = if scale.is_finite() { scale.clamp(0.5, 2.0) } else { 1.0 };
    FOV_SCALE.store(scale.to_bits(), Ordering::Release);
    scale == 1.0 || ensure_installed()
}

/// Frames the field of view was changed on so far.
pub fn fov_frames() -> u64 {
    FOV_FRAMES.load(Ordering::Relaxed)
}

fn apply_fov() {
    let scale = f32::from_bits(FOV_SCALE.load(Ordering::Acquire));
    if scale == 1.0 {
        return;
    }
    let link = crate::link::game_addr;
    // SAFETY: statics in the verified game image. The director pointers are compared by value.
    unsafe {
        let gameplay = core::ptr::read_volatile(link(g::GAMEPLAY_CAMERA) as *const usize);
        let active = core::ptr::read_volatile(link(g::ACTIVE_CAMERA_DIRECTOR) as *const usize);
        if gameplay == 0 || active != gameplay {
            return;
        }
        let final_fov = link(g::CAM_FINAL_FOV) as *mut f32;
        let fov = core::ptr::read_volatile(final_fov);
        if !(1.0..=150.0).contains(&fov) {
            return;
        }
        core::ptr::write_volatile(final_fov, (fov * scale).clamp(1.0, 150.0));
    }
    FOV_FRAMES.fetch_add(1, Ordering::Relaxed);
}

/// Moves camera `handle`'s ride and look offsets to `attach` / `look`, eased frame by frame over
/// the time until the next update. Falls back to setting them at once if the frame hook can't go
/// in. `false` if the camera is gone or rides on nothing.
pub fn glide(handle: i32, attach: [f32; 3], look: [f32; 3]) -> bool {
    let new = [attach[0], attach[1], attach[2], look[0], look[1], look[2]];
    if !ensure_installed() {
        return crate::engine::cam_set_offsets_quietly(handle, attach, look);
    }
    // Gliding takes over from a chase rig.
    RIG_HANDLE.store(-1, Ordering::Release);
    let now = crate::sys::now_us();
    if HANDLE.load(Ordering::Acquire) == handle {
        // The time between updates, smoothed (so one slow update doesn't stretch the next).
        let dt = now.saturating_sub(SET_US.load(Ordering::Relaxed));
        if (5_000..250_000).contains(&dt) {
            let old = INTERVAL_US.load(Ordering::Relaxed);
            INTERVAL_US.store((old * 3 + dt) / 4, Ordering::Relaxed);
        }
        store(&FROM, at(now));
    } else {
        // A new camera starts where it is told.
        if !crate::engine::cam_set_offsets_quietly(handle, attach, look) {
            return false;
        }
        store(&FROM, new);
    }
    store(&TO, new);
    SET_US.store(now, Ordering::Relaxed);
    HANDLE.store(handle, Ordering::Release);
    true
}

/// Stops easing and any chase rig (the camera is gone, or something else moves it now).
pub fn stop() {
    HANDLE.store(-1, Ordering::Release);
    RIG_HANDLE.store(-1, Ordering::Release);
}

/// How many frames the hook eased a camera on.
pub fn frames() -> u64 {
    FRAMES.load(Ordering::Relaxed)
}

/// Runs once a frame in place of the game's camera call.
#[allow(dead_code)]
extern "C" fn hooked() {
    let f = crate::link::game_addr(g::CAM_FRAME_UPDATE.rva);
    // SAFETY: the game's own function, which the redirected call went to (no arguments).
    unsafe { core::mem::transmute::<usize, extern "C" fn()>(f)() };
    apply_fov();
    let now = crate::sys::now_us();
    if rig_frame(now) {
        return;
    }
    let h = HANDLE.load(Ordering::Acquire);
    if h < 0 {
        return;
    }
    let v = at(now);
    if crate::engine::cam_set_offsets_quietly(h, [v[0], v[1], v[2]], [v[3], v[4], v[5]]) {
        FRAMES.fetch_add(1, Ordering::Relaxed);
    } else {
        HANDLE.store(-1, Ordering::Release);
    }
}

// ---- Chase rig ----------------------------------------------------------------------------
//
// Easing offsets between a mod's updates still moves the camera in segments: one straight piece
// per update, and when an update comes late the camera stops for a frame or two and then catches
// up. A chase camera whose offsets follow the vehicle's slide (its angle changes all the time)
// shows that as a stutter. The rig works the offsets out here instead, every frame, from the
// vehicle the camera rides on: its axes and its movement this frame. The mod only hands over the
// settings (and whether the gas is down) at each update.

/// A chase camera worked out every frame (see [`rig`]). Angles in radians, distances in metres,
/// rates per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rig {
    /// 0: rides in the vehicle's axes and swings with slides; 1: rides in the vehicle's axes,
    /// straight behind; 2: rides in the world's axes and turns to the vehicle's path.
    pub mode: u32,
    /// Mode 0: the share of the slide's angle the camera turns.
    pub swing_amount: f32,
    /// The most the camera turns away from the nose.
    pub max_angle: f32,
    /// How quickly it turns to the path.
    pub feel: f32,
    /// The fastest it turns.
    pub swing_speed: f32,
    pub distance: f32,
    pub height: f32,
    pub ahead: f32,
    pub look_height: f32,
    /// Below this speed (m/s) it stays behind the nose.
    pub min_speed: f32,
    /// Mode 0: how quickly it levels out a lean.
    pub level_follow: f32,
    /// Extra distance per m/s of speed while on the gas, and the most of it.
    pub pull_back: f32,
    pub max_pull_back: f32,
    /// How quickly it pulls back on the gas, and pushes back in off it.
    pub pull_out: f32,
    pub push_in: f32,
    pub on_gas: bool,
    /// The field of view to ease to (degrees; 0: leave it alone), and how quickly (per second).
    pub fov: f32,
    pub fov_follow: f32,
}

const RIG_FIELDS: usize = 18;

impl Rig {
    fn pack(self) -> [f32; RIG_FIELDS] {
        [
            self.mode as f32, self.swing_amount, self.max_angle, self.feel, self.swing_speed, self.distance,
            self.height, self.ahead, self.look_height, self.min_speed, self.level_follow, self.pull_back,
            self.max_pull_back, self.pull_out, self.push_in, if self.on_gas { 1.0 } else { 0.0 },
            self.fov, self.fov_follow,
        ]
    }

    fn unpack(v: [f32; RIG_FIELDS]) -> Self {
        Self {
            mode: v[0] as u32,
            swing_amount: v[1],
            max_angle: v[2],
            feel: v[3],
            swing_speed: v[4],
            distance: v[5],
            height: v[6],
            ahead: v[7],
            look_height: v[8],
            min_speed: v[9],
            level_follow: v[10],
            pull_back: v[11],
            max_pull_back: v[12],
            pull_out: v[13],
            push_in: v[14],
            on_gas: v[15] > 0.5,
            fov: v[16],
            fov_follow: v[17],
        }
    }
}

/// The camera the rig drives (-1: none), its settings, and a request to start afresh.
static RIG_HANDLE: AtomicI32 = AtomicI32::new(-1);
static RIG_PARAMS: [AtomicU32; RIG_FIELDS] = [const { AtomicU32::new(0) }; RIG_FIELDS];
static RIG_RESET: AtomicBool = AtomicBool::new(false);
/// The velocity (x, y) to start from on a fresh start.
static RIG_START_VEL: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// How far the camera is turned off the nose, or the slide's angle (radians, unsigned).
static RIG_SLIDE: AtomicU32 = AtomicU32::new(0);
/// Frames the rig worked a camera out on (for the log).
static RIG_FRAMES: AtomicU64 = AtomicU64::new(0);

/// The rig's state: only the frame hook touches it.
struct RigState {
    live: bool,
    last_us: u64,
    /// The vehicle's position and nose on the last frame (an unchanged pair: the game didn't move
    /// it, e.g. paused).
    last_pos: Vec3,
    last_fwd: Vec3,
    prev: Vec3,
    /// Time since the vehicle last moved (s).
    still: f32,
    vel: (f32, f32),
    swing: f32,
    aim: (f32, f32),
    level_up: Vec3,
    pulled: f32,
    /// The field of view shown (degrees; 0: not known yet).
    fov: f32,
}

struct StateCell(UnsafeCell<RigState>);
// SAFETY: only the frame hook (one call at a time, on the game's camera step) uses the state.
unsafe impl Sync for StateCell {}

static RIG_STATE: StateCell = StateCell(UnsafeCell::new(RigState {
    live: false,
    last_us: 0,
    last_pos: Vec3::new(0.0, 0.0, 0.0),
    last_fwd: Vec3::new(0.0, 0.0, 0.0),
    prev: Vec3::new(0.0, 0.0, 0.0),
    still: 0.0,
    vel: (0.0, 0.0),
    swing: 0.0,
    aim: (0.0, 1.0),
    level_up: Vec3::new(0.0, 0.0, 1.0),
    pulled: 0.0,
    fov: 0.0,
}));

/// How quickly the measured velocity follows the vehicle's movement (s).
const VEL_SMOOTH_S: f32 = 0.06;

/// Drives camera `handle` (attached to and pointing at a vehicle, see the module) with the chase
/// rig: from the next frame its offsets are worked out every frame. Call it again at each update
/// with the latest settings; `fresh` starts the rig over (a new vehicle or mode), from velocity
/// `start_vel`, otherwise it carries on smoothly (a camera replaced on the same vehicle too).
/// `false` if the frame hook can't go in (nothing changes then).
pub fn rig(handle: i32, settings: Rig, fresh: bool, start_vel: Vec3) -> bool {
    if handle < 0 || !ensure_installed() {
        return false;
    }
    for (slot, v) in RIG_PARAMS.iter().zip(settings.pack()) {
        slot.store(v.to_bits(), Ordering::Relaxed);
    }
    if fresh {
        RIG_START_VEL[0].store(start_vel.x.to_bits(), Ordering::Relaxed);
        RIG_START_VEL[1].store(start_vel.y.to_bits(), Ordering::Relaxed);
        RIG_RESET.store(true, Ordering::Release);
    }
    // The rig takes over from gliding.
    HANDLE.store(-1, Ordering::Release);
    RIG_HANDLE.store(handle, Ordering::Release);
    true
}

/// Whether the rig is driving camera `handle` (it stops when the camera is gone or rides on
/// nothing).
pub fn rig_running(handle: i32) -> bool {
    handle >= 0 && RIG_HANDLE.load(Ordering::Acquire) == handle
}

/// How far the rig's camera is turned off the nose (free mode), or the slide's angle (radians).
pub fn rig_slide() -> f32 {
    f32::from_bits(RIG_SLIDE.load(Ordering::Relaxed))
}

/// How many frames the rig worked a camera out on.
pub fn rig_frames() -> u64 {
    RIG_FRAMES.load(Ordering::Relaxed)
}

fn turn2(v: (f32, f32), a: f32) -> (f32, f32) {
    let (s, c) = (libm::sinf(a), libm::cosf(a));
    (v.0 * c - v.1 * s, v.0 * s + v.1 * c)
}

fn angle2(a: (f32, f32), b: (f32, f32)) -> f32 {
    libm::atan2f(a.0 * b.1 - a.1 * b.0, a.0 * b.0 + a.1 * b.1)
}

fn finite3(v: Vec3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}

/// One frame of the rig: `true` if it drove a camera (or just stopped), so gliding is skipped.
fn rig_frame(now: u64) -> bool {
    let handle = RIG_HANDLE.load(Ordering::Acquire);
    if handle < 0 {
        return false;
    }
    let veh = crate::engine::cam_attach_entity(handle);
    if !crate::engine::plausible(veh) {
        RIG_HANDLE.store(-1, Ordering::Release);
        return true;
    }
    let p = Rig::unpack(core::array::from_fn(|i| f32::from_bits(RIG_PARAMS[i].load(Ordering::Relaxed))));
    // SAFETY: the frame hook is the only user of the state, one call at a time.
    let st = unsafe { &mut *RIG_STATE.0.get() };
    // SAFETY: the entity the live camera rides on (the game clears that link when it goes); plain
    // reads of its matrix and position.
    let (basis, pos) = unsafe { (crate::engine::basis(veh), crate::engine::position(veh)) };
    let reset = RIG_RESET.swap(false, Ordering::AcqRel);
    let start_vel = (
        f32::from_bits(RIG_START_VEL[0].load(Ordering::Relaxed)),
        f32::from_bits(RIG_START_VEL[1].load(Ordering::Relaxed)),
    );
    if reset || !st.live {
        // Start from the field of view the camera has.
        st.fov = crate::engine::cam_fov(handle).filter(|f| (1.0..=130.0).contains(f)).unwrap_or(0.0);
    }
    let Some((attach, look, slide, fov)) = rig_step(st, &p, basis, pos, now, reset, start_vel) else { return true };
    RIG_SLIDE.store(slide.to_bits(), Ordering::Relaxed);
    if crate::engine::cam_set_offsets_quietly(handle, [attach.x, attach.y, attach.z], [look.x, look.y, look.z]) {
        RIG_FRAMES.fetch_add(1, Ordering::Relaxed);
        if let Some(fov) = fov {
            crate::engine::cam_set_fov_quietly(handle, fov);
        }
    } else {
        RIG_HANDLE.store(-1, Ordering::Release);
    }
    true
}

/// The rig's work for one frame, from the vehicle's axes and position at time `now` (µs): the
/// ride and look offsets, the slide angle and the field of view to show (if it eases one), or
/// `None` to leave the camera as it is.
fn rig_step(
    st: &mut RigState,
    p: &Rig,
    [right, fwd, up]: [Vec3; 3],
    pos: Vec3,
    now: u64,
    reset: bool,
    start_vel: (f32, f32),
) -> Option<(Vec3, Vec3, f32, Option<f32>)> {
    if !(finite3(right) && finite3(fwd) && finite3(up) && finite3(pos)) {
        return None;
    }
    let fresh = reset || !st.live;
    // A frame where the game hasn't moved the vehicle at all (paused, or no simulation step this
    // frame): nothing changes, and its time doesn't count, so the camera doesn't drift round a
    // paused car or ease ahead of the simulation.
    if !fresh && pos == st.last_pos && fwd == st.last_fwd {
        st.last_us = now;
        return None;
    }
    st.last_pos = pos;
    st.last_fwd = fwd;
    let dt = if fresh || st.last_us == 0 || now <= st.last_us {
        0.0
    } else {
        ((now - st.last_us) as f32 / 1_000_000.0).min(0.1)
    };
    st.last_us = now;
    let nose_len = libm::sqrtf(fwd.x * fwd.x + fwd.y * fwd.y);
    if nose_len < 1e-3 {
        return None;
    }
    let nose = (fwd.x / nose_len, fwd.y / nose_len);

    // The vehicle's movement over the ground, measured frame to frame (frames where it hasn't
    // moved yet add their time to the next step).
    if fresh {
        st.prev = pos;
        st.still = 0.0;
        st.vel = start_vel;
        if !(st.vel.0.is_finite() && st.vel.1.is_finite()) {
            st.vel = (0.0, 0.0);
        }
    } else {
        st.still += dt;
        let (dx, dy) = (pos.x - st.prev.x, pos.y - st.prev.y);
        let moved = libm::sqrtf(dx * dx + dy * dy);
        if moved > 0.0005 || st.still > 0.25 {
            // A jump of more than 20 m is a teleport, not movement.
            if st.still > 0.0 && moved < 20.0 {
                let k = 1.0 - libm::expf(-st.still / VEL_SMOOTH_S);
                st.vel.0 += (dx / st.still - st.vel.0) * k;
                st.vel.1 += (dy / st.still - st.vel.1) * k;
            }
            st.prev = pos;
            st.still = 0.0;
        }
    }
    let speed = libm::sqrtf(st.vel.0 * st.vel.0 + st.vel.1 * st.vel.1);
    let max_angle = p.max_angle.max(0.0);
    // Where the camera wants to look, as an angle from the nose: along the path when moving
    // forwards (or sideways), behind the nose when slow or reversing.
    let target = if speed > p.min_speed && speed > 1e-3 {
        let path = (st.vel.0 / speed, st.vel.1 / speed);
        if path.0 * nose.0 + path.1 * nose.1 > -0.2 {
            angle2(nose, path).clamp(-max_angle, max_angle)
        } else {
            0.0
        }
    } else {
        0.0
    };

    // Pull back with speed on the gas; push back in off it.
    if fresh {
        st.pulled = 0.0;
    }
    let (goal, rate) = if p.on_gas {
        ((speed * p.pull_back).min(p.max_pull_back).max(st.pulled), p.pull_out)
    } else {
        (0.0, p.push_in)
    };
    st.pulled += (goal - st.pulled) * (1.0 - libm::expf(-rate.max(0.0) * dt));
    let back = p.distance + st.pulled;

    let k = 1.0 - libm::expf(-p.feel.max(0.0) * dt);
    let limit = p.swing_speed.max(0.0) * dt;
    let (attach, look, slide) = match p.mode {
        0 => {
            // Swinging: the offsets turned by the swing, in the body's axes tipped towards a
            // smoothed "up" (slow leans are levelled out, quick bumps ride with the body).
            let want = target * p.swing_amount;
            if fresh {
                st.swing = want;
            } else {
                st.swing += ((want - st.swing) * k).clamp(-limit, limit);
            }
            st.swing = st.swing.clamp(-max_angle, max_angle);
            let world_up = Vec3::new(right.z, fwd.z, up.z);
            if fresh {
                st.level_up = world_up;
            } else {
                st.level_up = st.level_up + (world_up - st.level_up) * (1.0 - libm::expf(-p.level_follow.max(0.0) * dt));
            }
            let up_l = st.level_up * (1.0 / st.level_up.length().max(1e-3));
            let f0 = Vec3::new(0.0, 1.0, 0.0) - up_l * up_l.y;
            let fwd_l = f0 * (1.0 / f0.length().max(1e-3));
            let right_l = Vec3::new(
                fwd_l.y * up_l.z - fwd_l.z * up_l.y,
                fwd_l.z * up_l.x - fwd_l.x * up_l.z,
                fwd_l.x * up_l.y - fwd_l.y * up_l.x,
            );
            // Counter-clockwise (to the left) for a positive swing.
            let sdir = fwd_l * libm::cosf(st.swing) - right_l * libm::sinf(st.swing);
            let a = sdir * -back + up_l * p.height;
            let l = sdir * p.ahead + up_l * p.look_height;
            (a, l, if speed > p.min_speed { target.abs() } else { 0.0 })
        }
        1 => (
            Vec3::new(0.0, -back, p.height),
            Vec3::new(0.0, p.ahead, p.look_height),
            if speed > p.min_speed { target.abs() } else { 0.0 },
        ),
        _ => {
            // Free: the aim in the world's axes, eased towards the nose turned by `target`, never
            // faster than the swing speed and never further than the max angle from the nose.
            let want = turn2(nose, target);
            if fresh {
                st.aim = want;
            } else {
                let step = (angle2(st.aim, want) * k).clamp(-limit, limit);
                let next = turn2(st.aim, step);
                let off = angle2(nose, next);
                st.aim = if off.abs() > max_angle { turn2(nose, off.clamp(-max_angle, max_angle)) } else { next };
            }
            let n = libm::sqrtf(st.aim.0 * st.aim.0 + st.aim.1 * st.aim.1);
            st.aim = if n > 1e-3 { (st.aim.0 / n, st.aim.1 / n) } else { nose };
            let dir = Vec3::new(st.aim.0, st.aim.1, 0.0);
            let lift = Vec3::new(0.0, 0.0, 1.0);
            (dir * -back + lift * p.height, dir * p.ahead + lift * p.look_height, angle2(nose, st.aim).abs())
        }
    };
    // The field of view eases every frame too (set at each update, it zoomed in steps).
    let fov = if p.fov >= 1.0 && p.fov <= 130.0 {
        if !(1.0..=130.0).contains(&st.fov) {
            st.fov = p.fov;
        } else {
            st.fov += (p.fov - st.fov) * (1.0 - libm::expf(-p.fov_follow.max(0.0) * dt));
        }
        Some(st.fov.clamp(1.0, 130.0))
    } else {
        None
    };
    st.live = true;
    (finite3(attach) && finite3(look) && slide.is_finite()).then_some((attach, look, slide, fov))
}

/// Puts the game's own call back (at unload).
pub fn uninstall() {
    stop();
    if INSTALLED.swap(false, Ordering::AcqRel) {
        // SAFETY: restores the game's own bytes at a verified site.
        unsafe { imp::restore() };
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod imp {
    use alloc::string::String;
    use core::ffi::c_void;

    use super::*;
    use crate::hooks::{self, CallSite, HookStatus};

    /// The game's own `call rel32` at the site.
    fn original_bytes(base: usize) -> [u8; 5] {
        let from = base + g::CAM_FRAME_CALL as usize;
        let rel = (base as i64 + g::CAM_FRAME_UPDATE.rva as i64) - (from as i64 + 5);
        let r = (rel as i32).to_le_bytes();
        [0xE8, r[0], r[1], r[2], r[3]]
    }

    pub unsafe fn restore() {
        let base = hooks::game_base();
        let Some(api) = crate::win32::api() else { return };
        if base == 0 {
            return;
        }
        let from = base + g::CAM_FRAME_CALL as usize;
        let bytes = original_bytes(base);
        let mut old = 0u32;
        if (api.virtual_protect)(from as *const c_void, 5, 0x40, &mut old) == 0 {
            return;
        }
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), from as *mut u8, 5);
        let mut unused = 0u32;
        (api.virtual_protect)(from as *const c_void, 5, old, &mut unused);
        (api.flush_instruction_cache)((api.get_current_process)(), from as *const c_void, 5);
    }

    pub unsafe fn install() -> Result<(), String> {
        let base = hooks::game_base();
        if base == 0 {
            return Err(String::from("no game image"));
        }
        let size = hooks::game_size();
        let from = base + g::CAM_FRAME_CALL as usize;
        let here = core::slice::from_raw_parts(from as *const u8, 5);
        if here[0] != 0xE8 {
            return Err(String::from("the camera call isn't a call"));
        }
        if here != original_bytes(base) {
            // An earlier copy of the runtime (unloaded without putting it back) has it: take it.
            restore();
        }
        let call = CallSite { call_rva: g::CAM_FRAME_CALL, original_rva: g::CAM_FRAME_UPDATE.rva, replacement: hooked as *const c_void };
        match hooks::redirect_with_tail_jumps(base, size, &[call], &[])? {
            HookStatus::Installed => Ok(()),
            HookStatus::AlreadyPatched => Err(String::from("something else hooks the camera call")),
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod imp {
    pub unsafe fn install() -> Result<(), alloc::string::String> {
        Err(alloc::string::String::from("only on Windows"))
    }
    pub unsafe fn restore() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> RigState {
        RigState {
            live: false,
            last_us: 0,
            last_pos: Vec3::new(0.0, 0.0, 0.0),
            last_fwd: Vec3::new(0.0, 0.0, 0.0),
            prev: Vec3::new(0.0, 0.0, 0.0),
            still: 0.0,
            vel: (0.0, 0.0),
            swing: 0.0,
            aim: (0.0, 1.0),
            level_up: Vec3::new(0.0, 0.0, 1.0),
            pulled: 0.0,
            fov: 0.0,
        }
    }

    fn rig(mode: u32) -> Rig {
        Rig {
            mode,
            swing_amount: 0.5,
            max_angle: 90f32.to_radians(),
            feel: 4.5,
            swing_speed: 180f32.to_radians(),
            distance: 6.2,
            height: 1.9,
            ahead: 2.5,
            look_height: 0.8,
            min_speed: 3.0,
            level_follow: 2.5,
            pull_back: 0.06,
            max_pull_back: 5.0,
            pull_out: 3.0,
            push_in: 1.2,
            on_gas: false,
            fov: 0.0,
            fov_follow: 3.0,
        }
    }

    /// A flat car's axes with its nose at `heading` (radians, counter-clockwise from north).
    fn axes(heading: f32) -> [Vec3; 3] {
        let (s, c) = (libm::sinf(heading), libm::cosf(heading));
        [Vec3::new(c, s, 0.0), Vec3::new(-s, c, 0.0), Vec3::new(0.0, 0.0, 1.0)]
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    #[test]
    fn straight_driving_rides_straight_behind() {
        for mode in [0, 1, 2] {
            let mut st = state();
            let p = rig(mode);
            let mut out = None;
            for frame in 0..100u64 {
                let pos = Vec3::new(0.0, 20.0 * frame as f32 / 50.0, 0.0);
                out = rig_step(&mut st, &p, axes(0.0), pos, 1_000 + frame * 20_000, frame == 0, (0.0, 20.0)).or(out);
            }
            let (attach, look, slide, _) = out.unwrap();
            assert!(close(attach, Vec3::new(0.0, -6.2, 1.9)), "mode {mode}: {attach:?}");
            assert!(close(look, Vec3::new(0.0, 2.5, 0.8)), "mode {mode}: {look:?}");
            assert!(slide.abs() < 1e-3);
        }
    }

    #[test]
    fn a_paused_car_leaves_the_camera_alone() {
        let mut st = state();
        let p = rig(0);
        let pos = Vec3::new(5.0, 5.0, 0.0);
        assert!(rig_step(&mut st, &p, axes(0.3), pos, 1_000, true, (3.0, 10.0)).is_some());
        let swing = st.swing;
        for frame in 1..200u64 {
            assert!(rig_step(&mut st, &p, axes(0.3), pos, 1_000 + frame * 20_000, false, (0.0, 0.0)).is_none());
        }
        assert_eq!(st.swing, swing);
    }

    #[test]
    fn a_fresh_start_swings_straight_to_the_slide() {
        let mut st = state();
        let p = rig(0);
        // Nose north, moving north-west at 45 degrees: a 45-degree slide, half of it swung.
        let (_, _, slide, _) = rig_step(&mut st, &p, axes(0.0), Vec3::new(0.0, 0.0, 0.0), 1_000, true, (-10.0, 10.0)).unwrap();
        assert!((slide - 45f32.to_radians()).abs() < 1e-3);
        assert!((st.swing - 22.5f32.to_radians()).abs() < 1e-3);
    }

    /// A drift: the car yaws back and forth while it runs round a long bend, at uneven frame
    /// times. The camera's heading must change smoothly from frame to frame: no frame where it
    /// stops and then jumps (what easing between a mod's updates did).
    #[test]
    fn a_drift_turns_the_camera_smoothly_every_frame() {
        for mode in [0, 2] {
            let mut st = state();
            let p = rig(mode);
            let mut t = 0.0f32;
            let mut now = 1_000u64;
            let mut pos = Vec3::new(0.0, 0.0, 0.0);
            let mut headings: alloc::vec::Vec<f32> = alloc::vec::Vec::new();
            let mut times: alloc::vec::Vec<f32> = alloc::vec::Vec::new();
            for frame in 0..400u32 {
                // 17 to 23 ms frames.
                let dt = 0.017 + 0.006 * (((frame * 7919) % 13) as f32 / 12.0);
                t += dt;
                now += (dt * 1_000_000.0) as u64;
                let path = 0.3 * t; // the bend: the path turns 0.3 rad/s
                let yaw = path + 0.6 * libm::sinf(1.5 * t); // the slide swings +-0.6 rad
                pos = pos + Vec3::new(-libm::sinf(path), libm::cosf(path), 0.0) * (15.0 * dt);
                let basis = axes(yaw);
                let fresh = frame == 0;
                let (attach, _, _, _) = rig_step(&mut st, &p, basis, pos, now, fresh, (-15.0 * libm::sinf(0.0), 15.0)).unwrap();
                // The camera's offset in world axes (modes 0 and 1 ride in the body's axes).
                let world = if mode == 2 {
                    attach
                } else {
                    basis[0] * attach.x + basis[1] * attach.y + basis[2] * attach.z
                };
                headings.push(libm::atan2f(-world.x, -world.y));
                times.push(dt);
            }
            // How fast it turns on each frame (rad/s), after the first second: it must change
            // smoothly, never stopping for a frame and then jumping.
            let rates: alloc::vec::Vec<f32> = (51..headings.len()).map(|i| {
                let mut d = headings[i] - headings[i - 1];
                while d > core::f32::consts::PI { d -= 2.0 * core::f32::consts::PI; }
                while d < -core::f32::consts::PI { d += 2.0 * core::f32::consts::PI; }
                d / times[i]
            }).collect();
            let worst_change = rates.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
            let typical = rates.iter().map(|s| s.abs()).sum::<f32>() / rates.len() as f32;
            assert!(worst_change < 0.15 * typical.max(0.05), "mode {mode}: turn rate changes by {worst_change} rad/s in a frame, against a typical {typical} rad/s");
        }
    }
}

