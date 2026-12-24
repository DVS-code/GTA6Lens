//! What peds wear: outfits and clothing items, through the game's own outfit commands.
//!
//! The game dresses a ped from **items** (each piece of clothing, hair and the like is one, named
//! by a hash, with a variant: a colour or style) and **outfits**, lists of items. A mod edits an
//! [`Outfit`] (start from what a ped wears, add, remove or restyle items), then
//! [`Outfit::apply`]s it: the game streams the items in and dresses the ped a moment later.
//!
//! ```ignore
//! let me = g.player()?;
//! let o = zrox::appearance::Outfit::of(g, &me)?;     // what the player wears now
//! let items = o.items(g);
//! o.remove(g, items[0].hash)?;                         // take one piece off
//! o.apply(g, &me, |_, r| { zrox::log!("dressed: {r:?}"); Ok(()) });
//! ```

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::Cell;

use zrox_rt::command::{self as raw, Args};
use zrox_rt::layout::game as cmd;

use crate::{Error, Game, Ped, Result, ScriptHandle};

/// What the game knows about a wardrobe item: its category hash and the values of its tags
/// (`key -> word hash`). See [`Game::item_wardrobe_info`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WardrobeInfo {
    pub exists: bool,
    pub category: u32,
}

impl Game<'_> {
    /// Whether the game defines the item, and its wardrobe category hash (0 if none).
    pub fn item_wardrobe_info(&self, hash: u32) -> WardrobeInfo {
        let exists = zrox_rt::engine::item_exists(hash);
        WardrobeInfo { exists, category: if exists { zrox_rt::engine::item_category(hash) } else { 0 } }
    }

    /// Whether the live item registry defines this exact variant.
    pub fn wardrobe_variant_exists(&self, item: Item) -> bool {
        zrox_rt::engine::item_has_variant(item.hash, item.variant)
    }

    /// Whether the item variant is tied to a body asset (see [`Game::prepare_item`]).
    pub fn item_body_tied(&self, item: Item) -> bool {
        zrox_rt::engine::item_variant_asset_record(item.hash, item.variant) != 0
    }

    /// The value of tag `key` of item `hash` (0 if none).
    pub fn item_tag(&self, hash: u32, key: u32) -> u32 {
        zrox_rt::engine::item_tag(hash, key)
    }

    /// Why the game's outfit command would refuse `item`, or `None` if it would take it. Variants
    /// tied to a body asset are made acceptable first (as the game does for the story character's
    /// own clothes), so after a restart a saved look goes on whole.
    pub fn prepare_item(&self, item: Item) -> Option<&'static str> {
        if !zrox_rt::engine::item_exists(item.hash) {
            // Possibly a whole outfit (the command takes those too): let the game decide.
            return None;
        }
        if !zrox_rt::engine::item_has_variant(item.hash, item.variant) {
            return Some("the item has no such variant");
        }
        // SAFETY: inside the hook (a `Game` exists only there).
        unsafe { zrox_rt::engine::outfit_allow_variant(item.hash, item.variant) };
        None
    }
}

/// How long [`Outfit::apply`] waits for the game to stream the items in.
pub const APPLY_TIMEOUT_MS: u64 = 10_000;

/// How long an outfit change waits: for the game to stream the items in, then for the ped to
/// change once asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    pub load_ms: u64,
    pub change_ms: u64,
}

/// What [`Outfit::apply_owned_waiting`] ends with when a newer change took its place.
pub const REPLACED: Error = Error::Refused("a newer change took its place");

impl Wait {
    /// What [`Outfit::apply`] waits.
    pub const FULL: Wait = Wait { load_ms: APPLY_TIMEOUT_MS, change_ms: APPLY_TIMEOUT_MS };
}

/// A clothing item (or a whole outfit, where an item is accepted): its hash and variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Item {
    pub hash: u32,
    pub variant: u32,
}

impl Item {
    fn slot(self) -> u64 {
        self.hash as u64 | (self.variant as u64) << 32
    }
}

/// An outfit the game holds for this mod: a list of items. Copyable; [`Outfit::release`] it when
/// done (the game has a few hundred for everyone). Dropping it does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Outfit {
    handle: u32,
}

fn ped_handle(p: &Ped<'_>) -> Result<ScriptHandle> {
    p.entity().handle()
}

