//! Category browsing and full ped creation for the Model Changer and saved characters.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use zrox::appearance::{Item, Outfit};
use zrox::{Error, Flow, Game, Model, Page, Result, Row, ScriptHandle, Vec3};

use crate::{looks, openvi_assets, person_label, say, ward_item_key, wardrobe};

const ARCHIVE_NAMES: &str = include_str!("ped-model-names.txt");
const CATEGORIES: [&str; 9] = [
    "Story Characters", "Player Models", "Ambient Female", "Ambient Male", "Police & Law",
    "Gangs", "Animals", "Service & Workers", "Mission & Other",
];
pub const PERSISTENT: u32 = 376;
pub const STORY: [(&str, u32); 22] = [
    ("Jason", 0x072B_3FF4), ("Lucia", 0xD058_819F), ("Chester", 0x89F3_B0F2),
    ("Shanese", 0xBF10_39AF), ("Vicki", 0xE71C_90BB), ("Vinny", 0x48AF_935A),
    ("DJ BD", 0x0862_229A), ("DJ Tipdollaz", 0x7793_429D),
    ("Story Record 9", 0x262B_0CC1), ("Story Record 10", 0x3075_8620),
    ("Story Record 11", 0x3C9C_B639), ("Story Record 12", 0x02E1_BBB1),
    ("Story Record 13", 0x0DAA_44C8), ("Story Record 14", 0x3B76_7561),
    ("Story Record 15", 0x5DB8_F15E), ("Story Record 16", 0x7E65_27FF),
    ("Story Record 17", 0xD22B_5422), ("Story Record 18", 0x032E_1164),
    ("Story Record 19", 0x187E_483A), ("Story Record 20", 0x2754_65E6),
    ("Story Record 21", 0x5074_56D5), ("Story Record 22", 0x7251_6FA9),
];
pub const FIRST_CATEGORY: usize = 9;
/// The saved choice of the Stay Jason / Lucia switch.
pub const STORY_IDENTITY_KEY: &str = "pref.story_identity";
/// A model's preset outfits (the looks the game dresses it in), to play as it in one of them.
pub const OUTFITS: u32 = 474;

struct Entry {
    model: Model,
    asset: &'static str,
    label: String,
    category: usize,
    available: bool,
}

#[derive(Default)]
pub struct ModelChanger {
    entries: Vec<Entry>,
    list: Vec<(Model, bool)>,
    category: Option<usize>,
    show_unavailable: bool,
    staged: Rc<Cell<Option<ScriptHandle>>>,
    /// The model whose outfits page is open, and the look index of each preset row.
    outfit_model: Option<Model>,
    outfit_looks: Vec<usize>,
    /// Each model's complete, distinct preset looks (worked out once).
    presets: BTreeMap<u64, Vec<usize>>,
}

/// A look piece's slot and mesh, from the model's own archived wardrobe.
fn archived_part(model: Model, item: Item) -> (u32, &'static str) {
    openvi_assets::model(model)
        .and_then(|assets| assets.part(item))
        .map(|part| (part.slot, part.drawable))
        .or_else(|| openvi_assets::wardrobe_item(item).map(|part| (part.slot, part.drawable)))
        .unwrap_or((0, ""))
}

/// The looks the game dresses `model` in that are complete (head, top and bottoms) and
/// distinct, by index.
fn preset_looks(model: Model) -> Vec<usize> {
    let Some(assets) = openvi_assets::model(model) else { return Vec::new() };
    let mut seen: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut looks = Vec::new();
    for look in 0..assets.outfits as usize {
        let items: Vec<Item> = assets.look(look).collect();
        let parts = items.iter().fold(0, |parts, &item| {
            let (slot, mesh) = archived_part(model, item);
            parts | wardrobe::npc_appearance_bits(slot, mesh)
        });
        if items.is_empty() || parts != wardrobe::DRESSED_NPC {
            continue;
        }
        let mut key: Vec<_> = items.iter().copied().map(ward_item_key).collect();
        key.sort_unstable();
        if !seen.contains(&key) {
            seen.push(key);
            looks.push(look);
        }
    }
    looks
}

