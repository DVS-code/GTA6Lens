use alloc::{collections::VecDeque, format, rc::Rc, string::String, vec, vec::Vec};
use core::cell::RefCell;
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Flow, Game, Movie, MovieArg, Result, ScriptHandle, TaskId, Vec3};

const PAGE: u32 = 324;
const MOVIE: &[u8] = include_bytes!("../../../../crates/zrox/menu/trainer-hud.gfx");
const READOUTS: [&str; 8] = ["Vehicle Speed", "Frame Rate", "Game Clock", "Coordinates And Heading", "Peak Vehicle Speed", "Speed From Distance Traveled", "Frame Timing Graph", "Crosshair"];
const FRAME_SAMPLES: usize = 72;
const FRAME_TIMING: usize = 6;
const CROSSHAIR: usize = 7;
const SPEED_UNITS: [(f32, &str); 3] = [(2.236_936, "mph"), (3.6, "km/h"), (1.0, "m/s")];

#[derive(Clone, Default)]
pub struct Hud(Rc<RefCell<State>>);

#[derive(Default)]
struct State {
    enabled: [bool; READOUTS.len()],
    unit: usize,
    vehicle: Option<ScriptHandle>,
    peak: f32,
    samples: VecDeque<(u64, Vec3)>,
    movie: Option<Movie>,
    timer: Option<TaskId>,
    frame_times: VecDeque<f32>,
    last: Option<(u32, u32, String, String, bool)>,
    /// Ticks in a row the movie didn't take the update (it can take a moment after it loads).
    failures: u32,
}

impl State {
    fn read(&mut self, g: &Game<'_>) -> String {
        let mut parts = Vec::new();
        if self.enabled[0] || self.enabled[4] || self.enabled[5] {
            if let Some((vehicle, speed, position)) = vehicle_speed(g) {
                if self.vehicle != Some(vehicle) {
                    self.vehicle = Some(vehicle);
                    self.peak = 0.0;
                    self.samples.clear();
                }
                self.peak = self.peak.max(speed);
                let (factor, unit) = SPEED_UNITS[self.unit];
                if self.enabled[0] {
                    parts.push(format!("{:.0} {unit}", speed * factor));
                }
                if self.enabled[4] {
                    parts.push(format!("Peak {:.0} {unit}", self.peak * factor));
                }
                if self.enabled[5] {
                    if let Some(measured) = self.measure(g.now_ms(), position, speed) {
                        parts.push(format!("Measured {:.0} {unit}", measured * factor));
                    }
                }
            } else {
                self.vehicle = None;
                self.peak = 0.0;
                self.samples.clear();
            }
        }
        if self.enabled[1] {
            let seconds = zrox::commands::frame_time(g);
            if seconds.is_finite() && seconds > 0.0 {
                parts.push(format!("{:.0} FPS", 1.0 / seconds));
            }
        }
        if self.enabled[2] {
            let (hour, minute) = g.clock();
            parts.push(format!("{hour:02}:{minute:02}"));
        }
        if self.enabled[3] {
            if let Ok(player) = g.player() {
                if let (Ok(at), Ok(heading)) = (player.position(), player.heading()) {
                    let degrees = (libm::roundf(-heading.to_degrees()) as i32).rem_euclid(360);
                    parts.push(format!("X {:.1}  Y {:.1}  Z {:.1}  Heading {:03}", at.x, at.y, at.z, degrees));
                }
            }
        }
        if self.enabled[FRAME_TIMING] {
            if let Some(sample) = self.frame_times.back() {
                let mut sorted: Vec<f32> = self.frame_times.iter().copied().collect();
                sorted.sort_unstable_by(f32::total_cmp);
                let median = sorted[sorted.len() / 2];
                let p95 = sorted[(sorted.len() * 95).div_ceil(100) - 1];
                let spikes = sorted.iter().filter(|&&sample| sample > 50.0).count();
                parts.push(format!("{sample:.1} ms  |  median {median:.1}  |  p95 {p95:.1}  |  >50 ms {spikes}"));
            }
        }
        parts.join("    |    ")
    }

    fn measure(&mut self, now: u64, position: Vec3, speed: f32) -> Option<f32> {
        if let Some(&(then, previous)) = self.samples.back() {
            let elapsed = now.saturating_sub(then);
            let distance = position.distance(previous);
            if elapsed > 650 || distance > (speed * (elapsed as f32 / 1000.0) * 3.0 + 8.0).max(30.0) {
                self.samples.clear();
            }
        }
        self.samples.push_back((now, position));
        while self.samples.front().is_some_and(|&(then, _)| now.saturating_sub(then) > 1200) {
            self.samples.pop_front();
        }
        while self.samples.len() > 10 {
            self.samples.pop_front();
        }
        let (first, _) = *self.samples.front()?;
        let elapsed = now.saturating_sub(first);
        if elapsed < 500 {
            return None;
        }
        let traveled: f32 = self.samples.iter().zip(self.samples.iter().skip(1))
            .map(|((_, a), (_, b))| a.distance(*b)).sum();
        Some(traveled * 1000.0 / elapsed as f32)
    }

