//! Stopwatch: an example Z-ROX mod for timers, step sequences and game commands.
//!
//! | Action      | Default | What it does                                                          |
//! |-------------|---------|-----------------------------------------------------------------------|
//! | `countdown` | F3      | "3, 2, 1, go!", then times a run: every second it shows the time and   |
//! |             |         | how far the player is from the start; stops after 60 s or when the     |
//! |             |         | player gets into a vehicle. Press again to stop it early.              |
//!
//! It shows:
//! * [`Game::sequence`](zrox::Game::sequence): steps with waits and a wait-until;
//! * [`Game::every`](zrox::Game::every) and [`Game::cancel`](zrox::Game::cancel);
//! * [`zrox::commands`]: the game's own timer and position commands;
//! * [`Mod::on_start`] and mod metadata.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use core::cell::Cell;

use zrox::commands as cmd;
use zrox::{Flow, Game, Key, Mod, TaskId, Vec3};

/// The longest run.
const LIMIT_S: u32 = 60;

zrox::register!(register);

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("A countdown and a stopwatch");
    m.on_start(|g| {
        let (h, min) = cmd::clock(g);
        zrox::log!("stopwatch ready; the game clock reads {h:02}:{min:02}");
        Ok(())
    });

    let running: Rc<Cell<Option<TaskId>>> = Rc::new(Cell::new(None));
    m.action("countdown", Key::F3, move |g| {
        if let Some(id) = running.take() {
            g.cancel(id);
            return g.notify("Stopwatch stopped");
        }
        let slot = running.clone();
        let id = g
            .sequence("countdown")
            .then(|g| g.notify("3"))
            .wait(1000)
            .then(|g| g.notify("2"))
            .wait(1000)
            .then(|g| g.notify("1"))
            .wait(1000)
            .then(move |g| {
                g.notify("Go!")?;
                slot.set(Some(start_run(g, slot.clone())?));
                Ok(())
            })
            .start();
        running.set(Some(id));
        g.notify("Get ready")
    });
}

/// Starts timing: returns the repeating task.
fn start_run(g: &Game<'_>, running: Rc<Cell<Option<TaskId>>>) -> zrox::Result<TaskId> {
    let me = cmd::player_ped(g);
    let from = cmd::entity_coords(g, me);
    let t0 = cmd::game_timer(g);
    Ok(g.every(1000, move |g| {
        let s = cmd::game_timer(g).wrapping_sub(t0) / 1000;
        let here = cmd::entity_coords(g, cmd::player_ped(g));
        let d = if here == Vec3::ZERO { 0.0 } else { cmd::distance(g, from, here) };
        let in_vehicle = g.player()?.vehicle()?.is_some();
        if s >= LIMIT_S || in_vehicle {
            running.set(None);
            g.notify(&format!("Time: {s} s, {d:.0} m from the start"))?;
            return Ok(Flow::Stop);
        }
        g.notify(&format!("{s} s  {d:.0} m"))?;
        Ok(Flow::Continue)
    }))
}
