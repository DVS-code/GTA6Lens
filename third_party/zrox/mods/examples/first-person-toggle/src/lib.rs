//! First Person Toggle: seamless third-person / first-person camera toggle for GTA VI,
//! both on foot and inside vehicles.
//!
//! | Action   | Default  | What it does                                                |
//! |----------|----------|-------------------------------------------------------------|
//! | `toggle` | F9       | Toggle first-person view on/off (on foot and in vehicles)   |
//! | `menu`   | Shift+F9 | Open the in-game First Person config menu (FOV & offsets)   |
//!
//! All hotkeys are rebindable under `[keys]` and parameters under `[mod]` in
//! `mods/zrox_first_person_toggle.toml` (or via the Z-ROX Launcher config UI).
//!
//! Starts safely in standard third-person until toggled. Automatically yields to cutscenes
//! (and resumes when the cutscene ends) and cleanly restores the gameplay camera on death.

#![cfg_attr(not(test), no_std)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use zrox::events::GameEvent;
use zrox::menu::{Event as MenuEvent, Menu, MenuHandler, Page, Row};
use zrox::{Camera, Chord, Error, Flow, Game, Key, Mod, Result, Rotation, TaskId, Vec3};

#[cfg(not(test))]
zrox::register!(register);

// --- Defaults & limits -----------------------------------------------------------------------------

const TICK_MS: u64 = 16;

const DEFAULT_FOV: f32 = 80.0;
const MIN_FOV: f32 = 65.0;
const MAX_FOV: f32 = 105.0;

const DEFAULT_FOOT_HEIGHT: f32 = 0.66;
const DEFAULT_FOOT_FORWARD: f32 = 0.18;
const MIN_FOOT_HEIGHT: f32 = 0.30;
const MAX_FOOT_HEIGHT: f32 = 0.95;
const MIN_FOOT_FORWARD: f32 = 0.00;
const MAX_FOOT_FORWARD: f32 = 0.45;

const DEFAULT_VEH_HEIGHT: f32 = 0.58;
const DEFAULT_VEH_FORWARD: f32 = 0.22;
const MIN_VEH_HEIGHT: f32 = 0.25;
const MAX_VEH_HEIGHT: f32 = 0.95;
const MIN_VEH_FORWARD: f32 = 0.00;
const MAX_VEH_FORWARD: f32 = 0.50;

const DEFAULT_NEAR_CLIP: f32 = 0.28;
const MIN_NEAR_CLIP: f32 = 0.05;
const MAX_NEAR_CLIP: f32 = 0.60;
const MIN_FAR_CLIP: f32 = 1000.0;

const DEFAULT_BLEND_MS: u32 = 180;
const MAX_BLEND_MS: u32 = 500;
const BLEND_PRESETS: &[u32] = &[0, 120, 180, 300, 450];

const MAX_PITCH_RAD: f32 = 1.48; // ~85 degrees up/down

const FOV_PRESETS: &[f32] = &[65.0, 70.0, 75.0, 80.0, 85.0, 90.0, 95.0, 100.0, 105.0];
const NEAR_CLIP_PRESETS: &[(&str, f32)] = &[
    ("Close (0.12 m)", 0.12),
    ("Tight (0.20 m)", 0.20),
    ("Balanced (0.28 m)", 0.28),
    ("Wide (0.38 m)", 0.38),
];

// Menu page IDs
const PAGE_MAIN: u32 = 1;
const PAGE_FOV: u32 = 2;
const PAGE_FOOT: u32 = 3;
const PAGE_VEH: u32 = 4;
const PAGE_CLIP: u32 = 5;

// --- Configuration ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Config {
    fov: f32,
    foot_height: f32,
    foot_forward: f32,
    veh_height: f32,
    veh_forward: f32,
    near_clip: f32,
    blend_ms: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            fov: DEFAULT_FOV,
            foot_height: DEFAULT_FOOT_HEIGHT,
            foot_forward: DEFAULT_FOOT_FORWARD,
            veh_height: DEFAULT_VEH_HEIGHT,
            veh_forward: DEFAULT_VEH_FORWARD,
            near_clip: DEFAULT_NEAR_CLIP,
            blend_ms: DEFAULT_BLEND_MS,
        }
    }
}

