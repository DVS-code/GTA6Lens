//! Loadouts: an example Z-ROX mod for weapons and control actions.
//!
//! | Action    | Default | What it does                                                              |
//! |-----------|---------|---------------------------------------------------------------------------|
//! | `save`    | F5      | Remembers the player's weapons and their ammo (hold Aim to save to the    |
//! |           |         | second slot).                                                             |
//! | `restore` | F6      | Swaps the player's weapons for the saved ones (hold Aim: second slot).    |
//! | `refill`  | F7      | Tops every weapon up to its maximum ammo and fills the clip in hand.       |
//! | `strip`   | F8      | Takes every weapon away.                                                  |
//!
//! It shows:
//! * weapons on a ped ([`zrox::weapons`]): has, ammo, max ammo, set ammo, clip, remove;
//! * the game's control actions ([`zrox::controls`]): "hold Aim" picks the second slot, whatever
//!   the player's bindings or controller;
//! * a [`Game::sequence`](zrox::Game::sequence) that waits for the inventory to empty before
//!   giving the saved weapons back.

#![no_std]

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use zrox::controls;
use zrox::{Game, Key, Mod, Weapon};

/// A saved loadout: each weapon with the rounds carried for it.
type Loadout = Vec<(Weapon, u32)>;

zrox::register!(register);

/// Shows `text` on screen and writes it to the mod's log.
fn say(g: &Game<'_>, text: &str) -> zrox::Result<()> {
    zrox::log!("{text}");
    g.notify(text)
}

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("Save, restore and refill weapon loadouts");
    let slots: Rc<RefCell<[Loadout; 2]>> = Rc::new(RefCell::new([Vec::new(), Vec::new()]));

    let s = slots.clone();
    m.action("save", Key::F5, move |g| {
        let slot = slot(g);
        let me = g.player()?;
        let mut kit = Loadout::new();
        for w in g.weapons() {
            if w.weapon != zrox::weapons::HANDS && me.has_weapon(w.weapon)? {
                kit.push((w.weapon, me.ammo(w.weapon).unwrap_or(0)));
            }
        }
        let n = kit.len();
        s.borrow_mut()[slot] = kit;
        say(g, &format!("Loadout {}: saved {n} weapons", slot + 1))
    });

    let s = slots.clone();
    m.action("restore", Key::F6, move |g| {
        let slot = slot(g);
        let kit = s.borrow()[slot].clone();
        if kit.is_empty() {
            return say(g, &format!("Loadout {} is empty (F5 saves)", slot + 1));
        }
        g.player()?.remove_all_weapons()?;
        let (k1, k2) = (kit.clone(), kit.clone());
        g.sequence("restore loadout")
            .until(3000, |g| g.player().is_ok_and(|p| g.weapons().iter().all(|w| w.weapon == zrox::weapons::HANDS || p.has_weapon(w.weapon) == Ok(false))))
            .then(move |g| {
                let me = g.player()?;
                for &(w, _) in &k1 {
                    me.give_weapon(w, 1)?;
                }
                Ok(())
            })
            .until(3000, move |g| g.player().is_ok_and(|p| k2.iter().all(|&(w, _)| p.has_weapon(w) == Ok(true))))
            .then(move |g| {
                // Ammo stays when weapons go, so set each weapon's rounds to what was saved.
                let me = g.player()?;
                for &(w, ammo) in &kit {
                    if me.ammo_type(w).is_ok_and(|t| t.is_some()) {
                        me.set_ammo(w, ammo)?;
                    }
                }
                say(g, &format!("Loadout {} restored", slot + 1))
            })
            .start();
        Ok(())
    });

    m.action("refill", Key::F7, |g| {
        let me = g.player()?;
        let mut n = 0;
        for w in g.weapons() {
            let w = w.weapon;
            if !me.has_weapon(w)? {
                continue;
            }
            if let (Ok(max), Ok(Some(_))) = (me.max_ammo(w), me.ammo_type(w)) {
                me.set_ammo(w, max)?;
                n += 1;
            }
        }
        if let Some(w) = me.weapon_in_hand()? {
            me.fill_clip(w)?;
        }
        say(g, &format!("Refilled {n} weapons"))
    });

    m.action("strip", Key::F8, |g| {
        let n = g.player()?.remove_all_weapons()?;
        say(g, &format!("Took {n} weapons away"))
    });
}

/// Slot 0, or slot 1 while the player holds Aim.
fn slot(g: &Game<'_>) -> usize {
    controls::pressed(g, controls::AIM) as usize
}
