use alloc::{format, rc::Rc, string::String, vec, vec::Vec};
use core::cell::RefCell;
use core::fmt::Write;
use zrox::__private::rt::layout::game as cmd;
use zrox::commands::Args;
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Blip, BlipType, Entity, Flow, Game, Movie, MovieArg, Result, ScriptHandle, TaskId, Vec3};

pub const PAGE: u32 = 330;
const GFX: &[u8] = include_bytes!("../../../../crates/zrox/menu/entity-overlay.gfx");
const GROUPS: usize = 3;
const RANGES: [f32; 3] = [25.0, 50.0, 100.0];

#[derive(Clone, Default)]
pub struct Overlay(Rc<RefCell<State>>);

struct Target {
    handle: ScriptHandle,
    group: usize,
    label: String,
    base_z: f32,
    top_z: f32,
    width_ratio: f32,
}

struct State {
    movie: Option<Movie>,
    timer: Option<TaskId>,
    groups: [bool; GROUPS],
    range: usize,
    targets: Vec<Target>,
    scan_at: u64,
    last_payload: String,
    blip_timer: Option<TaskId>,
    blips: Vec<(ScriptHandle, Blip)>,
    /// Ticks in a row the movie didn't take the update (it can take a moment after it loads).
    failures: u32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            movie: None,
            timer: None,
            groups: [true, false, false],
            range: 1,
            targets: Vec::new(),
            scan_at: 0,
            last_payload: String::new(),
            blip_timer: None,
            blips: Vec::new(),
            failures: 0,
        }
    }
}