impl Config {
    fn from_mod(m: &Mod) -> Self {
        let mut cfg = Self::default();
        if let Some(v) = parse_f32_setting(m.setting("fov")) {
            cfg.fov = v;
        }
        if let Some(v) = parse_f32_setting(m.setting("foot_height")) {
            cfg.foot_height = v;
        }
        if let Some(v) = parse_f32_setting(m.setting("foot_forward")) {
            cfg.foot_forward = v;
        }
        if let Some(v) = parse_f32_setting(m.setting("veh_height")) {
            cfg.veh_height = v;
        }
        if let Some(v) = parse_f32_setting(m.setting("veh_forward")) {
            cfg.veh_forward = v;
        }
        if let Some(v) = parse_f32_setting(m.setting("near_clip")) {
            cfg.near_clip = v;
        }
        if let Some(v) = parse_u32_setting(m.setting("blend_ms")) {
            cfg.blend_ms = v;
        }
        cfg.clamped()
    }

    fn clamped(mut self) -> Self {
        self.fov = clamp_finite(self.fov, MIN_FOV, MAX_FOV, DEFAULT_FOV);
        self.foot_height = clamp_finite(self.foot_height, MIN_FOOT_HEIGHT, MAX_FOOT_HEIGHT, DEFAULT_FOOT_HEIGHT);
        self.foot_forward = clamp_finite(self.foot_forward, MIN_FOOT_FORWARD, MAX_FOOT_FORWARD, DEFAULT_FOOT_FORWARD);
        self.veh_height = clamp_finite(self.veh_height, MIN_VEH_HEIGHT, MAX_VEH_HEIGHT, DEFAULT_VEH_HEIGHT);
        self.veh_forward = clamp_finite(self.veh_forward, MIN_VEH_FORWARD, MAX_VEH_FORWARD, DEFAULT_VEH_FORWARD);
        self.near_clip = clamp_finite(self.near_clip, MIN_NEAR_CLIP, MAX_NEAR_CLIP, DEFAULT_NEAR_CLIP);
        self.blend_ms = self.blend_ms.min(MAX_BLEND_MS);
        self
    }

    fn offset_for(&self, in_vehicle: bool) -> Vec3 {
        if in_vehicle {
            Vec3::new(0.0, self.veh_forward, self.veh_height)
        } else {
            Vec3::new(0.0, self.foot_forward, self.foot_height)
        }
    }

    fn next_blend_ms(&self) -> u32 {
        for &preset in BLEND_PRESETS {
            if preset > self.blend_ms {
                return preset;
            }
        }
        BLEND_PRESETS[0]
    }
}

fn parse_f32_setting(raw: Option<&str>) -> Option<f32> {
    raw?.trim().parse::<f32>().ok().filter(|v| v.is_finite())
}

fn parse_u32_setting(raw: Option<&str>) -> Option<u32> {
    raw?.trim().parse::<u32>().ok()
}

fn clamp_finite(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        fallback
    }
}

fn sanitize_rotation(rot: Rotation) -> Rotation {
    let pitch = if rot.pitch.is_finite() {
        rot.pitch.clamp(-MAX_PITCH_RAD, MAX_PITCH_RAD)
    } else {
        0.0
    };
    let yaw = if rot.yaw.is_finite() { rot.yaw } else { 0.0 };
    Rotation { pitch, roll: 0.0, yaw }
}

fn approx_eq(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn vec3_approx_eq(a: Vec3, b: Vec3) -> bool {
    approx_eq(a.x, b.x) && approx_eq(a.y, b.y) && approx_eq(a.z, b.z)
}

// --- Runtime state ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Attachment {
    ped_addr: usize,
    ped_slot: u32,
    in_vehicle: bool,
    offset: Vec3,
}

#[derive(Default)]
struct State {
    config: Config,
    /// User wants first-person mode enabled.
    enabled: bool,
    /// Temporarily yielded to an active cutscene; resumes once the cutscene finishes.
    paused_for_cutscene: bool,
    cam: Option<Camera>,
    tick: Option<TaskId>,
    attachment: Option<Attachment>,
    applied_fov: f32,
    applied_near_clip: f32,
    far_clip: f32,
}

type Shared = Rc<RefCell<State>>;

// --- Registration ----------------------------------------------------------------------------------

