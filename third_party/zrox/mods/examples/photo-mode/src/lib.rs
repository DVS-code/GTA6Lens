//! Photo mode: an example Z-ROX mod for script cameras and control actions. A free camera starts
//! where the gameplay camera is, and the game draws the scene from it.
//!
//! | Action        | Default           | What it does                                           |
//! |---------------|-------------------|--------------------------------------------------------|
//! | `photo_mode`  | F8                | Camera on (from the gameplay view) / off (back to play) |
//! | `forward`     | Numpad8           | Glide 2 m the way the camera looks                     |
//! | `back`        | Numpad2           | Glide 2 m back                                         |
//! | `left`/`right`| Numpad4 / Numpad6 | Turn 15°                                               |
//! | `up`/`down`   | Numpad9 / Numpad3 | Rise / sink 1 m                                        |
//! | `tilt_up`/`tilt_down` | Numpad7 / Numpad1 | Tilt 10°                                       |
//! | `zoom_in`/`zoom_out` | NumpadAdd / NumpadSubtract | Field of view -5° / +5°                |
//! | `top_down`    | Numpad5           | Look straight down at the player from 30 m             |
//!
//! With a controller, while photo mode is on: the camera stick turns the camera and the movement
//! stick flies it, read as the game's control actions (whatever the bindings). The player's ped
//! is held in place meanwhile.
//!
//! It shows:
//! * [`Game::create_camera`], [`Game::render_cameras`] and [`Game::stop_rendering_cameras`];
//! * [`Game::move_camera`] for eased glides, [`Camera::set_view`] for direct moves;
//! * [`Game::gameplay_camera`] to start from what the player sees;
//! * [`zrox::controls`] read from a repeating timer;
//! * [`Game::set_streaming_focus`] so the world loads around the camera when it flies far.

#![no_std]

extern crate alloc;

use alloc::rc::Rc;
use core::cell::RefCell;

use zrox::controls;
use zrox::{Camera, CameraView, Ease, Error, Flow, Game, Key, Mod, Result, Rotation, TaskId, Vec3};

/// How long each key glide takes.
const STEP_MS: u32 = 250;
/// How often the sticks are read.
const TICK_MS: u64 = 50;
/// Stick speeds: metres and radians per second at full deflection.
const FLY_SPEED: f32 = 8.0;
const TURN_SPEED: f32 = 1.6;
/// Sticks read below this are at rest.
const DEAD_ZONE: f32 = 0.15;

zrox::register!(register);

/// The free camera and where it is heading (so quick presses add up).
#[derive(Default)]
struct Photo {
    cam: Option<Camera>,
    view: Option<CameraView>,
    sticks: Option<TaskId>,
}

type Shared = Rc<RefCell<Photo>>;

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("A free camera for screenshots");
    let photo: Shared = Rc::new(RefCell::new(Photo::default()));

    let p = photo.clone();
    m.action("photo_mode", Key::F8, move |g| toggle(g, &p));

    // Each step: a change to the target view, glided to.
    let step = |photo: &Shared, f: fn(&mut CameraView)| {
        let photo = photo.clone();
        move |g: &Game<'_>| -> Result<()> {
            let mut ph = photo.borrow_mut();
            let (Some(cam), Some(view)) = (ph.cam, ph.view.as_mut()) else {
                return g.notify("Photo mode is off (F8)");
            };
            f(view);
            g.move_camera(&cam, *view, STEP_MS, Ease::Out)
        }
    };
    m.action("forward", Key::Numpad8, step(&photo, |v| v.position = v.position + ahead(&v.rotation) * 2.0));
    m.action("back", Key::Numpad2, step(&photo, |v| v.position = v.position - ahead(&v.rotation) * 2.0));
    m.action("left", Key::Numpad4, step(&photo, |v| v.rotation.yaw += 15f32.to_radians()));
    m.action("right", Key::Numpad6, step(&photo, |v| v.rotation.yaw -= 15f32.to_radians()));
    m.action("up", Key::Numpad9, step(&photo, |v| v.position.z += 1.0));
    m.action("down", Key::Numpad3, step(&photo, |v| v.position.z -= 1.0));
    m.action("tilt_up", Key::Numpad7, step(&photo, |v| v.rotation.pitch = (v.rotation.pitch + 10f32.to_radians()).min(1.5)));
    m.action("tilt_down", Key::Numpad1, step(&photo, |v| v.rotation.pitch = (v.rotation.pitch - 10f32.to_radians()).max(-1.5)));
    m.action("zoom_in", Key::NumpadAdd, step(&photo, |v| v.fov = (v.fov - 5.0).max(5.0)));
    m.action("zoom_out", Key::NumpadSubtract, step(&photo, |v| v.fov = (v.fov + 5.0).min(110.0)));

    let p = photo.clone();
    m.action("top_down", Key::Numpad5, move |g| {
        let mut ph = p.borrow_mut();
        let (Some(cam), Some(view)) = (ph.cam, ph.view.as_mut()) else {
            return g.notify("Photo mode is off (F8)");
        };
        let me = g.player()?.position()?;
        view.position = me + Vec3::new(0.0, 0.0, 30.0);
        view.rotation = Rotation { pitch: -1.5, roll: 0.0, yaw: view.rotation.yaw };
        g.move_camera(&cam, *view, 1500, Ease::InOut)
    });
}

