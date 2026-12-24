//! Applying wardrobe edits and rebuilding saved looks on an initialized character.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use alloc::boxed::Box;

use zrox::appearance::{Item, Outfit, Wait};
use zrox::{Error, Flow, Game, Model, Result, ScriptHandle};

use crate::{openvi_assets, say, ward_item_key, wardrobe};

const MODEL_WARDROBE_WAIT_MS: u64 = 5_000;

/// A try-on waits less: once the items are in, the game dresses the character within a frame or
/// two, so a piece it hasn't put on by then won't go on (it doesn't fit this character).
const PREVIEW_WAIT: Wait = Wait { load_ms: 6_000, change_ms: 1_200 };

/// What the game says when a ped didn't change into an outfit in time.
const DIDNT_CHANGE: Error = Error::Refused("the ped didn't change in time");

/// The waits of the change about to start, and whether it is still wanted: a try-on (a quiet
/// change) is dropped while it streams in as soon as a newer try-on is asked for.
fn waits(state: &EditState) -> (Wait, Box<dyn Fn() -> bool>) {
    let status = state.get();
    if status.quiet {
        let generation = status.try_on;
        let state = state.clone();
        (PREVIEW_WAIT, Box::new(move || state.get().try_on == generation))
    } else {
        (Wait::FULL, Box::new(|| true))
    }
}

/// Marks the try-on asked for so far as no longer wanted (a newer one is coming).
pub fn supersede(state: &EditState) {
    let mut status = state.get();
    status.try_on = status.try_on.wrapping_add(1);
    state.set(status);
}

/// The item of the last try-on the game wouldn't put on (it doesn't fit), once.
pub fn take_refused(state: &EditState) -> Option<u32> {
    let mut status = state.get();
    let refused = status.refused.take();
    state.set(status);
    refused
}

fn same(a: Item, b: Item) -> bool {
    ward_item_key(a) == ward_item_key(b)
}

fn includes(have: &[Item], items: &[Item]) -> bool {
    items.iter().all(|&item| have.iter().any(|&w| same(w, item)))
}

fn active(g: &Game<'_>, target: ScriptHandle) -> bool {
    g.player().is_ok_and(|p| p.handle().ok() == Some(target))
}

fn prepare(g: &Game<'_>, mut item: Item) -> Item {
    if item.variant == 0 {
        item.variant = openvi_assets::DEFAULT_VARIANT;
    }
    let _ = g.prepare_item(item);
    item
}

pub(super) fn add_item(g: &Game<'_>, outfit: Outfit, item: Item) -> bool {
    let item = prepare(g, item);
    if outfit.add(g, item).is_ok() {
        return true;
    }
    // Some default-only wardrobe records take the engine's implicit default selector.
    if item.variant == openvi_assets::DEFAULT_VARIANT && outfit.add(g, Item { variant: 0, ..item }).is_ok() {
        return true;
    }
    outfit.items(g).iter().any(|&existing| same(existing, item))
}


