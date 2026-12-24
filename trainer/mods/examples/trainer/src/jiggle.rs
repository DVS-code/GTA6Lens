use alloc::{format, rc::Rc, vec, vec::Vec};
use core::cell::RefCell;
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Error, Flow, Game, Result, TaskId, Vec3};
use zrox::__private::rt::engine;

use crate::jiggle_pose as pose;

const MENU: u32 = 340;
const BODY: u32 = 341;
const PRESET: u32 = 342;
const HUB: u32 = 343;
const GROUPS: [&str; 2] = ["Breast Jiggle", "Butt Jiggle"];
const KEYS: [[&str; 2]; 2] = [
    ["player.jiggle.chest", "player.jiggle.glutes"],
    ["npc.jiggle.chest", "npc.jiggle.glutes"],
];
const SUBJECTS: [&str; 2] = ["Player Jiggle Physics", "NPC Jiggle Physics"];
const NPC: usize = 1;
const NPC_DISCOVERY_MS: u64 = 400;
const NPC_MOTION_MS: u64 = 32;
const NPC_RADIUS_M: f32 = 20.0 * 0.3048;
const MAX_NPC_RIGS: usize = 15;
const LABELS: [&str; 3] = ["Amount", "Stiffness", "Damping"];
const MIN: [f32; 3] = [0.0, 0.25, 0.15];
const MAX: [f32; 3] = [4.0, 3.5, 2.0];
const TAU: f32 = core::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq)]
struct Tune([f32; 3]);

const OFF: Tune = Tune([0.0, 1.0, 0.7]);
const NATURAL: Tune = Tune([1.0, 1.0, 0.56]);
const PRESETS: [(&str, Tune); 6] = [
    ("Game Default", OFF),
    ("Subtle", Tune([0.45, 1.3, 0.86])),
    ("Natural", NATURAL),
    ("Bouncy", Tune([1.55, 0.9, 0.46])),
    ("Very Bouncy", Tune([2.25, 0.76, 0.37])),
    ("Extreme", Tune([3.45, 0.63, 0.28])),
];

impl Tune {
    fn label(self) -> &'static str {
        PRESETS.iter().find(|(_, t)| self == *t).map_or("Custom", |(label, _)| label)
    }

    fn edit(self, index: usize, value: f32) -> Result<Self> {
        if !value.is_finite() {
            return Err(Error::InvalidArgument("enter a finite number"));
        }
        let mut edited = self;
        edited.0[index] = value.clamp(MIN[index], MAX[index]);
        Ok(edited)
    }

    fn parse(s: &str) -> Option<Self> {
        let mut parts = s.split(',');
        let mut tune = OFF;
        for i in 0..3 {
            tune = tune.edit(i, parts.next()?.parse().ok()?).ok()?;
        }
        parts.next().is_none().then_some(tune)
    }
}

#[derive(Clone, Copy, Default)]
struct Spring {
    position: Vec3,
    velocity: Vec3,
}

impl Spring {
    fn step(&mut self, target: Vec3, dt: f32, tune: Tune, group: usize) -> Vec3 {
        let Tune([amount, stiffness, damping]) = tune;
        if amount == 0.0 {
            *self = Self::default();
            return Vec3::ZERO;
        }
        let omega = [17.0, 21.0][group] * libm::sqrtf(stiffness);
        let steps = ((dt * 240.0) as usize + 1).min(12);
        let h = dt / steps as f32;
        let extent = (0.034 * amount).clamp(0.002, 0.12);
        for _ in 0..steps {
            let acceleration = (target - self.position) * (omega * omega) - self.velocity * (2.0 * damping * omega);
            self.velocity = self.velocity + acceleration * h;
            self.position = self.position + self.velocity * h;
            let distance = self.position.length();
            if distance > extent {
                self.position = self.position * (extent / distance);
                self.velocity = self.velocity * 0.45;
            }
        }
        self.position
    }
}

#[derive(Clone, Copy)]
struct Profile {
    tune: [Tune; 2],
    preview_until: [u64; 2],
}

impl Default for Profile {
    fn default() -> Self {
        Self { tune: [OFF; 2], preview_until: [0; 2] }
    }
}

