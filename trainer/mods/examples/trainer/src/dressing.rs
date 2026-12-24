//! Clothing Customization sessions: items tried on as you move through a list (kept only when you
//! choose them, and taken back off when you leave the list) and an undo history per character
//! that goes back as far as you like.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use zrox::appearance::Item;
use zrox::ScriptHandle;

/// One kept change: what the character wore before it.
#[derive(Clone)]
pub struct Look {
    pub label: String,
    pub before: Vec<Item>,
}

/// What a try-on shows on the character, to tell whether the open page asks for something else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shows {
    /// What was kept.
    Kept,
    /// This item (hash, variant key) worn over the kept look, with this hair colour.
    Wear(u32, u32, Option<u32>),
    /// Exactly these items (sorted).
    Set(Vec<(u32, u32)>),
}

impl Shows {
    pub fn set(items: &[Item]) -> Self {
        let mut keys: Vec<(u32, u32)> = items.iter().map(|&i| crate::ward_item_key(i)).collect();
        keys.sort_unstable();
        keys.dedup();
        Shows::Set(keys)
    }
}

/// A change to keep, asked for on a try-on page; recorded once the game has made it.
#[derive(Clone)]
pub enum Keep {
    /// What the open page shows (the highlighted piece or style).
    Shown(String),
    /// Wear this over the kept look (hair colour).
    Wear(crate::wardrobe::Entry, String),
    /// Add this as a layer over the kept look.
    Layer(crate::wardrobe::Entry, String),
    /// Take these off what was kept.
    Remove(Vec<Item>, String),
    /// Dress in exactly these.
    Look(Vec<Item>, String),
}

/// A change started by a try-on: what it shows when done, the edit revision it started at, and
/// whether it is a keep's.
#[derive(Clone)]
pub struct Running {
    pub shows: Shows,
    pub revision: u32,
    pub keep: bool,
    /// A newer try-on was asked for while this one streamed in (it was dropped, not refused).
    pub superseded: bool,
}

/// A try-on session: clothing lists, tattoo areas and item pages, from the first opened until you
/// leave them. Holds what was worn when it began (or at the last kept change) and what the
/// character shows now.
#[derive(Clone)]
pub struct TryOn {
    pub target: ScriptHandle,
    pub committed: Vec<Item>,
    /// What the character shows (`None`: not known, a change was dropped or failed).
    pub shown: Option<Shows>,
    /// What the open page asks for, and since when (ms).
    pub wanted: Shows,
    pub since: u64,
    pub running: Option<Running>,
    pub keep: Option<Keep>,
    /// An item page whose item was just taken off: it shows the kept look until its style changes.
    pub hold: Option<(u32, u32)>,
    /// Try-ons the game didn't make this session (not tried again).
    pub failed: Vec<Shows>,
}

/// Whether `worn` is what `shows` asks for, over the kept look `committed`.
pub fn shows_now(worn: &[Item], shows: &Shows, committed: &[Item]) -> bool {
    match shows {
        Shows::Kept => same_look(worn, committed),
        Shows::Wear(hash, variant, dye) => {
            worn.iter().any(|&w| crate::ward_item_key(w) == (*hash, *variant))
                && dye.is_none_or(|dye| worn.iter().any(|w| w.hash == dye))
        }
        Shows::Set(_) => Shows::set(worn) == *shows,
    }
}

/// What trying on one row does.
pub enum Action {
    /// Wear this wardrobe entry (replacing its category), with a hair colour for hairstyles.
    Wear(crate::wardrobe::Entry, Option<Item>),
    /// Dress the character in exactly these items.
    Set(Vec<Item>),
    /// Take these items off.
    Remove(Vec<Item>),
    /// Open the item's own page (A on what you already wear).
    Details,
    Nothing,
}

/// A row rests this long before it is tried on (so scrolling through a list streams nothing).
pub const SETTLE_MS: u64 = 120;
const MAX_STEPS: usize = 400;

#[derive(Default)]
pub struct Dressing {
    history: BTreeMap<u64, Vec<Look>>,
    /// Undone changes, newest last: the change and what was worn with it (Redo puts it back).
    redo: BTreeMap<u64, Vec<(Look, Vec<Item>)>>,
    pub try_on: Option<TryOn>,
    /// Pieces the game wouldn't put on this character (per model): shown as such, not tried again.
    pub unfit: alloc::collections::BTreeSet<(u64, u32)>,
    /// A change started outside a try-on list (an item page, tattoos, undress), recorded once the
    /// game has finished it: the character's model, its label, what was worn before, and the
    /// edit revision it started at.
    pending: Option<(u64, String, Vec<Item>, u32)>,
}

pub fn same_look(a: &[Item], b: &[Item]) -> bool {
    let key = |i: &Item| crate::ward_item_key(*i);
    a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| key(x) == key(y)))
}

impl Dressing {
    /// A new change: it starts a new line of changes, so nothing undone can be redone.
    pub fn record(&mut self, model: u64, look: Look) {
        self.redo.remove(&model);
        self.keep(model, look);
    }

    fn keep(&mut self, model: u64, look: Look) {
        let steps = self.history.entry(model).or_default();
        steps.push(look);
        if steps.len() > MAX_STEPS {
            steps.remove(0);
        }
    }

    pub fn steps(&self, model: u64) -> &[Look] {
        self.history.get(&model).map_or(&[], Vec::as_slice)
    }

    /// What was worn before the newest `count` changes.
    pub fn undo_target(&self, model: u64, count: usize) -> Option<(Vec<Item>, String)> {
        let steps = self.steps(model);
        let count = count.min(steps.len());
        let oldest = steps.get(steps.len().checked_sub(count)?)?;
        (count > 0).then(|| (oldest.before.clone(), oldest.label.clone()))
    }

