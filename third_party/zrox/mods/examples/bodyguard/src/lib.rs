//! Bodyguard: an example Z-ROX mod built on the game's AI tasks and relationship groups.
//!
//! | Action             | Default  | What it does                                                    |
//! |--------------------|----------|-----------------------------------------------------------------|
//! | `call_bodyguard`   | PageDown | Spawns a bodyguard (up to four) next to the player, armed.      |
//! | `dismiss_bodyguards` | Delete | Sends the bodyguards off (they wander away) and forgets them.   |
//! | `bodyguards_attack` | End     | The bodyguards attack the person nearest to the player.         |
//!
//! Bodyguards join the player's relationship group, so the game's AI treats them as the player's
//! companions: they don't attack the player and they take on the player's enemies. A squad keeps
//! them in a wedge behind the player on foot, gets them into the player's vehicle (as passengers)
//! and out again, and has them fight back when the player is hurt.
//!
//! Loaded with hot reload (`docs/hot-reload.md`), the bodyguards of a replaced copy are removed
//! (`Mod::on_unload`), so a new build starts without a squad nobody controls any more.
//!
//! Settings (`[mod]` in zrox.toml):
//! * `model`: the ped model (64-bit model hash). Default: the model of the nearest ped, else the
//!   player's own.
//! * `weapon`: the weapon to give them, by the name the game shows (`"AdB PD-90"`) or by 32-bit
//!   hash. Default: the first pistol the game lists.

#![no_std]

extern crate alloc;

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use zrox::{Error, Formation, Gait, Game, Key, Mod, Model, RelationshipGroup, Result, ScriptHandle, TaskId, Weapon};

/// How many bodyguards at most.
const MAX_GUARDS: usize = 4;
/// Distance between neighbours in the formation.
const SPACING_M: f32 = 2.0;
/// How far around the player they look for attackers when the player is hurt.
const DEFEND_RADIUS_M: f32 = 40.0;
/// Rounds of ammunition each one gets.
const AMMO: u32 = 250;

#[derive(Default)]
struct Guards {
    peds: Vec<ScriptHandle>,
    squad: Option<TaskId>,
}

zrox::register!(register);

fn register(m: &mut Mod) {
    let model = m.setting("model").and_then(parse_hex).map(Model::from_hash);
    let weapon = m.setting("weapon").map(alloc::string::String::from);
    let guards: Rc<RefCell<Guards>> = Rc::new(RefCell::new(Guards::default()));

    let mine = guards.clone();
    m.action("call_bodyguard", Key::PageDown, move |g| {
        let mut gs = mine.borrow_mut();
        gs.peds.retain(|&h| g.ped_from_handle(h).is_some_and(|p| p.is_alive()));
        if gs.peds.len() >= MAX_GUARDS {
            return g.notify("You have all the bodyguards you can have.");
        }
        let me = g.player()?;
        let model = match model {
            Some(m) => m,
            None => g
                .peds_near(me.position()?, 60.0)
                .first()
                .map_or_else(|| me.model(), |p| p.model())?,
        };
        // Retried by Z-ROX while the model streams in.
        let guard = g.spawn_ped(model, me.ahead(2.5)?, me.heading()?)?;
        guard.set_relationship_group(RelationshipGroup::PLAYER)?;
        if let Some(w) = pick_weapon(g, weapon.as_deref()) {
            g.give_weapon(&guard, w, AMMO)?;
        }
        gs.peds.push(guard.handle()?);
        restart_squad(g, &mut gs)?;
        g.notify(&alloc::format!("Bodyguard {} reporting.", gs.peds.len()))
    });

    let mine = guards.clone();
    m.action("dismiss_bodyguards", Key::Delete, move |g| {
        let mut gs = mine.borrow_mut();
        if let Some(id) = gs.squad.take() {
            g.cancel(id);
        }
        for h in gs.peds.drain(..) {
            if let Some(p) = g.ped_from_handle(h) {
                p.clear_tasks()?;
                p.wander()?;
            }
        }
        g.notify("Bodyguards dismissed.")
    });

    let mine = guards.clone();
    m.action("bodyguards_attack", Key::End, move |g| {
        let gs = mine.borrow();
        let me = g.player()?;
        let target = g
            .peds_near(me.position()?, 50.0)
            .into_iter()
            .find(|p| p.handle().is_ok_and(|h| !gs.peds.contains(&h)))
            .ok_or(Error::NotFound)?;
        for &h in &gs.peds {
            if let Some(p) = g.ped_from_handle(h) {
                p.fight(&target)?;
            }
        }
        // The squad picks them up again once the fight is over.
        Ok(())
    });

    // Hot reload replaced this copy: the bodyguards go with it.
    let mine = guards;
    m.on_unload(move |g| {
        let mut gs = mine.borrow_mut();
        if let Some(id) = gs.squad.take() {
            g.cancel(id);
        }
        for h in gs.peds.drain(..) {
            if let Some(p) = g.ped_from_handle(h) {
                let _ = p.entity().delete();
            }
        }
        Ok(())
    });
}

/// (Re)starts the squad with the current bodyguards.
fn restart_squad(g: &Game, gs: &mut Guards) -> Result<()> {
    if let Some(id) = gs.squad.take() {
        g.cancel(id);
    }
    let me = g.player()?;
    let mut squad = g
        .squad(&me)?
        .formation(Formation::Wedge, SPACING_M)
        .gait(Gait::Run)
        .defend(DEFEND_RADIUS_M);
    for &h in &gs.peds {
        if let Some(p) = g.ped_from_handle(h) {
            squad = squad.member(&p)?;
        }
    }
    gs.squad = Some(squad.start());
    Ok(())
}

fn pick_weapon(g: &Game, wanted: Option<&str>) -> Option<Weapon> {
    let list = g.weapons();
    match wanted {
        Some(w) => parse_hex(w)
            .map(|h| Weapon::from_hash(h as u32))
            .or_else(|| list.iter().find(|m| m.name.eq_ignore_ascii_case(w.trim())).map(|m| m.weapon)),
        None => list
            .iter()
            .find(|m| m.group.to_ascii_lowercase().contains("pistol"))
            .or(list.first())
            .map(|m| m.weapon),
    }
}

fn parse_hex(v: &str) -> Option<u64> {
    let v = v.trim();
    match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(&h.replace('_', ""), 16).ok(),
        None => v.parse().ok(),
    }
}
