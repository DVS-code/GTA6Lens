//! Vehicle Customization sessions: parts previewed live as you move through a list (kept only
//! when you choose them), the vehicle's own factory parts for Remove, and an undo history per
//! vehicle that goes back as far as you like.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use zrox::{Error, Game, Result, ScriptHandle};

/// The parts fitted in each slot: `(slot, parts)`.
pub type Fit = Vec<(u32, Vec<u32>)>;

/// One kept change: what the slots it touched held before it.
#[derive(Clone)]
pub struct Change {
    pub label: String,
    pub before: Fit,
}

/// A slot page being browsed: what the slot held when the page opened (or at the last choice),
/// and which row the vehicle shows now.
#[derive(Clone)]
pub struct Preview {
    pub handle: ScriptHandle,
    pub slot: u32,
    pub committed: Vec<u32>,
    /// The row whose parts the vehicle shows (`None`: the committed parts).
    pub shown: Option<usize>,
    /// The highlighted row and since when (ms), so a part is only fitted once the highlight rests.
    pub wanted: usize,
    pub since: u64,
    /// Whether the highlight has moved since the page opened (opening a page fits nothing).
    pub moved: bool,
    /// A row chosen while a change was still loading: fitted and kept when the game is ready.
    pub choose: Option<(usize, String)>,
    /// The last row whose parts the game couldn't load (shown as such, not as previewing).
    pub failed: Option<usize>,
}

/// A row rests this long before its part is fitted (scrolling through a list fits nothing).
pub const SETTLE_MS: u64 = 120;
/// The most changes kept per vehicle.
const MAX_STEPS: usize = 400;

#[derive(Default)]
pub struct Garage {
    baselines: BTreeMap<[u64; 2], Fit>,
    history: BTreeMap<[u64; 2], Vec<Change>>,
    /// Undone changes, newest last: the change and what its slots held with it (Redo).
    redo: BTreeMap<[u64; 2], Vec<(Change, Fit)>>,
    pub preview: Option<Preview>,
    /// Pages left with a preview on the vehicle while a change was still loading: put back next.
    reverts: Vec<Preview>,
    /// The page whose kept parts are being put back right now.
    reverting: Option<Preview>,
}

/// The parts of `items` the vehicle has fitted in `slot`.
pub fn fitted_in(v: &zrox::Vehicle<'_>, installed: &[zrox::VehicleCustomItem], slot: u32, items: &[u32]) -> Vec<u32> {
    let equipped = v.shop_equipped(slot).unwrap_or(0);
    items.iter().copied()
        .filter(|&hash| hash == equipped || installed.iter().any(|item| item.hash == hash && item.installed))
        .collect()
}

impl Garage {
    /// Remembers the vehicle's parts the first time it is customized: its factory parts, which
    /// Remove and "Restore Factory Parts" put back.
    pub fn note_vehicle(&mut self, handle: ScriptHandle, fit: Fit) {
        self.baselines.entry(handle.0).or_insert(fit);
    }

    pub fn factory(&self, handle: ScriptHandle, slot: u32) -> Vec<u32> {
        self.baselines.get(&handle.0)
            .and_then(|fit| fit.iter().find(|(s, _)| *s == slot))
            .map(|(_, parts)| parts.clone())
            .unwrap_or_default()
    }

    pub fn factory_fit(&self, handle: ScriptHandle) -> Fit {
        self.baselines.get(&handle.0).cloned().unwrap_or_default()
    }

    pub fn record(&mut self, handle: ScriptHandle, change: Change) {
        if change.before.is_empty() {
            return;
        }
        // A new change: nothing undone can be redone any more.
        self.redo.remove(&handle.0);
        self.keep(handle, change);
    }

    fn keep(&mut self, handle: ScriptHandle, change: Change) {
        let steps = self.history.entry(handle.0).or_default();
        steps.push(change);
        if steps.len() > MAX_STEPS {
            steps.remove(0);
        }
    }

    /// The kept changes, oldest first.
    pub fn steps(&self, handle: ScriptHandle) -> &[Change] {
        self.history.get(&handle.0).map_or(&[], Vec::as_slice)
    }