pub fn add_tattoo(g: &Game<'_>, item: Item, state: EditState) -> Result<()> {
    let ped = g.player()?;
    let outfit = Outfit::of(g, &ped)?;
    if !add_item(g, outfit, item) {
        outfit.release(g);
        return Err(Error::Refused("the game did not accept this tattoo for the active character"));
    }
    begin(&state).inspect_err(|_| outfit.release(g))?;
    let finished = state.clone();
    let result = outfit.apply_owned(g, &ped, move |have| includes(have, &[item]), move |g, result| {
        match result {
            Ok(()) => finish(g, &finished, "Tattoo applied"),
            Err(error) => finish(g, &finished, &format!("Couldn't apply tattoo ({error})")),
        }
        Ok(())
    });
    if let Err(error) = result {
        finish(g, &state, &format!("Couldn't apply tattoo ({error})"));
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
pub struct EditStatus {
    pub pending: bool,
    pub revision: u32,
    /// The change is a try-on preview: its outcome isn't announced.
    pub quiet: bool,
    /// Counts try-ons asked for: one that streams in after a newer was asked for is dropped.
    pub try_on: u32,
    /// The item of a try-on the game didn't put on.
    pub refused: Option<u32>,
}

/// Makes the next change a quiet one (a try-on preview).
pub fn quietly(state: &EditState) {
    let mut status = state.get();
    status.quiet = true;
    state.set(status);
}
 
pub type EditState = Rc<Cell<EditStatus>>;

pub(super) fn begin(state: &EditState) -> Result<()> {
    let mut status = state.get();
    if status.pending {
        return Err(Error::Refused("an appearance change is still loading"));
    }
    status.pending = true;
    status.revision = status.revision.wrapping_add(1);
    state.set(status);
    Ok(())
}

pub(super) fn finish(g: &Game<'_>, state: &EditState, message: &str) {
    let mut status = state.get();
    let quiet = core::mem::take(&mut status.quiet);
    status.pending = false;
    status.revision = status.revision.wrapping_add(1);
    state.set(status);
    if quiet {
        zrox::log!("try-on: {message}");
    } else {
        say(g, message);
    }
}

pub fn can_layer(g: &Game<'_>, entry: &wardrobe::Entry, worn: &[Item]) -> bool {
    if !entry.is_clothing() || entry.slot == 0 || worn.iter().any(|old| old.hash == entry.item.hash) {
        return false;
    }
    let Ok(me) = g.player() else { return false };
    let Ok(model) = me.model() else { return false };
    let layers: Vec<_> = worn.iter().copied()
        .filter(|&old| wardrobe::part(g, model, old).0 == entry.slot)
        .collect();
    if layers.is_empty() {
        return false;
    }
    let Ok(outfit) = Outfit::of(g, &me) else { return false };
    let fits = add_item(g, outfit, entry.item) && includes(&outfit.items(g), &layers);
    outfit.release(g);
    fits
}

pub fn wear(g: &Game<'_>, entry: wardrobe::Entry, replace: bool, dye: Option<Item>, state: EditState) -> Result<()> {
    wear_over(g, entry, replace, dye, None, state)
}

/// [`wear`] onto `base` (a look, as a try-on starts from what was kept) instead of what the
/// character wears now: one change, whatever was tried on before.
pub fn wear_over(
    g: &Game<'_>,
    entry: wardrobe::Entry,
    replace: bool,
    dye: Option<Item>,
    base: Option<Vec<Item>>,
    state: EditState,
) -> Result<()> {
    let me = g.player()?;
    let target = me.handle()?;
    let item = entry.item;
    if !replace && (!entry.is_clothing() || me.worn_items(g)?.iter().any(|i| i.hash == item.hash)) {
        return Err(Error::Refused("choose a different clothing item to add another layer"));
    }
    begin(&state)?;
    let source = entry
        .source
        .filter(|&m| me.model().ok() != Some(m) && !g.item_wardrobe_info(item.hash).exists);
    if let Some(source) = source {
        if g.request_model(source).is_ok() {
            say(g, "Loading the wardrobe item…");
            g.when(
                MODEL_WARDROBE_WAIT_MS,
                move |g| !active(g, target) || g.item_wardrobe_info(item.hash).exists,
                move |g, _| {
                    apply_wear(g, target, entry, replace, dye, base, state, Some(source));
                    Ok(())
                },
            );
            return Ok(());
        }
    }
    apply_wear(g, target, entry, replace, dye, base, state, None);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_wear(
    g: &Game<'_>,
    target: ScriptHandle,
    entry: wardrobe::Entry,
    replace: bool,
    dye: Option<Item>,
    base: Option<Vec<Item>>,
    state: EditState,
    source: Option<Model>,
) {
    let done_state = state.clone();
    let result = (|| {
        if !active(g, target) {
            return Err(Error::Refused("the player changed while the item was loading"));
        }
        let me = g.player()?;
        let model = me.model()?;
        // From the kept look when every piece of it goes back into an outfit; else from what the
        // character wears now (so nothing it wears is lost).
        let fresh = match &base {
            Some(look) => {
                let outfit = Outfit::new(g)?;
                if look.iter().all(|&piece| add_item(g, outfit, piece)) {
                    Some(outfit)
                } else {
                    outfit.release(g);
                    None
                }
            }
            None => None,
        };
        let outfit = match fresh {
            Some(outfit) => outfit,
            None => Outfit::of(g, &me)?,
        };
        let item = prepare(g, entry.item);
        let existing = outfit.items(g);
        let same_category = |old: Item| entry.slot != 0 && wardrobe::part(g, model, old).0 == entry.slot;
        let replaced: Vec<_> = existing
            .iter()
            .copied()
            .filter(|&old| {
                (replace && old.hash != item.hash && same_category(old))
                    || dye.is_some_and(|color| color.hash != old.hash && wardrobe::part(g, model, old).0 == wardrobe::HAIR_COLOR_SLOT)
            })
            .collect();
        let protected: Vec<_> = existing
            .iter()
            .copied()
            .filter(|&old| {
                if old.hash == item.hash || replaced.contains(&old) {
                    return false;
                }
                let (slot, drawable) = wardrobe::part(g, model, old);
                wardrobe::core_slot(slot, drawable) || (!replace && same_category(old))
            })
            .collect();
        for old in &replaced {
            if let Err(e) = outfit.remove(g, old.hash) {
                outfit.release(g);
                return Err(e);
            }
        }
        let prior = existing.iter().find(|i| i.hash == item.hash);
        let edited = if let Some(&prior) = prior {
            same(prior, item) || outfit.set_variant(g, item).is_ok()
        } else {
            add_item(g, outfit, item)
        };
        if !edited {
            outfit.release(g);
            let reason = if g.item_wardrobe_info(item.hash).exists {
                "this item or style doesn't fit the current character"
            } else {
                "the game couldn't load this item's wardrobe definition"
            };
            return Err(Error::Refused(reason));
        }
        if let Some(dye) = dye {
            if !add_item(g, outfit, dye) {
                outfit.release(g);
                return Err(Error::Refused("the saved hair color isn't available on this model"));
            }
        }
        if !includes(&outfit.items(g), &protected) {
            outfit.release(g);
            return Err(Error::Refused("the game would discard an equipped layer"));
        }
        let previous = Outfit::of(g, &me).inspect_err(|_| outfit.release(g))?;
        let previous_items = previous.items(g);
        let done = done_state.clone();
        let (wait, wanted) = waits(&done_state);
        let result = outfit.apply_owned_waiting(
            g,
            &me,
            Vec::new(),
            wait,
            wanted,
            move |have| {
                includes(have, &[item])
                    && includes(have, &protected)
                    && dye.is_none_or(|dye| includes(have, &[dye]))
                    && replaced.iter().all(|i| have.iter().all(|w| i.hash != w.hash))
            },
            move |g, result| {
                if let Some(source) = source {
                    g.release_model(source);
                }
                match result {
                    Ok(()) => {
                        previous.release(g);
                        if let Some(dye) = dye.or((entry.slot == wardrobe::HAIR_COLOR_SLOT).then_some(item)) {
                            let _ = g.store().set(wardrobe::HAIR_COLOR_KEY, crate::item_list(&[dye]));
                        }
                        finish(g, &done, if replace { "Equipped" } else { "Layer equipped" });
                    }
                    Err(e) => {
                        if e == DIDNT_CHANGE && done.get().quiet {
                            let mut status = done.get();
                            status.refused = Some(item.hash);
                            done.set(status);
                        }
                        rollback(g, target, previous, previous_items, done, &format!("Couldn't wear {} ({e})", entry.label));
                    }
                }
                Ok(())
            },
        );
        if result.is_err() {
            previous.release(g);
        }
        result
    })();
    if let Err(e) = result {
        if let Some(source) = source {
            g.release_model(source);
        }
        finish(g, &state, &format!("Couldn't wear item ({e})"));
    }
}

pub fn remove(g: &Game<'_>, items: Vec<Item>, state: EditState) -> Result<()> {
    let me = g.player()?;
    let target = me.handle()?;
    let outfit = Outfit::of(g, &me)?;
    let have = outfit.items(g);
    let items: Vec<_> = items.into_iter().filter(|&i| have.iter().any(|&w| same(w, i))).collect();
    if items.is_empty() {
        outfit.release(g);
        return Err(Error::Refused("the selected clothing isn't worn"));
    }
    begin(&state).inspect_err(|_| outfit.release(g))?;
    let expected: Vec<_> = have.into_iter().filter(|i| !items.iter().any(|w| w.hash == i.hash)).collect();
    for item in &items {
        let _ = outfit.remove(g, item.hash);
    }
    let edited = outfit.items(g);
    if expected.is_empty() || !includes(&edited, &expected) || edited.iter().any(|p| items.iter().any(|i| i.hash == p.hash)) {
        outfit.release(g);
        strip_and_check(g, target, items, state);
        return Ok(());
    }
    let absent = items.clone();
    let fallback = items.clone();
    let done_state = state.clone();
    let removed = move |have: &[Item]| have.iter().all(|w| absent.iter().all(|i| i.hash != w.hash)) && includes(have, &expected);
    let (wait, wanted) = waits(&state);
    if outfit
        .apply_owned_waiting(g, &me, Vec::new(), wait, wanted, removed, move |g, result| {
            match result {
                Ok(()) => finish(g, &done_state, "Removed"),
                Err(e) if e == zrox::appearance::REPLACED => finish(g, &done_state, "Replaced by a newer try-on"),
                Err(_) => strip_and_check(g, target, fallback, done_state),
            }
            Ok(())
        })
        .is_err()
    {
        strip_and_check(g, target, items, state);
    }
    Ok(())
}

/// Some native parts can only be stripped from the live ped. Recheck one at a time so the
/// game's asynchronous appearance changes cannot cause requests to overwrite each other.
fn strip_and_check(g: &Game<'_>, target: ScriptHandle, items: Vec<Item>, state: EditState) {
    let mut index = 0;
    let mut attempts = 0;
    g.every(300, move |g| {
        if !active(g, target) {
            finish(g, &state, "Removal cancelled because the player changed");
            return Ok(Flow::Stop);
        }
        let me = g.player()?;
        let worn = match me.worn_items(g) {
            Ok(worn) => worn,
            Err(e) => {
                finish(g, &state, &format!("Couldn't check clothing ({e})"));
                return Ok(Flow::Stop);
            }
        };
        while let Some(&item) = items.get(index) {
            let present = worn.iter().any(|&w| same(w, item));
            if present && attempts < 2 {
                let _ = me.take_off(item.hash);
                attempts += 1;
                return Ok(Flow::Continue);
            }
            index += 1;
            attempts = 0;
        }
        let left = items.iter().filter(|&&i| worn.iter().any(|&w| same(w, i))).count();
        if left == 0 {
            finish(g, &state, "Removed");
        } else {
            finish(g, &state, &format!("The game kept {left} piece(s) on this character"));
        }
        Ok(Flow::Stop)
    });
}

pub fn restore(g: &Game<'_>, items: Vec<Item>, state: EditState) -> Result<()> {
    let me = g.player()?;
    begin(&state)?;
    let done_state = state.clone();
    let r = (|| {
        let fresh = Outfit::new(g)?;
        let outfit = if items.iter().all(|&i| add_item(g, fresh, i)) {
            fresh
        } else {
            // Some pieces won't go into a new outfit (a model's own body and head pieces among
            // them): edit what the character wears into the look instead, so those stay.
            fresh.release(g);
            let current = Outfit::of(g, &me)?;
            for have in current.items(g) {
                if !items.iter().any(|&piece| same(piece, have)) {
                    let _ = current.remove(g, have.hash);
                }
            }
            for &piece in &items {
                if !current.items(g).iter().any(|&have| same(have, piece)) {
                    let _ = add_item(g, current, piece);
                }
            }
            if current.items(g).is_empty() {
                current.release(g);
                return Err(Error::Refused("the look's pieces are no longer loaded"));
            }
            current
        };
        let expected = outfit.items(g);
        let (wait, wanted) = waits(&done_state);
        outfit.apply_owned_waiting(
            g,
            &me,
            Vec::new(),
            wait,
            wanted,
            move |have| includes(have, &expected),
            move |g, result| {
                match result {
                    Ok(()) => finish(g, &done_state, "Previous look restored"),
                    Err(e) => finish(g, &done_state, &format!("Couldn't restore the look ({e})")),
                }
                Ok(())
            },
        )
    })();
    if let Err(e) = r {
        finish(g, &state, &format!("Couldn't restore the look ({e})"));
    }
    Ok(())
}

/// Dresses the character in exactly `items`, with the outfit content tag `tag` on (the body
/// layers of another model's wardrobe need it), as one change.
pub fn dress_tagged(g: &Game<'_>, items: Vec<Item>, tag: u64, label: &'static str, state: EditState) -> Result<()> {
    let me = g.player()?;
    begin(&state)?;
    let done_state = state.clone();
    let result = (|| {
        let outfit = Outfit::new(g)?;
        if !zrox::appearance::with_outfit_tags(g, &[tag], || items.iter().all(|&item| add_item(g, outfit, item))) {
            outfit.release(g);
            return Err(Error::Refused("a body piece of this model isn't loaded"));
        }
        let keys: Vec<_> = items.iter().map(|&item| ward_item_key(item)).collect();
        outfit.apply_owned_with_tags(g, &me, alloc::vec![tag], move |worn| {
            keys.iter().all(|key| worn.iter().any(|&item| ward_item_key(item) == *key))
        }, move |g, result| {
            match result {
                Ok(()) => finish(g, &done_state, label),
                Err(e) => finish(g, &done_state, &format!("Couldn't change the look ({e})")),
            }
            Ok(())
        })
    })();
    if let Err(e) = result {
        finish(g, &state, &format!("Couldn't change the look ({e})"));
    }
    Ok(())
}

fn rollback(g: &Game<'_>, target: ScriptHandle, previous: Outfit, items: Vec<Item>, state: EditState, message: &str) {
    let Some(ped) = g.ped_from_handle(target) else {
        previous.release(g);
        finish(g, &state, message);
        return;
    };
    if items.is_empty()
        || ped
            .worn_items(g)
            .is_ok_and(|have| includes(&have, &items) && includes(&items, &have))
    {
        previous.release(g);
        finish(g, &state, message);
        return;
    }
    let notice = String::from(message);
    let done = state.clone();
    let r = previous.apply_owned(
        g,
        &ped,
        move |have| includes(have, &items),
        move |g, result| {
            if let Err(e) = result {
                finish(g, &done, &format!("{notice}. The previous look couldn't be restored ({e})"));
            } else {
                finish(g, &done, &notice);
            }
            Ok(())
        },
    );
    if let Err(e) = r {
        finish(g, &state, &format!("{message}. The previous look couldn't be restored ({e})"));
    }
}