impl Profile {
    fn active(self, now: u64) -> bool {
        self.groups(now).into_iter().any(|enabled| enabled)
    }

    fn groups(self, now: u64) -> [bool; 2] {
        core::array::from_fn(|i| self.tune[i].0[0] > 0.0 || self.preview_until[i] > now)
    }
}

#[derive(Clone, Copy, Default)]
struct Motion {
    springs: [Spring; 4],
    last: u64,
    previous_velocity: Vec3,
    previous_sample: [Option<Vec3>; 4],
    phase: f32,
    offsets: [Vec3; 4],
}

impl Motion {
    fn step(&mut self, actor: pose::Actor, now: u64, profile: Profile, sample: [Option<Vec3>; 4]) -> [Vec3; 4] {
        // Tracked actors are checked against their pool slot before this call.
        let (velocity, [right, forward, up]) =
            unsafe { (engine::velocity(actor.address), engine::basis(actor.address)) };
        let v = velocity.unwrap_or(Vec3::ZERO);
        if !v.is_finite() || !right.is_finite() || !forward.is_finite() || !up.is_finite() {
            *self = Self::default();
            return self.offsets;
        }
        let elapsed = now.saturating_sub(self.last);
        if elapsed < 4 {
            return self.offsets;
        }
        if elapsed > 120 {
            *self = Self::default();
            self.last = now;
            self.previous_velocity = v;
            self.previous_sample = sample;
            return self.offsets;
        }
        self.last = now;
        let dt = (elapsed as f32 / 1000.0).min(0.045);
        let acceleration = (v - self.previous_velocity) * (1.0 / dt);
        self.previous_velocity = v;
        let speed = libm::sqrtf(v.x * v.x + v.y * v.y);
        let on_foot = speed > 0.05 && unsafe { engine::ped_vehicle(actor.address) }.is_none();
        let step_gain = if on_foot { (speed / 4.5).clamp(0.0, 1.0) } else { 0.0 };
        self.phase += TAU * (1.55 + speed.min(9.0) * 0.18) * dt;
        if self.phase >= TAU {
            self.phase -= TAU;
        }
        let local = Vec3::new(acceleration.dot(right), acceleration.dot(forward), acceleration.dot(up));
        let previous_sample = core::mem::replace(&mut self.previous_sample, sample);
        for (side, offset) in self.offsets.iter_mut().enumerate() {
            let group = side / 2;
            let preview = profile.preview_until[group] > now;
            let tune = if preview && profile.tune[group].0[0] == 0.0 {
                NATURAL
            } else {
                profile.tune[group]
            };
            let amount = tune.0[0];
            if amount == 0.0 {
                self.springs[side] = Spring::default();
                *offset = Vec3::ZERO;
                continue;
            }
            let side_phase = self.phase + (side % 2) as f32 * core::f32::consts::PI;
            let bob = if step_gain > 0.0 { 0.022 * step_gain * libm::sinf(side_phase) } else { 0.0 };
            let practice = if preview {
                let time = (3_000 - profile.preview_until[group].saturating_sub(now).min(3_000)) as f32 / 1000.0;
                0.043 * libm::sinf(TAU * 2.0 * time + 0.55 * (side % 2) as f32)
            } else {
                0.0
            };
            let animated = animation_target(previous_sample[side], sample[side], dt);
            let target = (Vec3::new(
                (-0.0013 * local.x).clamp(-0.023, 0.023),
                (-0.0020 * local.y).clamp(-0.040, 0.040) + 0.27 * bob + 0.34 * practice,
                (-0.0028 * local.z).clamp(-0.055, 0.055) + bob + practice,
            ) + animated) * amount;
            *offset = self.springs[side].step(target, dt, tune, group);
        }
        self.offsets
    }
}

fn animation_target(previous: Option<Vec3>, current: Option<Vec3>, dt: f32) -> Vec3 {
    let Some((previous, current)) = previous.zip(current) else { return Vec3::ZERO };
    let change = current - previous;
    if !change.is_finite() || change.dot(change) > 0.09 {
        // A rebuilt rig or a cut between animations must not launch the spring.
        return Vec3::ZERO;
    }
    let speed = change * (-0.045 / dt);
    Vec3::new(speed.x.clamp(-0.025, 0.025), speed.y.clamp(-0.050, 0.050), speed.z.clamp(-0.065, 0.065))
}

