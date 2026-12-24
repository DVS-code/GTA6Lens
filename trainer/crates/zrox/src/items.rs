//! Inventory items: any item the game defines (consumables like coffee or body armour, ammo,
//! collectables, ...), counted, given and taken by the definition's hash.
//!
//! ```ignore
//! let me = g.player()?;
//! me.give_item(Item::BODY_ARMOR, 1)?;           // in the inventory a moment later
//! let n = me.item_count(Item::BODY_ARMOR)?;
//! for (item, count) in me.items()? { zrox::log!("{:?} x{count}", g.item_info(item)); }
//! ```
//!
//! Giving and taking go through the inventory's own transactions, the way pickups add items, so
//! they land on a later frame: read the count back from a timer, not in the same call. Weapons are
//! items too, but give them with [`Player::give_weapon`](crate::Player::give_weapon) (which also
//! sets their ammo); [`Ped::remove_item`] takes a weapon away like any item.
//!
//! The game uses an item (eating, putting on armour) only when the player does so from the
//! inventory; no way to use one on the player's behalf is known yet.

use alloc::string::String;
use alloc::vec::Vec;

use zrox_rt::engine;
use zrox_rt::layout::game as g;

use crate::{Error, Game, Ped, Result};

/// An item definition, by the hash the game names it with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Item(u32);

impl Item {
    /// "Body Armor", a consumable the player puts on from the inventory.
    pub const BODY_ARMOR: Item = Item(g::ITEM_BODY_ARMOR);
    /// Cash currency (`CURRENCY_CASH`, `joaat("CURRENCY_CASH")`), stored in the player's inventory.
    pub const CURRENCY_CASH: Item = Item(0x7C40_7083);

    pub const fn from_hash(hash: u32) -> Self {
        Self(hash)
    }
    pub const fn hash(self) -> u32 {
        self.0
    }
}

/// What the game says about an item definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemInfo {
    pub item: Item,
    /// The item's kind (a hash; consumables like coffee and body armour share one).
    pub kind: u32,
    /// Whether it is a weapon.
    pub is_weapon: bool,
    /// The name the game shows, if it has one.
    pub name: Option<String>,
    /// The text label of that name (the item's own hash when the definition names no label).
    pub label: u32,
}

/// A currency amount one of the game's inventories holds (see [`Game::currency_balances`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Balance {
    /// The inventory's id, as the game's saves name it (`0xC0000002`, ...).
    pub inventory: u32,
    pub item: Item,
    pub amount: u32,
    /// Whether it is the player's own inventory (cash there is the wallet).
    pub players: bool,
    /// The currency's name, if the game's text has one.
    pub name: Option<String>,
}

/// The most of one item given or taken in one call.
pub const MAX_COUNT: u32 = 10_000;
/// The most cash added in one [`Ped::give_cash`] call.
pub const MAX_CASH_AMOUNT: u32 = 10_000_000;