/// The way a rotation looks.
fn ahead(r: &Rotation) -> Vec3 {
    zrox::camera::direction(*r)
}

/// A stick axis with its dead zone removed.
fn axis(g: &Game<'_>, c: controls::Control) -> f32 {
    let v = controls::value(g, c);
    if v.abs() < DEAD_ZONE {
        0.0
    } else {
        v
    }
}

/// Reads the sticks and moves the camera directly (no glide) every [`TICK_MS`].
fn fly(g: &Game<'_>, photo: &Shared) -> Result<Flow> {
    let mut ph = photo.borrow_mut();
    let (Some(cam), Some(view)) = (ph.cam, ph.view.as_mut()) else {
        return Ok(Flow::Stop);
    };
    let (turn, tilt) = (axis(g, controls::LOOK_LR), axis(g, controls::LOOK_UD));
    let (side, fwd) = (axis(g, controls::MOVE_LR), -axis(g, controls::MOVE_UD));
    if turn == 0.0 && tilt == 0.0 && side == 0.0 && fwd == 0.0 {
        return Ok(Flow::Continue);
    }
    let dt = TICK_MS as f32 / 1000.0;
    view.rotation.yaw -= turn * TURN_SPEED * dt;
    view.rotation.pitch = (view.rotation.pitch - tilt * TURN_SPEED * dt).clamp(-1.5, 1.5);
    let look = ahead(&view.rotation);
    let right = Vec3::new(look.y, -look.x, 0.0);
    view.position = view.position + look * (fwd * FLY_SPEED * dt) + right * (side * FLY_SPEED * dt);
    cam.set_view(*view)?;
    // Keep the world loaded around the camera, wherever it flies.
    g.set_streaming_focus(Some(view.position), 2_000)?;
    Ok(Flow::Continue)
}

fn toggle(g: &Game<'_>, photo: &Shared) -> Result<()> {
    let mut ph = photo.borrow_mut();
    if let Some(cam) = ph.cam.take() {
        ph.view = None;
        if let Some(t) = ph.sticks.take() {
            g.cancel(t);
        }
        g.stop_rendering_cameras(500)?;
        g.set_streaming_focus(None, 0)?;
        // Let the blend back finish before the camera goes.
        g.after(600, move |_| {
            cam.destroy();
            Ok(())
        });
        return g.notify("Photo mode off");
    }
    if g.cameras_rendering() {
        return Err(Error::Refused("another mod's camera is on screen"));
    }
    let view = g.gameplay_camera();
    let cam = g.create_camera(view.position, view.rotation, view.fov)?;
    g.render_cameras(&cam, 300)?;
    ph.cam = Some(cam);
    ph.view = Some(view);
    let p = photo.clone();
    ph.sticks = Some(g.every(TICK_MS, move |g| fly(g, &p)));
    g.notify("Photo mode: sticks or Numpad 8/2 move, 4/6 turn, 9/3 up/down, 7/1 tilt, +/- zoom, 5 top-down")
}