    /// What the slots held before the newest `count` changes: undoing them puts this back.
    pub fn undo_target(&self, handle: ScriptHandle, count: usize) -> Fit {
        let steps = self.steps(handle);
        let mut target: Fit = Vec::new();
        // Newest first, so an older step's "before" wins for a slot several steps touched.
        for change in steps.iter().rev().take(count) {
            for (slot, parts) in &change.before {
                match target.iter_mut().find(|(s, _)| s == slot) {
                    Some(entry) => entry.1 = parts.clone(),
                    None => target.push((*slot, parts.clone())),
                }
            }
        }
        target
    }

    /// Starts a slot page's preview. A page left before its preview could be put back is queued
    /// to be put back; for the same slot, what it kept (not what the vehicle shows) stays kept.
    pub fn begin(&mut self, mut preview: Preview) {
        let same = |p: &Preview| p.handle == preview.handle && p.slot == preview.slot;
        if let Some(old) = self.preview.take() {
            if same(&old) {
                preview.committed = old.committed;
            } else {
                self.reverts.push(old);
            }
        }
        if let Some(at) = self.reverts.iter().position(|p| same(p)) {
            preview.committed = self.reverts.remove(at).committed;
        } else if let Some(back) = self.reverting.as_ref().filter(|p| same(p)) {
            preview.committed = back.committed.clone();
        }
        self.preview = Some(preview);
    }

    /// Whether a left page's preview is still to be put back, or being put back.
    pub fn reverting(&self) -> bool {
        !self.reverts.is_empty() || self.reverting.is_some()
    }

    /// The newest change was undone: `after` is what its slots held with it, for Redo.
    pub fn undone(&mut self, handle: ScriptHandle, after: Fit) {
        let Some(change) = self.history.get_mut(&handle.0).and_then(Vec::pop) else { return };
        let redo = self.redo.entry(handle.0).or_default();
        redo.push((change, after));
        if redo.len() > MAX_STEPS {
            redo.remove(0);
        }
    }

    /// The newest undone change: what to fit again, and its label.
    pub fn redo_target(&self, handle: ScriptHandle) -> Option<(Fit, String)> {
        self.redo.get(&handle.0)?.last().map(|(change, after)| (after.clone(), change.label.clone()))
    }

    pub fn redo_count(&self, handle: ScriptHandle) -> usize {
        self.redo.get(&handle.0).map_or(0, Vec::len)
    }

    /// The newest undone change was fitted again: it is a kept change again.
    pub fn redone(&mut self, handle: ScriptHandle) {
        if let Some((change, _)) = self.redo.get_mut(&handle.0).and_then(Vec::pop) {
            self.keep(handle, change);
        }
    }

    /// Forgets the newest `count` changes (after they were undone).
    #[cfg(test)]
    pub fn drop_steps(&mut self, handle: ScriptHandle, count: usize) {
        if let Some(steps) = self.history.get_mut(&handle.0) {
            let keep = steps.len().saturating_sub(count);
            steps.truncate(keep);
        }
    }
}

