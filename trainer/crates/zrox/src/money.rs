//! Money accounts: the cash the player carries and the accounts the story opens (Checking, Family
//! Savings and the DacityCoin ($DCTY) account).
//!
//! ```ignore
//! let checking = g.account(AccountKind::Checking)?;
//! zrox::log!("{} holds {}", checking.kind.name(), checking.balance);
//! let paid = g.pay_into(AccountKind::Checking, 1_000)?;   // lands a moment later
//! ```
//!
//! The game keeps each account as a row in an inventory (`bank_checking` and `bank_savings` in
//! Lucia's, which both characters share; a wallet, `currency_container_wallet`, per character), with
//! boxes under the row and stacks of `currency_cash` in the boxes. An account is found by what its
//! row is (its item, or for the DacityCoin account its name in the game's text), never by its
//! balance, so money only ever goes where it is meant to.
//!
//! Paying in asks the game where the money would go inside each of its containers (the way its own
//! scripts pay into an account), keeps only what lands under the account's row, and adds it in one
//! inventory transaction. The game decides how much each box takes, so an account never goes over its
//! room: what doesn't fit isn't paid in, and [`Game::pay_into`] says how much was.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use zrox_rt::engine::{self, InvRow, Placement};
use zrox_rt::layout::game as g;

use crate::{Error, Game, Item, Result};

/// The checking account's row (`joaat("bank_checking")`), BuckMe in the game's phone.
pub const BANK_CHECKING: u32 = 0x33D9_3B8C;
/// The Family Savings account's row (`joaat("bank_savings")`).
pub const BANK_SAVINGS: u32 = 0x3CC1_25DE;
/// A character's wallet (`joaat("currency_container_wallet")`).
pub const CASH_WALLET: u32 = 0x7B78_A969;
/// The row that holds bank deposits waiting for room in checking (not an account of its own).
const PENDING_DEPOSITS: u32 = 0x7215_1AC3;
/// The items the game counts as money (`is_money_item`): cash and two other currencies.
const MONEY_ITEMS: [u32; 3] = [0x7C40_7083, 0xD29E_0E2B, 0x0474_4B07];
/// The most stacks of money one withdrawal takes from. The game's own payments touch a few stacks
/// (an account has a few boxes); taking from hundreds at once (an account an editor filled past its
/// boxes) crashed the game, so larger withdrawals go in steps, each after the last has landed.
pub const STACKS_PER_STEP: usize = 4;
/// The containers the game's own money total adds up (`money_total`; which is which isn't known),
/// listed in the log with the items their paths go through.
const GAME_MONEY_CONTAINERS: [u32; 5] = [0x545A_A73A, 0x3CC9_BCDC, 0xA176_8710, 0x96F2_DE61, 0x0606_76CB];

/// One of the four kinds of money account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountKind {
    /// The cash the character carries (their wallet).
    Cash,
    /// The checking account (BuckMe).
    Checking,
    /// The Family Savings account.
    Savings,
    /// The DacityCoin ($DCTY) account.
    DacityCoin,
}

impl AccountKind {
    pub const ALL: [AccountKind; 4] = [AccountKind::Cash, AccountKind::Checking, AccountKind::Savings, AccountKind::DacityCoin];

    /// What the game calls it.
    pub const fn name(self) -> &'static str {
        match self {
            AccountKind::Cash => "Cash",
            AccountKind::Checking => "Checking Account",
            AccountKind::Savings => "Family Savings Account",
            AccountKind::DacityCoin => "DacityCoin ($DCTY) Account",
        }
    }
}

/// A money account the game holds now.
#[derive(Clone, Debug)]
pub struct Account {
    pub kind: AccountKind,
    /// The id of the inventory it is in (`0xC0000002` Lucia, `0xC0000003` Jason, ...).
    pub inventory: u32,
    /// The item of its row.
    pub item: u32,
    /// Its row's id.
    pub id: [u64; 2],
    /// Its row's name in the game's text, if it has one.
    pub name: Option<String>,
    /// The money it holds.
    pub balance: u64,
    /// The currency it holds (cash unless it holds another kind of money).
    pub currency: Item,
}