impl Outfit {
    /// A new, empty outfit.
    pub fn new(g: &Game<'_>) -> Result<Outfit> {
        // SAFETY: () -> u32.
        let h = unsafe { raw::call(&cmd::OUTFIT_CREATE, &Args::new(), 1) }.u32();
        if h & 0xFFFF == 0xFFFF {
            return Err(Error::Refused("no free outfit"));
        }
        let mut state = g.state().borrow_mut();
        if !state.outfits.contains(&h) {
            state.outfits.push(h);
        }
        Ok(Outfit { handle: h })
    }

    /// A new outfit holding everything `ped` wears now.
    pub fn of(g: &Game<'_>, ped: &Ped<'_>) -> Result<Outfit> {
        let o = Outfit::new(g)?;
        o.capture(ped, &cmd::OUTFIT_CAPTURE_PED).inspect_err(|_| o.release(g))?;
        Ok(o)
    }

    fn capture(self, ped: &Ped<'_>, mode: &zrox_rt::layout::Command) -> Result<()> {
        let mut a = Args::new();
        a.handle(ped_handle(ped)?).u32(self.handle);
        // SAFETY: (Handle ped, u32 outfit) -> bool.
        if unsafe { raw::call(mode, &a, 1) }.bool() {
            Ok(())
        } else {
            Err(Error::Refused("the ped's clothes can't be read"))
        }
    }

    /// The game's handle for it.
    pub fn handle(self) -> u32 {
        self.handle
    }

    /// Its items (empty once released).
    pub fn items(self, _: &Game<'_>) -> Vec<Item> {
        // SAFETY: inside the hook; a stale handle reads as `None`.
        unsafe { zrox_rt::engine::outfit_items(self.handle) }
            .unwrap_or_default()
            .into_iter()
            .map(|[hash, variant]| Item { hash, variant })
            .collect()
    }

    fn edit(self, c: &zrox_rt::layout::Command, value: u64, what: &'static str) -> Result<()> {
        let mut a = Args::new();
        a.u32(self.handle).u64(value);
        // SAFETY: (u32 outfit, u64 or u32 value) -> bool.
        if unsafe { raw::call(c, &a, 1) }.bool() {
            Ok(())
        } else {
            Err(Error::Refused(what))
        }
    }

    /// Adds an item (or all the items of an outfit, by the outfit's hash).
    pub fn add(self, _: &Game<'_>, item: Item) -> Result<()> {
        self.edit(&cmd::OUTFIT_ADD_ITEM, item.slot(), "the game has no such item, or it doesn't fit")
    }

    /// Removes the item with this hash.
    pub fn remove(self, _: &Game<'_>, hash: u32) -> Result<()> {
        self.edit(&cmd::OUTFIT_REMOVE_ITEM, hash as u64, "the outfit has no such item")
    }

    /// Changes the variant of an item the outfit already holds.
    pub fn set_variant(self, _: &Game<'_>, item: Item) -> Result<()> {
        self.edit(&cmd::OUTFIT_SET_ITEM_VARIANT, item.slot(), "the outfit has no such item or variant")
    }

    fn request_id(self) -> [u64; 2] {
        let mut a = Args::new();
        a.u32(self.handle);
        // SAFETY: (u32 outfit) -> 12-byte request id in two slots.
        let r = unsafe { raw::call(&cmd::OUTFIT_REQUEST_ID, &a, 2) };
        [r.0[0], r.0[1] & 0xFFFF_FFFF]
    }

    /// Asks the game to stream the outfit's items in now (without dressing anyone), so a later
    /// change to them is quick. Release the outfit when done with it.
    pub fn stream(self, _: &Game<'_>) -> bool {
        // SAFETY: inside the hook (a `Game` exists only there), with this live outfit.
        unsafe { zrox_rt::engine::outfit_request(self.handle) }
    }

    /// Whether the items asked for with [`Outfit::stream`] are in.
    pub fn loaded(self, _: &Game<'_>) -> bool {
        self.is_loaded()
    }

    fn is_loaded(self) -> bool {
        let id = self.request_id();
        let mut a = Args::new();
        a.u64(id[0]).u64(id[1]);
        // SAFETY: (12-byte request id in two slots) -> bool.
        unsafe { raw::call(&cmd::OUTFIT_REQUEST_IS_LOADED, &a, 1) }.bool()
    }