/// The names of a look's clothing, most visible first ("Tank Top 2", "Denim Shorts 1").
fn look_pieces(model: Model, items: &[Item]) -> Vec<String> {
    let mut pieces: Vec<(u8, String)> = Vec::new();
    for &item in items {
        let (slot, drawable) = archived_part(model, item);
        if !wardrobe::is_clothing(slot, drawable) {
            continue;
        }
        let name = crate::garment_names::catalog_label(item.hash).name.map(String::from)
            .or_else(|| crate::garment_names::mesh_label(drawable));
        let Some(name) = name else { continue };
        // Tops and full outfits first, then legs, then the rest.
        let order = match wardrobe::npc_appearance_bits(slot, drawable) {
            0b110 => 0,
            0b010 => 1,
            0b100 => 2,
            _ => 3,
        };
        if !pieces.iter().any(|(_, have)| *have == name) {
            pieces.push((order, name));
        }
    }
    pieces.sort_by_key(|(order, _)| *order);
    pieces.into_iter().map(|(_, name)| name).collect()
}

fn category(model: Model, name: &str) -> usize {
    if name.starts_with("cs_") || model.hash() == 0x9546_0BFD_B390_7738 {
        0
    } else if name.contains("player") || crate::CHARACTERS[..2].iter().any(|(_, m)| *m == model) {
        1
    } else if name.starts_with("a_c_")
        || (name.starts_with("cr") && name.as_bytes().get(3) == Some(&b'_'))
        || openvi_assets::model(model).is_some_and(|m| m.fit == 0x80)
        || crate::catalog_data::PEDS.iter().any(|&(key, kind, _)| key == model.hash() && kind == 0)
    {
        6
    } else if ["polic", "sheriff", "_cop", "swat", "trooper", "deputy", "marshal", "ranger", "dispatch", "_agents", "mutandis"]
        .iter().any(|key| name.contains(key))
    {
        4
    } else if name.starts_with("g_") {
        5
    } else if name.starts_with("a_f_") {
        2
    } else if name.starts_with("a_m_") {
        3
    } else if name.starts_with("s_") {
        7
    } else {
        8
    }
}