#[derive(Clone, Copy)]
struct Tracked {
    actor: pose::Actor,
    rigs: pose::Rigs,
    rig_at: u64,
    motion: Motion,
}

impl Tracked {
    fn new(actor: pose::Actor) -> Self {
        Self { actor, rigs: pose::Rigs::default(), rig_at: 0, motion: Motion::default() }
    }

    fn refresh_rigs(&mut self, now: u64) -> bool {
        if now >= self.rig_at {
            self.rigs = pose::identify(self.actor, self.rigs);
            self.rig_at = now + 350;
            true
        } else {
            false
        }
    }

    fn draw(&mut self, now: u64, profile: Profile, regions: Option<&mut pose::SampleRegions>) -> Option<pose::DrawPose> {
        if self.rigs.counts == [0; 2] || !self.actor.is_live() {
            return None;
        }
        let sample = regions.map_or([None; 4], |regions| self.rigs.animation_sample(profile.groups(now), regions));
        pose::DrawPose::new(self.actor, self.rigs, self.motion.step(self.actor, now, profile, sample))
    }
}

#[derive(Default)]
struct State {
    profiles: [Profile; 2],
    subject: usize,
    group: usize,
    last_page: Option<u32>,
    task: Option<TaskId>,
    player: Option<Tracked>,
    npcs: Vec<Tracked>,
    discovered: Vec<Tracked>,
    next_npc_update: u64,
    next_discovery: u64,
    next_rig: usize,
    npc_frame: pose::NpcFrame,
}

#[derive(Clone, Default)]
pub struct Jiggle(Rc<RefCell<State>>);

impl State {
    fn active(&self, now: u64) -> bool {
        self.profiles.iter().any(|profile| profile.active(now))
    }

    fn clear_npcs(&mut self) {
        if self.next_npc_update != 0 {
            pose::clear_npcs();
        }
        self.npcs.clear();
        self.discovered.clear();
        self.npc_frame.clear();
        self.next_npc_update = 0;
        self.next_discovery = 0;
        self.next_rig = 0;
    }

    fn update_npcs(&mut self, g: &Game<'_>, player: pose::Actor, now: u64) {
        let profile = self.profiles[NPC];
        if !profile.active(now) {
            if self.next_npc_update != 0 {
                self.clear_npcs();
            }
            return;
        }
        if now < self.next_npc_update {
            return;
        }
        self.next_npc_update = now + NPC_MOTION_MS;
        let Some(center) = player.position() else {
            self.clear_npcs();
            return;
        };
        if now >= self.next_discovery {
            self.discovered.clear();
            self.discovered.extend(nearest_female_rigs(g, center, &self.npcs));
            self.discovered.sort_unstable_by_key(|track| track.actor.address);
            core::mem::swap(&mut self.npcs, &mut self.discovered);
            self.next_discovery = now + NPC_DISCOVERY_MS;
        }
        // Remove actors outside the radius each update. Spread expensive bone lookups over
        // separate updates when a group walks into range together.
        self.npcs.retain(|track| {
            track.actor.address != player.address
                && track.actor.position().is_some_and(|at| {
                    let delta = at - center;
                    delta.dot(delta) <= NPC_RADIUS_M * NPC_RADIUS_M
                })
        });
        let count = self.npcs.len();
        for _ in 0..count {
            self.next_rig %= count;
            let refreshed = self.npcs[self.next_rig].refresh_rigs(now);
            self.next_rig += 1;
            if refreshed {
                break;
            }
        }
        self.npc_frame.clear();
        let mut regions = pose::SampleRegions::default();
        for track in &mut self.npcs {
            if let Some(target) = track.draw(now, profile, Some(&mut regions)) {
                self.npc_frame.push(target);
            }
        }
        pose::publish_npcs(&mut self.npc_frame);
    }