    /// Dresses `ped` in the outfit: the game streams its items in and changes the ped over the
    /// next frames; `done(g, result)` runs once the ped wears exactly the outfit (each stage
    /// within [`APPLY_TIMEOUT_MS`]). The game dresses the ped from a copy, so the outfit stays this
    /// mod's to edit, apply again or release.
    pub fn apply(
        self,
        g: &Game<'_>,
        ped: &Ped<'_>,
        done: impl FnOnce(&Game<'_>, Result<()>) -> Result<()> + 'static,
    ) -> Result<()> {
        // The game streams an outfit in once: dress the ped from a copy, so this one can be
        // edited and applied again.
        let items = self.items(g);
        if items.is_empty() {
            return Err(Error::InvalidArgument("the outfit is empty"));
        }
        let copy = Outfit::new(g)?;
        for &i in &items {
            if let Err(e) = copy.add(g, i) {
                copy.release(g);
                return Err(e);
            }
        }
        let mut want = items;
        want.sort_unstable_by_key(item_key);
        copy.apply_owned(g, ped, move |have| {
            let mut have = have.to_vec();
            have.sort_unstable_by_key(item_key);
            have == want
        }, done)
    }

    /// Streams and applies this outfit, releasing its handle on every path. The caller supplies
    /// the changes to verify against the game's captured appearance after the request.
    pub fn apply_owned(
        self,
        g: &Game<'_>,
        ped: &Ped<'_>,
        changed: impl Fn(&[Item]) -> bool + 'static,
        done: impl FnOnce(&Game<'_>, Result<()>) -> Result<()> + 'static,
    ) -> Result<()> {
        self.apply_owned_with_tags(g, ped, Vec::new(), changed, done)
    }

    /// Applies an outfit whose items can include model-specific content tags.
    pub fn apply_owned_with_tags(
        self,
        g: &Game<'_>,
        ped: &Ped<'_>,
        tags: Vec<u64>,
        changed: impl Fn(&[Item]) -> bool + 'static,
        done: impl FnOnce(&Game<'_>, Result<()>) -> Result<()> + 'static,
    ) -> Result<()> {
        self.apply_owned_waiting(g, ped, tags, Wait::FULL, || true, changed, done)
    }

    /// [`Outfit::apply_owned_with_tags`] with its own waits. While the items stream in, the
    /// change is dropped (with [`REPLACED`]) as soon as `wanted()` turns false, so a newer
    /// change need not wait for it.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_owned_waiting(
        self,
        g: &Game<'_>,
        ped: &Ped<'_>,
        tags: Vec<u64>,
        wait: Wait,
        wanted: impl Fn() -> bool + 'static,
        changed: impl Fn(&[Item]) -> bool + 'static,
        done: impl FnOnce(&Game<'_>, Result<()>) -> Result<()> + 'static,
    ) -> Result<()> {
        let target = ped_handle(ped).inspect_err(|_| self.release(g))?;
        if self.items(g).is_empty() {
            self.release(g);
            return Err(Error::InvalidArgument("the outfit is empty"));
        }
        // SAFETY: inside the hook, with this live outfit.
        if !with_outfit_tags(g, &tags, || unsafe { zrox_rt::engine::outfit_request(self.handle) }) {
            self.release(g);
            return Err(Error::Refused("the game won't stream the outfit"));
        }
        let finish = move |g: &Game<'_>, r: Result<()>| {
            self.release(g);
            done(g, r)
        };
        let dropped = Rc::new(Cell::new(false));
        let dropped_check = dropped.clone();
        // Once the items are in: ask the ped to wear them and wait for it to.
        let step = move |g: &Game<'_>, loaded: bool| -> Result<()> {
            if dropped.get() {
                return finish(g, Err(REPLACED));
            }
            if !loaded {
                return finish(g, Err(Error::Refused("the outfit didn't stream in in time")));
            }
            if g.ped_from_handle(target).is_none() {
                return finish(g, Err(Error::EntityGone));
            }
            let id = self.request_id();
            let mut a = Args::new();
            a.handle(target).u64(id[0]).u64(id[1]).bool(false);
            // SAFETY: (Handle ped, 12-byte request id in two slots, bool) -> bool.
            if !with_outfit_tags(g, &tags, || unsafe { raw::call(&cmd::PED_APPLY_OUTFIT_REQUEST, &a, 1) }.bool()) {
                return finish(g, Err(Error::Refused("the ped didn't accept the appearance request")));
            }
            g.when(wait.change_ms, move |g| {
                g.ped_from_handle(target).is_none_or(|p| {
                    with_outfit_tags(g, &tags, || p.worn_items(g)).is_ok_and(|have| changed(&have))
                })
            }, move |g, dressed| {
                let result = if g.ped_from_handle(target).is_none() {
                    Err(Error::EntityGone)
                } else if dressed {
                    Ok(())
                } else {
                    Err(Error::Refused("the ped didn't change in time"))
                };
                finish(g, result)
            });
            Ok(())
        };
        // Items already in (streamed ahead, or worn a moment ago) go on now, not a frame later.
        if wanted() && self.is_loaded() {
            return step(g, true);
        }
        g.when(wait.load_ms, move |_| {
            if !wanted() {
                dropped_check.set(true);
                return true;
            }
            self.is_loaded()
        }, step);
        Ok(())
    }

    /// Gives the outfit back to the game.
    pub fn release(self, g: &Game<'_>) {
        let mut state = g.state().borrow_mut();
        let Some(index) = state.outfits.iter().position(|&h| h == self.handle) else { return };
        state.outfits.swap_remove(index);
        if state.outfit_snapshot == Some(self) {
            state.outfit_snapshot = None;
        }
        drop(state);
        release_handle(self.handle);
    }
}

fn release_handle(handle: u32) {
    let mut a = Args::new();
    a.u32(handle);
    // SAFETY: (u32 outfit).
    unsafe { raw::call(&cmd::OUTFIT_RELEASE, &a, 0) };
}

/// Enables tags just for a synchronous outfit operation and restores the prior set.
pub fn with_outfit_tags<T>(_: &Game<'_>, tags: &[u64], operation: impl FnOnce() -> T) -> T {
    let mut enabled = Vec::new();
    for &tag in tags {
        if zrox_rt::engine::outfit_tag_enabled(tag) == Some(false) {
            zrox_rt::engine::set_outfit_tag(tag, true);
            enabled.push(tag);
        }
    }
    let result = operation();
    for tag in enabled.into_iter().rev() {
        zrox_rt::engine::set_outfit_tag(tag, false);
    }
    result
}

pub(crate) fn release_owned(g: &Game<'_>) {
    let handles = {
        let mut state = g.state().borrow_mut();
        state.outfit_snapshot = None;
        core::mem::take(&mut state.outfits)
    };
    for handle in handles {
        release_handle(handle);
    }
}

fn item_key(item: &Item) -> (u32, u32) {
    (item.hash, item.variant)
}

impl Ped<'_> {
    /// Captures the current item IDs and variants and returns the temporary outfit to the game.
    pub fn worn_items(&self, g: &Game<'_>) -> Result<Vec<Item>> {
        self.capture_items(g, &cmd::OUTFIT_CAPTURE_PED)
    }

