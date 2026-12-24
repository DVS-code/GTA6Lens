use alloc::{format, string::String, vec, vec::Vec};
use alloc::rc::Rc;
use core::cell::RefCell;
use zrox::{Error, Flow, Game, Result};
use zrox::menu::{Event, Menu, Page, Row};
use zrox::__private::rt::camera_shake::Shake;

use crate::camera_shake_data::SHAKES;

const EFFECTS: u32 = 421;
const SETTINGS: u32 = 422;
const SETTINGS_KEY: &str = "pref.camera_effects";
const FIRST_SHAKE: usize = 2;

#[derive(Clone, Copy)]
struct Settings {
    effect: u32,
    amount: u8,
    intensity: u8,
    speed: u8,
    duration: u8,
    always_on: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { effect: 0, amount: 0, intensity: 100, speed: 50, duration: 0, always_on: false }
    }
}

impl Settings {
    fn decode(text: &str) -> Self {
        let mut values = text.split(',');
        let effect = values.next().and_then(|value| u32::from_str_radix(value, 16).ok())
            .filter(|&effect| SHAKES.iter().any(|&(hash, _)| hash == effect)).unwrap_or(0);
        let mut percent = |default| values.next().and_then(|value| value.parse::<u8>().ok())
            .map(|value| value.min(100)).unwrap_or(default);
        let amount = percent(0);
        let intensity = percent(100);
        let speed = percent(50);
        let duration = percent(0);
        let always_on = values.next() == Some("1");
        Self { effect, amount, intensity, speed, duration, always_on }
    }

    fn encode(self) -> String {
        format!("{:08x},{},{},{},{},{}", self.effect, self.amount, self.intensity, self.speed,
            self.duration, u8::from(self.always_on))
    }

    fn amplitude(self) -> f32 {
        f32::from(self.amount) * f32::from(self.intensity) / 10_000.0
    }

    fn duration_expired(self, elapsed: u64) -> bool {
        !self.always_on && self.duration != 0 && elapsed >= u64::from(self.duration) * 1000
    }
}

#[derive(Default)]
struct Playback {
    settings: Settings,
    shake: Option<Shake>,
    started_at: u64,
    finished: bool,
}

impl Playback {
    fn restart(&mut self, now: u64) -> Result<()> {
        self.stop();
        let settings = self.settings;
        if settings.effect != 0 && settings.amount != 0 {
            self.shake = Shake::start(settings.effect, settings.amplitude());
            self.started_at = now;
            self.finished = self.shake.is_none();
            if self.finished {
                return Err(Error::Refused("this camera effect is unavailable in the current view"));
            }
        }
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(shake) = self.shake.take() {
            shake.stop();
        }
        self.finished = true;
    }