    fn tick(&mut self, g: &Game<'_>) -> Flow {
        let now = g.now_ms();
        if !self.active(now) {
            self.task = None;
            self.player = None;
            self.clear_npcs();
            pose::clear();
            return Flow::Stop;
        }
        let profile = self.profiles[0];
        if self.player.is_none() && !profile.active(now) && now < self.next_npc_update {
            return Flow::Continue;
        }
        let player = g.player().ok().and_then(|ped| pose::Actor::from_entity(ped.entity()));
        pose::set_active_player(player);
        let Some(actor) = player else {
            self.player = None;
            self.clear_npcs();
            pose::publish_player(None);
            return Flow::Continue;
        };
        if profile.active(now) {
            if self.player.is_none_or(|track| track.actor != actor) {
                self.player = Some(Tracked::new(actor));
                self.next_discovery = 0;
            }
            let track = self.player.as_mut().unwrap();
            track.refresh_rigs(now);
            pose::publish_player(track.draw(now, profile, None));
        } else if self.player.take().is_some() {
            pose::publish_player(None);
        }
        self.update_npcs(g, actor, now);
        Flow::Continue
    }
}

fn nearest_female_rigs<'a>(
    g: &'a Game<'_>, center: Vec3, known: &'a [Tracked],
) -> impl Iterator<Item = Tracked> + 'a {
    g.peds_near(center, NPC_RADIUS_M).into_iter()
        .filter_map(|ped| pose::Actor::from_entity(ped.entity()))
        .filter_map(move |actor| {
            known.binary_search_by_key(&actor.address, |track| track.actor.address)
                .ok().map(|i| known[i]).filter(|track| track.actor == actor)
                .or_else(|| actor.is_female_human().then(|| Tracked::new(actor)))
        })
        .take(MAX_NPC_RIGS)
}

impl Jiggle {
    pub fn load(&self, g: &Game<'_>) {
        for (profile, keys) in self.0.borrow_mut().profiles.iter_mut().zip(KEYS) {
            profile.tune = keys.map(|key| g.store().get(key).as_deref().and_then(Tune::parse).unwrap_or(OFF));
        }
        if let Err(error) = self.run_if_needed(g) {
            zrox::log!("jiggle: saved settings could not start: {error}");
        }
    }

    pub fn stop(&self, g: &Game<'_>) {
        if let Some(task) = self.0.borrow_mut().task.take() {
            g.cancel(task);
        }
        pose::unload();
    }

    fn run_if_needed(&self, g: &Game<'_>) -> Result<()> {
        let mut state = self.0.borrow_mut();
        if !state.active(g.now_ms()) {
            if let Some(task) = state.task.take() {
                g.cancel(task);
            }
            state.player = None;
            state.clear_npcs();
            pose::clear();
            return Ok(());
        }
        if state.task.is_none() {
            pose::install()?;
            state.next_discovery = 0;
            let motion = self.clone();
            state.task = Some(g.every(10, move |g| Ok(motion.0.borrow_mut().tick(g))));
        }
        Ok(())
    }

    fn change(&self, g: &Game<'_>, subject: usize, group: usize, tune: Tune) -> Result<()> {
        let before = self.0.borrow().profiles[subject].tune[group];
        self.0.borrow_mut().profiles[subject].tune[group] = tune;
        if let Err(error) = self.run_if_needed(g) {
            self.0.borrow_mut().profiles[subject].tune[group] = before;
            return Err(error);
        }
        let [amount, stiffness, damping] = tune.0;
        g.store().set(KEYS[subject][group], format!("{amount},{stiffness},{damping}"))
    }

    pub fn page() -> Page {
        Page::new(HUB, "Jiggle Physics", vec![
            Row::submenu(SUBJECTS[0]).description("Tune the character you control."),
            Row::submenu(SUBJECTS[NPC]).description("Tune movement and animations for up to 15 female NPCs within 20 feet."),
        ])
    }

    fn profile_page(&self) -> Page {
        let state = self.0.borrow();
        let mut rows: Vec<_> = GROUPS
            .iter()
            .zip(state.profiles[state.subject].tune)
            .map(|(&label, tune)| Row::submenu(label).detail(tune.label()))
            .collect();
        rows.push(if state.subject == NPC {
            Row::action("Check NPC Rigs").description("Checks up to 15 female NPCs within 20 feet for compatible bones.")
        } else {
            Row::action("Check Player Rig").description("Shows compatible bones and how many draw passes have used your settings.")
        });
        Page::new(MENU, SUBJECTS[state.subject], rows)
    }