    fn render(&mut self, g: &Game<'_>) -> Result<()> {
        if crate::clean_recording() {
            self.samples.clear();
            self.frame_times.clear();
            if let Some(movie) = &mut self.movie {
                movie.hide(g);
            }
            return Ok(());
        }
        if self.enabled[FRAME_TIMING] {
            let time = zrox::commands::frame_time(g) * 1000.0;
            if time.is_finite() && time > 0.0 {
                if self.frame_times.len() >= FRAME_SAMPLES {
                    self.frame_times.pop_front();
                }
                self.frame_times.push_back(time);
            }
        }
        let text = self.read(g);
        let graph = self.frame_times.iter().map(|ms| format!("{:.0}", ms.min(100.0))).collect::<Vec<_>>().join(",");
        let crosshair = self.enabled[CROSSHAIR] && !zrox::menu::is_open() && !g.cutscene_active();
        let Some(movie) = &mut self.movie else { return Ok(()) };
        if !movie.ready(g) {
            return Ok(());
        }
        let Some((width, height)) = movie.extent().filter(|(w, h)| *w > 32 && *h > 32) else {
            return Ok(());
        };
        if text.is_empty() && !crosshair {
            movie.hide(g);
            self.last = None;
            return Ok(());
        }
        let reading = (width, height, text, graph, crosshair);
        if self.last.as_ref() != Some(&reading) {
            movie.call(
                g,
                "root.zrox_set",
                &[MovieArg::UInt(width), MovieArg::UInt(height), MovieArg::Str(&reading.2), MovieArg::Str(&reading.3), MovieArg::Bool(reading.4)],
            )?;
            self.last = Some(reading);
        }
        if !movie.is_shown() {
            movie.show(g)?;
        }
        Ok(())
    }
}

fn vehicle_speed(g: &Game<'_>) -> Option<(ScriptHandle, f32, Vec3)> {
    let player = g.player().ok()?;
    let vehicle = player.vehicle().ok()??;
    let speed = vehicle.entity().speed().ok()?;
    let at = vehicle.position().ok()?;
    (speed.is_finite() && at.is_finite()).then_some((vehicle.handle().ok()?, speed, at))
}

impl Hud {
    fn rows(&self) -> Vec<Row> {
        let state = self.0.borrow();
        let mut rows = vec![Row::action("Speed Units").detail(SPEED_UNITS[state.unit].1)];
        rows.extend(
            READOUTS
                .iter()
                .zip(state.enabled)
                .map(|(&name, enabled)| Row::toggle(name, enabled)),
        );
        rows.push(Row::action("Reset Peak Speed"));
        rows
    }

    pub fn page(&self, g: &Game<'_>) -> Page {
        self.0.borrow_mut().unit = g.store().get_i64("hud.speed_units").unwrap_or(0).clamp(0, 2) as usize;
        Page::new(PAGE, "HUD Readout", self.rows())
    }

    /// Everything off and the movie unloaded (when VITrainer unloads).
    pub fn stop(&self, g: &Game<'_>) {
        self.pause(g);
        if let Some(movie) = self.0.borrow_mut().movie.take() {
            movie.release(g);
        }
    }

    /// Takes the readout off the screen. The movie stays loaded for the next time: loading and
    /// unloading it again and again can bring the game down.
    fn pause(&self, g: &Game<'_>) {
        let mut state = self.0.borrow_mut();
        if let Some(task) = state.timer.take() {
            g.cancel(task);
        }
        if let Some(movie) = state.movie.as_mut() {
            movie.hide(g);
        }
        state.failures = 0;
        state.last = None;
        state.vehicle = None;
        state.peak = 0.0;
        state.samples.clear();
        state.frame_times.clear();
    }

    pub fn event(&self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
        match *event {
            Event::Selected { page: PAGE, row: 0 } => {
                let mut state = self.0.borrow_mut();
                let unit = (state.unit + 1) % SPEED_UNITS.len();
                g.store().set("hud.speed_units", unit as i64)?;
                state.unit = unit;
            }
            Event::Selected { page: PAGE, row: 9 } => {
                self.0.borrow_mut().peak = 0.0;
            }
            Event::Toggled {
                page: PAGE,
                row: row @ 1..=8,
                on,
            } => {
                let mut state = self.0.borrow_mut();
                if on && state.timer.is_none() {
                    if state.movie.is_none() {
                        state.movie = Some(g.load_movie(MOVIE)?);
                    }
                    state.failures = 0;
                    let hud = self.clone();
                    state.timer = Some(g.every(200, move |g| {
                        let result = hud.0.borrow_mut().render(g);
                        match result {
                            Ok(()) => hud.0.borrow_mut().failures = 0,
                            Err(e) => {
                                // A few seconds' grace while the movie starts; then it stops (and
                                // stays loaded).
                                let failures = {
                                    let mut state = hud.0.borrow_mut();
                                    state.failures += 1;
                                    state.failures
                                };
                                if failures < 25 {
                                    return Ok(Flow::Continue);
                                }
                                {
                                    let mut state = hud.0.borrow_mut();
                                    state.timer = None;
                                    state.enabled.fill(false);
                                    if let Some(movie) = state.movie.as_mut() {
                                        movie.hide(g);
                                    }
                                }
                                crate::say(g, &format!("HUD readout: {e}"));
                                return Ok(Flow::Stop);
                            }
                        }
                        Ok(Flow::Continue)
                    }));
                }
                state.enabled[row - 1] = on;
                if row == 6 && !on {
                    state.samples.clear();
                }
                if row == FRAME_TIMING + 1 && !on {
                    state.frame_times.clear();
                }
                let inactive = !state.enabled.contains(&true);
                drop(state);
                if inactive {
                    self.pause(g);
                }
            }
            _ => return Ok(false),
        }
        if let Some(page) = menu.page_mut() {
            page.set_rows(self.rows());
        }
        Ok(true)
    }
}