#[cfg_attr(test, allow(dead_code))]
fn register(m: &mut Mod) {
    m.author("Z-ROX")
        .description("Toggle first-person camera on foot and in vehicles (F9 toggle, Shift+F9 menu)");

    let config = Config::from_mod(m);
    let shared: Shared = Rc::new(RefCell::new(State {
        config,
        ..State::default()
    }));

    // Toggle hotkey: F9 by default (avoids K&M melee V).
    let s = shared.clone();
    m.action("toggle", Key::F9, move |g| toggle_first_person(g, &s));

    // In-game config menu: Shift+F9 by default.
    m.menu(Chord::new(Key::F9).shift(), ConfigMenu { shared: shared.clone() });

    // Cleanly restore gameplay camera on player death and immediately re-attach on vehicle transitions.
    let s = shared.clone();
    m.on_game_event(move |g, ev| match ev {
        GameEvent::PlayerDied => {
            let was_enabled = s.borrow().enabled;
            if was_enabled {
                deactivate(g, &s, 0, false);
                zrox::log!("first-person: player died, restored gameplay camera");
            }
            Ok(())
        }
        GameEvent::EnteredVehicle { .. } | GameEvent::LeftVehicle { .. } => {
            if s.borrow().enabled && !s.borrow().paused_for_cutscene {
                let _ = sync_camera(g, &s);
            }
            Ok(())
        }
        _ => Ok(()),
    });
}

// --- Camera lifecycle ------------------------------------------------------------------------------

fn toggle_first_person(g: &Game<'_>, shared: &Shared) -> Result<()> {
    let currently_enabled = shared.borrow().enabled;
    if currently_enabled {
        let blend = shared.borrow().config.blend_ms;
        deactivate(g, shared, blend, true);
        g.notify("First-person OFF")
    } else {
        match activate(g, shared) {
            Ok(()) => g.notify("First-person ON (Shift+F9 for settings)"),
            Err(Error::Refused(reason)) => {
                let _ = g.notify(&format!("First-person unavailable: {reason}"));
                Err(Error::Refused(reason))
            }
            Err(e) => Err(e),
        }
    }
}

fn activate(g: &Game<'_>, shared: &Shared) -> Result<()> {
    if g.cutscene_active() {
        return Err(Error::Refused("cannot enable first-person during a cutscene"));
    }
    let me = g.player()?;
    if me.death_state()?.is_dead() {
        return Err(Error::Refused("cannot enable first-person while dead"));
    }
    if g.cameras_rendering() {
        return Err(Error::Refused("another script camera is currently active"));
    }

    let cfg = shared.borrow().config;
    let cam = create_and_attach_camera(g, &me, cfg)?;
    g.render_cameras(&cam, cfg.blend_ms)?;

    let in_vehicle = me.vehicle()?.is_some();
    let offset = cfg.offset_for(in_vehicle);
    let far_clip = g.rendered_clip().1.max(MIN_FAR_CLIP);

    {
        let mut st = shared.borrow_mut();
        if let Some(old_tick) = st.tick.take() {
            g.cancel(old_tick);
        }
        st.enabled = true;
        st.paused_for_cutscene = false;
        st.cam = Some(cam);
        st.attachment = Some(Attachment {
            ped_addr: me.entity().address(),
            ped_slot: me.entity().slot(),
            in_vehicle,
            offset,
        });
        st.applied_fov = cfg.fov;
        st.applied_near_clip = cfg.near_clip;
        st.far_clip = far_clip;
    }

    let s = shared.clone();
    let task = g.every(TICK_MS, move |g| tick_camera(g, &s));
    shared.borrow_mut().tick = Some(task);

    zrox::log!(
        "first-person: enabled (fov={:.0}, near={:.2}, in_vehicle={})",
        cfg.fov,
        cfg.near_clip,
        in_vehicle
    );
    Ok(())
}

fn create_and_attach_camera(g: &Game<'_>, me: &zrox::Player<'_>, cfg: Config) -> Result<Camera> {
    let in_vehicle = me.vehicle()?.is_some();
    let offset = cfg.offset_for(in_vehicle);
    let gp = g.gameplay_camera();
    let rot = sanitize_rotation(gp.rotation);
    let start_pos = me.position()? + Vec3::new(0.0, 0.0, offset.z);

    let cam = g.create_camera(start_pos, rot, cfg.fov)?;
    let far_clip = g.rendered_clip().1.max(MIN_FAR_CLIP);
    let _ = cam.set_clip(cfg.near_clip, far_clip);
    if let Err(e) = cam.attach_to(&me.entity(), offset) {
        cam.destroy();
        return Err(e);
    }
    Ok(cam)
}