impl Game<'_> {
    /// The name the game shows for any item hash (vehicle parts included), if its text is loaded:
    /// the text of the label its definition names, else of the hash itself.
    pub fn item_display_name(&self, hash: u32) -> Option<String> {
        let label = engine::item_label(hash);
        self.text(label).or_else(|| if label != hash { self.text(hash) } else { None })
    }

    /// The game's other currencies: every item definition of the same kind as cash, cash itself
    /// left out (empty if cash isn't defined yet).
    pub fn currencies(&self) -> Vec<ItemInfo> {
        let Some((kind, _)) = engine::item_def(Item::CURRENCY_CASH.0) else { return Vec::new() };
        engine::item_defs_of_kind(kind)
            .into_iter()
            .filter(|&(hash, _)| hash != Item::CURRENCY_CASH.0)
            .map(|(hash, label)| ItemInfo {
                item: Item(hash),
                kind,
                is_weapon: false,
                name: self.text(label),
                label,
            })
            .collect()
    }

    /// Every currency entry (items of cash's kind, cash included) in every inventory the game
    /// holds now: the characters' own, shared ones and stashes, in the order the game lists them.
    pub fn currency_balances(&self) -> Vec<Balance> {
        let Some((kind, _)) = engine::item_def(Item::CURRENCY_CASH.0) else { return Vec::new() };
        let player = engine::local_ped();
        // SAFETY: the local ped, when there is one, is live this frame.
        let own = if player == 0 { 0 } else { unsafe { engine::inventory(player) } };
        let mut out = Vec::new();
        for id in engine::inventory_ids() {
            let inv = engine::inventory_by_id(id);
            if inv == 0 {
                continue;
            }
            // SAFETY: an inventory the game's manager returned this frame.
            for hash in unsafe { engine::item_hashes(inv) } {
                if engine::item_def(hash).is_some_and(|(k, _)| k == kind) {
                    out.push(Balance {
                        inventory: id,
                        item: Item(hash),
                        // SAFETY: as above.
                        amount: unsafe { engine::item_count(inv, hash) },
                        players: inv == own,
                        name: self.text(engine::item_label(hash)),
                    });
                }
            }
        }
        out
    }

    /// How much of `item` inventory `id` holds; `NotFound` if the game has no such inventory now.
    pub fn inventory_item_count(&self, id: u32, item: Item) -> Result<u32> {
        match engine::inventory_by_id(id) {
            0 => Err(Error::NotFound),
            // SAFETY: an inventory the game's manager returned this frame.
            inv => Ok(unsafe { engine::item_count(inv, item.0) }),
        }
    }

    /// Adds `amount` of a currency to inventory `id` in one transaction (a moment later).
    pub fn give_to_inventory(&self, id: u32, item: Item, amount: u32) -> Result<()> {
        if amount == 0 || amount > MAX_CASH_AMOUNT {
            return Err(Error::InvalidArgument("an amount from 1 to 10000000"));
        }
        let (kind, _) = engine::item_def(item.0).ok_or(Error::NotFound)?;
        let (cash, _) = engine::item_def(Item::CURRENCY_CASH.0).ok_or(Error::NotFound)?;
        if kind != cash {
            return Err(Error::InvalidArgument("not a currency"));
        }
        let inv = engine::inventory_by_id(id);
        if inv == 0 {
            return Err(Error::NotFound);
        }
        // SAFETY: an inventory the game's manager returned this frame, and a defined currency.
        if unsafe { engine::give_items(inv, item.0, amount) } {
            Ok(())
        } else {
            Err(Error::Refused("the account didn't accept the money"))
        }
    }

    /// Takes up to `amount` of an item from inventory `id` (a moment later).
    pub fn take_from_inventory(&self, id: u32, item: Item, amount: u32) -> Result<()> {
        if amount == 0 || amount > MAX_CASH_AMOUNT {
            return Err(Error::InvalidArgument("an amount from 1 to 10000000"));
        }
        let inv = engine::inventory_by_id(id);
        if inv == 0 {
            return Err(Error::NotFound);
        }
        // SAFETY: as above.
        let have = unsafe { engine::item_count(inv, item.0) };
        if have == 0 || unsafe { engine::take_items(inv, item.0, amount.min(have)) } {
            Ok(())
        } else {
            Err(Error::Refused("the account declined the withdrawal"))
        }
    }

    /// The definition of `item`, `None` if the game has no such item.
    pub fn item_info(&self, item: Item) -> Option<ItemInfo> {
        let (kind, label) = engine::item_def(item.0)?;
        Some(ItemInfo {
            item,
            kind,
            is_weapon: kind == g::ITEM_TYPE_WEAPON,
            name: self.text(label),
            label,
        })
    }
}