    fn group_page(&self) -> Page {
        let state = self.0.borrow();
        let tune = state.profiles[state.subject].tune[state.group];
        let mut rows = vec![Row::submenu("Preset").detail(tune.label())];
        for (i, label) in LABELS.iter().enumerate() {
            rows.push(
                Row::action(*label)
                    .detail(format!("{:.2}", tune.0[i]))
                    .with_horizontal_adjustment(true)
                    .description("Use Left and Right to adjust, or select to enter a value."),
            );
        }
        rows.push(
            Row::action("Preview Motion").description(if state.subject == NPC {
                "Preview the selected motion on loaded female NPCs for three seconds."
            } else {
                "Move the selected area for three seconds so you can check it while standing."
            }),
        );
        Page::new(BODY, GROUPS[state.group], rows)
    }

    fn preset_page(&self) -> Page {
        let state = self.0.borrow();
        let tune = state.profiles[state.subject].tune[state.group];
        Page::new(
            PRESET,
            "Jiggle Preset",
            PRESETS
                .iter()
                .map(|&(name, value)| Row::action(name).detail(if tune == value { "Selected" } else { "" }))
                .collect(),
        )
    }

    pub fn refresh(&self, menu: &mut Menu) {
        let page_id = menu.page().map(|page| page.id);
        if self.0.borrow().last_page == page_id {
            return;
        }
        self.0.borrow_mut().last_page = page_id;
        if let Some(page) = menu.page_mut() {
            match page.id {
                MENU => page.set_rows(self.profile_page().rows),
                BODY => page.set_rows(self.group_page().rows),
                _ => {}
            }
        }
    }

    fn check_npcs(g: &Game<'_>, player: pose::Actor) -> [usize; 3] {
        let mut counts = [0; 3];
        let Some(center) = player.position() else { return counts };
        for track in nearest_female_rigs(g, center, &[]) {
            let found = pose::identify(track.actor, track.rigs).counts;
            counts[0] += 1;
            counts[1] += usize::from(found[0] != 0);
            counts[2] += usize::from(found[1] != 0);
        }
        counts
    }