    fn tick(&mut self, now: u64) -> Result<()> {
        let settings = self.settings;
        let Some(shake) = self.shake.as_mut() else { return Ok(()) };
        if settings.duration_expired(now.saturating_sub(self.started_at)) {
            self.stop();
        } else if !shake.update(settings.speed, settings.amplitude()) {
            self.shake = None;
            self.finished = true;
        }
        if self.finished && settings.always_on {
            self.restart(now)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Effects {
    playback: Rc<RefCell<Playback>>,
    listed: Vec<usize>,
    was_playing: bool,
}

fn step(value: u8, right: bool) -> u8 {
    if right { value.saturating_add(5).min(100) } else { value.saturating_sub(5) }
}

impl Effects {
    pub fn starter(&self) -> impl Fn(&Game<'_>) + use<> {
        let playback = self.playback.clone();
        move |g| {
            Self::load_into(&playback, g);
            let playback = playback.clone();
            g.every(25, move |g| {
                if let Err(error) = playback.borrow_mut().tick(g.now_ms()) {
                    zrox::log!("camera effects: {error}");
                }
                Ok(Flow::Continue)
            });
        }
    }

    pub fn cleanup(&self) -> impl Fn() + use<> {
        let playback = self.playback.clone();
        move || playback.borrow_mut().stop()
    }

    fn load_into(playback: &RefCell<Playback>, g: &Game<'_>) {
        let mut state = playback.borrow_mut();
        state.settings = g.store().get(SETTINGS_KEY).as_deref().map(Settings::decode).unwrap_or_default();
        if let Err(error) = state.restart(g.now_ms()) {
            zrox::log!("camera effects: {error}");
        }
    }

    pub fn load(&self, g: &Game<'_>) {
        Self::load_into(&self.playback, g);
    }

    pub fn detail(&self) -> &'static str {
        let playback = self.playback.borrow();
        if playback.shake.is_none() { return "Off"; }
        SHAKES.iter().find(|&&(hash, _)| hash == playback.settings.effect)
            .map_or("On", |&(_, label)| label)
    }

    pub fn page(&mut self, query: &str) -> Page {
        self.listed.clear();
        let playback = self.playback.borrow();
        let query = query.trim().to_ascii_lowercase();
        let mut rows = vec![
            Row::submenu("Effect Settings"),
            Row::action("Stop Effect").detail(self.detail()),
        ];
        for (index, &(hash, label)) in SHAKES.iter().enumerate() {
            if !query.is_empty() && !label.to_ascii_lowercase().contains(&query) { continue; }
            self.listed.push(index);
            let amount = if playback.settings.effect == hash { playback.settings.amount } else { 0 };
            let playing = amount > 0 && playback.shake.is_some();
            let detail = if playing { format!("{amount}% · Active") } else { format!("{amount}%") };
            rows.push(Row::action(label).detail(detail).with_slider(amount)
                .description("D-pad Left / Right adjusts this effect. Select to play it again."));
        }
        Page::new(EFFECTS, "Effects", rows).with_search()
    }

    fn settings_page(&self) -> Page {
        let settings = self.playback.borrow().settings;
        let duration = if settings.always_on {
            Row::action("Duration Limit").detail("Always On").description("Turn off Always On to set a time limit.")
        } else {
            let value = if settings.duration == 0 { "Game's Duration".into() } else { format!("{} s", settings.duration) };
            Row::action("Duration Limit").detail(value).with_slider(settings.duration)
                .description("D-pad Left / Right sets the longest each play can last, up to 100 seconds.")
        };
        Page::new(SETTINGS, "Effect Settings", vec![
            Row::action("Intensity").detail(format!("{}%", settings.intensity)).with_slider(settings.intensity)
                .description("D-pad Left / Right scales the motion of the selected effect."),
            Row::action("Playback Speed").detail(format!("{}%", settings.speed)).with_slider(settings.speed)
                .description("D-pad Left / Right adjusts playback. 50% is original speed. 0% holds the motion."),
            duration,
            Row::toggle("Always On", settings.always_on)
                .description("Keeps the selected motion running until you stop or change it."),
        ])
    }

    pub fn refresh(&mut self, menu: &mut Menu) {
        let playing = self.playback.borrow().shake.is_some();
        if self.was_playing == playing { return; }
        self.was_playing = playing;
        if let Some(page) = menu.open_page_mut(EFFECTS) {
            let query = page.search.clone().unwrap_or_default();
            page.set_rows(self.page(&query).rows);
        }
    }

    pub fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
        let Some(page) = menu.page() else { return Ok(false) };
        let page_id = page.id;
        let mut row = page.selected();
        let mut direction = None;
        match event {
            Event::Search { page: EFFECTS, text } => {
                let rows = self.page(text).rows;
                if let Some(page) = menu.page_mut() { page.set_rows(rows); }
                return Ok(true);
            }
            Event::Selected { page: EFFECTS, row: 0 } => {
                menu.push(self.settings_page());
                return Ok(true);
            }
            Event::Selected { page: EFFECTS, row: selected } => row = *selected,
            Event::Adjust { page: EFFECTS | SETTINGS, right } => direction = Some(*right),
            Event::Toggled { page: SETTINGS, row: 3, .. } => row = 3,
            _ => return Ok(false),
        }

        let mut playback = self.playback.borrow_mut();
        let previous = playback.settings;
        let mut settings = previous;
        if page_id == EFFECTS {
            if row == 1 && direction.is_none() {
                settings.effect = 0;
                settings.amount = 0;
            } else {
                let Some(&index) = row.checked_sub(FIRST_SHAKE).and_then(|index| self.listed.get(index)) else { return Ok(true) };
                settings.effect = SHAKES[index].0;
                let current = if settings.effect == previous.effect { previous.amount } else { 0 };
                settings.amount = direction.map_or_else(|| if current == 0 { 35 } else { current }, |right| step(current, right));
            }
        } else if let Some(right) = direction {
            match row {
                0 => settings.intensity = step(settings.intensity, right),
                1 => settings.speed = step(settings.speed, right),
                2 if !settings.always_on => settings.duration = step(settings.duration, right),
                _ => return Ok(true),
            }
        } else if let Event::Toggled { on, .. } = event {
            settings.always_on = *on;
        }

        playback.settings = settings;
        let restart = previous.effect != settings.effect || settings.amount == 0
            || (page_id == EFFECTS && (direction.is_none() || playback.shake.is_none()))
            || (!previous.always_on && settings.always_on && playback.shake.is_none());
        if restart {
            if let Err(error) = playback.restart(g.now_ms()) {
                playback.settings = previous;
                let _ = playback.restart(g.now_ms());
                return Err(error);
            }
        }
        g.store().set(SETTINGS_KEY, settings.encode())?;
        drop(playback);
        if let Some(page) = menu.page_mut() {
            let rows = if page_id == EFFECTS {
                self.page(page.search.as_deref().unwrap_or("")).rows
            } else {
                self.settings_page().rows
            };
            page.set_rows(rows);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_on_overrides_the_limit_and_saves_the_configured_duration() {
        let settings = Settings { duration: 10, always_on: true, ..Settings::default() };
        let mut restored = Settings::decode(&settings.encode());
        assert!(!restored.duration_expired(u64::MAX));
        restored.always_on = false;
        assert!(!restored.duration_expired(9_999));
        assert!(restored.duration_expired(10_000));
    }
}