    /// The newest change was undone: `after` is what was worn with it, for Redo.
    pub fn undone(&mut self, model: u64, after: Vec<Item>) {
        let Some(look) = self.history.get_mut(&model).and_then(Vec::pop) else { return };
        let redo = self.redo.entry(model).or_default();
        redo.push((look, after));
        if redo.len() > MAX_STEPS {
            redo.remove(0);
        }
    }

    /// The newest undone change (its label and what was worn with it), if any.
    pub fn redo_target(&self, model: u64) -> Option<(Vec<Item>, String)> {
        self.redo.get(&model)?.last().map(|(look, after)| (after.clone(), look.label.clone()))
    }

    pub fn redo_count(&self, model: u64) -> usize {
        self.redo.get(&model).map_or(0, Vec::len)
    }

    /// The newest undone change was put back: it is a kept change again.
    pub fn redone(&mut self, model: u64) {
        if let Some((look, _)) = self.redo.get_mut(&model).and_then(Vec::pop) {
            self.keep(model, look);
        }
    }

    #[cfg(test)]
    pub fn drop_steps(&mut self, model: u64, count: usize) {
        if let Some(steps) = self.history.get_mut(&model) {
            let keep = steps.len().saturating_sub(count);
            steps.truncate(keep);
        }
    }

    /// Notes a change that has just started (`revision` is the edit revision before it).
    pub fn expect(&mut self, model: u64, label: String, before: Vec<Item>, revision: u32) {
        self.pending = Some((model, label, before, revision));
    }

    /// Records the expected change once the game has finished it and the look really changed.
    pub fn settle(&mut self, revision: u32, busy: bool, worn: impl FnOnce() -> Option<Vec<Item>>) {
        let Some((model, _, before, start)) = &self.pending else { return };
        if busy || revision == *start {
            return;
        }
        let (model, before) = (*model, before.clone());
        let label = self.pending.take().map(|p| p.1).unwrap_or_default();
        if worn().is_some_and(|now| !same_look(&now, &before)) {
            self.record(model, Look { label, before });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(hash: u32) -> Item {
        Item { hash, variant: 0 }
    }

    #[test]
    fn undo_reaches_back_to_any_step() {
        let mut d = Dressing::default();
        d.record(1, Look { label: "Hat".into(), before: alloc::vec![item(1)] });
        d.record(1, Look { label: "Shoes".into(), before: alloc::vec![item(2)] });
        d.record(2, Look { label: "Other character".into(), before: alloc::vec![item(9)] });
        assert_eq!(d.undo_target(1, 1).map(|(items, label)| (items[0].hash, label)), Some((2, "Shoes".into())));
        assert_eq!(d.undo_target(1, 2).map(|(items, label)| (items[0].hash, label)), Some((1, "Hat".into())));
        assert_eq!(d.undo_target(1, 9).map(|(items, _)| items[0].hash), Some(1));
        d.drop_steps(1, 1);
        assert_eq!(d.steps(1).len(), 1);
        assert_eq!(d.steps(2).len(), 1);
    }

    #[test]
    fn redo_puts_back_many_undone_changes_until_a_new_change() {
        let mut d = Dressing::default();
        for n in 0..80 {
            d.record(1, Look { label: alloc::format!("Change {n}"), before: alloc::vec![item(n)] });
        }
        for n in (0..80).rev() {
            d.undone(1, alloc::vec![item(n + 1)]);
        }
        assert_eq!((d.steps(1).len(), d.redo_count(1)), (0, 80));
        for n in 0..70 {
            let (after, label) = d.redo_target(1).unwrap();
            assert_eq!((after[0].hash, label), (n + 1, alloc::format!("Change {n}")));
            d.redone(1);
        }
        assert_eq!((d.steps(1).len(), d.redo_count(1)), (70, 10));
        d.record(1, Look { label: "New".into(), before: alloc::vec![item(99)] });
        assert_eq!(d.redo_count(1), 0, "a new change ends what could be redone");
    }

    #[test]
    fn a_change_is_recorded_only_when_it_finished_and_changed_the_look() {
        let mut d = Dressing::default();
        d.expect(1, "Remove".into(), alloc::vec![item(1), item(2)], 4);
        d.settle(4, false, || Some(alloc::vec![item(1)]));
        assert!(d.steps(1).is_empty(), "still the starting revision");
        d.settle(5, true, || Some(alloc::vec![item(1)]));
        assert!(d.steps(1).is_empty(), "still loading");
        d.settle(6, false, || Some(alloc::vec![item(1)]));
        assert_eq!(d.steps(1).len(), 1);
        d.expect(1, "Nothing".into(), alloc::vec![item(1)], 6);
        d.settle(7, false, || Some(alloc::vec![item(1)]));
        assert_eq!(d.steps(1).len(), 1, "the look didn't change");
    }

    #[test]
    fn what_the_character_shows_is_told_apart() {
        let kept = alloc::vec![item(1), item(2)];
        let worn = alloc::vec![item(2), item(1)];
        assert!(shows_now(&worn, &Shows::Kept, &kept), "order doesn't matter");
        let hat = crate::ward_item_key(item(7));
        let wearing = alloc::vec![item(1), item(2), item(7)];
        assert!(shows_now(&wearing, &Shows::Wear(hat.0, hat.1, None), &kept));
        assert!(!shows_now(&worn, &Shows::Wear(hat.0, hat.1, None), &kept));
        assert!(!shows_now(&wearing, &Shows::Wear(hat.0, hat.1, Some(9)), &kept), "the hair colour too");
        assert_eq!(Shows::set(&wearing), Shows::set(&[item(7), item(2), item(1)]));
        assert!(shows_now(&wearing, &Shows::set(&wearing), &kept));
    }
}