fn release_camera(g: &Game<'_>, cam: Camera, blend_ms: u32) {
    let _ = g.stop_rendering_cameras(blend_ms);
    if blend_ms == 0 {
        cam.destroy();
    } else {
        g.after(u64::from(blend_ms) + 120, move |_| {
            cam.destroy();
            Ok(())
        });
    }
}

fn deactivate(g: &Game<'_>, shared: &Shared, blend_ms: u32, log_off: bool) {
    let (cam, tick) = {
        let mut st = shared.borrow_mut();
        st.enabled = false;
        st.paused_for_cutscene = false;
        st.attachment = None;
        (st.cam.take(), st.tick.take())
    };
    if let Some(t) = tick {
        g.cancel(t);
    }
    if let Some(cam) = cam {
        release_camera(g, cam, blend_ms);
    }
    if log_off {
        zrox::log!("first-person: disabled");
    }
}

fn tick_camera(g: &Game<'_>, shared: &Shared) -> Result<Flow> {
    if !shared.borrow().enabled {
        return Ok(Flow::Stop);
    }

    // Yield cleanly to cutscenes, then resume automatically when the cutscene ends.
    if g.cutscene_active() {
        let cam_to_release = {
            let mut st = shared.borrow_mut();
            if !st.paused_for_cutscene {
                st.paused_for_cutscene = true;
                st.attachment = None;
                st.cam.take()
            } else {
                None
            }
        };
        if let Some(cam) = cam_to_release {
            release_camera(g, cam, 0);
            zrox::log!("first-person: paused for cutscene");
        }
        return Ok(Flow::Continue);
    }

    // Check player liveness / death state.
    let Ok(me) = g.player() else {
        return Ok(Flow::Continue);
    };
    if me.death_state().is_ok_and(|d| d.is_dead()) {
        deactivate(g, shared, 0, false);
        zrox::log!("first-person: player died, restored gameplay camera");
        return Ok(Flow::Stop);
    }

    // Resume after a cutscene finished.
    let was_paused = shared.borrow().paused_for_cutscene;
    if was_paused {
        if g.cameras_rendering() {
            return Ok(Flow::Continue);
        }
        let cfg = shared.borrow().config;
        if let Ok(cam) = create_and_attach_camera(g, &me, cfg) {
            if g.render_cameras(&cam, cfg.blend_ms).is_ok() {
                let in_vehicle = me.vehicle().ok().flatten().is_some();
                let mut st = shared.borrow_mut();
                st.paused_for_cutscene = false;
                st.cam = Some(cam);
                st.attachment = Some(Attachment {
                    ped_addr: me.entity().address(),
                    ped_slot: me.entity().slot(),
                    in_vehicle,
                    offset: cfg.offset_for(in_vehicle),
                });
                st.applied_fov = cfg.fov;
                st.applied_near_clip = cfg.near_clip;
                zrox::log!("first-person: resumed after cutscene");
            } else {
                cam.destroy();
            }
        }
        return Ok(Flow::Continue);
    }

    let _ = sync_camera(g, shared);
    Ok(Flow::Continue)
}

fn sync_camera(g: &Game<'_>, shared: &Shared) -> Result<()> {
    let me = g.player()?;
    let in_vehicle = me.vehicle()?.is_some();
    let cfg = shared.borrow().config;
    let desired_offset = cfg.offset_for(in_vehicle);
    let ped_addr = me.entity().address();
    let ped_slot = me.entity().slot();

    let cam = {
        let existing = shared.borrow().cam;
        match existing {
            Some(c) if c.exists() => c,
            _ => {
                // Camera was destroyed externally (e.g. mission cleanup): recreate seamlessly.
                if g.cameras_rendering() {
                    return Ok(());
                }
                let new_cam = create_and_attach_camera(g, &me, cfg)?;
                g.render_cameras(&new_cam, 0)?;
                let mut st = shared.borrow_mut();
                st.cam = Some(new_cam);
                st.attachment = Some(Attachment {
                    ped_addr,
                    ped_slot,
                    in_vehicle,
                    offset: desired_offset,
                });
                st.applied_fov = cfg.fov;
                st.applied_near_clip = cfg.near_clip;
                return Ok(());
            }
        }
    };

    // Re-attach if player ped changed, entered/exited a vehicle, or offsets changed in menu.
    let needs_attach = {
        let st = shared.borrow();
        match st.attachment {
            Some(att) => {
                att.ped_addr != ped_addr
                    || att.ped_slot != ped_slot
                    || att.in_vehicle != in_vehicle
                    || !vec3_approx_eq(att.offset, desired_offset)
            }
            None => true,
        }
    };
    if needs_attach {
        cam.attach_to(&me.entity(), desired_offset)?;
        shared.borrow_mut().attachment = Some(Attachment {
            ped_addr,
            ped_slot,
            in_vehicle,
            offset: desired_offset,
        });
    }

    // Apply live FOV or near-clip changes.
    let (fov_changed, clip_changed, far_clip) = {
        let st = shared.borrow();
        (
            !approx_eq(st.applied_fov, cfg.fov),
            !approx_eq(st.applied_near_clip, cfg.near_clip),
            st.far_clip.max(MIN_FAR_CLIP),
        )
    };
    if fov_changed {
        cam.set_fov(cfg.fov)?;
        shared.borrow_mut().applied_fov = cfg.fov;
    }
    if clip_changed {
        cam.set_clip(cfg.near_clip, far_clip)?;
        shared.borrow_mut().applied_near_clip = cfg.near_clip;
    }

    // Match the gameplay camera's look pitch & yaw every tick.
    let rot = sanitize_rotation(g.gameplay_camera().rotation);
    cam.set_rotation(rot)?;
    Ok(())
}