impl ModelChanger {
    fn refresh_catalog(&mut self, g: &Game<'_>) {
        let mut models = g.ped_models();
        if models.is_empty() {
            return;
        }
        models.dedup();
        let aliases: BTreeMap<_, _> = ARCHIVE_NAMES.lines()
            .filter_map(|name| Model::from_asset_name(name).map(|model| (model, name))).collect();
        self.entries = models.iter().copied().map(|model| (model, true))
            .chain(aliases.keys().copied().filter(|model| models.binary_search(model).is_err()).map(|model| (model, false)))
            .map(|(model, available)| {
                let asset = aliases.get(&model).copied().or_else(|| openvi_assets::model_name(model)).unwrap_or("");
                let label = if crate::person_name(model).is_some() || asset.is_empty() {
                    person_label(model)
                } else {
                    asset_label(asset)
                };
                Entry { model, asset, label, category: category(model, asset), available }
            }).collect();
        self.entries.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.model.cmp(&b.model)));
    }

    pub fn page(&mut self, g: &Game<'_>) -> Page {
        if self.entries.is_empty() {
            self.refresh_catalog(g);
        }
        let current = g.player().and_then(|p| p.model()).ok().map(person_label).unwrap_or_default();
        let mut rows = alloc::vec![
            Row::action("Restore Original Character").detail(current)
                .description("Return to the character you controlled before the first swap."),
            Row::submenu("Search All Models").description("Search by name, archive name, or model ID."),
            Row::action("Play As The Nearest Person").description("Load the closest person's model and outfit."),
            Row::submenu("People Seen"),
            Row::submenu("Inspect Nearest Person"),
            Row::submenu("Nearby NPC Inspector"),
            Row::submenu("Persistent Story Characters").description("Use the model held by a named story record."),
            Row::toggle("Show Unavailable Models", self.show_unavailable)
                .description("Include known archive names the current game does not list as ped models."),
            Row::toggle("Stay Jason / Lucia", g.store().get_bool(STORY_IDENTITY_KEY).unwrap_or(true))
                .description("A model you play as is still Jason or Lucia to the game: their phone, contacts and money. Turn off if the game misbehaves; it applies from the next model change."),
        ];
        rows.extend(CATEGORIES.iter().enumerate().map(|(category, &name)| {
            let count = self.entries.iter().filter(|e| e.category == category && (e.available || self.show_unavailable)).count();
            Row::submenu(name).detail(format!("{count}"))
        }));
        Page::new(crate::PEOPLE, "Model Changer", rows)
    }

    pub fn show_unavailable(&mut self, enabled: bool) {
        self.show_unavailable = enabled;
    }

    pub fn open_list(&mut self, category: Option<usize>) -> Page {
        self.category = category;
        self.list_page("")
    }

    pub fn list_page(&mut self, query: &str) -> Page {
        self.list.clear();
        let query = query.trim().to_ascii_lowercase();
        let hex = query.trim_start_matches("0x");
        let model = Model::from_asset_name(&query);
        let listed: Vec<(Model, bool, String, &'static str)> = self.entries.iter().filter(|entry| {
            (entry.available || self.show_unavailable)
                && self.category.is_none_or(|category| category == entry.category)
                && (query.is_empty() || entry.label.to_ascii_lowercase().contains(&query)
                    || entry.asset.contains(&query) || Some(entry.model) == model
                    || hex.bytes().all(|b| b.is_ascii_hexdigit()) && format!("{:016x}", entry.model.hash()).starts_with(hex))
        }).map(|entry| (entry.model, entry.available, entry.label.clone(), entry.asset)).collect();
        let rows = listed.into_iter().map(|(model, available, label, asset)| {
            self.list.push((model, available));
            if !available {
                return Row::action(label).detail("Unavailable").description("The current game does not offer this model.");
            }
            // Several outfits: a page of them opens (marked like any other page).
            match self.preset_count(model) {
                n if n >= 2 => Row::submenu(label).detail(format!("{n} Outfits"))
                    .description(format!("Pick one of this model's {n} outfits to play as it. {asset}")),
                _ => Row::action(label).description(format!("Play as this model. {asset}")),
            }
        }).collect();
        let title = self.category.and_then(|c| CATEGORIES.get(c).copied()).unwrap_or("Search All Models");
        Page::new(crate::PEOPLE_ALL, title, rows).with_search()
    }

    /// How many preset outfits a model has (worked out once; 0 for Jason and Lucia, whose own
    /// wardrobe is in Clothes & Customization).
    fn preset_count(&mut self, model: Model) -> usize {
        if crate::CHARACTERS[..2].iter().any(|(_, m)| *m == model) {
            return 0;
        }
        self.presets.entry(model.hash()).or_insert_with(|| preset_looks(model)).len()
    }

    /// The page of a model's preset outfits, when the game dresses it in more than one; `None`
    /// (play as it at once) otherwise.
    pub fn outfits_page(&mut self, _g: &Game<'_>, model: Model) -> Option<Page> {
        if self.preset_count(model) < 2 {
            return None;
        }
        let assets = openvi_assets::model(model)?;
        let presets: Vec<(usize, Vec<String>)> = self.presets.get(&model.hash())?.iter()
            .map(|&look| (look, look_pieces(model, &assets.look(look).collect::<Vec<_>>())))
            .collect();
        self.outfit_model = Some(model);
        self.outfit_looks = presets.iter().map(|(look, _)| *look).collect();
        let mut rows = alloc::vec![Row::action("Game's Pick")
            .description("Play as this model in an outfit the game picks, as it dresses people on the street.")];
        rows.extend(presets.iter().enumerate().map(|(n, (_, pieces))| {
            let label = match pieces.as_slice() {
                [] => format!("Outfit {}", n + 1),
                [one] => one.clone(),
                [one, two, ..] => format!("{one} & {two}"),
            };
            Row::action(label).detail(format!("Outfit {}", n + 1))
                .description(if pieces.is_empty() { String::from("Play as this model in this outfit.") } else { pieces.join(", ") })
        }));
        Some(Page::new(OUTFITS, person_label(model), rows).with_verbatim_text())
    }

    /// Plays as the outfits page's model in the chosen preset (row 0: the game's pick).
    pub fn play_outfit(&self, g: &Game<'_>, row: usize, state: looks::EditState) -> Result<()> {
        let model = self.outfit_model.ok_or(Error::NotFound)?;
        let saved = match row.checked_sub(1) {
            None => Vec::new(),
            Some(n) => {
                let look = *self.outfit_looks.get(n).ok_or(Error::NotFound)?;
                openvi_assets::model(model).ok_or(Error::NotFound)?.look(look).collect()
            }
        };
        let name = if row == 0 { person_label(model) } else { format!("{} (Outfit {row})", person_label(model)) };
        self.load(g, model, name, saved, true, state)
    }

    pub fn selection(&self, row: usize) -> Result<Model> {
        match self.list.get(row) {
            Some(&(model, true)) => Ok(model),
            Some(&(_, false)) => Err(Error::Refused("this model is unavailable in the current game")),
            None => Err(Error::NotFound),
        }
    }

    pub fn cleanup(&self) -> impl Fn(&Game<'_>) + 'static {
        let staged = self.staged.clone();
        move |g| {
            if let Some(ped) = staged.take().and_then(|handle| g.ped_from_handle(handle)) {
                let _ = ped.entity().delete();
            }
        }
    }

    pub fn play_persistent(&self, g: &Game<'_>, row: usize, state: looks::EditState) -> Result<()> {
        let &(name, hash) = STORY.get(row).ok_or(Error::NotFound)?;
        if let Some(ped) = g.story_ped(hash, true) {
            return self.load(g, ped.model()?, String::from(name), Vec::new(), true, state);
        }
        looks::begin(&state)?;
        let staged = self.staged.clone();
        g.when(4_000, move |g| g.story_ped(hash, false).is_some(), move |g, _| {
            let Some(model) = g.story_ped(hash, false).and_then(|p| p.model().ok()) else {
                looks::finish(g, &state, &format!("{name} is unavailable at this point in the story"));
                return Ok(());
            };
            let mut status = state.get();
            status.pending = false;
            state.set(status);
            ModelChanger { staged, ..Self::default() }.load(g, model, String::from(name), Vec::new(), true, state)
        });
        Ok(())
    }

    pub fn load(
        &self, g: &Game<'_>, model: Model, name: String, saved: Vec<Item>, play: bool, state: looks::EditState,
    ) -> Result<()> {
        let me = g.player()?;
        let current = me.handle()?;
        if play && saved.is_empty() && !state.get().pending {
            if g.original_player_model() == Some(model) {
                return g.restore_player_model();
            }
            if me.model()? == model {
                say(g, "This model is already active");
                return Ok(());
            }
        }
        let at = if play { me.position()? + Vec3::new(0.0, 0.0, 0.5) } else { me.ahead(3.0)? };
        let heading = me.heading()?;
        looks::begin(&state)?;
        say(g, &format!("Loading {name}…"));
        let staged = self.staged.clone();
        let loading = state.clone();
        let result = spawn_dressed(g, model, at, heading, move |g, result| {
            let handle = match result {
                Ok(handle) => handle,
                Err(error) => {
                    looks::finish(g, &loading, &format!("Couldn't load {name} ({error})"));
                    return Ok(());
                }
            };
            let Some(ped) = g.ped_from_handle(handle) else {
                looks::finish(g, &loading, &format!("{name} disappeared during creation"));
                return Ok(());
            };
            let owner = play.then_some(current);
            if saved.is_empty() {
                finish(g, &loading, &name, handle, owner, Ok(()));
                return Ok(());
            }
            staged.set(Some(handle));
            let _ = ped.entity().set_visible(false);
            let _ = ped.entity().freeze(true);
            let defaults = ped.worn_items(g).unwrap_or_default();
            let wanted = with_default_body(g, model, saved, &defaults);
            let deadline = g.now_ms() + 6_000;
            g.every(200, move |g| {
                let Some(ped) = g.ped_from_handle(handle) else {
                    staged.set(None);
                    looks::finish(g, &loading, &format!("{name} disappeared while loading the saved look"));
                    return Ok(Flow::Stop);
                };
                if g.now_ms() >= deadline {
                    staged.set(None);
                    finish(g, &loading, &name, handle, owner, Err(Error::Refused("the saved outfit assets could not be restored")));
                    return Ok(Flow::Stop);
                }
                let Ok(outfit) = Outfit::new(g) else { return Ok(Flow::Continue) };
                if !wanted.iter().all(|&item| looks::add_item(g, outfit, item)) {
                    outfit.release(g);
                    return Ok(Flow::Continue);
                }
                let keys: Vec<_> = wanted.iter().copied().map(ward_item_key).collect();
                let (staged, loading, name) = (staged.clone(), loading.clone(), name.clone());
                let callback_state = loading.clone();
                let callback_name = name.clone();
                let callback_stage = staged.clone();
                if let Err(error) = outfit.apply_owned(g, &ped, move |have| {
                    keys.iter().all(|key| have.iter().any(|&item| ward_item_key(item) == *key))
                }, move |g, result| {
                    if result.is_err() {
                        callback_stage.set(None);
                        finish(g, &callback_state, &callback_name, handle, owner, result);
                        return Ok(());
                    }
                    // Look state can update before new drawables finish building.
                    let settle = g.now_ms() + 200;
                    g.when(4_000, move |g| g.now_ms() >= settle
                        && g.ped_from_handle(handle).is_none_or(|p| p.ready_to_render().unwrap_or(false)),
                        move |g, ready| {
                            callback_stage.set(None);
                            let result = if ready { Ok(()) } else { Err(Error::Refused("the saved look did not finish rendering")) };
                            finish(g, &callback_state, &callback_name, handle, owner, result);
                            Ok(())
                        });
                    Ok(())
                }) {
                    staged.set(None);
                    finish(g, &loading, &name, handle, owner, Err(error));
                }
                Ok(Flow::Stop)
            });
            Ok(())
        });
        if let Err(error) = result {
            looks::finish(g, &state, &format!("Couldn't start character creation ({error})"));
        }
        Ok(())
    }
}