fn project(g: &Game<'_>, point: Vec3) -> Option<(f32, f32)> {
    let (mut x, mut y) = (f32::NAN, f32::NAN);
    let mut args = Args::new();
    args.vec3(point).ptr(&mut x as *mut f32).ptr(&mut y as *mut f32);
    // The verified handler takes the packed vector, then two pointers to float outputs.
    let visible = unsafe { g.call(&cmd::GET_SCREEN_COORD_FROM_WORLD_COORD, &args, 1) }.bool();
    (visible && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some((x, y))
}

pub(crate) fn bounds(g: &Game<'_>, model: zrox::Model) -> Option<(Vec3, Vec3)> {
    #[repr(C, align(16))]
    struct Output([f32; 4]);
    let mut min = Output([0.0; 4]);
    let mut max = Output([0.0; 4]);
    let mut args = Args::new();
    args.u64(model.hash()).ptr(&mut min as *mut Output).ptr(&mut max as *mut Output);
    // The handler reads a 64-bit model hash and writes a four-float vector to each output.
    unsafe { g.call(&cmd::GET_MODEL_DIMENSIONS, &args, 0) };
    let min = Vec3::new(min.0[0], min.0[1], min.0[2]);
    let max = Vec3::new(max.0[0], max.0[1], max.0[2]);
    let size = max - min;
    (min.is_finite() && max.is_finite() && (0.05..100.0).contains(&size.z)
        && (0.01..200.0).contains(&size.x) && (0.01..200.0).contains(&size.y)).then_some((min, max))
}

fn target(g: &Game<'_>, entity: &Entity<'_>, group: usize) -> Option<Target> {
    let model = entity.model().ok()?;
    let handle = entity.handle().ok()?;
    let (base_z, top_z, width_ratio) = bounds(g, model).map_or_else(
        || match group {
            0 => (-0.9, 0.9, 0.43),
            1 => (-0.55, 1.15, 1.5),
            _ => (0.0, 0.7, 0.8),
        },
        |(min, max)| (min.z, max.z, ((max.x - min.x) / (max.z - min.z)).clamp(0.2, 3.5)),
    );
    let label = match group {
        0 => crate::person_name(model).unwrap_or_else(|| String::from("Pedestrian")),
        1 => crate::catalog_data::vehicle_name(model.hash()).map_or_else(|| String::from("Vehicle"), String::from),
        _ => String::from("Prop"),
    };
    let label = label.chars().filter(|c| !c.is_control()).take(44).collect();
    Some(Target {
        handle,
        group,
        label,
        base_z,
        top_z,
        width_ratio,
    })
}

impl State {
    fn update_blips(&mut self, g: &Game<'_>) {
        let mut peds = Vec::new();
        let mut vehicles = Vec::new();
        if !crate::clean_recording() && !g.cutscene_active() {
            let range = RANGES[self.range];
            if self.groups[0] {
                peds = g.nearby_peds(range).unwrap_or_default().into_iter()
                    .filter_map(|p| Some((p.handle().ok()?, p))).take(8).collect();
            }
            if self.groups[1] {
                vehicles = g.nearby_vehicles(range).unwrap_or_default().into_iter()
                    .filter_map(|v| Some((v.handle().ok()?, v))).take(8).collect();
            }
        }
        self.blips.retain(|&(handle, blip)| {
            let in_range = peds.iter().any(|(h, _)| *h == handle)
                || vehicles.iter().any(|(h, _)| *h == handle);
            if !g.blip_exists(blip) {
                return false;
            }
            if !in_range {
                let _ = g.remove_blip(blip);
            }
            in_range
        });
        for (handle, ped) in peds {
            if !self.blips.iter().any(|(h, _)| *h == handle) {
                if let Ok(blip) = g.add_blip_on_ped(BlipType::NEUTRAL, &ped) {
                    self.blips.push((handle, blip));
                }
            }
        }
        for (handle, vehicle) in vehicles {
            if !self.blips.iter().any(|(h, _)| *h == handle) {
                if let Ok(blip) = g.add_blip_on_vehicle(BlipType::CAR, &vehicle) {
                    self.blips.push((handle, blip));
                }
            }
        }
    }

    fn scan(&mut self, g: &Game<'_>) {
        let range = RANGES[self.range];
        self.targets.clear();
        let enabled = self.groups.iter().filter(|&&on| on).count().max(1);
        let limit = 18 / enabled;
        if self.groups[0] {
            if let Ok(peds) = g.nearby_peds(range) {
                self.targets
                    .extend(peds.iter().take(limit).filter_map(|ped| target(g, &ped.entity(), 0)));
            }
        }
        if self.groups[1] {
            if let Ok(vehicles) = g.nearby_vehicles(range) {
                self.targets
                    .extend(vehicles.iter().take(limit).filter_map(|vehicle| target(g, &vehicle.entity(), 1)));
            }
        }
        if self.groups[2] {
            if let Ok(objects) = g.nearby_objects(range) {
                self.targets
                    .extend(objects.iter().take(limit).filter_map(|object| target(g, &object.entity(), 2)));
            }
        }
    }

    fn render(&mut self, g: &Game<'_>) -> Result<()> {
        if crate::clean_recording() {
            if let Some(movie) = &mut self.movie {
                movie.hide(g);
            }
            return Ok(());
        }
        let extent = self.movie.as_ref().filter(|m| m.ready(g)).and_then(Movie::extent);
        let Some((width, height)) = extent.filter(|&(w, h)| w > 32 && h > 32) else {
            return Ok(());
        };
        if g.now_ms() >= self.scan_at {
            self.scan(g);
            self.scan_at = g.now_ms().saturating_add(450);
        }
        let origin = g.player().and_then(|p| p.position()).ok();
        let mut payload = format!("{width}\t{height}");
        if let Some(origin) = origin.filter(|_| !g.cutscene_active()) {
            for target in &self.targets {
                let Ok(entity) = g.entity_from_handle(target.handle) else {
                    continue;
                };
                let Ok(pos) = entity.position() else { continue };
                let distance = origin.distance(pos);
                if distance > RANGES[self.range] || distance < 0.75 {
                    continue;
                }
                let Some((x, top)) = project(g, pos + Vec3::new(0.0, 0.0, target.top_z)) else {
                    continue;
                };
                let Some((_, bottom)) = project(g, pos + Vec3::new(0.0, 0.0, target.base_z)) else {
                    continue;
                };
                if bottom - top < 0.006 || bottom - top > 0.8 {
                    continue;
                }
                let width = (bottom - top) * target.width_ratio * height as f32 / width as f32;
                let health = if target.group == 0 {
                    entity
                        .health()
                        .ok()
                        .and_then(|(value, max)| (max > 0.0).then_some((100.0 * value / max).clamp(0.0, 100.0)))
                } else {
                    None
                };
                let health = health.unwrap_or(-1.0);
                let _ = write!(
                    payload,
                    "\n{x:.5}\t{top:.5}\t{bottom:.5}\t{width:.5}\t{}\t{health:.0}\t{} · {distance:.0} m",
                    target.group, target.label
                );
            }
        }
        let Some(movie) = &mut self.movie else { return Ok(()) };
        if self.last_payload != payload {
            if let Err(error) = movie.call(g, "root.zrox_set", &[MovieArg::Str(&payload)]) {
                // On screen (empty) so it runs; the next tick tries again.
                if !movie.is_shown() {
                    let _ = movie.show(g);
                }
                return Err(error);
            }
            self.last_payload = payload;
            self.failures = 0;
        }
        if self.last_payload.contains('\n') {
            if !movie.is_shown() {
                movie.show(g)?;
            }
        } else if movie.is_shown() {
            movie.hide(g);
        }
        Ok(())
    }
}

impl Overlay {
    fn rows(&self) -> Vec<Row> {
        let state = self.0.borrow();
        vec![
            Row::toggle("Show Entity Overlay", state.timer.is_some())
                .description("Shows names, distance, and pedestrian health, including through scenery."),
            Row::toggle("Pedestrians", state.groups[0]),
            Row::toggle("Vehicles", state.groups[1]),
            Row::toggle("Props", state.groups[2]),
            Row::action("Range").detail(format!("{} m", RANGES[state.range])),
            Row::toggle("Show Game Map Blips", state.blip_timer.is_some())
                .description("Shows up to eight people and eight vehicles using the selected filters and range."),
        ]
    }

    pub fn page(&self) -> Page {
        Page::new(PAGE, "Entity Overlay", self.rows())
    }

    /// Everything off and the movie unloaded (when VITrainer unloads).
    pub fn stop(&self, g: &Game<'_>) {
        self.stop_screen(g);
        self.set_blips(g, false);
        if let Some(movie) = self.0.borrow_mut().movie.take() {
            movie.release(g);
        }
    }

    /// Takes the overlay off the screen. The movie stays loaded for the next time: loading and
    /// unloading it again and again is what brought the game down.
    fn stop_screen(&self, g: &Game<'_>) {
        let mut state = self.0.borrow_mut();
        if let Some(task) = state.timer.take() {
            g.cancel(task);
        }
        if let Some(movie) = state.movie.as_mut() {
            movie.hide(g);
        }
        state.targets.clear();
        state.last_payload.clear();
        state.failures = 0;
    }

    fn set_blips(&self, g: &Game<'_>, enabled: bool) {
        let mut state = self.0.borrow_mut();
        if !enabled {
            if let Some(task) = state.blip_timer.take() {
                g.cancel(task);
            }
            for (_, blip) in state.blips.drain(..) {
                let _ = g.remove_blip(blip);
            }
        } else if state.blip_timer.is_none() {
            let overlay = self.clone();
            state.blip_timer = Some(g.every(500, move |g| {
                overlay.0.borrow_mut().update_blips(g);
                Ok(Flow::Continue)
            }));
        }
    }

    fn start(&self, g: &Game<'_>) -> Result<()> {
        let mut state = self.0.borrow_mut();
        if state.timer.is_some() {
            return Ok(());
        }
        if state.movie.is_none() {
            state.movie = Some(g.load_movie(GFX)?);
        }
        state.scan_at = 0;
        state.failures = 0;
        state.last_payload.clear();
        let overlay = self.clone();
        state.timer = Some(g.every(33, move |g| {
            let result = overlay.0.borrow_mut().render(g);
            if let Err(error) = result {
                // A few seconds' grace while the movie starts; then it stops (and stays loaded).
                let failures = {
                    let mut state = overlay.0.borrow_mut();
                    state.failures += 1;
                    state.failures
                };
                if failures < 150 {
                    return Ok(Flow::Continue);
                }
                zrox::log!("entity overlay: stopped: {error}");
                overlay.0.borrow_mut().timer = None;
                if let Some(movie) = overlay.0.borrow_mut().movie.as_mut() {
                    movie.hide(g);
                }
                crate::say(g, &format!("Entity overlay: {error}"));
                return Ok(Flow::Stop);
            }
            Ok(Flow::Continue)
        }));
        Ok(())
    }

    pub fn event(&self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
        let result = match *event {
            Event::Toggled {
                page: PAGE,
                row: 0,
                on: true,
            } => self.start(g),
            Event::Toggled {
                page: PAGE,
                row: 0,
                on: false,
            } => {
                self.stop_screen(g);
                Ok(())
            }
            Event::Toggled {
                page: PAGE,
                row: row @ 1..=3,
                on,
            } => {
                self.0.borrow_mut().groups[row - 1] = on;
                Ok(())
            }
            Event::Selected { page: PAGE, row: 4 } => {
                let mut state = self.0.borrow_mut();
                state.range = (state.range + 1) % RANGES.len();
                Ok(())
            }
            Event::Toggled { page: PAGE, row: 5, on } => {
                self.set_blips(g, on);
                Ok(())
            }
            _ => return Ok(false),
        };
        self.0.borrow_mut().scan_at = 0;
        if let Some(page) = menu.page_mut() {
            page.set_rows(self.rows());
        }
        result.map(|()| true)
    }
}