// --- Settings persistence --------------------------------------------------------------------------

fn save_settings(g: &Game<'_>, cfg: Config) -> Result<()> {
    let settings = g.settings();
    settings.set("fov", format!("{:.0}", cfg.fov))?;
    settings.set("foot_height", format!("{:.2}", cfg.foot_height))?;
    settings.set("foot_forward", format!("{:.2}", cfg.foot_forward))?;
    settings.set("veh_height", format!("{:.2}", cfg.veh_height))?;
    settings.set("veh_forward", format!("{:.2}", cfg.veh_forward))?;
    settings.set("near_clip", format!("{:.2}", cfg.near_clip))?;
    settings.set("blend_ms", cfg.blend_ms)?;
    settings.save()
}

// --- In-game Menu (Shift+F9) -----------------------------------------------------------------------

struct ConfigMenu {
    shared: Shared,
}

impl ConfigMenu {
    fn main_page(&self) -> Page {
        let st = self.shared.borrow();
        let cfg = st.config;
        let rows = vec![
            Row::toggle("First-Person View", st.enabled)
                .description("Toggle first-person camera on foot and in vehicles (hotkey: F9)."),
            Row::submenu("Field of View")
                .detail(format!("{:.0}°", cfg.fov))
                .description("Adjust vertical FOV between 65° and 105°."),
            Row::submenu("On-Foot Eye Offsets")
                .detail(format!("H {:.2}m  F {:.2}m", cfg.foot_height, cfg.foot_forward))
                .description("Fine-tune on-foot eye height and forward position."),
            Row::submenu("Vehicle Eye Offsets")
                .detail(format!("H {:.2}m  F {:.2}m", cfg.veh_height, cfg.veh_forward))
                .description("Fine-tune driver/passenger eye height and forward position."),
            Row::submenu("Near Clip Plane")
                .detail(format!("{:.2} m", cfg.near_clip))
                .description("Raise if player head clips into view; lower if dashboards clip."),
            Row::action("Transition Blend")
                .detail(format!("{} ms", cfg.blend_ms))
                .description("Cycle smooth camera transition duration (0–450 ms)."),
            Row::action("Save Settings")
                .description("Persist current FOV, offsets, and near clip to settings.toml."),
            Row::action("Reset Defaults")
                .description("Restore default FOV, eye offsets, near clip, and blend."),
        ];
        Page::new(PAGE_MAIN, "First Person", rows)
    }

    fn fov_page(&self) -> Page {
        let fov = self.shared.borrow().config.fov;
        let mut rows = Vec::with_capacity(FOV_PRESETS.len() + 2);
        rows.push(
            Row::action("Increase FOV (+1°)")
                .detail(format!("{:.0}°", fov))
                .description("Widen vertical field of view by 1 degree."),
        );
        rows.push(
            Row::action("Decrease FOV (-1°)")
                .detail(format!("{:.0}°", fov))
                .description("Narrow vertical field of view by 1 degree."),
        );
        for &preset in FOV_PRESETS {
            let mark = if (fov - preset).abs() < 0.5 { "Active" } else { "" };
            rows.push(
                Row::action(format!("Set {:.0}°", preset))
                    .detail(mark)
                    .description("Apply this FOV preset immediately."),
            );
        }
        Page::new(PAGE_FOV, "Field of View", rows)
    }