    pub fn event(&self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
        match *event {
            Event::Selected { page: HUB, row: subject @ 0..=1 } => {
                self.0.borrow_mut().subject = subject;
                menu.push(self.profile_page());
            }
            Event::Selected {
                page: MENU,
                row: group @ 0..=1,
            } => {
                self.0.borrow_mut().group = group;
                menu.push(self.group_page());
            }
            Event::Selected { page: MENU, row: 2 } => {
                let player = pose::Actor::from_entity(g.player()?.entity()).ok_or(Error::EntityGone)?;
                if self.0.borrow().subject == NPC {
                    let [loaded, chest, glutes] = Self::check_npcs(g, player);
                    crate::say(g, &format!("{loaded}/{MAX_NPC_RIGS} female NPCs within 20 feet. {chest} chest rigs, {glutes} glute rigs. {} adjusted passes.", pose::passes(true)));
                } else {
                    let found = pose::identify(player, pose::Rigs::default()).counts;
                    crate::say(g, &format!("Chest bones: {}. Glute bones: {}. Render passes with jiggle: {}.", found[0], found[1], pose::passes(false)));
                }
            }
            Event::Selected { page: BODY, row: 0 } => menu.push(self.preset_page()),
            Event::Selected {
                page: BODY,
                row: row @ 1..=3,
            } => {
                let (subject, group) = {
                    let state = self.0.borrow();
                    (state.subject, state.group)
                };
                let jiggle = self.clone();
                let index = row - 1;
                let label = format!("{} ({:.2}–{:.2})", LABELS[index], MIN[index], MAX[index]);
                let initial = format!("{:.2}", self.0.borrow().profiles[subject].tune[group].0[index]);
                g.ask_text(&label, &initial, move |g, input| {
                    if let Some(text) = input {
                        let tune = jiggle.0.borrow().profiles[subject].tune[group];
                        let result = text
                            .trim()
                            .parse::<f32>()
                            .map_err(|_| Error::InvalidArgument("enter a number"))
                            .and_then(|value| tune.edit(index, value))
                            .and_then(|value| jiggle.change(g, subject, group, value));
                        match result {
                            Ok(()) => crate::say(g, "Jiggle setting saved"),
                            Err(error) => crate::say(g, &format!("{error}")),
                        }
                    }
                    Ok(())
                })?;
                menu.close();
            }
            Event::Adjust { page: BODY, right } => {
                if let Some(index) = menu.page().and_then(|page| page.selected().checked_sub(1)).filter(|&i| i < 3) {
                    let (subject, group, tune) = {
                        let state = self.0.borrow();
                        (state.subject, state.group, state.profiles[state.subject].tune[state.group])
                    };
                    let value = tune.0[index] + if right { 0.10 } else { -0.10 };
                    let rounded = libm::roundf(value * 100.0) / 100.0;
                    self.change(g, subject, group, tune.edit(index, rounded)?)?;
                    if let Some(page) = menu.page_mut() {
                        page.set_rows(self.group_page().rows);
                    }
                }
            }
            Event::Selected { page: BODY, row: 4 } => {
                let (subject, group) = {
                    let state = self.0.borrow();
                    (state.subject, state.group)
                };
                if subject != NPC {
                    let player = pose::Actor::from_entity(g.player()?.entity()).ok_or(Error::EntityGone)?;
                    if pose::identify(player, pose::Rigs::default()).counts[group] == 0 {
                        return Err(Error::Refused("this character's current rig has no matching bones"));
                    }
                }
                let before = self.0.borrow().profiles[subject].preview_until[group];
                self.0.borrow_mut().profiles[subject].preview_until[group] = g.now_ms() + 3000;
                if let Err(error) = self.run_if_needed(g) {
                    self.0.borrow_mut().profiles[subject].preview_until[group] = before;
                    return Err(error);
                }
                let previous = pose::passes(subject == NPC);
                g.after(3100, move |g| {
                    if pose::passes(subject == NPC) == previous {
                        crate::say(g, if subject == NPC {
                            "No compatible female NPC rig was drawn in the current scene"
                        } else {
                            "The current scene did not draw a compatible player rig"
                        });
                    }
                    Ok(())
                });
            }
            Event::Selected { page: PRESET, row } => {
                if let Some(&(name, tune)) = PRESETS.get(row) {
                    let (subject, group) = {
                        let state = self.0.borrow();
                        (state.subject, state.group)
                    };
                    self.change(g, subject, group, tune)?;
                    if let Some(page) = menu.page_mut() {
                        page.set_rows(self.preset_page().rows);
                    }
                    crate::say(g, name);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_in_place_animation_drives_the_spring_without_preview() {
        let pose = Some(Vec3::new(0.0, 0.0, 0.52));
        let motion = animation_target(Some(Vec3::new(0.0, 0.0, 0.50)), pose, 0.032);
        assert!(motion.z < -0.02);
        assert_eq!(animation_target(pose, pose, 0.032), Vec3::ZERO);
        assert_eq!(animation_target(Some(Vec3::ZERO), pose, 0.032), Vec3::ZERO);
        let mut spring = Spring::default();
        assert_ne!(spring.step(motion, 0.032, NATURAL, 0), Vec3::ZERO);
        assert_eq!(Spring::default().step(motion, 0.032, OFF, 0), Vec3::ZERO);
    }

    #[test]
    fn spring_moves_bounds_and_returns_to_rest() {
        let mut spring = Spring::default();
        for _ in 0..50 {
            let value = spring.step(Vec3::new(0.0, 0.01, 0.1), 0.016, NATURAL, 0);
            assert!(value.length() <= 0.0341);
        }
        assert!(spring.position.z > 0.01);
        for _ in 0..120 {
            spring.step(Vec3::ZERO, 0.016, NATURAL, 0);
        }
        assert!(spring.position.length() < 0.0001);
        assert_eq!(spring.step(Vec3::UP, 0.016, OFF, 0), Vec3::ZERO);
    }

    #[test]
    fn saved_tuning_rejects_nonfinite_values_and_clamps_ranges() {
        assert_eq!(Tune::parse("7,0.01,9").map(|t| t.0), Some([4.0, 0.25, 2.0]));
        assert!(Tune::parse("NaN,1,1").is_none());
        assert!(Tune::parse("1,1,1,1").is_none());
    }
}