/// If the current scene has no script that can run the async factory, use a complete outfit
/// from this exact model. Never take control of a bare synchronous spawn.
pub fn spawn_dressed(
    g: &Game<'_>, model: Model, at: Vec3, heading: f32,
    done: impl FnOnce(&Game<'_>, Result<ScriptHandle>) -> Result<()> + 'static,
) -> Result<()> {
    g.spawn_ped_async(model, at, heading, move |g, result| {
        if !matches!(result, Err(Error::Refused("no running game script can create a ped yet"))) {
            return done(g, result);
        }
        let is_complete = |items: &[Item]| {
            items.iter().fold(0, |parts, &item| {
                let (slot, mesh) = wardrobe::part(g, model, item);
                parts | wardrobe::npc_appearance_bits(slot, mesh)
            }) == wardrobe::DRESSED_NPC
        };
        let donor = g.peds_near(at, 60.0).into_iter()
            .filter(|p| p.model().ok() == Some(model))
            .filter_map(|p| p.worn_items(g).ok())
            .find(|items| is_complete(items));
        let recipe = donor.or_else(|| {
            let assets = openvi_assets::model(model)?;
            (0..assets.outfits as usize).map(|i| assets.look(i).collect::<Vec<_>>())
                .find(|items| is_complete(items))
        });
        let Some(recipe) = recipe else {
            return done(g, Err(Error::Refused("this scene cannot create the ped and no complete outfit is available for this model")));
        };
        if let Err(error) = g.request_model(model) {
            return done(g, Err(error));
        }
        g.when(6_000, move |g| g.is_model_loaded(model).unwrap_or(false), move |g, loaded| {
            let result = if loaded { g.spawn_ped(model, at, heading) } else { Err(Error::ModelNotLoaded) };
            g.release_model(model);
            let ped = match result {
                Ok(ped) => ped,
                Err(error) => return done(g, Err(error)),
            };
            let setup = (|| {
                let handle = ped.handle()?;
                ped.entity().set_visible(false)?;
                ped.entity().freeze(true)?;
                let outfit = Outfit::new(g)?;
                if !recipe.iter().all(|&item| looks::add_item(g, outfit, item)) {
                    outfit.release(g);
                    return Err(Error::Refused("the model's outfit assets could not be assembled"));
                }
                Ok((handle, outfit))
            })();
            let (handle, outfit) = match setup {
                Ok(pair) => pair,
                Err(error) => {
                    let _ = ped.entity().delete();
                    return done(g, Err(error));
                }
            };
            let done = Rc::new(Cell::new(Some(done)));
            let callback = done.clone();
            let wanted: Vec<_> = recipe.into_iter().map(ward_item_key).collect();
            if let Err(error) = outfit.apply_owned(g, &ped, move |have| {
                wanted.iter().all(|key| have.iter().any(|&i| ward_item_key(i) == *key))
            }, move |g, result| {
                let Some(done) = callback.take() else { return Ok(()) };
                if let Err(error) = result {
                    if let Some(ped) = g.ped_from_handle(handle) {
                        let _ = ped.entity().delete();
                    }
                    return done(g, Err(error));
                }
                let settle = g.now_ms() + 200;
                g.when(5_000, move |g| g.now_ms() >= settle
                    && g.ped_from_handle(handle).is_none_or(|p| p.ready_to_render().unwrap_or(false)),
                    move |g, ready| {
                        let Some(ped) = g.ped_from_handle(handle) else { return done(g, Err(Error::EntityGone)) };
                        if !ready {
                            let _ = ped.entity().delete();
                            return done(g, Err(Error::Refused("the model's outfit did not finish rendering")));
                        }
                        let _ = ped.entity().reset_alpha();
                        let _ = ped.entity().set_visible(true);
                        let _ = ped.entity().freeze(false);
                        done(g, Ok(handle))
                    });
                Ok(())
            }) {
                let _ = ped.entity().delete();
                if let Some(done) = done.take() {
                    return done(g, Err(error));
                }
            }
            Ok(())
        });
        Ok(())
    })
}

fn asset_label(asset: &str) -> String {
    let mut label = String::new();
    for word in asset.strip_prefix("cs_").unwrap_or(asset).split('_').filter(|word| !word.is_empty()) {
        if !label.is_empty() {
            label.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            label.push(first.to_ascii_uppercase());
        }
        label.push_str(chars.as_str());
    }
    label
}

fn with_default_body(g: &Game<'_>, model: Model, mut saved: Vec<Item>, defaults: &[Item]) -> Vec<Item> {
    let region = |item| {
        let (slot, drawable) = wardrobe::part(g, model, item);
        wardrobe::core_region(slot, drawable)
    };
    let covered: Vec<_> = saved.iter().copied().filter_map(region).collect();
    saved.extend(defaults.iter().copied().filter(|&item| region(item).is_some_and(|r| !covered.contains(&r))));
    saved
}

fn finish(g: &Game<'_>, state: &looks::EditState, name: &str, handle: ScriptHandle, owner: Option<ScriptHandle>, result: Result<()>) {
    let ped = g.ped_from_handle(handle);
    let result = result.and_then(|()| {
        let ped = ped.as_ref().ok_or(Error::EntityGone)?;
        if let Some(owner) = owner {
            // What the story character has equipped, read while it is still the player.
            crate::carry::record(g);
            g.adopt_player_model(owner, ped)
        } else {
            ped.entity().set_visible(true)?;
            ped.entity().freeze(false)
        }
    });
    match result {
        Ok(()) => looks::finish(g, state, &if owner.is_some() { format!("Now Playing As {name}") } else { format!("Spawned {name}") }),
        Err(error) => {
            if let Some(ped) = ped {
                let _ = ped.entity().delete();
            }
            looks::finish(g, state, &format!("Couldn't load {name} ({error})"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_with_several_complete_outfits_are_found() {
        let models = openvi_assets::all_models();
        let several: Vec<_> = models.iter().filter(|&&m| preset_looks(m).len() >= 2).collect();
        assert!(several.len() > 100);
        for &&model in several.iter().take(5) {
            let assets = openvi_assets::model(model).unwrap();
            let look: Vec<_> = assets.look(preset_looks(model)[0]).collect();
            assert!(!look_pieces(model, &look).is_empty(), "a preset names its clothes");
        }
    }

    #[test]
    fn mandy_is_a_story_model_with_the_game_key() {
        assert!(ARCHIVE_NAMES.lines().any(|name| name == "cs_mandy"));
        let model = Model::from_asset_name("cs_mandy").unwrap();
        assert_eq!(model.hash(), 0x9546_0BFD_B390_7738);
        assert_eq!(category(model, "cs_mandy"), 0);
        assert_eq!(asset_label("cs_mandy"), "Mandy");
    }
}