    fn foot_page(&self) -> Page {
        let cfg = self.shared.borrow().config;
        let rows = vec![
            Row::action("Eye Height +0.02 m")
                .detail(format!("{:.2} m", cfg.foot_height))
                .description("Raise on-foot camera height (0.30–0.95 m)."),
            Row::action("Eye Height -0.02 m")
                .detail(format!("{:.2} m", cfg.foot_height))
                .description("Lower on-foot camera height (0.30–0.95 m)."),
            Row::action("Forward Offset +0.02 m")
                .detail(format!("{:.2} m", cfg.foot_forward))
                .description("Push on-foot camera further ahead of face (0.00–0.45 m)."),
            Row::action("Forward Offset -0.02 m")
                .detail(format!("{:.2} m", cfg.foot_forward))
                .description("Pull on-foot camera closer to head center (0.00–0.45 m)."),
            Row::action("Reset On-Foot Offsets")
                .detail(format!("H {:.2}  F {:.2}", DEFAULT_FOOT_HEIGHT, DEFAULT_FOOT_FORWARD))
                .description("Restore default on-foot eye offsets."),
        ];
        Page::new(PAGE_FOOT, "On-Foot Offsets", rows)
    }

    fn vehicle_page(&self) -> Page {
        let cfg = self.shared.borrow().config;
        let rows = vec![
            Row::action("Eye Height +0.02 m")
                .detail(format!("{:.2} m", cfg.veh_height))
                .description("Raise seated vehicle camera height (0.25–0.95 m)."),
            Row::action("Eye Height -0.02 m")
                .detail(format!("{:.2} m", cfg.veh_height))
                .description("Lower seated vehicle camera height (0.25–0.95 m)."),
            Row::action("Forward Offset +0.02 m")
                .detail(format!("{:.2} m", cfg.veh_forward))
                .description("Push vehicle camera closer to windshield (0.00–0.50 m)."),
            Row::action("Forward Offset -0.02 m")
                .detail(format!("{:.2} m", cfg.veh_forward))
                .description("Pull vehicle camera back toward headrest (0.00–0.50 m)."),
            Row::action("Reset Vehicle Offsets")
                .detail(format!("H {:.2}  F {:.2}", DEFAULT_VEH_HEIGHT, DEFAULT_VEH_FORWARD))
                .description("Restore default vehicle eye offsets."),
        ];
        Page::new(PAGE_VEH, "Vehicle Offsets", rows)
    }

    fn clip_page(&self) -> Page {
        let clip = self.shared.borrow().config.near_clip;
        let mut rows = vec![
            Row::action("Near Clip +0.02 m")
                .detail(format!("{:.2} m", clip))
                .description("Clip further out to hide head/collar geometry."),
            Row::action("Near Clip -0.02 m")
                .detail(format!("{:.2} m", clip))
                .description("Clip closer to keep dashboards/weapons visible."),
        ];
        for &(label, val) in NEAR_CLIP_PRESETS {
            let mark = if (clip - val).abs() < 0.015 { "Active" } else { "" };
            rows.push(
                Row::action(label)
                    .detail(mark)
                    .description("Apply this near-clip distance immediately."),
            );
        }
        Page::new(PAGE_CLIP, "Near Clip Plane", rows)
    }

    fn refresh_current_page(&self, menu: &mut Menu) {
        let Some(id) = menu.page().map(|p| p.id) else {
            return;
        };
        let fresh = match id {
            PAGE_MAIN => self.main_page(),
            PAGE_FOV => self.fov_page(),
            PAGE_FOOT => self.foot_page(),
            PAGE_VEH => self.vehicle_page(),
            PAGE_CLIP => self.clip_page(),
            _ => return,
        };
        if let Some(page) = menu.page_mut() {
            page.set_rows(fresh.rows);
        }
    }

    fn apply_config_change(&self, g: &Game<'_>, menu: &mut Menu, f: impl FnOnce(&mut Config)) {
        {
            let mut st = self.shared.borrow_mut();
            f(&mut st.config);
            st.config = st.config.clamped();
        }
        if self.shared.borrow().enabled && !self.shared.borrow().paused_for_cutscene {
            let _ = sync_camera(g, &self.shared);
        }
        self.refresh_current_page(menu);
    }
}