/// An account found in one inventory, with that inventory's rows (valid this frame).
struct Found {
    account: Account,
    inv: usize,
    rows: Vec<InvRow>,
    /// The account's row, in `rows`.
    at: usize,
    /// Whether it is in the player's own inventory.
    players: bool,
}

impl Found {
    /// Whether row `i` is the account's row or under it.
    fn holds(&self, i: usize) -> bool {
        under(&self.rows, i, self.at)
    }
}

/// Whether row `i` is row `top` or under it.
fn under(rows: &[InvRow], mut i: usize, top: usize) -> bool {
    for _ in 0..64 {
        if i == top {
            return true;
        }
        match rows[i].parent {
            Some(p) => i = p,
            None => return false,
        }
    }
    false
}

/// Which rows have rows under them.
fn children_flags(rows: &[InvRow]) -> Vec<bool> {
    let mut flags = alloc::vec![false; rows.len()];
    for r in rows {
        if let Some(p) = r.parent {
            flags[p] = true;
        }
    }
    flags
}

/// Takes the account of a kind out of what a scan found: the one in the player's own inventory if
/// there is one there, else the one holding the most (the first found on a tie).
fn take_best(all: &mut Vec<Found>, kind: AccountKind) -> Option<Found> {
    let mut best: Option<usize> = None;
    for (i, f) in all.iter().enumerate() {
        if f.account.kind != kind {
            continue;
        }
        if best.is_none_or(|b| (f.players, f.account.balance) > (all[b].players, all[b].account.balance)) {
            best = Some(i);
        }
    }
    best.map(|i| all.remove(i))
}

/// What kind of account a row is, by its item and name.
fn kind_of(item: u32, name: Option<&str>, by_name: bool) -> Option<AccountKind> {
    match item {
        BANK_CHECKING => return Some(AccountKind::Checking),
        BANK_SAVINGS => return Some(AccountKind::Savings),
        CASH_WALLET => return Some(AccountKind::Cash),
        PENDING_DEPOSITS => return None,
        _ => {}
    }
    let name = name?.to_ascii_lowercase();
    if name.contains("dacity") || name.contains("dcty") {
        return Some(AccountKind::DacityCoin);
    }
    if !by_name {
        return None;
    }
    if name.contains("checking") {
        Some(AccountKind::Checking)
    } else if name.contains("savings") {
        Some(AccountKind::Savings)
    } else {
        None
    }
}

/// Text that names an account of another kind.
fn names_other_account(name: Option<&str>) -> bool {
    name.is_some_and(|n| {
        let n = n.to_ascii_lowercase();
        ["checking", "saving", "pending", "deposit", "wallet", "cash"].iter().any(|w| n.contains(w))
    })
}

/// A short fingerprint of what was found, so the log lists it only when it changes.
static LOGGED: AtomicU32 = AtomicU32::new(0);