/// Puts each slot of `want` to exactly its parts: the new parts go on first and the old ones
/// come off once the game shows the new ones, so the vehicle is never left without a part the
/// change didn't mean to take away. `busy` is held until the game has finished; `done` gets
/// whether every part ended up as asked.
pub fn apply(
    g: &Game<'_>,
    handle: ScriptHandle,
    want: Fit,
    busy: Rc<Cell<bool>>,
    done: Box<dyn FnOnce(&Game<'_>, bool)>,
) -> Result<()> {
    if busy.get() {
        return Err(Error::Refused("wait for the current part change to finish"));
    }
    let v = g.vehicle_from_handle(handle).ok_or(Error::Refused("the vehicle is no longer available"))?;
    let installed = v.custom_items()?;
    let mut add = Vec::new();
    let mut remove = Vec::new();
    for (slot, parts) in &want {
        let equipped = v.shop_equipped(*slot)?;
        for &part in parts {
            if !v.has_shop_item(*slot, part)? && !add.iter().any(|&(_, h)| h == part) {
                add.push((*slot, part));
            }
        }
        let current = installed.iter().filter(|item| item.installed && item.slot == *slot).map(|item| item.hash)
            .chain((equipped != 0).then_some(equipped));
        for old in current {
            if !parts.contains(&old) && !remove.iter().any(|&(_, h)| h == old) {
                remove.push((*slot, old));
            }
        }
    }
    if add.is_empty() && remove.is_empty() {
        done(g, true);
        return Ok(());
    }
    for (n, &(_, part)) in add.iter().enumerate() {
        if let Err(error) = v.add_custom_item(part) {
            // Take back what this change already put on, so the vehicle stays as it was.
            for &(_, fitted) in &add[..n] {
                let _ = v.remove_custom_item(fitted);
            }
            return Err(error);
        }
    }
    // Most parts are on at once: then the old ones come off in the same moment.
    if all_on(&v, &want) {
        take_off(&v, &remove);
        if all_off(&v, &remove) {
            done(g, true);
            return Ok(());
        }
        busy.set(true);
        wait_off(g, handle, remove, busy, done);
        return Ok(());
    }
    busy.set(true);
    g.when(2500, move |g| g.vehicle_from_handle(handle).is_none_or(|v| all_on(&v, &want)), move |g, fitted| {
        let Some(car) = g.vehicle_from_handle(handle) else {
            busy.set(false);
            done(g, false);
            return Ok(());
        };
        if !fitted {
            // A part that never loaded: nothing old comes off, and the new parts that did fit come
            // off again, so the vehicle is left exactly as it was.
            for &(slot, part) in &add {
                if car.has_shop_item(slot, part).unwrap_or(false) {
                    let _ = car.remove_custom_item(part);
                }
            }
            busy.set(false);
            done(g, false);
            return Ok(());
        }
        take_off(&car, &remove);
        if all_off(&car, &remove) {
            busy.set(false);
            done(g, true);
            return Ok(());
        }
        wait_off(g, handle, remove, busy, done);
        Ok(())
    });
    Ok(())
}

/// Whether the vehicle has every part of `want` fitted.
fn all_on(v: &zrox::Vehicle<'_>, want: &Fit) -> bool {
    want.iter().all(|(slot, parts)| parts.iter().all(|&part| v.has_shop_item(*slot, part).unwrap_or(false)))
}

/// Takes the old parts off (those still fitted).
fn take_off(v: &zrox::Vehicle<'_>, remove: &[(u32, u32)]) {
    for &(slot, old) in remove {
        if v.has_shop_item(slot, old).unwrap_or(false) {
            let _ = v.remove_custom_item(old);
        }
    }
}

/// Whether the old parts are off.
fn all_off(v: &zrox::Vehicle<'_>, remove: &[(u32, u32)]) -> bool {
    remove.iter().all(|&(slot, old)| v.has_shop_item(slot, old).is_ok_and(|present| !present))
}

/// Waits for the old parts to come off; the new ones are on either way.
fn wait_off(g: &Game<'_>, handle: ScriptHandle, remove: Vec<(u32, u32)>, busy: Rc<Cell<bool>>, done: Box<dyn FnOnce(&Game<'_>, bool)>) {
    g.when(1500, move |g| g.vehicle_from_handle(handle).is_none_or(|v| all_off(&v, &remove)), move |g, finished| {
        busy.set(false);
        if !finished {
            zrox::log!("customization: an old part stayed on after the new one went on");
        }
        done(g, g.vehicle_from_handle(handle).is_some());
        Ok(())
    });
}

/// Puts back the kept parts of the next page left with a preview on the vehicle: a page queued
/// by [`Garage::begin`] first, then (with `open`) the page now open. One at a time.
pub fn revert_next(g: &Game<'_>, garage: &Rc<RefCell<Garage>>, open: bool, busy: Rc<Cell<bool>>, refresh: Rc<Cell<bool>>) {
    if busy.get() || garage.borrow().reverting.is_some() {
        return;
    }
    let preview = {
        let mut garage = garage.borrow_mut();
        if garage.reverts.is_empty() {
            if open { garage.preview.take() } else { None }
        } else {
            Some(garage.reverts.remove(0))
        }
    };
    let Some(preview) = preview else { return };
    garage.borrow_mut().reverting = Some(preview.clone());
    let back = garage.clone();
    let result = apply(g, preview.handle, alloc::vec![(preview.slot, preview.committed)], busy, Box::new(move |_, ok| {
        back.borrow_mut().reverting = None;
        refresh.set(true);
        if !ok {
            zrox::log!("customization: the previewed part could not be taken back off");
        }
    }));
    if let Err(error) = result {
        garage.borrow_mut().reverting = None;
        zrox::log!("customization: {error}");
    }
}