impl MenuHandler for ConfigMenu {
    fn open(&mut self, _g: &Game<'_>) -> Result<Page> {
        Ok(self.main_page())
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: MenuEvent) -> Result<()> {
        match event {
            MenuEvent::Toggled { page: PAGE_MAIN, row: 0, on } => {
                if on && !self.shared.borrow().enabled {
                    if let Err(e) = activate(g, &self.shared) {
                        self.refresh_current_page(menu);
                        return Err(e);
                    }
                    let _ = g.notify("First-person ON");
                } else if !on && self.shared.borrow().enabled {
                    let blend = self.shared.borrow().config.blend_ms;
                    deactivate(g, &self.shared, blend, true);
                    let _ = g.notify("First-person OFF");
                }
                self.refresh_current_page(menu);
            }
            MenuEvent::Selected { page: PAGE_MAIN, row } => match row {
                1 => menu.push(self.fov_page()),
                2 => menu.push(self.foot_page()),
                3 => menu.push(self.vehicle_page()),
                4 => menu.push(self.clip_page()),
                5 => self.apply_config_change(g, menu, |c| c.blend_ms = c.next_blend_ms()),
                6 => {
                    let cfg = self.shared.borrow().config;
                    save_settings(g, cfg)?;
                    g.notify("First-person settings saved")?;
                }
                7 => {
                    self.apply_config_change(g, menu, |c| *c = Config::default());
                    g.notify("First-person settings reset to defaults")?;
                }
                _ => {}
            },
            MenuEvent::Selected { page: PAGE_FOV, row } => match row {
                0 => self.apply_config_change(g, menu, |c| c.fov += 1.0),
                1 => self.apply_config_change(g, menu, |c| c.fov -= 1.0),
                idx => {
                    if let Some(&preset) = FOV_PRESETS.get(idx - 2) {
                        self.apply_config_change(g, menu, |c| c.fov = preset);
                    }
                }
            },
            MenuEvent::Selected { page: PAGE_FOOT, row } => match row {
                0 => self.apply_config_change(g, menu, |c| c.foot_height += 0.02),
                1 => self.apply_config_change(g, menu, |c| c.foot_height -= 0.02),
                2 => self.apply_config_change(g, menu, |c| c.foot_forward += 0.02),
                3 => self.apply_config_change(g, menu, |c| c.foot_forward -= 0.02),
                4 => self.apply_config_change(g, menu, |c| {
                    c.foot_height = DEFAULT_FOOT_HEIGHT;
                    c.foot_forward = DEFAULT_FOOT_FORWARD;
                }),
                _ => {}
            },
            MenuEvent::Selected { page: PAGE_VEH, row } => match row {
                0 => self.apply_config_change(g, menu, |c| c.veh_height += 0.02),
                1 => self.apply_config_change(g, menu, |c| c.veh_height -= 0.02),
                2 => self.apply_config_change(g, menu, |c| c.veh_forward += 0.02),
                3 => self.apply_config_change(g, menu, |c| c.veh_forward -= 0.02),
                4 => self.apply_config_change(g, menu, |c| {
                    c.veh_height = DEFAULT_VEH_HEIGHT;
                    c.veh_forward = DEFAULT_VEH_FORWARD;
                }),
                _ => {}
            },
            MenuEvent::Selected { page: PAGE_CLIP, row } => match row {
                0 => self.apply_config_change(g, menu, |c| c.near_clip += 0.02),
                1 => self.apply_config_change(g, menu, |c| c.near_clip -= 0.02),
                idx => {
                    if let Some(&(_, val)) = NEAR_CLIP_PRESETS.get(idx - 2) {
                        self.apply_config_change(g, menu, |c| c.near_clip = val);
                    }
                }
            },
            MenuEvent::Closed | MenuEvent::Search { .. } | MenuEvent::Toggled { .. } | MenuEvent::Selected { .. } => {}
        }
        Ok(())
    }
}

