//! World editor: an example Z-ROX mod for the world state. Time, date, weather, rain and snow on
//! hotkeys, through the game's own clock and weather commands.
//!
//! | Action          | Default  | What it does                                                    |
//! |-----------------|----------|-----------------------------------------------------------------|
//! | `later`         | Ctrl+F1  | Clock 3 hours on (the date rolls over at midnight)              |
//! | `next_weather`  | Ctrl+F2  | Blends over 15 s to the next of the game's named weathers       |
//! | `rain`          | Ctrl+F3  | Rain: held heavy / back to what the weather brings              |
//! | `snow`          | Ctrl+F4  | Snow on the ground: held / back to the weather's                |
//! | `fast_clock`    | Ctrl+F5  | A game hour in 30 real seconds / back to the game's pace        |
//! | `new_year`      | Ctrl+F6  | 31 December, 23:59                                              |
//! | `report`        | Ctrl+F7  | Shows the date, time and weather blend                          |
//! | `fireworks`     | Ctrl+F8  | Three explosions 40 m ahead, a moment apart (no damage)         |
//! | `empty_streets` | Ctrl+F9  | No new traffic or parked cars / the game's own again            |
//! | `lightning`     | Ctrl+F10 | A lightning flash                                               |
//!
//! It shows:
//! * [`Game::advance_clock`], [`Game::set_date`], [`Game::set_minute_length`];
//! * [`Game::blend_weather`], [`Game::weather_state`] and the names in [`zrox::weather`];
//! * [`Game::set_rain_level`], [`Game::set_snow_level`];
//! * [`Game::add_explosion`] and timers;
//! * [`Game::set_traffic_density`], [`Game::set_parked_vehicle_density`];
//! * [`Game::lightning_flash`].

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use core::cell::Cell;

use zrox::{weather, Chord, Date, Game, Key, Mod, Result};

zrox::register!(register);

/// The game's named weathers, in the order `next_weather` steps through them.
const WEATHERS: [(u32, &str); 8] = [
    (weather::SUNNY, "sunny"),
    (weather::CLOUDS, "clouds"),
    (weather::OVERCAST, "overcast"),
    (weather::DRIZZLE, "drizzle"),
    (weather::RAIN, "rain"),
    (weather::THUNDERSTORM, "thunderstorm"),
    (weather::FOG, "fog"),
    (weather::CLEAR, "clear"),
];

fn ctrl(k: Key) -> Chord {
    Chord::new(k).ctrl()
}

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("Time, date, weather, rain and snow on hotkeys");

    m.action("later", ctrl(Key::F1), |g| {
        g.advance_clock(3, 0, 0)?;
        report(g)
    });

    let next = Rc::new(Cell::new(0usize));
    m.action("next_weather", ctrl(Key::F2), move |g| {
        let (hash, name) = WEATHERS[next.get() % WEATHERS.len()];
        next.set(next.get() + 1);
        g.blend_weather(hash, 15.0)?;
        g.notify(&format!("Weather: blending to {name}"))
    });

    let rain = Rc::new(Cell::new(false));
    m.action("rain", ctrl(Key::F3), move |g| {
        rain.set(!rain.get());
        g.set_rain_level(rain.get().then_some(1.0))?;
        g.notify(if rain.get() { "Rain: heavy, held" } else { "Rain: as the weather brings" })
    });

    let snow = Rc::new(Cell::new(false));
    m.action("snow", ctrl(Key::F4), move |g| {
        snow.set(!snow.get());
        g.set_snow_level(snow.get().then_some(0.8))?;
        g.notify(if snow.get() { "Snow: held" } else { "Snow: as the weather brings" })
    });

    let fast = Rc::new(Cell::new(false));
    m.action("fast_clock", ctrl(Key::F5), move |g| {
        fast.set(!fast.get());
        if fast.get() {
            // 30 s per game hour = 500 ms per game minute.
            g.set_minute_length(500)?;
            g.notify("Clock: an hour every 30 seconds")
        } else {
            g.reset_minute_length();
            g.notify("Clock: the game's own pace")
        }
    });

    m.action("new_year", ctrl(Key::F6), |g| {
        let year = g.date().year;
        g.set_date(Date { day: 31, month: 12, year })?;
        g.set_clock(23, 59)?;
        report(g)
    });

    m.action("report", ctrl(Key::F7), report);

    m.action("fireworks", ctrl(Key::F8), |g| {
        let me = g.player()?;
        let at = me.ahead(40.0)?;
        for (i, dx) in [-6.0f32, 0.0, 6.0].into_iter().enumerate() {
            let p = at + zrox::Vec3::new(dx, 0.0, 15.0);
            // Damage 0: a show, nothing gets hurt.
            g.after(400 * i as u64, move |g| g.add_explosion(p, 0, 0.0, true, false, 0.2));
        }
        Ok(())
    });

    let empty = Rc::new(Cell::new(false));
    m.action("empty_streets", ctrl(Key::F9), move |g| {
        empty.set(!empty.get());
        let d = empty.get().then_some(0.0);
        g.set_traffic_density(d)?;
        g.set_parked_vehicle_density(d)?;
        g.notify(if empty.get() { "Streets: no new traffic" } else { "Streets: as the game fills them" })
    });

    m.action("lightning", ctrl(Key::F10), |g| {
        g.lightning_flash();
        Ok(())
    });
}

fn report(g: &Game<'_>) -> Result<()> {
    let d = g.date();
    let (h, m, _) = g.clock_time();
    let w = g.weather_state();
    let name = |hash: u32| {
        g.weather_types()
            .into_iter()
            .find(|&(t, _)| t == hash)
            .map(|(_, n)| n)
            .filter(|n| !n.is_empty())
            .map_or_else(|| format!("{hash:#010x}"), |n| n.into())
    };
    g.notify(&format!(
        "{:02}.{:02}.{} {h:02}:{m:02}, weather {} to {} ({:.0}%)",
        d.day,
        d.month,
        d.year,
        name(w.from),
        name(w.to),
        w.blend * 100.0
    ))
}