impl Game<'_> {
    /// Every money account the game holds now, one of each kind at most (Cash: the player's own).
    pub fn accounts(&self) -> Vec<Account> {
        let mut all = self.scan_accounts();
        AccountKind::ALL.iter().filter_map(|&k| take_best(&mut all, k).map(|f| f.account)).collect()
    }

    /// The account of a kind; `NotFound` while the game has none (the story hasn't opened it yet).
    pub fn account(&self, kind: AccountKind) -> Result<Account> {
        self.find_account(kind).map(|f| f.account)
    }

    /// Pays up to `amount` into an account (lands a moment later). Returns how much the game took:
    /// less than `amount` when the account has less room; `Refused` when it has none.
    pub fn pay_into(&self, kind: AccountKind, amount: u64) -> Result<u64> {
        if amount == 0 {
            return Err(Error::InvalidArgument("an amount above 0"));
        }
        let f = self.find_account(kind)?;
        let currency = f.account.currency.hash();
        let want = amount.min(i64::MAX as u64) as i64;
        // Ids of the account's row and everything under it: placements must land on one of them.
        let inside: BTreeSet<[u64; 2]> = (0..f.rows.len()).filter(|&i| f.holds(i)).map(|i| f.rows[i].id).collect();
        // The containers whose paths name the account's item first (the game's own ways into it);
        // only if none of them takes the money, every other container.
        let containers = engine::inventory_containers();
        let (named, others): (Vec<_>, Vec<_>) = containers.iter().partition(|c| c.items.contains(&f.account.item));
        let mut best: Option<(u32, Vec<Placement>, i64)> = None;
        let mut elsewhere = 0;
        for group in [named, others] {
            for c in group {
                // SAFETY: a live inventory and a container definition the game holds.
                let places = unsafe { engine::place_items(f.inv, currency, want, c.def) };
                if places.iter().any(|p| p.count > 0 && !inside.contains(&p.parent)) {
                    elsewhere += 1;
                }
                let kept: Vec<Placement> =
                    places.into_iter().filter(|p| p.count > 0 && p.slot != 0 && inside.contains(&p.parent)).collect();
                let sum: i64 = kept.iter().map(|p| p.count).fold(0i64, |a, b| a.saturating_add(b));
                if sum > 0 && best.as_ref().is_none_or(|b| sum > b.2) {
                    best = Some((c.hash, kept, sum));
                }
            }
            if best.is_some() {
                break;
            }
        }
        let Some((container, places, sum)) = best else {
            crate::log!(
                "money: the game places no money in the {} (inventory {:08x}) through any of its {} containers ({} place it elsewhere)",
                kind.name(),
                f.account.inventory,
                containers.len(),
                elsewhere
            );
            return Err(Error::Refused("the account has no room for more money, or the game won't pay into it now"));
        };
        let sum = sum.min(want);
        crate::log!(
            "money: paying {} into the {} (inventory {:08x}) through container {:08x}: {}",
            sum,
            kind.name(),
            f.account.inventory,
            container,
            places.iter().map(|p| alloc::format!("{} in slot {:08x}", p.count, p.slot)).collect::<Vec<_>>().join(", ")
        );
        // SAFETY: placements the game just made for this inventory and currency.
        if unsafe { engine::add_items_at(f.inv, currency, &places, g::ITEM_ADD_REASON) } {
            Ok(sum as u64)
        } else {
            Err(Error::Refused("the game refused the payment"))
        }
    }

    /// Takes up to `amount` out of an account, from at most [`STACKS_PER_STEP`] stacks (gone a moment
    /// later; it doesn't go anywhere else). Returns how much this step takes: call again, once the
    /// account shows it, for the rest.
    pub fn take_out_of(&self, kind: AccountKind, amount: u64) -> Result<u64> {
        let f = self.find_account(kind)?;
        let currency = f.account.currency.hash();
        let mut stacks: Vec<&InvRow> =
            (0..f.rows.len()).filter(|&i| f.rows[i].item == currency && f.rows[i].count > 0 && f.holds(i)).map(|i| &f.rows[i]).collect();
        stacks.sort_by(|a, b| b.count.cmp(&a.count));
        let mut left = amount.min(i64::MAX as u64) as i64;
        let mut takes = Vec::new();
        for s in stacks.into_iter().take(STACKS_PER_STEP) {
            if left == 0 {
                break;
            }
            let n = left.min(s.count);
            takes.push((s.id, n));
            left -= n;
        }
        let taken: i64 = takes.iter().map(|&(_, n)| n).sum();
        if taken == 0 {
            return Ok(0);
        }
        crate::log!("money: taking {} out of the {} (inventory {:08x}) from {} stack(s)", taken, kind.name(), f.account.inventory, takes.len());
        // SAFETY: a live inventory and rows of it holding the currency.
        if unsafe { engine::take_from_rows(f.inv, currency, &takes, g::ITEM_REMOVE_REASON) } {
            Ok(taken as u64)
        } else {
            Err(Error::Refused("the game refused the withdrawal"))
        }
    }

    /// Finds the account of a kind (see [`take_best`]).
    fn find_account(&self, kind: AccountKind) -> Result<Found> {
        take_best(&mut self.scan_accounts(), kind).ok_or(Error::NotFound)
    }

    /// Every account row in every inventory the game holds now.
    fn scan_accounts(&self) -> Vec<Found> {
        let player = engine::local_ped();
        // SAFETY: the local ped, when there is one, is live this frame.
        let own = if player == 0 { 0 } else { unsafe { engine::inventory(player) } };
        let mut names: BTreeMap<u32, Option<String>> = BTreeMap::new();
        let mut found: Vec<Found> = Vec::new();
        // Money under no account: inventory, count, currency, and the items it is inside (innermost first).
        let mut loose: Vec<(u32, i64, u32, Vec<u32>)> = Vec::new();
        for id in engine::inventory_ids() {
            let inv = engine::inventory_by_id(id);
            if inv == 0 {
                continue;
            }
            // SAFETY: an inventory the game's manager returned this frame.
            let rows = unsafe { engine::inventory_rows(inv) };
            if rows.is_empty() {
                continue;
            }
            let has_children = children_flags(&rows);
            // Names, for rows with something under them (accounts hold boxes).
            for (i, r) in rows.iter().enumerate() {
                if has_children[i] && r.item != 0 && !names.contains_key(&r.item) {
                    names.insert(r.item, self.item_display_name(r.item).filter(|n| !n.trim().is_empty()));
                }
            }
            let name = |i: usize| names.get(&rows[i].item).and_then(|n| n.as_deref());
            let mut kinds: Vec<Option<AccountKind>> = (0..rows.len())
                .map(|i| if has_children[i] { kind_of(rows[i].item, name(i), false) } else { None })
                .collect();
            // Only the outermost row of a kind is the account (boxes inside may carry its name).
            for i in 0..rows.len() {
                let Some(k) = kinds[i] else { continue };
                let mut p = rows[i].parent;
                for _ in 0..64 {
                    let Some(a) = p else { break };
                    if kinds[a] == Some(k) {
                        kinds[i] = None;
                        break;
                    }
                    p = rows[a].parent;
                }
            }
            let first = found.len();
            let mut account_at: BTreeMap<usize, usize> = BTreeMap::new();
            for (i, kind) in kinds.iter().enumerate() {
                let Some(kind) = *kind else { continue };
                account_at.insert(i, found.len());
                found.push(Found {
                    account: Account {
                        kind,
                        inventory: id,
                        item: rows[i].item,
                        id: rows[i].id,
                        name: name(i).map(String::from),
                        balance: 0,
                        currency: Item::CURRENCY_CASH,
                    },
                    inv,
                    rows: Vec::new(),
                    at: i,
                    players: inv == own,
                });
            }
            // Money counts towards the nearest account it is under.
            for r in &rows {
                if !MONEY_ITEMS.contains(&r.item) || r.count <= 0 {
                    continue;
                }
                let mut chain = Vec::new();
                let mut owner = None;
                let mut p = r.parent;
                for _ in 0..64 {
                    let Some(a) = p else { break };
                    if let Some(&f) = account_at.get(&a) {
                        owner = Some(f);
                        break;
                    }
                    chain.push(rows[a].item);
                    p = rows[a].parent;
                }
                match owner {
                    Some(f) => {
                        let acct = &mut found[f].account;
                        acct.balance = acct.balance.saturating_add(r.count as u64);
                        acct.currency = Item::from_hash(r.item);
                    }
                    None => loose.push((id, r.count, r.item, chain)),
                }
            }
            for f in &mut found[first..] {
                f.rows = rows.clone();
            }
        }
        let mut log: Vec<String> = Vec::new();
        self.dacitycoin_beside_bank(&mut found, &names, &mut log);
        // Checking or savings not named by item (another build): by name instead.
        for kind in [AccountKind::Checking, AccountKind::Savings] {
            if !found.iter().any(|f| f.account.kind == kind) {
                found.extend(self.scan_by_name(kind, own, &names));
            }
        }
        let quoted = |item: u32| match names.get(&item).and_then(|n| n.as_deref()) {
            Some(n) => alloc::format!("{item:08x} \"{n}\""),
            None => alloc::format!("{item:08x}"),
        };
        // Every account but other characters' wallets (those are only counted).
        let mut lines: Vec<String> = found
            .iter()
            .filter(|f| f.account.kind != AccountKind::Cash || f.players)
            .map(|f| {
                alloc::format!(
                    "money: {} = item {} in inventory {:08x}{}: {} of {:08x}",
                    f.account.kind.name(),
                    quoted(f.account.item),
                    f.account.inventory,
                    if f.players { " (the player's)" } else { "" },
                    f.account.balance,
                    f.account.currency.hash()
                )
            })
            .collect();
        if found.is_empty() {
            lines.push(alloc::format!("money: no account found in {} inventories", engine::inventory_ids().len()));
        }
        let wallets = found.iter().filter(|f| f.account.kind == AccountKind::Cash && !f.players).count();
        if wallets > 0 {
            lines.push(alloc::format!("money: {wallets} other wallet(s) (other characters' cash)"));
        }
        lines.extend(log);
        for (inventory, count, item, chain) in loose.iter().take(24) {
            // Money the DacityCoin fallback took in is an account's after all.
            if found.iter().any(|f| f.account.inventory == *inventory && chain.contains(&f.account.item)) {
                continue;
            }
            lines.push(alloc::format!(
                "money: {count} of {item:08x} in inventory {inventory:08x} under no account (inside {})",
                chain.iter().take(8).map(|&c| quoted(c)).collect::<Vec<_>>().join(" < ")
            ));
        }
        for c in engine::inventory_containers().iter().filter(|c| GAME_MONEY_CONTAINERS.contains(&c.hash)) {
            let items: Vec<String> = c
                .items
                .iter()
                .map(|&item| match names.get(&item).cloned().flatten().or_else(|| self.item_display_name(item)) {
                    Some(n) => alloc::format!("{item:08x} \"{n}\""),
                    None => alloc::format!("{item:08x}"),
                })
                .collect();
            lines.push(alloc::format!(
                "money: container {:08x}{} goes through {}",
                c.hash,
                if c.per_character { " (per character)" } else { "" },
                if items.is_empty() { String::from("no named item") } else { items.join(", ") }
            ));
        }
        let seen = lines.iter().fold(0u32, |h, l| h.rotate_left(5) ^ zrox_rt::hash::joaat(l));
        if LOGGED.swap(seen, Ordering::Relaxed) != seen {
            for line in &lines {
                crate::log!("{line}");
            }
        }
        found
    }

    /// When no row is named as the DacityCoin account: the one other account in the bank's slot,
    /// beside checking and Family Savings (the bank's four accounts sit together).
    fn dacitycoin_beside_bank(&self, found: &mut Vec<Found>, names: &BTreeMap<u32, Option<String>>, log: &mut Vec<String>) {
        if found.iter().any(|f| f.account.kind == AccountKind::DacityCoin) {
            return;
        }
        let Some(c) = found.iter().position(|f| f.account.kind == AccountKind::Checking) else { return };
        let Some(s) = found.iter().position(|f| f.account.kind == AccountKind::Savings && f.inv == found[c].inv) else { return };
        let (rows, at_c, at_s) = (&found[c].rows, found[c].at, found[s].at);
        if rows[at_c].parent.is_none() || rows[at_c].parent != rows[at_s].parent || rows[at_c].slot != rows[at_s].slot {
            return;
        }
        let has_children = children_flags(rows);
        let others: Vec<usize> = (0..rows.len())
            .filter(|&i| {
                i != at_c
                    && i != at_s
                    && rows[i].parent == rows[at_c].parent
                    && rows[i].slot == rows[at_c].slot
                    && has_children[i]
                    && ![BANK_CHECKING, BANK_SAVINGS, PENDING_DEPOSITS, CASH_WALLET].contains(&rows[i].item)
                    && !names_other_account(names.get(&rows[i].item).and_then(|n| n.as_deref()))
            })
            .collect();
        if let [i] = others[..] {
            let rows = rows.clone();
            let (inv, inventory, players) = (found[c].inv, found[c].account.inventory, found[c].players);
            let mut account = Account {
                kind: AccountKind::DacityCoin,
                inventory,
                item: rows[i].item,
                id: rows[i].id,
                name: names.get(&rows[i].item).cloned().flatten(),
                balance: 0,
                currency: Item::CURRENCY_CASH,
            };
            for (j, r) in rows.iter().enumerate() {
                if MONEY_ITEMS.contains(&r.item) && r.count > 0 && under(&rows, j, i) {
                    account.balance = account.balance.saturating_add(r.count as u64);
                    account.currency = Item::from_hash(r.item);
                }
            }
            log.push(alloc::format!("money: the DacityCoin account has no name in the game's text; it is item {:08x}, the one other account beside checking and Family Savings", rows[i].item));
            found.push(Found { account, inv, rows, at: i, players });
        } else if others.len() > 1 {
            log.push(alloc::format!("money: {} other rows beside checking and Family Savings; none is named as the DacityCoin account", others.len()));
        }
    }

    /// Accounts of a kind found by their name alone (when the build's account items differ).
    fn scan_by_name(&self, kind: AccountKind, own: usize, names: &BTreeMap<u32, Option<String>>) -> Vec<Found> {
        let mut out = Vec::new();
        for id in engine::inventory_ids() {
            let inv = engine::inventory_by_id(id);
            if inv == 0 {
                continue;
            }
            // SAFETY: an inventory the game's manager returned this frame.
            let rows = unsafe { engine::inventory_rows(inv) };
            let has_children = children_flags(&rows);
            let name = |i: usize| names.get(&rows[i].item).and_then(|n| n.as_deref());
            let hits: Vec<usize> = (0..rows.len())
                .filter(|&i| has_children[i] && kind_of(rows[i].item, name(i), true) == Some(kind))
                .filter(|&i| {
                    // Outermost only.
                    let mut p = rows[i].parent;
                    while let Some(a) = p {
                        if kind_of(rows[a].item, name(a), true) == Some(kind) {
                            return false;
                        }
                        p = rows[a].parent;
                    }
                    true
                })
                .collect();
            for i in hits {
                let mut account = Account {
                    kind,
                    inventory: id,
                    item: rows[i].item,
                    id: rows[i].id,
                    name: name(i).map(String::from),
                    balance: 0,
                    currency: Item::CURRENCY_CASH,
                };
                for (j, r) in rows.iter().enumerate() {
                    if MONEY_ITEMS.contains(&r.item) && r.count > 0 && under(&rows, j, i) {
                        account.balance = account.balance.saturating_add(r.count as u64);
                        account.currency = Item::from_hash(r.item);
                    }
                }
                out.push(Found { account, inv, rows: rows.clone(), at: i, players: inv == own });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zrox_rt::hash::joaat;

    #[test]
    fn account_items_are_the_games_names() {
        assert_eq!(BANK_CHECKING, joaat("bank_checking"));
        assert_eq!(BANK_SAVINGS, joaat("bank_savings"));
        assert_eq!(CASH_WALLET, joaat("currency_container_wallet"));
        assert_eq!(MONEY_ITEMS[0], Item::CURRENCY_CASH.hash());
    }

    #[test]
    fn kinds_by_item_then_name() {
        assert_eq!(kind_of(BANK_CHECKING, None, false), Some(AccountKind::Checking));
        assert_eq!(kind_of(BANK_SAVINGS, Some("Family Savings"), false), Some(AccountKind::Savings));
        assert_eq!(kind_of(CASH_WALLET, None, false), Some(AccountKind::Cash));
        assert_eq!(kind_of(1, Some("DacityCoin ($DCTY)"), false), Some(AccountKind::DacityCoin));
        assert_eq!(kind_of(1, Some("$DCTY Wallet"), false), Some(AccountKind::DacityCoin));
        assert_eq!(kind_of(1, Some("Checking"), false), None);
        assert_eq!(kind_of(1, Some("Checking"), true), Some(AccountKind::Checking));
        assert_eq!(kind_of(PENDING_DEPOSITS, Some("DacityCoin"), true), None);
        assert_eq!(kind_of(1, None, true), None);
    }

    fn row(item: u32, parent: Option<usize>) -> InvRow {
        InvRow { row: 0, item, count: 0, id: [1, 2], slot: 0, parent }
    }

    #[test]
    fn under_follows_parents() {
        let rows = [row(BANK_CHECKING, None), row(5, Some(0)), row(MONEY_ITEMS[0], Some(1)), row(BANK_SAVINGS, None)];
        assert!(under(&rows, 2, 0));
        assert!(under(&rows, 0, 0));
        assert!(!under(&rows, 2, 3));
        assert!(!under(&rows, 3, 0));
    }
}
