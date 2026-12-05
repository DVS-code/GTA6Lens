//! Unlimited Carry: an example Z-ROX mod for the weapon slot limit.
//!
//! The game lets the player carry only a few weapons of each kind (two pistols, for example) and
//! refuses more. This mod lifts that limit when the player is in the game, so every weapon given
//! or picked up stays in the inventory.
//!
//! | Action   | Default | What it does                                             |
//! |----------|---------|----------------------------------------------------------|
//! | `toggle` | F10     | Turns the weapon slot limit back on, or off again.        |
//!
//! `[mod] start_unlimited = false` in the mod's settings leaves the limit on at start.
//!
//! It shows [`Player::set_weapon_slot_limit`](zrox::Player::set_weapon_slot_limit), which Z-ROX
//! keeps on the player's ped across deaths and character changes.

#![no_std]

extern crate alloc;

use zrox::{Game, Key, Mod};

zrox::register!(register);

/// Turns the limit on or off and says so on screen.
fn apply(g: &Game<'_>, enabled: bool) -> zrox::Result<()> {
    g.player()?.set_weapon_slot_limit(enabled)?;
    g.notify(if enabled { "Weapon slot limit: on" } else { "Weapon slot limit: off (carry everything)" })
}

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("Carry any number of weapons of a kind");
    let start_unlimited = m.setting_bool("start_unlimited").unwrap_or(true);

    m.on_start(move |g| if start_unlimited { apply(g, false) } else { Ok(()) });

    m.action("toggle", Key::F10, |g| {
        let on = g.player()?.weapon_slot_limit()?;
        apply(g, !on)
    });
}