// --- Unit tests (host) -----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_within_bounds() {
        let cfg = Config::default();
        assert_eq!(cfg, cfg.clamped());
        assert!((MIN_FOV..=MAX_FOV).contains(&cfg.fov));
        assert!((MIN_FOOT_HEIGHT..=MAX_FOOT_HEIGHT).contains(&cfg.foot_height));
        assert!((MIN_FOOT_FORWARD..=MAX_FOOT_FORWARD).contains(&cfg.foot_forward));
        assert!((MIN_VEH_HEIGHT..=MAX_VEH_HEIGHT).contains(&cfg.veh_height));
        assert!((MIN_VEH_FORWARD..=MAX_VEH_FORWARD).contains(&cfg.veh_forward));
        assert!((MIN_NEAR_CLIP..=MAX_NEAR_CLIP).contains(&cfg.near_clip));
        assert!(cfg.blend_ms <= MAX_BLEND_MS);
    }

    #[test]
    fn config_clamps_out_of_range_and_non_finite_values() {
        let cfg = Config {
            fov: 200.0,
            foot_height: f32::NAN,
            foot_forward: -1.0,
            veh_height: f32::INFINITY,
            veh_forward: 9.0,
            near_clip: 0.001,
            blend_ms: 9999,
        }
        .clamped();

        assert_eq!(cfg.fov, MAX_FOV);
        assert_eq!(cfg.foot_height, DEFAULT_FOOT_HEIGHT);
        assert_eq!(cfg.foot_forward, MIN_FOOT_FORWARD);
        assert_eq!(cfg.veh_height, DEFAULT_VEH_HEIGHT);
        assert_eq!(cfg.veh_forward, MAX_VEH_FORWARD);
        assert_eq!(cfg.near_clip, MIN_NEAR_CLIP);
        assert_eq!(cfg.blend_ms, MAX_BLEND_MS);
    }

    #[test]
    fn offset_selects_foot_vs_vehicle() {
        let cfg = Config::default();
        assert_eq!(cfg.offset_for(false), Vec3::new(0.0, DEFAULT_FOOT_FORWARD, DEFAULT_FOOT_HEIGHT));
        assert_eq!(cfg.offset_for(true), Vec3::new(0.0, DEFAULT_VEH_FORWARD, DEFAULT_VEH_HEIGHT));
    }

    #[test]
    fn blend_cycles_through_presets_and_wraps() {
        let mut cfg = Config { blend_ms: 0, ..Config::default() };
        let mut seen = Vec::new();
        for _ in 0..BLEND_PRESETS.len() {
            cfg.blend_ms = cfg.next_blend_ms();
            seen.push(cfg.blend_ms);
        }
        assert_eq!(seen, vec![120, 180, 300, 450, 0]);
    }

    #[test]
    fn sanitize_rotation_clamps_pitch_and_zeros_roll() {
        let r = sanitize_rotation(Rotation { pitch: 3.0, roll: 0.75, yaw: 1.25 });
        assert_eq!(r.pitch, MAX_PITCH_RAD);
        assert_eq!(r.roll, 0.0);
        assert_eq!(r.yaw, 1.25);

        let r_neg = sanitize_rotation(Rotation { pitch: -3.0, roll: -0.5, yaw: -0.5 });
        assert_eq!(r_neg.pitch, -MAX_PITCH_RAD);
        assert_eq!(r_neg.roll, 0.0);
        assert_eq!(r_neg.yaw, -0.5);

        let r_nan = sanitize_rotation(Rotation { pitch: f32::NAN, roll: f32::INFINITY, yaw: f32::NEG_INFINITY });
        assert_eq!(r_nan, Rotation { pitch: 0.0, roll: 0.0, yaw: 0.0 });
    }

    #[test]
    fn parse_helpers_handle_valid_and_invalid_strings() {
        assert_eq!(parse_f32_setting(Some(" 85.5 ")), Some(85.5));
        assert_eq!(parse_f32_setting(Some("NaN")), None);
        assert_eq!(parse_f32_setting(Some("inf")), None);
        assert_eq!(parse_f32_setting(Some("abc")), None);
        assert_eq!(parse_f32_setting(None), None);

        assert_eq!(parse_u32_setting(Some(" 180 ")), Some(180));
        assert_eq!(parse_u32_setting(Some("-10")), None);
        assert_eq!(parse_u32_setting(None), None);
    }

    #[test]
    fn menu_pages_build_with_expected_rows() {
        let shared = Rc::new(RefCell::new(State::default()));
        let cm = ConfigMenu { shared };
        assert_eq!(cm.main_page().rows.len(), 8);
        assert_eq!(cm.fov_page().rows.len(), FOV_PRESETS.len() + 2);
        assert_eq!(cm.foot_page().rows.len(), 5);
        assert_eq!(cm.vehicle_page().rows.len(), 5);
        assert_eq!(cm.clip_page().rows.len(), NEAR_CLIP_PRESETS.len() + 2);
    }
}