/// Natural order for names: "Stage 2" before "Stage 10", case ignored.
pub fn natural_cmp(a: &str, b: &str) -> core::cmp::Ordering {
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    loop {
        match (x.first(), y.first()) {
            (None, None) => return core::cmp::Ordering::Equal,
            (None, _) => return core::cmp::Ordering::Less,
            (_, None) => return core::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let n = x.iter().take_while(|b| b.is_ascii_digit()).count();
                let m = y.iter().take_while(|b| b.is_ascii_digit()).count();
                let value = |digits: &[u8]| digits.iter().fold(0u64, |v, d| v.saturating_mul(10).saturating_add(u64::from(d - b'0')));
                let order = value(&x[..n]).cmp(&value(&y[..m]));
                if order != core::cmp::Ordering::Equal {
                    return order;
                }
                x = &x[n..];
                y = &y[m..];
            }
            (Some(c), Some(d)) => {
                let order = c.to_ascii_lowercase().cmp(&d.to_ascii_lowercase());
                if order != core::cmp::Ordering::Equal {
                    return order;
                }
                x = &x[1..];
                y = &y[1..];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_naturally_and_case_blind() {
        let mut names = ["Stage 10", "stage 2", "Carbon Spoiler", "Stage 1", "ducktail"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["Carbon Spoiler", "ducktail", "Stage 1", "stage 2", "Stage 10"]);
    }

    #[test]
    fn undo_goes_back_to_the_oldest_state_of_each_slot() {
        let mut garage = Garage::default();
        let car = ScriptHandle([7, 1]);
        garage.record(car, Change { label: "a".into(), before: alloc::vec![(1, alloc::vec![10])] });
        garage.record(car, Change { label: "b".into(), before: alloc::vec![(1, alloc::vec![11]), (2, alloc::vec![])] });
        garage.record(car, Change { label: "c".into(), before: alloc::vec![(2, alloc::vec![20])] });
        assert_eq!(garage.undo_target(car, 1), alloc::vec![(2, alloc::vec![20])]);
        let two = garage.undo_target(car, 2);
        assert!(two.contains(&(1, alloc::vec![11])) && two.contains(&(2, alloc::vec![])));
        let all = garage.undo_target(car, 3);
        assert!(all.contains(&(1, alloc::vec![10])) && all.contains(&(2, alloc::vec![])));
        garage.drop_steps(car, 2);
        assert_eq!(garage.steps(car).len(), 1);
    }

    #[test]
    fn redo_fits_undone_changes_again_until_a_new_change() {
        let mut garage = Garage::default();
        let car = ScriptHandle([7, 1]);
        for n in 0..70u32 {
            garage.record(car, Change { label: alloc::format!("Part {n}"), before: alloc::vec![(1, alloc::vec![n])] });
        }
        for n in (0..70u32).rev() {
            garage.undone(car, alloc::vec![(1, alloc::vec![n + 1])]);
        }
        assert_eq!((garage.steps(car).len(), garage.redo_count(car)), (0, 70));
        for n in 0..65u32 {
            assert_eq!(garage.redo_target(car), Some((alloc::vec![(1, alloc::vec![n + 1])], alloc::format!("Part {n}"))));
            garage.redone(car);
        }
        assert_eq!((garage.steps(car).len(), garage.redo_count(car)), (65, 5));
        garage.record(car, Change { label: "New".into(), before: alloc::vec![(2, alloc::vec![])] });
        assert_eq!(garage.redo_count(car), 0);
    }

    fn page(slot: u32, committed: u32, shown: Option<usize>) -> Preview {
        Preview {
            handle: ScriptHandle([7, 1]), slot, committed: alloc::vec![committed], shown, wanted: 0, since: 0,
            moved: false, choose: None, failed: None,
        }
    }

    #[test]
    fn a_page_left_while_loading_is_put_back_and_keeps_what_it_kept() {
        let mut garage = Garage::default();
        garage.begin(page(1, 10, Some(2)));
        // Another slot opened before the first page's preview could be put back: it waits its turn.
        garage.begin(page(2, 20, None));
        assert!(garage.reverting());
        assert_eq!(garage.reverts[0].slot, 1);
        // The first slot again: the vehicle may still show the preview, but 10 is what was kept.
        garage.begin(page(1, 99, None));
        assert_eq!(garage.preview.as_ref().unwrap().committed, alloc::vec![10]);
        assert_eq!(garage.reverts.len(), 1);
        assert_eq!(garage.reverts[0].slot, 2);
    }
}