    /// Captures the game's appearance collection, including model components.
    pub fn appearance_items(&self, g: &Game<'_>) -> Result<Vec<Item>> {
        self.capture_items(g, &cmd::OUTFIT_CAPTURE_APPEARANCE)
    }

    /// Captures the base outfit defined for this ped.
    pub fn base_outfit_items(&self, g: &Game<'_>) -> Result<Vec<Item>> {
        self.capture_items(g, &cmd::OUTFIT_CAPTURE_BASE)
    }

    fn capture_items(&self, g: &Game<'_>, mode: &zrox_rt::layout::Command) -> Result<Vec<Item>> {
        let cached = g.state().borrow().outfit_snapshot;
        let snapshot = match cached {
            Some(snapshot) => snapshot,
            None => {
                let snapshot = Outfit::new(g)?;
                g.state().borrow_mut().outfit_snapshot = Some(snapshot);
                snapshot
            }
        };
        // Capture replaces the contents of the collection. No streaming request ever owns this
        // scratch slot, so it can be reused for polling or scanning without churning the pool.
        if let Err(error) = snapshot.capture(self, mode) {
            // Reloading a save can reinitialize the native outfit pool.
            if unsafe { zrox_rt::engine::outfit_items(snapshot.handle) }.is_some() {
                return Err(error);
            }
            snapshot.release(g);
            let replacement = Outfit::new(g)?;
            g.state().borrow_mut().outfit_snapshot = Some(replacement);
            replacement.capture(self, mode)?;
            return Ok(replacement.items(g));
        }
        Ok(snapshot.items(g))
    }

    /// Whether the ped wears this item (or every item of this outfit).
    pub fn is_wearing(&self, hash: u32) -> Result<bool> {
        let mut a = Args::new();
        a.handle(ped_handle(self)?).u32(hash);
        // SAFETY: (Handle ped, u32 hash) -> bool.
        Ok(unsafe { raw::call(&cmd::PED_IS_WEARING, &a, 1) }.bool())
    }

    /// Takes an item (or an outfit's items) off the ped right away.
    pub fn take_off(&self, hash: u32) -> Result<()> {
        let mut a = Args::new();
        a.handle(ped_handle(self)?).u32(hash);
        // SAFETY: (Handle ped, u32 hash).
        unsafe { raw::call(&cmd::PED_STRIP_ITEM, &a, 0) };
        Ok(())
    }
}
