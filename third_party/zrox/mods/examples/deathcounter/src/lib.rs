//! Death counter: an example Z-ROX mod built on game events.
//!
//! Counts how often the player died and how many people died within 60 m of the player, keeps both
//! (and the highest wanted level reached) in the mod's store between sessions, and shows the count
//! when it changes. Press End to show the totals.
//!
//! For other mods it sends the event `deathcounter.died` (the new total) on every death, and
//! exports `deaths` (-> player deaths, deaths seen nearby, highest wanted level). With the console
//! mod installed, `deaths` and `deaths_reset` are commands.
//!
//! It shows [`Mod::on_game_event`] ([`GameEvent::PlayerDied`], [`GameEvent::WantedLevelChanged`]),
//! [`Game::emit`](zrox::Game::emit), [`Mod::export`], and a timer that compares people's state.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use zrox::{Args, Flow, Game, GameEvent, Key, Mod, Result};

/// People this close count.
const NEARBY_M: f32 = 60.0;

zrox::register!(register);

fn count(g: &Game, key: &str) -> i64 {
    g.store().get_i64(key).unwrap_or(0)
}

fn add(g: &Game, key: &str) -> Result<i64> {
    let n = count(g, key) + 1;
    g.store().set(key, n)?;
    Ok(n)
}

fn totals(g: &Game) -> Args {
    Args::new().with(count(g, "player_deaths")).with(count(g, "nearby_deaths")).with(count(g, "max_wanted"))
}

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("Counts deaths, from game events");
    m.on_game_event(|g, e| {
        match e {
            GameEvent::PlayerDied => {
                let n = add(g, "player_deaths")?;
                g.emit("deathcounter.died", Args::new().with(n))?;
                g.help_text(&format!("Deaths: {n}"), 4000)?;
            }
            GameEvent::WantedLevelChanged { to, .. } if i64::from(*to) > count(g, "max_wanted") => {
                g.store().set("max_wanted", *to)?;
            }
            _ => {}
        }
        Ok(())
    });

    // People dying nearby: who was alive last time and is dead now. (Their entities linger a while
    // after death, so each is counted once.)
    let alive: Rc<RefCell<Vec<(usize, u32)>>> = Rc::new(RefCell::new(Vec::new()));
    m.on_start(move |g| {
        let alive = alive.clone();
        g.every(1000, move |g| {
            let me = g.player()?.entity().address();
            let mut now_alive = Vec::new();
            let mut died = 0;
            for p in g.nearby_peds(NEARBY_M)? {
                let id = (p.entity().address(), p.entity().slot());
                if id.0 == me {
                    continue;
                }
                match p.death_state() {
                    Ok(s) if s.is_dead() => died += alive.borrow().contains(&id) as i64,
                    Ok(_) => now_alive.push(id),
                    Err(_) => {}
                }
            }
            *alive.borrow_mut() = now_alive;
            if died > 0 {
                let n = count(g, "nearby_deaths") + died;
                g.store().set("nearby_deaths", n)?;
                g.notify(&format!("{n} died nearby so far"))?;
            }
            Ok(Flow::Continue)
        });
        Ok(())
    });

    m.action("show_deaths", Key::End, |g| {
        let t = totals(g);
        g.help_text(&format!("You died {} times; {} people died near you; most wanted: {} stars", t.int(0).unwrap_or(0), t.int(1).unwrap_or(0), t.int(2).unwrap_or(0)), 5000)
    });
    m.export("deaths", "-> player deaths, deaths seen nearby, highest wanted level", |g, _| Ok(totals(g)));
    m.command("deaths", "the totals", |g, _| Ok(totals(g)));
    m.command("deaths_reset", "start counting from zero", |g, _| {
        for k in ["player_deaths", "nearby_deaths", "max_wanted"] {
            g.store().remove(k);
        }
        Ok(Args::new().with("reset"))
    });
}