impl Ped<'_> {
    fn inventory(&self) -> Result<usize> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        match unsafe { engine::inventory(ped) } {
            0 => Err(Error::NoInventory),
            inv => Ok(inv),
        }
    }

    /// How many of `item` the ped carries.
    pub fn item_count(&self, item: Item) -> Result<u32> {
        let inv = self.inventory()?;
        // SAFETY: a live ped's inventory.
        Ok(unsafe { engine::item_count(inv, item.0) })
    }

    /// Every item the ped carries, with how many.
    pub fn items(&self) -> Result<Vec<(Item, u32)>> {
        let inv = self.inventory()?;
        // SAFETY: a live ped's inventory.
        unsafe { Ok(engine::item_hashes(inv).into_iter().map(|h| (Item(h), engine::item_count(inv, h))).collect()) }
    }

    /// Adds `count` of `item` to the ped's inventory (a moment later). The inventory refuses an
    /// item none of its containers takes: consumables such as body armour need the bag the player
    /// gets during the story. Not for weapons: use `give_weapon`.
    pub fn give_item(&self, item: Item, count: u32) -> Result<()> {
        if count == 0 || count > MAX_COUNT {
            return Err(Error::InvalidArgument("a count from 1 to 10000"));
        }
        let (kind, _) = engine::item_def(item.0).ok_or(Error::NotFound)?;
        if kind == g::ITEM_TYPE_WEAPON {
            return Err(Error::InvalidArgument("a weapon: use give_weapon"));
        }
        let inv = self.inventory()?;
        // SAFETY: a live ped's inventory and an item the game defines.
        if unsafe { engine::give_items(inv, item.0, count) } {
            Ok(())
        } else {
            Err(Error::Refused("the inventory has no place for the item (e.g. no bag that takes consumables yet)"))
        }
    }

    /// Takes up to `count` of `item` from the ped (a moment later). Returns how many it had.
    pub fn remove_item(&self, item: Item, count: u32) -> Result<u32> {
        if count == 0 || count > MAX_COUNT {
            return Err(Error::InvalidArgument("a count from 1 to 10000"));
        }
        let inv = self.inventory()?;
        // SAFETY: a live ped's inventory.
        let have = unsafe { engine::item_count(inv, item.0) };
        if have == 0 {
            return Ok(0);
        }
        // SAFETY: as above.
        if unsafe { engine::take_items(inv, item.0, count.min(have)) } {
            Ok(have)
        } else {
            Err(Error::Refused("the inventory refused to give the item up"))
        }
    }

    /// Gives or takes `item` so the ped ends up with `count` (a moment later).
    pub fn set_item_count(&self, item: Item, count: u32) -> Result<()> {
        let have = self.item_count(item)?;
        match count.cmp(&have) {
            core::cmp::Ordering::Greater => self.give_item(item, count - have),
            core::cmp::Ordering::Less => self.remove_item(item, have - count).map(|_| ()),
            core::cmp::Ordering::Equal => Ok(()),
        }
    }

    /// Adds `amount` of a currency (any item of cash's kind, see [`Game::currencies`]) to the ped's
    /// inventory, in one transaction (a moment later).
    pub fn give_currency(&self, item: Item, amount: u32) -> Result<()> {
        if amount == 0 || amount > MAX_CASH_AMOUNT {
            return Err(Error::InvalidArgument("an amount from 1 to 10000000"));
        }
        let (kind, _) = engine::item_def(item.0).ok_or(Error::NotFound)?;
        let (cash, _) = engine::item_def(Item::CURRENCY_CASH.0).ok_or(Error::NotFound)?;
        if kind != cash {
            return Err(Error::InvalidArgument("not a currency"));
        }
        let inv = self.inventory()?;
        // SAFETY: a live ped's inventory and a currency the game defines.
        if unsafe { engine::give_items(inv, item.0, amount) } {
            Ok(())
        } else {
            Err(Error::Refused("the account didn't accept the money"))
        }
    }

    /// Takes up to `amount` of a currency from the ped's inventory (a moment later).
    pub fn take_currency(&self, item: Item, amount: u32) -> Result<()> {
        if amount == 0 || amount > MAX_CASH_AMOUNT {
            return Err(Error::InvalidArgument("an amount from 1 to 10000000"));
        }
        let inv = self.inventory()?;
        // SAFETY: a live ped's inventory.
        let have = unsafe { engine::item_count(inv, item.0) };
        if have == 0 || unsafe { engine::take_items(inv, item.0, amount.min(have)) } {
            Ok(())
        } else {
            Err(Error::Refused("the account declined the withdrawal"))
        }
    }

    /// Puts `count` body armour items in the ped's inventory: the player puts one on from the
    /// inventory (Z-ROX can't use an item on their behalf yet). Refused while the player has no
    /// container for consumables (early in the story).
    pub fn give_armour(&self, count: u32) -> Result<()> {
        self.give_item(Item::BODY_ARMOR, count)
    }

    /// How much cash (`CURRENCY_CASH`) the ped carries in their inventory.
    pub fn cash(&self) -> Result<u32> {
        self.item_count(Item::CURRENCY_CASH)
    }

    /// Adds `amount` cash (`CURRENCY_CASH`) to the ped's inventory (lands on a later frame and
    /// updates the HUD balance).
    pub fn give_cash(&self, amount: u32) -> Result<()> {
        if amount == 0 || amount > MAX_CASH_AMOUNT {
            return Err(Error::InvalidArgument("a cash amount from 1 to 10000000"));
        }
        engine::item_def(Item::CURRENCY_CASH.0).ok_or(Error::NotFound)?;
        let inv = self.inventory()?;
        // SAFETY: a live ped's inventory and the verified `CURRENCY_CASH` item definition.
        if unsafe { engine::give_items(inv, Item::CURRENCY_CASH.0, amount) } {
            Ok(())
        } else {
            Err(Error::Refused("the wallet couldn't accept more cash"))
        }
    }

    /// Requests a withdrawal from the inventory cash balance. The game commits it a moment later.
    pub fn take_cash(&self, amount: u32) -> Result<()> {
        if amount == 0 || amount > MAX_CASH_AMOUNT {
            return Err(Error::InvalidArgument("a cash amount from 1 to 10000000"));
        }
        let inv = self.inventory()?;
        let item = Item::CURRENCY_CASH.0;
        // SAFETY: a live ped's inventory and its existing currency item.
        let have = unsafe { engine::item_count(inv, item) };
        if have == 0 || unsafe { engine::take_items(inv, item, amount.min(have)) } {
            Ok(())
        } else {
            Err(Error::Refused("the inventory declined the cash withdrawal"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_by_hash() {
        assert_eq!(Item::BODY_ARMOR.hash(), 0xA4D3_299C);
        assert_eq!(Item::CURRENCY_CASH.hash(), zrox_rt::hash::joaat("CURRENCY_CASH"));
        assert_eq!(Item::from_hash(5), Item(5));
    }
}
